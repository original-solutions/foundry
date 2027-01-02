//! The HTTP and WebSocket API the UI talks to.
//!
//! - `GET /api/state`: the full synced state, as a [`UiMessage::State`](foundry_proto::messages::UiMessage::State).
//! - `GET /api/events`, a WebSocket: a [`UiMessage::State`](foundry_proto::messages::UiMessage::State) first, then a
//!   [`UiMessage::Record`](foundry_proto::messages::UiMessage::Record) for each record that changes, deleted ones included, and a
//!   [`UiMessage::Settings`](foundry_proto::messages::UiMessage::Settings) when the shared settings change. The state carries what each
//!   machine holds and the protocol each linked machine speaks; a [`UiMessage::Held`](foundry_proto::messages::UiMessage::Held) follows a
//!   change to a machine's held record. When a machine goes offline or comes back, or the
//!   protocols change, the whole state is sent again, so its sessions and terminals show as
//!   unreachable or as they are. A held record this build cannot read is left out, and the others
//!   are sent; the store warns of each machine left out once, and again when its row is
//!   written at another version ([`Store::helds`]). When a held record the UI was sent is gone
//!   or can no longer be read, the whole state is sent again, so the UI drops it. The store is
//!   read on each write to it and every [`EVENTS_EVERY`], so a record written several times
//!   between two reads is sent once, at its newest version. A record this build
//!   cannot read, one a newer build wrote before a rollback, leaves out its owner's changes up
//!   to it, with a warning, and the socket goes on.
//!
//!   After each state, a [`UiMessage::FactoryStatus`](foundry_proto::messages::UiMessage::FactoryStatus) for each project with a status believed
//!   of it ([`factory`]'s `GET /api/factory` believes the same one), and another each time the
//!   status believed of a project changes: the factory records, the machines heard from and
//!   the settings are looked at on each write and every [`EVENTS_EVERY`], and only a change of one of them reads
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
//! for without an upgrade) included. A repo git cannot fetch adds `"reason": "git_fetch"`, or
//! `"git_fetch_token"` when the fetch used a stored host token, so a client can say what to fix.
//! A carried call to a route the owner does not carry is `400` with `"reason": "not_carried"`.
//!
//! The server is bound by [`bind`], which refuses any address but loopback and Tailscale's.
//! A browser can still be made to call it from any page it has open, so every request must
//! name this machine in its `Host`: a loopback or Tailscale address, `localhost`, or a DNS name
//! in [`Api::names`] ([`trusted_host`](guard::trusted_host)). No other name is trusted, so a page on a name an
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

#[cfg(test)]
#[cfg(not(macos_check))]
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::http::StatusCode;
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use foundry_proto::factory::Provider;
use foundry_proto::ids::{MachineId, SessionId, WorkspaceId};
use foundry_proto::settings::{Machine, SettingValue, SharedSettings};

use crate::factory::vims::relay::Relay;
use crate::placement::Queue;
use crate::secrets::{Secrets, redact};
use crate::sessions::Sessions;
use crate::store::{SharedStore, Store, StoreError};
use crate::sync::Peers;
use crate::terminals::Terminals;
#[cfg(test)]
#[cfg(not(macos_check))]
use crate::workspaces::WorkspaceError;
use crate::workspaces::Workspaces;

pub mod accounts;
mod actions;
mod arbiter;
pub mod assets;
pub mod attention;
pub mod away_settings;
mod briefs;
mod carry;
#[cfg(test)]
#[cfg(not(macos_check))]
pub(crate) use arbiter::run_name as review_run_name;
use carry::acting_elsewhere;
pub use carry::carries;
pub(crate) use carry::{answered, not_carried, untaken};
mod changes;
pub mod cli_update;
mod council_question;
mod council_review;
pub mod council_settings;
mod diff_facts;
pub mod digest;
mod director;
mod director_job;
pub mod director_save;
pub mod director_settings;
pub mod director_thread;
mod error;
mod events;
pub mod factory;
pub(crate) mod files;
pub mod github_repos;
pub mod github_sign_in;
mod guard;
mod hidden;
mod jobs;
pub mod labs;
pub mod lessons;
mod live_review;
mod live_seat;
mod machine;
pub mod machine_add;
pub mod machine_limits;
pub(crate) mod machine_link;
pub mod machine_names;
pub mod machine_priority;
pub mod machine_remove;
pub mod machine_settings;
pub(crate) mod machine_storage;
pub mod machine_update;
mod machine_usage;
mod placements;
mod pr;
pub mod projects;
mod release_manager;
pub mod review_gate_settings;
mod review_round;
pub(crate) mod review_try;
pub mod schedules;
pub mod search;
mod seat_turns;
mod session_job;
pub mod shares;
pub mod skills;
pub mod terminals;
#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;
mod trail;

#[cfg(test)]
pub(crate) use actions::Start;
#[cfg(test)]
pub(crate) use actions::{Chosen, Made, Resumed, Waiting};
use actions::{
    archive_workspace, check_prompt, close_terminal, create_workspace, forget_session,
    rename_session, resume_session, start_session, start_shell, stop_session, unprocessable,
    unprocessable_field, unsettle_session,
};
pub(crate) use actions::{make_on, start_on};
use error::{ApiError, Body, error, made_without_setup, unread_body};
pub(crate) use error::{Blockers, edit_status};
#[cfg(test)]
pub(crate) use events::MachineList;
#[cfg(test)]
#[cfg(not(macos_check))]
use events::read_helds;
use events::{events, machines, state};
pub(crate) use guard::same_site;
#[cfg(test)]
#[cfg(not(macos_check))]
use guard::trusted_host;
pub use guard::{BindError, allowed, bind};

/// How often the events socket reads the store when no write to it wakes the socket.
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
    store_changes: tokio::sync::watch::Receiver<u64>,
    events_every: Duration,
    rounds: review_round::Rounds,
    arbiters: arbiter::Rulings,
    directors: director::Directors,
    release_managers: release_manager::ReleaseManagers,
    councils: council_review::Councils,
    questions: council_question::Questions,
    tries: review_try::Tries,
    thread_turns: Arc<tokio::sync::Mutex<()>>,
    state_cache: Arc<Mutex<Option<Arc<events::CachedState>>>>,
    events_cache: Arc<Mutex<Option<events::SharedEvents>>>,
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
        let uploads = files::Uploads::new(workspaces.data_dir(), Arc::new(crate::wall::SystemWall));
        let store_changes = crate::lock::lock(&store).changes();
        let rounds = review_round::Rounds::new(Arc::new(review_round::LiveHost::new(
            workspaces.clone(),
            sessions.clone(),
        )));
        let ruling_host: session_job::LiveHost<arbiter::Arbiter> =
            session_job::LiveHost::new(workspaces.clone(), sessions.clone());
        let arbiters = arbiter::Rulings::new(Arc::new(ruling_host));
        let director_host: session_job::LiveHost<director::Director> =
            session_job::LiveHost::new(workspaces.clone(), sessions.clone());
        let directors = director::Directors::new(Arc::new(director_host));
        let release_manager_host: session_job::LiveHost<release_manager::ReleaseManager> =
            session_job::LiveHost::new(workspaces.clone(), sessions.clone());
        let release_managers =
            release_manager::ReleaseManagers::new(Arc::new(release_manager_host));
        let council_host = Arc::new(council_review::LiveCouncil::new(
            workspaces.clone(),
            sessions.clone(),
        ));
        let councils = council_review::Councils::new(council_host.clone());
        let questions = council_question::Questions::new(workspaces.clone(), council_host);
        let tries = review_try::Tries::new(workspaces.clone(), sessions.clone());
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
            store_changes,
            events_every: EVENTS_EVERY,
            rounds,
            arbiters,
            directors,
            release_managers,
            councils,
            questions,
            tries,
            thread_turns: Arc::default(),
            state_cache: Arc::default(),
            events_cache: Arc::default(),
        }
    }

    pub fn shares(&self) -> shares::Shares {
        shares::Shares::new(self.uploads.clone())
    }

    fn stop_jobs(&self, workspace: WorkspaceId) {
        self.rounds.stop(workspace);
        self.arbiters.stop(workspace);
        self.councils.stop(workspace);
        self.tries.stop(workspace);
        self.directors.stop(workspace);
        self.release_managers.stop(workspace);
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
    pub digest: Router,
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
    pub director: Router,
    pub director_thread: Router,
    pub council: Router,
    pub review_gate: Router,
    pub away: Router,
    pub labs: Router,
    pub accounts: Router,
    pub factory: Router,
    pub sign_ins: Router,
    pub shares: Router,
}

pub(crate) fn app(api: Api, parts: AppParts) -> Router {
    routes(api.clone())
        .merge(parts.attention)
        .merge(parts.projects)
        .merge(parts.schedules)
        .merge(parts.digest)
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
        .merge(parts.director)
        .merge(parts.director_thread)
        .merge(parts.council)
        .merge(parts.review_gate)
        .merge(parts.away)
        .merge(parts.labs)
        .merge(parts.accounts)
        .merge(parts.factory)
        .merge(parts.sign_ins)
        .layer(middleware::from_fn_with_state(api.clone(), carry::carry))
        .merge(parts.shares)
        .layer(middleware::from_fn_with_state(api, shares::same_site))
}

fn routes(api: Api) -> Router {
    Router::new()
        .route("/api/state", get(state))
        .route("/api/machines", get(machines))
        .route(
            "/api/review-tries",
            post(review_try::begin)
                .layer(axum::extract::DefaultBodyLimit::max(review_try::BODY_LIMIT)),
        )
        .route("/api/review-tries/{id}", get(review_try::read))
        .route("/api/machines/{id}/link", get(machine_link::link))
        .route("/api/machines/{id}/check", post(machine_link::check))
        .route("/api/machines/{id}/usage", post(machine_usage::usage))
        .route("/api/machines/{id}/storage", post(machine_storage::storage))
        .route(
            "/api/machines/{id}/cleanups",
            post(machine_storage::cleanups),
        )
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
        .route("/api/sessions/{id}/unsettle", post(unsettle_session))
        .route("/api/sessions/{id}/forget", post(forget_session))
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

fn listed_machine(settings: &SharedSettings, id: MachineId) -> Result<&Machine, ApiError> {
    settings
        .machine(id)
        .ok_or_else(|| ApiError::NotFound(format!("no machine {id} in the machine list")))
}

async fn provider_of(api: &Api, id: SessionId) -> Result<Option<Provider>, StoreError> {
    on_store(&api.store, move |store| {
        Ok(store.session(id)?.map(|record| record.body.provider))
    })
    .await
}

async fn on_an_antigravity_account(api: &Api, id: SessionId) -> Result<bool, StoreError> {
    on_store(&api.store, move |store| {
        Ok(store.session(id)?.is_some_and(|record| {
            record.body.provider == Provider::Antigravity && record.body.account.is_some()
        }))
    })
    .await
}

/// Runs `work` with the store on the blocking pool, so a busy store never stalls an async
/// worker.
async fn on_store<T: Send + 'static>(
    store: &Arc<Mutex<Store>>,
    work: impl FnOnce(&mut Store) -> Result<T, StoreError> + Send + 'static,
) -> Result<T, StoreError> {
    SharedStore::from(Arc::clone(store)).run(work).await
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(not_finished)
}

fn not_finished(error: impl std::fmt::Display) -> ApiError {
    ApiError::Rejected(
        StatusCode::INTERNAL_SERVER_ERROR,
        format!("the work did not finish: {error}"),
    )
}

/// A secret store for the API's tests that can be made unreadable, now or after some reads.
#[cfg(test)]
#[cfg(not(macos_check))]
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
