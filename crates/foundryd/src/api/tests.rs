//! The API against a real store, holder, fake agent and local bare repo, served on a loopback
//! port and called the way the UI calls it: plain HTTP and WebSockets.

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::hex::Hex;
use foundry_proto::ids::{MachineId, ProjectId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::messages::{Capabilities, MIN_PROTOCOL, PROTOCOL, PeerMessage, UiMessage};
use foundry_proto::record::{AnyRecord, Record, Session};
use foundry_proto::settings::{Machine, Project};
use foundry_proto::state::{SessionState, TerminalState};
use foundry_proto::units::Bytes;
use futures::future::BoxFuture;
use futures::{SinkExt as _, StreamExt as _};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio_tungstenite::tungstenite::{self, Message};

use super::*;
use crate::secrets::{GATEWAY, Kept, MemorySecrets, Secrets};
use crate::sessions::Sessions;
use crate::store::Store;
use crate::sync::{Conn, Dialer, OFFLINE_AFTER, Peers};
use crate::terminals::Terminals;
use crate::workspaces::{Dirty, Workspaces};

const WAIT: Duration = Duration::from_secs(20);
const MODEL: &str = "test-model";

/// `cargo test --workspace` builds the holder and the fake agent beside the test binary's
/// `deps` folder.
fn built(name: &str) -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let path = exe.parent().and_then(Path::parent).unwrap().join(name);
    assert!(
        path.exists(),
        "{} is not built: run `cargo test --workspace`",
        path.display()
    );
    path
}

/// A peer link that never opens, the API reads state, it does not sync, until a test opens it
/// to keep the far end of each link a call dials.
#[derive(Default)]
struct Dials {
    open: std::sync::atomic::AtomicBool,
    far: Mutex<Vec<Conn>>,
}

impl Dialer for Dials {
    fn dial(&self, _: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
        if !self.open.load(std::sync::atomic::Ordering::SeqCst) {
            return Box::pin(async { Err(std::io::Error::other("no peers in these tests")) });
        }
        let (near, far) = Conn::pair();
        self.far.lock().unwrap().push(far);
        Box::pin(async { Ok(near) })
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

/// One machine's daemon: the store, terminals, workspaces, sessions started with the fake
/// agent, the hook endpoint, and the API served on a loopback port. Dropping it closes every
/// holder left under the data directory.
struct Daemon {
    data: TempDir,
    remotes: TempDir,
    _home: TempDir,
    me: MachineId,
    key: String,
    store: Arc<Mutex<Store>>,
    terminals: Arc<Terminals>,
    workspaces: Arc<Workspaces>,
    sessions: Arc<Sessions>,
    peers: Peers,
    dials: Arc<Dials>,
    /// This machine's secret store, as the machine settings routes store into it.
    secrets: Arc<Kept<Flaky>>,
    /// Makes the store fail its next changes.
    failing: Arc<std::sync::atomic::AtomicBool>,
    reader: Arc<crate::gateway::Reader>,
    addr: SocketAddr,
    placements: Arc<crate::placement::Queue>,
    ui: Router,
    servers: Vec<tokio::task::JoinHandle<()>>,
}

/// A secret store in memory that refuses every change while `fail` is set.
#[derive(Default)]
struct Flaky {
    inner: MemorySecrets,
    fail: Arc<std::sync::atomic::AtomicBool>,
}

impl Flaky {
    fn failed(&self) -> Result<(), crate::secrets::SecretsError> {
        if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
            Err(crate::secrets::SecretsError::Unreadable {
                path: PathBuf::from("/secrets"),
            })
        } else {
            Ok(())
        }
    }
}

impl Secrets for Flaky {
    fn get(&self, name: &str) -> Result<Option<String>, crate::secrets::SecretsError> {
        self.inner.get(name)
    }

    fn set(&self, name: &str, value: &str) -> Result<(), crate::secrets::SecretsError> {
        self.failed()?;
        self.inner.set(name, value)
    }

    fn update(
        &self,
        name: &str,
        edit: crate::secrets::Edit<'_>,
    ) -> Result<(), crate::secrets::SecretsError> {
        self.failed()?;
        self.inner.update(name, edit)
    }

    fn names(&self) -> Result<Vec<String>, crate::secrets::SecretsError> {
        self.inner.names()
    }

    fn entries(
        &self,
    ) -> Result<std::collections::BTreeMap<String, String>, crate::secrets::SecretsError> {
        self.inner.entries()
    }
}

impl Daemon {
    /// A daemon whose sessions act out the fake agent `script`.
    async fn new(script: &str) -> Self {
        Self::start(script, built("foundry-holder"), &[]).await
    }

    /// A daemon that answers to the DNS names `names` besides `localhost`.
    async fn named(names: &[&str]) -> Self {
        Self::start(TURN, built("foundry-holder"), names).await
    }

    /// A daemon whose terminals start the holder at `holder`.
    async fn start(script: &str, holder: PathBuf, names: &[&str]) -> Self {
        Self::start_with(script, holder, names, false, None).await
    }

    /// A daemon whose secret store holds no gateway key, so session starts here are refused.
    async fn refusing_sessions() -> Self {
        Self::start_with(TURN, built("foundry-holder"), &[], true, None).await
    }

    async fn start_with(
        script: &str,
        holder: PathBuf,
        names: &[&str],
        keyless: bool,
        gh: Option<&Path>,
    ) -> Self {
        Self::start_with_url(
            script,
            holder,
            names,
            keyless,
            gh,
            Some("http://127.0.0.1:9/gateway"),
        )
        .await
    }

    async fn without_install_url() -> Self {
        Self::start_with_url(TURN, built("foundry-holder"), &[], false, None, None).await
    }

    async fn start_with_url(
        script: &str,
        holder: PathBuf,
        names: &[&str],
        keyless: bool,
        gh: Option<&Path>,
        gateway_url: Option<&str>,
    ) -> Self {
        // A Unix socket path is at most about 100 bytes, which the system's own temporary
        // folder on macOS would take most of.
        let data = tempfile::Builder::new()
            .prefix("fa")
            .tempdir_in(crate::test_temp::test_temp_root())
            .unwrap();
        let script_path = data.path().join("script.yaml");
        std::fs::write(&script_path, script).unwrap();
        let home = tempfile::tempdir().unwrap();
        let held = home.path().join(".claude/skills/factory-build");
        std::fs::create_dir_all(&held).unwrap();
        std::fs::write(
            held.join("SKILL.md"),
            "---\nname: factory-build\ndescription: build\n---\nbody\n",
        )
        .unwrap();
        let key = format!("gw-key-{}", uuid::Uuid::new_v4());
        let flaky = Flaky::default();
        let failing = flaky.fail.clone();
        let secrets = Arc::new(Kept::new(flaky));
        if !keyless {
            secrets.set(GATEWAY, &key).unwrap();
        }
        let dials = Arc::new(Dials::default());
        let listener = bind("127.0.0.1:0".parse().unwrap()).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let node = crate::daemon::build(crate::daemon::NodeConfig {
            home: data.path().to_path_buf(),
            port: addr.port(),
            secrets: secrets.clone(),
            exe: std::env::current_exe().unwrap_or_default(),
            holder,
            claude_json: home.path().join(".claude.json"),
            gateway_url: gateway_url.map(str::to_owned),
            gateway_keys: foundry_proto::factory::KeysMode::Static,
            clock: crate::clock::system(),
            sandbox: None,
            seams: crate::daemon::Seams {
                codex: Some(vec!["false".into()]),
                agy: Some(vec!["false".into()]),
                grok: Some(vec!["false".into()]),
                claude: Some(vec![
                    built("foundry-fake-agent").to_string_lossy().into_owned(),
                    "--script".into(),
                    script_path.to_string_lossy().into_owned(),
                ]),
                latest: None,
                installers: Some(crate::cli_install::Installers::stand_in(
                    &home.path().join("install.sh"),
                )),
                grok_open: None,
                sign_in: Some(vec!["false".into()]),
                dialer: Some(dials.clone()),
                host_names: Some(names.iter().map(|n| (*n).to_owned()).collect()),
                user_home: Some(home.path().to_path_buf()),
                tailscale: None,
                stop: Some(crate::sync::call::Stop::new(|| {})),
                gh: gh.map(Path::to_path_buf),
                github: Some(Arc::new(github_sign_in_routes::Offline)),
            },
        })
        .await
        .unwrap();
        let served = node.app.clone();
        let servers = vec![
            tokio::spawn(async move {
                axum::serve(
                    listener,
                    served.into_make_service_with_connect_info::<SocketAddr>(),
                )
                .await
                .unwrap();
            }),
            tokio::spawn(node.api.clone().place_waiting()),
        ];
        Daemon {
            data,
            remotes: tempfile::tempdir().unwrap(),
            _home: home,
            me: node.me,
            key,
            store: node.store,
            terminals: node.api.terminals.clone(),
            workspaces: node.api.workspaces.clone(),
            sessions: node.sessions,
            peers: node.peers,
            dials,
            secrets,
            failing,
            reader: node.gateway,
            addr,
            placements: node.api.placements.clone(),
            ui: node.ui,
            servers,
        }
    }

    /// A project in the shared settings whose remote, a local bare repo, has one commit on
    /// `main`.
    fn project(&self) -> ProjectId {
        self.project_with(&[])
    }

    /// [`Self::project`] whose commit also holds `files`, as (path, text).
    fn project_with(&self, files: &[(&str, &str)]) -> ProjectId {
        let project = ProjectId::random();
        let root = self.remotes.path().join(project.to_string());
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "--bare", "remote.git"]);
        git(&root, &["clone", "-q", "remote.git", "src"]);
        let src = root.join("src");
        std::fs::write(src.join("README"), "demo\n").unwrap();
        for (path, text) in files {
            let path = src.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
        }
        git(&src, &["add", "."]);
        git(&src, &["commit", "-q", "-m", "first"]);
        git(&src, &["push", "-q", "origin", "main"]);
        self.add_project(Project {
            id: project,
            name: "demo".into(),
            repo: root.join("remote.git").to_string_lossy().into_owned(),
        });
        project
    }

    fn add_project(&self, project: Project) {
        let mut store = self.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.projects.push(project);
        assert!(store.apply_settings(settings).unwrap());
    }

    /// A machine in the shared settings, so a link from it is accepted.
    fn add_machine(&self) -> MachineId {
        let id = MachineId::random();
        let mut store = self.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.machines.push(Machine {
            id,
            name: "peer".into(),
            address: "100.64.0.9".into(),
            key: Hex::default(),
        });
        assert!(store.apply_settings(settings).unwrap());
        id
    }

    fn host(&self) -> String {
        self.addr.to_string()
    }

    fn ws_url(&self, path: &str) -> String {
        format!("ws://{}{path}", self.addr)
    }

    /// `method path` with `body` as JSON, from a same-site caller with no `Origin`.
    async fn call(&self, method: &str, path: &str, body: Option<serde_json::Value>) -> Reply {
        let host = self.host();
        self.raw(method, path, &[("Host", host.as_str())], body)
            .await
    }

    /// `method path` with exactly `headers`, plus the body's own.
    async fn raw(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<serde_json::Value>,
    ) -> Reply {
        let mut headers = headers.to_vec();
        if body.is_some() {
            headers.push(("Content-Type", "application/json"));
        }
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        self.send(method, path, &headers, &body).await
    }

    /// `method path` with exactly `headers` and `body`, and a Content-Length of the body's.
    async fn send(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Reply {
        let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
        let mut request = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
        for (name, value) in headers {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        request.push_str(&format!("Content-Length: {}\r\n\r\n{body}", body.len()));
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        tokio::time::timeout(WAIT, stream.read_to_end(&mut response))
            .await
            .expect("the API answers in time")
            .unwrap();
        let response = String::from_utf8_lossy(&response).into_owned();
        let (head, body) = response.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        let headers = head
            .lines()
            .skip(1)
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_owned()))
            .collect();
        Reply {
            status,
            headers,
            body: body.to_owned(),
        }
    }

    async fn create_workspace(&self, project: ProjectId, name: &str) -> WorkspaceId {
        let reply = self
            .call(
                "POST",
                "/api/workspaces",
                Some(serde_json::json!({"project": project, "base": "main", "name": name})),
            )
            .await;
        assert_eq!(reply.status, 201, "{}", reply.body);
        reply.id()
    }

    /// Opens the events socket and reads its first message, the full state.
    async fn events(&self) -> (Socket, Vec<AnyRecord>) {
        let (mut socket, _) = tokio_tungstenite::connect_async(self.ws_url("/api/events"))
            .await
            .unwrap();
        match next_message(&mut socket).await {
            UiMessage::State { records, .. } => (socket, records),
            other => panic!("the first message is not the state: {other:?}"),
        }
    }

    fn records(&self) -> Vec<AnyRecord> {
        self.store.lock().unwrap().since(self.me, 0).unwrap()
    }

    /// The hook token of every session started, read from the curl configs that hold them.
    fn hook_tokens(&self) -> Vec<String> {
        let dir = self.data.path().join("sessions");
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "curl"))
            .map(|e| {
                let text = std::fs::read_to_string(e.path()).unwrap();
                let token = text
                    .split("Bearer ")
                    .nth(1)
                    .expect("the curl config holds a bearer token");
                token.split(['"', '\n']).next().unwrap().to_owned()
            })
            .collect()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        use std::io::Write as _;
        for server in &self.servers {
            server.abort();
        }
        let Ok(entries) = std::fs::read_dir(self.data.path().join("terminals")) else {
            return;
        };
        for entry in entries.flatten() {
            if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(entry.path()) {
                let _ = stream.write_all(&foundry_holder::protocol::Request::Close.encode());
            }
        }
    }
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Reply {
    status: u16,
    /// Each header as sent, its name in lower case.
    headers: Vec<(String, String)>,
    body: String,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(sent, _)| sent == name)
            .map(|(_, value)| value.as_str())
    }

    fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("{e}: {}", self.body))
    }

    fn id<T: serde::de::DeserializeOwned>(&self) -> T {
        serde_json::from_value(self.json()["id"].clone()).unwrap()
    }
}

/// The next text frame on an events socket, as sent.
async fn next_text(socket: &mut Socket) -> String {
    loop {
        let frame = tokio::time::timeout(WAIT, socket.next())
            .await
            .expect("an event arrives in time")
            .expect("the socket stays open")
            .unwrap();
        if let Message::Text(text) = frame {
            return text.as_str().to_owned();
        }
    }
}

/// The next frame on an events socket, as a UI message.
async fn next_message(socket: &mut Socket) -> UiMessage {
    serde_json::from_str(&next_text(socket).await).unwrap()
}

/// Reads events until `done` says the records seen so far are enough, and returns them all.
async fn until_seen(socket: &mut Socket, done: impl Fn(&[AnyRecord]) -> bool) -> Vec<AnyRecord> {
    let mut seen = Vec::new();
    while !done(&seen) {
        match next_message(socket).await {
            UiMessage::Record { record, .. } => seen.push(record),
            UiMessage::State { records, .. } => seen.extend(records),
            UiMessage::Settings { .. }
            | UiMessage::FactoryStatus { .. }
            | UiMessage::Held { .. }
            | UiMessage::HostRecords { .. } => {}
        }
    }
    seen
}

fn session_states(records: &[AnyRecord], id: SessionId) -> Vec<SessionState> {
    let mut states: Vec<SessionState> = records
        .iter()
        .filter_map(|r| match r {
            AnyRecord::Session(s) if s.body.id == id => Some(s.body.state),
            _ => None,
        })
        .collect();
    states.dedup();
    states
}

/// A session that reports a prompt, then the turn's end, a second apart, and waits for input.
const TURN: &str = "
- sleep_ms: 1000
- hook: {event: UserPromptSubmit}
- sleep_ms: 1000
- hook: {event: Stop}
- wait_input
";

// --- binding ---

#[test]
fn only_loopback_and_tailscale_addresses_are_allowed() {
    let allowed_ips = [
        "127.0.0.1",
        "127.255.0.9",
        "::1",
        "100.64.0.1",
        "100.127.255.255",
        "fd7a:115c:a1e0::1",
        "fd7a:115c:a1e0:ffff::9",
        "::ffff:127.0.0.1",
        "::ffff:100.100.1.1",
    ];
    for ip in allowed_ips {
        assert!(allowed(ip.parse().unwrap()), "{ip} is refused");
    }
    let refused_ips = [
        "0.0.0.0",
        "::",
        "10.0.0.1",
        "192.168.1.20",
        "100.63.255.255",
        "100.128.0.0",
        "8.8.8.8",
        "fd7a:115c:a1e1::1",
        "fe80::1",
        "::ffff:8.8.8.8",
    ];
    for ip in refused_ips {
        assert!(!allowed(ip.parse().unwrap()), "{ip} is allowed");
    }
}

#[tokio::test]
async fn binding_to_every_address_fails_naming_the_rule() {
    for addr in ["0.0.0.0:0", "[::]:0", "192.168.1.20:0"] {
        let error = bind(addr.parse().unwrap())
            .await
            .expect_err("bound to an address that is not allowed")
            .to_string();
        for part in [
            "loopback",
            "Tailscale",
            "100.64.0.0/10",
            "fd7a:115c:a1e0::/48",
        ] {
            assert!(error.contains(part), "{error:?} does not name {part}");
        }
        let ip = addr.parse::<SocketAddr>().unwrap().ip();
        assert!(
            error.contains(&ip.to_string()),
            "{error:?} does not name {ip}"
        );
    }
}

#[tokio::test]
async fn binding_to_loopback_serves() {
    let listener = bind("127.0.0.1:0".parse().unwrap()).await.unwrap();
    assert_eq!(
        listener.local_addr().unwrap().ip(),
        "127.0.0.1".parse::<IpAddr>().unwrap()
    );
}

// --- callers ---

#[test]
fn a_host_is_trusted_only_when_it_names_this_machine() {
    let names = vec![
        "trilogy-mac".to_owned(),
        "trilogy-mac.tail1234.ts.net".to_owned(),
    ];
    for host in [
        "127.0.0.1:7433",
        "[::1]:7433",
        "localhost:7433",
        "LOCALHOST",
        "100.100.1.2:7433",
        "[fd7a:115c:a1e0::5]:7433",
        "trilogy-mac:7433",
        "TRILOGY-MAC.:7433",
        "trilogy-mac.tail1234.ts.net:7433",
        "trilogy-mac.tail1234.ts.net.",
    ] {
        assert!(trusted_host(host, &names), "{host} is refused");
    }
    for host in [
        "evil.example:7433",
        "evil.example",
        "foo:7433",
        "vps.tail1234.ts.net",
        "other.tail1234.ts.net:7433",
        "8.8.8.8:7433",
        "[2001:db8::1]:7433",
        "ts.net.evil.example",
        "",
    ] {
        assert!(!trusted_host(host, &names), "{host} is trusted");
    }
    assert!(trusted_host("localhost", &[]));
    assert!(!trusted_host("trilogy-mac", &[]), "no names are listed");
}

#[tokio::test]
async fn only_a_name_the_machine_lists_is_trusted_in_a_host() {
    let alone = Daemon::new(TURN).await;
    let named = Daemon::named(&["foo", "vps.tail1234.ts.net"]).await;
    for host in ["foo:7433", "vps.tail1234.ts.net"] {
        let origin = format!("http://{host}");
        let reply = alone
            .raw(
                "GET",
                "/api/state",
                &[("Host", host), ("Origin", &origin)],
                None,
            )
            .await;
        assert_eq!(reply.status, 403, "{host}: {}", reply.body);
        let reply = named
            .raw(
                "GET",
                "/api/state",
                &[("Host", host), ("Origin", &origin)],
                None,
            )
            .await;
        assert_eq!(reply.status, 200, "{host}: {}", reply.body);
    }
    let reply = named
        .raw("GET", "/api/state", &[("Host", "FOO.:7433")], None)
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let reply = named
        .raw("GET", "/api/state", &[("Host", "bar:7433")], None)
        .await;
    assert_eq!(reply.status, 403, "{}", reply.body);
}

#[tokio::test]
async fn a_request_from_another_site_is_refused() {
    let daemon = Daemon::new(TURN).await;
    let host = daemon.host();
    let same = format!("http://{host}");

    let reply = daemon
        .raw(
            "GET",
            "/api/state",
            &[("Host", &host), ("Origin", &same)],
            None,
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);

    for origin in ["http://evil.example", "null", "http://127.0.0.1:1"] {
        let reply = daemon
            .raw(
                "GET",
                "/api/state",
                &[("Host", &host), ("Origin", origin)],
                None,
            )
            .await;
        assert_eq!(reply.status, 403, "Origin {origin}: {}", reply.body);
        assert!(reply.body.contains("site"), "{}", reply.body);
    }
    let project = daemon.project();
    let reply = daemon
        .raw(
            "POST",
            "/api/workspaces",
            &[("Host", &host), ("Origin", "http://evil.example")],
            Some(serde_json::json!({"project": project, "base": "main", "name": "x"})),
        )
        .await;
    assert_eq!(reply.status, 403, "{}", reply.body);
    assert!(
        daemon.records().is_empty(),
        "a refused create made a workspace"
    );
}

#[tokio::test]
async fn the_ui_learns_which_machine_serves_it() {
    let daemon = Daemon::new(TURN).await;
    let reply = daemon.call("GET", "/api/machine", None).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let body: serde_json::Value = serde_json::from_str(&reply.body).unwrap();
    assert_eq!(body, serde_json::json!({"id": daemon.me.to_string()}));
}

#[tokio::test]
async fn an_offline_machine_says_why_and_a_check_dials_it_now() {
    let daemon = Daemon::new(TURN).await;
    let peer = daemon.add_machine();
    let json = |reply: &Reply| serde_json::from_str::<serde_json::Value>(&reply.body).unwrap();

    let reply = daemon
        .call("GET", &format!("/api/machines/{peer}/link"), None)
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(
        json(&reply),
        serde_json::json!({"online": false, "why": null, "ago_secs": null})
    );

    let reply = daemon
        .call("POST", &format!("/api/machines/{peer}/check"), None)
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(
        json(&reply),
        serde_json::json!({"reached": false, "why": "no peers in these tests"})
    );

    let reply = daemon
        .call("GET", &format!("/api/machines/{peer}/link"), None)
        .await;
    assert_eq!(
        json(&reply),
        serde_json::json!({"online": false, "why": "no peers in these tests", "ago_secs": 0}),
        "the failed check is the latest trouble"
    );

    let me = daemon.me;
    daemon.list_me("here");
    let reply = daemon
        .call("GET", &format!("/api/machines/{me}/link"), None)
        .await;
    assert_eq!(
        json(&reply),
        serde_json::json!({"online": true, "why": null, "ago_secs": null})
    );

    let stranger = MachineId::random();
    for (method, path) in [("GET", "link"), ("POST", "check")] {
        let reply = daemon
            .call(method, &format!("/api/machines/{stranger}/{path}"), None)
            .await;
        assert_eq!(reply.status, 404, "{method} {path}: {}", reply.body);
    }
}

#[tokio::test]
async fn a_request_naming_another_host_is_refused() {
    // What a page whose name was rebound to this machine's address sends.
    let daemon = Daemon::new(TURN).await;
    let reply = daemon
        .raw(
            "GET",
            "/api/state",
            &[
                ("Host", "evil.example:7433"),
                ("Origin", "http://evil.example:7433"),
            ],
            None,
        )
        .await;
    assert_eq!(reply.status, 403, "{}", reply.body);
    assert!(reply.body.contains("evil.example"), "{}", reply.body);
    let reply = daemon.raw("GET", "/api/state", &[], None).await;
    assert_eq!(reply.status, 403, "no Host: {}", reply.body);
}

#[tokio::test]
async fn a_socket_opened_from_another_site_is_refused() {
    let daemon = Daemon::new(TURN).await;
    let mut request =
        tungstenite::client::IntoClientRequest::into_client_request(daemon.ws_url("/api/events"))
            .unwrap();
    request
        .headers_mut()
        .insert("Origin", "http://evil.example".parse().unwrap());
    match tokio_tungstenite::connect_async(request).await {
        Err(tungstenite::Error::Http(response)) => assert_eq!(response.status(), 403),
        other => panic!("the socket was not refused: {other:?}"),
    }
}

// --- state and events ---

#[tokio::test]
async fn state_is_every_record_and_the_settings() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "fix login").await;

    let reply = daemon.call("GET", "/api/state", None).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    match serde_json::from_str::<UiMessage>(&reply.body).unwrap() {
        UiMessage::State {
            records, settings, ..
        } => {
            assert!(settings.project(project).is_some());
            assert!(records.iter().any(
                |r| matches!(r, AnyRecord::Workspace(w) if w.body.id == workspace && w.owner == daemon.me)
            ));
        }
        other => panic!("not the state: {other:?}"),
    }
}

#[tokio::test]
async fn state_carries_the_machines_the_daemon_hears_this_one_included() {
    let daemon = Daemon::new(TURN).await;

    let reply = daemon.call("GET", "/api/state", None).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    match serde_json::from_str::<UiMessage>(&reply.body).unwrap() {
        UiMessage::State { online, .. } => {
            let online = online.expect("the state carries the online set");
            assert!(online.contains(&daemon.me), "{online:?}");
        }
        other => panic!("not the state: {other:?}"),
    }

    let (mut socket, _) = tokio_tungstenite::connect_async(daemon.ws_url("/api/events"))
        .await
        .unwrap();
    match next_message(&mut socket).await {
        UiMessage::State { online, .. } => {
            let online = online.expect("the events socket's state carries the online set");
            assert!(online.contains(&daemon.me), "{online:?}");
        }
        other => panic!("the first message is not the state: {other:?}"),
    }
}

/// Writes `held` as `daemon`'s own record, at the next version.
fn write_held(daemon: &Daemon, held: &foundry_proto::factory::MachineHeld) {
    let mut store = daemon.store.lock().unwrap();
    let version = store.own_next_factory_version().unwrap();
    let record = foundry_proto::factory::FactoryRecord {
        owner: daemon.me,
        version,
        body: foundry_proto::factory::FactoryBody::Held(held.clone()),
    };
    assert_eq!(
        store.apply_factory(&record, daemon.me).unwrap(),
        crate::store::Applied::Stored
    );
}

fn holds(login: &str) -> foundry_proto::factory::MachineHeld {
    foundry_proto::factory::MachineHeld {
        agents: Vec::new(),
        unread_agents: Vec::new(),
        writes_lessons: false,
        sandbox: Some(true),
        sandbox_reason: None,
        vims: None,
        logins: vec![login.into()],
        skill: true,
        default: Some(login.into()),
        gateway: Some(foundry_proto::factory::GatewayKeys {
            key: true,
            management: false,
            url: foundry_proto::factory::GatewayUrlSource::None,
        }),
        review: false,
        notify_webhook: None,
        session_keys: None,
        claude: None,
        hub: None,
        skipped: Vec::new(),
        unheard: Vec::new(),
        cli_updates: Vec::new(),
    }
}

#[tokio::test]
async fn the_first_events_frame_holds_what_each_machine_holds_and_the_protocols() {
    let daemon = Daemon::new(TURN).await;
    write_held(&daemon, &holds("os-factory"));

    let (mut socket, _) = tokio_tungstenite::connect_async(daemon.ws_url("/api/events"))
        .await
        .unwrap();
    match next_message(&mut socket).await {
        UiMessage::State {
            held,
            protocols,
            capabilities,
            ..
        } => {
            assert_eq!(held.get(&daemon.me), Some(&holds("os-factory")), "{held:?}");
            assert_eq!(protocols.get(&daemon.me), Some(&PROTOCOL), "{protocols:?}");
            assert_eq!(
                capabilities.get(&daemon.me),
                Some(&Capabilities {
                    machine_settings: true,
                    hosts: true,
                    start_choices: true,
                    council_settle: true
                }),
                "{capabilities:?}"
            );
        }
        other => panic!("the first message is not the state: {other:?}"),
    }
}

#[tokio::test]
async fn the_first_events_frame_says_each_machines_status_and_which_acts() {
    let daemon = Daemon::new(TURN).await;
    let (mut socket, _) = tokio_tungstenite::connect_async(daemon.ws_url("/api/events"))
        .await
        .unwrap();
    match next_message(&mut socket).await {
        UiMessage::State { status, acting, .. } => {
            assert_eq!(
                status.get(&daemon.me),
                Some(&foundry_proto::messages::MachineStatus::Online),
                "{status:?}"
            );
            assert_eq!(acting, Some(daemon.me));
        }
        other => panic!("the first message is not the state: {other:?}"),
    }
}

#[tokio::test]
async fn a_settings_frame_says_which_machine_acts() {
    let daemon = Daemon::new(TURN).await;
    let (mut socket, _) = daemon.events().await;
    daemon.project();
    loop {
        if let UiMessage::Settings { acting, .. } = next_message(&mut socket).await {
            assert_eq!(acting, Some(daemon.me));
            break;
        }
    }
}

#[tokio::test]
async fn a_settings_frame_names_the_acting_machine_by_the_new_priority() {
    let daemon = Daemon::new(TURN).await;
    let peer = daemon.add_machine();
    let (mine, theirs) = Conn::pair();
    let peers = daemon.peers.clone();
    tokio::spawn(async move { peers.accept(theirs).await });
    for message in [
        PeerMessage::Hello {
            protocol: PROTOCOL,
            machine: peer,
            versions: Default::default(),
            factory_versions: BTreeMap::new(),
            newer_kinds: None,
        },
        PeerMessage::Records {
            protocol: PROTOCOL,
            records: Vec::new(),
        },
    ] {
        mine.send
            .send(serde_json::to_string(&message).unwrap())
            .await
            .unwrap();
    }
    let started = tokio::time::Instant::now();
    while !daemon.peers.online().contains(&peer) {
        assert!(started.elapsed() < WAIT, "the peer is never heard from");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (mut socket, _) = daemon.events().await;
    for (priority, first) in [
        (vec![peer, daemon.me], peer),
        (vec![daemon.me, peer], daemon.me),
    ] {
        {
            let mut store = daemon.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.priority = priority;
            assert!(store.apply_settings(settings).unwrap());
        }
        loop {
            if let UiMessage::Settings { acting, .. } = next_message(&mut socket).await {
                assert_eq!(acting, Some(first));
                break;
            }
        }
    }
}

#[tokio::test]
async fn the_placement_preview_names_this_machine_with_its_room() {
    let daemon = Daemon::new(TURN).await;
    let reply = daemon.call("GET", "/api/placements/preview", None).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let body = reply.json();
    assert!(
        body["room"][daemon.me.to_string()]["kind"].is_string(),
        "{body}"
    );
    assert!(body["reasons"].is_array(), "{body}");
    assert!(body.get("pick").is_some(), "{body}");
}

#[tokio::test]
async fn a_held_change_arrives_as_one_held_frame() {
    let daemon = Daemon::new(TURN).await;
    let (mut socket, _) = daemon.events().await;

    write_held(&daemon, &holds("os-factory"));
    let frames = frames_within(&mut socket, 5 * EVENTS_EVERY).await;
    let helds: Vec<_> = frames
        .iter()
        .filter_map(|frame| match frame {
            UiMessage::Held {
                protocol,
                machine,
                held,
            } => Some((*protocol, *machine, held.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        helds,
        [(PROTOCOL, daemon.me, holds("os-factory"))],
        "{frames:?}"
    );
}

/// Spoils the stored held row of `daemon`, as a newer build's would be after a rollback.
fn spoil_held(daemon: &Daemon) {
    spoil_held_of(daemon, daemon.me);
}

/// Spoils the stored held row of `machine`, and no other.
fn spoil_held_of(daemon: &Daemon, machine: MachineId) {
    let record = format!(
        r#"{{"owner":"{machine}","version":1,"kind":"machine_held","body":{{"logins":5,"skill":true}}}}"#
    );
    let changed = rusqlite::Connection::open(daemon.data.path().join("store.sqlite"))
        .unwrap()
        .execute(
            "UPDATE factory_records SET record = ?1 WHERE kind = 'machine_held' AND id = ?2",
            [record, machine.to_string()],
        )
        .unwrap();
    assert_eq!(changed, 1);
}

/// Writes `held` as `machine`'s record, at version 1, as a peer's arriving.
fn write_held_of(daemon: &Daemon, machine: MachineId, held: &foundry_proto::factory::MachineHeld) {
    let record = foundry_proto::factory::FactoryRecord {
        owner: machine,
        version: 1,
        body: foundry_proto::factory::FactoryBody::Held(held.clone()),
    };
    daemon
        .store
        .lock()
        .unwrap()
        .apply_factory(&record, machine)
        .unwrap();
}

fn held_frames(frames: &[UiMessage]) -> Vec<(MachineId, foundry_proto::factory::MachineHeld)> {
    frames
        .iter()
        .filter_map(|frame| match frame {
            UiMessage::Held { machine, held, .. } => Some((*machine, held.clone())),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn the_state_holds_the_readable_records_when_another_cannot_be_read() {
    let daemon = Daemon::new(TURN).await;
    let other = MachineId::random();
    write_held(&daemon, &holds("os-factory"));
    write_held_of(&daemon, other, &holds("elsewhere"));
    spoil_held(&daemon);

    let reply = daemon.call("GET", "/api/state", None).await;

    assert_eq!(reply.status, 200, "{}", reply.body);
    match serde_json::from_str::<UiMessage>(&reply.body).unwrap() {
        UiMessage::State { held, .. } => {
            assert_eq!(held, [(other, holds("elsewhere"))].into(), "{held:?}")
        }
        other => panic!("not the state: {other:?}"),
    }
}

#[tokio::test]
async fn events_hold_the_readable_records_and_send_their_changes_while_another_cannot_be_read() {
    let daemon = Daemon::new(TURN).await;
    let other = MachineId::random();
    write_held(&daemon, &holds("os-factory"));
    write_held_of(&daemon, other, &holds("elsewhere"));
    spoil_held(&daemon);

    let (mut socket, _) = tokio_tungstenite::connect_async(daemon.ws_url("/api/events"))
        .await
        .unwrap();
    match next_message(&mut socket).await {
        UiMessage::State { held, .. } => {
            assert_eq!(held, [(other, holds("elsewhere"))].into(), "{held:?}")
        }
        other => panic!("the first message is not the state: {other:?}"),
    }

    let record = foundry_proto::factory::FactoryRecord {
        owner: other,
        version: 2,
        body: foundry_proto::factory::FactoryBody::Held(holds("changed")),
    };
    daemon
        .store
        .lock()
        .unwrap()
        .apply_factory(&record, other)
        .unwrap();
    let frames = frames_within(&mut socket, 5 * EVENTS_EVERY).await;
    assert_eq!(
        held_frames(&frames),
        [(other, holds("changed"))],
        "{frames:?}"
    );
}

#[tokio::test]
async fn the_state_answers_without_the_held_records_when_one_cannot_be_read() {
    let daemon = Daemon::new(TURN).await;
    write_held(&daemon, &holds("os-factory"));
    spoil_held(&daemon);

    let reply = daemon.call("GET", "/api/state", None).await;

    assert_eq!(reply.status, 200, "{}", reply.body);
    assert!(reply.json().get("held").is_none(), "{}", reply.body);
    assert!(reply.json().get("protocols").is_some(), "{}", reply.body);
}

#[tokio::test]
async fn events_go_on_while_a_held_record_cannot_be_read() {
    let daemon = Daemon::new(TURN).await;
    write_held(&daemon, &holds("os-factory"));
    spoil_held(&daemon);

    let (mut socket, _) = tokio_tungstenite::connect_async(daemon.ws_url("/api/events"))
        .await
        .unwrap();
    match next_message(&mut socket).await {
        UiMessage::State { held, .. } => assert!(held.is_empty(), "{held:?}"),
        other => panic!("the first message is not the state: {other:?}"),
    }
    // A factory record written elsewhere makes the socket look at the held rows again: the
    // readable one is sent, the spoiled one is not.
    let other = MachineId::random();
    write_held_of(&daemon, other, &holds("elsewhere"));
    let frames = frames_within(&mut socket, 3 * EVENTS_EVERY).await;
    assert_eq!(
        held_frames(&frames),
        [(other, holds("elsewhere"))],
        "{frames:?}"
    );

    let later = peer_session(other, 2, SessionState::Idle);
    daemon.store.lock().unwrap().apply(&later, other).unwrap();
    match next_message(&mut socket).await {
        UiMessage::Record { record, .. } => assert_eq!(record, later),
        other => panic!("the socket did not go on: {other:?}"),
    }

    // A readable record written over the spoiled one is sent once it is read.
    write_held(&daemon, &holds("fixed"));
    let frames = frames_within(&mut socket, 3 * EVENTS_EVERY).await;
    assert_eq!(
        held_frames(&frames),
        [(daemon.me, holds("fixed"))],
        "{frames:?}"
    );
}

#[tokio::test]
async fn a_held_record_that_can_no_longer_be_read_sends_the_state_again_without_it() {
    let daemon = Daemon::new(TURN).await;
    let other = MachineId::random();
    write_held(&daemon, &holds("os-factory"));
    write_held_of(&daemon, other, &holds("elsewhere"));
    let (mut socket, _) = tokio_tungstenite::connect_async(daemon.ws_url("/api/events"))
        .await
        .unwrap();
    match next_message(&mut socket).await {
        UiMessage::State { held, .. } => assert_eq!(held.len(), 2, "{held:?}"),
        other => panic!("the first message is not the state: {other:?}"),
    }

    // The UI holds this machine's record, which can no longer be read: no held frame can take
    // it away, so the state is sent again without it.
    spoil_held(&daemon);
    let third = MachineId::random();
    write_held_of(&daemon, third, &holds("third"));
    let frames = frames_within(&mut socket, 5 * EVENTS_EVERY).await;

    let states: Vec<_> = frames
        .iter()
        .filter_map(|frame| match frame {
            UiMessage::State { held, .. } => Some(held.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        states,
        [[(other, holds("elsewhere")), (third, holds("third"))].into()],
        "{frames:?}"
    );
    assert_eq!(held_frames(&frames), [], "{frames:?}");
}

#[test]
fn a_held_read_that_fails_otherwise_than_on_a_record_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("foundry.db");
    let mut store = Store::open(&path).unwrap();
    let (a, b) = (MachineId::random(), MachineId::random());
    // The rows are read in the order of their ids: the first one fails as JSON, which the store's
    // read leaves out, and the second fails as a column that is no text, which fails the read.
    let (first, second) = if a.to_string() < b.to_string() {
        (a, b)
    } else {
        (b, a)
    };
    for machine in [first, second] {
        let record = foundry_proto::factory::FactoryRecord {
            owner: machine,
            version: 1,
            body: foundry_proto::factory::FactoryBody::Held(holds("os-factory")),
        };
        store.apply_factory(&record, machine).unwrap();
    }
    let db = rusqlite::Connection::open(&path).unwrap();
    let spoiled = format!(
        r#"{{"owner":"{first}","version":1,"kind":"machine_held","body":{{"logins":5,"skill":true}}}}"#
    );
    db.execute(
        "UPDATE factory_records SET record = ?1 WHERE kind = 'machine_held' AND id = ?2",
        [spoiled, first.to_string()],
    )
    .unwrap();
    db.execute(
        "UPDATE factory_records SET record = X'00' WHERE kind = 'machine_held' AND id = ?1",
        [second.to_string()],
    )
    .unwrap();
    assert!(matches!(store.helds(), Err(StoreError::Sqlite(_))));

    match read_helds(&mut store) {
        Err(StoreError::Sqlite(_)) => {}
        other => panic!("not the column's error: {other:?}"),
    }
}

#[tokio::test]
async fn a_held_the_state_carries_is_not_sent_again_as_a_held_frame() {
    let daemon = Daemon::new(TURN).await;
    write_held(&daemon, &holds("os-factory"));
    let (mut socket, _) = tokio_tungstenite::connect_async(daemon.ws_url("/api/events"))
        .await
        .unwrap();
    match next_message(&mut socket).await {
        UiMessage::State { held, .. } => assert_eq!(held.len(), 1),
        other => panic!("the first message is not the state: {other:?}"),
    }

    // A factory record is written after the state, so the held records are read again: only the
    // one the state did not carry is sent.
    let other = MachineId::random();
    write_held_of(&daemon, other, &holds("elsewhere"));
    let frames = frames_within(&mut socket, 3 * EVENTS_EVERY).await;

    assert_eq!(
        held_frames(&frames),
        [(other, holds("elsewhere"))],
        "{frames:?}"
    );
}

#[tokio::test]
async fn a_link_opening_sends_the_state_again_with_the_new_protocols() {
    let daemon = Daemon::new(TURN).await;
    let peer = daemon.add_machine();
    let (mut socket, _) = daemon.events().await;

    let (mine, theirs) = Conn::pair();
    let peers = daemon.peers.clone();
    tokio::spawn(async move { peers.accept(theirs).await });
    let hello = PeerMessage::Hello {
        protocol: MIN_PROTOCOL,
        machine: peer,
        versions: Default::default(),
        factory_versions: BTreeMap::new(),
        newer_kinds: None,
    };
    mine.send
        .send(serde_json::to_string(&hello).unwrap())
        .await
        .unwrap();
    let (protocols, capabilities) = tokio::time::timeout(WAIT, async {
        loop {
            if let UiMessage::State {
                protocols,
                capabilities,
                ..
            } = next_message(&mut socket).await
                && protocols.contains_key(&peer)
            {
                return (protocols, capabilities);
            }
        }
    })
    .await
    .expect("the state comes again once the link is open");
    assert_eq!(protocols.get(&peer), Some(&MIN_PROTOCOL), "{protocols:?}");
    assert_eq!(protocols.get(&daemon.me), Some(&PROTOCOL), "{protocols:?}");
    assert_eq!(
        capabilities.get(&peer),
        Some(&Capabilities::default()),
        "{capabilities:?}"
    );
    assert_eq!(
        capabilities.get(&daemon.me),
        Some(&Capabilities::of(PROTOCOL)),
        "{capabilities:?}"
    );
    drop(mine);
}

#[tokio::test]
async fn events_show_a_workspace_appear_and_its_session_change_state() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let (mut socket, first) = daemon.events().await;
    assert!(first.is_empty(), "a new machine holds records: {first:?}");

    let workspace = daemon.create_workspace(project, "fix login").await;
    until_seen(&mut socket, |seen| {
        seen.iter()
            .any(|r| matches!(r, AnyRecord::Workspace(w) if w.body.id == workspace))
    })
    .await;

    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{workspace}/sessions"),
            Some(serde_json::json!({"model": MODEL})),
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let session: SessionId = reply.id();
    let seen = until_seen(&mut socket, |seen| {
        session_states(seen, session).ends_with(&[SessionState::Idle])
    })
    .await;
    let states = session_states(&seen, session);
    let working = states.iter().position(|s| *s == SessionState::Working);
    assert!(
        working.is_some_and(|w| states[w..].contains(&SessionState::Idle)),
        "the session went {states:?}, not working then idle"
    );
}

#[tokio::test]
async fn events_send_the_settings_when_they_change() {
    let daemon = Daemon::new(TURN).await;
    let (mut socket, _) = daemon.events().await;
    let project = daemon.project();
    loop {
        if let UiMessage::Settings { settings, .. } = next_message(&mut socket).await {
            assert!(settings.project(project).is_some());
            break;
        }
    }
}

#[tokio::test]
async fn events_send_a_deleted_record() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "short lived").await;
    let (mut socket, _) = daemon.events().await;
    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{workspace}/archive"),
            Some(serde_json::json!({"force": true})),
        )
        .await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    until_seen(&mut socket, |seen| {
        seen.iter()
            .any(|r| matches!(r, AnyRecord::Workspace(w) if w.body.id == workspace && w.deleted))
    })
    .await;
}

// --- terminals ---

async fn cat(daemon: &Daemon) -> TerminalId {
    let cwd = daemon.data.path().to_path_buf();
    daemon
        .terminals
        .start(WorkspaceId::random(), &cwd, &["cat".to_owned()], &[])
        .await
        .unwrap()
}

/// Reads binary frames until `done` says their bytes together are enough, and returns them.
async fn read_while(socket: &mut Socket, wanted: &str, done: impl Fn(&str) -> bool) -> String {
    let mut got = Vec::new();
    while !done(&String::from_utf8_lossy(&got)) {
        let frame = tokio::time::timeout(WAIT, socket.next())
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "{wanted:?} did not arrive; got {:?}",
                    String::from_utf8_lossy(&got)
                )
            })
            .expect("the socket stays open")
            .unwrap();
        if let Message::Binary(bytes) = frame {
            got.extend_from_slice(&bytes);
        }
    }
    String::from_utf8_lossy(&got).into_owned()
}

/// Reads binary frames until their bytes together contain `wanted`.
async fn read_until(socket: &mut Socket, wanted: &str) -> String {
    read_while(socket, wanted, |got| got.contains(wanted)).await
}

#[tokio::test]
async fn a_terminal_socket_echoes_typed_input_from_cat() {
    let daemon = Daemon::new(TURN).await;
    let id = cat(&daemon).await;
    let (mut socket, _) =
        tokio_tungstenite::connect_async(daemon.ws_url(&format!("/api/terminals/{id}")))
            .await
            .unwrap();
    socket
        .send(Message::text(r#"{"type":"resize","cols":100,"rows":30}"#))
        .await
        .unwrap();
    socket
        .send(Message::binary(&b"hello foundry\n"[..]))
        .await
        .unwrap();
    // The PTY echoes the line as it is typed, then cat writes it back.
    let text = read_while(&mut socket, "hello foundry twice", |got| {
        got.matches("hello foundry").count() >= 2
    })
    .await;
    assert!(text.matches("hello foundry").count() >= 2, "{text:?}");
}

#[tokio::test]
async fn a_terminal_socket_starts_with_the_earlier_output() {
    let daemon = Daemon::new(TURN).await;
    let id = cat(&daemon).await;
    daemon
        .terminals
        .input(id, bytes::Bytes::from_static(b"before attach\n"))
        .await
        .unwrap();
    // Until the holder has the input, a snapshot may not hold it: attach again until it does.
    let url = daemon.ws_url(&format!("/api/terminals/{id}"));
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let (mut socket, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
        let first = tokio::time::timeout(WAIT, socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let Message::Binary(bytes) = first else {
            panic!("the first frame is not the snapshot: {first:?}");
        };
        if String::from_utf8_lossy(&bytes).contains("before attach") {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the snapshot never held the output: {bytes:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_terminal_socket_closes_once_the_child_exits() {
    let daemon = Daemon::new(TURN).await;
    let id = cat(&daemon).await;
    let (mut socket, _) =
        tokio_tungstenite::connect_async(daemon.ws_url(&format!("/api/terminals/{id}")))
            .await
            .unwrap();
    // Ctrl-D at the start of a line ends cat.
    socket.send(Message::binary(&b"\x04"[..])).await.unwrap();
    loop {
        let frame = tokio::time::timeout(WAIT, socket.next())
            .await
            .expect("the socket closes in time");
        match frame {
            Some(Ok(Message::Close(Some(close)))) => {
                assert_eq!(
                    close.code,
                    tungstenite::protocol::frame::coding::CloseCode::Normal
                );
                break;
            }
            Some(Ok(Message::Close(None))) | None => panic!("closed with no reason"),
            Some(Ok(_)) => {}
            Some(Err(e)) => panic!("{e}"),
        }
    }
}

#[tokio::test]
async fn an_unknown_terminal_socket_is_not_found() {
    let daemon = Daemon::new(TURN).await;
    for id in [TerminalId::random().to_string(), "not-an-id".to_owned()] {
        match tokio_tungstenite::connect_async(daemon.ws_url(&format!("/api/terminals/{id}"))).await
        {
            Err(tungstenite::Error::Http(response)) => assert_eq!(response.status(), 404),
            other => panic!("{id}: the socket was not refused: {other:?}"),
        }
    }
}

// --- actions ---

#[tokio::test]
async fn a_shell_is_started_in_the_worktree_and_closed() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "shells").await;

    let reply = daemon
        .call("POST", &format!("/api/workspaces/{workspace}/shells"), None)
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let shell: TerminalId = reply.id();
    let running = daemon.records().into_iter().any(|r| {
        matches!(r, AnyRecord::Terminal(t)
            if t.body.id == shell && t.body.workspace == workspace
                && t.body.state == TerminalState::Running && !t.deleted)
    });
    assert!(running, "no running terminal {shell} in {workspace}");

    let (mut socket, _) =
        tokio_tungstenite::connect_async(daemon.ws_url(&format!("/api/terminals/{shell}")))
            .await
            .unwrap();
    socket.send(Message::binary(&b"pwd\n"[..])).await.unwrap();
    // A worktree's folder is named by its workspace's id.
    read_until(&mut socket, &workspace.to_string()).await;

    let reply = daemon
        .call("POST", &format!("/api/terminals/{shell}/close"), None)
        .await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    let deleted = daemon
        .records()
        .into_iter()
        .any(|r| matches!(r, AnyRecord::Terminal(t) if t.body.id == shell && t.deleted));
    assert!(deleted, "the closed terminal's record is not deleted");
}

#[tokio::test]
async fn a_file_sent_to_a_terminal_is_kept_beside_it_under_a_plain_name_and_its_path_returned() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "files").await;
    let reply = daemon
        .call("POST", &format!("/api/workspaces/{workspace}/shells"), None)
        .await;
    let shell: TerminalId = reply.id();
    let host = daemon.host();
    let send = |name: &str, body: &str| {
        let path = format!("/api/terminals/{shell}/files?name={name}");
        let (host, body) = (host.clone(), body.to_owned());
        let daemon = &daemon;
        async move {
            daemon
                .send("POST", &path, &[("Host", host.as_str())], &body)
                .await
        }
    };

    let reply = send("my%20shot%20(1).png", "first").await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let first = PathBuf::from(reply.json()["path"].as_str().unwrap());
    let files = daemon
        .data
        .path()
        .join("terminals")
        .join(format!("{shell}.files"));
    assert_eq!(first, files.join("my-shot-1.png"));
    assert_eq!(std::fs::read_to_string(&first).unwrap(), "first");
    use std::os::unix::fs::PermissionsExt as _;
    let mode = std::fs::metadata(&files).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700, "only this user reads what was sent");

    // A clipboard image is always "image.png": a second one never overwrites a path already typed.
    let again = send("my%20shot%20(1).png", "second").await;
    assert_eq!(
        again.json()["path"],
        files.join("my-shot-1-2.png").to_str().unwrap()
    );
    assert_eq!(std::fs::read_to_string(&first).unwrap(), "first");

    // No name, or one that is all path and dots, is still kept.
    let unnamed = send("..%2F..%2F", "x").await;
    assert_eq!(unnamed.json()["path"], files.join("file").to_str().unwrap());

    let unknown = daemon
        .send(
            "POST",
            &format!("/api/terminals/{}/files?name=a.txt", TerminalId::random()),
            &[("Host", host.as_str())],
            "x",
        )
        .await;
    assert_eq!(unknown.status, 404, "{}", unknown.body);

    let big = "x".repeat(super::files::MAX_FILE + 1);
    let refused = send("big.bin", &big).await;
    assert_eq!(refused.status, 413, "{}", refused.body);
    assert!(
        refused.json()["error"].as_str().unwrap().contains("25 MB"),
        "{}",
        refused.body
    );

    let reply = daemon
        .call("POST", &format!("/api/terminals/{shell}/close"), None)
        .await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    assert!(!files.exists(), "the files go with the terminal");
}

#[tokio::test]
async fn a_file_sent_to_a_workspace_is_kept_outside_its_worktree_and_removed_by_an_archive() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "files").await;
    let host = daemon.host();
    let send = |path: String, body: String| {
        let host = host.clone();
        let daemon = &daemon;
        async move {
            daemon
                .send("POST", &path, &[("Host", host.as_str())], &body)
                .await
        }
    };
    let route = format!("/api/workspaces/{workspace}/files");

    let reply = send(format!("{route}?name=shot.png"), "first".into()).await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let files = daemon.data.path().join("files").join(workspace.to_string());
    let first = PathBuf::from(reply.json()["path"].as_str().unwrap());
    assert_eq!(first, files.join("shot.png"));
    assert_eq!(std::fs::read_to_string(&first).unwrap(), "first");
    use std::os::unix::fs::PermissionsExt as _;
    let mode = std::fs::metadata(&files).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    let worktree = daemon.workspaces.worktree(workspace).await.unwrap();
    assert!(!first.starts_with(&worktree));

    let again = send(format!("{route}?name=shot.png"), "second".into()).await;
    assert_eq!(
        again.json()["path"],
        files.join("shot-2.png").to_str().unwrap()
    );

    let unknown = send(
        format!("/api/workspaces/{}/files?name=a.txt", WorkspaceId::random()),
        "x".into(),
    )
    .await;
    assert_eq!(unknown.status, 404, "{}", unknown.body);

    let refused = send(
        format!("{route}?name=big.bin"),
        "x".repeat(super::files::MAX_FILE + 1),
    )
    .await;
    assert_eq!(refused.status, 413, "{}", refused.body);
    assert!(
        refused.json()["error"].as_str().unwrap().contains("25 MB"),
        "{}",
        refused.body
    );

    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{workspace}/archive"),
            Some(serde_json::json!({"force": true})),
        )
        .await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    assert!(!files.exists(), "the files go with the workspace");
    let after = send(format!("{route}?name=late.png"), "x".into()).await;
    assert_eq!(after.status, 404, "{}", after.body);
    assert!(!files.exists());
}

#[tokio::test]
async fn a_workspaces_file_name_is_cut_to_a_plain_one_inside_its_folder() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "names").await;
    let host = daemon.host();
    let files = daemon.data.path().join("files").join(workspace.to_string());
    for (query, kept) in [
        ("..%2F..%2Fmy%20shot.png", "my-shot.png"),
        ("..%5C..%5Cx.png", "x.png"),
    ] {
        let reply = daemon
            .send(
                "POST",
                &format!("/api/workspaces/{workspace}/files?name={query}"),
                &[("Host", host.as_str())],
                "x",
            )
            .await;
        assert_eq!(reply.status, 201, "{}", reply.body);
        assert_eq!(
            PathBuf::from(reply.json()["path"].as_str().unwrap()),
            files.join(kept)
        );
        assert!(files.join(kept).exists());
    }
    let beside: Vec<_> = std::fs::read_dir(files.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(beside, [std::ffi::OsString::from(workspace.to_string())]);
}

#[tokio::test]
async fn a_local_workspace_takes_a_file_over_the_carried_cap_up_to_the_most_a_file_is() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "large").await;
    let host = daemon.host();
    let path = format!("/api/workspaces/{workspace}/files?name=big.bin");
    for len in [super::carry::CARRIED_FILE + 1, super::files::MAX_FILE] {
        let reply = daemon
            .send("POST", &path, &[("Host", host.as_str())], &"x".repeat(len))
            .await;
        assert_eq!(reply.status, 201, "{len}: {}", reply.body);
    }
}

fn filled(folder: &Path, len: u64) -> PathBuf {
    std::fs::create_dir_all(folder).unwrap();
    let path = folder.join("filler");
    std::fs::File::create(&path).unwrap().set_len(len).unwrap();
    path
}

fn made_at(folder: &Path, at: std::time::SystemTime) {
    std::fs::File::open(folder)
        .unwrap()
        .set_modified(at)
        .unwrap();
}

fn names_in(folder: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn says_the_budget(reply: &Reply) {
    let error = reply.json()["error"].as_str().unwrap().to_owned();
    assert!(error.contains("1 GB"), "{error}");
    for way in [
        "end or clear a terminal",
        "archive a workspace",
        "wait for a share to expire",
    ] {
        assert!(error.contains(way), "{way}: {error}");
    }
}

#[tokio::test]
async fn a_file_for_a_terminal_over_the_budget_is_refused_with_507_and_one_within_it_is_kept() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "budget").await;
    let reply = daemon
        .call("POST", &format!("/api/workspaces/{workspace}/shells"), None)
        .await;
    let shell: TerminalId = reply.id();
    let host = daemon.host();
    let files = daemon
        .data
        .path()
        .join("terminals")
        .join(format!("{shell}.files"));
    filled(
        &daemon.data.path().join("files").join(workspace.to_string()),
        super::files::BUDGET - 4096,
    );
    let path = format!("/api/terminals/{shell}/files?name=a.txt");

    let refused = daemon
        .send("POST", &path, &[("Host", host.as_str())], &"x".repeat(4097))
        .await;
    assert_eq!(refused.status, 507, "{}", refused.body);
    says_the_budget(&refused);
    assert!(!files.exists(), "a refused file leaves nothing behind");

    let kept = daemon
        .send("POST", &path, &[("Host", host.as_str())], &"x".repeat(4096))
        .await;
    assert_eq!(kept.status, 201, "{}", kept.body);
    assert_eq!(names_in(&files), ["a.txt"]);
}

#[tokio::test]
async fn a_file_for_a_workspace_over_the_budget_is_refused_with_507_and_one_within_it_is_kept() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "budget").await;
    let host = daemon.host();
    let files = daemon.data.path().join("files").join(workspace.to_string());
    let filler = filled(
        &daemon
            .data
            .path()
            .join("terminals")
            .join(format!("{}.files", TerminalId::random())),
        super::files::BUDGET - 4096,
    );
    let path = format!("/api/workspaces/{workspace}/files?name=a.txt");

    let refused = daemon
        .send("POST", &path, &[("Host", host.as_str())], &"x".repeat(4097))
        .await;
    assert_eq!(refused.status, 507, "{}", refused.body);
    says_the_budget(&refused);
    assert!(!files.exists(), "a refused file leaves nothing behind");
    assert_eq!(
        std::fs::metadata(&filler).unwrap().len(),
        super::files::BUDGET - 4096,
        "nothing kept is removed to make room"
    );

    let kept = daemon
        .send("POST", &path, &[("Host", host.as_str())], &"x".repeat(4096))
        .await;
    assert_eq!(kept.status, 201, "{}", kept.body);
    assert_eq!(names_in(&files), ["a.txt"]);
}

async fn a_share_past_its_day_no_longer_counts_toward_the_budget_of(daemon: &Daemon, path: &str) {
    let host = daemon.host();
    let share = daemon
        .data
        .path()
        .join("shares")
        .join(uuid::Uuid::new_v4().hyphenated().to_string());
    filled(&share, super::files::BUDGET);
    let day = Duration::from_millis(super::shares::KEPT_FOR);
    made_at(
        &share,
        std::time::SystemTime::now() - day - Duration::from_secs(60),
    );

    let kept = daemon
        .send("POST", path, &[("Host", host.as_str())], "x")
        .await;
    assert_eq!(kept.status, 201, "{}", kept.body);
    assert!(
        !share.exists(),
        "a share past its day is not left on the disk"
    );
}

#[tokio::test]
async fn a_share_past_its_day_no_longer_counts_toward_the_budget() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "budget").await;
    a_share_past_its_day_no_longer_counts_toward_the_budget_of(
        &daemon,
        &format!("/api/workspaces/{workspace}/files?name=a.txt"),
    )
    .await;
}

#[tokio::test]
async fn a_share_past_its_day_no_longer_counts_toward_the_budget_of_a_terminal() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "budget").await;
    let reply = daemon
        .call("POST", &format!("/api/workspaces/{workspace}/shells"), None)
        .await;
    let shell: TerminalId = reply.id();
    a_share_past_its_day_no_longer_counts_toward_the_budget_of(
        &daemon,
        &format!("/api/terminals/{shell}/files?name=a.txt"),
    )
    .await;
}

#[tokio::test]
async fn a_share_and_a_file_for_a_workspace_charge_one_total() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "budget").await;
    let host = daemon.host();
    filled(
        &daemon.data.path().join("files").join(workspace.to_string()),
        super::files::BUDGET - 8 * 4096,
    );
    let path = format!("/api/workspaces/{workspace}/files?name=a.txt");
    let kept = daemon
        .send("POST", &path, &[("Host", host.as_str())], "x")
        .await;
    assert_eq!(kept.status, 201, "{}", kept.body);

    let shared = daemon
        .send(
            "POST",
            "/share",
            &[
                ("Host", host.as_str()),
                ("Accept", "application/json"),
                ("Content-Type", "multipart/form-data; boundary=budget"),
            ],
            "--budget\r\nContent-Disposition: form-data; name=\"text\"\r\n\r\nhi\r\n--budget--\r\n",
        )
        .await;
    assert_eq!(shared.status, 201, "{}", shared.body);

    let refused = daemon
        .send(
            "POST",
            &path,
            &[("Host", host.as_str())],
            &"x".repeat(7 * 4096),
        )
        .await;
    assert_eq!(
        refused.status, 507,
        "the share's blocks are in the total the workspace route reads: {}",
        refused.body
    );
}

#[tokio::test]
async fn nothing_else_under_the_data_dir_counts_toward_the_budget() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "budget").await;
    let host = daemon.host();
    let data = daemon.data.path();
    filled(&data.join("elsewhere"), super::files::BUDGET);
    filled(&data.join("terminals"), super::files::BUDGET);
    filled(&data.join("shares").join("notes"), super::files::BUDGET);
    let path = format!("/api/workspaces/{workspace}/files?name=a.txt");
    let kept = daemon
        .send("POST", &path, &[("Host", host.as_str())], "x")
        .await;
    assert_eq!(kept.status, 201, "{}", kept.body);
}

#[tokio::test]
async fn a_file_for_another_machines_workspace_reaches_its_owner_with_its_query() {
    let daemon = Daemon::new(TURN).await;
    let peer = daemon.add_machine();
    let workspace = peer_workspace(&daemon, peer);
    let host = daemon.host();
    filled(
        &daemon.data.path().join("files").join(workspace.to_string()),
        super::files::BUDGET,
    );
    // The owner is heard from on a link of its own; the call dials another, and this test keeps
    // the far end of that one.
    let (mine, theirs) = Conn::pair();
    let peers = daemon.peers.clone();
    tokio::spawn(async move { peers.accept(theirs).await });
    for message in [
        PeerMessage::Hello {
            protocol: PROTOCOL,
            machine: peer,
            versions: Default::default(),
            factory_versions: BTreeMap::new(),
            newer_kinds: None,
        },
        PeerMessage::Records {
            protocol: PROTOCOL,
            records: Vec::new(),
        },
    ] {
        mine.send
            .send(serde_json::to_string(&message).unwrap())
            .await
            .unwrap();
    }
    let started = tokio::time::Instant::now();
    while !daemon.peers.online().contains(&peer) {
        assert!(started.elapsed() < WAIT, "the peer is never heard from");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    daemon
        .dials
        .open
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let path = format!("/api/workspaces/{workspace}/files?name=a%20b.png");
    let owner = async {
        let mut far = loop {
            if let Some(far) = daemon.dials.far.lock().unwrap().pop() {
                break far;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        let call = loop {
            let text = far.recv.recv().await.expect("the link stays open");
            if let Ok(PeerMessage::Call { call, .. }) = serde_json::from_str::<PeerMessage>(&text) {
                break call;
            }
        };
        let answer = r#"{"type":"answer","status":201,"body":"7b7d","version":0}"#;
        far.send.send(answer.to_owned()).await.unwrap();
        call
    };
    let headers = [("Host", host.as_str())];
    let (reply, call) = tokio::join!(
        daemon.send("POST", &path, &headers, "png"),
        tokio::time::timeout(WAIT, owner)
    );
    let call = call.expect("the call reaches the owner");
    assert_eq!(call.path, path);
    assert_eq!(reply.status, 201, "{}", reply.body);
    drop(mine);
}

#[tokio::test]
async fn a_3_mb_file_for_a_local_workspace_passes_the_carry_layer() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "big").await;
    let host = daemon.host();
    let path = format!("/api/workspaces/{workspace}/files?name=big.bin");
    let reply = daemon
        .send(
            "POST",
            &path,
            &[("Host", host.as_str())],
            &"x".repeat(3 << 20),
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
}

#[tokio::test]
async fn a_file_for_another_machines_workspace_is_carried_up_to_4_mb_and_never_sent_over() {
    let daemon = Daemon::new(TURN).await;
    let peer = daemon.add_machine();
    let workspace = peer_workspace(&daemon, peer);
    let host = daemon.host();
    let path = format!("/api/workspaces/{workspace}/files?name=big.bin");

    // Not too large: it is refused only because the owner is offline.
    let reply = daemon
        .send(
            "POST",
            &path,
            &[("Host", host.as_str())],
            &"x".repeat(3 << 20),
        )
        .await;
    assert_eq!(reply.status, 503, "{}", reply.body);
    assert_eq!(reply.json()["error"], "peer is offline");

    let reply = daemon
        .send(
            "POST",
            &path,
            &[("Host", host.as_str())],
            &"x".repeat(4 << 20),
        )
        .await;
    assert_eq!(reply.status, 503, "{}", reply.body);

    let reply = daemon
        .send(
            "POST",
            &path,
            &[("Host", host.as_str())],
            &"x".repeat((4 << 20) + 1),
        )
        .await;
    assert_eq!(reply.status, 413, "{}", reply.body);
    assert!(
        reply.json()["error"].as_str().unwrap().contains("4 MB"),
        "{}",
        reply.body
    );
}

#[tokio::test]
async fn archive_with_uncommitted_work_is_refused_listing_it() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "dirty").await;
    let worktree = daemon.workspaces.worktree(workspace).await.unwrap();
    std::fs::write(worktree.join("notes.txt"), "work\n").unwrap();

    let path = format!("/api/workspaces/{workspace}/archive");
    let reply = daemon.call("POST", &path, None).await;
    assert_eq!(reply.status, 409, "{}", reply.body);
    assert_eq!(
        reply.json()["uncommitted"],
        serde_json::json!(["notes.txt"])
    );
    assert_eq!(reply.json()["detached"], false, "{}", reply.body);
    assert!(worktree.exists());

    let reply = daemon
        .call("POST", &path, Some(serde_json::json!({"force": true})))
        .await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    assert!(!worktree.exists());
}

/// A workspace whose folder git no longer lists as a worktree: its reads are `404` saying so,
/// and its archive is `409` with `detached` set, until it is archived anyway.
#[tokio::test]
async fn a_detached_workspace_reads_as_not_found_and_its_archive_says_detached() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "adrift").await;
    let worktree = daemon.workspaces.worktree(workspace).await.unwrap();
    // The worktree's `.git` file names its admin folder in the clone; without it, git lists no
    // worktree there.
    let link = std::fs::read_to_string(worktree.join(".git")).unwrap();
    let admin = link.trim().strip_prefix("gitdir: ").unwrap();
    std::fs::remove_dir_all(admin).unwrap();

    let message = format!(
        "workspace {workspace}'s folder is no longer a git worktree of its project; archive it \
         to remove the folder"
    );
    for method in ["GET", "POST"] {
        for read in ["changes", "pr"] {
            let reply = daemon
                .call(method, &format!("/api/workspaces/{workspace}/{read}"), None)
                .await;
            assert_eq!(reply.status, 404, "{method} {read}: {}", reply.body);
            assert_eq!(reply.json()["error"], message.as_str(), "{method} {read}");
        }
    }

    let path = format!("/api/workspaces/{workspace}/archive");
    let reply = daemon.call("POST", &path, None).await;
    assert_eq!(reply.status, 409, "{}", reply.body);
    let body = reply.json();
    assert_eq!(body["detached"], true, "{body}");
    for list in ["uncommitted", "unpushed", "submodules"] {
        assert_eq!(body[list], serde_json::json!([]), "{list}: {body}");
    }
    assert!(worktree.exists());

    let reply = daemon
        .call("POST", &path, Some(serde_json::json!({"force": true})))
        .await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    assert!(!worktree.exists());
}

// --- an archive held up by a factory session ---

/// The login the factory sessions of these tests act as.
const FACTORY_LOGIN: &str = "os-factory";

/// A session that ends (Claude Code's `SessionEnd`) and whose child still runs.
const ENDS: &str = "
- sleep_ms: 500
- hook: {event: SessionEnd}
- wait_input
";

impl Daemon {
    /// Starts a factory session of `project` in `workspace` on the fake agent.
    async fn start_factory(&self, project: ProjectId, workspace: WorkspaceId) -> SessionId {
        self.try_start_factory(project, workspace, Duration::ZERO)
            .await
            .unwrap()
    }

    /// Starts a factory session of `project` in `workspace` in the shape the factory's start
    /// route has (`api/factory.rs`), not through it: under the workspace's lifecycle lock,
    /// through [`Workspaces::start_in`], where it waits
    /// `hold` before it starts the session. A refused start is the status the route would
    /// answer with.
    async fn try_start_factory(
        &self,
        project: ProjectId,
        workspace: WorkspaceId,
        hold: Duration,
    ) -> Result<SessionId, StatusCode> {
        self.secrets
            .set(
                &format!("{}{FACTORY_LOGIN}", crate::secrets::GITHUB_PREFIX),
                TOKEN,
            )
            .unwrap();
        let start = crate::sessions::factory::FactoryStart {
            project,
            login: FACTORY_LOGIN.into(),
            model: MODEL.into(),
            effort: "high".into(),
            run: None,
            suite_elsewhere: false,
            provider: foundry_proto::factory::Provider::Claude,
        };
        let first = crate::factory::messages::Message {
            line: "Build the issue.".into(),
            body: None,
        };
        let sessions = self.sessions.clone();
        self.workspaces
            .start_in(workspace, move |worktree| async move {
                tokio::time::sleep(hold).await;
                Ok::<_, ApiError>(
                    sessions
                        .start_factory(workspace, &worktree, start, first)
                        .await?,
                )
            })
            .await
            .map_err(|e| e.into_response().status())
    }

    /// The newest record of session `id`.
    fn session_record(&self, id: SessionId) -> Session {
        self.records()
            .into_iter()
            .filter_map(|r| match r {
                AnyRecord::Session(s) if s.body.id == id => Some(s.body),
                _ => None,
            })
            .next_back()
            .unwrap_or_else(|| panic!("no record of session {id}"))
    }

    /// Waits until session `id`'s record is in state `state`.
    async fn until_session(&self, id: SessionId, state: SessionState) -> Session {
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            let session = self.session_record(id);
            if session.state == state {
                return session;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "session {id} is {:?}, never {state:?}",
                session.state
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Whether terminal `id`'s child still runs, by its newest record.
    fn running(&self, id: TerminalId) -> bool {
        self.records()
            .into_iter()
            .filter_map(|r| match r {
                AnyRecord::Terminal(t) if t.body.id == id => Some(t),
                _ => None,
            })
            .next_back()
            .is_some_and(|t| !t.deleted && t.body.state == TerminalState::Running)
    }

    /// Whether workspace `id`'s record says archived.
    fn archived(&self, id: WorkspaceId) -> bool {
        self.records()
            .into_iter()
            .any(|r| matches!(r, AnyRecord::Workspace(w) if w.body.id == id && w.deleted))
    }
}

#[tokio::test]
async fn a_started_sessions_record_says_when_its_state_began() {
    let wall = || {
        let since = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        u64::try_from(since.as_millis()).unwrap()
    };
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "build").await;
    let before = wall();
    let session = daemon.start_factory(project, workspace).await;
    let idle = daemon.until_session(session, SessionState::Idle).await;
    let after = wall();
    let since = idle.since.expect("the record says when its state began");
    assert!(
        (before..=after).contains(&since),
        "{since} is not in {before}..={after}"
    );
}

/// A start names its project apart from its workspace, so a factory session can be marked with
/// another project than its workspace's. It still holds an unforced archive of that workspace up.
#[tokio::test]
async fn a_factory_session_marked_with_another_project_still_holds_an_unforced_archive_up() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "build").await;
    let worktree = daemon.workspaces.worktree(workspace).await.unwrap();
    let start = crate::sessions::factory::GateStart {
        project: ProjectId::random(),
        model: MODEL.into(),
        effort: "high".into(),
    };
    let first = crate::factory::messages::Message {
        line: "Review the pull request.".into(),
        body: None,
    };
    let session = daemon
        .sessions
        .start_review_session(workspace, &worktree, start, first)
        .await
        .unwrap();
    let terminal = daemon
        .until_session(session, SessionState::Idle)
        .await
        .terminal;

    let path = format!("/api/workspaces/{workspace}/archive");
    let reply = daemon
        .call("POST", &path, Some(serde_json::json!({"force": false})))
        .await;

    assert_eq!(reply.status, 409, "{}", reply.body);
    let body = reply.json();
    assert_eq!(
        body["factory_sessions"],
        serde_json::json!([session]),
        "{body}"
    );
    assert!(
        daemon.running(terminal),
        "the session's terminal still runs"
    );
    assert!(worktree.exists());
    assert!(!daemon.archived(workspace));
}

/// An idle build session sits in a workspace that looks empty: a person's unforced archive is
/// `409` naming it, with every field a refused archive has, and closes and removes nothing. Work
/// that would be lost is listed beside it.
#[tokio::test]
async fn an_unforced_archive_is_refused_while_a_factory_session_runs_and_closes_nothing() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "build").await;
    let worktree = daemon.workspaces.worktree(workspace).await.unwrap();
    let session = daemon.start_factory(project, workspace).await;
    let terminal = daemon
        .until_session(session, SessionState::Idle)
        .await
        .terminal;

    let path = format!("/api/workspaces/{workspace}/archive");
    let reply = daemon
        .call("POST", &path, Some(serde_json::json!({"force": false})))
        .await;
    assert_eq!(reply.status, 409, "{}", reply.body);
    let body = reply.json();
    assert_eq!(
        body["factory_sessions"],
        serde_json::json!([session]),
        "{body}"
    );
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("a factory session runs here"),
        "{body}"
    );
    for list in ["uncommitted", "unpushed", "submodules"] {
        assert_eq!(body[list], serde_json::json!([]), "{list}: {body}");
    }
    assert_eq!(body["detached"], false, "{body}");
    assert!(
        daemon.running(terminal),
        "the session's terminal still runs"
    );
    assert_eq!(daemon.session_record(session).state, SessionState::Idle);
    assert!(worktree.exists());
    assert!(!daemon.archived(workspace));

    std::fs::write(worktree.join("notes.txt"), "work\n").unwrap();
    let reply = daemon.call("POST", &path, None).await;
    assert_eq!(reply.status, 409, "{}", reply.body);
    let body = reply.json();
    assert_eq!(
        body["factory_sessions"],
        serde_json::json!([session]),
        "{body}"
    );
    assert_eq!(
        body["uncommitted"],
        serde_json::json!(["notes.txt"]),
        "{body}"
    );
    assert!(
        daemon.running(terminal),
        "the session's terminal still runs"
    );
    assert!(worktree.exists());
}

/// The factory's own archive and the dialog's Archive anyway are forced: they go through, and
/// end the session.
#[tokio::test]
async fn a_forced_archive_goes_through_a_running_factory_session() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "build").await;
    let worktree = daemon.workspaces.worktree(workspace).await.unwrap();
    let session = daemon.start_factory(project, workspace).await;
    let terminal = daemon
        .until_session(session, SessionState::Idle)
        .await
        .terminal;

    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{workspace}/archive"),
            Some(serde_json::json!({"force": true})),
        )
        .await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    assert!(!daemon.running(terminal));
    assert!(!worktree.exists());
    assert!(daemon.archived(workspace));
}

/// A person's sessions hold nothing up, and neither does a factory session in another workspace
/// of the project: their terminals close and the clean workspace is archived.
#[tokio::test]
async fn an_unforced_archive_closes_a_persons_session_and_archives_the_clean_workspace() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "mine").await;
    let worktree = daemon.workspaces.worktree(workspace).await.unwrap();
    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{workspace}/sessions"),
            Some(serde_json::json!({"model": MODEL})),
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let mine: SessionId = reply.id();
    let terminal = daemon
        .until_session(mine, SessionState::Idle)
        .await
        .terminal;
    let elsewhere = daemon.create_workspace(project, "build").await;
    let build = daemon.start_factory(project, elsewhere).await;
    let build_terminal = daemon
        .until_session(build, SessionState::Idle)
        .await
        .terminal;

    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{workspace}/archive"),
            Some(serde_json::json!({"force": false})),
        )
        .await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    assert!(!daemon.running(terminal));
    assert!(!worktree.exists());
    assert!(daemon.archived(workspace));
    assert!(
        daemon.running(build_terminal),
        "another workspace's build is left alone"
    );
}

/// A factory start holds the workspace's lifecycle lock from before its session exists until
/// the session is marked and recorded. A person's archive sent meanwhile waits for the lock and
/// then finds the session: it is refused naming it, and the build still runs. An archive that
/// lands first archives, and the start after it finds no workspace.
#[tokio::test]
async fn an_unforced_archive_waits_out_a_factory_start_and_is_refused_by_its_session() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "race").await;
    let path = format!("/api/workspaces/{workspace}/archive");
    let (started, archived) = tokio::join!(
        // Holds the lock with no session yet while the archive arrives.
        daemon.try_start_factory(project, workspace, Duration::from_millis(500)),
        async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            daemon
                .call("POST", &path, Some(serde_json::json!({"force": false})))
                .await
        },
    );
    let session = started.unwrap();
    assert_eq!(archived.status, 409, "{}", archived.body);
    assert_eq!(
        archived.json()["factory_sessions"],
        serde_json::json!([session]),
        "{}",
        archived.body
    );
    let terminal = daemon.session_record(session).terminal;
    assert!(daemon.running(terminal), "the build still runs");
    assert!(!daemon.archived(workspace));

    let first = daemon.create_workspace(project, "archived first").await;
    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{first}/archive"),
            Some(serde_json::json!({"force": false})),
        )
        .await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    assert_eq!(
        daemon
            .try_start_factory(project, first, Duration::ZERO)
            .await,
        Err(StatusCode::NOT_FOUND)
    );
    assert!(daemon.archived(first));
}

/// A factory session that finished, though its child still runs, holds nothing up.
#[tokio::test]
async fn a_finished_factory_session_does_not_hold_an_unforced_archive_up() {
    let daemon = Daemon::new(ENDS).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "build").await;
    let worktree = daemon.workspaces.worktree(workspace).await.unwrap();
    let session = daemon.start_factory(project, workspace).await;
    let terminal = daemon
        .until_session(session, SessionState::Finished)
        .await
        .terminal;
    assert!(daemon.running(terminal), "the child still runs");

    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{workspace}/archive"),
            Some(serde_json::json!({"force": false})),
        )
        .await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    assert!(!worktree.exists());
    assert!(daemon.archived(workspace));
}

/// A factory session whose terminal exited, so it failed, holds nothing up.
#[tokio::test]
async fn a_factory_session_whose_terminal_exited_does_not_hold_an_unforced_archive_up() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "build").await;
    let worktree = daemon.workspaces.worktree(workspace).await.unwrap();
    let session = daemon.start_factory(project, workspace).await;
    let terminal = daemon
        .until_session(session, SessionState::Idle)
        .await
        .terminal;
    daemon.terminals.close(terminal).await.unwrap();
    daemon.until_session(session, SessionState::Failed).await;

    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{workspace}/archive"),
            Some(serde_json::json!({"force": false})),
        )
        .await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    assert!(!worktree.exists());
    assert!(daemon.archived(workspace));
}

#[tokio::test]
async fn a_start_racing_an_archive_leaves_no_live_terminal_in_the_archived_workspace() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    for round in 0..10 {
        let workspace = daemon
            .create_workspace(project, &format!("race {round}"))
            .await;
        let shells = format!("/api/workspaces/{workspace}/shells");
        let sessions = format!("/api/workspaces/{workspace}/sessions");
        let archive = format!("/api/workspaces/{workspace}/archive");
        let model = Some(serde_json::json!({"model": MODEL}));
        let (a, b, c, archived) = tokio::join!(
            daemon.call("POST", &shells, None),
            daemon.call("POST", &shells, None),
            daemon.call("POST", &sessions, model),
            daemon.call("POST", &archive, Some(serde_json::json!({"force": true}))),
        );
        assert_eq!(archived.status, 204, "round {round}: {}", archived.body);
        for reply in [a, b, c] {
            assert!(
                [201, 404].contains(&reply.status),
                "round {round}: {}",
                reply.body
            );
        }
        let live: Vec<_> = daemon
            .records()
            .into_iter()
            .filter_map(|r| match r {
                AnyRecord::Terminal(t)
                    if t.body.workspace == workspace
                        && !t.deleted
                        && t.body.state != TerminalState::Exited =>
                {
                    Some(t.body.id)
                }
                _ => None,
            })
            .collect();
        assert!(
            live.is_empty(),
            "round {round}: terminals {live:?} are live in an archived workspace"
        );
    }
}

#[tokio::test]
async fn a_session_starts_with_a_first_prompt_and_one_with_a_nul_or_over_the_limit_is_refused() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "first prompt").await;
    let sessions = format!("/api/workspaces/{workspace}/sessions");

    let reply = daemon
        .call(
            "POST",
            &sessions,
            Some(serde_json::json!({"model": MODEL, "prompt": "fix the login"})),
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);

    for prompt in ["a\u{0}b".to_string(), "x".repeat(20_001)] {
        let reply = daemon
            .call(
                "POST",
                &sessions,
                Some(serde_json::json!({"model": MODEL, "prompt": prompt})),
            )
            .await;
        assert_eq!(reply.status, 422, "{}", reply.body);
        assert!(reply.json()["error"].is_string(), "{}", reply.body);
    }
    let started = daemon
        .records()
        .into_iter()
        .filter(|r| matches!(r, AnyRecord::Session(s) if s.body.workspace == workspace))
        .count();
    assert_eq!(started, 1, "only the first start made a session");
}

#[tokio::test]
async fn an_action_on_what_is_not_here_is_not_found() {
    let daemon = Daemon::new(TURN).await;
    let workspace = WorkspaceId::random();
    for (path, body) in [
        (
            format!("/api/workspaces/{workspace}/sessions"),
            Some(serde_json::json!({"model": MODEL})),
        ),
        (format!("/api/workspaces/{workspace}/shells"), None),
        (format!("/api/workspaces/{workspace}/archive"), None),
        (
            format!("/api/terminals/{}/close", TerminalId::random()),
            None,
        ),
    ] {
        let reply = daemon.call("POST", &path, body).await;
        assert_eq!(reply.status, 404, "{path}: {}", reply.body);
        assert!(reply.json()["error"].is_string(), "{path}: {}", reply.body);
    }
    let reply = daemon
        .call(
            "POST",
            "/api/workspaces",
            Some(serde_json::json!({"project": ProjectId::random(), "base": "main", "name": "x"})),
        )
        .await;
    assert_eq!(reply.status, 422, "{}", reply.body);
}

#[tokio::test]
async fn a_workspace_whose_setup_did_not_start_is_still_answered_with_its_id() {
    // Terminals cannot start: there is no holder to run.
    let daemon = Daemon::start(TURN, PathBuf::from("/nonexistent/foundry-holder"), &[]).await;
    let project = daemon.project_with(&[(
        ".dw/config.yml",
        "factory:\n  provision:\n    - echo provisioned\n",
    )]);
    let reply = daemon
        .call(
            "POST",
            "/api/workspaces",
            Some(serde_json::json!({"project": project, "base": "main", "name": "setup"})),
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    assert!(reply.json()["error"].is_string(), "{}", reply.body);
    let workspace: WorkspaceId = reply.id();
    let state = daemon.call("GET", "/api/state", None).await;
    match serde_json::from_str::<UiMessage>(&state.body).unwrap() {
        UiMessage::State { records, .. } => assert!(
            records.iter().any(
                |r| matches!(r, AnyRecord::Workspace(w) if w.body.id == workspace && !w.deleted)
            ),
            "the workspace {workspace} is not in the state"
        ),
        other => panic!("not the state: {other:?}"),
    }
}

#[tokio::test]
async fn a_workspace_whose_setup_terminal_was_not_recorded_is_still_answered_with_its_id() {
    let daemon = Daemon::new(TURN).await;
    let project =
        daemon.project_with(&[(".dw/config.yml", "factory:\n  provision:\n    - sleep 30\n")]);
    // The store takes a workspace's first write and refuses any later one, the write that
    // names the setup terminal among them.
    rusqlite::Connection::open(daemon.data.path().join("store.sqlite"))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER refuse_workspace_update BEFORE UPDATE ON records
             WHEN NEW.kind = 'workspace'
             BEGIN SELECT RAISE(ABORT, 'refused by the test'); END;",
        )
        .unwrap();
    let reply = daemon
        .call(
            "POST",
            "/api/workspaces",
            Some(serde_json::json!({"project": project, "base": "main", "name": "unrecorded"})),
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let error = reply.json()["error"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(
        error.contains("setup terminal could not be recorded"),
        "{}",
        reply.body
    );
    let workspace: WorkspaceId = reply.id();
    let state = daemon.call("GET", "/api/state", None).await;
    match serde_json::from_str::<UiMessage>(&state.body).unwrap() {
        UiMessage::State { records, .. } => assert!(
            records.iter().any(
                |r| matches!(r, AnyRecord::Workspace(w) if w.body.id == workspace && !w.deleted)
            ),
            "the workspace {workspace} is not in the state"
        ),
        other => panic!("not the state: {other:?}"),
    }
}

#[tokio::test]
async fn a_name_already_taken_is_a_conflict() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    daemon.create_workspace(project, "twice").await;
    let reply = daemon
        .call(
            "POST",
            "/api/workspaces",
            Some(serde_json::json!({"project": project, "base": "main", "name": "twice"})),
        )
        .await;
    assert_eq!(reply.status, 409, "{}", reply.body);
    assert!(reply.json()["error"].as_str().unwrap().contains("twice"));
}

// --- errors ---

#[tokio::test]
async fn every_error_is_json_with_the_status_of_its_cause() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "errors").await;
    let host = daemon.host();
    let host = host.as_str();
    let json = ("Content-Type", "application/json");
    let archive = format!("/api/workspaces/{workspace}/archive");
    let cases: Vec<(&str, Reply, u16)> = vec![
        (
            "a missing field",
            daemon
                .send(
                    "POST",
                    "/api/workspaces",
                    &[("Host", host), json],
                    r#"{"base":"main"}"#,
                )
                .await,
            422,
        ),
        (
            "no Content-Type",
            daemon
                .send(
                    "POST",
                    "/api/workspaces",
                    &[("Host", host)],
                    r#"{"base":"main"}"#,
                )
                .await,
            415,
        ),
        (
            "malformed JSON",
            daemon
                .send(
                    "POST",
                    "/api/workspaces",
                    &[("Host", host), json],
                    "{not json",
                )
                .await,
            400,
        ),
        (
            "a session start with no model",
            daemon
                .send(
                    "POST",
                    &format!("/api/workspaces/{workspace}/sessions"),
                    &[("Host", host), json],
                    "{}",
                )
                .await,
            422,
        ),
        (
            "an archive body that is not JSON",
            daemon
                .send("POST", &archive, &[("Host", host), json], "force")
                .await,
            400,
        ),
        (
            "an unknown route",
            daemon
                .send("GET", "/api/nothing", &[("Host", host)], "")
                .await,
            404,
        ),
        (
            "a wrong method",
            daemon
                .send("GET", "/api/workspaces", &[("Host", host)], "")
                .await,
            405,
        ),
        (
            "the events path without an upgrade",
            daemon
                .send("GET", "/api/events", &[("Host", host)], "")
                .await,
            400,
        ),
        (
            "a terminal path without an upgrade",
            daemon
                .send(
                    "GET",
                    &format!("/api/terminals/{}", cat(&daemon).await),
                    &[("Host", host)],
                    "",
                )
                .await,
            400,
        ),
    ];
    for (what, reply, status) in cases {
        assert_eq!(reply.status, status, "{what}: {}", reply.body);
        let body: serde_json::Value = serde_json::from_str(&reply.body)
            .unwrap_or_else(|e| panic!("{what}: the body is not JSON ({e}): {:?}", reply.body));
        assert!(body["error"].is_string(), "{what}: {}", reply.body);
    }
}

#[tokio::test]
async fn an_archive_with_no_body_is_archived_whatever_its_content_type() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "bodiless").await;
    let host = daemon.host();
    let reply = daemon
        .send(
            "POST",
            &format!("/api/workspaces/{workspace}/archive"),
            &[
                ("Host", host.as_str()),
                ("Content-Type", "application/json"),
            ],
            "",
        )
        .await;
    assert_eq!(reply.status, 204, "{}", reply.body);
}

/// An archive body that is JSON but not an archive's, a `force` that is not a boolean or a
/// field misspelled, is refused and archives nothing.
#[tokio::test]
async fn an_archive_body_of_the_wrong_shape_is_refused_and_archives_nothing() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "shapes").await;
    let worktree = daemon.workspaces.worktree(workspace).await.unwrap();
    for body in [r#"{"force":"yes"}"#, r#"{"forse":true}"#] {
        let reply = daemon
            .call(
                "POST",
                &format!("/api/workspaces/{workspace}/archive"),
                Some(serde_json::from_str(body).unwrap()),
            )
            .await;
        assert_eq!(reply.status, 422, "{body}: {}", reply.body);
        assert!(reply.json()["error"].is_string(), "{body}: {}", reply.body);
        assert!(worktree.exists(), "{body} archived the workspace");
        assert_eq!(
            daemon.workspaces.worktree(workspace).await.unwrap(),
            worktree
        );
    }
}

#[tokio::test]
async fn a_field_a_request_does_not_know_is_refused() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let reply = daemon
        .call(
            "POST",
            "/api/workspaces",
            Some(serde_json::json!({
                "project": project, "base": "main", "name": "x", "machine": "elsewhere"
            })),
        )
        .await;
    assert_eq!(reply.status, 422, "{}", reply.body);
    assert!(reply.json()["error"].is_string(), "{}", reply.body);
    assert!(
        daemon.records().is_empty(),
        "a refused create made a workspace"
    );
}

// --- callers on every route ---

/// The headers a browser sends to open a WebSocket.
const UPGRADE: [(&str, &str); 4] = [
    ("Connection", "Upgrade"),
    ("Upgrade", "websocket"),
    ("Sec-WebSocket-Version", "13"),
    ("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ=="),
];

#[tokio::test]
async fn every_route_refuses_another_site_and_another_host_and_does_nothing() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "guarded").await;
    let worktree = daemon.workspaces.worktree(workspace).await.unwrap();
    let live = cat(&daemon).await;
    let records_before = daemon.records();
    let host = daemon.host();
    let same_site = format!("http://{host}");
    let archive = format!("/api/workspaces/{workspace}/archive");
    let sessions = format!("/api/workspaces/{workspace}/sessions");
    let shells = format!("/api/workspaces/{workspace}/shells");
    let socket = format!("/api/terminals/{live}");
    let close = format!("/api/terminals/{live}/close");
    let create = serde_json::json!({"project": project, "base": "main", "name": "intruder"});
    let force = serde_json::json!({"force": true});
    let model = serde_json::json!({"model": MODEL});
    let trail = format!("/api/sessions/{}/trail", SessionId::random());
    let changes = format!("/api/workspaces/{workspace}/changes");
    let shipping = format!("/api/workspaces/{workspace}/pr");
    let commit = format!("/api/workspaces/{workspace}/commits/0000000");
    let files = format!("/api/terminals/{live}/files?name=x.txt");
    let routes: Vec<(&str, &str, Option<serde_json::Value>, bool)> = vec![
        ("GET", "/api/state", None, false),
        ("GET", "/api/events", None, true),
        ("GET", &socket, None, true),
        ("POST", &close, None, false),
        ("POST", &files, Some(serde_json::json!("sent")), false),
        ("POST", "/api/workspaces", Some(create), false),
        ("POST", &archive, Some(force), false),
        ("POST", &sessions, Some(model), false),
        ("POST", &shells, None, false),
        ("GET", "/api/briefs", None, false),
        ("GET", "/api/machine", None, false),
        ("GET", "/api/machines", None, false),
        ("GET", &trail, None, false),
        ("POST", &trail, None, false),
        ("GET", &changes, None, false),
        ("POST", &changes, None, false),
        ("GET", &commit, None, false),
        ("POST", &commit, None, false),
        ("GET", &shipping, None, false),
        ("POST", &shipping, None, false),
    ];
    for (method, path, body, upgrade) in routes {
        for (name, value) in [
            ("Origin", "http://evil.example"),
            ("Host", "evil.example:7433"),
        ] {
            let mut headers = vec![("Host", host.as_str()), ("Origin", same_site.as_str())];
            headers.retain(|(n, _)| *n != name);
            headers.push((name, value));
            // A rebound page's Origin is its own name, whatever else is wrong.
            if name == "Host" {
                headers.retain(|(n, _)| *n != "Origin");
            }
            if upgrade {
                headers.extend(UPGRADE);
            }
            let reply = daemon.raw(method, path, &headers, body.clone()).await;
            assert_eq!(
                reply.status, 403,
                "{method} {path} with {name} {value}: {}",
                reply.body
            );
        }
    }
    assert_eq!(
        daemon.records(),
        records_before,
        "a refused request changed a record"
    );
    assert!(worktree.exists(), "a refused archive removed the worktree");
    let sent = daemon
        .data
        .path()
        .join("terminals")
        .join(format!("{live}.files"));
    assert!(!sent.exists(), "a refused file was kept");
    let (mut socket, _) = tokio_tungstenite::connect_async(daemon.ws_url(&socket))
        .await
        .unwrap();
    socket
        .send(Message::binary(&b"still here\n"[..]))
        .await
        .unwrap();
    read_until(&mut socket, "still here").await;
}

#[tokio::test]
async fn ui_routes_refuse_a_foreign_origin() {
    let daemon = Daemon::new(TURN).await;
    let debug = format!("{:?}", daemon.ui);
    let paths = ui_paths(&daemon.ui);
    for want in [
        "/api/state",
        "/share",
        "/api/schedules",
        "/api/attention",
        "/api/join",
        "/api/skills/{id}/remove",
        "/api/factory",
        "/api/machines/{id}/update",
        "/api/machines/{id}/secrets",
    ] {
        assert!(
            paths.iter().any(|path| path == want),
            "missing {want}\npaths: {paths:?}\n{debug}"
        );
    }
    assert!(
        paths.len() > 40,
        "the router debug did not yield the UI routes\npaths: {paths:?}\n{debug}"
    );
    assert!(
        paths.iter().all(|path| !path.contains("/hooks/")),
        "hooks are outside the UI app: {paths:?}"
    );
    let host = daemon.host();
    for path in &paths {
        let concrete = fill_params(path);
        for method in ["GET", "POST"] {
            let reply = daemon
                .raw(
                    method,
                    &concrete,
                    &[("Host", host.as_str()), ("Origin", "http://evil.example")],
                    None,
                )
                .await;
            assert_eq!(
                reply.status, 403,
                "{method} {concrete} ({path}): {}",
                reply.body
            );
        }
    }
    let state = daemon.call("GET", "/api/state", None).await;
    assert_eq!(state.status, 200, "{}", state.body);
    let share = daemon
        .raw(
            "POST",
            "/share",
            &[
                ("Host", host.as_str()),
                ("Origin", "null"),
                ("Sec-Fetch-Site", "none"),
            ],
            None,
        )
        .await;
    assert_ne!(share.status, 403, "{}", share.body);
}

fn ui_paths(router: &Router) -> Vec<String> {
    let debug = format!("{router:?}");
    let bytes = debug.as_bytes();
    let mut paths = Vec::new();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b'"' && bytes[i + 1] == b'/' {
            let start = i + 1;
            let mut j = start;
            while j < bytes.len() && bytes[j] != b'"' {
                j += 1;
            }
            let path = &debug[start..j];
            i = j.saturating_add(1);
            if path.contains("__private__")
                || path.contains('*')
                || path.chars().any(char::is_whitespace)
                || path.len() > 200
            {
                continue;
            }
            paths.push(path.to_owned());
        } else {
            i += 1;
        }
    }
    paths.sort();
    paths.dedup();
    paths
}

fn fill_params(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut chars = path.chars();
    while let Some(c) = chars.next() {
        if c == '{' {
            for next in chars.by_ref() {
                if next == '}' {
                    break;
                }
            }
            out.push('x');
        } else {
            out.push(c);
        }
    }
    out
}

mod built_rig {
    use super::*;

    #[tokio::test]
    async fn the_rig_answers_a_route_from_every_part_the_app_merges() {
        let daemon = Daemon::new(TURN).await;
        let me = daemon.me;
        let routes = [
            ("GET", "/api/attention".to_owned()),
            ("POST", "/api/projects".to_owned()),
            ("GET", "/api/schedules".to_owned()),
            ("GET", "/api/digest?since=0".to_owned()),
            ("GET", "/api/lessons".to_owned()),
            ("POST", format!("/api/machines/{me}/rename")),
            ("POST", "/api/join".to_owned()),
            ("POST", "/api/machines/add".to_owned()),
            ("POST", format!("/api/machines/{me}/limits")),
            ("POST", format!("/api/machines/{me}/remove")),
            ("POST", format!("/api/machines/{me}/update")),
            ("POST", format!("/api/machines/{me}/secrets")),
            ("POST", "/api/machines/priority".to_owned()),
            ("POST", "/api/accounts/order".to_owned()),
            ("GET", "/api/factory".to_owned()),
            ("POST", format!("/api/machines/{me}/accounts/sign-in")),
            ("POST", format!("/api/machines/{me}/github/sign-in")),
            ("POST", "/share".to_owned()),
        ];
        for (method, path) in &routes {
            let reply = daemon.call(method, path, None).await;
            assert!(
                reply.status != 404 && reply.status != 405,
                "{method} {path} answered {}: {}",
                reply.status,
                reply.body
            );
        }

        let digest = daemon.call("GET", "/api/digest?since=0", None).await;
        assert_eq!(digest.status, 200, "{}", digest.body);
        let digest: serde_json::Value = serde_json::from_str(&digest.body).unwrap();
        assert!(digest["needs_you"].is_array(), "{digest}");

        let skill = daemon
            .call("POST", "/api/skills/not-a-skill/remove", None)
            .await;
        assert!(
            skill.body.contains("no skill "),
            "POST /api/skills/not-a-skill/remove answered {}: {}",
            skill.status,
            skill.body
        );

        let search = daemon
            .call(
                "POST",
                "/api/issues/search",
                Some(serde_json::json!({"q": ""})),
            )
            .await;
        assert_eq!(search.status, 422, "{}", search.body);
        assert!(
            search.body.contains("say what to search for"),
            "{}",
            search.body
        );

        let host = daemon.host();
        let foreign = daemon
            .raw(
                "GET",
                "/api/state",
                &[("Host", host.as_str()), ("Origin", "http://evil.example")],
                None,
            )
            .await;
        assert_eq!(foreign.status, 403, "{}", foreign.body);
    }
}

// --- briefs ---

#[tokio::test]
async fn briefs_name_each_sessions_first_prompt_and_newest_step_with_url_passwords_hidden() {
    let daemon = Daemon::new(
        "
- hook: {event: UserPromptSubmit, prompt: \"fetch https://me:hunter2@example.com/a\"}
- hook: {event: PreToolUse, tool_name: Bash, tool_input: {command: \"git push https://me:hunter2@example.com/r\"}}
- wait_input
",
    )
    .await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "briefed").await;
    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{workspace}/sessions"),
            Some(serde_json::json!({"model": MODEL})),
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let session: SessionId = reply.id();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let brief = loop {
        let reply = daemon.call("GET", "/api/briefs", None).await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        let briefs: serde_json::Value = serde_json::from_str(&reply.body).unwrap();
        let brief = briefs[session.to_string()].clone();
        if brief["now"]["kind"] == "tool" {
            break brief;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "no tool step in {briefs}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(
        brief,
        serde_json::json!({
            "title": "fetch https://***@example.com/a",
            "now": {"kind": "tool", "text": "$ git push https://***@example.com/r", "tool": "Bash"},
        })
    );
}

#[tokio::test]
async fn a_brief_carries_what_claude_said_at_the_end_of_its_turn_with_url_passwords_hidden() {
    let daemon = Daemon::new(
        "
- hook: {event: UserPromptSubmit, prompt: \"push it\"}
- hook: {event: Stop, last_assistant_message: \"Pushed to https://me:hunter2@example.com/r\\n\\nAll done.\"}
- wait_input
",
    )
    .await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "answered").await;
    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{workspace}/sessions"),
            Some(serde_json::json!({"model": MODEL})),
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let session: SessionId = reply.id();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let brief = loop {
        let reply = daemon.call("GET", "/api/briefs", None).await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        let briefs: serde_json::Value = serde_json::from_str(&reply.body).unwrap();
        let brief = briefs[session.to_string()].clone();
        if !brief["said"].is_null() {
            break brief;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "nothing said in {briefs}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(
        brief,
        serde_json::json!({
            "title": "push it",
            "now": null,
            "said": "Pushed to https://***@example.com/r\n\nAll done.",
        })
    );
}

#[tokio::test]
async fn a_sessions_trail_lists_its_steps_with_url_passwords_hidden_and_others_are_not_found() {
    let daemon = Daemon::new(
        "
- hook: {event: UserPromptSubmit, prompt: \"fetch https://me:hunter2@example.com/a\"}
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: \"notes.md\"}}
- hook: {event: Stop}
- wait_input
",
    )
    .await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "trailed").await;
    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{workspace}/sessions"),
            Some(serde_json::json!({"model": MODEL})),
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let session: SessionId = reply.id();

    let path = format!("/api/sessions/{session}/trail");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let steps = loop {
        let reply = daemon.call("GET", &path, None).await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        let body: serde_json::Value = serde_json::from_str(&reply.body).unwrap();
        let steps = body["steps"].as_array().cloned().unwrap_or_default();
        if steps.len() == 3 {
            break steps;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "not three steps in {body}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let shown: Vec<(&str, &str)> = steps
        .iter()
        .map(|s| (s["kind"].as_str().unwrap(), s["text"].as_str().unwrap()))
        .collect();
    assert_eq!(
        shown,
        [
            ("prompt", "fetch https://***@example.com/a"),
            ("tool", "Read notes.md"),
            ("done", ""),
        ]
    );
    assert!(
        steps.iter().all(|s| s["at"].as_u64() > Some(0)),
        "{steps:?}"
    );

    for other in [SessionId::random().to_string(), "nonsense".to_string()] {
        let reply = daemon
            .call("GET", &format!("/api/sessions/{other}/trail"), None)
            .await;
        assert_eq!(reply.status, 404, "{}", reply.body);
    }
}

// --- events ---

/// Every frame an events socket sends within `span`.
async fn frames_within(socket: &mut Socket, span: Duration) -> Vec<UiMessage> {
    let mut frames = Vec::new();
    let end = tokio::time::Instant::now() + span;
    while let Ok(Some(frame)) = tokio::time::timeout_at(end, socket.next()).await {
        if let Message::Text(text) = frame.unwrap() {
            frames.push(serde_json::from_str(text.as_str()).unwrap());
        }
    }
    frames
}

/// A session owned by `owner`, at `version`, in `state`.
fn peer_session(owner: MachineId, version: u64, state: SessionState) -> AnyRecord {
    AnyRecord::Session(Record {
        owner,
        version,
        deleted: false,
        body: Session {
            provider: foundry_proto::factory::Provider::Claude,
            id: SessionId::random(),
            workspace: WorkspaceId::random(),
            terminal: TerminalId::random(),
            model: MODEL.into(),
            ran_model: None,
            state,
            name: None,
            since: None,
            folder: None,
            conversation: None,
            transcript: None,
            resumed_from: None,
            account: None,
            run: None,
            origin: None,
            director_thread: false,
            cut_off: false,
        },
    })
}

/// A peer that comes online, writes a record and goes quiet: the UI gets the state again when
/// its link opens, again with the peer online once it is heard from, then its record, then the
/// state again with its session unreachable.
#[tokio::test]
async fn events_follow_a_peer_that_comes_online_writes_and_goes_offline() {
    let daemon = Daemon::new(TURN).await;
    let peer = daemon.add_machine();
    let (mut socket, _) = daemon.events().await;
    // Settings changed before the socket opened are already in its state.
    assert!(
        frames_within(&mut socket, 3 * EVENTS_EVERY)
            .await
            .is_empty()
    );

    let (mine, theirs) = Conn::pair();
    let peers = daemon.peers.clone();
    tokio::spawn(async move { peers.accept(theirs).await });
    let hello = PeerMessage::Hello {
        protocol: PROTOCOL,
        machine: peer,
        versions: Default::default(),
        factory_versions: BTreeMap::new(),
        newer_kinds: None,
    };
    mine.send
        .send(serde_json::to_string(&hello).unwrap())
        .await
        .unwrap();
    // The hello opens the link, so the state comes again with the peer's protocol, but a hello
    // is not hearing from the peer. The heartbeat goes only once that state is read, so no tick
    // of the events loop can fall between the two.
    let (online, protocols) = loop {
        if let UiMessage::State {
            online, protocols, ..
        } = next_message(&mut socket).await
        {
            break (online.expect("the state carries the online set"), protocols);
        }
    };
    assert_eq!(protocols.get(&peer), Some(&PROTOCOL), "{protocols:?}");
    assert!(!online.contains(&peer), "{online:?}");
    // A message the daemon takes is hearing from the peer.
    let heartbeat = PeerMessage::Records {
        protocol: PROTOCOL,
        records: Vec::new(),
    };
    mine.send
        .send(serde_json::to_string(&heartbeat).unwrap())
        .await
        .unwrap();
    let online = loop {
        if let UiMessage::State { online, .. } = next_message(&mut socket).await {
            break online.expect("the state carries the online set");
        }
    };
    assert!(daemon.peers.online().contains(&peer));
    assert!(online.contains(&peer), "{online:?}");
    assert!(online.contains(&daemon.me), "{online:?}");

    let session = peer_session(peer, 1, SessionState::Working);
    let records = PeerMessage::Records {
        protocol: PROTOCOL,
        records: vec![session.clone()],
    };
    mine.send
        .send(serde_json::to_string(&records).unwrap())
        .await
        .unwrap();
    match next_message(&mut socket).await {
        UiMessage::Record { record, .. } => assert_eq!(record, session),
        other => panic!("the peer's record did not come next: {other:?}"),
    }

    // The peer says nothing more, so it is offline OFFLINE_AFTER (15 s) after its record.
    let id = match &session {
        AnyRecord::Session(s) => s.body.id,
        _ => unreachable!(),
    };
    let (records, online) = tokio::time::timeout(OFFLINE_AFTER + WAIT, async {
        loop {
            if let UiMessage::State {
                records, online, ..
            } = next_message(&mut socket).await
            {
                return (records, online.expect("the state carries the online set"));
            }
        }
    })
    .await
    .expect("the state comes again once the peer is offline");
    assert!(!daemon.peers.online().contains(&peer));
    assert!(!online.contains(&peer), "{online:?}");
    assert!(online.contains(&daemon.me), "{online:?}");
    assert_eq!(
        session_states(&records, id),
        vec![SessionState::Unreachable]
    );
    drop(mine);
}

/// Puts a row this build cannot read into the daemon's store, as a newer build on `owner`
/// would have left it before a rollback.
fn insert_unreadable(daemon: &Daemon, owner: MachineId, version: u64) {
    let conn = rusqlite::Connection::open(daemon.data.path().join("store.sqlite")).unwrap();
    conn.execute(
        "INSERT INTO records (kind, id, owner, version, record) VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![
            "printer",
            format!("unreadable-{version}"),
            owner.to_string(),
            version as i64,
            format!(
                r#"{{"kind":"printer","owner":"{owner}","version":{version},"deleted":false,"body":{{}}}}"#
            )
        ],
    )
    .unwrap();
}

/// A record the store cannot read leaves its owner's changes up to it out, as the state does,
/// and the socket goes on sending every other change and the owner's later ones.
#[tokio::test]
async fn events_go_on_past_a_record_this_build_cannot_read() {
    let daemon = Daemon::new(TURN).await;
    let (mut socket, _) = daemon.events().await;
    let other = MachineId::random();
    insert_unreadable(&daemon, other, 1);
    // The socket meets the row within a few reads.
    let frames = frames_within(&mut socket, 3 * EVENTS_EVERY).await;
    assert!(frames.is_empty(), "{frames:?}");

    daemon.add_machine();
    loop {
        if matches!(next_message(&mut socket).await, UiMessage::Settings { .. }) {
            break;
        }
    }
    let later = peer_session(other, 2, SessionState::Idle);
    assert!(matches!(
        daemon.store.lock().unwrap().apply(&later, other).unwrap(),
        crate::store::Applied::Stored
    ));
    match next_message(&mut socket).await {
        UiMessage::Record { record, .. } => assert_eq!(record, later),
        other => panic!("the owner's later record did not come next: {other:?}"),
    }
}

#[tokio::test]
async fn events_send_a_change_once() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let (mut socket, _) = daemon.events().await;
    let workspace = daemon.create_workspace(project, "once").await;
    let seen = until_seen(&mut socket, |seen| {
        seen.iter()
            .any(|r| matches!(r, AnyRecord::Workspace(w) if w.body.id == workspace))
    })
    .await;
    let version = seen
        .iter()
        .find_map(|r| match r {
            AnyRecord::Workspace(w) if w.body.id == workspace => Some(w.version),
            _ => None,
        })
        .unwrap();
    for frame in frames_within(&mut socket, 3 * EVENTS_EVERY).await {
        match frame {
            UiMessage::Record { record, .. } => assert!(
                !matches!(&record, AnyRecord::Workspace(w) if w.body.id == workspace),
                "the workspace record was sent again at version {version}: {record:?}"
            ),
            UiMessage::Settings { .. }
            | UiMessage::FactoryStatus { .. }
            | UiMessage::HostRecords { .. } => {}
            UiMessage::Held { .. } => panic!("a held record nobody changed was sent"),
            UiMessage::State { .. } => panic!("the state was sent again"),
        }
    }
}

#[tokio::test]
async fn events_send_a_settings_change_once() {
    let daemon = Daemon::new(TURN).await;
    let (mut socket, _) = daemon.events().await;
    let project = daemon.project();
    loop {
        if let UiMessage::Settings { settings, .. } = next_message(&mut socket).await {
            assert!(settings.project(project).is_some());
            break;
        }
    }
    for frame in frames_within(&mut socket, 3 * EVENTS_EVERY).await {
        assert!(
            !matches!(frame, UiMessage::Settings { .. } | UiMessage::State { .. }),
            "the settings were sent again: {frame:?}"
        );
    }
}

// --- terminals, more ---

/// The next text frame of a terminal socket, past the binary output.
async fn next_control(socket: &mut Socket) -> serde_json::Value {
    loop {
        let frame = tokio::time::timeout(WAIT, socket.next())
            .await
            .expect("a control frame arrives in time")
            .expect("the socket stays open")
            .unwrap();
        if let Message::Text(text) = frame {
            return serde_json::from_str(text.as_str()).unwrap();
        }
    }
}

#[tokio::test]
async fn a_resize_reaches_the_terminal() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "resize").await;
    let shell: TerminalId = daemon
        .call("POST", &format!("/api/workspaces/{workspace}/shells"), None)
        .await
        .id();
    let (mut socket, _) =
        tokio_tungstenite::connect_async(daemon.ws_url(&format!("/api/terminals/{shell}")))
            .await
            .unwrap();
    socket
        .send(Message::text(r#"{"type":"resize","cols":100,"rows":30}"#))
        .await
        .unwrap();
    socket
        .send(Message::binary(&b"stty size\n"[..]))
        .await
        .unwrap();
    // The echo of the command holds no digits; only the answer does.
    read_until(&mut socket, "30 100").await;
}

#[tokio::test]
async fn input_the_terminal_refuses_is_an_error_frame_and_the_socket_stays_open() {
    let daemon = Daemon::new(TURN).await;
    let id = cat(&daemon).await;
    let (mut socket, _) =
        tokio_tungstenite::connect_async(daemon.ws_url(&format!("/api/terminals/{id}")))
            .await
            .unwrap();
    let flood = vec![b'x'; foundry_holder::protocol::MAX_PENDING_INPUT + 1];
    socket.send(Message::binary(flood)).await.unwrap();
    let control = next_control(&mut socket).await;
    assert_eq!(control["type"], "error", "{control}");
    assert!(control["error"].is_string(), "{control}");
    socket
        .send(Message::binary(&b"still open\n"[..]))
        .await
        .unwrap();
    read_until(&mut socket, "still open").await;
}

#[tokio::test]
async fn a_client_cut_off_for_falling_behind_is_closed_with_1013() {
    let daemon = Daemon::new(TURN).await;
    let cwd = daemon.data.path().to_path_buf();
    let written = cwd.join("written");
    let id = daemon
        .terminals
        .start(
            WorkspaceId::random(),
            &cwd,
            &[
                "/bin/sh".to_owned(),
                "-c".to_owned(),
                "read go; head -c 30000000 /dev/zero | tr '\\0' x; touch written; sleep 60"
                    .to_owned(),
            ],
            &[],
        )
        .await
        .unwrap();
    let (mut socket, _) =
        tokio_tungstenite::connect_async(daemon.ws_url(&format!("/api/terminals/{id}")))
            .await
            .unwrap();
    // The child writes only once the socket is open: a flood under way while the daemon attaches
    // can cut the daemon off before it has the snapshot, which fails the attach itself.
    socket.send(Message::Binary("\n".into())).await.unwrap();
    // Not reading until the child has written all of it lets this client's backlog in the
    // holder pass its limit, however slowly the child writes: what lies between the holder and
    // this client holds far less than the 30 MB.
    tokio::time::timeout(WAIT, async {
        while !written.exists() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the child writes all its output in time");
    loop {
        let frame = tokio::time::timeout(WAIT, socket.next())
            .await
            .expect("the socket closes once the holder cuts the client off");
        match frame {
            Some(Ok(Message::Close(Some(close)))) => {
                assert_eq!(u16::from(close.code), 1013, "{close:?}");
                break;
            }
            Some(Ok(_)) => {}
            other => panic!("the socket ended without a close frame: {other:?}"),
        }
    }
}

/// Input the holder never answers, because it is stopped, ends the socket with 1011 and the
/// reason, not with 1000 or 1013.
#[tokio::test]
async fn input_the_holder_never_answers_closes_the_socket_with_1011_and_the_reason() {
    let daemon = Daemon::new(TURN).await;
    let id = cat(&daemon).await;
    let (mut socket, _) =
        tokio_tungstenite::connect_async(daemon.ws_url(&format!("/api/terminals/{id}")))
            .await
            .unwrap();
    socket
        .send(Message::binary(&b"before\n"[..]))
        .await
        .unwrap();
    read_until(&mut socket, "before").await;

    let stopped = crate::test_holder::HolderStopped::of(id);
    socket.send(Message::binary(&b"after\n"[..])).await.unwrap();
    loop {
        let frame = tokio::time::timeout(2 * WAIT, socket.next())
            .await
            .expect("the socket closes once the holder does not answer");
        match frame {
            Some(Ok(Message::Close(Some(close)))) => {
                assert_eq!(u16::from(close.code), 1011, "{close:?}");
                assert!(close.reason.contains(&id.to_string()), "{close:?}");
                break;
            }
            Some(Ok(_)) => {}
            other => panic!("the socket ended without a close frame: {other:?}"),
        }
    }
    drop(stopped);
}

/// A close reason is redacted before it is cut to the 123 bytes a close frame carries, and the
/// cut never splits a character.
#[test]
fn a_close_reason_is_redacted_then_cut_on_a_character_boundary() {
    assert_eq!(terminals::close_reason("exited"), "exited");
    // Cut before redacting, the first would keep `user:secret-tok` with no `@` to hide it.
    let url = format!("{}https://user:secret-token@host/r.git", "x".repeat(100));
    let reason = terminals::close_reason(&url);
    assert!(!reason.contains("secret"), "{reason}");
    assert!(reason.len() <= 123, "{reason}");
    // One of these two puts byte 123 inside a two-byte character.
    for pad in ["", "x"] {
        let long = format!("terminal: https://u:t@h/{pad}{}", "é".repeat(80));
        let reason = terminals::close_reason(&long);
        assert!(reason.len() <= 123 && reason.len() >= 122, "{reason}");
        assert!(redact(&long).starts_with(&reason), "{reason}");
        assert!(!reason.contains("u:t"), "{reason}");
    }
}

#[tokio::test]
async fn ids_that_do_not_parse_and_a_base_that_is_not_there_are_answered_in_json() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    for path in [
        "/api/workspaces/not-an-id/shells",
        "/api/terminals/not-an-id/close",
    ] {
        let reply = daemon.call("POST", path, None).await;
        assert_eq!(reply.status, 404, "{path}: {}", reply.body);
        assert!(reply.json()["error"].is_string(), "{path}: {}", reply.body);
    }
    let reply = daemon
        .call(
            "POST",
            "/api/workspaces",
            Some(serde_json::json!({"project": project, "base": "nope", "name": "x"})),
        )
        .await;
    assert_eq!(reply.status, 422, "{}", reply.body);
    assert!(reply.json()["error"].is_string(), "{}", reply.body);
}

// --- secrets ---

#[test]
fn a_projects_repo_inside_an_overwritten_item_is_shown_redacted() {
    use foundry_proto::settings::{Overwritten, SettingKey, SettingValue, SharedSettings, Stamp};
    let project = |name: &str, secret: &str| Project {
        id: ProjectId(uuid::Uuid::from_u128(7)),
        name: name.into(),
        repo: format!("https://x-access-token:{secret}@example.invalid/o/{name}.git"),
    };
    let settings = SharedSettings {
        projects: vec![project("kept", "kept-secret")],
        overwritten: [
            (
                SettingKey::Project(ProjectId(uuid::Uuid::from_u128(7))),
                Overwritten {
                    kept: Some(SettingValue::Project(project("kept", "kept-secret"))),
                    lost: Some(SettingValue::Project(project("lost", "lost-secret"))),
                    lost_stamp: Stamp::NONE,
                },
            ),
            (
                SettingKey::Project(ProjectId(uuid::Uuid::from_u128(8))),
                Overwritten {
                    kept: None,
                    lost: Some(SettingValue::Project(project("gone", "gone-secret"))),
                    lost_stamp: Stamp::NONE,
                },
            ),
        ]
        .into(),
        ..SharedSettings::default()
    };
    let said = serde_json::to_string(&shown(settings)).unwrap();
    for secret in ["kept-secret", "lost-secret", "gone-secret"] {
        assert!(!said.contains(secret), "{said}");
    }
    for name in ["kept", "lost", "gone"] {
        assert!(
            said.contains(&format!("example.invalid/o/{name}.git")),
            "{said}"
        );
    }
}

#[test]
fn credentials_in_a_url_are_hidden() {
    for (text, secret) in [
        (
            "fatal: unable to access 'https://x-access-token:ghp_s3cret@github.com/o/r.git/'",
            "ghp_s3cret",
        ),
        ("https://ghp_t0ken@github.com/o/r.git", "ghp_t0ken"),
        ("ssh://deploy:hunter2@host/r.git and more", "hunter2"),
    ] {
        let shown = redact(text);
        assert!(!shown.contains(secret), "{shown}");
        assert!(
            shown.contains("github.com") || shown.contains("host/r.git"),
            "{shown}"
        );
    }
    assert_eq!(redact("git@github.com:o/r.git"), "git@github.com:o/r.git");
    assert_eq!(redact("no url here"), "no url here");
}

/// The status and body `error` answers with.
async fn answered(error: ApiError) -> (u16, String) {
    let response = error.into_response();
    let status = response.status().as_u16();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

#[tokio::test]
async fn an_error_response_hides_the_credentials_in_every_text_it_holds() {
    let url = "https://x-access-token:SECRET@host/r.git";
    let (status, body) = answered(ApiError::Workspace(WorkspaceError::Git {
        command: "fetch",
        stderr: format!("fatal: unable to access '{url}/'"),
    }))
    .await;
    assert_eq!(status, 500);
    assert!(body.contains("host/r.git"), "{body}");
    assert!(!body.contains("SECRET"), "{body}");

    let (status, body) = answered(ApiError::Workspace(WorkspaceError::Dirty(Dirty {
        uncommitted: vec![format!("notes {url}")],
        unpushed: vec![format!("abc123 push to {url}")],
        submodules: vec![format!("sub {url}")],
        detached: false,
        factory_sessions: Vec::new(),
    })))
    .await;
    assert_eq!(status, 409);
    assert!(!body.contains("SECRET"), "{body}");
    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
    for list in ["uncommitted", "unpushed", "submodules"] {
        let items = body[list].as_array().unwrap();
        assert_eq!(items.len(), 1, "{list}");
        assert!(items[0].as_str().unwrap().contains("***@host"), "{list}");
    }
}

/// Asserts `error` answers with `status` and a body whose `error` is its message.
async fn assert_answered(error: WorkspaceError, status: u16) {
    let message = error.to_string();
    let (answered_status, body) = answered(ApiError::Workspace(error)).await;
    assert_eq!(answered_status, status, "{message}: {body}");
    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["error"], message.as_str(), "{body}");
}

#[tokio::test]
async fn a_repo_git_cannot_fetch_is_named_as_such_beside_the_text_and_no_other_git_failure_is() {
    let reason = |command| async move {
        let (_, body) = answered(ApiError::Workspace(WorkspaceError::Git {
            command,
            stderr: "fatal: 'notaurl' does not appear to be a git repository".into(),
        }))
        .await;
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert!(
            body["error"].as_str().unwrap().contains("notaurl"),
            "{body}"
        );
        body.get("reason").cloned()
    };
    assert_eq!(reason("fetch").await, Some(serde_json::json!("git_fetch")));
    assert_eq!(reason("worktree add").await, None);
    let (_, body) = answered(ApiError::Workspace(WorkspaceError::UnknownBase("x".into()))).await;
    assert!(!body.contains("reason"), "{body}");
}

#[tokio::test]
async fn a_branch_name_that_is_no_plain_branch_is_unprocessable() {
    assert_answered(WorkspaceError::BranchRefused("-x/../main".into()), 422).await;
}

#[tokio::test]
async fn no_default_branch_is_unprocessable_and_asks_for_the_branch() {
    assert_answered(WorkspaceError::NoDefaultBase, 422).await;
    let (_, body) = answered(ApiError::Workspace(WorkspaceError::NoDefaultBase)).await;
    assert!(body.contains("name the branch to start from"), "{body}");
}

#[tokio::test]
async fn a_commit_that_is_no_full_commit_id_is_unprocessable() {
    assert_answered(WorkspaceError::NotACommitId("abc123".into()), 422).await;
}

#[tokio::test]
async fn a_commit_the_remote_does_not_have_is_unprocessable() {
    assert_answered(WorkspaceError::UnknownCommitId("a".repeat(40)), 422).await;
}

#[tokio::test]
async fn a_branch_checked_out_in_another_workspace_is_a_conflict() {
    assert_answered(WorkspaceError::BranchCheckedOut("fac/9-1".into()), 409).await;
}

#[tokio::test]
async fn a_factory_project_whose_login_has_no_usable_token_here_is_unprocessable_and_shows_no_token()
 {
    // A token held for the login that git could not be given, so none is usable.
    let token = "ghp_unusable_0123456789";
    let secrets = crate::secrets::MemorySecrets::default();
    crate::secrets::Secrets::set(&secrets, "github:octocat", &format!("{token}\u{7}")).unwrap();
    let data = tempfile::tempdir().unwrap();
    let no_token = crate::git_auth::GitAuth::for_login(&secrets, "octocat", data.path())
        .expect_err("an unusable token gives no auth");
    assert!(
        matches!(no_token, crate::git_auth::NoToken::Unset { .. }),
        "{no_token}"
    );
    let error = WorkspaceError::from(no_token);
    let message = error.to_string();
    let (status, body) = answered(ApiError::Workspace(error)).await;
    assert_eq!(status, 422, "{body}");
    assert!(!body.contains(token), "{body}");
    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["error"], message.as_str(), "{body}");

    // The same over the route, from a daemon whose workspaces hold no secret store, so no token
    // for the project's login.
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    {
        let mut store = daemon.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.project_factory.insert(
            project,
            foundry_proto::factory::ProjectFactory {
                on: true,
                logins: vec!["octocat".into()],
                paused: false,
                ..Default::default()
            },
        );
        assert!(store.apply_settings(settings).unwrap());
    }
    let reply = daemon
        .call(
            "POST",
            "/api/workspaces",
            Some(serde_json::json!({"project": project, "base": "main", "name": "factory"})),
        )
        .await;
    assert_eq!(reply.status, 422, "{}", reply.body);
    assert_eq!(
        reply.json()["error"],
        "this machine holds no usable GitHub token for octocat",
        "{}",
        reply.body
    );
}

#[tokio::test]
async fn a_token_this_machine_cannot_read_or_hand_to_git_is_still_a_server_error() {
    let unread = WorkspaceError::from(crate::git_auth::NoToken::Store {
        login: "octocat".into(),
        source: crate::secrets::SecretsError::Locked {
            path: PathBuf::from("/data/secrets.json"),
        },
    });
    assert_answered(unread, 500).await;
    let unwritten = WorkspaceError::from(crate::git_auth::NoToken::Askpass {
        path: PathBuf::from("/data/askpass"),
        source: std::io::Error::other("disk full"),
    });
    assert_answered(unwritten, 500).await;
}

#[tokio::test]
async fn no_response_contains_a_secret() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let repo_secret = format!("repo-secret-{}", uuid::Uuid::new_v4());
    daemon.add_project(Project {
        id: ProjectId::random(),
        name: "private".into(),
        repo: format!("https://x-access-token:{repo_secret}@example.invalid/o/r.git"),
    });
    // Its first frame, the state, is read here; it holds the first secret project only.
    let (mut socket, _) = daemon.events().await;
    let mut said = Vec::new();
    // A project added once the socket is open reaches it as a Settings frame.
    let late_secret = format!("late-secret-{}", uuid::Uuid::new_v4());
    daemon.add_project(Project {
        id: ProjectId::random(),
        name: "late".into(),
        repo: format!("https://deploy:{late_secret}@example.invalid/o/late.git"),
    });

    let reply = daemon
        .call(
            "POST",
            "/api/workspaces",
            Some(serde_json::json!({"project": project, "base": "main", "name": "keys"})),
        )
        .await;
    said.push(reply.body.clone());
    let workspace: WorkspaceId = reply.id();
    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{workspace}/sessions"),
            Some(serde_json::json!({"model": MODEL})),
        )
        .await;
    said.push(reply.body.clone());
    let session: SessionId = reply.id();
    // Read now: the curl configs go when the session ends.
    let tokens = daemon.hook_tokens();
    assert!(!tokens.is_empty(), "no hook token found to check");
    said.push(daemon.call("GET", "/api/state", None).await.body);
    // Every frame the events socket sent, up to the session going idle.
    let mut seen = Vec::new();
    let mut settings_frames = 0;
    while !session_states(&seen, session).contains(&SessionState::Idle) {
        let text = next_text(&mut socket).await;
        match serde_json::from_str(&text).unwrap() {
            UiMessage::Record { record, .. } => seen.push(record),
            UiMessage::State { records, .. } => seen.extend(records),
            UiMessage::Settings { settings, .. } => {
                settings_frames += 1;
                assert!(settings.projects.iter().any(|p| p.name == "late"));
            }
            UiMessage::FactoryStatus { .. }
            | UiMessage::Held { .. }
            | UiMessage::HostRecords { .. } => {}
        }
        said.push(text);
    }
    assert!(
        settings_frames > 0,
        "no Settings frame carried the late project"
    );
    // The read routes, before the archive takes the workspace away.
    for path in [
        "/api/briefs".to_owned(),
        format!("/api/sessions/{session}/trail"),
        format!("/api/workspaces/{workspace}/changes"),
        format!("/api/workspaces/{workspace}/pr"),
    ] {
        let reply = daemon.call("GET", &path, None).await;
        assert_eq!(reply.status, 200, "{path}: {}", reply.body);
        said.push(reply.body);
    }
    for (method, path) in [
        ("POST", format!("/api/workspaces/{workspace}/archive")),
        ("POST", "/api/workspaces".to_owned()),
        ("GET", "/api/nothing".to_owned()),
    ] {
        said.push(daemon.call(method, &path, None).await.body);
    }

    let said = said.join("\n");
    for secret in tokens.iter().map(String::as_str).chain([
        daemon.key.as_str(),
        repo_secret.as_str(),
        late_secret.as_str(),
    ]) {
        assert!(!said.contains(secret), "a response holds a secret");
    }
}

#[tokio::test]
async fn changes_list_each_file_with_its_hunks_and_hide_credentials_in_urls() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "changed").await;
    let worktree = daemon.workspaces.worktree(workspace).await.unwrap();
    std::fs::write(
        worktree.join("notes.txt"),
        "clone https://bot:hunter2@example.com/r.git\n",
    )
    .unwrap();
    std::fs::write(worktree.join("mirror.txt"), "m\n").unwrap();
    git(&worktree, &["add", "mirror.txt"]);
    git(
        &worktree,
        &[
            "commit",
            "-q",
            "-m",
            "mirror to https://bot:hunter2@example.com/r.git",
        ],
    );

    let path = format!("/api/workspaces/{workspace}/changes");
    let reply = daemon.call("GET", &path, None).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let json = reply.json();
    assert_eq!(json["base"], "main");
    let files = json["files"].as_array().unwrap();
    let notes = files.iter().find(|f| f["path"] == "notes.txt").unwrap();
    assert_eq!(notes["status"], "untracked");
    assert_eq!(notes["added"], 1);
    assert_eq!(notes["uncommitted"], true);
    let patch = notes["patch"].as_str().unwrap();
    assert!(
        patch.starts_with("@@ -0,0 +1,1 @@\n+clone https://"),
        "{patch}"
    );
    let subject = json["commits"][0]["subject"].as_str().unwrap();
    assert_eq!(subject, "mirror to https://***@example.com/r.git");
    assert!(!reply.body.contains("hunter2"), "{}", reply.body);

    let reply = daemon
        .call(
            "GET",
            &format!("/api/workspaces/{}/changes", WorkspaceId::random()),
            None,
        )
        .await;
    assert_eq!(reply.status, 404, "{}", reply.body);
}

#[tokio::test]
async fn a_commit_read_shows_its_own_change_and_hides_credentials_in_urls() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "stepped").await;
    let worktree = daemon.workspaces.worktree(workspace).await.unwrap();
    std::fs::write(
        worktree.join("mirror.txt"),
        "clone https://bot:hunter2@example.com/r.git\n",
    )
    .unwrap();
    git(&worktree, &["add", "mirror.txt"]);
    git(
        &worktree,
        &[
            "commit",
            "-q",
            "-m",
            "mirror to https://bot:hunter2@example.com/r.git",
        ],
    );
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .current_dir(&worktree)
        .output()
        .unwrap();
    let hash = String::from_utf8(out.stdout).unwrap();
    let hash = hash.trim();

    let reply = daemon
        .call(
            "GET",
            &format!("/api/workspaces/{workspace}/commits/{hash}"),
            None,
        )
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let json = reply.json();
    assert_eq!(json["commits"][0]["hash"], hash);
    assert_eq!(
        json["commits"][0]["subject"],
        "mirror to https://***@example.com/r.git"
    );
    assert_eq!(json["files"][0]["path"], "mirror.txt");
    assert!(!reply.body.contains("hunter2"), "{}", reply.body);

    let reply = daemon
        .call(
            "GET",
            &format!("/api/workspaces/{workspace}/commits/0000000"),
            None,
        )
        .await;
    assert_eq!(reply.status, 404, "{}", reply.body);
}

#[tokio::test]
async fn a_workspaces_pr_read_says_what_is_only_on_this_machine() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "only here").await;
    let worktree = daemon.workspaces.worktree(workspace).await.unwrap();
    git(&worktree, &["commit", "-q", "--allow-empty", "-m", "one"]);

    let reply = daemon
        .call("GET", &format!("/api/workspaces/{workspace}/pr"), None)
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let json = reply.json();
    assert_eq!(json["branch"], "only-here");
    assert_eq!(json["pushed"], false);
    assert_eq!(json["unpushed"], 1);
    assert_eq!(json["pr"], serde_json::Value::Null);
    assert_eq!(json["unreachable"], false);

    let reply = daemon
        .call(
            "GET",
            &format!("/api/workspaces/{}/pr", WorkspaceId::random()),
            None,
        )
        .await;
    assert_eq!(reply.status, 404, "{}", reply.body);
}

#[tokio::test]
async fn a_pull_request_read_hides_credentials_in_its_title_and_link() {
    use std::os::unix::fs::PermissionsExt as _;
    let gh = tempfile::tempdir().unwrap();
    let answer = gh.path().join("answer.json");
    let stub = gh.path().join("gh");
    std::fs::write(&stub, format!("#!/bin/sh\ncat '{}'\n", answer.display())).unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let daemon = Daemon::start_with(TURN, built("foundry-holder"), &[], false, Some(&stub)).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "mirrored").await;
    let worktree = daemon.workspaces.worktree(workspace).await.unwrap();
    git(
        &worktree,
        &["commit", "-q", "--allow-empty", "-m", "mirror"],
    );
    git(&worktree, &["push", "-q", "origin", "HEAD"]);
    let out = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&worktree)
        .output()
        .unwrap();
    let head = String::from_utf8(out.stdout).unwrap();
    std::fs::write(
        &answer,
        format!(
            r#"[{{"number":7,"title":"mirror to https://bot:hunter2@example.com/r.git","url":"https://bot:hunter2@github.com/o/r/pull/7","state":"OPEN","isDraft":false,"reviewDecision":"","statusCheckRollup":[],"headRefOid":"{}"}}]"#,
            head.trim()
        ),
    )
    .unwrap();

    let reply = daemon
        .call("GET", &format!("/api/workspaces/{workspace}/pr"), None)
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let json = reply.json();
    assert_eq!(json["pr"]["number"], 7, "{}", reply.body);
    assert_eq!(
        json["pr"]["title"],
        "mirror to https://***@example.com/r.git"
    );
    assert_eq!(json["pr"]["url"], "https://***@github.com/o/r/pull/7");
    assert!(!reply.body.contains("hunter2"), "{}", reply.body);
}

#[tokio::test]
async fn a_post_to_pr_answers_what_the_get_answers_with_credentials_hidden() {
    use std::os::unix::fs::PermissionsExt as _;
    let gh = tempfile::tempdir().unwrap();
    let answer = gh.path().join("answer.json");
    let stub = gh.path().join("gh");
    std::fs::write(&stub, format!("#!/bin/sh\ncat '{}'\n", answer.display())).unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let daemon = Daemon::start_with(TURN, built("foundry-holder"), &[], false, Some(&stub)).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "twin").await;
    let worktree = daemon.workspaces.worktree(workspace).await.unwrap();
    git(&worktree, &["commit", "-q", "--allow-empty", "-m", "twin"]);
    git(&worktree, &["push", "-q", "origin", "HEAD"]);
    let out = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&worktree)
        .output()
        .unwrap();
    let head = String::from_utf8(out.stdout).unwrap();
    std::fs::write(
        &answer,
        format!(
            r#"[{{"number":9,"title":"mirror to https://bot:hunter2@example.com/r.git","url":"https://bot:hunter2@github.com/o/r/pull/9","state":"OPEN","isDraft":false,"reviewDecision":"","statusCheckRollup":[],"headRefOid":"{}"}}]"#,
            head.trim()
        ),
    )
    .unwrap();

    let path = format!("/api/workspaces/{workspace}/pr");
    let read = daemon.call("GET", &path, None).await;
    let post = daemon.call("POST", &path, None).await;
    assert_eq!(read.status, 200, "{}", read.body);
    assert_eq!(post.status, read.status, "{}", post.body);
    assert_eq!(post.json(), read.json());
    assert_eq!(post.json()["pr"]["number"], 9, "{}", post.body);
    assert!(!post.body.contains("hunter2"), "{}", post.body);

    let missing = format!("/api/workspaces/{}/pr", WorkspaceId::random());
    assert_eq!(daemon.call("POST", &missing, None).await.status, 404);
}

/// The changes, a commit's diff and a session's steps answer a `POST` with no body as their
/// `GET`, passwords in URLs hidden the same, so the read can be carried to the owner.
#[tokio::test]
async fn a_post_to_changes_a_commit_and_a_trail_answers_what_the_get_answers() {
    let daemon = Daemon::new(
        "
- hook: {event: UserPromptSubmit, prompt: \"fetch https://me:hunter2@example.com/a\"}
- hook: {event: PreToolUse, tool_name: Read, tool_input: {file_path: \"notes.md\"}}
- hook: {event: Stop}
- wait_input
",
    )
    .await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "twins").await;
    let worktree = daemon.workspaces.worktree(workspace).await.unwrap();
    std::fs::write(
        worktree.join("notes.md"),
        "see https://bot:hunter2@example.com/r.git\n",
    )
    .unwrap();
    git(&worktree, &["add", "notes.md"]);
    git(
        &worktree,
        &[
            "commit",
            "-q",
            "-m",
            "mirror to https://bot:hunter2@example.com/r.git",
        ],
    );
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .current_dir(&worktree)
        .output()
        .unwrap();
    let hash = String::from_utf8(out.stdout).unwrap().trim().to_owned();
    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{workspace}/sessions"),
            Some(serde_json::json!({"model": MODEL})),
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let session: SessionId = reply.id();
    let trail = format!("/api/sessions/{session}/trail");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while daemon.call("GET", &trail, None).await.json()["steps"]
        .as_array()
        .map_or(0, Vec::len)
        < 3
    {
        assert!(tokio::time::Instant::now() < deadline, "not three steps");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let changes = format!("/api/workspaces/{workspace}/changes");
    let commit = format!("/api/workspaces/{workspace}/commits/{hash}");
    for path in [&changes, &commit, &trail] {
        let read = daemon.call("GET", path, None).await;
        let post = daemon.call("POST", path, None).await;
        assert_eq!(read.status, 200, "{path}: {}", read.body);
        assert_eq!(post.status, read.status, "{path}: {}", post.body);
        assert_eq!(post.json(), read.json(), "{path}");
        assert!(!post.body.contains("hunter2"), "{path}: {}", post.body);
    }
    let changed = daemon.call("POST", &changes, None).await.json();
    assert_eq!(changed["files"][0]["path"], "notes.md", "{changed}");
    let one = daemon.call("POST", &commit, None).await.json();
    assert_eq!(one["files"][0]["path"], "notes.md", "{one}");
    let steps = daemon.call("POST", &trail, None).await.json();
    assert_eq!(steps["steps"].as_array().map(Vec::len), Some(3), "{steps}");

    let gone = WorkspaceId::random();
    for path in [
        format!("/api/workspaces/{gone}/changes"),
        format!("/api/workspaces/{gone}/commits/{hash}"),
        format!("/api/sessions/{}/trail", SessionId::random()),
    ] {
        let read = daemon.call("GET", &path, None).await;
        let post = daemon.call("POST", &path, None).await;
        assert_eq!(read.status, 404, "{path}: {}", read.body);
        assert_eq!(post.status, read.status, "{path}: {}", post.body);
        assert_eq!(post.json(), read.json(), "{path}");
    }
}

// --- calls carried to another machine ---

/// A workspace of `owner`, held here as a peer's record is.
fn peer_workspace(daemon: &Daemon, owner: MachineId) -> WorkspaceId {
    let id = WorkspaceId::random();
    let record = AnyRecord::Workspace(Record {
        owner,
        version: 1,
        deleted: false,
        body: foundry_proto::record::Workspace {
            id,
            project: ProjectId::random(),
            name: "far work".into(),
            branch: "far-work".into(),
            base: "main".into(),
            setup: None,
        },
    });
    daemon.store.lock().unwrap().apply(&record, owner).unwrap();
    id
}

#[tokio::test]
async fn machines_lists_this_machine_and_each_listed_one_with_whether_it_is_online() {
    let daemon = Daemon::new(TURN).await;
    let peer = daemon.add_machine();
    let reply = daemon.call("GET", "/api/machines", None).await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    assert_eq!(
        reply.json(),
        serde_json::json!({
            "me": daemon.me,
            "machines": [{"id": peer, "name": "peer", "online": false}],
        })
    );
}

#[tokio::test]
async fn a_create_naming_this_machine_makes_the_workspace_here() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let body = serde_json::json!({"project": project, "base": "main", "name": "here", "machine": daemon.me});
    let reply = daemon.call("POST", "/api/workspaces", Some(body)).await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let id: WorkspaceId = reply.id();
    assert!(
        daemon
            .records()
            .iter()
            .any(|r| matches!(r, AnyRecord::Workspace(w) if w.body.id == id))
    );
}

#[tokio::test]
async fn a_create_naming_a_machine_not_listed_is_503_and_makes_nothing() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let stranger = MachineId::random();
    let body =
        serde_json::json!({"project": project, "base": "main", "name": "far", "machine": stranger});
    let reply = daemon.call("POST", "/api/workspaces", Some(body)).await;
    assert_eq!(reply.status, 503, "{}", reply.body);
    assert!(
        reply.json()["error"]
            .as_str()
            .unwrap()
            .contains(&stranger.to_string())
    );
    assert!(
        daemon
            .records()
            .iter()
            .all(|r| !matches!(r, AnyRecord::Workspace(_)))
    );
}

#[tokio::test]
async fn a_create_or_action_for_an_offline_machine_is_503_naming_it_and_changes_nothing() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let peer = daemon.add_machine();
    let body =
        serde_json::json!({"project": project, "base": "main", "name": "far", "machine": peer});
    let reply = daemon.call("POST", "/api/workspaces", Some(body)).await;
    assert_eq!(reply.status, 503, "{}", reply.body);
    assert_eq!(reply.json()["error"], "peer is offline");

    let workspace = peer_workspace(&daemon, peer);
    for (path, body) in [
        ("sessions", Some(serde_json::json!({"model": MODEL}))),
        ("shells", None),
        ("archive", Some(serde_json::json!({"force": true}))),
    ] {
        let path = format!("/api/workspaces/{workspace}/{path}");
        let reply = daemon.call("POST", &path, body).await;
        assert_eq!(reply.status, 503, "{path}: {}", reply.body);
        assert_eq!(reply.json()["error"], "peer is offline", "{path}");
    }
    assert!(daemon.records().iter().all(|r| !matches!(
        r,
        AnyRecord::Workspace(_) | AnyRecord::Terminal(_) | AnyRecord::Session(_)
    )));
}

#[tokio::test]
async fn a_close_of_an_offline_machines_terminal_is_503_naming_it() {
    let daemon = Daemon::new(TURN).await;
    let peer = daemon.add_machine();
    let terminal = TerminalId::random();
    let record = AnyRecord::Terminal(Record {
        owner: peer,
        version: 1,
        deleted: false,
        body: foundry_proto::record::Terminal {
            id: terminal,
            workspace: WorkspaceId::random(),
            state: TerminalState::Running,
            exit_code: None,
        },
    });
    daemon.store.lock().unwrap().apply(&record, peer).unwrap();
    let reply = daemon
        .call("POST", &format!("/api/terminals/{terminal}/close"), None)
        .await;
    assert_eq!(reply.status, 503, "{}", reply.body);
    assert_eq!(reply.json()["error"], "peer is offline");
}

// --- rename ---

/// Session `id`'s record on `daemon`.
fn session_record(daemon: &Daemon, id: SessionId) -> Record<Session> {
    let record = daemon.store.lock().unwrap().session(id).unwrap();
    record.expect("the session's record")
}

/// The name session `id`'s record holds on `daemon`.
fn name_of(daemon: &Daemon, id: SessionId) -> Option<String> {
    session_record(daemon, id).body.name
}

#[tokio::test]
async fn a_running_session_is_renamed_on_one_trimmed_line_cut_with_secrets_hidden_and_an_empty_name_clears_it()
 {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let workspace = daemon.create_workspace(project, "named").await;
    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{workspace}/sessions"),
            Some(serde_json::json!({"model": MODEL})),
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let session: SessionId = reply.id();
    let path = format!("/api/sessions/{session}/rename");
    let rename =
        |name: String| daemon.call("POST", &path, Some(serde_json::json!({ "name": name })));

    let reply = rename("  tidy   the\ncart  ".into()).await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    assert_eq!(name_of(&daemon, session).as_deref(), Some("tidy the cart"));

    let token = "ghp_0123456789abcdefABCDEF0123456789";
    let reply = rename(format!("use {} and {token}", daemon.key)).await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    let hidden = name_of(&daemon, session).unwrap();
    assert!(
        !hidden.contains(&daemon.key) && !hidden.contains(token),
        "{hidden}"
    );
    assert_eq!(hidden, "use ••• and •••");

    let reply = rename("a".repeat(300)).await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    let cut = name_of(&daemon, session).unwrap();
    assert_eq!(cut.chars().count(), 120, "{cut}");
    assert!(cut.ends_with('…'), "{cut}");

    let deadline = tokio::time::Instant::now() + WAIT;
    let record = loop {
        let record = session_record(&daemon, session);
        if record.body.state == SessionState::Idle {
            break record;
        }
        assert!(tokio::time::Instant::now() < deadline, "{record:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(
        record.body.name.as_deref(),
        Some(cut.as_str()),
        "a change of state keeps the name"
    );
    let reply = rename("   ".into()).await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    let cleared = session_record(&daemon, session);
    assert_eq!(cleared.body.name, None);
    assert!(
        cleared.version > record.version,
        "a rename is a new version"
    );
    assert_eq!(cleared.body.state, record.body.state);
}

#[tokio::test]
async fn an_ended_session_of_this_machine_is_renamed_and_an_unknown_gone_or_misshapen_one_is_refused()
 {
    let daemon = Daemon::new(TURN).await;
    let version = daemon.store.lock().unwrap().own_next_version().unwrap();
    let mut ended = peer_session(daemon.me, version, SessionState::Finished);
    daemon
        .store
        .lock()
        .unwrap()
        .apply(&ended, daemon.me)
        .unwrap();
    let AnyRecord::Session(record) = &ended else {
        unreachable!()
    };
    let id = record.body.id;
    let reply = daemon
        .call(
            "POST",
            &format!("/api/sessions/{id}/rename"),
            Some(serde_json::json!({"name": "the date library"})),
        )
        .await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    let renamed = daemon.store.lock().unwrap().session(id).unwrap().unwrap();
    assert_eq!(renamed.body.name.as_deref(), Some("the date library"));
    assert_eq!(renamed.body.state, SessionState::Finished);
    assert_eq!(renamed.owner, daemon.me);

    let reply = daemon
        .call(
            "POST",
            &format!("/api/sessions/{id}/rename"),
            Some(serde_json::json!({"title": "not the field"})),
        )
        .await;
    assert_eq!(reply.status, 422, "{}", reply.body);

    let unknown = SessionId::random();
    let reply = daemon
        .call(
            "POST",
            &format!("/api/sessions/{unknown}/rename"),
            Some(serde_json::json!({"name": "anything"})),
        )
        .await;
    assert_eq!(reply.status, 404, "{}", reply.body);

    if let AnyRecord::Session(record) = &mut ended {
        record.version = daemon.store.lock().unwrap().own_next_version().unwrap();
        record.deleted = true;
    }
    daemon
        .store
        .lock()
        .unwrap()
        .apply(&ended, daemon.me)
        .unwrap();
    let reply = daemon
        .call(
            "POST",
            &format!("/api/sessions/{id}/rename"),
            Some(serde_json::json!({"name": "gone"})),
        )
        .await;
    assert_eq!(reply.status, 404, "{}", reply.body);
}

#[tokio::test]
async fn a_rename_of_an_offline_machines_session_is_503_naming_it_and_a_carried_one_runs_only_here()
{
    let daemon = Daemon::new(TURN).await;
    let peer = daemon.add_machine();
    let theirs = peer_session(peer, 1, SessionState::Working);
    daemon.store.lock().unwrap().apply(&theirs, peer).unwrap();
    let AnyRecord::Session(record) = &theirs else {
        unreachable!()
    };
    let path = format!("/api/sessions/{}/rename", record.body.id);
    let body = serde_json::json!({"name": "far"});
    let reply = daemon.call("POST", &path, Some(body.clone())).await;
    assert_eq!(reply.status, 503, "{}", reply.body);
    assert_eq!(reply.json()["error"], "peer is offline");

    let reply = carried(&daemon, &path, Some(body)).await;
    assert_eq!(reply.status, 404, "{}", reply.body);
    let held = daemon
        .store
        .lock()
        .unwrap()
        .session(record.body.id)
        .unwrap()
        .unwrap();
    assert_eq!(held.body.name, None, "nothing was renamed");
}

/// `method path` with `body`, marked as a call carried here from another machine.
async fn carried(daemon: &Daemon, path: &str, body: Option<serde_json::Value>) -> Reply {
    let host = daemon.host();
    let headers = [("Host", host.as_str()), (crate::sync::call::CARRIED, "1")];
    daemon.raw("POST", path, &headers, body).await
}

#[tokio::test]
async fn a_carried_create_naming_another_machine_is_refused_and_never_carried_on() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let peer = daemon.add_machine();
    let body =
        serde_json::json!({"project": project, "base": "main", "name": "far", "machine": peer});
    let reply = carried(&daemon, "/api/workspaces", Some(body)).await;
    assert_eq!(reply.status, 421, "{}", reply.body);
    assert_eq!(
        reply.json()["error"],
        format!("this call names machine {peer}, not this one, and is not carried on")
    );
    assert!(
        daemon
            .records()
            .iter()
            .all(|r| !matches!(r, AnyRecord::Workspace(_)))
    );

    let body = serde_json::json!({"project": project, "base": "main", "name": "unnamed"});
    let reply = carried(&daemon, "/api/workspaces", Some(body)).await;
    assert_eq!(
        reply.status, 421,
        "a carried create names its owner: {}",
        reply.body
    );
    assert_eq!(
        reply.json()["error"],
        "this call names no machine, not this one, and is not carried on"
    );
    assert!(
        daemon
            .records()
            .iter()
            .all(|r| !matches!(r, AnyRecord::Workspace(_)))
    );

    let body = serde_json::json!({"project": project, "base": "main", "name": "here", "machine": daemon.me});
    let reply = carried(&daemon, "/api/workspaces", Some(body)).await;
    assert_eq!(reply.status, 201, "{}", reply.body);
}

#[tokio::test]
async fn a_carried_action_on_another_machines_workspace_runs_only_here_and_is_404() {
    let daemon = Daemon::new(TURN).await;
    let peer = daemon.add_machine();
    let workspace = peer_workspace(&daemon, peer);
    let path = format!("/api/workspaces/{workspace}/shells");
    let reply = carried(&daemon, &path, None).await;
    assert_eq!(reply.status, 404, "{}", reply.body);
}

#[tokio::test]
async fn a_carried_pr_read_on_another_machines_workspace_runs_only_here_and_is_404() {
    let daemon = Daemon::new(TURN).await;
    let peer = daemon.add_machine();
    let workspace = peer_workspace(&daemon, peer);
    let path = format!("/api/workspaces/{workspace}/pr");
    let reply = carried(&daemon, &path, None).await;
    assert_eq!(reply.status, 404, "{}", reply.body);
}

#[tokio::test]
async fn a_pr_read_posted_for_an_offline_machines_workspace_is_carried_and_503() {
    let daemon = Daemon::new(TURN).await;
    let peer = daemon.add_machine();
    let workspace = peer_workspace(&daemon, peer);
    let path = format!("/api/workspaces/{workspace}/pr");
    let reply = daemon.call("POST", &path, None).await;
    assert_eq!(reply.status, 503, "{}", reply.body);
    assert_eq!(reply.json()["error"], "peer is offline");
    assert_eq!(daemon.call("GET", &path, None).await.status, 404);
}

/// The changes and a commit's diff of another machine's workspace, and the steps of its
/// session: a `POST` of each is carried and `503` while the owner is offline, the `GET` is
/// answered here and `404`, and one carried here runs only here and is `404`.
#[tokio::test]
async fn a_changes_commit_or_trail_read_of_another_machines_is_carried_and_a_carried_one_is_404() {
    let daemon = Daemon::new(TURN).await;
    let peer = daemon.add_machine();
    let workspace = peer_workspace(&daemon, peer);
    let theirs = peer_session(peer, 1, SessionState::Working);
    daemon.store.lock().unwrap().apply(&theirs, peer).unwrap();
    let AnyRecord::Session(record) = &theirs else {
        unreachable!()
    };
    let not_live = format!("workspace {workspace} is not a live workspace of this machine");
    let no_session = format!("no session \"{}\" here", record.body.id);
    for (path, refused) in [
        (format!("/api/workspaces/{workspace}/changes"), &not_live),
        (
            format!("/api/workspaces/{workspace}/commits/abc1234"),
            &not_live,
        ),
        (
            format!("/api/sessions/{}/trail", record.body.id),
            &no_session,
        ),
    ] {
        let reply = daemon.call("POST", &path, None).await;
        assert_eq!(reply.status, 503, "{path}: {}", reply.body);
        assert_eq!(reply.json()["error"], "peer is offline", "{path}");

        let reply = daemon.call("GET", &path, None).await;
        assert_eq!(reply.status, 404, "{path}: {}", reply.body);
        assert_eq!(reply.json()["error"], refused.as_str(), "{path}");

        let reply = carried(&daemon, &path, None).await;
        assert_eq!(reply.status, 404, "{path}: {}", reply.body);
        assert_eq!(reply.json()["error"], refused.as_str(), "{path}");
    }
}

#[tokio::test]
async fn a_session_start_with_no_gateway_is_refused_here_but_one_for_a_peers_workspace_is_carried()
{
    let daemon = Daemon::refusing_sessions().await;
    let project = daemon.project();
    let here = daemon.create_workspace(project, "here").await;
    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{here}/sessions"),
            Some(serde_json::json!({"model": MODEL})),
        )
        .await;
    assert_eq!(reply.status, 503, "{}", reply.body);
    assert_eq!(
        reply.json()["error"],
        "sessions cannot start: the secret gateway is not set (run `foundryd secret set gateway`)"
    );
    let shell = daemon
        .call("POST", &format!("/api/workspaces/{here}/shells"), None)
        .await;
    assert_eq!(shell.status, 201, "{}", shell.body);

    let peer = daemon.add_machine();
    let far = peer_workspace(&daemon, peer);
    let reply = daemon
        .call(
            "POST",
            &format!("/api/workspaces/{far}/sessions"),
            Some(serde_json::json!({"model": MODEL})),
        )
        .await;
    assert_eq!(reply.status, 503, "{}", reply.body);
    assert_eq!(reply.json()["error"], "peer is offline");
}

#[tokio::test]
async fn a_create_from_another_site_naming_another_machine_is_refused_before_it_is_carried() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    let peer = daemon.add_machine();
    let host = daemon.host();
    let headers = [("Host", host.as_str()), ("Origin", "http://evil.example")];
    let body =
        serde_json::json!({"project": project, "base": "main", "name": "far", "machine": peer});
    let reply = daemon
        .raw("POST", "/api/workspaces", &headers, Some(body))
        .await;
    assert_eq!(reply.status, 403, "{}", reply.body);
    assert!(!reply.body.contains("offline"), "{}", reply.body);
}

#[tokio::test]
async fn a_peer_on_a_link_at_the_floor_shows_online_and_a_call_it_cannot_take_is_503_saying_it_runs_an_older_foundry()
 {
    let daemon = Daemon::new(TURN).await;
    let peer = daemon.add_machine();
    let (mine, theirs) = Conn::pair();
    let peers = daemon.peers.clone();
    tokio::spawn(async move { peers.accept(theirs).await });
    for message in [
        PeerMessage::Hello {
            protocol: MIN_PROTOCOL,
            machine: peer,
            versions: Default::default(),
            factory_versions: BTreeMap::new(),
            newer_kinds: None,
        },
        PeerMessage::Records {
            protocol: MIN_PROTOCOL,
            records: Vec::new(),
        },
    ] {
        mine.send
            .send(serde_json::to_string(&message).unwrap())
            .await
            .unwrap();
    }
    let started = tokio::time::Instant::now();
    while !daemon.peers.online().contains(&peer) {
        assert!(started.elapsed() < WAIT, "the peer is never heard from");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let reply = daemon.call("GET", "/api/machines", None).await;
    assert_eq!(
        reply.json()["machines"][0]["online"],
        true,
        "{}",
        reply.body
    );

    let reply = daemon
        .settings(
            &format!("/api/machines/{peer}/github/default"),
            r#"{"login":"octocat"}"#,
            false,
        )
        .await;
    assert_eq!(reply.status, 503, "{}", reply.body);
    assert_eq!(
        reply.json()["error"],
        "peer runs an older Foundry, which cannot take this call"
    );
    assert_eq!(daemon.held("github-default"), None);
    drop(mine);
}

// --- placement ---

/// Ample free disk for a sample.
const DISK: u64 = 100_000_000_000;

impl Daemon {
    /// Puts this machine in the machine list as `name`, first.
    fn list_me(&self, name: &str) {
        let mut store = self.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.machines.insert(
            0,
            Machine {
                id: self.me,
                name: name.into(),
                address: "100.64.0.1".into(),
                key: Hex::default(),
            },
        );
        assert!(store.apply_settings(settings).unwrap());
    }

    /// Gives `machine` at most `sessions` sessions and `load` load per core, and 1 GB free disk
    /// at least.
    fn limit(&self, machine: MachineId, sessions: u32, load: f64) {
        let mut store = self.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.limits.insert(
            machine,
            foundry_proto::settings::Limits {
                max_sessions: sessions,
                max_load_per_core: load,
                min_free_disk: Bytes(1_000_000_000),
            },
        );
        assert!(store.apply_settings(settings).unwrap());
    }

    /// Stores a new sample of `owner`'s with `sessions` and `load` per core, as its sampler or
    /// sync would.
    fn sample(&self, owner: MachineId, sessions: u32, load: f64) {
        let mut store = self.store.lock().unwrap();
        let version = if owner == self.me {
            store.own_next_version().unwrap()
        } else {
            store.versions().unwrap().get(&owner).copied().unwrap_or(0) + 1
        };
        let record = AnyRecord::MachineSample(Record {
            owner,
            version,
            deleted: false,
            body: foundry_proto::record::MachineSample {
                load_per_core: load,
                free_memory: Bytes(8_000_000_000),
                free_data_volume: Bytes(DISK),
                sessions,
                ..foundry_proto::record::MachineSample::fixture()
            },
        });
        assert_eq!(
            store.apply(&record, owner).unwrap(),
            crate::store::Applied::Stored
        );
    }

    /// The live workspace named `name`, if one is held.
    fn workspace_named(&self, name: &str) -> Option<foundry_proto::record::Workspace> {
        self.records().into_iter().find_map(|r| match r {
            AnyRecord::Workspace(w) if !w.deleted && w.body.name == name => Some(w.body),
            _ => None,
        })
    }

    fn sessions_in(&self, workspace: WorkspaceId) -> Vec<Session> {
        self.records()
            .into_iter()
            .filter_map(|r| match r {
                AnyRecord::Session(s) if s.body.workspace == workspace => Some(s.body),
                _ => None,
            })
            .collect()
    }
}

fn choose(project: ProjectId, name: &str) -> serde_json::Value {
    serde_json::json!({
        "project": project, "base": "main", "name": name, "machine": "choose",
        "model": MODEL, "prompt": "Fix the login page.",
    })
}

const PROVISIONING: &str = "factory:\n  provision:\n    - echo hi\n";

#[tokio::test]
async fn a_create_whose_setup_cannot_start_is_201_with_the_workspace_and_its_error_hidden() {
    let holder = PathBuf::from("/no/such/https://u:s3cret@example.com/foundry-holder");
    let daemon = Daemon::start(TURN, holder, &[]).await;
    let project = daemon.project_with(&[(".dw/config.yml", PROVISIONING)]);
    let reply = daemon
        .call(
            "POST",
            "/api/workspaces",
            Some(serde_json::json!({"project": project, "base": "main", "name": "no holder"})),
        )
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let json = reply.json();
    assert_eq!(keys_of(&json), ["error", "id"], "{json}");
    let error = json["error"].as_str().unwrap();
    assert!(error.contains("could not be started"), "{error}");
    assert!(!reply.body.to_string().contains("s3cret"), "{}", reply.body);
    let made = daemon
        .workspace_named("no holder")
        .expect("the workspace is kept");
    assert_eq!(json["id"], serde_json::json!(made.id));
}

#[tokio::test]
async fn a_choose_create_whose_setup_cannot_start_is_201_with_its_machine_and_error() {
    let holder = PathBuf::from("/no/such/https://u:s3cret@example.com/foundry-holder");
    let daemon = Daemon::start(TURN, holder, &[]).await;
    let project = daemon.project_with(&[(".dw/config.yml", PROVISIONING)]);
    daemon.list_me("studio");
    daemon.limit(daemon.me, 4, 1.0);
    daemon.sample(daemon.me, 1, 0.3);
    let reply = daemon
        .call("POST", "/api/workspaces", Some(choose(project, "chosen")))
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let json = reply.json();
    assert_eq!(keys_of(&json), ["error", "id", "machine"], "{json}");
    assert_eq!(json["machine"], serde_json::json!(daemon.me));
    let error = json["error"].as_str().unwrap();
    assert!(error.contains("could not be started"), "{error}");
    assert!(!reply.body.to_string().contains("s3cret"), "{}", reply.body);
}

#[tokio::test]
async fn choose_makes_the_workspace_on_a_machine_under_its_limits_and_answers_which() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    daemon.list_me("studio");
    daemon.limit(daemon.me, 4, 1.0);
    daemon.sample(daemon.me, 1, 0.3);
    let reply = daemon
        .call("POST", "/api/workspaces", Some(choose(project, "chosen")))
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let json = reply.json();
    assert_eq!(json["machine"], serde_json::json!(daemon.me), "{json}");
    assert!(json.get("warning").is_none(), "{json}");
    let made = daemon
        .workspace_named("chosen")
        .expect("the workspace is made");
    assert_eq!(json["id"], serde_json::json!(made.id));
    // The caller starts the session, as it does after any create.
    assert!(daemon.sessions_in(made.id).is_empty());
}

#[tokio::test]
async fn choose_with_no_machine_qualifying_waits_with_a_reason_per_machine_and_is_placed_with_its_model_once_one_does()
 {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    daemon.list_me("studio");
    let peer = daemon.add_machine();
    daemon.limit(daemon.me, 4, 1.0);
    daemon.sample(daemon.me, 1, 1.8);
    daemon.sample(peer, 0, 0.0);

    let reply = daemon
        .call("POST", "/api/workspaces", Some(choose(project, "queued")))
        .await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    let json = reply.json();
    let request = json["request"].as_str().expect("a request id").to_owned();
    assert_eq!(
        json["reasons"],
        serde_json::json!(["studio: load 1.8 over limit 1.0", "peer: offline"])
    );
    assert!(daemon.workspace_named("queued").is_none());

    let listed = daemon.call("GET", "/api/placements", None).await;
    assert_eq!(listed.status, 200, "{}", listed.body);
    let requests = listed.json()["requests"].clone();
    assert_eq!(requests.as_array().map(Vec::len), Some(1), "{requests}");
    assert_eq!(requests[0]["id"], request.as_str());
    assert_eq!(requests[0]["name"], "queued");
    assert_eq!(requests[0]["reasons"], json["reasons"]);
    assert!(
        requests[0]["waiting_since"].as_u64().is_some(),
        "{requests}"
    );

    // A newer sample over another limit changes what the waiting request says.
    daemon.sample(daemon.me, 4, 0.4);
    let started = tokio::time::Instant::now();
    loop {
        let listed = daemon.call("GET", "/api/placements", None).await.json();
        if listed["requests"][0]["reasons"]
            == serde_json::json!(["studio: sessions 4 at limit 4", "peer: offline"])
        {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the reasons never follow the sample: {listed}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // This machine's next sample is under its limits.
    let qualified = tokio::time::Instant::now();
    daemon.sample(daemon.me, 1, 0.4);
    let made = loop {
        if let Some(made) = daemon.workspace_named("queued")
            && !daemon.sessions_in(made.id).is_empty()
        {
            break made;
        }
        assert!(
            qualified.elapsed() < Duration::from_secs(10),
            "not placed within 10 seconds of a machine qualifying"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let sessions = daemon.sessions_in(made.id);
    assert_eq!(sessions.len(), 1, "{sessions:?}");
    assert_eq!(sessions[0].model, MODEL);
    // The request leaves the list once its session start has answered.
    let placed = tokio::time::Instant::now();
    loop {
        let listed = daemon.call("GET", "/api/placements", None).await.json();
        if listed["requests"] == serde_json::json!([]) {
            break;
        }
        assert!(placed.elapsed() < WAIT, "still listed: {listed}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_cancelled_request_is_never_placed() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    daemon.list_me("studio");
    daemon.limit(daemon.me, 1, 1.0);
    daemon.sample(daemon.me, 1, 0.1);
    let reply = daemon
        .call("POST", "/api/workspaces", Some(choose(project, "never")))
        .await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    assert_eq!(
        reply.json()["reasons"],
        serde_json::json!(["studio: sessions 1 at limit 1"])
    );
    let request = reply.json()["request"].as_str().unwrap().to_owned();

    let path = format!("/api/placements/{request}/cancel");
    let cancel = daemon.call("POST", &path, None).await;
    assert_eq!(cancel.status, 204, "{}", cancel.body);
    let listed = daemon.call("GET", "/api/placements", None).await;
    assert_eq!(listed.json()["requests"], serde_json::json!([]));
    let again = daemon.call("POST", &path, None).await;
    assert_eq!(again.status, 404, "{}", again.body);

    daemon.sample(daemon.me, 0, 0.1);
    tokio::time::sleep(crate::placement::RETRY_EVERY * 3).await;
    assert!(daemon.workspace_named("never").is_none());
}

#[tokio::test]
async fn a_named_machine_over_its_limits_is_used_and_the_answer_warns_of_each_limit() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    daemon.list_me("studio");
    daemon.limit(daemon.me, 2, 1.0);
    daemon.sample(daemon.me, 2, 1.5);
    let body = serde_json::json!({"project": project, "base": "main", "name": "anyway", "machine": daemon.me});
    let reply = daemon.call("POST", "/api/workspaces", Some(body)).await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    let warning = reply.json()["warning"]
        .as_str()
        .expect("a warning")
        .to_owned();
    for limit in ["sessions 2 at limit 2", "load 1.5 over limit 1.0"] {
        assert!(warning.contains(limit), "{warning}");
    }
    assert!(daemon.workspace_named("anyway").is_some());

    daemon.sample(daemon.me, 0, 0.1);
    let body = serde_json::json!({"project": project, "base": "main", "name": "under", "machine": daemon.me});
    let reply = daemon.call("POST", "/api/workspaces", Some(body)).await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    assert!(reply.json().get("warning").is_none(), "{}", reply.body);
}

#[tokio::test]
async fn a_create_naming_no_machine_is_made_here_and_warns_of_each_limit_this_machine_is_over() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    daemon.list_me("studio");
    daemon.limit(daemon.me, 2, 1.0);
    daemon.sample(daemon.me, 2, 1.5);
    let body = serde_json::json!({"project": project, "base": "main", "name": "anyway"});
    let reply = daemon.call("POST", "/api/workspaces", Some(body)).await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    assert_eq!(
        reply.json()["warning"],
        "studio is over its limits: sessions 2 at limit 2, load 1.5 over limit 1.0"
    );
    assert!(daemon.workspace_named("anyway").is_some());

    daemon.sample(daemon.me, 0, 0.1);
    let body = serde_json::json!({"project": project, "base": "main", "name": "under"});
    let reply = daemon.call("POST", "/api/workspaces", Some(body)).await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    assert!(reply.json().get("warning").is_none(), "{}", reply.body);
}

#[tokio::test]
async fn only_choose_takes_a_model_and_choose_needs_one() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    daemon.sample(daemon.me, 0, 0.1);
    for body in [
        serde_json::json!({"project": project, "base": "main", "name": "a", "model": MODEL}),
        serde_json::json!({"project": project, "base": "main", "name": "b", "machine": daemon.me, "model": MODEL}),
        serde_json::json!({"project": project, "base": "main", "name": "c", "machine": "choose"}),
        serde_json::json!({"project": project, "base": "main", "name": "d", "machine": "choose", "model": MODEL, "prompt": "a\0b"}),
    ] {
        let reply = daemon
            .call("POST", "/api/workspaces", Some(body.clone()))
            .await;
        assert_eq!(reply.status, 422, "{body}: {}", reply.body);
    }
    assert!(daemon.workspace_named("a").is_none());
    assert!(daemon.workspace_named("b").is_none());
}

#[tokio::test]
async fn a_cancel_of_a_request_this_machine_does_not_hold_is_404() {
    let daemon = Daemon::new(TURN).await;
    for id in [uuid::Uuid::new_v4().to_string(), "not-an-id".to_owned()] {
        let reply = daemon
            .call("POST", &format!("/api/placements/{id}/cancel"), None)
            .await;
        assert_eq!(reply.status, 404, "{id}: {}", reply.body);
    }
}

/// Waits up to 10 seconds for this machine to list a request in `state`, and returns it.
async fn listed_in(daemon: &Daemon, state: &str) -> serde_json::Value {
    let started = tokio::time::Instant::now();
    loop {
        let listed = daemon.call("GET", "/api/placements", None).await.json();
        if let Some(found) = listed["requests"]
            .as_array()
            .and_then(|all| all.iter().find(|r| r["state"] == state))
        {
            return found.clone();
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "no request {state} in {listed}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn choose_on_a_machine_that_is_not_in_its_own_machine_list_places_it_there() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    daemon.sample(daemon.me, 0, 0.1);
    let reply = daemon
        .call("POST", "/api/workspaces", Some(choose(project, "solo")))
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    assert_eq!(reply.json()["machine"], serde_json::json!(daemon.me));
}

#[tokio::test]
async fn a_machine_given_a_request_takes_no_other_until_its_second_newer_sample() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    daemon.list_me("studio");
    daemon.limit(daemon.me, 1, 1.0);
    daemon.sample(daemon.me, 1, 0.1);
    for name in ["first", "second"] {
        let reply = daemon
            .call("POST", "/api/workspaces", Some(choose(project, name)))
            .await;
        assert_eq!(reply.status, 202, "{name}: {}", reply.body);
    }

    daemon.sample(daemon.me, 0, 0.1);
    let qualified = tokio::time::Instant::now();
    loop {
        if let Some(made) = daemon.workspace_named("first")
            && !daemon.sessions_in(made.id).is_empty()
        {
            break;
        }
        assert!(qualified.elapsed() < WAIT, "first is not placed");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // No new sample: the one that let "first" in does not count its session.
    tokio::time::sleep(crate::placement::RETRY_EVERY * 3).await;
    assert!(
        daemon.workspace_named("second").is_none(),
        "over the limit of 1"
    );
    let waiting = listed_in(&daemon, "waiting").await;
    assert_eq!(waiting["name"], "second");
    // The session "first" brought counts against the limit until a sample counts it.
    assert_eq!(
        waiting["reasons"],
        serde_json::json!(["studio: sessions 1 at limit 1"])
    );

    // The first newer sample may have been written before that session started.
    daemon.sample(daemon.me, 0, 0.1);
    tokio::time::sleep(crate::placement::RETRY_EVERY * 3).await;
    assert!(
        daemon.workspace_named("second").is_none(),
        "over the limit of 1"
    );
    // The second is believed: this machine says it has room again.
    daemon.sample(daemon.me, 0, 0.1);
    let believed = tokio::time::Instant::now();
    while daemon.workspace_named("second").is_none() {
        assert!(believed.elapsed() < WAIT, "second is never placed");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn a_machine_with_no_limits_takes_every_choose_and_a_create_it_refuses_holds_nothing_back() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    daemon.list_me("studio");
    daemon.sample(daemon.me, 0, 0.1);
    for (name, status) in [("one", 201), ("two", 201), ("one", 409), ("three", 201)] {
        let reply = daemon
            .call("POST", "/api/workspaces", Some(choose(project, name)))
            .await;
        assert_eq!(reply.status, status, "{name}: {}", reply.body);
        assert_eq!(reply.json()["machine"], serde_json::json!(daemon.me));
    }
    // With room for two sessions, the refused create takes neither. Two samples, each seen,
    // stop the three made above counting.
    daemon.limit(daemon.me, 2, 1.0);
    for _ in 0..2 {
        daemon.sample(daemon.me, 0, 0.1);
        tokio::time::sleep(crate::placement::RETRY_EVERY * 2).await;
    }
    for (name, status) in [("four", 201), ("four", 409), ("five", 201)] {
        let reply = daemon
            .call("POST", "/api/workspaces", Some(choose(project, name)))
            .await;
        assert_eq!(reply.status, status, "{name}: {}", reply.body);
        assert_eq!(reply.json()["machine"], serde_json::json!(daemon.me));
    }
}

#[tokio::test]
async fn two_chooses_at_once_never_both_take_the_last_session() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    daemon.list_me("studio");
    daemon.limit(daemon.me, 1, 1.0);
    daemon.sample(daemon.me, 0, 0.1);
    let (a, b) = tokio::join!(
        daemon.call("POST", "/api/workspaces", Some(choose(project, "left"))),
        daemon.call("POST", "/api/workspaces", Some(choose(project, "right"))),
    );
    let mut statuses = [a.status, b.status];
    statuses.sort_unstable();
    assert_eq!(statuses, [201, 202], "{} / {}", a.body, b.body);
    let waited = if a.status == 202 { a } else { b };
    assert_eq!(
        waited.json()["reasons"],
        serde_json::json!(["studio: sessions 1 at limit 1"])
    );
}

#[tokio::test]
async fn a_queued_create_the_machine_refuses_is_listed_as_failed_and_not_tried_again() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    daemon.list_me("studio");
    daemon.limit(daemon.me, 1, 1.0);
    daemon.sample(daemon.me, 1, 0.1);
    let reply = daemon
        .call("POST", "/api/workspaces", Some(choose(project, "dup")))
        .await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    // Meanwhile someone makes a workspace with that name by hand.
    daemon.create_workspace(project, "dup").await;

    daemon.sample(daemon.me, 0, 0.1);
    let failed = listed_in(&daemon, "failed").await;
    let error = failed["error"].as_str().unwrap().to_owned();
    assert!(error.contains("dup could not be made on studio"), "{error}");
    daemon.sample(daemon.me, 0, 0.1);
    tokio::time::sleep(crate::placement::RETRY_EVERY * 3).await;
    let listed = daemon.call("GET", "/api/placements", None).await.json();
    assert_eq!(
        listed["requests"].as_array().map(Vec::len),
        Some(1),
        "{listed}"
    );
    assert_eq!(listed["requests"][0]["error"], error.as_str());
    // The failed create holds no session: with no newer sample, this machine still has room.
    let reply = daemon
        .call("POST", "/api/workspaces", Some(choose(project, "after")))
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
}

#[tokio::test]
async fn a_queued_request_whose_session_cannot_start_is_listed_as_failed_with_its_workspace_made() {
    let daemon = Daemon::refusing_sessions().await;
    let project = daemon.project();
    daemon.list_me("studio");
    daemon.limit(daemon.me, 1, 1.0);
    daemon.sample(daemon.me, 1, 0.1);
    let reply = daemon
        .call(
            "POST",
            "/api/workspaces",
            Some(choose(project, "sessionless")),
        )
        .await;
    assert_eq!(reply.status, 202, "{}", reply.body);

    daemon.sample(daemon.me, 0, 0.1);
    let failed = listed_in(&daemon, "failed").await;
    let error = failed["error"].as_str().unwrap();
    assert!(error.contains("its session did not start"), "{error}");
    assert!(error.contains("secret gateway is not set"), "{error}");
    assert!(daemon.workspace_named("sessionless").is_some());
}

#[tokio::test]
async fn choose_for_a_project_not_in_the_settings_is_refused_and_never_waits() {
    let daemon = Daemon::new(TURN).await;
    daemon.limit(daemon.me, 1, 1.0);
    daemon.sample(daemon.me, 1, 0.1);
    let reply = daemon
        .call(
            "POST",
            "/api/workspaces",
            Some(choose(ProjectId::random(), "nowhere")),
        )
        .await;
    assert_eq!(reply.status, 422, "{}", reply.body);
    let listed = daemon.call("GET", "/api/placements", None).await.json();
    assert_eq!(listed["requests"], serde_json::json!([]));
}

#[tokio::test]
async fn the_web_ui_is_served_at_the_root_and_on_every_page_it_routes() {
    let daemon = Daemon::new(TURN).await;
    let index = daemon.call("GET", "/", None).await;
    assert_eq!(index.status, 200, "{}", index.body);
    assert!(index.body.contains("<div id=\"root\">"), "{}", index.body);

    let page = daemon
        .call(
            "GET",
            &format!("/workspaces/{}", WorkspaceId::random()),
            None,
        )
        .await;
    assert_eq!(page.status, 200, "{}", page.body);
    assert_eq!(page.body, index.body, "a page the UI routes gets the app");
    for reply in [&index, &page] {
        assert_eq!(
            reply.header("content-type"),
            Some("text/html; charset=utf-8")
        );
        assert_eq!(reply.header("cache-control"), Some("no-cache"));
    }

    let script = index
        .body
        .split("src=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("index.html loads a script")
        .to_owned();
    let asset = daemon.call("GET", &script, None).await;
    assert_eq!(asset.status, 200, "{script}: {}", asset.body);
    assert_ne!(
        asset.body, index.body,
        "{script} is the script, not the app"
    );
    assert_eq!(
        asset.header("content-type"),
        Some("text/javascript; charset=utf-8")
    );
    assert!(script.starts_with("/assets/"), "{script}");
    assert_eq!(
        asset.header("cache-control"),
        Some("public, max-age=31536000, immutable")
    );
}

mod compressed_web_files {
    use super::*;

    async fn accepting(daemon: &Daemon, path: &str, encodings: &[&str]) -> Reply {
        let host = daemon.host();
        let mut headers = vec![("Host", host.as_str())];
        headers.extend(encodings.iter().map(|value| ("Accept-Encoding", *value)));
        daemon.raw("GET", path, &headers, None).await
    }

    async fn script(daemon: &Daemon) -> String {
        let index = daemon.call("GET", "/", None).await;
        index
            .body
            .split("src=\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .expect("index.html loads a script")
            .to_owned()
    }

    fn length(reply: &Reply) -> usize {
        reply.header("content-length").unwrap().parse().unwrap()
    }

    #[tokio::test]
    async fn a_script_is_sent_as_gzip_to_a_browser_that_accepts_it() {
        let daemon = Daemon::new(TURN).await;
        let script = script(&daemon).await;
        let plain = daemon.call("GET", &script, None).await;
        let zipped = accepting(&daemon, &script, &["gzip, deflate"]).await;

        assert_eq!(zipped.status, 200);
        assert_eq!(zipped.header("content-encoding"), Some("gzip"));
        assert_eq!(zipped.header("vary"), Some("Accept-Encoding"));
        assert_eq!(
            zipped.header("content-type"),
            Some("text/javascript; charset=utf-8")
        );
        for name in [
            "cache-control",
            "x-frame-options",
            "content-security-policy",
        ] {
            assert!(plain.header(name).is_some(), "{name}");
            assert_eq!(zipped.header(name), plain.header(name), "{name}");
        }
        assert!(
            length(&zipped) < length(&plain),
            "{} is not less than {}",
            length(&zipped),
            length(&plain)
        );
    }

    #[tokio::test]
    async fn a_script_is_sent_plain_unless_gzip_is_accepted() {
        let daemon = Daemon::new(TURN).await;
        let script = script(&daemon).await;
        let embedded = crate::api::assets::WebAssets::get(script.trim_start_matches('/')).unwrap();
        let plain_answers: [&[&str]; 9] = [
            &[],
            &["br"],
            &["*"],
            &["gzip;q=0"],
            &["gzip;q=0.0"],
            &["gzip ; Q=0.000"],
            &["gzip;q=none"],
            &["not-gzip, gzipped"],
            &["br;q=1.0, gzip;q=0"],
        ];
        for encodings in plain_answers {
            let reply = accepting(&daemon, &script, encodings).await;
            assert_eq!(reply.status, 200, "{encodings:?}");
            assert_eq!(reply.header("content-encoding"), None, "{encodings:?}");
            assert_eq!(
                reply.header("vary"),
                Some("Accept-Encoding"),
                "{encodings:?}"
            );
            assert!(
                reply.body.as_bytes() == &embedded.data[..],
                "{encodings:?} does not get the plain bytes"
            );
        }

        let gzip_answers: [&[&str]; 4] = [
            &["GZIP;q=0.5"],
            &["br, gzip"],
            &["br", "gzip"],
            &["gzip ; q=0.001"],
        ];
        for encodings in gzip_answers {
            let reply = accepting(&daemon, &script, encodings).await;
            assert_eq!(
                reply.header("content-encoding"),
                Some("gzip"),
                "{encodings:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_page_is_never_compressed_and_a_missing_file_is_not_found() {
        let daemon = Daemon::new(TURN).await;
        let page = format!("/workspaces/{}", WorkspaceId::random());
        for path in ["/", page.as_str()] {
            for encodings in [&[][..], &["gzip"][..]] {
                let reply = accepting(&daemon, path, encodings).await;
                assert_eq!(reply.status, 200, "{path} {encodings:?}");
                assert_eq!(
                    reply.header("content-encoding"),
                    None,
                    "{path} {encodings:?}"
                );
                assert_eq!(reply.header("vary"), None, "{path} {encodings:?}");
            }
        }
        let missing = accepting(&daemon, "/assets/none.js", &["gzip"]).await;
        assert_eq!(missing.status, 404, "{}", missing.body);
    }
}

#[tokio::test]
async fn no_other_site_may_show_the_web_ui_in_a_frame() {
    let daemon = Daemon::new(TURN).await;
    let page = format!("/workspaces/{}", WorkspaceId::random());
    for path in ["/", page.as_str()] {
        let reply = daemon.call("GET", path, None).await;
        assert_eq!(reply.status, 200, "{path}: {}", reply.body);
        assert_eq!(reply.header("x-frame-options"), Some("DENY"), "{path}");
        assert_eq!(
            reply.header("content-security-policy"),
            Some("frame-ancestors 'none'"),
            "{path}"
        );
    }
}

#[tokio::test]
async fn a_missing_asset_and_an_unknown_api_route_are_not_found() {
    let daemon = Daemon::new(TURN).await;
    for path in ["/assets/missing.js", "/api/nope", "/api"] {
        let reply = daemon.call("GET", path, None).await;
        assert_eq!(reply.status, 404, "{path}: {}", reply.body);
        assert!(reply.json()["error"].is_string(), "{path}: {}", reply.body);
    }
}

#[tokio::test]
async fn the_web_ui_answers_only_get_and_head() {
    let daemon = Daemon::new(TURN).await;
    let page = format!("/workspaces/{}", WorkspaceId::random());
    for path in ["/", page.as_str()] {
        let reply = daemon.call("POST", path, None).await;
        assert_eq!(reply.status, 404, "POST {path}: {}", reply.body);
        assert!(
            reply.json()["error"].is_string(),
            "POST {path}: {}",
            reply.body
        );
        let head = daemon.call("HEAD", path, None).await;
        assert_eq!(head.status, 200, "HEAD {path}");
    }
}

#[tokio::test]
async fn the_web_ui_is_refused_to_a_host_that_is_not_this_machine() {
    let daemon = Daemon::new(TURN).await;
    let reply = daemon
        .raw("GET", "/", &[("Host", "evil.example")], None)
        .await;
    assert_eq!(reply.status, 403, "{}", reply.body);
}

// --- machine settings: secrets and the default login ---

use crate::test_log::Logged;

/// A token as a user pastes it: it must never show in an answer or a log line.
const TOKEN: &str = "ghp_SECRETtokenVALUE0123456789";

impl Daemon {
    /// `POST path` with the raw `body`, carried here when `carried`.
    async fn settings(&self, path: &str, body: &str, carried: bool) -> Reply {
        let host = self.host();
        let mut headers = vec![
            ("Host", host.as_str()),
            ("Content-Type", "application/json"),
        ];
        if carried {
            headers.push(("x-foundry-carried", "1"));
        }
        self.send("POST", path, &headers, body).await
    }

    fn store_path(&self, suffix: &str) -> String {
        format!("/api/machines/{}/{suffix}", self.me)
    }

    fn held(&self, name: &str) -> Option<String> {
        self.secrets.get(name).unwrap()
    }
}

fn secret(name: &str, value: &str) -> String {
    serde_json::json!({ "name": name, "value": value }).to_string()
}

#[tokio::test]
async fn a_secret_stored_here_is_204_with_no_body_and_lands_in_the_store() {
    let daemon = Daemon::new(TURN).await;
    for name in ["github:octocat", "gateway", "gateway-management", "vims"] {
        let reply = daemon
            .settings(&daemon.store_path("secrets"), &secret(name, TOKEN), false)
            .await;
        assert_eq!(reply.status, 204, "{name}: {}", reply.body);
        assert_eq!(reply.body, "", "{name}");
        assert_eq!(daemon.held(name).as_deref(), Some(TOKEN), "{name}");
    }
}

#[tokio::test]
async fn a_carried_call_naming_another_machine_is_421_and_stores_nothing() {
    let daemon = Daemon::new(TURN).await;
    let other = MachineId::random();
    for (path, body) in [
        (
            format!("/api/machines/{other}/secrets"),
            secret("github:octocat", TOKEN),
        ),
        (
            format!("/api/machines/{other}/github/default"),
            r#"{"login":"octocat"}"#.to_owned(),
        ),
    ] {
        let reply = daemon.settings(&path, &body, true).await;
        assert_eq!(reply.status, 421, "{path}: {}", reply.body);
        assert!(!reply.body.contains(TOKEN), "{}", reply.body);
    }
    assert_eq!(daemon.held("github:octocat"), None);
    assert_eq!(daemon.held("github-default"), None);
}

#[tokio::test]
async fn a_value_the_store_refuses_is_400_with_its_fixed_text_that_never_holds_what_was_sent() {
    use crate::secrets::StoreError as Refused;
    let daemon = Daemon::new(TURN).await;
    let cases = [
        ("unknown-name", "tok-1", Refused::UnknownName),
        (
            "github:ghp_0123456789abcdefghijABCDEFGHIJ012345",
            "tok-2",
            Refused::UnknownName,
        ),
        ("github:octocat", "", Refused::Blank),
        ("github:octocat", "   ", Refused::Blank),
        ("github:octocat", "a\nb", Refused::LineBreak),
        ("github:octocat", "a\tb", Refused::Control),
        ("github:octocat", "a\0b", Refused::Control),
        ("vims", "", Refused::Blank),
        ("vims", "a\nb", Refused::LineBreak),
        ("Vims", "tok-3", Refused::UnknownName),
        ("vimsx", "tok-4", Refused::UnknownName),
    ];
    let logged = Logged::default();
    let _capture = logged.capture();
    for (name, value, why) in cases {
        let reply = daemon
            .settings(&daemon.store_path("secrets"), &secret(name, value), false)
            .await;
        assert_eq!(reply.status, 400, "{name} {value:?}: {}", reply.body);
        assert_eq!(reply.json()["error"], why.to_string(), "{name} {value:?}");
        assert!(!reply.body.contains(name), "{}", reply.body);
        if value.trim().len() > 3 {
            assert!(!reply.body.contains(value), "{}", reply.body);
        }
    }
    assert_eq!(daemon.held("github:octocat"), None);
    assert!(!logged.text().contains("tok-"), "{}", logged.text());
}

#[tokio::test]
async fn a_body_that_is_not_the_two_fields_is_400_with_one_fixed_text() {
    let daemon = Daemon::new(TURN).await;
    let mut texts = Vec::new();
    for body in [
        "".to_owned(),
        "not json".to_owned(),
        format!("{{\"name\":\"github:octocat\",\"value\":\"{TOKEN}\""),
        format!("{{\"name\":\"github:octocat\",\"value\":\"{TOKEN}\",\"extra\":1}}"),
        format!("{{\"name\":\"github:octocat\",\"value\":3,\"x\":\"{TOKEN}\"}}"),
        r#"{"name":"github:octocat"}"#.to_owned(),
    ] {
        let reply = daemon
            .settings(&daemon.store_path("secrets"), &body, false)
            .await;
        assert_eq!(reply.status, 400, "{body}: {}", reply.body);
        assert!(!reply.body.contains(TOKEN), "{}", reply.body);
        texts.push(reply.json()["error"].as_str().unwrap().to_owned());
    }
    assert!(texts.iter().all(|t| t == &texts[0]), "{texts:?}");
    let reply = daemon
        .settings(&daemon.store_path("github/default"), "{\"login\":1}", false)
        .await;
    assert_eq!(reply.status, 400, "{}", reply.body);
    assert_eq!(daemon.held("github:octocat"), None);
}

#[tokio::test]
async fn the_default_login_is_204_when_its_token_is_held_409_when_not_and_400_for_a_bad_login() {
    let daemon = Daemon::new(TURN).await;
    let path = daemon.store_path("github/default");

    let reply = daemon
        .settings(&path, r#"{"login":"octocat"}"#, false)
        .await;
    assert_eq!(reply.status, 409, "{}", reply.body);
    let text = reply.json()["error"].as_str().unwrap().to_owned();
    assert!(!text.contains("octocat"), "{text}");
    assert_eq!(daemon.held("github-default"), None);

    daemon.secrets.set("github:octocat", TOKEN).unwrap();
    let reply = daemon
        .settings(&path, r#"{"login":"octocat"}"#, false)
        .await;
    assert_eq!(reply.status, 204, "{}", reply.body);
    assert_eq!(daemon.held("github-default").as_deref(), Some("octocat"));

    let logged = Logged::default();
    let _capture = logged.capture();
    for login in [
        "",
        "a b",
        "ghp_0123456789abcdefghijABCDEFGHIJ012345",
        "has\nbreak",
        &"a".repeat(40),
    ] {
        let body = serde_json::json!({ "login": login }).to_string();
        let reply = daemon.settings(&path, &body, false).await;
        assert_eq!(reply.status, 400, "{login:?}: {}", reply.body);
        if login.len() > 3 {
            assert!(!reply.body.contains(login), "{}", reply.body);
        }
    }
    assert_eq!(daemon.held("github-default").as_deref(), Some("octocat"));
}

#[tokio::test]
async fn a_body_over_4_kib_is_413_with_a_fixed_text_through_the_carry_layer_and_stores_nothing() {
    let daemon = Daemon::new(TURN).await;
    let big = "x".repeat(5000);
    let mut said = Vec::new();
    for path in [
        daemon.store_path("secrets"),
        daemon.store_path("github/default"),
    ] {
        let body = secret("github:octocat", &big);
        let reply = daemon.settings(&path, &body, false).await;
        said.push(reply.json()["error"].as_str().unwrap().to_owned());
        assert_eq!(reply.status, 413, "{path}: {}", reply.body);
        assert!(reply.json()["error"].is_string(), "{}", reply.body);
        assert!(!reply.body.contains("xxxx"), "{}", reply.body);
    }
    // A call carried here is held to the limit by the handler itself.
    let mut texts = Vec::new();
    for path in [
        daemon.store_path("secrets"),
        daemon.store_path("github/default"),
    ] {
        let reply = daemon
            .settings(&path, &secret("github:octocat", &big), true)
            .await;
        assert_eq!(reply.status, 413, "{path}: {}", reply.body);
        assert!(!reply.body.contains("xxxx"), "{}", reply.body);
        texts.push(reply.json()["error"].as_str().unwrap().to_owned());
    }
    // One sentence, whoever answers it.
    said.extend(texts);
    assert!(said.iter().all(|text| text == &said[0]), "{said:?}");
    // Just under the limit is read: refused as a body of the wrong shape, not as too long.
    let reply = daemon
        .settings(&daemon.store_path("secrets"), &" ".repeat(4000), false)
        .await;
    assert_eq!(reply.status, 400, "{}", reply.body);
    assert_eq!(daemon.held("github:octocat"), None);
}

#[tokio::test]
async fn a_management_key_that_clears_the_reader_cache_answers_200_with_a_health_check_next() {
    let daemon = Daemon::new(TURN).await;
    let path = daemon.store_path("secrets");
    // Nothing read yet: nothing to clear.
    let first = daemon
        .settings(
            &path,
            &secret("gateway-management", "mgmt-old-0123456789"),
            false,
        )
        .await;
    assert_eq!(first.status, 204, "{}", first.body);
    // The reader reads the key and holds it.
    let reader = daemon.reader.clone();
    reader.read_once().await;

    let same = daemon
        .settings(
            &path,
            &secret("gateway-management", "mgmt-old-0123456789"),
            false,
        )
        .await;
    assert_eq!(same.status, 204, "{}", same.body);

    let new = daemon
        .settings(
            &path,
            &secret("gateway-management", "mgmt-new-0123456789"),
            false,
        )
        .await;
    assert_eq!(new.status, 200, "{}", new.body);
    assert_eq!(new.json(), serde_json::json!({ "health_check": "next" }));
    assert!(!new.body.contains("mgmt-"), "{}", new.body);
    assert_eq!(
        daemon.held("gateway-management").as_deref(),
        Some("mgmt-new-0123456789")
    );

    // The cache reads the new key and holds it again. Another secret never answers a health
    // check, whatever it holds.
    reader.read_once().await;
    for body in [
        secret("gateway", "gw-other-0123456789"),
        secret("github:octocat", TOKEN),
    ] {
        let other = daemon.settings(&path, &body, false).await;
        assert_eq!(other.status, 204, "{}", other.body);
    }
    let third = daemon
        .settings(
            &path,
            &secret("gateway-management", "mgmt-third-0123456789"),
            false,
        )
        .await;
    assert_eq!(third.status, 200, "{}", third.body);
}

#[tokio::test]
async fn a_store_that_fails_is_500_with_a_fixed_text_and_nothing_logged_holds_the_value() {
    let daemon = Daemon::new(TURN).await;
    daemon
        .secrets
        .set("github:octocat", "held-token-0123")
        .unwrap();
    daemon
        .failing
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let logged = Logged::default();
    let _capture = logged.capture();

    let reply = daemon
        .settings(
            &daemon.store_path("secrets"),
            &secret("github:octocat", TOKEN),
            false,
        )
        .await;
    assert_eq!(reply.status, 500, "{}", reply.body);
    assert_eq!(
        reply.json()["error"],
        crate::secrets::StoreError::Store(crate::secrets::SecretsError::CannotList).to_string()
    );
    let reply = daemon
        .settings(
            &daemon.store_path("github/default"),
            r#"{"login":"octocat"}"#,
            false,
        )
        .await;
    assert_eq!(reply.status, 500, "{}", reply.body);
    assert!(!reply.body.contains("octocat"), "{}", reply.body);
    assert!(!logged.text().contains(TOKEN), "{}", logged.text());
    assert!(!logged.text().contains("held-token"), "{}", logged.text());
}

#[tokio::test]
async fn no_answer_and_no_log_line_of_a_stored_secret_holds_it() {
    let daemon = Daemon::new(TURN).await;
    let logged = Logged::default();
    let _capture = logged.capture();
    let mut answers = Vec::new();
    for body in [
        secret("github:octocat", TOKEN),
        secret("gateway-management", TOKEN),
        secret("nope", TOKEN),
        format!("{{\"name\":\"gateway\",\"value\":\"{TOKEN}\",\"x\":1}}"),
    ] {
        answers.push(
            daemon
                .settings(&daemon.store_path("secrets"), &body, false)
                .await
                .body,
        );
    }
    for answer in &answers {
        assert!(!answer.contains(TOKEN), "{answer}");
    }
    assert!(!logged.text().contains(TOKEN), "{}", logged.text());
}

#[tokio::test]
async fn the_settings_routes_refuse_another_site_and_another_host() {
    let daemon = Daemon::new(TURN).await;
    let body = secret("github:octocat", TOKEN);
    let path = daemon.store_path("secrets");
    let host = daemon.host();
    let wrong = daemon
        .send(
            "POST",
            &path,
            &[
                ("Host", "evil.example"),
                ("Content-Type", "application/json"),
            ],
            &body,
        )
        .await;
    assert_eq!(wrong.status, 403, "{}", wrong.body);
    let origin = daemon
        .send(
            "POST",
            &path,
            &[
                ("Host", host.as_str()),
                ("Origin", "http://evil.example"),
                ("Content-Type", "application/json"),
            ],
            &body,
        )
        .await;
    assert_eq!(origin.status, 403, "{}", origin.body);
    assert_eq!(daemon.held("github:octocat"), None);
}

#[tokio::test]
async fn a_machine_answers_its_own_usage_by_bucket_and_refuses_a_range_it_has_none_for() {
    let daemon = Daemon::new(TURN).await;
    let me = daemon.me;
    let hour = crate::usage::unix_now() / 3600 * 3600 - 3600;
    {
        let mut store = daemon.store.lock().unwrap();
        store.record_usage(hour, 20.0, 50.0).unwrap();
        store.record_usage(hour + 60, 40.0, 55.0).unwrap();
        store.record_usage(hour + 120, 90.0, 60.0).unwrap();
    }
    let path = format!("/api/machines/{me}/usage");

    let reply = daemon
        .call("POST", &path, Some(serde_json::json!({"days": 7})))
        .await;
    assert_eq!(reply.status, 200, "{}", reply.body);
    let body: serde_json::Value = serde_json::from_str(&reply.body).unwrap();
    assert_eq!(body["bucket_seconds"], 3600);
    let (from, to) = (body["from"].as_i64().unwrap(), body["to"].as_i64().unwrap());
    assert_eq!(from % 3600, 0);
    assert!(
        (to - 7 * 86_400 - 3600..=to - 7 * 86_400).contains(&from),
        "{body}"
    );
    assert_eq!(
        body["points"],
        serde_json::json!([{
            "at": hour, "minutes": 3, "cpu_mean": 50.0, "cpu_max": 90.0,
            "memory_mean": 55.0, "memory_max": 60.0,
        }])
    );

    for wrong in [
        Some(serde_json::json!({"days": 8})),
        Some(serde_json::json!({"days": "7"})),
        Some(serde_json::json!({})),
        None,
    ] {
        let reply = daemon.call("POST", &path, wrong.clone()).await;
        assert_eq!(reply.status, 400, "{wrong:?}: {}", reply.body);
        let body: serde_json::Value = serde_json::from_str(&reply.body).unwrap();
        assert!(body["error"].is_string(), "{}", reply.body);
        assert_eq!(body["reason"], "bad_days", "{wrong:?}: {}", reply.body);
    }

    let stranger = MachineId::random();
    let reply = daemon
        .settings(
            &format!("/api/machines/{stranger}/usage"),
            r#"{"days": 7}"#,
            true,
        )
        .await;
    assert_eq!(reply.status, 404, "{}", reply.body);
}

fn keys_of(body: &serde_json::Value) -> Vec<&str> {
    let mut keys: Vec<&str> = body
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    keys
}

#[tokio::test]
async fn the_bodies_of_a_create_and_a_refused_archive_have_exactly_their_documented_keys() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    daemon.list_me("studio");
    let body = serde_json::json!({"project": project, "base": "main", "name": "plain"});
    let reply = daemon.call("POST", "/api/workspaces", Some(body)).await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    assert_eq!(keys_of(&reply.json()), ["id"], "{}", reply.body);

    daemon.limit(daemon.me, 2, 1.0);
    daemon.sample(daemon.me, 2, 1.5);
    let body = serde_json::json!({"project": project, "base": "main", "name": "warned"});
    let reply = daemon.call("POST", "/api/workspaces", Some(body)).await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    assert_eq!(keys_of(&reply.json()), ["id", "warning"], "{}", reply.body);

    daemon.limit(daemon.me, 4, 1.0);
    daemon.sample(daemon.me, 0, 0.1);
    let reply = daemon
        .call("POST", "/api/workspaces", Some(choose(project, "chosen")))
        .await;
    assert_eq!(reply.status, 201, "{}", reply.body);
    assert_eq!(keys_of(&reply.json()), ["id", "machine"], "{}", reply.body);

    let workspace = daemon.create_workspace(project, "dirty").await;
    let worktree = daemon.workspaces.worktree(workspace).await.unwrap();
    std::fs::write(worktree.join("notes.txt"), "work\n").unwrap();
    let path = format!("/api/workspaces/{workspace}/archive");
    let reply = daemon.call("POST", &path, None).await;
    assert_eq!(reply.status, 409, "{}", reply.body);
    assert_eq!(
        keys_of(&reply.json()),
        [
            "detached",
            "error",
            "factory_sessions",
            "submodules",
            "uncommitted",
            "unpushed"
        ],
        "{}",
        reply.body
    );
}

#[tokio::test]
async fn the_body_of_a_create_left_waiting_has_exactly_a_request_and_its_reasons() {
    let daemon = Daemon::new(TURN).await;
    let project = daemon.project();
    daemon.list_me("studio");
    daemon.limit(daemon.me, 1, 1.0);
    daemon.sample(daemon.me, 1, 0.1);
    let reply = daemon
        .call("POST", "/api/workspaces", Some(choose(project, "waits")))
        .await;
    assert_eq!(reply.status, 202, "{}", reply.body);
    assert_eq!(
        keys_of(&reply.json()),
        ["reasons", "request"],
        "{}",
        reply.body
    );
}

mod account_key_route {
    use super::*;

    #[tokio::test]
    async fn the_key_route_is_served_and_its_answer_never_holds_the_key() {
        let daemon = Daemon::new(TURN).await;
        daemon.list_me("studio");
        for (provider, id) in [
            ("claude", "0d3c2f0e-6f8a-4c55-9a53-6a6f0a5f3c11"),
            ("codex", "0d3c2f0e-6f8a-4c55-9a53-6a6f0a5f3c12"),
        ] {
            let body = serde_json::json!({
                "provider": provider,
                "id": id,
                "label": "Work key",
                "key": "sk-marker",
            });
            let reply = daemon
                .settings(&daemon.store_path("accounts/key"), &body.to_string(), false)
                .await;
            assert_eq!(reply.status, 200, "{provider}: {}", reply.body);
            assert!(!reply.body.contains("sk-marker"), "{}", reply.body);
            let record = reply.json();
            assert_eq!(record["provider"], provider, "{}", reply.body);
            let name = format!("provider-key:{}", record["id"].as_str().unwrap());
            assert_eq!(daemon.held(&name).as_deref(), Some("sk-marker"), "{name}");
        }
    }

    #[tokio::test]
    async fn the_generic_secret_route_refuses_a_providers_names_and_keeps_nothing() {
        let daemon = Daemon::new(TURN).await;
        for kind in ["provider-key", "provider-url"] {
            let name = format!("{kind}:0d3c2f0e-6f8a-4c55-9a53-6a6f0a5f3c11");
            let reply = daemon
                .settings(
                    &daemon.store_path("secrets"),
                    &secret(&name, "https://route-marker.test"),
                    false,
                )
                .await;
            assert_eq!(reply.status, 400, "{name}: {}", reply.body);
            assert!(!reply.body.contains("route-marker"), "{}", reply.body);
            assert_eq!(daemon.held(&name), None, "{name}");
        }
    }
}

mod account_sign_in_cancel {
    use super::*;

    #[tokio::test]
    async fn a_cancel_of_a_sign_in_this_machine_never_started_is_404_and_names_it() {
        let daemon = Daemon::new(TURN).await;
        let unknown = MachineId::random().to_string();
        for (sign_in, said) in [
            (
                unknown.as_str(),
                format!("no sign-in {unknown} was started on this machine"),
            ),
            ("not-an-id", "no sign-in \"not-an-id\" here".to_owned()),
        ] {
            let path = format!("{}/{sign_in}/cancel", daemon.store_path("accounts/sign-in"));
            let reply = daemon.call("POST", &path, None).await;
            assert_eq!(reply.status, 404, "{path}: {}", reply.body);
            assert_eq!(reply.json()["error"], said, "{path}");
        }
    }

    #[tokio::test]
    async fn a_carried_cancel_naming_another_machine_is_421() {
        let daemon = Daemon::new(TURN).await;
        let path = format!(
            "/api/machines/{}/accounts/sign-in/{}/cancel",
            MachineId::random(),
            MachineId::random()
        );
        let reply = daemon.settings(&path, "", true).await;
        assert_eq!(reply.status, 421, "{path}: {}", reply.body);
    }
}

mod account_sign_in_routes {
    use super::*;

    fn sign_in_path(daemon: &Daemon) -> String {
        daemon.store_path("accounts/sign-in")
    }

    #[tokio::test]
    async fn a_carried_sign_in_naming_another_machine_is_421_and_makes_no_folder() {
        let daemon = Daemon::new(TURN).await;
        let other = MachineId::random();
        for path in [
            format!("/api/machines/{other}/accounts/sign-in"),
            format!(
                "/api/machines/{other}/accounts/sign-in/{}",
                MachineId::random()
            ),
        ] {
            let reply = daemon
                .settings(&path, r#"{"provider":"claude"}"#, true)
                .await;
            assert_eq!(reply.status, 421, "{path}: {}", reply.body);
        }
        assert!(!daemon.data.path().join("accounts").exists());
    }

    #[tokio::test]
    async fn a_sign_in_body_that_is_not_the_claude_provider_is_400_with_one_fixed_text() {
        let daemon = Daemon::new(TURN).await;
        let mut texts = Vec::new();
        for body in [
            "",
            "not json",
            "{}",
            r#"{"provider":"gemini"}"#,
            r#"{"provider":"claude","extra":1}"#,
            r#"{"provider":3}"#,
        ] {
            let reply = daemon.settings(&sign_in_path(&daemon), body, false).await;
            assert_eq!(reply.status, 400, "{body}: {}", reply.body);
            texts.push(reply.json()["error"].as_str().unwrap().to_owned());
        }
        assert!(texts.iter().all(|t| t == &texts[0]), "{texts:?}");
        assert!(!texts[0].contains("gemini"), "{}", texts[0]);
        assert!(!daemon.data.path().join("accounts").exists());
    }

    #[tokio::test]
    async fn a_session_start_on_codex_with_no_codex_account_says_so_and_starts_nothing() {
        let daemon = Daemon::new(TURN).await;
        daemon.list_me("studio");
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "fix login").await;
        let reply = daemon
            .call(
                "POST",
                &format!("/api/workspaces/{workspace}/sessions"),
                Some(serde_json::json!({ "model": "gpt-5.5", "provider": "codex" })),
            )
            .await;
        assert_eq!(reply.status, 503, "{}", reply.body);
        assert_eq!(reply.json()["error"], "No Codex account is on studio.");
        let snapshot = daemon.call("GET", "/api/state", None).await;
        assert!(!snapshot.body.contains("gpt-5.5"), "{}", snapshot.body);
    }

    #[tokio::test]
    async fn a_codex_sign_in_starts_a_terminal_in_a_folder_of_its_own() {
        let daemon = Daemon::new(TURN).await;
        daemon.list_me("studio");
        for body in [
            r#"{"provider":"codex","label":"work"}"#,
            r#"{"provider":"codex","label":"home","device_auth":true}"#,
        ] {
            let reply = daemon.settings(&sign_in_path(&daemon), body, false).await;
            assert_eq!(reply.status, 200, "{body}: {}", reply.body);
            let started = reply.json();
            assert!(started["terminal"].is_string(), "{body}: {started}");
            let folder = daemon
                .data
                .path()
                .join("accounts")
                .join(started["sign_in"].as_str().unwrap());
            assert!(folder.is_dir(), "{body}: {}", folder.display());
        }
    }

    #[tokio::test]
    async fn a_claude_sign_in_that_carries_a_codex_field_is_refused_as_any_other_extra() {
        let daemon = Daemon::new(TURN).await;
        for body in [
            r#"{"provider":"claude","label":"work"}"#,
            r#"{"provider":"claude","device_auth":true}"#,
        ] {
            let reply = daemon.settings(&sign_in_path(&daemon), body, false).await;
            assert_eq!(reply.status, 400, "{body}: {}", reply.body);
            assert_eq!(
                reply.json()["error"],
                r#"the body must be exactly {"provider": "claude"}"#,
                "{body}"
            );
        }
        assert!(!daemon.data.path().join("accounts").exists());
    }

    #[tokio::test]
    async fn the_outcome_of_a_sign_in_this_machine_never_started_is_404() {
        let daemon = Daemon::new(TURN).await;
        for sign_in in [MachineId::random().to_string(), "not-an-id".to_owned()] {
            let path = format!("{}/{sign_in}", sign_in_path(&daemon));
            let reply = daemon.settings(&path, "", false).await;
            assert_eq!(reply.status, 404, "{sign_in}: {}", reply.body);
        }
    }

    #[tokio::test]
    async fn a_sign_in_whose_login_cannot_be_read_ends_failed_with_the_unchecked_sentence() {
        let daemon = Daemon::new(TURN).await;
        let reply = daemon
            .settings(&sign_in_path(&daemon), r#"{"provider":"claude"}"#, false)
            .await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        let started = reply.json();
        let mut keys: Vec<_> = started.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, ["sign_in", "terminal"]);
        let path = format!(
            "{}/{}",
            sign_in_path(&daemon),
            started["sign_in"].as_str().unwrap()
        );
        let ended = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let reply = daemon.settings(&path, "", false).await;
                assert_eq!(reply.status, 200, "{}", reply.body);
                let outcome = reply.json();
                if outcome["state"] != "pending" {
                    return outcome;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the sign-in ends within the wait");
        assert_eq!(
            ended,
            serde_json::json!({
                "state": "failed",
                "reason": crate::accounts::NOT_CHECKED,
            })
        );
    }
}

mod github_sign_in_routes {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;
    use crate::github_http::{Http, Reply as GithubReply, Request as GithubRequest};
    use crate::github_sign_in::{NO_GH, NOT_FINISHED, UNREACHABLE};

    const KNOWN: &str = "gho_RouteFixtureToken0123456789abcde";

    pub(super) struct Offline;

    impl Http for Offline {
        fn send(&self, request: &GithubRequest) -> Result<GithubReply, String> {
            if request.path == "/user" && request.bearer == KNOWN {
                return Ok(GithubReply {
                    status: 200,
                    body: r#"{"login":"octocat"}"#.into(),
                });
            }
            Err("no test calls GitHub".into())
        }

        fn api(&self) -> &str {
            "http://github.test"
        }
    }

    async fn daemon(script: &str) -> (Daemon, TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let gh = dir.path().join("gh");
        std::fs::write(&gh, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let daemon = Daemon::start_with(TURN, built("foundry-holder"), &[], false, Some(&gh)).await;
        (daemon, dir)
    }

    fn folders(daemon: &Daemon) -> usize {
        std::fs::read_dir(daemon.data.path().join("github-sign-ins"))
            .map_or(0, |entries| entries.flatten().count())
    }

    async fn started(daemon: &Daemon) -> String {
        let reply = daemon
            .call("POST", &daemon.store_path("github/sign-in"), None)
            .await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        assert_eq!(keys_of(&reply.json()), ["sign_in", "terminal"]);
        format!(
            "{}/{}",
            daemon.store_path("github/sign-in"),
            reply.json()["sign_in"].as_str().unwrap()
        )
    }

    async fn ended(daemon: &Daemon, method: &str, path: &str) -> serde_json::Value {
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let reply = daemon.call(method, path, None).await;
                assert_eq!(reply.status, 200, "{}", reply.body);
                let outcome = reply.json();
                if outcome["state"] != "pending" {
                    return outcome;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the sign-in ends within the wait")
    }

    #[tokio::test]
    async fn a_sign_in_answers_its_terminal_and_then_its_outcome_to_a_read() {
        let (daemon, _gh) = daemon("exit 1").await;
        let path = started(&daemon).await;
        let failed = serde_json::json!({ "state": "failed", "reason": UNREACHABLE });
        assert_eq!(ended(&daemon, "GET", &path).await, failed);
        assert_eq!(ended(&daemon, "POST", &path).await, failed);
        assert_eq!(folders(&daemon), 0);
    }

    #[tokio::test]
    async fn a_cancelled_sign_in_ends_and_leaves_no_folder() {
        let (daemon, _gh) = daemon("case \"$*\" in *--help*) exit 0 ;; esac\nsleep 60").await;
        let path = started(&daemon).await;
        assert_eq!(folders(&daemon), 1);
        let pending = daemon.call("GET", &path, None).await;
        assert_eq!(pending.json(), serde_json::json!({ "state": "pending" }));
        let reply = daemon.call("POST", &format!("{path}/cancel"), None).await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        assert_eq!(
            ended(&daemon, "GET", &path).await,
            serde_json::json!({ "state": "failed", "reason": NOT_FINISHED })
        );
        assert_eq!(folders(&daemon), 0);
    }

    #[tokio::test]
    async fn a_cancel_after_the_account_signed_in_is_409_and_says_the_token_is_stored_or_being_stored()
     {
        let hosts = format!("github.com:\\n    user: octocat\\n    oauth_token: {KNOWN}\\n");
        let (daemon, _gh) = daemon(&format!(
            "case \"$*\" in *--help*) exit 0 ;; esac\nprintf '{hosts}' > \"$GH_CONFIG_DIR/hosts.yml\""
        ))
        .await;
        let path = started(&daemon).await;
        let signed_in = serde_json::json!({
            "state": "signed_in",
            "login": "octocat",
            "no_push": [],
            "unchecked": [],
        });
        assert_eq!(ended(&daemon, "GET", &path).await, signed_in);
        let reply = daemon.call("POST", &format!("{path}/cancel"), None).await;
        assert_eq!(reply.status, 409, "{}", reply.body);
        assert_eq!(
            reply.json()["error"],
            "it is too late to cancel this sign-in: its account signed in, and this machine is storing its token or has stored it"
        );
        assert_eq!(ended(&daemon, "GET", &path).await, signed_in);
    }

    #[tokio::test]
    async fn a_machine_without_gh_is_503_and_says_to_install_it() {
        let daemon = Daemon::new(TURN).await;
        let reply = daemon
            .call("POST", &daemon.store_path("github/sign-in"), None)
            .await;
        assert_eq!(reply.status, 503, "{}", reply.body);
        assert_eq!(reply.json()["error"], NO_GH);
        assert_eq!(folders(&daemon), 0);
    }

    #[tokio::test]
    async fn a_sign_in_that_cannot_start_is_500_and_points_at_the_log() {
        let (daemon, gh) = daemon("exit 1").await;
        std::fs::set_permissions(gh.path().join("gh"), std::fs::Permissions::from_mode(0o644))
            .unwrap();
        let reply = daemon
            .call("POST", &daemon.store_path("github/sign-in"), None)
            .await;
        assert_eq!(reply.status, 500, "{}", reply.body);
        assert_eq!(
            reply.json()["error"],
            "the sign-in could not start; see the daemon log"
        );
    }

    #[tokio::test]
    async fn a_sign_in_this_machine_never_started_is_404() {
        let daemon = Daemon::new(TURN).await;
        for sign_in in [MachineId::random().to_string(), "not-an-id".to_owned()] {
            let path = format!("{}/{sign_in}", daemon.store_path("github/sign-in"));
            for (method, path) in [("GET", path.clone()), ("POST", format!("{path}/cancel"))] {
                let reply = daemon.call(method, &path, None).await;
                assert_eq!(reply.status, 404, "{method} {path}: {}", reply.body);
            }
        }
    }

    #[tokio::test]
    async fn a_carried_call_naming_another_machine_is_421_and_makes_no_folder() {
        let (daemon, _gh) = daemon("exit 1").await;
        let start = format!("/api/machines/{}/github/sign-in", MachineId::random());
        let outcome = format!("{start}/{}", MachineId::random());
        for path in [&start, &outcome, &format!("{outcome}/cancel")] {
            let reply = daemon.settings(path, "", true).await;
            assert_eq!(reply.status, 421, "{path}: {}", reply.body);
        }
        assert_eq!(folders(&daemon), 0);
    }
}

mod review_session {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    #[tokio::test]
    async fn the_live_review_host_opens_a_read_only_session_with_no_project_settings() {
        use super::super::review_round::{LiveHost, RoundHost as _};
        let daemon = Daemon::new("- print_args\n- hook: {event: Stop}\n- wait_input\n").await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "gate").await;
        let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());
        let start = crate::sessions::factory::GateStart {
            project,
            model: MODEL.into(),
            effort: "high".into(),
        };
        let first = crate::factory::messages::review_session_first(".factory/review-out/report.md");
        let session = host
            .start(workspace, start, first, Arc::default())
            .await
            .unwrap();
        let terminal = daemon
            .until_session(session, SessionState::Idle)
            .await
            .terminal;
        let screen = daemon.terminals.tail(terminal, 1 << 16).await.unwrap();
        let args: Vec<&str> = screen
            .lines()
            .filter_map(|line| line.trim_end().strip_prefix("ARG="))
            .collect();
        let after = |flag: &str| {
            args.iter()
                .position(|a| *a == flag)
                .map(|at| args.get(at + 1).copied().unwrap_or_default())
        };
        assert_eq!(after("--setting-sources"), Some(""), "{args:?}");
        assert_eq!(after("--tools"), Some("Read"), "{args:?}");

        let review = crate::workspaces::ReviewSetup {
            head: "0123456789abcdef0123456789abcdef01234567".into(),
            token: TOKEN.into(),
            ..Default::default()
        };
        assert_eq!(
            host.prepare(workspace, review).await,
            Err(super::super::review_round::Unprepared::NotReady(
                "it has no review-gate checkout".into()
            ))
        );
    }

    #[tokio::test]
    async fn a_live_review_host_start_whose_round_was_stopped_opens_no_session() {
        use super::super::review_round::{LiveHost, RoundHost as _};
        let daemon = Daemon::new("- hook: {event: Stop}\n- wait_input\n").await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "gate").await;
        let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());
        let start = crate::sessions::factory::GateStart {
            project,
            model: MODEL.into(),
            effort: "high".into(),
        };
        let first = crate::factory::messages::review_session_first(".factory/review-out/report.md");
        let stopped = Arc::new(AtomicBool::new(false));
        stopped.store(true, Ordering::SeqCst);
        let started = host.start(workspace, start, first, stopped).await;
        assert_eq!(started, Err("the round was stopped".to_owned()));
        let opened: Vec<AnyRecord> = daemon
            .records()
            .into_iter()
            .filter(|record| {
                matches!(record, AnyRecord::Session(session) if session.body.workspace == workspace)
            })
            .collect();
        assert!(opened.is_empty(), "{opened:?}");
        assert_eq!(daemon.sessions.factory_ends(workspace), 0);
    }

    #[tokio::test]
    async fn a_live_review_host_start_whose_round_stops_while_it_starts_ends_the_session_it_opened()
    {
        use super::super::review_round::{LiveHost, RoundHost as _};
        let daemon = Daemon::new("- hook: {event: Stop}\n- wait_input\n").await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "gate").await;
        let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());
        let start = crate::sessions::factory::GateStart {
            project,
            model: MODEL.into(),
            effort: "high".into(),
        };
        let first = crate::factory::messages::review_session_first(".factory/review-out/report.md");
        let stopped = Arc::new(AtomicBool::new(false));
        let flip = {
            let (sessions, stopped) = (daemon.sessions.clone(), stopped.clone());
            tokio::spawn(async move {
                for _ in 0..1_000_000 {
                    if !sessions.factory_sessions(project).is_empty() {
                        stopped.store(true, Ordering::SeqCst);
                        return true;
                    }
                    tokio::task::yield_now().await;
                }
                false
            })
        };
        let started = host.start(workspace, start, first, stopped).await;
        assert!(flip.await.unwrap(), "the start was never seen in flight");
        assert_eq!(started, Err("the round was stopped".to_owned()));
        let opened: Vec<AnyRecord> = daemon
            .records()
            .into_iter()
            .filter(|record| {
                matches!(record, AnyRecord::Session(session) if session.body.workspace == workspace)
            })
            .collect();
        assert!(!opened.is_empty(), "{opened:?}");
        assert_eq!(daemon.sessions.factory_ends(workspace), 1);
    }

    #[tokio::test]
    async fn a_live_review_round_whose_workspace_is_unknown_says_the_fixed_sentence_only() {
        use super::super::review_round::{LiveHost, RoundHost as _, Rounds, Unprepared};
        let daemon = Daemon::new("- hook: {event: Stop}\n- wait_input\n").await;
        let project = daemon.project();
        let unknown = WorkspaceId::random();
        let head = "0123456789abcdef0123456789abcdef01234567";
        let review = crate::workspaces::ReviewSetup {
            head: head.into(),
            token: TOKEN.into(),
            k: 2,
            ..Default::default()
        };
        let host = Arc::new(LiveHost::new(
            daemon.workspaces.clone(),
            daemon.sessions.clone(),
        ));
        let Err(Unprepared::Failed(error)) = host.prepare(unknown, review.clone()).await else {
            panic!("an unknown workspace is not a failed prepare");
        };
        assert!(!error.is_empty());
        let rounds = Rounds::new(host);
        rounds.begin(
            unknown,
            crate::factory::worker::ReviewStart {
                project,
                model: MODEL.into(),
                effort: "high".into(),
                review,
            },
        );
        let mut read = rounds.read(unknown, head);
        for _ in 0..200 {
            if read.state != crate::factory::worker::ReviewState::Running {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            read = rounds.read(unknown, head);
        }
        assert_eq!(read.state, crate::factory::worker::ReviewState::Lost);
        let why = read.why.unwrap();
        assert_eq!(why, "the review request could not be written");
        assert!(!why.contains(&error), "{why}");
        assert!(!why.contains(&unknown.to_string()), "{why}");
        assert!(
            !why.contains(&daemon.data.path().display().to_string()),
            "{why}"
        );
    }
}

mod arbiter_host {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::super::arbiter::Arbiter;
    use super::super::session_job::{Look, SessionHost as _};
    use super::*;

    type LiveHost = super::super::session_job::LiveHost<Arbiter>;

    fn arbiter_start(project: ProjectId) -> crate::sessions::factory::ArbiterStart {
        crate::sessions::factory::ArbiterStart {
            project,
            effort: "high".into(),
        }
    }

    fn first() -> crate::factory::messages::Message {
        crate::factory::messages::Message {
            line: crate::factory::arbiter::first_message(&["f1".to_owned()]),
            body: None,
        }
    }

    fn sessions_in(daemon: &Daemon, workspace: WorkspaceId) -> Vec<AnyRecord> {
        daemon
            .records()
            .into_iter()
            .filter(|record| {
                matches!(record, AnyRecord::Session(session) if session.body.workspace == workspace)
            })
            .collect()
    }

    async fn until_ended(host: &LiveHost, session: SessionId) -> Look {
        let mut look = Look::Running;
        for _ in 0..400 {
            look = host.look(session).await;
            if look != Look::Running {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        look
    }

    #[tokio::test]
    async fn the_live_arbiter_host_opens_a_session_with_read_grep_and_glob_and_no_project_settings()
    {
        let daemon = Daemon::new("- print_args\n- hook: {event: Stop}\n- wait_input\n").await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "gate").await;
        let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());

        let session = host
            .start(workspace, arbiter_start(project), first(), Arc::default())
            .await
            .unwrap();

        let terminal = daemon
            .until_session(session, SessionState::Idle)
            .await
            .terminal;
        let screen = daemon.terminals.tail(terminal, 1 << 16).await.unwrap();
        let args: Vec<&str> = screen
            .lines()
            .filter_map(|line| line.trim_end().strip_prefix("ARG="))
            .collect();
        let after = |flag: &str| {
            args.iter()
                .position(|a| *a == flag)
                .map(|at| args.get(at + 1).copied().unwrap_or_default())
        };
        assert_eq!(after("--tools"), Some("Read,Grep,Glob"), "{args:?}");
        assert_eq!(after("--setting-sources"), Some(""), "{args:?}");
    }

    #[tokio::test]
    async fn the_live_arbiter_host_reads_the_first_turns_last_message_once_it_stops() {
        let daemon = Daemon::new(
            "- hook: {event: Stop, last_assistant_message: \"ruling f1 wrong: b is used\"}\n- wait_input\n",
        )
        .await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "gate").await;
        let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());
        let session = host
            .start(workspace, arbiter_start(project), first(), Arc::default())
            .await
            .unwrap();

        let look = until_ended(&host, session).await;

        assert_eq!(look, Look::Ended("ruling f1 wrong: b is used".to_owned()));
    }

    #[tokio::test]
    async fn the_live_arbiter_host_says_gone_for_a_session_it_does_not_have() {
        let daemon = Daemon::new("- wait_input\n").await;
        let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());

        assert_eq!(host.look(SessionId::random()).await, Look::Gone);
    }

    #[tokio::test]
    async fn the_live_arbiter_host_ends_the_workspaces_arbiter_session() {
        let daemon = Daemon::new("- wait_input\n").await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "gate").await;
        let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());
        let session = host
            .start(workspace, arbiter_start(project), first(), Arc::default())
            .await
            .unwrap();
        assert_eq!(host.look(session).await, Look::Running);

        host.end(workspace).await;

        assert_eq!(daemon.sessions.factory_ends(workspace), 1);
        assert_eq!(until_ended(&host, session).await, Look::Gone);
    }

    #[tokio::test]
    async fn a_live_arbiter_host_start_whose_ruling_was_stopped_opens_no_session() {
        let daemon = Daemon::new("- wait_input\n").await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "gate").await;
        let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());
        let stopped = Arc::new(AtomicBool::new(true));

        let started = host
            .start(workspace, arbiter_start(project), first(), stopped)
            .await;

        assert_eq!(started, Err("the ruling was stopped".to_owned()));
        let opened = sessions_in(&daemon, workspace);
        assert!(opened.is_empty(), "{opened:?}");
        assert_eq!(daemon.sessions.factory_ends(workspace), 0);
    }

    #[tokio::test]
    async fn a_live_arbiter_host_start_whose_ruling_stops_while_it_starts_ends_the_session_it_opened()
     {
        let daemon = Daemon::new("- wait_input\n").await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "gate").await;
        let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());
        let stopped = Arc::new(AtomicBool::new(false));
        let flip = {
            let (sessions, stopped) = (daemon.sessions.clone(), stopped.clone());
            tokio::spawn(async move {
                for _ in 0..1_000_000 {
                    if !sessions.factory_sessions(project).is_empty() {
                        stopped.store(true, Ordering::SeqCst);
                        return true;
                    }
                    tokio::task::yield_now().await;
                }
                false
            })
        };

        let started = host
            .start(workspace, arbiter_start(project), first(), stopped)
            .await;

        assert!(flip.await.unwrap(), "the start was never seen in flight");
        assert_eq!(started, Err("the ruling was stopped".to_owned()));
        let opened = sessions_in(&daemon, workspace);
        assert!(!opened.is_empty(), "{opened:?}");
        assert_eq!(daemon.sessions.factory_ends(workspace), 1);
    }
}

mod director_host {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::super::director::{Director, Files};
    use super::super::session_job::{Look, SessionHost as _};
    use super::*;

    type LiveHost = super::super::session_job::LiveHost<Director>;

    fn director_start(project: ProjectId) -> crate::sessions::factory::ArbiterStart {
        crate::sessions::factory::ArbiterStart {
            project,
            effort: "high".into(),
        }
    }

    fn first() -> crate::factory::messages::Message {
        crate::factory::messages::Message {
            line: crate::factory::director::first_message(),
            body: None,
        }
    }

    fn sessions_in(daemon: &Daemon, workspace: WorkspaceId) -> Vec<AnyRecord> {
        daemon
            .records()
            .into_iter()
            .filter(|record| {
                matches!(record, AnyRecord::Session(session) if session.body.workspace == workspace)
            })
            .collect()
    }

    async fn until_ended(host: &LiveHost, session: SessionId) -> Look {
        let mut look = Look::Running;
        for _ in 0..400 {
            look = host.look(session).await;
            if look != Look::Running {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        look
    }

    #[tokio::test]
    async fn the_live_director_host_writes_the_body_into_the_workspaces_worktree() {
        let daemon = Daemon::new("- wait_input\n").await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "director").await;
        let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());
        let files = Files {
            head: "a".repeat(40),
            run: "9-1-d1".to_owned(),
            body: "the director's body".to_owned(),
        };

        let prepared = host.prepare(workspace, files).await.unwrap();

        let worktree = daemon.workspaces.worktree(workspace).await.unwrap();
        assert_eq!(prepared, worktree);
        assert_eq!(
            std::fs::read_to_string(worktree.join(crate::factory::director::BODY_PATH)).unwrap(),
            "the director's body"
        );
    }

    #[tokio::test]
    async fn the_live_director_host_reads_the_first_turns_last_message_once_it_stops() {
        let daemon = Daemon::new(
            "- hook: {event: Stop, last_assistant_message: \"the answer is written\"}\n- wait_input\n",
        )
        .await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "director").await;
        let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());
        let session = host
            .start(workspace, director_start(project), first(), Arc::default())
            .await
            .unwrap();

        let look = until_ended(&host, session).await;

        assert_eq!(look, Look::Ended("the answer is written".to_owned()));
    }

    #[tokio::test]
    async fn the_live_director_host_says_gone_for_a_session_it_does_not_have() {
        let daemon = Daemon::new("- wait_input\n").await;
        let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());

        assert_eq!(host.look(SessionId::random()).await, Look::Gone);
    }

    #[tokio::test]
    async fn the_live_director_host_ends_the_workspaces_director_session() {
        let daemon = Daemon::new("- wait_input\n").await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "director").await;
        let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());
        let session = host
            .start(workspace, director_start(project), first(), Arc::default())
            .await
            .unwrap();
        assert_eq!(host.look(session).await, Look::Running);

        host.end(workspace).await;

        assert_eq!(daemon.sessions.factory_ends(workspace), 1);
        assert_eq!(until_ended(&host, session).await, Look::Gone);
    }

    #[tokio::test]
    async fn a_live_director_host_start_whose_job_was_stopped_opens_no_session() {
        let daemon = Daemon::new("- wait_input\n").await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "director").await;
        let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());
        let stopped = Arc::new(AtomicBool::new(true));

        let started = host
            .start(workspace, director_start(project), first(), stopped)
            .await;

        assert_eq!(started, Err("the director's job was stopped".to_owned()));
        let opened = sessions_in(&daemon, workspace);
        assert!(opened.is_empty(), "{opened:?}");
        assert_eq!(daemon.sessions.factory_ends(workspace), 0);
    }

    #[tokio::test]
    async fn a_live_director_host_start_whose_job_stops_while_it_starts_ends_the_session_it_opened()
    {
        let daemon = Daemon::new("- wait_input\n").await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "director").await;
        let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());
        let stopped = Arc::new(AtomicBool::new(false));
        let flip = {
            let (sessions, stopped) = (daemon.sessions.clone(), stopped.clone());
            tokio::spawn(async move {
                for _ in 0..1_000_000 {
                    if !sessions.factory_sessions(project).is_empty() {
                        stopped.store(true, Ordering::SeqCst);
                        return true;
                    }
                    tokio::task::yield_now().await;
                }
                false
            })
        };

        let started = host
            .start(workspace, director_start(project), first(), stopped)
            .await;

        assert!(flip.await.unwrap(), "the start was never seen in flight");
        assert_eq!(started, Err("the director's job was stopped".to_owned()));
        let opened = sessions_in(&daemon, workspace);
        assert!(!opened.is_empty(), "{opened:?}");
        assert_eq!(daemon.sessions.factory_ends(workspace), 1);
    }
}

mod review_session_nudges {
    use super::*;

    #[tokio::test]
    async fn the_live_review_host_types_a_read_again_message_into_an_idle_review_session() {
        use super::super::review_round::{LiveHost, RoundHost as _};
        let daemon = Daemon::new(
            "- hook: {event: UserPromptSubmit}\n- hook: {event: Stop}\n- wait_prompt\n- wait_input\n",
        )
        .await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "gate").await;
        let host = LiveHost::new(daemon.workspaces.clone(), daemon.sessions.clone());
        let start = crate::sessions::factory::GateStart {
            project,
            model: MODEL.into(),
            effort: "high".into(),
        };
        let report = ".factory/review-out/report.md";
        let first = crate::factory::messages::review_session_first(report);
        let session = host
            .start(workspace, start, first, Arc::default())
            .await
            .unwrap();
        let terminal = daemon
            .until_session(session, SessionState::Idle)
            .await
            .terminal;
        let again = crate::factory::messages::review_session_again(report);
        assert!(host.send(session, again.clone()).await.is_ok());
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let screen = daemon.terminals.tail(terminal, 1 << 16).await.unwrap();
            if screen.contains("PROMPT=") && screen.contains("again") {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "{screen}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(
            host.send(SessionId::random(), again).await,
            Err(crate::sessions::factory::SendRefused::NoSuchSession),
            "a session that is not a factory session takes no message"
        );
    }
}

mod prepare_ends_with_a_saved_round {
    use std::os::unix::fs::PermissionsExt as _;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::super::review_round::{RoundHost, Rounds, Unprepared};
    use super::*;
    use crate::factory::worker::{ReviewRead, ReviewStart, ReviewState};
    use crate::sessions::factory::{GateStart, SendRefused};
    use crate::workspaces::{REVIEW_RESULT, ReviewSetup};

    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

    struct Saved {
        dir: TempDir,
        started: AtomicUsize,
        ended: AtomicUsize,
    }

    impl Saved {
        fn new(prepare_writes: Option<&str>, prepare_exits: u8) -> Arc<Saved> {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(dir.path().join("worktree")).unwrap();
            let result = prepare_writes.map_or(String::new(), |text| {
                format!("  mkdir -p .factory\n  printf '%s' '{text}' > {REVIEW_RESULT}\n")
            });
            let program = dir.path().join("foundryd.sh");
            std::fs::write(
                &program,
                format!(
                    "#!/bin/sh\necho \"$2\" >> {log}\nif [ \"$2\" = prepare ]; then\n  :\n{result}  exit {prepare_exits}\nfi\nexit 0\n",
                    log = dir.path().join("log.txt").display(),
                ),
            )
            .unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            Arc::new(Saved {
                dir,
                started: AtomicUsize::new(0),
                ended: AtomicUsize::new(0),
            })
        }

        fn modes(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.path().join("log.txt"))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }

        fn result(&self) -> Option<String> {
            std::fs::read_to_string(self.dir.path().join("worktree").join(REVIEW_RESULT)).ok()
        }
    }

    impl RoundHost for Saved {
        fn prepare(
            &self,
            _workspace: WorkspaceId,
            _review: ReviewSetup,
        ) -> BoxFuture<'static, Result<PathBuf, Unprepared>> {
            let worktree = self.dir.path().join("worktree");
            Box::pin(async move { Ok(worktree) })
        }

        fn env(
            &self,
            _token: String,
        ) -> BoxFuture<'static, Result<Vec<(String, String)>, Unprepared>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn program(&self) -> PathBuf {
            self.dir.path().join("foundryd.sh")
        }

        fn reviews(&self) -> PathBuf {
            self.dir.path().join("reviews")
        }

        fn start(
            &self,
            _workspace: WorkspaceId,
            _start: GateStart,
            _first: crate::factory::messages::Message,
            _stopped: Arc<std::sync::atomic::AtomicBool>,
        ) -> BoxFuture<'static, Result<SessionId, String>> {
            self.started.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(SessionId::random()) })
        }

        fn send(
            &self,
            _session: SessionId,
            _message: crate::factory::messages::Message,
        ) -> BoxFuture<'static, Result<u64, SendRefused>> {
            Box::pin(async { Ok(0) })
        }

        fn end(&self, _workspace: WorkspaceId) -> BoxFuture<'static, ()> {
            self.ended.fetch_add(1, Ordering::SeqCst);
            Box::pin(async {})
        }

        fn issue(
            &self,
            _: String,
        ) -> futures::future::BoxFuture<
            'static,
            Result<Option<crate::api::review_round::RoundKey>, String>,
        > {
            Box::pin(async { Ok(None) })
        }

        fn key_done(&self, _: crate::api::review_round::RoundKey) {}

        fn round_stopped(&self, _: String) {}
    }

    async fn round(host: Arc<Saved>) -> ReviewRead {
        let rounds = Rounds::new(host);
        let workspace = WorkspaceId::random();
        rounds.begin(
            workspace,
            ReviewStart {
                project: ProjectId::random(),
                model: MODEL.into(),
                effort: "high".into(),
                review: ReviewSetup {
                    head: HEAD.into(),
                    token: TOKEN.into(),
                    k: 2,
                    ..Default::default()
                },
            },
        );
        let mut read = rounds.read(workspace, HEAD);
        for _ in 0..500 {
            if read.state == ReviewState::Done {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
            read = rounds.read(workspace, HEAD);
        }
        read
    }

    #[tokio::test]
    async fn a_prepare_that_ended_with_a_result_is_done_with_that_result_and_starts_no_session() {
        let text =
            format!("commit: {HEAD}\nexit: 0\nreview-gate-state: round 1 head {HEAD} settled 0\n");
        let host = Saved::new(Some(&text), 0);
        let read = round(host.clone()).await;
        assert_eq!(read, ReviewRead::from(ReviewState::Done));
        assert_eq!(host.modes(), ["prepare"]);
        assert_eq!(host.started.load(Ordering::SeqCst), 0);
        assert_eq!(host.ended.load(Ordering::SeqCst), 0);
        assert_eq!(host.result().as_deref(), Some(text.as_str()));
    }

    #[tokio::test]
    async fn a_prepare_that_replayed_a_failing_round_is_done_with_no_failure_reason() {
        let text = format!(
            "commit: {HEAD}\nexit: 7\nreview-gate-state: round 1 head {HEAD} settled 0\nlast: review-gate: done round 1 score 4/5 head {HEAD} open 0/0 settled 0 comment https://github.com/o/r/pull/1#issuecomment-1\n"
        );
        let host = Saved::new(Some(&text), 7);
        let read = round(host.clone()).await;
        assert_eq!(read, ReviewRead::from(ReviewState::Done));
        assert_eq!(host.modes(), ["prepare"]);
        assert_eq!(host.started.load(Ordering::SeqCst), 0);
        assert_eq!(host.result().as_deref(), Some(text.as_str()));
    }

    #[tokio::test]
    async fn a_prepare_that_failed_with_a_result_and_no_saved_round_says_it_exited() {
        let text = format!("commit: {HEAD}\nexit: 4\n");
        let host = Saved::new(Some(&text), 4);
        let read = round(host.clone()).await;
        assert_eq!(read.state, ReviewState::Done);
        assert_eq!(read.why.as_deref(), Some("review-round prepare exited 4"));
        assert_eq!(host.modes(), ["prepare"]);
        assert_eq!(host.started.load(Ordering::SeqCst), 0);
        assert_eq!(host.result().as_deref(), Some(text.as_str()));
    }

    #[tokio::test]
    async fn a_prepare_that_failed_and_left_no_result_says_it_exited() {
        let host = Saved::new(None, 2);
        let read = round(host.clone()).await;
        assert_eq!(read.state, ReviewState::Done);
        assert_eq!(read.why.as_deref(), Some("review-round prepare exited 2"));
        assert_eq!(host.modes(), ["prepare"]);
        assert_eq!(host.started.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_prepare_that_left_no_result_starts_the_session_and_reviews() {
        let host = Saved::new(None, 0);
        let read = round(host.clone()).await;
        assert_eq!(read, ReviewRead::from(ReviewState::Done));
        assert_eq!(host.modes(), ["prepare", "review", "post"]);
        assert_eq!(host.started.load(Ordering::SeqCst), 1);
        assert_eq!(host.ended.load(Ordering::SeqCst), 1);
        assert_eq!(host.result(), None);
    }
}

mod unsettle {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn now_ms() -> u64 {
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        u64::try_from(since.as_millis()).unwrap()
    }

    fn ended(daemon: &Daemon, workspace: WorkspaceId, transcript: String) -> SessionId {
        let mut store = daemon.store.lock().unwrap();
        let version = store.own_next_version().unwrap();
        let mut record = peer_session(daemon.me, version, SessionState::Finished);
        let AnyRecord::Session(session) = &mut record else {
            unreachable!()
        };
        session.body.workspace = workspace;
        session.body.since = Some(now_ms());
        session.body.conversation = Some("conv-a".into());
        session.body.transcript = Some(transcript);
        let id = session.body.id;
        store.apply(&record, daemon.me).unwrap();
        id
    }

    fn written_transcript(daemon: &Daemon) -> String {
        let path = daemon.data.path().join("conv-a.jsonl");
        std::fs::write(&path, "{}\n").unwrap();
        path.to_string_lossy().into_owned()
    }

    fn sessions_with(daemon: &Daemon, from: SessionId) -> Vec<Record<Session>> {
        daemon
            .records()
            .into_iter()
            .filter_map(|r| match r {
                AnyRecord::Session(s) if s.body.resumed_from == Some(from) => Some(s),
                _ => None,
            })
            .collect()
    }

    async fn unsettle(daemon: &Daemon, id: SessionId) -> Reply {
        daemon
            .call("POST", &format!("/api/sessions/{id}/unsettle"), None)
            .await
    }

    #[tokio::test]
    async fn a_settled_session_is_resumed_in_a_new_terminal_and_a_second_call_is_404() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "resumed").await;
        let transcript = written_transcript(&daemon);
        let id = ended(&daemon, workspace, transcript.clone());

        let reply = unsettle(&daemon, id).await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        let terminal: TerminalId =
            serde_json::from_value(reply.json()["terminal"].clone()).unwrap();
        let new = sessions_with(&daemon, id);
        assert_eq!(new.len(), 1, "{new:?}");
        assert_eq!(new[0].body.terminal, terminal);
        assert_eq!(new[0].body.workspace, workspace);
        assert_eq!(new[0].body.conversation.as_deref(), Some("conv-a"));
        assert_eq!(new[0].body.transcript.as_deref(), Some(transcript.as_str()));
        let old = session_record(&daemon, id);
        assert!(old.deleted);
        assert_eq!(old.body.conversation, None);
        assert_eq!(old.body.transcript, None);

        let reply = unsettle(&daemon, id).await;
        assert_eq!(reply.status, 404, "{}", reply.body);
        assert_eq!(sessions_with(&daemon, id).len(), 1);
    }

    #[tokio::test]
    async fn an_unknown_session_is_404() {
        let daemon = Daemon::new(TURN).await;
        let reply = unsettle(&daemon, SessionId::random()).await;
        assert_eq!(reply.status, 404, "{}", reply.body);
    }

    #[tokio::test]
    async fn a_session_whose_transcript_is_missing_is_410_and_deleted() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "gone").await;
        let missing = daemon.data.path().join("nowhere.jsonl");
        let id = ended(&daemon, workspace, missing.to_string_lossy().into_owned());

        let reply = unsettle(&daemon, id).await;
        assert_eq!(reply.status, 410, "{}", reply.body);
        assert_eq!(
            reply.json(),
            serde_json::json!({"error": "The conversation is gone"})
        );
        let old = session_record(&daemon, id);
        assert!(old.deleted);
        assert_eq!(old.body.conversation, None);
        assert!(sessions_with(&daemon, id).is_empty());
    }

    #[tokio::test]
    async fn a_session_whose_archived_workspace_cannot_be_restored_is_409_and_kept() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "archived").await;
        let reply = daemon
            .call(
                "POST",
                &format!("/api/workspaces/{workspace}/archive"),
                None,
            )
            .await;
        assert_eq!(reply.status, 204, "{}", reply.body);
        let id = ended(&daemon, workspace, written_transcript(&daemon));
        let before = session_record(&daemon, id);
        let archived = daemon.store.lock().unwrap().workspace(workspace).unwrap();

        let reply = unsettle(&daemon, id).await;
        assert_eq!(reply.status, 409, "{}", reply.body);
        assert_eq!(
            reply.json(),
            serde_json::json!({"error": "The session's folder is neither the workspace's folder nor its old branch-named folder"})
        );
        assert_eq!(session_record(&daemon, id), before);
        let after = daemon.store.lock().unwrap().workspace(workspace).unwrap();
        assert!(after.as_ref().is_some_and(|r| r.deleted));
        assert_eq!(after, archived);
    }

    #[tokio::test]
    async fn a_transcript_that_cannot_be_read_is_500_and_changes_nothing() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "unreadable").await;
        let file = daemon.data.path().join("plain");
        std::fs::write(&file, "x").unwrap();
        let under = file.join("conv-a.jsonl");
        let id = ended(&daemon, workspace, under.to_string_lossy().into_owned());
        let before = session_record(&daemon, id);

        let reply = unsettle(&daemon, id).await;
        assert_eq!(reply.status, 500, "{}", reply.body);
        assert_eq!(session_record(&daemon, id), before);
    }

    #[tokio::test]
    async fn an_unsettle_of_an_offline_machines_session_is_503_and_changes_nothing() {
        let daemon = Daemon::new(TURN).await;
        let peer = daemon.add_machine();
        let theirs = peer_session(peer, 1, SessionState::Finished);
        daemon.store.lock().unwrap().apply(&theirs, peer).unwrap();
        let AnyRecord::Session(record) = &theirs else {
            unreachable!()
        };

        let reply = unsettle(&daemon, record.body.id).await;
        assert_eq!(reply.status, 503, "{}", reply.body);
        assert_eq!(reply.json()["error"], "peer is offline");
        assert_eq!(&session_record(&daemon, record.body.id), record);
    }
}

mod forget {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn now_ms() -> u64 {
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        u64::try_from(since.as_millis()).unwrap()
    }

    fn settled_in(daemon: &Daemon, workspace: WorkspaceId, folder: &Path) -> SessionId {
        let transcript = daemon.data.path().join("conv-a.jsonl");
        std::fs::write(&transcript, "{}\n").unwrap();
        let mut store = daemon.store.lock().unwrap();
        let version = store.own_next_version().unwrap();
        let mut record = peer_session(daemon.me, version, SessionState::Finished);
        let AnyRecord::Session(session) = &mut record else {
            unreachable!()
        };
        session.body.workspace = workspace;
        session.body.since = Some(now_ms());
        session.body.folder = Some(folder.to_string_lossy().into_owned());
        session.body.conversation = Some("conv-a".into());
        session.body.transcript = Some(transcript.to_string_lossy().into_owned());
        let id = session.body.id;
        store.apply(&record, daemon.me).unwrap();
        id
    }

    async fn post(daemon: &Daemon, id: SessionId, action: &str) -> Reply {
        daemon
            .call("POST", &format!("/api/sessions/{id}/{action}"), None)
            .await
    }

    #[tokio::test]
    async fn a_session_whose_branch_is_gone_cannot_be_resumed_but_is_forgotten_once() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "forgotten").await;
        let body = daemon
            .store
            .lock()
            .unwrap()
            .workspace(workspace)
            .unwrap()
            .unwrap()
            .body;
        let folder = daemon
            .data
            .path()
            .join("worktrees")
            .join(project.to_string())
            .join(workspace.to_string());
        let reply = daemon
            .call(
                "POST",
                &format!("/api/workspaces/{workspace}/archive"),
                None,
            )
            .await;
        assert_eq!(reply.status, 204, "{}", reply.body);
        let clone = daemon
            .data
            .path()
            .join("clones")
            .join(format!("{project}.git"));
        git(&clone, &["branch", "-D", &body.branch]);
        let id = settled_in(&daemon, workspace, &folder);

        let reply = post(&daemon, id, "unsettle").await;
        assert_eq!(reply.status, 409, "{}", reply.body);
        assert_eq!(
            reply.json(),
            serde_json::json!({"error": format!("The workspace's branch {} is gone", body.branch)})
        );
        assert!(!session_record(&daemon, id).deleted);

        let reply = post(&daemon, id, "forget").await;
        assert_eq!(reply.status, 204, "{}", reply.body);
        assert_eq!(reply.body, "");
        let record = session_record(&daemon, id);
        assert!(record.deleted);
        assert_eq!(record.body.folder, None);
        assert_eq!(record.body.conversation, None);
        assert_eq!(record.body.transcript, None);

        let reply = post(&daemon, id, "forget").await;
        assert_eq!(reply.status, 404, "{}", reply.body);
        assert_eq!(
            reply.json(),
            serde_json::json!({"error": format!("no resumable session {id} on this machine")})
        );
    }

    #[tokio::test]
    async fn a_forget_with_a_malformed_id_is_refused_as_an_unsettle_is() {
        let daemon = Daemon::new(TURN).await;
        let unsettle = daemon
            .call("POST", "/api/sessions/not-an-id/unsettle", None)
            .await;
        let forget = daemon
            .call("POST", "/api/sessions/not-an-id/forget", None)
            .await;
        assert_eq!(forget.status, unsettle.status, "{}", forget.body);
        assert_eq!(forget.body, unsettle.body);
        assert_eq!(
            forget.json(),
            serde_json::json!({"error": "no session \"not-an-id\" here"})
        );
    }
}

mod factory_build_session {
    use std::time::{SystemTime, UNIX_EPOCH};

    use foundry_proto::factory::RunId;

    use super::*;

    fn now_ms() -> u64 {
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        u64::try_from(since.as_millis()).unwrap()
    }

    fn built(daemon: &Daemon, workspace: WorkspaceId, state: SessionState) -> SessionId {
        let transcript = daemon.data.path().join("conv-a.jsonl");
        std::fs::write(&transcript, "{}\n").unwrap();
        let mut store = daemon.store.lock().unwrap();
        let version = store.own_next_version().unwrap();
        let mut record = peer_session(daemon.me, version, state);
        let AnyRecord::Session(session) = &mut record else {
            unreachable!()
        };
        session.body.workspace = workspace;
        session.body.since = Some(now_ms());
        session.body.conversation = Some("conv-a".into());
        session.body.transcript = Some(transcript.to_string_lossy().into_owned());
        session.body.run = Some(RunId::new("acme/widgets", 2056, 1).unwrap());
        let id = session.body.id;
        store.apply(&record, daemon.me).unwrap();
        id
    }

    async fn post(daemon: &Daemon, id: SessionId, action: &str) -> Reply {
        daemon
            .call("POST", &format!("/api/sessions/{id}/{action}"), None)
            .await
    }

    async fn refused(daemon: &Daemon, id: SessionId) {
        let before = session_record(daemon, id);
        let reply = post(daemon, id, "unsettle").await;
        assert_eq!(reply.status, 409, "{}", reply.body);
        assert_eq!(
            reply.json(),
            serde_json::json!({"error": "This is a factory session. It resumes through its run."})
        );
        let reply = post(daemon, id, "forget").await;
        assert_eq!(reply.status, 409, "{}", reply.body);
        assert_eq!(
            reply.json(),
            serde_json::json!({"error": "This is a factory session."})
        );
        assert_eq!(session_record(daemon, id), before);
    }

    #[tokio::test]
    async fn an_ended_build_session_is_neither_resumed_nor_forgotten_and_answers_409() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "built").await;
        let id = built(&daemon, workspace, SessionState::Finished);

        refused(&daemon, id).await;
    }

    #[tokio::test]
    async fn a_build_session_in_any_state_answers_409() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "working").await;
        for state in [
            SessionState::Working,
            SessionState::Idle,
            SessionState::Failed,
        ] {
            let id = built(&daemon, workspace, state);
            refused(&daemon, id).await;
        }
    }

    #[tokio::test]
    async fn an_ended_build_session_whose_workspace_was_archived_answers_409() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "archived").await;
        let reply = daemon
            .call(
                "POST",
                &format!("/api/workspaces/{workspace}/archive"),
                None,
            )
            .await;
        assert_eq!(reply.status, 204, "{}", reply.body);
        let id = built(&daemon, workspace, SessionState::Finished);

        refused(&daemon, id).await;
    }
}

mod known_effort {
    use super::*;

    const PRINTS: &str = "- print_args\n- hook: {event: Stop}\n- wait_input\n";

    #[tokio::test]
    async fn a_start_sending_an_effort_outside_the_list_is_422_naming_the_field_and_the_list() {
        let daemon = Daemon::new(PRINTS).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "unknown").await;
        let sessions = format!("/api/workspaces/{workspace}/sessions");
        for effort in ["hihg", "High", "ultra"] {
            let reply = daemon
                .call(
                    "POST",
                    &sessions,
                    Some(serde_json::json!({"model": MODEL, "effort": effort})),
                )
                .await;
            assert_eq!(reply.status, 422, "{effort}: {}", reply.body);
            assert_eq!(reply.json()["field"], "effort", "{}", reply.body);
            assert_eq!(
                reply.json()["error"],
                "an effort is one of low, medium, high, xhigh or max",
                "{}",
                reply.body
            );
        }
    }

    #[tokio::test]
    async fn a_start_sending_each_listed_effort_is_taken() {
        let daemon = Daemon::new(PRINTS).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "known").await;
        let sessions = format!("/api/workspaces/{workspace}/sessions");
        for effort in foundry_proto::settings::EFFORTS {
            let reply = daemon
                .call(
                    "POST",
                    &sessions,
                    Some(serde_json::json!({"model": MODEL, "effort": effort})),
                )
                .await;
            assert_eq!(reply.status, 201, "{effort}: {}", reply.body);
        }
    }
}

mod start_choice {
    use super::*;

    const PRINTS: &str = "- print_args\n- hook: {event: Stop}\n- wait_input\n";

    async fn args_of(daemon: &Daemon, session: SessionId) -> Vec<String> {
        let terminal = daemon
            .until_session(session, SessionState::Idle)
            .await
            .terminal;
        let screen = daemon.terminals.tail(terminal, 1 << 16).await.unwrap();
        screen
            .lines()
            .filter_map(|line| line.trim_end().strip_prefix("ARG="))
            .map(str::to_owned)
            .collect()
    }

    fn after(args: &[String], flag: &str) -> Option<String> {
        let at = args.iter().position(|a| a == flag)?;
        args.get(at + 1).cloned()
    }

    #[tokio::test]
    async fn a_manual_start_takes_an_account_try_again_and_an_effort_and_passes_the_effort() {
        let daemon = Daemon::new(PRINTS).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "chosen").await;
        let sessions = format!("/api/workspaces/{workspace}/sessions");

        let reply = daemon
            .call(
                "POST",
                &sessions,
                Some(serde_json::json!({
                    "model": MODEL,
                    "account": "4c1f0e1a-0000-4000-8000-000000000004/a@example.com",
                    "try_again": true,
                    "effort": "high",
                })),
            )
            .await;
        assert_eq!(reply.status, 201, "{}", reply.body);
        let session: SessionId = serde_json::from_value(reply.json()["id"].clone()).unwrap();
        let args = args_of(&daemon, session).await;
        assert_eq!(
            after(&args, "--effort").as_deref(),
            Some("high"),
            "{args:?}"
        );
    }

    #[tokio::test]
    async fn a_manual_start_without_them_passes_no_effort() {
        let daemon = Daemon::new(PRINTS).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "plain").await;

        let reply = daemon
            .call(
                "POST",
                &format!("/api/workspaces/{workspace}/sessions"),
                Some(serde_json::json!({"model": MODEL})),
            )
            .await;
        assert_eq!(reply.status, 201, "{}", reply.body);
        let session: SessionId = serde_json::from_value(reply.json()["id"].clone()).unwrap();
        let args = args_of(&daemon, session).await;
        assert!(!args.iter().any(|a| a == "--effort"), "{args:?}");
    }

    #[tokio::test]
    async fn an_effort_that_is_not_one_word_or_a_try_again_that_is_not_a_bool_is_refused() {
        let daemon = Daemon::new(PRINTS).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "refused").await;
        let sessions = format!("/api/workspaces/{workspace}/sessions");
        for body in [
            serde_json::json!({"model": MODEL, "effort": ""}),
            serde_json::json!({"model": MODEL, "effort": "--dangerously-skip-permissions"}),
            serde_json::json!({"model": MODEL, "effort": "very high"}),
            serde_json::json!({"model": MODEL, "try_again": "yes"}),
            serde_json::json!({"model": MODEL, "account": 7}),
        ] {
            let reply = daemon.call("POST", &sessions, Some(body.clone())).await;
            assert_eq!(reply.status, 422, "{body}: {}", reply.body);
            assert!(reply.json()["error"].is_string(), "{}", reply.body);
        }
        let started = daemon
            .records()
            .into_iter()
            .filter(|r| matches!(r, AnyRecord::Session(s) if s.body.workspace == workspace))
            .count();
        assert_eq!(started, 0);
    }
}

mod gateway_url {
    use super::*;
    use crate::secrets::GATEWAY_URL;

    const URL: &str = "https://gw-unique.example.test/v1";
    const NOT_URL: &str = "the gateway URL must be an http or https URL with a host, on one line";
    const FROM_INSTALL: &str = "the gateway URL is set by FOUNDRY_GATEWAY_URL in this machine's service environment, so it cannot be cleared here";

    fn clear(name: &str) -> String {
        serde_json::json!({ "name": name }).to_string()
    }

    #[tokio::test]
    async fn a_gateway_url_stored_here_is_204_and_lands_in_the_store_and_in_no_answer() {
        let daemon = Daemon::without_install_url().await;
        for url in [URL, "http://10.0.0.7:8080", "HTTPS://Gw.Test/"] {
            let reply = daemon
                .settings(
                    &daemon.store_path("secrets"),
                    &secret(GATEWAY_URL, url),
                    false,
                )
                .await;
            assert_eq!(reply.status, 204, "{url}: {}", reply.body);
            assert_eq!(reply.body, "");
            assert_eq!(daemon.held(GATEWAY_URL).as_deref(), Some(url));
        }
    }

    #[tokio::test]
    async fn a_gateway_url_that_is_not_an_http_or_https_url_on_one_line_is_400_and_stores_nothing()
    {
        let daemon = Daemon::without_install_url().await;
        for url in [
            "ftp://gw.test",
            "gw.test",
            "http://",
            "https://",
            "http://gw test",
            "http:/gw.test",
            "file:///etc/passwd",
            "javascript:alert(1)",
        ] {
            let reply = daemon
                .settings(
                    &daemon.store_path("secrets"),
                    &secret(GATEWAY_URL, url),
                    false,
                )
                .await;
            assert_eq!(reply.status, 400, "{url}: {}", reply.body);
            assert_eq!(reply.json()["error"], NOT_URL, "{url}");
            assert_eq!(daemon.held(GATEWAY_URL), None, "{url}");
        }
        let reply = daemon
            .settings(
                &daemon.store_path("secrets"),
                &secret(GATEWAY_URL, "http://gw.test\nx"),
                false,
            )
            .await;
        assert_eq!(reply.status, 400, "{}", reply.body);
        assert_eq!(daemon.held(GATEWAY_URL), None);
    }

    #[tokio::test]
    async fn a_clear_with_no_install_url_is_204_and_empties_the_stored_url() {
        let daemon = Daemon::without_install_url().await;
        daemon.secrets.set(GATEWAY_URL, URL).unwrap();
        let reply = daemon
            .settings(
                &daemon.store_path("secrets/clear"),
                &clear(GATEWAY_URL),
                false,
            )
            .await;
        assert_eq!(reply.status, 204, "{}", reply.body);
        assert_eq!(reply.body, "");
        assert_eq!(daemon.held(GATEWAY_URL).as_deref().unwrap_or(""), "");
        let again = daemon
            .settings(
                &daemon.store_path("secrets/clear"),
                &clear(GATEWAY_URL),
                false,
            )
            .await;
        assert_eq!(again.status, 204, "{}", again.body);
    }

    #[tokio::test]
    async fn a_clear_while_the_install_url_is_set_is_409_and_leaves_the_store() {
        let daemon = Daemon::new(TURN).await;
        daemon.secrets.set(GATEWAY_URL, URL).unwrap();
        let reply = daemon
            .settings(
                &daemon.store_path("secrets/clear"),
                &clear(GATEWAY_URL),
                false,
            )
            .await;
        assert_eq!(reply.status, 409, "{}", reply.body);
        assert_eq!(reply.json()["error"], FROM_INSTALL);
        assert!(!reply.body.contains(URL), "{}", reply.body);
        assert_eq!(daemon.held(GATEWAY_URL).as_deref(), Some(URL));
    }

    #[tokio::test]
    async fn a_clear_of_any_other_name_or_a_bad_body_is_400_and_clears_nothing() {
        let daemon = Daemon::without_install_url().await;
        daemon.secrets.set("github:octocat", TOKEN).unwrap();
        for body in [
            clear("github:octocat"),
            clear("vims"),
            "not json".to_owned(),
            r#"{"name":"gateway-url","value":"x"}"#.to_owned(),
        ] {
            let reply = daemon
                .settings(&daemon.store_path("secrets/clear"), &body, false)
                .await;
            assert_eq!(reply.status, 400, "{body}: {}", reply.body);
        }
        assert_eq!(daemon.held("github:octocat").as_deref(), Some(TOKEN));
        assert!(daemon.held(GATEWAY).is_some());
    }

    #[tokio::test]
    async fn a_carried_clear_naming_another_machine_is_421() {
        let daemon = Daemon::without_install_url().await;
        daemon.secrets.set(GATEWAY_URL, URL).unwrap();
        let path = format!("/api/machines/{}/secrets/clear", MachineId::random());
        let reply = daemon.settings(&path, &clear(GATEWAY_URL), true).await;
        assert_eq!(reply.status, 421, "{}", reply.body);
        assert_eq!(daemon.held(GATEWAY_URL).as_deref(), Some(URL));
    }
}

mod clearing_gateway_keys {
    use super::*;
    use crate::gateway::Health;
    use crate::secrets::{GATEWAY_MANAGEMENT, GATEWAY_URL};

    const URL: &str = "https://gw-unique.example.test/v1";

    fn clear(name: &str) -> String {
        serde_json::json!({ "name": name }).to_string()
    }

    #[tokio::test]
    async fn a_clear_of_either_gateway_key_is_204_and_empties_it_while_the_install_url_is_set() {
        let daemon = Daemon::new(TURN).await;
        assert!(daemon.reader.install_set());
        daemon
            .secrets
            .set(GATEWAY_MANAGEMENT, "mgmt-unique-0123456789")
            .unwrap();
        assert_eq!(daemon.held(GATEWAY).map(|key| key.is_empty()), Some(false));
        for name in [GATEWAY, GATEWAY_MANAGEMENT] {
            let reply = daemon
                .settings(&daemon.store_path("secrets/clear"), &clear(name), false)
                .await;
            assert_eq!(reply.status, 204, "{name}: {}", reply.body);
            assert_eq!(reply.body, "");
            assert_eq!(daemon.held(name).as_deref(), Some(""), "{name}");
        }
    }

    #[tokio::test]
    async fn a_clear_of_a_gateway_key_that_is_not_set_is_204() {
        let daemon = Daemon::without_install_url().await;
        for name in [GATEWAY_MANAGEMENT, GATEWAY_MANAGEMENT, GATEWAY, GATEWAY] {
            let reply = daemon
                .settings(&daemon.store_path("secrets/clear"), &clear(name), false)
                .await;
            assert_eq!(reply.status, 204, "{name}: {}", reply.body);
            assert_eq!(daemon.held(name).as_deref().unwrap_or(""), "", "{name}");
        }
    }

    #[tokio::test]
    async fn the_install_url_still_refuses_a_gateway_url_clear_alone() {
        let daemon = Daemon::new(TURN).await;
        daemon.secrets.set(GATEWAY_URL, URL).unwrap();
        let reply = daemon
            .settings(
                &daemon.store_path("secrets/clear"),
                &clear(GATEWAY_URL),
                false,
            )
            .await;
        assert_eq!(reply.status, 409, "{}", reply.body);
        assert_eq!(daemon.held(GATEWAY_URL).as_deref(), Some(URL));
        let reply = daemon
            .settings(&daemon.store_path("secrets/clear"), &clear(GATEWAY), false)
            .await;
        assert_eq!(reply.status, 204, "{}", reply.body);
    }

    #[tokio::test]
    async fn a_management_key_cleared_here_is_dropped_by_the_reader_that_held_it() {
        let daemon = Daemon::new(TURN).await;
        daemon
            .secrets
            .set(GATEWAY_MANAGEMENT, "mgmt-held-0123456789")
            .unwrap();
        let reader = daemon.reader.clone();
        reader.read_once().await;
        assert!(
            !matches!(reader.health(), Some(Health::NotSet)),
            "{:?}",
            reader.health()
        );
        let reply = daemon
            .settings(
                &daemon.store_path("secrets/clear"),
                &clear(GATEWAY_MANAGEMENT),
                false,
            )
            .await;
        assert_eq!(reply.status, 204, "{}", reply.body);
        assert!(!reply.body.contains("mgmt-"), "{}", reply.body);
        reader.read_once().await;
        assert!(
            matches!(reader.health(), Some(Health::NotSet)),
            "{:?}",
            reader.health()
        );
    }

    #[tokio::test]
    async fn a_clear_of_any_other_name_is_still_400() {
        let daemon = Daemon::new(TURN).await;
        daemon
            .secrets
            .set("vims", "vims-unique-0123456789")
            .unwrap();
        for name in ["vims", "github:octocat", "gateway-other"] {
            let reply = daemon
                .settings(&daemon.store_path("secrets/clear"), &clear(name), false)
                .await;
            assert_eq!(reply.status, 400, "{name}: {}", reply.body);
            assert_eq!(
                reply.json()["error"],
                "only gateway, gateway-management and gateway-url can be cleared",
                "{name}"
            );
        }
        assert_eq!(
            daemon.held("vims").as_deref(),
            Some("vims-unique-0123456789")
        );
    }

    #[tokio::test]
    async fn a_body_it_cannot_read_is_told_the_three_names() {
        let daemon = Daemon::new(TURN).await;
        let reply = daemon
            .settings(
                &daemon.store_path("secrets/clear"),
                r#"{"name":"gateway","extra":1}"#,
                false,
            )
            .await;
        assert_eq!(reply.status, 400, "{}", reply.body);
        assert_eq!(
            reply.json()["error"],
            r#"the body must be exactly {"name": "<gateway, gateway-management or gateway-url>"}"#
        );
    }
}

mod login_underscore {
    use super::*;

    #[tokio::test]
    async fn a_default_login_with_an_underscore_whose_token_is_held_is_204_and_stored() {
        let daemon = Daemon::new(TURN).await;
        daemon.secrets.set("github:octo_acme", TOKEN).unwrap();
        let reply = daemon
            .settings(
                &daemon.store_path("github/default"),
                r#"{"login":"octo_acme"}"#,
                false,
            )
            .await;
        assert_eq!(reply.status, 204, "{}", reply.body);
        assert_eq!(daemon.held("github-default").as_deref(), Some("octo_acme"));
    }
}

mod create_on_a_pull_request {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    const VIEW: &str = "pr view 7 --repo o/r --json headRefName,isCrossRepository,state";

    struct Gh {
        dir: TempDir,
    }

    impl Gh {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let at = |name: &str| dir.path().join(name).display().to_string();
            let script = format!(
                "#!/bin/sh\necho \"$*\" >> '{calls}'\ncat '{out}' 2>/dev/null\ncat '{err}' >&2 2>/dev/null\nexit $(cat '{code}' 2>/dev/null || echo 0)\n",
                calls = at("calls"),
                out = at("out"),
                err = at("err"),
                code = at("code"),
            );
            let stub = dir.path().join("gh");
            std::fs::write(&stub, script).unwrap();
            std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
            Self { dir }
        }

        fn path(&self) -> PathBuf {
            self.dir.path().join("gh")
        }

        fn answers(&self, out: &str) {
            std::fs::write(self.dir.path().join("out"), out).unwrap();
        }

        fn fails(&self, code: i32, err: &str) {
            std::fs::write(self.dir.path().join("err"), err).unwrap();
            std::fs::write(self.dir.path().join("code"), code.to_string()).unwrap();
        }

        fn calls(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.path().join("calls"))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }
    }

    fn open(head: &str) -> String {
        serde_json::json!({"headRefName": head, "isCrossRepository": false, "state": "OPEN"})
            .to_string()
    }

    async fn daemon(gh: &Path) -> Daemon {
        Daemon::start_with(TURN, built("foundry-holder"), &[], false, Some(gh)).await
    }

    fn workspaces(daemon: &Daemon) -> usize {
        daemon
            .records()
            .iter()
            .filter(|r| matches!(r, AnyRecord::Workspace(_)))
            .count()
    }

    fn rev(dir: &Path, reference: &str) -> String {
        let out = Command::new("git")
            .args(["rev-parse", reference])
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    async fn on_github(daemon: &Daemon) -> (ProjectId, String) {
        let project = daemon.project();
        let seed = serde_json::json!({"project": project, "base": "main", "name": "seed"});
        let reply = daemon.call("POST", "/api/workspaces", Some(seed)).await;
        assert_eq!(reply.status, 201, "{}", reply.body);
        let root = daemon.remotes.path().join(project.to_string());
        let clone = daemon
            .workspaces
            .data_dir()
            .join("clones")
            .join(format!("{project}.git"));
        let rewrite = format!("url.{}.insteadOf", root.join("remote.git").display());
        git(&clone, &["config", &rewrite, "https://github.com/o/r"]);
        let mut store = daemon.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        for each in &mut settings.projects {
            if each.id == project {
                each.repo = "https://github.com/o/r".into();
            }
        }
        assert!(store.apply_settings(settings).unwrap());
        let src = root.join("src");
        git(&src, &["checkout", "-q", "-b", "feature"]);
        std::fs::write(src.join("feature.txt"), "work\n").unwrap();
        git(&src, &["add", "."]);
        git(&src, &["commit", "-q", "-m", "feature work"]);
        git(&src, &["push", "-q", "origin", "feature"]);
        (project, rev(&src, "HEAD"))
    }

    fn body(project: ProjectId, name: &str) -> serde_json::Value {
        serde_json::json!({"project": project, "name": name, "pr": 7})
    }

    #[tokio::test]
    async fn a_create_naming_an_open_pull_request_opens_on_its_head_branch_at_origins_tip() {
        let gh = Gh::new();
        gh.answers(&open("feature"));
        let daemon = daemon(&gh.path()).await;
        let (project, tip) = on_github(&daemon).await;
        let reply = daemon
            .call("POST", "/api/workspaces", Some(body(project, "review")))
            .await;
        assert_eq!(reply.status, 201, "{}", reply.body);
        assert!(
            gh.calls().iter().any(|call| call == VIEW),
            "{:?}",
            gh.calls()
        );
        let id: WorkspaceId = reply.id();
        let worktree = daemon.workspaces.worktree(id).await.unwrap();
        assert_eq!(rev(&worktree, "HEAD"), tip);
        let branch = Command::new("git")
            .args(["branch", "--show-current"])
            .current_dir(&worktree)
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&branch.stdout).trim(), "feature");
    }

    #[tokio::test]
    async fn a_create_without_a_pull_request_reads_nothing_from_github_and_branches_from_base() {
        let gh = Gh::new();
        gh.answers(&open("feature"));
        let daemon = daemon(&gh.path()).await;
        let (project, _) = on_github(&daemon).await;
        let plain = serde_json::json!({"project": project, "base": "main", "name": "plain"});
        let reply = daemon.call("POST", "/api/workspaces", Some(plain)).await;
        assert_eq!(reply.status, 201, "{}", reply.body);
        assert!(
            gh.calls().iter().all(|call| !call.starts_with("pr view")),
            "{:?}",
            gh.calls()
        );
    }

    #[tokio::test]
    async fn a_carried_create_naming_this_machine_and_a_pull_request_opens_on_its_branch() {
        let gh = Gh::new();
        gh.answers(&open("feature"));
        let daemon = daemon(&gh.path()).await;
        let (project, _) = on_github(&daemon).await;
        let mut sent = body(project, "far");
        sent["machine"] = serde_json::json!(daemon.me);
        let reply = carried(&daemon, "/api/workspaces", Some(sent)).await;
        assert_eq!(reply.status, 201, "{}", reply.body);
        assert!(
            gh.calls().iter().any(|call| call == VIEW),
            "{:?}",
            gh.calls()
        );
    }

    #[tokio::test]
    async fn a_create_naming_this_machine_and_a_pull_request_opens_on_its_branch() {
        let gh = Gh::new();
        gh.answers(&open("feature"));
        let daemon = daemon(&gh.path()).await;
        let (project, _) = on_github(&daemon).await;
        let mut sent = body(project, "named");
        sent["machine"] = serde_json::json!(daemon.me);
        let reply = daemon.call("POST", "/api/workspaces", Some(sent)).await;
        assert_eq!(reply.status, 201, "{}", reply.body);
    }

    #[tokio::test]
    async fn a_pull_request_branch_held_by_another_workspace_is_409() {
        let gh = Gh::new();
        gh.answers(&open("feature"));
        let daemon = daemon(&gh.path()).await;
        let (project, _) = on_github(&daemon).await;
        let first = daemon
            .call("POST", "/api/workspaces", Some(body(project, "one")))
            .await;
        assert_eq!(first.status, 201, "{}", first.body);
        let made = workspaces(&daemon);
        let second = daemon
            .call("POST", "/api/workspaces", Some(body(project, "two")))
            .await;
        assert_eq!(second.status, 409, "{}", second.body);
        assert_eq!(workspaces(&daemon), made);
    }

    #[tokio::test]
    async fn a_pull_request_with_choose_or_vims_is_422_on_the_machine_field() {
        let gh = Gh::new();
        gh.answers(&open("feature"));
        let daemon = daemon(&gh.path()).await;
        let project = daemon.project();
        for machine in ["choose", "vims"] {
            let mut sent = body(project, "picked");
            sent["machine"] = serde_json::json!(machine);
            let reply = daemon.call("POST", "/api/workspaces", Some(sent)).await;
            assert_eq!(reply.status, 422, "{machine}: {}", reply.body);
            let json = reply.json();
            assert_eq!(json["field"], "machine", "{machine}: {}", reply.body);
            assert!(
                reply.body.contains(
                    "a create that names a pull request picks this machine or a named one"
                ),
                "{machine}: {}",
                reply.body
            );
        }
        assert_eq!(workspaces(&daemon), 0);
        assert!(gh.calls().is_empty(), "{:?}", gh.calls());
    }

    #[tokio::test]
    async fn a_pull_request_on_a_repo_not_on_github_is_422_and_makes_nothing() {
        let gh = Gh::new();
        gh.answers(&open("feature"));
        let daemon = daemon(&gh.path()).await;
        let project = daemon.project();
        let reply = daemon
            .call("POST", "/api/workspaces", Some(body(project, "local")))
            .await;
        assert_eq!(reply.status, 422, "{}", reply.body);
        assert!(reply.body.contains("#7"), "{}", reply.body);
        assert_eq!(workspaces(&daemon), 0);
        assert!(gh.calls().is_empty(), "{:?}", gh.calls());
    }

    async fn refused(gh: &Gh) -> (Reply, usize, usize) {
        let daemon = daemon(&gh.path()).await;
        let (project, _) = on_github(&daemon).await;
        let before = workspaces(&daemon);
        let reply = daemon
            .call("POST", "/api/workspaces", Some(body(project, "refused")))
            .await;
        let after = workspaces(&daemon);
        (reply, before, after)
    }

    #[tokio::test]
    async fn a_pull_request_github_does_not_have_is_422_naming_it() {
        let gh = Gh::new();
        gh.fails(
            1,
            "GraphQL: Could not resolve to a PullRequest with the number of 7. (repository.pullRequest)\n",
        );
        let (reply, before, after) = refused(&gh).await;
        assert_eq!(reply.status, 422, "{}", reply.body);
        assert!(reply.body.contains("#7"), "{}", reply.body);
        assert_eq!(before, after);
    }

    #[tokio::test]
    async fn a_pull_request_from_a_fork_is_422_naming_it() {
        let gh = Gh::new();
        gh.answers(
            &serde_json::json!({"headRefName": "feature", "isCrossRepository": true, "state": "OPEN"})
                .to_string(),
        );
        let (reply, before, after) = refused(&gh).await;
        assert_eq!(reply.status, 422, "{}", reply.body);
        assert!(reply.body.contains("#7"), "{}", reply.body);
        assert!(reply.body.contains("fork"), "{}", reply.body);
        assert_eq!(before, after);
    }

    #[tokio::test]
    async fn a_merged_or_closed_pull_request_is_422_saying_which() {
        for (state, word) in [("MERGED", "merged"), ("CLOSED", "closed")] {
            let gh = Gh::new();
            gh.answers(
                &serde_json::json!({"headRefName": "feature", "isCrossRepository": false, "state": state})
                    .to_string(),
            );
            let (reply, before, after) = refused(&gh).await;
            assert_eq!(reply.status, 422, "{state}: {}", reply.body);
            assert!(reply.body.contains("#7"), "{state}: {}", reply.body);
            assert!(reply.body.contains(word), "{state}: {}", reply.body);
            assert_eq!(before, after);
        }
    }

    #[tokio::test]
    async fn a_signed_out_gh_is_502_and_makes_nothing() {
        let gh = Gh::new();
        gh.fails(
            4,
            "To get started with GitHub CLI, please run:  gh auth login\n",
        );
        let (reply, before, after) = refused(&gh).await;
        assert_eq!(reply.status, 502, "{}", reply.body);
        assert!(
            reply.body.contains("could not be read from GitHub"),
            "{}",
            reply.body
        );
        assert!(reply.body.contains("#7"), "{}", reply.body);
        assert_eq!(before, after);
    }

    #[tokio::test]
    async fn a_missing_gh_is_502_and_makes_nothing() {
        let gh = Gh::new();
        let absent = gh.dir.path().join("absent");
        let daemon = daemon(&absent).await;
        let (project, _) = on_github(&daemon).await;
        let before = workspaces(&daemon);
        let reply = daemon
            .call("POST", "/api/workspaces", Some(body(project, "unread")))
            .await;
        assert_eq!(reply.status, 502, "{}", reply.body);
        assert!(
            reply.body.contains("could not be read from GitHub"),
            "{}",
            reply.body
        );
        assert_eq!(workspaces(&daemon), before);
    }

    #[tokio::test]
    async fn output_gh_cannot_be_read_as_a_pull_request_is_502() {
        let gh = Gh::new();
        gh.answers("not json");
        let (reply, before, after) = refused(&gh).await;
        assert_eq!(reply.status, 502, "{}", reply.body);
        assert_eq!(before, after);
    }

    fn clone_of(daemon: &Daemon, project: ProjectId) -> PathBuf {
        daemon
            .workspaces
            .data_dir()
            .join("clones")
            .join(format!("{project}.git"))
    }

    fn commit_on(clone: &Path, parent: &str, message: &str) -> String {
        let tree = rev(clone, &format!("{parent}^{{tree}}"));
        let made = Command::new("git")
            .args(["commit-tree", &tree, "-p", parent, "-m", message])
            .current_dir(clone)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(
            made.status.success(),
            "{}",
            String::from_utf8_lossy(&made.stderr)
        );
        String::from_utf8_lossy(&made.stdout).trim().to_owned()
    }

    #[tokio::test]
    async fn a_pull_request_branch_holding_commits_no_remote_has_is_409_naming_them() {
        let gh = Gh::new();
        gh.answers(&open("feature"));
        let daemon = daemon(&gh.path()).await;
        let (project, tip) = on_github(&daemon).await;
        let clone = clone_of(&daemon, project);
        git(&clone, &["fetch", "-q", "origin"]);
        let only = commit_on(&clone, &tip, "only on this machine");
        git(&clone, &["branch", "feature", &only]);
        let before = workspaces(&daemon);

        let reply = daemon
            .call("POST", "/api/workspaces", Some(body(project, "kept")))
            .await;

        assert_eq!(reply.status, 409, "{}", reply.body);
        assert!(reply.body.contains("#7"), "{}", reply.body);
        assert!(reply.body.contains("feature"), "{}", reply.body);
        assert!(reply.body.contains(&only[..7]), "{}", reply.body);
        assert_eq!(workspaces(&daemon), before);
        assert_eq!(rev(&clone, "refs/heads/feature"), only);
    }

    #[tokio::test]
    async fn a_pull_request_branch_already_here_with_every_commit_on_a_remote_opens() {
        let gh = Gh::new();
        gh.answers(&open("feature"));
        let daemon = daemon(&gh.path()).await;
        let (project, tip) = on_github(&daemon).await;
        let clone = clone_of(&daemon, project);
        git(&clone, &["fetch", "-q", "origin"]);
        git(&clone, &["branch", "feature", &tip]);

        let reply = daemon
            .call("POST", "/api/workspaces", Some(body(project, "again")))
            .await;

        assert_eq!(reply.status, 201, "{}", reply.body);
    }

    #[tokio::test]
    async fn a_commit_a_force_push_left_only_here_is_409_though_origin_was_last_read_holding_it() {
        let gh = Gh::new();
        gh.answers(&open("feature"));
        let daemon = daemon(&gh.path()).await;
        let (project, tip) = on_github(&daemon).await;
        let clone = clone_of(&daemon, project);
        git(&clone, &["fetch", "-q", "origin"]);
        let pushed = commit_on(&clone, &tip, "pushed, then force-pushed away");
        git(
            &clone,
            &["update-ref", "refs/remotes/origin/feature", &pushed],
        );
        git(&clone, &["branch", "feature", &pushed]);
        let before = workspaces(&daemon);

        let reply = daemon
            .call("POST", "/api/workspaces", Some(body(project, "rebased")))
            .await;

        assert_eq!(reply.status, 409, "{}", reply.body);
        assert!(reply.body.contains(&pushed[..7]), "{}", reply.body);
        assert_eq!(workspaces(&daemon), before);
        assert_eq!(rev(&clone, "refs/heads/feature"), pushed);
    }

    #[tokio::test]
    async fn a_pull_request_branch_held_by_a_workspace_with_new_commits_is_the_checked_out_409() {
        let gh = Gh::new();
        gh.answers(&open("feature"));
        let daemon = daemon(&gh.path()).await;
        let (project, _) = on_github(&daemon).await;
        let first = daemon
            .call("POST", "/api/workspaces", Some(body(project, "one")))
            .await;
        assert_eq!(first.status, 201, "{}", first.body);
        let worktree = daemon.workspaces.worktree(first.id()).await.unwrap();
        std::fs::write(worktree.join("more.txt"), "more\n").unwrap();
        git(&worktree, &["add", "more.txt"]);
        git(
            &worktree,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-q",
                "-m",
                "not pushed yet",
            ],
        );
        let made = workspaces(&daemon);

        let second = daemon
            .call("POST", "/api/workspaces", Some(body(project, "two")))
            .await;

        assert_eq!(second.status, 409, "{}", second.body);
        assert!(
            second
                .body
                .contains("branch feature is checked out in another workspace"),
            "{}",
            second.body
        );
        assert!(
            !second.body.contains("holds commits no remote has"),
            "{}",
            second.body
        );
        assert_eq!(workspaces(&daemon), made);
    }

    #[tokio::test]
    async fn a_branch_with_more_commits_only_here_than_ten_names_the_newest_ten_and_counts_the_rest()
     {
        let gh = Gh::new();
        gh.answers(&open("feature"));
        let daemon = daemon(&gh.path()).await;
        let (project, tip) = on_github(&daemon).await;
        let clone = clone_of(&daemon, project);
        git(&clone, &["fetch", "-q", "origin"]);
        let mut made = Vec::new();
        let mut parent = tip;
        for n in 0..12 {
            parent = commit_on(&clone, &parent, &format!("local work {n}"));
            made.push(parent.clone());
        }
        git(&clone, &["branch", "feature", &parent]);

        let reply = daemon
            .call("POST", "/api/workspaces", Some(body(project, "many")))
            .await;

        assert_eq!(reply.status, 409, "{}", reply.body);
        for listed in &made[2..] {
            assert!(reply.body.contains(&listed[..7]), "{}", reply.body);
        }
        for unlisted in &made[..2] {
            assert!(!reply.body.contains(&unlisted[..7]), "{}", reply.body);
        }
        assert!(reply.body.contains("and 2 more"), "{}", reply.body);
    }

    #[tokio::test]
    async fn a_create_naming_a_pull_request_fetches_origin_once() {
        let gh = Gh::new();
        gh.answers(&open("feature"));
        let daemon = daemon(&gh.path()).await;
        let (project, _) = on_github(&daemon).await;
        let before = daemon.workspaces.fetches_of(project);

        let reply = daemon
            .call("POST", "/api/workspaces", Some(body(project, "once")))
            .await;

        assert_eq!(reply.status, 201, "{}", reply.body);
        assert_eq!(daemon.workspaces.fetches_of(project), before + 1);
    }

    #[tokio::test]
    async fn a_create_naming_a_pull_request_needs_no_base() {
        let gh = Gh::new();
        gh.answers(&open("feature"));
        let daemon = daemon(&gh.path()).await;
        let (project, _) = on_github(&daemon).await;
        let sent = serde_json::json!({"project": project, "name": "baseless", "pr": 7});

        let reply = daemon.call("POST", "/api/workspaces", Some(sent)).await;

        assert_eq!(reply.status, 201, "{}", reply.body);
    }

    #[tokio::test]
    async fn a_create_naming_neither_a_base_nor_a_pull_request_is_422_on_the_base_field() {
        let gh = Gh::new();
        let daemon = daemon(&gh.path()).await;
        let project = daemon.project();
        let sent = serde_json::json!({"project": project, "name": "nowhere"});

        let reply = daemon.call("POST", "/api/workspaces", Some(sent)).await;

        assert_eq!(reply.status, 422, "{}", reply.body);
        assert_eq!(reply.json()["field"], "base", "{}", reply.body);
        assert_eq!(workspaces(&daemon), 0);
    }
    #[tokio::test]
    async fn a_create_naming_both_a_pull_request_and_a_base_is_422_on_the_base_field() {
        let gh = Gh::new();
        gh.answers(&open("feature"));
        let daemon = daemon(&gh.path()).await;
        let (project, _) = on_github(&daemon).await;
        let mut sent = body(project, "both");
        sent["base"] = serde_json::json!("release");
        let before = workspaces(&daemon);

        let reply = daemon.call("POST", "/api/workspaces", Some(sent)).await;

        assert_eq!(reply.status, 422, "{}", reply.body);
        assert_eq!(reply.json()["field"], "base", "{}", reply.body);
        assert!(reply.body.contains("#7"), "{}", reply.body);
        assert_eq!(workspaces(&daemon), before);
        assert!(gh.calls().is_empty(), "{:?}", gh.calls());
    }
}

mod machine_pause {
    use super::*;

    #[tokio::test]
    async fn a_task_started_on_a_paused_machine_by_name_still_starts() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        daemon.list_me("studio");
        daemon.limit(daemon.me, 4, 1.0);
        daemon.sample(daemon.me, 0, 0.1);
        {
            let mut store = daemon.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.paused.insert(daemon.me);
            assert!(store.apply_settings(settings).unwrap());
        }
        let body = serde_json::json!({"project": project, "base": "main", "name": "named", "machine": daemon.me});
        let reply = daemon.call("POST", "/api/workspaces", Some(body)).await;
        assert_eq!(reply.status, 201, "{}", reply.body);
        assert!(daemon.workspace_named("named").is_some());
    }
}

mod schedule_effort {
    use super::*;

    const PRINTS: &str = "- print_args\n- hook: {event: Stop}\n- wait_input\n";

    async fn args_of(daemon: &Daemon, session: SessionId) -> Vec<String> {
        let terminal = daemon
            .until_session(session, SessionState::Idle)
            .await
            .terminal;
        let screen = daemon.terminals.tail(terminal, 1 << 16).await.unwrap();
        screen
            .lines()
            .filter_map(|line| line.trim_end().strip_prefix("ARG="))
            .map(str::to_owned)
            .collect()
    }

    fn after(args: &[String], flag: &str) -> Option<String> {
        let at = args.iter().position(|a| a == flag)?;
        args.get(at + 1).cloned()
    }

    async fn placed_args(effort: Option<&str>, name: &str) -> Vec<String> {
        let daemon = Daemon::new(PRINTS).await;
        let project = daemon.project();
        daemon.list_me("studio");
        daemon.limit(daemon.me, 4, 1.0);
        daemon.sample(daemon.me, 1, 1.8);
        let mut body = choose(project, name);
        if let Some(effort) = effort {
            body["effort"] = serde_json::json!(effort);
        }
        let reply = daemon.call("POST", "/api/workspaces", Some(body)).await;
        assert_eq!(reply.status, 202, "{}", reply.body);

        daemon.sample(daemon.me, 1, 0.4);
        let started = tokio::time::Instant::now();
        let made = loop {
            if let Some(made) = daemon.workspace_named(name)
                && !daemon.sessions_in(made.id).is_empty()
            {
                break made;
            }
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "not placed within 10 seconds of a machine qualifying"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        let session = daemon.sessions_in(made.id)[0].id;
        args_of(&daemon, session).await
    }

    #[tokio::test]
    async fn an_any_machine_start_that_waits_launches_with_its_effort_once_placed() {
        let args = placed_args(Some("high"), "effortful").await;
        assert_eq!(
            after(&args, "--effort").as_deref(),
            Some("high"),
            "{args:?}"
        );
    }

    #[tokio::test]
    async fn an_any_machine_start_with_no_effort_launches_with_no_effort_flag() {
        let args = placed_args(None, "plain").await;
        assert!(!args.iter().any(|a| a == "--effort"), "{args:?}");
    }

    #[tokio::test]
    async fn an_any_machine_start_with_an_unknown_effort_is_refused_on_the_effort_field() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let mut body = choose(project, "unknown");
        body["effort"] = serde_json::json!("ultra");
        let reply = daemon.call("POST", "/api/workspaces", Some(body)).await;
        assert_eq!(reply.status, 422, "{}", reply.body);
        assert_eq!(reply.json()["field"], "effort", "{}", reply.body);
        assert!(daemon.workspace_named("unknown").is_none());
    }

    #[tokio::test]
    async fn a_create_on_a_named_machine_takes_no_effort() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let body = serde_json::json!({
            "project": project, "base": "main", "name": "named", "machine": daemon.me,
            "effort": "high",
        });
        let reply = daemon.call("POST", "/api/workspaces", Some(body)).await;
        assert_eq!(reply.status, 422, "{}", reply.body);
        assert!(daemon.workspace_named("named").is_none());
    }

    #[tokio::test]
    async fn a_vims_start_with_an_unknown_effort_is_refused_on_the_effort_field() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let body = serde_json::json!({
            "project": project, "base": "main", "name": "remote", "machine": "vims",
            "model": MODEL, "prompt": "Fix the login page.", "effort": "ultra",
        });
        let reply = daemon.call("POST", "/api/workspaces", Some(body)).await;
        assert_eq!(reply.status, 422, "{}", reply.body);
        let json: serde_json::Value = serde_json::from_str(&reply.body).unwrap();
        assert_eq!(json["field"], "effort", "{}", reply.body);
    }

    #[tokio::test]
    async fn a_vims_start_ignores_its_effort() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let body = serde_json::json!({
            "project": project, "base": "main", "name": "remote", "machine": "vims",
            "model": MODEL, "prompt": "Fix the login page.", "effort": "high",
        });
        let reply = daemon.call("POST", "/api/workspaces", Some(body)).await;
        assert_eq!(reply.status, 422, "{}", reply.body);
        assert!(
            reply
                .body
                .contains(crate::factory::vims::rules::NOT_ON_GITHUB),
            "{}",
            reply.body
        );
        assert!(!reply.body.contains("effort"), "{}", reply.body);
    }
}

mod factory_resume_by_comment {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn stopped(daemon: &Daemon, workspace: WorkspaceId, run: &str) -> SessionId {
        let transcript = daemon.data.path().join("conv-stopped.jsonl");
        std::fs::write(&transcript, "{}\n").unwrap();
        let mut store = daemon.store.lock().unwrap();
        let version = store.own_next_version().unwrap();
        let mut record = peer_session(daemon.me, version, SessionState::Finished);
        let AnyRecord::Session(session) = &mut record else {
            unreachable!()
        };
        let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        session.body.workspace = workspace;
        session.body.since = Some(u64::try_from(since.as_millis()).unwrap());
        session.body.conversation = Some("conv-stopped".into());
        session.body.transcript = Some(transcript.to_string_lossy().into_owned());
        session.body.run = Some(run.parse().unwrap());
        let id = session.body.id;
        store.apply(&record, daemon.me).unwrap();
        id
    }

    async fn resumed(comment: Option<u64>) -> (Daemon, serde_json::Value, SessionId) {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "stopped").await;
        daemon
            .secrets
            .set(
                &format!("{}{FACTORY_LOGIN}", crate::secrets::GITHUB_PREFIX),
                TOKEN,
            )
            .unwrap();
        let old = stopped(&daemon, workspace, "acme__widgets__2056__1");
        let mut body = serde_json::json!({
            "project": project,
            "login": FACTORY_LOGIN,
            "model": MODEL,
            "effort": "high",
            "message": { "line": "Try the other approach." },
            "run": "acme__widgets__2056__2",
        });
        if let Some(comment) = comment {
            body["comment"] = comment.into();
        }
        let reply = carried(
            &daemon,
            &format!("/api/sessions/{old}/factory/resume"),
            Some(body),
        )
        .await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        let answer = reply.json();
        let session = serde_json::from_value(answer["session"].clone()).unwrap();
        (daemon, answer, session)
    }

    fn mark(daemon: &Daemon, session: SessionId) -> std::path::PathBuf {
        daemon
            .data
            .path()
            .join("sessions")
            .join(session.to_string())
            .join("asked-by-comment")
    }

    #[tokio::test]
    async fn the_route_marks_the_session_with_the_comment_and_answers_with_it() {
        let (daemon, answer, session) = resumed(Some(31)).await;
        assert_eq!(answer["comment"], 31, "{answer}");
        assert_eq!(
            std::fs::read_to_string(mark(&daemon, session)).unwrap(),
            "31"
        );
    }

    async fn whether_started(daemon: &Daemon, old: SessionId, run: &str) -> serde_json::Value {
        let reply = carried(
            daemon,
            &format!("/api/sessions/{old}/factory/resumed"),
            Some(serde_json::json!({ "run": run })),
        )
        .await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        reply.json()
    }

    #[tokio::test]
    async fn asked_whether_a_resume_started_the_route_says_no_and_starts_nothing() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "stopped").await;
        let old = stopped(&daemon, workspace, "acme__widgets__2056__1");
        let answer = whether_started(&daemon, old, "acme__widgets__2056__2").await;
        assert_eq!(answer, serde_json::json!({ "started": false }));
        let sessions = daemon
            .store
            .lock()
            .unwrap()
            .sessions_of(daemon.me)
            .unwrap()
            .into_iter()
            .map(|record| record.body.id)
            .collect::<Vec<_>>();
        assert_eq!(sessions, [old]);
    }

    #[tokio::test]
    async fn asked_whether_a_resume_started_the_route_answers_as_the_start_did() {
        let (daemon, answer, session) = resumed(Some(31)).await;
        let old = daemon
            .store
            .lock()
            .unwrap()
            .session(session)
            .unwrap()
            .and_then(|record| record.body.resumed_from)
            .unwrap();
        let again = whether_started(&daemon, old, "acme__widgets__2056__2").await;
        assert_eq!(again, answer);
        assert_eq!(
            whether_started(&daemon, old, "acme__widgets__2056__3").await,
            serde_json::json!({ "started": false })
        );
    }

    #[tokio::test]
    async fn the_route_marks_nothing_for_a_resume_no_comment_asked_for() {
        let (daemon, answer, session) = resumed(None).await;
        assert!(answer.get("comment").is_none(), "{answer}");
        assert!(!mark(&daemon, session).exists());
    }
}

mod council_seat {
    use super::*;

    #[tokio::test]
    async fn a_gate_begin_where_a_seat_already_runs_starts_the_gate_session_and_never_answers_with_the_seat()
     {
        let daemon = Daemon::new("- hook: {event: Stop}\n- wait_input\n").await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "gate").await;
        let sessions = daemon.sessions.clone();
        let start = crate::sessions::factory::CouncilStart {
            provider: foundry_proto::factory::Provider::Claude,
            project,
            lens: foundry_proto::settings::CouncilLens::Correctness,
            label: "correctness".into(),
            model: MODEL.into(),
            effort: "high".into(),
        };
        let first = crate::factory::messages::Message {
            line: "Review the change.".into(),
            body: None,
        };
        let seat = daemon
            .workspaces
            .start_in(workspace, move |worktree| async move {
                Ok::<_, ApiError>(
                    sessions
                        .start_council_session(workspace, &worktree, start, first)
                        .await?,
                )
            })
            .await
            .unwrap_or_else(|e| panic!("{}", e.into_response().status()));
        daemon.until_session(seat, SessionState::Idle).await;

        let reply = carried(
            &daemon,
            &format!("/api/workspaces/{workspace}/factory/session"),
            Some(serde_json::json!({
                "project": project,
                "model": MODEL,
                "effort": "high",
                "message": { "line": "Read the gate brief" },
            })),
        )
        .await;

        assert_eq!(reply.status, 201, "{}", reply.body);
        let gate: SessionId = reply.id();
        assert_ne!(gate, seat);
        assert!(daemon.sessions.is_gate_session(gate));
        assert_eq!(daemon.sessions.seat_reads_refused(seat), 0);
        assert!(
            daemon
                .sessions
                .factory_sessions_but_seats(project)
                .contains(&gate)
        );
    }

    mod seat_turn_that_failed {
        use foundry_proto::settings::CouncilLens;

        use super::seat_name::seated;
        use super::*;
        use crate::api::council_review::{CouncilHost, FailedTurn, LiveCouncil, Unsent};
        use crate::api::session_job::Look;

        async fn looked_at(
            council: &LiveCouncil,
            seat: SessionId,
            turn: u64,
        ) -> Result<Look, FailedTurn> {
            let mut looked = council.look(seat, turn).await;
            for _ in 0..400 {
                if looked != Ok(Look::Running) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
                looked = council.look(seat, turn).await;
            }
            looked
        }

        #[tokio::test]
        async fn a_live_seat_cut_off_by_a_server_error_takes_a_message_and_answers_in_its_next_turn()
         {
            let daemon = Daemon::new(
                "- hook: {event: SessionStart}\n- wait_prompt\n\
                 - hook: {event: StopFailure, error: server_error, last_assistant_message: \"half\"}\n\
                 - wait_prompt\n- stop: {last_assistant_message: \"the answer\"}\n- wait_input\n",
            )
            .await;
            let seat = seated(&daemon, CouncilLens::Correctness).await;
            let council = LiveCouncil::new(daemon.workspaces.clone(), daemon.sessions.clone());
            assert_eq!(
                looked_at(&council, seat, 1).await,
                Err(FailedTurn("server_error".into()))
            );
            assert_eq!(council.look(seat, 2).await, Ok(Look::Running));

            let carry_on = crate::factory::messages::Message {
                line: "Carry on.".into(),
                body: None,
            };
            let mut sent = council.send(seat, carry_on.clone()).await;
            for _ in 0..400 {
                if sent != Err(Unsent::Busy) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
                sent = council.send(seat, carry_on.clone()).await;
            }

            assert_eq!(sent, Ok(()));
            assert_eq!(
                looked_at(&council, seat, 2).await,
                Ok(Look::Ended("the answer".into()))
            );
        }

        #[tokio::test]
        async fn the_live_council_says_why_a_seats_turn_failed() {
            let daemon = Daemon::new(
                "- hook: {event: StopFailure, error: server_error, last_assistant_message: \"half\"}\n- wait_input\n",
            )
            .await;
            let seat = seated(&daemon, CouncilLens::Correctness).await;
            let council = LiveCouncil::new(daemon.workspaces.clone(), daemon.sessions.clone());

            assert_eq!(
                looked_at(&council, seat, 1).await,
                Err(FailedTurn("server_error".into()))
            );
        }
    }

    mod seat_name {
        use foundry_proto::settings::CouncilLens;

        use super::*;
        use crate::api::council_review::{CouncilHost, LiveCouncil};
        use crate::test_log::Logged;

        pub(super) async fn seated(daemon: &Daemon, lens: CouncilLens) -> SessionId {
            labelled(daemon, lens, lens.as_str()).await
        }

        async fn labelled(daemon: &Daemon, lens: CouncilLens, label: &str) -> SessionId {
            let project = daemon.project();
            let workspace = daemon.create_workspace(project, "seat").await;
            let start = crate::sessions::factory::CouncilStart {
                project,
                lens,
                label: label.into(),
                model: MODEL.into(),
                effort: "high".into(),
                provider: foundry_proto::factory::Provider::Claude,
            };
            let first = crate::factory::messages::Message {
                line: "Review the change.".into(),
                body: None,
            };
            LiveCouncil::new(daemon.workspaces.clone(), daemon.sessions.clone())
                .start(workspace, start, first)
                .await
                .unwrap()
        }

        #[tokio::test]
        async fn a_seats_record_is_named_by_its_lens() {
            for (lens, name) in [
                (CouncilLens::Correctness, "correctness"),
                (CouncilLens::ShippingRisk, "shipping risk"),
                (CouncilLens::Intent, "intent"),
            ] {
                let daemon = Daemon::new("- wait_input\n").await;
                let seat = seated(&daemon, lens).await;
                assert_eq!(
                    session_record(&daemon, seat).body.name.as_deref(),
                    Some(name)
                );
            }
        }

        #[tokio::test]
        async fn a_seat_that_shares_its_lens_is_named_by_its_number_too() {
            let daemon = Daemon::new("- wait_input\n").await;
            let seat = labelled(&daemon, CouncilLens::ShippingRisk, "shipping_risk 2").await;
            assert_eq!(
                session_record(&daemon, seat).body.name.as_deref(),
                Some("shipping risk 2")
            );
        }

        #[tokio::test]
        async fn a_seat_whose_name_cannot_be_written_still_starts() {
            let daemon = Daemon::new("- wait_input\n").await;
            let logged = Logged::default();
            let _capture = logged.capture();
            rusqlite::Connection::open(daemon.data.path().join("store.sqlite"))
                .unwrap()
                .execute_batch(
                    "CREATE TRIGGER refuse_name BEFORE UPDATE ON records
                     WHEN new.record LIKE '%shipping risk%'
                     BEGIN SELECT RAISE(ABORT, 'no name'); END;",
                )
                .unwrap();
            let seat = seated(&daemon, CouncilLens::ShippingRisk).await;
            assert_eq!(session_record(&daemon, seat).body.name, None);
            assert!(daemon.sessions.is_factory(seat).is_some());
            let warnings = logged.warnings();
            assert!(
                warnings
                    .iter()
                    .any(|w| w.contains("a council seat could not be named")),
                "{warnings:?}"
            );
        }
    }
}

mod skill_placement {
    use foundry_proto::factory::{HubSkill, MachineHeld};

    use super::*;

    fn holding(skills: &[&str]) -> MachineHeld {
        MachineHeld {
            hub: Some(
                skills
                    .iter()
                    .map(|name| HubSkill {
                        name: (*name).to_owned(),
                        description: String::new(),
                        alias: None,
                    })
                    .collect(),
            ),
            ..MachineHeld::default()
        }
    }

    #[tokio::test]
    async fn a_choose_create_with_a_skill_prompt_waits_rather_than_go_to_a_machine_without_the_skill()
     {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        daemon.list_me("studio");
        let peer = daemon.add_machine();
        daemon.limit(daemon.me, 4, 1.0);
        daemon.sample(daemon.me, 0, 0.1);
        daemon.sample(peer, 0, 0.0);
        write_held_of(&daemon, peer, &holding(&["bold-ux-loop"]));
        let mut asked = choose(project, "looped");
        asked["prompt"] = serde_json::json!("/bold-ux-loop --rounds 25");

        let reply = daemon.call("POST", "/api/workspaces", Some(asked)).await;

        assert_eq!(reply.status, 202, "{}", reply.body);
        assert_eq!(
            reply.json()["reasons"],
            serde_json::json!(["studio: no bold-ux-loop skill", "peer: offline"])
        );
        assert!(daemon.workspace_named("looped").is_none());
    }
}

mod scheduled_start {
    use foundry_proto::away::TrailEvent;
    use foundry_proto::ids::ScheduleId;
    use foundry_proto::record::Origin;
    use foundry_proto::settings::OnLimit;
    use foundry_proto::units::EpochMs;

    use super::*;

    #[tokio::test]
    async fn a_start_with_an_origin_a_limit_and_an_action_stores_its_origin_on_the_session_record()
    {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "nightly").await;
        let origin = Origin::Scheduled {
            schedule: ScheduleId(uuid::Uuid::from_u128(7)),
            slot: EpochMs(1_766_400_000_000),
        };
        let reply = daemon
            .call(
                "POST",
                &format!("/api/workspaces/{workspace}/sessions"),
                Some(serde_json::json!({
                    "model": MODEL,
                    "prompt": "Tidy the backlog.",
                    "origin": origin,
                    "limit_minutes": 45,
                    "on_limit": "notify",
                })),
            )
            .await;
        assert_eq!(reply.status, 201, "{}", reply.body);
        let session: SessionId = reply.id();
        assert_eq!(session_record(&daemon, session).body.origin, Some(origin));
    }

    #[tokio::test]
    async fn a_scheduled_want_placed_on_this_machine_starts_its_session_with_its_origin_and_limit()
    {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        daemon.list_me("studio");
        daemon.limit(daemon.me, 4, 1.0);
        daemon.sample(daemon.me, 0, 0.1);
        let origin = Origin::Scheduled {
            schedule: ScheduleId(uuid::Uuid::from_u128(7)),
            slot: EpochMs(1_766_400_000_000),
        };
        daemon.placements.wait(
            crate::placement::Want {
                project,
                base: "main".into(),
                name: "nightly".into(),
                model: MODEL.into(),
                prompt: Some("Tidy the backlog.".into()),
                effort: None,
                origin: Some(origin),
                limit_minutes: Some(45),
                on_limit: Some(OnLimit::Notify),
            },
            Vec::new(),
        );

        let queued = tokio::time::Instant::now();
        let session = loop {
            if let Some(made) = daemon.workspace_named("nightly")
                && let Some(session) = daemon.sessions_in(made.id).pop()
            {
                break session;
            }
            assert!(
                queued.elapsed() < Duration::from_secs(10),
                "not placed within 10 seconds: {:?}",
                daemon.placements.list()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        assert_eq!(session.origin, Some(origin));

        let started = loop {
            let held = daemon
                .store
                .lock()
                .unwrap()
                .schedule_events_since(EpochMs(0))
                .unwrap();
            if let Some(started) = held.into_iter().find_map(|e| match e.body.event {
                TrailEvent::Started {
                    limit_minutes,
                    on_limit,
                    ..
                } => Some((limit_minutes, on_limit)),
                _ => None,
            }) {
                break started;
            }
            assert!(
                queued.elapsed() < Duration::from_secs(10),
                "no started within 10 seconds"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        assert_eq!(started, (45, OnLimit::Notify));
    }
}

mod clean_close_on_archive {
    use foundry_proto::away::{TrailEvent, TrailState};
    use foundry_proto::ids::ScheduleId;
    use foundry_proto::record::Origin;
    use foundry_proto::units::EpochMs;

    use super::*;
    use crate::sessions::STUCK_AFTER;

    const CRASH: &str = "
- sleep_ms: 500
- hook: {event: UserPromptSubmit}
- exit: 3
";

    const AT_WORK: &str = "
- sleep_ms: 500
- hook: {event: UserPromptSubmit}
- wait_input
";

    async fn start(
        daemon: &Daemon,
        workspace: WorkspaceId,
        origin: Option<Origin>,
    ) -> (SessionId, TerminalId) {
        let mut body = serde_json::json!({"model": MODEL, "prompt": "Tidy the backlog."});
        if let Some(origin) = origin {
            body["origin"] = serde_json::json!(origin);
            body["limit_minutes"] = 45.into();
            body["on_limit"] = "notify".into();
        }
        let reply = daemon
            .call(
                "POST",
                &format!("/api/workspaces/{workspace}/sessions"),
                Some(body),
            )
            .await;
        assert_eq!(reply.status, 201, "{}", reply.body);
        let session: SessionId = reply.id();
        (session, daemon.session_record(session).terminal)
    }

    async fn archive(daemon: &Daemon, workspace: WorkspaceId, force: bool) {
        let reply = daemon
            .call(
                "POST",
                &format!("/api/workspaces/{workspace}/archive"),
                Some(serde_json::json!({"force": force})),
            )
            .await;
        assert_eq!(reply.status, 204, "{}", reply.body);
        assert!(daemon.archived(workspace));
    }

    async fn close(daemon: &Daemon, terminal: TerminalId) {
        let reply = daemon
            .call("POST", &format!("/api/terminals/{terminal}/close"), None)
            .await;
        assert_eq!(reply.status, 204, "{}", reply.body);
        assert!(!daemon.running(terminal));
    }

    async fn until_ended(daemon: &Daemon, session: SessionId) -> SessionState {
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            let state = daemon.session_record(session).state;
            if state.is_ended() {
                return state;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "session {session} is {state:?}, never ended"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn trail_to_its_end(daemon: &Daemon) -> Vec<TrailEvent> {
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            let trail: Vec<TrailEvent> = daemon
                .store
                .lock()
                .unwrap()
                .schedule_events_since(EpochMs(0))
                .unwrap()
                .into_iter()
                .map(|event| event.body.event)
                .collect();
            if trail
                .iter()
                .any(|event| matches!(event, TrailEvent::Ended { .. }))
            {
                return trail;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the trail has no end: {trail:?}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn scheduled() -> Origin {
        Origin::Scheduled {
            schedule: ScheduleId(uuid::Uuid::from_u128(7)),
            slot: EpochMs(1_766_400_000_000),
        }
    }

    async fn assert_trail_ends_cleanly(daemon: &Daemon) {
        let trail = trail_to_its_end(daemon).await;
        assert!(
            !trail.iter().any(|event| matches!(
                event,
                TrailEvent::State {
                    to: TrailState::Failed,
                    ..
                }
            )),
            "{trail:?}"
        );
        let codes: Vec<Option<i32>> = trail
            .iter()
            .filter_map(|event| match event {
                TrailEvent::Ended { code, .. } => Some(*code),
                _ => None,
            })
            .collect();
        assert_eq!(codes, [Some(0)], "{trail:?}");
    }

    async fn until_stuck(daemon: &Daemon, session: SessionId) {
        daemon.until_session(session, SessionState::Working).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        tokio::time::pause();
        tokio::time::advance(STUCK_AFTER + Duration::from_secs(1)).await;
        let deadline = std::time::Instant::now() + WAIT;
        while daemon.session_record(session).state != SessionState::Stuck {
            assert!(
                std::time::Instant::now() < deadline,
                "session {session} never got stuck"
            );
            tokio::task::yield_now().await;
            std::thread::sleep(Duration::from_millis(1));
        }
        tokio::time::resume();
    }

    #[tokio::test]
    async fn an_archive_ends_an_idle_scheduled_session_as_finished_and_its_trail_never_failed() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "nightly").await;
        let (session, terminal) = start(&daemon, workspace, Some(scheduled())).await;
        daemon.until_session(session, SessionState::Idle).await;

        archive(&daemon, workspace, false).await;

        assert!(!daemon.running(terminal));
        assert_eq!(until_ended(&daemon, session).await, SessionState::Finished);
        assert_trail_ends_cleanly(&daemon).await;
    }

    #[tokio::test]
    async fn a_close_of_an_idle_manual_sessions_terminal_ends_it_as_finished() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "mine").await;
        let (session, terminal) = start(&daemon, workspace, None).await;
        daemon.until_session(session, SessionState::Idle).await;

        close(&daemon, terminal).await;

        assert_eq!(until_ended(&daemon, session).await, SessionState::Finished);
    }

    #[tokio::test]
    async fn a_close_of_a_working_manual_sessions_terminal_ends_it_as_finished() {
        let daemon = Daemon::new(AT_WORK).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "mine").await;
        let (session, terminal) = start(&daemon, workspace, None).await;
        daemon.until_session(session, SessionState::Working).await;

        close(&daemon, terminal).await;

        assert_eq!(until_ended(&daemon, session).await, SessionState::Finished);
    }

    #[tokio::test]
    async fn an_archive_ends_a_working_scheduled_session_as_finished_and_its_trail_never_failed() {
        let daemon = Daemon::new(AT_WORK).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "nightly").await;
        let (session, terminal) = start(&daemon, workspace, Some(scheduled())).await;
        daemon.until_session(session, SessionState::Working).await;

        archive(&daemon, workspace, false).await;

        assert!(!daemon.running(terminal));
        assert_eq!(until_ended(&daemon, session).await, SessionState::Finished);
        assert_trail_ends_cleanly(&daemon).await;
    }

    #[tokio::test]
    async fn an_archive_ends_a_stuck_session_as_finished() {
        let daemon = Daemon::new(AT_WORK).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "mine").await;
        let (session, _) = start(&daemon, workspace, None).await;
        until_stuck(&daemon, session).await;

        archive(&daemon, workspace, false).await;

        assert_eq!(until_ended(&daemon, session).await, SessionState::Finished);
    }

    #[tokio::test]
    async fn an_archive_ends_every_live_session_of_its_workspace_as_finished_and_no_other() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "mine").await;
        let elsewhere = daemon.create_workspace(project, "other").await;
        let (first, _) = start(&daemon, workspace, None).await;
        let (second, _) = start(&daemon, workspace, None).await;
        let (other, other_terminal) = start(&daemon, elsewhere, None).await;
        for session in [first, second, other] {
            daemon.until_session(session, SessionState::Idle).await;
        }

        archive(&daemon, workspace, false).await;

        assert_eq!(until_ended(&daemon, first).await, SessionState::Finished);
        assert_eq!(until_ended(&daemon, second).await, SessionState::Finished);
        assert!(daemon.running(other_terminal));
        assert_eq!(daemon.session_record(other).state, SessionState::Idle);
    }

    #[tokio::test]
    async fn a_factory_session_whose_terminal_is_closed_over_the_api_still_fails() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "build").await;
        let session = daemon.start_factory(project, workspace).await;
        let idle = daemon.until_session(session, SessionState::Idle).await;

        close(&daemon, idle.terminal).await;

        assert_eq!(until_ended(&daemon, session).await, SessionState::Failed);
    }

    #[tokio::test]
    async fn a_factory_session_archived_out_from_under_the_factory_still_fails() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "build").await;
        let session = daemon.start_factory(project, workspace).await;
        daemon.until_session(session, SessionState::Idle).await;

        archive(&daemon, workspace, true).await;

        assert_eq!(until_ended(&daemon, session).await, SessionState::Failed);
    }

    #[tokio::test]
    async fn a_session_whose_agent_crashed_stays_failed_when_its_workspace_is_archived() {
        let daemon = Daemon::new(CRASH).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "mine").await;
        let (session, _) = start(&daemon, workspace, None).await;
        assert_eq!(until_ended(&daemon, session).await, SessionState::Failed);

        archive(&daemon, workspace, false).await;

        assert_eq!(daemon.session_record(session).state, SessionState::Failed);
    }
}

mod notify_webhook {
    use super::*;

    const URL: &str = "https://hooks.example.test/unique-hook-mark";

    #[tokio::test]
    async fn the_secrets_route_stores_it_and_answers_with_no_body() {
        let daemon = Daemon::new(TURN).await;
        let reply = daemon
            .settings(
                &daemon.store_path("secrets"),
                &secret("notify-webhook", URL),
                false,
            )
            .await;
        assert_eq!((reply.status, reply.body.as_str()), (204, ""));
        assert_eq!(daemon.held("notify-webhook").as_deref(), Some(URL));
    }

    #[tokio::test]
    async fn a_value_that_is_no_web_url_is_400_with_no_part_of_it_and_stores_nothing() {
        let daemon = Daemon::new(TURN).await;
        for value in [
            "hooks.example.test/unique-hook-mark",
            "ftp://unique-hook-mark",
            TOKEN,
        ] {
            let reply = daemon
                .settings(
                    &daemon.store_path("secrets"),
                    &secret("notify-webhook", value),
                    false,
                )
                .await;
            assert_eq!(reply.status, 400, "{value}: {}", reply.body);
            assert_eq!(
                reply.json()["error"],
                "the notification webhook must be an http or https URL with a host, on one line",
                "{value}"
            );
            assert_eq!(daemon.held("notify-webhook"), None, "{value}");
        }
    }
}

mod machine_storage {
    use super::*;
    use crate::store::cleanups::Cleaned;
    use crate::store::{Measurement, NamedSize, WorkspaceSize};

    const GB: u64 = 1_000_000_000;

    fn measured(workspaces: Vec<WorkspaceSize>) -> Measurement {
        Measurement {
            at: 1_700_000_000,
            size: 1_000 * GB,
            free: 400 * GB,
            worktrees: 100 * GB,
            build_files: 200 * GB,
            clones: 50 * GB,
            foundry: 25 * GB,
            other: Some(225 * GB),
            unread: 3,
            workspaces,
            unclaimed: vec![NamedSize {
                name: "left-behind".into(),
                bytes: 7 * GB,
            }],
            outside: vec![NamedSize {
                name: ".cache".into(),
                bytes: 9 * GB,
            }],
        }
    }

    fn cleaned(name: &str) -> Cleaned {
        Cleaned {
            project: Some(ProjectId::random()),
            workspace: Some(WorkspaceId::random()),
            name: Some(name.into()),
            kind: "worktree",
            reason: "by_hand",
        }
    }

    async fn asked(daemon: &Daemon, call: &str, body: Option<serde_json::Value>) -> Reply {
        let me = daemon.me;
        daemon
            .call("POST", &format!("/api/machines/{me}/{call}"), body)
            .await
    }

    async fn answered(
        daemon: &Daemon,
        call: &str,
        body: Option<serde_json::Value>,
    ) -> serde_json::Value {
        let reply = asked(daemon, call, body).await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        reply.json()
    }

    fn ids(answer: &serde_json::Value) -> Vec<i64> {
        answer["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["id"].as_i64().unwrap())
            .collect()
    }

    #[tokio::test]
    async fn before_the_first_measurement_the_live_workspaces_are_answered_with_no_sizes() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let id = daemon.create_workspace(project, "fix-login").await;

        assert_eq!(
            answered(&daemon, "storage", None).await,
            serde_json::json!({
                "measured": null,
                "workspaces": [{
                    "id": id,
                    "project": project,
                    "name": "fix-login",
                    "worktree": null,
                    "build_files": null,
                    "reason": "Quiet",
                    "large": false,
                }],
                "unclaimed": [],
                "outside": [],
            })
        );
    }

    #[tokio::test]
    async fn the_newest_measurement_is_answered_with_each_live_workspaces_sizes() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let sized = daemon.create_workspace(project, "sized").await;
        let newer = daemon.create_workspace(project, "newer").await;
        daemon
            .store
            .lock()
            .unwrap()
            .keep_measurement(&measured(vec![
                WorkspaceSize {
                    id: sized,
                    worktree: 2 * GB,
                    build_files: 40 * GB,
                },
                WorkspaceSize {
                    id: WorkspaceId::random(),
                    worktree: GB,
                    build_files: GB,
                },
            ]))
            .unwrap();

        let answer = answered(&daemon, "storage", None).await;
        assert_eq!(
            answer["measured"],
            serde_json::json!({
                "at": 1_700_000_000,
                "size": 1_000 * GB,
                "free": 400 * GB,
                "worktrees": 100 * GB,
                "build_files": 200 * GB,
                "clones": 50 * GB,
                "foundry": 25 * GB,
                "other": 225 * GB,
                "unread": 3,
            })
        );
        assert_eq!(
            answer["unclaimed"],
            serde_json::json!([{ "name": "left-behind", "bytes": 7 * GB }])
        );
        assert_eq!(
            answer["outside"],
            serde_json::json!([{ "name": ".cache", "bytes": 9 * GB }])
        );
        let rows = answer["workspaces"].as_array().unwrap();
        assert_eq!(rows.len(), 2, "{answer}");
        let row = |id: WorkspaceId| {
            rows.iter()
                .find(|row| row["id"] == id.to_string())
                .unwrap_or_else(|| panic!("{id} is not in {answer}"))
        };
        assert_eq!(row(sized)["worktree"], 2 * GB);
        assert_eq!(row(sized)["build_files"], 40 * GB);
        assert_eq!(row(sized)["large"], false, "it is not in use");
        assert_eq!(row(newer)["worktree"], serde_json::Value::Null);
        assert_eq!(row(newer)["build_files"], serde_json::Value::Null);
    }

    #[tokio::test]
    async fn a_workspace_in_use_is_large_from_20_gb_of_build_files() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let id = daemon.create_workspace(project, "busy").await;
        let shell = daemon
            .call("POST", &format!("/api/workspaces/{id}/shells"), None)
            .await;
        assert_eq!(shell.status, 201, "{}", shell.body);
        for (build_files, large) in [(20 * GB - 1, false), (20 * GB, true)] {
            daemon
                .store
                .lock()
                .unwrap()
                .keep_measurement(&measured(vec![WorkspaceSize {
                    id,
                    worktree: 30 * GB,
                    build_files,
                }]))
                .unwrap();
            let answer = answered(&daemon, "storage", None).await;
            assert_eq!(answer["workspaces"][0]["reason"], "In use", "{answer}");
            assert_eq!(answer["workspaces"][0]["large"], large, "{build_files}");
        }
    }

    #[tokio::test]
    async fn a_factory_workspace_in_use_is_large_though_its_reason_is_the_factorys() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let id = daemon
            .workspaces
            .create_with(
                project,
                "built",
                crate::workspaces::Checkout::NewBranch {
                    base: "main".into(),
                    branch: None,
                },
                crate::workspaces::Setup::None,
                Some(crate::workspaces::FactoryTag {
                    project,
                    run: "o__r__1__1".into(),
                }),
            )
            .await
            .unwrap();
        daemon
            .store
            .lock()
            .unwrap()
            .keep_measurement(&measured(vec![WorkspaceSize {
                id,
                worktree: 30 * GB,
                build_files: 20 * GB,
            }]))
            .unwrap();
        let said = async || {
            let answer = answered(&daemon, "storage", None).await;
            let row = &answer["workspaces"][0];
            assert_eq!(
                row["reason"], "Factory workspace: the factory archives it",
                "{answer}"
            );
            row["large"].clone()
        };
        assert_eq!(said().await, false);

        let shell = daemon
            .call("POST", &format!("/api/workspaces/{id}/shells"), None)
            .await;
        assert_eq!(shell.status, 201, "{}", shell.body);

        assert_eq!(said().await, true);
    }

    #[tokio::test]
    async fn an_archived_workspace_is_not_answered() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let id = daemon.create_workspace(project, "gone").await;
        let reply = daemon
            .call(
                "POST",
                &format!("/api/workspaces/{id}/archive"),
                Some(serde_json::json!({ "force": true })),
            )
            .await;
        assert!(reply.status < 300, "{}", reply.body);
        daemon
            .store
            .lock()
            .unwrap()
            .keep_measurement(&measured(vec![WorkspaceSize {
                id,
                worktree: GB,
                build_files: GB,
            }]))
            .unwrap();
        assert_eq!(
            answered(&daemon, "storage", None).await["workspaces"],
            serde_json::json!([])
        );
    }

    #[tokio::test]
    async fn the_first_cleanups_answer_leads_with_a_failed_row_older_than_100_done_ones() {
        let daemon = Daemon::new(TURN).await;
        let now = crate::usage::unix_now();
        let stuck = cleaned("stuck");
        let folder = WorkspaceId::random();
        let failed = {
            let mut store = daemon.store.lock().unwrap();
            let failed = store.start_cleanup(folder, now - 9_000, &stuck).unwrap();
            store.fail_cleanup(failed, "Permission denied").unwrap();
            for n in 0..205 {
                let id = store
                    .start_cleanup(WorkspaceId::random(), now - 8_000 + n, &cleaned("done"))
                    .unwrap();
                store.measure_cleanup(id, 10).unwrap();
                store.finish_cleanup(id, now - 100).unwrap();
            }
            failed
        };

        for nothing in [
            None,
            Some(serde_json::json!({})),
            Some(serde_json::json!({ "before": null })),
        ] {
            let first = answered(&daemon, "cleanups", nothing).await;
            assert_eq!(
                first["rows"][0],
                serde_json::json!({
                    "id": failed,
                    "at": now - 9_000,
                    "ended": null,
                    "project": stuck.project,
                    "workspace": stuck.workspace,
                    "name": "stuck",
                    "kind": "worktree",
                    "reason": "by_hand",
                    "state": "failed",
                    "bytes": null,
                    "tries": 1,
                    "error": "Permission denied",
                })
            );
            let rows = ids(&first);
            assert_eq!(rows.len(), 101);
            assert_eq!(
                rows[1..],
                ((failed + 106)..=(failed + 205)).rev().collect::<Vec<_>>()
            );
            assert_eq!(first["freed"], 2_050);
            assert!(!first.to_string().contains(&folder.to_string()), "{first}");
        }

        let second = answered(
            &daemon,
            "cleanups",
            Some(serde_json::json!({ "before": failed + 106 })),
        )
        .await;
        assert_eq!(
            ids(&second),
            ((failed + 6)..=(failed + 105)).rev().collect::<Vec<_>>()
        );
        assert_eq!(keys_of(&second), ["rows"]);
        assert_eq!(second["rows"][0]["state"], "done");
        assert_eq!(second["rows"][0]["bytes"], 10);
        assert_eq!(second["rows"][0]["ended"], now - 100);

        let last = answered(
            &daemon,
            "cleanups",
            Some(serde_json::json!({ "before": failed + 6 })),
        )
        .await;
        assert_eq!(
            ids(&last),
            ((failed + 1)..=(failed + 5)).rev().collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn the_space_freed_counts_only_the_last_7_days() {
        let daemon = Daemon::new(TURN).await;
        let now = crate::usage::unix_now();
        {
            let mut store = daemon.store.lock().unwrap();
            for (ended, bytes) in [(now - 8 * 86_400, 1_000), (now - 6 * 86_400, 30)] {
                let id = store
                    .start_cleanup(WorkspaceId::random(), ended, &cleaned("done"))
                    .unwrap();
                store.measure_cleanup(id, bytes).unwrap();
                store.finish_cleanup(id, ended).unwrap();
            }
        }
        let answer = answered(&daemon, "cleanups", None).await;
        assert_eq!(answer["freed"], 30);
        assert_eq!(answer["rows"].as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_before_that_is_no_row_number_is_400() {
        let daemon = Daemon::new(TURN).await;
        for wrong in [
            serde_json::json!({ "before": "7" }),
            serde_json::json!({ "before": 1.5 }),
            serde_json::json!("7"),
        ] {
            let reply = asked(&daemon, "cleanups", Some(wrong.clone())).await;
            assert_eq!(reply.status, 400, "{wrong}: {}", reply.body);
            assert!(reply.json()["error"].is_string(), "{}", reply.body);
            assert_eq!(reply.json()["reason"], "bad_before", "{wrong}");
        }
    }

    #[tokio::test]
    async fn a_carried_call_naming_another_machine_is_404() {
        let daemon = Daemon::new(TURN).await;
        let stranger = MachineId::random();
        for call in ["storage", "cleanups"] {
            let reply = daemon
                .settings(&format!("/api/machines/{stranger}/{call}"), "", true)
                .await;
            assert_eq!(reply.status, 404, "{call}: {}", reply.body);
        }
    }
}

mod grok {
    use foundry_proto::factory::{IdentityKey, Provider};
    use serde_json::{Value, json};

    use super::*;

    const SHUT: &str = "This build cannot run Grok yet.";

    fn scheduled() -> Value {
        json!({
            "origin": {
                "kind": "scheduled",
                "schedule": foundry_proto::ids::ScheduleId::random(),
                "slot": 1_766_400_000_000_u64,
            },
            "limit_minutes": 30,
            "on_limit": "stop",
        })
    }

    async fn refused(more: Value) -> (u16, Value) {
        let daemon = Daemon::new(TURN).await;
        daemon.list_me("studio");
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "fix login").await;
        let mut body = json!({ "model": "grok-marker", "provider": "grok" });
        for (field, value) in more.as_object().unwrap() {
            body[field] = value.clone();
        }
        let reply = daemon
            .call(
                "POST",
                &format!("/api/workspaces/{workspace}/sessions"),
                Some(body),
            )
            .await;
        let snapshot = daemon.call("GET", "/api/state", None).await;
        assert!(!snapshot.body.contains("grok-marker"), "{}", snapshot.body);
        (reply.status, reply.json())
    }

    #[tokio::test]
    async fn a_start_that_names_no_account_is_refused_and_no_session_is_recorded() {
        for more in [json!({}), json!({ "effort": "high" })] {
            assert_eq!(
                refused(more).await,
                (
                    422,
                    json!({
                        "error": "A Grok session must name its account.",
                        "field": "account",
                    })
                )
            );
        }
    }

    #[tokio::test]
    async fn a_start_on_an_account_this_machine_does_not_hold_says_so() {
        let (status, said) = refused(json!({ "account": IdentityKey::new("grok", "work") })).await;
        assert_eq!(status, 503, "{said}");
        assert_eq!(
            said,
            json!({ "error": "No Grok account on studio.", "reason": "no_account" })
        );
    }

    #[tokio::test]
    async fn a_start_from_a_schedule_is_refused() {
        let mut more = scheduled();
        more["account"] = json!(IdentityKey::new("grok", "work"));
        assert_eq!(
            refused(more).await,
            (
                422,
                json!({
                    "error": "A Grok session cannot start from a schedule.",
                    "field": "origin",
                })
            )
        );
    }

    #[tokio::test]
    async fn a_build_on_it_is_still_refused() {
        let daemon = Daemon::new(TURN).await;
        daemon.list_me("studio");
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "fix login").await;
        let before = daemon.records();
        let build = json!({
            "project": project,
            "model": "grok-marker",
            "effort": "high",
            "message": { "line": "Read the brief" },
            "login": "octocat",
            "run": "octocat__spoon-knife__9__1",
            "provider": "grok",
        });
        let path = format!("/api/workspaces/{workspace}/factory/session");
        let reply = daemon.settings(&path, &build.to_string(), true).await;
        assert_eq!(reply.status, 422, "{}", reply.body);
        assert_eq!(reply.json()["error"], SHUT);
        assert_eq!(daemon.records(), before);
    }

    #[tokio::test]
    async fn a_sign_in_that_names_no_label_is_refused_and_makes_no_folder() {
        let daemon = Daemon::new(TURN).await;
        daemon.list_me("studio");
        let path = daemon.store_path("accounts/sign-in");
        let reply = daemon
            .settings(&path, r#"{"provider":"grok"}"#, false)
            .await;
        assert_eq!(reply.status, 400, "{}", reply.body);
        assert_ne!(reply.json()["error"], SHUT);
        assert!(!daemon.data.path().join("accounts").exists());
    }

    #[tokio::test]
    async fn a_remove_of_an_account_this_machine_does_not_hold_says_so() {
        let daemon = Daemon::new(TURN).await;
        daemon.list_me("studio");
        let account = foundry_proto::ids::AccountId::random();
        let path = daemon.store_path(&format!("accounts/{account}/remove"));
        let reply = daemon.settings(&path, "", false).await;
        assert_eq!(reply.status, 404, "{}", reply.body);
        assert_eq!(
            reply.json(),
            json!({ "error": format!("this machine holds no account {account}") })
        );
    }

    #[tokio::test]
    async fn a_resume_with_no_account_on_record_is_refused_and_nothing_is_changed() {
        let daemon = Daemon::new(TURN).await;
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "resumed").await;
        let transcript = daemon.data.path().join("conv-a.jsonl");
        std::fs::write(&transcript, "{}\n").unwrap();
        let id = {
            let mut store = daemon.store.lock().unwrap();
            let version = store.own_next_version().unwrap();
            let mut record = peer_session(daemon.me, version, SessionState::Finished);
            let AnyRecord::Session(session) = &mut record else {
                unreachable!()
            };
            session.body.provider = Provider::Grok;
            session.body.workspace = workspace;
            session.body.since = Some(
                std::time::UNIX_EPOCH
                    .elapsed()
                    .unwrap()
                    .as_millis()
                    .try_into()
                    .unwrap(),
            );
            session.body.conversation = Some("conv-a".into());
            session.body.transcript = Some(transcript.to_string_lossy().into_owned());
            let id = session.body.id;
            store.apply(&record, daemon.me).unwrap();
            id
        };
        let before = daemon.records();

        let reply = daemon
            .call("POST", &format!("/api/sessions/{id}/unsettle"), None)
            .await;

        assert_eq!(reply.status, 503, "{}", reply.body);
        assert_eq!(
            reply.json(),
            json!({
                "error": "this Grok session has no account on record, so it cannot be resumed.",
            })
        );
        assert_eq!(daemon.records(), before);
    }
}

mod antigravity {
    use serde_json::json;

    use super::*;

    async fn refused(more: serde_json::Value) -> (u16, String) {
        let daemon = Daemon::new(TURN).await;
        daemon.list_me("studio");
        let project = daemon.project();
        let workspace = daemon.create_workspace(project, "fix login").await;
        let mut body = json!({ "model": "gemini-marker", "provider": "antigravity" });
        for (field, value) in more.as_object().unwrap() {
            body[field] = value.clone();
        }
        let reply = daemon
            .call(
                "POST",
                &format!("/api/workspaces/{workspace}/sessions"),
                Some(body),
            )
            .await;
        let snapshot = daemon.call("GET", "/api/state", None).await;
        assert!(
            !snapshot.body.contains("gemini-marker"),
            "{}",
            snapshot.body
        );
        let said = reply.json()["error"].as_str().unwrap().to_owned();
        (reply.status, said)
    }

    #[tokio::test]
    async fn a_start_on_a_machine_that_is_not_signed_in_says_so_and_records_no_session() {
        assert_eq!(
            refused(json!({})).await,
            (503, "Antigravity is not signed in on studio.".to_owned())
        );
    }

    #[tokio::test]
    async fn a_start_that_names_an_effort_or_another_try_is_refused() {
        assert_eq!(
            refused(json!({ "effort": "high" })).await,
            (
                422,
                "An Antigravity session takes no effort: its model sets how much it thinks."
                    .to_owned()
            )
        );
        assert_eq!(
            refused(json!({ "try_again": true })).await,
            (
                422,
                "An Antigravity session takes no try_again: it has no other account to try."
                    .to_owned()
            )
        );
    }

    #[tokio::test]
    async fn a_start_from_a_schedule_is_refused() {
        let from_a_schedule = json!({
            "origin": {
                "kind": "scheduled",
                "schedule": foundry_proto::ids::ScheduleId::random(),
                "slot": 1_766_400_000_000_u64,
            },
            "limit_minutes": 30,
            "on_limit": "stop",
        });
        assert_eq!(
            refused(from_a_schedule).await,
            (
                422,
                "An Antigravity session takes no origin: a schedule cannot start it.".to_owned()
            )
        );
    }

    #[tokio::test]
    async fn a_sign_in_that_names_a_label_is_refused_and_makes_no_folder() {
        let daemon = Daemon::new(TURN).await;
        daemon.list_me("studio");
        let path = daemon.store_path("accounts/sign-in");
        let body = r#"{"provider":"antigravity","label":"work"}"#;
        let reply = daemon.settings(&path, body, false).await;
        assert_eq!(reply.status, 400, "{}", reply.body);
        assert_eq!(
            reply.json()["error"],
            r#"the body must be exactly {"provider": "antigravity"}"#
        );
        assert!(!daemon.data.path().join("accounts").exists());
    }
}
