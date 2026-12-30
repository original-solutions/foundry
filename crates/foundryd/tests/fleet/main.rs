//! The fleet harness: several daemons in one process with links a test can cut and heal.
//!
//! Each daemon is a store and its [`Peers`]. Links are in-memory channels that pass through
//! the harness, so a test can cut a machine off and heal it, and run with tokio's paused clock
//! to simulate hours in milliseconds.

mod accounts;
mod antigravity;
mod call;
mod coordinator;
mod factory;
mod github_sign_in;
mod grok;
mod inert_api;
mod join;
mod machine_settings;
mod relay;
mod schedule;
mod skills;
mod sync;
#[path = "../../src/test_env.rs"]
mod test_env;
mod test_holders;
mod update;
mod vims_manual;

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use foundry_proto::hex::Hex;
use foundry_proto::ids::{MachineId, ProjectId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::record::{AnyRecord, MachineSample, Record, Session, Terminal, Workspace};
use foundry_proto::settings::{Machine, SharedSettings};
use foundry_proto::state::{SessionState, TerminalState};
use foundry_proto::units::Bytes;
use foundryd::coordinator::Coordinator;
use foundryd::store::{Applied, Store};
use foundryd::sync::{Conn, Dialer, Peers};
use futures::future::BoxFuture;
use tempfile::TempDir;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;

/// One machine's daemon: its store and its peer links, running until it is dropped.
pub struct Daemon {
    pub id: MachineId,
    pub store: Arc<Mutex<Store>>,
    pub peers: Peers,
    pub db: PathBuf,
    /// The coordinator its links hand settings and edits to, once [`Daemon::coordinate`] ran.
    pub coordinator: Option<Arc<Coordinator>>,
    run: JoinHandle<()>,
    _dir: TempDir,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.run.abort();
    }
}

impl Daemon {
    /// Starts a daemon for machine `id` holding `settings`, dialing its peers with `dialer`.
    pub fn start(id: MachineId, settings: &SharedSettings, dialer: Arc<dyn Dialer>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("foundry.db");
        let mut store = Store::open(&db).unwrap();
        assert!(store.apply_settings(settings.clone()).unwrap());
        let store = Arc::new(Mutex::new(store));
        let peers = Peers::new(id, store.clone(), dialer);
        let running = peers.clone();
        let run = tokio::spawn(async move { running.run().await });
        Self {
            id,
            store,
            peers,
            db,
            coordinator: None,
            run,
            _dir: dir,
        }
    }

    /// Stops this daemon and starts it again on the same database, dialing with `dialer`, with
    /// a new coordinator when it had one. A task the stopped daemon left running goes on with a
    /// scratch store, so it writes nothing the restarted daemon reads, as a stopped process
    /// writes nothing. Its links must already be closed: [`Fleet::restart`] cuts them.
    fn restart(&mut self, dialer: Arc<dyn Dialer>) {
        self.run.abort();
        let scratch = Store::open(self._dir.path().join("stopped.db")).unwrap();
        drop(std::mem::replace(&mut *lock(&self.store), scratch));
        self.store = Arc::new(Mutex::new(Store::open(&self.db).unwrap()));
        self.peers = Peers::new(self.id, self.store.clone(), dialer);
        let running = self.peers.clone();
        self.run = tokio::spawn(async move { running.run().await });
        if self.coordinator.is_some() {
            self.coordinate();
        }
    }

    /// Gives this daemon a coordinator and returns it. Call it before the test first awaits,
    /// so no link opens without one.
    pub fn coordinate(&mut self) -> Arc<Coordinator> {
        let coordinator = Arc::new(Coordinator::new(
            self.id,
            self.store.clone(),
            self.peers.clone(),
        ));
        self.peers.coordinate(coordinator.clone());
        self.coordinator = Some(coordinator.clone());
        coordinator
    }

    /// Its coordinator; panics if [`Daemon::coordinate`] has not run.
    pub fn coordinator(&self) -> Arc<Coordinator> {
        self.coordinator
            .clone()
            .expect("a daemon with a coordinator")
    }

    /// The shared settings this daemon holds.
    pub fn settings(&self) -> SharedSettings {
        lock(&self.store).settings().unwrap()
    }

    /// Writes one of this machine's own records under its next version and returns it.
    pub fn write(&self, make: impl FnOnce(MachineId, u64) -> AnyRecord) -> AnyRecord {
        let mut store = lock(&self.store);
        let version = store.own_next_version().unwrap();
        let record = make(self.id, version);
        assert_eq!(store.apply(&record, self.id).unwrap(), Applied::Stored);
        record
    }

    /// Replaces the shared settings this daemon holds.
    pub fn set_settings(&self, settings: SharedSettings) {
        assert!(lock(&self.store).apply_settings(settings).unwrap());
    }

    /// Every record held, from every owner.
    fn all(&self) -> Vec<AnyRecord> {
        let store = lock(&self.store);
        let owners: Vec<MachineId> = store.versions().unwrap().into_keys().collect();
        owners
            .into_iter()
            .flat_map(|owner| store.since(owner, 0).unwrap())
            .collect()
    }

    /// Every record held, as JSON, in a stable order.
    pub fn dump(&self) -> Vec<String> {
        let mut records: Vec<String> = self
            .all()
            .iter()
            .map(|record| serde_json::to_string(record).unwrap())
            .collect();
        records.sort();
        records
    }

    /// The first record held that `find` accepts.
    pub fn held(&self, find: impl Fn(&AnyRecord) -> bool) -> Option<AnyRecord> {
        self.all().into_iter().find(|record| find(record))
    }
}

/// Settings listing `ids`, each named `machine-<i>` with its own address.
pub fn settings_for(ids: &[MachineId]) -> SharedSettings {
    SharedSettings {
        seq: 1,
        machines: ids
            .iter()
            .enumerate()
            .map(|(i, id)| Machine {
                id: *id,
                name: format!("machine-{i}"),
                address: format!("100.64.0.{}", i + 1),
                key: Hex::default(),
            })
            .collect(),
        priority: ids.to_vec(),
        ..SharedSettings::default()
    }
}

/// Machines linked through the harness.
pub struct Fleet {
    pub daemons: Vec<Daemon>,
    net: Arc<Net>,
}

impl Fleet {
    /// Starts `n` daemons that list each other as peers.
    pub fn start(n: usize) -> Self {
        Self::start_with(n, &[])
    }

    /// Starts `n` daemons whose machine list also names `extra` machines that run no daemon,
    /// so a test can speak for them over a raw link.
    pub fn start_with(n: usize, extra: &[MachineId]) -> Self {
        let ids: Vec<MachineId> = (0..n).map(|_| MachineId::random()).collect();
        let listed: Vec<MachineId> = ids.iter().chain(extra).copied().collect();
        let settings = settings_for(&listed);
        let net = Arc::new(Net::default());
        let daemons = ids
            .into_iter()
            .map(|id| {
                let dialer = NetDialer {
                    from: id,
                    net: net.clone(),
                };
                let daemon = Daemon::start(id, &settings, Arc::new(dialer));
                lock(&net.peers).insert(id, daemon.peers.clone());
                daemon
            })
            .collect();
        Self { daemons, net }
    }

    /// Starts `n` daemons that list each other as peers, each with a coordinator.
    pub fn start_coordinated(n: usize) -> Self {
        Self::start_coordinated_with(n, &[])
    }

    /// As [`Fleet::start_with`], each daemon with a coordinator.
    pub fn start_coordinated_with(n: usize, extra: &[MachineId]) -> Self {
        let mut fleet = Self::start_with(n, extra);
        for daemon in &mut fleet.daemons {
            daemon.coordinate();
        }
        fleet
    }

    /// Cuts every link to and from daemon `i`, and refuses new ones until it is healed.
    pub fn cut(&self, i: usize) {
        let id = self.daemons[i].id;
        self.net.cut.send_modify(|cut| {
            cut.insert(id);
        });
    }

    /// Lets daemon `i` link again.
    pub fn heal(&self, i: usize) {
        let id = self.daemons[i].id;
        self.net.cut.send_modify(|cut| {
            cut.remove(&id);
        });
    }

    pub fn pace(&self, bytes_a_second: u32) {
        self.net
            .pace
            .store(bytes_a_second, std::sync::atomic::Ordering::Relaxed);
    }

    /// Restarts daemon `i` ([`Daemon::restart`]): its links close, it starts again on the same
    /// store with nothing held in memory, and it links again.
    pub async fn restart(&mut self, i: usize) {
        self.cut(i);
        // Each passing link sees the cut and closes both its ends.
        tokio::time::sleep(Duration::from_millis(10)).await;
        let id = self.daemons[i].id;
        let dialer = NetDialer {
            from: id,
            net: self.net.clone(),
        };
        self.daemons[i].restart(Arc::new(dialer));
        lock(&self.net.peers).insert(id, self.daemons[i].peers.clone());
        self.heal(i);
    }

    /// True when every daemon holds the same records.
    pub fn converged(&self) -> bool {
        let first = self.daemons[0].dump();
        self.daemons.iter().all(|d| d.dump() == first)
    }
}

#[derive(Default)]
struct Net {
    peers: Mutex<BTreeMap<MachineId, Peers>>,
    cut: watch::Sender<BTreeSet<MachineId>>,
    held: watch::Sender<Vec<MachineId>>,
    pace: std::sync::atomic::AtomicU32,
}

impl Net {
    fn hold(self: &Arc<Self>, machines: impl IntoIterator<Item = MachineId>) -> Hold {
        let machines: Vec<MachineId> = machines.into_iter().collect();
        self.held.send_modify(|held| held.extend(&machines));
        Hold {
            net: self.clone(),
            machines,
        }
    }
}

#[must_use]
struct Hold {
    net: Arc<Net>,
    machines: Vec<MachineId>,
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.net.held.send_modify(|held| {
            for machine in &self.machines {
                if let Some(at) = held.iter().position(|id| id == machine) {
                    held.remove(at);
                }
            }
        });
    }
}

#[derive(Clone)]
struct NetDialer {
    from: MachineId,
    net: Arc<Net>,
}

impl Dialer for NetDialer {
    fn dial(&self, peer: &Machine) -> BoxFuture<'static, io::Result<Conn>> {
        let dialer = self.clone();
        let to = peer.id;
        let mut held = self.net.held.subscribe();
        Box::pin(async move {
            let ends = [dialer.from, to];
            let _ = held
                .wait_for(|held| !ends.iter().any(|id| held.contains(id)))
                .await;
            dialer.connect(to)
        })
    }
}

impl NetDialer {
    fn connect(&self, to: MachineId) -> io::Result<Conn> {
        let ends = [self.from, to];
        if self.net.cut.borrow().iter().any(|id| ends.contains(id)) {
            return Err(io::Error::other("the link is cut"));
        }
        let Some(target) = lock(&self.net.peers).get(&to).cloned() else {
            return Err(io::Error::other("no daemon at that machine"));
        };
        let (dialer_end, a) = Conn::pair();
        let (b, acceptor_end) = Conn::pair();
        tokio::spawn(forward(a, b, self.net.clone(), ends));
        tokio::spawn(async move { target.accept(acceptor_end).await });
        Ok(dialer_end)
    }
}

/// Passes messages both ways between `a` and `b` until either end closes or either machine
/// is cut off, then drops both, which closes the link at each daemon.
async fn forward(a: Conn, b: Conn, net: Arc<Net>, ends: [MachineId; 2]) {
    let mut cut = net.cut.subscribe();
    let is_cut = |cut: &BTreeSet<MachineId>| ends.iter().any(|id| cut.contains(id));
    tokio::select! {
        () = pass(a.recv, b.send, &net) => {}
        () = pass(b.recv, a.send, &net) => {}
        _ = async { cut.wait_for(is_cut).await.is_ok() } => {}
    }
}

async fn pass(mut from: mpsc::Receiver<String>, to: mpsc::Sender<String>, net: &Net) {
    while let Some(message) = from.recv().await {
        let pace = net.pace.load(std::sync::atomic::Ordering::Relaxed);
        if pace > 0 {
            let wire = message.len() as f64 / f64::from(pace);
            tokio::time::sleep(Duration::from_secs_f64(wire)).await;
        }
        if to.send(message).await.is_err() {
            return;
        }
    }
}

#[tokio::test]
async fn a_dial_waits_while_either_end_is_held_and_goes_on_when_a_panic_drops_the_hold() {
    let net = Arc::new(Net::default());
    let [a, b, c] = [(); 3].map(|()| MachineId::random());
    let dial = |from: MachineId, to: MachineId| {
        let peer = settings_for(&[to]).machines.remove(0);
        NetDialer {
            from,
            net: net.clone(),
        }
        .dial(&peer)
    };
    let hold = net.hold([a]);
    let mut to_held = dial(b, a);
    let mut from_held = dial(a, c);
    assert!(futures::poll!(&mut to_held).is_pending());
    assert!(futures::poll!(&mut from_held).is_pending());
    assert!(matches!(
        futures::poll!(dial(b, c)),
        std::task::Poll::Ready(Err(_))
    ));

    let holder = std::thread::spawn(move || {
        let _hold = hold;
        panic!("the holder fails while it holds a");
    });
    assert!(holder.join().is_err());
    for held in [&mut to_held, &mut from_held] {
        let std::task::Poll::Ready(Err(refused)) = futures::poll!(held) else {
            panic!("a dial goes on once its hold is dropped");
        };
        assert_eq!(refused.to_string(), "no daemon at that machine");
    }
}

/// Names the one test a child process of this test binary runs ([`run_child`]).
const CHILD: &str = "FOUNDRY_FLEET_CHILD_TEST";

/// How long a whole test may run in its child process.
const CHILD_WAIT: Duration = Duration::from_secs(300);

/// The test `name` of the module whose `module_path!()` is `module`, as this binary names it.
fn test_path(module: &str, name: &str) -> String {
    let module = module.split_once("::").map_or(module, |(_, rest)| rest);
    format!("{module}::{name}")
}

/// Whether this process is a child of this test binary started to run one test
/// ([`run_child`]).
pub fn in_child() -> bool {
    std::env::var_os(CHILD).is_some()
}

/// Runs `test` on the runtime `runtime` builds, when this process is the child process started
/// for the test `name` of `module` (its `module_path!()`), and answers whether it ran it.
pub fn ran_in_child<F, Fut>(
    module: &str,
    name: &str,
    mut runtime: tokio::runtime::Builder,
    test: F,
) -> bool
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = ()>,
{
    if std::env::var(CHILD).ok() != Some(test_path(module, name)) {
        return false;
    }
    let runtime = runtime.enable_all().build().unwrap();
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        runtime.block_on(test());
    }));
    // A pass on a blocking thread may wait on the runtime: dropping it would wait for ever.
    runtime.shutdown_timeout(Duration::from_secs(5));
    if let Err(panic) = ran {
        std::panic::resume_unwind(panic);
    }
    true
}

/// Runs the test `name` of `module` (its `module_path!()`) in a child process of this test
/// binary, which must pass within [`CHILD_WAIT`]. The child's `HOME` is `home` and its global git
/// config is `gitconfig`; it inherits no `GIT_CONFIG_SYSTEM`, `XDG_CONFIG_HOME` or GitHub token,
/// and `configure` sets what else it needs. This process's own environment is left as it is.
pub fn run_child(
    module: &str,
    name: &str,
    home: &Path,
    gitconfig: &Path,
    configure: impl FnOnce(&mut Command),
) {
    let full = test_path(module, name);
    let build = home.join(".claude/skills/factory-build");
    std::fs::create_dir_all(&build).unwrap();
    std::fs::write(
        build.join("SKILL.md"),
        "---\nname: factory-build\ndescription: builds an issue\n---\n",
    )
    .unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap());
    child
        .args([full.as_str(), "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD, &full)
        .env("HOME", home)
        .env("GIT_CONFIG_GLOBAL", gitconfig)
        .env_remove("GIT_CONFIG_SYSTEM")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure(&mut child);
    let out = wait_child(child.spawn().unwrap(), CHILD_WAIT);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && stdout.contains("1 passed"),
        "{full} failed in its child process ({:?})\n--- stdout\n{stdout}\n--- stderr\n{stderr}",
        out.status
    );
}

/// The output of `child`, which is killed once `limit` passes.
fn wait_child(mut child: std::process::Child, limit: Duration) -> std::process::Output {
    use std::io::Read as _;
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let out = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = stdout.read_to_end(&mut text);
        text
    });
    let err = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = stderr.read_to_end(&mut text);
        text
    });
    let end = std::time::Instant::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if std::time::Instant::now() > end {
            let _ = child.kill();
            break child.wait().unwrap();
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    std::process::Output {
        status,
        stdout: out.join().unwrap(),
        stderr: err.join().unwrap(),
    }
}

pub fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub const STEP_BOUND: Duration = Duration::from_secs(120);

/// Waits until `done` holds, checking every 100 ms, and returns how long that took. Fails if
/// it takes longer than `limit`.
pub async fn until(limit: Duration, what: &str, mut done: impl FnMut() -> bool) -> Duration {
    let start = Instant::now();
    loop {
        if done() {
            return start.elapsed();
        }
        assert!(
            start.elapsed() <= limit,
            "{what}: not done within {limit:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

pub fn workspace(id: WorkspaceId, deleted: bool) -> impl FnOnce(MachineId, u64) -> AnyRecord {
    move |owner, version| {
        AnyRecord::Workspace(Record {
            owner,
            version,
            deleted,
            body: Workspace {
                id,
                project: ProjectId(uuid::Uuid::from_u128(1)),
                name: "fix login".into(),
                branch: "fix-login".into(),
                base: "main".into(),
                setup: None,
            },
        })
    }
}

pub fn terminal(
    id: TerminalId,
    workspace: WorkspaceId,
) -> impl FnOnce(MachineId, u64) -> AnyRecord {
    move |owner, version| {
        AnyRecord::Terminal(Record {
            owner,
            version,
            deleted: false,
            body: Terminal {
                id,
                workspace,
                state: TerminalState::Running,
                exit_code: None,
            },
        })
    }
}

pub fn session(
    id: SessionId,
    workspace: WorkspaceId,
    terminal: TerminalId,
    state: SessionState,
) -> impl FnOnce(MachineId, u64) -> AnyRecord {
    move |owner, version| {
        AnyRecord::Session(Record {
            owner,
            version,
            deleted: false,
            body: Session {
                provider: foundry_proto::factory::Provider::Claude,
                id,
                workspace,
                terminal,
                model: "claude-opus-5-5".into(),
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
}

pub fn sample(sessions: u32) -> impl FnOnce(MachineId, u64) -> AnyRecord {
    move |owner, version| {
        AnyRecord::MachineSample(Record {
            owner,
            version,
            deleted: false,
            body: MachineSample {
                load_per_core: 0.5,
                free_memory: Bytes(1 << 30),
                free_data_volume: Bytes(1 << 35),
                sessions,
                ..MachineSample::fixture()
            },
        })
    }
}

/// The ids of one workspace with a terminal running a session.
#[derive(Clone, Copy)]
pub struct Ids {
    pub workspace: WorkspaceId,
    pub terminal: TerminalId,
    pub session: SessionId,
}

impl Ids {
    pub fn random() -> Self {
        Self {
            workspace: WorkspaceId::random(),
            terminal: TerminalId::random(),
            session: SessionId::random(),
        }
    }
}

/// Writes a workspace, its terminal, a session in `state` and a machine sample on `daemon`.
pub fn populate(daemon: &Daemon, ids: Ids, state: SessionState) {
    daemon.write(workspace(ids.workspace, false));
    daemon.write(terminal(ids.terminal, ids.workspace));
    daemon.write(session(ids.session, ids.workspace, ids.terminal, state));
    daemon.write(sample(1));
}

/// Everything every thread logs, from the first call to the end of the test binary. A test
/// binary has one global subscriber: it is installed once, here, whoever asks first.
#[derive(Clone, Default)]
pub struct Logged(Arc<Mutex<Vec<u8>>>);

impl io::Write for Logged {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Logged {
    pub fn everywhere() -> Logged {
        static EVERYWHERE: std::sync::OnceLock<Logged> = std::sync::OnceLock::new();
        EVERYWHERE
            .get_or_init(|| {
                let logged = Logged::default();
                let writer = logged.clone();
                tracing::subscriber::set_global_default(
                    tracing_subscriber::fmt()
                        .with_max_level(tracing::level_filters::LevelFilter::TRACE)
                        .with_writer(move || writer.clone())
                        .with_ansi(false)
                        .finish(),
                )
                .expect("no other test installs a global tracing subscriber");
                logged
            })
            .clone()
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}
