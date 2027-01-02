//! The `foundryd` binary run as a daemon: the data-directory lock, a clean stop that leaves
//! terminals running, `status`, the logins and skill it holds, the peer route's key proof and
//! the gateway settings. Each test uses its own data directory, a free port and no copy from
//! the keychain, never the defaults or the login keychain.

// A release build ignores `FOUNDRY_SECRETS`, so on macOS these runs of the binary would move
// secrets out of the login keychain.
#[cfg(all(target_os = "macos", not(debug_assertions)))]
compile_error!(
    "run these tests in a debug build: a release build on macOS copies secrets out of the login keychain"
);

// A release build ignores `FOUNDRY_TAILSCALE`, so these runs of the binary would ask the real
// Tailscale.
#[cfg(not(debug_assertions))]
compile_error!("run these tests in a debug build: a release build asks the real Tailscale");

#[path = "../src/test_env.rs"]
mod test_env;

use std::fs;
use std::net::{IpAddr, Ipv4Addr, TcpListener};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use foundry_proto::director_thread::{DirectorSummary, ProposedLearning};
use foundry_proto::factory::{
    ClaudeCode, FactoryBody, FactoryRecord, HeldUp, HeldUpKind, ProjectFactory, RunId,
};
use foundry_proto::hex::Hex;
use foundry_proto::ids::{MachineId, ProjectId, TerminalId};
use foundry_proto::messages::{PROTOCOL, PeerMessage, UiMessage};
use foundry_proto::record::{AnyRecord, MachineSample, Record, Session};
use foundry_proto::settings::{Machine, Project, SharedSettings};
use foundry_proto::state::{SessionState, TerminalState};
use foundry_proto::units::Bytes;
use foundryd::join::{KeyedDialer, Keys};
use foundryd::secrets::{FileSecrets, Secrets};
use foundryd::sessions::claude;
use foundryd::store::Store;
use foundryd::sync::ws::WsDialer;
use foundryd::sync::{Conn, Dialer as _};
use futures::{SinkExt as _, StreamExt as _};
use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;
use tempfile::TempDir;
use tokio_tungstenite::tungstenite::Message;

const WAIT: Duration = Duration::from_secs(30);

/// Where a code is redeemed from in these tests: one made with `new_code` works from anywhere.
const HERE: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

/// A pid file's marker: the shell the daemon starts runs `sleep` for this many seconds, so a
/// stray one is found by it.
const SLEEP: &str = "74331";

/// The same, for the fake `claude` a session runs.
const SLEEP_CLAUDE: &str = "74332";
const ANSWERS_VERSION: &str =
    "if [ \"$*\" = --version ]; then echo '2.1.322 (Claude Code)'; exit 0; fi\n";

/// Polls `check` until it gives a value, or fails the test once [`WAIT`] passes.
fn wait_for<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + WAIT;
    loop {
        if let Some(found) = check() {
            return found;
        }
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// How `child` exited, or `None` once `wait` passes, when it is killed and reaped.
fn exit_within(child: &mut Child, wait: Duration) -> Option<ExitStatus> {
    let end = Instant::now() + wait;
    loop {
        if let Some(exit) = child.try_wait().unwrap() {
            return Some(exit);
        }
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_fixture_whose_port_another_process_took_starts_on_another() {
    let mut fixture = Fixture::new();
    // Another process can take the fixture's port before this test does, as it can before the
    // daemon does: then the test takes another one for the fixture.
    let taken = loop {
        match TcpListener::bind(("127.0.0.1", fixture.port)) {
            Ok(taken) => break taken,
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
                fixture.port = free_port();
            }
            Err(error) => panic!("cannot take port {}: {error}", fixture.port),
        }
    };
    let taken_port = fixture.port;
    // Whatever took the port hangs up on every caller, so asking it for the state fails fast.
    std::thread::spawn(move || taken.incoming().for_each(drop));

    fixture.start();

    assert_ne!(fixture.port, taken_port);
    assert!(fixture.state().is_some());
}

#[test]
fn free_ports_are_below_every_ephemeral_range_and_never_repeat() {
    let ports: Vec<u16> = (0..20).map(|_| free_port()).collect();

    assert!(ports.iter().all(|port| *port < 32768), "{ports:?}");
    let distinct: std::collections::HashSet<&u16> = ports.iter().collect();
    assert_eq!(distinct.len(), ports.len(), "{ports:?}");
}

/// Ports below every system's ephemeral range (Linux starts at 32768, macOS at 49152), so
/// neither another socket's `bind(0)` nor an outgoing connection is ever handed one.
const PORTS: std::ops::Range<u32> = 20000..32000;

/// A port nothing listens on now. The daemon binds it only later, so it comes from [`PORTS`],
/// where the system hands nothing out in between. No port is given twice in one run, and each
/// run starts at a random place, so two runs rarely meet. Another process can still take the
/// port first: [`Fixture::start`] then moves to another.
fn free_port() -> u16 {
    use std::hash::{BuildHasher as _, Hasher as _};
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    static START: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    let span = PORTS.end - PORTS.start;
    let start = *START.get_or_init(|| {
        let random = std::collections::hash_map::RandomState::new()
            .build_hasher()
            .finish();
        u32::try_from(random % u64::from(span)).unwrap()
    });
    loop {
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        assert!(n < span, "every port in {PORTS:?} is taken");
        let port = u16::try_from(PORTS.start + (start + n) % span).unwrap();
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

/// Runs git in `dir` with an identity of its own.
fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=Foundry Test",
            "-c",
            "user.email=test@foundry.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// One data directory and the daemons run on it, one at a time. Dropping it stops the daemon
/// and closes every holder left under the data directory.
struct Fixture {
    /// The data directory. A Unix socket path under it has to stay short.
    home: TempDir,
    /// The `HOME` the daemon sees, so nothing touches the real one.
    user: TempDir,
    port: u16,
    shell: PathBuf,
    /// `FOUNDRY_GATEWAY_URL` for the daemon, when the test sets one.
    gateway_url: Option<String>,
    /// A directory put first on the daemon's `PATH`.
    path_first: Option<PathBuf>,
    env: Vec<(&'static str, String)>,
    daemon: Option<Child>,
}

impl Fixture {
    fn new() -> Self {
        // `run` refuses a data directory other users can reach, and the temporary one is
        // made with the default mode.
        let home = tempfile::Builder::new()
            .prefix("fd")
            .tempdir_in("/tmp")
            .unwrap();
        fs::set_permissions(home.path(), fs::Permissions::from_mode(0o700)).unwrap();
        Self {
            home,
            user: tempfile::tempdir().unwrap(),
            port: free_port(),
            shell: PathBuf::from("/bin/sh"),
            gateway_url: None,
            path_first: None,
            env: Vec::new(),
            daemon: None,
        }
        .with_tailscale_stopped()
    }

    /// Puts a stand-in for the Tailscale CLI in the daemon's `HOME`, so no test asks the real
    /// one. It answers as a stopped Tailscale does, and notes its arguments in `tailscale-asked`.
    fn with_tailscale_stopped(self) -> Self {
        let cli = self.user.path().join("tailscale");
        fs::write(
            &cli,
            "#!/bin/sh\necho \"$@\" > \"$(dirname \"$0\")/tailscale-asked\"\necho 'Tailscale is stopped (fake).' >&2\nexit 1\n",
        )
        .unwrap();
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o755)).unwrap();
        self
    }

    /// Puts a stand-in for the Tailscale CLI in the daemon's `HOME` that answers as a running
    /// Tailscale does: `ip` with this machine's address, which no interface carries so nothing
    /// is bound to it, and `status --self --json` with this machine's names. It notes each
    /// question, a line each, in `tailscale-asked`.
    fn with_tailscale_answering(self) -> Self {
        let cli = self.user.path().join("tailscale");
        fs::write(
            &cli,
            r#"#!/bin/sh
echo "$*" >> "$(dirname "$0")/tailscale-asked"
case "$*" in
ip) echo 100.127.254.253 ;;
"status --self --json") echo '{"Self": {"HostName": "Personal Mac", "DNSName": "personal-mac.tail459612.ts.net.", "TailscaleIPs": ["100.127.254.253", "fd7a:115c:a1e0::e832:3612"]}}' ;;
*) exit 9 ;;
esac
"#,
        )
        .unwrap();
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o755)).unwrap();
        self
    }

    /// `foundryd args` on this data directory and `port`, with the gateway URL the test set,
    /// else none.
    fn command(&self, port: u16, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_foundryd"));
        command
            .args(args)
            .env("FOUNDRY_HOME", self.home.path())
            .env("FOUNDRY_PORT", port.to_string())
            .env("FOUNDRY_SECRETS", "file")
            .env("FOUNDRY_TAILSCALE", self.user.path().join("tailscale"))
            .env("FOUNDRY_CLOCK_AHEAD", self.user.path().join("clock-ahead"))
            .env("HOME", self.user.path())
            .env("SHELL", &self.shell)
            .env_remove("CLAUDE_CONFIG_DIR");
        match &self.gateway_url {
            Some(url) => command.env("FOUNDRY_GATEWAY_URL", url),
            None => command.env_remove("FOUNDRY_GATEWAY_URL"),
        };
        command.envs(self.env.iter().cloned());
        if let Some(first) = &self.path_first {
            let mut paths = vec![first.clone()];
            paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
            command.env("PATH", std::env::join_paths(paths).unwrap());
        }
        command
    }

    /// Starts the daemon and waits until it answers. When another process took the port first,
    /// the daemon exits naming it, and this moves to a fresh port and starts again.
    fn start(&mut self) {
        for _ in 0..5 {
            if self.try_start() {
                return;
            }
            self.port = free_port();
        }
        panic!("the daemon found its port taken five times; {}", self.log());
    }

    /// Starts the daemon and waits until it answers. False when it exited because its port was
    /// taken, so the caller can pick another.
    fn try_start(&mut self) -> bool {
        assert!(self.daemon.is_none(), "a daemon is already running");
        let log = fs::File::create(self.user.path().join("daemon.log")).unwrap();
        let child = self
            .command(self.port, &["run"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap();
        self.daemon = Some(child);
        wait_for("the daemon to answer", || {
            if let Some(exit) = self.daemon.as_mut().unwrap().try_wait().unwrap() {
                let log = self.log();
                if log.contains(&format!("cannot listen on 127.0.0.1:{}", self.port))
                    && log.contains("Address already in use")
                {
                    self.daemon = None;
                    return Some(false);
                }
                panic!("the daemon exited at start: {exit}; {log}");
            }
            self.state().map(|_| true)
        })
    }

    fn log(&self) -> String {
        fs::read_to_string(self.user.path().join("daemon.log")).unwrap_or_default()
    }

    /// Sends SIGTERM to the daemon, waits for it to exit and returns its exit code.
    fn stop(&mut self) -> Option<i32> {
        self.stop_with(Signal::SIGTERM)
    }

    /// Sends `signal` to the daemon, waits for it to exit and returns its exit code.
    fn stop_with(&mut self, signal: Signal) -> Option<i32> {
        let mut child = self.daemon.take().expect("a daemon is running");
        kill(Pid::from_raw(i32::try_from(child.id()).unwrap()), signal).unwrap();
        wait_for("the daemon to exit", || child.try_wait().unwrap()).code()
    }

    fn agent() -> ureq::Agent {
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(20)))
            .build()
            .into()
    }

    /// `(status, body)` of `method path` with `body` as JSON, or `None` while the daemon does
    /// not answer.
    fn try_call(
        &self,
        method: &str,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Option<(u16, String)> {
        let url = format!("http://127.0.0.1:{}{path}", self.port);
        let agent = Self::agent();
        let sent = match (method, body) {
            ("POST", Some(body)) => agent.post(&url).send_json(body),
            ("POST", None) => agent.post(&url).send_empty(),
            _ => agent.get(&url).call(),
        };
        let mut response = sent.ok()?;
        let status = response.status().as_u16();
        Some((status, response.body_mut().read_to_string().ok()?))
    }

    fn call(&self, method: &str, path: &str, body: Option<serde_json::Value>) -> (u16, String) {
        self.try_call(method, path, body)
            .unwrap_or_else(|| panic!("{method} {path} got no answer; {}", self.log()))
    }

    fn ask(
        &self,
        method: &str,
        path: &str,
        host: &str,
        origin: Option<&str>,
        json: Option<&str>,
    ) -> (u16, String) {
        LoopbackRequest {
            method,
            path,
            host,
            origin,
            json,
        }
        .answer_unless_reset(self.port, WAIT)
        .unwrap_or_else(|| panic!("{method} {path}: the link was reset before its answer was read"))
    }

    /// The records `GET /api/state` returns, once it answers 200.
    fn state(&self) -> Option<Vec<AnyRecord>> {
        match self.try_call("GET", "/api/state", None)? {
            (200, body) => match serde_json::from_str(&body).ok()? {
                UiMessage::State { records, .. } => Some(records),
                _ => None,
            },
            _ => None,
        }
    }

    /// Puts the machine list and projects `edit` makes in the store, which no daemon has open.
    fn seed(&self, edit: impl FnOnce(&mut SharedSettings)) {
        assert!(self.daemon.is_none(), "seed before the daemon starts");
        let mut store = Store::open(self.home.path().join("store.sqlite")).unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        edit(&mut settings);
        assert!(store.apply_settings(settings).unwrap());
    }

    /// Moves the running daemon's clock to `total` ahead of the system's, for the factory's
    /// ages: the daemon reads the file `FOUNDRY_CLOCK_AHEAD` names on each reading.
    fn clock_ahead(&self, total: Duration) {
        fs::write(
            self.user.path().join("clock-ahead"),
            total.as_secs().to_string(),
        )
        .unwrap();
    }

    /// A project whose remote, a local bare repo, has one commit on `main`.
    fn project(&self) -> Project {
        let root = self.user.path().join("remote");
        fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "--bare", "remote.git"]);
        git(&root, &["clone", "-q", "remote.git", "src"]);
        let src = root.join("src");
        fs::write(src.join("README"), "demo\n").unwrap();
        git(&src, &["add", "."]);
        git(&src, &["commit", "-q", "-m", "first"]);
        git(&src, &["push", "-q", "origin", "main"]);
        Project {
            id: ProjectId::random(),
            name: "demo".into(),
            repo: root.join("remote.git").to_string_lossy().into_owned(),
            login: None,
        }
    }

    /// A shell for the daemon's terminals: it writes its pid to `shell.pid` and becomes a
    /// long `sleep`.
    fn sleeping_shell(&mut self) -> PathBuf {
        let script = self.user.path().join("shell.sh");
        let pid = self.user.path().join("shell.pid");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\necho $$ > {}\nexec sleep {SLEEP}\n",
                pid.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        self.shell = script.clone();
        pid
    }

    /// A workspace of `project`, made over the API.
    fn workspace(&self, project: &Project) -> String {
        let (status, body) = self.call(
            "POST",
            "/api/workspaces",
            Some(serde_json::json!({"project": project.id, "base": "main", "name": "w"})),
        );
        assert_eq!(status, 201, "{body}");
        id_of(&body)
    }
}

fn id_of(body: &str) -> String {
    let json: serde_json::Value = serde_json::from_str(body).unwrap();
    json["id"].as_str().unwrap().to_owned()
}

impl Drop for Fixture {
    fn drop(&mut self) {
        use std::io::Write as _;
        if let Some(mut child) = self.daemon.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let Ok(entries) = fs::read_dir(self.home.path().join("terminals")) else {
            return;
        };
        for entry in entries.flatten() {
            if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(entry.path()) {
                let _ = stream.write_all(&foundry_holder::protocol::Request::Close.encode());
            }
        }
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn run_to_end(mut command: Command) -> Output {
    command.output().expect("foundryd runs")
}

#[test]
fn run_twice_on_one_data_directory_exits_1_and_names_the_lock() {
    let mut first = Fixture::new();
    first.start();

    let mut second = first
        .command(free_port(), &["run"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let exit = exit_within(&mut second, WAIT);
    let exit = exit.expect("the second daemon kept running instead of refusing the lock");
    let mut stderr = String::new();
    std::io::Read::read_to_string(&mut second.stderr.take().unwrap(), &mut stderr).unwrap();

    assert_eq!(exit.code(), Some(1), "{stderr}");
    assert!(stderr.contains("daemon.lock"), "stderr: {stderr}");
}

#[test]
fn after_sigint_the_daemon_exits_0() {
    let mut fixture = Fixture::new();
    fixture.start();

    assert_eq!(
        fixture.stop_with(Signal::SIGINT),
        Some(0),
        "{}",
        fixture.log()
    );
    let log = fixture.log();
    assert!(
        log.contains(&format!("SIGINT from pid {} (", std::process::id())),
        "{log}"
    );
}

#[test]
fn a_sigterm_from_the_test_names_the_tests_pid_and_executable() {
    let mut fixture = Fixture::new();
    fixture.start();

    assert_eq!(fixture.stop(), Some(0), "{}", fixture.log());

    let log = fixture.log();
    let line = format!(
        "SIGTERM from pid {} (uid {}): {}; its parent {}: ",
        std::process::id(),
        nix::unistd::getuid(),
        test_executable(),
        std::os::unix::process::parent_id()
    );
    assert!(log.contains(&line), "{log}");
    assert!(log.contains("; stopping, terminals keep running"), "{log}");
}

fn test_executable() -> String {
    std::env::current_exe()
        .unwrap()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

struct ShellStop {
    shell: u32,
    log: String,
    line: String,
}

fn stop_by_shell(fixture: &mut Fixture, between: &str) -> ShellStop {
    let mut daemon = fixture.daemon.take().unwrap();
    let target = daemon.id();
    let mut shell = Command::new("sh")
        .arg("-c")
        .arg(format!(
            "kill -TERM {target}; {between}; while kill -0 {target} 2>/dev/null; do sleep 0.1; done"
        ))
        .spawn()
        .unwrap();
    let Some(exit) = exit_within(&mut daemon, WAIT) else {
        let _ = shell.kill();
        let _ = shell.wait();
        panic!("the daemon did not stop; {}", fixture.log());
    };
    shell.wait().unwrap();
    let log = fixture.log();
    assert_eq!(exit.code(), Some(0), "{log}");
    let head = format!(
        "SIGTERM from pid {} (uid {}): ",
        shell.id(),
        nix::unistd::getuid()
    );
    let from = log.find(&head).unwrap_or_else(|| panic!("{log}"));
    let line = log[from..].lines().next().unwrap().to_owned();
    ShellStop {
        shell: shell.id(),
        log,
        line,
    }
}

#[test]
fn a_sigterm_from_a_shell_names_sh_and_its_parent_the_test() {
    let mut fixture = Fixture::new();
    fixture.start();

    let stop = stop_by_shell(&mut fixture, ":");

    let line = &stop.line;
    let head = format!(
        "SIGTERM from pid {} (uid {}): ",
        stop.shell,
        nix::unistd::getuid()
    );
    let sender = &line[head.len()..line.find("; its parent ").unwrap()];
    let shells: &[&str] = if cfg!(target_os = "linux") {
        &["sh"]
    } else {
        &["sh", "bash", "dash", "zsh"]
    };
    assert!(shells.contains(&sender), "{line}");
    assert!(
        line.ends_with(&format!(
            "; its parent {}: {}; stopping, terminals keep running",
            std::process::id(),
            test_executable()
        )),
        "{line}"
    );
}

#[test]
fn an_argument_of_the_sender_never_reaches_the_log() {
    let mut fixture = Fixture::new();
    fixture.start();

    let stop = stop_by_shell(&mut fixture, ": PGPASSWORD=hunter2");

    assert!(!stop.line.contains("kill"), "{}", stop.line);
    assert!(!stop.log.contains("hunter2"), "{}", stop.log);
    assert!(!stop.log.contains("PGPASSWORD"), "{}", stop.log);
}

#[test]
fn after_sigterm_the_daemon_exits_0_and_a_terminal_child_still_runs() {
    let mut fixture = Fixture::new();
    let pid_file = fixture.sleeping_shell();
    let project = fixture.project();
    fixture.seed(|settings| settings.projects.push(project.clone()));
    fixture.start();
    let workspace = fixture.workspace(&project);
    let (status, body) = fixture.call("POST", &format!("/api/workspaces/{workspace}/shells"), None);
    assert_eq!(status, 201, "{body}");
    let terminal = id_of(&body);
    let pid = wait_for("the shell to write its pid", || {
        fs::read_to_string(&pid_file)
            .ok()
            .and_then(|text| text.trim().parse::<i32>().ok())
    });

    let code = fixture.stop();

    assert_eq!(code, Some(0), "{}", fixture.log());
    assert!(
        kill(Pid::from_raw(pid), None).is_ok(),
        "the terminal's child {pid} is gone"
    );

    // A daemon started again on the same data directory shows the terminal as running.
    fixture.start();
    let id: TerminalId = serde_json::from_value(serde_json::json!(terminal)).unwrap();
    let running = |fixture: &Fixture| {
        fixture
            .state()?
            .into_iter()
            .find_map(|record| match record {
                AnyRecord::Terminal(record) if record.body.id == id => Some(record.body.state),
                _ => None,
            })
    };
    let state = wait_for("the terminal to show", || running(&fixture));
    assert_eq!(state, TerminalState::Running);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(running(&fixture), Some(TerminalState::Running));

    let (status, body) = fixture.call("POST", &format!("/api/terminals/{terminal}/close"), None);
    assert_eq!(status, 204, "{body}");
    assert_eq!(fixture.stop(), Some(0));
}

#[test]
fn after_sigterm_the_log_names_each_request_that_was_waiting_for_a_machine() {
    let mut fixture = Fixture::new();
    let project = fixture.project();
    fixture.seed(|settings| settings.projects.push(project.clone()));
    fixture.start();
    let me = wait_for("a machine sample", || {
        fixture
            .state()?
            .into_iter()
            .find_map(|record| match record {
                AnyRecord::MachineSample(sample) => Some(sample.owner),
                _ => None,
            })
    });
    assert_eq!(fixture.stop(), Some(0), "{}", fixture.log());
    // No session fits under a limit of none, so a create that lets Foundry choose waits.
    fixture.seed(|settings| {
        settings.limits.insert(
            me,
            foundry_proto::settings::Limits {
                max_sessions: 0,
                max_load_per_core: f64::MAX,
                min_free_disk: Bytes(0),
            },
        );
    });
    fixture.start();
    let create = serde_json::json!({
        "project": project.id, "base": "main", "name": "parked", "machine": "choose",
        "model": "test-model",
    });
    let (status, body) = fixture.call("POST", "/api/workspaces", Some(create));
    assert_eq!(status, 202, "{body}");

    assert_eq!(fixture.stop(), Some(0), "{}", fixture.log());

    let log = fixture.log();
    assert!(
        log.contains("the daemon stops, so the request for parked is dropped"),
        "{log}"
    );
}

/// Tailscale stopped, logged out or missing: the daemon asks it, still serves loopback, and
/// says why it serves nothing else in one warning.
#[test]
fn with_tailscale_stopped_the_daemon_serves_loopback_and_warns_once_why() {
    let mut fixture = Fixture::new();
    fixture.start();

    let asked = fs::read_to_string(fixture.user.path().join("tailscale-asked")).unwrap();
    assert_eq!(asked.trim(), "ip");
    let log = fixture.log();
    let warnings: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("WARN") && line.contains("Tailscale"))
        .collect();
    assert_eq!(warnings.len(), 1, "{log}");
    assert!(
        warnings[0].contains("Tailscale is stopped (fake)."),
        "{log}"
    );
    assert_eq!(fixture.stop(), Some(0));
}

#[test]
fn status_against_a_running_daemon_prints_this_machine_and_exits_0() {
    let mut fixture = Fixture::new();
    fixture.start();
    let owner = wait_for("a machine sample", || {
        fixture
            .state()?
            .into_iter()
            .find_map(|record| match record {
                AnyRecord::MachineSample(sample) => Some(sample.owner),
                _ => None,
            })
    });

    let out = run_to_end(fixture.command(fixture.port, &["status"]));

    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(
        text(&out.stdout).contains(&owner.to_string()),
        "stdout: {}",
        text(&out.stdout)
    );
}

#[test]
fn at_start_the_daemon_writes_the_logins_and_the_skill_this_machine_holds() {
    let mut fixture = Fixture::new();
    FileSecrets::new(fixture.home.path().join("secrets.json"))
        .set("github:octocat", "ghp_daemon_held")
        .unwrap();
    let skill = fixture
        .user
        .path()
        .join(".claude/skills/factory-build/SKILL.md");
    fs::create_dir_all(skill.parent().unwrap()).unwrap();
    fs::write(&skill, "the skill").unwrap();
    fixture.start();
    let me = wait_for("a machine sample", || {
        fixture
            .state()?
            .into_iter()
            .find_map(|record| match record {
                AnyRecord::MachineSample(sample) => Some(sample.owner),
                _ => None,
            })
    });

    // The daemon holds the store open; a read that finds it busy is tried again.
    let held = wait_for("this machine's held record", || {
        Store::open(fixture.home.path().join("store.sqlite"))
            .ok()?
            .held(me)
            .ok()?
    });

    assert_eq!(held.logins, ["octocat"]);
    assert!(held.skill);
    assert!(
        !fixture.log().contains("ghp_daemon_held"),
        "{}",
        fixture.log()
    );
}

#[test]
fn the_daemon_records_the_version_its_claude_command_prints_in_its_held_record() {
    let mut fixture = Fixture::new();
    let bin = fixture.user.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let script = bin.join("claude");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\nif [ \"$*\" = --version ]; then echo '2.1.401 (Claude Code)'; exit 0; fi\nexec sleep {SLEEP_CLAUDE}\n"
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    fixture.path_first = Some(bin);
    fixture.start();
    let me = wait_for("a machine sample", || {
        fixture
            .state()?
            .into_iter()
            .find_map(|record| match record {
                AnyRecord::MachineSample(sample) => Some(sample.owner),
                _ => None,
            })
    });

    let claude = wait_for("a held record with the version claude printed", || {
        let held = Store::open(fixture.home.path().join("store.sqlite"))
            .ok()?
            .held(me)
            .ok()??;
        held.claude.filter(|claude| claude.version.is_some())
    });

    assert_eq!(
        claude,
        ClaudeCode {
            version: Some("2.1.401".into())
        }
    );
}

#[test]
fn a_workspace_of_a_project_whose_factory_is_on_is_made_with_the_logins_token() {
    let mut fixture = Fixture::new();
    let token = "ghp_daemon_factory_0123456789";
    FileSecrets::new(fixture.home.path().join("secrets.json"))
        .set("github:octocat", token)
        .unwrap();
    let project = fixture.project();
    fixture.seed(|settings| {
        settings.projects.push(project.clone());
        settings.project_factory.insert(
            project.id,
            ProjectFactory {
                on: true,
                logins: vec!["octocat".into()],
                paused: false,
                ..Default::default()
            },
        );
    });
    fixture.start();

    let (status, body) = fixture.call(
        "POST",
        "/api/workspaces",
        Some(serde_json::json!({"project": project.id, "base": "main", "name": "factory"})),
    );

    assert_eq!(status, 201, "{body}");
    assert!(!body.contains(token), "{body}");
    assert!(!fixture.log().contains(token), "the token reached the log");
}

#[test]
fn the_daemon_serves_a_projects_factory_config_as_its_login_and_hides_that_logins_token() {
    let mut fixture = Fixture::new();
    let token = "ghp_daemon_config_0123456789";
    FileSecrets::new(fixture.home.path().join("secrets.json"))
        .set("github:octocat", token)
        .unwrap();
    let bin = fixture.user.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let script = bin.join("gh");
    fs::write(
        &script,
        format!("#!/bin/sh\necho 'gh: Validation Failed for {token} (HTTP 422)' >&2\nexit 1\n"),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    fixture.path_first = Some(bin);
    let project = Project {
        id: ProjectId::random(),
        name: "demo".into(),
        repo: "https://github.com/octocat/demo".into(),
        login: None,
    };
    fixture.seed(|settings| {
        settings.projects.push(project.clone());
        settings.project_factory.insert(
            project.id,
            ProjectFactory {
                on: false,
                logins: vec!["octocat".into()],
                ..Default::default()
            },
        );
    });
    fixture.start();

    let (status, body) = fixture.call(
        "GET",
        &format!("/api/projects/{}/factory-config", project.id),
        None,
    );
    assert_eq!(status, 502, "{body}");
    assert!(body.contains("Validation Failed"), "{body}");
    assert!(!body.contains(token), "{body}");
    let (status, body) = fixture.call(
        "POST",
        &format!("/api/projects/{}/factory-config", project.id),
        Some(serde_json::json!({"text": "factory: [", "head": "0".repeat(40)})),
    );
    assert_eq!(status, 422, "{body}");
    let unknown = ProjectId::random();
    let (status, body) = fixture.call(
        "GET",
        &format!("/api/projects/{unknown}/factory-config"),
        None,
    );
    assert_eq!(status, 404, "{body}");
    assert!(body.contains(&format!("no project {unknown}")), "{body}");
    assert!(!fixture.log().contains(token), "the token reached the log");
}

#[test]
fn the_daemon_saves_a_learning_a_stored_summary_proposed() {
    let mut fixture = Fixture::new();
    let project = fixture.project();
    fixture.seed(|settings| settings.projects.push(project.clone()));
    fixture.start();
    let by = wait_for("the daemon's own machine", || {
        fixture.state()?.iter().find_map(|record| match record {
            AnyRecord::MachineSample(sample) => Some(sample.owner),
            _ => None,
        })
    });
    fixture.stop();
    let summary = Store::open(fixture.home.path().join("store.sqlite"))
        .unwrap()
        .write_thread_entry(by, |place| {
            FactoryBody::DirectorSummary(DirectorSummary {
                place,
                at: "2026-12-22T09:00:00.000Z".into(),
                text: "What happened.".into(),
                learnings: vec![ProposedLearning {
                    project: project.id,
                    text: "Name the file.".into(),
                    quotes: vec![],
                }],
                covers: vec![],
            })
        })
        .unwrap()
        .0;
    fixture.start();

    let save = format!(
        "/api/director/summaries/{}/{}/learnings/0/save",
        summary.seq, summary.by
    );
    let (status, body) = fixture.call("POST", &save, None);

    assert_eq!((status, body.as_str()), (200, r#"{"saved":true}"#));
    fixture.stop();
    let store = Store::open(fixture.home.path().join("store.sqlite")).unwrap();
    let learnings = &store.settings().unwrap().learnings[&project.id];
    assert_eq!(
        learnings
            .values()
            .map(|held| &held.text)
            .collect::<Vec<_>>(),
        ["Name the file."]
    );
    assert!(store.proposal_saved(&summary, 0).unwrap());
}

#[test]
fn status_with_no_daemon_exits_1_and_says_none_is_running() {
    let fixture = Fixture::new();

    let out = run_to_end(fixture.command(free_port(), &["status"]));

    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("no daemon is running"),
        "stderr: {}",
        text(&out.stderr)
    );
}

#[test]
fn at_start_a_leftover_worktree_with_no_work_is_removed_and_its_branch_kept() {
    let mut fixture = Fixture::new();
    let project = fixture.project();
    fixture.seed(|settings| settings.projects.push(project.clone()));
    // What a create that died before writing its record leaves: the project's clone, a branch
    // and its worktree, and no workspace record.
    let clones = fixture.home.path().join("clones");
    let clone = clones.join(format!("{}.git", project.id));
    fs::create_dir_all(&clones).unwrap();
    git(&clones, &["init", "-q", "--bare", clone.to_str().unwrap()]);
    git(&clone, &["remote", "add", "origin", &project.repo]);
    git(&clone, &["fetch", "-q", "origin"]);
    git(
        &clone,
        &[
            "branch",
            "-q",
            "--no-track",
            "crashed",
            "refs/remotes/origin/main",
        ],
    );
    let worktree = fixture
        .home
        .path()
        .join("worktrees")
        .join(project.id.to_string())
        .join("crashed");
    git(
        &clone,
        &[
            "worktree",
            "add",
            "-q",
            "--",
            worktree.to_str().unwrap(),
            "crashed",
        ],
    );

    fixture.start();

    assert!(!worktree.exists(), "{}", fixture.log());
    git(&clone, &["rev-parse", "--verify", "refs/heads/crashed"]);
    assert_eq!(fixture.stop(), Some(0));
}

mod github_sign_in {
    use super::*;

    #[test]
    fn at_start_a_folder_a_crashed_sign_in_left_is_removed_with_its_token() {
        let mut fixture = Fixture::new();
        let folders = fixture.home.path().join("github-sign-ins");
        let left = folders.join("6d0f7f0e-3c1c-4b5a-9d0e-3a3e5a1f7c11");
        fs::create_dir_all(&left).unwrap();
        fs::write(left.join("hosts.yml"), "github.com: {}").unwrap();

        fixture.start();

        wait_for("the crashed sign-in's folder is gone", || {
            (!folders.exists()).then_some(())
        });
        assert_eq!(fixture.stop(), Some(0));
    }
}

mod grok_version_check {
    use super::*;

    #[test]
    fn at_start_a_folder_a_start_cut_off_in_its_check_left_is_removed() {
        let mut fixture = Fixture::new();
        let folders = fixture.home.path().join("grok-version-starts");
        let left = folders.join("6d0f7f0e-3c1c-4b5a-9d0e-3a3e5a1f7c11");
        fs::create_dir_all(&left).unwrap();
        fs::write(left.join("left-by-grok"), "").unwrap();

        fixture.start();

        wait_for("the cut-off check's folder is gone", || {
            (!folders.exists()).then_some(())
        });
        assert_eq!(fixture.stop(), Some(0));
    }
}

#[tokio::test]
async fn the_daemons_peer_route_refuses_a_link_with_no_key_proof() {
    let mut fixture = Fixture::new();
    let peer = MachineId::random();
    fixture.seed(|settings| {
        settings.machines.push(Machine {
            id: peer,
            name: "peer".into(),
            address: "127.0.0.2".into(),
            key: Hex::default(),
        });
    });
    fixture.start();

    let url = format!("ws://127.0.0.1:{}/api/peer", fixture.port);
    let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let hello = PeerMessage::Hello {
        protocol: PROTOCOL,
        machine: peer,
        versions: Default::default(),
        factory_versions: Default::default(),
        newer_kinds: None,
    };
    socket
        .send(Message::text(serde_json::to_string(&hello).unwrap()))
        .await
        .unwrap();

    let end = tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(Ok(message)) = socket.next().await {
            if let Message::Text(text) = message {
                let said: Result<PeerMessage, _> = serde_json::from_str(text.as_str());
                assert!(
                    !matches!(
                        said,
                        Ok(PeerMessage::Hello { .. } | PeerMessage::Records { .. })
                    ),
                    "the daemon took the link: {text}"
                );
            }
        }
    })
    .await;
    assert!(end.is_ok(), "the link was left open");
}

#[test]
fn a_session_start_with_no_gateway_url_and_claude_logged_out_is_refused_saying_so() {
    let mut fixture = Fixture::new();
    let key = "sk-test-distinct-0123456789";
    FileSecrets::new(fixture.home.path().join("secrets.json"))
        .set("gateway", key)
        .unwrap();
    optional_gateway::own_login(&mut fixture, false);
    let project = fixture.project();
    fixture.seed(|settings| settings.projects.push(project.clone()));
    fixture.start();
    let workspace = fixture.workspace(&project);

    let (status, body) = fixture.call(
        "POST",
        &format!("/api/workspaces/{workspace}/sessions"),
        Some(serde_json::json!({"model": "opus"})),
    );
    assert_eq!(status, 503, "{body}");
    assert!(body.contains("No Claude account is signed in on"), "{body}");
    assert!(body.contains("\"reason\":\"no_account\""), "{body}");
    assert!(!body.contains(key), "{body}");
    assert!(!fixture.log().contains(key), "the key reached the log");
    assert!(
        !fixture.log().contains(optional_gateway::SAID_ON_STDERR),
        "{}",
        fixture.log()
    );
    assert!(
        fixture.log().contains(
            "the secret gateway is set but FOUNDRY_GATEWAY_URL is not, so the key is not used"
        ),
        "{}",
        fixture.log()
    );

    let (status, body) = fixture.call("POST", &format!("/api/workspaces/{workspace}/shells"), None);
    assert_eq!(status, 201, "{body}");
}

#[test]
fn a_session_start_with_a_gateway_gives_the_child_its_url_and_key() {
    let mut fixture = Fixture::new();
    let key = "sk-test-happy-0123456789";
    FileSecrets::new(fixture.home.path().join("secrets.json"))
        .set("gateway", key)
        .unwrap();
    fixture.gateway_url = Some("http://gw.invalid:8317".into());
    let bin = fixture.user.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let seen = fixture.user.path().join("claude.env");
    let script = bin.join("claude");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\n{ANSWERS_VERSION}printf '%s\\n%s\\n' \"$ANTHROPIC_BASE_URL\" \"$ANTHROPIC_AUTH_TOKEN\" > {}\nexec sleep {SLEEP_CLAUDE}\n",
            seen.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    fixture.path_first = Some(bin);
    let project = fixture.project();
    fixture.seed(|settings| settings.projects.push(project.clone()));
    fixture.start();
    let workspace = fixture.workspace(&project);

    let (status, body) = fixture.call(
        "POST",
        &format!("/api/workspaces/{workspace}/sessions"),
        Some(serde_json::json!({"model": "opus"})),
    );
    assert!(
        (200..300).contains(&status),
        "{status}: {body}; {}",
        fixture.log()
    );

    let lines = wait_for("the fake claude to write what it saw", || {
        let text = fs::read_to_string(&seen).ok()?;
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        (lines.len() == 2).then_some(lines)
    });
    assert_eq!(lines, ["http://gw.invalid:8317", key]);
    assert!(!fixture.log().contains(key), "the key reached the log");
}

#[test]
fn a_sessions_foundry_bin_writes_a_factory_config_that_it_accepts() {
    let mut fixture = Fixture::new();
    let bin = fixture.user.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let (seen, config) = (
        fixture.user.path().join("foundry-bin.seen"),
        fixture.user.path().join("config.yml"),
    );
    let script = bin.join("claude");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\n{ANSWERS_VERSION}if [ \"$*\" = 'auth status --json' ]; then printf '{{\"loggedIn\": true}}'; exit 0; fi\n{{ \"$FOUNDRY_BIN\" factory init --login a --gate true > {config} && \"$FOUNDRY_BIN\" factory check {config}; }} > /dev/null 2>&1\nprintf '%s\\n%s\\n' \"$FOUNDRY_BIN\" \"$?\" > {seen}\nexec sleep {SLEEP_CLAUDE}\n",
            config = config.display(),
            seen = seen.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    fixture.path_first = Some(bin);
    let project = fixture.project();
    fixture.seed(|settings| settings.projects.push(project.clone()));
    fixture.start();
    let workspace = fixture.workspace(&project);

    let (status, body) = fixture.call(
        "POST",
        &format!("/api/workspaces/{workspace}/sessions"),
        Some(serde_json::json!({"model": "opus"})),
    );
    assert!(
        (200..300).contains(&status),
        "{status}: {body}; {}",
        fixture.log()
    );

    let lines = wait_for("the fake claude to run the daemon's own binary", || {
        let text = fs::read_to_string(&seen).ok()?;
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        (lines.len() == 2).then_some(lines)
    });
    let daemon = fs::canonicalize(env!("CARGO_BIN_EXE_foundryd")).unwrap();
    assert_eq!(fs::canonicalize(&lines[0]).unwrap(), daemon);
    assert!(Path::new(&lines[0]).is_absolute(), "{}", lines[0]);
    assert_eq!(lines[1], "0", "factory init then factory check");
    let written = fs::read_to_string(&config).unwrap();
    assert!(written.contains("- a\n"), "{written}");
}

#[test]
fn a_daemon_with_a_gateway_url_and_no_key_starts_a_session_once_the_key_is_stored_with_no_restart()
{
    let mut fixture = Fixture::new();
    let key = "sk-test-stored-0123456789";
    fixture.gateway_url = Some("http://gw.invalid:8317".into());
    let bin = fixture.user.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let seen = fixture.user.path().join("claude.env");
    let script = bin.join("claude");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\n{ANSWERS_VERSION}printf '%s\\n%s\\n' \"$ANTHROPIC_BASE_URL\" \"$ANTHROPIC_AUTH_TOKEN\" > {}\nexec sleep {SLEEP_CLAUDE}\n",
            seen.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    fixture.path_first = Some(bin);
    let project = fixture.project();
    fixture.seed(|settings| settings.projects.push(project.clone()));
    fixture.start();
    let workspace = fixture.workspace(&project);
    let start = format!("/api/workspaces/{workspace}/sessions");

    let (status, body) = fixture.call("POST", &start, Some(serde_json::json!({"model": "opus"})));
    assert_eq!(status, 503, "{body}");

    let (_, machine) = fixture.call("GET", "/api/machine", None);
    let me = serde_json::from_str::<serde_json::Value>(&machine).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, body) = fixture.call(
        "POST",
        &format!("/api/machines/{me}/secrets"),
        Some(serde_json::json!({"name": "gateway", "value": key})),
    );
    assert_eq!(status, 204, "{body}");
    assert!(!body.contains(key), "{body}");

    let (status, body) = fixture.call("POST", &start, Some(serde_json::json!({"model": "opus"})));
    assert!(
        (200..300).contains(&status),
        "{status}: {body}; {}",
        fixture.log()
    );
    let lines = wait_for("the fake claude to write what it saw", || {
        let text = fs::read_to_string(&seen).ok()?;
        let lines: Vec<String> = text.lines().map(str::to_owned).collect();
        (lines.len() == 2).then_some(lines)
    });
    assert_eq!(lines, ["http://gw.invalid:8317", key]);
    assert!(!fixture.log().contains(key), "the key reached the log");
}

#[tokio::test]
async fn the_daemon_dials_a_peer_through_the_key_handshake() {
    let mut fixture = Fixture::new();
    let other = tempfile::tempdir().unwrap();
    let peer = Keys::open(Arc::new(FileSecrets::new(
        other.path().join("secrets.json"),
    )))
    .unwrap();
    let peer_id = peer.me();
    {
        let mine = Keys::open(Arc::new(FileSecrets::new(
            fixture.home.path().join("secrets.json"),
        )))
        .unwrap();
        let code = mine.new_code().unwrap();
        mine.redeem(&code.to_string(), peer_id, &peer.public_key(), HERE)
            .unwrap();
    }
    fixture.seed(|settings| {
        settings.machines.push(Machine {
            id: peer_id,
            name: "peer".into(),
            address: "::1".into(),
            key: Hex::default(),
        });
    });
    // The daemon listens on 127.0.0.1 and Tailscale addresses only, so this port is free here.
    // It dials the peer on its own port, so a start on another port needs a listener there.
    let listener = loop {
        let listener = tokio::net::TcpListener::bind(("::1", fixture.port))
            .await
            .expect("::1 must be bindable for this test: it plays the peer at address ::1");
        if fixture.try_start() {
            break listener;
        }
        fixture.port = free_port();
    };

    let first = tokio::time::timeout(Duration::from_secs(20), async {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        loop {
            match socket.next().await {
                Some(Ok(Message::Text(text))) => return text.as_str().to_owned(),
                Some(Ok(_)) => {}
                other => panic!("the link ended before a first frame: {other:?}"),
            }
        }
    })
    .await
    .expect("the daemon did not dial the peer");

    let said: serde_json::Value = serde_json::from_str(&first).unwrap();
    assert_eq!(said["type"], "challenge", "first frame: {first}");
}

#[tokio::test]
async fn the_daemon_admits_a_key_its_machine_list_carries_and_dials_that_peer() {
    let mut fixture = Fixture::new();
    let other = tempfile::tempdir().unwrap();
    let peer = Keys::open(Arc::new(FileSecrets::new(
        other.path().join("secrets.json"),
    )))
    .unwrap();
    let peer_id = peer.me();
    // The key table does not hold the peer: only its machine-list entry carries its key.
    fixture.seed(|settings| {
        settings.machines.push(Machine {
            id: peer_id,
            name: "peer".into(),
            address: "::1".into(),
            key: peer.public_key().to_hex(),
        });
    });
    let listener = loop {
        let listener = tokio::net::TcpListener::bind(("::1", fixture.port))
            .await
            .expect("::1 must be bindable for this test: it plays the peer at address ::1");
        if fixture.try_start() {
            break listener;
        }
        fixture.port = free_port();
    };

    let first = tokio::time::timeout(Duration::from_secs(20), async {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        loop {
            match socket.next().await {
                Some(Ok(Message::Text(text))) => return text.as_str().to_owned(),
                Some(Ok(_)) => {}
                other => panic!("the link ended before a first frame: {other:?}"),
            }
        }
    })
    .await
    .expect("the daemon did not dial the peer its list carries the key of");

    let said: serde_json::Value = serde_json::from_str(&first).unwrap();
    assert_eq!(said["type"], "challenge", "first frame: {first}");
}

/// A secret read that never returns, as one from a disk that does not answer does: the secret
/// store's file is a FIFO the test holds open and never writes to.
#[test]
fn sigterm_stops_a_daemon_stuck_reading_its_secrets_at_start() {
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut fixture = Fixture::new();
    let secrets = fixture.home.path().join("secrets.json");
    nix::unistd::mkfifo(&secrets, nix::sys::stat::Mode::from_bits_truncate(0o600)).unwrap();
    let daemon = fixture
        .command(fixture.port, &["run"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    fixture.daemon = Some(daemon);

    // A writer opens only once the daemon has the FIFO open to read, and holding it open
    // keeps that read waiting.
    let _writer = wait_for("the daemon to read its secrets", || {
        fs::OpenOptions::new()
            .write(true)
            .custom_flags(nix::fcntl::OFlag::O_NONBLOCK.bits())
            .open(&secrets)
            .ok()
    });
    std::thread::sleep(Duration::from_millis(200));

    let mut child = fixture.daemon.take().unwrap();
    kill(
        Pid::from_raw(i32::try_from(child.id()).unwrap()),
        Signal::SIGTERM,
    )
    .unwrap();
    assert!(
        exit_within(&mut child, Duration::from_secs(10)).is_some(),
        "SIGTERM did not stop a daemon waiting on its secrets"
    );
}

/// Starts the fixture's daemon with one more machine in its list, whose keys both sides have
/// exchanged, and opens a peer link to the daemon as that machine, hellos exchanged. Returns
/// the link, the peer's id, and the directory holding the peer's secrets.
async fn keyed_peer_link(fixture: &mut Fixture) -> (Conn, MachineId, TempDir) {
    keyed_peer_link_after(fixture, |_, _| {}).await
}

async fn keyed_peer_link_after(
    fixture: &mut Fixture,
    before_it_starts: impl FnOnce(&Fixture, MachineId),
) -> (Conn, MachineId, TempDir) {
    let other = tempfile::tempdir().unwrap();
    let peer = Keys::open(Arc::new(FileSecrets::new(
        other.path().join("secrets.json"),
    )))
    .unwrap();
    let peer_id = peer.me();
    let daemon = {
        let mine = Keys::open(Arc::new(FileSecrets::new(
            fixture.home.path().join("secrets.json"),
        )))
        .unwrap();
        let code = mine.new_code().unwrap();
        mine.redeem(&code.to_string(), peer_id, &peer.public_key(), HERE)
            .unwrap();
        let code = peer.new_code().unwrap();
        peer.redeem(&code.to_string(), mine.me(), &mine.public_key(), HERE)
            .unwrap();
        Machine {
            id: mine.me(),
            name: "daemon".into(),
            address: "127.0.0.1".into(),
            key: Hex::default(),
        }
    };
    fixture.seed(|settings| {
        settings.machines.push(Machine {
            id: peer_id,
            name: "peer".into(),
            address: "127.0.0.2".into(),
            key: Hex::default(),
        });
    });
    before_it_starts(fixture, daemon.id);
    fixture.start();

    let dialer = KeyedDialer::new(Arc::new(WsDialer { port: fixture.port }), peer);
    let mut conn = tokio::time::timeout(Duration::from_secs(20), dialer.dial(&daemon))
        .await
        .expect("the handshake did not finish")
        .expect("the daemon refused a peer that proved its key");
    let hello = PeerMessage::Hello {
        protocol: PROTOCOL,
        machine: peer_id,
        versions: Default::default(),
        factory_versions: Default::default(),
        newer_kinds: None,
    };
    conn.send
        .send(serde_json::to_string(&hello).unwrap())
        .await
        .unwrap();
    let answered = tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(text) = conn.recv.recv().await {
            if let Ok(PeerMessage::Hello { machine, .. }) = serde_json::from_str(&text) {
                return Some(machine);
            }
        }
        None
    })
    .await
    .expect("the daemon did not answer the hello");
    assert_eq!(answered, Some(daemon.id));
    (conn, peer_id, other)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_daemons_peer_link_sends_its_shared_settings_after_the_hellos() {
    let mut fixture = Fixture::new();
    let (mut conn, _, _other) = keyed_peer_link(&mut fixture).await;
    let settings = tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(text) = conn.recv.recv().await {
            if let Ok(PeerMessage::Settings { settings, .. }) = serde_json::from_str(&text) {
                return Some(*settings);
            }
        }
        None
    })
    .await
    .expect("the daemon sent no settings on the peer link")
    .expect("the link closed before the daemon sent its settings");
    assert!(settings.machines.iter().any(|m| m.name == "peer"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_daemons_peer_route_takes_a_keyed_peer_and_syncs_its_records() {
    let mut fixture = Fixture::new();
    let (conn, peer_id, _other) = keyed_peer_link(&mut fixture).await;

    let sample = AnyRecord::MachineSample(Record {
        owner: peer_id,
        version: 1,
        deleted: false,
        body: MachineSample {
            load_per_core: 0.25,
            free_memory: Bytes(1 << 30),
            free_data_volume: Bytes(1 << 35),
            sessions: 3,
            ..MachineSample::fixture()
        },
    });
    let records = PeerMessage::Records {
        protocol: PROTOCOL,
        records: vec![sample],
    };
    conn.send
        .send(serde_json::to_string(&records).unwrap())
        .await
        .unwrap();

    tokio::task::block_in_place(|| {
        wait_for("the peer's record in /api/state", || {
            fixture
                .state()?
                .into_iter()
                .any(|record| {
                    matches!(&record, AnyRecord::MachineSample(r)
                        if r.owner == peer_id && r.body.sessions == 3)
                })
                .then_some(())
        });
    });
}

#[test]
fn a_port_already_in_use_exits_1_and_names_the_address() {
    let fixture = Fixture::new();
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();

    let mut daemon = fixture
        .command(port, &["run"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let exit = exit_within(&mut daemon, WAIT);
    let exit = exit.expect("the daemon kept running on a port that is taken");
    let mut stderr = String::new();
    std::io::Read::read_to_string(&mut daemon.stderr.take().unwrap(), &mut stderr).unwrap();

    assert_eq!(exit.code(), Some(1), "{stderr}");
    assert!(
        stderr.contains(&format!("127.0.0.1:{port}")),
        "stderr: {stderr}"
    );
}

/// The items `GET /api/attention` answers with.
fn attention(fixture: &Fixture) -> Vec<serde_json::Value> {
    let (status, body) = fixture.call("GET", "/api/attention", None);
    assert_eq!(status, 200, "{body}");
    let json: serde_json::Value = serde_json::from_str(&body).unwrap();
    json["items"].as_array().unwrap().clone()
}

#[test]
fn a_waiting_for_you_item_is_listed_within_5_seconds_of_the_hook() {
    let mut fixture = Fixture::new();
    FileSecrets::new(fixture.home.path().join("secrets.json"))
        .set("gateway", "sk-test-waiting-0123456789")
        .unwrap();
    fixture.gateway_url = Some("http://gw.invalid:8317".into());
    // `claude` is the fake agent: it starts a turn and asks for permission at once, then
    // waits.
    let bin = fixture.user.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let script = fixture.user.path().join("agent.yaml");
    fs::write(
        &script,
        "- hook: {event: UserPromptSubmit, prompt: \"tidy up\"}\n- hook: {event: Notification, message: \"Claude needs your permission to use Bash\"}\n- sleep_ms: 600000\n",
    )
    .unwrap();
    let agent = Path::new(env!("CARGO_BIN_EXE_foundryd")).with_file_name("foundry-fake-agent");
    assert!(
        agent.exists(),
        "run `cargo test --workspace` to build the fake agent"
    );
    let claude = bin.join("claude");
    fs::write(
        &claude,
        format!(
            "#!/bin/sh\nexec {} --script {} \"$@\"\n",
            agent.display(),
            script.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();
    fixture.path_first = Some(bin);
    let project = fixture.project();
    fixture.seed(|settings| settings.projects.push(project.clone()));
    fixture.start();
    let workspace = fixture.workspace(&project);

    // The hook fires after the start, so the start bounds it from before.
    let started = Instant::now();
    let (status, body) = fixture.call(
        "POST",
        &format!("/api/workspaces/{workspace}/sessions"),
        Some(serde_json::json!({"model": "opus"})),
    );
    assert_eq!(status, 201, "{body}; {}", fixture.log());
    let session = id_of(&body);
    let item = wait_for("a waiting-for-you item", || {
        attention(&fixture)
            .into_iter()
            .find(|item| item["kind"] == "session_waiting")
    });
    let took = started.elapsed();
    assert!(took < Duration::from_secs(5), "listed after {took:?}");
    assert_eq!(item["id"], format!("session_waiting:{session}"));
    assert!(
        item["what"].as_str().unwrap().contains("waiting for you"),
        "{item}"
    );
}

/// Makes `claude` on the daemon's `PATH` the fake agent acting out `script`, and gives the
/// daemon a gateway, so a session can start.
fn fake_claude(fixture: &mut Fixture, script: &str) {
    FileSecrets::new(fixture.home.path().join("secrets.json"))
        .set("gateway", "sk-test-restart-0123456789")
        .unwrap();
    fixture.gateway_url = Some("http://gw.invalid:8317".into());
    let bin = fixture.user.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    let steps = fixture.user.path().join("agent.yaml");
    fs::write(&steps, script).unwrap();
    let agent = Path::new(env!("CARGO_BIN_EXE_foundryd")).with_file_name("foundry-fake-agent");
    assert!(
        agent.exists(),
        "run `cargo test --workspace` to build the fake agent"
    );
    let claude = bin.join("claude");
    fs::write(
        &claude,
        format!(
            "#!/bin/sh\nexec {} --script {} \"$@\"\n",
            agent.display(),
            steps.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();
    fixture.path_first = Some(bin);
}

/// Starts a session in a new workspace of a new project, and gives its id.
fn started_session(fixture: &mut Fixture) -> String {
    let project = fixture.project();
    fixture.seed(|settings| settings.projects.push(project.clone()));
    fixture.start();
    let workspace = fixture.workspace(&project);
    session_in(fixture, &workspace)
}

/// Starts a session in `workspace`, and gives its id.
fn session_in(fixture: &Fixture, workspace: &str) -> String {
    let (status, body) = fixture.call(
        "POST",
        &format!("/api/workspaces/{workspace}/sessions"),
        Some(serde_json::json!({"model": "opus"})),
    );
    assert_eq!(status, 201, "{body}; {}", fixture.log());
    id_of(&body)
}

/// Waits for session `id`'s record to be in one of `states`, and gives it.
fn wait_for_session(fixture: &Fixture, id: &str, states: &[SessionState]) -> Record<Session> {
    let found = || {
        fixture
            .state()?
            .into_iter()
            .find_map(|record| match record {
                AnyRecord::Session(r) if r.body.id.to_string() == id => Some(r),
                _ => None,
            })
    };
    let end = Instant::now() + WAIT;
    loop {
        let record = found();
        if let Some(record) = record.as_ref().filter(|r| states.contains(&r.body.state)) {
            return record.clone();
        }
        assert!(
            Instant::now() < end,
            "session {id} is not {states:?} but {:?}; {}",
            record.map(|r| r.body.state),
            fixture.log()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Waits for this machine's sample written after `version` that counts no session.
fn wait_for_no_sessions_after(fixture: &Fixture, version: u64) {
    wait_for("a newer machine sample with no session", || {
        fixture
            .state()?
            .into_iter()
            .find_map(|record| match record {
                AnyRecord::MachineSample(s) if s.version > version && s.body.sessions == 0 => {
                    Some(())
                }
                _ => None,
            })
    });
}

/// The status a `UserPromptSubmit` hook for `session` gets with the bearer `token`.
fn hook_status(fixture: &Fixture, session: &str, token: &str) -> u16 {
    let url = format!("http://127.0.0.1:{}/hooks/{session}", fixture.port);
    Fixture::agent()
        .post(&url)
        .header("Authorization", format!("Bearer {token}"))
        .send_json(serde_json::json!({"hook_event_name": "UserPromptSubmit"}))
        .unwrap()
        .status()
        .as_u16()
}

/// Closes `terminal`, then waits for `session` to end and for a newer sample to count no
/// session.
fn close_and_wait_for_the_end(fixture: &Fixture, session: &str, terminal: TerminalId) {
    let (status, body) = fixture.call("POST", &format!("/api/terminals/{terminal}/close"), None);
    assert_eq!(status, 204, "{body}");
    let ended = wait_for_session(
        fixture,
        session,
        &[SessionState::Finished, SessionState::Failed],
    );
    wait_for_no_sessions_after(fixture, ended.version);
}

#[test]
fn a_session_keeps_reporting_after_the_daemon_restarts() {
    let mut fixture = Fixture::new();
    fake_claude(
        &mut fixture,
        "- hook: {event: SessionStart}\n- hook: {event: UserPromptSubmit, prompt: \"tidy up\"}\n- sleep_ms: 8000\n- hook: {event: Stop}\n- sleep_ms: 600000\n",
    );
    let session = started_session(&mut fixture);
    let working = wait_for_session(&fixture, &session, &[SessionState::Working]);
    let curl = fixture
        .home
        .path()
        .join("sessions")
        .join(format!("{session}.curl"));
    let token = claude::curl_token(&curl).unwrap();

    let port = fixture.port;
    assert_eq!(fixture.stop(), Some(0));
    fixture.start();
    assert_eq!(fixture.port, port, "the daemon came back on another port");

    let idle = wait_for_session(&fixture, &session, &[SessionState::Idle]);
    assert_eq!(idle.body.terminal, working.body.terminal);

    let wrong = "0123456789abcdef0123456789abcdef";
    assert_eq!(hook_status(&fixture, &session, wrong), 403, "a wrong token");

    close_and_wait_for_the_end(&fixture, &session, idle.body.terminal);
    assert!(!fixture.log().contains(&token), "the token reached the log");
}

#[test]
fn two_sessions_taken_up_after_a_restart_each_keep_their_own_hook_token() {
    let mut fixture = Fixture::new();
    fake_claude(
        &mut fixture,
        "- hook: {event: SessionStart}\n- hook: {event: UserPromptSubmit, prompt: \"tidy up\"}\n- sleep_ms: 8000\n- hook: {event: Stop}\n- sleep_ms: 600000\n",
    );
    let project = fixture.project();
    fixture.seed(|settings| settings.projects.push(project.clone()));
    fixture.start();
    let workspace = fixture.workspace(&project);
    let sessions = [
        session_in(&fixture, &workspace),
        session_in(&fixture, &workspace),
    ];
    let tokens = sessions.each_ref().map(|session| {
        wait_for_session(&fixture, session, &[SessionState::Working]);
        let curl = fixture
            .home
            .path()
            .join("sessions")
            .join(format!("{session}.curl"));
        claude::curl_token(&curl).unwrap()
    });

    let port = fixture.port;
    assert_eq!(fixture.stop(), Some(0));
    fixture.start();
    assert_eq!(fixture.port, port, "the daemon came back on another port");

    let idle = sessions
        .each_ref()
        .map(|session| wait_for_session(&fixture, session, &[SessionState::Idle]));
    for (mine, other) in [(0, 1), (1, 0)] {
        assert_eq!(
            hook_status(&fixture, &sessions[mine], &tokens[other]),
            403,
            "session {mine} with session {other}'s token"
        );
        assert_eq!(
            hook_status(&fixture, &sessions[mine], &tokens[mine]),
            204,
            "session {mine} with its own token"
        );
    }

    for record in &idle {
        let terminal = record.body.terminal;
        let (status, body) =
            fixture.call("POST", &format!("/api/terminals/{terminal}/close"), None);
        assert_eq!(status, 204, "{body}");
    }
    let ended = sessions.each_ref().map(|session| {
        wait_for_session(
            &fixture,
            session,
            &[SessionState::Finished, SessionState::Failed],
        )
        .version
    });
    wait_for_no_sessions_after(&fixture, ended.into_iter().max().unwrap());
}

#[test]
fn a_hook_posted_while_the_daemon_restarts_reaches_it_once_it_is_back() {
    let mut fixture = Fixture::new();
    fake_claude(
        &mut fixture,
        "- hook: {event: SessionStart}\n- hook: {event: UserPromptSubmit, prompt: \"tidy up\"}\n- sleep_ms: 3000\n- hook: {event: Stop}\n- sleep_ms: 600000\n",
    );
    let session = started_session(&mut fixture);
    wait_for_session(&fixture, &session, &[SessionState::Working]);

    let port = fixture.port;
    assert_eq!(fixture.stop(), Some(0));
    // The agent posts Stop 3 seconds after the prompt, while nothing listens.
    std::thread::sleep(Duration::from_secs(4));
    fixture.start();
    assert_eq!(fixture.port, port, "the daemon came back on another port");

    let idle = wait_for_session(&fixture, &session, &[SessionState::Idle]);
    close_and_wait_for_the_end(&fixture, &session, idle.body.terminal);
}

#[test]
fn a_session_whose_agent_ended_while_the_daemon_was_down_is_ended_at_start() {
    let mut fixture = Fixture::new();
    fake_claude(
        &mut fixture,
        "- hook: {event: SessionStart}\n- hook: {event: UserPromptSubmit, prompt: \"tidy up\"}\n- sleep_ms: 3000\n",
    );
    let session = started_session(&mut fixture);
    wait_for_session(&fixture, &session, &[SessionState::Working]);

    assert_eq!(fixture.stop(), Some(0));
    std::thread::sleep(Duration::from_secs(5));
    fixture.start();

    let ended = wait_for_session(
        &fixture,
        &session,
        &[SessionState::Finished, SessionState::Failed],
    );
    // The state is the one the terminal's exit code gives.
    let code = fixture
        .state()
        .unwrap()
        .into_iter()
        .find_map(|record| match record {
            AnyRecord::Terminal(r) if r.body.id == ended.body.terminal => Some(r.body.exit_code),
            _ => None,
        })
        .unwrap_or(None);
    let wanted = if code == Some(0) {
        SessionState::Finished
    } else {
        SessionState::Failed
    };
    assert_eq!(ended.body.state, wanted, "exit code {code:?}");
    wait_for_no_sessions_after(&fixture, ended.version);
    let dir = fixture.home.path().join("sessions");
    for file in [format!("{session}.json"), format!("{session}.curl")] {
        assert!(!dir.join(&file).exists(), "{file} is still there");
    }
}

#[test]
fn a_session_whose_curl_config_lost_its_token_is_still_followed_to_its_end() {
    let mut fixture = Fixture::new();
    fake_claude(
        &mut fixture,
        "- hook: {event: SessionStart}\n- hook: {event: UserPromptSubmit, prompt: \"tidy up\"}\n- sleep_ms: 600000\n",
    );
    let session = started_session(&mut fixture);
    let working = wait_for_session(&fixture, &session, &[SessionState::Working]);
    let curl = fixture
        .home
        .path()
        .join("sessions")
        .join(format!("{session}.curl"));
    let token = claude::curl_token(&curl).unwrap();

    assert_eq!(fixture.stop(), Some(0));
    fs::write(&curl, "header = \"Content-Type: application/json\"\n").unwrap();
    fixture.start();

    // Read before a hook is refused, which logs a warning naming the session too.
    let log = fixture.log();
    assert!(
        log.lines()
            .any(|line| line.contains("holds no token") && line.contains(&session)),
        "no warning names the session; {log}"
    );
    assert_eq!(
        hook_status(&fixture, &session, &token),
        403,
        "the old token"
    );
    assert!(!log.contains(&token), "the token reached the log");
    close_and_wait_for_the_end(&fixture, &session, working.body.terminal);
}

#[test]
fn a_daemon_with_no_gateway_url_or_no_management_key_lists_no_gateway_item_and_one_with_a_key_does()
{
    let mut fixture = Fixture::new();
    fixture.gateway_url = Some("http://gw.invalid:8317".into());
    fixture.start();
    let until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < until {
        let items = attention(&fixture);
        assert!(
            items.iter().all(|item| item["kind"] != "gateway_unhealthy"),
            "{items:?}"
        );
        std::thread::sleep(Duration::from_millis(200));
    }

    let mut fixture = Fixture::new();
    FileSecrets::new(fixture.home.path().join("secrets.json"))
        .set("gateway-management", "mgmt-test-stored-0123456789")
        .unwrap();
    fixture.gateway_url = Some("http://gw.invalid:8317".into());
    fixture.start();
    let item = wait_for("a gateway item", || {
        attention(&fixture)
            .into_iter()
            .find(|item| item["kind"] == "gateway_unhealthy")
    });
    let what = item["what"].as_str().unwrap();
    assert!(what.contains("does not answer"), "{what}");
    assert!(!what.contains("mgmt-test-stored"), "{what}");

    let mut fixture = Fixture::new();
    fixture.start();
    let until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < until {
        let items = attention(&fixture);
        assert!(
            items.iter().all(|item| item["kind"] != "gateway_unhealthy"),
            "{items:?}"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

mod optional_gateway {
    use super::*;

    pub(super) const SAID_ON_STDERR: &str = "acct-on-stderr-5521";

    pub(super) fn own_login(fixture: &mut Fixture, logged_in: bool) -> PathBuf {
        let bin = fixture.user.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        let seen = fixture.user.path().join("claude.env");
        let checked = fixture.user.path().join("auth.env");
        let script = bin.join("claude");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\n{ANSWERS_VERSION}if [ \"$*\" = 'auth status --json' ]; then echo \"${{ANTHROPIC_BASE_URL-unset}}\" > {}; echo {SAID_ON_STDERR} >&2; printf '{{\"loggedIn\": {logged_in}}}'; [ {logged_in} = true ]; exit $?; fi\nprintf '%s\\n%s\\n' \"${{ANTHROPIC_BASE_URL-unset}}\" \"${{ANTHROPIC_AUTH_TOKEN-unset}}\" > {}\nexec sleep {SLEEP_CLAUDE}\n",
                checked.display(),
                seen.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        fixture.path_first = Some(bin);
        seen
    }

    #[test]
    fn with_no_gateway_url_the_daemons_own_anthropic_variables_reach_the_session_unchanged() {
        let mut fixture = Fixture::new();
        fixture.env = vec![
            ("ANTHROPIC_BASE_URL", "http://own.invalid:4242".to_owned()),
            (
                "ANTHROPIC_AUTH_TOKEN",
                "own-token-from-the-service".to_owned(),
            ),
        ];
        let seen = own_login(&mut fixture, true);
        let project = fixture.project();
        fixture.seed(|settings| settings.projects.push(project.clone()));
        fixture.start();
        let workspace = fixture.workspace(&project);

        let (status, body) = fixture.call(
            "POST",
            &format!("/api/workspaces/{workspace}/sessions"),
            Some(serde_json::json!({"model": "opus"})),
        );
        assert!(
            (200..300).contains(&status),
            "{status}: {body}; {}",
            fixture.log()
        );

        let lines = wait_for("the fake claude to write what it saw", || {
            let text = fs::read_to_string(&seen).ok()?;
            let lines: Vec<String> = text.lines().map(str::to_owned).collect();
            (lines.len() == 2).then_some(lines)
        });
        assert_eq!(
            lines,
            ["http://own.invalid:4242", "own-token-from-the-service"]
        );
        let checked = fs::read_to_string(fixture.user.path().join("auth.env")).unwrap();
        assert_eq!(checked.trim(), "http://own.invalid:4242");
        assert!(!fixture.log().contains(SAID_ON_STDERR), "{}", fixture.log());
        assert!(
            fixture.log().contains(
                "sessions run on Claude Code's own login: FOUNDRY_GATEWAY_URL is not set"
            ),
            "{}",
            fixture.log()
        );
    }

    #[test]
    fn with_no_gateway_url_and_none_in_its_environment_a_session_gets_neither_variable() {
        let mut fixture = Fixture::new();
        let seen = own_login(&mut fixture, true);
        let project = fixture.project();
        fixture.seed(|settings| settings.projects.push(project.clone()));
        fixture.start();
        let workspace = fixture.workspace(&project);

        let (status, body) = fixture.call(
            "POST",
            &format!("/api/workspaces/{workspace}/sessions"),
            Some(serde_json::json!({"model": "opus"})),
        );
        assert!(
            (200..300).contains(&status),
            "{status}: {body}; {}",
            fixture.log()
        );

        let lines = wait_for("the fake claude to write what it saw", || {
            let text = fs::read_to_string(&seen).ok()?;
            let lines: Vec<String> = text.lines().map(str::to_owned).collect();
            (lines.len() == 2).then_some(lines)
        });
        assert_eq!(lines, ["unset", "unset"]);
    }
}

mod claude_logged_out {
    use super::optional_gateway::own_login;
    use super::*;

    const NOT_LOGGED_IN: &str = "Claude Code's default login on this machine, the one `claude auth login` makes for the user foundryd runs as, is not logged in";

    #[test]
    fn a_daemon_with_no_gateway_url_and_a_logged_out_claude_lists_claude_logged_out() {
        let mut fixture = Fixture::new();
        own_login(&mut fixture, false);
        fixture.start();

        let item = wait_for("a claude_logged_out item", || {
            attention(&fixture)
                .into_iter()
                .find(|item| item["kind"] == "claude_logged_out")
        });

        assert_eq!(item["what"], NOT_LOGGED_IN, "{item}");
        assert_eq!(
            item["id"],
            format!("claude_logged_out:{}", item["machine"].as_str().unwrap())
        );
        assert_eq!(item["retryable"], false, "{item}");
        let items = attention(&fixture);
        assert_eq!(
            items
                .iter()
                .filter(|item| item["kind"] == "claude_logged_out")
                .count(),
            1,
            "{items:?}"
        );
    }

    #[test]
    fn a_daemon_signed_in_to_an_account_claude_does_not_name_says_so_in_its_held_record() {
        let mut fixture = Fixture::new();
        own_login(&mut fixture, true);
        fixture.start();

        let me = wait_for("this machine's id", || {
            fixture
                .state()?
                .into_iter()
                .find_map(|record| match record {
                    AnyRecord::MachineSample(sample) => Some(sample.owner),
                    _ => None,
                })
        });
        wait_for("a held record with claude_unnamed", || {
            Store::open(fixture.home.path().join("store.sqlite"))
                .ok()?
                .held(me)
                .ok()??
                .claude_unnamed
                .then_some(())
        });
    }

    #[test]
    fn a_daemon_with_a_gateway_url_never_checks_the_login_and_lists_no_such_item() {
        let mut fixture = Fixture::new();
        fixture.gateway_url = Some("http://gw.invalid:8317".into());
        own_login(&mut fixture, false);
        fixture.start();

        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            let items = attention(&fixture);
            assert!(
                items.iter().all(|item| item["kind"] != "claude_logged_out"),
                "{items:?}"
            );
            std::thread::sleep(Duration::from_millis(200));
        }
        assert!(!fixture.user.path().join("auth.env").exists());
    }

    #[test]
    fn a_session_start_whose_check_passes_clears_the_item_before_the_next_timed_check() {
        let mut fixture = Fixture::new();
        own_login(&mut fixture, false);
        let project = fixture.project();
        fixture.seed(|settings| settings.projects.push(project.clone()));
        fixture.start();
        let workspace = fixture.workspace(&project);
        wait_for("a claude_logged_out item", || {
            attention(&fixture)
                .into_iter()
                .find(|item| item["kind"] == "claude_logged_out")
        });

        own_login(&mut fixture, true);
        let (status, body) = fixture.call(
            "POST",
            &format!("/api/workspaces/{workspace}/sessions"),
            Some(serde_json::json!({"model": "opus"})),
        );

        assert!(
            (200..300).contains(&status),
            "{status}: {body}; {}",
            fixture.log()
        );
        wait_for("the claude_logged_out item to clear", || {
            attention(&fixture)
                .iter()
                .all(|item| item["kind"] != "claude_logged_out")
                .then_some(())
        });
    }
}

mod personas {
    use foundry_proto::factory::{AccountStatus, Plan, Provider};

    use super::*;

    struct Persona {
        email: &'static str,
        org: &'static str,
        status: serde_json::Value,
        plan: Plan,
    }

    fn pa() -> Persona {
        let org = "5b0c1e7a-2f4d-4c8e-9a61-0d3b7e2f9c14";
        Persona {
            email: "pa@example.com",
            org,
            status: serde_json::json!({
                "loggedIn": true,
                "authMethod": "claude.ai",
                "email": "pa@example.com",
                "orgId": org,
                "subscriptionType": "max",
            }),
            plan: Plan {
                subscription: Some("max".to_owned()),
                tier: None,
            },
        }
    }

    fn pb() -> Persona {
        let org = "c3a9f2d8-71e4-4b5a-8f06-e19d4a7b3c52";
        Persona {
            email: "pb@example.com",
            org,
            status: serde_json::json!({
                "loggedIn": true,
                "authMethod": "console",
                "email": "pb@example.com",
                "orgId": org,
            }),
            plan: Plan::default(),
        }
    }

    impl Persona {
        fn identity(&self) -> String {
            format!("{}/{}", self.org, self.email)
        }

        fn fixture(&self) -> Fixture {
            let mut fixture = Fixture::new();
            let tools = fixture.user.path().join("bin");
            fs::create_dir_all(&tools).unwrap();
            let script = fixture.user.path().join("persona.yaml");
            fs::write(
                &script,
                format!(
                    "login: {}\nsteps:\n- hook: {{event: SessionStart}}\n- wait_prompt\n- sleep_ms: 1500\n- stop: {{last_assistant_message: \"done\"}}\n- wait_input\n",
                    self.status
                ),
            )
            .unwrap();
            let agent =
                Path::new(env!("CARGO_BIN_EXE_foundryd")).with_file_name("foundry-fake-agent");
            assert!(
                agent.exists(),
                "run `cargo test --workspace` to build the fake agent"
            );
            let claude = tools.join("claude");
            fs::write(
                &claude,
                format!(
                    "#!/bin/sh\nexec {} --script {} \"$@\"\n",
                    agent.display(),
                    script.display()
                ),
            )
            .unwrap();
            fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();
            fixture.path_first = Some(tools);
            assert!(fixture.gateway_url.is_none());
            assert!(!fixture.home.path().join("secrets.json").exists());
            assert!(!fixture.user.path().join(".claude").exists());
            fixture
        }

        fn walk(&self) {
            let mut fixture = self.fixture();
            let project = fixture.project();
            fixture.seed(|settings| settings.projects.push(project.clone()));
            fixture.start();
            let me = wait_for("a machine sample", || {
                fixture
                    .state()?
                    .into_iter()
                    .find_map(|record| match record {
                        AnyRecord::MachineSample(sample) => Some(sample.owner),
                        _ => None,
                    })
            });

            let logged_out = wait_for("a claude_logged_out item", || {
                items_naming_their_next_step(&fixture)
                    .into_iter()
                    .find(|item| item["kind"] == "claude_logged_out")
            });
            assert!(
                logged_out["todo"]
                    .as_str()
                    .unwrap()
                    .contains("claude auth login"),
                "{logged_out}"
            );
            let items = items_naming_their_next_step(&fixture);
            assert!(
                items.iter().all(|item| item["kind"] != "gateway_unhealthy"),
                "{items:?}"
            );

            let (status, body) = fixture.call(
                "POST",
                &format!("/api/machines/{me}/accounts/sign-in"),
                Some(serde_json::json!({"provider": "claude"})),
            );
            assert_eq!(status, 200, "{body}; {}", fixture.log());
            let started: serde_json::Value = serde_json::from_str(&body).unwrap();
            let sign_in = started["sign_in"].as_str().unwrap().to_owned();
            let outcome = wait_for("the sign-in to end", || {
                let (status, body) = fixture.call(
                    "POST",
                    &format!("/api/machines/{me}/accounts/sign-in/{sign_in}"),
                    None,
                );
                assert_eq!(status, 200, "{body}");
                let outcome: serde_json::Value = serde_json::from_str(&body).unwrap();
                (outcome["state"] != "pending").then_some(outcome)
            });
            if outcome["state"] == "failed" {
                assert!(
                    !outcome["reason"].as_str().unwrap_or_default().is_empty(),
                    "{outcome}"
                );
            }
            assert_eq!(
                outcome,
                serde_json::json!({
                    "state": "signed_in",
                    "email": self.email,
                    "plan": self.plan,
                }),
                "{}",
                fixture.log()
            );
            let account = wait_for("the account record", || {
                Store::open(fixture.home.path().join("store.sqlite"))
                    .ok()?
                    .accounts()
                    .ok()?
                    .into_iter()
                    .find(|account| account.identity.as_str() == self.identity())
            });
            assert_eq!(account.owner, me);
            assert_eq!(account.provider, Provider::Claude);
            assert_eq!(account.email, self.email);
            assert_eq!(account.status, AccountStatus::Ready);
            assert_eq!(account.plan, self.plan);
            assert!(Path::new(&account.directory).starts_with(fixture.home.path()));
            items_naming_their_next_step(&fixture);

            let (status, body) = fixture.call(
                "POST",
                "/api/projects",
                Some(serde_json::json!({"name": "r", "repo": "https://github.com/o/r"})),
            );
            assert_eq!(status, 201, "{body}");
            items_naming_their_next_step(&fixture);

            let workspace = fixture.workspace(&project);
            let (status, body) = fixture.call(
                "POST",
                &format!("/api/workspaces/{workspace}/sessions"),
                Some(serde_json::json!({
                    "model": "opus",
                    "prompt": "say hello",
                    "account": self.identity(),
                })),
            );
            assert_eq!(status, 201, "{body}; {}", fixture.log());
            let session = id_of(&body);
            let working = wait_for_session(&fixture, &session, &[SessionState::Working]);
            let idle = wait_for_session(&fixture, &session, &[SessionState::Idle]);
            assert!(idle.version > working.version);
            assert_eq!(
                idle.body
                    .account
                    .map(|account| account.identity.to_string()),
                Some(self.identity())
            );
            items_naming_their_next_step(&fixture);

            let held = || {
                Store::open(fixture.home.path().join("store.sqlite"))
                    .ok()?
                    .held(me)
                    .ok()?
            };
            assert!(!wait_for("this machine's held record", held).skill);
            let hub = fixture.user.path().join(".claude/skills/factory-build");
            fs::create_dir_all(&hub).unwrap();
            fs::write(
                hub.join("SKILL.md"),
                "---\nname: factory-build\ndescription: A stub of the factory's build skill\n---\nstub\n",
            )
            .unwrap();
            let end = Instant::now() + Duration::from_secs(15);
            while !held().is_some_and(|held| held.skill) {
                assert!(
                    Instant::now() < end,
                    "the held record still reads skill: false; {}",
                    fixture.log()
                );
                std::thread::sleep(Duration::from_millis(100));
            }
            items_naming_their_next_step(&fixture);
        }
    }

    fn items_naming_their_next_step(fixture: &Fixture) -> Vec<serde_json::Value> {
        let items = attention(fixture);
        for item in &items {
            assert!(
                item["todo"]
                    .as_str()
                    .is_some_and(|todo| !todo.trim().is_empty()),
                "an item names no next step: {item}"
            );
        }
        items
    }

    #[test]
    fn a_pa_persona_on_a_claude_subscription_walks_from_sign_in_to_a_skills_hub() {
        pa().walk();
    }

    #[test]
    fn a_pb_persona_on_a_claude_console_login_walks_from_sign_in_to_a_skills_hub() {
        pb().walk();
    }
}

struct LoopbackRequest<'a> {
    method: &'a str,
    path: &'a str,
    host: &'a str,
    origin: Option<&'a str>,
    json: Option<&'a str>,
}

impl LoopbackRequest<'_> {
    fn answer_unless_reset(&self, port: u16, limit: Duration) -> Option<(u16, String)> {
        use std::io::{ErrorKind, Read as _, Write as _};
        let route = format!("{} {}", self.method, self.path);
        let failed = |doing: &str, error: std::io::Error| -> ! {
            match error.kind() {
                ErrorKind::WouldBlock | ErrorKind::TimedOut => {
                    panic!("{route}: {doing} stalled for {limit:?}")
                }
                _ => panic!("{route}: {doing} failed: {error}"),
            }
        };
        let origin = self
            .origin
            .map_or_else(String::new, |o| format!("Origin: {o}\r\n"));
        let content_type = self
            .json
            .map_or("", |_| "Content-Type: application/json\r\n");
        let body = self.json.unwrap_or_default();
        let request = format!(
            "{route} HTTP/1.1\r\nHost: {}\r\n{origin}Connection: close\r\n\
             {content_type}Content-Length: {}\r\n\r\n{body}",
            self.host,
            body.len()
        );
        let mut stream = std::net::TcpStream::connect_timeout(&(HERE, port).into(), limit)
            .unwrap_or_else(|e| failed("connecting", e));
        stream.set_read_timeout(Some(limit)).unwrap();
        stream.set_write_timeout(Some(limit)).unwrap();
        stream
            .write_all(request.as_bytes())
            .unwrap_or_else(|e| failed("sending the request", e));
        let mut response = String::new();
        match stream.read_to_string(&mut response) {
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::ConnectionReset => return None,
            Err(e) => failed("reading the answer", e),
        }
        let status = response
            .split(' ')
            .nth(1)
            .and_then(|status| status.parse().ok())
            .unwrap_or_else(|| panic!("{route}: no status in the answer {response:?}"));
        Some((status, response))
    }
}

mod loopback_requests {
    use super::*;

    fn ask_a_listener_that_never_answers(json: &str) {
        let listener = TcpListener::bind((HERE, 0)).unwrap();
        LoopbackRequest {
            method: "POST",
            path: "/api/stalled",
            host: "127.0.0.1",
            origin: None,
            json: Some(json),
        }
        .answer_unless_reset(
            listener.local_addr().unwrap().port(),
            Duration::from_millis(100),
        );
    }

    #[test]
    #[should_panic(expected = "POST /api/stalled: reading the answer stalled for 100ms")]
    fn a_stalled_answer_fails_naming_the_route() {
        ask_a_listener_that_never_answers("");
    }

    #[test]
    #[should_panic(expected = "POST /api/stalled: sending the request stalled for 100ms")]
    fn a_stalled_send_fails_naming_the_route() {
        ask_a_listener_that_never_answers(&"x".repeat(64 << 20));
    }
}

#[test]
fn the_attention_routes_refuse_a_request_from_another_site() {
    let mut fixture = Fixture::new();
    fixture.start();
    let here = format!("127.0.0.1:{}", fixture.port);
    let ask = |method: &str, path: &str, origin: Option<&str>| {
        fixture.ask(method, path, &here, origin, None).0
    };
    let foreign = Some("http://evil.example");
    assert_eq!(ask("GET", "/api/attention", None), 200);
    assert_eq!(ask("GET", "/api/attention", foreign), 403);
    assert_eq!(ask("POST", "/api/attention/x/dismiss", foreign), 403);
}

#[test]
fn the_project_routes_refuse_a_request_from_another_site() {
    let mut fixture = Fixture::new();
    fixture.start();
    // As in the rename route's test: only a request the route serves sends a body.
    let ask = |path: &str, host: &str, origin: Option<&str>, body: &str| {
        fixture.ask("POST", path, host, origin, Some(body)).0
    };
    let here = format!("127.0.0.1:{}", fixture.port);
    let foreign = Some("http://evil.example");
    // Served here: a project with no name is refused by the route itself.
    let nameless = r#"{"name": "", "repo": ""}"#;
    assert_eq!(ask("/api/projects", &here, None, nameless), 422);
    assert_eq!(ask("/api/projects", &here, foreign, ""), 403);
    assert_eq!(ask("/api/projects", "evil.example", None, ""), 403);
    let remove = format!("/api/projects/{}/remove", ProjectId::random());
    assert_eq!(ask(&remove, &here, foreign, ""), 403);
    assert_eq!(ask(&remove, "evil.example", None, ""), 403);
}

#[test]
fn the_schedule_routes_refuse_a_request_from_another_site() {
    let mut fixture = Fixture::new();
    fixture.start();
    // As in the project routes' test: only a request the route serves sends a body.
    let ask = |method: &str, path: &str, host: &str, origin: Option<&str>, body: &str| {
        fixture.ask(method, path, host, origin, Some(body)).0
    };
    let here = format!("127.0.0.1:{}", fixture.port);
    let foreign = Some("http://evil.example");
    assert_eq!(ask("GET", "/api/schedules", &here, None, ""), 200);
    assert_eq!(ask("GET", "/api/schedules", &here, foreign, ""), 403);
    // Served here: a schedule for a project this machine does not hold is refused by the route.
    let create = format!(
        r#"{{"project": "{}", "name": "nightly", "model": "sonnet", "prompt": "go",
            "when": {{"every": "day", "hour": 9, "minute": 0}}, "zone": "Australia/Brisbane"}}"#,
        ProjectId::random()
    );
    assert_eq!(ask("POST", "/api/schedules", &here, None, &create), 422);
    assert_eq!(ask("POST", "/api/schedules", &here, foreign, ""), 403);
    assert_eq!(ask("POST", "/api/schedules", "evil.example", None, ""), 403);
    let id = "00000000-0000-0000-0000-000000000001";
    for path in [
        format!("/api/schedules/{id}/pause"),
        format!("/api/schedules/{id}/remove"),
    ] {
        assert_eq!(ask("POST", &path, &here, foreign, ""), 403, "{path}");
        assert_eq!(ask("POST", &path, "evil.example", None, ""), 403, "{path}");
    }
}

#[test]
fn the_skill_routes_refuse_a_request_from_another_site() {
    let mut fixture = Fixture::new();
    fixture.start();
    let ask = |path: &str, host: &str, origin: Option<&str>| {
        fixture.ask("POST", path, host, origin, None).0
    };
    let remove = "/api/skills/00000000-0000-0000-0000-000000000001/remove";
    let here = format!("127.0.0.1:{}", fixture.port);
    assert_eq!(ask(remove, &here, Some("http://evil.example")), 403);
    assert_eq!(ask(remove, "evil.example", None), 403);
    for path in [remove, "/api/skills", "/api/skills/bundle"] {
        assert_eq!(ask(path, &here, None), 404, "{path}");
    }
    assert!(!fixture.home.path().join("skills").exists());
}

#[test]
fn the_lesson_routes_refuse_a_request_from_another_site() {
    let mut fixture = Fixture::new();
    fixture.start();
    let ask = |method: &str, path: &str, host: &str, origin: Option<&str>, body: &str| {
        fixture.ask(method, path, host, origin, Some(body)).0
    };
    let here = format!("127.0.0.1:{}", fixture.port);
    let foreign = Some("http://evil.example");
    let remove = "/api/lessons/00000000-0000-0000-0000-000000000001/remove";
    let asks = [("GET", "/api/lessons", ""), ("POST", remove, "")];
    for (method, path, _) in asks {
        assert_eq!(ask(method, path, &here, foreign, ""), 403, "{path}");
        assert_eq!(ask(method, path, "evil.example", None, ""), 403, "{path}");
    }
    let served: Vec<u16> = asks
        .iter()
        .map(|(method, path, body)| ask(method, path, &here, None, body))
        .collect();
    assert_eq!(served, [200, 404]);
}

fn share(port: u16, host: &str, headers: &str, expect: bool) -> (u16, bool, String) {
    use std::io::Write as _;
    let boundary = "----foundry-daemon-share";
    let body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"text\"\r\n\r\nfix it\r\n--{boundary}--\r\n"
    );
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    let expect_header = if expect {
        "Expect: 100-continue\r\n"
    } else {
        ""
    };
    let mut request = format!(
        "POST /share HTTP/1.1\r\nHost: {host}\r\n{headers}Connection: close\r\n{expect_header}\
         Content-Type: multipart/form-data; boundary={boundary}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    if !expect {
        request.push_str(&body);
    }
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = std::io::BufReader::new(stream.try_clone().unwrap());
    let mut head = answer_head(&mut answer);
    let continued = head.starts_with("HTTP/1.1 100 ");
    if expect && continued {
        stream.write_all(body.as_bytes()).unwrap();
        head = answer_head(&mut answer);
    }
    (
        head.split(' ').nth(1).unwrap().parse().unwrap(),
        continued,
        head,
    )
}

fn answer_head(answer: &mut impl std::io::BufRead) -> String {
    let mut head = String::new();
    loop {
        let mut line = String::new();
        answer.read_line(&mut line).unwrap();
        if line.trim_end().is_empty() {
            return head;
        }
        head.push_str(&line);
    }
}

fn shares_kept(home: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(home.join("shares")) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn the_share_routes_take_a_share_sheet_and_refuse_a_request_from_another_site() {
    use std::io::{Read as _, Write as _};
    let mut fixture = Fixture::new();
    fixture.start();
    let here = format!("127.0.0.1:{}", fixture.port);

    for expect in [true, false] {
        for headers in [
            String::new(),
            "Origin: null\r\nSec-Fetch-Site: none\r\n".to_owned(),
            format!("Origin: http://{here}\r\n"),
        ] {
            let (status, continued, head) = share(fixture.port, &here, &headers, expect);
            assert_eq!((status, continued), (303, expect), "{headers:?} {head}");
        }
    }
    let kept = shares_kept(fixture.home.path());
    assert_eq!(kept.len(), 6, "{kept:?}");

    for (host, headers) in [
        (here.as_str(), "Origin: http://evil.example\r\n"),
        (
            here.as_str(),
            "Origin: null\r\nSec-Fetch-Site: cross-site\r\n",
        ),
        (here.as_str(), "Origin: null\r\n"),
        ("evil.example", ""),
        ("evil.example", "Origin: null\r\nSec-Fetch-Site: none\r\n"),
    ] {
        let (status, continued, head) = share(fixture.port, host, headers, true);
        assert_eq!(
            (status, continued),
            (403, false),
            "{host} {headers:?}: {head}"
        );
    }
    assert_eq!(shares_kept(fixture.home.path()), kept);

    let call = |method: &str, path: &str, host: &str, headers: &str| {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", fixture.port)).unwrap();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\n{headers}Connection: close\r\n\r\n"
        )
        .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response.split(' ').nth(1).unwrap().parse::<u16>().unwrap()
    };
    let share_sheet = "Origin: null\r\nSec-Fetch-Site: none\r\n";
    let read = format!("/api/shares/{}", kept[0]);
    let file = format!("{read}/files/0");
    assert_eq!(call("GET", &read, &here, ""), 200);
    assert_eq!(
        call("GET", &read, &here, "Origin: http://evil.example\r\n"),
        403
    );
    assert_eq!(call("GET", &read, &here, "Origin: null\r\n"), 403);
    assert_eq!(call("GET", &read, "evil.example", ""), 403);
    assert_eq!(
        call("GET", &file, &here, "Origin: http://evil.example\r\n"),
        403
    );
    assert_eq!(call("GET", &read, &here, share_sheet), 403);
    assert_eq!(call("GET", &file, &here, share_sheet), 403);
    assert_eq!(call("GET", "/share", &here, share_sheet), 403);
    assert_eq!(call("POST", &read, &here, share_sheet), 403);
}

#[test]
fn at_start_a_share_older_than_a_day_is_removed_and_the_rest_kept() {
    let mut fixture = Fixture::new();
    let shares = fixture.home.path().join("shares");
    let old = "11111111-1111-4111-8111-111111111111";
    let new = "22222222-2222-4222-8222-222222222222";
    for id in [old, new] {
        fs::create_dir_all(shares.join(id)).unwrap();
        fs::write(shares.join(id).join("share.json"), "{}").unwrap();
    }
    let day_ago = std::time::SystemTime::now() - Duration::from_secs(25 * 60 * 60);
    fs::File::open(shares.join(old))
        .unwrap()
        .set_modified(day_ago)
        .unwrap();

    fixture.start();
    assert_eq!(shares_kept(fixture.home.path()), vec![new.to_owned()]);
}

/// `GET /api/machines` once it answers 200: which machine is this one, and the list.
fn machines(fixture: &Fixture) -> (String, Vec<serde_json::Value>) {
    let (status, body) = fixture.call("GET", "/api/machines", None);
    assert_eq!(status, 200, "{body}");
    let json: serde_json::Value = serde_json::from_str(&body).unwrap();
    (
        json["me"].as_str().unwrap().to_owned(),
        json["machines"].as_array().unwrap().clone(),
    )
}

#[test]
fn a_daemon_lists_itself_under_its_tailscale_name_once_tailscale_answers_and_can_be_renamed() {
    let mut fixture = Fixture::new().with_tailscale_answering();
    fixture.start();

    // Its first look, when Tailscale first answers, waits for peers' copies: nothing is sent.
    let asked = fixture.user.path().join("tailscale-asked");
    wait_for("the daemon to ask what Tailscale calls it", || {
        fs::read_to_string(&asked)
            .ok()?
            .contains("status --self --json")
            .then_some(())
    });
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(machines(&fixture).1, Vec::<serde_json::Value>::new());

    let me = wait_for("this machine in the machine list", || {
        let (me, machines) = machines(&fixture);
        machines
            .iter()
            .any(|m| m["id"] == me.as_str() && m["name"] == "personal-mac")
            .then_some(me)
    });
    assert_eq!(machines(&fixture).1.len(), 1);

    let (status, body) = fixture.call(
        "POST",
        &format!("/api/machines/{me}/rename"),
        Some(serde_json::json!({"name": " Tom's desk "})),
    );
    assert_eq!(status, 204, "{body}");
    let (_, listed) = machines(&fixture);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["name"], "Tom's desk");
    assert_eq!(fixture.stop(), Some(0));

    // Its entry carries its own public key, so every other machine admits it.
    let keys = Keys::open(Arc::new(FileSecrets::new(
        fixture.home.path().join("secrets.json"),
    )))
    .unwrap();
    let store = Store::open(fixture.home.path().join("store.sqlite")).unwrap();
    let own = store
        .settings()
        .unwrap()
        .machines
        .into_iter()
        .find(|m| m.id.to_string() == me)
        .unwrap();
    assert_eq!(own.key, keys.public_key().to_hex());
}

#[test]
fn the_rename_route_refuses_a_request_from_another_site() {
    let mut fixture = Fixture::new();
    fixture.start();
    // A refused request is answered before its body is read, and a close with the body unread
    // can reset the link before the answer is read, so only the request served sends one.
    let ask = |path: &str, host: &str, origin: Option<&str>, body: &str| {
        fixture.ask("POST", path, host, origin, Some(body)).0
    };
    let here = format!("127.0.0.1:{}", fixture.port);
    let rename = format!("/api/machines/{}/rename", MachineId::random());
    // Served here: a machine the list does not hold is refused by the route itself.
    assert_eq!(ask(&rename, &here, None, r#"{"name": "desk"}"#), 404);
    assert_eq!(ask(&rename, &here, Some("http://evil.example"), ""), 403);
    assert_eq!(ask(&rename, "evil.example", None, ""), 403);
}

#[test]
fn the_limits_routes_refuse_a_request_from_another_site() {
    let mut fixture = Fixture::new();
    fixture.start();
    // As in the rename route's test: only a request the route serves sends a body.
    let ask = |path: &str, host: &str, origin: Option<&str>, body: &str| {
        fixture.ask("POST", path, host, origin, Some(body))
    };
    let here = format!("127.0.0.1:{}", fixture.port);
    let machine = MachineId::random();
    let limits = format!("/api/machines/{machine}/limits");
    let clear = format!("/api/machines/{machine}/limits/clear");
    let body = r#"{"max_sessions": 2, "max_load_per_core": 1, "min_free_disk_gb": 20}"#;
    // Served here: a machine the list does not hold is refused by the route itself, not as an
    // unrouted path.
    for (path, body) in [(&limits, body), (&clear, "")] {
        let (status, answer) = ask(path, &here, None, body);
        assert_eq!(status, 404, "{path}");
        assert!(answer.contains("machine list"), "{path}: {answer}");
    }
    for path in [&limits, &clear] {
        assert_eq!(
            ask(path, &here, Some("http://evil.example"), "").0,
            403,
            "{path}"
        );
        assert_eq!(ask(path, "evil.example", None, "").0, 403, "{path}");
    }
}

#[test]
fn the_machine_settings_routes_refuse_a_request_from_another_site_and_store_nothing() {
    let mut fixture = Fixture::new();
    fixture.start();
    // As in the rename route's test: only a request the route serves sends a body.
    let ask = |path: &str, host: &str, origin: Option<&str>, body: &str| {
        fixture.ask("POST", path, host, origin, Some(body))
    };
    let here = format!("127.0.0.1:{}", fixture.port);
    let (_, machine) = fixture.call("GET", "/api/machine", None);
    let me = serde_json::from_str::<serde_json::Value>(&machine).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let store = FileSecrets::new(fixture.home.path().join("secrets.json"));
    store
        .set("github:octocat", "ghp_crossSiteToken0123456789")
        .unwrap();
    let secrets = format!("/api/machines/{me}/secrets");
    let default = format!("/api/machines/{me}/github/default");

    for path in [&secrets, &default] {
        assert_eq!(
            ask(path, &here, Some("http://evil.example"), "").0,
            403,
            "{path}"
        );
        assert_eq!(ask(path, "evil.example", None, "").0, 403, "{path}");
    }
    assert_eq!(store.get("gateway").unwrap(), None);
    assert_eq!(store.get("github-default").unwrap(), None);

    // The same calls from this site are served, so the refusals above are the guard's.
    let key = r#"{"name": "gateway", "value": "sk-same-site-0123456789"}"#;
    let (status, answer) = ask(&secrets, &here, None, key);
    assert_eq!(status, 204, "{answer}");
    let (status, answer) = ask(&default, &here, None, r#"{"login": "octocat"}"#);
    assert_eq!(status, 204, "{answer}");
    assert_eq!(
        store.get("gateway").unwrap().as_deref(),
        Some("sk-same-site-0123456789")
    );
    assert_eq!(
        store.get("github-default").unwrap().as_deref(),
        Some("octocat")
    );
}

#[test]
fn the_join_and_add_routes_are_served_and_refuse_a_request_from_another_site() {
    let mut fixture = Fixture::new();
    fixture.start();
    // As in the rename route's test: only a request the route serves sends a body.
    let ask = |path: &str, host: &str, origin: Option<&str>, body: &str| {
        fixture.ask("POST", path, host, origin, Some(body)).0
    };
    let here = format!("127.0.0.1:{}", fixture.port);
    for path in ["/api/join", "/api/machines/add"] {
        // Served here: a body the route cannot take is refused by the route itself.
        assert_eq!(ask(path, &here, None, "{}"), 422, "{path}");
        assert_eq!(
            ask(path, &here, Some("http://evil.example"), ""),
            403,
            "{path}"
        );
        assert_eq!(ask(path, "evil.example", None, ""), 403, "{path}");
    }
}

#[test]
fn the_remove_route_is_served_and_refuses_a_request_from_another_site() {
    let mut fixture = Fixture::new();
    fixture.start();
    let ask = |path: &str, host: &str, origin: Option<&str>| {
        fixture.ask("POST", path, host, origin, None)
    };
    let here = format!("127.0.0.1:{}", fixture.port);
    let remove = format!("/api/machines/{}/remove", MachineId::random());
    // Served here: a machine the list does not hold is refused by the route itself, not as an
    // unrouted path.
    let (status, answer) = ask(&remove, &here, None);
    assert_eq!(status, 404, "{answer}");
    assert!(answer.contains("machine list"), "{answer}");
    assert_eq!(ask(&remove, &here, Some("http://evil.example")).0, 403);
    assert_eq!(ask(&remove, "evil.example", None).0, 403);
}

/// The settings `GET /api/state` returns, once it answers 200.
fn settings_of(fixture: &Fixture) -> SharedSettings {
    let (status, body) = fixture.call("GET", "/api/state", None);
    assert_eq!(status, 200, "{body}");
    match serde_json::from_str(&body).unwrap() {
        UiMessage::State { settings, .. } => settings,
        other => panic!("not a state: {other:?}"),
    }
}

#[test]
fn the_priority_route_is_served_and_refuses_a_request_from_another_site() {
    let mut fixture = Fixture::new();
    fixture.start();
    // The answer, or `None` when the daemon reset the link before it was read. A refused request
    // is answered before its body is read; a body that arrives after the daemon closed resets
    // the link, and macOS then drops an answer not yet read. Sent in one write, the body comes
    // with the head, so that is rare, and the settings below say whether anything was stored.
    let ask = |host: &str, origin: Option<&str>, body: &str| {
        LoopbackRequest {
            method: "POST",
            path: "/api/machines/priority",
            host,
            origin,
            json: Some(body),
        }
        .answer_unless_reset(fixture.port, WAIT)
    };
    let here = format!("127.0.0.1:{}", fixture.port);
    // Served here: an id the machine list does not hold is refused by the route itself, not as
    // an unrouted path.
    let stranger = format!(r#"{{"order": ["{}"]}}"#, MachineId::random());
    let (status, answer) = ask(&here, None, &stranger).expect("the route reads what it refuses");
    assert_eq!(status, 422, "{answer}");
    assert!(answer.contains("machine list"), "{answer}");
    // An order the route would take from this site, sent from another: refused, nothing set.
    let order = r#"{"order": []}"#;
    let before = settings_of(&fixture);
    for (host, origin) in [
        (here.as_str(), Some("http://evil.example")),
        ("evil.example", None),
    ] {
        if let Some((status, answer)) = ask(host, origin, order) {
            assert_eq!(status, 403, "{answer}");
        }
    }
    let after = settings_of(&fixture);
    assert_eq!(after.seq, before.seq);
    assert_eq!(after.priority, before.priority);
    // The same order from this site is stored, so the unchanged settings above are the refusal.
    let (status, answer) = ask(&here, None, order).expect("the route reads what it stores");
    assert_eq!(status, 204, "{answer}");
    assert_ne!(settings_of(&fixture).seq, before.seq);
}

const MINUTE: Duration = Duration::from_secs(60);

/// Adds `project` to the settings with its factory on, acting as a login nobody holds.
fn with_factory_on(settings: &mut SharedSettings, project: &Project) {
    settings.projects.push(project.clone());
    settings.project_factory.insert(
        project.id,
        ProjectFactory {
            on: true,
            logins: vec!["octocat".into()],
            paused: false,
            ..Default::default()
        },
    );
}

/// A project that is only a name and a URL, for a test that never clones it.
fn named_project() -> Project {
    Project {
        id: ProjectId::random(),
        name: "foundry".into(),
        repo: "https://github.com/o/foundry.git".into(),
        login: None,
    }
}

/// The attention items of `kind`.
fn items_of(fixture: &Fixture, kind: &str) -> Vec<serde_json::Value> {
    attention(fixture)
        .into_iter()
        .filter(|item| item["kind"] == kind)
        .collect()
}

/// This daemon is the acting coordinator and holds no token for the login, so its first pass,
/// within a moment of the start, writes a status saying so. A "no status for 10 minutes" item
/// cannot be waited for here; the 10-minute clock is tested through a peer's status below.
#[test]
fn a_factory_on_whose_coordinator_holds_no_token_raises_factory_idle_naming_the_login() {
    let mut fixture = Fixture::new();
    let project = named_project();
    fixture.seed(|settings| with_factory_on(settings, &project));
    fixture.start();

    let idle = wait_for("the coordinator's status", || {
        let idle = items_of(&fixture, "factory_idle");
        (!idle.is_empty()).then_some(idle)
    });
    assert_eq!(idle.len(), 1, "{idle:?}");
    let what = idle[0]["what"].as_str().unwrap();
    assert!(what.contains("foundry"), "{idle:?}");
    assert!(
        what.contains("holds no token for the GitHub login octocat"),
        "{idle:?}"
    );
}

/// A message on the peer link, to the daemon.
async fn send(conn: &Conn, message: &PeerMessage) {
    conn.send
        .send(serde_json::to_string(message).unwrap())
        .await
        .unwrap();
}

/// A message with no record, which keeps the link in use and so the peer online.
fn heartbeat() -> PeerMessage {
    PeerMessage::Records {
        protocol: PROTOCOL,
        records: Vec::new(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_holders_status_received_at_9_minutes_keeps_factory_idle_away_at_10() {
    let mut fixture = Fixture::new();
    let project = named_project();
    fixture.seed(|settings| with_factory_on(settings, &project));
    let (conn, peer, _other) = keyed_peer_link(&mut fixture).await;
    fixture.clock_ahead(9 * MINUTE);

    let mut status = foundryd::factory::status::build(foundryd::factory::status::PassResults {
        generation: 1,
        pass: 1,
        ..foundryd::factory::status::PassResults::new(project.id)
    });
    status.held_up.push(HeldUp {
        draft: None,
        code: None,
        run: RunId::new("o/foundry", 12, 1).unwrap(),
        kind: HeldUpKind::Stuck,
        reason: "the gate failed".into(),
        workspaces: vec![],
        pr_url: None,
        session: None,
        retryable: true,
        approved_at: Some("2026-11-20T10:00:00Z".into()),
        machine: None,
        held_since: None,
        title: None,
        resume: None,
        decision: None,
    });
    send(
        &conn,
        &PeerMessage::FactoryRecords {
            protocol: PROTOCOL,
            records: vec![FactoryRecord {
                owner: peer,
                version: 1,
                body: FactoryBody::Status(status),
            }],
        },
    )
    .await;
    tokio::task::block_in_place(|| {
        wait_for("the peer's stuck run", || {
            (!items_of(&fixture, "run_stuck").is_empty()).then_some(())
        });
    });

    fixture.clock_ahead(10 * MINUTE);
    send(&conn, &heartbeat()).await;
    tokio::task::block_in_place(|| {
        assert_eq!(
            items_of(&fixture, "factory_idle"),
            Vec::<serde_json::Value>::new()
        );
    });

    fixture.clock_ahead(20 * MINUTE);
    send(&conn, &heartbeat()).await;
    tokio::task::block_in_place(|| {
        let idle = items_of(&fixture, "factory_idle");
        assert_eq!(idle.len(), 1, "{idle:?}");
    });
}

#[test]
fn a_session_this_machine_marks_as_a_factory_session_raises_no_waiting_item_and_a_persons_does() {
    let mut fixture = Fixture::new();
    fake_claude(
        &mut fixture,
        "- hook: {event: UserPromptSubmit, prompt: \"tidy up\"}\n- hook: {event: Notification, message: \"Claude needs your permission to use Bash\"}\n- sleep_ms: 600000\n",
    );
    let project = fixture.project();
    // The factory is off while the workspace is made: a project whose factory is on makes one
    // only with a token for its login.
    fixture.seed(|settings| settings.projects.push(project.clone()));
    fixture.start();
    let workspace = fixture.workspace(&project);
    let sessions = [
        session_in(&fixture, &workspace),
        session_in(&fixture, &workspace),
    ];
    let waiting = |fixture: &Fixture| {
        items_of(fixture, "session_waiting")
            .into_iter()
            .map(|item| item["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let id_of_item = |session: &String| format!("session_waiting:{session}");
    wait_for("both sessions waiting", || {
        let ids = waiting(&fixture);
        sessions
            .iter()
            .all(|s| ids.contains(&id_of_item(s)))
            .then_some(())
    });
    assert_eq!(fixture.stop(), Some(0));
    fixture.seed(|settings| {
        settings.project_factory.insert(
            project.id,
            ProjectFactory {
                on: true,
                logins: vec!["octocat".into()],
                paused: false,
                ..Default::default()
            },
        );
    });

    // The mark a factory start writes, as `sessions/factory.rs` does: private, in the
    // session's own folder.
    let folder = fixture.home.path().join("sessions").join(&sessions[0]);
    {
        use std::os::unix::fs::DirBuilderExt as _;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&folder)
            .unwrap();
    }
    {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(folder.join("factory"))
            .unwrap();
        file.write_all(project.id.to_string().as_bytes()).unwrap();
    }
    fixture.start();

    let ids = wait_for("the person's session waiting", || {
        let ids = waiting(&fixture);
        ids.contains(&id_of_item(&sessions[1])).then_some(ids)
    });
    assert!(!ids.contains(&id_of_item(&sessions[0])), "{ids:?}");
}

/// A project whose repo has a `.dw/config.yml` that provisions with a command that fails, so
/// each workspace's setup terminal exits non-zero.
fn project_with_failing_setup(fixture: &Fixture) -> Project {
    let project = fixture.project();
    let src = fixture.user.path().join("remote").join("src");
    fs::create_dir_all(src.join(".dw")).unwrap();
    fs::write(
        src.join(".dw").join("config.yml"),
        "factory:\n  provision:\n    - \"exit 3\"\n",
    )
    .unwrap();
    git(&src, &["add", "."]);
    git(&src, &["commit", "-q", "-m", "provision"]);
    git(&src, &["push", "-q", "origin", "main"]);
    project
}

/// A workspace of `project` called `name`, made over the API.
fn workspace_named(fixture: &Fixture, project: &Project, name: &str) -> String {
    let (status, body) = fixture.call(
        "POST",
        "/api/workspaces",
        Some(serde_json::json!({"project": project.id, "base": "main", "name": name})),
    );
    assert_eq!(status, 201, "{body}");
    id_of(&body)
}

#[test]
fn a_workspace_this_machine_marks_as_a_factory_workspace_raises_no_setup_failed_and_a_persons_does()
{
    let mut fixture = Fixture::new();
    let project = project_with_failing_setup(&fixture);
    // The factory is off while the workspaces are made: a project whose factory is on makes
    // one only with a token for its login.
    fixture.seed(|settings| settings.projects.push(project.clone()));
    fixture.start();
    let workspaces = [
        workspace_named(&fixture, &project, "one"),
        workspace_named(&fixture, &project, "two"),
    ];
    let failed = |fixture: &Fixture| {
        items_of(fixture, "setup_failed")
            .into_iter()
            .map(|item| item["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let item_of = |workspace: &String| format!("setup_failed:{workspace}");
    wait_for("both setups failed", || {
        let ids = failed(&fixture);
        workspaces
            .iter()
            .all(|w| ids.contains(&item_of(w)))
            .then_some(())
    });
    assert_eq!(fixture.stop(), Some(0));
    fixture.seed(|settings| {
        settings.project_factory.insert(
            project.id,
            ProjectFactory {
                on: true,
                logins: vec!["octocat".into()],
                paused: false,
                ..Default::default()
            },
        );
    });

    // The marker `Workspaces` writes for a workspace made with a factory tag.
    fs::write(
        fixture
            .home
            .path()
            .join("worktrees")
            .join(project.id.to_string())
            .join(format!("{}.factory", workspaces[0])),
        format!(
            r#"{{"project":"{}","run":"o/r#1","name":"one"}}"#,
            project.id
        ),
    )
    .unwrap();
    fixture.start();

    let ids = wait_for("the person's setup failed", || {
        let ids = failed(&fixture);
        ids.contains(&item_of(&workspaces[1])).then_some(ids)
    });
    assert!(!ids.contains(&item_of(&workspaces[0])), "{ids:?}");
}

mod field_lessons {
    use super::*;

    fn hold_skill(fixture: &Fixture, name: &str) {
        let skill = fixture.user.path().join(".claude/skills").join(name);
        fs::create_dir_all(&skill).unwrap();
        fs::write(
            skill.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: Wires the lessons.\n---\n# {name}\n"),
        )
        .unwrap();
    }

    fn appending_claude(fixture: &Fixture, name: &str, lesson: &str) {
        let claude = fixture.user.path().join("bin/claude");
        let exec = fs::read_to_string(&claude)
            .unwrap()
            .lines()
            .find(|line| line.starts_with("exec "))
            .unwrap()
            .to_owned();
        fs::write(
            &claude,
            format!(
                "#!/bin/sh\nprev=\nfor arg in \"$@\"; do\n  [ \"$prev\" = --append-system-prompt ] && prompt=$arg\n  prev=$arg\ndone\ndir=$(printf '%s' \"$prompt\" | sed -n 's/.*a file `\\(.*\\)\\/lessons\\/<name>\\.md`.*/\\1/p')\nprintf '%s\\n' '{lesson}' >> \"$dir/lessons/{name}.md\"\n{exec}\n"
            ),
        )
        .unwrap();
    }

    #[test]
    fn a_lesson_appended_by_a_session_the_daemon_started_reaches_the_held_lessons() {
        let mut fixture = Fixture::new();
        fake_claude(
            &mut fixture,
            "- hook: {event: SessionStart}\n- hook: {event: UserPromptSubmit, prompt: \"wire\"}\n- hook: {event: Stop}\n- sleep_ms: 600000\n",
        );
        appending_claude(&fixture, "wired", "- 2026-12-05: wired through the daemon");
        hold_skill(&fixture, "wired");

        let session = started_session(&mut fixture);

        let lesson = wait_for("the appended lesson in the held settings", || {
            settings_of(&fixture)
                .lessons
                .into_values()
                .find(|lesson| lesson.skill == "wired")
        });
        assert_eq!(lesson.text, "- 2026-12-05: wired through the daemon");
        assert_eq!(lesson.session.to_string(), session);
    }

    #[test]
    fn with_the_switch_in_its_data_dir_the_daemon_appends_a_held_lesson_to_the_users_skill_and_removes_it()
     {
        use foundry_proto::ids::{LessonId, SessionId};
        use foundry_proto::settings::{Lesson, SettingKey, Stamp, StampKey};

        let mut fixture = Fixture::new();
        hold_skill(&fixture, "wired");
        git(fixture.user.path(), &["init", "-q"]);
        fs::write(fixture.home.path().join("lessons-write-here"), "").unwrap();
        let id = LessonId([7; 16]);
        fixture.seed(|settings| {
            settings.lessons.insert(
                id,
                Lesson {
                    id,
                    skill: "wired".into(),
                    text: "- 2026-12-22: appended by the daemon".into(),
                    session: SessionId::random(),
                    project: None,
                    at: 1,
                    exported: false,
                },
            );
            settings.stamps.insert(
                StampKey::Setting(SettingKey::Lesson(id)),
                Stamp {
                    seq: settings.seq,
                    by: MachineId(uuid::Uuid::nil()),
                },
            );
        });

        fixture.start();

        let file = fixture
            .user
            .path()
            .join(".claude/skills/wired/references/field-lessons.md");
        wait_for("the lesson in the skill's lessons file", || {
            fs::read_to_string(&file)
                .ok()
                .filter(|text| text.contains("- 2026-12-22: appended by the daemon"))
        });
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "# wired field lessons\n\n- 2026-12-22: appended by the daemon\n"
        );
        wait_for("the lesson removed from the held settings", || {
            (!settings_of(&fixture).lessons.contains_key(&id)).then_some(())
        });
        let me = wait_for("a machine sample", || {
            fixture
                .state()?
                .into_iter()
                .find_map(|record| match record {
                    AnyRecord::MachineSample(sample) => Some(sample.owner),
                    _ => None,
                })
        });
        let held = wait_for("this machine's held record", || {
            Store::open(fixture.home.path().join("store.sqlite"))
                .ok()?
                .held(me)
                .ok()?
        });
        assert!(held.writes_lessons, "{}", fixture.log());
    }
}

mod settled_sessions {
    use super::*;

    const PROMPTED_THEN_STOPPED: &str = "- hook: {event: SessionStart}\n- hook: {event: UserPromptSubmit, session_id: conv-settle, transcript_path: /t/settle.jsonl}\n- sleep_ms: 8000\n- hook: {event: Stop}\n- sleep_ms: 600000\n";

    const PROMPTED: &str = "- hook: {event: SessionStart}\n- hook: {event: UserPromptSubmit, prompt: \"tidy up\", session_id: conv-settle, transcript_path: /t/settle.jsonl}\n- sleep_ms: 600000\n";

    const PROMPTED_LATE: &str = "- hook: {event: SessionStart}\n- sleep_ms: 8000\n- hook: {event: UserPromptSubmit, session_id: conv-settle, transcript_path: /t/settle.jsonl}\n- sleep_ms: 600000\n";

    fn paths_naming(root: &Path, names: &[&str]) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut left = vec![root.to_path_buf()];
        while let Some(dir) = left.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if names.iter().any(|n| name.contains(n)) {
                    found.push(path.clone());
                }
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    left.push(path);
                }
            }
        }
        found
    }

    fn assert_settled(fixture: &Fixture, session: &str) {
        let ended = wait_for_session(
            fixture,
            session,
            &[SessionState::Finished, SessionState::Failed],
        );
        wait_for_no_sessions_after(fixture, ended.version);
        let record = wait_for_session(
            fixture,
            session,
            &[SessionState::Finished, SessionState::Failed],
        );
        assert!(!record.deleted, "the session record was deleted");
        assert_eq!(record.body.conversation.as_deref(), Some("conv-settle"));
        assert_eq!(record.body.transcript.as_deref(), Some("/t/settle.jsonl"));
        assert!(record.body.folder.is_some());
        assert_eq!(
            paths_naming(fixture.home.path(), &[session, "conv-settle"]),
            Vec::<PathBuf>::new()
        );
    }

    #[test]
    fn end_on_a_running_session_keeps_its_record_ended_with_its_conversation() {
        let mut fixture = Fixture::new();
        fake_claude(&mut fixture, PROMPTED);
        let session = started_session(&mut fixture);
        let working = wait_for_session(&fixture, &session, &[SessionState::Working]);
        assert_eq!(
            working.body.conversation.as_deref(),
            Some("conv-settle"),
            "{}",
            fixture.log()
        );

        let terminal = working.body.terminal;
        let (status, body) =
            fixture.call("POST", &format!("/api/terminals/{terminal}/close"), None);
        assert_eq!(status, 204, "{body}");

        assert_settled(&fixture, &session);
    }

    #[test]
    fn clear_of_an_exited_session_keeps_its_record_ended_with_its_conversation() {
        let mut fixture = Fixture::new();
        fake_claude(
            &mut fixture,
            "- hook: {event: SessionStart}\n- hook: {event: UserPromptSubmit, prompt: \"tidy up\", session_id: conv-settle, transcript_path: /t/settle.jsonl}\n- exit: 0\n",
        );
        let session = started_session(&mut fixture);
        let ended = wait_for_session(
            &fixture,
            &session,
            &[SessionState::Finished, SessionState::Failed],
        );

        let terminal = ended.body.terminal;
        let (status, body) =
            fixture.call("POST", &format!("/api/terminals/{terminal}/close"), None);
        assert_eq!(status, 204, "{body}");
        wait_for("the terminal record to be deleted", || {
            fixture
                .state()?
                .into_iter()
                .find_map(|record| match record {
                    AnyRecord::Terminal(r) if r.body.id == terminal && r.deleted => Some(()),
                    _ => None,
                })
        });

        assert_settled(&fixture, &session);
    }

    #[test]
    fn a_session_adopted_with_no_folder_takes_its_workspaces_folder_at_its_next_prompt() {
        let mut fixture = Fixture::new();
        fake_claude(&mut fixture, PROMPTED_LATE);
        let session = started_session(&mut fixture);
        let idle = wait_for_session(&fixture, &session, &[SessionState::Idle]);
        assert!(idle.body.folder.is_some());

        assert_eq!(fixture.stop(), Some(0));
        let mut store = Store::open(fixture.home.path().join("store.sqlite")).unwrap();
        let mut record = store.session(idle.body.id).unwrap().unwrap();
        record.body.folder = None;
        store
            .write_own(|version| AnyRecord::Session(Record { version, ..record }))
            .unwrap();
        drop(store);
        fixture.start();

        let working = wait_for_session(&fixture, &session, &[SessionState::Working]);
        assert_eq!(working.body.conversation.as_deref(), Some("conv-settle"));
        assert_eq!(working.body.folder, idle.body.folder);
    }

    #[test]
    fn a_sessions_conversation_and_folder_survive_a_daemon_restart_and_its_end() {
        let mut fixture = Fixture::new();
        fake_claude(&mut fixture, PROMPTED_THEN_STOPPED);
        let session = started_session(&mut fixture);
        let working = wait_for_session(&fixture, &session, &[SessionState::Working]);
        assert_eq!(working.body.conversation.as_deref(), Some("conv-settle"));

        assert_eq!(fixture.stop(), Some(0));
        fixture.start();
        let after = wait_for_session(&fixture, &session, &[SessionState::Idle]);
        assert_eq!(after.body.folder, working.body.folder);
        assert_eq!(after.body.conversation, working.body.conversation);

        close_and_wait_for_the_end(&fixture, &session, after.body.terminal);
        let ended = wait_for_session(
            &fixture,
            &session,
            &[SessionState::Finished, SessionState::Failed],
        );
        assert_eq!(ended.body.folder, working.body.folder);
        assert_eq!(ended.body.conversation.as_deref(), Some("conv-settle"));
        assert_eq!(ended.body.transcript.as_deref(), Some("/t/settle.jsonl"));
    }
}

mod skill_library_removal {
    use super::*;

    #[test]
    fn at_start_the_bundle_store_and_the_skill_caches_are_removed() {
        let mut fixture = Fixture::new();
        let home = fixture.home.path().to_path_buf();
        let digest = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let unpacked = home
            .join("skills")
            .join("tmp")
            .join("5f0c1a2e-3b4d-5e6f-8a9b-0c1d2e3f4a5b.0123456789abcdef0123456789abcdef")
            .join("foundry");
        fs::create_dir_all(&unpacked).unwrap();
        fs::write(home.join("skills").join(format!("{digest}.tar")), "bundle").unwrap();
        let plugin = home
            .join("skills-cache")
            .join(digest)
            .join("foundry")
            .join(".claude-plugin");
        fs::create_dir_all(&plugin).unwrap();
        fs::write(plugin.join("plugin.json"), "{}").unwrap();
        let links = home.join("factory-skill").join(".claude").join("skills");
        fs::create_dir_all(&links).unwrap();
        std::os::unix::fs::symlink(home.join("nowhere"), links.join("factory-build")).unwrap();

        fixture.start();
        for name in ["skills", "skills-cache", "factory-skill"] {
            assert!(!home.join(name).exists(), "{name} is still there");
        }
    }

    #[test]
    fn at_start_a_file_the_old_library_did_not_write_is_kept() {
        let mut fixture = Fixture::new();
        let home = fixture.home.path().to_path_buf();
        let mine = [
            home.join("skills").join("notes.md"),
            home.join("skills")
                .join("tmp")
                .join("mine")
                .join("notes.md"),
            home.join("skills-cache")
                .join("fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210")
                .join("notes.md"),
        ];
        for path in &mine {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "mine").unwrap();
        }

        fixture.start();
        for path in &mine {
            assert_eq!(
                fs::read_to_string(path).unwrap(),
                "mine",
                "{}",
                path.display()
            );
        }
    }
}

mod council_decisions {
    use foundry_proto::factory::Provider;
    use foundry_proto::settings::{CouncilLens, CouncilSettings};
    use serde_json::{Value, json};

    use super::*;

    fn saved(fixture: &Fixture, body: Value) -> CouncilSettings {
        let (status, answer) = fixture.call("POST", "/api/council/settings", Some(body.clone()));
        assert_eq!(status, 200, "{body} answered {answer}");
        settings_of(fixture).council
    }

    #[test]
    fn members_and_a_lens_outlive_a_restart_and_a_save_of_the_seats_alone() {
        let mut fixture = Fixture::new();
        fixture.start();
        let council = saved(
            &fixture,
            json!({
                "seats": [{ "lens": "intent", "model": "opus" }, { "lens": "correctness" }],
                "members": [
                    { "model": "opus", "effort": "high" },
                    { "agent": { "provider": "grok", "model": "grok-4.5", "effort": "high" } },
                ],
                "lenses": [{ "name": "Budget", "question": "What does this cost to run?" }],
            }),
        );
        assert_eq!(council.members.len(), 2);
        assert_eq!(council.members[0].model.as_deref(), Some("opus"));
        assert_eq!(
            council.members[1].agent.as_ref().unwrap().provider,
            Provider::Grok
        );
        assert_eq!(council.lenses[0].name, "Budget");
        assert_eq!(council.seats()[0].lens, CouncilLens::Intent);

        assert_eq!(fixture.stop(), Some(0));
        fixture.start();
        assert_eq!(settings_of(&fixture).council, council);

        let after = saved(
            &fixture,
            json!({ "seats": [{ "lens": "shipping_risk", "effort": "low" }] }),
        );
        assert_eq!(after.seats().len(), 1);
        assert_eq!(after.seats()[0].lens, CouncilLens::ShippingRisk);
        assert_eq!(after.members, council.members);
        assert_eq!(after.lenses, council.lenses);

        let after = saved(
            &fixture,
            json!({ "correctness": {}, "shipping_risk": {}, "intent": {} }),
        );
        assert_eq!(after.members, council.members);
        assert_eq!(after.lenses, council.lenses);
    }
}

mod project_login {
    use super::*;

    const TOKEN: &str = "ghp_daemon_project_0123456789";

    struct Seen {
        fetched: Vec<String>,
        answered: String,
        gh: String,
    }

    fn program(bin: &Path, name: &str, text: &str) {
        let path = bin.join(name);
        fs::write(&path, text).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn real_git() -> PathBuf {
        std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|folder| folder.join("git"))
            .find(|path| path.is_file())
            .unwrap()
    }

    fn fixture() -> Fixture {
        let mut fixture = Fixture::new();
        FileSecrets::new(fixture.home.path().join("secrets.json"))
            .set("github:alice", TOKEN)
            .unwrap();
        FileSecrets::new(fixture.home.path().join("secrets.json"))
            .set("gateway", "sk-test-project-0123456789")
            .unwrap();
        fixture.gateway_url = Some("http://gw.invalid:8317".into());
        let remote = fixture.project().repo;
        let hub = fixture.user.path().join("hub");
        fs::create_dir_all(hub.join("acme")).unwrap();
        fs::rename(remote, hub.join("acme/shop.git")).unwrap();
        let bin = fixture.user.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        let user = fixture.user.path().display();
        program(
            &bin,
            "git",
            &format!(
                "#!/bin/sh\n\
                 case \" $* \" in *' fetch '*' origin '*|*' fetch '*' https://github.com/acme/shop '*) echo \"<$FOUNDRY_GIT_TOKEN>\" >> {user}/fetches ;; esac\n\
                 GIT_ALLOW_PROTOCOL=file\nexport GIT_ALLOW_PROTOCOL\n\
                 exec {} -c url.{}/.insteadOf=https://github.com/ \"$@\"\n",
                real_git().display(),
                hub.display(),
            ),
        );
        program(
            &bin,
            "claude",
            &format!(
                "#!/bin/sh\n{ANSWERS_VERSION}\
                 printf 'protocol=https\\nhost=github.com\\n\\n' | GIT_TERMINAL_PROMPT=0 {} credential fill > {user}/answered 2> /dev/null\n\
                 echo \"<$GH_TOKEN>\" > {user}/gh\nexec sleep {SLEEP_CLAUDE}\n",
                real_git().display(),
            ),
        );
        fixture.path_first = Some(bin);
        for name in [
            "GH_TOKEN",
            "GIT_ASKPASS",
            "SSH_ASKPASS",
            "FOUNDRY_GIT_TOKEN",
        ] {
            fixture.env.push((name, String::new()));
        }
        fixture
    }

    fn fetched(fixture: &Fixture) -> Vec<String> {
        fs::read_to_string(fixture.user.path().join("fetches"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn downloaded(fixture: &Fixture, login: Option<&str>) -> String {
        let id = ProjectId::random();
        let mut add = serde_json::json!({
            "id": id, "name": "shop", "repo": "https://github.com/acme/shop",
        });
        if let Some(login) = login {
            add["login"] = login.into();
        }
        let (status, body) = fixture.call("POST", "/api/projects", Some(add));
        assert_eq!(status, 201, "{body}");
        let (status, body) = fixture.call("POST", &format!("/api/projects/{id}/download"), None);
        assert_eq!(status, 200, "{body}; {}", fixture.log());
        assert!(!body.contains(TOKEN), "{body}");
        assert_eq!(fetched(fixture).len(), 1);
        let (status, body) = fixture.call(
            "POST",
            "/api/workspaces",
            Some(serde_json::json!({"project": id, "base": "main", "name": "w"})),
        );
        assert_eq!(status, 201, "{body}");
        assert!(!body.contains(TOKEN), "{body}");
        id_of(&body)
    }

    fn seen(login: Option<&str>) -> Seen {
        let mut fixture = fixture();
        fixture.start();
        let workspace = downloaded(&fixture, login);

        let (status, body) = fixture.call(
            "POST",
            &format!("/api/workspaces/{workspace}/sessions"),
            Some(serde_json::json!({"model": "opus"})),
        );
        assert!((200..300).contains(&status), "{body}; {}", fixture.log());
        assert!(!body.contains(TOKEN), "{body}");

        let gh = wait_for("the fake claude to write what it saw", || {
            let text = fs::read_to_string(fixture.user.path().join("gh")).ok()?;
            text.strip_suffix('\n').map(str::to_owned)
        });
        let (_, state) = fixture.call("GET", "/api/state", None);
        assert!(!state.contains(TOKEN), "the token is in a record");
        assert!(!fixture.log().contains(TOKEN), "the token reached the log");
        Seen {
            fetched: fetched(&fixture),
            answered: fs::read_to_string(fixture.user.path().join("answered")).unwrap(),
            gh,
        }
    }

    #[test]
    fn a_project_is_downloaded_with_its_logins_token_and_its_workspace_made() {
        let mut fixture = fixture();
        fixture.start();

        downloaded(&fixture, Some("alice"));

        let all = fetched(&fixture);
        assert!(
            all.iter().all(|token| *token == format!("<{TOKEN}>")),
            "{all:?}"
        );
        assert!(!fixture.log().contains(TOKEN), "the token reached the log");
    }

    #[test]
    fn a_projects_login_downloads_it_and_answers_its_sessions_github_prompt() {
        let seen = seen(Some("alice"));

        let all = &seen.fetched;
        assert!(
            all.iter().all(|token| *token == format!("<{TOKEN}>")),
            "{all:?}"
        );
        assert!(
            seen.answered.contains(&format!("password={TOKEN}\n")),
            "{}",
            seen.answered
        );
        assert_eq!(seen.gh, format!("<{TOKEN}>"));
    }

    #[test]
    fn a_project_with_no_login_is_downloaded_and_its_sessions_started_with_no_token() {
        let seen = seen(None);

        assert!(seen.fetched.iter().all(|token| token == "<>"));
        assert_eq!(seen.answered, "");
        assert_eq!(seen.gh, "<>");
    }
}

mod host_tokens {
    use super::*;

    const TOKEN: &str = "glpat-daemon-private-0123456789";
    const REPO: &str = "https://gitlab.com/acme/private";

    fn fixture() -> Fixture {
        let mut fixture = Fixture::new();
        let remote = fixture.project().repo;
        let hub = fixture.user.path().join("hub");
        fs::create_dir_all(hub.join("acme")).unwrap();
        fs::rename(remote, hub.join("acme/private")).unwrap();
        let bin = fixture.user.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|folder| folder.join("git"))
            .find(|path| path.is_file())
            .unwrap();
        let git = bin.join("git");
        fs::write(
            &git,
            format!(
                "#!/bin/sh\n\
                 case \" $* \" in *' clone '*{REPO}' '*|*' fetch '*{REPO}' '*|*' fetch '*' origin '*)\n\
                 if [ -n \"$GIT_ASKPASS\" ]; then\n\
                 user=$(\"$GIT_ASKPASS\" \"Username for 'https://gitlab.com': \")\n\
                 word=$(\"$GIT_ASKPASS\" \"Password for 'https://$user@gitlab.com': \")\n\
                 echo \"$user $word\" >> {user}/fetches\n\
                 else echo 'no askpass' >> {user}/fetches; fi ;; esac\n\
                 GIT_ALLOW_PROTOCOL=file\nexport GIT_ALLOW_PROTOCOL\n\
                 exec {} -c url.{}/.insteadOf=https://gitlab.com/ \"$@\"\n",
                real.display(),
                hub.display(),
                user = fixture.user.path().display(),
            ),
        )
        .unwrap();
        fs::set_permissions(&git, fs::Permissions::from_mode(0o755)).unwrap();
        fixture.path_first = Some(bin);
        for name in ["GIT_ASKPASS", "SSH_ASKPASS", "FOUNDRY_GIT_TOKEN"] {
            fixture.env.push((name, String::new()));
        }
        fixture
    }

    fn fetched_by_a_new_workspace(stored: bool) -> Vec<String> {
        let mut fixture = fixture();
        fixture.start();
        if stored {
            let (_, machine) = fixture.call("GET", "/api/machine", None);
            let (status, body) = fixture.call(
                "POST",
                &format!("/api/machines/{}/secrets", id_of(&machine)),
                Some(serde_json::json!({"name": "gitlab:alice", "value": TOKEN})),
            );
            assert_eq!(status, 204, "{body}; {}", fixture.log());
        }
        let id = ProjectId::random();
        let (status, body) = fixture.call(
            "POST",
            "/api/projects",
            Some(serde_json::json!({"id": id, "name": "private", "repo": REPO})),
        );
        assert_eq!(status, 201, "{body}");
        let (status, body) = fixture.call(
            "POST",
            "/api/workspaces",
            Some(serde_json::json!({"project": id, "base": "main", "name": "w"})),
        );
        assert_eq!(status, 201, "{body}; {}", fixture.log());
        let (_, state) = fixture.call("GET", "/api/state", None);
        assert!(!state.contains(TOKEN), "the token is in a record");
        assert!(!fixture.log().contains(TOKEN), "the token reached the log");
        fs::read_to_string(fixture.user.path().join("fetches"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn a_workspace_of_a_gitlab_project_is_fetched_with_the_token_stored_through_the_route() {
        let fetched = fetched_by_a_new_workspace(true);
        assert!(!fetched.is_empty());
        assert!(
            fetched
                .iter()
                .all(|line| *line == format!("oauth2 {TOKEN}")),
            "{fetched:?}"
        );
    }

    #[test]
    fn a_workspace_of_a_gitlab_project_is_fetched_with_no_askpass_when_no_token_is_stored() {
        let fetched = fetched_by_a_new_workspace(false);
        assert!(!fetched.is_empty());
        assert!(
            fetched.iter().all(|line| line == "no askpass"),
            "{fetched:?}"
        );
    }
}

mod review_personas {
    use serde_json::{Value, json};

    use super::*;

    const ROUTE: &str = "/api/review-gate/settings";

    fn save(fixture: &Fixture, body: &Value) {
        let (status, answer) = fixture.call("POST", ROUTE, Some(body.clone()));
        assert_eq!(status, 200, "{body} answered {answer}");
    }

    fn shown(fixture: &Fixture) -> Value {
        let (status, answer) = fixture.call("GET", ROUTE, None);
        assert_eq!(status, 200, "{answer}");
        serde_json::from_str(&answer).unwrap()
    }

    fn persona<'a>(shown: &'a Value, id: &str) -> &'a Value {
        let personas = shown["personas"].as_array().unwrap();
        personas.iter().find(|one| one["id"] == id).unwrap()
    }

    #[test]
    fn a_switch_and_two_edited_prompts_outlive_a_restart_and_reset_to_nothing_stored() {
        let mut fixture = Fixture::new();
        fixture.start();
        let fresh = shown(&fixture);
        assert_eq!(persona(&fresh, "security")["on"], true);
        save(
            &fixture,
            &json!({
                "personas": {
                    "security": { "on": false },
                    "reliability": { "prompt": "Look for a retry with no limit." },
                },
                "shared": "Report only what you can show.",
            }),
        );

        assert_eq!(fixture.stop(), Some(0));
        fixture.start();

        let kept = shown(&fixture);
        assert_eq!(persona(&kept, "security")["on"], false);
        let reliability = persona(&kept, "reliability");
        assert_eq!(reliability["prompt"], "Look for a retry with no limit.");
        assert_eq!(reliability["edited"], true);
        assert_eq!(kept["shared"]["prompt"], "Report only what you can show.");
        assert_eq!(kept["shared"]["edited"], true);

        for reset in [
            json!({ "personas": { "security": { "on": true } } }),
            json!({ "personas": { "reliability": { "prompt": null } } }),
            json!({ "shared": null }),
        ] {
            assert!(!settings_of(&fixture).review_gate.is_default());
            save(&fixture, &reset);
        }
        assert!(settings_of(&fixture).review_gate.is_default());
        assert_eq!(shown(&fixture), fresh);
    }
}

mod review_try {
    use std::process::Output;

    use serde_json::{Value, json};

    use super::*;

    const ANSWERING: &str = r##"#!/bin/sh
prev=
for arg in "$@"; do
  [ "$prev" = --settings ] && settings=$arg
  prev=$arg
done
folder="${settings%.json}/messages"
message=$(ls "$folder"/*.md 2>/dev/null | head -n 1)
if [ -z "$message" ]; then
  EXEC
fi
all=$(dirname "$settings")
mark=$(sed -n 's/.*<answer-\([^>]*\)>.*/\1/p' "$message" | tail -n 1)
for name in "Security" "Bug analyst" "Blind reader" "The checker"; do
  grep -qx "# $name" "$message" && who=$name
done
seen="ROOT/$who"
cp "$message" "$seen.md"
steps="$seen.yaml"
printf '%s\n' '- hook: {event: SessionStart}' '- wait_prompt' > "$steps"
if [ "$who" = "Blind reader" ]; then
  other=
  tries=0
  while [ -z "$other" ] && [ "$tries" -lt 100 ]; do
    other=$(ls "$all"/*/messages/*.md | grep -vF "$message" | head -n 1)
    tries=$((tries + 1))
    sleep 0.1
  done
  for file in "$message" "$other"; do
    printf '%s\n' "- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: '$file'}}" >> "$steps"
  done
  printf '%s' "$message" > "ROOT/own"
  printf '%s' "$other" > "ROOT/other"
fi
answer=$(cat "ROOT/$who.json")
says="- stop: {last_assistant_message: '<answer-$mark>$answer</answer-$mark>'}"
if [ -e "ROOT/silent" ]; then
  says=
elif [ -e "ROOT/again" ]; then
  says=$(printf '%s\n' "$says" '- wait_prompt' "$says")
fi
printf '%s\n' "$says" '- sleep_ms: 600000' >> "$steps"
AGENT --script "$steps" "$@" | tee "$seen.out"
"##;

    struct Repo {
        fixture: Fixture,
        answers: PathBuf,
        src: PathBuf,
        project: String,
    }

    impl Repo {
        fn new(severity: &str) -> Self {
            let mut fixture = Fixture::new();
            fake_claude(&mut fixture, "- sleep_ms: 600000\n");
            let answers = fixture.user.path().join("answers");
            fs::create_dir_all(&answers).unwrap();
            let claude = fixture.user.path().join("bin/claude");
            let plain = fs::read_to_string(&claude).unwrap();
            let exec = plain
                .lines()
                .find(|line| line.starts_with("exec "))
                .unwrap();
            let agent = exec.split_whitespace().nth(1).unwrap();
            let wrapper = ANSWERING
                .replace("EXEC", exec)
                .replace("ROOT", answers.to_str().unwrap())
                .replace("AGENT", agent);
            fs::write(&claude, wrapper).unwrap();

            let project = fixture.project();
            let name = project.name.clone();
            fixture.seed(|settings| settings.projects.push(project));
            let src = fixture.user.path().join("remote/src");
            fs::write(src.join("README"), "demo\nthe total is never rounded\n").unwrap();
            git(&src, &["commit", "-q", "-am", "second"]);

            let repo = Self {
                fixture,
                answers,
                src,
                project: name,
            };
            repo.answers(
                "Security",
                &json!({"findings": [raised("The total is wrong", severity)]}),
            );
            repo.answers(
                "Bug analyst",
                &json!({"findings": [raised("No rounding is done", severity)]}),
            );
            repo.answers("Blind reader", &json!({"findings": []}));
            let mut joined = raised("The total is never rounded", severity);
            joined["from"] = json!(["n1", "n2"]);
            repo.answers(
                "The checker",
                &json!({"keep": [joined], "drop": [], "open": []}),
            );
            repo
        }

        fn answers(&self, who: &str, answer: &Value) {
            fs::write(self.answers.join(format!("{who}.json")), answer.to_string()).unwrap();
        }

        fn saw(&self, name: &str) -> String {
            fs::read_to_string(self.answers.join(name))
                .unwrap_or_else(|error| panic!("{name}: {error}; {}", self.fixture.log()))
        }

        fn tried(&mut self, more: &[&str]) -> Output {
            self.trying(more).output().unwrap()
        }

        fn trying(&mut self, more: &[&str]) -> Command {
            self.trying_from("HEAD~1", more)
        }

        fn trying_from(&mut self, base: &str, more: &[&str]) -> Command {
            if self.fixture.daemon.is_none() {
                self.fixture.start();
            }
            let repo = self.src.to_str().unwrap().to_owned();
            let mut args = vec![
                "review-round",
                "try",
                "--project",
                &self.project,
                "--repo",
                &repo,
                "--base",
                base,
                "--head",
                "HEAD",
            ];
            args.extend(more);
            self.fixture.command(self.fixture.port, &args)
        }
    }

    fn raised(title: &str, severity: &str) -> Value {
        json!({
            "title": title,
            "scenario": "A total of 1.005 is printed as it is",
            "severity": severity,
            "fix": "Round it",
            "sites": ["README:2"],
            "evidence": "",
            "ruled_out": "",
        })
    }

    fn printed(out: &Output, repo: &Repo) -> String {
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert_eq!(
            out.status.code(),
            Some(0),
            "{text}\n{}\n{}",
            String::from_utf8_lossy(&out.stderr),
            repo.fixture.log()
        );
        text
    }

    fn one_joined_finding(severity: &str, score: &str) {
        let mut repo = Repo::new(severity);
        let out = repo.tried(&["--persona", "security", "bug-analyst"]);

        let text = printed(&out, &repo);
        let (_, open) = text.split_once("Open findings: 1\n").expect(&text);
        assert!(open.contains("The total is never rounded"), "{text}");
        let from = open
            .lines()
            .find(|line| line.trim_start().starts_with("From: "))
            .expect(&text);
        assert!(
            from.contains("Bug analyst") && from.contains("Security"),
            "{text}"
        );
        assert!(text.contains(score), "{text}");
        let held = repo.fixture.state().unwrap();
        assert!(
            !held
                .iter()
                .any(|record| matches!(record, AnyRecord::Workspace(one) if !one.deleted)),
            "{held:?}"
        );
    }

    #[test]
    fn an_action_two_personas_found_is_one_finding_and_scores_four() {
        one_joined_finding("action", "Score: 4/5");
    }

    #[test]
    fn a_blocker_two_personas_found_is_one_finding_and_scores_two() {
        one_joined_finding("blocker", "Score: 2/5");
    }

    fn incomplete(out: &Output, repo: &Repo) -> String {
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert_eq!(
            out.status.code(),
            Some(11),
            "{text}\n{}\n{}",
            String::from_utf8_lossy(&out.stderr),
            repo.fixture.log()
        );
        assert!(text.starts_with("The review is incomplete: "), "{text}");
        text
    }

    #[test]
    fn a_persona_that_twice_gives_no_readable_answer_makes_the_review_incomplete() {
        let mut repo = Repo::new("action");
        repo.answers("Security", &json!({"findings": 3}));
        fs::write(repo.answers.join("again"), "").unwrap();
        let out = repo.tried(&["--persona", "security"]);

        let text = incomplete(&out, &repo);
        assert!(
            text.contains("Security: its answer could not be read"),
            "{text}"
        );
    }

    #[test]
    fn a_review_whose_workspace_is_archived_is_stopped_and_incomplete() {
        let mut repo = Repo::new("action");
        fs::write(repo.answers.join("silent"), "").unwrap();
        let trying = repo
            .trying(&["--persona", "security"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        wait_for("the persona's message", || {
            repo.answers.join("Security.out").exists().then_some(())
        });
        let workspace = wait_for("the review's workspace", || {
            repo.fixture
                .state()?
                .into_iter()
                .find_map(|record| match record {
                    AnyRecord::Workspace(one) => Some(one.body.id),
                    _ => None,
                })
        });
        let (status, body) = repo.fixture.call(
            "POST",
            &format!("/api/workspaces/{workspace}/archive"),
            Some(json!({"force": true})),
        );
        assert!((200..300).contains(&status), "{status}: {body}");

        let out = trying.wait_with_output().unwrap();
        let text = incomplete(&out, &repo);
        assert!(text.contains("the review was stopped"), "{text}");
    }

    #[test]
    fn the_blind_reader_is_given_no_word_of_the_text_and_cannot_read_what_another_was_given() {
        let mut repo = Repo::new("action");
        let text = repo.fixture.user.path().join("text.md");
        fs::write(&text, "the zanzibar title\n").unwrap();
        let out = repo.tried(&[
            "--persona",
            "security",
            "bug-analyst",
            "blind-reader",
            "--text",
            text.to_str().unwrap(),
        ]);
        printed(&out, &repo);

        assert!(repo.saw("Security.md").contains("zanzibar"));
        assert!(!repo.saw("Blind reader.md").contains("zanzibar"));
        let (own, other) = (repo.saw("own"), repo.saw("other"));
        assert_ne!(own, other);
        let hooks = repo.saw("Blind reader.out");
        assert!(hooks.contains(&format!("{other} is outside")), "{hooks}");
        assert!(!hooks.contains(&format!("{own} is outside")), "{hooks}");
    }

    fn block<'a>(message: &'a str, name: &str) -> Vec<&'a str> {
        let mark = message
            .split_once("tags that end in `-")
            .and_then(|(_, rest)| rest.split_once('`'))
            .expect(message)
            .0;
        let (open, close) = (format!("<{name}-{mark}>"), format!("</{name}-{mark}>"));
        message
            .split(&open)
            .skip(1)
            .map(|rest| rest.split_once(&close).expect(message).0)
            .collect()
    }

    #[test]
    fn each_thing_given_to_the_command_reaches_a_persona_in_its_own_block() {
        let mut repo = Repo::new("action");
        fs::write(repo.src.join("LATEST"), "xylophone\n").unwrap();
        git(&repo.src, &["add", "LATEST"]);
        git(&repo.src, &["commit", "-q", "-m", "third"]);
        let folder = repo.fixture.user.path().to_owned();
        let saved = |name: &str, text: &str| {
            let file = folder.join(name);
            fs::write(&file, text).unwrap();
            file.to_str().unwrap().to_owned()
        };
        let earlier = |id: &str, state: &str, title: &str, changed: &[&str]| {
            let mut one = raised(title, "action");
            one["id"] = json!(id);
            one["state"] = json!(state);
            one["changed"] = json!(changed);
            one
        };
        let findings = json!([
            earlier("f1", "open", "walrus", &[]),
            earlier("f2", "settled", "pelican", &[]),
            earlier("f3", "settled", "ocelot", &["README:2"]),
        ]);
        let text = saved("text.md", "zanzibar\n");
        let issue = saved("issue.md", "marzipan\n");
        let first = saved("first.md", "trombone\n");
        let second = saved("second.md", "bassoon\n");
        let findings = saved("findings.json", &findings.to_string());
        let mut kept = raised("The total is never rounded", "action");
        kept["from"] = json!(["n1"]);
        repo.answers(
            "The checker",
            &json!({"keep": [kept], "drop": [], "open": [
                {"id": "f1", "status": "open", "also": [], "sites": ["README:2"], "why": "", "quotes": []},
            ]}),
        );
        let out = repo
            .trying_from(
                "HEAD~2",
                &[
                    "--persona",
                    "security",
                    "--text",
                    &text,
                    "--issue",
                    &issue,
                    "--comments",
                    &first,
                    &second,
                    "--findings",
                    &findings,
                    "--since",
                    "HEAD~1",
                ],
            )
            .output()
            .unwrap();
        let said = printed(&out, &repo);
        assert!(said.contains("Open findings: 2\n"), "{said}");

        let message = repo.saw("Security.md");
        for (name, words) in [
            ("pull-request", &["zanzibar"][..]),
            ("issue", &["marzipan"]),
            ("issue-comment", &["trombone", "bassoon"]),
            ("open-findings", &["walrus"]),
            ("settled-findings", &["pelican"]),
            ("settled-on-changed-lines", &["ocelot"]),
            ("new", &["xylophone"]),
        ] {
            let blocks = block(&message, name);
            assert_eq!(blocks.len(), words.len(), "{name}: {message}");
            for (held, word) in blocks.iter().zip(words) {
                assert!(held.contains(word), "{name}: {held}");
            }
        }
        for word in [
            "zanzibar", "marzipan", "trombone", "bassoon", "walrus", "pelican", "ocelot",
        ] {
            assert_eq!(message.matches(word).count(), 1, "{word}: {message}");
        }
        let patch = block(&message, "patch").concat();
        assert!(
            patch.contains("+the total is never rounded") && patch.contains("+xylophone"),
            "{patch}"
        );
        let new = block(&message, "new").concat();
        assert!(!new.contains("never rounded"), "{new}");
    }

    mod kept_sessions {
        use foundry_proto::ids::SessionId;
        use foundry_proto::record::{ReviewOutcome, ReviewSession};

        use super::*;

        const IN_A_REVIEW: &str = r##"id=$(basename "${settings%.json}")
mkdir -p "$HOME/.claude/projects/review"
file="$HOME/.claude/projects/review/$id.jsonl"
printf '{"sessionId":"%s"}\n' "$id" > "$file"
printf '%s\n' '- hook: {event: SessionStart}' '- print: "\e[?2004h"' "- wait_line: ''" \
  "- hook: {event: UserPromptSubmit, session_id: '$id', transcript_path: '$file', prompt: go}" > "$steps"
"##;
        const RESUMED: &str = r##"if [ -z "$message" ]; then
  prev=
  for arg in "$@"; do
    [ "$prev" = --resume ] && id=$arg
    prev=$arg
  done
  file="$HOME/.claude/projects/review/$id.jsonl"
  steps="ROOT/resumed.yaml"
  printf '%s\n' '- print_args' '- hook: {event: SessionStart}' '- print: READY' "- wait_line: ''" \
    "- hook: {event: UserPromptSubmit, session_id: '$id', transcript_path: '$file', prompt: asked}" \
    "- hook: {event: Stop, session_id: '$id', transcript_path: '$file', last_assistant_message: 'It is on line 2.'}" \
    '- print: It is on line 2.' '- sleep_ms: 600000' > "$steps"
  exec AGENT --script "$steps" "$@"
fi
"##;

        fn resumable(severity: &str) -> Repo {
            let repo = Repo::new(severity);
            let claude = repo.fixture.user.path().join("bin/claude");
            let held = fs::read_to_string(&claude).unwrap();
            let agent = held
                .lines()
                .find_map(|line| line.trim_start().strip_prefix("exec "))
                .and_then(|exec| exec.split_whitespace().next())
                .unwrap();
            let (before, rest) = held.split_once("if [ -z \"$message\" ]; then").unwrap();
            let (_, after) = rest.split_once("\nfi\n").unwrap();
            let started =
                "printf '%s\\n' '- hook: {event: SessionStart}' '- wait_prompt' > \"$steps\"\n";
            assert!(after.contains(started), "{after}");
            let resumed = RESUMED
                .replace("ROOT", repo.answers.to_str().unwrap())
                .replace("AGENT", agent);
            let script = format!("{before}{resumed}{}", after.replace(started, IN_A_REVIEW));
            fs::write(&claude, script).unwrap();
            repo
        }

        fn of_round(repo: &Repo, round: u32) -> Vec<Session> {
            let held = repo.fixture.state().unwrap_or_default();
            held.into_iter()
                .filter_map(|record| match record {
                    AnyRecord::Session(one) => Some(one.body),
                    _ => None,
                })
                .filter(|body| body.review.as_ref().is_some_and(|r| r.round == round))
                .collect()
        }

        fn settled(repo: &Repo, round: u32) -> Vec<(SessionId, PathBuf)> {
            let said = wait_for("the review's two sessions to settle", || {
                let held = of_round(repo, round);
                let whole = held.len() == 2
                    && held.iter().all(|body| {
                        body.state.is_ended()
                            && body.conversation.is_some()
                            && body.review.as_ref().unwrap().outcome
                                == Some(ReviewOutcome::Finished)
                    });
                whole.then_some(held)
            });
            let mut personas: Vec<_> = said
                .iter()
                .map(|body| body.review.clone().unwrap())
                .collect();
            personas.sort_by(|a, b| b.persona.cmp(&a.persona));
            let head = Command::new("git")
                .arg("-C")
                .arg(&repo.src)
                .args(["rev-parse", "HEAD"])
                .output()
                .unwrap();
            let head = String::from_utf8(head.stdout).unwrap();
            let expected = ["security", "checker"].map(|persona| ReviewSession {
                pull_request: Some(7),
                round,
                persona: persona.into(),
                head: head.trim().to_owned(),
                outcome: Some(ReviewOutcome::Finished),
            });
            assert_eq!(personas, expected);
            said.into_iter()
                .map(|body| (body.id, PathBuf::from(body.transcript.unwrap())))
                .collect()
        }

        fn files_of(repo: &Repo, id: SessionId) -> Vec<PathBuf> {
            fs::read_dir(repo.fixture.home.path().join("sessions"))
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| {
                    let name = path.file_name().unwrap().to_string_lossy().into_owned();
                    name.starts_with(&id.to_string())
                })
                .collect()
        }

        #[tokio::test]
        async fn the_last_reviews_persona_answers_again_and_the_first_reviews_sessions_are_gone() {
            let mut repo = resumable("action");
            let mut kept = raised("The total is wrong", "action");
            kept["from"] = json!(["n1"]);
            repo.answers(
                "The checker",
                &json!({"keep": [kept], "drop": [], "open": []}),
            );
            let asked = ["--persona", "security", "--pull-request", "7"];

            let out = repo.tried(&asked);
            printed(&out, &repo);
            let first = settled(&repo, 1);
            assert!(first.iter().all(|(_, file)| file.exists()), "{first:?}");

            let out = repo.tried(&asked);
            let text = printed(&out, &repo);
            assert!(text.contains("Score: 4/5"), "{text}");
            let second = settled(&repo, 2);
            wait_for("the first review's sessions to go", || {
                let gone = of_round(&repo, 1).is_empty()
                    && first
                        .iter()
                        .all(|(id, file)| !file.exists() && files_of(&repo, *id).is_empty());
                gone.then_some(())
            });
            assert!(second.iter().all(|(_, file)| file.exists()), "{second:?}");

            let persona = of_round(&repo, 2)
                .into_iter()
                .find(|body| body.review.as_ref().unwrap().persona == "security")
                .unwrap();
            let (status, body) = repo.fixture.call(
                "POST",
                &format!("/api/sessions/{}/unsettle", persona.id),
                None,
            );
            assert_eq!(status, 200, "{body}; {}", repo.fixture.log());
            let body: Value = serde_json::from_str(&body).unwrap();
            let terminal = body["terminal"].as_str().unwrap();
            let url = format!(
                "ws://127.0.0.1:{}/api/terminals/{terminal}",
                repo.fixture.port
            );
            let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
            let mut shown = String::new();
            let mut asked = false;
            while !shown.contains("It is on line 2.") {
                let next = tokio::time::timeout(Duration::from_secs(30), socket.next()).await;
                let Ok(Some(Ok(message))) = next else {
                    panic!("the answer never came: {next:?}; {shown:?}");
                };
                if let Message::Binary(bytes) = message {
                    shown.push_str(&String::from_utf8_lossy(&bytes));
                }
                if !asked && shown.contains("READY") {
                    asked = true;
                    socket
                        .send(Message::binary(&b"which line is it on?\r"[..]))
                        .await
                        .unwrap();
                }
            }
            assert!(shown.contains("which line is it on?"), "{shown}");
            for bound in ["Read,Grep,Glob", "--setting-sources", "--resume"] {
                assert!(shown.contains(bound), "{bound}: {shown}");
            }
            let resumed = of_round(&repo, 2)
                .into_iter()
                .find(|body| !body.state.is_ended())
                .unwrap();
            assert_eq!(resumed.review, persona.review);
            assert_eq!(resumed.conversation, persona.conversation);
        }

        fn incomplete_sessions(repo: &Repo, round: u32) -> Vec<Session> {
            wait_for("the incomplete review's sessions to settle", || {
                let held = of_round(repo, round);
                let whole = !held.is_empty()
                    && held.iter().all(|body| {
                        body.state.is_ended()
                            && body.review.as_ref().unwrap().outcome
                                == Some(ReviewOutcome::Incomplete)
                    });
                whole.then_some(held)
            })
        }

        #[test]
        fn an_incomplete_review_and_a_stopped_one_leave_the_last_finished_reviews_sessions() {
            let mut repo = resumable("action");
            let mut kept = raised("The total is wrong", "action");
            kept["from"] = json!(["n1"]);
            repo.answers(
                "The checker",
                &json!({"keep": [kept], "drop": [], "open": []}),
            );
            let asked = ["--persona", "security", "--pull-request", "7"];
            let out = repo.tried(&asked);
            printed(&out, &repo);
            let finished = settled(&repo, 1);
            let still_there = |repo: &Repo| {
                assert_eq!(settled(repo, 1), finished);
                assert!(
                    finished.iter().all(|(_, file)| file.exists()),
                    "{finished:?}"
                );
            };

            repo.answers("Security", &json!({"findings": 3}));
            fs::write(repo.answers.join("again"), "").unwrap();
            let out = repo.tried(&asked);
            let text = incomplete(&out, &repo);
            assert!(text.contains("its answer could not be read"), "{text}");
            incomplete_sessions(&repo, 2);
            still_there(&repo);

            fs::write(repo.answers.join("silent"), "").unwrap();
            let trying = repo
                .trying(&asked)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let workspace = wait_for("the third review's persona to be asked", || {
                of_round(&repo, 3)
                    .into_iter()
                    .find(|body| body.conversation.is_some())
                    .map(|body| body.workspace)
            });
            still_there(&repo);
            let (status, body) = repo.fixture.call(
                "POST",
                &format!("/api/workspaces/{workspace}/archive"),
                Some(json!({"force": true})),
            );
            assert!((200..300).contains(&status), "{status}: {body}");
            let out = trying.wait_with_output().unwrap();
            let text = incomplete(&out, &repo);
            assert!(text.contains("the review was stopped"), "{text}");
            incomplete_sessions(&repo, 3);
            still_there(&repo);
        }

        fn round_and_its_workspace(repo: &Repo, round: u32) -> Option<(Vec<Session>, bool)> {
            let records = repo.fixture.state()?;
            let sessions: Vec<Session> = records
                .iter()
                .filter_map(|record| match record {
                    AnyRecord::Session(one) => Some(one.body.clone()),
                    _ => None,
                })
                .filter(|body| body.review.as_ref().is_some_and(|r| r.round == round))
                .collect();
            let workspace = sessions.first()?.workspace;
            let there = records.iter().any(|record| match record {
                AnyRecord::Workspace(one) => !one.deleted && one.body.id == workspace,
                _ => false,
            });
            Some((sessions, there))
        }

        #[test]
        fn a_reviews_workspace_is_archived_before_its_outcome_is_written() {
            let mut repo = resumable("action");
            let mut kept = raised("The total is wrong", "action");
            kept["from"] = json!(["n1"]);
            repo.answers(
                "The checker",
                &json!({"keep": [kept], "drop": [], "open": []}),
            );
            let trying = repo
                .trying(&["--persona", "security", "--pull-request", "7"])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            wait_for("the running review's workspace to be listed", || {
                round_and_its_workspace(&repo, 1).filter(|(_, there)| *there)
            });

            let (sessions, there) = wait_for("the review's outcome to be written", || {
                round_and_its_workspace(&repo, 1).filter(|(sessions, _)| {
                    sessions
                        .iter()
                        .any(|body| body.review.as_ref().unwrap().outcome.is_some())
                })
            });

            assert!(!there, "{sessions:?}");
            let out = trying.wait_with_output().unwrap();
            printed(&out, &repo);
        }
    }
}

mod a_council_member_stored_with_an_account {
    use foundry_proto::factory::{
        AccountKind, AccountRecord, AccountStatus, AgentCan, AgentHeld, IdentityKey, MachineHeld,
        Plan, Provider,
    };
    use foundry_proto::ids::AccountId;
    use serde_json::{Value, json};

    use super::*;

    const NAMED: &str = "org/on-the-daemon@example.com";

    fn stored(fixture: &Fixture) -> Value {
        let db = rusqlite::Connection::open(fixture.home.path().join("store.sqlite")).unwrap();
        let text: String = db
            .query_row("SELECT settings FROM settings", [], |row| row.get(0))
            .unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn name_an_account(fixture: &Fixture) {
        let mut settings = stored(fixture);
        settings["council"]["members"] = json!([
            {
                "agent": { "provider": "grok", "model": "grok-4.5", "effort": "high" },
                "account": NAMED,
            },
            { "codex": { "model": "gpt-5.6", "effort": "high" } },
        ]);
        let db = rusqlite::Connection::open(fixture.home.path().join("store.sqlite")).unwrap();
        let changed = db
            .execute("UPDATE settings SET settings = ?1", [settings.to_string()])
            .unwrap();
        assert_eq!(changed, 1);
    }

    fn account(owner: MachineId, provider: Provider, email: &str) -> AccountRecord {
        let id = AccountId::random();
        AccountRecord {
            id,
            owner,
            provider,
            kind: AccountKind::Subscription,
            identity: IdentityKey::new("org", email),
            email: email.into(),
            plan: Plan::default(),
            directory: format!("/accounts/{id}"),
            default_login: false,
            status: AccountStatus::Ready,
            at_limit: None,
            removed: false,
        }
    }

    fn runs_seats(provider: Provider) -> AgentHeld {
        AgentHeld {
            provider,
            version: Some("9.0.0".into()),
            models: Vec::new(),
            seat: AgentCan {
                can: true,
                why: None,
                account_only: false,
            },
            build: AgentCan::default(),
            signed_in: None,
            accounts: false,
        }
    }

    fn holdings(owner: MachineId) -> Vec<FactoryRecord> {
        [
            FactoryBody::Held(MachineHeld {
                claude: Some(ClaudeCode {
                    version: Some("9.0.0".into()),
                }),
                sandbox: Some(true),
                agents: vec![runs_seats(Provider::Grok), runs_seats(Provider::Codex)],
                ..MachineHeld::default()
            }),
            FactoryBody::Account(account(owner, Provider::Grok, "on-the-peer@example.com")),
            FactoryBody::Account(account(owner, Provider::Codex, "on-the-peer@example.com")),
        ]
        .into_iter()
        .zip(1..)
        .map(|(body, version)| FactoryRecord {
            owner,
            version,
            body,
        })
        .collect()
    }

    fn missing(fixture: &Fixture) -> Option<String> {
        let (status, body) = fixture.call("GET", "/api/council/members", None);
        assert_eq!(status, 200, "{body}");
        assert!(!body.contains("on-the-daemon"), "{body}");
        let body: Value = serde_json::from_str(&body).unwrap();
        body["missing"].as_str().map(str::to_owned)
    }

    fn named_by_a_member(settings: &Value) -> Vec<Value> {
        let members = settings["council"]["members"].as_array().unwrap();
        assert_eq!(members.len(), 2, "{settings}");
        members
            .iter()
            .filter_map(|member| member.get("account").cloned())
            .collect()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn sits_on_another_signed_in_machine_and_loses_the_account_at_the_next_save() {
        let mut fixture = Fixture::new();
        let (conn, peer, _other) = keyed_peer_link_after(&mut fixture, |fixture, me| {
            let mut store = Store::open(fixture.home.path().join("store.sqlite")).unwrap();
            let named = account(me, Provider::Grok, "on-the-daemon@example.com");
            assert_eq!(named.identity.as_str(), NAMED);
            let version = store.own_next_factory_version().unwrap();
            store
                .apply_factory(
                    &FactoryRecord {
                        owner: me,
                        version,
                        body: FactoryBody::Account(named),
                    },
                    me,
                )
                .unwrap();
            drop(store);
            fixture.seed(|settings| settings.priority = vec![me]);
            name_an_account(fixture);
        })
        .await;
        tokio::task::block_in_place(|| {
            assert_eq!(named_by_a_member(&stored(&fixture)), [json!(NAMED)]);
            assert!(missing(&fixture).is_some());
        });

        send(
            &conn,
            &PeerMessage::FactoryRecords {
                protocol: PROTOCOL,
                records: holdings(peer),
            },
        )
        .await;

        let stays_online = tokio::spawn(async move {
            loop {
                send(&conn, &heartbeat()).await;
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });

        tokio::task::block_in_place(|| {
            let end = Instant::now() + WAIT;
            while let Some(lacks) = missing(&fixture) {
                assert!(Instant::now() < end, "the council lacks {lacks}");
                std::thread::sleep(Duration::from_millis(50));
            }

            let (status, body) = fixture.call(
                "POST",
                "/api/council/settings",
                Some(json!({
                    "members": [
                        { "agent": { "provider": "grok", "model": "grok-4.5", "effort": "low" } },
                        { "codex": { "model": "gpt-5.6", "effort": "high" } },
                    ],
                })),
            );
            assert_eq!(status, 200, "{body}");
            assert_eq!(missing(&fixture), None);

            stays_online.abort();
            fixture.stop();
            fixture.start();
            let settings = stored(&fixture);
            assert_eq!(
                settings["council"]["members"][0]["agent"]["effort"], "low",
                "{settings}"
            );
            assert_eq!(named_by_a_member(&settings), Vec::<Value>::new());
            assert_eq!(missing(&fixture), None);
        });
    }
}
