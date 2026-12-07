//! The HTTP and WebSocket API the UI talks to.
//!
//! - `GET /api/state`: the full synced state, as a [`UiMessage::State`].
//! - `GET /api/events`, a WebSocket: a [`UiMessage::State`] first, then a
//!   [`UiMessage::Record`] for each record that changes, deleted ones included, and a
//!   [`UiMessage::Settings`] when the shared settings change. The state carries what each
//!   machine holds and the protocol each linked machine speaks; a [`UiMessage::Held`] follows a
//!   change to a machine's held record. When a machine goes offline or comes back, or the
//!   protocols change, the whole state is sent again, so its sessions and terminals show as
//!   unreachable or as they are. A held record this build cannot read is left out, and the others
//!   are sent; the store warns of each machine left out once, and again when its row is
//!   written at another version ([`Store::helds`]). When a held record the UI was sent is gone
//!   or can no longer be read, the whole state is sent again, so the UI drops it. The store is
//!   read every [`EVENTS_EVERY`], so a record written several times between two reads is sent
//!   once, at its newest version. A record this build
//!   cannot read, one a newer build wrote before a rollback, leaves out its owner's changes up
//!   to it, with a warning, and the socket goes on.
//!
//!   After each state, a [`UiMessage::FactoryStatus`] for each project with a status believed
//!   of it ([`factory`]'s `GET /api/factory` believes the same one), and another each time the
//!   status believed of a project changes: the factory records, the machines heard from and
//!   the settings are looked at every [`EVENTS_EVERY`], and only a change of one of them reads
//!   the statuses again. When a project that had a status has none believed any more, the
//!   whole state is sent again, then the statuses still believed, so the UI drops what it
//!   held. Its strings have the known secrets hidden ([`Api::secrets`]); a status is not sent
//!   while the secret store cannot be read, and is tried again after a wait that doubles from
//!   a second to half a minute, which bounds the reads of the store and the warnings they log.
//!   No run event is ever sent, on this socket or in `GET /api/state`: those are P1's
//!   records.
//! - `GET /api/terminals/{id}`, a WebSocket: see [`terminals`].
//! - `GET /api/machine`: `{id}`, the machine that serves the UI, see [`machine`].
//! - `GET /api/machines`: `{me, machines: [{id, name, online}]}`, this machine's id and each
//!   machine in the machine list, in its order, with whether it is online.
//! - `POST /api/machines/{id}/limits` and `POST /api/machines/{id}/limits/clear`: set and clear a
//!   machine's placement limits, see [`machine_limits`].
//! - `POST /api/machines/{id}/remove`: removes a machine from the fleet, see [`machine_remove`].
//! - `GET /api/machines/{id}/link` and `POST /api/machines/{id}/check`: why a machine is offline,
//!   and a dial to it now, see [`machine_link`].
//! - `POST /api/machines/{id}/usage` `{days}`: the machine's CPU and memory utilisation over the
//!   last 1, 7, 30 or 90 days, in buckets, from any machine, see [`machine_usage`].
//! - `POST /api/machines/{id}/update` `{tag}`: installs the machine's ready release, from any
//!   machine, see [`machine_update`].
//! - `POST /api/machines/{id}/secrets` `{name, value}` and `POST /api/machines/{id}/github/default`
//!   `{login}`: store a GitHub token, the gateway key or the gateway management key, and name the
//!   default GitHub login, on machine `{id}`, from any machine. Write-only: see
//!   [`machine_settings`].
//! - `POST /api/workspaces` `{project, base, name, machine}`: makes a workspace, `201 {id}`, on
//!   the machine `machine` names, or on this machine when it is absent. When the workspace is
//!   made but its setup could not be started, it is still `201`, with an `error` beside the
//!   `id` saying so: the workspace exists, and the id is how to reach it. A machine named, or
//!   this one, is used even when it is over its limits, and the answer then has a `warning`
//!   naming each limit it is over. An empty `base` means the remote's default branch (its
//!   `HEAD`), and a remote that names none is a `422` asking for the branch. A machine on a
//!   release from before that reads an empty `base` as a branch named "" and refuses it, so
//!   while a fleet is mid-update a create carried there needs its base typed. No protocol gate
//!   covers this by decision (#560): the fleet's install from Settings updates every machine.
//!
//!   `"machine": "choose"` lets [`placement`](crate::placement) pick the machine. When a machine qualifies, the workspace is made there as a create naming it
//!   is, and the answer is that create's with `machine` beside it. When none does, it is `202
//!   {request, reasons}` and the request waits on this machine: see [`placement`](crate::placement)
//!   for it and for `GET /api/placements` and `POST /api/placements/{id}/cancel`.
//! - `POST /api/workspaces/{id}/archive` `{force}` (the body is optional): `204`, or `409` with
//!   the uncommitted files, unpushed commits and submodules that hold it up, `detached`:
//!   whether its folder is no longer a git worktree of its project, which holds it up too, and
//!   `factory_sessions`: the factory sessions that still run in it, which hold an unforced
//!   archive up too, checked on the machine that owns the workspace, so an archive carried there
//!   is held up the same. A forced archive, the factory's own and Archive anyway, ends them.
//! - `POST /api/workspaces/{id}/sessions` `{model, prompt}` (`prompt` is optional): starts
//!   Claude Code in the workspace, on `prompt` as its first prompt when one is given, `201 {id}`.
//!   A blank prompt is none; one with a NUL or over 20,000 characters is `422`.
//! - `POST /api/workspaces/{id}/shells`: starts the daemon's `$SHELL` in the workspace, `201
//!   {id}`.
//! - `POST /api/terminals/{id}/close`: `204`.
//! - `POST /api/workspaces/{id}/pr`, `/changes` and `/commits/{hash}`, and `POST
//!   /api/sessions/{id}/trail`: what `GET` of each answers, through the same handler; the body
//!   is not read.
//! - `POST /api/sessions/{id}/rename` `{name}`: names the session, shown in place of its first
//!   prompt, `204`; see [`Sessions::rename`] for how the name is cut and hidden. A name that is
//!   blank clears it. A session that is not this machine's, or is gone, is `404`.
//!
//!   These ten actions, on a workspace, terminal or session another machine owns or a create
//!   that names another machine, are carried to that machine and answered as it answers: see
//!   [`carry`].
//! - `POST /api/terminals/{id}/files?name=<name>`: keeps a file for the terminal and answers
//!   its path, see [`files`].
//! - `POST /api/workspaces/{id}/files?name=<name>`: keeps a file for the workspace in
//!   `<data_dir>/files/<id>/`, outside its worktree, removed by an archive, and answers its path,
//!   see [`files`]. It is carried to the owning machine, and the machine that carries the call
//!   refuses a file over [`carry::CARRIED_FILE`] there.
//! - `GET /api/workspaces/{id}/changes`: what the workspace changed since its base, see
//!   [`changes`]. Only a workspace of this machine; any other is `404`. A `POST` of it is
//!   answered the same, and carried for another machine's.
//! - `GET /api/workspaces/{id}/commits/{hash}`: what one commit on the workspace's branch
//!   changed, see [`changes`]. Only a workspace of this machine; a `POST` of it is answered the
//!   same, and carried for another machine's.
//! - `GET /api/workspaces/{id}/pr`: whether the workspace's branch is on `origin`, what is only
//!   on this machine, and its pull request, see [`pr`]. Only a workspace of this machine; a
//!   `POST` of it is answered the same, and carried for another machine's.
//!
//!   These three reads of a workspace whose folder is no longer a git worktree of its project
//!   are `404` too, saying so: archive it to remove the folder.
//! - `GET /api/briefs`: what each session of this machine is for and doing, see [`briefs`].
//! - `GET /api/sessions/{id}/trail`: every step a session of this machine took, see [`trail`].
//!   A `POST` of it is answered the same, and carried for another machine's session.
//! - `POST /share`, `GET /api/shares/{id}` and `GET /api/shares/{id}/files/{n}`: see [`shares`].
//! - Any other path outside `/api` but `/share`: the web UI, see [`assets::serve`].
//!
//! An error is `{"error": "..."}` with a status that says what kind it was, a request axum
//! refuses (a body that is not the JSON wanted, an unknown route or method, a socket path asked
//! for without an upgrade) included. A repo git cannot fetch adds `"reason": "git_fetch"`, so a
//! client can point at the project's address without reading the text. A carried call that names
//! a route the owner does not carry is `400` with `"reason": "not_carried"`.
//!
//! The server is bound by [`bind`], which refuses any address but loopback and Tailscale's.
//! A browser can still be made to call it from any page it has open, so every request must
//! name this machine in its `Host`: a loopback or Tailscale address, `localhost`, or a DNS name
//! in [`Api::names`] ([`trusted_host`]). No other name is trusted, so a page on a name an
//! attacker's DNS points at this machine is refused. A request a browser sends from another
//! site, which it marks with an `Origin` that is not the `Host`, is refused too. Without that, any web page could open a
//! terminal socket and type into a shell.
//!
//! Nothing asks who the caller is: every machine and process that can reach the address is
//! trusted, as the spec decides ("Access is anyone on the tailnet until a second person needs
//! the app"). The checks above keep out web pages, not peers.
//!
//! No response holds a secret: records and settings carry none, and the password or token in
//! a URL, as git puts one in an error or a project's repo may hold one, is hidden by
//! [`redact`].

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::rejection::JsonRejection;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{self, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequest, Path, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use foundry_proto::factory::{HostSession, MachineHeld, ManualWorkspace};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::messages::{Capabilities, PROTOCOL, UiMessage};
use foundry_proto::settings::{SettingValue, SharedSettings};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;

use crate::coordinator::CoordinatorError;
use crate::factory::vims::relay::{Relay, ending};
use crate::placement::{Queue, Want};
use crate::secrets::{Secrets, redact};
use crate::sessions::{SessionError, Sessions};
use crate::store::factory::relay_read;
use crate::store::{Store, StoreError};
use crate::sync::Peers;
use crate::sync::call::CallError;
use crate::terminals::{TerminalError, Terminals};
use crate::workspaces::{WorkspaceError, Workspaces};

pub mod assets;
mod briefs;
mod carry;
pub use carry::carries;
pub(crate) use carry::{answered, not_carried};
mod changes;
pub mod factory;
pub(crate) mod files;
pub mod lessons;
mod machine;
pub mod machine_add;
pub mod machine_limits;
pub(crate) mod machine_link;
pub mod machine_names;
pub mod machine_priority;
pub mod machine_remove;
pub mod machine_settings;
pub mod machine_update;
mod machine_usage;
mod placements;
mod pr;
pub mod projects;
pub mod schedules;
pub mod shares;
pub mod skills;
pub mod terminals;
#[cfg(test)]
mod tests;
mod trail;

/// How often the events socket reads the store for changes.
pub const EVENTS_EVERY: Duration = Duration::from_millis(200);

/// What the API acts on: this machine's store, peers, terminals, workspaces and sessions.
#[derive(Clone)]
pub struct Api {
    pub store: Arc<Mutex<Store>>,
    pub peers: Peers,
    pub terminals: Arc<Terminals>,
    pub workspaces: Arc<Workspaces>,
    pub sessions: Arc<Sessions>,
    /// The DNS names this machine answers to besides `localhost` and its addresses, such as
    /// its MagicDNS short name and its `<name>.<tailnet>.ts.net` name. The daemon fills it;
    /// empty means only addresses and `localhost` are trusted in a `Host`.
    pub names: Vec<String>,
    /// The creates waiting for a machine to qualify, which [`crate::placement::run`] places.
    pub placements: Arc<Queue>,
    /// The secret store whose known secrets the events socket hides in the factory statuses
    /// it sends. `None` until the daemon sets it, which hides only the passwords of URLs.
    pub secrets: Option<Arc<dyn Secrets>>,
    pub relay: Option<Arc<Relay>>,
    uploads: files::Uploads,
}

impl Api {
    pub fn new(
        store: Arc<Mutex<Store>>,
        peers: Peers,
        terminals: Arc<Terminals>,
        workspaces: Arc<Workspaces>,
        sessions: Arc<Sessions>,
        names: Vec<String>,
    ) -> Self {
        let placements = Arc::new(Queue::new(peers.me()));
        let uploads = files::Uploads::new(
            workspaces.data_dir(),
            Arc::new(crate::coordinator::SystemWall),
        );
        Self {
            store,
            peers,
            terminals,
            workspaces,
            sessions,
            placements,
            names,
            secrets: None,
            relay: None,
            uploads,
        }
    }

    pub fn shares(&self) -> shares::Shares {
        shares::Shares::new(self.uploads.clone())
    }
}

/// Core routes, with carry and same-site, for a partial server. The daemon serves [`app`].
pub fn router(api: Api) -> Router {
    routes(api.clone())
        .layer(middleware::from_fn_with_state(api.clone(), carry::carry))
        .layer(middleware::from_fn_with_state(api, same_site))
}

pub(crate) struct AppParts {
    pub attention: Router,
    pub projects: Router,
    pub schedules: Router,
    pub skills: Router,
    pub lessons: Router,
    pub machine_names: Router,
    pub join: Router,
    pub machine_add: Router,
    pub machine_limits: Router,
    pub machine_remove: Router,
    pub machine_update: Router,
    pub machine_settings: Router,
    pub machine_priority: Router,
    pub factory: Router,
    pub shares: Router,
}

pub(crate) fn app(api: Api, parts: AppParts) -> Router {
    routes(api.clone())
        .merge(parts.attention)
        .merge(parts.projects)
        .merge(parts.schedules)
        .merge(parts.skills)
        .merge(parts.lessons)
        .merge(parts.machine_names)
        .merge(parts.join)
        .merge(parts.machine_add)
        .merge(parts.machine_limits)
        .merge(parts.machine_remove)
        .merge(parts.machine_update)
        .merge(parts.machine_settings)
        .merge(parts.machine_priority)
        .merge(parts.factory)
        .layer(middleware::from_fn_with_state(api.clone(), carry::carry))
        .merge(parts.shares)
        .layer(middleware::from_fn_with_state(api, shares::same_site))
}

fn routes(api: Api) -> Router {
    Router::new()
        .route("/api/state", get(state))
        .route("/api/machines", get(machines))
        .route("/api/machines/{id}/link", get(machine_link::link))
        .route("/api/machines/{id}/check", post(machine_link::check))
        .route("/api/machines/{id}/usage", post(machine_usage::usage))
        .route("/api/events", get(events))
        .route("/api/terminals/{id}", get(terminals::socket))
        .route("/api/terminals/{id}/close", post(close_terminal))
        .route(
            "/api/workspaces/{id}/files",
            post(files::keep_for_workspace)
                .layer(axum::extract::DefaultBodyLimit::max(files::MAX_FILE)),
        )
        .route(
            "/api/terminals/{id}/files",
            post(files::keep).layer(axum::extract::DefaultBodyLimit::max(files::MAX_FILE)),
        )
        .route("/api/workspaces", post(create_workspace))
        .route("/api/workspaces/{id}/archive", post(archive_workspace))
        .route("/api/workspaces/{id}/sessions", post(start_session))
        .route("/api/workspaces/{id}/shells", post(start_shell))
        .route(
            "/api/workspaces/{id}/changes",
            get(changes::changes).post(changes::changes),
        )
        .route(
            "/api/workspaces/{id}/commits/{hash}",
            get(changes::commit).post(changes::commit),
        )
        .route(
            "/api/workspaces/{id}/pr",
            get(pr::shipping).post(pr::shipping),
        )
        .route("/api/briefs", get(briefs::briefs))
        .route("/api/machine", get(machine::machine))
        .route(
            "/api/sessions/{id}/trail",
            get(trail::trail).post(trail::trail),
        )
        .route("/api/sessions/{id}/rename", post(rename_session))
        .route("/api/sessions/{id}/stop", post(stop_session))
        .route("/api/sessions/{id}/resume", post(resume_session))
        .route("/api/placements", get(placements::list))
        .route("/api/placements/preview", get(placements::preview_now))
        .route("/api/placements/{id}/cancel", post(placements::cancel))
        .merge(factory::router())
        .fallback(assets::serve)
        .method_not_allowed_fallback(wrong_method)
        .with_state(api)
}

async fn no_route() -> Response {
    error(StatusCode::NOT_FOUND, "no such route".to_owned())
}

async fn wrong_method() -> Response {
    error(
        StatusCode::METHOD_NOT_ALLOWED,
        "this route does not take that method".to_owned(),
    )
}

// --- binding ---

/// The rule [`bind`] keeps, as its error states it.
const BIND_RULE: &str = "foundryd listens only on loopback (127.0.0.0/8, ::1) or a Tailscale \
                         address (100.64.0.0/10, fd7a:115c:a1e0::/48)";

#[derive(Debug, thiserror::Error)]
pub enum BindError {
    #[error("{BIND_RULE}; {0} is neither")]
    NotAllowed(IpAddr),
    #[error("cannot listen on {addr}: {source}")]
    Io { addr: SocketAddr, source: io::Error },
}

/// True for a loopback address and an address in Tailscale's ranges, the only ones the daemon
/// listens on. An IPv4 address written as IPv6 is judged as IPv4.
pub fn allowed(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => v4.is_loopback() || in_v4(v4, Ipv4Addr::new(100, 64, 0, 0), 10),
        IpAddr::V6(v6) => {
            v6.is_loopback() || in_v6(v6, Ipv6Addr::new(0xfd7a, 0x115c, 0xa1e0, 0, 0, 0, 0, 0), 48)
        }
    }
}

fn in_v4(ip: Ipv4Addr, net: Ipv4Addr, bits: u32) -> bool {
    let mask = u32::MAX << (32 - bits);
    u32::from(ip) & mask == u32::from(net) & mask
}

fn in_v6(ip: Ipv6Addr, net: Ipv6Addr, bits: u32) -> bool {
    let mask = u128::MAX << (128 - bits);
    u128::from(ip) & mask == u128::from(net) & mask
}

/// Listens on `addr`, which must be [`allowed`]. Any other address, `0.0.0.0` included, is
/// refused with the rule.
pub async fn bind(addr: SocketAddr) -> Result<TcpListener, BindError> {
    if !allowed(addr.ip()) {
        return Err(BindError::NotAllowed(addr.ip()));
    }
    TcpListener::bind(addr)
        .await
        .map_err(|source| BindError::Io { addr, source })
}

// --- callers ---

/// True when `host`, a `Host` header, names this machine: an [`allowed`] address, `localhost`,
/// or one of `names` (ASCII case-insensitive, one trailing dot ignored). Any other name is
/// refused, a MagicDNS-looking one included: a page whose own name was pointed at this
/// machine's address, by a search domain or LLMNR, names that.
fn trusted_host(host: &str, names: &[String]) -> bool {
    let name = match host.strip_prefix('[') {
        Some(rest) => match rest.split_once(']') {
            Some((ip, _)) => ip,
            None => return false,
        },
        None => match host.rsplit_once(':') {
            Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
            _ => host,
        },
    };
    if let Ok(ip) = name.parse::<IpAddr>() {
        return allowed(ip);
    }
    let name = name.strip_suffix('.').unwrap_or(name).to_ascii_lowercase();
    !name.is_empty()
        && (name == "localhost"
            || names.iter().any(|own| {
                own.strip_suffix('.')
                    .unwrap_or(own)
                    .eq_ignore_ascii_case(&name)
            }))
}

/// Refuses a request whose `Host` is not [`trusted_host`], and one a browser sent from another
/// site: an `Origin` whose host and port are not the `Host`. [`app`] puts [`shares::same_site`]
/// on every UI route once. [`router`] puts this check on the routes it holds, for a partial server.
pub(crate) async fn same_site(State(api): State<Api>, request: Request, next: Next) -> Response {
    let headers = request.headers();
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !trusted_host(host, &api.names) {
        return refuse(format!(
            "foundryd answers only to a loopback or Tailscale address or one of its own names; \
             the request names {host:?}"
        ));
    }
    if let Some(origin) = headers.get(header::ORIGIN) {
        let origin = origin.to_str().unwrap_or("");
        let from = origin.split_once("://").map_or("", |(_, rest)| rest);
        if !from.eq_ignore_ascii_case(host) {
            return refuse(format!(
                "a request from another site is refused: it came from {origin:?}, not {host:?}"
            ));
        }
    }
    next.run(request).await
}

fn refuse(message: String) -> Response {
    error(StatusCode::FORBIDDEN, message)
}

// --- secrets ---

fn redacted(texts: &[String]) -> Vec<String> {
    texts.iter().map(|t| redact(t)).collect()
}

/// `settings` as the UI is shown them: each project's repo with [`redact`] applied, in the
/// projects list and in both values of a "setting overwritten" item.
fn shown(mut settings: SharedSettings) -> SharedSettings {
    for project in &mut settings.projects {
        project.repo = redact(&project.repo);
    }
    for item in settings.overwritten.values_mut() {
        for value in [&mut item.kept, &mut item.lost].into_iter().flatten() {
            if let SettingValue::Project(project) = value {
                project.repo = redact(&project.repo);
            }
        }
    }
    settings
}

// --- errors ---

/// Why a request failed, answered as `{"error": "..."}` with its status, and a `reason` for a
/// repo git cannot fetch.
enum ApiError {
    /// A path names nothing here.
    NotFound(String),
    Workspace(WorkspaceError),
    Session(SessionError),
    Terminal(TerminalError),
    Store(StoreError),
    /// An answer of `status` for `message`: a request axum refused before a handler ran (a body
    /// not the JSON wanted, a socket path without an upgrade), or a handler's own refusal.
    Rejected(StatusCode, String),
    /// A refusal of a settings edit, in `status`, for `message`, that names the field of the
    /// setting it refuses by its key when it names one: answered as `{"error", "field"}`, so
    /// the page places it beside that field without reading the sentence.
    Refused {
        status: StatusCode,
        message: String,
        field: Option<String>,
    },
}

impl From<JsonRejection> for ApiError {
    fn from(e: JsonRejection) -> Self {
        Self::Rejected(e.status(), e.body_text())
    }
}

impl From<WebSocketUpgradeRejection> for ApiError {
    fn from(e: WebSocketUpgradeRejection) -> Self {
        Self::Rejected(e.status(), e.body_text())
    }
}

/// A JSON body of type `T`, whose refusal is answered as `{"error": "..."}`.
struct Body<T>(T);

impl<T, S> FromRequest<S> for Body<T>
where
    Json<T>: FromRequest<S, Rejection = JsonRejection>,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, ApiError> {
        Ok(Self(Json::<T>::from_request(request, state).await?.0))
    }
}

impl From<WorkspaceError> for ApiError {
    fn from(e: WorkspaceError) -> Self {
        Self::Workspace(e)
    }
}

impl From<SessionError> for ApiError {
    fn from(e: SessionError) -> Self {
        Self::Session(e)
    }
}

impl From<TerminalError> for ApiError {
    fn from(e: TerminalError) -> Self {
        Self::Terminal(e)
    }
}

impl From<StoreError> for ApiError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

fn terminal_status(e: &TerminalError) -> StatusCode {
    match e {
        TerminalError::Unknown(_) => StatusCode::NOT_FOUND,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct Blockers {
    error: String,
    uncommitted: Vec<String>,
    unpushed: Vec<String>,
    submodules: Vec<String>,
    detached: bool,
    factory_sessions: Vec<SessionId>,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, message) = match &self {
            Self::Workspace(WorkspaceError::Dirty(dirty)) => {
                let body = Blockers {
                    error: redact(&dirty.to_string()),
                    uncommitted: redacted(&dirty.uncommitted),
                    unpushed: redacted(&dirty.unpushed),
                    submodules: redacted(&dirty.submodules),
                    detached: dirty.detached,
                    factory_sessions: dirty.factory_sessions.clone(),
                };
                return (StatusCode::CONFLICT, Json(body)).into_response();
            }
            Self::Workspace(e) => (
                match e {
                    WorkspaceError::Unknown(_)
                    | WorkspaceError::UnknownCommit(_)
                    | WorkspaceError::Detached(_) => StatusCode::NOT_FOUND,
                    WorkspaceError::UnknownProject(_)
                    | WorkspaceError::UnknownBase(_)
                    | WorkspaceError::NoDefaultBase
                    | WorkspaceError::BranchRefused(_)
                    | WorkspaceError::NotACommitId(_)
                    | WorkspaceError::UnknownCommitId(_) => StatusCode::UNPROCESSABLE_ENTITY,
                    // The project's settings name a login this machine holds no usable token
                    // for. A store that cannot be read, or an askpass script that cannot be
                    // written, is this machine's fault and stays a server error.
                    WorkspaceError::NoToken(crate::git_auth::NoToken::Unset { .. }) => {
                        StatusCode::UNPROCESSABLE_ENTITY
                    }
                    WorkspaceError::BranchExists(_) | WorkspaceError::BranchCheckedOut(_) => {
                        StatusCode::CONFLICT
                    }
                    WorkspaceError::Terminal(e) => terminal_status(e),
                    _ => StatusCode::INTERNAL_SERVER_ERROR,
                },
                e.to_string(),
            ),
            Self::Session(e) => (
                match e {
                    SessionError::Terminal(e) => terminal_status(e),
                    // No gateway URL or key, said in plain words: shells, sync and the
                    // sessions of other machines still work.
                    SessionError::Refused(_) => StatusCode::SERVICE_UNAVAILABLE,
                    _ => StatusCode::INTERNAL_SERVER_ERROR,
                },
                e.to_string(),
            ),
            Self::NotFound(message) => (StatusCode::NOT_FOUND, message.clone()),
            Self::Terminal(e) => (terminal_status(e), e.to_string()),
            Self::Store(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
            Self::Rejected(status, message) => (*status, message.clone()),
            Self::Refused {
                status, message, ..
            } => (*status, message.clone()),
        };
        let message = redact(&message);
        if status.is_server_error() {
            tracing::warn!("api: {message}");
        }
        match &self {
            Self::Workspace(WorkspaceError::Git {
                command: "fetch", ..
            }) => (
                status,
                Json(serde_json::json!({ "error": message, "reason": "git_fetch" })),
            )
                .into_response(),
            Self::Refused {
                field: Some(field), ..
            } => (
                status,
                Json(serde_json::json!({ "error": message, "field": field })),
            )
                .into_response(),
            _ => error(status, message),
        }
    }
}

fn error(status: StatusCode, message: String) -> Response {
    (status, Json(serde_json::json!({ "error": message }))).into_response()
}

/// The status a route answers with when an edit it sent through the coordinator failed: a
/// dismissal ([`crate::attention`]) and a project added or removed ([`projects`]). One mapping,
/// so every shared-settings route answers a failure alike.
pub(crate) fn edit_status(error: &CoordinatorError) -> StatusCode {
    match error {
        CoordinatorError::Refused { .. } => StatusCode::BAD_GATEWAY,
        CoordinatorError::Conflict { .. } => StatusCode::CONFLICT,
        // Sent, so it may have been numbered: not the 503 of an edit that changed nothing.
        CoordinatorError::NoAnswer { .. } => StatusCode::GATEWAY_TIMEOUT,
        CoordinatorError::NotLinked(_)
        | CoordinatorError::Older { .. }
        | CoordinatorError::Unsettled { .. } => StatusCode::SERVICE_UNAVAILABLE,
        CoordinatorError::Unwritable(_) | CoordinatorError::Store(_) => {
            StatusCode::INTERNAL_SERVER_ERROR
        }
    }
}

fn created(id: impl ToString) -> Response {
    (
        StatusCode::CREATED,
        Json(serde_json::json!({ "id": id.to_string() })),
    )
        .into_response()
}

/// An id in a path that does not parse names nothing here.
fn parse_id<T>(text: &str, what: &str, make: fn(uuid::Uuid) -> T) -> Result<T, ApiError> {
    text.parse()
        .map(make)
        .map_err(|_| ApiError::NotFound(format!("no {what} {text:?} here")))
}

/// Runs `work` with the store on the blocking pool, so a busy store never stalls an async
/// worker.
async fn on_store<T: Send + 'static>(
    store: &Arc<Mutex<Store>>,
    work: impl FnOnce(&mut Store) -> Result<T, StoreError> + Send + 'static,
) -> Result<T, StoreError> {
    let store = Arc::clone(store);
    match tokio::task::spawn_blocking(move || {
        work(&mut store.lock().unwrap_or_else(PoisonError::into_inner))
    })
    .await
    {
        Ok(result) => result,
        Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        // The runtime is shutting down, and drops the task that waits here with it.
        Err(_) => std::future::pending().await,
    }
}

// --- state and events ---

/// The held records as one read left them: the factory versions the rows were read at, and the
/// rows that could be read.
type HeldRead = (BTreeMap<MachineId, u64>, BTreeMap<MachineId, MachineHeld>);

/// The factory versions, then the held records, in one lock, so a write between the two reads
/// shows as a newer version at the next read. [`Store::helds`] leaves out, with a warning, a
/// row this build cannot read, one a newer build wrote before a rollback, so it fails neither
/// what the UI is sent nor the other machines'. Any other error is returned.
fn read_helds(store: &mut Store) -> Result<HeldRead, StoreError> {
    let versions = store.factory_versions()?;
    Ok((versions, store.helds()?))
}

/// The full state as [`UiMessage::State`], the highest version it holds per owner, and the
/// factory versions its held records were read at. Held records this build cannot read are
/// left out, with a warning.
async fn full_state_for(
    api: &Api,
    online: &BTreeSet<MachineId>,
) -> Result<
    (
        UiMessage,
        BTreeMap<MachineId, u64>,
        BTreeMap<MachineId, u64>,
    ),
    StoreError,
> {
    let (versions, records, settings) = api.peers.state_snapshot_for(online).await?;
    let (held_at, held) = on_store(&api.store, read_helds).await?;
    let protocols = api.peers.protocols();
    let capabilities = protocols
        .iter()
        .map(|(machine, protocol)| (*machine, Capabilities::of(*protocol)))
        .collect();
    let heard: Vec<MachineId> = online.iter().copied().collect();
    let status = crate::status::statuses(&records, &settings, Some(&heard));
    let acting = Some(crate::coordinator::acting(&settings.priority, online));
    let state = UiMessage::State {
        protocol: PROTOCOL,
        records,
        settings: shown(settings),
        online: Some(heard),
        held,
        protocols,
        capabilities,
        status,
        acting,
    };
    Ok((state, versions, held_at))
}

async fn state(State(api): State<Api>) -> Result<Json<UiMessage>, ApiError> {
    let online = api.peers.online();
    Ok(Json(full_state_for(&api, &online).await?.0))
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct MachineChoice {
    id: MachineId,
    name: String,
    online: bool,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct MachineList {
    me: MachineId,
    machines: Vec<MachineChoice>,
}

async fn machines(State(api): State<Api>) -> Result<Json<MachineList>, ApiError> {
    let settings = on_store(&api.store, |store| store.settings()).await?;
    let online = api.peers.online();
    let machines = settings
        .machines
        .iter()
        .map(|m| MachineChoice {
            id: m.id,
            name: m.name.clone(),
            online: online.contains(&m.id),
        })
        .collect();
    Ok(Json(MachineList {
        me: api.peers.me(),
        machines,
    }))
}

async fn events(
    State(api): State<Api>,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Result<Response, ApiError> {
    Ok(upgrade?.on_upgrade(move |socket| async move {
        if let Err(error) = send_events(&api, socket).await {
            tracing::warn!("api: events socket ended: {}", redact(&error.to_string()));
        }
    }))
}

/// What the events socket has sent: the highest version per owner, the settings' `seq`,
/// which machines were online, the protocols the links spoke, what each machine held, and the
/// factory status believed of each project, with the
/// factory versions it was read at.
struct Sent {
    versions: BTreeMap<MachineId, u64>,
    seq: u64,
    online: BTreeSet<MachineId>,
    protocols: BTreeMap<MachineId, u16>,
    held: BTreeMap<MachineId, MachineHeld>,
    /// The factory versions the held records were last read at: they are read again when the
    /// versions differ.
    held_at: BTreeMap<MachineId, u64>,
    factory: Believed,
    hosts: HostsSent,
}

#[derive(Default)]
struct HostsSent {
    read_at: Option<BTreeMap<MachineId, u64>>,
    sessions: Vec<HostSession>,
    workspaces: Vec<ManualWorkspace>,
    unreadable: HideRetry,
}

#[derive(Default)]
struct HideRetry(Option<(tokio::time::Instant, Duration)>);

impl HideRetry {
    fn waiting(&self) -> bool {
        self.0
            .is_some_and(|(again, _)| tokio::time::Instant::now() < again)
    }

    fn failed(&mut self, what: &str) {
        let last = self.0.map(|(_, wait)| wait);
        if last.is_none() {
            tracing::warn!("api: {what} are not sent while they cannot be hidden");
        }
        let wait = next_wait(last);
        self.0 = Some((tokio::time::Instant::now() + wait, wait));
    }

    fn hidden(&mut self, what: &str) {
        if self.0.take().is_some() {
            tracing::info!("api: {what} are sent again: the secret store reads");
        }
    }
}

/// The factory statuses the events socket has sent, and what they were read from.
#[derive(Default)]
struct Believed {
    /// The factory versions per owner, the settings' `seq` and the machines heard from when
    /// the statuses were last read: `None` before the first read.
    read_at: Option<(BTreeMap<MachineId, u64>, u64, BTreeSet<MachineId>)>,
    statuses: BTreeMap<ProjectId, foundry_proto::factory::FactoryStatus>,
    /// While a status cannot be hidden: when to try again, and how long the last wait was
    /// ([`next_wait`]).
    unreadable: HideRetry,
}

/// The first wait before a status the secret store could not hide is tried again.
const UNREADABLE_WAIT: Duration = Duration::from_secs(1);

/// The longest wait before a status the secret store could not hide is tried again.
const UNREADABLE_WAIT_MOST: Duration = Duration::from_secs(30);

/// What [`send_factory`] did.
#[derive(Debug, PartialEq, Eq)]
enum Factory {
    /// Every status it had to send went, or there was none.
    Sent,
    /// A project it had sent a status of has none believed now. The UI is to be sent the whole
    /// state again, after which only the statuses still believed follow.
    Gone,
    /// A send failed: the UI has gone.
    Closed,
}

/// Sends a [`UiMessage::FactoryStatus`] for each project whose believed status is not the one
/// `believed` says was sent. The statuses, and the settings they are believed by, are read only
/// when the factory records, the settings' `seq` or the machines heard from (`online`) changed
/// since the last read. The web UI's handling of this message (`web/src/fleet.ts`) is #161's.
async fn send_factory(
    api: &Api,
    socket: &mut WebSocket,
    believed: &mut Believed,
    versions: &BTreeMap<MachineId, u64>,
    seq: u64,
    online: &BTreeSet<MachineId>,
) -> Result<Factory, StoreError> {
    if believed.unreadable.waiting() {
        return Ok(Factory::Sent);
    }
    let now = (versions.clone(), seq, online.clone());
    if believed.read_at.as_ref() == Some(&now) {
        return Ok(Factory::Sent);
    }
    let heard = online.clone();
    let read = on_store(&api.store, move |store| {
        let settings = store.settings()?;
        factory::believed_statuses(store, &settings, &heard)
    })
    .await?;
    if believed
        .statuses
        .keys()
        .any(|project| !read.contains_key(project))
    {
        return Ok(Factory::Gone);
    }
    // A status that could not be hidden leaves the read to be made again, after a wait.
    believed.read_at = Some(now);
    let mut hidden_all = true;
    for (project, (_, status)) in read {
        if believed.statuses.get(&project) == Some(&status) {
            continue;
        }
        let message = UiMessage::FactoryStatus {
            protocol: PROTOCOL,
            status: status.clone(),
        };
        let Some(text) = hidden_text(api, &message).await else {
            hidden_all = false;
            continue;
        };
        if socket.send(ws::Message::Text(text.into())).await.is_err() {
            return Ok(Factory::Closed);
        }
        believed.statuses.insert(project, status);
    }
    if hidden_all {
        believed.unreadable.hidden("factory statuses");
    } else {
        believed.read_at = None;
        believed.unreadable.failed("factory statuses");
    }
    Ok(Factory::Sent)
}

async fn send_hosts(
    api: &Api,
    socket: &mut WebSocket,
    hosts: &mut HostsSent,
    versions: &BTreeMap<MachineId, u64>,
) -> Result<bool, StoreError> {
    if hosts.unreadable.waiting() {
        return Ok(true);
    }
    if hosts.read_at.as_ref() == Some(versions) {
        return Ok(true);
    }
    let read = on_store(&api.store, |store| {
        Ok((
            relay_read("events", store.host_sessions())?,
            relay_read("events", store.manual_workspaces())?,
        ))
    })
    .await?;
    let (Some(sessions), Some(workspaces)) = read else {
        hosts.read_at = Some(versions.clone());
        return Ok(true);
    };
    if sessions == hosts.sessions && workspaces == hosts.workspaces {
        hosts.read_at = Some(versions.clone());
        return Ok(true);
    }
    let message = UiMessage::HostRecords {
        protocol: PROTOCOL,
        sessions,
        workspaces,
    };
    let Some(text) = hidden_text(api, &message).await else {
        hosts.unreadable.failed("relay sessions");
        return Ok(true);
    };
    hosts.unreadable.hidden("relay sessions");
    if socket.send(ws::Message::Text(text.into())).await.is_err() {
        return Ok(false);
    }
    if let UiMessage::HostRecords {
        sessions,
        workspaces,
        ..
    } = message
    {
        hosts.sessions = sessions;
        hosts.workspaces = workspaces;
    }
    hosts.read_at = Some(versions.clone());
    Ok(true)
}

/// How long to wait before a status that could not be hidden is tried again, after a wait of
/// `last`, or none: [`UNREADABLE_WAIT`] at first, then twice the last, at most
/// [`UNREADABLE_WAIT_MOST`].
fn next_wait(last: Option<Duration>) -> Duration {
    last.map_or(UNREADABLE_WAIT, |last| (last * 2).min(UNREADABLE_WAIT_MOST))
}

/// `message` as JSON text, every string in it hidden with the known secrets of
/// [`Api::secrets`], or only the passwords of URLs without one. `None` when the secret store
/// cannot be read, or the message cannot be written, which is logged.
async fn hidden_text(api: &Api, message: &UiMessage) -> Option<String> {
    let mut value = match serde_json::to_value(message) {
        Ok(value) => value,
        Err(error) => {
            tracing::warn!("api: an event cannot be sent: {error}");
            return None;
        }
    };
    let secrets = api.secrets.clone();
    let hidden = tokio::task::spawn_blocking(move || {
        let hidden = match &secrets {
            Some(secrets) => factory::hide_strings(&mut value, &|text| {
                crate::secrets::hide_known(text, &**secrets)
            }),
            None => factory::hide_strings(&mut value, &|text| redact(text)),
        };
        hidden.map(|()| value.to_string())
    })
    .await;
    match hidden {
        Ok(Ok(text)) => Some(text),
        Ok(Err(factory::Unreadable)) => None,
        Err(error) => {
            tracing::warn!("api: an event cannot be sent: {error}");
            None
        }
    }
}

/// Sends the state, then every change, until the UI goes or a send fails.
async fn send_events(api: &Api, mut socket: WebSocket) -> Result<(), StoreError> {
    let Some(mut sent) = send_state(api, &mut socket).await? else {
        return Ok(());
    };
    let mut every = tokio::time::interval(EVENTS_EVERY);
    loop {
        tokio::select! {
            _ = every.tick() => {}
            incoming = socket.recv() => match incoming {
                Some(Ok(ws::Message::Close(_))) | Some(Err(_)) | None => return Ok(()),
                Some(Ok(_)) => continue,
            },
        }
        if api.peers.online() != sent.online || api.peers.protocols() != sent.protocols {
            match send_state(api, &mut socket).await? {
                Some(again) => sent = again,
                None => return Ok(()),
            }
            continue;
        }
        let seen = sent.seq;
        let held_at = sent.held_at.clone();
        let (versions, settings, factory_at, relay_at, helds) =
            on_store(&api.store, move |store| {
                let versions = store.versions()?;
                let settings = store.settings_since(Some(seen))?;
                let factory_at = store.factory_versions()?;
                let relay_at = store.relay_versions()?;
                // The held records are read only when a factory record has been written since.
                let helds = if factory_at == held_at {
                    None
                } else {
                    Some(read_helds(store)?)
                };
                Ok((versions, settings, factory_at, relay_at, helds))
            })
            .await?;
        for (owner, version) in versions {
            let from = sent.versions.get(&owner).copied().unwrap_or(0);
            if version <= from {
                continue;
            }
            let records = match on_store(&api.store, move |store| store.since(owner, from)).await {
                Ok(records) => records,
                // A record this build cannot read, one a newer build wrote before a rollback,
                // leaves out its owner's changes up to `version`, as `Peers::state` leaves the
                // owner out, rather than end the socket for every other owner.
                Err(error @ StoreError::Json(_)) => {
                    tracing::warn!("api: records of {owner} not sent: {error}");
                    sent.versions.insert(owner, version);
                    continue;
                }
                Err(error) => return Err(error),
            };
            for record in records {
                let version = record.version();
                let message = UiMessage::Record {
                    protocol: PROTOCOL,
                    record,
                };
                if !send(&mut socket, &message).await {
                    return Ok(());
                }
                sent.versions.insert(owner, version);
            }
        }
        if let Some(settings) = settings {
            sent.seq = settings.seq;
            let acting = Some(crate::coordinator::acting(&settings.priority, &sent.online));
            let message = UiMessage::Settings {
                protocol: PROTOCOL,
                settings: shown(settings),
                acting,
            };
            if !send(&mut socket, &message).await {
                return Ok(());
            }
        }
        if let Some((at, helds)) = helds {
            // No frame takes one held record away: when the UI holds one this read has no
            // readable record of, the whole state is sent again, so the UI drops it.
            if sent.held.keys().any(|machine| !helds.contains_key(machine)) {
                match send_state(api, &mut socket).await? {
                    Some(again) => sent = again,
                    None => return Ok(()),
                }
                continue;
            }
            sent.held_at = at;
            for (machine, held) in helds {
                if sent.held.get(&machine) == Some(&held) {
                    continue;
                }
                let message = UiMessage::Held {
                    protocol: PROTOCOL,
                    machine,
                    held: held.clone(),
                };
                if !send(&mut socket, &message).await {
                    return Ok(());
                }
                sent.held.insert(machine, held);
            }
        }
        match send_factory(
            api,
            &mut socket,
            &mut sent.factory,
            &factory_at,
            sent.seq,
            &sent.online,
        )
        .await?
        {
            Factory::Sent => {}
            Factory::Closed => return Ok(()),
            Factory::Gone => match send_state(api, &mut socket).await? {
                Some(again) => sent = again,
                None => return Ok(()),
            },
        }
        if !send_hosts(api, &mut socket, &mut sent.hosts, &relay_at).await? {
            return Ok(());
        }
    }
}

/// Sends the full state, then the factory status believed of each project, and says what it
/// covered, or `None` when the UI has gone.
async fn send_state(api: &Api, socket: &mut WebSocket) -> Result<Option<Sent>, StoreError> {
    let online = api.peers.online();
    let (state, versions, held_at) = full_state_for(api, &online).await?;
    let (seq, protocols, held) = match &state {
        UiMessage::State {
            settings,
            protocols,
            held,
            ..
        } => (settings.seq, protocols.clone(), held.clone()),
        _ => Default::default(),
    };
    if !send(socket, &state).await {
        return Ok(None);
    }
    // Nothing was sent before, so no status can be gone.
    let mut factory = Believed::default();
    if send_factory(api, socket, &mut factory, &held_at, seq, &online).await? == Factory::Closed {
        return Ok(None);
    }
    Ok(Some(Sent {
        versions,
        seq,
        online,
        protocols,
        held,
        held_at,
        factory,
        hosts: HostsSent::default(),
    }))
}

/// Sends `message` as a text frame, and says whether it went.
async fn send(socket: &mut WebSocket, message: &UiMessage) -> bool {
    match serde_json::to_string(message) {
        Ok(text) => socket.send(ws::Message::Text(text.into())).await.is_ok(),
        Err(error) => {
            tracing::warn!("api: an event cannot be sent: {error}");
            true
        }
    }
}

// --- actions ---

/// Where a create goes: a machine by id, or `"choose"` for placement to pick one.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Pick {
    Choose,
    Vims,
    Machine(MachineId),
}

impl<'de> Deserialize<'de> for Pick {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        if text == "choose" {
            return Ok(Self::Choose);
        }
        if text == "vims" {
            return Ok(Self::Vims);
        }
        text.parse()
            .map(|id| Self::Machine(MachineId(id)))
            .map_err(|_| {
                serde::de::Error::custom(format!(
                    "machine is a machine id, \"choose\" or \"vims\", not {text:?}"
                ))
            })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    project: ProjectId,
    base: String,
    name: String,
    /// The machine to make it on; absent is this machine.
    #[serde(default)]
    machine: Option<Pick>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    prompt: Option<String>,
}

fn unprocessable(message: String) -> ApiError {
    ApiError::Rejected(StatusCode::UNPROCESSABLE_ENTITY, message)
}

fn unprocessable_field(message: String, field: &str) -> ApiError {
    ApiError::Refused {
        status: StatusCode::UNPROCESSABLE_ENTITY,
        message,
        field: Some(field.to_owned()),
    }
}

async fn create_workspace(
    State(api): State<Api>,
    headers: HeaderMap,
    Body(create): Body<Create>,
) -> Result<Response, ApiError> {
    let carried = headers.contains_key(crate::sync::call::CARRIED);
    let takes_session = matches!(create.machine, Some(Pick::Choose | Pick::Vims));
    if !takes_session && (create.model.is_some() || create.prompt.is_some()) {
        return Err(unprocessable(
            "only a create with \"machine\": \"choose\" or \"vims\" takes a model and a \
             prompt; the caller of any other starts its session itself"
                .to_owned(),
        ));
    }
    if create.machine == Some(Pick::Vims) {
        return vims_create(&api, create).await;
    }
    if create.machine == Some(Pick::Choose) && !carried {
        return choose(&api, create).await;
    }
    // A create naming another machine is carried there before this runs ([`carry`]), so one
    // that reaches here naming another was carried in, and is never carried on. One carried in
    // names this machine, as the caller's carry layer sends it.
    let me = api.peers.me();
    let machine = match create.machine {
        Some(Pick::Machine(machine)) => Some(machine),
        Some(Pick::Choose | Pick::Vims) | None => None,
    };
    if machine.is_some_and(|m| m != me) || (carried && machine != Some(me)) {
        let named = machine.map_or_else(|| "no machine".to_owned(), |m| format!("machine {m}"));
        return Ok(error(
            StatusCode::MISDIRECTED_REQUEST,
            format!("this call names {named}, not this one, and is not carried on"),
        ));
    }
    // A carried create is warned of by the machine that carried it, which the person talks to.
    let warning = if carried {
        None
    } else {
        api.placements.warning(&api, me).await?
    };
    let (status, mut made) = create_here(&api, create.project, &create.base, &create.name).await?;
    made.warning = warning;
    Ok((status, Json(made)).into_response())
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct Made {
    id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    warning: Option<String>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct Chosen<T> {
    machine: MachineId,
    #[serde(flatten)]
    #[cfg_attr(test, ts(flatten))]
    answer: T,
}

/// Makes a workspace on this machine: `201 {id}`, with an `error` beside the id when its setup
/// could not be started.
async fn create_here(
    api: &Api,
    project: ProjectId,
    base: &str,
    name: &str,
) -> Result<(StatusCode, Made), ApiError> {
    match api.workspaces.create(project, base, name).await {
        Ok(id) => Ok((
            StatusCode::CREATED,
            Made {
                id: id.to_string(),
                error: None,
                warning: None,
            },
        )),
        // The workspace exists, so the caller needs its id: a retry would only find the name
        // taken.
        Err(
            e @ (WorkspaceError::SetupNotStarted { workspace, .. }
            | WorkspaceError::SetupNotRecorded { workspace, .. }),
        ) => {
            let message = redact(&e.to_string());
            tracing::warn!("api: {message}");
            Ok((
                StatusCode::CREATED,
                Made {
                    id: workspace.to_string(),
                    error: Some(message),
                    warning: None,
                },
            ))
        }
        Err(e) => Err(e.into()),
    }
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "PlacementWaiting"))]
pub(crate) struct Waiting {
    #[cfg_attr(test, ts(type = "string"))]
    request: uuid::Uuid,
    reasons: Vec<String>,
}

async fn vims_create(api: &Api, create: Create) -> Result<Response, ApiError> {
    let Some(model) = create.model.filter(|model| !model.trim().is_empty()) else {
        return Err(unprocessable_field(
            "a create with \"machine\": \"vims\" names the model of the session it starts"
                .to_owned(),
            "model",
        ));
    };
    check_prompt(create.prompt.as_deref())?;
    let Some(relay) = api.relay.clone() else {
        return Err(unprocessable(
            "this machine runs no relay, so it cannot start a task on Vims".to_owned(),
        ));
    };
    let queue = Arc::clone(&api.placements);
    let start = crate::factory::vims::relay::manual::Start {
        project: create.project,
        base: create.base,
        name: create.name,
        model,
        prompt: create.prompt,
    };
    let (tell, told) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let begun = tokio::task::spawn_blocking(move || relay.start_manual(&queue, start)).await;
        match begun {
            Ok(Ok((begun, manual))) => {
                let _ = tell.send(Ok(begun));
                crate::factory::vims::relay::manual::drive(manual).await;
            }
            Ok(Err(refused)) => {
                let _ = tell.send(Err(ApiError::Refused {
                    status: StatusCode::UNPROCESSABLE_ENTITY,
                    message: refused.why,
                    field: refused.field.map(str::to_owned),
                }));
            }
            Err(error) => {
                let _ = tell.send(Err(ApiError::Rejected(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("the start on Vims did not finish: {error}"),
                )));
            }
        }
    });
    let begun = told.await.map_err(|_| {
        ApiError::Rejected(
            StatusCode::INTERNAL_SERVER_ERROR,
            "the start on Vims ended without an answer".to_owned(),
        )
    })??;
    Ok(match begun {
        crate::factory::vims::relay::manual::Begun::Going { workspace } => (
            StatusCode::CREATED,
            Json(Made {
                id: workspace.to_string(),
                error: None,
                warning: None,
            }),
        )
            .into_response(),
        crate::factory::vims::relay::manual::Begun::Waiting { request, reasons } => {
            (StatusCode::ACCEPTED, Json(Waiting { request, reasons })).into_response()
        }
    })
}

/// A create with `"machine": "choose"`: made on the machine placement picks, or left waiting.
async fn choose(api: &Api, create: Create) -> Result<Response, ApiError> {
    let Some(model) = create.model.filter(|model| !model.trim().is_empty()) else {
        return Err(unprocessable(
            "a create with \"machine\": \"choose\" names the model of the session it starts \
             when it is placed later"
                .to_owned(),
        ));
    };
    check_prompt(create.prompt.as_deref())?;
    let settings = on_store(&api.store, |store| store.settings()).await?;
    if !settings.projects.iter().any(|p| p.id == create.project) {
        return Err(WorkspaceError::UnknownProject(create.project).into());
    }
    let placements = Arc::clone(&api.placements);
    match placements
        .create(api, create.project, &create.base, &create.name)
        .await?
    {
        Ok(sent) => {
            // The caller starts the session in a workspace made, as after any create.
            let made = matches!(sent.answer, Ok((StatusCode::CREATED, _)));
            placements
                .settle(api, sent.machine, sent.pending, made)
                .await;
            let (status, answer) = match sent.answer {
                Ok(answer) => answer,
                Err(lost) => read(carry::not_carried(&lost)).await,
            };
            Ok(match answer {
                serde_json::Value::Object(answer) => (
                    status,
                    Json(Chosen {
                        machine: sent.machine,
                        answer,
                    }),
                )
                    .into_response(),
                answer => (status, Json(answer)).into_response(),
            })
        }
        Err(reasons) => {
            let want = Want {
                project: create.project,
                base: create.base,
                name: create.name,
                model,
                prompt: create.prompt,
            };
            let request = api.placements.wait(want, reasons.clone());
            Ok((StatusCode::ACCEPTED, Json(Waiting { request, reasons })).into_response())
        }
    }
}

/// Makes a workspace on `machine`: here, or carried there as a create naming it is. Gives the
/// status and body answered, or why the call was not answered.
pub(crate) async fn create_on(
    api: &Api,
    machine: MachineId,
    project: ProjectId,
    base: &str,
    name: &str,
) -> Result<(StatusCode, serde_json::Value), CallError> {
    if machine == api.peers.me() {
        return Ok(match create_here(api, project, base, name).await {
            Ok((status, made)) => (status, serde_json::json!(made)),
            Err(e) => read(e.into_response()).await,
        });
    }
    let body =
        serde_json::json!({"project": project, "base": base, "name": name, "machine": machine});
    call_on(api, machine, "/api/workspaces", &body).await
}

/// Starts a session with `model` and `prompt` in `machine`'s workspace `workspace`: here, or
/// carried there. Gives the status and body answered, or why the call was not answered.
pub(crate) async fn start_on(
    api: &Api,
    machine: MachineId,
    workspace: WorkspaceId,
    model: &str,
    prompt: Option<&str>,
) -> Result<(StatusCode, serde_json::Value), CallError> {
    if machine == api.peers.me() {
        let started = start_here(api, workspace, model.to_owned(), prompt.map(str::to_owned));
        return Ok(match started.await {
            Ok(session) => (
                StatusCode::CREATED,
                serde_json::json!({ "id": session.to_string() }),
            ),
            Err(e) => read(e.into_response()).await,
        });
    }
    let path = format!("/api/workspaces/{workspace}/sessions");
    let body = match prompt {
        Some(prompt) => serde_json::json!({"model": model, "prompt": prompt}),
        None => serde_json::json!({"model": model}),
    };
    call_on(api, machine, &path, &body).await
}

/// `POST`s `body` as JSON to `path` on machine `owner`, as the carry layer does.
async fn call_on(
    api: &Api,
    owner: MachineId,
    path: &str,
    body: &serde_json::Value,
) -> Result<(StatusCode, serde_json::Value), CallError> {
    let body = body.to_string();
    let answer = api
        .peers
        .call(owner, path, Some("application/json"), body.as_bytes())
        .await?;
    let status = StatusCode::from_u16(answer.status).unwrap_or(StatusCode::BAD_GATEWAY);
    let answer = serde_json::from_slice(&answer.body).unwrap_or(serde_json::Value::Null);
    Ok((status, answer))
}

/// A response's status and its body as JSON, `null` when it has none.
async fn read(response: Response) -> (StatusCode, serde_json::Value) {
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap_or_default();
    (
        status,
        serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null),
    )
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Archive {
    #[serde(default)]
    force: bool,
}

async fn archive_workspace(
    State(api): State<Api>,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let id = parse_id(&id, "workspace", WorkspaceId)?;
    let archive: Archive = if body.is_empty() {
        Archive::default()
    } else {
        serde_json::from_slice(&body).map_err(|e| {
            let status = if e.is_data() {
                StatusCode::UNPROCESSABLE_ENTITY
            } else {
                StatusCode::BAD_REQUEST
            };
            ApiError::Rejected(
                status,
                format!("the body is not what an archive takes: {e}"),
            )
        })?
    };
    if let Some(relay) = api.relay.clone() {
        let manual = on_store(&api.store, move |store| store.manual_workspace(id)).await?;
        if manual.is_some() {
            let force = archive.force;
            return answer_ending(StatusCode::UNPROCESSABLE_ENTITY, move || {
                relay.archive(id, force)
            })
            .await;
        }
    }
    let sessions = api.sessions.clone();
    api.workspaces
        .archive_unless_running(id, archive.force, move || sessions.all_factory_sessions())
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn stop_session(
    State(api): State<Api>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let id = parse_id(&id, "session", SessionId)?;
    let Some(relay) = api.relay.clone() else {
        return Err(ApiError::NotFound(format!(
            "no Vims session {id} on this machine"
        )));
    };
    answer_ending(StatusCode::CONFLICT, move || relay.stop(id)).await
}

async fn resume_session(
    State(api): State<Api>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let id = parse_id(&id, "session", SessionId)?;
    let Some(relay) = api.relay.clone() else {
        return Err(ApiError::NotFound(format!(
            "no Vims session {id} on this machine"
        )));
    };
    answer_ending(StatusCode::CONFLICT, move || relay.resume(id)).await
}

async fn answer_ending(
    refused: StatusCode,
    act: impl FnOnce() -> Result<(), ending::Refusal> + Send + 'static,
) -> Result<Response, ApiError> {
    let done = tokio::task::spawn_blocking(act)
        .await
        .map_err(|e| ApiError::Rejected(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    match done {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(ending::Refusal::Unknown(message)) => Err(ApiError::NotFound(message)),
        Err(ending::Refusal::Refused(message)) => Err(ApiError::Rejected(refused, message)),
        Err(ending::Refusal::Anyway { reason, found }) => {
            let body = Blockers {
                error: redact(&reason),
                uncommitted: redacted(&found.uncommitted),
                unpushed: redacted(&found.unpushed),
                submodules: redacted(&found.submodules),
                detached: false,
                factory_sessions: Vec::new(),
            };
            Ok((StatusCode::CONFLICT, Json(body)).into_response())
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    model: String,
    /// What Claude Code starts on, as if typed as its first prompt.
    #[serde(default)]
    prompt: Option<String>,
}

/// The longest first prompt taken, in characters: a task, not a document.
const MOST_PROMPT: usize = 20_000;

/// Refuses a first prompt that is too long or holds a NUL.
fn check_prompt(prompt: Option<&str>) -> Result<(), ApiError> {
    match prompt {
        Some(prompt) if prompt.contains('\0') || prompt.chars().count() > MOST_PROMPT => {
            Err(unprocessable(format!(
                "a first prompt is at most {MOST_PROMPT} characters, with no NUL"
            )))
        }
        _ => Ok(()),
    }
}

async fn start_session(
    State(api): State<Api>,
    Path(id): Path<String>,
    Body(start): Body<Start>,
) -> Result<Response, ApiError> {
    let id = parse_id(&id, "workspace", WorkspaceId)?;
    check_prompt(start.prompt.as_deref())?;
    let session = start_here(&api, id, start.model, start.prompt).await?;
    Ok(created(session))
}

/// Starts Claude Code with `model` and `prompt` in workspace `id` of this machine.
async fn start_here(
    api: &Api,
    id: WorkspaceId,
    model: String,
    prompt: Option<String>,
) -> Result<SessionId, ApiError> {
    let sessions = Arc::clone(&api.sessions);
    api.workspaces
        .start_in(id, move |worktree| async move {
            Ok::<_, ApiError>(
                sessions
                    .start_with(id, &worktree, &model, prompt.as_deref())
                    .await?,
            )
        })
        .await
}

/// The shell a new terminal runs: the daemon's `$SHELL`, else `/bin/sh`, as a login shell.
fn shell() -> Vec<String> {
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/sh".to_owned());
    vec![shell, "-l".to_owned()]
}

async fn start_shell(State(api): State<Api>, Path(id): Path<String>) -> Result<Response, ApiError> {
    let id = parse_id(&id, "workspace", WorkspaceId)?;
    let terminals = Arc::clone(&api.terminals);
    let terminal = api
        .workspaces
        .start_in(id, move |worktree| async move {
            Ok::<_, ApiError>(terminals.start(id, &worktree, &shell(), &[]).await?)
        })
        .await?;
    Ok(created(terminal))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rename {
    name: String,
}

async fn rename_session(
    State(api): State<Api>,
    Path(id): Path<String>,
    Body(rename): Body<Rename>,
) -> Result<Response, ApiError> {
    let id = parse_id(&id, "session", SessionId)?;
    if !api.sessions.rename(id, &rename.name).await? {
        return Err(ApiError::NotFound(format!(
            "no session {id} on this machine"
        )));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn close_terminal(
    State(api): State<Api>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let id = parse_id(&id, "terminal", TerminalId)?;
    api.terminals.close(id).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// The events socket's factory statuses, against a real store and socket.
#[cfg(test)]
mod factory_events {
    use std::time::Duration;

    use foundry_proto::factory::{FactoryBody, FactoryRecord, FactoryStatus, RunId};
    use foundry_proto::messages::UiMessage;
    use futures::StreamExt as _;
    use futures::future::BoxFuture;
    use tempfile::TempDir;
    use tokio_tungstenite::tungstenite::Message;

    use super::*;
    use crate::factory::ledger::Ledger;
    use crate::factory::ledger::events::{Cause, CauseStep, Event};
    use crate::secrets::Secrets;
    use crate::sessions;
    use crate::sync::{Conn, Dialer};

    const WAIT: Duration = Duration::from_secs(20);
    const TOKEN: &str = "ghp_events0test0token0that0must0never0show";

    type Socket = tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >;

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(
            &self,
            _: &foundry_proto::settings::Machine,
        ) -> BoxFuture<'static, std::io::Result<Conn>> {
            Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
        }
    }

    use super::test_secrets::Switch;

    /// One machine's API, alone, on a loopback port, with a secret store that holds [`TOKEN`].
    struct Served {
        me: MachineId,
        secrets: Arc<Switch>,
        store: Arc<Mutex<Store>>,
        addr: SocketAddr,
        server: tokio::task::JoinHandle<()>,
        _dir: TempDir,
    }

    impl Drop for Served {
        fn drop(&mut self) {
            self.server.abort();
        }
    }

    fn project() -> ProjectId {
        ProjectId(uuid::Uuid::from_u128(0x51))
    }

    fn run() -> RunId {
        RunId::new("rawphp/softfac", 8, 1).unwrap()
    }

    async fn serve() -> Served {
        let dir = tempfile::tempdir().unwrap();
        let me = MachineId::random();
        let store = Arc::new(Mutex::new(
            Store::open(dir.path().join("foundry.db")).unwrap(),
        ));
        {
            let mut store = store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.priority = vec![me];
            settings.projects.push(foundry_proto::settings::Project {
                id: project(),
                name: "softfac".into(),
                repo: "https://github.com/rawphp/softfac".into(),
            });
            store.apply_settings(settings).unwrap();
        }
        let terminals = Arc::new(Terminals::new(
            me,
            store.clone(),
            dir.path(),
            dir.path().join("no-holder"),
        ));
        let workspaces = Arc::new(Workspaces::new(
            me,
            store.clone(),
            dir.path(),
            terminals.clone(),
        ));
        let sessions = Arc::new(Sessions::new(
            me,
            store.clone(),
            terminals.clone(),
            dir.path(),
            sessions::Config {
                claude: vec!["claude".into()],
                claude_json: dir.path().join(".claude.json"),
                hook_port: 9,
                gateway_url: Some("http://127.0.0.1:9/gateway".into()),
            },
        ));
        let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
        let mut api = Api::new(
            store.clone(),
            peers,
            terminals,
            workspaces,
            sessions,
            Vec::new(),
        );
        let secrets = Arc::new(Switch::default());
        secrets.set("github:softfac-bot", TOKEN).unwrap();
        api.secrets = Some(secrets.clone());
        let listener = bind("127.0.0.1:0".parse().unwrap()).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, router(api)).await.unwrap();
        });
        Served {
            me,
            secrets,
            store,
            addr,
            server,
            _dir: dir,
        }
    }

    fn holding(pass: u64, idle: Option<String>) -> FactoryStatus {
        FactoryStatus {
            project: project(),
            pass,
            holds: true,
            generation: 1,
            not_holding: None,
            idle,
            owner_ignored: false,
            ready: Vec::new(),
            feedback_waiting: Vec::new(),
            runs: Vec::new(),
            held_up: Vec::new(),
            gate_infra: Vec::new(),
            finished: Vec::new(),
            foreign: Vec::new(),
            to_remove: Vec::new(),
            credential: None,
            pool: None,
        }
    }

    impl Served {
        /// Writes `status` as `owner`'s status record, at a version above any `owner` has.
        fn write_status(&self, owner: MachineId, status: FactoryStatus) {
            let mut store = self.store.lock().unwrap();
            let version = if owner == self.me {
                store.own_next_factory_version().unwrap()
            } else {
                store.highest_factory_version(owner).unwrap().unwrap_or(0) + 1
            };
            let record = FactoryRecord {
                owner,
                version,
                body: FactoryBody::Status(status),
            };
            store.apply_factory(&record, owner).unwrap();
        }

        fn write_event(&self) {
            Ledger::new(
                self.store.clone(),
                self.me,
                1,
                Arc::new(|text: &str| text.to_owned()),
            )
            .write(
                &run(),
                &Event::StopRequested {
                    by: "operator".into(),
                },
                &Cause::new(CauseStep::Operator, "stop-requested"),
            )
            .unwrap();
        }

        async fn events(&self) -> Socket {
            let url = format!("ws://{}/api/events", self.addr);
            let (mut socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
            let first = next_text(&mut socket).await;
            assert!(
                matches!(
                    serde_json::from_str::<UiMessage>(&first).unwrap(),
                    UiMessage::State { .. }
                ),
                "{first}"
            );
            assert!(!first.contains(&run().to_string()), "{first}");
            socket
        }
    }

    async fn next_text(socket: &mut Socket) -> String {
        loop {
            let frame = tokio::time::timeout(WAIT, socket.next())
                .await
                .expect("a frame in time")
                .unwrap()
                .unwrap();
            if let Message::Text(text) = frame {
                return text.as_str().to_owned();
            }
        }
    }

    /// Every text frame that arrives within `span`.
    async fn texts_within(socket: &mut Socket, span: Duration) -> Vec<String> {
        let mut texts = Vec::new();
        let end = tokio::time::Instant::now() + span;
        while let Ok(Some(frame)) = tokio::time::timeout_at(end, socket.next()).await {
            if let Message::Text(text) = frame.unwrap() {
                texts.push(text.as_str().to_owned());
            }
        }
        texts
    }

    /// The next frame, which must be a factory status.
    async fn next_status(socket: &mut Socket) -> (String, FactoryStatus) {
        let text = next_text(socket).await;
        match serde_json::from_str::<UiMessage>(&text).unwrap() {
            UiMessage::FactoryStatus { status, .. } => (text, status),
            other => panic!("not a factory status: {other:?}"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_events_socket_sends_a_believed_status_as_it_changes_and_never_a_run_event() {
        let served = serve().await;
        let mut socket = served.events().await;

        served.write_status(served.me, holding(1, Some(format!("gh said {TOKEN}"))));
        let (text, status) = next_status(&mut socket).await;
        assert!(!text.contains(TOKEN), "{text}");
        assert_eq!(status.pass, 1);
        assert_eq!(status.idle.as_deref(), Some("gh said ***"));

        served.write_event();
        let texts = texts_within(&mut socket, Duration::from_secs(1)).await;
        assert!(texts.is_empty(), "a run event sends nothing: {texts:?}");

        // A status that changes nothing believed sends nothing: one from a writer not heard.
        served.write_status(MachineId::random(), holding(7, None));
        let texts = texts_within(&mut socket, Duration::from_secs(1)).await;
        assert!(texts.is_empty(), "{texts:?}");

        served.write_status(served.me, holding(2, None));
        let (_, status) = next_status(&mut socket).await;
        assert_eq!(status, holding(2, None));
        let texts = texts_within(&mut socket, Duration::from_secs(1)).await;
        assert!(texts.is_empty(), "each change is sent once: {texts:?}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_status_is_not_sent_while_the_secret_store_cannot_be_read_and_follows_once_it_can() {
        let served = serve().await;
        let mut socket = served.events().await;
        served.secrets.readable(false);
        served.write_status(served.me, holding(1, Some(format!("gh said {TOKEN}"))));
        let texts = texts_within(&mut socket, Duration::from_secs(2)).await;
        assert!(texts.is_empty(), "nothing is sent unhidden: {texts:?}");
        served.secrets.readable(true);
        let (text, status) = next_status(&mut socket).await;
        assert!(!text.contains(TOKEN), "{text}");
        assert_eq!(status.idle.as_deref(), Some("gh said ***"));
        let texts = texts_within(&mut socket, Duration::from_secs(1)).await;
        assert!(texts.is_empty(), "sent once: {texts:?}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_status_the_store_cannot_hide_is_tried_again_after_a_wait_not_every_tick() {
        let served = serve().await;
        let mut socket = served.events().await;
        served.secrets.readable(false);
        let before = served.secrets.reads();
        served.write_status(served.me, holding(1, None));
        // Ticks come every 200 ms; the tries at 0, 1 and 3 seconds read the store once each.
        let texts = texts_within(&mut socket, Duration::from_millis(2500)).await;
        assert!(texts.is_empty(), "{texts:?}");
        let reads = served.secrets.reads() - before;
        assert!((1..=3).contains(&reads), "the store was read {reads} times");
    }

    #[test]
    fn the_wait_before_a_status_is_tried_again_doubles_from_a_second_to_half_a_minute() {
        assert_eq!(next_wait(None), Duration::from_secs(1));
        assert_eq!(
            next_wait(Some(Duration::from_secs(1))),
            Duration::from_secs(2)
        );
        assert_eq!(
            next_wait(Some(Duration::from_secs(16))),
            Duration::from_secs(30)
        );
        assert_eq!(
            next_wait(Some(Duration::from_secs(30))),
            Duration::from_secs(30)
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_status_no_longer_believed_sends_the_state_again_and_no_status_after_it() {
        let served = serve().await;
        let mut socket = served.events().await;
        served.write_status(served.me, holding(1, None));
        let (_, status) = next_status(&mut socket).await;
        assert_eq!(status.pass, 1);
        // The project goes, so no status of it is believed.
        {
            let mut store = served.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.projects.clear();
            store.apply_settings(settings).unwrap();
        }
        let mut states = 0;
        for text in texts_within(&mut socket, Duration::from_secs(2)).await {
            match serde_json::from_str::<UiMessage>(&text).unwrap() {
                UiMessage::State { .. } => states += 1,
                UiMessage::Settings { .. } => {}
                other => panic!("only the settings and the state again: {other:?}"),
            }
        }
        assert_eq!(states, 1, "the state is sent again once");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_socket_opened_after_a_status_was_written_is_sent_it_after_the_state() {
        let served = serve().await;
        served.write_status(served.me, holding(3, None));
        served.write_event();
        let mut socket = served.events().await;
        let (_, status) = next_status(&mut socket).await;
        assert_eq!(status, holding(3, None));
        let texts = texts_within(&mut socket, Duration::from_secs(1)).await;
        assert!(texts.is_empty(), "{texts:?}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_state_holds_no_run_event() {
        let served = serve().await;
        served.write_event();
        served.write_status(served.me, holding(1, None));
        let mut stream = tokio::net::TcpStream::connect(served.addr).await.unwrap();
        let request = format!(
            "GET /api/state HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
            served.addr
        );
        tokio::io::AsyncWriteExt::write_all(&mut stream, request.as_bytes())
            .await
            .unwrap();
        let mut response = Vec::new();
        tokio::io::AsyncReadExt::read_to_end(&mut stream, &mut response)
            .await
            .unwrap();
        let response = String::from_utf8(response).unwrap();
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(!response.contains(&run().to_string()), "{response}");
        assert!(!response.contains("stop_requested"), "{response}");
    }

    mod host_records {
        use foundry_proto::factory::{
            HostSession, Keyboard, ManualWorkspace, Power, SessionSteps, SessionTask,
        };
        use foundry_proto::state::SessionState;

        use super::*;

        fn relay_session(owner: MachineId, generation: u64) -> HostSession {
            HostSession {
                session: SessionId(uuid::Uuid::from_u128(0x5e55)),
                generation,
                owner,
                workspace: WorkspaceId(uuid::Uuid::from_u128(0x3a11)),
                project: project(),
                task: SessionTask::Manual,
                state: SessionState::WaitingForYou,
                offset: 0,
                prompts: 1,
                steps: SessionSteps::default(),
                sent: None,
                acted: None,
                keyboard: Keyboard::Person,
                open: None,
                power: Power::Asleep,
                pane: None,
                stop_pending: false,
                prompt_unconfirmed: false,
                fresh_resume: false,
                failure: Some(format!("launch said {TOKEN}")),
            }
        }

        fn manual(owner: MachineId) -> ManualWorkspace {
            ManualWorkspace {
                workspace: WorkspaceId(uuid::Uuid::from_u128(0x3a11)),
                owner,
                vims_id: Some("wsp_01JRELAY".into()),
                name: "foundry-manual-ab12".into(),
                project: project(),
                branch: "tom/relay".into(),
                source: "tpl_foundry@sha256:aa".into(),
                vcpu: Some(4),
                power: Power::Asleep,
                created: None,
                setup_failed: true,
                removal_asked: false,
                removed: false,
            }
        }

        impl Served {
            fn write_host(&self, owner: MachineId, body: FactoryBody) {
                let mut store = self.store.lock().unwrap();
                let version = if owner == self.me {
                    store.own_next_factory_version().unwrap()
                } else {
                    store.highest_factory_version(owner).unwrap().unwrap_or(0) + 1
                };
                let record = FactoryRecord {
                    owner,
                    version,
                    body,
                };
                store.apply_factory(&record, owner).unwrap();
            }
        }

        async fn next_hosts(
            socket: &mut Socket,
        ) -> (String, Vec<HostSession>, Vec<ManualWorkspace>) {
            let text = next_text(socket).await;
            match serde_json::from_str::<UiMessage>(&text).unwrap() {
                UiMessage::HostRecords {
                    protocol,
                    sessions,
                    workspaces,
                } => {
                    assert_eq!(protocol, PROTOCOL);
                    (text, sessions, workspaces)
                }
                other => panic!("not host records: {other:?}"),
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn the_newest_relay_records_follow_the_state_and_each_change_with_secrets_hidden() {
            let served = serve().await;
            let peer = MachineId::random();
            served.write_host(peer, FactoryBody::HostSession(relay_session(peer, 1)));
            let mut socket = served.events().await;
            let (text, sessions, workspaces) = next_hosts(&mut socket).await;
            assert!(!text.contains(TOKEN), "{text}");
            assert_eq!(sessions.len(), 1);
            assert_eq!(sessions[0].generation, 1);
            assert_eq!(sessions[0].failure.as_deref(), Some("launch said ***"));
            assert_eq!(workspaces, []);

            served.write_host(
                served.me,
                FactoryBody::HostSession(relay_session(served.me, 2)),
            );
            let (_, sessions, _) = next_hosts(&mut socket).await;
            assert_eq!(
                sessions.len(),
                1,
                "only the newest generation: {sessions:?}"
            );
            assert_eq!((sessions[0].generation, sessions[0].owner), (2, served.me));

            served.write_host(served.me, FactoryBody::ManualWorkspace(manual(served.me)));
            let (_, sessions, workspaces) = next_hosts(&mut socket).await;
            assert_eq!(sessions.len(), 1);
            assert_eq!(workspaces, [manual(served.me)]);

            served.write_status(served.me, holding(1, None));
            let (_, status) = next_status(&mut socket).await;
            assert_eq!(status.pass, 1);
            let texts = texts_within(&mut socket, Duration::from_secs(1)).await;
            assert!(
                texts.is_empty(),
                "unchanged records are not sent again: {texts:?}"
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_state_sent_again_mid_stream_is_followed_by_the_relay_records_again() {
            let served = serve().await;
            served.write_host(
                served.me,
                FactoryBody::HostSession(relay_session(served.me, 1)),
            );
            served.write_host(served.me, FactoryBody::ManualWorkspace(manual(served.me)));
            let mut socket = served.events().await;
            let (_, sessions, workspaces) = next_hosts(&mut socket).await;
            served.write_status(served.me, holding(1, None));
            next_status(&mut socket).await;
            {
                let mut store = served.store.lock().unwrap();
                let mut settings = store.settings().unwrap();
                settings.seq += 1;
                settings.projects.clear();
                store.apply_settings(settings).unwrap();
            }
            let frames: Vec<UiMessage> = texts_within(&mut socket, Duration::from_secs(2))
                .await
                .iter()
                .map(|text| serde_json::from_str(text).unwrap())
                .collect();
            let state = frames
                .iter()
                .position(|frame| matches!(frame, UiMessage::State { .. }))
                .expect("the state is sent again");
            let again = frames[state..].iter().find_map(|frame| match frame {
                UiMessage::HostRecords {
                    sessions,
                    workspaces,
                    ..
                } => Some((sessions.clone(), workspaces.clone())),
                _ => None,
            });
            assert_eq!(again, Some((sessions, workspaces)), "{frames:?}");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_socket_with_no_relay_records_is_sent_no_host_records() {
            let served = serve().await;
            let mut socket = served.events().await;
            served.write_status(served.me, holding(1, None));
            let (_, status) = next_status(&mut socket).await;
            assert_eq!(status.pass, 1);
            let texts = texts_within(&mut socket, Duration::from_secs(1)).await;
            assert!(texts.is_empty(), "{texts:?}");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn relay_records_the_store_cannot_hide_are_tried_again_after_a_wait_not_every_tick() {
            let served = serve().await;
            let mut socket = served.events().await;
            served.secrets.readable(false);
            let before = served.secrets.reads();
            served.write_host(
                served.me,
                FactoryBody::HostSession(relay_session(served.me, 1)),
            );
            let texts = texts_within(&mut socket, Duration::from_millis(2500)).await;
            assert!(texts.is_empty(), "{texts:?}");
            let reads = served.secrets.reads() - before;
            assert!((1..=3).contains(&reads), "the store was read {reads} times");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_relay_row_this_build_cannot_read_leaves_the_socket_open() {
            let served = serve().await;
            served.write_host(
                served.me,
                FactoryBody::HostSession(relay_session(served.me, 1)),
            );
            let conn = rusqlite::Connection::open(served._dir.path().join("foundry.db")).unwrap();
            conn.execute(
                "UPDATE factory_records SET record = '{}' WHERE kind = 'host_session'",
                [],
            )
            .unwrap();
            let mut socket = served.events().await;
            served.write_status(served.me, holding(1, None));
            let (_, status) = next_status(&mut socket).await;
            assert_eq!(status.pass, 1);
            served.write_status(served.me, holding(2, None));
            let (_, status) = next_status(&mut socket).await;
            assert_eq!(status.pass, 2);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn relay_records_are_not_sent_while_the_secret_store_cannot_be_read() {
            let served = serve().await;
            let mut socket = served.events().await;
            served.secrets.readable(false);
            served.write_host(
                served.me,
                FactoryBody::HostSession(relay_session(served.me, 1)),
            );
            let texts = texts_within(&mut socket, Duration::from_secs(2)).await;
            assert!(texts.is_empty(), "nothing is sent unhidden: {texts:?}");
            served.secrets.readable(true);
            let (text, sessions, _) = next_hosts(&mut socket).await;
            assert!(!text.contains(TOKEN), "{text}");
            assert_eq!(sessions.len(), 1);
        }

        mod relay_reads_on_a_relay_change {
            use super::*;

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn a_factory_status_alone_reads_no_relay_record_and_a_relay_write_does() {
                let served = serve().await;
                served.write_host(
                    served.me,
                    FactoryBody::HostSession(relay_session(served.me, 1)),
                );
                let mut socket = served.events().await;
                let (_, sessions, _) = next_hosts(&mut socket).await;
                assert_eq!(sessions[0].prompts, 1);
                let conn =
                    rusqlite::Connection::open(served._dir.path().join("foundry.db")).unwrap();
                conn.execute(
                    "UPDATE factory_records SET record = json_set(record, '$.body.prompts', 9) \
                     WHERE kind = 'host_session'",
                    [],
                )
                .unwrap();
                served.write_status(served.me, holding(1, None));
                let (_, status) = next_status(&mut socket).await;
                assert_eq!(status.pass, 1);
                let texts = texts_within(&mut socket, Duration::from_secs(1)).await;
                assert!(
                    texts.is_empty(),
                    "a factory status alone reads no relay record: {texts:?}"
                );

                served.write_host(
                    served.me,
                    FactoryBody::HostSession(relay_session(served.me, 2)),
                );
                let (_, sessions, _) = next_hosts(&mut socket).await;
                assert_eq!(sessions.len(), 1);
                assert_eq!((sessions[0].generation, sessions[0].prompts), (2, 1));
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn a_relay_record_caught_up_below_its_owners_highest_version_is_sent() {
                let served = serve().await;
                let peer = MachineId::random();
                let status = FactoryRecord {
                    owner: peer,
                    version: 5,
                    body: FactoryBody::Status(holding(1, None)),
                };
                served
                    .store
                    .lock()
                    .unwrap()
                    .apply_factory(&status, peer)
                    .unwrap();
                let mut socket = served.events().await;
                texts_within(&mut socket, Duration::from_secs(1)).await;

                let held_back = FactoryRecord {
                    owner: peer,
                    version: 3,
                    body: FactoryBody::HostSession(relay_session(peer, 1)),
                };
                served
                    .store
                    .lock()
                    .unwrap()
                    .apply_factory(&held_back, peer)
                    .unwrap();
                let sent: Vec<Vec<HostSession>> = texts_within(&mut socket, Duration::from_secs(2))
                    .await
                    .iter()
                    .filter_map(|text| match serde_json::from_str(text).unwrap() {
                        UiMessage::HostRecords { sessions, .. } => Some(sessions),
                        _ => None,
                    })
                    .collect();
                assert_eq!(sent.len(), 1, "{sent:?}");
                assert_eq!(sent[0].len(), 1);
                assert_eq!(sent[0][0].owner, peer);
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn a_relay_row_this_build_cannot_read_is_warned_of_as_the_events_sockets() {
                let logged = crate::test_log::Logged::everywhere();
                let served = serve().await;
                served.write_host(
                    served.me,
                    FactoryBody::HostSession(relay_session(served.me, 1)),
                );
                let conn =
                    rusqlite::Connection::open(served._dir.path().join("foundry.db")).unwrap();
                conn.execute(
                    "UPDATE factory_records SET record = '{}' WHERE kind = 'host_session'",
                    [],
                )
                .unwrap();
                let _socket = served.events().await;
                let warned = || {
                    logged.warnings().iter().any(|warning| {
                        warning
                            .contains("events: a relay record this build cannot read is left out")
                    })
                };
                let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
                while !warned() && tokio::time::Instant::now() < deadline {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                assert!(warned(), "{:?}", logged.warnings());
            }
        }
    }
}

#[cfg(test)]
mod session_ending {
    use std::time::Duration;

    use foundry_proto::factory::{FactoryBody, FactoryRecord, Power, SessionTask};
    use foundry_proto::state::SessionState;
    use futures::future::BoxFuture;
    use serde_json::json;
    use tempfile::TempDir;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;
    use crate::clock::FakeClock;
    use crate::factory::vims::relay::owner::Plan;
    use crate::factory::vims::relay::schedule::READ_EVERY;
    use crate::factory::vims::relay::scripts::{Kind, Launch};
    use crate::factory::vims::{FakeVims, Reply, Vims};
    use crate::sessions;
    use crate::sync::{Conn, Dialer};

    const WAIT: Duration = Duration::from_secs(20);
    const WS: &str = "wsp_api_ending";

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(
            &self,
            _: &foundry_proto::settings::Machine,
        ) -> BoxFuture<'static, std::io::Result<Conn>> {
            Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
        }
    }

    struct Served {
        me: MachineId,
        store: Arc<Mutex<Store>>,
        vims: Arc<FakeVims>,
        clock: Arc<FakeClock>,
        relay: Arc<Relay>,
        addr: SocketAddr,
        server: tokio::task::JoinHandle<()>,
        _dir: TempDir,
    }

    impl Drop for Served {
        fn drop(&mut self) {
            self.server.abort();
        }
    }

    impl Served {
        async fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let store = Arc::new(Mutex::new(
                Store::open(dir.path().join("foundry.db")).unwrap(),
            ));
            let terminals = Arc::new(Terminals::new(
                me,
                store.clone(),
                dir.path(),
                dir.path().join("no-holder"),
            ));
            let workspaces = Arc::new(Workspaces::new(
                me,
                store.clone(),
                dir.path(),
                terminals.clone(),
            ));
            let sessions = Arc::new(Sessions::new(
                me,
                store.clone(),
                terminals.clone(),
                dir.path(),
                sessions::Config {
                    claude: vec!["claude".into()],
                    claude_json: dir.path().join(".claude.json"),
                    hook_port: 9,
                    gateway_url: Some("http://127.0.0.1:9/gateway".into()),
                },
            ));
            let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
            let vims = Arc::new(FakeVims::new());
            vims.workspace(WS);
            let clock = Arc::new(FakeClock::new());
            let client: Arc<dyn Vims> = vims.clone();
            let relay = Arc::new(Relay::new(
                me,
                store.clone(),
                dir.path().join("relay"),
                clock.clone(),
                Box::new(move || Some(client.clone())),
                None,
                Arc::new(|text: &str| text.to_owned()),
            ));
            let mut api = Api::new(
                store.clone(),
                peers,
                terminals,
                workspaces,
                sessions,
                Vec::new(),
            );
            api.relay = Some(relay.clone());
            let listener = bind("127.0.0.1:0".parse().unwrap()).await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                axum::serve(listener, router(api)).await.unwrap();
            });
            Self {
                me,
                store,
                vims,
                clock,
                relay,
                addr,
                server,
                _dir: dir,
            }
        }

        fn plan(&self) -> Plan {
            Plan {
                session: SessionId::random(),
                workspace: WorkspaceId::random(),
                vims: WS.into(),
                project: ProjectId::random(),
                task: SessionTask::Manual,
                generation: 1,
                vcpu: 4,
                power: Power::Running,
                launch: Some(Launch {
                    checkout: "/workspace/foundry".into(),
                    model: "claude-opus-5-5".into(),
                    resume: None,
                    kind: Kind::Manual,
                    hooks: "{}".into(),
                }),
                prompt: None,
            }
        }

        fn workspace(&self, plan: &Plan) {
            let mut store = self.store.lock().unwrap();
            let version = store.own_next_factory_version().unwrap();
            store
                .apply_factory(
                    &FactoryRecord {
                        owner: self.me,
                        version,
                        body: FactoryBody::ManualWorkspace(ManualWorkspace {
                            workspace: plan.workspace,
                            owner: self.me,
                            vims_id: Some(plan.vims.clone()),
                            name: "foundry-manual-1".into(),
                            project: plan.project,
                            branch: "tom/x".into(),
                            source: "golden:aa".into(),
                            vcpu: Some(4),
                            power: Power::Running,
                            created: None,
                            setup_failed: false,
                            removal_asked: false,
                            removed: false,
                        }),
                    },
                    self.me,
                )
                .unwrap();
        }

        fn launched(&self) -> Plan {
            let plan = self.plan();
            self.workspace(&plan);
            self.relay.own(plan.clone());
            self.ticks(2);
            self.vims.append(
                WS,
                plan.session,
                r#"{"hook_event_name":"SessionStart","session_id":"cc-1"}"#,
            );
            self.ticks(2);
            plan
        }

        fn ticks(&self, n: usize) {
            for _ in 0..n {
                self.clock.advance(READ_EVERY);
                self.relay.tick();
            }
        }

        fn session(&self, session: SessionId) -> HostSession {
            self.store
                .lock()
                .unwrap()
                .newest_host_session(session)
                .unwrap()
                .unwrap()
        }

        fn manual(&self, workspace: WorkspaceId) -> ManualWorkspace {
            self.store
                .lock()
                .unwrap()
                .manual_workspace(workspace)
                .unwrap()
                .unwrap()
        }

        async fn post(&self, path: &str, body: &str) -> (u16, serde_json::Value) {
            let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
            let request = format!(
                "POST {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\
                 Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                self.addr,
                body.len()
            );
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut response = Vec::new();
            tokio::time::timeout(WAIT, stream.read_to_end(&mut response))
                .await
                .expect("answered in time")
                .unwrap();
            let response = String::from_utf8(response).unwrap();
            let (head, body) = response.split_once("\r\n\r\n").unwrap();
            let status = head.split(' ').nth(1).unwrap().parse().unwrap();
            (status, serde_json::from_str(body).unwrap_or_default())
        }
    }

    #[tokio::test]
    async fn stop_and_resume_of_a_session_no_relay_owner_knows_are_404_saying_so() {
        let served = Served::new().await;
        let unknown = SessionId::random();
        for action in ["stop", "resume"] {
            let (status, body) = served
                .post(&format!("/api/sessions/{unknown}/{action}"), "")
                .await;
            assert_eq!(status, 404, "{action}: {body}");
            assert!(
                body["error"]
                    .as_str()
                    .is_some_and(|e| e.contains("session")),
                "{action}: {body}"
            );
        }
    }

    #[tokio::test]
    async fn a_stop_is_204_and_shows_pending_then_the_relay_captures_and_kills() {
        let served = Served::new().await;
        let plan = served.launched();

        let (status, body) = served
            .post(&format!("/api/sessions/{}/resume", plan.session), "")
            .await;
        assert_eq!(status, 409, "a running session is not resumed: {body}");
        let (status, body) = served
            .post(&format!("/api/sessions/{}/stop", plan.session), "")
            .await;

        assert_eq!(status, 204, "{body}");
        assert!(served.session(plan.session).stop_pending);
        served.ticks(6);
        let sent = |name: &str| {
            served
                .vims
                .calls()
                .into_iter()
                .filter(|call| {
                    call.command() == "exec" && call.argv().iter().any(|arg| arg == name)
                })
                .count()
        };
        assert_eq!(sent("foundry-relay-capture"), 1);
        assert_eq!(sent("foundry-relay-kill"), 1);
        let record = served.session(plan.session);
        assert!(!record.stop_pending);
        assert_eq!(record.state, SessionState::Finished);

        let (status, body) = served
            .post(&format!("/api/sessions/{}/resume", plan.session), "")
            .await;
        assert_eq!(status, 204, "{body}");
        assert_eq!(served.session(plan.session).state, SessionState::Starting);
    }

    #[tokio::test]
    async fn an_archive_of_a_manual_workspace_goes_to_the_relay_and_answers_its_work_found() {
        let served = Served::new().await;
        let plan = served.launched();
        served.vims.when(
            "exec",
            "foundry-relay-check",
            Reply::ok(json!({"id": "op_check", "status": "succeeded", "exitCode": 6}).to_string()),
        );
        served
            .vims
            .on(
                "operation logs",
                Reply::ok("uncommitted src/a.rs\nunpushed abc123 wip\n"),
            )
            .on("remove", Reply::ok("{}"));
        let path = format!("/api/workspaces/{}/archive", plan.workspace);

        let (status, body) = served.post(&path, "").await;
        assert_eq!(status, 409, "{body}");
        assert_eq!(body["uncommitted"], json!(["src/a.rs"]));
        assert_eq!(body["unpushed"], json!(["abc123 wip"]));
        assert_eq!(body["submodules"], json!([]));
        assert!(
            body["error"].as_str().is_some_and(|e| !e.is_empty()),
            "{body}"
        );
        assert!(!served.manual(plan.workspace).removal_asked);

        let (status, body) = served.post(&path, r#"{"force":true}"#).await;
        assert_eq!(status, 204, "{body}");
        let workspace = served.manual(plan.workspace);
        assert!(workspace.removal_asked && workspace.removed);
    }

    #[tokio::test]
    async fn an_archive_the_relay_refuses_outright_is_422_with_no_archive_anyway_offer() {
        let served = Served::new().await;
        let plan = served.plan();
        served.workspace(&plan);
        let unmade = ManualWorkspace {
            vims_id: None,
            ..served.manual(plan.workspace)
        };
        {
            let mut store = served.store.lock().unwrap();
            let version = store.own_next_factory_version().unwrap();
            store
                .apply_factory(
                    &FactoryRecord {
                        owner: served.me,
                        version,
                        body: FactoryBody::ManualWorkspace(unmade),
                    },
                    served.me,
                )
                .unwrap();
        }
        let path = format!("/api/workspaces/{}/archive", plan.workspace);

        for body in ["", r#"{"force":true}"#] {
            let (status, answer) = served.post(&path, body).await;
            assert_eq!(status, 422, "{body}: {answer}");
            assert!(
                answer["error"]
                    .as_str()
                    .is_some_and(|e| e.contains("still being set up")),
                "{answer}"
            );
            assert!(answer.get("uncommitted").is_none(), "{answer}");
        }
        assert!(!served.manual(plan.workspace).removal_asked);
    }
}

/// A secret store for the API's tests that can be made unreadable, now or after some reads.
#[cfg(test)]
pub(crate) mod test_secrets {
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use crate::secrets::{Edit, MemorySecrets, Secrets, SecretsError};

    /// Secrets in memory. Each read counts; a store made unreadable, or past its last good read,
    /// fails every read with [`SecretsError::CannotList`].
    #[derive(Default)]
    pub struct Switch {
        held: MemorySecrets,
        unreadable: AtomicBool,
        reads: AtomicUsize,
        /// Reads that still succeed, plus one; 0 is no limit.
        good_reads: AtomicUsize,
    }

    impl Switch {
        fn check(&self) -> Result<(), SecretsError> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            let left = self.good_reads.load(Ordering::SeqCst);
            if left == 1 {
                self.unreadable.store(true, Ordering::SeqCst);
            } else if left > 1 {
                self.good_reads.store(left - 1, Ordering::SeqCst);
            }
            if self.unreadable.load(Ordering::SeqCst) {
                Err(SecretsError::CannotList)
            } else {
                Ok(())
            }
        }

        /// Makes every read succeed, or fail, from now on.
        pub fn readable(&self, readable: bool) {
            self.good_reads.store(0, Ordering::SeqCst);
            self.unreadable.store(!readable, Ordering::SeqCst);
        }

        /// Lets `reads` more reads succeed, and fails every one after them.
        pub fn readable_for(&self, reads: usize) {
            self.unreadable.store(false, Ordering::SeqCst);
            self.good_reads.store(reads + 1, Ordering::SeqCst);
        }

        /// How many reads were made.
        pub fn reads(&self) -> usize {
            self.reads.load(Ordering::SeqCst)
        }
    }

    impl Secrets for Switch {
        fn get(&self, name: &str) -> Result<Option<String>, SecretsError> {
            self.check()?;
            self.held.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<(), SecretsError> {
            self.held.set(name, value)
        }
        fn update(&self, name: &str, edit: Edit<'_>) -> Result<(), SecretsError> {
            self.check()?;
            self.held.update(name, edit)
        }
        fn names(&self) -> Result<Vec<String>, SecretsError> {
            self.check()?;
            self.held.names()
        }
        fn entries(&self) -> Result<BTreeMap<String, String>, SecretsError> {
            self.check()?;
            self.held.entries()
        }
    }
}
