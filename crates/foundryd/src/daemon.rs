//! `foundryd run`: takes the data directory's lock, opens the store, brings the terminals
//! back, starts every long-running module and stops on SIGTERM or SIGINT. The holders are
//! sessions of their own, so a stopped daemon leaves every terminal's child running.

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use futures::future::BoxFuture;
use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};
use tokio::task::JoinSet;
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;

use crate::api::{self, Api, BindError};
use crate::attention::{Attention, Marks, Retrier};
use crate::claude_auth;
use crate::cli_install::{INSTALLERS, Installers, LATEST, Latest, path_with_local_bin};
use crate::cli_update::CliUpdates;
use crate::clock::{self, Clock};
use crate::coordinator::Coordinator;
use crate::factory::director_thread::conversation;
use crate::factory::director_thread::press::Presses;
use crate::factory::director_thread::sessions::ThreadSessions;
use crate::factory::director_thread::sight::GitHub;
use crate::factory::fleet::FleetThreads;
use crate::factory::ledger::Hide;
use crate::factory::status::Freshness;
use crate::gateway;
use crate::github_http::{Http, UreqHttp};
use crate::home::{HomeError, make_home, port};
use crate::join::{self, JoinError, KeyedDialer, Keys};
use crate::lister::Lister;
use crate::machine;
use crate::placement;
use crate::sandbox::SandboxCheck;
use crate::secrets::{self, GATEWAY, GATEWAY_URL, Secrets, SecretsError};
use crate::sessions::{self, Sessions};
use crate::storage;
use crate::store::{Store, StoreError};
use crate::sync::Peers;
use crate::sync::call::Stop;
use crate::sync::ws::WsDialer;
use crate::tailscale::{host_names, own_entry, tailscale_cli, tailscale_ips};
use crate::terminals::{TerminalError, Terminals};
use crate::update;
use crate::usage;
use crate::workspaces::{WorkspaceError, Workspaces};
use foundry_proto::factory::{KeysMode, Provider};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, WorkspaceId};

mod listen;
mod stop_signal;

pub use listen::list_unless_removed;
use listen::{Tailscale, list_this_machine, serve_on};

/// How long the runtime waits for tasks that will not stop once the daemon has decided to
/// exit, so one stuck task cannot hang the exit.
const EXIT_WITHIN: Duration = Duration::from_secs(5);

const READ_SENDER_WITHIN: Duration = Duration::from_secs(2);
const POST_WITHIN: Duration = Duration::from_secs(10);

const OPEN_FILES: u64 = 10240;

#[derive(Debug, thiserror::Error)]
pub(crate) enum DaemonError {
    #[error("{}", crate::home::NO_HOME)]
    NoHome,
    #[error("HOME is not set, so Claude Code's state file cannot be found")]
    NoClaudeState,
    #[error("{0}")]
    Port(String),
    #[error("{what}: {source}")]
    Io { what: String, source: io::Error },
    #[error("another daemon holds the lock {}", .0.display())]
    Locked(PathBuf),
    #[error(transparent)]
    Home(#[from] HomeError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Secrets(#[from] SecretsError),
    #[error(transparent)]
    Keys(#[from] JoinError),
    #[error(transparent)]
    Terminals(#[from] TerminalError),
    #[error(transparent)]
    Workspaces(#[from] WorkspaceError),
    #[error(transparent)]
    Bind(#[from] BindError),
    #[error("a step run apart did not finish: {0}")]
    Task(#[from] tokio::task::JoinError),
    #[error("{0} stopped on its own")]
    Ended(&'static str),
    #[error(
        "{KEYS_VAR} is not issued, issued-or-static or static: set it to one of the three, or leave it unset for static"
    )]
    KeysMode,
}

const KEYS_VAR: &str = "FOUNDRY_GATEWAY_KEYS";

fn keys_mode(value: Option<OsString>) -> Result<KeysMode, DaemonError> {
    match value.as_deref().map(std::ffi::OsStr::to_str) {
        None | Some(Some("" | "static")) => Ok(KeysMode::Static),
        Some(Some("issued")) => Ok(KeysMode::Issued),
        Some(Some("issued-or-static")) => Ok(KeysMode::IssuedOrStatic),
        Some(_) => Err(DaemonError::KeysMode),
    }
}

fn keys_from(var: impl Fn(&str) -> Option<OsString>) -> Result<KeysMode, DaemonError> {
    keys_mode(var(KEYS_VAR))
}

fn keys_spelling(keys: KeysMode) -> &'static str {
    match keys {
        KeysMode::Issued => "issued",
        KeysMode::IssuedOrStatic => "issued-or-static",
        KeysMode::Static => "static",
    }
}

/// Labels an I/O error with what was being done.
fn io_error(what: impl Into<String>) -> impl FnOnce(io::Error) -> DaemonError {
    let what = what.into();
    move |source| DaemonError::Io { what, source }
}

/// `foundryd run`.
pub fn run() -> ExitCode {
    match start(INSTALLERS, LATEST) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("foundryd run: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Runs until a signal stops the daemon (`Ok`) or startup, or a service, fails.
fn start(installers: Installers, latest: Latest) -> Result<(), DaemonError> {
    search_the_users_local_bin();
    let home = crate::home::home().ok_or(DaemonError::NoHome)?;
    let port = port().map_err(DaemonError::Port)?;
    make_home(&home)?;
    // Held until this function returns.
    let _lock = lock(&home)?;
    #[cfg(target_os = "macos")]
    bound_the_log();
    let filter = log_filter(std::env::var("RUST_LOG").ok().as_deref());
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer().with_writer(io::stderr))
        .try_init();
    let installed = update::runs_from_current(&home);
    let ready_for_the_next = || {
        if installed && update::went_back_before_mark_kinds(&home) {
            crate::sessions::factory::cut_marks_for_an_earlier_build(&home);
        }
    };
    if !update::starting(&home) {
        ready_for_the_next();
        return Ok(());
    }
    if installed && let Err(error) = update::note_mark_kinds(&home) {
        tracing::warn!(%error, "this version's folder cannot be written, so a later version that goes back to it cuts the factory marks");
    }
    raise_open_files();
    let runtime = tokio::runtime::Runtime::new().map_err(io_error("cannot start the runtime"))?;
    let result = runtime.block_on(serve(home.clone(), port, installers, latest));
    runtime.shutdown_timeout(EXIT_WITHIN);
    ready_for_the_next();
    result
}

fn search_the_users_local_bin() {
    let var = |name| std::env::var_os(name);
    if let Some(path) = path_with_local_bin(var("PATH").as_deref(), var("HOME").as_deref()) {
        // SAFETY: `start` calls this first, before the runtime or any other thread exists.
        unsafe { std::env::set_var("PATH", path) };
    }
}

#[cfg(target_os = "macos")]
fn bound_the_log() {
    let Some(user_home) = std::env::var_os("HOME") else {
        return;
    };
    let log = crate::service::launchd_log(Path::new(&user_home));
    if !writes_to(io::stdout(), &log) {
        return;
    }
    if let Err(error) = move_the_log_aside(&log) {
        eprintln!("foundryd run: {} stays as it is: {error}", log.display());
    }
}

#[cfg(target_os = "macos")]
fn move_the_log_aside(log: &Path) -> io::Result<()> {
    if !crate::service::move_aside_if_over(log, crate::service::LOG_LIMIT)? {
        return Ok(());
    }
    let file = OpenOptions::new().append(true).open(log)?;
    nix::unistd::dup2_stdout(&file)?;
    nix::unistd::dup2_stderr(&file)?;
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
fn writes_to(open: impl std::os::fd::AsFd, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let Ok(open) = open.as_fd().try_clone_to_owned() else {
        return false;
    };
    let (Ok(open), Ok(named)) = (File::from(open).metadata(), std::fs::metadata(path)) else {
        return false;
    };
    open.dev() == named.dev() && open.ino() == named.ino()
}

fn open_files_target(soft: u64, hard: u64) -> Option<u64> {
    let target = hard.min(OPEN_FILES);
    (soft < target).then_some(target)
}

fn raise_open_files() {
    use nix::sys::resource::{Resource, getrlimit, setrlimit};
    let (soft, hard) = match getrlimit(Resource::RLIMIT_NOFILE) {
        Ok(limits) => limits,
        Err(error) => {
            tracing::warn!("the open-file limit stays as it is: {error}");
            return;
        }
    };
    let Some(target) = open_files_target(soft, hard) else {
        return;
    };
    match setrlimit(Resource::RLIMIT_NOFILE, target, hard) {
        Ok(()) => tracing::info!("raised the open-file limit from {soft} to {target}"),
        Err(error) => tracing::warn!("the open-file limit stays as it is: {error}"),
    }
}

/// Parses `RUST_LOG` into a target/level filter, defaulting to `info`.
fn log_filter(rust_log: Option<&str>) -> Targets {
    rust_log
        .and_then(|spec| spec.parse().ok())
        .unwrap_or_else(|| Targets::new().with_default(LevelFilter::INFO))
}

/// Takes an exclusive lock on `<home>/daemon.lock`, so two daemons never share a data
/// directory. The file is not inherited by the holders, which outlive the daemon.
fn lock(home: &Path) -> Result<Flock<File>, DaemonError> {
    let path = home.join("daemon.lock");
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&path)
        .map_err(io_error(format!("cannot open the lock {}", path.display())))?;
    Flock::lock(file, FlockArg::LockExclusiveNonblock).map_err(|(_, errno)| {
        if errno == Errno::EWOULDBLOCK {
            DaemonError::Locked(path.clone())
        } else {
            DaemonError::Io {
                what: format!("cannot lock {}", path.display()),
                source: errno.into(),
            }
        }
    })
}

/// The one store every holder shares, `inner` kept: it remembers what a set replaces and what
/// live sessions were given, so that stays hidden. Wrapped once, and every holder gets this
/// `Arc`, so no holder reads or changes `inner` behind it.
fn shared_store<S: Secrets + 'static>(inner: S) -> Arc<dyn Secrets> {
    Arc::new(secrets::Kept::new(inner))
}

fn start_said(
    url: Result<Option<String>, SecretsError>,
    key: Option<Result<Option<String>, SecretsError>>,
) -> Option<(tracing::Level, String)> {
    let url = match url {
        Ok(url) => url,
        Err(error) => {
            return Some((
                tracing::Level::WARN,
                format!(
                    "sessions cannot start until the secret {GATEWAY_URL} can be read: {error}"
                ),
            ));
        }
    };
    let Some(key) = key else {
        return crate::gateway::gateway_url(url).is_none().then(|| {
            (
                tracing::Level::INFO,
                "sessions run on Claude Code's own login: FOUNDRY_GATEWAY_URL is not set"
                    .to_owned(),
            )
        });
    };
    let key = key.map(crate::gateway::gateway_key);
    let key_set = matches!(key, Ok(Some(_)));
    match crate::gateway::gateway(url, key) {
        Ok(Some(_)) => None,
        Ok(None) if key_set => Some((
            tracing::Level::WARN,
            format!(
                "the secret {GATEWAY} is set but FOUNDRY_GATEWAY_URL is not, so the key is not used"
            ),
        )),
        Ok(None) => Some((
            tracing::Level::INFO,
            "sessions run on Claude Code's own login: FOUNDRY_GATEWAY_URL is not set".to_owned(),
        )),
        Err(missing) => Some((tracing::Level::WARN, missing.log)),
    }
}

pub(crate) struct NodeConfig {
    pub home: PathBuf,
    pub port: u16,
    pub secrets: Arc<dyn Secrets>,
    pub exe: PathBuf,
    pub holder: PathBuf,
    pub claude_json: PathBuf,
    pub gateway_url: Option<String>,
    pub gateway_keys: KeysMode,
    pub clock: Arc<dyn Clock>,
    pub sandbox: Option<SandboxCheck>,
    pub seams: Seams,
}

#[derive(Default)]
pub(crate) struct Seams {
    pub claude: Option<Vec<String>>,
    pub codex: Option<Vec<String>>,
    pub agy: Option<Vec<String>>,
    pub grok: Option<Vec<String>>,
    pub installers: Option<Installers>,
    pub latest: Option<Latest>,
    pub sign_in: Option<Vec<String>>,
    pub dialer: Option<Arc<dyn crate::sync::Dialer>>,
    pub host_names: Option<Vec<String>>,
    pub user_home: Option<PathBuf>,
    pub tailscale: Option<PathBuf>,
    pub stop: Option<Stop>,
    pub github: Option<Arc<dyn Http>>,
    #[cfg(test)]
    pub gh: Option<PathBuf>,
}

pub(crate) struct Node {
    pub me: MachineId,
    pub store: Arc<Mutex<Store>>,
    pub keys: Keys,
    pub peers: Peers,
    pub coordinator: Arc<Coordinator>,
    pub api: Api,
    pub sessions: Arc<Sessions>,
    pub ui: Router,
    pub gateway: Arc<gateway::Reader>,
    pub app: Router,
    pub services: Vec<(&'static str, BoxFuture<'static, ()>)>,
    #[cfg(test)]
    pub sign_ins: crate::accounts::SignIns,
}

fn node_config(
    home: PathBuf,
    port: u16,
    secrets: Arc<dyn Secrets>,
    exe: PathBuf,
    var: impl Fn(&str) -> Option<OsString>,
) -> Result<NodeConfig, DaemonError> {
    let holder = exe.with_file_name("foundry-holder");
    let gateway_url = var("FOUNDRY_GATEWAY_URL").and_then(|url| url.into_string().ok());
    let gateway_keys = keys_from(&var)?;
    let github = github_api(var("FOUNDRY_GITHUB_API"), GITHUB_API_OVERRIDE);
    let claude_json = sessions::claude::claude_json(var(claude_auth::CONFIG_DIR_VAR), var("HOME"))
        .ok_or(DaemonError::NoClaudeState)?;
    Ok(NodeConfig {
        home,
        port,
        secrets,
        exe,
        holder,
        claude_json,
        gateway_url,
        gateway_keys,
        clock: daemon_clock(),
        sandbox: SandboxCheck::of_this_machine(),
        seams: Seams {
            tailscale: Some(tailscale_cli()),
            github: Some(Arc::new(UreqHttp::at(&github))),
            ..Seams::default()
        },
    })
}

const GITHUB_API_OVERRIDE: bool = cfg!(debug_assertions);

fn github_api(set: Option<OsString>, taken: bool) -> String {
    set.filter(|_| taken)
        .and_then(|base| base.into_string().ok())
        .filter(|base| !base.is_empty())
        .unwrap_or_else(|| crate::github_http::API.to_owned())
}

async fn serve(
    home: PathBuf,
    port: u16,
    installers: Installers,
    latest: Latest,
) -> Result<(), DaemonError> {
    // SIGTERM and SIGINT are not watched until startup is done, so until then they stop the
    // daemon as usual. On a Mac a keychain-era release ran on, opening the store with no update on
    // trial first copies its secrets out of the login keychain, which can wait on a prompt for
    // each.
    tracing::info!("opening the secret store");
    let secrets = {
        let home = home.clone();
        let secrets =
            tokio::task::spawn_blocking(move || secrets::for_this_machine(&home)).await??;
        shared_store(secrets)
    };
    let exe = std::env::current_exe().map_err(io_error("cannot find this program"))?;
    let mut config = node_config(home, port, secrets, exe, |name| std::env::var_os(name))?;
    config.seams.installers = Some(installers);
    config.seams.latest = Some(latest);
    let Node {
        me,
        store,
        keys,
        peers: _peers,
        coordinator,
        api: placing,
        sessions: _sessions,
        ui: _ui,
        gateway: _gateway,
        app,
        services: built,
        #[cfg(test)]
            sign_ins: _,
    } = build(config).await?;

    let mut stops = stop_signal::watch().map_err(io_error("cannot watch SIGTERM and SIGINT"))?;
    let local = loopback(port);
    let listener = api::bind(local).await?;
    tracing::info!("listening on {local}");
    let mut tailscale = Tailscale::new(port, app.clone());
    let listing = tailscale.listing(
        me,
        keys.public_key().to_hex(),
        coordinator.clone(),
        store.clone(),
    );
    // Taken before the first scan, so the listing hears its answer.
    let answered = tailscale.answered.subscribe();
    tailscale.scan(true, tailscale_ips().await).await;
    let mut services: JoinSet<&'static str> = JoinSet::new();
    // services
    services.spawn(named("the API server", serve_on(listener, app.clone())));
    services.spawn(named("the Tailscale address watch", tailscale.watch()));
    services.spawn(named(
        "the machine list entry",
        list_this_machine(answered, listing, store.clone(), me, own_entry),
    ));
    for (name, service) in built {
        services.spawn(named(name, service));
    }

    let stopped = tokio::select! {
        sent = stops.recv() => {
            match sent {
                Ok(sent) => {
                    let line = stop_signal::described(
                        sent,
                        stop_signal::read_process,
                        READ_SENDER_WITHIN,
                    )
                    .await;
                    tracing::info!("{line}");
                }
                Err(error) => tracing::info!(
                    "a stop signal arrived, but its record could not be read ({error}); stopping, terminals keep running"
                ),
            }
            Ok(())
        }
        ended = services.join_next() => match ended {
            Some(Ok(name)) => {
                tracing::error!("{name} stopped on its own");
                Err(DaemonError::Ended(name))
            }
            Some(Err(error)) => Err(error.into()),
            None => Err(DaemonError::Ended("every service")),
        },
    };
    // The requests waiting for a machine live only in memory: a restart drops each, logged.
    placing.placements.drop_all();
    stopped
}

fn service_path(home: &Path, exe: &Path) -> PathBuf {
    if update::from_current(home, exe, env!("CARGO_PKG_VERSION")) {
        home.join("current/foundryd")
    } else {
        exe.to_path_buf()
    }
}

pub(crate) async fn build(config: NodeConfig) -> Result<Node, DaemonError> {
    let NodeConfig {
        home,
        port,
        secrets,
        exe,
        holder,
        claude_json,
        gateway_url,
        gateway_keys,
        clock,
        sandbox,
        seams,
    } = config;
    tracing::info!(
        "gateway key mode: {} ({KEYS_VAR})",
        keys_spelling(gateway_keys)
    );
    let store = Arc::new(Mutex::new(Store::open(home.join("store.sqlite"))?));
    let keys = {
        let secrets = secrets.clone();
        tokio::task::spawn_blocking(move || Keys::open(secrets)).await??
    };
    let (key, url) = {
        let (secrets, install) = (secrets.clone(), gateway_url.clone());
        tokio::task::spawn_blocking(move || {
            (
                (gateway_keys != KeysMode::Issued).then(|| secrets.get(GATEWAY)),
                gateway::url_now(install, Some(&*secrets)).map(|url| url.map(|(url, _)| url)),
            )
        })
        .await?
    };
    let me = keys.me();
    let session_keys = Arc::new(
        crate::session_keys::SessionKeys::new(
            clock.clone(),
            Arc::new(crate::session_keys::Http),
            keys.clone(),
        )
        .with_mode(gateway_keys, &home),
    );

    let terminals = Arc::new(Terminals::new(me, store.clone(), &home, holder));
    terminals.reattach_all().await?;
    let user_home: Option<PathBuf> = match &seams.user_home {
        Some(home) => Some(home.clone()),
        None => std::env::var_os("HOME").map(PathBuf::from),
    };
    let workspaces = Workspaces::new(me, store.clone(), &home, terminals.clone())
        .with_secrets(secrets.clone())
        .with_gateway_url(gateway_url.clone())
        .with_keys_mode(gateway_keys)
        .with_review_link(crate::factory::held::review_link(
            user_home.clone().map(Into::into),
        ))
        .with_clock(clock.clone());
    #[cfg(test)]
    let workspaces = match &seams.gh {
        Some(gh) => workspaces.with_gh(gh),
        None => workspaces,
    };
    let workspaces = Arc::new(workspaces);
    workspaces.sweep().await?;

    // Whether the key is stored is read again at each start: a key stored later, from the
    // API or `foundryd secret set`, works with no restart.
    match start_said(url, key) {
        Some((tracing::Level::INFO, said)) => tracing::info!("{said}"),
        Some((_, said)) => tracing::warn!("{said}"),
        None => {}
    }
    let lessons = crate::lessons::Queue::new();
    let lessons_hub = crate::skills::hub::path(user_home.clone().map(Into::into));
    let factory_lessons = lessons.sender();
    let claude = seams.claude.unwrap_or_else(|| vec!["claude".into()]);
    let codex = seams.codex.unwrap_or_else(|| vec!["codex".into()]);
    let agy = seams.agy.unwrap_or_else(|| vec!["agy".into()]);
    let grok = seams.grok.unwrap_or_else(|| vec!["grok".into()]);
    let sessions = Sessions::new(
        me,
        store.clone(),
        terminals.clone(),
        &home,
        sessions::Config {
            claude: claude.clone(),
            codex: codex.clone(),
            agy: agy.clone(),
            grok: grok.clone(),
            foundryd: service_path(&home, &exe),
            claude_json,
            hook_port: port,
            gateway_url: gateway_url.clone(),
            sandbox: sandbox.clone(),
        },
    )
    .with_secrets(secrets.clone())
    .with_session_keys(gateway_keys, session_keys.clone())
    .with_lessons(lessons.sender())
    .with_folders(crate::workspaces::folder_in);
    let sessions = match seams.tailscale {
        Some(cli) => sessions.with_tailscale(cli),
        None => sessions,
    };
    let sessions = match seams.github.clone() {
        Some(http) => sessions.with_github(http),
        None => sessions,
    };
    #[cfg(test)]
    let sessions = match &seams.user_home {
        Some(home) => sessions.with_git_home(home.clone()),
        None => sessions,
    };
    let sessions = Arc::new(sessions);
    workspaces.close_terminals_with({
        let sessions = sessions.clone();
        Box::new(move |terminal| {
            let sessions = sessions.clone();
            Box::pin(async move { sessions.close_terminal(terminal).await })
        })
    });
    {
        let home = home.clone();
        tokio::task::spawn_blocking(move || crate::skills::sweep_library(&home)).await?;
    }
    sessions.adopt().await;
    let default_claude = match &seams.user_home {
        Some(home) => claude_auth::default_location(None, Some(home.clone().into())),
        None => claude_auth::default_location(
            std::env::var_os(claude_auth::CONFIG_DIR_VAR),
            std::env::var_os("HOME"),
        ),
    };
    sessions
        .login()
        .hold(me, store.clone(), default_claude.clone());
    let provider_keys = api::accounts::provider_keys(me, &home, store.clone(), secrets.clone());
    sessions.login().set_keys(provider_keys.clone());
    sessions.login().set_codex(codex.clone());
    sessions.login().set_agy(agy.clone());

    let dialer = seams
        .dialer
        .unwrap_or_else(|| Arc::new(KeyedDialer::new(Arc::new(WsDialer { port }), keys.clone())));
    let peers = peers(me, store.clone(), dialer, port);
    peers.serve_terminals(terminals.clone());
    // One wall clock for the coordinator's schedule edits and the loop that fires them.
    let wall: Arc<dyn crate::wall::WallClock> = Arc::new(crate::wall::SystemWall);
    let coordinator = Arc::new(
        crate::coordinator::Coordinator::new(me, store.clone(), peers.clone())
            .with_vims(Arc::new(crate::factory::vims::SignedIn::new(
                secrets.clone(),
                clock::system(),
            )))
            .with_wall_clock(wall.clone()),
    );
    peers.coordinate(coordinator.clone());
    {
        let (home, store) = (home.clone(), store.clone());
        tokio::task::spawn_blocking(move || {
            crate::accounts::sweep(&home.join("accounts"), &store);
            crate::github_sign_in::sweep(&home);
            sessions::grok::sweep(&home);
        })
        .await?;
    }
    let sign_ins = crate::accounts::SignIns::new(
        me,
        &home,
        seams.sign_in.unwrap_or_else(|| vec!["claude".into()]),
        store.clone(),
        terminals.clone(),
        coordinator.clone(),
    )
    .with_default_dir(sessions.login().default_dir())
    .with_codex(codex.clone())
    .with_agy(agy.clone())
    .with_grok(
        grok.clone(),
        crate::accounts::GrokHome {
            env: sessions::grok::env,
            wrapped: sessions::grok::wrapped,
            write_hooks: |home| sessions::grok::write_hooks(home).map_err(std::io::Error::other),
        },
    )
    .with_installers(seams.installers.unwrap_or(INSTALLERS));
    let cli_updates = CliUpdates::new(
        [
            (Provider::Claude, claude.clone()),
            (Provider::Codex, codex.clone()),
            (Provider::Antigravity, agy.clone()),
            (Provider::Grok, grok.clone()),
        ],
        seams.latest,
        {
            let store = store.clone();
            move || match crate::lock::lock(&store).settings() {
                Ok(settings) => crate::sessions::account_choice::machine_name(&settings, me),
                Err(_) => "this machine".to_owned(),
            }
        },
    );
    let agy_watch = crate::factory::held::AntigravityWatch::new(agy, sign_ins.agy_changed());
    let sign_in_reconcile = sign_ins.clone().keep_order();
    #[cfg(test)]
    let held_sign_ins = sign_ins.clone();
    #[cfg(test)]
    let gh = seams.gh.unwrap_or_else(|| home.join("no-gh"));
    #[cfg(not(test))]
    let gh = PathBuf::from("gh");
    let github = seams.github.unwrap_or_else(|| Arc::new(UreqHttp::github()));
    let github_repos = api::github_repos::bare(me, secrets.clone(), github.clone());
    let github_sign_ins = crate::github_sign_in::SignIns::new(
        me,
        &home,
        gh,
        store.clone(),
        terminals.clone(),
        secrets.clone(),
        github,
    );
    // One freshness for the daemon's life: the peers tell it of each status they store, and the
    // attention list reads it.
    let freshness = Arc::new(Freshness::new(clock.clone()));
    peers.hear_statuses(freshness.clone());
    let mut api = Api::new(
        store.clone(),
        peers.clone(),
        terminals.clone(),
        workspaces.clone(),
        sessions.clone(),
        seams.host_names.unwrap_or_else(host_names),
    );
    api.secrets = Some(secrets.clone());
    let room = crate::api::factory::room_asker(
        peers.clone(),
        coordinator.clone(),
        tokio::runtime::Handle::current(),
    );
    let relay = Arc::new(crate::factory::vims::relay::Relay::new(
        me,
        store.clone(),
        home.join("relay"),
        clock.clone(),
        crate::factory::vims::relay::Relay::signed_in(secrets.clone(), clock.clone()),
        Some(room.clone()),
        secrets::hiding(secrets.clone()),
    ));
    api.relay = Some(relay.clone());
    peers.serve_relay(relay.clone());
    // The leases of the projects the factory runs here, which the factory routes read.
    let leases = Arc::new(crate::factory::Leases::default());
    let gateway_reader = Arc::new(
        gateway::Reader::new(gateway_url.clone(), secrets.clone())
            .with_clock(clock.clone())
            .with_keys(gateway_keys, keys.clone(), session_keys.clone()),
    );
    // Every GitHub call of a login, the factory's and a stuck run's retry, counts in one budget.
    let trackers = crate::factory::Trackers::new(secrets.clone(), clock.clone());
    let director_cards = Arc::new(Presses::new(
        loopback(port),
        store.clone(),
        trackers.clone(),
    ));
    let webhook = Arc::new(crate::digest::webhook::Failing::default());
    let attention = attention(
        me,
        &store,
        &peers,
        coordinator.clone(),
        gateway_reader.clone(),
        sessions.login(),
        &api.placements,
        clock.clone(),
        freshness.clone(),
        Arc::new(FactoryMarks {
            sessions: sessions.clone(),
            workspaces: workspaces.clone(),
        }),
        trackers.clone(),
        secrets.clone(),
        leases.clone(),
        session_keys.clone(),
        webhook.clone(),
    );
    let placing = api.clone();
    let attention_routes = api::attention::router(attention.clone(), peers.clone());
    let repo_reader: api::projects::RepoReader = {
        let workspaces = workspaces.clone();
        Arc::new(move |project, added| {
            let workspaces = workspaces.clone();
            Box::pin(async move { workspaces.can_read(project, &added).await })
        })
    };
    let project_routes = api::projects::router(coordinator.clone(), store.clone(), repo_reader)
        .merge(api::projects::config_router(
            coordinator.clone(),
            store.clone(),
            peers.clone(),
            Arc::new(FactoryRetrier {
                trackers: trackers.clone(),
                secrets: secrets.clone(),
            }),
        ));
    let project_routes = project_routes.merge(api::projects::download_router(workspaces.clone()));
    let project_routes = project_routes.merge(api::search::router(
        coordinator.clone(),
        store.clone(),
        peers.clone(),
        Arc::new(FactoryRetrier {
            trackers: trackers.clone(),
            secrets: secrets.clone(),
        }),
        clock.clone(),
    ));
    let schedule_routes =
        api::schedules::router(coordinator.clone(), store.clone(), me, secrets.clone());
    let digest_routes = api::digest::router(
        attention.clone(),
        store.clone(),
        peers.clone(),
        secrets.clone(),
    );
    let skill_routes = api::skills::router(coordinator.clone(), store.clone());
    let lesson_routes = api::lessons::router(coordinator.clone(), store.clone());
    let machine_name_routes = api::machine_names::router(coordinator.clone(), store.clone());
    let lister = Lister::new(coordinator.clone(), store.clone());
    let join_routes = join::router(keys.clone(), lister);
    let machine_add_routes = api::machine_add::router(keys.clone(), store.clone());
    let machine_limit_routes = api::machine_limits::router(coordinator.clone(), store.clone());
    let machine_remove_routes = api::machine_remove::router(me, coordinator.clone(), store.clone());
    // Fired once after an install's `202` has left, by the route or by a carried call's link.
    let stop = seams.stop.unwrap_or_else(Stop::sigterm);
    peers.stop_after_calls(stop.clone());
    let machine_update_routes = api::machine_update::bare(
        api.clone(),
        home.clone(),
        stop,
        exe,
        Some(cli_updates.clone()),
    )
    .merge(api::cli_update::bare(&api, cli_updates.clone()));
    let machine_settings_routes = api::machine_settings::bare(&api, gateway_reader.clone());
    let machine_priority_routes = api::machine_priority::router(coordinator.clone(), store.clone());
    let director_issues: conversation::Issues = {
        let leases = leases.clone();
        Arc::new(move |repo| leases.issues(repo))
    };
    let director_online: conversation::Online = {
        let peers = peers.clone();
        Arc::new(move || peers.online())
    };
    let director_threads: Arc<dyn ThreadSessions> = Arc::new(FleetThreads::new(
        crate::api::factory::reach(&placing),
        tokio::runtime::Handle::current(),
        leases.book(),
    ));
    let hide: Hide = secrets::hiding(secrets.clone());
    let director_github = director_github(trackers.clone(), hide.clone());
    let director_routes = api::director_settings::router(coordinator.clone(), store.clone())
        .merge(api::director_save::router(
            coordinator.clone(),
            store.clone(),
            peers.clone(),
        ))
        .merge(api::director_thread::messages(
            coordinator.clone(),
            store.clone(),
            peers.clone(),
            hide.clone(),
        ));
    let director_thread_routes = api::director_thread::router(
        store.clone(),
        me,
        secrets.clone(),
        default_claude,
        api.workspaces.data_dir().to_path_buf(),
        director_threads.clone(),
    );
    let council_routes = api::council_settings::router(coordinator.clone(), store.clone());
    let review_gate_routes = api::review_gate_settings::router(coordinator.clone(), store.clone());
    let away_routes = api::away_settings::router(coordinator.clone(), store.clone());
    let labs_routes = api::labs::router(coordinator.clone());
    let account_routes = api::accounts::router(coordinator.clone(), store.clone());
    let shares = api.shares();
    tokio::task::spawn_blocking({
        let shares = shares.clone();
        move || shares.sweep()
    })
    .await?;
    let share_routes = api::shares::router(shares);
    let factory_routes = api::factory::view_router(api::factory::View {
        store: store.clone(),
        peers: peers.clone(),
        coordinator: coordinator.clone(),
        secrets: secrets.clone(),
        leases: leases.clone(),
        relay: Some(relay.clone()),
        github: Some({
            let trackers = trackers.clone();
            Arc::new(move |repo: &str, logins: &[String]| {
                let (gh, _) = trackers.tracker(repo, logins)?;
                Some(Arc::new(gh).into())
            })
        }),
        bot: Some({
            let trackers = trackers.clone();
            Arc::new(move |owner: &str| trackers.bot(owner))
        }),
        answering: Some(Arc::new(crate::factory::runs::answering::Answering::new({
            let trackers = trackers.clone();
            Arc::new(move |watched: &crate::factory::Watched, hide| {
                let (gh, _) = trackers.tracker(&watched.repo, &watched.logins)?;
                let tracker: Arc<dyn crate::factory::github::Commenting> = Arc::new(
                    crate::factory::github::Hiding::new(Arc::new(gh), hide)
                        .with_arbiter_poster(trackers.arbiter_posting(
                            &watched.director,
                            &watched.repo,
                            &watched.logins,
                        ))
                        .with_ruling_poster(trackers.ruling_posting()),
                );
                Some(tracker)
            })
        }))),
    });
    let sign_in_routes = api::accounts::sign_in_bare(sign_ins)
        .merge(api::accounts::key_bare(provider_keys))
        .merge(api::github_sign_in::bare(github_sign_ins))
        .merge(github_repos);
    let ui = api::app(
        api,
        api::AppParts {
            attention: attention_routes,
            projects: project_routes,
            schedules: schedule_routes,
            digest: digest_routes,
            skills: skill_routes,
            lessons: lesson_routes,
            machine_names: machine_name_routes,
            join: join_routes,
            machine_add: machine_add_routes,
            machine_limits: machine_limit_routes,
            machine_remove: machine_remove_routes,
            machine_update: machine_update_routes,
            machine_settings: machine_settings_routes,
            machine_priority: machine_priority_routes,
            director: director_routes,
            director_thread: director_thread_routes,
            council: council_routes,
            review_gate: review_gate_routes,
            away: away_routes,
            labs: labs_routes,
            accounts: account_routes,
            factory: factory_routes,
            sign_ins: sign_in_routes,
            shares: share_routes,
        },
    );
    let app = ui
        .clone()
        .merge(sessions.router())
        .merge(join::peer_router(peers.clone(), keys.clone()));

    let refusals = crate::workspaces::tidy::ArchiveRefusals::default();
    let services: Vec<(&'static str, BoxFuture<'static, ()>)> = vec![
        (
            "the logins and skill this machine holds",
            Box::pin(crate::factory::held::run(
                crate::factory::held::HeldConfig {
                    store: store.clone(),
                    me,
                    secrets: secrets.clone(),
                    install: gateway_url,
                    keys: session_keys,
                    reader: gateway_reader.clone(),
                    hub: crate::skills::hub::path(std::env::var_os("HOME")),
                    review: crate::factory::held::review_check(std::env::var_os("HOME")),
                    sandbox,
                    links: Some(sessions.link_check()),
                    login: Some(sessions.login()),
                    claude,
                    codex,
                    agy: agy_watch,
                    grok,
                    updates: cli_updates,
                    data: Some(home.clone()),
                    builds: Some(sessions.build_sources()),
                    clock: clock::system(),
                    freshness: Some(freshness.clone()),
                },
            )),
        ),
        (
            "machine sampling",
            Box::pin(machine::run(
                store.clone(),
                me,
                home.clone(),
                Arc::new(refusals.clone()),
            )),
        ),
        ("usage recording", Box::pin(usage::run(store.clone()))),
        (
            "disk measuring",
            Box::pin(storage::run(
                store.clone(),
                workspaces.clone(),
                storage::Places::new(home.clone(), user_home),
            )),
        ),
        ("peer sync", {
            let peers = peers.clone();
            Box::pin(async move { peers.run().await })
        }),
        ("the keys the machine list carries", {
            let (keys, store) = (keys.clone(), store.clone());
            Box::pin(async move { keys.follow(store).await })
        }),
        ("updates", Box::pin(update::run(home.clone()))),
        ("gateway health", Box::pin(gateway_reader.clone().run())),
        (
            "the Claude Code login check",
            Box::pin(sessions.login().run()),
        ),
        ("placement", Box::pin(placing.place_waiting())),
        (
            "schedules",
            Box::pin(crate::schedule::run(
                coordinator.clone(),
                me,
                store.clone(),
                placing.placements.clone(),
                wall.clone(),
            )),
        ),
        (
            "the notify webhook",
            Box::pin(
                crate::digest::webhook::Poster::new(crate::digest::webhook::Parts {
                    me,
                    attention,
                    store: store.clone(),
                    peers: peers.clone(),
                    coordinator: coordinator.clone(),
                    secrets: secrets.clone(),
                    wall,
                    clock: clock.clone(),
                    port,
                    within: POST_WITHIN,
                    statuses: crate::api::factory::believed_statuses,
                    failing: webhook,
                })
                .with_digest(crate::digest::since)
                .run(),
            ),
        ),
        (
            "the factory",
            Box::pin(crate::factory::Factory::run(
                crate::api::factory::reach(&placing),
                room,
                coordinator.clone(),
                trackers,
                freshness.clone(),
                clock.clone(),
                home.clone(),
                leases,
                gateway_reader.clone(),
                factory_lessons,
                relay.clone(),
            )),
        ),
        (
            "the Director conversation",
            Box::pin(conversation::run(conversation::Driver {
                me,
                store: store.clone(),
                hide,
                wall: Arc::new(crate::wall::system_ms),
                issues: director_issues,
                online: director_online,
                github: director_github,
                clock: clock.clone(),
                acts: coordinator.clone(),
                sessions: director_threads,
                cards: director_cards,
            })),
        ),
        ("the relay", Box::pin(relay.run())),
        (
            "the cut-off",
            Box::pin(crate::factory::cutoff::run(
                store.clone(),
                me,
                sessions.clone(),
                freshness,
                clock.clone(),
            )),
        ),
        ("background fetches", {
            let workspaces = workspaces.clone();
            Box::pin(async move { workspaces.fetch_ahead().await })
        }),
        (
            "workspace tidying",
            Box::pin(
                crate::workspaces::tidy::Tidy::new(
                    workspaces.clone(),
                    sessions.clone(),
                    clock,
                    refusals,
                )
                .run(),
            ),
        ),
        (
            "the lessons queue",
            Box::pin(lessons.run(coordinator.clone())),
        ),
        (
            "the lessons appender",
            Box::pin(crate::lessons::append(
                store.clone(),
                home.clone(),
                lessons_hub,
                coordinator.clone(),
            )),
        ),
        ("the sign-in reconcile", Box::pin(sign_in_reconcile)),
        (
            "the project defaults",
            Box::pin(crate::coordinator::keep_project_defaults(
                coordinator.clone(),
            )),
        ),
    ];
    Ok(Node {
        me,
        store,
        keys,
        peers,
        coordinator,
        api: placing,
        sessions,
        ui,
        gateway: gateway_reader,
        app,
        services,
        #[cfg(test)]
        sign_ins: held_sign_ins,
    })
}

fn director_github(trackers: crate::factory::Trackers, hide: Hide) -> GitHub {
    Arc::new(move |watched, settings| {
        let Some((gh, _)) = trackers.tracker(&watched.repo, &watched.logins) else {
            return Ok(None);
        };
        let bot = trackers
            .known_bot(crate::factory::repo_owner(&watched.repo))
            .map_err(|why| format!("who the factory is was not read: {why}"))?;
        let identity = crate::factory::project_of(watched, settings, bot).identity();
        let tracker = crate::factory::github::Hiding::new(Arc::new(gh), hide.clone());
        Ok(Some((Arc::new(tracker), identity)))
    })
}

/// This machine's attention list: the fleet's items, the gateway's and the placement queue's,
/// and the factory's, read on `clock` and `freshness` with `marks` for what is factory work.
#[allow(clippy::too_many_arguments)]
fn attention(
    me: foundry_proto::ids::MachineId,
    store: &Arc<Mutex<Store>>,
    peers: &Peers,
    coordinator: Arc<crate::coordinator::Coordinator>,
    gateway: Arc<gateway::Reader>,
    login: Arc<sessions::account_choice::Login>,
    placements: &Arc<placement::Queue>,
    clock: Arc<dyn Clock>,
    freshness: Arc<Freshness>,
    marks: Arc<dyn Marks>,
    trackers: crate::factory::Trackers,
    secrets: Arc<dyn secrets::Secrets>,
    leases: Arc<crate::factory::Leases>,
    session_keys: Arc<crate::session_keys::SessionKeys>,
    webhook: Arc<crate::digest::webhook::Failing>,
) -> Arc<Attention> {
    let desk = FactoryDesk {
        me,
        store: store.clone(),
        leases,
        trackers: trackers.clone(),
        secrets: secrets.clone(),
    };
    Arc::new(
        Attention::new(me, store.clone(), peers.clone(), coordinator)
            .with_factory(clock, freshness, marks)
            .with_retrier(Arc::new(FactoryRetrier { trackers, secrets }))
            .with_desk(Arc::new(desk))
            .with_source(gateway.clone())
            .with_source(login)
            .with_source(placements.clone())
            .with_source(Arc::new(gateway::SessionKeyItems::new(
                session_keys,
                gateway,
            )))
            .with_source(webhook),
    )
}

/// What this machine marks as factory work: a session by [`Sessions::is_factory`], a workspace
/// by [`Workspaces::factory_project`].
struct FactoryMarks {
    sessions: Arc<Sessions>,
    workspaces: Arc<Workspaces>,
}

impl Marks for FactoryMarks {
    fn factory_session(&self, session: SessionId) -> Option<ProjectId> {
        self.sessions.is_factory(session)
    }

    fn factory_workspace(&self, workspace: WorkspaceId) -> Option<ProjectId> {
        self.workspaces.factory_project(workspace)
    }
}

/// What a retry of a stuck run uses on this machine: GitHub as a login through the factory's
/// [`crate::factory::Trackers`], counting in its budget, and the store's known secrets hidden.
struct FactoryRetrier {
    trackers: crate::factory::Trackers,
    secrets: Arc<dyn secrets::Secrets>,
}

impl Retrier for FactoryRetrier {
    fn tracker(&self, login: &str) -> Option<crate::factory::github::Hosts> {
        let gh = self.trackers.gh(login)?;
        Some(Arc::new(gh).into())
    }

    fn hide(&self, text: &str) -> String {
        secrets::hide_known(text, &*self.secrets)
    }
}

impl crate::factory::github::DirectorPostings for FactoryRetrier {
    fn director_posting(
        &self,
        settings: &foundry_proto::settings::SharedSettings,
        repo: &str,
    ) -> crate::factory::github::DirectorPosting {
        match crate::factory::watched_on(settings, repo) {
            Some(watched) => self
                .trackers
                .director_posting(&watched.repo, &watched.logins),
            None => crate::factory::github::DirectorPosting::never(
                crate::factory::acting::not_worked(repo),
            ),
        }
    }
}

struct FactoryDesk {
    me: foundry_proto::ids::MachineId,
    store: Arc<Mutex<Store>>,
    leases: Arc<crate::factory::Leases>,
    trackers: crate::factory::Trackers,
    secrets: Arc<dyn secrets::Secrets>,
}

impl FactoryDesk {
    fn asked<'a>(
        act: &'a crate::attention::Act,
        name: &'a str,
    ) -> crate::factory::runs::directing::Asked<'a> {
        use crate::attention::Act;
        use crate::factory::runs::directing::Asked;
        match act {
            Act::Send => Asked::Send { name },
            Act::Edited(text) => Asked::Edited { name, text },
            Act::Leave => Asked::Leave,
        }
    }

    fn refusal(refused: crate::factory::runs::directing::Refused) -> crate::attention::Refusal {
        use crate::attention::Refusal;
        use crate::factory::runs::directing::Refused;
        match refused {
            Refused::Conflict(reason) => Refusal::Conflict(reason),
            Refused::Unavailable(reason) => Refusal::Unavailable(reason),
            Refused::Upstream(reason) => Refusal::Upstream(reason),
            Refused::Unanswered(reason) => Refusal::NoAnswer(reason),
            Refused::Failed(reason) => Refusal::Failed(reason),
        }
    }
}

impl crate::attention::Desking for FactoryDesk {
    fn act(
        &self,
        run: &foundry_proto::factory::RunId,
        act: crate::attention::Act,
        machine: foundry_proto::ids::MachineId,
        name: &str,
    ) -> Result<(), crate::attention::Refusal> {
        use crate::factory::runs::directing::{Counter, Sending};
        let counter = Counter {
            me: self.me,
            sending: Sending::process(),
            store: &self.store,
            leases: &self.leases,
            reach: &self.trackers,
            hide: secrets::hiding(self.secrets.clone()),
        };
        counter
            .act(run, FactoryDesk::asked(&act, name), machine)
            .map_err(FactoryDesk::refusal)
    }
}

impl api::search::Searcher for FactoryRetrier {
    fn gh(
        &self,
        repo: &str,
        logins: &[String],
    ) -> Option<(String, Arc<dyn crate::factory::github::Gh>)> {
        let (gh, _) = self.trackers.tracker(repo, logins)?;
        Some((gh.login().to_owned(), Arc::new(gh)))
    }

    fn hide(&self, text: &str) -> String {
        secrets::hide_known(text, &*self.secrets)
    }
}

/// The clock the daemon measures the factory's ages on: the system's, and in a debug build
/// moved ahead by the seconds the file `FOUNDRY_CLOCK_AHEAD` names holds. That is how tests
/// move the running daemon's clock; a release build ignores the variable.
fn daemon_clock() -> Arc<dyn Clock> {
    clock_for(
        std::env::var_os("FOUNDRY_CLOCK_AHEAD"),
        CLOCK_AHEAD_ALLOWED,
        clock::system(),
    )
}

/// Whether this build takes `FOUNDRY_CLOCK_AHEAD`: only a debug build.
const CLOCK_AHEAD_ALLOWED: bool = cfg!(debug_assertions);

/// `base`, or, when `allowed` and `set` names a file, `base` plus the seconds that file holds.
fn clock_for(set: Option<OsString>, allowed: bool, base: Arc<dyn Clock>) -> Arc<dyn Clock> {
    match set {
        Some(file) if allowed => Arc::new(AheadClock {
            base,
            file: PathBuf::from(file),
            added: Mutex::new(Duration::ZERO),
        }),
        _ => base,
    }
}

/// A clock `base` plus a whole number of seconds read from `file` on each reading. A missing
/// or unreadable file, or text that is no number, counts as the last good value (0 at first),
/// and the added amount never goes down, so readings never go back.
struct AheadClock {
    base: Arc<dyn Clock>,
    file: PathBuf,
    added: Mutex<Duration>,
}

impl Clock for AheadClock {
    fn now(&self) -> Duration {
        let read = std::fs::read_to_string(&self.file)
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok())
            .map(Duration::from_secs);
        let mut added = crate::lock::lock(&self.added);
        if let Some(read) = read {
            *added = (*added).max(read);
        }
        self.base.now().saturating_add(*added)
    }
}

/// Runs `service` and names it once it ends, so the daemon can say which one stopped.
async fn named(name: &'static str, service: impl Future<Output = ()>) -> &'static str {
    service.await;
    name
}

fn peers(
    me: foundry_proto::ids::MachineId,
    store: Arc<Mutex<Store>>,
    dialer: Arc<dyn crate::sync::Dialer>,
    port: u16,
) -> Peers {
    let peers = Peers::new(me, store, dialer);
    peers.serve_calls(loopback(port), api::carries);
    peers
}

/// The loopback address the daemon always listens on.
fn loopback(port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], port))
}

#[cfg(test)]
mod tests {
    use foundry_proto::hex::Hex;
    use std::net::SocketAddr;
    use std::path::PathBuf;
    use std::time::Duration;

    use axum::Router;

    use foundry_proto::ids::MachineId;
    use foundry_proto::settings::SharedSettings;

    use super::*;

    #[test]
    fn the_shared_store_hides_a_replaced_value_and_a_held_one() {
        let store = shared_store(secrets::MemorySecrets::default());
        store.set(secrets::GATEWAY, "gw-key-old-0123").unwrap();
        store.set(secrets::GATEWAY, "gw-key-new-4567").unwrap();
        assert_eq!(
            secrets::hide_known("a gw-key-old-0123 b", &*store),
            "a *** b"
        );
        assert_eq!(
            secrets::hide_known("a gw-key-new-4567 b", &*store),
            "a *** b"
        );

        store.hold("session-1", vec!["given-value-89".to_owned()]);
        assert!(
            store
                .hidden()
                .unwrap()
                .contains(&"given-value-89".to_owned())
        );
        store.release("session-1");
        assert!(
            !store
                .hidden()
                .unwrap()
                .contains(&"given-value-89".to_owned())
        );
    }

    #[test]
    fn loopback_is_127_0_0_1_on_the_port() {
        assert_eq!(loopback(9000), addr("127.0.0.1:9000"));
    }

    async fn carry(peers: &Peers, machine: MachineId, path: &str) -> serde_json::Value {
        let (mut near, far) = crate::sync::Conn::pair();
        let accepting = peers.clone();
        tokio::spawn(async move { accepting.accept(far).await });
        let open = foundry_proto::messages::PeerMessage::Call {
            protocol: foundry_proto::messages::PROTOCOL,
            machine,
            call: foundry_proto::messages::Call {
                path: path.to_owned(),
                content_type: None,
                body: Hex::default(),
            },
        };
        near.send
            .send(serde_json::to_string(&open).unwrap())
            .await
            .unwrap();
        loop {
            let text = near.recv.recv().await.expect("an answer");
            let frame: serde_json::Value = serde_json::from_str(&text).unwrap();
            if frame["type"] == "answer" {
                return frame;
            }
        }
    }

    #[tokio::test]
    async fn the_daemons_peers_carry_to_its_api_only_the_routes_the_api_carries() {
        let data = tempfile::tempdir().unwrap();
        let (me, caller) = (MachineId::random(), MachineId::random());
        let mut store = Store::open(data.path().join("foundry.db")).unwrap();
        let settings = SharedSettings {
            seq: 1,
            machines: [me, caller]
                .into_iter()
                .map(|id| foundry_proto::settings::Machine {
                    id,
                    name: id.to_string(),
                    address: "100.64.0.9".into(),
                    key: Hex::default(),
                })
                .collect(),
            ..SharedSettings::default()
        };
        assert!(store.apply_settings(settings).unwrap());
        let reached = Arc::new(Mutex::new(Vec::new()));
        let seen = reached.clone();
        let api = Router::new().fallback(move |uri: axum::http::Uri| {
            seen.lock().unwrap().push(uri.path().to_owned());
            async { "{}" }
        });
        let listener = tokio::net::TcpListener::bind(addr("127.0.0.1:0"))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, api).await });
        let peers = peers(
            me,
            Arc::new(Mutex::new(store)),
            Arc::new(WsDialer { port: 9 }),
            port,
        );

        let refused = carry(&peers, caller, "/api/state").await;
        assert_eq!(refused["status"], 400, "{refused}");
        let body: Hex = serde_json::from_value(refused["body"].clone()).unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body.bytes()).unwrap();
        assert_eq!(body["reason"], "not_carried", "{body}");

        let carried = carry(&peers, caller, "/api/workspaces").await;
        assert_eq!(carried["status"], 200, "{carried}");
        assert_eq!(*reached.lock().unwrap(), ["/api/workspaces"]);
    }

    fn addr(text: &str) -> SocketAddr {
        text.parse().unwrap()
    }

    #[test]
    fn log_filter_parses_rust_log_and_falls_back_to_info() {
        use tracing::Level;

        let default = log_filter(None);
        assert!(default.would_enable("foundryd", &Level::INFO));
        assert!(!default.would_enable("foundryd", &Level::DEBUG));

        let custom = log_filter(Some("warn,foundryd=debug"));
        assert!(custom.would_enable("foundryd::sync", &Level::DEBUG));
        assert!(!custom.would_enable("hyper", &Level::INFO));
        assert!(custom.would_enable("hyper", &Level::WARN));

        let invalid = log_filter(Some("not=a=valid=level"));
        assert!(invalid.would_enable("foundryd", &Level::INFO));
        assert!(!invalid.would_enable("foundryd", &Level::DEBUG));
    }

    #[tokio::test(start_paused = true)]
    async fn the_attention_list_holds_the_requests_waiting_for_a_machine() {
        use crate::placement::{Queue, WAITING_ALERT_AFTER, Want};
        use crate::raise::Kind;

        let data = tempfile::tempdir().unwrap();
        let me = foundry_proto::ids::MachineId::random();
        let store = Arc::new(Mutex::new(
            Store::open(data.path().join("foundry.db")).unwrap(),
        ));
        let peers = Peers::new(me, store.clone(), Arc::new(WsDialer { port: 9 }));
        let coordinator = Arc::new(crate::coordinator::Coordinator::new(
            me,
            store.clone(),
            peers.clone(),
        ));
        let gateway = Arc::new(gateway::Reader::new(
            None,
            Arc::new(crate::secrets::MemorySecrets::default()),
        ));
        let placements = Arc::new(Queue::new(me));
        let clock: Arc<dyn crate::clock::Clock> = Arc::new(crate::clock::FakeClock::new());
        let freshness = Arc::new(Freshness::new(clock.clone()));
        let webhook = Arc::new(crate::digest::webhook::Failing::default());
        let attention = attention(
            me,
            &store,
            &peers,
            coordinator,
            gateway,
            Arc::new(crate::sessions::account_choice::Login::new(
                Vec::new(),
                None,
            )),
            &placements,
            clock.clone(),
            freshness,
            Arc::new(MarksNothing),
            crate::factory::Trackers::new(
                Arc::new(crate::secrets::MemorySecrets::default()),
                clock,
            ),
            Arc::new(crate::secrets::MemorySecrets::default()),
            Arc::new(crate::factory::Leases::default()),
            Arc::new(crate::session_keys::SessionKeys::new(
                Arc::new(crate::clock::FakeClock::new()),
                Arc::new(crate::session_keys::Http),
                Keys::open(Arc::new(crate::secrets::MemorySecrets::default())).unwrap(),
            )),
            webhook.clone(),
        );
        placements.wait(
            Want {
                project: foundry_proto::ids::ProjectId::random(),
                base: "main".into(),
                name: "fix login".into(),
                model: "opus".into(),
                prompt: None,
                effort: None,
                origin: None,
                limit_minutes: None,
                on_limit: None,
            },
            Vec::new(),
        );
        tokio::time::advance(WAITING_ALERT_AFTER).await;
        let items = attention.items().await.unwrap();
        assert!(
            items.iter().any(|item| item.kind == Kind::PlacementWaiting),
            "{items:?}"
        );
        webhook.stand(true);
        let items = attention.items().await.unwrap();
        assert!(
            items.iter().any(|item| item.kind == Kind::WebhookFailing),
            "{items:?}"
        );
    }

    mod webhook {
        #[test]
        fn one_post_to_the_webhook_has_10_seconds() {
            assert_eq!(super::POST_WITHIN, std::time::Duration::from_secs(10));
        }
    }

    /// A retry reaches GitHub only as a login the store holds a usable token for, and a GitHub
    /// error that echoes that token reaches no answer with it.
    #[test]
    fn a_retry_reaches_github_only_as_a_login_with_a_token_and_hides_that_token() {
        let token = "ghp_0123456789abcdefghijklmnopqrstuvwxyz";
        use crate::secrets::Secrets as _;
        let secrets = crate::secrets::MemorySecrets::default();
        secrets.set("github:octocat", token).unwrap();
        let secrets: Arc<dyn crate::secrets::Secrets> = Arc::new(secrets);
        let retrier = FactoryRetrier {
            trackers: crate::factory::Trackers::new(
                secrets.clone(),
                Arc::new(crate::clock::FakeClock::new()),
            ),
            secrets,
        };
        assert!(retrier.tracker("octocat").is_some());
        assert!(retrier.tracker("nobody").is_none());
        let hidden = retrier.hide(&format!(
            "gh issue edit failed: HTTP 401 for https://x-access-token:{token}@github.com and \
             Bearer {token}"
        ));
        assert!(!hidden.contains(token), "{hidden}");
        assert!(!hidden.contains("0123456789abcdef"), "{hidden}");
        assert!(hidden.contains("HTTP 401"), "{hidden}");
    }

    mod the_director_posting {
        use super::*;
        use crate::factory::github::{DirectorPostings as _, NoPoster};

        fn retrier() -> FactoryRetrier {
            let secrets = crate::secrets::MemorySecrets::default();
            secrets
                .set("github:foundry-director", "ghp_directorTokenValue01234567")
                .unwrap();
            secrets
                .set("github:other-login", "ghp_otherLoginToken0123456789")
                .unwrap();
            let secrets: Arc<dyn crate::secrets::Secrets> = Arc::new(secrets);
            FactoryRetrier {
                trackers: crate::factory::Trackers::new(
                    secrets.clone(),
                    Arc::new(crate::clock::FakeClock::new()),
                ),
                secrets,
            }
        }

        pub(super) fn settings(
            director: &str,
            on: bool,
        ) -> foundry_proto::settings::SharedSettings {
            let mut settings = foundry_proto::settings::SharedSettings::default();
            let id = ProjectId(uuid::Uuid::from_u128(1));
            settings.projects.push(foundry_proto::settings::Project {
                id,
                name: "softfac".into(),
                repo: "https://github.com/rawphp/softfac".into(),
                login: None,
            });
            settings.project_factory.insert(
                id,
                foundry_proto::factory::ProjectFactory {
                    on,
                    logins: vec!["other-login".into()],
                    director: director.into(),
                    ..Default::default()
                },
            );
            settings
        }

        fn never(posting: crate::factory::github::DirectorPosting) -> String {
            match posting.poster() {
                Err(NoPoster::Never(reason)) => reason,
                other => panic!("expected a never, got {other:?}"),
            }
        }

        mod project_connection {
            use super::*;

            #[test]
            fn beside_the_retrier_the_director_posts_as_the_projects_login_whatever_its_field_names()
             {
                for director in ["foundry-director", "", "bad login"] {
                    let posting =
                        retrier().director_posting(&settings(director, true), "RawPHP/softfac");
                    posting.could_post().unwrap();
                    assert_eq!(posting.poster().unwrap().login(), "other-login");
                }
            }
        }

        #[test]
        fn beside_the_retrier_a_repo_no_watched_project_works_never_posts() {
            let reason = never(
                retrier().director_posting(&settings("foundry-director", false), "rawphp/softfac"),
            );
            assert!(reason.contains("rawphp/softfac"), "{reason}");
            let reason = never(
                retrier().director_posting(&settings("foundry-director", true), "rawphp/other"),
            );
            assert!(reason.contains("rawphp/other"), "{reason}");
        }
    }

    mod the_directors_reads {
        use std::sync::atomic::{AtomicU16, Ordering};

        use super::*;
        use crate::factory::director_thread::sight::LookedUp;
        use crate::github_http::{Http, Reply, Request};

        struct GitHubSays(Arc<AtomicU16>);

        impl Http for GitHubSays {
            fn send(&self, request: &Request) -> Result<Reply, String> {
                let app = request.path == "/app";
                Ok(Reply {
                    status: if app {
                        self.0.load(Ordering::SeqCst)
                    } else {
                        503
                    },
                    body: r#"{"id":5972789,"slug":"rawphp-foundry"}"#.into(),
                    more: false,
                })
            }

            fn api(&self) -> &str {
                "fake"
            }
        }

        fn looked_up(app: Option<String>, status: &Arc<AtomicU16>) -> impl Fn() -> LookedUp {
            let secrets = secrets::MemorySecrets::default();
            secrets.set("github:other-login", "ghp_login").unwrap();
            if let Some(app) = app {
                secrets.set("github-app:rawphp", &app).unwrap();
            }
            let secrets: Arc<dyn secrets::Secrets> = Arc::new(secrets);
            let trackers = crate::factory::Trackers::with_app_tokens(
                secrets.clone(),
                Arc::new(crate::clock::FakeClock::new()),
                Arc::new(crate::factory::github::app::AppTokens::new(
                    secrets,
                    Arc::new(GitHubSays(status.clone())),
                    Arc::new(|| 1_795_688_592_000),
                )),
            );
            let look_up = director_github(trackers, Arc::new(|text: &str| text.to_owned()));
            let settings = super::the_director_posting::settings("foundry-director", true);
            let watched = crate::factory::watched(&settings).remove(0);
            move || look_up(&watched, &settings)
        }

        #[test]
        fn a_look_up_of_the_owners_app_that_fails_gives_no_account_until_it_works() {
            let status = Arc::new(AtomicU16::new(503));
            let app = format!("5972789\n{}", secrets::test_app_pem());
            let look_up = looked_up(Some(app), &status);

            let why = look_up().err().unwrap();
            assert!(
                why.starts_with("who the factory is was not read: "),
                "{why}"
            );
            assert!(why.contains("HTTP 503"), "{why}");
            status.store(200, Ordering::SeqCst);

            let (_, identity) = look_up().unwrap().unwrap();
            assert_eq!(identity.logins, ["other-login"]);
            assert_eq!(identity.bots, ["rawphp-foundry[bot]"]);
        }

        #[test]
        fn an_owner_with_no_app_is_its_login_alone() {
            let (_, identity) = looked_up(None, &Arc::default())().unwrap().unwrap();
            assert_eq!(identity.logins, ["other-login"]);
            assert!(identity.bots.is_empty());
        }
    }

    mod the_director_desk {
        use super::*;
        use crate::attention::{Act, Desking as _, Refusal};

        fn desk(on: bool) -> (tempfile::TempDir, FactoryDesk) {
            let data = tempfile::tempdir().unwrap();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let mut settings = super::the_director_posting::settings("foundry-director", on);
            settings.seq = 1;
            assert!(store.apply_settings(settings).unwrap());
            let secrets: Arc<dyn crate::secrets::Secrets> =
                Arc::new(crate::secrets::MemorySecrets::default());
            let desk = FactoryDesk {
                me: foundry_proto::ids::MachineId(uuid::Uuid::from_u128(7)),
                store: Arc::new(Mutex::new(store)),
                leases: Arc::new(crate::factory::Leases::default()),
                trackers: crate::factory::Trackers::new(
                    secrets.clone(),
                    Arc::new(crate::clock::FakeClock::new()),
                ),
                secrets,
            };
            (data, desk)
        }

        fn run() -> foundry_proto::factory::RunId {
            foundry_proto::factory::RunId::new("rawphp/softfac", 12, 1).unwrap()
        }

        fn conflict(refusal: Refusal) -> String {
            match refusal {
                Refusal::Conflict(reason) => reason,
                other => panic!("expected a conflict, got {other:?}"),
            }
        }

        #[test]
        fn a_desk_for_a_repo_no_watched_project_works_refuses_and_changes_nothing() {
            let (_data, desk) = desk(false);
            for act in [Act::Send, Act::Leave] {
                let machine = foundry_proto::ids::MachineId(uuid::Uuid::from_u128(9));
                let reason = conflict(desk.act(&run(), act, machine, "laptop").unwrap_err());
                assert!(reason.contains("rawphp/softfac"), "{reason}");
            }
        }

        #[test]
        fn a_desk_on_a_machine_without_the_projects_lease_refuses_and_says_to_try_again() {
            let (_data, desk) = desk(true);
            for act in [Act::Send, Act::Leave] {
                let machine = foundry_proto::ids::MachineId(uuid::Uuid::from_u128(9));
                let reason = conflict(desk.act(&run(), act, machine, "laptop").unwrap_err());
                assert!(reason.contains("lease"), "{reason}");
                assert!(reason.contains("try again"), "{reason}");
            }
        }

        #[test]
        fn each_refusal_of_the_counter_keeps_its_kind_and_an_unanswered_one_is_no_answer() {
            use crate::factory::runs::directing::Refused;
            let why = || "why".to_string();
            let said = |refused| format!("{:?}", FactoryDesk::refusal(refused));
            assert_eq!(said(Refused::Conflict(why())), r#"Conflict("why")"#);
            assert_eq!(said(Refused::Unavailable(why())), r#"Unavailable("why")"#);
            assert_eq!(said(Refused::Upstream(why())), r#"Upstream("why")"#);
            assert_eq!(said(Refused::Unanswered(why())), r#"NoAnswer("why")"#);
            assert_eq!(said(Refused::Failed(why())), r#"Failed("why")"#);
        }

        #[test]
        fn each_act_reaches_the_counter_as_its_ask_and_an_edited_send_keeps_its_text() {
            use crate::factory::runs::directing::Asked;
            let edited = Act::Edited("Use the softfac-bot token.".into());
            assert_eq!(
                FactoryDesk::asked(&Act::Send, "laptop"),
                Asked::Send { name: "laptop" }
            );
            assert_eq!(
                FactoryDesk::asked(&edited, "laptop"),
                Asked::Edited {
                    name: "laptop",
                    text: "Use the softfac-bot token.",
                }
            );
            assert_eq!(FactoryDesk::asked(&Act::Leave, "laptop"), Asked::Leave);
        }
    }

    /// Marks nothing, for a test of the list that has no sessions.
    struct MarksNothing;

    impl crate::attention::Marks for MarksNothing {
        fn factory_session(&self, _: foundry_proto::ids::SessionId) -> Option<ProjectId> {
            None
        }

        fn factory_workspace(&self, _: foundry_proto::ids::WorkspaceId) -> Option<ProjectId> {
            None
        }
    }

    fn clock_file(seconds: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ahead");
        std::fs::write(&file, seconds).unwrap();
        (dir, file)
    }

    fn fake_base() -> (Arc<crate::clock::FakeClock>, Arc<dyn crate::clock::Clock>) {
        let base = Arc::new(crate::clock::FakeClock::new());
        let dyn_base: Arc<dyn crate::clock::Clock> = base.clone();
        (base, dyn_base)
    }

    #[test]
    fn foundry_clock_ahead_is_ignored_when_the_build_does_not_take_it() {
        let (_dir, file) = clock_file("600");
        let (base, dyn_base) = fake_base();
        base.advance(Duration::from_secs(1));

        let clock = clock_for(Some(file.into_os_string()), false, dyn_base);

        assert_eq!(clock.now(), Duration::from_secs(1));
    }

    #[test]
    fn the_seconds_in_the_clock_ahead_file_are_added_to_each_reading() {
        let (_dir, file) = clock_file("600\n");
        let (base, dyn_base) = fake_base();
        let clock = clock_for(Some(file.clone().into_os_string()), true, dyn_base);

        assert_eq!(clock.now(), Duration::from_secs(600));
        base.advance(Duration::from_secs(5));
        assert_eq!(clock.now(), Duration::from_secs(605));
        std::fs::write(&file, "1200").unwrap();
        assert_eq!(clock.now(), Duration::from_secs(1205));
    }

    #[test]
    fn a_missing_or_unreadable_clock_ahead_file_adds_nothing() {
        let (dir, file) = clock_file("");
        std::fs::remove_file(&file).unwrap();
        let (_, dyn_base) = fake_base();
        let clock = clock_for(Some(file.into_os_string()), true, dyn_base.clone());
        assert_eq!(clock.now(), Duration::ZERO);

        // A folder cannot be read as a file, and text that is no number counts as none.
        let unreadable = clock_for(Some(dir.path().into()), true, dyn_base.clone());
        assert_eq!(unreadable.now(), Duration::ZERO);
        let (_dir, words) = clock_file("ten minutes");
        let words = clock_for(Some(words.into_os_string()), true, dyn_base.clone());
        assert_eq!(words.now(), Duration::ZERO);

        // No variable at all is the base clock.
        assert_eq!(clock_for(None, true, dyn_base).now(), Duration::ZERO);
    }

    #[test]
    fn a_smaller_number_in_the_clock_ahead_file_does_not_move_the_clock_back() {
        let (_dir, file) = clock_file("600");
        let (_, dyn_base) = fake_base();
        let clock = clock_for(Some(file.clone().into_os_string()), true, dyn_base);
        assert_eq!(clock.now(), Duration::from_secs(600));

        std::fs::write(&file, "60").unwrap();
        assert_eq!(clock.now(), Duration::from_secs(600));
        std::fs::write(&file, "nonsense").unwrap();
        assert_eq!(clock.now(), Duration::from_secs(600));
        std::fs::write(&file, "900").unwrap();
        assert_eq!(clock.now(), Duration::from_secs(900));
    }

    /// A release build ignores `FOUNDRY_CLOCK_AHEAD`.
    #[cfg(not(debug_assertions))]
    #[test]
    fn this_release_build_ignores_foundry_clock_ahead() {
        let (_dir, file) = clock_file("600");
        let (_, dyn_base) = fake_base();

        const { assert!(!CLOCK_AHEAD_ALLOWED) };
        let clock = clock_for(Some(file.into_os_string()), CLOCK_AHEAD_ALLOWED, dyn_base);
        assert_eq!(clock.now(), Duration::ZERO);
    }

    /// The debug build the tests run takes it.
    #[cfg(debug_assertions)]
    #[test]
    fn this_debug_build_takes_foundry_clock_ahead() {
        let (_dir, file) = clock_file("600");
        let (_, dyn_base) = fake_base();

        const { assert!(CLOCK_AHEAD_ALLOWED) };
        let clock = clock_for(Some(file.into_os_string()), CLOCK_AHEAD_ALLOWED, dyn_base);
        assert_eq!(clock.now(), Duration::from_secs(600));
    }

    mod open_files {
        use nix::sys::resource::{Resource, getrlimit};

        use super::*;

        #[test]
        fn the_soft_limit_is_raised_to_10240_or_the_hard_limit_and_never_lowered() {
            assert_eq!(open_files_target(256, u64::MAX), Some(10240));
            assert_eq!(open_files_target(1024, 524288), Some(10240));
            assert_eq!(open_files_target(256, 4096), Some(4096));
            assert_eq!(open_files_target(10240, 10240), None);
            assert_eq!(open_files_target(65536, u64::MAX), None);
        }

        #[test]
        fn raising_the_open_files_leaves_a_soft_limit_of_at_least_the_target() {
            raise_open_files();
            let (soft, hard) = getrlimit(Resource::RLIMIT_NOFILE).unwrap();
            assert!(soft >= hard.min(10240), "soft {soft}, hard {hard}");
        }
    }

    mod gateway_url_at_start {
        use super::*;

        fn unreadable() -> SecretsError {
            SecretsError::Unreadable {
                path: PathBuf::from("/home/x/secrets.json"),
            }
        }

        #[test]
        fn a_store_that_cannot_be_read_is_logged_as_sessions_refused_not_as_their_own_login() {
            let said = start_said(Err(unreadable()), Some(Ok(None)));
            assert_eq!(
                said,
                Some((
                    tracing::Level::WARN,
                    format!(
                        "sessions cannot start until the secret {GATEWAY_URL} can be read: {}",
                        unreadable()
                    )
                ))
            );
        }

        #[test]
        fn no_url_anywhere_is_logged_as_their_own_login() {
            assert_eq!(
                start_said(Ok(None), Some(Ok(None))),
                Some((
                    tracing::Level::INFO,
                    "sessions run on Claude Code's own login: FOUNDRY_GATEWAY_URL is not set"
                        .to_owned()
                ))
            );
        }

        #[test]
        fn a_key_with_no_url_is_logged_as_unused() {
            assert_eq!(
                start_said(Ok(None), Some(Ok(Some("k".to_owned())))),
                Some((
                    tracing::Level::WARN,
                    format!(
                        "the secret {GATEWAY} is set but FOUNDRY_GATEWAY_URL is not, so the key is not used"
                    )
                ))
            );
        }

        #[test]
        fn a_url_and_a_key_log_nothing() {
            assert_eq!(
                start_said(
                    Ok(Some("http://127.0.0.1:9".to_owned())),
                    Some(Ok(Some("k".to_owned())))
                ),
                None
            );
        }

        #[test]
        fn a_store_whose_last_read_held_no_url_is_logged_as_their_own_login() {
            use std::os::unix::fs::PermissionsExt as _;
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("secrets.json");
            let secrets = secrets::Kept::new(Arc::new(secrets::FileSecrets::new(path.clone())));
            assert_eq!(
                crate::gateway::url_from(None, Some(&secrets)).unwrap(),
                None
            );
            std::fs::write(&path, "not json").unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

            let url =
                crate::gateway::url_now(None, Some(&secrets)).map(|url| url.map(|(url, _)| url));
            assert_eq!(
                start_said(url, Some(Ok(None))).map(|(level, _)| level),
                Some(tracing::Level::INFO)
            );
        }
    }

    mod gateway_keys {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use foundry_proto::factory::KeysMode;

        use super::*;

        const PORT: u16 = 17_434;
        const URL: &str = "http://127.0.0.1:9/gateway";

        struct NoGatewayRead {
            inner: secrets::MemorySecrets,
            reads: Arc<AtomicUsize>,
        }

        impl Secrets for NoGatewayRead {
            fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
                if name == GATEWAY || name == secrets::GATEWAY_MANAGEMENT {
                    self.reads.fetch_add(1, Ordering::SeqCst);
                    return Err(SecretsError::Unreadable {
                        path: PathBuf::from("/home/x/secrets.json"),
                    });
                }
                self.inner.get(name)
            }
            fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
                self.inner.set(name, value)
            }
            fn update(&self, name: &str, edit: secrets::Edit<'_>) -> Result<(), SecretsError> {
                self.inner.update(name, edit)
            }
            fn names(&self) -> Result<Vec<String>, SecretsError> {
                self.inner.names()
            }
        }

        fn mode_of(value: &str) -> Result<KeysMode, DaemonError> {
            keys_mode(Some(OsString::from(value)))
        }

        async fn started(keys: KeysMode) -> (Result<Node, DaemonError>, usize, String) {
            let dir = tempfile::tempdir().unwrap();
            started_in(dir.path(), keys).await
        }

        async fn started_in(
            home: &Path,
            keys: KeysMode,
        ) -> (Result<Node, DaemonError>, usize, String) {
            let (node, reads, text) = started_with(home, keys, URL).await;
            (node, reads.load(Ordering::SeqCst), text)
        }

        async fn started_with(
            home: &Path,
            keys: KeysMode,
            url: &str,
        ) -> (Result<Node, DaemonError>, Arc<AtomicUsize>, String) {
            make_home(&home.join("data")).unwrap();
            let reads = Arc::new(AtomicUsize::new(0));
            let logged = crate::test_log::Logged::default();
            let node = {
                let _capture = logged.capture();
                build(NodeConfig {
                    home: home.join("data"),
                    port: PORT,
                    secrets: shared_store(NoGatewayRead {
                        inner: secrets::MemorySecrets::default(),
                        reads: reads.clone(),
                    }),
                    exe: home.join("foundryd"),
                    holder: home.join("foundry-holder"),
                    claude_json: home.join(".claude.json"),
                    gateway_url: Some(url.into()),
                    gateway_keys: keys,
                    clock: clock::system(),
                    sandbox: None,
                    seams: Seams::default(),
                })
                .await
            };
            (node, reads, logged.text())
        }

        #[test]
        fn each_of_the_three_values_names_its_mode() {
            assert_eq!(mode_of("issued").unwrap(), KeysMode::Issued);
            assert_eq!(
                mode_of("issued-or-static").unwrap(),
                KeysMode::IssuedOrStatic
            );
            assert_eq!(mode_of("static").unwrap(), KeysMode::Static);
        }

        #[test]
        fn the_start_reads_the_mode_from_foundry_gateway_keys_alone() {
            let only = |name: &'static str| {
                move |asked: &str| (asked == name).then(|| OsString::from("issued"))
            };
            assert_eq!(
                keys_from(only("FOUNDRY_GATEWAY_KEYS")).unwrap(),
                KeysMode::Issued
            );
            assert_eq!(
                keys_from(only("FOUNDRY_GATEWAY_URL")).unwrap(),
                KeysMode::Static
            );
            let typo =
                |asked: &str| (asked == "FOUNDRY_GATEWAY_KEYS").then(|| OsString::from("isued"));
            assert!(keys_from(typo).is_err());
        }

        #[test]
        fn the_config_the_start_hands_to_build_carries_the_mode_it_read() {
            let dir = tempfile::tempdir().unwrap();
            let config_for = |value: &'static str| {
                let home = dir.path().as_os_str().to_owned();
                node_config(
                    dir.path().join("data"),
                    PORT,
                    shared_store(secrets::MemorySecrets::default()),
                    dir.path().join("foundryd"),
                    move |asked: &str| match asked {
                        "FOUNDRY_GATEWAY_KEYS" => Some(OsString::from(value)),
                        "FOUNDRY_GATEWAY_URL" => Some(OsString::from(URL)),
                        "HOME" => Some(home.clone()),
                        _ => None,
                    },
                )
            };
            for (value, keys) in [
                ("issued", KeysMode::Issued),
                ("issued-or-static", KeysMode::IssuedOrStatic),
                ("static", KeysMode::Static),
            ] {
                let config = config_for(value).unwrap();
                assert_eq!(config.gateway_keys, keys, "{value}");
                assert_eq!(config.gateway_url.as_deref(), Some(URL));
                assert_eq!(config.holder, dir.path().join("foundry-holder"));
                assert_eq!(config.claude_json, dir.path().join(".claude.json"));
                assert_eq!(config.seams.tailscale, Some(tailscale_cli()));
            }
            assert!(matches!(config_for("isued"), Err(DaemonError::KeysMode)));
        }

        async fn held_reported(node: &mut Node) -> Option<foundry_proto::factory::MachineHeld> {
            let at = node
                .services
                .iter()
                .position(|(name, _)| *name == "the logins and skill this machine holds")
                .unwrap();
            let (_, held) = node.services.swap_remove(at);
            let task = tokio::spawn(held);
            let mut reported = None;
            for _ in 0..2_000 {
                reported = crate::lock::lock(&node.store).held(node.me).unwrap();
                if reported.is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            task.abort();
            reported
        }

        async fn pool_of(epoch: u64) -> String {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/gateway", listener.local_addr().unwrap());
            let app = Router::new().route(
                "/gateway/v0/foundry/pool",
                axum::routing::get(move || async move {
                    axum::Json(serde_json::json!({
                        "version": 1,
                        "keys_epoch": epoch,
                        "enrolled_machines": [],
                        "fleet": { "state": "free", "horizon": null },
                    }))
                }),
            );
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            url
        }

        #[tokio::test]
        async fn an_issued_daemon_reads_health_and_reports_the_epoch_with_no_read_of_a_gateway_key()
        {
            let dir = tempfile::tempdir().unwrap();
            let url = pool_of(7).await;
            let (node, reads, text) = started_with(dir.path(), KeysMode::Issued, &url).await;
            let mut node = node.unwrap();
            node.gateway.read_once().await;
            assert_eq!(node.gateway.health(), Some(gateway::Health::Healthy));
            let held = held_reported(&mut node).await.unwrap();
            assert_eq!(held.session_keys.unwrap().epoch, Some(7));
            assert_eq!(reads.load(Ordering::SeqCst), 0, "{text}");
        }

        #[tokio::test]
        async fn an_issued_or_static_daemon_reads_health_from_the_pool_too() {
            let dir = tempfile::tempdir().unwrap();
            let url = pool_of(7).await;
            let (node, _, _) = started_with(dir.path(), KeysMode::IssuedOrStatic, &url).await;
            let node = node.unwrap();
            node.gateway.read_once().await;
            assert_eq!(node.gateway.health(), Some(gateway::Health::Healthy));
            assert_eq!(
                node.gateway.pool_reading().map(|pool| pool.keys_epoch),
                Some(7)
            );
        }

        #[tokio::test]
        async fn the_held_loop_reports_the_mode_the_start_was_given() {
            for keys in [KeysMode::Issued, KeysMode::IssuedOrStatic, KeysMode::Static] {
                let dir = tempfile::tempdir().unwrap();
                let (node, _, _) = started_in(dir.path(), keys).await;
                let reported = held_reported(&mut node.unwrap()).await;
                assert_eq!(
                    reported.and_then(|held| held.session_keys),
                    Some(foundry_proto::factory::SessionKeys {
                        mode: keys,
                        epoch: None,
                        refused: None,
                    }),
                    "{keys:?}"
                );
            }
        }

        struct Revokes;

        impl crate::session_keys::Transport for Revokes {
            fn post(
                &self,
                _: &str,
                _: &[(&'static str, String)],
                _: &[u8],
            ) -> Result<crate::session_keys::Answer, crate::session_keys::Unreached> {
                Ok(crate::session_keys::Answer {
                    status: 403,
                    retry_after: None,
                    body: br#"{"error":"revoked"}"#.to_vec(),
                })
            }
        }

        fn revoke_in(data: &Path) {
            make_home(data).unwrap();
            let keys = crate::session_keys::SessionKeys::new(
                clock::system(),
                Arc::new(Revokes),
                Keys::open(Arc::new(secrets::MemorySecrets::default())).unwrap(),
            )
            .with_mode(KeysMode::IssuedOrStatic, data);
            let refused = keys.start(URL, "s-1", None).unwrap_err();
            assert_eq!(refused.why, crate::session_keys::Refusal::Revoked);
        }

        async fn raised(node: &Node) -> Vec<String> {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let at = listener.local_addr().unwrap();
            let app = node.app.clone();
            let served = tokio::spawn(async move { axum::serve(listener, app).await });
            let body = tokio::task::spawn_blocking(move || {
                ureq::get(format!("http://{at}/api/attention"))
                    .call()
                    .unwrap()
                    .body_mut()
                    .read_to_string()
                    .unwrap()
            })
            .await
            .unwrap();
            served.abort();
            let body: serde_json::Value = serde_json::from_str(&body).unwrap();
            let items = body["items"].as_array().unwrap();
            items
                .iter()
                .map(|item| item["kind"].as_str().unwrap().to_owned())
                .collect()
        }

        #[tokio::test]
        async fn a_revoke_kept_before_the_start_is_raised_and_reported_under_the_opt_in_alone() {
            for (keys, stands) in [(KeysMode::IssuedOrStatic, true), (KeysMode::Issued, false)] {
                let dir = tempfile::tempdir().unwrap();
                revoke_in(&dir.path().join("data"));
                let (node, _, _) = started_in(dir.path(), keys).await;
                let mut node = node.unwrap();
                let raised = raised(&node).await;
                assert_eq!(
                    raised.iter().any(|kind| kind == "gateway_refuses_keys"),
                    stands,
                    "{raised:?}"
                );
                assert_eq!(
                    held_reported(&mut node)
                        .await
                        .and_then(|held| held.session_keys)
                        .unwrap()
                        .refused
                        .as_deref(),
                    stands.then_some("revoked")
                );
            }
        }

        #[test]
        fn absent_and_empty_are_static() {
            assert_eq!(keys_mode(None).unwrap(), KeysMode::Static);
            assert_eq!(mode_of("").unwrap(), KeysMode::Static);
        }

        #[test]
        fn a_typo_stops_the_start_with_a_line_naming_the_variable_and_the_three_values() {
            for typo in ["isued", "issued_or_static", "Issued", " static"] {
                let error = mode_of(typo).expect_err(typo).to_string();
                for named in [
                    "FOUNDRY_GATEWAY_KEYS",
                    "issued",
                    "issued-or-static",
                    "static",
                ] {
                    assert!(error.contains(named), "{typo}: {error}");
                }
            }
        }

        #[test]
        fn the_line_for_a_typo_never_repeats_the_value() {
            let error = mode_of("sk-pasted-by-mistake").unwrap_err().to_string();
            assert!(!error.contains("sk-pasted"), "{error}");
        }

        #[test]
        fn a_value_that_is_not_unicode_stops_the_start() {
            use std::os::unix::ffi::OsStringExt;
            let value = OsString::from_vec(vec![0x69, 0xff]);
            assert!(keys_mode(Some(value)).is_err());
        }

        #[tokio::test]
        async fn an_issued_start_reads_no_gateway_secret_and_starts_on_a_store_that_fails_it() {
            let (node, reads, text) = started(KeysMode::Issued).await;
            assert!(node.is_ok(), "{:?}", node.err());
            assert_eq!(reads, 0, "{text}");
            assert!(!text.contains("WARN"), "{text}");
        }

        #[tokio::test]
        async fn a_static_start_reads_the_gateway_secret_as_today() {
            for keys in [KeysMode::Static, KeysMode::IssuedOrStatic] {
                let (node, reads, text) = started(keys).await;
                assert!(node.is_ok(), "{:?}", node.err());
                assert!(reads > 0, "{keys:?}");
                assert!(
                    text.contains(&format!(
                        "sessions cannot start: the secret {GATEWAY} cannot be read"
                    )),
                    "{keys:?}: {text}"
                );
            }
        }

        #[tokio::test]
        async fn the_start_logs_the_mode() {
            for (keys, said) in [
                (KeysMode::Issued, "issued"),
                (KeysMode::IssuedOrStatic, "issued-or-static"),
                (KeysMode::Static, "static"),
            ] {
                let (_, _, text) = started(keys).await;
                let line = format!("gateway key mode: {said} (FOUNDRY_GATEWAY_KEYS)");
                assert!(text.contains(&line), "{keys:?}: {text}");
            }
        }

        #[test]
        fn an_issued_start_with_a_url_logs_nothing_about_the_key() {
            assert_eq!(start_said(Ok(Some(URL.to_owned())), None), None);
        }

        #[test]
        fn an_issued_start_with_no_url_runs_on_their_own_login() {
            assert_eq!(
                start_said(Ok(None), None).map(|(level, _)| level),
                Some(tracing::Level::INFO)
            );
        }
    }

    mod a_service_whose_path_lacks_the_users_local_bin {
        use std::os::unix::fs::PermissionsExt as _;
        use std::process::{Child, Command, Stdio};
        use std::time::Instant;

        use nix::sys::signal::{Signal, kill};
        use nix::unistd::Pid;
        use serde_json::{Value, json};
        use tempfile::TempDir;

        use super::*;

        const CHILD: &str = "daemon::tests::a_service_whose_path_lacks_the_users_local_bin::runs_the_daemon_the_next_test_starts";
        const INSTALLER: &str = "FOUNDRY_TEST_STAND_IN_INSTALLER";
        const KEPT: [(&str, &str); 2] = [
            ("FOUNDRY_HOME", "FOUNDRY_TEST_KEPT_HOME"),
            ("FOUNDRY_PORT", "FOUNDRY_TEST_KEPT_PORT"),
        ];
        const WAIT: Duration = Duration::from_secs(45);

        const INSTALLS_CODEX: &str = r#"mkdir -p "$HOME/.local/bin"
cat > "$HOME/.local/bin/codex" <<'CODEX'
#!/bin/sh
case "$*" in
login) echo signed-in > "$CODEX_HOME/auth.json" ;;
'login status') [ -f "$CODEX_HOME/auth.json" ] ;;
*--version) echo 'codex-cli 0.179.0' ;;
*) exit 64 ;;
esac
CODEX
chmod 755 "$HOME/.local/bin/codex"
"#;

        const INSTALLS_GROK: &str = r#"bin="${GROK_BIN_DIR:-$HOME/.grok/bin}"
mkdir -p "$bin"
cat > "$bin/grok" <<'GROK'
#!/bin/sh
case "$*" in
'login --oauth') echo '{"signed":"in"}' > "$GROK_HOME/auth.json" ;;
*--version) echo 'grok 1.0.116 (d45bc0d81417)' ;;
*) exit 64 ;;
esac
GROK
chmod 755 "$bin/grok"
"#;

        #[test]
        fn runs_the_daemon_the_next_test_starts() {
            let Some(script) = std::env::var_os(INSTALLER) else {
                return;
            };
            for (name, kept) in KEPT {
                let value = std::env::var_os(kept).unwrap();
                // SAFETY: the parent runs this one test with `--test-threads=1`, so no other
                // thread reads or writes the environment.
                unsafe { std::env::set_var(name, value) };
            }
            let latest = Latest::stand_in("http://127.0.0.1:9");
            start(Installers::stand_in(Path::new(&script)), latest).unwrap();
        }

        struct Service {
            port: u16,
            child: Child,
            log: PathBuf,
            sign_in: Option<String>,
        }

        impl Drop for Service {
            fn drop(&mut self) {
                if let Some(sign_in) = &self.sign_in {
                    self.send("POST", &format!("{sign_in}/cancel"), None);
                }
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
        }

        impl Service {
            fn on(root: &Path, port: u16) -> Self {
                let child = Command::new(root.join("bin/foundryd"))
                    .args([CHILD, "--exact", "--nocapture", "--test-threads=1"])
                    .env(
                        "PATH",
                        format!("{}:/usr/bin:/bin", root.join("tools").display()),
                    )
                    .env("HOME", root.join("home"))
                    .env("SHELL", "/bin/sh")
                    .env(KEPT[0].1, root.join("data"))
                    .env(KEPT[1].1, port.to_string())
                    .env("FOUNDRY_SECRETS", "file")
                    .env("FOUNDRY_TAILSCALE", root.join("tailscale"))
                    .env(INSTALLER, root.join("install.sh"))
                    .env_remove("CLAUDE_CONFIG_DIR")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(std::fs::File::create(root.join("log")).unwrap())
                    .spawn()
                    .unwrap();
                Self {
                    port,
                    child,
                    log: root.join("log"),
                    sign_in: None,
                }
            }

            fn started(root: &Path) -> Self {
                for _ in 0..5 {
                    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                    let port = free.local_addr().unwrap().port();
                    drop(free);
                    let mut service = Self::on(root, port);
                    let up = wait_for("the daemon to answer or stop", || {
                        if service.child.try_wait().unwrap().is_some() {
                            return Some(false);
                        }
                        service.call("GET", "/api/state", None).map(|_| true)
                    });
                    if up {
                        return service;
                    }
                }
                let log = std::fs::read_to_string(root.join("log")).unwrap_or_default();
                panic!("the daemon did not start: {log}");
            }

            fn call(&self, method: &str, path: &str, body: Option<Value>) -> Option<Value> {
                let (status, text) = self.send(method, path, body)?;
                let log = std::fs::read_to_string(&self.log).unwrap_or_default();
                assert!(status < 300, "{method} {path}: {status} {text}\n{log}");
                serde_json::from_str(&text).ok()
            }

            fn send(&self, method: &str, path: &str, body: Option<Value>) -> Option<(u16, String)> {
                let agent = ureq::Agent::new_with_config(
                    ureq::Agent::config_builder()
                        .timeout_global(Some(Duration::from_secs(10)))
                        .http_status_as_error(false)
                        .build(),
                );
                let url = format!("http://127.0.0.1:{}{path}", self.port);
                let sent = match (method, body) {
                    ("POST", Some(body)) => agent.post(&url).send_json(body),
                    ("POST", None) => agent.post(&url).send_empty(),
                    _ => agent.get(&url).call(),
                };
                let mut answer = sent.ok()?;
                let text = answer.body_mut().read_to_string().ok()?;
                Some((answer.status().as_u16(), text))
            }

            fn state(&self) -> Value {
                self.call("GET", "/api/state", None).unwrap()
            }
        }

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

        fn machine_with_a_bare_home(installs: &str) -> TempDir {
            let root = tempfile::Builder::new()
                .prefix("fd")
                .tempdir_in(crate::test_temp::test_temp_root())
                .unwrap();
            let at = |name: &str| root.path().join(name);
            let tests = std::env::current_exe().unwrap();
            let holder = tests.ancestors().nth(2).unwrap().join("foundry-holder");
            assert!(holder.exists(), "{} is not built", holder.display());
            std::fs::create_dir(at("bin")).unwrap();
            std::fs::create_dir(at("home")).unwrap();
            make_home(&at("data")).unwrap();
            for (from, to) in [(&tests, "bin/foundryd"), (&holder, "bin/foundry-holder")] {
                if std::fs::hard_link(from, at(to)).is_err() {
                    std::fs::copy(from, at(to)).unwrap();
                }
            }
            std::fs::write(at("install.sh"), installs).unwrap();
            std::fs::write(at("tailscale"), "#!/bin/sh\nexit 1\n").unwrap();
            let runs = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(at("tailscale"), runs).unwrap();
            root
        }

        fn held(state: &Value, machine: &str, provider: &str) -> Option<bool> {
            let held = state["held"].get(machine)?;
            let agents = held["agents"].as_array().cloned().unwrap_or_default();
            Some(agents.iter().any(|agent| agent["provider"] == provider))
        }

        #[test]
        fn reports_the_skills_and_the_review_gate_under_its_own_home() {
            let root = machine_with_a_bare_home("exit 1\n");
            let at = |name: &str| root.path().join(name);
            for folder in [
                "tools",
                "home/.claude/skills",
                "checkout/review_gate",
                "checkout/skills/review-gate",
            ] {
                std::fs::create_dir_all(at(folder)).unwrap();
            }
            std::fs::write(at("checkout/review_gate/__main__.py"), "").unwrap();
            std::fs::write(
                at("checkout/skills/review-gate/SKILL.md"),
                "---\nname: review-gate\ndescription: Reviews a branch.\n---\n",
            )
            .unwrap();
            std::os::unix::fs::symlink(
                at("checkout/skills/review-gate"),
                at("home/.claude/skills/review-gate"),
            )
            .unwrap();
            std::fs::write(
                at("tools/python3"),
                "#!/bin/sh\n[ \"$1\" = --version ] && echo 'Python 3.11.4' || echo --poster\n",
            )
            .unwrap();
            let runs = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(at("tools/python3"), runs).unwrap();

            let service = Service::started(root.path());
            let me = service.call("GET", "/api/machines", None).unwrap();
            let machine = me["me"].as_str().unwrap().to_owned();
            let held = wait_for("the machine to report that it can review", || {
                let held = service.state()["held"].get(&machine).cloned()?;
                (held["review"] == true).then_some(held)
            });
            assert_eq!(
                held["hub"],
                json!([{"name": "review-gate", "description": "Reviews a branch."}]),
                "{held}"
            );
        }

        #[test]
        fn installs_codex_signs_in_and_reports_it_without_a_restart() {
            installs_signs_in_and_reports("codex", INSTALLS_CODEX);
        }

        #[test]
        fn installs_grok_signs_in_and_reports_it_without_a_restart() {
            installs_signs_in_and_reports("grok", INSTALLS_GROK);
        }

        fn installs_signs_in_and_reports(provider: &str, installs: &str) {
            let root = machine_with_a_bare_home(installs);
            let mut service = Service::started(root.path());
            let me = service.call("GET", "/api/machines", None).unwrap();
            let machine = me["me"].as_str().unwrap().to_owned();
            let lacks = wait_for("what the machine holds", || {
                held(&service.state(), &machine, provider)
            });
            assert!(
                !lacks,
                "the machine has {provider} before anything installs it"
            );

            let sign_ins = format!("/api/machines/{machine}/accounts/sign-in");
            let asked = json!({"provider": provider, "label": "Work"});
            let started = service.call("POST", &sign_ins, Some(asked)).unwrap();
            let sign_in = format!("{sign_ins}/{}", started["sign_in"].as_str().unwrap());
            service.sign_in = Some(sign_in.clone());
            let outcome = wait_for("the sign-in to end", || {
                let outcome = service.call("POST", &sign_in, None)?;
                (outcome["state"] != "pending").then_some(outcome)
            });
            assert_eq!(outcome["state"], "signed_in", "{outcome}");

            wait_for("the machine to report what it installed", || {
                held(&service.state(), &machine, provider)?.then_some(())
            });
            let state = service.state();
            let accounts: Vec<&Value> = state["accounts"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|account| account["email"] == "Work")
                .collect();
            assert_eq!(accounts.len(), 1, "{state}");
            assert_eq!(accounts[0]["status"], "ready", "{state}");

            kill(
                Pid::from_raw(service.child.id().try_into().unwrap()),
                Signal::SIGTERM,
            )
            .unwrap();
            let exit = wait_for("the daemon to stop", || service.child.try_wait().unwrap());
            assert!(exit.success(), "{exit}");
        }
    }

    mod built_node {
        use super::*;

        const PORT: u16 = 17_433;

        fn config(home: &Path) -> NodeConfig {
            NodeConfig {
                home: home.join("data"),
                port: PORT,
                secrets: shared_store(secrets::MemorySecrets::default()),
                exe: home.join("foundryd"),
                holder: home.join("foundry-holder"),
                claude_json: home.join(".claude.json"),
                gateway_url: None,
                gateway_keys: KeysMode::Static,
                clock: clock::system(),
                sandbox: None,
                seams: Seams::default(),
            }
        }

        async fn built(home: &Path) -> Node {
            build(config(home)).await.unwrap()
        }

        #[tokio::test]
        async fn a_built_nodes_project_defaults_service_seeds_them() {
            let home = tempfile::tempdir().unwrap();
            std::fs::create_dir(home.path().join("data")).unwrap();
            let mut node = built(home.path()).await;
            {
                let mut store = node.store.lock().unwrap();
                let mut held = store.settings().unwrap();
                held.seq += 1;
                held.projects = vec![foundry_proto::settings::Project {
                    id: ProjectId::random(),
                    name: "p".into(),
                    repo: "https://github.com/acme/p.git".into(),
                    login: None,
                }];
                store.apply_settings(held).unwrap();
            }
            let at = node
                .services
                .iter()
                .position(|(name, _)| *name == "the project defaults")
                .unwrap();
            let (_, keeping) = node.services.swap_remove(at);
            let task = tokio::spawn(keeping);
            let seeded = || {
                let held = node.store.lock().unwrap().settings().unwrap();
                held.factory
                    .is_some_and(|factory| factory.project_defaults.is_some())
            };
            assert!(!seeded());
            tokio::time::pause();
            for _ in 0..5 {
                tokio::time::sleep(crate::coordinator::KEEP_DEFAULTS_EVERY).await;
                if seeded() {
                    break;
                }
            }
            task.abort();
            assert!(seeded());
        }

        async fn built_with(
            home: &Path,
            holder: PathBuf,
            gateway_url: Option<String>,
            seams: Seams,
        ) -> Node {
            build(NodeConfig {
                holder,
                gateway_url,
                seams,
                ..config(home)
            })
            .await
            .unwrap()
        }

        fn binary(name: &str) -> PathBuf {
            let exe = std::env::current_exe().unwrap();
            let path = exe.parent().and_then(Path::parent).unwrap().join(name);
            assert!(path.exists(), "{} is not built", path.display());
            path
        }

        fn assert_runs_codex_as(node: &Node, command: &[String]) {
            assert_eq!(node.sessions.codex(), command, "a session");
            assert_eq!(
                node.sessions.login().codex(),
                Some(command),
                "the login check"
            );
            assert_eq!(node.sign_ins.codex(), Some(command), "a sign-in");
        }

        #[tokio::test]
        async fn a_sign_in_and_the_login_check_share_one_default_location() {
            let dir = tempfile::tempdir_in(crate::test_temp::test_temp_root()).unwrap();
            std::fs::create_dir(dir.path().join("data")).unwrap();
            let seams = Seams {
                user_home: Some(dir.path().to_path_buf()),
                ..Seams::default()
            };
            let node = built_with(dir.path(), binary("foundry-holder"), None, seams).await;

            let there = dir.path().join(".claude");
            assert_eq!(node.sessions.login().default_dir(), Some(there.clone()));
            assert_eq!(node.sign_ins.default_dir(), Some(there.as_path()));
        }

        #[tokio::test]
        async fn the_codex_command_is_codex_unless_a_seam_names_another() {
            let dir = tempfile::tempdir_in(crate::test_temp::test_temp_root()).unwrap();
            std::fs::create_dir(dir.path().join("data")).unwrap();
            let node = built(dir.path()).await;
            assert_runs_codex_as(&node, &["codex".to_owned()]);

            let other = tempfile::tempdir_in(crate::test_temp::test_temp_root()).unwrap();
            std::fs::create_dir(other.path().join("data")).unwrap();
            let named = vec!["fake-codex".to_owned(), "--script".to_owned()];
            let seams = Seams {
                codex: Some(named.clone()),
                ..Seams::default()
            };
            let home = other.path();
            let node = built_with(home, home.join("foundry-holder"), None, seams).await;
            assert_runs_codex_as(&node, &named);
        }

        mod the_grok_command {
            use std::os::unix::fs::PermissionsExt as _;

            use foundry_proto::factory::Provider;

            use super::*;
            use crate::accounts::antigravity_sign_in::until;

            #[tokio::test]
            async fn is_grok_unless_a_seam_names_another() {
                let dir = tempfile::tempdir().unwrap();
                make_home(&dir.path().join("data")).unwrap();
                let node = built(dir.path()).await;
                assert_eq!(node.sign_ins.grok(), Some(["grok".to_owned()].as_slice()));

                let other = tempfile::tempdir().unwrap();
                make_home(&other.path().join("data")).unwrap();
                let named = vec!["fake-grok".to_owned(), "--script".to_owned()];
                let seams = Seams {
                    grok: Some(named.clone()),
                    ..Seams::default()
                };
                let home = other.path();
                let node = built_with(home, home.join("foundry-holder"), None, seams).await;
                assert_eq!(node.sign_ins.grok(), Some(named.as_slice()));
            }

            #[tokio::test]
            async fn reaches_the_record_of_what_a_built_node_holds() {
                let dir = tempfile::tempdir().unwrap();
                let home = dir.path();
                make_home(&home.join("data")).unwrap();
                let grok = home.join("grok");
                std::fs::write(&grok, "#!/bin/sh\necho 'grok 1.0.116 (d45bc0d81417)'\n").unwrap();
                std::fs::set_permissions(&grok, std::fs::Permissions::from_mode(0o755)).unwrap();
                let none = |name: &str| Some(vec![home.join(name).display().to_string()]);
                let seams = Seams {
                    claude: Some(vec!["false".into()]),
                    codex: none("no-codex"),
                    agy: none("no-agy"),
                    grok: none("grok"),
                    ..Seams::default()
                };
                let node = built_with(home, home.join("foundry-holder"), None, seams).await;
                let (_, watch) = node
                    .services
                    .into_iter()
                    .find(|(name, _)| *name == "the logins and skill this machine holds")
                    .unwrap();
                let watch = tokio::spawn(watch);

                until("the machine holds grok", || {
                    let held = node.store.lock().unwrap().held(node.me).unwrap();
                    held.is_some_and(|held| {
                        matches!(held.agents.as_slice(), [agent]
                            if agent.provider == Provider::Grok
                                && agent.version.as_deref() == Some("1.0.116"))
                    })
                })
                .await;
                watch.abort();
            }
        }

        mod the_installers {
            use super::*;

            #[tokio::test]
            async fn are_the_vendors_own_unless_a_seam_names_others() {
                let dir = tempfile::tempdir().unwrap();
                make_home(&dir.path().join("data")).unwrap();
                let node = built(dir.path()).await;
                assert_eq!(node.sign_ins.installers(), Some(&INSTALLERS));

                let other = tempfile::tempdir().unwrap();
                make_home(&other.path().join("data")).unwrap();
                let named = Installers::stand_in(&other.path().join("install.sh"));
                let seams = Seams {
                    installers: Some(named.clone()),
                    ..Seams::default()
                };
                let home = other.path();
                let node = built_with(home, home.join("foundry-holder"), None, seams).await;
                assert_eq!(node.sign_ins.installers(), Some(&named));
            }
        }

        mod an_agent_clis_update {
            use std::os::unix::fs::PermissionsExt as _;

            use axum::routing::get;
            use foundry_proto::factory::{CliUpdate, MachineHeld, Provider};

            use super::*;
            use crate::accounts::antigravity_sign_in::until;

            struct Case {
                provider: Provider,
                prints: &'static str,
                installed: &'static str,
                latest: &'static str,
                answer: &'static str,
            }

            #[tokio::test]
            async fn is_offered_in_the_record_run_by_the_route_and_gone_once_it_is_installed() {
                drives(Case {
                    provider: Provider::Codex,
                    prints: "codex-cli $(cat installed)",
                    installed: "0.179.0",
                    latest: "0.180.0",
                    answer: r#"{"tag_name":"rust-v0.180.0"}"#,
                })
                .await;
            }

            #[tokio::test]
            async fn of_claude_code_is_read_again_from_a_file_that_did_not_change() {
                drives(Case {
                    provider: Provider::Claude,
                    prints: "$(cat installed) (Claude Code)",
                    installed: "2.1.357",
                    latest: "2.1.358",
                    answer: "2.1.358\n",
                })
                .await;
            }

            #[tokio::test]
            async fn of_antigravity_is_read_again_from_a_file_that_did_not_change() {
                drives(Case {
                    provider: Provider::Antigravity,
                    prints: "$(cat installed)",
                    installed: "1.9.9",
                    latest: "1.10.0",
                    answer: r#"{"version":"1.10.0"}"#,
                })
                .await;
            }

            #[tokio::test]
            async fn of_grok_is_read_again_from_a_file_that_did_not_change() {
                drives(Case {
                    provider: Provider::Grok,
                    prints: "grok $(cat installed) (d45bc0d81417)",
                    installed: "1.0.121",
                    latest: "1.0.122",
                    answer: "1.0.122",
                })
                .await;
            }

            #[tokio::test]
            async fn keeps_the_built_daemon_from_installing_a_release_until_it_ends() {
                let dir = tempfile::tempdir().unwrap();
                let home = dir.path();
                let go = home.join("go");
                let machine = Machine::on(
                    home,
                    &Case {
                        provider: Provider::Codex,
                        prints: "codex-cli $(cat installed)",
                        installed: "0.179.0",
                        latest: "0.180.0",
                        answer: r#"{"tag_name":"rust-v0.180.0"}"#,
                    },
                    &format!("while [ ! -e {} ]; do sleep 0.01; done; ", go.display()),
                )
                .await;
                until("the update is offered", || {
                    machine
                        .held()
                        .is_some_and(|held| !held.cli_updates.is_empty())
                })
                .await;

                let started = machine.posts("cli-update", r#"{"provider":"codex"}"#).await;
                assert_eq!(started, (202, String::new()));
                let (status, body) = machine.posts("update", r#"{"tag":"v9.9.9"}"#).await;
                assert_eq!(status, 423, "{body}");
                assert!(
                    body.contains("Codex is being updated on this machine."),
                    "{body}"
                );

                std::fs::write(&go, "").unwrap();
                until("the update is installed", || {
                    machine
                        .held()
                        .is_some_and(|held| held.cli_updates.is_empty())
                })
                .await;
                let (status, body) = machine.posts("update", r#"{"tag":"v9.9.9"}"#).await;
                assert_eq!(status, 409, "{body}");
                assert!(!body.contains("being updated"), "{body}");
            }

            struct Machine {
                me: MachineId,
                store: Arc<Mutex<Store>>,
                addr: SocketAddr,
                tasks: Vec<tokio::task::JoinHandle<()>>,
            }

            impl Drop for Machine {
                fn drop(&mut self) {
                    self.tasks.iter().for_each(|task| task.abort());
                }
            }

            impl Machine {
                async fn on(home: &Path, case: &Case, before_it_installs: &str) -> Self {
                    let Case {
                        provider,
                        prints,
                        installed: before,
                        latest,
                        answer,
                    } = *case;
                    let vendor = Router::new().route(
                        &format!("/{}", provider.as_str()),
                        get(move || async move { answer }),
                    );
                    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                    let url = format!("http://{}", listener.local_addr().unwrap());
                    let vendor =
                        tokio::spawn(async move { axum::serve(listener, vendor).await.unwrap() });

                    make_home(&home.join("data")).unwrap();
                    let cli = home.join("a-cli");
                    let installed = home.join("installed");
                    std::fs::write(&installed, before).unwrap();
                    let prints = prints.replace("installed", &installed.display().to_string());
                    std::fs::write(
                        &cli,
                        format!(
                            "#!/bin/sh\ncase \"$1\" in\n\
                             --version) echo \"{prints}\" ;;\n\
                             update) {before_it_installs}printf {latest} > {} ;;\n\
                             *) exit 1 ;;\nesac\n",
                            installed.display()
                        ),
                    )
                    .unwrap();
                    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
                    let command = |of: Provider| {
                        let cli = if of == provider {
                            cli.clone()
                        } else {
                            home.join("no-cli")
                        };
                        Some(vec![cli.display().to_string()])
                    };
                    let seams = Seams {
                        claude: command(Provider::Claude),
                        codex: command(Provider::Codex),
                        agy: command(Provider::Antigravity),
                        grok: command(Provider::Grok),
                        latest: Some(Latest::stand_in(&url)),
                        stop: Some(Stop::new(|| {})),
                        ..Seams::default()
                    };
                    let node = built_with(home, home.join("foundry-holder"), None, seams).await;
                    let (_, watch) = node
                        .services
                        .into_iter()
                        .find(|(name, _)| *name == "the logins and skill this machine holds")
                        .unwrap();
                    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                    let addr = listener.local_addr().unwrap();
                    let app = node.app.into_make_service_with_connect_info::<SocketAddr>();
                    let server =
                        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
                    Self {
                        me: node.me,
                        store: node.store,
                        addr,
                        tasks: vec![vendor, tokio::spawn(watch), server],
                    }
                }

                fn held(&self) -> Option<MachineHeld> {
                    self.store.lock().unwrap().held(self.me).unwrap()
                }

                async fn posts(&self, route: &str, body: &str) -> (u16, String) {
                    let route = format!("http://{}/api/machines/{}/{route}", self.addr, self.me);
                    let body = body.to_owned();
                    tokio::task::spawn_blocking(move || {
                        let mut answer = ureq::post(route)
                            .config()
                            .http_status_as_error(false)
                            .build()
                            .header("host", format!("localhost:{PORT}"))
                            .header("content-type", "application/json")
                            .send(body)
                            .unwrap();
                        let body = answer.body_mut().read_to_string().unwrap();
                        (answer.status().as_u16(), body)
                    })
                    .await
                    .unwrap()
                }
            }

            async fn drives(case: Case) {
                let dir = tempfile::tempdir().unwrap();
                let machine = Machine::on(dir.path(), &case, "").await;
                let Case {
                    provider,
                    installed: before,
                    latest,
                    ..
                } = case;
                let holds = |ready: &dyn Fn(&MachineHeld) -> bool| {
                    machine.held().is_some_and(|held| {
                        assert!(
                            held.cli_updates
                                .iter()
                                .all(|update| update.failed.is_none()),
                            "{:?}",
                            held.cli_updates
                        );
                        ready(&held)
                    })
                };
                let runs = |held: &MachineHeld, version: &str| {
                    let read = match held.agents.as_slice() {
                        [agent] if agent.provider == provider => agent.version.as_deref(),
                        [] if provider == Provider::Claude => held
                            .claude
                            .as_ref()
                            .and_then(|claude| claude.version.as_deref()),
                        _ => None,
                    };
                    read == Some(version)
                };
                let offer = CliUpdate {
                    provider,
                    installed: before.to_owned(),
                    latest: latest.to_owned(),
                    running: false,
                    failed: None,
                };
                until("the update is offered", || {
                    holds(&|held| {
                        held.cli_updates == std::slice::from_ref(&offer) && runs(held, before)
                    })
                })
                .await;

                let body = format!(r#"{{"provider":"{}"}}"#, provider.as_str());
                let answer = machine.posts("cli-update", &body).await;
                assert_eq!(answer, (202, String::new()));

                until("the update is installed", || {
                    holds(&|held| held.cli_updates.is_empty() && runs(held, latest))
                })
                .await;
            }
        }

        mod the_antigravity_command {
            use foundry_proto::factory::Provider;

            use super::*;
            use crate::accounts::antigravity_sign_in::{StandIn, until};

            #[tokio::test]
            async fn is_agy_unless_a_seam_names_another() {
                let dir = tempfile::tempdir().unwrap();
                make_home(&dir.path().join("data")).unwrap();
                let node = built(dir.path()).await;
                assert_eq!(node.sign_ins.agy(), Some(["agy".to_owned()].as_slice()));

                let other = tempfile::tempdir().unwrap();
                make_home(&other.path().join("data")).unwrap();
                let named = vec!["fake-agy".to_owned(), "--script".to_owned()];
                let seams = Seams {
                    agy: Some(named.clone()),
                    ..Seams::default()
                };
                let home = other.path();
                let node = built_with(home, home.join("foundry-holder"), None, seams).await;
                assert_eq!(node.sign_ins.agy(), Some(named.as_slice()));
            }

            #[tokio::test]
            async fn is_read_again_at_once_when_a_built_nodes_sign_in_says_it_changed() {
                let dir = tempfile::tempdir().unwrap();
                let home = dir.path();
                make_home(&home.join("data")).unwrap();
                let agy = StandIn::new(home);
                let seams = Seams {
                    claude: Some(vec!["false".into()]),
                    codex: Some(vec![home.join("no-codex").display().to_string()]),
                    agy: Some(agy.command()),
                    grok: Some(vec![home.join("no-grok").display().to_string()]),
                    ..Seams::default()
                };
                let node = built_with(home, home.join("foundry-holder"), None, seams).await;
                let (_, watch) = node
                    .services
                    .into_iter()
                    .find(|(name, _)| *name == "the logins and skill this machine holds")
                    .unwrap();
                let watch = tokio::spawn(watch);
                let says = |signed_in: bool| {
                    let held = node.store.lock().unwrap().held(node.me).unwrap();
                    held.is_some_and(|held| {
                        matches!(held.agents.as_slice(), [agent]
                            if agent.provider == Provider::Antigravity
                                && agent.signed_in == Some(signed_in))
                    })
                };
                until("signed out", || says(false)).await;

                agy.signs_in();
                node.sign_ins
                    .agy_changed()
                    .store(true, std::sync::atomic::Ordering::SeqCst);

                until("signed in", || says(true)).await;
                watch.abort();
            }
        }

        #[tokio::test]
        async fn the_agy_command_is_agy_unless_a_seam_names_another() {
            let dir = tempfile::tempdir_in(crate::test_temp::test_temp_root()).unwrap();
            std::fs::create_dir(dir.path().join("data")).unwrap();
            let node = built(dir.path()).await;
            assert_eq!(node.sessions.agy(), ["agy".to_owned()]);
            let login = node.sessions.login();
            assert_eq!(login.agy(), Some(["agy".to_owned()].as_slice()));

            let other = tempfile::tempdir_in(crate::test_temp::test_temp_root()).unwrap();
            std::fs::create_dir(other.path().join("data")).unwrap();
            let named = vec!["fake-agy".to_owned(), "--script".to_owned()];
            let seams = Seams {
                agy: Some(named.clone()),
                ..Seams::default()
            };
            let home = other.path();
            let node = built_with(home, home.join("foundry-holder"), None, seams).await;
            assert_eq!(node.sessions.agy(), named);
            assert_eq!(node.sessions.login().agy(), Some(named.as_slice()));
        }

        #[tokio::test]
        async fn the_grok_command_is_grok_unless_a_seam_names_another() {
            let dir = tempfile::tempdir_in(crate::test_temp::test_temp_root()).unwrap();
            std::fs::create_dir(dir.path().join("data")).unwrap();
            let node = built(dir.path()).await;
            assert_eq!(node.sessions.grok(), ["grok".to_owned()]);

            let other = tempfile::tempdir_in(crate::test_temp::test_temp_root()).unwrap();
            std::fs::create_dir(other.path().join("data")).unwrap();
            let named = vec!["fake-grok".to_owned(), "--script".to_owned()];
            let seams = Seams {
                grok: Some(named.clone()),
                ..Seams::default()
            };
            let home = other.path();
            let node = built_with(home, home.join("foundry-holder"), None, seams).await;
            assert_eq!(node.sessions.grok(), named);
        }

        #[tokio::test]
        async fn a_built_nodes_factory_build_is_denied_the_names_its_tailscale_gives() {
            use std::os::unix::fs::PermissionsExt as _;

            let dir = tempfile::tempdir_in(crate::test_temp::test_temp_root()).unwrap();
            let home = dir.path();
            make_home(&home.join("data")).unwrap();
            let skill = home.join(".claude/skills/factory-build");
            std::fs::create_dir_all(&skill).unwrap();
            std::fs::write(
                skill.join("SKILL.md"),
                "---\nname: factory-build\ndescription: build\n---\nbody\n",
            )
            .unwrap();
            let script = home.join("script.yaml");
            std::fs::write(&script, "- wait_input\n").unwrap();
            let cli = home.join("tailscale");
            let status = r#"{"Self": {}, "Peer": {"k": {"DNSName": "box.tail1.ts.net.", "TailscaleIPs": ["100.64.0.9"]}}}"#;
            std::fs::write(&cli, format!("#!/bin/sh\necho '{status}'\n")).unwrap();
            std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
            let seams = Seams {
                claude: Some(vec![
                    binary("foundry-fake-agent").to_string_lossy().into_owned(),
                    "--script".into(),
                    script.to_string_lossy().into_owned(),
                ]),
                user_home: Some(home.to_path_buf()),
                tailscale: Some(cli),
                ..Seams::default()
            };
            let gateway = Some("http://127.0.0.1:9/gateway".into());
            let node = built_with(home, binary("foundry-holder"), gateway, seams).await;
            {
                let mut store = node.store.lock().unwrap();
                let mut settings = store.settings().unwrap();
                settings.seq += 1;
                settings.machines.push(foundry_proto::settings::Machine {
                    id: MachineId::random(),
                    name: "worker-one".into(),
                    address: "100.64.0.9".into(),
                    key: Hex::default(),
                });
                assert!(store.apply_settings(settings).unwrap());
            }
            let kept = node.api.secrets.clone().unwrap();
            kept.set(secrets::GATEWAY, "vk_madeUpGatewayKey").unwrap();
            kept.set(
                "github:os-factory",
                "ghp_madeUpFactoryToken1234567890abcdEFGH",
            )
            .unwrap();
            let worktree = home.join("worktree");
            std::fs::create_dir(&worktree).unwrap();

            let id = node
                .sessions
                .start_factory(
                    foundry_proto::ids::WorkspaceId::random(),
                    &worktree,
                    sessions::factory::FactoryStart {
                        builder: String::new(),
                        project: foundry_proto::ids::ProjectId::random(),
                        login: "os-factory".into(),
                        model: "sonnet".into(),
                        effort: "low".into(),
                        run: None,
                        suite_elsewhere: false,
                        provider: foundry_proto::factory::Provider::Claude,
                    },
                    crate::factory::messages::Message {
                        line: "/factory-build acme/widgets#7".into(),
                        body: None,
                    },
                )
                .await
                .unwrap();

            let settings = home.join(format!("data/sessions/{id}.json"));
            let settings: serde_json::Value =
                serde_json::from_slice(&std::fs::read(settings).unwrap()).unwrap();
            node.sessions.end_factory_session(id).await.unwrap();
            assert_eq!(
                settings["sandbox"]["network"]["deniedDomains"],
                serde_json::json!(["100.64.0.9", "worker-one", "box", "box.tail1.ts.net"])
            );
        }

        fn installed(home: &Path) -> PathBuf {
            let version = env!("CARGO_PKG_VERSION");
            let folder = home.join("versions").join(version);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("foundryd"), "").unwrap();
            update::point_current(home, version).unwrap();
            folder.join("foundryd").canonicalize().unwrap()
        }

        #[test]
        fn only_a_daemon_that_runs_from_current_is_named_by_the_link() {
            let dir = tempfile::tempdir().unwrap();
            let exe = installed(dir.path());
            let other = dir.path().join("foundryd");
            std::fs::write(&other, "").unwrap();

            assert_eq!(
                service_path(dir.path(), &exe),
                dir.path().join("current/foundryd")
            );
            assert_eq!(service_path(dir.path(), &other), other);
        }

        #[tokio::test]
        async fn a_node_run_through_current_puts_the_link_in_an_agy_sessions_commands() {
            let dir = tempfile::tempdir_in(crate::test_temp::test_temp_root()).unwrap();
            let home = dir.path();
            make_home(&home.join("data")).unwrap();
            let exe = installed(&home.join("data"));
            let auth = home.join(".gemini/antigravity-cli");
            std::fs::create_dir_all(&auth).unwrap();
            std::fs::write(auth.join("fake-auth-status.json"), r#"{"loggedIn": true}"#).unwrap();
            let script = home.join("script.yaml");
            std::fs::write(&script, "- wait_line: go\n").unwrap();
            let agy = vec![
                "env".to_owned(),
                format!("HOME={}", home.display()),
                binary("foundry-fake-agent").display().to_string(),
                "agy".to_owned(),
                "--script".to_owned(),
                script.display().to_string(),
            ];
            let node = build(NodeConfig {
                exe,
                holder: binary("foundry-holder"),
                seams: Seams {
                    agy: Some(agy),
                    user_home: Some(home.to_path_buf()),
                    ..Seams::default()
                },
                ..config(home)
            })
            .await
            .unwrap();
            let worktree = home.join("worktree");
            std::fs::create_dir(&worktree).unwrap();

            let id = node
                .sessions
                .start_chosen(
                    foundry_proto::ids::WorkspaceId::random(),
                    &worktree,
                    "a-model",
                    None,
                    &sessions::StartChoice {
                        provider: foundry_proto::factory::Provider::Antigravity,
                        ..sessions::StartChoice::default()
                    },
                )
                .await
                .unwrap();

            let folder = home.join(format!("data/agy/{id}"));
            let written = [".agents/hooks.json", "settings.json"]
                .map(|file| std::fs::read_to_string(folder.join(file)).unwrap());
            let session = node.store.lock().unwrap().session(id).unwrap().unwrap();
            node.api
                .terminals
                .close(session.body.terminal)
                .await
                .unwrap();
            for held in written {
                assert!(held.contains("/data/current/foundryd"), "{held}");
                assert!(!held.contains("/versions/"), "{held}");
            }
        }

        #[tokio::test]
        async fn a_node_run_through_current_gives_a_claude_session_the_link_as_foundry_bin() {
            let dir = tempfile::tempdir_in(crate::test_temp::test_temp_root()).unwrap();
            let home = dir.path();
            make_home(&home.join("data")).unwrap();
            let exe = installed(&home.join("data"));
            let seen = home.join("seen");
            let claude = vec![
                "sh".to_owned(),
                "-c".to_owned(),
                format!(
                    "if [ \"$0\" = auth ]; then printf '{{\"loggedIn\": true}}'; exit 0; fi; printf %s \"$FOUNDRY_BIN\" > {0}.tmp; mv {0}.tmp {0}; exec sleep 600",
                    seen.display()
                ),
            ];
            let node = build(NodeConfig {
                exe,
                holder: binary("foundry-holder"),
                seams: Seams {
                    claude: Some(claude),
                    user_home: Some(home.to_path_buf()),
                    ..Seams::default()
                },
                ..config(home)
            })
            .await
            .unwrap();
            let worktree = home.join("worktree");
            std::fs::create_dir(&worktree).unwrap();
            let id = node
                .sessions
                .start_chosen(
                    foundry_proto::ids::WorkspaceId::random(),
                    &worktree,
                    "a-model",
                    None,
                    &sessions::StartChoice::default(),
                )
                .await
                .unwrap();

            let wrote = tokio::time::timeout(std::time::Duration::from_secs(20), async {
                while !seen.exists() {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await;
            let session = node.store.lock().unwrap().session(id).unwrap().unwrap();
            node.api
                .terminals
                .close(session.body.terminal)
                .await
                .unwrap();
            wrote.expect("the session wrote what it saw");
            assert_eq!(
                std::fs::read_to_string(&seen).unwrap(),
                home.join("data/current/foundryd").display().to_string()
            );
        }

        #[tokio::test]
        async fn a_built_nodes_workspaces_hold_the_review_link_and_the_gateway() {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path();
            make_home(&home.join("data")).unwrap();
            let node = build(NodeConfig {
                home: home.join("data"),
                port: PORT,
                secrets: shared_store(secrets::MemorySecrets::default()),
                exe: home.join("foundryd"),
                holder: home.join("foundry-holder"),
                claude_json: home.join(".claude.json"),
                gateway_url: Some("http://127.0.0.1:9/gateway".into()),
                gateway_keys: KeysMode::Static,
                clock: clock::system(),
                sandbox: None,
                seams: Seams::default(),
            })
            .await
            .unwrap();
            let link = crate::factory::held::review_link(std::env::var_os("HOME"));
            assert!(link.is_some());
            assert_eq!(
                node.api.workspaces.review_wiring(),
                (link.as_deref(), Some("http://127.0.0.1:9/gateway"))
            );
        }

        mod the_key_mode_reaches_the_review {
            use super::*;

            const URL: &str = "http://127.0.0.1:9/gateway";
            const STORED: &str = "gw-stored-key-0123";

            async fn built_with(home: &Path, keys: KeysMode) -> Node {
                make_home(&home.join("data")).unwrap();
                let store = secrets::MemorySecrets::default();
                store.set(GATEWAY, STORED).unwrap();
                build(NodeConfig {
                    home: home.join("data"),
                    port: PORT,
                    secrets: shared_store(store),
                    exe: home.join("foundryd"),
                    holder: home.join("foundry-holder"),
                    claude_json: home.join(".claude.json"),
                    gateway_url: Some(URL.into()),
                    gateway_keys: keys,
                    clock: clock::system(),
                    sandbox: None,
                    seams: Seams::default(),
                })
                .await
                .unwrap()
            }

            fn value<'a>(env: &'a [(String, String)], name: &str) -> Option<&'a str> {
                env.iter()
                    .find(|(key, _)| key == name)
                    .map(|(_, value)| value.as_str())
            }

            #[tokio::test]
            async fn an_issued_node_gives_a_review_no_stored_key_and_its_rounds_issued_keys() {
                let dir = tempfile::tempdir().unwrap();
                let node = built_with(dir.path(), KeysMode::Issued).await;

                let env = node.api.workspaces.review_env("tok").await.unwrap();
                assert_eq!(value(&env, "ANTHROPIC_BASE_URL"), Some(URL), "{env:?}");
                assert_eq!(value(&env, "ANTHROPIC_AUTH_TOKEN"), Some(""), "{env:?}");
                assert!(!env.iter().any(|(_, value)| value == STORED), "{env:?}");
                assert_eq!(
                    node.sessions.round_keys().map(|found| found.keys.mode()),
                    Some(KeysMode::Issued)
                );
            }

            #[tokio::test]
            async fn a_static_node_gives_a_review_the_stored_key_and_its_rounds_no_issued_keys() {
                let dir = tempfile::tempdir().unwrap();
                let node = built_with(dir.path(), KeysMode::Static).await;

                let env = node.api.workspaces.review_env("tok").await.unwrap();
                assert_eq!(value(&env, "ANTHROPIC_AUTH_TOKEN"), Some(STORED), "{env:?}");
                assert!(node.sessions.round_keys().is_none());
            }
        }

        #[test]
        fn the_config_a_start_builds_from_reads_commit_identities_at_github() {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path().as_os_str().to_owned();

            let config = node_config(
                dir.path().join("data"),
                PORT,
                shared_store(secrets::MemorySecrets::default()),
                dir.path().join("foundryd"),
                move |asked: &str| (asked == "HOME").then(|| home.clone()),
            )
            .unwrap();

            let github = config.seams.github.expect("no way to reach GitHub");
            assert_eq!(github.api(), crate::github_http::API);
        }

        mod github_stand_in {
            use super::*;

            const STAND_IN: &str = "http://127.0.0.1:4";

            fn api_with(set: &'static str) -> String {
                let dir = tempfile::tempdir().unwrap();
                let home = dir.path().as_os_str().to_owned();
                let config = node_config(
                    dir.path().join("data"),
                    PORT,
                    shared_store(secrets::MemorySecrets::default()),
                    dir.path().join("foundryd"),
                    move |asked: &str| match asked {
                        "HOME" => Some(home.clone()),
                        "FOUNDRY_GITHUB_API" => Some(OsString::from(set)),
                        _ => None,
                    },
                )
                .unwrap();
                let github = config.seams.github.expect("no way to reach GitHub");
                github.api().to_owned()
            }

            #[cfg(debug_assertions)]
            #[test]
            fn this_debug_build_takes_foundry_github_api() {
                assert_eq!(api_with(STAND_IN), STAND_IN);
            }

            #[cfg(not(debug_assertions))]
            #[test]
            fn this_release_build_ignores_foundry_github_api() {
                assert_eq!(api_with(STAND_IN), crate::github_http::API);
            }

            #[test]
            fn a_build_that_does_not_take_it_or_an_empty_value_reads_github() {
                let set = |value: &str| Some(OsString::from(value));
                assert_eq!(github_api(set(STAND_IN), false), crate::github_http::API);
                assert_eq!(github_api(set(""), true), crate::github_http::API);
                assert_eq!(github_api(None, true), crate::github_http::API);
            }
        }

        #[tokio::test]
        async fn a_built_nodes_sessions_read_commit_identities_where_its_config_says() {
            let dir = tempfile::tempdir().unwrap();
            make_home(&dir.path().join("data")).unwrap();
            let node = build(NodeConfig {
                home: dir.path().join("data"),
                port: PORT,
                secrets: shared_store(secrets::MemorySecrets::default()),
                exe: dir.path().join("foundryd"),
                holder: dir.path().join("foundry-holder"),
                claude_json: dir.path().join(".claude.json"),
                gateway_url: None,
                gateway_keys: KeysMode::Static,
                clock: clock::system(),
                sandbox: None,
                seams: Seams {
                    github: Some(Arc::new(UreqHttp::at("http://127.0.0.1:9"))),
                    ..Seams::default()
                },
            })
            .await
            .unwrap();
            assert_eq!(node.sessions.github_wiring(), Some("http://127.0.0.1:9"));

            let dir = tempfile::tempdir().unwrap();
            make_home(&dir.path().join("data")).unwrap();
            assert_eq!(built(dir.path()).await.sessions.github_wiring(), None);
        }

        #[tokio::test]
        async fn a_built_nodes_sessions_hold_the_sandbox_check_it_was_given() {
            let dir = tempfile::tempdir().unwrap();
            make_home(&dir.path().join("data")).unwrap();
            let node = build(NodeConfig {
                sandbox: Some(SandboxCheck {
                    bwrap: "given-bwrap".into(),
                    socat: "given-socat".into(),
                }),
                ..config(dir.path())
            })
            .await
            .unwrap();
            let tools = node
                .sessions
                .sandbox()
                .map(|check| (check.bwrap.clone(), check.socat.clone()));
            assert_eq!(tools, Some(("given-bwrap".into(), "given-socat".into())));
        }

        #[tokio::test]
        async fn a_built_nodes_held_record_says_what_the_sandbox_check_it_was_given_found() {
            let dir = tempfile::tempdir().unwrap();
            make_home(&dir.path().join("data")).unwrap();
            let node = build(NodeConfig {
                sandbox: Some(SandboxCheck {
                    bwrap: dir.path().join("no-bwrap"),
                    socat: dir.path().join("no-socat"),
                }),
                seams: Seams {
                    claude: Some(vec!["false".into()]),
                    ..Seams::default()
                },
                ..config(dir.path())
            })
            .await
            .unwrap();
            let (_, watch) = node
                .services
                .into_iter()
                .find(|(name, _)| *name == "the logins and skill this machine holds")
                .unwrap();
            let watch = tokio::spawn(watch);
            let mut held = None;
            for _ in 0..600 {
                held = node.store.lock().unwrap().held(node.me).unwrap();
                if held.is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            watch.abort();
            assert_eq!(held.expect("a record").sandbox, Some(false));
        }

        #[tokio::test]
        async fn a_built_nodes_held_record_names_a_link_out_of_a_credential_folder() {
            let dir = tempfile::tempdir().unwrap();
            make_home(&dir.path().join("data")).unwrap();
            let person = dir.path().join("person");
            std::fs::create_dir_all(person.join(".aws")).unwrap();
            std::fs::write(person.join("hidden-name"), "made-up").unwrap();
            std::os::unix::fs::symlink(person.join("hidden-name"), person.join(".aws/credentials"))
                .unwrap();
            let node = build(NodeConfig {
                sandbox: None,
                seams: Seams {
                    claude: Some(vec!["false".into()]),
                    user_home: Some(person),
                    ..Seams::default()
                },
                ..config(dir.path())
            })
            .await
            .unwrap();
            let (_, watch) = node
                .services
                .into_iter()
                .find(|(name, _)| *name == "the logins and skill this machine holds")
                .unwrap();
            let watch = tokio::spawn(watch);
            let mut held = None;
            for _ in 0..600 {
                held = node.store.lock().unwrap().held(node.me).unwrap();
                if held.is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            watch.abort();
            let held = held.expect("a record");
            assert_eq!(held.sandbox, Some(false));
            assert_eq!(
                held.sandbox_reason.as_deref(),
                Some(
                    "a build may be able to read a credential on this machine: the link ~/.aws/credentials leads out to a place the sandbox does not close"
                )
            );
        }

        mod the_codex_command_reaches_the_held_loop {
            use super::*;
            use crate::codex_models::{CODEX_READ_HOME, tests as codex};

            #[tokio::test]
            async fn a_built_nodes_held_record_has_the_version_each_command_it_was_given_prints() {
                let dir = tempfile::tempdir().unwrap();
                let data = dir.path().join("data");
                make_home(&data).unwrap();
                let models = codex::printing(dir.path(), codex::PRINTED);
                let stand_in = codex::stand_in(dir.path(), "echo 'codex-cli 0.179.0'", &models);
                let node = build(NodeConfig {
                    seams: Seams {
                        claude: Some(vec!["echo".into(), "2.1.300 (Claude Code)".into()]),
                        codex: Some(vec![stand_in.display().to_string()]),
                        agy: Some(vec!["/nonexistent/agy".into()]),
                        grok: Some(vec!["/nonexistent/grok".into()]),
                        ..Seams::default()
                    },
                    ..config(dir.path())
                })
                .await
                .unwrap();
                let (_, watch) = node
                    .services
                    .into_iter()
                    .find(|(name, _)| *name == "the logins and skill this machine holds")
                    .unwrap();
                let watch = tokio::spawn(watch);
                let mut held = None;
                for _ in 0..600 {
                    held = node.store.lock().unwrap().held(node.me).unwrap();
                    if held
                        .as_ref()
                        .is_some_and(|held| held.claude.is_some() && !held.agents.is_empty())
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                watch.abort();

                let held = held.expect("a record");
                assert_eq!(held.claude.unwrap().version.as_deref(), Some("2.1.300"));
                assert_eq!(held.agents.len(), 1, "{:?}", held.agents);
                assert_eq!(held.agents[0].version.as_deref(), Some("0.179.0"));
                assert_eq!(held.agents[0].models, codex::listed());
                let home = data.join(CODEX_READ_HOME);
                assert_eq!(
                    codex::calls(dir.path()),
                    [
                        format!("--version|{}", home.display()),
                        format!("debug models|{}", home.display()),
                    ]
                );
            }
        }

        #[test]
        fn a_daemon_is_given_this_machines_sandbox_check() {
            let config = node_config(
                "/x".into(),
                PORT,
                shared_store(secrets::MemorySecrets::default()),
                "/x/foundryd".into(),
                |name| (name == "HOME").then(|| "/home/x".into()),
            )
            .unwrap();
            let tools = config.sandbox.map(|check| (check.bwrap, check.socat));
            let expected = cfg!(target_os = "linux").then(|| ("bwrap".into(), "socat".into()));
            assert_eq!(tools, expected);
        }

        #[tokio::test]
        async fn a_built_node_has_every_part_wired() {
            let dir = tempfile::tempdir().unwrap();
            make_home(&dir.path().join("data")).unwrap();
            let node = built(dir.path()).await;

            let wiring = node.peers.wiring();
            let held = wiring.coordinator.expect("the peers hold a coordinator");
            let ours: Arc<dyn crate::sync::Coordinates> = node.coordinator.clone();
            assert!(Arc::ptr_eq(&held, &ours));
            assert!(wiring.terminals.is_some(), "the peers hold no terminals");
            assert_eq!(wiring.calls, Some(loopback(PORT)));
            assert!(wiring.freshness.is_some(), "the peers hold no freshness");
            assert!(wiring.stop.is_some(), "the peers hold no stop");
            assert!(node.api.secrets.is_some(), "the API holds no secrets");
            let relay = node.api.relay.clone().expect("the API holds a relay");
            let served = wiring.relay.expect("the peers hold a relay");
            assert_eq!(
                Arc::as_ptr(&served).cast::<()>(),
                Arc::as_ptr(&relay).cast::<()>()
            );
        }

        #[tokio::test]
        async fn a_built_node_holds_every_service_that_needs_no_listener() {
            let dir = tempfile::tempdir().unwrap();
            make_home(&dir.path().join("data")).unwrap();
            let node = built(dir.path()).await;

            let names: Vec<&str> = node.services.iter().map(|(name, _)| *name).collect();
            assert_eq!(
                names,
                [
                    "the logins and skill this machine holds",
                    "machine sampling",
                    "usage recording",
                    "disk measuring",
                    "peer sync",
                    "the keys the machine list carries",
                    "updates",
                    "gateway health",
                    "the Claude Code login check",
                    "placement",
                    "schedules",
                    "the notify webhook",
                    "the factory",
                    "the Director conversation",
                    "the relay",
                    "the cut-off",
                    "background fetches",
                    "workspace tidying",
                    "the lessons queue",
                    "the lessons appender",
                    "the sign-in reconcile",
                    "the project defaults",
                ]
            );
        }

        #[tokio::test]
        async fn a_built_nodes_login_check_holds_this_machine_its_store_and_the_default_location() {
            use foundry_proto::factory::{
                AccountRecord, AccountStatus, FactoryBody, IdentityKey, Plan, Provider,
            };
            use foundry_proto::ids::AccountId;

            let dir = tempfile::tempdir().unwrap();
            make_home(&dir.path().join("data")).unwrap();
            let node = built(dir.path()).await;
            let identity =
                IdentityKey::new("4c1f0e1a-0000-4000-8000-000000000002", "a@example.com");
            let record = AccountRecord {
                kind: foundry_proto::factory::AccountKind::Subscription,
                id: AccountId::random(),
                owner: node.me,
                provider: Provider::Claude,
                identity: identity.clone(),
                email: "a@example.com".into(),
                plan: Plan::default(),
                directory: dir.path().join("accounts").display().to_string(),
                default_login: false,
                status: AccountStatus::Ready,
                at_limit: None,
                removed: false,
            };
            {
                let mut store = node.store.lock().unwrap();
                store
                    .write_own_factory(node.me, FactoryBody::Account(record.clone()))
                    .unwrap();
                let mut held = store.settings().unwrap();
                held.seq += 1;
                held.accounts
                    .providers
                    .entry(Provider::Claude)
                    .or_default()
                    .removed
                    .insert(identity);
                store.apply_settings(held).unwrap();
            }

            node.sessions.login().removals().await;

            let marked = node
                .store
                .lock()
                .unwrap()
                .accounts()
                .unwrap()
                .into_iter()
                .find(|held| held.id == record.id)
                .unwrap();
            assert!(marked.removed);
            assert_eq!(
                node.sessions.login().default_dir(),
                claude_auth::default_location(
                    std::env::var_os(claude_auth::CONFIG_DIR_VAR),
                    std::env::var_os("HOME"),
                )
            );
        }

        mod provider_keys {
            use foundry_proto::factory::{
                AccountKind, AccountRecord, AccountStatus, FactoryBody, IdentityKey, Plan, Provider,
            };
            use foundry_proto::ids::AccountId;

            use super::*;

            #[tokio::test]
            async fn a_built_nodes_removal_pass_deletes_the_keys_with_no_live_record() {
                let dir = tempfile::tempdir().unwrap();
                make_home(&dir.path().join("data")).unwrap();
                let node = built(dir.path()).await;
                let secrets = node.api.secrets.clone().unwrap();
                let key = |label: &str| {
                    let id = AccountId::random();
                    let record = AccountRecord {
                        kind: AccountKind::Endpoint,
                        id,
                        owner: node.me,
                        provider: Provider::Codex,
                        identity: IdentityKey::new("key", label),
                        email: label.into(),
                        plan: Plan::default(),
                        directory: dir.path().join("accounts").display().to_string(),
                        default_login: false,
                        status: AccountStatus::Ready,
                        at_limit: None,
                        removed: false,
                    };
                    let mut store = node.store.lock().unwrap();
                    store
                        .write_own_factory(node.me, FactoryBody::Account(record.clone()))
                        .unwrap();
                    record
                };
                let (kept, gone) = (key("kept"), key("gone"));
                let names =
                    |id: AccountId| [format!("provider-key:{id}"), format!("provider-url:{id}")];
                let orphan = AccountId::random();
                for name in [kept.id, gone.id, orphan].into_iter().flat_map(names) {
                    secrets.set(&name, "x").unwrap();
                }
                secrets.set("gateway", "x").unwrap();
                {
                    let mut store = node.store.lock().unwrap();
                    let mut held = store.settings().unwrap();
                    held.seq += 1;
                    held.accounts
                        .providers
                        .entry(Provider::Codex)
                        .or_default()
                        .removed
                        .insert(gone.identity.clone());
                    store.apply_settings(held).unwrap();
                }

                node.sessions.login().removals().await;

                for name in names(kept.id).iter().map(String::as_str).chain(["gateway"]) {
                    assert!(secrets.get(name).unwrap().is_some(), "{name}");
                }
                for name in [gone.id, orphan].into_iter().flat_map(names) {
                    assert_eq!(secrets.get(&name).unwrap(), None, "{name}");
                }
            }
        }

        mod director_work {
            use foundry_proto::director_thread::{DirectorEvent, DirectorEventKind, DirectorWork};
            use foundry_proto::factory::FactoryBody;
            use foundry_proto::ids::{ProjectId, WorkspaceId};
            use foundry_proto::record::{AnyRecord, Record, Workspace};
            use foundry_proto::settings::Stamp;
            use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

            use super::*;

            #[tokio::test]
            async fn a_built_node_takes_its_default_claude_folder_as_one_that_holds_work() {
                let dir = tempfile::tempdir().unwrap();
                make_home(&dir.path().join("data")).unwrap();
                let (project, id) = (ProjectId::random(), WorkspaceId::random());
                let claude = dir
                    .path()
                    .join("user/.claude/projects")
                    .join(format!("-data-worktrees-{project}-{id}"));
                std::fs::create_dir_all(&claude).unwrap();
                let node = build(NodeConfig {
                    seams: Seams {
                        user_home: Some(dir.path().join("user")),
                        ..Seams::default()
                    },
                    ..config(dir.path())
                })
                .await
                .unwrap();
                node.store
                    .lock()
                    .unwrap()
                    .write_own(|version| {
                        AnyRecord::Workspace(Record {
                            owner: node.me,
                            version,
                            deleted: true,
                            body: Workspace {
                                id,
                                project,
                                name: "fac/12-1-d1".into(),
                                branch: String::new(),
                                base: "main".into(),
                                setup: None,
                            },
                        })
                    })
                    .unwrap();
                let stamp = Stamp {
                    seq: 1,
                    by: node.me,
                };
                let event = FactoryBody::DirectorEvent(DirectorEvent {
                    place: stamp,
                    at: "2026-12-22T09:00:00.000Z".into(),
                    project: None,
                    issue: None,
                    run: None,
                    event: DirectorEventKind::DraftMade,
                    text: "Draft made".into(),
                    work: Some(DirectorWork {
                        machine: node.me,
                        transcript: claude.join("gone.jsonl").to_str().unwrap().into(),
                        turn: None,
                    }),
                    actions: Vec::new(),
                });
                node.store
                    .lock()
                    .unwrap()
                    .write_own_factory(node.me, event)
                    .unwrap();
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let addr = listener.local_addr().unwrap();
                let app = node
                    .app
                    .clone()
                    .into_make_service_with_connect_info::<SocketAddr>();
                let server = tokio::spawn(async move { axum::serve(listener, app).await });

                let body = serde_json::json!({ "stamp": stamp }).to_string();
                let request = format!(
                    "POST /api/machines/{}/director/work HTTP/1.1\r\nHost: localhost:{PORT}\r\n\
                     Connection: close\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\n\r\n{body}",
                    node.me,
                    body.len()
                );
                let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
                stream.write_all(request.as_bytes()).await.unwrap();
                let mut answer = String::new();
                tokio::time::timeout(Duration::from_secs(20), stream.read_to_string(&mut answer))
                    .await
                    .expect("the route answers in time")
                    .unwrap();
                server.abort();

                assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
                assert!(answer.ends_with(r#"{"state":"gone"}"#), "{answer}");
            }
        }

        mod away {
            use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

            use super::*;

            #[tokio::test]
            async fn a_built_node_serves_the_away_save() {
                let dir = tempfile::tempdir().unwrap();
                make_home(&dir.path().join("data")).unwrap();
                let node = built(dir.path()).await;
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let addr = listener.local_addr().unwrap();
                let app = node
                    .app
                    .clone()
                    .into_make_service_with_connect_info::<SocketAddr>();
                let server = tokio::spawn(async move { axum::serve(listener, app).await });

                let body = serde_json::json!({
                    "digest_at": "07:30",
                    "zone": "Europe/London",
                    "notify": ["session_stuck"],
                })
                .to_string();
                let request = format!(
                    "POST /api/away/settings HTTP/1.1\r\nHost: localhost:{PORT}\r\n\
                     Connection: close\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
                stream.write_all(request.as_bytes()).await.unwrap();
                let mut answer = String::new();
                tokio::time::timeout(Duration::from_secs(20), stream.read_to_string(&mut answer))
                    .await
                    .expect("the route answers in time")
                    .unwrap();
                server.abort();

                assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
                let saved = node.store.lock().unwrap().settings().unwrap().away;
                assert_eq!(saved.expect("nothing was saved").digest_at, "07:30");
            }

            #[tokio::test]
            async fn a_built_node_posts_the_digest_naming_a_schedule_that_ran() {
                use foundry_proto::away::{ScheduleEvent, TrailEvent};
                use foundry_proto::factory::FactoryBody;
                use foundry_proto::ids::ScheduleId;
                use foundry_proto::settings::{AwaySettings, Machine};
                use foundry_proto::units::EpochMs;

                let (told, mut posts) = tokio::sync::mpsc::unbounded_channel();
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let url = format!("http://{}/hook", listener.local_addr().unwrap());
                let hook = Router::new().fallback(move |body: String| {
                    told.send(body).unwrap();
                    async {}
                });
                let hook = tokio::spawn(async move { axum::serve(listener, hook).await });

                let dir = tempfile::tempdir().unwrap();
                make_home(&dir.path().join("data")).unwrap();
                let config = config(dir.path());
                config.secrets.set(secrets::NOTIFY_WEBHOOK, &url).unwrap();
                let mut node = build(config).await.unwrap();
                {
                    let mut store = node.store.lock().unwrap();
                    let mut held = store.settings().unwrap();
                    held.seq += 1;
                    held.machines = vec![Machine {
                        id: node.me,
                        name: "tower".to_owned(),
                        address: "100.64.0.7".to_owned(),
                        key: Default::default(),
                    }];
                    held.away = Some(AwaySettings {
                        digest_at: "07:30".to_owned(),
                        zone: "UTC".to_owned(),
                        notify: Default::default(),
                    });
                    store.apply_settings(held).unwrap();
                    let slot = EpochMs(crate::wall::system_ms() - 60_000);
                    let schedule = ScheduleId::random();
                    for event in [
                        TrailEvent::Fired {
                            name: "nightly-deps".to_owned(),
                        },
                        TrailEvent::Placed {
                            machine: node.me,
                            workspace: WorkspaceId::random(),
                        },
                        TrailEvent::Ended { code: Some(0) },
                    ] {
                        let event = ScheduleEvent {
                            schedule,
                            slot,
                            at: slot,
                            event,
                        };
                        store
                            .write_own_factory(node.me, FactoryBody::ScheduleEvent(event))
                            .unwrap();
                    }
                }
                let at = node
                    .services
                    .iter()
                    .position(|(name, _)| *name == "the notify webhook")
                    .unwrap();
                let (_, poster) = node.services.swap_remove(at);

                tokio::time::pause();
                let poster = tokio::spawn(poster);
                let body = tokio::time::timeout(Duration::from_secs(300), posts.recv())
                    .await
                    .expect("no digest was posted")
                    .unwrap();
                poster.abort();
                hook.abort();

                let body: serde_json::Value = serde_json::from_str(&body).unwrap();
                assert_eq!(body["kind"], "digest");
                assert_eq!(
                    body["what"],
                    "Scheduled sessions\nnightly-deps, tower, ended"
                );
            }
        }
    }

    mod log_bound {
        use std::fs::{self, File};

        use super::super::*;

        #[test]
        fn the_open_file_is_the_log_until_the_log_is_renamed() {
            let dir = tempfile::tempdir().unwrap();
            let log = dir.path().join("foundryd.log");
            let open = File::create(&log).unwrap();

            assert!(writes_to(&open, &log));

            fs::rename(&log, dir.path().join("foundryd.log.1")).unwrap();
            File::create(&log).unwrap();

            assert!(!writes_to(&open, &log));
        }

        #[test]
        fn a_missing_log_is_not_the_open_file() {
            let dir = tempfile::tempdir().unwrap();
            let open = File::create(dir.path().join("other")).unwrap();

            assert!(!writes_to(&open, &dir.path().join("foundryd.log")));
        }
    }
}
