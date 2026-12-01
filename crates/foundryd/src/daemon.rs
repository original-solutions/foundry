//! `foundryd run`: takes the data directory's lock, opens the store, brings the terminals
//! back, starts every long-running module and stops on SIGTERM or SIGINT. The holders are
//! sessions of their own, so a stopped daemon leaves every terminal's child running.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs::{DirBuilder, File, OpenOptions};
use std::future::Future;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::middleware;
use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};
use tokio::task::{AbortHandle, JoinSet};
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;

use crate::api::{self, Api, BindError};
use crate::attention::{Attention, Marks, Retrier};
use crate::clock::{self, Clock};
use crate::factory::status::Freshness;
use crate::gateway;
use crate::join::{self, JoinError, KeyedDialer, Keys};
use crate::lister::Lister;
use crate::machine;
use crate::placement;
use crate::secrets::{self, GATEWAY, Secrets, SecretsError};
use crate::sessions::{self, Sessions};
use crate::store::{Store, StoreError};
use crate::sync::Peers;
use crate::sync::call::Stop;
use crate::sync::ws::{self, WsDialer};
use crate::tailscale::{AskError, Entry, host_names, own_entry, tailscale_ips};
use crate::terminals::{TerminalError, Terminals};
use crate::update;
use crate::usage;
use crate::workspaces::{WorkspaceError, Workspaces};
use foundry_proto::ids::{ProjectId, SessionId, WorkspaceId};

mod stop_signal;

/// How long the runtime waits for tasks that will not stop once the daemon has decided to
/// exit, so one stuck task cannot hang the exit.
const EXIT_WITHIN: Duration = Duration::from_secs(5);

const READ_SENDER_WITHIN: Duration = Duration::from_secs(2);

#[derive(Debug, thiserror::Error)]
pub(crate) enum DaemonError {
    #[error("set FOUNDRY_HOME or HOME to say where the data directory is")]
    NoHome,
    #[error("HOME is not set, so Claude Code's state file cannot be found")]
    NoClaudeState,
    #[error("{0}")]
    Port(String),
    #[error("{what}: {source}")]
    Io { what: String, source: io::Error },
    #[error("another daemon holds the lock {}", .0.display())]
    Locked(PathBuf),
    #[error(
        "the data directory {} is open to other users (mode {mode:o}); run `chmod 700 {}`",
        .home.display(),
        .home.display()
    )]
    HomeOpen { home: PathBuf, mode: u32 },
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
}

/// Labels an I/O error with what was being done.
fn io_error(what: impl Into<String>) -> impl FnOnce(io::Error) -> DaemonError {
    let what = what.into();
    move |source| DaemonError::Io { what, source }
}

/// The port the daemon listens on: `FOUNDRY_PORT`, else [`join::DEFAULT_PORT`]. The error
/// says what is wrong with the variable.
pub fn port() -> Result<u16, String> {
    port_from(std::env::var_os("FOUNDRY_PORT"))
}

fn port_from(value: Option<OsString>) -> Result<u16, String> {
    let Some(value) = value else {
        return Ok(join::DEFAULT_PORT);
    };
    value
        .to_str()
        .and_then(|text| text.parse().ok())
        .ok_or_else(|| {
            format!(
                "FOUNDRY_PORT is not a port number: {}",
                value.to_string_lossy()
            )
        })
}

/// `foundryd run`.
pub fn run() -> ExitCode {
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("foundryd run: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Runs until a signal stops the daemon (`Ok`) or startup, or a service, fails.
fn start() -> Result<(), DaemonError> {
    let home = crate::home::home().ok_or(DaemonError::NoHome)?;
    let port = port().map_err(DaemonError::Port)?;
    make_home(&home)?;
    // Held until this function returns.
    let _lock = lock(&home)?;
    let filter = log_filter(std::env::var("RUST_LOG").ok().as_deref());
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer().with_writer(io::stderr))
        .try_init();
    if !update::starting(&home) {
        return Ok(());
    }
    let runtime = tokio::runtime::Runtime::new().map_err(io_error("cannot start the runtime"))?;
    let result = runtime.block_on(serve(home, port));
    runtime.shutdown_timeout(EXIT_WITHIN);
    result
}

/// Parses `RUST_LOG` into a target/level filter, defaulting to `info`.
fn log_filter(rust_log: Option<&str>) -> Targets {
    rust_log
        .and_then(|spec| spec.parse().ok())
        .unwrap_or_else(|| Targets::new().with_default(LevelFilter::INFO))
}

/// Makes the data directory, readable only by this user, as the terminals' directory is. A
/// directory that already exists is never changed: it may be shared, or the user's home. One
/// that other users can reach (`foundryd join` and `foundryd secret set` make it with the
/// default mode) is refused, naming the `chmod` that fixes it.
pub(crate) fn make_home(home: &Path) -> Result<(), DaemonError> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(home)
        .map_err(io_error(format!("cannot make {}", home.display())))?;
    let mode = std::fs::metadata(home)
        .map_err(io_error(format!("cannot read {}", home.display())))?
        .permissions()
        .mode()
        & 0o777;
    if mode & 0o077 != 0 {
        return Err(DaemonError::HomeOpen {
            home: home.to_owned(),
            mode,
        });
    }
    Ok(())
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

/// Builds every module, starts them and waits for a signal or for one to end.
async fn serve(home: PathBuf, port: u16) -> Result<(), DaemonError> {
    let store = Arc::new(Mutex::new(Store::open(home.join("store.sqlite"))?));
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
    let keys = {
        let secrets = secrets.clone();
        tokio::task::spawn_blocking(move || Keys::open(secrets)).await??
    };
    let key = {
        let secrets = secrets.clone();
        tokio::task::spawn_blocking(move || secrets.get(GATEWAY)).await?
    };
    let me = keys.me();

    let holder = std::env::current_exe()
        .map_err(io_error("cannot find this program"))?
        .with_file_name("foundry-holder");
    let terminals = Arc::new(Terminals::new(me, store.clone(), &home, holder));
    terminals.reattach_all().await?;
    let workspaces = Arc::new(
        Workspaces::new(me, store.clone(), &home, terminals.clone()).with_secrets(secrets.clone()),
    );
    workspaces.sweep().await?;

    // Whether the key is stored is read again at each start: a key stored later, from the
    // API or `foundryd secret set`, works with no restart.
    let gateway_url = std::env::var("FOUNDRY_GATEWAY_URL").ok();
    if let Err(missing) = sessions::gateway(gateway_url.clone(), key) {
        tracing::warn!("{}", missing.log);
    }
    let claude_json = sessions::claude::claude_json(
        std::env::var_os("CLAUDE_CONFIG_DIR"),
        std::env::var_os("HOME"),
    )
    .ok_or(DaemonError::NoClaudeState)?;
    let sessions = Arc::new(
        Sessions::new(
            me,
            store.clone(),
            terminals.clone(),
            &home,
            sessions::Config {
                claude: vec!["claude".into()],
                claude_json,
                hook_port: port,
                gateway_url: gateway_url.clone(),
            },
        )
        .with_secrets(secrets.clone()),
    );
    sessions.adopt().await;

    let dialer = KeyedDialer::new(Arc::new(WsDialer { port }), keys.clone());
    let peers = peers(me, store.clone(), Arc::new(dialer), port);
    peers.serve_terminals(terminals.clone());
    let fetcher = Arc::new(crate::skills::fetch::Fetcher::new(
        me,
        home.clone(),
        store.clone(),
        Arc::new(peers.clone()),
    ));
    // One wall clock for the coordinator's schedule edits and the loop that fires them.
    let wall: Arc<dyn crate::coordinator::WallClock> = Arc::new(crate::coordinator::SystemWall);
    // Peers hold the coordinator weakly; this binding keeps it for the daemon's life.
    let coordinator = Arc::new(
        crate::coordinator::Coordinator::new(me, store.clone(), peers.clone())
            .with_vims(Arc::new(crate::factory::vims::SignedIn::new(
                secrets.clone(),
                clock::system(),
            )))
            .with_wall_clock(wall.clone()),
    );
    peers.coordinate(coordinator.clone());
    // One freshness for the daemon's life: the peers tell it of each status they store, and the
    // attention list reads it.
    let clock = daemon_clock();
    let freshness = Arc::new(Freshness::new(clock.clone()));
    peers.hear_statuses(freshness.clone());
    let mut api = Api::new(
        store.clone(),
        peers.clone(),
        terminals.clone(),
        workspaces.clone(),
        sessions.clone(),
        host_names(),
    );
    api.secrets = Some(secrets.clone());
    // The leases of the projects the factory runs here, which the factory routes read.
    let leases = Arc::new(crate::factory::Leases::default());
    let gateway_reader = Arc::new(gateway::Reader::new(gateway_url, secrets.clone()));
    // Every GitHub call of a login, the factory's and a stuck run's retry, counts in one budget.
    let trackers = crate::factory::Trackers::new(secrets.clone(), clock.clone());
    let attention = attention(
        me,
        &store,
        &peers,
        coordinator.clone(),
        gateway_reader.clone(),
        &api.placements,
        clock.clone(),
        freshness.clone(),
        Arc::new(FactoryMarks {
            sessions: sessions.clone(),
            workspaces: workspaces.clone(),
        }),
        trackers.clone(),
        secrets.clone(),
        fetcher.clone(),
    );
    let placing = api.clone();
    let attention_routes = attention
        .router()
        .layer(middleware::from_fn_with_state(api.clone(), api::same_site));
    let project_routes = api::projects::router(coordinator.clone(), store.clone())
        .layer(middleware::from_fn_with_state(api.clone(), api::same_site));
    let schedule_routes = api::schedules::router(coordinator.clone(), store.clone())
        .layer(middleware::from_fn_with_state(api.clone(), api::same_site));
    let skill_routes = api::skills::router(home.clone(), coordinator.clone(), store.clone())
        .layer(middleware::from_fn_with_state(api.clone(), api::same_site));
    let lesson_routes = api::lessons::router(coordinator.clone(), store.clone())
        .layer(middleware::from_fn_with_state(api.clone(), api::same_site));
    let machine_name_routes = api::machine_names::router(coordinator.clone(), store.clone())
        .layer(middleware::from_fn_with_state(api.clone(), api::same_site));
    let lister = Lister::new(coordinator.clone(), store.clone());
    let join_routes = join::router(keys.clone(), lister)
        .layer(middleware::from_fn_with_state(api.clone(), api::same_site));
    let machine_add_routes = api::machine_add::router(keys.clone(), store.clone())
        .layer(middleware::from_fn_with_state(api.clone(), api::same_site));
    let machine_limit_routes = api::machine_limits::router(coordinator.clone(), store.clone())
        .layer(middleware::from_fn_with_state(api.clone(), api::same_site));
    let machine_remove_routes = api::machine_remove::router(me, coordinator.clone(), store.clone())
        .layer(middleware::from_fn_with_state(api.clone(), api::same_site));
    // Fired once after an install's `202` has left, by the route or by a carried call's link.
    let stop = Stop::sigterm();
    peers.stop_after_calls(stop.clone());
    let machine_update_routes = api::machine_update::router(api.clone(), home.clone(), stop)
        .layer(middleware::from_fn_with_state(api.clone(), api::same_site));
    let machine_settings_routes =
        api::machine_settings::router(api.clone(), gateway_reader.clone())
            .layer(middleware::from_fn_with_state(api.clone(), api::same_site));
    let machine_priority_routes = api::machine_priority::router(coordinator.clone(), store.clone())
        .layer(middleware::from_fn_with_state(api.clone(), api::same_site));
    let shares = api.shares();
    tokio::task::spawn_blocking({
        let shares = shares.clone();
        move || shares.sweep()
    })
    .await?;
    let share_routes = api::shares::router(shares).layer(middleware::from_fn_with_state(
        api.clone(),
        api::shares::same_site,
    ));
    let factory_routes = api::factory::view_router(api::factory::View {
        store: store.clone(),
        peers: peers.clone(),
        coordinator: coordinator.clone(),
        secrets: secrets.clone(),
        leases: leases.clone(),
    })
    .layer(middleware::from_fn_with_state(api.clone(), api::same_site));
    let app = api::router(api)
        .merge(sessions.router())
        .merge(attention_routes)
        .merge(project_routes)
        .merge(schedule_routes)
        .merge(skill_routes)
        .merge(lesson_routes)
        .merge(machine_name_routes)
        .merge(join_routes)
        .merge(machine_add_routes)
        .merge(machine_limit_routes)
        .merge(machine_remove_routes)
        .merge(machine_update_routes)
        .merge(machine_settings_routes)
        .merge(machine_priority_routes)
        .merge(factory_routes)
        .merge(share_routes)
        .merge(ws::keyed_router(peers.clone(), keys.clone()));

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
    services.spawn(named(
        "the logins and skill this machine holds",
        crate::factory::held::run(store.clone(), me, secrets.clone()),
    ));
    services.spawn(named(
        "machine sampling",
        machine::run(store.clone(), me, home.clone()),
    ));
    services.spawn(named("usage recording", usage::run(store.clone())));
    services.spawn(named("peer sync", {
        let peers = peers.clone();
        async move { peers.run().await }
    }));
    services.spawn(named("the keys the machine list carries", {
        let (keys, store) = (keys.clone(), store.clone());
        async move { keys.follow(store).await }
    }));
    services.spawn(named("the API server", serve_on(listener, app.clone())));
    services.spawn(named("the Tailscale address watch", tailscale.watch()));
    services.spawn(named(
        "the machine list entry",
        list_this_machine(answered, listing, store.clone(), me, own_entry),
    ));
    services.spawn(named("updates", update::run(home.clone())));
    services.spawn(named("gateway health", gateway_reader.run()));
    services.spawn(named("skill bundle fetches", fetcher.run()));
    services.spawn(named("placement", placement::run(placing.clone())));
    services.spawn(named(
        "schedules",
        crate::schedule::run(coordinator.clone(), placing.clone(), wall),
    ));
    services.spawn(named(
        "the factory",
        crate::factory::Factory::run(
            placing.clone(),
            coordinator.clone(),
            trackers,
            freshness.clone(),
            clock.clone(),
            home.clone(),
            leases,
        ),
    ));
    services.spawn(named(
        "the cut-off",
        crate::factory::cutoff::run(store.clone(), me, sessions.clone(), freshness, clock),
    ));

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

/// This machine's attention list: the fleet's items, the gateway's and the placement queue's,
/// and the factory's, read on `clock` and `freshness` with `marks` for what is factory work.
#[allow(clippy::too_many_arguments)]
fn attention(
    me: foundry_proto::ids::MachineId,
    store: &Arc<Mutex<Store>>,
    peers: &Peers,
    coordinator: Arc<crate::coordinator::Coordinator>,
    gateway: Arc<gateway::Reader>,
    placements: &Arc<placement::Queue>,
    clock: Arc<dyn Clock>,
    freshness: Arc<Freshness>,
    marks: Arc<dyn Marks>,
    trackers: crate::factory::Trackers,
    secrets: Arc<dyn secrets::Secrets>,
    fetcher: Arc<crate::skills::fetch::Fetcher>,
) -> Arc<Attention> {
    Arc::new(
        Attention::new(me, store.clone(), peers.clone(), coordinator)
            .with_factory(clock, freshness, marks)
            .with_retrier(Arc::new(FactoryRetrier { trackers, secrets }))
            .with_source(gateway)
            .with_source(placements.clone())
            .with_source(fetcher),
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
    fn tracker(&self, login: &str) -> Option<Arc<dyn crate::factory::github::Tracker>> {
        let gh = self.trackers.gh(login)?;
        Some(Arc::new(gh))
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
        let mut added = self.added.lock().unwrap_or_else(|e| e.into_inner());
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

/// The addresses to listen on besides loopback, each once: every address Tailscale reports
/// for this machine that one of its interfaces (`found`) carries, in Tailscale's range. Neither
/// the range nor the interface's name is enough on its own: a VPN on macOS uses a `utun` too,
/// and some (Cloudflare WARP) hand out addresses in the same carrier-grade NAT range.
fn listen_on(
    port: u16,
    reported: impl IntoIterator<Item = IpAddr>,
    found: &BTreeSet<IpAddr>,
) -> Vec<SocketAddr> {
    let mut addrs = Vec::new();
    for ip in reported {
        let addr = SocketAddr::new(ip, port);
        if found.contains(&ip) && api::allowed(ip) && !ip.is_loopback() && !addrs.contains(&addr) {
            addrs.push(addr);
        }
    }
    addrs
}

/// The addresses of this machine's interfaces.
fn interface_addresses() -> BTreeSet<IpAddr> {
    match sysinfo::Networks::new_with_refreshed_list() {
        Ok(networks) => networks
            .values()
            .flat_map(|network| network.ip_networks().iter().map(|ip| ip.addr))
            .collect(),
        Err(error) => {
            tracing::warn!("cannot list this machine's addresses: {error}");
            BTreeSet::new()
        }
    }
}

/// The addresses to listen on that are not in `served` yet, by [`listen_on`]'s rule.
fn new_addresses(
    port: u16,
    reported: impl IntoIterator<Item = IpAddr>,
    found: &BTreeSet<IpAddr>,
    served: &BTreeSet<SocketAddr>,
) -> Vec<SocketAddr> {
    listen_on(port, reported, found)
        .into_iter()
        .filter(|addr| !served.contains(addr))
        .collect()
}

/// The `served` addresses whose IP Tailscale no longer reports: it logged out or moved to
/// another tailnet. An interface may still carry one, and another VPN can hand it out next.
fn withdrawn(
    reported: &BTreeSet<IpAddr>,
    served: impl IntoIterator<Item = SocketAddr>,
) -> Vec<SocketAddr> {
    served
        .into_iter()
        .filter(|addr| !reported.contains(&addr.ip()))
        .collect()
}

/// Keeps this machine in the shared machine list: each time the address watch hears from
/// Tailscale (`answered`, with the addresses `ip` gave), hands what Tailscale calls this machine
/// to `listing`, which also reads the watch's mark that Tailscale was away. It runs apart from
/// the watch, so an edit waiting on the coordinator never holds up binding an address.
///
/// `ask` gives what Tailscale calls this machine: [`own_entry`] in the daemon.
///
/// `tailscale status` is asked only when [`Told`] has no answer for what `ip` said. Each look
/// still reads this machine's copy of the settings: that is what moves back an address another
/// machine's edit put back.
async fn list_this_machine<F>(
    mut answered: tokio::sync::watch::Receiver<BTreeSet<IpAddr>>,
    mut listing: api::machine_names::Listing,
    store: Arc<Mutex<Store>>,
    me: foundry_proto::ids::MachineId,
    ask: impl Fn() -> F,
) where
    F: Future<Output = Result<Entry, String>>,
{
    let mut told = Told::default();
    let mut warned = false;
    while answered.changed().await.is_ok() {
        let ips = answered.borrow_and_update().clone();
        let entry = told.entry(&ips, &ask).await;
        list_unless_removed(&mut listing, &store, me, &mut warned, entry).await;
    }
}

/// [`api::machine_names::Listing::list`], unless this machine's copy of the settings shows it
/// was removed from the fleet ([`join::is_removed`]): then nothing is listed, so a removed
/// machine never takes itself back, and it warns once, in `warned`. A machine never listed has
/// no such stamp, so its first listing is as ever.
pub async fn list_unless_removed(
    listing: &mut api::machine_names::Listing,
    store: &Arc<Mutex<Store>>,
    me: foundry_proto::ids::MachineId,
    warned: &mut bool,
    entry: Result<Entry, String>,
) {
    let settings = crate::sync::on_store(store, |store| store.settings()).await;
    if let Ok(settings) = &settings
        && join::is_removed(settings, me)
    {
        if !*warned {
            tracing::warn!(
                "this machine was removed from the fleet and no longer lists itself; it needs a \
                 new identity to join again"
            );
        }
        *warned = true;
        return;
    }
    listing.list(entry).await;
}

/// What `tailscale status` last said this machine is, and the addresses `ip` gave just before,
/// so an unchanged `ip` answer is not followed by another `status` process every rescan.
#[derive(Default)]
struct Told {
    ips: BTreeSet<IpAddr>,
    entry: Option<Entry>,
}

impl Told {
    /// The entry for `ips`, `ip`'s answer: the one kept for the same answer, else what `ask`
    /// gives. An entry is kept only when `ip` gave its address too, so a `status` read while the
    /// address moved, or one that failed, is asked again on the next answer.
    async fn entry<F>(
        &mut self,
        ips: &BTreeSet<IpAddr>,
        ask: impl FnOnce() -> F,
    ) -> Result<Entry, String>
    where
        F: Future<Output = Result<Entry, String>>,
    {
        if let Some(entry) = &self.entry
            && self.ips == *ips
        {
            return Ok(entry.clone());
        }
        let asked = ask().await;
        self.ips = ips.clone();
        self.entry = asked
            .as_ref()
            .ok()
            .filter(|entry| {
                entry
                    .address
                    .parse()
                    .is_ok_and(|address: IpAddr| ips.contains(&address))
            })
            .cloned();
        asked
    }
}

/// How often Tailscale is asked again for an address that has come up.
const RESCAN: Duration = Duration::from_secs(5);

/// How many asks of Tailscale in a row may run past their time before the watch takes it as
/// not answering and stops every server. An ask that times out takes `ASK_WITHIN` (3 s) and
/// the next waits [`RESCAN`] (5 s), so timed-out asks are about 8 s apart and the third comes
/// about 24 s after the last answer. The issue chose three about the fleet's offline limit
/// ([`OFFLINE_AFTER`](crate::sync::OFFLINE_AFTER)): one or two slow asks are not worth
/// dropping the addresses for, a third is a Tailscale that is not answering.
const TIMEOUTS_BEFORE_AWAY: u32 = 3;

/// Serves the app on every address Tailscale reports for this machine, now and as they
/// appear, and stops serving one it no longer reports: the daemon can start before Tailscale
/// does, and Tailscale can log out or move to another tailnet while it runs.
struct Tailscale {
    port: u16,
    app: Router,
    /// The Tailscale addresses being served, each with its server's task.
    served: BTreeMap<SocketAddr, AbortHandle>,
    /// The addresses that failed to bind, so each is warned about once.
    failed: BTreeSet<SocketAddr>,
    /// Whether the servers were stopped because Tailscale could not be asked, so that is warned
    /// about once until it answers again.
    unanswered: bool,
    /// How many asks in a row have run past their time. An answer or a definite failure sets it
    /// back to zero; at [`TIMEOUTS_BEFORE_AWAY`] the watch is `unanswered`.
    timeouts: u32,
    servers: JoinSet<SocketAddr>,
    /// Given `ip`'s answer each time Tailscale answers, so the machine list entry is kept up
    /// to date.
    answered: tokio::sync::watch::Sender<BTreeSet<IpAddr>>,
    /// Set when the watch stops serving because Tailscale cannot be asked, until the machine list entry's [`Listing`] reads it.
    ///
    /// [`Listing`]: api::machine_names::Listing
    away: Arc<AtomicBool>,
}

impl Tailscale {
    fn new(port: u16, app: Router) -> Self {
        Self {
            port,
            app,
            served: BTreeMap::new(),
            failed: BTreeSet::new(),
            unanswered: false,
            timeouts: 0,
            servers: JoinSet::new(),
            answered: tokio::sync::watch::Sender::new(BTreeSet::new()),
            away: Arc::new(AtomicBool::new(false)),
        }
    }

    /// The machine list entry this watch keeps up to date. It gives peers' copies
    /// [`OFFLINE_AFTER`](crate::sync::OFFLINE_AFTER) to arrive, and reads the mark this watch
    /// sets when Tailscale fails, so it waits again after Tailscale was away.
    fn listing(
        &self,
        me: foundry_proto::ids::MachineId,
        key: foundry_proto::hex::Hex,
        coordinator: Arc<crate::coordinator::Coordinator>,
        store: Arc<Mutex<Store>>,
    ) -> api::machine_names::Listing {
        api::machine_names::Listing::new(
            me,
            key,
            coordinator,
            store,
            crate::sync::OFFLINE_AFTER,
            self.away.clone(),
        )
    }

    /// Binds each address in Tailscale's answer, `reported`, not served yet, and stops the
    /// server on each served address the answer leaves out, so it takes no new connection; one
    /// already open is not cut. A server that ended is served again. When Tailscale cannot be
    /// asked for a definite reason (logged out, stopped, not installed, or it printed what is
    /// not an address), it counts as reporting nothing: every server is stopped and none is
    /// bound until it answers. An ask that only ran past its time ([`AskError::TimedOut`]) is
    /// borne: the servers stay, none is stopped or bound, Tailscale is not marked away and
    /// nothing is told it answered, until [`TIMEOUTS_BEFORE_AWAY`] asks in a row have timed
    /// out, which is then a failed ask. `first` says this is the start, when having none is
    /// worth a warning.
    async fn scan(&mut self, first: bool, reported: Result<BTreeSet<IpAddr>, AskError>) {
        while let Some(ended) = self.servers.try_join_next() {
            if let Ok(addr) = ended {
                self.served.remove(&addr);
            }
        }
        let reported = match reported {
            Ok(reported) => {
                self.unanswered = false;
                self.timeouts = 0;
                self.answered.send_replace(reported.clone());
                reported
            }
            Err(AskError::TimedOut(why)) => {
                self.timeouts = self.timeouts.saturating_add(1);
                if self.unanswered {
                    BTreeSet::new()
                } else if self.timeouts < TIMEOUTS_BEFORE_AWAY {
                    if self.timeouts == 1 {
                        if self.served.is_empty() {
                            tracing::warn!(
                                "Tailscale did not answer in time, so no address is listened on yet (peers cannot reach this machine until it answers): {why}"
                            );
                        } else {
                            tracing::warn!(
                                "Tailscale did not answer in time, so the addresses already listened on stay: {why}"
                            );
                        }
                    }
                    return;
                } else {
                    tracing::warn!(
                        "Tailscale did not answer {} times in a row, so none is listened on until it answers: {why}",
                        self.timeouts
                    );
                    self.unanswered = true;
                    self.away.store(true, Ordering::Relaxed);
                    BTreeSet::new()
                }
            }
            Err(AskError::Failed(why)) => {
                self.timeouts = 0;
                if !self.unanswered {
                    tracing::warn!(
                        "cannot ask Tailscale for this machine's addresses, so none is listened on until it answers: {why}"
                    );
                }
                self.unanswered = true;
                self.away.store(true, Ordering::Relaxed);
                BTreeSet::new()
            }
        };
        for addr in withdrawn(&reported, self.served.keys().copied()) {
            if let Some(server) = self.served.remove(&addr) {
                server.abort();
                tracing::info!("stopped listening on {addr}: Tailscale no longer reports it");
            }
        }
        if self.unanswered {
            return;
        }
        let found = interface_addresses();
        let served = self.served.keys().copied().collect();
        for addr in new_addresses(self.port, reported, &found, &served) {
            match api::bind(addr).await {
                Ok(listener) => {
                    tracing::info!("listening on {addr}");
                    self.failed.remove(&addr);
                    let app = self.app.clone();
                    let server = self.servers.spawn(async move {
                        serve_on(listener, app).await;
                        addr
                    });
                    self.served.insert(addr, server);
                }
                Err(error) => {
                    if self.failed.insert(addr) {
                        tracing::warn!("{error}");
                    }
                }
            }
        }
        if first && self.served.is_empty() {
            tracing::warn!(
                "no Tailscale address is bound yet, so peers cannot reach this machine until one appears"
            );
        }
    }

    /// Asks again every [`RESCAN`], for ever.
    async fn watch(mut self) {
        loop {
            tokio::time::sleep(RESCAN).await;
            self.scan(false, tailscale_ips().await).await;
        }
    }
}

/// Serves `app` on `listener` until the server fails.
async fn serve_on(listener: tokio::net::TcpListener, app: Router) {
    let served = axum::serve(
        without_delay(listener),
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await;
    if let Err(error) = served {
        tracing::error!("the server failed: {error}");
    }
}

/// `listener`, with Nagle's algorithm off on each connection it accepts, so a terminal's small
/// writes, such as the echo of a key, go out at once rather than wait on the client's delayed
/// acknowledgement of the last one. A connection it cannot be turned off for is served as it is.
fn without_delay(
    listener: tokio::net::TcpListener,
) -> axum::serve::TapIo<tokio::net::TcpListener, fn(&mut tokio::net::TcpStream)> {
    use axum::serve::ListenerExt as _;
    listener.tap_io(|tcp| {
        let _ = tcp.set_nodelay(true);
    })
}

#[cfg(test)]
mod tests {
    use foundry_proto::hex::Hex;
    use std::ffi::OsString;
    use std::net::{IpAddr, SocketAddr};
    use std::path::PathBuf;
    use std::time::Duration;

    use axum::Router;

    use foundry_proto::ids::MachineId;
    use foundry_proto::settings::{SettingKey, SharedSettings, StampKey};

    use super::*;
    use crate::tailscale::AskError;
    use crate::test_log::Logged;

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

    fn os(text: &str) -> Option<OsString> {
        Some(text.into())
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn the_port_defaults_to_7433() {
        assert_eq!(port_from(None), Ok(7433));
    }

    #[test]
    fn the_port_is_foundry_port_when_set() {
        assert_eq!(port_from(os("7500")), Ok(7500));
    }

    #[test]
    fn a_port_that_is_not_a_number_names_foundry_port() {
        let error = port_from(os("not-a-port")).unwrap_err();
        assert!(error.contains("FOUNDRY_PORT"), "{error}");
        assert!(error.contains("not-a-port"), "{error}");
    }

    /// An ask that failed for a definite reason.
    fn failed(why: &str) -> Result<BTreeSet<IpAddr>, AskError> {
        Err(AskError::Failed(why.to_owned()))
    }

    /// An ask that ran past its time.
    fn timed_out() -> Result<BTreeSet<IpAddr>, AskError> {
        Err(AskError::TimedOut(
            "`tailscale ip` did not answer".to_owned(),
        ))
    }

    fn ips<const N: usize>(texts: [&str; N]) -> BTreeSet<IpAddr> {
        texts.into_iter().map(ip).collect()
    }

    #[test]
    fn the_daemon_listens_on_tailscale_addresses_only_each_once() {
        let reported = [
            ip("100.101.102.103"),
            ip("fd7a:115c:a1e0::1"),
            ip("127.0.0.1"),
            ip("0.0.0.0"),
            ip("fe80::1"),
            ip("8.8.8.8"),
            ip("100.101.102.103"),
        ];
        let found = ips([
            "192.168.1.20",
            "100.101.102.103",
            "fd7a:115c:a1e0::1",
            "127.0.0.1",
            "0.0.0.0",
            "fe80::1",
            "8.8.8.8",
        ]);
        let listening: Vec<SocketAddr> = listen_on(7433, reported, &found);

        assert_eq!(
            listening,
            vec![
                "100.101.102.103:7433".parse().unwrap(),
                "[fd7a:115c:a1e0::1]:7433".parse().unwrap(),
            ]
        );
    }

    #[test]
    fn with_no_tailscale_there_is_nothing_besides_loopback_to_listen_on() {
        let found = ips(["10.0.0.5", "127.0.0.1", "100.64.0.1"]);
        assert!(listen_on(9000, [], &found).is_empty());
    }

    /// Cloudflare WARP hands out 100.96.x.x on a `utun`: in Tailscale's range, on the kind of
    /// interface Tailscale uses on macOS, yet every device on that VPN could reach the API.
    #[test]
    fn a_vpn_address_on_a_utun_that_tailscale_does_not_report_is_not_listened_on() {
        // utun5 has WARP's 100.96.0.5, utun4 has Tailscale's 100.101.102.103.
        let found = ips(["100.96.0.5", "100.101.102.103"]);
        let reported = [ip("100.101.102.103")];

        assert_eq!(
            listen_on(7433, reported, &found),
            vec![addr("100.101.102.103:7433")]
        );
    }

    /// A carrier-grade NAT or phone hotspot hands out addresses in Tailscale's range on an
    /// ordinary interface, where anyone on that network could reach the API.
    #[test]
    fn a_tailscale_range_address_tailscale_does_not_report_is_not_listened_on() {
        let found = ips(["100.72.10.5", "100.72.10.6", "fd7a:115c:a1e0::2"]);
        assert!(listen_on(7433, [ip("100.64.0.1")], &found).is_empty());
    }

    /// Tailscale can report an address before this machine's tunnel carries it.
    #[test]
    fn a_reported_address_no_interface_has_yet_is_not_listened_on() {
        assert!(listen_on(7433, [ip("100.64.0.1")], &BTreeSet::new()).is_empty());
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

    #[test]
    fn the_data_directory_is_made_private() {
        use std::os::unix::fs::PermissionsExt as _;
        let parent = tempfile::tempdir().unwrap();
        let home = parent.path().join("a/b");

        make_home(&home).unwrap();

        let mode = std::fs::metadata(&home).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    /// A directory that exists may be shared or the user's own home: it is never chmodded.
    #[test]
    fn a_wider_existing_data_directory_is_refused_and_left_as_it_is() {
        use std::os::unix::fs::PermissionsExt as _;
        let parent = tempfile::tempdir().unwrap();
        let home = parent.path().join("home");
        std::fs::create_dir(&home).unwrap();
        for wider in [0o755, 0o750, 0o701] {
            std::fs::set_permissions(&home, std::fs::Permissions::from_mode(wider)).unwrap();

            let error = make_home(&home).unwrap_err().to_string();

            assert!(error.contains(&home.display().to_string()), "{error}");
            assert!(error.contains("chmod 700"), "{error}");
            let mode = std::fs::metadata(&home).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, wider, "{wider:o}");
        }
    }

    #[test]
    fn an_existing_private_data_directory_is_used() {
        use std::os::unix::fs::PermissionsExt as _;
        let parent = tempfile::tempdir().unwrap();
        let home = parent.path().join("home");
        std::fs::create_dir(&home).unwrap();
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700)).unwrap();

        make_home(&home).unwrap();
    }

    fn addr(text: &str) -> SocketAddr {
        text.parse().unwrap()
    }

    #[test]
    fn only_tailscale_addresses_not_yet_served_are_new() {
        let served: BTreeSet<SocketAddr> = [addr("100.101.102.103:7433")].into();
        let reported = [
            ip("100.101.102.103"),
            ip("100.64.0.9"),
            ip("fd7a:115c:a1e0::1"),
            ip("100.64.0.9"),
        ];
        let found = ips([
            "100.101.102.103",
            "100.64.0.9",
            "192.168.1.20",
            "fd7a:115c:a1e0::1",
            "127.0.0.1",
        ]);

        assert_eq!(
            new_addresses(7433, reported, &found, &served),
            vec![addr("100.64.0.9:7433"), addr("[fd7a:115c:a1e0::1]:7433")]
        );
    }

    #[test]
    fn with_everything_served_nothing_is_new() {
        let served: BTreeSet<SocketAddr> = [addr("100.64.0.9:7433")].into();
        let found = ips(["10.0.0.5", "100.64.0.9"]);

        assert!(new_addresses(7433, [ip("100.64.0.9")], &found, &served).is_empty());
    }

    /// The daemon can start before Tailscale: an address it reports later is new then, once.
    #[test]
    fn an_address_tailscale_reports_after_the_start_is_new_once() {
        let found = ips(["100.64.0.9"]);
        let mut served = BTreeSet::new();
        assert!(new_addresses(7433, [], &found, &served).is_empty());

        let later = new_addresses(7433, [ip("100.64.0.9")], &found, &served);
        assert_eq!(later, vec![addr("100.64.0.9:7433")]);

        served.extend(later);
        assert!(new_addresses(7433, [ip("100.64.0.9")], &found, &served).is_empty());
    }

    /// Tailscale logged out or moved to another tailnet: an address it no longer reports is
    /// withdrawn, though an interface may still carry it, and one it still reports stays.
    #[test]
    fn a_served_address_tailscale_no_longer_reports_is_withdrawn() {
        let served = [addr("100.101.102.103:7433"), addr("100.64.0.9:7433")];

        assert_eq!(
            withdrawn(&ips(["100.64.0.9"]), served),
            vec![addr("100.101.102.103:7433")]
        );
        assert!(withdrawn(&ips(["100.101.102.103", "100.64.0.9"]), served).is_empty());
    }

    /// A watcher serving `addr` with a server that runs until it is stopped.
    fn serving(addr: SocketAddr) -> Tailscale {
        let mut tailscale = Tailscale::new(7433, Router::new());
        let server = tailscale.servers.spawn(async move {
            std::future::pending::<()>().await;
            addr
        });
        tailscale.served.insert(addr, server);
        tailscale
    }

    /// Waits for the watcher's one server to end, and says whether it was stopped.
    async fn stopped(mut tailscale: Tailscale) -> bool {
        let ended = tokio::time::timeout(Duration::from_secs(5), tailscale.servers.join_next())
            .await
            .expect("the server was not stopped")
            .unwrap();
        ended.is_err_and(|error| error.is_cancelled())
    }

    /// A server for an address Tailscale stops reporting is stopped, so nothing listens there
    /// if the address turns up again on another VPN.
    #[tokio::test]
    async fn the_server_on_an_address_tailscale_no_longer_reports_is_stopped() {
        let gone = addr("100.101.102.103:7433");
        let mut tailscale = serving(gone);

        tailscale.scan(false, Ok(ips(["100.64.0.9"]))).await;

        assert!(!tailscale.served.contains_key(&gone));
        assert!(stopped(tailscale).await);
    }

    /// A keystroke's echo is a few bytes, and with Nagle's algorithm on it waits for the
    /// browser's delayed acknowledgement of the last write before it goes.
    #[tokio::test]
    async fn each_connection_the_api_accepts_sends_small_writes_at_once() {
        use axum::serve::Listener as _;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mut listener = without_delay(listener);
        let _client = tokio::net::TcpStream::connect(addr).await.unwrap();

        let (accepted, _) = listener.accept().await;

        assert!(accepted.nodelay().unwrap(), "Nagle's algorithm is on");
    }

    /// When Tailscale cannot be asked, it counts as reporting nothing: every server is stopped
    /// until it answers again, and the failure is still warned about once.
    #[tokio::test]
    async fn when_tailscale_cannot_be_asked_every_server_is_stopped() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let mut tailscale = serving(addr("100.101.102.103:7433"));

        tailscale.scan(false, failed("logged out")).await;
        tailscale.scan(false, failed("logged out")).await;

        assert!(tailscale.served.is_empty());
        assert_eq!(logged.warnings().len(), 1, "{:?}", logged.warnings());
        assert!(stopped(tailscale).await);
    }

    /// One ask that runs past its time says nothing about Tailscale: the addresses served stay,
    /// Tailscale is not marked away and nothing is told it answered.
    #[tokio::test]
    async fn one_ask_that_times_out_keeps_the_servers_and_does_not_mark_tailscale_away() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let kept = addr("100.101.102.103:7433");
        let mut tailscale = serving(kept);
        let answered = tailscale.answered.subscribe();

        tailscale.scan(false, timed_out()).await;

        assert!(tailscale.served.contains_key(&kept));
        assert!(!tailscale.away.load(Ordering::Relaxed));
        assert!(!answered.has_changed().unwrap());
        assert!(
            tokio::time::timeout(Duration::from_millis(100), tailscale.servers.join_next())
                .await
                .is_err(),
            "none aborted"
        );
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("stay"), "{warnings:?}");
    }

    /// At the start, with nothing served, the first timeout is one warning that says nothing is
    /// listened on yet, not that addresses stay.
    #[tokio::test]
    async fn a_first_ask_that_times_out_at_the_start_warns_once_and_binds_nothing() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let mut tailscale = Tailscale::new(7433, Router::new());

        tailscale.scan(true, timed_out()).await;

        assert!(tailscale.served.is_empty());
        assert!(tailscale.servers.is_empty());
        assert!(!tailscale.away.load(Ordering::Relaxed));
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("no address is listened on yet"),
            "{warnings:?}"
        );
        assert!(
            warnings[0].contains("`tailscale ip` did not answer"),
            "{warnings:?}"
        );
        assert!(!warnings[0].contains("stay"), "{warnings:?}");
    }

    /// Three in a row are a failed ask: every server stops and Tailscale is marked away, with
    /// one warning at the first and one at the third.
    #[tokio::test]
    async fn three_asks_in_a_row_that_time_out_stop_every_server() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let mut tailscale = serving(addr("100.101.102.103:7433"));

        tailscale.scan(false, timed_out()).await;
        tailscale.scan(false, timed_out()).await;
        assert!(!tailscale.served.is_empty());
        assert!(!tailscale.away.load(Ordering::Relaxed));
        tailscale.scan(false, timed_out()).await;

        assert!(tailscale.served.is_empty());
        assert!(tailscale.away.load(Ordering::Relaxed));
        assert_eq!(logged.warnings().len(), 2, "{:?}", logged.warnings());
        // A fourth changes nothing and says nothing.
        tailscale.scan(false, timed_out()).await;
        assert_eq!(logged.warnings().len(), 2, "{:?}", logged.warnings());
        assert!(stopped(tailscale).await);
    }

    /// An answer sets the count of timeouts back to zero.
    #[tokio::test]
    async fn an_answer_between_timeouts_starts_the_count_again() {
        let _capture = Logged::default().capture();
        let kept = addr("100.101.102.103:7433");
        let mut tailscale = serving(kept);

        tailscale.scan(false, timed_out()).await;
        tailscale.scan(false, timed_out()).await;
        tailscale.scan(false, Ok(ips(["100.101.102.103"]))).await;
        tailscale.scan(false, timed_out()).await;
        tailscale.scan(false, timed_out()).await;

        assert!(tailscale.served.contains_key(&kept));
        assert!(!tailscale.away.load(Ordering::Relaxed));
    }

    /// A definite failure stops at once, after a timeout as before one.
    #[tokio::test]
    async fn a_definite_failure_after_a_timeout_stops_the_servers_at_once() {
        let _capture = Logged::default().capture();
        let mut tailscale = serving(addr("100.101.102.103:7433"));

        tailscale.scan(false, timed_out()).await;
        tailscale.scan(false, failed("logged out")).await;

        assert!(tailscale.served.is_empty());
        assert!(tailscale.away.load(Ordering::Relaxed));
        assert!(stopped(tailscale).await);
    }

    /// Not installed, not running or logged out: nothing besides loopback is bound, and the
    /// reason is logged once, not on every rescan.
    #[tokio::test]
    async fn when_tailscale_cannot_be_asked_nothing_is_bound_and_one_warning_says_why() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let mut tailscale = Tailscale::new(7433, Router::new());
        let cannot = || failed("Tailscale is stopped.");

        tailscale.scan(true, cannot()).await;
        tailscale.scan(false, cannot()).await;
        tailscale.scan(false, cannot()).await;

        assert!(tailscale.served.is_empty());
        assert!(tailscale.servers.is_empty());
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("Tailscale is stopped."),
            "{warnings:?}"
        );
    }

    /// The listing restarts its wait after Tailscale was away: the watch says so until it is
    /// read, however many answers come before.
    #[tokio::test]
    async fn an_ask_that_fails_marks_tailscale_away_until_the_mark_is_read() {
        // Captured as the warning tests capture it: a test that hits this warning with no
        // subscriber can register its call site as off while another test is counting it.
        let _capture = Logged::default().capture();
        let mut tailscale = Tailscale::new(7433, Router::new());
        assert!(!tailscale.away.load(Ordering::Relaxed));

        tailscale.scan(false, failed("logged out")).await;
        tailscale.scan(false, Ok(BTreeSet::new())).await;

        assert!(tailscale.away.swap(false, Ordering::Relaxed));
        tailscale.scan(false, Ok(BTreeSet::new())).await;
        assert!(!tailscale.away.load(Ordering::Relaxed));
    }

    /// The listing the watch hands out reads the watch's own away mark: an edit found before
    /// an ask fails waits its whole settle time again once Tailscale answers.
    #[tokio::test(start_paused = true)]
    async fn the_listing_waits_again_after_its_watch_found_tailscale_away() {
        // Captured as the warning tests capture it: a test that hits this warning with no
        // subscriber can register its call site as off while another test is counting it.
        let _capture = Logged::default().capture();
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
        peers.coordinate(coordinator.clone());
        let mut tailscale = Tailscale::new(7433, Router::new());
        let mut listing = tailscale.listing(
            me,
            foundry_proto::hex::Hex::default(),
            coordinator,
            store.clone(),
        );
        let here = || {
            Ok(Entry {
                name: "personal-mac".into(),
                address: "100.91.54.18".into(),
            })
        };
        let listed = || {
            store
                .lock()
                .unwrap()
                .settings()
                .unwrap()
                .machines
                .iter()
                .any(|m| m.id == me)
        };
        listing.list(here()).await;

        tokio::time::sleep(crate::sync::OFFLINE_AFTER).await;
        tailscale.scan(false, failed("logged out")).await;
        listing.list(here()).await;
        assert!(!listed(), "the look after Tailscale was away sends nothing");

        tokio::time::sleep(crate::sync::OFFLINE_AFTER).await;
        listing.list(here()).await;
        assert!(listed());
    }

    /// Each answer, the same as the last or not, is handed to the listing with its addresses;
    /// an ask that fails is not.
    #[tokio::test]
    async fn each_answer_is_handed_on_with_its_addresses_and_a_failure_is_not() {
        let _capture = Logged::default().capture();
        let mut tailscale = Tailscale::new(7433, Router::new());
        let mut answered = tailscale.answered.subscribe();
        // Addresses no interface here carries, so nothing is bound.
        let ips = BTreeSet::from([ip("100.127.254.253")]);

        for _ in 0..2 {
            tailscale.scan(false, Ok(ips.clone())).await;
            assert!(answered.has_changed().unwrap());
            assert_eq!(*answered.borrow_and_update(), ips);
        }
        tailscale.scan(false, failed("logged out")).await;
        assert!(!answered.has_changed().unwrap());
    }

    /// `tailscale status` is asked again only when `ip`'s answer changed, the last ask gave no
    /// entry, or the entry's address is not among the addresses `ip` gave.
    #[tokio::test]
    async fn tailscale_status_is_asked_again_only_when_what_ip_said_changed() {
        use std::sync::atomic::AtomicUsize;

        let asks = AtomicUsize::new(0);
        let at = |address: &str| {
            let address = address.to_owned();
            let asks = &asks;
            move || {
                asks.fetch_add(1, Ordering::Relaxed);
                async move {
                    Ok(Entry {
                        name: "personal-mac".into(),
                        address,
                    })
                }
            }
        };
        let failing = || {
            asks.fetch_add(1, Ordering::Relaxed);
            async { Err("status failed".to_owned()) }
        };
        let ips = |text: &str| BTreeSet::from([ip(text)]);
        let mut told = Told::default();

        let first = told.entry(&ips("100.91.54.18"), at("100.91.54.18")).await;
        let again = told.entry(&ips("100.91.54.18"), at("100.91.54.18")).await;
        assert_eq!(again, first);
        assert_eq!(asks.load(Ordering::Relaxed), 1, "the same answer asks once");

        let moved = told.entry(&ips("100.91.54.19"), at("100.91.54.19")).await;
        assert_eq!(moved.map(|e| e.address), Ok("100.91.54.19".to_owned()));
        assert_eq!(asks.load(Ordering::Relaxed), 2, "a new answer asks again");

        assert!(told.entry(&ips("100.91.54.20"), failing).await.is_err());
        told.entry(&ips("100.91.54.20"), at("100.91.54.20"))
            .await
            .unwrap();
        assert_eq!(
            asks.load(Ordering::Relaxed),
            4,
            "a failed ask is asked again"
        );

        // `status` read before the move: its address is not one `ip` gave, so it is not kept.
        told.entry(&ips("100.91.54.21"), at("100.91.54.20"))
            .await
            .unwrap();
        let read = told.entry(&ips("100.91.54.21"), at("100.91.54.21")).await;
        assert_eq!(read.map(|e| e.address), Ok("100.91.54.21".to_owned()));
        assert_eq!(
            asks.load(Ordering::Relaxed),
            6,
            "a status ip disagrees with is asked again"
        );
    }

    /// After Tailscale answers again, a new failure is worth a new warning.
    #[tokio::test]
    async fn a_failure_after_tailscale_answered_again_is_warned_again() {
        let logged = Logged::default();
        let _capture = logged.capture();
        let mut tailscale = Tailscale::new(7433, Router::new());

        tailscale.scan(false, failed("not running")).await;
        tailscale.scan(false, Ok(BTreeSet::new())).await;
        tailscale.scan(false, failed("logged out")).await;

        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[1].contains("logged out"), "{warnings:?}");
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
        use crate::attention::Kind;
        use crate::placement::{Queue, WAITING_ALERT_AFTER, Want};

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
        let attention = attention(
            me,
            &store,
            &peers,
            coordinator,
            gateway,
            &placements,
            clock.clone(),
            freshness,
            Arc::new(MarksNothing),
            crate::factory::Trackers::new(
                Arc::new(crate::secrets::MemorySecrets::default()),
                clock,
            ),
            Arc::new(crate::secrets::MemorySecrets::default()),
            Arc::new(crate::skills::fetch::Fetcher::new(
                me,
                data.path().to_owned(),
                store.clone(),
                Arc::new(peers.clone()),
            )),
        );
        placements.wait(
            Want {
                project: foundry_proto::ids::ProjectId::random(),
                base: "main".into(),
                name: "fix login".into(),
                model: "opus".into(),
                prompt: None,
            },
            Vec::new(),
        );
        tokio::time::advance(WAITING_ALERT_AFTER).await;
        let items = attention.items().await.unwrap();
        assert!(
            items.iter().any(|item| item.kind == Kind::PlacementWaiting),
            "{items:?}"
        );
    }

    #[tokio::test]
    async fn the_attention_list_holds_a_skill_a_launch_gave_up_on() {
        use crate::attention::Kind;
        use crate::skills::fetch::Fetcher;
        use foundry_proto::settings::{SharedSettings, Skill};

        let data = tempfile::tempdir().unwrap();
        let me = foundry_proto::ids::MachineId::random();
        let skill = Skill {
            id: foundry_proto::ids::SkillId::random(),
            name: "weekly-deps".into(),
            description: "Updates the dependencies.".into(),
            digest: "a".repeat(64),
            size: 10,
            files: 1,
        };
        let mut held = Store::open(data.path().join("foundry.db")).unwrap();
        assert!(
            held.apply_settings(SharedSettings {
                seq: 1,
                skills: [(skill.id, skill.clone())].into(),
                ..SharedSettings::default()
            })
            .unwrap()
        );
        let store = Arc::new(Mutex::new(held));
        let peers = Peers::new(me, store.clone(), Arc::new(WsDialer { port: 9 }));
        let coordinator = Arc::new(crate::coordinator::Coordinator::new(
            me,
            store.clone(),
            peers.clone(),
        ));
        let clock: Arc<dyn crate::clock::Clock> = Arc::new(crate::clock::FakeClock::new());
        let fetcher = Arc::new(Fetcher::new(
            me,
            data.path().to_owned(),
            store.clone(),
            Arc::new(peers.clone()),
        ));
        let attention = attention(
            me,
            &store,
            &peers,
            coordinator,
            Arc::new(gateway::Reader::new(
                None,
                Arc::new(crate::secrets::MemorySecrets::default()),
            )),
            &Arc::new(crate::placement::Queue::new(me)),
            clock.clone(),
            Arc::new(Freshness::new(clock.clone())),
            Arc::new(MarksNothing),
            crate::factory::Trackers::new(
                Arc::new(crate::secrets::MemorySecrets::default()),
                clock,
            ),
            Arc::new(crate::secrets::MemorySecrets::default()),
            fetcher.clone(),
        );

        fetcher.want(std::slice::from_ref(&skill.digest));

        let items = attention.items().await.unwrap();
        let missing: Vec<&str> = items
            .iter()
            .filter(|item| item.kind == Kind::SkillMissing)
            .map(|item| item.id.as_str())
            .collect();
        assert_eq!(
            missing,
            [format!("skill_missing:{}", skill.id)],
            "{items:?}"
        );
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

    /// A coordinator and listing for a machine that acts alone, over a store holding what
    /// `settings` makes of an empty copy.
    fn listing_over(
        settings: impl FnOnce(MachineId, &mut SharedSettings),
    ) -> (
        tempfile::TempDir,
        MachineId,
        Arc<Mutex<Store>>,
        api::machine_names::Listing,
    ) {
        struct Nobody;
        impl crate::sync::Dialer for Nobody {
            fn dial(
                &self,
                _: &foundry_proto::settings::Machine,
            ) -> futures::future::BoxFuture<'static, io::Result<crate::sync::Conn>> {
                Box::pin(async { Err(io::Error::other("nobody")) })
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let me = foundry_proto::ids::MachineId::random();
        let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
        let mut held = store.settings().unwrap();
        held.seq += 1;
        settings(me, &mut held);
        store.apply_settings(held).unwrap();
        let store = Arc::new(Mutex::new(store));
        let peers = Peers::new(me, store.clone(), Arc::new(Nobody));
        let coordinator = Arc::new(crate::coordinator::Coordinator::new(
            me,
            store.clone(),
            peers.clone(),
        ));
        peers.coordinate(coordinator.clone());
        let listing = api::machine_names::Listing::new(
            me,
            Hex::of(&[0xab; 32]),
            coordinator,
            store.clone(),
            Duration::ZERO,
            Arc::new(AtomicBool::new(false)),
        );
        (dir, me, store, listing)
    }

    fn here() -> Entry {
        Entry {
            name: "studio".into(),
            address: "100.64.0.1".into(),
        }
    }

    #[tokio::test]
    async fn a_machine_removed_from_the_fleet_does_not_list_itself_again() {
        let (_dir, me, store, mut listing) = listing_over(|me, settings| {
            settings.stamps.insert(
                StampKey::Setting(SettingKey::Machine(me)),
                foundry_proto::settings::Stamp { seq: 1, by: me },
            );
        });
        let before = store.lock().unwrap().settings().unwrap();
        let mut warned = false;

        for _ in 0..5 {
            list_unless_removed(&mut listing, &store, me, &mut warned, Ok(here())).await;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let after = store.lock().unwrap().settings().unwrap();
        assert_eq!(after.seq, before.seq);
        assert!(after.machines.is_empty());
        assert!(warned);
    }

    #[tokio::test]
    async fn a_machine_never_listed_lists_itself_as_before() {
        let (_dir, me, store, mut listing) = listing_over(|_, _| {});
        let mut warned = false;

        list_unless_removed(&mut listing, &store, me, &mut warned, Ok(here())).await;

        let after = store.lock().unwrap().settings().unwrap();
        assert!(after.machines.iter().any(|m| m.id == me));
        assert!(!warned);
    }

    /// Runs the daemon's own listing loop on a lone machine whose Tailscale says it is `here`,
    /// sends `changes` address changes, and gives the loop time to act.
    async fn run_loop(
        settings: impl FnOnce(MachineId, &mut SharedSettings),
        changes: u8,
    ) -> (tempfile::TempDir, Arc<Mutex<Store>>, MachineId) {
        let (dir, me, store, listing) = listing_over(settings);
        let (sender, answered) = tokio::sync::watch::channel(BTreeSet::new());
        let looping = tokio::spawn(list_this_machine(
            answered,
            listing,
            store.clone(),
            me,
            || async { Ok(here()) },
        ));
        for n in 0..changes {
            sender
                .send(BTreeSet::from([ip(&format!("100.64.0.{}", n + 1))]))
                .unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        looping.abort();
        // The directory is returned so it outlives the test's last read of the store.
        (dir, store, me)
    }

    #[tokio::test]
    async fn the_daemons_listing_loop_never_lists_a_machine_that_was_removed() {
        let (_dir, store, me) = run_loop(
            |me, settings| {
                settings.stamps.insert(
                    StampKey::Setting(SettingKey::Machine(me)),
                    foundry_proto::settings::Stamp { seq: 1, by: me },
                );
            },
            4,
        )
        .await;

        let after = store.lock().unwrap().settings().unwrap();
        assert!(after.machines.iter().all(|m| m.id != me), "{after:?}");
    }

    #[tokio::test]
    async fn the_daemons_listing_loop_lists_a_machine_never_removed() {
        let (_dir, store, me) = run_loop(|_, _| {}, 2).await;

        let after = store.lock().unwrap().settings().unwrap();
        assert!(after.machines.iter().any(|m| m.id == me), "{after:?}");
    }
}
