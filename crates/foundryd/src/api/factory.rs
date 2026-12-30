//! The factory's routes: the worker routes carried between machines, and the Factory view's.
//!
//! The worker routes are what a run asks of the machine that holds its workspace or session.
//! Each is a `POST` that answers only a call another machine carried here, marked
//! [`CARRIED`]. Any other request is `404` as for no route, before its body is read: one with no
//! mark, on any machine, and one a browser sent, which says so with an `Origin` or `Sec-Fetch-`
//! header that a page cannot leave out. The carry layer never carries these routes. A run makes
//! its call with [`call`], which sends it to the machine that owns what it names, or answers it
//! here, by the same code a carried call runs, when this machine owns it. A call for something
//! no record on the run's machine names yet is refused, and sent nowhere. A carried call for
//! something this machine does not own is `404`, except a message, which is `409` with the
//! reason `no_such_session`, a turn, which is `410` as for a session that no longer runs, and a
//! create naming another machine, which is `421`.
//!
//! - `POST /api/factory/workspaces` `{machine, project, name, checkout, setup, tag, login?}`:
//!   makes a workspace on `machine`, fetching as `login` when given, `201 {id}`, with
//!   [`Workspaces::create_as`](crate::workspaces::Workspaces::create_as). A login no factory or
//!   host of the project that is on names is `422` and makes nothing. A repeat `tag` and `name`
//!   answers with the first workspace; a setup that could not start is still `201`, with an `error`.
//! - `POST /api/workspaces/{id}/factory/end`: ends each factory session of the workspace,
//!   `204`. A forced archive is P1's carried archive route.
//! - `POST /api/sessions/{id}/factory/message` `{message, only_if_prompts}`: sends `message` to
//!   the session, `200 {prompts}` with its count of prompts before the send, or `409 {error,
//!   reason}` with why it was not sent, and `now`, the count, when it rose. A `failed` send may
//!   have typed its line, as a terminal error can come after the terminal took it: its answer
//!   has `prompts`, the count the send read before it typed, which a resend names as
//!   `only_if_prompts`, or `null` when it read none or did not finish, so no count can guard a
//!   resend.
//! - `POST /api/sessions/{id}/factory/turn` `{turn}`: `200 {message, question}`, the turn's
//!   final message and the question that waits, `404` while the turn is not written and the
//!   session runs, or `410` when it is not written and the session no longer runs here, so it
//!   never will be.
//! - `POST /api/terminals/{id}/tail`: the end of the terminal's output as plain text, at most
//!   [`TAIL_LIMIT`] bytes. Only a workspace's setup terminal, where a setup or a gate runs, has
//!   a tail. Any other is `404`: a session's is read through its turns.
//!
//! A message is `{line, body}`: one line under [`LINE_LIMIT`] characters with no control
//! character, and a body of at most [`BODY_LIMIT`] bytes with no NUL, or `null`. Anything else is
//! `422`, and nothing is typed.
//!
//! No answer holds a token. A token is only in a session's child's environment, and only a
//! setup terminal, which is never a session's, has a tail. A turn's message is kept with the
//! known secrets hidden. A setup or gate terminal holds no token, and its tail, like every error,
//! has the passwords of URLs hidden by [`redact`] before it is cut.
//!
//! The Factory view's routes ([`view_router`]) are the UI's, on every machine, and each answer
//! is drawn from this machine's store, so it is the same wherever it is asked:
//!
//! - `GET /api/factory`: `{settings, projects: [{id, name, factory, writer, status}]}`, the
//!   fleet's factory settings (their defaults while unset), and for each project its factory
//!   setting (off while unset) and the status believed of it ([`status::believed`]) with the
//!   machine that wrote it, `null` when none is believed.
//! - `GET /api/factory/runs/{id}`: `{run, events}`, the run's events in order, by lease
//!   generation then the writer's factory version. A run with none is `404`.
//! - `POST /api/factory/runs/{id}/stop`: asks the lease holder to stop a building run. A machine
//!   whose [`Leases`] holds the run's project under a lease it still holds
//!   ([`Leased::holding`]) records it with [`stop::request`] at that lease's generation, `200
//!   {stopped, already, message}`, and the run goes stuck on the holder's next pass; a run that
//!   is not building is `409` with the runner's words, and one with no ledger `404`. Any other
//!   machine carries it to the machine whose believed status holds the lease, and answers as it
//!   answers. A stop carried here that finds no lease held, or asked where no holder is
//!   believed, is `409` with the reason, and nothing is written.
//! - `POST /api/factory/settings` with every field of the fleet's factory settings: sent
//!   through the coordinator as every shared setting is, `200 {settings}`. `project_defaults`, `pool` and `codex` left out keep the held ones. Any other field left out or
//!   one it does not have, a value out of range (`poll_seconds` from 10 to 60), or one Claude
//!   Code would not take as one word (`model`, `effort`), is `422`.
//! - `POST /api/projects/{id}/factory` `{on, paused, logins, priority, director, machines, merge_queue, release_manager, model, effort, follows}`: the factory
//!   setting, sent through the coordinator, `200 {factory}`. `priority` is `high`, `normal` or `low`, and any other value is `422`. It, `model` and `effort` keep the stored one when left out or `null`; an empty `model` or `effort` follows the fleet's, and a refusal can name either in `field`.
//!   `follows` is any of `{login, on, priority}`: true follows the fleet's default, false keeps the project's own, and a flag left out is kept unless the edit changes that value, which turns it off. `logins`
//!   is the logins in order (duplicates, compared without case, drop all but the first; `login`,
//!   one login, is still read from older clients, and sending both is `422`); it may be left out,
//!   `null` or empty, which names none. A project that follows the default login and is turned off keeps it when `logins` is left out or `null`; an empty list clears it and stops following. Turning a project on is `422` unless
//!   its repo URL starts `https://github.com/` and names a repo: SSH and other hosts are out of
//!   scope. A login is letters, digits, `-` and `_`. Turning a project on with no login named takes the
//!   default login it follows (`docs/specs/project-defaults.md`), or else the acting coordinator's own (`foundryd github default`), and is `422`
//!   when neither names one, `503` when its secret store cannot be read. Only that machine's secret
//!   store holds it, so such a request is carried there and decided there, against its copy as the
//!   request reads it; one carried to a machine that no longer acts is `503`, never carried on. A
//!   project that is on acts as its login, so an edit that keeps it on and names none is `422` unless it sends `follows.login` true while the default login is not blank, and
//!   changes nothing: a turn-on sent again after its answer was lost gets that `422` when the first
//!   was made, which `GET /api/factory` then shows. A turn-on that took the coordinator's own default login answers
//!   it as `default_login`, hidden like any other string while the store reads and given in the clear
//!   only when the answer is `unreadable`; an edit that named logins answers none.
//!   A refusal's answer is `{error, field}`, `field` the key of the field it names: `logins` for
//!   `login` and `logins` sent together, a login that is not one (`secrets::LOGIN_RULE`), a project that is on with none
//!   named, and a turn-on with no default login to take; `on` for a turn-on of a repo
//!   that is not on GitHub over HTTPS, and for the coordinator's `409` of the factory turned off while a host run has not ended;
//!   its `409` of an edit that keeps the project on beside the host switch with logins not `host:vims.login` alone names `logins`. A body of another shape, a project not held and a `503` name none. Any other edit goes through
//!   [`Coordinator::edit`], which sends it to whichever machine acts.
//!
//!   These rules are checked when the request is read, not when the edit is numbered, which
//!   [`Coordinator::edit`] may do a little later, once the coordinator has caught up: an edit
//!   numbered in between, such as a turn-on naming a login, is not seen. Checking them as the
//!   edit is numbered is the coordinator's to do.
//!
//! - `POST /api/factory/hosts/vims` `{login, vcpu_limit}` and an optional `relay`: the
//!   fleet's `host:vims` setting, sent through the coordinator, `200 {settings}` with the
//!   settings as written, `{kind: "vims", login, vcpu_limit}`. A field left out or one
//!   it does not have, a login that is not one (`login` is [`secrets::LOGIN_RULE`]; a blank one is
//!   stored as no login) or a `vcpu_limit` under 1 is `422`. A refusal's answer, `422` or the `409`
//!   of a rule the coordinator holds, is `{error, field}`, `field` the key of the field it names
//!   (`login`, `vcpu_limit`, `relay`) when it names one; a body of another shape names none.
//! - `POST /api/projects/{id}/host` `{kind, on, paused, template, gate_template}` and an
//!   optional `login`: the project's host setting for the host `kind` (`vims`; any other is
//!   `422`), `200 {host}` with the setting as the coordinator wrote it, login included. The
//!   coordinator writes the login, so the request is carried to the acting coordinator and
//!   made there, as a turn-on of `POST /api/projects/{id}/factory` with no login is; one carried
//!   to a machine that no longer acts is `503`, never carried on. The templates are
//!   trimmed. A field left out or one it does not have is `422`, a
//!   project not held is `404`, and an edit that breaks a project rule (a blank template while
//!   on, a repo not on GitHub, logins not `host:vims.login` alone, and so on) is `409`
//!   with that rule's reason in the coordinator's words. A refusal's answer, that `409` or the
//!   `422` of a kind not known, is `{error, field}`, `field` the key of the field it names
//!   (`kind`, `on`, `paused`, `template`, `gate_template`, `login`, `factory`) when it
//!   names one, also when carried; a turn-on refused for fleet runs not ended, which only a coordinator
//!   below `OVERFLOW_SINCE` makes, adds `runs`, each `{run, step}` in issue order; no other does.
//!
//! All the edits above are values sent whole, as P1's edits are, so an edit never merges a field with a
//! copy that may be older: the last one numbered wins, as with any shared setting.
//!
//! Every answer is `503` when the secret store cannot be read, since its strings must have the
//! known secrets hidden. A write is refused so before it is made; one made before the store
//! stopped being readable is still `200`, with every string of it given as unreadable. The
//! answer to every write (the run stop, the fleet's settings, a project's factory, `host:vims`
//! and a project's host) carries `unreadable`, a boolean: `true` when its strings were given as
//! unreadable, `false` when they were hidden as the store read them.
//!
//! Every string these answers hold is passed through [`secrets::hide_known`] first, so a token
//! a writer left unhidden in a status or a run event is not shown.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use foundry_proto::factory::{
    AgentModel, CODEX_OPEN, CouncilSettleRecord, FactorySettings, FactoryStatus, HostKind,
    HostOptions, HostSettings, MergeQueue, POLL_SECONDS_MAX, POLL_SECONDS_MIN, PoolMode, Priority,
    ProjectFactory, ProjectHost, Provider, RunId, VimsOptions, VimsSettings,
};
use foundry_proto::factory::{Follows, GivenAnswer, ProjectDefaults, ResumeAsker};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::messages::{COUNCIL_SETTLE_SINCE, MERGE_QUEUE_SINCE};
use foundry_proto::settings::{
    CouncilLens, EFFORTS, Edit, KeptFactory, SettingKey, SharedSettings, Stamp, StampKey, is_effort,
};
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use super::accounts::{can_run, can_start};
use super::actions::conflict;
use super::carry::{self, Owner, Worker};
use super::council_settings::SeatsOpen;
use super::hidden::{self, Unreadable, all_unreadable, hide_strings};
use super::{
    Api, ApiError, blocking, created, director_job, edit_status, made_without_setup, no_route,
    on_store, parse_id, unprocessable, unprocessable_field, unread_body,
};
use crate::coordinator::{Coordinator, CoordinatorError, fill_unnamed};
use crate::factory::config::{self, DirectorRefusal, director_refusal};
use crate::factory::council;
use crate::factory::file_read::{Git, ReadError, file_read};
use crate::factory::fleet::{Carrier, NOT_ROUTED, NotSent, Reach, TAIL_LIMIT};
use crate::factory::github::write::create_label_if_missing;
use crate::factory::github::{FactoryIdentity, Hiding, PullSummary, Tracker, TrackerError};
use crate::factory::ledger::Ledger;
use crate::factory::ledger::events::CauseStep;
use crate::factory::ledger::steps::CouncilKind;
use crate::factory::lifecycle::State as LifecycleState;
use crate::factory::messages::{BODY_LIMIT, LINE_LIMIT, Message};
use crate::factory::pass::{BOARD_LABELS, POSTPONED, PRIORITY_HIGH};
use crate::factory::queue::entry;
use crate::factory::queue_records::{self, QueueError, QueueRecords};
use crate::factory::runs::answering;
use crate::factory::runs::feedback::{ConflictsAsk, ask_to_resolve_conflicts};
use crate::factory::runs::merging;
use crate::factory::runs::progress::{Seen, read_progress};
use crate::factory::runs::resumed::{self, Asking, NotAsked};
use crate::factory::runs::stop::{self, StopAnswer};
use crate::factory::runs::{RunError, council_stopped};
use crate::factory::vims::admission::{self, Asker, ROOM_PATH, RoomAsk};
use crate::factory::vims::relay::Relay;
use crate::factory::vims::relay::keyboard::{self, TakeOver};
use crate::factory::vims::rules;
use crate::factory::worker::{
    CouncilFindingHeld, CouncilFindingState, CouncilNoRun, CouncilReviewRead, CouncilReviewStart,
    CouncilSeatStart, DirectorRead, DirectorStart, DirectorState, FactoryFile, FileRead, Guard,
    LeaseLost, ReleaseManagerRead, ReleaseManagerStart, ReleaseManagerState, ReviewRead,
    ReviewStart, RulingRead, RulingStart, RulingState, RulingStop, RulingStopRead,
};
use crate::factory::{
    ActingCoordinator, Answering, Leased, Leases, UnmetToBeOn, github_repo, status,
};
use crate::git_auth::{GITHUB_WEB, NoToken};
use crate::lock::lock;
use crate::plain_file::{WHOLE, is_missing_or_a_link, read_plain};
use crate::secrets::{self, Secrets, redact};
use crate::sessions::FactoryResumed;
use crate::sessions::SessionError;
use crate::sessions::factory::{FactoryStart, GateStart, SendRefused};
use crate::sessions::turns::TurnText;
use crate::store::{Store, StoreError};
use crate::sync::Peers;
use crate::sync::call::{Answer, CARRIED, CallError, UNANSWERED};
use crate::workspaces::{
    BaseMergeRefused, Checkout, FactoryTag, ReviewSetup, Setup, WorkspaceError, branch_refused,
    is_commit_id,
};

/// The factory's routes, merged into [`super::router`].
pub fn router() -> Router<Api> {
    Router::new().merge(worker())
}

/// The routes a run's calls take, [`carry::WORKER_ROUTES`], answered only when carried, each by
/// [`here`].
fn worker() -> Router<Api> {
    let mut router = Router::new();
    for path in carry::WORKER_ROUTES
        .into_iter()
        .chain(carry::RELEASE_MANAGER_ROUTES)
        .chain([carry::BASE_MERGE_ROUTE])
    {
        router = router.route(path, post(serve).fallback(no_route));
    }
    router.route_layer(middleware::from_fn(only_carried))
}

/// A worker route's path whose id is no id is no route.
async fn serve(State(api): State<Api>, uri: Uri, body: Bytes) -> Response {
    match carry::worker(uri.path()) {
        Some(worker) => here(&api, worker, body).await,
        None => no_route().await,
    }
}

/// Answers the worker route `worker` with `body` on this machine: what a carried call gets, and
/// what [`call`] gives for this machine's own records.
async fn here(api: &Api, worker: Worker, body: Bytes) -> Response {
    let answered = match worker {
        Worker::Create => create(api, &body).await,
        Worker::Start(id) => start(api, id, &body, CODEX_OPEN.builds).await,
        Worker::End(id) => end(api, id).await,
        Worker::File(id) => file(api, id, &body).await,
        Worker::Review(id) => review(api, id, &body).await,
        Worker::ReviewState(id) => review_state(api, id, &body).await,
        Worker::Arbiter(id) => arbiter(api, id, &body).await,
        Worker::ArbiterState(id) => arbiter_state(api, id, &body).await,
        Worker::ArbiterStop(id) => arbiter_stop(api, id).await,
        Worker::Director(id) => director(api, id, &body).await,
        Worker::DirectorState(id) => director_state(api, id, &body).await,
        Worker::ReleaseManager(id) => release_manager(api, id, &body).await,
        Worker::ReleaseManagerState(id) => release_manager_state(api, id, &body).await,
        Worker::ReleaseManagerStop(id) => release_manager_stop(api, id).await,
        Worker::MergeBase(id) => merge_base(api, id, &body).await,
        Worker::Council(id) => council(api, id, &body).await,
        Worker::CouncilState(id) => council_state(api, id, &body).await,
        Worker::CouncilStop(id) => council_stop(api, id).await,
        Worker::Message(id) => message(api, id, &body).await,
        Worker::Turn(id) => turn(api, id, &body).await,
        Worker::Resume(id) => resume(api, id, &body, CODEX_OPEN.builds).await,
        Worker::Resumed(id) => resumed(api, id, &body).await,
        Worker::Tail(id) => tail(api, id).await,
        Worker::ThreadStart(machine) => director_job::start(api, machine, &body).await,
        Worker::ThreadSend(machine) => director_job::send(api, machine, &body).await,
        Worker::ThreadRead(machine) => director_job::read(api, machine, &body).await,
        Worker::ThreadEnd(machine) => director_job::end(api, machine, &body).await,
    };
    answered.unwrap_or_else(|error| refused(worker, error))
}

fn refused(worker: Worker, error: ApiError) -> Response {
    let (refusal, response) = error.unlogged();
    tracing::warn!(
        "worker route {worker:?} answered {}: {}",
        response.status().as_u16(),
        refusal.error.as_deref().unwrap_or_default()
    );
    response
}

/// `body` as the JSON a route takes: `422` when it is JSON of another shape, `400` when it is
/// no JSON.
fn read<T: DeserializeOwned>(body: &Bytes) -> Result<T, ApiError> {
    serde_json::from_slice(body).map_err(|e| unread_body("this route", &e))
}

/// [`read`] for a route whose answer must not quote the body: serde's text may hold a string
/// sent in a field of another type or an unknown key, which may be a token pasted in its place.
/// The status is [`read`]'s; the sentence is fixed and names the `fields` the route takes.
pub(super) fn read_fields<T: DeserializeOwned>(body: &Bytes, fields: &str) -> Result<T, ApiError> {
    read(body).map_err(|error| match error {
        ApiError::Rejected(status, _) => ApiError::Rejected(
            status,
            format!("the body must be exactly a JSON object of {fields}, each of the type it has"),
        ),
        other => other,
    })
}

/// Lets through only a request marked [`CARRIED`] that no browser sent; any other is answered
/// as no route. A carried call is made by the daemon's own HTTP client, which sends no `Origin`
/// and no `Sec-Fetch-` header; a browser sends them with every `POST`, and a page cannot remove
/// them.
async fn only_carried(request: Request, next: Next) -> Response {
    if from_peer(request.headers()) {
        next.run(request).await
    } else {
        no_route().await
    }
}

fn from_peer(headers: &HeaderMap) -> bool {
    let from_browser = headers.contains_key(header::ORIGIN)
        || headers
            .keys()
            .any(|name| name.as_str().starts_with("sec-fetch-"));
    headers.contains_key(CARRIED) && !from_browser
}

struct CarriedRoom {
    peers: Peers,
    coordinator: Arc<dyn ActingCoordinator>,
    runtime: tokio::runtime::Handle,
}

impl admission::Carry for CarriedRoom {
    fn carry(&self, body: &[u8]) -> Result<Answer, CallError> {
        self.runtime
            .block_on(ask_room(&self.peers, &*self.coordinator, body))
    }
}

pub fn room_asker(
    peers: Peers,
    coordinator: Arc<dyn ActingCoordinator>,
    runtime: tokio::runtime::Handle,
) -> Asker {
    Asker::new(Arc::new(CarriedRoom {
        peers,
        coordinator,
        runtime,
    }))
}

pub fn reach(api: &Api) -> Reach {
    Reach {
        store: api.store.clone(),
        peers: api.peers.clone(),
        workspaces: api.workspaces.clone(),
        carrier: Arc::new(api.clone()),
    }
}

impl Carrier for Api {
    fn call<'a>(
        &'a self,
        path: &'a str,
        body: &'a [u8],
    ) -> Answering<'a, Result<Answer, CallError>> {
        Box::pin(call(self, path, body))
    }
}

async fn ask_room(
    peers: &Peers,
    coordinator: &dyn ActingCoordinator,
    body: &[u8],
) -> Result<Answer, CallError> {
    let acting = coordinator.acting().await.map_err(|error| {
        CallError::Refused(format!(
            "the acting coordinator could not be read: {}",
            redact(&error.to_string())
        ))
    })?;
    if acting != peers.me() {
        return peers
            .call(acting, ROOM_PATH, Some("application/json"), body)
            .await;
    }
    let answered = room_reply(coordinator, peers.me(), body)
        .await
        .unwrap_or_else(IntoResponse::into_response);
    let status = answered.status().as_u16();
    let body = axum::body::to_bytes(answered.into_body(), usize::MAX)
        .await
        .map_err(|error| CallError::Refused(format!("the room reply was not read: {error}")))?;
    Ok(Answer { status, body })
}

async fn room_reply(
    coordinator: &dyn ActingCoordinator,
    me: MachineId,
    body: &[u8],
) -> Result<Response, ApiError> {
    if coordinator.acting().await? != me {
        return Err(ApiError::Rejected(
            StatusCode::SERVICE_UNAVAILABLE,
            "this machine no longer acts as coordinator, so it grants no room on Vims; ask again"
                .to_owned(),
        ));
    }
    let ask: RoomAsk = read_fields(&Bytes::copy_from_slice(body), "key, kind and vcpu")?;
    Ok(Json(coordinator.room_now(ask).await?).into_response())
}

async fn room(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    if !from_peer(&headers) {
        return Ok(no_route().await);
    }
    room_reply(&*view.coordinator, view.peers.me(), &body).await
}

/// A run's call to the worker route `path`, with `body` as JSON when it has one, answered by the
/// machine that owns what the path names: the machine a create names, or the owner of the
/// workspace's, the session's or the terminal's record. It is carried there over
/// [`Peers::call`](crate::sync::Peers::call), or, when that is this machine, answered here as a
/// carried call is, so a run gets the same answers and the same refusals wherever its workspace
/// is. A record that is gone is answered here, as gone. A path that is no worker route, or that
/// names something no record here names yet, as a workspace made on another machine before its
/// record arrives, is refused, and sent nowhere: a run asks again later.
pub async fn call(api: &Api, path: &str, body: &[u8]) -> Result<Answer, CallError> {
    let Some(worker) = carry::worker(path) else {
        return Err(CallError::Refused(format!(
            "{path:?} is not a worker route"
        )));
    };
    let body = Bytes::copy_from_slice(body);
    let owner = carry::worker_owner(api, worker, &body).await.map_err(|e| {
        CallError::Refused(format!(
            "the owner could not be read: {}",
            redact(&e.to_string())
        ))
    })?;
    match owner {
        Owner::Here => {
            let response = here(api, worker, body).await;
            let status = response.status().as_u16();
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap_or_default();
            Ok(Answer { status, body })
        }
        Owner::There(owner) => {
            let content_type = (!body.is_empty()).then_some("application/json");
            api.peers.call(owner, path, content_type, &body).await
        }
        Owner::Unknown => Err(CallError::Refused(format!(
            "the record of what {path} names {NOT_ROUTED}, so its owner is not known; nothing \
             was sent"
        ))),
    }
}

/// A message as a call carries it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Sent {
    pub(super) line: String,
    #[serde(default)]
    pub(super) body: Option<String>,
}

impl Sent {
    /// The message, when its line is one line and its body fits.
    pub(super) fn checked(self) -> Result<Message, ApiError> {
        let Sent { line, body } = self;
        if line.trim().is_empty()
            || line.chars().any(char::is_control)
            || line.chars().count() >= LINE_LIMIT
        {
            return Err(unprocessable(format!(
                "a message's line is one line of text under {LINE_LIMIT} characters, with no \
                 control character"
            )));
        }
        body_fits(body.as_deref())?;
        Ok(Message { line, body })
    }
}

fn body_fits(body: Option<&str>) -> Result<(), ApiError> {
    if body.is_some_and(|body| body.len() > BODY_LIMIT || body.contains('\0')) {
        return Err(unprocessable(format!(
            "a message's body is at most {BODY_LIMIT} bytes, with no NUL"
        )));
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    /// The machine to make it on, which a call carried here names as this one.
    machine: MachineId,
    project: ProjectId,
    name: String,
    checkout: Checkout,
    setup: Setup,
    #[serde(default)]
    tag: Option<FactoryTag>,
    #[serde(default)]
    login: Option<String>,
}

async fn create(api: &Api, body: &Bytes) -> Result<Response, ApiError> {
    let create: Create = read(body)?;
    if create.machine != api.peers.me() {
        return Ok(carry::misdirected(create.machine));
    }
    let made = api
        .workspaces
        .create_as(
            create.project,
            &create.name,
            create.checkout,
            create.setup,
            create.tag,
            create.login,
        )
        .await;
    match made {
        Ok(id) => Ok(created(id)),
        Err(e) => {
            let (workspace, message) = made_without_setup(e)?;
            Ok((
                StatusCode::CREATED,
                Json(serde_json::json!({ "id": workspace.to_string(), "error": message })),
            )
                .into_response())
        }
    }
}

/// A word Claude Code takes as an option's value: not blank, no white space or control
/// character, and not starting with `-`, so it is never read as an option of its own.
pub(super) fn one_word(what: &str, text: &str) -> Result<(), ApiError> {
    if text.is_empty()
        || text.starts_with('-')
        || text.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(unprocessable(one_word_rule(what)));
    }
    Ok(())
}

pub(super) fn one_word_rule(what: &str) -> String {
    format!("{what} is one word that does not start with \"-\"")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    project: ProjectId,
    #[serde(default)]
    login: Option<String>,
    model: String,
    effort: String,
    message: Sent,
    #[serde(default)]
    run: Option<RunId>,
    #[serde(default)]
    provider: Provider,
    #[serde(default)]
    comment: Option<u64>,
    #[serde(default)]
    suite_elsewhere: bool,
}

impl Start {
    fn begun(self) -> Result<(Message, Begin), ApiError> {
        let first = self.message.checked()?;
        let begin = match self.login {
            Some(login) => Begin::Login(FactoryStart {
                project: self.project,
                login,
                model: self.model,
                effort: self.effort,
                run: self.run,
                suite_elsewhere: self.suite_elsewhere,
                provider: self.provider,
            }),
            None => Begin::Gate(GateStart {
                project: self.project,
                model: self.model,
                effort: self.effort,
            }),
        };
        Ok((first, begin))
    }

    fn taken_up(self) -> Result<(Message, RunId, FactoryStart), ApiError> {
        let first = self.message.checked()?;
        let (Some(login), Some(run)) = (self.login, self.run) else {
            return Err(ApiError::Rejected(
                StatusCode::BAD_REQUEST,
                "a resume names its login and the run it becomes".to_owned(),
            ));
        };
        let factory = FactoryStart {
            project: self.project,
            login,
            model: self.model,
            effort: self.effort,
            run: Some(run.clone()),
            suite_elsewhere: self.suite_elsewhere,
            provider: self.provider,
        };
        Ok((first, run, factory))
    }
}

fn read_start(body: &Bytes, codex_open: bool) -> Result<Start, ApiError> {
    let start: Start = read(body)?;
    can_run(start.provider, codex_open)?;
    one_word("a model", &start.model)?;
    one_word("an effort", &start.effort)?;
    Ok(start)
}

async fn resume(
    api: &Api,
    id: SessionId,
    body: &Bytes,
    codex_open: bool,
) -> Result<Response, ApiError> {
    let start = read_start(body, codex_open)?;
    let comment = start.comment;
    let (first, run, factory) = start.taken_up()?;
    let (sessions, workspaces) = (api.sessions.clone(), api.workspaces.clone());
    let resumed = tokio::spawn(async move {
        let starting = sessions.clone();
        let restoring = workspaces.clone();
        sessions
            .resume_factory(
                id,
                run,
                move |workspace, folder| async move {
                    Ok::<_, ApiError>(restoring.restore(workspace, folder).await?.ready())
                },
                move |resume| async move {
                    workspaces
                        .start_in(resume.workspace, move |worktree| async move {
                            can_run(resume.provider, codex_open)?;
                            agent_ready(&starting, resume.provider).await?;
                            starting
                                .start_factory_resumed(&worktree, &resume, factory, first, comment)
                                .await
                                .map_err(start_refused)
                        })
                        .await
                },
            )
            .await
    })
    .await
    .map_err(SessionError::from)??;
    resume_answer(id, resumed)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AskedRun {
    run: RunId,
}

async fn resumed(api: &Api, id: SessionId, body: &Bytes) -> Result<Response, ApiError> {
    let AskedRun { run } = read(body)?;
    let sessions = api.sessions.clone();
    let answer = tokio::spawn(async move { sessions.factory_resumed(id, run).await })
        .await
        .map_err(SessionError::from)??;
    match answer {
        Some(started) => resume_answer(id, started),
        None => Ok(Json(serde_json::json!({ "started": false })).into_response()),
    }
}

fn resume_answer(id: SessionId, resumed: FactoryResumed) -> Result<Response, ApiError> {
    match resumed {
        FactoryResumed::Started {
            session,
            terminal,
            comment,
        } => {
            let mut answer = serde_json::json!({
                "session": session.to_string(),
                "terminal": terminal.to_string(),
            });
            if let Some(comment) = comment {
                answer["comment"] = comment.into();
            }
            Ok(Json(answer).into_response())
        }
        FactoryResumed::Unknown => Err(ApiError::NotFound(format!(
            "no resumable factory session {id} on this machine"
        ))),
        FactoryResumed::Gone => Err(ApiError::Rejected(
            StatusCode::GONE,
            "The conversation is gone".into(),
        )),
        FactoryResumed::Unrestored(reason) => Err(conflict(redact(&reason))),
        FactoryResumed::NotTakenUp(reason) => Ok(ask_again(&reason)),
    }
}

async fn agent_ready(
    sessions: &crate::sessions::Sessions,
    provider: Provider,
) -> Result<(), ApiError> {
    if provider != Provider::Codex {
        return Ok(());
    }
    sessions.codex_factory_ready().await.map_err(start_refused)
}

async fn start(
    api: &Api,
    id: WorkspaceId,
    body: &Bytes,
    codex_open: bool,
) -> Result<Response, ApiError> {
    let start = read_start(body, codex_open)?;
    let project = start.project;
    let (first, factory) = start.begun()?;
    let (sessions, store, me) = (api.sessions.clone(), api.store.clone(), api.peers.me());
    let arbiters = api.arbiters.clone();
    // The workspace's lifecycle lock is held from the look to the start, so two starts of one
    // workspace never both find none running.
    let started = api
        .workspaces
        .start_in(id, move |worktree| async move {
            if arbiters.busy(id) {
                return Err(conflict("a ruling runs in this workspace".to_owned()));
            }
            // Only the project's factory sessions that run here are read, each by its id, and
            // the one with the lowest version answers.
            let running = sessions.factory_sessions_but_seats(project);
            let found = on_store(&store, move |store| {
                let mut found: Option<(u64, SessionId)> = None;
                for session in running {
                    let Some(record) = store.session(session)? else {
                        continue;
                    };
                    if record.runs_in(me, id)
                        && found.is_none_or(|(version, _)| record.version < version)
                    {
                        found = Some((record.version, record.body.id));
                    }
                }
                Ok(found.map(|(_, session)| session))
            })
            .await?;
            if let Some(session) = found {
                let gated = sessions.is_gate_session(session);
                if gated != matches!(factory, Begin::Gate(_)) {
                    return Err(conflict(
                        "a factory session of another kind already runs in this workspace"
                            .to_owned(),
                    ));
                }
                return Ok(Started::Running(session));
            }
            match factory {
                Begin::Login(factory) => {
                    agent_ready(&sessions, factory.provider).await?;
                    sessions.start_factory(id, &worktree, factory, first).await
                }
                Begin::Gate(gate) => {
                    sessions
                        .start_gate_session(id, &worktree, gate, first)
                        .await
                }
            }
            .map(Started::New)
            .map_err(start_refused)
        })
        .await?;
    Ok(match started {
        Started::New(session) => created(session),
        Started::Running(session) => {
            Json(serde_json::json!({ "id": session.to_string() })).into_response()
        }
    })
}

enum Begin {
    Login(FactoryStart),
    Gate(GateStart),
}

/// What a factory start did.
enum Started {
    New(SessionId),
    /// A factory session of the project already ran in the workspace.
    Running(SessionId),
}

/// Why a factory start failed, as the caller is told it.
pub(super) fn start_refused(e: SessionError) -> ApiError {
    let status = match &e {
        SessionError::NoToken(NoToken::Unset { .. }) | SessionError::BodyWithoutPath => {
            StatusCode::UNPROCESSABLE_ENTITY
        }
        SessionError::Ended => StatusCode::CONFLICT,
        _ => return e.into(),
    };
    ApiError::Rejected(status, e.to_string())
}

async fn end(api: &Api, id: WorkspaceId) -> Result<Response, ApiError> {
    owned_here(api, id).await?;
    api.stop_jobs(id);
    api.sessions.end_factory(id).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewAsk {
    project: ProjectId,
    model: String,
    effort: String,
    review: ReviewSetup,
}

async fn review(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let ask: ReviewAsk = read_fields(body, "project, model, effort and review")?;
    one_word("a model", &ask.model)?;
    one_word("an effort", &ask.effort)?;
    if ask.review.token.is_empty() {
        return Err(unprocessable(
            "the review came with no GitHub token".to_owned(),
        ));
    }
    if !is_commit_id(&ask.review.head) {
        return Err(unprocessable("review.head is not a commit sha".to_owned()));
    }
    owned_here(api, id).await?;
    if api.rounds.has(id, &ask.review.head, ask.review.k) {
        return Ok(StatusCode::ACCEPTED.into_response());
    }
    api.rounds.stop(id);
    api.arbiters.stop(id);
    api.sessions.end_factory(id).await?;
    api.workspaces
        .start_in(id, move |worktree| async move {
            for stale in [
                crate::workspaces::REVIEW_RESULT,
                crate::workspaces::REVIEW_REVIEWED,
            ] {
                if let Err(error) =
                    crate::removal::gone(tokio::fs::remove_file(worktree.join(stale)).await)
                {
                    return Err(ApiError::Rejected(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("{stale} cannot be removed: {error}"),
                    ));
                }
            }
            Ok(())
        })
        .await?;
    api.rounds.begin(
        id,
        ReviewStart {
            project: ask.project,
            model: ask.model,
            effort: ask.effort,
            review: ask.review,
        },
    );
    Ok(StatusCode::ACCEPTED.into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewStateAsk {
    commit: String,
}

async fn review_state(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let ask: ReviewStateAsk = read_fields(body, "commit")?;
    if !is_commit_id(&ask.commit) {
        return Err(unprocessable("commit is not a commit sha".to_owned()));
    }
    let mut read = api.rounds.read(id, &ask.commit);
    if !api.rounds.holds(id, &ask.commit) && posted(api, id, ask.commit).await? {
        read = ReviewRead::from(crate::factory::worker::ReviewState::Done);
    }
    Ok(Json(read).into_response())
}

const RULING_FIELDS: &str = "project, effort, token, login, repo, pull_request, issue_body, \
     title, pull_request_body, findings, message, base, head, run and unseen_commits";

async fn arbiter(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let ask: RulingStart = read_fields(body, RULING_FIELDS)?;
    one_word("an effort", &ask.effort)?;
    if !is_commit_id(&ask.head) {
        return Err(unprocessable("head is not a commit sha".to_owned()));
    }
    if !is_commit_id(&ask.base) {
        return Err(unprocessable("base is not a commit sha".to_owned()));
    }
    if super::arbiter::run_name(&ask.repo, &ask.run).is_none() {
        return Err(unprocessable(
            "run is not an arbiter run of the repo, such as 9-1-a1".to_owned(),
        ));
    }
    if super::arbiter::disputed_ids(&ask.findings).is_none() {
        return Err(unprocessable(
            "findings is not one or more finding lines".to_owned(),
        ));
    }
    owned_here(api, id).await?;
    if api.arbiters.has(id, &ask.run, &ask.head) {
        return Ok(StatusCode::ACCEPTED.into_response());
    }
    api.arbiters.stop(id);
    api.rounds.stop(id);
    api.sessions.end_factory(id).await?;
    if !api.arbiters.begin(id, ask) {
        return Err(conflict(crate::factory::arbiter::RULING_STOPPED.to_owned()));
    }
    Ok(StatusCode::ACCEPTED.into_response())
}

async fn arbiter_state(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let ask: ReviewStateAsk = read_fields(body, "commit")?;
    if !is_commit_id(&ask.commit) {
        return Err(unprocessable("commit is not a commit sha".to_owned()));
    }
    let running = api.arbiters.running(id, &ask.commit);
    let found = result_in_worktree(api, id, FactoryFile::ArbiterResult, &ask.commit).await?;
    let mut read = RulingRead::from(if running {
        RulingState::Running
    } else {
        RulingState::Lost
    });
    if let Some(found) = found {
        read.head = found.head;
        read.status = found.status;
        if !running
            && let Some(text) = found
                .text
                .filter(|text| super::session_job::names_head(text, &ask.commit))
        {
            let (text, transcript) = super::arbiter::without_transcript(&text);
            read.state = RulingState::Done;
            read.result = Some(text);
            read.transcript = transcript;
        }
    }
    hidden_state(api, read, "the ruling").await
}

async fn arbiter_stop(api: &Api, id: WorkspaceId) -> Result<Response, ApiError> {
    owned_here(api, id).await?;
    let stop = api.arbiters.stop_ruling(id);
    if stop == RulingStop::BeforePost {
        api.sessions.end_factory(id).await?;
    }
    Ok(Json(RulingStopRead { stop }).into_response())
}

const DIRECTOR_FIELDS: &str = "run, project, effort, head and request";

async fn director(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let ask: DirectorStart = read_fields(body, DIRECTOR_FIELDS)?;
    one_word("an effort", &ask.effort)?;
    if !is_commit_id(&ask.head) {
        return Err(unprocessable("head is not a commit sha".to_owned()));
    }
    if !super::director::director_run(&ask.run) {
        return Err(unprocessable(
            "run is not a director run, such as 9-1-d1".to_owned(),
        ));
    }
    owned_here(api, id).await?;
    if !api.directors.has(id, &ask.run, &ask.head) {
        api.directors.begin(id, ask);
    }
    Ok(StatusCode::ACCEPTED.into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DirectorStateAsk {
    run: String,
    commit: String,
}

async fn director_state(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let ask: DirectorStateAsk = read_fields(body, "run and commit")?;
    if !is_commit_id(&ask.commit) {
        return Err(unprocessable("commit is not a commit sha".to_owned()));
    }
    if !super::director::director_run(&ask.run) {
        return Err(unprocessable(
            "run is not a director run, such as 9-1-d1".to_owned(),
        ));
    }
    let running = api.directors.running(id, &ask.run, &ask.commit);
    let found = result_in_worktree(api, id, FactoryFile::DirectorResult, &ask.commit).await?;
    let mut read = DirectorRead::from(if running {
        DirectorState::Running
    } else {
        DirectorState::Lost
    });
    if let Some(found) = found {
        read.head = found.head;
        read.status = found.status;
        if !running
            && let Some(result) = found
                .text
                .and_then(|text| super::director::read_result(&text, &ask.run, &ask.commit))
        {
            read.state = DirectorState::Done { result };
        }
    }
    hidden_state(api, read, "the director").await
}

const RELEASE_MANAGER_FIELDS: &str = "project, effort, head, waiting and testing";

async fn release_manager(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let ask: ReleaseManagerStart = read_fields(body, RELEASE_MANAGER_FIELDS)?;
    one_word("an effort", &ask.effort)?;
    if !is_commit_id(&ask.head) {
        return Err(unprocessable("head is not a commit sha".to_owned()));
    }
    if ask.waiting.is_empty() {
        return Err(unprocessable("no pull request is waiting".to_owned()));
    }
    owned_here(api, id).await?;
    if !api.release_managers.has(id, &ask.head) {
        api.release_managers.begin(id, ask);
    }
    Ok(StatusCode::ACCEPTED.into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BaseMergeAsk {
    base: String,
}

async fn merge_base(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let ask: BaseMergeAsk = read_fields(body, "base")?;
    if branch_refused(&ask.base) {
        return Err(unprocessable("base is not a branch name".to_owned()));
    }
    owned_here(api, id).await?;
    match api.workspaces.merge_base(id, &ask.base).await {
        Ok(merged) => hidden_state(api, merged, "the base merge").await,
        Err(refused) => base_merge_refused(refused),
    }
}

fn base_merge_refused(refused: BaseMergeRefused) -> Result<Response, ApiError> {
    match refused {
        BaseMergeRefused::Again(reason) => Ok(ask_again(&reason)),
        BaseMergeRefused::Failed(reason) => Err(conflict(reason)),
    }
}

fn ask_again(reason: &str) -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(serde_json::json!({ "error": redact(reason), "reason": UNANSWERED })),
    )
        .into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleaseManagerStateAsk {
    commit: String,
}

async fn release_manager_state(
    api: &Api,
    id: WorkspaceId,
    body: &Bytes,
) -> Result<Response, ApiError> {
    let ask: ReleaseManagerStateAsk = read_fields(body, "commit")?;
    if !is_commit_id(&ask.commit) {
        return Err(unprocessable("commit is not a commit sha".to_owned()));
    }
    let running = api.release_managers.running(id, &ask.commit);
    let found = result_in_worktree(api, id, FactoryFile::ReleaseManagerResult, &ask.commit).await?;
    let mut read = ReleaseManagerRead::from(if running {
        ReleaseManagerState::Running
    } else {
        ReleaseManagerState::Lost
    });
    if let Some(found) = found {
        read.head = found.head;
        read.status = found.status;
        if !running
            && let Some(result) = found
                .text
                .and_then(|text| super::release_manager::read_result(&text, &ask.commit))
        {
            read.state = ReleaseManagerState::Done { result };
        }
    }
    hidden_state(api, read, "the release manager").await
}

async fn release_manager_stop(api: &Api, id: WorkspaceId) -> Result<Response, ApiError> {
    owned_here(api, id).await?;
    api.release_managers.stop(id);
    api.sessions.end_factory(id).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

const COUNCIL_FIELDS: &str = "project, repo, pull_request, run, review, base, head, \
     issue_body, title, pull_request_body, findings, closed, next_free and seats";

async fn owned_here(api: &Api, id: WorkspaceId) -> Result<(), ApiError> {
    let me = api.peers.me();
    let owned = on_store(&api.store, move |store| store.workspace(id))
        .await?
        .is_some_and(|record| record.owner == me);
    if !owned {
        return Err(ApiError::NotFound(format!("no workspace {id} here")));
    }
    Ok(())
}

fn check_seat(seat: &CouncilSeatStart, open: SeatsOpen) -> Result<(), ApiError> {
    if seat.lens == CouncilLens::Unknown {
        return Err(unprocessable(
            "a council seat names a lens this build does not know".to_owned(),
        ));
    }
    if let Some(why) = open.shut(seat.provider) {
        return Err(unprocessable(why.to_owned()));
    }
    can_start(seat.provider, open.codex, open.antigravity, open.grok)?;
    one_word("a model", &seat.model)?;
    if seat.provider == Provider::Antigravity && seat.effort.is_empty() {
        return Ok(());
    }
    one_word("an effort", &seat.effort)
}

async fn council(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let ask: CouncilReviewStart = read_fields(body, COUNCIL_FIELDS)?;
    if !is_commit_id(&ask.head) {
        return Err(unprocessable("head is not a commit sha".to_owned()));
    }
    if !is_commit_id(&ask.base) {
        return Err(unprocessable("base is not a commit sha".to_owned()));
    }
    if super::council_review::run_name(&ask.repo, &ask.run).is_none() {
        return Err(unprocessable(
            "run is not a review run of the repo, such as 9-1-a1".to_owned(),
        ));
    }
    if ask.seats.is_empty() {
        return Err(unprocessable("seats holds no seat".to_owned()));
    }
    for seat in &ask.seats {
        check_seat(seat, SeatsOpen::BUILT)?;
    }
    if ask.next_free == 0 {
        return Err(unprocessable("next_free is not above 0".to_owned()));
    }
    owned_here(api, id).await?;
    if !api.councils.has(id, &ask.run, &ask.head) {
        api.councils.begin(id, ask);
    }
    Ok(StatusCode::ACCEPTED.into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CouncilStateAsk {
    run: String,
    commit: String,
}

async fn council_state(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let ask: CouncilStateAsk = read_fields(body, "run and commit")?;
    one_word("a run", &ask.run)?;
    if !is_commit_id(&ask.commit) {
        return Err(unprocessable("commit is not a commit sha".to_owned()));
    }
    owned_here(api, id).await?;
    let read = if api.councils.running(id, &ask.run, &ask.commit) {
        CouncilReviewRead::Running
    } else if let Some(read) = api.councils.remembered(id, &ask.run, &ask.commit) {
        read
    } else {
        let file = FactoryFile::CouncilResult;
        let found = result_in_worktree(api, id, file, &ask.commit)
            .await?
            .unwrap_or_default();
        if found.too_large.iter().any(|path| path == file.path()) {
            result_too_large()
        } else {
            found
                .text
                .and_then(|text| super::council_review::read_result(&text, &ask.run, &ask.commit))
                .unwrap_or(CouncilReviewRead::Lost)
        }
    };
    hidden_state(api, carried_whole(read.redacted()), "the council review").await
}

fn result_too_large() -> CouncilReviewRead {
    CouncilReviewRead::CouldNotRun {
        kind: CouncilNoRun::Unprepared,
        reason: "the council's result is too large to read back".to_owned(),
        turn: None,
    }
}

fn carried_whole(read: CouncilReviewRead) -> CouncilReviewRead {
    let size = serde_json::to_vec(&read).map_or(usize::MAX, |bytes| bytes.len());
    if size > super::carry::CARRIED_FILE {
        return result_too_large();
    }
    read
}

async fn council_stop(api: &Api, id: WorkspaceId) -> Result<Response, ApiError> {
    owned_here(api, id).await?;
    api.councils.stop(id);
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn result_in_worktree(
    api: &Api,
    id: WorkspaceId,
    file: FactoryFile,
    commit: &str,
) -> Result<Option<FileRead>, ApiError> {
    let commit = commit.to_owned();
    let found = api
        .workspaces
        .start_in(id, move |worktree| async move {
            Ok::<_, ApiError>(file_read(&Git::new(), &worktree, file, &commit, usize::MAX).await)
        })
        .await;
    match found {
        Ok(Ok(found)) => Ok(Some(found)),
        Ok(Err(ReadError::BadCommit)) | Err(ApiError::Workspace(WorkspaceError::Unknown(_))) => {
            Ok(None)
        }
        Ok(Err(ReadError::Failed(why))) => Err(ApiError::Rejected(
            StatusCode::SERVICE_UNAVAILABLE,
            why.to_owned(),
        )),
        Err(error) => Err(error),
    }
}

async fn hidden_state(api: &Api, read: impl Serialize, whose: &str) -> Result<Response, ApiError> {
    let value = serde_json::to_value(read).map_err(|e| {
        ApiError::Rejected(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("{whose}'s state could not be answered: {e}"),
        )
    })?;
    let secrets = api.secrets.clone();
    let value = blocking(move || hidden_files(value, secrets.as_deref())).await??;
    Ok(Json(value).into_response())
}

async fn posted(api: &Api, id: WorkspaceId, commit: String) -> Result<bool, ApiError> {
    api.workspaces
        .start_in(id, move |worktree| async move {
            let path = crate::workspaces::REVIEW_RESULT;
            match read_plain(&worktree, path, WHOLE).await {
                Ok(plain) => Ok(crate::factory::review::parse(&plain.head)
                    .is_some_and(|file| file.commit.eq_ignore_ascii_case(&commit))),
                Err(error) if is_missing_or_a_link(&error) => Ok(false),
                Err(error) => Err(ApiError::Rejected(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("{path} cannot be read: {error}"),
                )),
            }
        })
        .await
        .or_else(|error| match error {
            ApiError::Workspace(WorkspaceError::Unknown(_)) => Ok(false),
            error => Err(error),
        })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileAsk {
    path: String,
    commit: String,
}

fn factory_file_named(path: &str) -> Option<FactoryFile> {
    [FactoryFile::AcReceipt, FactoryFile::ReviewResult]
        .into_iter()
        .find(|file| file.path() == path)
}

async fn file(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let ask: FileAsk = read(body)?;
    let Some(file) = factory_file_named(&ask.path) else {
        return Err(ApiError::Rejected(
            StatusCode::UNPROCESSABLE_ENTITY,
            "path is not a factory file this route reads".to_owned(),
        ));
    };
    if !is_commit_id(&ask.commit) {
        return Err(ApiError::Rejected(
            StatusCode::UNPROCESSABLE_ENTITY,
            "commit is not a commit sha".to_owned(),
        ));
    }
    owned_here(api, id).await?;
    let commit = ask.commit;
    let found = api
        .workspaces
        .start_in(id, move |worktree| async move {
            Ok::<_, ApiError>(
                file_read(
                    &Git::new(),
                    &worktree,
                    file,
                    &commit,
                    super::carry::CARRIED_FILE,
                )
                .await,
            )
        })
        .await?
        .map_err(|e| match e {
            ReadError::BadCommit => ApiError::Rejected(
                StatusCode::UNPROCESSABLE_ENTITY,
                "commit is not a commit of this workspace".to_owned(),
            ),
            ReadError::Failed(why) => {
                ApiError::Rejected(StatusCode::SERVICE_UNAVAILABLE, why.to_owned())
            }
        })?;
    let value = serde_json::to_value(found).map_err(|e| {
        ApiError::Rejected(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("the file read could not be answered: {e}"),
        )
    })?;
    let secrets = api.secrets.clone();
    let value = blocking(move || hidden_files(value, secrets.as_deref())).await??;
    Ok(Json(value).into_response())
}

fn hidden_files(mut value: Value, secrets: Option<&dyn Secrets>) -> Result<Value, ApiError> {
    secrets
        .ok_or(Unreadable)
        .and_then(hidden::hider)
        .and_then(|hider| hide_answer(&mut value, &|text| hider.hide(text)))
        .map(|()| value)
        .map_err(|Unreadable| hidden::not_shown("answer"))
}

fn hide_answer(value: &mut Value, hide: &dyn Fn(&str) -> String) -> Result<(), Unreadable> {
    let keys: Vec<String> = value
        .get("texts")
        .and_then(Value::as_object)
        .map(|texts| texts.keys().cloned().collect())
        .unwrap_or_default();
    let mut shown = Value::Array(keys.iter().cloned().map(Value::String).collect());
    hide_strings(&mut shown, hide)?;
    if let Some(texts) = value.get_mut("texts").and_then(Value::as_object_mut) {
        for (key, hidden) in keys.iter().zip(shown.as_array().into_iter().flatten()) {
            if hidden.as_str() != Some(key.as_str()) {
                texts.remove(key);
            }
        }
    }
    hide_strings(value, hide)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sending {
    message: Sent,
    #[serde(default)]
    only_if_prompts: Option<u64>,
}

async fn message(api: &Api, id: SessionId, body: &Bytes) -> Result<Response, ApiError> {
    let send: Sending = read(body)?;
    let message = send.message.checked()?;
    match api
        .sessions
        .send_factory(id, message, send.only_if_prompts)
        .await
    {
        Ok(prompts) => Ok(Json(serde_json::json!({ "prompts": prompts })).into_response()),
        Err(refused) => Ok(not_sent(&refused)),
    }
}

/// `409` with why the message was not sent: the reason as text, as a word the caller can
/// match, the count of prompts when it rose, and, for `failed`, whose line may have been
/// typed, the count the send read before it typed (`null` when it read none or did not
/// finish), which a resend names as `only_if_prompts`.
fn not_sent(refused: &SendRefused) -> Response {
    let answer = NotSent::from(refused);
    if matches!(
        refused,
        SendRefused::SecretsUnreadable | SendRefused::Failed { .. }
    ) {
        tracing::warn!(
            "api: a factory message was refused or failed: {}",
            answer.error
        );
    }
    (StatusCode::CONFLICT, Json(answer)).into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Turn {
    turn: u64,
}

fn turn_answer(text: TurnText) -> serde_json::Value {
    let mut answer = serde_json::json!({ "message": text.message, "question": text.question });
    if let Some(api_error) = text.api_error {
        answer["api_error"] = api_error.into();
    }
    answer
}

async fn turn(api: &Api, id: SessionId, body: &Bytes) -> Result<Response, ApiError> {
    let asked: Turn = read(body)?;
    let answer = |text: TurnText| Json(turn_answer(text)).into_response();
    if let Some(text) = api.sessions.turn_text(id, asked.turn).await {
        return Ok(answer(text));
    }
    let me = api.peers.me();
    let runs = on_store(&api.store, move |store| store.session(id))
        .await?
        .is_some_and(|record| record.runs_on(me));
    if runs {
        return Ok(ApiError::NotFound(format!(
            "turn {} of factory session {id} is not written yet",
            asked.turn
        ))
        .into_response());
    }
    // The session may have written the turn just before it ended.
    if let Some(text) = api.sessions.turn_text(id, asked.turn).await {
        return Ok(answer(text));
    }
    Err(ApiError::Rejected(
        StatusCode::GONE,
        format!(
            "factory session {id} does not run here, so its turn {} will not be written",
            asked.turn
        ),
    ))
}

/// Only a terminal this machine owns that its workspace's record names as its setup has a tail.
/// The setup terminal is named only once it has started, and a session's terminal never is, so
/// a session's terminal has no tail even before its session's record is written.
async fn tail(api: &Api, id: TerminalId) -> Result<Response, ApiError> {
    let me = api.peers.me();
    let a_setup = on_store(&api.store, move |store| {
        let Some(terminal) = store.terminal(id)?.filter(|record| record.owner == me) else {
            return Ok(false);
        };
        Ok(store
            .workspace(terminal.body.workspace)?
            .is_some_and(|workspace| workspace.owner == me && workspace.body.setup == Some(id)))
    })
    .await?;
    if !a_setup {
        return Err(ApiError::NotFound(format!(
            "terminal {id} is no workspace's setup here: only a setup's tail is read, and a \
             session is read through its turns"
        )));
    }
    let fetched = api.terminals.tail(id, 2 * TAIL_LIMIT).await?;
    let text = shown_tail(&fetched);
    Ok((
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        text,
    )
        .into_response())
}

/// The tail answered of `fetched`, a terminal's last `2 * TAIL_LIMIT` bytes at most: the
/// passwords of URLs hidden, then cut to its last [`TAIL_LIMIT`] bytes. Hiding before the cut
/// sees each URL whole unless its `://` is more than [`TAIL_LIMIT`] bytes before its password.
/// Hiding can also lengthen the text, as `a@` becomes `***@`.
fn shown_tail(fetched: &str) -> String {
    crate::tail::tail_bytes(&redact(fetched), TAIL_LIMIT).to_owned()
}

/// What the Factory view's routes act on: this machine's store and peers, the coordinator that
/// sends each settings edit, the secret store that holds the default login and the secrets to
/// hide, and the leases of the projects this machine runs.
#[derive(Clone)]
pub struct View {
    pub store: Arc<Mutex<Store>>,
    pub peers: Peers,
    pub coordinator: Arc<Coordinator>,
    pub secrets: Arc<dyn Secrets>,
    pub leases: Arc<Leases>,
    pub relay: Option<Arc<Relay>>,
    pub github: Option<Github>,
    pub bot: Option<BotOf>,
    pub answering: Option<Arc<answering::Answering>>,
}

pub type BotOf = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

pub type Github = Arc<dyn Fn(&str, &[String]) -> Option<Arc<dyn Tracker>> + Send + Sync>;

/// The Factory view's routes. The caller guards them as it guards the rest of the API.
pub fn view_router(view: View) -> Router {
    Router::new()
        .route("/api/factory", get(overview))
        .route("/api/factory/runs/{id}", get(run_events))
        .route("/api/factory/runs/{id}/stop", post(stop_run))
        .route("/api/factory/runs/{id}/resume", post(resume_run))
        .route("/api/factory/runs/{id}/findings", get(run_findings))
        .route("/api/factory/runs/{id}/settle", post(settle_run))
        .route("/api/factory/runs/{id}/decision", post(open_decision))
        .route("/api/factory/runs/{id}/answer", post(answer_run))
        .route("/api/factory/runs/{id}/merge", post(merge_run))
        .route("/api/factory/runs/{id}/pull", post(pull_run))
        .route(
            "/api/factory/runs/{id}/resolve-conflicts",
            post(resolve_conflicts_run),
        )
        .route("/api/factory/runs/{id}/queue", post(queue_run))
        .route("/api/sessions/{id}/take-over", post(take_over_session))
        .route("/api/sessions/{id}/hand-back", post(hand_back_session))
        .route("/api/factory/settings", post(fleet_settings))
        .route("/api/projects/{id}/factory", post(project_factory))
        .route("/api/projects/{id}/merge-queue", get(merge_queue))
        .route(
            "/api/projects/{id}/issues/{issue}/labels",
            post(issue_labels),
        )
        .route(
            "/api/projects/{id}/merge-queue/try-again",
            post(queue_try_again),
        )
        .route("/api/factory/hosts/vims", post(vims_settings))
        .route("/api/projects/{id}/host", post(project_host))
        .route(ROOM_PATH, post(room))
        .with_state(Arc::new(view))
}

/// The status believed of each project of `settings`, with the machine that wrote it, read from
/// `store`, with `online` the machines heard from: see [`status::believed`]. A project none is
/// believed of is left out.
pub(crate) fn believed_statuses(
    store: &Store,
    settings: &SharedSettings,
    online: &BTreeSet<MachineId>,
) -> Result<BTreeMap<ProjectId, (MachineId, FactoryStatus)>, StoreError> {
    let acting = crate::coordinator::acting(&settings.priority, online);
    let mut believed = BTreeMap::new();
    for project in &settings.projects {
        let statuses = store.statuses(project.id)?;
        if let Some((writer, status)) = status::believed(&statuses, online, acting) {
            believed.insert(project.id, (writer, status.clone()));
        }
    }
    Ok(believed)
}

impl View {
    /// `value` with every string in it hidden as [`secrets::hide_known`] hides it, or `503`
    /// when the secret store cannot be read, so nothing of it is shown.
    async fn hidden(&self, value: Value) -> Result<Value, ApiError> {
        hidden::shown(self.secrets.clone(), value).await
    }

    /// `value` hidden, as a `200` JSON answer.
    async fn answer(&self, value: Value) -> Result<Response, ApiError> {
        Ok(Json(self.hidden(value).await?).into_response())
    }

    /// `503`, before anything is written, when the secret store cannot be read: the answer to
    /// a write must have the known secrets hidden, and a `503` on a write route then always
    /// means nothing was done.
    async fn readable(&self) -> Result<(), ApiError> {
        let probe = "the secret store is read";
        self.hidden_text(probe.to_owned()).await.map(|_| ())
    }

    async fn hidden_text(&self, text: String) -> Result<String, ApiError> {
        let hidden = self.hide(text.clone()).await;
        secrets::if_read(&text, hidden).ok_or_else(|| {
            ApiError::Rejected(
                StatusCode::SERVICE_UNAVAILABLE,
                "the secret store could not be read, so nothing was done: the answer must have \
                 the known secrets hidden"
                    .to_owned(),
            )
        })
    }

    /// The answer to a write that was made, as a value: `value` hidden with `"unreadable":
    /// false`, or, should the secret store stop being readable since [`View::readable`], with
    /// every string of it given as [`HIDDEN_UNREADABLE`](secrets::HIDDEN_UNREADABLE) and
    /// `"unreadable": true`, so it is never answered as not made.
    async fn made(&self, value: Value) -> Value {
        let (answer, unreadable) = self.shown(value).await;
        if !answer.is_object() {
            return answer;
        }
        serde_json::json!(Written {
            value: answer,
            unreadable,
        })
    }

    async fn shown(&self, value: Value) -> (Value, bool) {
        let unread = value.clone();
        match self.hidden(value).await {
            Ok(hidden) => (hidden, false),
            Err(_) => (all_unreadable(unread), true),
        }
    }

    /// The `200` answer to a write that was made, as [`View::made`] gives it.
    async fn answer_made(&self, value: Value) -> Result<Response, ApiError> {
        Ok(Json(self.made(value).await).into_response())
    }

    /// `text` with the known secrets hidden.
    async fn hide(&self, text: String) -> String {
        let secrets = self.secrets.clone();
        blocking(move || secrets::hide_known(&text, &*secrets))
            .await
            .unwrap_or_else(|_| secrets::HIDDEN_UNREADABLE.to_owned())
    }

    fn ledger_hide(&self) -> crate::factory::ledger::Hide {
        secrets::hiding(self.secrets.clone())
    }

    /// Where an edit that needs the acting coordinator's own secret store is made: on that
    /// machine. `None` there. On any other, the acting coordinator's answer to the request,
    /// `path` with `body`, carried there; a request carried here is `503`, never carried on.
    async fn at_coordinator(
        &self,
        headers: &HeaderMap,
        path: &str,
        body: &Bytes,
    ) -> Result<Option<Response>, ApiError> {
        let not_done = "this machine no longer acts as coordinator, so the edit was not made here; \
                        send it again";
        let elsewhere =
            carry::acting_elsewhere(&self.coordinator, &self.peers, headers, not_done).await?;
        let Some(acting) = elsewhere else {
            return Ok(None);
        };
        Ok(Some(
            self.carry_to(acting, path, Some("application/json"), body)
                .await,
        ))
    }

    /// `machine`'s answer to `path` with `body`, carried there, or why it could not be carried.
    async fn carry_to(
        &self,
        machine: MachineId,
        path: &str,
        content_type: Option<&str>,
        body: &[u8],
    ) -> Response {
        match self.peers.call(machine, path, content_type, body).await {
            Ok(answer) => carry::answered(answer),
            Err(refused) => carry::not_carried(&refused),
        }
    }

    /// Sends `edit` through the coordinator, answering a failure as every shared-settings route
    /// does, and a refusal with the key of the field it names, when it names one.
    async fn edit(&self, edit: Edit) -> Result<Stamp, ApiError> {
        match self.coordinator.edit(edit).await {
            Ok(stamp) => Ok(stamp),
            Err(e) => {
                let (field, runs) = match &e {
                    CoordinatorError::Refused { field, .. } => (field.clone(), Vec::new()),
                    CoordinatorError::Conflict { field, runs, .. } => (field.clone(), runs.clone()),
                    _ => return Err(e.into()),
                };
                Err(ApiError::Refused {
                    status: edit_status(&e),
                    message: e.to_string(),
                    field,
                    runs,
                })
            }
        }
    }

    async fn held_since(&self, keys: &[SettingKey], stamp: Stamp) -> Option<SharedSettings> {
        copy_since(&self.store, keys, stamp, COPY_WAIT).await
    }

    async fn held_after_save(&self) -> Option<SharedSettings> {
        settings_after_save(&self.store).await
    }
}

async fn copy_since(
    store: &Arc<Mutex<Store>>,
    keys: &[SettingKey],
    stamp: Stamp,
    within: std::time::Duration,
) -> Option<SharedSettings> {
    let mut changes = lock(store).changes();
    let look = async {
        loop {
            let held = settings_after_save(store).await?;
            let stamps = keys
                .iter()
                .filter_map(|key| held.stamps.get(&StampKey::Setting(key.clone())));
            if stamps.max().is_some_and(|at| *at >= stamp) {
                return Some(held);
            }
            changes.changed().await.ok()?;
        }
    };
    tokio::time::timeout(within, look).await.ok().flatten()
}

async fn settings_after_save(store: &Arc<Mutex<Store>>) -> Option<SharedSettings> {
    on_store(store, |store| store.settings())
        .await
        .inspect_err(|error| {
            tracing::warn!("a setting was saved, but not read back: {error}");
        })
        .ok()
}

/// `value` as JSON, or the server error that says it could not be.
fn to_json(value: &impl serde::Serialize) -> Result<Value, ApiError> {
    serde_json::to_value(value).map_err(|e| {
        ApiError::Rejected(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("the answer could not be written: {e}"),
        )
    })
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct FactoryOverview {
    settings: FactorySettings,
    projects: Vec<FactoryProject>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct FactoryProject {
    id: ProjectId,
    name: String,
    factory: ProjectFactory,
    writer: Option<MachineId>,
    status: Option<FactoryStatus>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct Written<T> {
    #[serde(flatten)]
    #[cfg_attr(test, ts(flatten))]
    value: T,
    unreadable: bool,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct ProjectFactorySaved {
    #[cfg_attr(test, ts(as = "ProjectFactory"))]
    factory: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    default_login: Option<String>,
}

async fn overview(State(view): State<Arc<View>>) -> Result<Response, ApiError> {
    let online = view.peers.online();
    let (settings, believed) = on_store(&view.store, move |store| {
        let settings = store.settings()?;
        let believed = believed_statuses(store, &settings, &online)?;
        Ok((settings, believed))
    })
    .await?;
    let mut projects = Vec::new();
    for project in &settings.projects {
        let factory = settings
            .project_factory
            .get(&project.id)
            .cloned()
            .unwrap_or_default();
        let (writer, status) = match believed.get(&project.id) {
            Some((writer, status)) => (Some(*writer), Some(status)),
            None => (None, None),
        };
        projects.push(FactoryProject {
            id: project.id,
            name: project.name.clone(),
            factory: factory.with_legacy_login(),
            writer,
            status: status.cloned(),
        });
    }
    let settings = settings.factory.clone().unwrap_or_default();
    view.answer(to_json(&FactoryOverview { settings, projects })?)
        .await
}

/// The run a path names, or `404` for one that is no run id.
fn run_named(id: &str) -> Result<RunId, ApiError> {
    id.parse()
        .map_err(|_| ApiError::NotFound(format!("no run {id:?} here")))
}

async fn run_events(
    State(view): State<Arc<View>>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let run = run_named(&id)?;
    let read = run.clone();
    let events = on_store(&view.store, move |store| store.run_events(&read)).await?;
    if events.is_empty() {
        return Err(ApiError::NotFound(format!("no run {run} here")));
    }
    view.answer(serde_json::json!({ "run": run.to_string(), "events": to_json(&events)? }))
        .await
}

const TAKE_OVER_TRIES: u32 = 240;
const TAKE_OVER_PAUSE: std::time::Duration = std::time::Duration::from_millis(250);
const COPY_WAIT: std::time::Duration = std::time::Duration::from_secs(3);
const TAKE_OVER_UNSETTLED: &str =
    "a message to the session has not settled yet; try Take over again";

fn keyboard_relay(view: &View, id: SessionId) -> Result<Arc<Relay>, ApiError> {
    view.relay
        .clone()
        .ok_or_else(|| ApiError::NotFound(format!("no Vims session {id} on this machine")))
}

fn keyboard_refusal(refusal: keyboard::Refusal) -> ApiError {
    match refusal {
        keyboard::Refusal::Unknown(message) => ApiError::NotFound(message),
        keyboard::Refusal::Refused(message) => conflict(message),
    }
}

async fn take_over_session(
    State(view): State<Arc<View>>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let id = parse_id(&id, "session", SessionId)?;
    let relay = keyboard_relay(&view, id)?;
    for _ in 0..TAKE_OVER_TRIES {
        let relay = relay.clone();
        let step = tokio::task::spawn_blocking(move || relay.take_over(id))
            .await
            .map_err(|e| ApiError::Rejected(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        match step.map_err(keyboard_refusal)? {
            TakeOver::Taken => return Ok(StatusCode::NO_CONTENT.into_response()),
            TakeOver::Waiting => tokio::time::sleep(TAKE_OVER_PAUSE).await,
        }
    }
    Err(conflict(TAKE_OVER_UNSETTLED.to_owned()))
}

async fn hand_back_session(
    State(view): State<Arc<View>>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let id = parse_id(&id, "session", SessionId)?;
    let relay = keyboard_relay(&view, id)?;
    tokio::task::spawn_blocking(move || relay.hand_back(id))
        .await
        .map_err(|e| ApiError::Rejected(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(keyboard_refusal)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn stop_run(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let run = run_named(&id)?;
    let held = view
        .leases
        .of_repo(run.repo())
        .and_then(|(_, leased): (ProjectId, Leased)| leased.holding());
    if let Some((guard, generation)) = held {
        view.readable().await?;
        return stop_here(&view, run, guard, generation).await;
    }
    to_lease_holder(
        &view,
        &headers,
        run.repo(),
        Carry {
            path: &format!("/api/factory/runs/{run}/stop"),
            content_type: None,
            body: &[],
            not_done: "the stop was not written",
            holder_does: "writes it",
            project: None,
        },
    )
    .await
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct RunFindings {
    findings: Vec<RunFinding>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(test, ts(optional, as = "Option<bool>"))]
    council_stop: bool,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
struct RunFinding {
    id: String,
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    line: Option<u32>,
    state: CouncilFindingState,
}

impl From<CouncilFindingHeld> for RunFinding {
    fn from(held: CouncilFindingHeld) -> RunFinding {
        let (path, line) = held.site.map(|site| (site.path, site.line)).unzip();
        RunFinding {
            id: held.id,
            text: held.text,
            path,
            line,
            state: held.state,
        }
    }
}

struct Reviewed {
    pr: Option<u64>,
    findings: Vec<CouncilFindingHeld>,
    settled_here: Vec<String>,
    council_stop: bool,
}

impl Reviewed {
    fn answer(self) -> Result<Value, ApiError> {
        to_json(&RunFindings {
            findings: self.findings.into_iter().map(RunFinding::from).collect(),
            council_stop: self.council_stop,
        })
    }

    fn refused(&self, ids: &[String]) -> Vec<String> {
        ids.iter()
            .filter(|id| {
                let open = self
                    .findings
                    .iter()
                    .any(|held| held.id == **id && held.state == CouncilFindingState::Open);
                !open && !self.settled_here.contains(id)
            })
            .cloned()
            .collect()
    }
}

async fn reviewed(view: &View, run: &RunId) -> Result<Reviewed, ApiError> {
    let read = run.clone();
    let found = on_store(&view.store, move |store| {
        let events = crate::factory::ledger::read::events(store, &read)?;
        if events.is_empty() {
            return Ok(None);
        }
        let seen = read_progress(&events);
        let Some(pull) = &seen.last_pr else {
            return Ok(Some(Reviewed {
                pr: None,
                findings: Vec::new(),
                settled_here: Vec::new(),
                council_stop: false,
            }));
        };
        let history =
            crate::factory::ledger::read::council_history(store, read.repo(), read.issue())?;
        let record = council::Record::of(&history, pull.pr, CouncilKind::Review);
        let open_at_stop = council::open_at_stop(&history, &read, pull.pr);
        Ok(Some(Reviewed {
            pr: Some(pull.pr),
            council_stop: council_stopped(&seen, &open_at_stop),
            findings: record.standing(),
            settled_here: history
                .1
                .into_iter()
                .filter(|settle| settle.pr == pull.pr)
                .map(|settle| settle.finding)
                .collect(),
        }))
    })
    .await?;
    found.ok_or_else(|| ApiError::NotFound(format!("no run {run} here")))
}

async fn run_findings(
    State(view): State<Arc<View>>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let run = run_named(&id)?;
    let findings = reviewed(&view, &run).await?.answer()?;
    view.answer(findings).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettleAsk {
    ids: Vec<String>,
    reason: String,
}

async fn settle_run(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let run = run_named(&id)?;
    let held =
        view.leases
            .of_repo(run.repo())
            .and_then(|(project, leased): (ProjectId, Leased)| {
                leased
                    .holding()
                    .map(|(guard, generation)| (project, guard, generation))
            });
    if let Some((project, guard, generation)) = held {
        view.readable().await?;
        let ask = read_fields(&body, "`ids` and `reason`")?;
        return settle_here(&view, run, project, guard, generation, ask).await;
    }
    to_lease_holder(
        &view,
        &headers,
        run.repo(),
        Carry {
            path: &format!("/api/factory/runs/{run}/settle"),
            content_type: Some("application/json"),
            body: &body,
            not_done: "the settle was not written",
            holder_does: "writes it",
            project: None,
        },
    )
    .await
}

async fn open_decision(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let run = run_named(&id)?;
    if let Some(desk) = answer_desk(&view, &run)? {
        let shown = blocking(move || desk.show(&run)).await?;
        return view.answer(json_of(shown.map_err(not_answered)?)?).await;
    }
    to_lease_holder(
        &view,
        &headers,
        run.repo(),
        Carry {
            path: &format!("/api/factory/runs/{run}/decision"),
            content_type: None,
            body: &body,
            not_done: "the question could not be read",
            holder_does: "reads it",
            project: None,
        },
    )
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswerAsk {
    #[serde(default)]
    answers: Option<Vec<GivenAnswer>>,
}

async fn answer_run(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let run = run_named(&id)?;
    if let Some(desk) = answer_desk(&view, &run)? {
        view.readable().await?;
        let ask: AnswerAsk = read_fields(&body, "`answers`, or of nothing to try again")?;
        let done = blocking(move || match ask.answers {
            Some(answers) => desk.answer(&run, &answers),
            None => desk.retry(&run),
        })
        .await?;
        return view
            .answer_made(json_of(done.map_err(not_answered)?)?)
            .await;
    }
    to_lease_holder(
        &view,
        &headers,
        run.repo(),
        Carry {
            path: &format!("/api/factory/runs/{run}/answer"),
            content_type: Some("application/json"),
            body: &body,
            not_done: "the answer was not stored",
            holder_does: "stores it",
            project: None,
        },
    )
    .await
}

fn answer_desk(view: &View, run: &RunId) -> Result<Option<answering::Desk>, ApiError> {
    if view
        .leases
        .of_repo(run.repo())
        .and_then(|(_, leased)| leased.holding())
        .is_none()
    {
        return Ok(None);
    }
    let Some(answering) = view.answering.clone() else {
        return Err(ApiError::Rejected(
            StatusCode::SERVICE_UNAVAILABLE,
            "this machine cannot answer a run".to_owned(),
        ));
    };
    Ok(Some(answering::Desk {
        me: view.peers.me(),
        store: view.store.clone(),
        online: view.peers.online(),
        leases: view.leases.clone(),
        hide: view.ledger_hide(),
        answering,
    }))
}

fn json_of(shown: answering::OpenDecision) -> Result<Value, ApiError> {
    serde_json::to_value(shown)
        .map_err(|error| ApiError::Rejected(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))
}

fn not_answered(refused: answering::Refused) -> ApiError {
    match refused {
        answering::Refused::Invalid(why) => unprocessable_field(why, "answers"),
        answering::Refused::Conflict(why) => conflict(why),
        answering::Refused::Unavailable(why) => {
            ApiError::Rejected(StatusCode::SERVICE_UNAVAILABLE, why)
        }
        answering::Refused::Failed(why) => {
            ApiError::Rejected(StatusCode::INTERNAL_SERVER_ERROR, why)
        }
    }
}

async fn council_configured(view: &View, project: ProjectId, repo: &str) -> Result<(), ApiError> {
    let settings = on_store(&view.store, |store| store.settings()).await?;
    let config = on_tracker(
        view,
        &settings,
        project,
        repo,
        "the settle was not written",
        |tracker, repo| {
            let branch = tracker.default_branch(repo)?;
            let head = tracker.branch_tip(repo, &branch)?;
            Ok(config::read_at(tracker, repo, &branch, &head)?)
        },
    )
    .await?;
    let why = match config {
        Ok(config) if config.review == config::Review::Council => return Ok(()),
        Ok(_) => "this project's `review` is not `council`, so there is no finding to settle here"
            .to_owned(),
        Err(why) => view.hide(why).await,
    };
    Err(unprocessable_field(why, "review"))
}

async fn fleet_settles(view: &View, run: &RunId) -> Result<(), ApiError> {
    let me = view.peers.me();
    let behind = on_store(&view.store, move |store| {
        let Some((machine, speaks)) = store.fleet_behind(me, COUNCIL_SETTLE_SINCE)? else {
            return Ok(None);
        };
        Ok(Some((store.settings()?.machine_name(machine), speaks)))
    })
    .await?;
    let Some((name, speaks)) = behind else {
        return Ok(());
    };
    let why = match speaks {
        Some(speaks) => format!(
            "machine {name} speaks protocol {speaks}, below {COUNCIL_SETTLE_SINCE}, so no \
             finding of run {run} is settled: update that machine"
        ),
        None => format!(
            "the protocol of machine {name} is not known, so no finding of run {run} is settled"
        ),
    };
    Err(conflict(view.hide(why).await))
}

async fn settle_here(
    view: &View,
    run: RunId,
    project: ProjectId,
    guard: Arc<dyn Guard>,
    generation: u64,
    ask: SettleAsk,
) -> Result<Response, ApiError> {
    reviewed(view, &run).await?;
    if ask.ids.is_empty() {
        return Err(unprocessable_field(
            "pick at least one finding to settle".to_owned(),
            "ids",
        ));
    }
    if ask.reason.trim().is_empty() {
        return Err(unprocessable_field(
            "give a reason for the settle".to_owned(),
            "reason",
        ));
    }
    council_configured(view, project, run.repo()).await?;
    let seen = reviewed(view, &run).await?;
    let refused = seen.refused(&ask.ids);
    let pr = match seen.pr {
        Some(pr) if refused.is_empty() => pr,
        _ => {
            let named = view.hide(refused.join(", ")).await;
            return Err(unprocessable_field(
                format!("not an open finding of this run's pull request: {named}"),
                "ids",
            ));
        }
    };
    fleet_settles(view, &run).await?;
    let reason = council::settle_reason(&view.hidden_text(ask.reason.trim().to_owned()).await?);
    let ledger = ledger_here(view, generation);
    let ms = ledger.now_ms();
    let asked: Vec<CouncilSettleRecord> = ask
        .ids
        .into_iter()
        .map(|finding| CouncilSettleRecord {
            run: run.clone(),
            repo: run.repo().to_owned(),
            pr,
            finding,
            reason: reason.clone(),
            ms,
        })
        .collect();
    let written = blocking(move || guard.check().map(|_| ledger.settle_council(&asked))).await?;
    match written {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => {
            return Err(ApiError::Rejected(
                StatusCode::INTERNAL_SERVER_ERROR,
                view.hide(format!("the settle could not be recorded: {e}"))
                    .await,
            ));
        }
        Err(lost) => {
            return Err(conflict(
                view.hide(format!(
                    "the lease was lost before the settle was written, so it was not: {lost}"
                ))
                .await,
            ));
        }
    }
    let findings = reviewed(view, &run).await?.answer()?;
    view.answer_made(findings).await
}

struct Carry<'a> {
    path: &'a str,
    content_type: Option<&'a str>,
    body: &'a [u8],
    not_done: &'a str,
    holder_does: &'a str,
    project: Option<ProjectId>,
}

async fn to_lease_holder(
    view: &View,
    headers: &HeaderMap,
    repo: &str,
    carry: Carry<'_>,
) -> Result<Response, ApiError> {
    let Carry {
        path,
        content_type,
        body,
        not_done,
        holder_does,
        project: target,
    } = carry;
    let repo = repo.to_owned();
    // A carried call is answered where it landed, and never carried on.
    if headers.contains_key(CARRIED) {
        return Err(conflict(format!(
            "this machine does not hold the lease of {repo}, so {not_done}: only the lease \
             holder {holder_does}"
        )));
    }
    let (me, online) = (view.peers.me(), view.peers.online());
    let wanted = repo.clone();
    let holder = on_store(&view.store, move |store| {
        let settings = store.settings()?;
        let believed = believed_statuses(store, &settings, &online)?;
        Ok(settings
            .projects
            .iter()
            // A run id folds its repo, as GitHub does; a project's URL need not.
            .filter(|project| {
                github_repo(&project.repo).is_some_and(|repo| repo.eq_ignore_ascii_case(&wanted))
            })
            .filter(|project| target.is_none_or(|target| project.id == target))
            .filter_map(|project| believed.get(&project.id))
            .find(|(_, status)| status.holds)
            .map(|(writer, _)| *writer))
    })
    .await?;
    match holder {
        Some(holder) if holder != me => Ok(view.carry_to(holder, path, content_type, body).await),
        Some(_) => Err(conflict(format!(
            "this machine's status says it holds the lease of {repo}, but it no longer does, \
             so {not_done}; try again once the lease is held"
        ))),
        None => Err(conflict(format!(
            "no machine is known to hold the lease of {repo}, so {not_done}; try again once \
             its factory holds its lease"
        ))),
    }
}

#[derive(Default, Deserialize)]
struct ResumeBody {
    #[serde(default)]
    message: Option<String>,
}

fn lease_of(leases: &Leases, repo: &str) -> Option<(ProjectId, u64)> {
    let (project, leased) = leases.of_repo(repo)?;
    leased
        .holding()
        .map(|(_, generation)| (project, generation))
}

async fn resume_run(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let run = run_named(&id)?;
    if let Some((project, generation)) = lease_of(&view.leases, run.repo()) {
        view.readable().await?;
        let asked: ResumeBody = if body.is_empty() {
            ResumeBody::default()
        } else {
            read(&body)?
        };
        body_fits(asked.message.as_deref())?;
        return resume_here(&view, run, project, generation, asked.message).await;
    }
    to_lease_holder(
        &view,
        &headers,
        run.repo(),
        Carry {
            path: &format!("/api/factory/runs/{run}/resume"),
            content_type: Some("application/json"),
            body: &body,
            not_done: "the resume was not asked",
            holder_does: "asks it",
            project: None,
        },
    )
    .await
}

async fn resume_here(
    view: &View,
    run: RunId,
    project: ProjectId,
    generation: u64,
    message: Option<String>,
) -> Result<Response, ApiError> {
    let hide = view.ledger_hide();
    let me = view.peers.me();
    let hider = hide.clone();
    let ledger = Ledger::new(view.store.clone(), me, generation, hide);
    let (peers, leases) = (view.peers.clone(), view.leases.clone());
    let (github, bot) = (view.github.clone(), view.bot.clone());
    let of = run.clone();
    let asked = blocking(move || {
        let book = leases.book();
        let holds = || lease_of(&leases, of.repo()) == Some((project, generation));
        let asking = Asking {
            ledger: &ledger,
            project,
            book: &book,
            online: &|| peers.online(),
            holds: &holds,
            asked_by: ResumeAsker::Card { machine: me },
            message,
        };
        resumed::ask(asking, &of, |settings| {
            let logins = logins_of(settings, project);
            let tracker = github?(of.repo(), &logins)?;
            let bots = bot
                .and_then(|bot| bot(of.parts().owner))
                .into_iter()
                .collect();
            let identity = FactoryIdentity { logins, bots };
            Some((Box::new(Hiding::new(tracker, hider)), identity))
        })
    })
    .await?;
    let refused = match asked {
        Ok(()) => {
            return view.answer_made(serde_json::json!({ "asked": true })).await;
        }
        Err(refused) => refused,
    };
    let (status, said) = match refused {
        NotAsked::NoRun => return Err(ApiError::NotFound(format!("no run {run} here"))),
        NotAsked::Store(error) => return Err(error.into()),
        NotAsked::Refused(said)
        | NotAsked::LeaseLost(said)
        | NotAsked::NoRoom(said)
        | NotAsked::Held(said) => (StatusCode::CONFLICT, said),
        NotAsked::NoTracker => (
            StatusCode::CONFLICT,
            format!(
                "this machine holds no GitHub credential for {}, so the resume was not asked",
                run.repo()
            ),
        ),
        NotAsked::Tracker(error) => (super::projects::status_of(&error), error.to_string()),
        NotAsked::Unrecorded(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("the resume could not be recorded: {error}"),
        ),
    };
    Err(ApiError::Rejected(status, view.hide(said).await))
}

fn merges_through_its_queue(
    settings: &SharedSettings,
    repo: &str,
    held: Option<ProjectId>,
) -> bool {
    if let Some(project) = held {
        return merging::queued(settings, project);
    }
    let on_repo: Vec<ProjectId> = settings
        .projects
        .iter()
        .filter(|project| {
            github_repo(&project.repo).is_some_and(|of| of.eq_ignore_ascii_case(repo))
        })
        .map(|project| project.id)
        .collect();
    let watched: Vec<ProjectId> = crate::factory::watched(settings)
        .into_iter()
        .map(|watched| watched.project)
        .filter(|project| on_repo.contains(project))
        .collect();
    let deciding = if watched.is_empty() {
        &on_repo
    } else {
        &watched
    };
    deciding
        .iter()
        .any(|project| merging::queued(settings, *project))
}

async fn merge_run(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let run = run_named(&id)?;
    let settings = on_store(&view.store, |store| store.settings()).await?;
    let held = view
        .leases
        .of_repo(run.repo())
        .and_then(|(project, leased): (ProjectId, Leased)| leased.holding().map(|_| project));
    if merges_through_its_queue(&settings, run.repo(), held) {
        return Err(conflict(MERGES_THROUGH_ITS_QUEUE.to_owned()));
    }
    if let Some(project) = held {
        view.readable().await?;
        return merge_here(&view, run, project).await;
    }
    to_lease_holder(
        &view,
        &headers,
        run.repo(),
        Carry {
            path: &format!("/api/factory/runs/{run}/merge"),
            content_type: None,
            body: &[],
            not_done: "the merge was not made",
            holder_does: "makes it",
            project: None,
        },
    )
    .await
}

async fn pull_run(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let run = run_named(&id)?;
    let held = view
        .leases
        .of_repo(run.repo())
        .and_then(|(project, leased): (ProjectId, Leased)| leased.holding().map(|_| project));
    if let Some(project) = held {
        view.readable().await?;
        return pull_here(&view, run, project).await;
    }
    to_lease_holder(
        &view,
        &headers,
        run.repo(),
        Carry {
            path: &format!("/api/factory/runs/{run}/pull"),
            content_type: None,
            body: &[],
            not_done: "the pull request was not read",
            holder_does: "reads it",
            project: None,
        },
    )
    .await
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum LabelPriority {
    High,
    Normal,
}

impl LabelPriority {
    fn name(self) -> &'static str {
        match self {
            LabelPriority::High => "high",
            LabelPriority::Normal => "normal",
        }
    }
}

#[derive(Deserialize)]
struct LabelChange {
    #[serde(default)]
    priority: Option<LabelPriority>,
    #[serde(default)]
    postponed: Option<bool>,
}

async fn issue_labels(
    State(view): State<Arc<View>>,
    Path((id, issue)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let project = parse_id(&id, "project", ProjectId)?;
    let issue: u64 = issue
        .parse()
        .map_err(|_| ApiError::NotFound(format!("no issue {issue} here")))?;
    let change = match serde_json::from_slice::<LabelChange>(&body) {
        Ok(change) if change.priority.is_some() || change.postponed.is_some() => change,
        _ => {
            return Err(ApiError::Rejected(
                StatusCode::BAD_REQUEST,
                "send priority as \"high\" or \"normal\", postponed as true or false, or both"
                    .to_owned(),
            ));
        }
    };
    let settings = on_store(&view.store, |store| store.settings()).await?;
    let Some(known) = settings.project(project) else {
        return Err(ApiError::NotFound(format!("no project {project} here")));
    };
    let Some(repo) = github_repo(&known.repo) else {
        return Err(conflict(format!(
            "project {:?} names no GitHub repo, so the labels were not set",
            known.name
        )));
    };
    let held =
        view.leases
            .of_repo(&repo)
            .is_some_and(|(leased_project, leased): (ProjectId, Leased)| {
                leased_project == project && leased.holding().is_some()
            });
    if !held {
        return to_lease_holder(
            &view,
            &headers,
            &repo,
            Carry {
                path: &format!("/api/projects/{project}/issues/{issue}/labels"),
                content_type: Some("application/json"),
                body: &body,
                not_done: "the labels were not set",
                holder_does: "sets them",
                project: Some(project),
            },
        )
        .await;
    }
    view.readable().await?;
    issue_labels_here(&view, &settings, project, &repo, issue, change).await
}

async fn issue_labels_here(
    view: &View,
    settings: &SharedSettings,
    project: ProjectId,
    repo: &str,
    issue: u64,
    change: LabelChange,
) -> Result<Response, ApiError> {
    let LabelChange {
        priority,
        postponed,
    } = change;
    on_tracker(
        view,
        settings,
        project,
        repo,
        "the labels were not set",
        move |tracker, repo| {
            let adds = |label: &str| match label {
                PRIORITY_HIGH => matches!(priority, Some(LabelPriority::High)),
                POSTPONED => postponed == Some(true),
                _ => false,
            };
            if BOARD_LABELS.iter().any(|(label, ..)| adds(label)) {
                let known = tracker.label_names(repo)?;
                for (label, color, description) in BOARD_LABELS {
                    if adds(label) {
                        create_label_if_missing(
                            tracker,
                            repo,
                            &known,
                            label,
                            color,
                            description,
                            str::eq_ignore_ascii_case,
                        )?;
                    }
                }
            }
            let mut made = String::new();
            if let Some(priority) = priority {
                let on = matches!(priority, LabelPriority::High);
                tracker.set_issue_label(repo, issue, PRIORITY_HIGH, on)?;
                made = format!(
                    "; the issue {} {PRIORITY_HIGH}, as asked",
                    if on { "has" } else { "does not have" }
                );
            }
            if let Some(postponed) = postponed {
                tracker
                    .set_issue_label(repo, issue, POSTPONED, postponed)
                    .map_err(|error| Refused {
                        error,
                        after: if made.is_empty() {
                            made
                        } else {
                            format!(
                                ", so postponed was not {}{made}",
                                if postponed { "added" } else { "removed" }
                            )
                        },
                    })?;
            }
            Ok(())
        },
    )
    .await?;
    let mut done = Map::new();
    if let Some(priority) = priority {
        done.insert("priority".to_owned(), Value::from(priority.name()));
    }
    if let Some(postponed) = postponed {
        done.insert("postponed".to_owned(), Value::from(postponed));
    }
    view.answer_made(Value::Object(done)).await
}

struct Refused {
    error: TrackerError,
    after: String,
}

impl From<TrackerError> for Refused {
    fn from(error: TrackerError) -> Self {
        Refused {
            error,
            after: String::new(),
        }
    }
}

fn logins_of(settings: &SharedSettings, project: ProjectId) -> Vec<String> {
    crate::factory::watched(settings)
        .into_iter()
        .find(|watched| watched.project == project)
        .map(|watched| watched.logins)
        .unwrap_or_default()
}

async fn on_tracker<T: Send + 'static>(
    view: &View,
    settings: &SharedSettings,
    project: ProjectId,
    repo: &str,
    not_done: &str,
    work: impl FnOnce(&dyn Tracker, &str) -> Result<T, Refused> + Send + 'static,
) -> Result<T, ApiError> {
    let logins = logins_of(settings, project);
    let github = view.github.clone();
    let looked = repo.to_owned();
    let worked = blocking(move || {
        github
            .as_ref()
            .and_then(|github| github(&looked, &logins))
            .map(|tracker| work(&*tracker, &looked))
    })
    .await?;
    match worked {
        None => Err(conflict(format!(
            "this machine holds no GitHub credential for {repo}, so {not_done}"
        ))),
        Some(Ok(value)) => Ok(value),
        Some(Err(Refused { error, after })) => Err(ApiError::Rejected(
            super::projects::status_of(&error),
            view.hide(format!("{error}{after}")).await,
        )),
    }
}

async fn ready_pull(view: &View, run: &RunId) -> Result<(SharedSettings, u64, Seen), ApiError> {
    let read = run.clone();
    let (events, settings) = on_store(&view.store, move |store| {
        Ok((
            crate::factory::ledger::read::events(store, &read)?,
            store.settings()?,
        ))
    })
    .await?;
    let seen = read_progress(&events);
    match &seen.last_pr {
        Some(pull) if !seen.finished && seen.state == Some(LifecycleState::PrOpen) => {
            Ok((settings, pull.pr, seen))
        }
        _ => Err(conflict("this run is not ready for merge".to_owned())),
    }
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct ReadyPull {
    gated: bool,
    #[serde(flatten)]
    pull: PullSummary,
}

async fn pull_here(view: &View, run: RunId, project: ProjectId) -> Result<Response, ApiError> {
    let (settings, pr, seen) = ready_pull(view, &run).await?;
    let pull = on_tracker(
        view,
        &settings,
        project,
        run.repo(),
        "the pull request was not read",
        move |tracker, repo| Ok(tracker.pull_request_summary(repo, pr)?),
    )
    .await?;
    let gated = seen.pass.is_some_and(|pass| pass.sha == pull.pr.head);
    view.answer(to_json(&ReadyPull { gated, pull })?).await
}

async fn merge_here(view: &View, run: RunId, project: ProjectId) -> Result<Response, ApiError> {
    let (settings, pr, seen) = ready_pull(view, &run).await?;
    let Some(pass) = seen.pass else {
        return Err(conflict(
            "the gate has not passed on this pull request's head".to_owned(),
        ));
    };
    let store = Arc::clone(&view.store);
    let sent = on_tracker(
        view,
        &settings,
        project,
        run.repo(),
        "the merge was not made",
        move |tracker, repo| {
            let mut unqueued = Ok(true);
            let sent = tracker.merge_pull_request(repo, pr, &pass.sha, &mut || {
                unqueued = lock(&store)
                    .settings()
                    .map(|settings| !merging::queued(&settings, project));
                matches!(unqueued, Ok(true))
            })?;
            Ok(unqueued.map(|_| sent))
        },
    )
    .await??;
    if !sent {
        return Err(conflict(MERGES_THROUGH_ITS_QUEUE.to_owned()));
    }
    view.answer_made(serde_json::json!({ "merged": true }))
        .await
}

#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "kebab-case")]
enum QueueAsk {
    Add {
        head: String,
        #[serde(default)]
        waives: Vec<String>,
    },
    Next,
    TakeOut,
}

const NOT_ADDED: &str = "the pull request was not added to the merge queue";
const NOT_MARKED: &str = "the pull request was not marked to merge next";
const NOT_TAKEN_OUT: &str = "the pull request was not taken out of the merge queue";
const STILL_STORED: &str = "the pull request's label queue:out is on, but its press and its mark to merge next were not removed; take it out again to remove them";
const NOT_ASKED_AGAIN: &str = "the merge queue was not asked to try again";

impl QueueAsk {
    fn not_done(&self) -> &'static str {
        match self {
            QueueAsk::Add { .. } => NOT_ADDED,
            QueueAsk::Next => NOT_MARKED,
            QueueAsk::TakeOut => NOT_TAKEN_OUT,
        }
    }

    fn holder_does(&self) -> &'static str {
        match self {
            QueueAsk::Add { .. } => "adds it",
            QueueAsk::Next => "marks it",
            QueueAsk::TakeOut => "takes it out",
        }
    }
}

struct QueueHere {
    project: ProjectId,
    guard: Arc<dyn Guard>,
    records: QueueRecords,
}

fn ledger_here(view: &View, generation: u64) -> Ledger {
    Ledger::new(
        view.store.clone(),
        view.peers.me(),
        generation,
        view.ledger_hide(),
    )
}

fn queue_here(
    view: &View,
    project: ProjectId,
    (guard, generation): (Arc<dyn Guard>, u64),
) -> QueueHere {
    QueueHere {
        project,
        guard,
        records: ledger_here(view, generation).queue_records(),
    }
}

async fn queue_run(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let run = run_named(&id)?;
    let ask = serde_json::from_slice::<QueueAsk>(&body).map_err(|_| {
        ApiError::Rejected(
            StatusCode::BAD_REQUEST,
            "send do as \"add\" with the head and the hold keys it waives, \"next\" or \"take-out\""
                .to_owned(),
        )
    })?;
    let held = view
        .leases
        .of_repo(run.repo())
        .and_then(|(project, leased): (ProjectId, Leased)| Some((project, leased.holding()?)));
    let Some((project, holding)) = held else {
        return to_lease_holder(
            &view,
            &headers,
            run.repo(),
            Carry {
                path: &format!("/api/factory/runs/{run}/queue"),
                content_type: Some("application/json"),
                body: &body,
                not_done: ask.not_done(),
                holder_does: ask.holder_does(),
                project: None,
            },
        )
        .await;
    };
    view.readable().await?;
    queue_is_on(&view, project, ask.not_done()).await?;
    let here = queue_here(&view, project, holding);
    match ask {
        QueueAsk::Add { head, waives } => queue_add(&view, here, run, head, waives).await,
        QueueAsk::Next => queue_next(&view, here, run).await,
        QueueAsk::TakeOut => queue_take_out(&view, here, run).await,
    }
}

async fn queue_try_again(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let project = parse_id(&id, "project", ProjectId)?;
    let settings = on_store(&view.store, |store| store.settings()).await?;
    let Some(known) = settings.project(project) else {
        return Err(ApiError::NotFound(format!("no project {project} here")));
    };
    let Some(repo) = github_repo(&known.repo) else {
        return Err(conflict(format!(
            "project {:?} names no GitHub repo, so {NOT_ASKED_AGAIN}",
            known.name
        )));
    };
    let held = view
        .leases
        .of_repo(&repo)
        .filter(|(leased_project, _): &(ProjectId, Leased)| *leased_project == project)
        .and_then(|(_, leased)| leased.holding());
    let Some(holding) = held else {
        return to_lease_holder(
            &view,
            &headers,
            &repo,
            Carry {
                path: &format!("/api/projects/{project}/merge-queue/try-again"),
                content_type: None,
                body: &[],
                not_done: NOT_ASKED_AGAIN,
                holder_does: "asks it",
                project: Some(project),
            },
        )
        .await;
    };
    view.readable().await?;
    queue_is_on(&view, project, NOT_ASKED_AGAIN).await?;
    let here = queue_here(&view, project, holding);
    queue_stored(&view, here, NOT_ASKED_AGAIN, QueueRecords::ask_try_again).await?;
    view.answer_made(serde_json::json!({ "asked": true })).await
}

async fn queue_is_on(view: &View, project: ProjectId, not_done: &str) -> Result<(), ApiError> {
    let settings = on_store(&view.store, |store| store.settings()).await?;
    let on = settings
        .project_factory
        .get(&project)
        .is_some_and(|factory| !factory.merge_queue.is_off());
    if on {
        return Ok(());
    }
    Err(conflict(format!(
        "the merge queue of this project is off, so {not_done}"
    )))
}

async fn queue_stored<T: Send + 'static>(
    view: &View,
    here: QueueHere,
    not_done: &str,
    write: impl FnOnce(&QueueRecords, ProjectId) -> Result<T, QueueError> + Send + 'static,
) -> Result<T, ApiError> {
    let QueueHere {
        project,
        guard,
        records,
    } = here;
    let written =
        blocking(move || guard.check().map(|_generation| write(&records, project))).await?;
    match written {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(queue_refusal(view, error, not_done).await),
        Err(lost) => Err(lease_lost(view, &lost, not_done).await),
    }
}

async fn lease_lost(view: &View, lost: &LeaseLost, not_done: &str) -> ApiError {
    conflict(view.hide(format!("{lost}, so {not_done}")).await)
}

async fn queue_refusal(view: &View, error: QueueError, not_done: &str) -> ApiError {
    let status = match &error {
        QueueError::Superseded { .. } => StatusCode::CONFLICT,
        QueueError::SecretInKey => StatusCode::BAD_REQUEST,
        QueueError::SecretsUnreadable | QueueError::ReasonUnreadable => {
            StatusCode::SERVICE_UNAVAILABLE
        }
        QueueError::NotStored { .. } | QueueError::Store(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    ApiError::Rejected(status, view.hide(format!("{error}, so {not_done}")).await)
}

enum LabelOff {
    Done,
    Moved,
    NotOpen,
    Lost(LeaseLost),
}

async fn queue_add(
    view: &View,
    here: QueueHere,
    run: RunId,
    head: String,
    waives: Vec<String>,
) -> Result<Response, ApiError> {
    let (settings, pr, seen) = ready_pull(view, &run).await?;
    if seen.pass.is_none_or(|pass| pass.sha != head) {
        return Err(conflict(format!(
            "the head sent is not the one the gate passed, so {NOT_ADDED}"
        )));
    }
    let (records, pressed, at) = (here.records.clone(), run.clone(), head.clone());
    let press = match blocking(move || records.press(pressed, at, waives)).await? {
        Ok(press) => press,
        Err(error) => return Err(queue_refusal(view, error, NOT_ADDED).await),
    };
    let guard = here.guard.clone();
    let off = on_tracker(
        view,
        &settings,
        here.project,
        run.repo(),
        NOT_ADDED,
        move |tracker, repo| {
            let not_added = |error| Refused {
                error,
                after: format!(", so {NOT_ADDED}"),
            };
            match tracker.pull_request(repo, pr).map_err(not_added)? {
                Some(pull) if pull.open && pull.head_sha == head => {}
                Some(pull) if pull.open => return Ok(LabelOff::Moved),
                _ => return Ok(LabelOff::NotOpen),
            }
            if let Err(lost) = guard.check() {
                return Ok(LabelOff::Lost(lost));
            }
            tracker
                .set_issue_label(repo, pr, queue_records::OUT_LABEL, false)
                .map_err(not_added)?;
            Ok(LabelOff::Done)
        },
    )
    .await?;
    match off {
        LabelOff::Done => {}
        LabelOff::Moved => {
            return Err(conflict(format!(
                "the pull request has moved past the head the gate passed, so {NOT_ADDED}"
            )));
        }
        LabelOff::NotOpen => {
            return Err(conflict(format!(
                "the pull request is not open, so {NOT_ADDED}"
            )));
        }
        LabelOff::Lost(lost) => return Err(lease_lost(view, &lost, NOT_ADDED).await),
    }
    let not_stored = format!(
        "the press was not stored and {NOT_ADDED}; its label {} is off",
        queue_records::OUT_LABEL
    );
    queue_stored(view, here, &not_stored, move |records, project| {
        records.add(project, press)
    })
    .await?;
    view.answer_made(serde_json::json!({ "added": true })).await
}

async fn queue_next(view: &View, here: QueueHere, run: RunId) -> Result<Response, ApiError> {
    let read = run.clone();
    let events = on_store(&view.store, move |store| {
        crate::factory::ledger::read::events(store, &read)
    })
    .await?;
    if read_progress(&events).finished || !queue_records::waiting(&events) {
        return Err(conflict(format!(
            "the pull request is not waiting in the merge queue, so {NOT_MARKED}"
        )));
    }
    let marked = queue_stored(view, here, NOT_MARKED, move |records, project| {
        records.next(project, &run)
    })
    .await?;
    view.answer_made(serde_json::json!({ "next": true, "already": !marked }))
        .await
}

async fn queue_take_out(view: &View, here: QueueHere, run: RunId) -> Result<Response, ApiError> {
    let (settings, pr, _) = ready_pull(view, &run).await?;
    let guard = here.guard.clone();
    let labelled = on_tracker(
        view,
        &settings,
        here.project,
        run.repo(),
        NOT_TAKEN_OUT,
        move |tracker, repo| {
            let not_taken_out = |error| Refused {
                error,
                after: format!(", so {NOT_TAKEN_OUT}"),
            };
            let known = tracker.label_names(repo).map_err(not_taken_out)?;
            if let Err(lost) = guard.check() {
                return Ok(Err(lost));
            }
            create_label_if_missing(
                tracker,
                repo,
                &known,
                queue_records::OUT_LABEL,
                queue_records::OUT_LABEL_COLOR,
                queue_records::OUT_LABEL_DESCRIPTION,
                str::eq_ignore_ascii_case,
            )
            .map_err(not_taken_out)?;
            if let Err(lost) = guard.check() {
                return Ok(Err(lost));
            }
            tracker
                .set_issue_label(repo, pr, queue_records::OUT_LABEL, true)
                .map_err(not_taken_out)?;
            Ok(Ok(()))
        },
    )
    .await?;
    if let Err(lost) = labelled {
        return Err(lease_lost(view, &lost, NOT_TAKEN_OUT).await);
    }
    queue_stored(view, here, STILL_STORED, move |records, project| {
        records.take_out(project, &run)
    })
    .await?;
    view.answer_made(serde_json::json!({ "out": true })).await
}

async fn resolve_conflicts_run(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let run = run_named(&id)?;
    let held = view
        .leases
        .of_repo(run.repo())
        .and_then(|(_, leased): (ProjectId, Leased)| leased.holding());
    if let Some((guard, generation)) = held {
        view.readable().await?;
        return resolve_conflicts_here(&view, run, guard, generation).await;
    }
    to_lease_holder(
        &view,
        &headers,
        run.repo(),
        Carry {
            path: &format!("/api/factory/runs/{run}/resolve-conflicts"),
            content_type: None,
            body: &[],
            not_done: "the request to resolve the conflicts was not written",
            holder_does: "writes it",
            project: None,
        },
    )
    .await
}

async fn resolve_conflicts_here(
    view: &View,
    run: RunId,
    guard: Arc<dyn Guard>,
    generation: u64,
) -> Result<Response, ApiError> {
    let ledger = ledger_here(view, generation);
    let asked =
        blocking(move || ask_to_resolve_conflicts(&ledger, &*guard, &run, CauseStep::Operator))
            .await?;
    match asked {
        Ok(ConflictsAsk::Recorded | ConflictsAsk::Already) => {
            view.answer_made(serde_json::json!({ "asked": true })).await
        }
        Ok(ConflictsAsk::NotWaiting) => {
            Err(conflict("this run is not waiting for merge".to_owned()))
        }
        Err(RunError::LeaseLost(lost)) => Err(conflict(
            view.hide(format!(
                "the lease was lost before the request to resolve the conflicts was written, \
                 so it was not: {lost}"
            ))
            .await,
        )),
        Err(e) => Err(ApiError::Rejected(
            StatusCode::INTERNAL_SERVER_ERROR,
            view.hide(format!(
                "the request to resolve the conflicts could not be recorded: {e}"
            ))
            .await,
        )),
    }
}

/// Records a stop of `run` on this machine, which holds its project's lease under `guard` at
/// `generation`.
async fn stop_here(
    view: &View,
    run: RunId,
    guard: Arc<dyn Guard>,
    generation: u64,
) -> Result<Response, ApiError> {
    let ledger = ledger_here(view, generation);
    let id = run.to_string();
    let asked = blocking(move || stop::request(&ledger, &*guard, &run)).await?;
    match asked {
        Ok(request) => match request.answer(&id) {
            StopAnswer::Stopped { already, message } => {
                view.answer_made(serde_json::json!({
                    "stopped": true,
                    "already": already,
                    "message": message,
                }))
                .await
            }
            StopAnswer::Refused { message } => Err(conflict(view.hide(message).await)),
        },
        Err(RunError::Invalid(said)) => Err(ApiError::NotFound(view.hide(said).await)),
        Err(RunError::LeaseLost(lost)) => Err(conflict(
            view.hide(format!(
                "the lease was lost before the stop was written, so it was not: {lost}"
            ))
            .await,
        )),
        Err(e) => Err(ApiError::Rejected(
            StatusCode::INTERNAL_SERVER_ERROR,
            view.hide(format!("the stop could not be recorded: {e}"))
                .await,
        )),
    }
}

fn fleet_field_takes(key: &str) -> Option<String> {
    match key {
        "paused" => Some("paused is true or false".to_owned()),
        "poll_seconds" => Some(format!(
            "the poll interval is a whole number of seconds from {POLL_SECONDS_MIN} to {POLL_SECONDS_MAX}"
        )),
        "feedback_seconds" => Some(format!(
            "the feedback interval is a whole number of seconds from 0 to {}",
            u64::MAX
        )),
        "max_runs" => Some(format!(
            "the number of runs at once is a whole number from 0 to {}",
            u32::MAX
        )),
        "max_gates" => Some(format!(
            "the number of gates at once is a whole number from 0 to {}",
            u32::MAX
        )),
        "model" => Some(one_word_rule("a model")),
        "effort" => Some(known_efforts()),
        "pool" => Some(format!(
            "the pool setting is {}",
            PoolMode::ALL
                .map(|mode| format!("{:?}", mode.name()))
                .join(" or ")
        )),
        "codex" => Some(CODEX_FOR_BUILDS.to_owned()),
        "project_defaults" => Some(format!(
            "the project defaults are a login, which is blank or {}, whether the factory is on, \
             and a priority",
            secrets::LOGIN_RULE
        )),
        _ => None,
    }
}

const MERGES_THROUGH_ITS_QUEUE: &str = "This project merges through its queue.";
const CODEX_FOR_BUILDS: &str = "Choose a Codex model and an effort for builds.";

pub(super) fn codex_sent(
    sent: Option<&Value>,
    stored: Option<&AgentModel>,
    needs: &str,
    field: &str,
    codex_open: bool,
) -> Result<Option<AgentModel>, ApiError> {
    let sent = match sent {
        None => return Ok(stored.cloned()),
        Some(Value::Null) => return Ok(None),
        Some(sent) => sent,
    };
    let word = |key: &str| {
        sent[key]
            .as_str()
            .filter(|word| !word.trim().is_empty())
            .map(str::to_owned)
    };
    let (Some(model), Some(effort)) = (word("model"), word("effort")) else {
        return Err(unprocessable_field(needs.to_owned(), field));
    };
    let codex = AgentModel { model, effort };
    if stored == Some(&codex) {
        return Ok(Some(codex));
    }
    if one_word("model", &codex.model).is_err() {
        return Err(unprocessable_field(one_word_rule("a model"), field));
    }
    if !is_effort(&codex.effort) {
        return Err(unprocessable_field(known_efforts(), field));
    }
    can_run(Provider::Codex, codex_open)?;
    Ok(Some(codex))
}

pub(super) fn known_efforts() -> String {
    let (last, rest) = EFFORTS.split_last().unwrap_or((&"", &[]));
    format!("an effort is one of {} or {last}", rest.join(", "))
}

fn fleet_field_refused(key: &str) -> ApiError {
    unprocessable_field(
        fleet_field_takes(key).unwrap_or_else(|| format!("{key} is not taken")),
        key,
    )
}

async fn fleet_settings(State(view): State<Arc<View>>, body: Bytes) -> Result<Response, ApiError> {
    let mut sent: Map<String, Value> = read(&body)?;
    let Value::Object(mut fields) = to_json(&FactorySettings::default())? else {
        return Err(ApiError::Rejected(
            StatusCode::INTERNAL_SERVER_ERROR,
            "the factory settings are not an object".to_owned(),
        ));
    };
    fields.insert("pool".to_owned(), to_json(&PoolMode::default())?);
    if let Some(pool) = sent.get("pool")
        && pool.as_str().and_then(PoolMode::parse).is_none()
    {
        return Err(fleet_field_refused("pool"));
    }
    let held = on_store(&view.store, |store| {
        Ok(store.settings()?.factory.unwrap_or_default())
    })
    .await?;
    let held_pool = held.pool;
    fields.insert("codex".to_owned(), Value::Null);
    let codex = codex_sent(
        sent.get("codex"),
        held.codex.as_ref(),
        CODEX_FOR_BUILDS,
        "codex",
        CODEX_OPEN.builds,
    )?;
    sent.insert("codex".to_owned(), to_json(&codex)?);
    fields.insert("project_defaults".to_owned(), Value::Null);
    if sent.get("project_defaults").is_none_or(Value::is_null) {
        sent.insert("project_defaults".to_owned(), Value::Null);
    } else if let Some(defaults) = sent.get("project_defaults").and_then(Value::as_object) {
        let Value::Object(whole) = to_json(&ProjectDefaults::default())? else {
            return Err(fleet_field_refused("project_defaults"));
        };
        if defaults.len() != whole.len() || whole.keys().any(|key| !defaults.contains_key(key)) {
            return Err(fleet_field_refused("project_defaults"));
        }
    }
    sent.entry("pool")
        .or_insert_with(|| to_json(&held_pool).unwrap_or(Value::Null));
    if let Some(name) = sent.keys().find(|name| !fields.contains_key(*name)) {
        return Err(unprocessable(format!(
            "the factory settings have no field {name:?}"
        )));
    }
    let missing: Vec<&str> = fields
        .keys()
        .filter(|name| !sent.contains_key(*name))
        .map(String::as_str)
        .collect();
    if !missing.is_empty() {
        return Err(unprocessable(format!(
            "the factory settings are sent whole; this edit leaves out {}",
            missing.join(", ")
        )));
    }
    for key in fields.keys() {
        let alone = Value::Object(Map::from_iter([(key.clone(), sent[key].clone())]));
        if serde_json::from_value::<FactorySettings>(alone).is_err() {
            return Err(fleet_field_refused(key));
        }
    }
    let settings: FactorySettings = serde_json::from_value(Value::Object(sent))
        .map_err(|e| unprocessable(format!("the factory settings are not taken: {e}")))?;
    if one_word("model", &settings.model).is_err() {
        return Err(fleet_field_refused("model"));
    }
    if settings.effort != held.effort && !is_effort(&settings.effort) {
        return Err(fleet_field_refused("effort"));
    }
    if let Some(defaults) = &settings.project_defaults
        && !defaults.login.is_empty()
        && !secrets::is_login(&defaults.login)
    {
        return Err(fleet_field_refused("project_defaults"));
    }
    view.readable().await?;
    view.edit(Edit::SetFactory {
        settings: settings.clone(),
    })
    .await?;
    let settings = FactorySettings {
        project_defaults: settings.project_defaults.or(held.project_defaults),
        ..settings
    };
    view.answer_made(serde_json::json!({ "settings": to_json(&settings)? }))
        .await
}

/// A project's factory setting as an edit sends it: whole, but for a login it may leave out.
#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "ProjectFactoryAsk"))]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectEdit {
    on: bool,
    paused: bool,
    /// Absent, `null` or blank names none. Older clients send this one.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    login: Option<String>,
    /// The logins in order. Absent, `null` or an empty list names none.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    logins: Option<Vec<String>>,
    /// Absent or `null` keeps the stored priority, so a client that does not know the field
    /// never resets it.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    priority: Option<Priority>,
    #[serde(default, rename = "arbiter")]
    #[cfg_attr(test, ts(optional))]
    _arbiter: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    director: Option<String>,
    #[serde(default, deserialize_with = "known_mode")]
    #[cfg_attr(test, ts(optional))]
    merge_queue: Option<MergeQueue>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    release_manager: Option<bool>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    machines: Option<Vec<MachineId>>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    model: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    effort: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    follows: Option<FollowsEdit>,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "FollowsAsk"))]
#[serde(deny_unknown_fields)]
struct FollowsEdit {
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    login: Option<bool>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    on: Option<bool>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    priority: Option<bool>,
}

fn known_mode<'de, D: Deserializer<'de>>(d: D) -> Result<Option<MergeQueue>, D::Error> {
    let Some(word) = Option::<String>::deserialize(d)? else {
        return Ok(None);
    };
    match word.as_str() {
        "off" => Ok(Some(MergeQueue::Off)),
        "press" => Ok(Some(MergeQueue::Press)),
        "auto" => Ok(Some(MergeQueue::Auto)),
        _ => Err(D::Error::unknown_variant(&word, &["off", "press", "auto"])),
    }
}

impl ProjectEdit {
    fn follows(&self) -> Follows {
        let sent = self.follows.unwrap_or_default();
        Follows {
            login: sent.login.unwrap_or_default(),
            on: sent.on.unwrap_or_default(),
            priority: sent.priority.unwrap_or_default(),
        }
    }

    fn keeps(&self) -> KeptFactory {
        let sent = self.follows.unwrap_or_default();
        KeptFactory {
            machines: self.machines.is_none(),
            director: self.director.is_none(),
            priority: self.priority.is_none(),
            logins: self
                .login
                .as_deref()
                .is_some_and(|login| !login.trim().is_empty()),
            model: self.model.is_none(),
            effort: self.effort.is_none(),
            follows: Follows {
                login: sent.login.is_none(),
                on: sent.on.is_none(),
                priority: sent.priority.is_none(),
            },
        }
    }

    fn queue_fields(&self) -> Vec<String> {
        let named = [
            (self.merge_queue.is_some(), ProjectFactory::MERGE_QUEUE),
            (
                self.release_manager.is_some(),
                ProjectFactory::RELEASE_MANAGER,
            ),
        ];
        let named = named.into_iter().filter(|(named, _)| *named);
        named.map(|(_, field)| field.to_owned()).collect()
    }
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct MergeQueueGate {
    open: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(optional, as = "Option<Vec<String>>"))]
    waits_for: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    refused: Option<String>,
}

async fn merge_queue(
    State(view): State<Arc<View>>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let project = parse_id(&id, "project", ProjectId)?;
    let settings = on_store(&view.store, |store| store.settings()).await?;
    let Some(held_project) = settings.project(project) else {
        return Err(ApiError::NotFound(format!("no project {project} here")));
    };
    let held = settings.project_factory.get(&project);
    let logins = held.map(|held| held.logins.clone()).unwrap_or_default();
    let why_not = match queue_cannot_run(&view, &held_project.repo, logins).await? {
        QueueRuns::Unread if view.coordinator.acting().await? != view.peers.me() => None,
        QueueRuns::Unread => Some(entry::PROJECT_UNREAD.to_owned()),
        QueueRuns::No(why) => Some(why),
        QueueRuns::Yes => None,
    };
    let gate = MergeQueueGate {
        open: true,
        waits_for: queue_waits_for(&view).await?,
        refused: why_not.as_deref().map(entry::refused),
    };
    view.answer(to_json(&gate)?).await
}

enum QueueRuns {
    Yes,
    No(String),
    Unread,
}

async fn queue_waits_for(view: &View) -> Result<Vec<String>, ApiError> {
    let me = view.peers.me();
    let behind = on_store(&view.store, move |store| {
        store.names_behind(me, MERGE_QUEUE_SINCE)
    });
    Ok(behind.await?)
}

async fn queue_cannot_run(
    view: &View,
    repo: &str,
    logins: Vec<String>,
) -> Result<QueueRuns, ApiError> {
    let github = view.github.clone();
    let repo = github_repo(repo);
    let read = blocking(move || {
        let repo = repo?;
        let tracker = github.as_ref().and_then(|github| github(&repo, &logins))?;
        Some(entry::project(&*tracker, &repo).map(drop))
    });
    Ok(match read.await? {
        None => QueueRuns::Unread,
        Some(Ok(())) => QueueRuns::Yes,
        Some(Err(stopped)) => QueueRuns::No(stopped.why),
    })
}

async fn project_factory(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let project = parse_id(&id, "project", ProjectId)?;
    let edit: ProjectEdit = read(&body)?;
    let keeps = edit.keeps();
    let follows = edit.follows();
    let fields = edit.queue_fields();
    if edit.login.is_some() && edit.logins.is_some() {
        return Err(unprocessable_field(
            "send either login or logins, not both: name the logins in logins".to_owned(),
            rules::field::LOGINS,
        ));
    }
    let given_director = edit.director.as_deref().map(str::trim);
    if given_director.is_some_and(|director| !director.is_empty() && !secrets::is_login(director)) {
        return Err(unprocessable_field(
            format!("a director login is {}", secrets::LOGIN_RULE),
            rules::field::DIRECTOR,
        ));
    }
    let names_logins = edit.logins.is_some() || edit.login.is_some();
    let mut named: Vec<String> = Vec::new();
    for login in edit.logins.into_iter().flatten().chain(edit.login) {
        let login = login.trim();
        if login.is_empty() {
            continue;
        }
        if !secrets::is_login(login) {
            return Err(unprocessable_field(
                format!("a login is {}", secrets::LOGIN_RULE),
                rules::field::LOGINS,
            ));
        }
        if !secrets::lists_login(&named, login) {
            named.push(login.to_owned());
        }
    }
    let settings = on_store(&view.store, |store| store.settings()).await?;
    let Some(held_project) = settings.project(project) else {
        return Err(ApiError::NotFound(format!("no project {project} here")));
    };
    let refused_url = || {
        unprocessable_field(
            format!(
                "the factory of {:?} cannot be turned on: its repo URL does not start \
                 {GITHUB_WEB} and name a repo there, and a factory reaches GitHub only over HTTPS",
                held_project.name
            ),
            rules::field::ON,
        )
    };
    let held = settings.project_factory.get(&project).cloned();
    let held = held.unwrap_or_default();
    if let Some(model) = edit.model.as_deref()
        && !model.is_empty()
        && one_word("model", model).is_err()
    {
        return Err(fleet_field_refused("model"));
    }
    if let Some(effort) = edit.effort.as_deref()
        && !effort.is_empty()
        && effort != held.effort
        && !is_effort(effort)
    {
        return Err(fleet_field_refused("effort"));
    }
    let defaults = settings
        .factory
        .as_ref()
        .and_then(|fleet| fleet.project_defaults.as_ref());
    let follows_login = follows.login || (keeps.follows.login && held.follows.login);
    let followed_login = defaults
        .filter(|defaults| follows_login && !defaults.login.is_empty())
        .map(|defaults| defaults.login.clone());
    let mut default_login = None;
    let logins = match named {
        named if !named.is_empty() => named,
        _ if !edit.on => followed_login
            .filter(|_| !names_logins)
            .into_iter()
            .collect(),
        _ if let Some(login) = followed_login.filter(|_| follows.login || !held.on) => vec![login],
        _ => {
            // On with no login: only a turn-on takes one, the acting coordinator's default at
            // that moment (F4), which only that machine's secret store holds. So the edit is
            // decided there, against its copy as read now.
            let path = format!("/api/projects/{project}/factory");
            if let Some(answer) = view.at_coordinator(&headers, &path, &body).await? {
                return Ok(answer);
            }
            if held.on {
                return Err(unprocessable_field(
                    format!(
                        "the factory of {:?} is on, and acts as its login: an edit of it names \
                         the login, as GET /api/factory gives it (a turn-on sent again after a \
                         lost answer finds the first one made)",
                        held_project.name
                    ),
                    rules::field::LOGINS,
                ));
            }
            if UnmetToBeOn::to_be_on(&held_project.repo, &[], held.on).repo {
                return Err(refused_url());
            }
            // Read through `secrets::try_github_default` and not `secrets::github_default`: it
            // tells a store that cannot be read (503) apart from one with no default (422),
            // which `github_default` takes for the same thing.
            let secrets = view.secrets.clone();
            match blocking(move || secrets::try_github_default(&*secrets)).await? {
                Ok(Some(login)) => {
                    default_login = Some(login.clone());
                    vec![login]
                }
                Ok(None) => {
                    // #376 names the settings page here; its control to store a token is #377.
                    return Err(unprocessable_field(
                        "no login was named and the coordinator names no default login: name \
                         the project's login, or set the coordinator's default with `foundryd \
                         github default <login>` or in Settings → Machines → the coordinator"
                            .to_owned(),
                        rules::field::LOGINS,
                    ));
                }
                Err(_) => {
                    return Err(ApiError::Rejected(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "the coordinator's secret store could not be read, so its default login \
                         is not known and nothing was done"
                            .to_owned(),
                    ));
                }
            }
        }
    };
    let mut factory = ProjectFactory {
        on: edit.on,
        logins,
        paused: edit.paused,
        arbiter: held.arbiter.clone(),
        director: given_director.unwrap_or_default().to_owned(),
        priority: edit.priority.unwrap_or_default(),
        merge_queue: edit.merge_queue.unwrap_or_default(),
        release_manager: edit.release_manager.unwrap_or_default(),
        machines: edit.machines.into_iter().flatten().collect(),
        model: edit.model.unwrap_or_default(),
        effort: edit.effort.unwrap_or_default(),
        follows,
        ..ProjectFactory::default()
    };
    if default_login.is_some() && defaults.is_some_and(|defaults| defaults.login.is_empty()) {
        factory.follows.login = false;
    }
    fill_unnamed(&settings, &project, &mut factory, &keeps);
    let missing = UnmetToBeOn::to_be_on(&held_project.repo, &factory.logins, held.on);
    if factory.on && missing.repo {
        return Err(refused_url());
    }
    if factory.on && missing.login {
        return Err(unprocessable_field(
            format!(
                "the factory of {:?} cannot be on with no login: the project follows a default \
                 login that is blank",
                held_project.name
            ),
            rules::field::LOGINS,
        ));
    }
    let queue = held.queue_with(&factory, &fields);
    let mut factory = factory.with_queue(queue);
    if !factory.merge_queue.is_off() && factory.merge_queue != held.merge_queue {
        let refused = |why: String| unprocessable_field(why, rules::field::MERGE_QUEUE);
        if let Some(why) = entry::waits_for(&queue_waits_for(&view).await?) {
            return Err(refused(why));
        }
        let path = format!("/api/projects/{project}/factory");
        if let Some(answer) = view.at_coordinator(&headers, &path, &body).await? {
            return Ok(answer);
        }
        let logins = match factory.logins.is_empty() {
            true => held.logins.clone(),
            false => factory.logins.clone(),
        };
        match queue_cannot_run(&view, &held_project.repo, logins).await? {
            QueueRuns::Yes => {}
            QueueRuns::No(why) => return Err(refused(entry::refused(&why))),
            QueueRuns::Unread => return Err(refused(entry::refused(entry::PROJECT_UNREAD))),
        }
    }
    let (director, logins) = (&factory.director, &factory.logins);
    let director_changed = *director != held.director;
    let logins_changed = !secrets::same_logins(&held.logins, logins);
    if !director.is_empty() {
        let refused = |reason: DirectorRefusal| {
            unprocessable_field(
                format!(
                    "the factory setting of {:?} was not saved: {reason}",
                    held_project.name
                ),
                rules::field::DIRECTOR,
            )
        };
        if director_changed {
            if let Some(reason) = director_refusal(director, logins, &[]) {
                return Err(refused(reason));
            }
        } else if logins_changed
            && let Some(login) = logins
                .iter()
                .find(|login| login.eq_ignore_ascii_case(director))
        {
            return Err(refused(DirectorRefusal::FactoryLogin(login.clone())));
        }
        if director_changed {
            let github = view.github.clone();
            let repo = github_repo(&held_project.repo);
            let readers = logins.clone();
            let read = blocking(move || {
                let repo = repo?;
                let tracker = github.as_ref().and_then(|github| github(&repo, &readers))?;
                config::instructors(&*tracker, &repo).ok()?.ok()
            })
            .await?;
            let Some(instructors) = read else {
                return Err(unprocessable_field(
                    "The instructors in .dw/config.yml could not be read, so the Director login \
                     was not saved."
                        .to_owned(),
                    rules::field::DIRECTOR,
                ));
            };
            if let Some(reason) = director_refusal(director, logins, &instructors) {
                return Err(refused(reason));
            }
        }
    }
    if let Some(unknown) = factory
        .machines
        .iter()
        .find(|machine| !held.machines.contains(machine) && settings.machine(**machine).is_none())
    {
        return Err(unprocessable_field(
            format!(
                "the factory setting of {:?} was not saved: {unknown} is not a machine of this \
                 fleet",
                held_project.name
            ),
            rules::field::MACHINES,
        ));
    }
    view.readable().await?;
    let stamp = view
        .edit(Edit::SetProjectFactory {
            project,
            factory: factory.clone(),
            fields: fields.clone(),
            keeps,
        })
        .await?;
    let keys = [
        SettingKey::ProjectFactory(project),
        SettingKey::ProjectQueue(project),
    ];
    if let Some(mut held) = view.held_since(&keys, stamp).await {
        if let Some(stored) = held.project_factory.remove(&project) {
            let queue_key = StampKey::Setting(SettingKey::ProjectQueue(project));
            let brought_the_queue = held.stamps.get(&queue_key).is_some_and(|at| *at >= stamp);
            factory = if brought_the_queue {
                stored
            } else {
                let queue = stored.queue_with(&factory, &fields);
                stored.with_queue(queue)
            };
        }
    } else if let Some(held) = view.held_after_save().await {
        fill_unnamed(&held, &project, &mut factory, &keeps);
        let ours = held.project_factory.get(&project).cloned();
        let queue = ours.unwrap_or_default().queue_with(&factory, &fields);
        factory = factory.with_queue(queue);
    }
    // A login is no secret, but it is hidden like any string while the store reads, and is given in
    // the clear when the rest of the answer is unreadable.
    let default_login = default_login.filter(|login| secrets::is_login(login));
    let saved = ProjectFactorySaved {
        factory: to_json(&factory.with_legacy_login())?,
        default_login,
    };
    let (value, unreadable) = view.shown(to_json(&saved)?).await;
    let value = if unreadable {
        to_json(&ProjectFactorySaved {
            factory: all_unreadable(saved.factory),
            default_login: saved.default_login,
        })?
    } else {
        value
    };
    Ok(Json(to_json(&Written { value, unreadable })?).into_response())
}

/// `host:vims` as an edit sends it: every field, whole.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VimsEdit {
    login: String,
    vcpu_limit: u32,
    #[serde(default)]
    relay: Option<bool>,
}

async fn vims_settings(State(view): State<Arc<View>>, body: Bytes) -> Result<Response, ApiError> {
    let sent: VimsEdit = read_fields(&body, "login, vcpu_limit and an optional relay")?;
    // The login is never echoed: it may be a token pasted in its place.
    let login = sent.login.trim();
    if !login.is_empty() && !secrets::is_login(login) {
        return Err(unprocessable_field(
            format!(
                "the Vims login is a GitHub login, which is {}; leave it blank for none",
                secrets::LOGIN_RULE
            ),
            rules::field::LOGIN,
        ));
    }
    if sent.vcpu_limit < 1 {
        return Err(unprocessable_field(
            "the Vims vCPU limit is at least 1".to_owned(),
            rules::field::VCPU_LIMIT,
        ));
    }
    let relay = match sent.relay {
        Some(relay) => relay,
        None => on_store(&view.store, |store| store.settings())
            .await
            .map(|held| rules::relay(&held))?,
    };
    let settings = VimsSettings {
        login: login.to_owned(),
        vcpu_limit: sent.vcpu_limit,
        relay,
    };
    view.readable().await?;
    view.edit(Edit::SetHost {
        settings: HostSettings::Vims(settings.clone()),
    })
    .await?;
    view.answer_made(serde_json::json!({ "settings": to_json(&HostSettings::Vims(settings))? }))
        .await
}

/// A project's host setting as an edit sends it: whole, but for a login it may leave out.
#[derive(Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "ProjectHostAsk"))]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectHostEdit {
    kind: String,
    on: bool,
    paused: bool,
    template: String,
    gate_template: String,
    /// Absent names none; the coordinator writes the login, and refuses one it would not write.
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    login: Option<String>,
}

async fn project_host(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let project = parse_id(&id, "project", ProjectId)?;
    let sent: ProjectHostEdit = read_fields(
        &body,
        "kind, on, paused, template, gate_template and an optional login",
    )?;
    let Ok(kind) = sent.kind.parse::<HostKind>() else {
        return Err(unprocessable_field(
            "the kind is not a host kind this build knows".to_owned(),
            rules::field::KIND,
        ));
    };
    let settings = on_store(&view.store, |store| store.settings()).await?;
    if settings.project(project).is_none() {
        return Err(ApiError::NotFound(format!("no project {project} here")));
    }
    // The coordinator writes the login, so the edit is made there and answered with the setting
    // as it stored it.
    let path = format!("/api/projects/{project}/host");
    if let Some(answer) = view.at_coordinator(&headers, &path, &body).await? {
        return Ok(answer);
    }
    let template = sent.template.trim().to_owned();
    let gate_template = sent.gate_template.trim().to_owned();
    let options = match kind {
        HostKind::Vims => HostOptions::Vims(VimsOptions {
            template,
            gate_template,
        }),
    };
    let mut host = ProjectHost {
        on: sent.on,
        paused: sent.paused,
        login: sent
            .login
            .map(|login| login.trim().to_owned())
            .unwrap_or_default(),
        options,
    };
    view.readable().await?;
    let stamp = view
        .edit(Edit::SetProjectHost {
            project,
            host: host.clone(),
        })
        .await?;
    let held = view
        .held_since(&[SettingKey::ProjectHost(project)], stamp)
        .await;
    if let Some(mut held) = held
        && let Some(stored) = held.project_host.remove(&project)
    {
        host = stored;
    }
    view.answer_made(serde_json::json!({ "host": to_json(&host)? }))
        .await
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use super::*;

    mod the_copy_after_a_save {
        use std::time::Duration;

        use super::*;

        const KEY: SettingKey = SettingKey::ProjectFactory(ProjectId(uuid::Uuid::from_u128(7)));
        const LOOKED: Duration = Duration::from_millis(500);
        const LONG: Duration = Duration::from_secs(60);

        fn stamp(seq: u64) -> Stamp {
            Stamp {
                seq,
                by: MachineId(uuid::Uuid::from_u128(1)),
            }
        }

        fn copy_at(seq: u64) -> SharedSettings {
            SharedSettings {
                seq,
                stamps: [(StampKey::Setting(KEY), stamp(seq))].into(),
                ..SharedSettings::default()
            }
        }

        fn store_in(dir: &tempfile::TempDir) -> Arc<Mutex<Store>> {
            let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
            assert!(store.apply_settings(copy_at(1)).unwrap());
            Arc::new(Mutex::new(store))
        }

        #[tokio::test]
        async fn a_wait_for_the_copy_reads_the_settings_again_only_when_the_store_changes() {
            let dir = tempfile::tempdir().unwrap();
            let store = store_in(&dir);
            let keys = [KEY];
            let wait = copy_since(&store, &keys, stamp(2), LONG);
            tokio::pin!(wait);
            assert_eq!(tokio::time::timeout(LOOKED, &mut wait).await.ok(), None);

            let unannounced = serde_json::to_string(&copy_at(2)).unwrap();
            rusqlite::Connection::open(dir.path().join("foundry.db"))
                .unwrap()
                .execute("UPDATE settings SET seq = 2, settings = ?1", [&unannounced])
                .unwrap();
            assert_eq!(tokio::time::timeout(LOOKED, &mut wait).await.ok(), None);

            assert!(lock(&store).apply_settings(copy_at(3)).unwrap());
            let held = tokio::time::timeout(LONG / 2, wait).await.unwrap();
            assert_eq!(held, Some(copy_at(3)));
        }

        #[tokio::test]
        async fn a_wait_ends_at_its_limit_when_the_copy_that_came_is_an_older_one() {
            let dir = tempfile::tempdir().unwrap();
            let store = store_in(&dir);
            let keys = [KEY];
            let wait = copy_since(&store, &keys, stamp(3), LOOKED * 2);
            tokio::pin!(wait);
            assert_eq!(tokio::time::timeout(LOOKED, &mut wait).await.ok(), None);
            assert!(lock(&store).apply_settings(copy_at(2)).unwrap());
            assert_eq!(wait.await, None);
        }
    }

    mod factory_build_session {
        use super::*;

        fn body(run: Option<&str>) -> Bytes {
            let mut body = serde_json::json!({
                "project": uuid::Uuid::from_u128(5).to_string(),
                "login": "rawphp",
                "model": "opus",
                "effort": "high",
                "message": {"line": "/factory-build o/r#5"},
            });
            if let Some(run) = run {
                body["run"] = run.into();
            }
            Bytes::from(body.to_string())
        }

        #[test]
        fn a_start_reads_the_run_it_names() {
            let Ok(start) = read::<Start>(&body(Some("acme__widgets__2056__1"))) else {
                panic!("a start naming its run is read");
            };
            assert_eq!(
                start.run,
                Some(foundry_proto::factory::RunId::new("acme/widgets", 2056, 1).unwrap())
            );
        }

        #[test]
        fn a_start_from_an_older_build_reads_with_no_run() {
            let Ok(start) = read::<Start>(&body(None)) else {
                panic!("a start naming no run is read");
            };
            assert_eq!(start.run, None);
        }
    }

    mod whole_suite_elsewhere {
        use super::*;

        fn sent(said: Option<bool>) -> Start {
            let mut body = serde_json::json!({
                "project": uuid::Uuid::from_u128(5).to_string(),
                "login": "bot",
                "model": "opus",
                "effort": "high",
                "message": {"line": "/factory-build o/r#5"},
                "run": "o__r__5__1",
            });
            if let Some(said) = said {
                body["suite_elsewhere"] = said.into();
            }
            let Ok(start) = read::<Start>(&Bytes::from(body.to_string())) else {
                panic!("the start is read");
            };
            start
        }

        fn begun(said: Option<bool>) -> bool {
            let Ok((_, Begin::Login(factory))) = sent(said).begun() else {
                panic!("the start begins a session under a login");
            };
            factory.suite_elsewhere
        }

        fn taken_up(said: Option<bool>) -> bool {
            let Ok((_, _, factory)) = sent(said).taken_up() else {
                panic!("the resume is taken up");
            };
            factory.suite_elsewhere
        }

        #[test]
        fn a_started_session_is_told_whether_its_suite_runs_elsewhere() {
            assert!(begun(Some(true)));
            assert!(!begun(Some(false)));
        }

        #[test]
        fn a_resumed_session_is_told_whether_its_suite_runs_elsewhere() {
            assert!(taken_up(Some(true)));
            assert!(!taken_up(Some(false)));
        }

        #[test]
        fn a_call_from_an_older_build_refuses_nothing_new() {
            assert!(!begun(None));
            assert!(!taken_up(None));
        }
    }

    mod factory_resume {
        use super::*;

        fn status(answer: Result<Response, ApiError>) -> StatusCode {
            match answer {
                Ok(response) => response.status(),
                Err(error) => error.unlogged().1.status(),
            }
        }

        fn body(run: Option<&str>) -> Bytes {
            let mut body = serde_json::json!({
                "project": uuid::Uuid::from_u128(5).to_string(),
                "login": "rawphp",
                "model": "opus",
                "effort": "high",
                "message": {"line": "You were stopped as stuck."},
            });
            if let Some(run) = run {
                body["run"] = run.into();
            }
            Bytes::from(body.to_string())
        }

        #[tokio::test]
        async fn a_started_resume_answers_the_session_and_terminal() {
            let (session, terminal) = (SessionId::random(), TerminalId::random());
            let Ok(answer) = resume_answer(
                SessionId::random(),
                FactoryResumed::Started {
                    session,
                    terminal,
                    comment: Some(31),
                },
            ) else {
                panic!("a started resume is answered");
            };
            assert_eq!(answer.status(), StatusCode::OK);
            let bytes = axum::body::to_bytes(answer.into_body(), usize::MAX)
                .await
                .unwrap();
            let value: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(value["session"], session.to_string());
            assert_eq!(value["terminal"], terminal.to_string());
            assert_eq!(value["comment"], 31);
        }

        #[test]
        fn each_other_answer_has_its_own_status() {
            let id = SessionId::random();
            assert_eq!(
                status(resume_answer(id, FactoryResumed::Gone)),
                StatusCode::GONE
            );
            assert_eq!(
                status(resume_answer(id, FactoryResumed::Unknown)),
                StatusCode::NOT_FOUND
            );
            assert_eq!(
                status(resume_answer(id, FactoryResumed::Unrestored("why".into()))),
                StatusCode::CONFLICT
            );
        }

        #[tokio::test]
        async fn a_replacement_not_taken_up_is_unanswered_so_the_holder_asks_again() {
            let answer = resume_answer(
                SessionId::random(),
                FactoryResumed::NotTakenUp("no holder at https://bot:pw0123@github.com/a".into()),
            )
            .unwrap_or_else(IntoResponse::into_response);
            assert_eq!(answer.status(), StatusCode::SERVICE_UNAVAILABLE);
            let bytes = axum::body::to_bytes(answer.into_body(), usize::MAX)
                .await
                .unwrap();
            let value: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(value["reason"], UNANSWERED, "{value}");
            let said = value["error"].as_str().unwrap();
            assert!(said.contains("no holder"), "{said}");
            assert!(!said.contains("pw0123"), "{said}");
        }

        #[tokio::test]
        async fn a_resume_naming_no_run_is_400() {
            let dir = tempfile::tempdir().unwrap();
            let api = super::review_session::api(dir.path());
            let answer = resume(&api, SessionId::random(), &body(None), false).await;
            assert_eq!(status(answer), StatusCode::BAD_REQUEST);
        }

        #[tokio::test]
        async fn a_resume_of_a_session_the_machine_has_no_record_of_is_404() {
            let dir = tempfile::tempdir().unwrap();
            let api = super::review_session::api(dir.path());
            let run = Some("acme__widgets__2056__2");
            let answer = resume(&api, SessionId::random(), &body(run), false).await;
            assert_eq!(status(answer), StatusCode::NOT_FOUND);
        }
    }

    mod create_login {
        use super::*;

        fn body(login: Option<&str>) -> Bytes {
            let mut body = serde_json::json!({
                "machine": uuid::Uuid::from_u128(2).to_string(),
                "project": uuid::Uuid::from_u128(5).to_string(),
                "name": "fac/5-2",
                "checkout": {"kind": "commit", "sha": "0123456789abcdef0123456789abcdef01234567"},
                "setup": {"kind": "none"},
            });
            if let Some(login) = login {
                body["login"] = login.into();
            }
            Bytes::from(body.to_string())
        }

        #[test]
        fn a_create_reads_the_login_it_carries() {
            let Ok(create) = read::<Create>(&body(Some("rawphp"))) else {
                panic!("a create with a login is read");
            };
            assert_eq!(create.login.as_deref(), Some("rawphp"));
        }

        #[test]
        fn a_create_from_an_older_build_reads_with_no_login() {
            let Ok(create) = read::<Create>(&body(None)) else {
                panic!("a create with no login is read");
            };
            assert_eq!(create.login, None);
        }
    }

    mod turn_api_error {
        use super::*;

        fn text(api_error: Option<&str>) -> TurnText {
            TurnText {
                message: "API Error: Request rejected (429)".into(),
                question: None,
                api_error: api_error.map(str::to_owned),
            }
        }

        #[test]
        fn a_turn_that_ended_on_an_api_error_carries_it() {
            assert_eq!(
                turn_answer(text(Some("rate_limit"))),
                serde_json::json!({
                    "message": "API Error: Request rejected (429)",
                    "question": null,
                    "api_error": "rate_limit",
                })
            );
        }

        #[test]
        fn any_other_turn_has_no_api_error_field() {
            assert_eq!(
                turn_answer(text(None)),
                serde_json::json!({
                    "message": "API Error: Request rejected (429)",
                    "question": null,
                })
            );
        }
    }

    #[test]
    fn every_fleet_setting_has_a_refusal_sentence_of_its_own() {
        let Value::Object(fields) = serde_json::to_value(FactorySettings::default()).unwrap()
        else {
            panic!("the factory settings are not an object");
        };
        let sentences: std::collections::BTreeSet<String> = fields
            .keys()
            .map(|key| fleet_field_takes(key).unwrap_or_else(|| panic!("{key} has no sentence")))
            .collect();
        assert_eq!(sentences.len(), fields.len(), "{sentences:?}");
        assert_eq!(fleet_field_takes("not_a_setting"), None);
    }

    fn sent(line: &str, body: Option<&str>) -> Sent {
        Sent {
            line: line.to_owned(),
            body: body.map(str::to_owned),
        }
    }

    #[test]
    fn a_message_is_one_line_under_the_limit_and_a_body_that_fits() {
        let line = "/factory-build o/r#1 {body}";
        let message = sent(line, Some("the brief\n")).checked().ok().unwrap();
        assert_eq!(message.line, line);
        assert_eq!(message.body.as_deref(), Some("the brief\n"));
        let longest = "x".repeat(LINE_LIMIT - 1);
        assert!(sent(&longest, None).checked().is_ok());
        let full = "x".repeat(BODY_LIMIT);
        assert!(sent("{body}", Some(&full)).checked().is_ok());

        let too_long = "x".repeat(LINE_LIMIT);
        let too_big = "x".repeat(BODY_LIMIT + 1);
        for (line, body) in [
            (too_long.as_str(), None),
            ("", None),
            ("   ", None),
            ("one\ntwo", None),
            ("one\rtwo", None),
            ("nul\0", None),
            ("escape \u{1b}[2J", None),
            ("{body}", Some(too_big.as_str())),
            ("{body}", Some("nul\0")),
        ] {
            assert!(
                sent(line, body).checked().is_err(),
                "{line:?} {:?}",
                body.map(str::len)
            );
        }
    }

    #[test]
    fn a_model_or_effort_that_could_be_read_as_an_option_is_refused() {
        for good in ["high", "claude-opus-5-5", "max"] {
            assert!(one_word("an effort", good).is_ok(), "{good}");
        }
        for bad in ["", "-x", "--dangerously", "two words", "tab\there", "nl\n"] {
            assert!(one_word("an effort", bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn every_refused_send_is_409_with_its_reason_and_the_count_when_it_rose_or_was_read() {
        let cases = [
            (SendRefused::NotIdle, "not_idle"),
            (SendRefused::CountRose { now: 7 }, "count_rose"),
            (SendRefused::NoSuchSession, "no_such_session"),
            (SendRefused::BodyWithoutPath, "body_without_path"),
            (SendRefused::SecretsUnreadable, "secrets_unreadable"),
            (
                SendRefused::Failed {
                    reason: "https://u:secret@example.com/x".into(),
                    prompts: Some(4),
                },
                "failed",
            ),
            (
                SendRefused::Failed {
                    reason: "the count was not read".into(),
                    prompts: None,
                },
                "failed",
            ),
        ];
        for (refused, reason) in cases {
            let response = not_sent(&refused);
            assert_eq!(response.status(), StatusCode::CONFLICT, "{refused}");
            let body = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap()
                .block_on(axum::body::to_bytes(response.into_body(), usize::MAX))
                .unwrap();
            let answer: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(answer["reason"], reason, "{answer}");
            assert!(!answer.to_string().contains("secret@"), "{answer}");
            match refused {
                SendRefused::CountRose { now } => assert_eq!(answer["now"], now),
                _ => assert!(answer.get("now").is_none(), "{answer}"),
            }
            // A failed send names the count it read before it typed, or null when it read
            // none, so a resend can name it; no other refusal has one.
            match refused {
                SendRefused::Failed { prompts, .. } => {
                    assert_eq!(answer.get("prompts"), Some(&serde_json::json!(prompts)));
                }
                _ => assert!(answer.get("prompts").is_none(), "{answer}"),
            }
        }
    }

    #[test]
    fn a_url_whose_scheme_falls_just_before_the_cut_keeps_its_password_hidden() {
        // The URL's `https://` ends right where a cut to the last TAIL_LIMIT bytes would
        // start, so a tail cut first and hidden after would begin `u:s3cret@...`.
        let after = "u:s3cret@example.com/r.git\n";
        let end = "more output\n";
        let padding = "y".repeat(TAIL_LIMIT - after.len() - end.len());
        let filler = "x".repeat(TAIL_LIMIT);
        let fetched = format!("{filler}\nfatal: https://{after}{padding}{end}");
        assert_eq!(&fetched[fetched.len() - TAIL_LIMIT..][..after.len()], after);
        let shown = shown_tail(&fetched);
        assert!(!shown.contains("s3cret"), "{}", &shown[..80]);
        assert!(shown.len() <= TAIL_LIMIT);
        assert!(shown.ends_with("more output\n"));
        assert_eq!(shown_tail("short\n"), "short\n");
    }

    #[test]
    fn a_start_refused_for_what_its_caller_sent_or_an_end_is_4xx_and_any_other_stays_a_server_error()
     {
        let cases = [
            (
                SessionError::NoToken(NoToken::Unset {
                    login: "nobody".into(),
                }),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                SessionError::BodyWithoutPath,
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (SessionError::Ended, StatusCode::CONFLICT),
            (SessionError::NoAskpass, StatusCode::INTERNAL_SERVER_ERROR),
            (
                SessionError::SecretsUnreadable,
                StatusCode::INTERNAL_SERVER_ERROR,
            ),
        ];
        for (error, status) in cases {
            let said = error.to_string();
            assert_eq!(
                start_refused(error).into_response().status(),
                status,
                "{said}"
            );
        }
    }

    mod hidden_answer {
        use super::*;

        const SECRET: &str = "ghp_0123456789abcdefghij";

        fn hide(text: &str) -> String {
            text.replace(SECRET, "***")
        }

        #[test]
        fn a_test_text_key_that_hiding_changes_is_dropped_with_its_text() {
            let mut value = serde_json::json!({
                "text": format!("receipt {SECRET}"),
                "head": SECRET,
                "status": [format!("a/{SECRET}.rs")],
                "blobs": [format!("tests/{SECRET}.rs"), "tests/ok.rs"],
                "too_large": [format!("tests/{SECRET}.big")],
                "texts": {
                    format!("tests/{SECRET}.rs"): "body",
                    "tests/ok.rs": format!("fn ok() {{ \"{SECRET}\" }}"),
                },
            });

            hide_answer(&mut value, &hide).unwrap();

            let shown = value.to_string();
            assert!(!shown.contains(SECRET), "{shown}");
            assert_eq!(
                value["texts"],
                serde_json::json!({"tests/ok.rs": "fn ok() { \"***\" }"})
            );
            assert_eq!(value["head"], "***");
            assert_eq!(value["status"], serde_json::json!(["a/***.rs"]));
            assert_eq!(
                value["blobs"],
                serde_json::json!(["tests/***.rs", "tests/ok.rs"])
            );
            assert_eq!(value["too_large"], serde_json::json!(["tests/***.big"]));
        }

        #[test]
        fn an_unreadable_store_hides_nothing_and_is_an_error() {
            let unreadable = |_: &str| crate::secrets::HIDDEN_UNREADABLE.to_owned();
            let mut value = serde_json::json!({"texts": {"a": "b"}});

            assert!(hide_answer(&mut value, &unreadable).is_err());
            assert_eq!(value, serde_json::json!({"texts": {"a": "b"}}));
        }

        fn holding_the_secret() -> crate::api::test_secrets::Switch {
            let store = crate::api::test_secrets::Switch::default();
            store.set("github:softfac-bot", SECRET).unwrap();
            store
        }

        fn answer() -> Value {
            serde_json::json!({
                "text": format!("receipt {SECRET}"),
                "status": [format!("a/{SECRET}.rs")],
                "texts": {
                    format!("tests/{SECRET}.rs"): "body",
                    "tests/ok.rs": format!("fn ok() {{ \"{SECRET}\" }}"),
                },
            })
        }

        fn refused(answered: Result<Value, ApiError>) -> bool {
            matches!(
                answered,
                Err(ApiError::Rejected(StatusCode::SERVICE_UNAVAILABLE, why)) if !why.contains(SECRET)
            )
        }

        #[test]
        fn the_route_hides_a_held_secret_in_every_string_and_drops_a_key_it_changes() {
            let store = holding_the_secret();
            let before = store.reads();

            let Ok(shown) = hidden_files(answer(), Some(&store)) else {
                panic!("a readable store refused the answer");
            };

            assert_eq!(store.reads() - before, 1);

            assert!(!shown.to_string().contains(SECRET), "{shown}");
            assert_eq!(
                shown["texts"],
                serde_json::json!({"tests/ok.rs": "fn ok() { \"***\" }"})
            );
        }

        #[test]
        fn the_route_answers_503_and_shows_nothing_when_the_store_cannot_be_read() {
            let store = holding_the_secret();
            store.readable(false);

            assert!(refused(hidden_files(answer(), Some(&store))));
        }

        #[test]
        fn the_route_answers_503_and_shows_nothing_with_no_secret_store() {
            assert!(refused(hidden_files(answer(), None)));
        }
    }

    #[test]
    fn a_tail_is_cut_to_its_last_bytes_on_a_character_boundary() {
        let text = format!("é{}", "x".repeat(10));
        assert_eq!(crate::tail::tail_bytes(&text, 11), "x".repeat(10));
        assert_eq!(crate::tail::tail_bytes(&text, 12), text);
        assert_eq!(crate::tail::tail_bytes("short", TAIL_LIMIT), "short");
    }

    mod factory_file {
        use super::*;

        #[test]
        fn only_the_two_factory_files_are_named_and_a_commit_is_hex() {
            assert_eq!(
                factory_file_named(".factory/ac-receipt.txt"),
                Some(FactoryFile::AcReceipt)
            );
            assert_eq!(
                factory_file_named(".factory/review-result.txt"),
                Some(FactoryFile::ReviewResult)
            );
            assert_eq!(factory_file_named(".factory/other.txt"), None);
            assert_eq!(factory_file_named("../.factory/ac-receipt.txt"), None);
            assert!(is_commit_id("0123456789abcdef0123456789abcdef01234567"));
            assert!(!is_commit_id("abc123"));
            assert!(!is_commit_id("0123456789ABCDEF0123456789abcdef01234567"));
            assert!(is_commit_id(&"a".repeat(64)));
            assert!(!is_commit_id("0123456789abcdef0123456789abcdef0123456"));
            assert!(!is_commit_id("0123456789abcdef0123456789abcdef0123456g"));
            assert!(!is_commit_id(""));
            assert!(!is_commit_id("--all"));
            assert!(!is_commit_id("HEAD"));
            assert!(!is_commit_id(&"a".repeat(41)));
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
pub(super) mod review_session {
    use axum::http::StatusCode;
    use futures::future::BoxFuture;

    use super::*;
    use crate::sessions::{self, Sessions};
    use crate::sync::Conn;
    use crate::terminals::Terminals;
    use crate::workspaces::Workspaces;

    const TOKEN: &str = "ghs_routeTokenValue0123456789abcdefXYZ";
    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

    struct NoDial;

    impl crate::sync::Dialer for NoDial {
        fn dial(
            &self,
            _: &foundry_proto::settings::Machine,
        ) -> BoxFuture<'static, std::io::Result<Conn>> {
            Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
        }
    }

    pub(in crate::api) fn api(dir: &std::path::Path) -> Api {
        let me = MachineId::random();
        let store = Arc::new(Mutex::new(
            Store::open(dir.join("foundry.db")).expect("a store opens"),
        ));
        let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
        let terminals = Arc::new(Terminals::new(
            me,
            store.clone(),
            dir,
            dir.join("no-holder"),
        ));
        let workspaces = Arc::new(Workspaces::new(me, store.clone(), dir, terminals.clone()));
        let sessions = Arc::new(Sessions::new(
            me,
            store.clone(),
            terminals.clone(),
            dir,
            sessions::Config {
                codex: vec!["codex".into()],
                agy: vec!["agy".into()],
                grok: vec!["grok".into()],
                foundryd: "foundryd".into(),
                claude: vec!["claude".into()],
                claude_json: dir.join(".claude.json"),
                hook_port: 9,
                gateway_url: None,
                sandbox: None,
            },
        ));
        Api::new(store, peers, terminals, workspaces, sessions, Vec::new())
    }

    fn start_body(head: &str, token: &str, model: &str) -> Bytes {
        Bytes::from(
            serde_json::json!({
                "project": uuid::Uuid::from_u128(5).to_string(),
                "model": model,
                "effort": "high",
                "review": {
                    "repo": "rawphp/softfac", "pr": 12, "issue": 9, "attempt": 1, "k": 1,
                    "base": "main", "head": head, "title": "t", "body": "b",
                    "poster": "bot", "token": token,
                },
            })
            .to_string(),
        )
    }

    async fn answer(api: &Api, worker: Worker, body: Bytes) -> (StatusCode, String) {
        let response = here(api, worker, body).await;
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    #[tokio::test]
    async fn a_malformed_body_is_refused_with_a_fixed_sentence_that_quotes_nothing_sent() {
        let dir = tempfile::tempdir().unwrap();
        let api = api(dir.path());
        let id = WorkspaceId::random();
        for body in [
            serde_json::json!({"project": 1, "model": TOKEN, "effort": "high", "review": {}}),
            serde_json::json!({TOKEN: "x"}),
            serde_json::json!({"project": uuid::Uuid::from_u128(5).to_string(), "model": "m", "effort": "e", "review": {"token": [TOKEN]}}),
        ] {
            let (status, said) =
                answer(&api, Worker::Review(id), Bytes::from(body.to_string())).await;
            assert!(status.is_client_error(), "{status}");
            assert!(!said.contains(TOKEN), "{said}");
            let (status, said) =
                answer(&api, Worker::ReviewState(id), Bytes::from(body.to_string())).await;
            assert!(status.is_client_error(), "{status}");
            assert!(!said.contains(TOKEN), "{said}");
        }
    }

    #[tokio::test]
    async fn a_workspace_this_machine_does_not_own_is_404() {
        let dir = tempfile::tempdir().unwrap();
        let api = api(dir.path());
        let (status, said) = answer(
            &api,
            Worker::Review(WorkspaceId::random()),
            start_body(HEAD, TOKEN, "opus"),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{said}");
        assert!(!said.contains(TOKEN), "{said}");
    }

    #[tokio::test]
    async fn an_empty_token_a_bad_head_and_a_model_of_two_words_are_422() {
        let dir = tempfile::tempdir().unwrap();
        let api = api(dir.path());
        let id = WorkspaceId::random();
        for body in [
            start_body(HEAD, "", "opus"),
            start_body("abc123", TOKEN, "opus"),
            start_body(HEAD, TOKEN, "two words"),
            start_body(HEAD, TOKEN, "-opus"),
        ] {
            let (status, said) = answer(&api, Worker::Review(id), body).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{said}");
            assert!(!said.contains(TOKEN), "{said}");
        }
    }

    struct Held {
        prepares: std::sync::atomic::AtomicUsize,
        sessions: Arc<crate::sessions::Sessions>,
        ends_at_prepare: std::sync::Mutex<Vec<u64>>,
        not_ready: std::sync::atomic::AtomicBool,
        reviews: std::path::PathBuf,
    }

    impl crate::api::review_round::RoundHost for Held {
        fn prepare(
            &self,
            workspace: WorkspaceId,
            _: crate::workspaces::ReviewSetup,
        ) -> BoxFuture<'static, Result<std::path::PathBuf, crate::api::review_round::Unprepared>>
        {
            crate::lock::lock(&self.ends_at_prepare).push(self.sessions.factory_ends(workspace));
            self.prepares
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self.not_ready.load(std::sync::atomic::Ordering::SeqCst) {
                return Box::pin(async {
                    Err(crate::api::review_round::Unprepared::NotReady(
                        "the machine has no gateway key".to_owned(),
                    ))
                });
            }
            Box::pin(futures::future::pending())
        }

        fn env(
            &self,
            _: String,
        ) -> BoxFuture<'static, Result<Vec<(String, String)>, crate::api::review_round::Unprepared>>
        {
            Box::pin(futures::future::pending())
        }

        fn program(&self) -> std::path::PathBuf {
            "foundryd".into()
        }

        fn reviews(&self) -> std::path::PathBuf {
            self.reviews.clone()
        }

        fn start(
            &self,
            _: WorkspaceId,
            _: crate::sessions::factory::GateStart,
            _: crate::factory::messages::Message,
            _: Arc<std::sync::atomic::AtomicBool>,
        ) -> BoxFuture<'static, Result<SessionId, String>> {
            Box::pin(futures::future::pending())
        }

        fn send(
            &self,
            _: SessionId,
            _: crate::factory::messages::Message,
        ) -> BoxFuture<'static, Result<u64, crate::sessions::factory::SendRefused>> {
            Box::pin(futures::future::pending())
        }

        fn end(&self, _: WorkspaceId) -> BoxFuture<'static, ()> {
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

    fn owned(dir: &std::path::Path) -> (Api, Arc<Held>, WorkspaceId) {
        let mut api = api(dir);
        let held = Arc::new(Held {
            prepares: std::sync::atomic::AtomicUsize::new(0),
            sessions: api.sessions.clone(),
            ends_at_prepare: std::sync::Mutex::default(),
            not_ready: std::sync::atomic::AtomicBool::new(false),
            reviews: dir.join("reviews"),
        });
        api.rounds = crate::api::review_round::Rounds::new(held.clone());
        let id = WorkspaceId::random();
        let me = api.peers.me();
        let record = foundry_proto::record::AnyRecord::Workspace(foundry_proto::record::Record {
            owner: me,
            version: 1,
            deleted: false,
            body: foundry_proto::record::Workspace {
                id,
                project: ProjectId(uuid::Uuid::from_u128(5)),
                name: "fac/9-1-g1".into(),
                branch: String::new(),
                base: "main".into(),
                setup: None,
            },
        });
        crate::lock::lock(&api.store).apply(&record, me).unwrap();
        (api, held, id)
    }

    fn prepares(held: &Held) -> usize {
        held.prepares.load(std::sync::atomic::Ordering::SeqCst)
    }

    async fn prepared(held: &Held, count: usize) {
        for _ in 0..200 {
            if prepares(held) >= count {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    }

    #[tokio::test]
    async fn a_start_on_an_owned_workspace_is_202_and_begins_one_round_per_head_and_k() {
        let dir = tempfile::tempdir().unwrap();
        let (api, held, id) = owned(dir.path());
        let (status, said) =
            answer(&api, Worker::Review(id), start_body(HEAD, TOKEN, "opus")).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{said}");
        assert!(api.rounds.has(id, HEAD, 1));
        let (status, _) = answer(&api, Worker::Review(id), start_body(HEAD, TOKEN, "opus")).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        tokio::task::yield_now().await;
        assert_eq!(prepares(&held), 1);
    }

    #[tokio::test]
    async fn a_start_for_a_new_head_stops_the_old_round_and_begins_another() {
        let dir = tempfile::tempdir().unwrap();
        let (api, held, id) = owned(dir.path());
        answer(&api, Worker::Review(id), start_body(HEAD, TOKEN, "opus")).await;
        prepared(&held, 1).await;
        let other = "89abcdef0123456789abcdef0123456789abcdef";
        let (status, said) =
            answer(&api, Worker::Review(id), start_body(other, TOKEN, "opus")).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{said}");
        assert!(api.rounds.has(id, other, 1));
        assert!(!api.rounds.has(id, HEAD, 1));
        prepared(&held, 2).await;
        assert_eq!(prepares(&held), 2);
    }

    #[tokio::test]
    async fn ending_a_workspaces_factory_sessions_stops_its_review_round() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _held, id) = owned(dir.path());
        answer(&api, Worker::Review(id), start_body(HEAD, TOKEN, "opus")).await;
        assert!(api.rounds.has(id, HEAD, 1));
        let (status, said) = answer(&api, Worker::End(id), Bytes::new()).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{said}");
        assert!(!api.rounds.has(id, HEAD, 1));
        assert_eq!(
            api.rounds.state(id, HEAD),
            crate::factory::worker::ReviewState::Lost
        );
    }

    #[tokio::test]
    async fn a_review_start_ends_the_workspaces_factory_sessions_before_prepare_runs() {
        let dir = tempfile::tempdir().unwrap();
        let (api, held, id) = owned(dir.path());
        assert_eq!(api.sessions.factory_ends(id), 0);
        let (status, said) =
            answer(&api, Worker::Review(id), start_body(HEAD, TOKEN, "opus")).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{said}");
        for _ in 0..100 {
            if prepares(&held) == 1 {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(*crate::lock::lock(&held.ends_at_prepare), [1]);
    }

    #[tokio::test]
    async fn archiving_a_workspace_stops_its_review_round() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _held, id) = owned(dir.path());
        answer(&api, Worker::Review(id), start_body(HEAD, TOKEN, "opus")).await;
        assert!(api.rounds.has(id, HEAD, 1));
        let archived = crate::api::actions::archive_workspace(
            axum::extract::State(api.clone()),
            axum::extract::Path(id.to_string()),
            Bytes::from(serde_json::json!({"force": true}).to_string()),
        )
        .await;
        let status = match archived {
            Ok(reply) => reply.status(),
            Err(error) => axum::response::IntoResponse::into_response(error).status(),
        };
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(!api.rounds.has(id, HEAD, 1));
        assert_eq!(
            api.rounds.state(id, HEAD),
            crate::factory::worker::ReviewState::Lost
        );
    }

    #[tokio::test]
    async fn a_round_no_longer_held_is_done_when_the_result_file_names_its_commit() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _held, id) = owned(dir.path());
        let state = |commit: &str| {
            let api = api.clone();
            let body = Bytes::from(serde_json::json!({"commit": commit}).to_string());
            async move {
                let (status, said) = answer(&api, Worker::ReviewState(id), body).await;
                assert_eq!(status, StatusCode::OK, "{said}");
                serde_json::from_str::<Value>(&said).unwrap()["state"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            }
        };
        assert_eq!(state(HEAD).await, "lost");
        let worktree = api.workspaces.worktree(id).await.unwrap();
        let result = worktree.join(crate::workspaces::REVIEW_RESULT);
        std::fs::create_dir_all(result.parent().unwrap()).unwrap();
        std::fs::write(&result, format!("commit: {HEAD}\nexit: 0\n")).unwrap();
        assert_eq!(state(HEAD).await, "done");
        let other = "89abcdef0123456789abcdef0123456789abcdef";
        assert_eq!(state(other).await, "lost");
        std::fs::write(&result, "not a result file\n").unwrap();
        assert_eq!(state(HEAD).await, "lost");
        std::fs::remove_file(&result).unwrap();
        let outside = dir.path().join("outside.txt");
        std::fs::write(&outside, format!("commit: {HEAD}\nexit: 0\n")).unwrap();
        std::os::unix::fs::symlink(&outside, &result).unwrap();
        assert_eq!(state(HEAD).await, "lost");
        std::fs::remove_file(&result).unwrap();
        std::fs::write(&result, format!("commit: {HEAD}\nexit: 0\n")).unwrap();
        answer(&api, Worker::Review(id), start_body(HEAD, TOKEN, "opus")).await;
        assert!(api.rounds.has(id, HEAD, 1));
        assert_ne!(state(HEAD).await, "done");
    }

    mod review_session_reasons {
        use super::*;

        #[tokio::test]
        async fn a_lost_round_answers_its_state_with_the_workers_sentence() {
            let dir = tempfile::tempdir().unwrap();
            let (api, held, id) = owned(dir.path());
            held.not_ready
                .store(true, std::sync::atomic::Ordering::SeqCst);
            answer(&api, Worker::Review(id), start_body(HEAD, TOKEN, "opus")).await;
            let body = Bytes::from(serde_json::json!({"commit": HEAD}).to_string());
            let mut said = Value::Null;
            for _ in 0..1_000 {
                let (status, text) = answer(&api, Worker::ReviewState(id), body.clone()).await;
                assert_eq!(status, StatusCode::OK, "{text}");
                said = serde_json::from_str(&text).unwrap();
                if said["state"] == "lost" {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            assert_eq!(
                said,
                serde_json::json!({"state": "lost", "why": "the machine has no gateway key"})
            );
        }

        #[tokio::test]
        async fn a_running_round_answers_its_state_with_no_why() {
            let dir = tempfile::tempdir().unwrap();
            let (api, _held, id) = owned(dir.path());
            answer(&api, Worker::Review(id), start_body(HEAD, TOKEN, "opus")).await;
            let body = Bytes::from(serde_json::json!({"commit": HEAD}).to_string());
            let (status, text) = answer(&api, Worker::ReviewState(id), body).await;
            assert_eq!(status, StatusCode::OK, "{text}");
            assert_eq!(
                serde_json::from_str::<Value>(&text).unwrap(),
                serde_json::json!({"state": "running"})
            );
        }
    }

    #[tokio::test]
    async fn a_result_file_that_cannot_be_read_is_an_error_not_lost() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _held, id) = owned(dir.path());
        let worktree = api.workspaces.worktree(id).await.unwrap();
        std::fs::create_dir_all(worktree.join(crate::workspaces::REVIEW_RESULT)).unwrap();
        let body = Bytes::from(serde_json::json!({"commit": HEAD}).to_string());
        let (status, said) = answer(&api, Worker::ReviewState(id), body).await;
        assert!(status.is_server_error(), "{status} {said}");
    }

    #[tokio::test]
    async fn a_review_start_removes_stale_result_files_before_it_answers() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _held, id) = owned(dir.path());
        let worktree = api.workspaces.worktree(id).await.unwrap();
        let files = [
            worktree.join(crate::workspaces::REVIEW_RESULT),
            worktree.join(crate::workspaces::REVIEW_REVIEWED),
        ];
        std::fs::create_dir_all(files[0].parent().unwrap()).unwrap();
        for file in &files {
            std::fs::write(file, format!("commit: {HEAD}\nexit: 0\n")).unwrap();
        }
        let (status, said) =
            answer(&api, Worker::Review(id), start_body(HEAD, TOKEN, "opus")).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{said}");
        for file in &files {
            assert!(!file.exists(), "{}", file.display());
        }
    }

    #[tokio::test]
    async fn the_review_routes_take_a_commit_by_the_one_commit_id_rule() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _held, id) = owned(dir.path());
        let upper = HEAD.to_ascii_uppercase();
        let long = "a".repeat(64);
        for (commit, ok) in [(upper.as_str(), false), (long.as_str(), true)] {
            assert_eq!(crate::workspaces::is_commit_id(commit), ok, "{commit}");
            let (status, said) =
                answer(&api, Worker::Review(id), start_body(commit, TOKEN, "opus")).await;
            let accepted = status == StatusCode::ACCEPTED;
            assert_eq!(accepted, ok, "{commit}: {status} {said}");
            let body = Bytes::from(serde_json::json!({"commit": commit}).to_string());
            let (status, said) = answer(&api, Worker::ReviewState(id), body).await;
            assert_eq!(status == StatusCode::OK, ok, "{commit}: {status} {said}");
        }
    }

    #[tokio::test]
    async fn the_state_of_a_commit_with_no_round_is_lost_and_a_bad_commit_is_422() {
        let dir = tempfile::tempdir().unwrap();
        let api = api(dir.path());
        let id = WorkspaceId::random();
        let (status, said) = answer(
            &api,
            Worker::ReviewState(id),
            Bytes::from(serde_json::json!({"commit": HEAD}).to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{said}");
        assert_eq!(
            serde_json::from_str::<Value>(&said).unwrap(),
            serde_json::json!({"state": "lost"})
        );
        let (status, _) = answer(
            &api,
            Worker::ReviewState(id),
            Bytes::from(serde_json::json!({"commit": "HEAD"}).to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod arbiter {
    use axum::http::StatusCode;

    use super::*;
    use crate::api::arbiter::RESULT_PATH;

    const TOKEN: &str = "ghs_arbiterRouteToken0123456789abcdefXYZ";
    pub(super) const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
    const BASE: &str = "89abcdef0123456789abcdef0123456789abcdef";

    struct NoDial;

    impl crate::sync::Dialer for NoDial {
        fn dial(
            &self,
            _: &foundry_proto::settings::Machine,
        ) -> futures::future::BoxFuture<'static, std::io::Result<crate::sync::Conn>> {
            Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
        }
    }

    pub(super) fn owned(dir: &std::path::Path) -> (Api, WorkspaceId) {
        let me = MachineId::random();
        let store = Arc::new(Mutex::new(
            Store::open(dir.join("foundry.db")).expect("a store opens"),
        ));
        let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
        let terminals = Arc::new(crate::terminals::Terminals::new(
            me,
            store.clone(),
            dir,
            dir.join("no-holder"),
        ));
        let workspaces = Arc::new(crate::workspaces::Workspaces::new(
            me,
            store.clone(),
            dir,
            terminals.clone(),
        ));
        let sessions = Arc::new(crate::sessions::Sessions::new(
            me,
            store.clone(),
            terminals.clone(),
            dir,
            crate::sessions::Config {
                codex: vec!["codex".into()],
                agy: vec!["agy".into()],
                grok: vec!["grok".into()],
                foundryd: "foundryd".into(),
                claude: vec!["claude".into()],
                claude_json: dir.join(".claude.json"),
                hook_port: 9,
                gateway_url: None,
                sandbox: None,
            },
        ));
        let mut api = Api::new(store, peers, terminals, workspaces, sessions, Vec::new());
        api.secrets = Some(Arc::new(crate::secrets::MemorySecrets::default()));
        let id = WorkspaceId::random();
        let record = foundry_proto::record::AnyRecord::Workspace(foundry_proto::record::Record {
            owner: me,
            version: 1,
            deleted: false,
            body: foundry_proto::record::Workspace {
                id,
                project: ProjectId(uuid::Uuid::from_u128(5)),
                name: "fac/9-1-g1".into(),
                branch: String::new(),
                base: "main".into(),
                setup: None,
            },
        });
        crate::lock::lock(&api.store).apply(&record, me).unwrap();
        (api, id)
    }

    pub(super) fn start(change: impl FnOnce(&mut Value)) -> Bytes {
        let mut body = serde_json::json!({
            "project": uuid::Uuid::from_u128(5).to_string(),
            "effort": "high",
            "token": TOKEN,
            "login": "foundry-arbiter",
            "repo": "rawphp/softfac",
            "pull_request": 12,
            "issue_body": "Make the widget turn.",
            "title": "feat: the widget turns",
            "pull_request_body": "Closes #9",
            "findings": ["f1 | blocker | src/a.rs:3 | b is unused | remove b"],
            "message": "f1 is wrong",
            "base": BASE,
            "head": HEAD,
            "run": "9-1-a1",
        });
        change(&mut body);
        Bytes::from(body.to_string())
    }

    pub(super) fn state(commit: &str) -> Bytes {
        Bytes::from(serde_json::json!({ "commit": commit }).to_string())
    }

    pub(super) async fn answer(api: &Api, worker: Worker, body: Bytes) -> (StatusCode, String) {
        let response = here(api, worker, body).await;
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    pub(super) async fn archive(api: &Api, id: WorkspaceId, force: bool) -> StatusCode {
        crate::api::actions::archive_workspace(
            axum::extract::State(api.clone()),
            axum::extract::Path(id.to_string()),
            Bytes::from(serde_json::json!({ "force": force }).to_string()),
        )
        .await
        .unwrap_or_else(IntoResponse::into_response)
        .status()
    }

    pub(super) fn git(dir: &std::path::Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    pub(super) async fn a_repo_in(api: &Api, id: WorkspaceId) -> (std::path::PathBuf, String) {
        let worktree = api.workspaces.worktree(id).await.unwrap();
        std::fs::create_dir_all(&worktree).unwrap();
        git(&worktree, &["init", "-q", "-b", "main"]);
        std::fs::write(worktree.join(".gitignore"), ".factory/\n").unwrap();
        std::fs::write(worktree.join("a.rs"), "fn a() {}\n").unwrap();
        git(&worktree, &["add", "."]);
        git(&worktree, &["commit", "-q", "-m", "one"]);
        let head = git(&worktree, &["rev-parse", "HEAD"]);
        (worktree, head)
    }

    #[tokio::test]
    async fn a_start_on_an_owned_workspace_is_202_and_begins_one_ruling_per_run_and_head() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());

        let (status, said) = answer(&api, Worker::Arbiter(id), start(|_| {})).await;

        assert_eq!(status, StatusCode::ACCEPTED, "{said}");
        assert!(api.arbiters.has(id, "9-1-a1", HEAD));
        assert!(!said.contains(TOKEN));
    }

    #[tokio::test]
    async fn a_start_with_no_token_is_taken_so_the_ruling_can_name_the_missing_token() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());

        let (status, said) = answer(
            &api,
            Worker::Arbiter(id),
            start(|body| body["token"] = "".into()),
        )
        .await;

        assert_eq!(status, StatusCode::ACCEPTED, "{said}");
    }

    #[tokio::test]
    async fn a_workspace_this_machine_does_not_own_is_404() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _) = owned(dir.path());

        let (status, said) =
            answer(&api, Worker::Arbiter(WorkspaceId::random()), start(|_| {})).await;

        assert_eq!(status, StatusCode::NOT_FOUND, "{said}");
        assert!(!said.contains(TOKEN), "{said}");
    }

    #[tokio::test]
    async fn a_bad_head_base_run_repo_effort_or_finding_is_422() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        type Change = Box<dyn Fn(&mut Value)>;
        let bad: Vec<Change> = vec![
            Box::new(|body| body["head"] = "abc123".into()),
            Box::new(|body| body["base"] = "main".into()),
            Box::new(|body| body["run"] = "9-1".into()),
            Box::new(|body| body["run"] = "9-1-g1".into()),
            Box::new(|body| body["repo"] = "not a repo".into()),
            Box::new(|body| body["effort"] = "two words".into()),
            Box::new(|body| body["findings"] = serde_json::json!([])),
            Box::new(|body| body["findings"] = serde_json::json!(["f1 has no fields"])),
        ];
        for change in bad {
            let (status, said) = answer(&api, Worker::Arbiter(id), start(change)).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{said}");
            assert!(!said.contains(TOKEN), "{said}");
        }
        assert!(!api.arbiters.has(id, "9-1-a1", HEAD));
    }

    #[tokio::test]
    async fn a_malformed_body_is_refused_with_a_fixed_sentence_that_quotes_nothing_sent() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        for body in [
            start(|body| body[TOKEN] = "x".into()),
            start(|body| body["pull_request"] = TOKEN.into()),
            Bytes::from(serde_json::json!({ "commit": [TOKEN] }).to_string()),
        ] {
            for worker in [Worker::Arbiter(id), Worker::ArbiterState(id)] {
                let (status, said) = answer(&api, worker, body.clone()).await;
                assert!(status.is_client_error(), "{status}");
                assert!(!said.contains(TOKEN), "{said}");
            }
        }
    }

    #[tokio::test]
    async fn the_state_with_no_ruling_and_no_workspace_is_lost_and_a_bad_commit_is_422() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _) = owned(dir.path());
        let id = WorkspaceId::random();

        let (status, said) = answer(&api, Worker::ArbiterState(id), state(HEAD)).await;

        assert_eq!(status, StatusCode::OK, "{said}");
        assert_eq!(
            serde_json::from_str::<Value>(&said).unwrap()["state"],
            "lost"
        );
        let (status, _) = answer(&api, Worker::ArbiterState(id), state("HEAD")).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[tokio::test]
    async fn after_a_restart_a_result_that_names_the_head_is_done_with_its_text_head_and_status() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        let (worktree, head) = a_repo_in(&api, id).await;
        std::fs::create_dir_all(worktree.join(".factory")).unwrap();
        let result = format!("head {head}\nruling f1 wrong: b is used\ncomment https://x/1\n");
        std::fs::write(worktree.join(RESULT_PATH), &result).unwrap();
        std::fs::write(worktree.join("a.rs"), "fn a() { }\n").unwrap();

        let (status, said) = answer(&api, Worker::ArbiterState(id), state(&head)).await;

        assert_eq!(status, StatusCode::OK, "{said}");
        let read: crate::factory::worker::RulingRead = serde_json::from_str(&said).unwrap();
        assert_eq!(read.state, crate::factory::worker::RulingState::Done);
        assert_eq!(read.result.as_deref(), Some(result.as_str()));
        assert_eq!(read.head, head);
        assert_eq!(read.status, vec!["a.rs".to_owned()]);
    }

    #[tokio::test]
    async fn a_results_transcript_is_answered_beside_a_result_that_does_not_hold_it() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        let (worktree, head) = a_repo_in(&api, id).await;
        std::fs::create_dir_all(worktree.join(".factory")).unwrap();
        std::fs::write(
            worktree.join(RESULT_PATH),
            format!("head {head}\nrun 9-1-a1\ntranscript /t/r.jsonl\nruling f1 wrong: no\n"),
        )
        .unwrap();

        let (status, said) = answer(&api, Worker::ArbiterState(id), state(&head)).await;

        assert_eq!(status, StatusCode::OK, "{said}");
        let read: crate::factory::worker::RulingRead = serde_json::from_str(&said).unwrap();
        assert_eq!(read.transcript.as_deref(), Some("/t/r.jsonl"));
        assert_eq!(
            read.result,
            Some(format!("head {head}\nrun 9-1-a1\nruling f1 wrong: no\n"))
        );
    }

    #[tokio::test]
    async fn after_a_restart_a_result_for_another_head_or_none_is_lost() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        let (worktree, head) = a_repo_in(&api, id).await;

        let (_, said) = answer(&api, Worker::ArbiterState(id), state(&head)).await;
        let read: crate::factory::worker::RulingRead = serde_json::from_str(&said).unwrap();
        assert_eq!(
            read.state,
            crate::factory::worker::RulingState::Lost,
            "{said}"
        );
        assert_eq!(read.result, None);

        std::fs::create_dir_all(worktree.join(".factory")).unwrap();
        std::fs::write(worktree.join(RESULT_PATH), format!("head {BASE}\n")).unwrap();
        let (_, said) = answer(&api, Worker::ArbiterState(id), state(&head)).await;
        let read: crate::factory::worker::RulingRead = serde_json::from_str(&said).unwrap();
        assert_eq!(
            read.state,
            crate::factory::worker::RulingState::Lost,
            "{said}"
        );
        assert_eq!(read.result, None);
        assert_eq!(read.head, head);
    }

    #[tokio::test]
    async fn the_state_answer_hides_a_secret_in_the_result() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        let (worktree, head) = a_repo_in(&api, id).await;
        std::fs::create_dir_all(worktree.join(".factory")).unwrap();
        std::fs::write(
            worktree.join(RESULT_PATH),
            format!("head {head}\nruling f1 wrong: see https://bot:pw0123@github.com/a\n"),
        )
        .unwrap();

        let (status, said) = answer(&api, Worker::ArbiterState(id), state(&head)).await;

        assert_eq!(status, StatusCode::OK, "{said}");
        assert!(!said.contains("pw0123"), "{said}");
    }

    #[tokio::test]
    async fn ending_the_workspace_stops_its_ruling() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        answer(&api, Worker::Arbiter(id), start(|_| {})).await;
        assert!(api.arbiters.has(id, "9-1-a1", HEAD));

        let (status, said) = answer(&api, Worker::End(id), Bytes::new()).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{said}");
        assert!(!api.arbiters.has(id, "9-1-a1", HEAD));
    }

    #[tokio::test]
    async fn archiving_a_workspace_stops_its_ruling() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _held, id) = held(dir.path());
        answer(&api, Worker::Arbiter(id), start(|_| {})).await;
        assert!(api.arbiters.has(id, "9-1-a1", HEAD));

        assert_eq!(archive(&api, id, true).await, StatusCode::NO_CONTENT);

        assert!(!api.arbiters.has(id, "9-1-a1", HEAD));
    }

    pub(super) struct Held {
        go: tokio::sync::Notify,
        elsewhere: std::path::PathBuf,
    }

    impl crate::api::session_job::SessionHost<crate::api::arbiter::Arbiter> for Arc<Held> {
        fn prepare(
            &self,
            _: WorkspaceId,
            _: crate::api::arbiter::Files,
        ) -> futures::future::BoxFuture<
            'static,
            Result<std::path::PathBuf, crate::api::session_job::Unprepared>,
        > {
            let held = self.clone();
            Box::pin(async move {
                held.go.notified().await;
                Ok(held.elsewhere.clone())
            })
        }

        fn start(
            &self,
            _: WorkspaceId,
            _: crate::sessions::factory::ArbiterStart,
            _: crate::factory::messages::Message,
            _: Arc<std::sync::atomic::AtomicBool>,
        ) -> futures::future::BoxFuture<'static, Result<SessionId, String>> {
            Box::pin(futures::future::pending())
        }

        fn look(
            &self,
            _: SessionId,
        ) -> futures::future::BoxFuture<'static, crate::api::session_job::Look> {
            Box::pin(futures::future::pending())
        }

        fn transcript(&self, _: SessionId) -> Option<String> {
            None
        }

        fn end(&self, _: WorkspaceId) -> futures::future::BoxFuture<'static, ()> {
            Box::pin(async {})
        }
    }

    struct Waits;

    impl crate::api::review_round::RoundHost for Waits {
        fn prepare(
            &self,
            _: WorkspaceId,
            _: ReviewSetup,
        ) -> futures::future::BoxFuture<
            'static,
            Result<std::path::PathBuf, crate::api::review_round::Unprepared>,
        > {
            Box::pin(futures::future::pending())
        }

        fn env(
            &self,
            _: String,
        ) -> futures::future::BoxFuture<
            'static,
            Result<Vec<(String, String)>, crate::api::review_round::Unprepared>,
        > {
            Box::pin(futures::future::pending())
        }

        fn program(&self) -> std::path::PathBuf {
            "foundryd".into()
        }

        fn reviews(&self) -> std::path::PathBuf {
            "reviews".into()
        }

        fn start(
            &self,
            _: WorkspaceId,
            _: GateStart,
            _: crate::factory::messages::Message,
            _: Arc<std::sync::atomic::AtomicBool>,
        ) -> futures::future::BoxFuture<'static, Result<SessionId, String>> {
            Box::pin(futures::future::pending())
        }

        fn send(
            &self,
            _: SessionId,
            _: crate::factory::messages::Message,
        ) -> futures::future::BoxFuture<'static, Result<u64, SendRefused>> {
            Box::pin(futures::future::pending())
        }

        fn end(&self, _: WorkspaceId) -> futures::future::BoxFuture<'static, ()> {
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

    pub(super) fn held(dir: &std::path::Path) -> (Api, Arc<Held>, WorkspaceId) {
        let (mut api, id) = owned(dir);
        let elsewhere = dir.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let held = Arc::new(Held {
            go: tokio::sync::Notify::new(),
            elsewhere,
        });
        api.arbiters = crate::api::arbiter::Rulings::new(Arc::new(held.clone()));
        api.rounds = crate::api::review_round::Rounds::new(Arc::new(Waits));
        (api, held, id)
    }

    pub(super) fn review_body() -> Bytes {
        Bytes::from(
            serde_json::json!({
                "project": uuid::Uuid::from_u128(5).to_string(),
                "model": "opus",
                "effort": "high",
                "review": {
                    "repo": "rawphp/softfac", "pr": 12, "issue": 9, "attempt": 1, "k": 1,
                    "base": "main", "head": HEAD, "title": "t", "body": "b",
                    "poster": "bot", "token": TOKEN,
                },
            })
            .to_string(),
        )
    }

    async fn read_state(api: &Api, id: WorkspaceId, head: &str) -> (StatusCode, String) {
        answer(api, Worker::ArbiterState(id), state(head)).await
    }

    mod codex_builds_tests;

    mod ruling_stop {
        use super::*;

        fn stop_said(said: &str) -> String {
            let read: Value = serde_json::from_str(said).unwrap();
            read["stop"].as_str().unwrap_or_default().to_owned()
        }

        #[tokio::test]
        async fn stopping_a_running_ruling_answers_before_post_and_ends_it() {
            let dir = tempfile::tempdir().unwrap();
            let (api, _held, id) = held(dir.path());
            answer(&api, Worker::Arbiter(id), start(|_| {})).await;
            assert!(api.arbiters.running(id, HEAD));
            let ended = api.sessions.factory_ends(id);

            let (status, said) = answer(&api, Worker::ArbiterStop(id), Bytes::new()).await;

            assert_eq!(status, StatusCode::OK, "{said}");
            assert_eq!(stop_said(&said), "before_post", "{said}");
            assert!(!api.arbiters.running(id, HEAD));
            assert_eq!(api.sessions.factory_ends(id), ended + 1);
            assert!(!said.contains(TOKEN), "{said}");
        }

        #[tokio::test]
        async fn stopping_a_workspace_with_no_ruling_answers_before_post() {
            let dir = tempfile::tempdir().unwrap();
            let (api, id) = owned(dir.path());

            let (status, said) = answer(&api, Worker::ArbiterStop(id), Bytes::new()).await;

            assert_eq!(status, StatusCode::OK, "{said}");
            assert_eq!(stop_said(&said), "before_post", "{said}");
        }

        #[tokio::test]
        async fn a_start_after_a_stop_before_the_post_is_refused_as_stopped() {
            let dir = tempfile::tempdir().unwrap();
            let (api, _held, id) = held(dir.path());
            answer(&api, Worker::Arbiter(id), start(|_| {})).await;
            answer(&api, Worker::ArbiterStop(id), Bytes::new()).await;

            let (status, said) = answer(&api, Worker::Arbiter(id), start(|_| {})).await;

            assert_eq!(status, StatusCode::CONFLICT, "{said}");
            let read: Value = serde_json::from_str(&said).unwrap();
            assert_eq!(
                read["error"],
                crate::factory::arbiter::RULING_STOPPED,
                "{said}"
            );
            assert!(!said.contains(TOKEN), "{said}");
            assert!(!api.arbiters.running(id, HEAD));
        }

        #[tokio::test]
        async fn stopping_a_workspace_this_machine_does_not_own_is_404() {
            let dir = tempfile::tempdir().unwrap();
            let (api, _) = owned(dir.path());

            let (status, said) = answer(
                &api,
                Worker::ArbiterStop(WorkspaceId::random()),
                Bytes::new(),
            )
            .await;

            assert_eq!(status, StatusCode::NOT_FOUND, "{said}");
        }
    }

    mod one_job_per_workspace {
        use super::*;

        #[tokio::test]
        async fn a_ruling_on_the_head_is_running_even_beside_a_result_that_names_the_head() {
            let dir = tempfile::tempdir().unwrap();
            let (api, _held, id) = held(dir.path());
            let (worktree, head) = a_repo_in(&api, id).await;
            std::fs::create_dir_all(worktree.join(".factory")).unwrap();
            std::fs::write(
                worktree.join(RESULT_PATH),
                format!("head {head}\nfailed timed-out\n"),
            )
            .unwrap();
            let (status, said) = answer(
                &api,
                Worker::Arbiter(id),
                start(|body| body["head"] = head.clone().into()),
            )
            .await;
            assert_eq!(status, StatusCode::ACCEPTED, "{said}");

            let (status, said) = read_state(&api, id, &head).await;

            assert_eq!(status, StatusCode::OK, "{said}");
            let read: crate::factory::worker::RulingRead = serde_json::from_str(&said).unwrap();
            assert_eq!(read.state, crate::factory::worker::RulingState::Running);
            assert_eq!(read.result, None);
        }

        #[tokio::test]
        async fn a_git_read_that_fails_is_503() {
            let dir = tempfile::tempdir().unwrap();
            let (api, id) = owned(dir.path());
            let (worktree, head) = a_repo_in(&api, id).await;
            std::fs::remove_dir_all(worktree.join(".git")).unwrap();
            std::fs::write(worktree.join(".git"), "gitdir: /nowhere/at/all\n").unwrap();

            let (status, said) = read_state(&api, id, &head).await;

            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{said}");
        }

        #[tokio::test]
        async fn a_ruling_that_ends_while_the_file_is_read_answers_running_not_lost() {
            let dir = tempfile::tempdir().unwrap();
            let (api, held, id) = held(dir.path());
            let (_, head) = a_repo_in(&api, id).await;
            answer(
                &api,
                Worker::Arbiter(id),
                start(|body| {
                    body["head"] = head.clone().into();
                    body["token"] = "".into();
                }),
            )
            .await;
            assert!(api.arbiters.running(id, &head));
            let (unlock, locked) = tokio::sync::oneshot::channel::<()>();
            let (taken, take) = tokio::sync::oneshot::channel::<()>();
            let workspaces = api.workspaces.clone();
            let lock = tokio::spawn(async move {
                workspaces
                    .start_in(id, move |_| async move {
                        taken.send(()).unwrap();
                        locked.await.ok();
                        Ok::<_, ApiError>(())
                    })
                    .await
            });
            take.await.unwrap();
            let asking = {
                let (api, head) = (api.clone(), head.clone());
                tokio::spawn(async move { read_state(&api, id, &head).await })
            };
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            held.go.notify_one();
            for _ in 0..200 {
                if !api.arbiters.running(id, &head) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            assert!(!api.arbiters.running(id, &head));
            unlock.send(()).unwrap();
            assert!(lock.await.unwrap().is_ok());

            let (status, said) = asking.await.unwrap();

            assert_eq!(status, StatusCode::OK, "{said}");
            let read: crate::factory::worker::RulingRead = serde_json::from_str(&said).unwrap();
            assert_eq!(read.state, crate::factory::worker::RulingState::Running);
        }

        #[tokio::test]
        async fn a_start_for_another_run_replaces_the_running_ruling() {
            let dir = tempfile::tempdir().unwrap();
            let (api, _held, id) = held(dir.path());
            answer(&api, Worker::Arbiter(id), start(|_| {})).await;

            let (status, said) = answer(
                &api,
                Worker::Arbiter(id),
                start(|body| body["run"] = "9-1-a2".into()),
            )
            .await;

            assert_eq!(status, StatusCode::ACCEPTED, "{said}");
            assert!(api.arbiters.has(id, "9-1-a2", HEAD));
            assert!(!api.arbiters.has(id, "9-1-a1", HEAD));
        }

        #[tokio::test]
        async fn a_review_start_stops_a_ruling_in_the_workspace() {
            let dir = tempfile::tempdir().unwrap();
            let (api, _held, id) = held(dir.path());
            answer(&api, Worker::Arbiter(id), start(|_| {})).await;
            assert!(api.arbiters.has(id, "9-1-a1", HEAD));

            let (status, said) = answer(&api, Worker::Review(id), review_body()).await;

            assert_eq!(status, StatusCode::ACCEPTED, "{said}");
            assert!(api.rounds.has(id, HEAD, 1));
            assert!(!api.arbiters.has(id, "9-1-a1", HEAD));
        }

        #[tokio::test]
        async fn a_ruling_start_stops_a_review_round_in_the_workspace() {
            let dir = tempfile::tempdir().unwrap();
            let (api, _held, id) = held(dir.path());
            answer(&api, Worker::Review(id), review_body()).await;
            assert!(api.rounds.has(id, HEAD, 1));

            let (status, said) = answer(&api, Worker::Arbiter(id), start(|_| {})).await;

            assert_eq!(status, StatusCode::ACCEPTED, "{said}");
            assert!(api.arbiters.has(id, "9-1-a1", HEAD));
            assert!(!api.rounds.has(id, HEAD, 1));
        }

        #[tokio::test]
        async fn a_factory_start_or_resume_on_codex_while_builds_are_shut_is_refused() {
            let dir = tempfile::tempdir().unwrap();
            let (api, _held, id) = held(dir.path());
            let body = |provider: &str| {
                Bytes::from(
                    serde_json::json!({
                        "project": uuid::Uuid::from_u128(5).to_string(),
                        "model": "gpt-5.5",
                        "effort": "high",
                        "message": { "line": "Read the brief" },
                        "login": "octocat",
                        "run": "octocat__spoon-knife__9__1",
                        "provider": provider,
                    })
                    .to_string(),
                )
            };
            let (codex, gemini) = (body("codex"), body("gemini"));
            for (sent, open, sentence) in [
                (&codex, false, "This build cannot run Codex yet."),
                (&gemini, true, "no provider this build knows is named"),
            ] {
                for refused in [
                    super::super::start(&api, id, sent, open).await,
                    super::super::resume(&api, SessionId::random(), sent, open).await,
                ] {
                    let refused = refused.unwrap_or_else(IntoResponse::into_response);
                    assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
                    let said = axum::body::to_bytes(refused.into_body(), usize::MAX)
                        .await
                        .unwrap();
                    let said = String::from_utf8_lossy(&said);
                    assert!(said.contains(sentence), "{said}");
                }
            }
            assert!(read_start(&body("codex"), false).is_err());
            assert!(read_start(&body("codex"), true).is_ok());
        }

        #[tokio::test]
        async fn a_session_start_while_a_ruling_runs_is_409_and_the_ruling_keeps_running() {
            let dir = tempfile::tempdir().unwrap();
            let (api, _held, id) = held(dir.path());
            answer(&api, Worker::Arbiter(id), start(|_| {})).await;
            let body = Bytes::from(
                serde_json::json!({
                    "project": uuid::Uuid::from_u128(5).to_string(),
                    "model": "opus",
                    "effort": "high",
                    "message": { "line": "Read the gate brief" },
                })
                .to_string(),
            );

            let (status, said) = answer(&api, Worker::Start(id), body).await;

            assert_eq!(status, StatusCode::CONFLICT, "{said}");
            assert!(api.arbiters.running(id, HEAD));
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod director {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::http::StatusCode;

    use super::arbiter::{HEAD, a_repo_in, answer, archive, git, held, owned};
    use super::*;
    use crate::api::director::{Director, Directors, Files};
    use crate::api::session_job::{SessionHost, Unprepared};
    use crate::factory::worker::{DirectorCitation, DirectorRead, DirectorResult, DirectorState};

    const RESULT: &str = crate::factory::worker::FactoryFile::DirectorResult.path();
    const TOKEN: &str = "ghs_directorRouteToken0123456789abcdefXYZ";

    #[derive(Default)]
    pub(super) struct Waits {
        prepared: AtomicUsize,
    }

    impl SessionHost<Director> for Arc<Waits> {
        fn prepare(
            &self,
            _: WorkspaceId,
            _: Files,
        ) -> futures::future::BoxFuture<'static, Result<std::path::PathBuf, Unprepared>> {
            self.prepared.fetch_add(1, Ordering::SeqCst);
            Box::pin(futures::future::pending())
        }

        fn start(
            &self,
            _: WorkspaceId,
            _: crate::sessions::factory::ArbiterStart,
            _: crate::factory::messages::Message,
            _: Arc<std::sync::atomic::AtomicBool>,
        ) -> futures::future::BoxFuture<'static, Result<SessionId, String>> {
            Box::pin(futures::future::pending())
        }

        fn look(
            &self,
            _: SessionId,
        ) -> futures::future::BoxFuture<'static, crate::api::arbiter::Look> {
            Box::pin(futures::future::pending())
        }

        fn transcript(&self, _: SessionId) -> Option<String> {
            None
        }

        fn end(&self, _: WorkspaceId) -> futures::future::BoxFuture<'static, ()> {
            Box::pin(async {})
        }
    }

    pub(super) fn waiting(api: &mut Api) -> Arc<Waits> {
        let waits = Arc::new(Waits::default());
        api.directors = Directors::new(Arc::new(waits.clone()));
        waits
    }

    pub(super) fn start(change: impl FnOnce(&mut Value)) -> Bytes {
        let mut body = serde_json::json!({
            "run": "9-1-d1",
            "project": uuid::Uuid::from_u128(5).to_string(),
            "effort": "high",
            "head": HEAD,
            "request": {
                "issue": 9,
                "title": "feat: the widget turns",
                "issue_body": "Make the widget turn.",
                "instructor_comments": [{ "author": "tom", "body": "turn it left" }],
                "other_comments": [],
                "pull_request": null,
                "question": "Which way does it turn?",
                "learnings": [{ "number": 1, "text": "widgets turn left" }],
            },
        });
        change(&mut body);
        Bytes::from(body.to_string())
    }

    fn state(commit: &str) -> Bytes {
        state_of("9-1-d1", commit)
    }

    fn state_of(run: &str, commit: &str) -> Bytes {
        Bytes::from(serde_json::json!({ "run": run, "commit": commit }).to_string())
    }

    fn write_result(worktree: &std::path::Path, head: &str, value: Value) -> String {
        std::fs::create_dir_all(worktree.join(".factory")).unwrap();
        let text = format!("head {head}\nrun 9-1-d1\n{value}\n");
        std::fs::write(worktree.join(RESULT), &text).unwrap();
        text
    }

    #[tokio::test]
    async fn a_start_on_an_owned_workspace_is_202_and_begins_one_job() {
        let dir = tempfile::tempdir().unwrap();
        let (mut api, id) = owned(dir.path());
        let waits = waiting(&mut api);

        let (status, said) = answer(&api, Worker::Director(id), start(|_| {})).await;

        assert_eq!(status, StatusCode::ACCEPTED, "{said}");
        assert!(api.directors.has(id, "9-1-d1", HEAD));
        tokio::task::yield_now().await;
        assert_eq!(waits.prepared.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_start_sent_twice_is_202_both_times_and_begins_one_job() {
        let dir = tempfile::tempdir().unwrap();
        let (mut api, id) = owned(dir.path());
        let waits = waiting(&mut api);

        let (first, _) = answer(&api, Worker::Director(id), start(|_| {})).await;
        tokio::task::yield_now().await;
        let (second, said) = answer(&api, Worker::Director(id), start(|_| {})).await;
        tokio::task::yield_now().await;

        assert_eq!(first, StatusCode::ACCEPTED);
        assert_eq!(second, StatusCode::ACCEPTED, "{said}");
        assert_eq!(waits.prepared.load(Ordering::SeqCst), 1);
        assert!(api.directors.has(id, "9-1-d1", HEAD));
    }

    #[tokio::test]
    async fn a_start_with_another_run_stops_the_old_job() {
        let dir = tempfile::tempdir().unwrap();
        let (mut api, id) = owned(dir.path());
        waiting(&mut api);

        answer(&api, Worker::Director(id), start(|_| {})).await;
        let (status, said) = answer(
            &api,
            Worker::Director(id),
            start(|body| body["run"] = "9-2-d1".into()),
        )
        .await;

        assert_eq!(status, StatusCode::ACCEPTED, "{said}");
        assert!(!api.directors.has(id, "9-1-d1", HEAD));
        assert!(api.directors.has(id, "9-2-d1", HEAD));
    }

    #[tokio::test]
    async fn a_start_neither_stops_nor_waits_on_a_ruling_in_the_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let (mut api, _held, id) = held(dir.path());
        waiting(&mut api);
        let (status, said) = answer(&api, Worker::Arbiter(id), super::arbiter::start(|_| {})).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{said}");

        let (status, said) = answer(&api, Worker::Director(id), start(|_| {})).await;

        assert_eq!(status, StatusCode::ACCEPTED, "{said}");
        assert!(api.arbiters.has(id, "9-1-a1", HEAD));
        assert!(api.directors.has(id, "9-1-d1", HEAD));
    }

    #[tokio::test]
    async fn ending_a_workspaces_factory_sessions_stops_its_director() {
        let dir = tempfile::tempdir().unwrap();
        let (mut api, id) = owned(dir.path());
        waiting(&mut api);
        answer(&api, Worker::Director(id), start(|_| {})).await;
        assert!(api.directors.has(id, "9-1-d1", HEAD));

        let (status, said) = answer(&api, Worker::End(id), Bytes::new()).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{said}");
        assert!(!api.directors.has(id, "9-1-d1", HEAD));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn ending_factory_sessions_stops_the_director_before_it_ends_any_session() {
        let dir = tempfile::tempdir().unwrap();
        let (mut api, id) = owned(dir.path());
        waiting(&mut api);
        answer(&api, Worker::Director(id), start(|_| {})).await;
        assert!(api.directors.has(id, "9-1-d1", HEAD));

        let sessions = api.sessions.clone();
        let held = sessions.hold_factory_ends();
        let end = tokio::spawn({
            let api = api.clone();
            async move { answer(&api, Worker::End(id), Bytes::new()).await }
        });
        for _ in 0..2000 {
            if !api.directors.has(id, "9-1-d1", HEAD) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let at_work = api.directors.has(id, "9-1-d1", HEAD);
        let ended = end.is_finished();
        drop(held);
        let (status, said) = end.await.unwrap();

        assert!(!at_work, "the sessions were ended before the director");
        assert!(!ended, "the end did not wait for the sessions");
        assert_eq!(status, StatusCode::NO_CONTENT, "{said}");
        assert_eq!(api.sessions.factory_ends(id), 1);
    }

    #[tokio::test]
    async fn archiving_a_workspace_stops_its_director() {
        let dir = tempfile::tempdir().unwrap();
        let (mut api, id) = owned(dir.path());
        waiting(&mut api);
        answer(&api, Worker::Director(id), start(|_| {})).await;
        assert!(api.directors.has(id, "9-1-d1", HEAD));

        assert_eq!(archive(&api, id, true).await, StatusCode::NO_CONTENT);

        assert!(!api.directors.has(id, "9-1-d1", HEAD));
    }

    #[tokio::test]
    async fn a_refused_archive_leaves_the_director_at_work() {
        let dir = tempfile::tempdir().unwrap();
        let (mut api, id) = owned(dir.path());
        waiting(&mut api);
        let source = dir.path().join("source");
        std::fs::create_dir(&source).unwrap();
        git(&source, &["init", "-q", "-b", "main"]);
        git(&source, &["commit", "-q", "--allow-empty", "-m", "one"]);
        let clone = crate::workspaces::clone_path(dir.path(), ProjectId(uuid::Uuid::from_u128(5)));
        let worktree = api.workspaces.worktree(id).await.unwrap();
        git(
            &source,
            &["clone", "-q", "--bare", ".", clone.to_str().unwrap()],
        );
        git(
            &clone,
            &["worktree", "add", "-q", worktree.to_str().unwrap(), "main"],
        );
        std::fs::write(worktree.join("unsaved.rs"), "fn a() {}\n").unwrap();
        answer(&api, Worker::Director(id), start(|_| {})).await;
        assert!(api.directors.has(id, "9-1-d1", HEAD));

        assert_eq!(archive(&api, id, false).await, StatusCode::CONFLICT);

        assert!(api.directors.has(id, "9-1-d1", HEAD));
    }

    #[tokio::test]
    async fn a_workspace_this_machine_does_not_own_is_404() {
        let dir = tempfile::tempdir().unwrap();
        let (mut api, _) = owned(dir.path());
        waiting(&mut api);
        let id = WorkspaceId::random();

        let (status, said) = answer(&api, Worker::Director(id), start(|_| {})).await;

        assert_eq!(status, StatusCode::NOT_FOUND, "{said}");
        assert!(!api.directors.has(id, "9-1-d1", HEAD));
    }

    #[tokio::test]
    async fn a_token_or_login_field_is_refused_and_never_quoted() {
        let dir = tempfile::tempdir().unwrap();
        let (mut api, id) = owned(dir.path());
        waiting(&mut api);
        type Change = Box<dyn Fn(&mut Value)>;
        let sent: Vec<Change> = vec![
            Box::new(|body| body["token"] = TOKEN.into()),
            Box::new(|body| body["login"] = TOKEN.into()),
            Box::new(|body| body["request"]["token"] = TOKEN.into()),
            Box::new(|body| body["request"]["learnings"][0]["token"] = TOKEN.into()),
        ];
        for change in sent {
            let (status, said) = answer(&api, Worker::Director(id), start(change)).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{said}");
            assert!(!said.contains(TOKEN), "{said}");
        }
        assert!(!api.directors.has(id, "9-1-d1", HEAD));
    }

    #[tokio::test]
    async fn a_bad_head_run_or_effort_is_422() {
        let dir = tempfile::tempdir().unwrap();
        let (mut api, id) = owned(dir.path());
        let waits = waiting(&mut api);
        type Change = Box<dyn Fn(&mut Value)>;
        let bad: Vec<Change> = vec![
            Box::new(|body| body["head"] = "abc123".into()),
            Box::new(|body| body["run"] = "9-1".into()),
            Box::new(|body| body["run"] = "9-1-a1".into()),
            Box::new(|body| body["run"] = "9-1-d1/..".into()),
            Box::new(|body| body["effort"] = "two words".into()),
        ];
        for change in bad {
            let (status, said) = answer(&api, Worker::Director(id), start(change)).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{said}");
        }
        tokio::task::yield_now().await;
        assert_eq!(waits.prepared.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn the_state_of_a_begun_job_is_running() {
        let dir = tempfile::tempdir().unwrap();
        let (mut api, id) = owned(dir.path());
        waiting(&mut api);
        let (_, head) = a_repo_in(&api, id).await;
        answer(
            &api,
            Worker::Director(id),
            start(|body| body["head"] = head.clone().into()),
        )
        .await;

        let (status, said) = answer(&api, Worker::DirectorState(id), state(&head)).await;

        assert_eq!(status, StatusCode::OK, "{said}");
        let read: DirectorRead = serde_json::from_str(&said).unwrap();
        assert_eq!(read.state, DirectorState::Running);
    }

    #[tokio::test]
    async fn a_running_job_is_running_even_beside_a_result_that_names_its_head() {
        let dir = tempfile::tempdir().unwrap();
        let (mut api, id) = owned(dir.path());
        waiting(&mut api);
        let (worktree, head) = a_repo_in(&api, id).await;
        write_result(
            &worktree,
            &head,
            serde_json::json!({"kind": "failed", "code": "timed-out"}),
        );
        answer(
            &api,
            Worker::Director(id),
            start(|body| body["head"] = head.clone().into()),
        )
        .await;

        let (_, said) = answer(&api, Worker::DirectorState(id), state(&head)).await;

        let read: DirectorRead = serde_json::from_str(&said).unwrap();
        assert_eq!(read.state, DirectorState::Running, "{said}");
    }

    #[tokio::test]
    async fn the_state_with_no_job_and_no_workspace_is_lost_and_a_bad_commit_is_422() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _) = owned(dir.path());
        let id = WorkspaceId::random();

        let (status, said) = answer(&api, Worker::DirectorState(id), state(HEAD)).await;

        assert_eq!(status, StatusCode::OK, "{said}");
        let read: DirectorRead = serde_json::from_str(&said).unwrap();
        assert_eq!(read.state, DirectorState::Lost);
        let (status, _) = answer(&api, Worker::DirectorState(id), state("HEAD")).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[tokio::test]
    async fn a_state_read_with_no_run_or_a_bad_run_is_422() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        for body in [
            Bytes::from(serde_json::json!({ "commit": HEAD }).to_string()),
            state_of("9-1", HEAD),
            state_of("9-1-d0", HEAD),
        ] {
            let (status, said) = answer(&api, Worker::DirectorState(id), body).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{said}");
        }
    }

    #[tokio::test]
    async fn an_earlier_runs_result_on_the_same_head_is_lost_for_a_later_run() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        let (worktree, head) = a_repo_in(&api, id).await;
        write_result(
            &worktree,
            &head,
            serde_json::json!({"kind": "person", "reason": "x"}),
        );

        let (_, said) = answer(&api, Worker::DirectorState(id), state_of("9-1-d2", &head)).await;

        let read: DirectorRead = serde_json::from_str(&said).unwrap();
        assert_eq!(read.state, DirectorState::Lost, "{said}");
        let (_, said) = answer(&api, Worker::DirectorState(id), state(&head)).await;
        let read: DirectorRead = serde_json::from_str(&said).unwrap();
        assert!(matches!(read.state, DirectorState::Done { .. }), "{said}");
    }

    #[tokio::test]
    async fn an_earlier_runs_job_on_the_same_head_is_not_running_for_a_later_run() {
        let dir = tempfile::tempdir().unwrap();
        let (mut api, id) = owned(dir.path());
        waiting(&mut api);
        let (_, head) = a_repo_in(&api, id).await;
        answer(
            &api,
            Worker::Director(id),
            start(|body| body["head"] = head.clone().into()),
        )
        .await;

        let (_, said) = answer(&api, Worker::DirectorState(id), state_of("9-1-d2", &head)).await;

        let read: DirectorRead = serde_json::from_str(&said).unwrap();
        assert_eq!(read.state, DirectorState::Lost, "{said}");
    }

    #[tokio::test]
    async fn after_a_restart_a_result_that_names_the_head_is_done_with_its_result_head_and_status()
    {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        let (worktree, head) = a_repo_in(&api, id).await;
        write_result(
            &worktree,
            &head,
            serde_json::json!({
                "kind": "answer",
                "text": "Turn it left.",
                "citations": [{ "learning": 1 }, { "read": "a.rs" }, "issue"],
            }),
        );
        std::fs::write(worktree.join("a.rs"), "fn a() { }\n").unwrap();

        let (status, said) = answer(&api, Worker::DirectorState(id), state(&head)).await;

        assert_eq!(status, StatusCode::OK, "{said}");
        let read: DirectorRead = serde_json::from_str(&said).unwrap();
        assert_eq!(
            read.state,
            DirectorState::Done {
                result: DirectorResult::Answer {
                    text: "Turn it left.".into(),
                    citations: vec![
                        DirectorCitation::Learning(1),
                        DirectorCitation::Read("a.rs".into()),
                        DirectorCitation::Issue,
                    ],
                    learnings: Vec::new(),
                    transcript: None,
                },
            }
        );
        assert_eq!(read.head, head);
        assert_eq!(read.status, vec!["a.rs".to_owned()]);
    }

    #[tokio::test]
    async fn a_person_or_failed_result_reads_back_as_done() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        let (worktree, head) = a_repo_in(&api, id).await;
        for result in [
            DirectorResult::Person { reason: "x".into() },
            DirectorResult::Failed {
                code: "timed-out".into(),
            },
            DirectorResult::Failed {
                code: "no-last-message".into(),
            },
        ] {
            write_result(&worktree, &head, serde_json::to_value(&result).unwrap());

            let (_, said) = answer(&api, Worker::DirectorState(id), state(&head)).await;

            let read: DirectorRead = serde_json::from_str(&said).unwrap();
            assert_eq!(read.state, DirectorState::Done { result }, "{said}");
        }
    }

    #[tokio::test]
    async fn a_result_for_another_head_none_or_one_that_does_not_read_is_lost() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        let (worktree, head) = a_repo_in(&api, id).await;
        let lost = |said: &str| {
            let read: DirectorRead = serde_json::from_str(said).unwrap();
            assert_eq!(read.state, DirectorState::Lost, "{said}");
            read
        };

        let (_, said) = answer(&api, Worker::DirectorState(id), state(&head)).await;
        lost(&said);

        let other = "89abcdef0123456789abcdef0123456789abcdef";
        write_result(
            &worktree,
            other,
            serde_json::json!({"kind": "person", "reason": "x"}),
        );
        let (_, said) = answer(&api, Worker::DirectorState(id), state(&head)).await;
        assert_eq!(lost(&said).head, head);

        std::fs::write(
            worktree.join(RESULT),
            format!("head {head}\nrun 9-1-d1\nnot json\n"),
        )
        .unwrap();
        let (_, said) = answer(&api, Worker::DirectorState(id), state(&head)).await;
        lost(&said);
    }

    #[tokio::test]
    async fn the_state_answer_hides_a_secret_in_the_result() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        let (worktree, head) = a_repo_in(&api, id).await;
        write_result(
            &worktree,
            &head,
            serde_json::json!({
                "kind": "person",
                "reason": "see https://bot:pw0123@github.com/a",
            }),
        );

        let (status, said) = answer(&api, Worker::DirectorState(id), state(&head)).await;

        assert_eq!(status, StatusCode::OK, "{said}");
        assert!(!said.contains("pw0123"), "{said}");
    }
}

/// The Factory view's routes, served for one or more machines on loopback ports over peers
/// linked in memory, and called the way the UI calls them.
#[cfg(test)]
#[cfg(not(macos_check))]
mod view_tests {
    use foundry_proto::hex::Hex;
    use std::collections::BTreeMap;
    use std::net::SocketAddr;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use foundry_proto::factory::{
        FactoryBody, FactoryRecord, FactorySettings, FactoryStatus, NotHolding, Priority,
        ProjectFactory, RunId,
    };
    use foundry_proto::ids::{MachineId, ProjectId};
    use foundry_proto::settings::{Edit, Machine, Project, SharedSettings};
    use futures::future::BoxFuture;
    use serde_json::{Value, json};
    use tempfile::TempDir;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::task::JoinHandle;

    use super::{ApiError, CODEX_FOR_BUILDS, Github, View, codex_sent, view_router};
    use crate::coordinator::Coordinator;
    use crate::factory::github::{FakeGitHub, Tracker};
    use crate::factory::lease::LeaseState;
    use crate::factory::ledger::Ledger;
    use crate::factory::ledger::events::{Cause, CauseStep, Event};
    use crate::factory::lifecycle::State;
    use crate::factory::runs::answering;
    use crate::factory::runs::stop::{already_requested_message, requested_message};
    use crate::factory::testing::Fixed;
    use crate::factory::worker::{AlwaysHeld, Guard};
    use crate::factory::{Leased, Leases, Leasing};
    use crate::secrets::{GITHUB_DEFAULT, Secrets};
    use crate::store::Store;
    use crate::sync::call::CARRIED;
    use crate::sync::{Conn, Dialer, Peers};

    const WAIT: Duration = Duration::from_secs(20);
    const REPO: &str = "rawphp/softfac";
    const APP_BOT: &str = "softfac-app[bot]";
    const TOKEN: &str = "ghp_view0test0token0that0must0never0show";

    /// The peers of every machine of a test, by id, which each machine's dialer links to.
    #[derive(Default)]
    struct Net(Mutex<BTreeMap<MachineId, Peers>>);

    struct NetDial(Arc<Net>);

    impl Dialer for NetDial {
        fn dial(&self, peer: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
            let target = self.0.0.lock().unwrap().get(&peer.id).cloned();
            Box::pin(async move {
                let target = target.ok_or_else(|| std::io::Error::other("no such machine"))?;
                let (ours, theirs) = Conn::pair();
                tokio::spawn(async move { target.accept(theirs).await });
                Ok(ours)
            })
        }
    }

    use crate::api::test_secrets::Switch;

    /// One machine: its store, peers, coordinator, secret store and leases, with the view's
    /// routes served on a loopback port that its peers also carry calls to.
    struct Served {
        me: MachineId,
        store: Arc<Mutex<Store>>,
        peers: Peers,
        coordinator: Arc<Coordinator>,
        secrets: Arc<Switch>,
        leases: Arc<Leases>,
        hub: Arc<FakeGitHub>,
        asked: Asked,
        pooled: Pooled,
        tracker: Lent,
        heard: Heard,
        arrives: Arrives,
        addr: SocketAddr,
        tasks: Vec<JoinHandle<()>>,
        _dir: TempDir,
    }

    type Heard = Arc<Mutex<Vec<(String, bool, Option<String>)>>>;

    type Arrives = Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>;

    type Asked = Arc<Mutex<Vec<(String, Vec<String>)>>>;

    type Lent = Arc<Mutex<Option<Arc<dyn Tracker>>>>;

    type Pooled = Arc<Mutex<Vec<bool>>>;

    fn off_the_async_workers() -> bool {
        tokio::runtime::Handle::try_current().is_err()
            || std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                tokio::runtime::Handle::current().block_on(async {})
            }))
            .is_ok()
    }

    impl Drop for Served {
        fn drop(&mut self) {
            for task in &self.tasks {
                task.abort();
            }
        }
    }

    fn posting_as_director(hub: Arc<FakeGitHub>, lent: Lent) -> answering::Reach {
        use crate::factory::github::{Commenting, Hiding, NoPoster, Poster};

        Arc::new(move |_: &crate::factory::Watched, hide| {
            lent.lock().unwrap().as_ref()?;
            let (named, posting) = (hub.clone(), hub.clone());
            let tracker: Arc<dyn Commenting> = Arc::new(
                Hiding::new(hub.clone(), hide)
                    .with_arbiter_poster(Arc::new(move || match named.director_poster() {
                        Ok(director) => Ok(Poster {
                            login: director.login().to_owned(),
                            token: TOKEN.to_owned(),
                        }),
                        Err(later @ NoPoster::Later(_)) => Err(later),
                        Err(_) => Err(NoPoster::Missing(
                            "no token is stored for the Director login".into(),
                        )),
                    }))
                    .with_ruling_poster(Arc::new(move |_| posting.director_poster().unwrap())),
            );
            Some(tracker)
        })
    }

    fn project_id() -> ProjectId {
        ProjectId(uuid::Uuid::from_u128(0x77))
    }

    fn run_id() -> RunId {
        RunId::new(REPO, 8, 1).unwrap()
    }

    /// `n` machines that list each other, the first acting, holding a project on `repo` whose
    /// factory is `factory`, linked and each heard by the others.
    async fn fleet(n: usize, repo: &str, factory: Option<ProjectFactory>) -> Vec<Served> {
        fleet_of(n, &[(project_id(), repo, factory)]).await
    }

    fn other_project() -> ProjectId {
        ProjectId(uuid::Uuid::from_u128(0x78))
    }

    /// [`fleet`] with each of `projects`: its id, its repo and its factory.
    async fn fleet_of(
        n: usize,
        projects: &[(ProjectId, &str, Option<ProjectFactory>)],
    ) -> Vec<Served> {
        fleet_asking(n, projects, None).await
    }

    /// [`fleet_of`] whose machines ask `vims` about a turn-on, when there is one.
    async fn fleet_asking(
        n: usize,
        projects: &[(ProjectId, &str, Option<ProjectFactory>)],
        vims: Option<Arc<dyn crate::factory::vims::Vims>>,
    ) -> Vec<Served> {
        let ids: Vec<MachineId> = (0..n).map(|_| MachineId::random()).collect();
        let mut settings = SharedSettings {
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
            priority: ids.clone(),
            ..SharedSettings::default()
        };
        for (i, (id, repo, factory)) in projects.iter().enumerate() {
            settings.projects.push(Project {
                id: *id,
                name: format!("softfac{i}"),
                repo: (*repo).into(),
            });
            if let Some(factory) = factory {
                settings.project_factory.insert(*id, factory.clone());
            }
        }
        let net = Arc::new(Net::default());
        let mut fleet = Vec::new();
        for me in &ids {
            let dir = tempfile::tempdir().unwrap();
            let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
            store.apply_settings(settings.clone()).unwrap();
            let store = Arc::new(Mutex::new(store));
            let peers = Peers::new(*me, store.clone(), Arc::new(NetDial(net.clone())));
            let mut made = Coordinator::new(*me, store.clone(), peers.clone());
            if let Some(vims) = &vims {
                made = made.with_vims(vims.clone());
            }
            let coordinator = Arc::new(made);
            peers.coordinate(coordinator.clone());
            let secrets = Arc::new(Switch::default());
            secrets.set("github:softfac-bot", TOKEN).unwrap();
            let leases = Arc::new(Leases::default());
            let hub = Arc::new(FakeGitHub::new(
                "softfac-bot",
                Arc::new(|text: &str| text.to_owned()),
            ));
            hub.add_repo(REPO, "main");
            let asked: Asked = Arc::default();
            let pooled: Pooled = Arc::default();
            let lent: Arc<dyn Tracker> = hub.clone();
            let tracker: Lent = Arc::new(Mutex::new(Some(lent)));
            let github: Github = {
                let (tracker, asked, pooled) = (tracker.clone(), asked.clone(), pooled.clone());
                Arc::new(move |repo: &str, logins: &[String]| {
                    pooled.lock().unwrap().push(off_the_async_workers());
                    asked
                        .lock()
                        .unwrap()
                        .push((repo.to_owned(), logins.to_vec()));
                    tracker.lock().unwrap().clone()
                })
            };
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            peers.serve_calls(addr, crate::api::carries);
            let heard: Heard = Arc::default();
            let arrives: Arrives = Arc::default();
            let app = view_router(View {
                store: store.clone(),
                peers: peers.clone(),
                coordinator: coordinator.clone(),
                secrets: secrets.clone(),
                leases: leases.clone(),
                relay: None,
                github: Some(github),
                bot: Some(Arc::new(|owner: &str| {
                    assert!(
                        off_the_async_workers(),
                        "the bot's login is read off the workers"
                    );
                    (Some(owner) == REPO.split('/').next()).then(|| APP_BOT.to_owned())
                })),
                answering: Some(Arc::new(answering::Answering::new(posting_as_director(
                    hub.clone(),
                    tracker.clone(),
                )))),
            })
            .layer(axum::middleware::from_fn({
                let (heard, arrives) = (heard.clone(), arrives.clone());
                move |request: axum::extract::Request, next: axum::middleware::Next| {
                    let (heard, arrives) = (heard.clone(), arrives.clone());
                    async move {
                        let content_type = request
                            .headers()
                            .get(axum::http::header::CONTENT_TYPE)
                            .and_then(|value| value.to_str().ok())
                            .map(str::to_owned);
                        let carried = request.headers().contains_key(CARRIED);
                        heard.lock().unwrap().push((
                            request.uri().path().to_owned(),
                            carried,
                            content_type,
                        ));
                        let happens = arrives.lock().unwrap().take_if(|_| carried);
                        if let Some(happens) = happens {
                            happens();
                        }
                        next.run(request).await
                    }
                }
            }));
            let mut tasks = vec![tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            })];
            let running = peers.clone();
            tasks.push(tokio::spawn(async move { running.run().await }));
            // Held for the daemon's life: the peers hold it weakly.
            let keep = coordinator.clone();
            tasks.push(tokio::spawn(async move {
                let _coordinator = keep;
                std::future::pending::<()>().await;
            }));
            net.0.lock().unwrap().insert(*me, peers.clone());
            fleet.push(Served {
                me: *me,
                store,
                peers,
                coordinator,
                secrets,
                leases,
                hub,
                asked,
                pooled,
                tracker,
                heard,
                arrives,
                addr,
                tasks,
                _dir: dir,
            });
        }
        for machine in &fleet {
            until(|| ids.iter().all(|id| machine.peers.online().contains(id))).await;
        }
        fleet
    }

    async fn until(mut done: impl FnMut() -> bool) {
        let deadline = tokio::time::Instant::now() + WAIT;
        while !done() {
            assert!(tokio::time::Instant::now() < deadline, "not in time");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    impl Served {
        /// `(status, body)` of `method path`, with `body` as JSON when there is one, and the
        /// headers `extra`.
        async fn send(
            &self,
            method: &str,
            path: &str,
            body: Option<Value>,
            extra: &[(&str, &str)],
        ) -> (u16, String) {
            let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
            let body = body.map(|b| b.to_string()).unwrap_or_default();
            let headers: String = extra
                .iter()
                .map(|(name, value)| format!("{name}: {value}\r\n"))
                .collect();
            let request = format!(
                "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n{headers}\
                 Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                self.addr,
                body.len()
            );
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut response = Vec::new();
            tokio::time::timeout(WAIT, stream.read_to_end(&mut response))
                .await
                .expect("the routes answer in time")
                .unwrap();
            let response = String::from_utf8(response).unwrap();
            let (head, body) = response.split_once("\r\n\r\n").unwrap();
            let status = head.split(' ').nth(1).unwrap().parse().unwrap();
            // A chunked body is read as its one chunk, which is all these answers have.
            let body = if head
                .to_ascii_lowercase()
                .contains("transfer-encoding: chunked")
            {
                body.split_once("\r\n")
                    .map(|(_, rest)| rest.rsplit_once("\r\n0\r\n").map_or(rest, |(b, _)| b))
                    .unwrap_or(body)
                    .trim_end_matches("\r\n")
                    .to_owned()
            } else {
                body.to_owned()
            };
            (status, body)
        }

        async fn get(&self, path: &str) -> (u16, Value) {
            let (status, body) = self.send("GET", path, None, &[]).await;
            (status, serde_json::from_str(&body).unwrap_or(Value::Null))
        }

        async fn post(&self, path: &str, body: Option<Value>) -> (u16, Value) {
            let (status, body) = self.send("POST", path, body, &[]).await;
            (status, serde_json::from_str(&body).unwrap_or(Value::Null))
        }

        fn settings(&self) -> SharedSettings {
            self.store.lock().unwrap().settings().unwrap()
        }

        /// Writes `status` as this machine's own status record.
        fn write_status(&self, status: FactoryStatus) {
            let mut store = self.store.lock().unwrap();
            let version = store.own_next_factory_version().unwrap();
            let record = FactoryRecord {
                owner: self.me,
                version,
                body: FactoryBody::Status(status),
            };
            store.apply_factory(&record, self.me).unwrap();
        }

        fn statuses(&self) -> Vec<(MachineId, FactoryStatus)> {
            self.store.lock().unwrap().statuses(project_id()).unwrap()
        }

        fn statuses_of(&self, project: ProjectId) -> Vec<(MachineId, FactoryStatus)> {
            self.store.lock().unwrap().statuses(project).unwrap()
        }

        /// This machine's ledger at `generation`, hiding nothing, as a writer that did not
        /// hide would leave it.
        fn ledger(&self, generation: u64) -> Ledger {
            Ledger::new(
                self.store.clone(),
                self.me,
                generation,
                Arc::new(|text: &str| text.to_owned()),
            )
        }

        /// Puts a lease of the project in this machine's handle, whose newest tick said
        /// `state` and whose guard is `guard`.
        fn hold(&self, state: LeaseState, guard: Arc<dyn Guard>) {
            self.hold_of(project_id(), REPO, state, guard);
        }

        /// [`Served::hold`] for `project`, whose repo the service named `repo`.
        fn hold_of(
            &self,
            project: ProjectId,
            repo: &str,
            state: LeaseState,
            guard: Arc<dyn Guard>,
        ) {
            let lease: Arc<dyn Leasing> = Arc::new(Fixed {
                state: state.clone(),
                guard,
            });
            self.leases.put(
                project,
                Leased {
                    repo: repo.into(),
                    lease,
                    state: Arc::new(Mutex::new(Some(state))),
                    issues: crate::factory::pass::IssuesRead::default(),
                },
            );
        }
    }

    fn on() -> Option<ProjectFactory> {
        Some(ProjectFactory {
            on: true,
            logins: vec!["softfac-bot".into()],
            paused: false,
            ..Default::default()
        })
    }

    fn holding(generation: u64, pass: u64) -> FactoryStatus {
        FactoryStatus {
            project: project_id(),
            pass,
            holds: true,
            generation,
            not_holding: None,
            idle: None,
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
            typical_minutes: None,
            typical_build_minutes: None,
            typical_ready_minutes: None,
            unreadable: vec![],
            gate_infra_detail: vec![],
            director_token_missing: vec![],
            queue: None,
        }
    }

    fn not_holding(holder: MachineId, generation: u64) -> FactoryStatus {
        FactoryStatus {
            holds: false,
            not_holding: Some(NotHolding::HeldBy {
                machine: holder,
                generation,
            }),
            ..holding(generation, 1)
        }
    }

    /// Writes a building run of the project in `machine`'s ledger at `generation`.
    fn building_run(machine: &Served, generation: u64) {
        let ledger = machine.ledger(generation);
        let cause = Cause::new(CauseStep::Pass, "claimed");
        for event in [
            Event::Claimed {
                machine: "machine-0".into(),
                github_user: "softfac-bot".into(),
            },
            Event::StateChanged {
                from: State::Ready,
                to: State::Triage,
            },
            Event::StateChanged {
                from: State::Triage,
                to: State::Building,
            },
        ] {
            ledger.write(&run_id(), &event, &cause).unwrap();
        }
    }

    fn stop_path() -> String {
        format!("/api/factory/runs/{}/stop", run_id())
    }

    fn stops_held(machine: &Served) -> usize {
        machine
            .store
            .lock()
            .unwrap()
            .run_events(&run_id())
            .unwrap()
            .iter()
            .filter(|event| event.event == "stop_requested")
            .count()
    }

    /// The `stop_requested` events of the run in `machine`'s store that `writer` wrote, so a
    /// copy that sync brought from another writer is never counted.
    fn stops_written_by(machine: &Served, writer: MachineId) -> usize {
        machine
            .store
            .lock()
            .unwrap()
            .run_events_by(&run_id(), writer, None)
            .unwrap()
            .iter()
            .filter(|(_, event)| event.event == "stop_requested")
            .count()
    }

    // ----- GET /api/factory -----

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_view_on_a_machine_that_is_not_the_coordinator_gives_the_holders_status() {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
        let (coordinator, other) = (&fleet[0], &fleet[1]);
        // The second machine holds the lease; the coordinator's own status says so.
        other.write_status(holding(3, 9));
        coordinator.write_status(not_holding(other.me, 3));
        until(|| coordinator.statuses().len() == 2 && other.statuses().len() == 2).await;

        for asked in [coordinator, other] {
            let (status, view) = asked.get("/api/factory").await;
            assert_eq!(status, 200, "{view}");
            assert_eq!(
                view["settings"],
                serde_json::to_value(FactorySettings::default()).unwrap(),
                "the fleet's settings, default while unset"
            );
            let projects = view["projects"].as_array().unwrap();
            assert_eq!(projects.len(), 1, "{view}");
            let project = &projects[0];
            assert_eq!(project["id"], json!(project_id()));
            assert_eq!(
                project["factory"],
                serde_json::to_value(on().unwrap().with_legacy_login()).unwrap()
            );
            assert_eq!(project["factory"]["login"], "softfac-bot", "{view}");
            assert_eq!(project["writer"], json!(other.me), "{view}");
            assert_eq!(
                project["status"],
                serde_json::to_value(holding(3, 9)).unwrap(),
                "{view}"
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_view_and_a_project_edit_have_exactly_their_documented_keys() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        alone.secrets.set(GITHUB_DEFAULT, "coord-bot").unwrap();
        let (_, view) = alone.get("/api/factory").await;
        let mut keys: Vec<&String> = view.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["projects", "settings"], "{view}");
        let mut keys: Vec<&String> = view["projects"][0].as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(
            keys,
            ["factory", "id", "name", "status", "writer"],
            "{view}"
        );
        let (status, answer) = alone
            .post(
                &project_path(),
                Some(json!({ "on": true, "paused": false })),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        let mut keys: Vec<&String> = answer.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["default_login", "factory", "unreadable"], "{answer}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_view_believes_the_coordinator_when_no_online_writer_holds() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let alone = &fleet[0];
        // A holder that is not heard from is not believed.
        let gone = MachineId::random();
        {
            let mut store = alone.store.lock().unwrap();
            let record = FactoryRecord {
                owner: gone,
                version: 1,
                body: FactoryBody::Status(holding(5, 40)),
            };
            store.apply_factory(&record, gone).unwrap();
        }
        let (_, view) = alone.get("/api/factory").await;
        assert_eq!(view["projects"][0]["status"], Value::Null, "{view}");
        assert_eq!(view["projects"][0]["writer"], Value::Null, "{view}");
        let said = FactoryStatus {
            holds: false,
            not_holding: Some(NotHolding::NoToken {
                login: "softfac-bot".into(),
            }),
            ..holding(5, 2)
        };
        alone.write_status(said.clone());
        let (_, view) = alone.get("/api/factory").await;
        assert_eq!(view["projects"][0]["writer"], json!(alone.me), "{view}");
        assert_eq!(
            view["projects"][0]["status"],
            serde_json::to_value(said).unwrap()
        );
    }

    // ----- GET /api/factory/runs/{id} -----

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_runs_events_come_in_order_and_an_unknown_run_is_not_found() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let alone = &fleet[0];
        building_run(alone, 2);
        alone
            .ledger(1)
            .write(
                &run_id(),
                &Event::StepChanged {
                    step: "earlier".into(),
                },
                &Cause::new(CauseStep::Pass, "test"),
            )
            .unwrap();
        let (status, run) = alone.get(&format!("/api/factory/runs/{}", run_id())).await;
        assert_eq!(status, 200, "{run}");
        assert_eq!(run["run"], json!(run_id().to_string()));
        let names: Vec<&str> = run["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|event| event["event"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            ["step_changed", "claimed", "state_changed", "state_changed"],
            "generation 1 before generation 2"
        );
        let unknown = RunId::new(REPO, 9, 1).unwrap();
        let (status, _) = alone.get(&format!("/api/factory/runs/{unknown}")).await;
        assert_eq!(status, 404);
        let (status, said) = alone.get("/api/factory/runs/not-a-run").await;
        assert_eq!(status, 404, "{said}");
    }

    // ----- POST /api/factory/runs/{id}/stop -----

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_stop_sent_to_a_machine_that_is_not_the_holder_reaches_the_holder() {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
        let (holder, other) = (&fleet[0], &fleet[1]);
        holder.hold(LeaseState::Held { generation: 3 }, Arc::new(AlwaysHeld(3)));
        holder.write_status(holding(3, 4));
        building_run(holder, 3);
        until(|| other.statuses().len() == 1).await;

        let (status, answer) = other.post(&stop_path(), None).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["stopped"], json!(true), "{answer}");
        assert_eq!(answer["already"], json!(false), "{answer}");
        assert_eq!(
            answer["message"],
            json!(requested_message(&run_id().to_string()))
        );
        let events = holder.store.lock().unwrap().run_events(&run_id()).unwrap();
        let stop = events.last().unwrap();
        assert_eq!(stop.event, "stop_requested");
        assert_eq!(stop.generation, 3, "written at the holder's generation");
        assert_eq!(
            stops_written_by(other, other.me),
            0,
            "the machine asked writes nothing itself"
        );

        let (status, answer) = other.post(&stop_path(), None).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["already"], json!(true), "{answer}");
        assert_eq!(
            answer["message"],
            json!(already_requested_message(&run_id().to_string()))
        );
        assert_eq!(stops_held(holder), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_stop_on_the_holder_itself_is_written_there() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let holder = &fleet[0];
        holder.hold(LeaseState::Held { generation: 2 }, Arc::new(AlwaysHeld(2)));
        building_run(holder, 2);
        let (status, answer) = holder.post(&stop_path(), None).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(stops_held(holder), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_stop_where_no_lease_is_held_is_refused_with_the_reason_and_writes_nothing() {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
        let (first, second) = (&fleet[0], &fleet[1]);
        building_run(first, 1);
        // No machine is believed to hold the lease.
        let (status, answer) = second.post(&stop_path(), None).await;
        assert_eq!(status, 409, "{answer}");
        assert!(
            answer["error"].as_str().unwrap().contains("lease"),
            "{answer}"
        );
        // A carried stop is answered where it lands, and never carried on: the machine believed
        // to hold the lease, which does hold it, is not asked.
        second.write_status(holding(1, 1));
        second.hold(LeaseState::Held { generation: 1 }, Arc::new(AlwaysHeld(1)));
        until(|| first.statuses().len() == 1).await;
        let (status, body) = first
            .send("POST", &stop_path(), None, &[(CARRIED, "1")])
            .await;
        assert_eq!(status, 409, "{body}");
        assert!(body.contains("lease"), "{body}");
        assert_eq!(stops_held(second), 0, "the carried stop went no further");
        // A lease whose tick did not hold, or whose guard fails, holds nothing.
        first.hold(
            LeaseState::HeldBy {
                machine: second.me,
                generation: 1,
            },
            Arc::new(AlwaysHeld(1)),
        );
        let (status, _) = first
            .send("POST", &stop_path(), None, &[(CARRIED, "1")])
            .await;
        assert_eq!(status, 409);
        first.hold(
            LeaseState::Held { generation: 1 },
            Arc::new(crate::factory::worker::Lost),
        );
        let (status, _) = first
            .send("POST", &stop_path(), None, &[(CARRIED, "1")])
            .await;
        assert_eq!(status, 409);
        assert_eq!(stops_held(first), 0);
        assert_eq!(stops_held(second), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_stop_is_never_carried_to_a_machine_whose_status_does_not_hold() {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
        let (coordinator, asked) = (&fleet[0], &fleet[1]);
        building_run(coordinator, 1);
        // The believed status is the coordinator's, and it says another machine holds the
        // lease: nobody believed holds it, so the stop goes nowhere.
        coordinator.write_status(not_holding(MachineId::random(), 4));
        until(|| asked.statuses().len() == 1).await;
        let (status, answer) = asked.post(&stop_path(), None).await;
        assert_eq!(status, 409, "{answer}");
        assert!(
            answer["error"]
                .as_str()
                .unwrap()
                .contains("no machine is known to hold the lease"),
            "{answer}"
        );
        assert_eq!(stops_held(coordinator), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_stop_of_a_run_that_is_not_building_or_has_no_ledger_is_refused() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let holder = &fleet[0];
        holder.hold(LeaseState::Held { generation: 1 }, Arc::new(AlwaysHeld(1)));
        let (status, answer) = holder.post(&stop_path(), None).await;
        assert_eq!(status, 404, "no ledger: {answer}");
        holder
            .ledger(1)
            .write(
                &run_id(),
                &Event::Claimed {
                    machine: "machine-0".into(),
                    github_user: "softfac-bot".into(),
                },
                &Cause::new(CauseStep::Pass, "claimed"),
            )
            .unwrap();
        let (status, answer) = holder.post(&stop_path(), None).await;
        assert_eq!(status, 409, "{answer}");
        assert!(
            answer["error"]
                .as_str()
                .unwrap()
                .contains("is not building"),
            "{answer}"
        );
        let (status, _) = holder.post("/api/factory/runs/nonsense/stop", None).await;
        assert_eq!(status, 404);
        assert_eq!(stops_held(holder), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_stop_reaches_the_holder_of_its_runs_repo_and_not_the_coordinator_or_another_projects_holder()
     {
        // The other project is listed first, so only the run's repo picks its holder.
        let projects = [
            (other_project(), "https://github.com/rawphp/other", on()),
            (project_id(), "https://github.com/rawphp/softfac", on()),
        ];
        let fleet = fleet_of(3, &projects).await;
        let (coordinator, asked, holder) = (&fleet[0], &fleet[1], &fleet[2]);
        // The coordinator holds the other project's lease; the third machine holds the run's.
        coordinator.hold_of(
            other_project(),
            "rawphp/other",
            LeaseState::Held { generation: 7 },
            Arc::new(AlwaysHeld(7)),
        );
        coordinator.write_status(FactoryStatus {
            project: other_project(),
            ..holding(7, 1)
        });
        holder.hold(LeaseState::Held { generation: 3 }, Arc::new(AlwaysHeld(3)));
        holder.write_status(holding(3, 1));
        building_run(holder, 3);
        until(|| asked.statuses().len() == 1 && asked.statuses_of(other_project()).len() == 1)
            .await;
        let (status, answer) = asked.post(&stop_path(), None).await;
        assert_eq!(status, 200, "{answer}");
        let events = holder.store.lock().unwrap().run_events(&run_id()).unwrap();
        let stop = events.last().unwrap();
        assert_eq!(stop.event, "stop_requested");
        assert_eq!(stop.generation, 3, "written by the run's holder");
        assert_eq!(stops_held(holder), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_stop_finds_the_lease_of_a_repo_whose_url_has_capitals() {
        let fleet = fleet(2, "https://github.com/RawPHP/Softfac", on()).await;
        let (holder, other) = (&fleet[0], &fleet[1]);
        // The service names the repo as its URL does; a run id folds it.
        holder.hold_of(
            project_id(),
            "RawPHP/Softfac",
            LeaseState::Held { generation: 2 },
            Arc::new(AlwaysHeld(2)),
        );
        holder.write_status(holding(2, 1));
        building_run(holder, 2);
        until(|| other.statuses().len() == 1).await;
        let (status, answer) = other.post(&stop_path(), None).await;
        assert_eq!(status, 200, "carried to the holder: {answer}");
        let (status, answer) = holder.post(&stop_path(), None).await;
        assert_eq!(status, 200, "on the holder: {answer}");
        assert_eq!(answer["already"], json!(true), "{answer}");
        assert_eq!(stops_held(holder), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_stop_on_a_machine_whose_own_status_holds_but_whose_lease_lapsed_is_refused() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let alone = &fleet[0];
        alone.write_status(holding(1, 1));
        building_run(alone, 1);
        let (status, answer) = alone.post(&stop_path(), None).await;
        assert_eq!(status, 409, "{answer}");
        assert!(
            answer["error"].as_str().unwrap().contains("no longer"),
            "{answer}"
        );
        assert_eq!(stops_held(alone), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn turning_a_project_on_again_with_no_login_takes_the_coordinators_default_now() {
        let held = ProjectFactory {
            on: false,
            logins: vec!["old-bot".into()],
            paused: false,
            ..Default::default()
        };
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), Some(held)).await;
        let (coordinator, other) = (&fleet[0], &fleet[1]);
        coordinator
            .secrets
            .set(GITHUB_DEFAULT, "coord-bot")
            .unwrap();
        let (status, answer) = other
            .post(
                &project_path(),
                Some(json!({ "on": true, "paused": false })),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        let wanted = ProjectFactory {
            on: true,
            logins: vec!["coord-bot".into()],
            paused: false,
            ..Default::default()
        };
        until(|| factory_of(other).as_ref() == Some(&wanted)).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_project_already_on_keeps_taking_edits_and_only_turning_on_checks_its_url() {
        let ssh = fleet(1, "git@github.com:rawphp/softfac.git", on()).await;
        let alone = &ssh[0];
        let (status, answer) = alone
            .post(
                &project_path(),
                Some(json!({ "on": true, "paused": true, "login": "softfac-bot" })),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(
            factory_of(alone),
            Some(ProjectFactory {
                paused: true,
                ..on().unwrap()
            })
        );
        // A URL that names no repo is no GitHub repo.
        let bare = fleet(1, "https://github.com/", None).await;
        let (status, answer) = bare[0]
            .post(
                &project_path(),
                Some(json!({ "on": true, "paused": false, "login": "softfac-bot" })),
            )
            .await;
        assert_eq!(status, 422, "{answer}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_turn_on_carried_to_a_machine_that_does_not_act_is_refused_and_sent_nowhere() {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
        let (coordinator, other) = (&fleet[0], &fleet[1]);
        coordinator
            .secrets
            .set(GITHUB_DEFAULT, "coord-bot")
            .unwrap();
        other.secrets.set(GITHUB_DEFAULT, "other-bot").unwrap();
        let (status, said) = other
            .send(
                "POST",
                &project_path(),
                Some(json!({ "on": true, "paused": false })),
                &[(CARRIED, "1")],
            )
            .await;
        assert_eq!(status, 503, "{said}");
        tokio::time::sleep(Duration::from_millis(500)).await;
        for machine in [coordinator, other] {
            assert_eq!(factory_of(machine), None);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_write_is_refused_before_it_is_made_when_the_secret_store_cannot_be_read() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let alone = &fleet[0];
        alone.hold(LeaseState::Held { generation: 1 }, Arc::new(AlwaysHeld(1)));
        building_run(alone, 1);
        alone.secrets.readable(false);
        let (status, said) = alone
            .post("/api/factory/settings", Some(fleet_body(|_| {})))
            .await;
        assert_eq!(status, 503, "{said}");
        let (status, said) = alone
            .post(
                &project_path(),
                Some(json!({ "on": true, "paused": true, "login": "softfac-bot" })),
            )
            .await;
        assert_eq!(status, 503, "{said}");
        let (status, said) = alone.post(&stop_path(), None).await;
        assert_eq!(status, 503, "{said}");
        assert_eq!(alone.settings().factory, None);
        assert_eq!(factory_of(alone), on());
        assert_eq!(stops_held(alone), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_turn_on_that_needs_the_default_is_503_while_the_coordinators_store_cannot_be_read() {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
        let (coordinator, other) = (&fleet[0], &fleet[1]);
        coordinator
            .secrets
            .set(GITHUB_DEFAULT, "coord-bot")
            .unwrap();
        coordinator.secrets.readable(false);
        for asked in [other, coordinator] {
            let (status, answer) = asked
                .post(
                    &project_path(),
                    Some(json!({ "on": true, "paused": false })),
                )
                .await;
            assert_eq!(status, 503, "{answer}");
        }
        // The read of the default itself fails: still 503, never "no default login".
        coordinator.secrets.readable_for(0);
        let (status, answer) = coordinator
            .post(
                &project_path(),
                Some(json!({ "on": true, "paused": false })),
            )
            .await;
        assert_eq!(status, 503, "{answer}");
        assert_eq!(factory_of(coordinator), None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_write_made_before_the_store_stopped_reading_is_200_with_its_strings_unreadable() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        // The store reads for the check before the write, and not for the answer after it.
        let body = fleet_body(|body| {
            body.insert("model".into(), json!(TOKEN));
        });
        alone.secrets.readable_for(1);
        let (status, said) = alone
            .send("POST", "/api/factory/settings", Some(body), &[])
            .await;
        assert_eq!(status, 200, "{said}");
        assert!(!said.contains(TOKEN), "{said}");
        let answer: Value = serde_json::from_str(&said).unwrap();
        assert_eq!(answer["unreadable"], json!(true), "{answer}");
        assert_eq!(
            answer["settings"]["model"],
            json!(crate::secrets::HIDDEN_UNREADABLE)
        );
        assert_eq!(
            alone.settings().factory.map(|f| f.model),
            Some(TOKEN.to_owned()),
            "the edit was made"
        );
        alone.secrets.readable_for(1);
        let (status, said) = alone
            .send(
                "POST",
                &project_path(),
                Some(json!({ "on": true, "paused": false, "login": "softfac-bot" })),
                &[],
            )
            .await;
        assert_eq!(status, 200, "{said}");
        let answer: Value = serde_json::from_str(&said).unwrap();
        assert_eq!(answer["unreadable"], json!(true), "{answer}");
        assert_eq!(
            answer["factory"]["logins"],
            json!([crate::secrets::HIDDEN_UNREADABLE])
        );
        assert_eq!(
            answer["factory"]["login"],
            json!(crate::secrets::HIDDEN_UNREADABLE)
        );
        assert_eq!(
            factory_of(alone).map(|f| f.first_login().to_owned()),
            Some("softfac-bot".into())
        );

        alone.secrets.readable_for(1);
        let (status, said) = alone
            .send(
                "POST",
                "/api/factory/hosts/vims",
                Some(json!({ "login": "softfac-bot", "vcpu_limit": 2 })),
                &[],
            )
            .await;
        assert_eq!(status, 200, "{said}");
        let answer: Value = serde_json::from_str(&said).unwrap();
        assert_eq!(answer["unreadable"], json!(true), "{answer}");
        assert_eq!(
            answer["settings"]["login"],
            json!(crate::secrets::HIDDEN_UNREADABLE),
            "{answer}"
        );
        alone.secrets.readable_for(1);
        let (status, said) = alone
            .send(
                "POST",
                &host_path(),
                Some(host_body(false, true, "portal", "")),
                &[],
            )
            .await;
        assert_eq!(status, 200, "{said}");
        let answer: Value = serde_json::from_str(&said).unwrap();
        assert_eq!(answer["unreadable"], json!(true), "{answer}");
        assert_eq!(
            answer["host"]["template"],
            json!(crate::secrets::HIDDEN_UNREADABLE),
            "{answer}"
        );
        assert_eq!(
            host_of(alone).map(|host| host.paused),
            Some(true),
            "the edit was made"
        );

        // A stop recorded on the holder, the store failing after the check.
        alone.hold(LeaseState::Held { generation: 1 }, Arc::new(AlwaysHeld(1)));
        building_run(alone, 1);
        alone.secrets.readable_for(1);
        let (status, said) = alone.send("POST", &stop_path(), None, &[]).await;
        assert_eq!(status, 200, "{said}");
        let answer: Value = serde_json::from_str(&said).unwrap();
        assert_eq!(answer["stopped"], json!(true), "{answer}");
        assert_eq!(answer["unreadable"], json!(true), "{answer}");
        assert_eq!(answer["message"], json!(crate::secrets::HIDDEN_UNREADABLE));
        assert_eq!(stops_held(alone), 1, "the stop was recorded");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_write_made_while_the_store_reads_answers_unreadable_false() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        let (status, answer) = alone
            .post(
                "/api/factory/settings",
                Some(fleet_body(|body| {
                    body.insert("model".into(), json!("opus"));
                })),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["unreadable"], json!(false), "{answer}");
        assert_eq!(answer["settings"]["model"], json!("opus"));
        let (status, answer) = alone
            .post(
                &project_path(),
                Some(json!({ "on": true, "paused": false, "login": "softfac-bot" })),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["unreadable"], json!(false), "{answer}");
        let (status, answer) = alone
            .post(
                "/api/factory/hosts/vims",
                Some(json!({ "login": "softfac-bot", "vcpu_limit": 2 })),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["unreadable"], json!(false), "{answer}");
        let (status, answer) = alone
            .post(&host_path(), Some(host_body(false, true, "portal", "")))
            .await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["unreadable"], json!(false), "{answer}");
        alone.hold(LeaseState::Held { generation: 1 }, Arc::new(AlwaysHeld(1)));
        building_run(alone, 1);
        let (status, answer) = alone.post(&stop_path(), None).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["unreadable"], json!(false), "{answer}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_answer_is_refused_whole_when_the_secret_store_cannot_be_read() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
        let alone = &fleet[0];
        alone.write_status(holding(1, 1));
        building_run(alone, 1);
        alone.secrets.readable(false);
        for path in [
            "/api/factory".to_owned(),
            format!("/api/factory/runs/{}", run_id()),
        ] {
            let (status, body) = alone.send("GET", &path, None, &[]).await;
            assert_eq!(status, 503, "{path}: {body}");
            assert!(!body.contains(&project_id().to_string()), "{body}");
        }
    }

    // ----- POST /api/projects/{id}/factory -----

    fn project_path() -> String {
        format!("/api/projects/{}/factory", project_id())
    }

    fn factory_of(machine: &Served) -> Option<ProjectFactory> {
        machine
            .settings()
            .project_factory
            .get(&project_id())
            .cloned()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn turning_on_a_project_whose_repo_is_not_on_github_over_https_is_422_with_the_reason() {
        for repo in [
            "git@github.com:rawphp/softfac.git",
            "ssh://git@github.com/rawphp/softfac.git",
            "https://gitlab.com/rawphp/softfac",
            "http://github.com/rawphp/softfac",
        ] {
            let fleet = fleet(2, repo, None).await;
            let (alone, other) = (&fleet[0], &fleet[1]);
            alone.secrets.set(GITHUB_DEFAULT, "coord-bot").unwrap();
            // With a login named, and with none, which takes the coordinator's default: asked
            // of the coordinator, and carried to it.
            for (asked, body) in [
                (
                    alone,
                    json!({ "on": true, "paused": false, "login": "softfac-bot" }),
                ),
                (alone, json!({ "on": true, "paused": false })),
                (other, json!({ "on": true, "paused": false })),
            ] {
                let (status, answer) = asked.post(&project_path(), Some(body.clone())).await;
                assert_eq!(status, 422, "{repo} {body}: {answer}");
                let said = answer["error"].as_str().unwrap();
                assert!(said.contains("https://github.com/"), "{said}");
            }
            assert_eq!(factory_of(alone), None, "{repo}: nothing was sent");
            // Off, or a pause, is no turning on.
            let (status, answer) = alone
                .post(
                    &project_path(),
                    Some(json!({ "on": false, "paused": true })),
                )
                .await;
            assert_eq!(status, 200, "{repo}: {answer}");
            assert_eq!(
                factory_of(alone),
                Some(ProjectFactory {
                    on: false,
                    logins: vec![],
                    paused: true,
                    ..Default::default()
                })
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn turning_on_with_no_login_takes_the_acting_coordinators_default() {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
        let (coordinator, other) = (&fleet[0], &fleet[1]);
        coordinator
            .secrets
            .set(GITHUB_DEFAULT, "coord-bot")
            .unwrap();
        other.secrets.set(GITHUB_DEFAULT, "other-bot").unwrap();
        let (status, answer) = other
            .post(
                &project_path(),
                Some(json!({ "on": true, "paused": false })),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        let wanted = ProjectFactory {
            on: true,
            logins: vec!["coord-bot".into()],
            paused: false,
            ..Default::default()
        };
        assert_eq!(
            answer["factory"],
            serde_json::to_value(wanted.with_legacy_login()).unwrap()
        );
        assert_eq!(answer["factory"]["login"], "coord-bot", "{answer}");
        until(|| factory_of(other).as_ref() == Some(&wanted)).await;
        assert_eq!(factory_of(coordinator), Some(wanted));

        // A login named is written as named, through the coordinator from any machine.
        let (status, answer) = other
            .post(
                &project_path(),
                Some(json!({ "on": true, "paused": true, "login": "named-bot" })),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        let wanted = ProjectFactory {
            on: true,
            logins: vec!["named-bot".into()],
            paused: true,
            ..Default::default()
        };
        until(|| factory_of(coordinator).as_ref() == Some(&wanted)).await;
        // A project that is on acts as its login: an edit of it that names none is refused,
        // from any machine, and changes nothing.
        for login in [json!(null), json!(""), json!("  ")] {
            for asked in [other, coordinator] {
                let (status, answer) = asked
                    .post(
                        &project_path(),
                        Some(json!({ "on": true, "paused": false, "login": login })),
                    )
                    .await;
                assert_eq!(status, 422, "{login}: {answer}");
                assert!(
                    answer["error"].as_str().unwrap().contains("login"),
                    "{answer}"
                );
            }
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(factory_of(coordinator), Some(wanted));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_blank_login_names_none_and_takes_the_default_when_turning_on() {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
        let (coordinator, other) = (&fleet[0], &fleet[1]);
        coordinator
            .secrets
            .set(GITHUB_DEFAULT, "coord-bot")
            .unwrap();
        let (status, answer) = other
            .post(
                &project_path(),
                Some(json!({ "on": true, "paused": false, "login": "  " })),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        let wanted = ProjectFactory {
            on: true,
            logins: vec!["coord-bot".into()],
            paused: false,
            ..Default::default()
        };
        until(|| factory_of(other).as_ref() == Some(&wanted)).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_project_edit_stores_its_logins_in_order_without_duplicates() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        let (status, answer) = alone
            .post(
                &project_path(),
                Some(json!({
                    "on": true, "paused": false,
                    "logins": ["tomkaczocha", " rawphp ", "", "TomKaczocha", "rawphp", "other-bot"],
                })),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        let wanted = ProjectFactory {
            on: true,
            logins: vec!["tomkaczocha".into(), "rawphp".into(), "other-bot".into()],
            ..Default::default()
        };
        assert_eq!(factory_of(alone), Some(wanted));
        assert_eq!(answer["factory"]["login"], "tomkaczocha");
        assert_eq!(
            answer["factory"]["logins"],
            json!(["tomkaczocha", "rawphp", "other-bot"])
        );
    }

    /// A client on the previous release (a browser tab left open across a deploy) sends the
    /// whole setting with `login` alone. Naming the stored first login, it keeps the stored
    /// list; naming another, it is that one login.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_login_only_edit_naming_the_stored_first_login_keeps_the_stored_list() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        let (status, answer) = alone
            .post(
                &project_path(),
                Some(json!({ "on": true, "paused": false, "logins": ["tomkaczocha", "rawphp"] })),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        let (status, answer) = alone
            .post(
                &project_path(),
                Some(json!({ "on": true, "paused": true, "login": "TomKaczocha" })),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        let kept = ProjectFactory {
            on: true,
            logins: vec!["tomkaczocha".into(), "rawphp".into()],
            paused: true,
            ..Default::default()
        };
        assert_eq!(factory_of(alone), Some(kept));
        assert_eq!(
            answer["factory"]["logins"],
            json!(["tomkaczocha", "rawphp"])
        );
        let (status, answer) = alone
            .post(
                &project_path(),
                Some(json!({ "on": true, "paused": true, "login": "rawphp" })),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(
            factory_of(alone).map(|factory| factory.logins),
            Some(vec!["rawphp".to_owned()])
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_project_edit_with_a_bad_login_in_its_list_writes_nothing() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        let (status, answer) = alone
            .post(
                &project_path(),
                Some(json!({ "on": true, "paused": false, "logins": ["rawphp", "bad/login"] })),
            )
            .await;
        assert_eq!(status, 422, "{answer}");
        assert!(
            answer["error"]
                .as_str()
                .unwrap()
                .contains(crate::secrets::LOGIN_RULE),
            "{answer}"
        );
        assert_eq!(factory_of(alone), None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_project_edit_naming_both_login_and_logins_is_refused() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        let (status, answer) = alone
            .post(
                &project_path(),
                Some(json!({
                    "on": true, "paused": false, "login": "rawphp", "logins": ["rawphp"],
                })),
            )
            .await;
        assert_eq!(status, 422, "{answer}");
        assert!(
            answer["error"].as_str().unwrap().contains("logins"),
            "{answer}"
        );
        assert_eq!(factory_of(alone), None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_empty_list_of_logins_names_none() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        alone.secrets.set(GITHUB_DEFAULT, "coord-bot").unwrap();
        let (status, answer) = alone
            .post(
                &project_path(),
                Some(json!({ "on": true, "paused": false, "logins": [] })),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(
            factory_of(alone).map(|f| f.logins),
            Some(vec!["coord-bot".to_owned()])
        );
        let (status, answer) = alone
            .post(
                &project_path(),
                Some(json!({ "on": true, "paused": false, "logins": [" "] })),
            )
            .await;
        assert_eq!(status, 422, "{answer}");
        let (status, answer) = alone
            .post(
                &project_path(),
                Some(json!({ "on": false, "paused": false, "logins": [] })),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(
            factory_of(alone).map(|f| (f.on, f.logins)),
            Some((false, vec![]))
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn turning_on_with_no_login_where_the_coordinator_has_no_default_is_refused() {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
        let (coordinator, other) = (&fleet[0], &fleet[1]);
        // Only a machine that is not the coordinator names a default: it is not used.
        other.secrets.set(GITHUB_DEFAULT, "other-bot").unwrap();
        let (status, answer) = other
            .post(
                &project_path(),
                Some(json!({ "on": true, "paused": false })),
            )
            .await;
        assert_eq!(status, 422, "{answer}");
        assert!(
            answer["error"].as_str().unwrap().contains("login"),
            "{answer}"
        );
        assert_eq!(factory_of(coordinator), None);
        assert_eq!(factory_of(other), None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn turning_on_with_no_login_where_the_coordinators_default_is_no_login_is_refused() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        // What is stored is no login: the same answer as no default at all.
        alone.secrets.set(GITHUB_DEFAULT, "not a/login").unwrap();
        let (status, answer) = alone
            .post(
                &project_path(),
                Some(json!({ "on": true, "paused": false })),
            )
            .await;
        assert_eq!(status, 422, "{answer}");
        assert!(
            answer["error"]
                .as_str()
                .unwrap()
                .contains("the coordinator names no default login"),
            "{answer}"
        );
        assert_eq!(factory_of(alone), None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_turn_on_with_no_login_answers_the_default_login_it_chose_and_one_that_named_a_login_answers_none()
     {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
        let (coordinator, other) = (&fleet[0], &fleet[1]);
        coordinator
            .secrets
            .set(GITHUB_DEFAULT, "coord-bot")
            .unwrap();
        let (status, answer) = other
            .post(
                &project_path(),
                Some(json!({ "on": true, "paused": false })),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["default_login"], json!("coord-bot"), "{answer}");
        assert_eq!(answer["unreadable"], json!(false), "{answer}");
        let (status, answer) = other
            .post(
                &project_path(),
                Some(json!({ "on": true, "paused": true, "login": "named-bot" })),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        assert!(answer.get("default_login").is_none(), "{answer}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_default_login_is_hidden_like_any_string_when_the_store_reads() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        alone.secrets.set(GITHUB_DEFAULT, "coord-bot").unwrap();
        alone.secrets.set("github:someone", "coord-bot").unwrap();
        let (status, answer) = alone
            .post(
                &project_path(),
                Some(json!({ "on": true, "paused": false })),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["unreadable"], json!(false), "{answer}");
        assert!(!answer.to_string().contains("coord-bot"), "{answer}");
        assert_eq!(answer["default_login"], json!("***"), "{answer}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_default_login_is_answered_in_the_clear_when_the_store_stops_reading_after_the_check()
     {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        alone.secrets.set(GITHUB_DEFAULT, "coord-bot").unwrap();
        alone.secrets.readable_for(2);
        let (status, said) = alone
            .send(
                "POST",
                &project_path(),
                Some(json!({ "on": true, "paused": false })),
                &[],
            )
            .await;
        assert_eq!(status, 200, "{said}");
        let answer: Value = serde_json::from_str(&said).unwrap();
        assert_eq!(answer["unreadable"], json!(true), "{answer}");
        assert_eq!(
            answer["factory"]["logins"],
            json!([crate::secrets::HIDDEN_UNREADABLE]),
            "{answer}"
        );
        assert_eq!(
            answer["factory"]["login"],
            json!(crate::secrets::HIDDEN_UNREADABLE),
            "{answer}"
        );
        assert_eq!(answer["default_login"], json!("coord-bot"), "{answer}");
        let mut keys: Vec<&String> = answer.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(keys, ["default_login", "factory", "unreadable"], "{answer}");
        assert_eq!(
            factory_of(alone).map(|f| f.logins),
            Some(vec!["coord-bot".to_owned()])
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_refused_factory_edit_names_the_field_it_refuses() {
        let github = format!("https://github.com/{REPO}");
        let fleet_on = fleet(2, &github, on()).await;
        let fleet_off = fleet(2, &github, None).await;
        let fleet_ssh = fleet(2, "git@github.com:rawphp/softfac.git", None).await;
        let (alone, other) = (&fleet_off[0], &fleet_off[1]);
        // The coordinator names no default: asked of it, and carried to it.
        for (asked, body, field) in [
            (
                alone,
                json!({ "on": true, "paused": false, "login": "a", "logins": ["a"] }),
                "logins",
            ),
            (
                alone,
                json!({ "on": true, "paused": false, "logins": ["bad/login"] }),
                "logins",
            ),
            (
                alone,
                json!({ "on": true, "paused": false, "login": "bad/login" }),
                "logins",
            ),
            (alone, json!({ "on": true, "paused": false }), "logins"),
            (other, json!({ "on": true, "paused": false }), "logins"),
            (
                &fleet_on[0],
                json!({ "on": true, "paused": false }),
                "logins",
            ),
            (
                &fleet_on[1],
                json!({ "on": true, "paused": true }),
                "logins",
            ),
            (
                &fleet_ssh[0],
                json!({ "on": true, "paused": false, "login": "softfac-bot" }),
                "on",
            ),
            (&fleet_ssh[0], json!({ "on": true, "paused": false }), "on"),
            (&fleet_ssh[1], json!({ "on": true, "paused": false }), "on"),
        ] {
            let (status, answer) = asked.post(&project_path(), Some(body.clone())).await;
            assert_eq!(status, 422, "{body}: {answer}");
            assert_eq!(answer["field"], json!(field), "{body}: {answer}");
            assert!(answer["error"].is_string(), "{answer}");
        }
        // A body of another shape, and a project not held, name none.
        let (status, answer) = alone
            .post(
                &project_path(),
                Some(json!({ "on": "yes", "paused": false })),
            )
            .await;
        assert_eq!(status, 422, "{answer}");
        assert!(answer.get("field").is_none(), "{answer}");
        let unknown = ProjectId(uuid::Uuid::from_u128(0x99));
        let (status, answer) = alone
            .post(
                &format!("/api/projects/{unknown}/factory"),
                Some(json!({ "on": false, "paused": false })),
            )
            .await;
        assert_eq!(status, 404, "{answer}");
        assert!(answer.get("field").is_none(), "{answer}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_project_edit_that_is_not_what_the_route_takes_is_refused() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        for (body, status) in [
            (
                json!({ "on": true, "paused": false, "login": "bad/login" }),
                422,
            ),
            (
                json!({ "on": true, "paused": false, "login": "x".repeat(40) }),
                422,
            ),
            (json!({ "on": true, "paused": false, "login": 7 }), 422),
            (json!({ "on": "yes", "paused": false }), 422),
            (json!({ "on": true }), 422),
            (json!({ "paused": true }), 422),
            (
                json!({ "on": false, "paused": false, "colour": "red" }),
                422,
            ),
            (json!(["on"]), 422),
        ] {
            let (said, answer) = alone.post(&project_path(), Some(body.clone())).await;
            assert_eq!(said, status, "{body}: {answer}");
        }
        let (status, _) = alone.send("POST", &project_path(), None, &[]).await;
        assert_eq!(status, 400, "no JSON");
        let unknown = ProjectId(uuid::Uuid::from_u128(0x99));
        let (status, _) = alone
            .post(
                &format!("/api/projects/{unknown}/factory"),
                Some(json!({ "on": false, "paused": false })),
            )
            .await;
        assert_eq!(status, 404);
        assert_eq!(factory_of(alone), None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_edit_may_name_a_priority_and_one_that_leaves_it_out_keeps_the_stored_one() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        let (status, answer) = alone
            .post(
                &project_path(),
                Some(json!({ "on": false, "paused": false, "priority": "high" })),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["factory"]["priority"], "high");
        until(|| factory_of(alone).is_some_and(|f| f.priority == Priority::High)).await;

        // A client that does not know the field never resets it.
        let (status, answer) = alone
            .post(
                &project_path(),
                Some(json!({ "on": false, "paused": true })),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["factory"]["priority"], "high");
        until(|| factory_of(alone).is_some_and(|f| f.paused)).await;
        assert_eq!(factory_of(alone).unwrap().priority, Priority::High);

        // GET /api/factory gives each project's priority.
        let (_, view) = alone.get("/api/factory").await;
        for project in view["projects"].as_array().unwrap() {
            assert!(project["factory"]["priority"].is_string(), "{project}");
        }
        assert_eq!(view["projects"][0]["factory"]["priority"], "high");

        let (status, answer) = alone
            .post(
                &project_path(),
                Some(json!({ "on": false, "paused": true, "priority": "low" })),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        until(|| factory_of(alone).is_some_and(|f| f.priority == Priority::Low)).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_unknown_priority_is_refused_and_changes_nothing() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        let (status, answer) = alone
            .post(
                &project_path(),
                Some(json!({ "on": false, "paused": true, "priority": "high" })),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        let stored = ProjectFactory {
            paused: true,
            priority: Priority::High,
            ..Default::default()
        };
        until(|| factory_of(alone).as_ref() == Some(&stored)).await;
        for priority in [json!("urgent"), json!("High")] {
            let (status, answer) = alone
                .post(
                    &project_path(),
                    Some(json!({ "on": false, "paused": false, "priority": priority })),
                )
                .await;
            assert_eq!(status, 422, "{priority}: {answer}");
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(factory_of(alone), Some(stored.clone()));
        // A null priority names none, so the stored one is kept.
        let (status, answer) = alone
            .post(
                &project_path(),
                Some(json!({ "on": false, "paused": true, "priority": null })),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["factory"]["priority"], "high");
    }

    mod the_arbiter_login {
        use super::*;

        const ARB: &str = "foundry-arbiter";

        fn held_arbiter(machine: &Served, arbiter: &str) -> ProjectFactory {
            let stored = ProjectFactory {
                arbiter: arbiter.into(),
                ..ProjectFactory::default()
            };
            let mut store = machine.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings
                .project_factory
                .insert(project_id(), stored.clone());
            assert!(store.apply_settings(settings).unwrap());
            stored
        }

        async fn saved(machine: &Served, body: Value) -> Value {
            let (status, answer) = machine.post(&project_path(), Some(body.clone())).await;
            assert_eq!(status, 200, "{body}: {answer}");
            answer
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_edit_naming_an_arbiter_saves_and_keeps_the_held_arbiter_unchanged() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            held_arbiter(alone, ARB);
            for arbiter in ["someone-else", "", ARB] {
                let answer = saved(
                    alone,
                    json!({ "on": false, "paused": arbiter.is_empty(), "arbiter": arbiter }),
                )
                .await;
                assert_eq!(answer["factory"]["arbiter"], ARB, "{arbiter}: {answer}");
            }
            let answer = saved(alone, json!({ "on": false, "paused": false })).await;
            assert_eq!(answer["factory"]["arbiter"], ARB, "{answer}");
            until(|| factory_of(alone).is_some_and(|f| !f.paused && f.arbiter == ARB)).await;
            let (_, view) = alone.get("/api/factory").await;
            assert_eq!(view["projects"][0]["factory"]["arbiter"], ARB);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_edit_naming_an_arbiter_with_none_held_stores_none() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            let answer = saved(
                alone,
                json!({ "on": false, "paused": true, "arbiter": ARB }),
            )
            .await;
            assert!(answer["factory"].get("arbiter").is_none(), "{answer}");
            until(|| factory_of(alone).is_some_and(|f| f.paused)).await;
            assert_eq!(factory_of(alone).unwrap().arbiter, "");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_arbiter_that_is_no_login_or_equals_a_login_is_not_checked() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            for body in [
                json!({ "on": false, "paused": false, "arbiter": "foundry-app[bot]" }),
                json!({ "on": false, "paused": false, "arbiter": "bad/name" }),
                json!({ "on": true, "paused": false, "logins": ["Builder-Bot"], "arbiter": "builder-bot" }),
                json!({ "on": true, "paused": false, "login": "solo-bot", "arbiter": "Solo-Bot" }),
            ] {
                let answer = saved(alone, body.clone()).await;
                assert!(
                    answer["factory"].get("arbiter").is_none(),
                    "{body}: {answer}"
                );
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn logins_equal_to_the_held_arbiter_are_saved_and_the_arbiter_is_kept() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            held_arbiter(alone, ARB);
            let answer = saved(
                alone,
                json!({ "on": true, "paused": false, "logins": ["Foundry-Arbiter"] }),
            )
            .await;
            assert_eq!(answer["factory"]["arbiter"], ARB, "{answer}");
            until(|| {
                factory_of(alone)
                    .is_some_and(|f| f.logins == ["Foundry-Arbiter"] && f.arbiter == ARB)
            })
            .await;
        }
    }

    mod allowed_machines {
        use super::*;

        const GONE: MachineId = MachineId(uuid::Uuid::from_u128(0xdead));

        fn limited(machines: &[MachineId]) -> ProjectFactory {
            ProjectFactory {
                machines: machines.iter().copied().collect(),
                ..Default::default()
            }
        }

        async fn saved(machine: &Served, body: Value) -> Value {
            let (status, answer) = machine.post(&project_path(), Some(body.clone())).await;
            assert_eq!(status, 200, "{body}: {answer}");
            answer
        }

        async fn holding(machine: &Served, factory: ProjectFactory) {
            until(|| factory_of(machine).as_ref() == Some(&factory)).await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_edit_naming_machines_stores_them_one_leaving_them_out_keeps_them_and_an_empty_list_clears_them()
         {
            let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
            let (saver, other) = (&fleet[0], &fleet[1]);
            let answer = saved(
                saver,
                json!({ "on": false, "paused": false, "machines": [other.me] }),
            )
            .await;
            assert_eq!(answer["factory"]["machines"], json!([other.me]));
            for machine in &fleet {
                holding(machine, limited(&[other.me])).await;
            }
            let (_, view) = saver.get("/api/factory").await;
            assert_eq!(
                view["projects"][0]["factory"]["machines"],
                json!([other.me])
            );

            for body in [
                json!({ "on": false, "paused": true }),
                json!({ "on": false, "paused": true, "machines": null }),
            ] {
                let answer = saved(saver, body).await;
                assert_eq!(answer["factory"]["machines"], json!([other.me]));
            }
            holding(
                saver,
                ProjectFactory {
                    paused: true,
                    ..limited(&[other.me])
                },
            )
            .await;

            let answer = saved(
                saver,
                json!({ "on": false, "paused": false, "machines": [] }),
            )
            .await;
            assert_eq!(answer["factory"].get("machines"), None);
            holding(saver, limited(&[])).await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_machine_that_is_not_in_the_fleet_is_refused_unless_the_list_already_holds_it() {
            let url = format!("https://github.com/{REPO}");
            let held = fleet(1, &url, Some(limited(&[GONE]))).await;
            let alone = &held[0];
            let answer = saved(
                alone,
                json!({ "on": false, "paused": true, "machines": [GONE, alone.me] }),
            )
            .await;
            assert_eq!(
                answer["factory"]["machines"].as_array().map(Vec::len),
                Some(2),
                "{answer}"
            );

            let fresh = fleet(1, &url, None).await;
            let (status, answer) = fresh[0]
                .post(
                    &project_path(),
                    Some(json!({ "on": false, "paused": false, "machines": [GONE] })),
                )
                .await;
            assert_eq!(status, 422, "{answer}");
            assert_eq!(answer["field"], json!("machines"));
            assert!(
                answer["error"]
                    .as_str()
                    .is_some_and(|error| error.contains(&GONE.to_string())),
                "{answer}"
            );
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(factory_of(&fresh[0]), None);
        }
    }

    mod a_projects_own_model {
        use super::*;

        fn on(model: &str, effort: &str) -> ProjectFactory {
            ProjectFactory {
                model: model.into(),
                effort: effort.into(),
                ..Default::default()
            }
        }

        async fn saved(machine: &Served, body: Value) -> Value {
            let (status, answer) = machine.post(&project_path(), Some(body.clone())).await;
            assert_eq!(status, 200, "{body}: {answer}");
            answer
        }

        async fn holding(machine: &Served, factory: ProjectFactory) {
            until(|| factory_of(machine).as_ref() == Some(&factory)).await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_edit_naming_a_model_or_effort_stores_it_one_leaving_it_out_keeps_it_and_an_empty_one_clears_it()
         {
            let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
            let saver = &fleet[0];
            let answer = saved(
                saver,
                json!({ "on": false, "paused": false, "model": "sonnet", "effort": "low" }),
            )
            .await;
            assert_eq!(answer["factory"]["model"], json!("sonnet"));
            assert_eq!(answer["factory"]["effort"], json!("low"));
            for machine in &fleet {
                holding(machine, on("sonnet", "low")).await;
            }
            let (_, view) = saver.get("/api/factory").await;
            assert_eq!(view["projects"][0]["factory"]["model"], json!("sonnet"));
            assert_eq!(view["projects"][0]["factory"]["effort"], json!("low"));

            for body in [
                json!({ "on": false, "paused": false }),
                json!({ "on": false, "paused": false, "model": null, "effort": null }),
            ] {
                let answer = saved(saver, body).await;
                assert_eq!(answer["factory"]["model"], json!("sonnet"));
                assert_eq!(answer["factory"]["effort"], json!("low"));
            }

            let answer = saved(
                saver,
                json!({ "on": false, "paused": false, "effort": "max" }),
            )
            .await;
            assert_eq!(answer["factory"]["model"], json!("sonnet"));
            assert_eq!(answer["factory"]["effort"], json!("max"));
            holding(saver, on("sonnet", "max")).await;

            let answer = saved(saver, json!({ "on": false, "paused": false, "model": "" })).await;
            assert_eq!(answer["factory"].get("model"), None, "{answer}");
            assert_eq!(answer["factory"]["effort"], json!("max"));
            holding(saver, on("", "max")).await;

            let answer = saved(saver, json!({ "on": false, "paused": false, "effort": "" })).await;
            assert_eq!(answer["factory"].get("effort"), None, "{answer}");
            holding(saver, on("", "")).await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_model_that_is_not_one_word_or_an_effort_the_factory_does_not_offer_is_refused_on_its_field()
         {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            for (body, field) in [
                (json!({ "model": "two words" }), "model"),
                (json!({ "model": "-x" }), "model"),
                (json!({ "effort": "ultra" }), "effort"),
                (json!({ "model": "opus", "effort": "High" }), "effort"),
            ] {
                let mut sent = json!({ "on": false, "paused": false });
                sent.as_object_mut()
                    .unwrap()
                    .extend(body.as_object().unwrap().clone());
                let (status, answer) = alone.post(&project_path(), Some(sent.clone())).await;
                assert_eq!(status, 422, "{sent}: {answer}");
                assert_eq!(answer["field"], json!(field), "{sent}: {answer}");
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(factory_of(alone), None);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_stored_effort_this_build_does_not_offer_is_kept_when_sent_back_beside_another_change()
         {
            let stored = on("", "hihg");
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), Some(stored)).await;
            let alone = &fleet[0];
            let sent = |effort: &str| json!({ "on": false, "paused": false, "priority": "high", "effort": effort });
            let answer = saved(alone, sent("hihg")).await;
            assert_eq!(answer["factory"]["effort"], json!("hihg"));
            assert_eq!(answer["factory"]["priority"], json!("high"));
            let (status, answer) = alone.post(&project_path(), Some(sent("ultra"))).await;
            assert_eq!(status, 422, "{answer}");
            assert_eq!(answer["field"], json!("effort"));
            assert_eq!(factory_of(alone).unwrap().effort, "hihg");
        }
    }

    mod the_project_defaults {
        use super::*;
        use foundry_proto::factory::{Follows, ProjectDefaults};

        fn with_defaults(login: &str, on: bool, priority: &str) -> Value {
            fleet_body(|body| {
                body.insert(
                    "project_defaults".into(),
                    json!({ "login": login, "on": on, "priority": priority }),
                );
            })
        }

        fn seed(fleet: &[Served]) {
            for machine in fleet {
                let mut store = machine.store.lock().unwrap();
                let mut settings = store.settings().unwrap();
                settings.seq += 1;
                settings.factory = Some(FactorySettings {
                    project_defaults: Some(ProjectDefaults::default()),
                    ..FactorySettings::default()
                });
                assert!(store.apply_settings(settings).unwrap());
            }
        }

        fn defaults_of(machine: &Served) -> Option<ProjectDefaults> {
            machine
                .settings()
                .factory
                .and_then(|factory| factory.project_defaults)
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn the_fleet_route_saves_the_defaults_moves_their_followers_and_keeps_them_when_left_out()
         {
            let follower = ProjectFactory {
                follows: Follows::ALL,
                ..Default::default()
            };
            let fleet = fleet(2, &format!("https://github.com/{REPO}"), Some(follower)).await;
            seed(&fleet);
            let saver = &fleet[0];
            let (status, answer) = saver
                .post(
                    "/api/factory/settings",
                    Some(with_defaults("softfac-bot", false, "high")),
                )
                .await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(
                answer["settings"]["project_defaults"],
                json!({ "login": "softfac-bot", "on": false, "priority": "high" })
            );
            let wanted = ProjectDefaults {
                login: "softfac-bot".into(),
                on: false,
                priority: Priority::High,
            };
            for machine in &fleet {
                until(|| defaults_of(machine).as_ref() == Some(&wanted)).await;
                until(|| {
                    factory_of(machine).is_some_and(|factory| {
                        factory.logins == ["softfac-bot"]
                            && factory.priority == Priority::High
                            && factory.paused
                    })
                })
                .await;
            }
            let (_, view) = saver.get("/api/factory").await;
            assert_eq!(
                view["settings"]["project_defaults"]["login"],
                json!("softfac-bot")
            );
            assert_eq!(
                view["projects"][0]["factory"]["follows"],
                json!({ "login": true, "on": true, "priority": true })
            );

            for body in [
                fleet_body(|body| {
                    body.insert("max_runs".into(), json!(4));
                }),
                fleet_body(|body| {
                    body.insert("project_defaults".into(), Value::Null);
                }),
            ] {
                let (status, answer) = saver.post("/api/factory/settings", Some(body)).await;
                assert_eq!(status, 200, "{answer}");
                assert_eq!(
                    answer["settings"]["project_defaults"]["login"],
                    json!("softfac-bot")
                );
            }

            for body in [
                with_defaults("not a login", true, "normal"),
                with_defaults("bot", true, "urgent"),
            ] {
                let (status, answer) = saver
                    .post("/api/factory/settings", Some(body.clone()))
                    .await;
                assert_eq!(status, 422, "{body}: {answer}");
                assert_eq!(answer["field"], json!("project_defaults"), "{answer}");
            }
            assert_eq!(defaults_of(saver), Some(wanted));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_turn_on_of_a_follower_of_a_blank_default_login_takes_the_coordinators_and_keeps_it()
         {
            let follower = ProjectFactory {
                follows: Follows::ALL,
                ..Default::default()
            };
            let fleet = fleet(2, &format!("https://github.com/{REPO}"), Some(follower)).await;
            seed(&fleet);
            let (coordinator, other) = (&fleet[0], &fleet[1]);
            coordinator
                .secrets
                .set(GITHUB_DEFAULT, "coord-bot")
                .unwrap();
            let (status, answer) = other
                .post(
                    "/api/factory/settings",
                    Some(with_defaults("", false, "normal")),
                )
                .await;
            assert_eq!(status, 200, "{answer}");
            until(|| fleet.iter().all(|machine| defaults_of(machine).is_some())).await;
            let (status, answer) = other
                .post(
                    &project_path(),
                    Some(json!({
                        "on": true,
                        "paused": false,
                        "logins": [],
                        "follows": { "login": true, "on": false, "priority": true },
                    })),
                )
                .await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(
                answer["factory"]["logins"],
                json!(["coord-bot"]),
                "{answer}"
            );
            assert_eq!(
                answer["factory"]["follows"],
                json!({ "login": false, "on": false, "priority": true })
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_turn_on_of_a_follower_that_names_no_login_takes_the_default_it_follows() {
            for follows in [
                json!({ "login": true, "on": false }),
                json!({ "on": false }),
            ] {
                let follower = ProjectFactory {
                    follows: Follows::ALL,
                    ..Default::default()
                };
                let fleet = fleet(1, &format!("https://github.com/{REPO}"), Some(follower)).await;
                seed(&fleet);
                let alone = &fleet[0];
                let (status, answer) = alone
                    .post(
                        "/api/factory/settings",
                        Some(with_defaults("bot", false, "normal")),
                    )
                    .await;
                assert_eq!(status, 200, "{answer}");
                let turn_on = json!({ "on": true, "paused": false, "follows": follows });
                let (status, answer) = alone.post(&project_path(), Some(turn_on)).await;
                assert_eq!(status, 200, "{answer}");
                assert_eq!(answer["factory"]["logins"], json!(["bot"]), "{answer}");
                assert_eq!(answer["factory"]["follows"]["login"], json!(true));
            }
        }

        async fn alone_with(stored: ProjectFactory) -> Vec<Served> {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), Some(stored)).await;
            seed(&fleet);
            fleet[0].secrets.set(GITHUB_DEFAULT, "ops").unwrap();
            let defaults = Some(with_defaults("bot", false, "normal"));
            let (status, answer) = fleet[0].post("/api/factory/settings", defaults).await;
            assert_eq!(status, 200, "{answer}");
            fleet
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_turn_on_of_a_project_with_no_login_that_does_not_follow_takes_the_coordinators()
        {
            let fleet = alone_with(ProjectFactory {
                logins: vec!["mine".into()],
                ..Default::default()
            })
            .await;
            let off = json!({ "on": false, "paused": false });
            let (status, answer) = fleet[0].post(&project_path(), Some(off)).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["factory"]["logins"], json!([]), "{answer}");
            let on = json!({ "on": true, "paused": false });
            let (status, answer) = fleet[0].post(&project_path(), Some(on)).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["factory"]["logins"], json!(["ops"]), "{answer}");
            assert!(!factory_of(&fleet[0]).unwrap().follows.login);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_turn_off_that_names_no_login_leaves_a_follower_on_the_default_login() {
            let fleet = alone_with(ProjectFactory {
                follows: Follows::ALL,
                ..Default::default()
            })
            .await;
            for on in [true, false, true] {
                let edit = json!({ "on": on, "paused": false });
                let (status, answer) = fleet[0].post(&project_path(), Some(edit)).await;
                assert_eq!(status, 200, "{answer}");
                assert_eq!(
                    answer["factory"]["logins"],
                    json!(["bot"]),
                    "{on}: {answer}"
                );
                assert_eq!(answer["factory"]["follows"]["login"], json!(true), "{on}");
            }
            let clear = json!({ "on": false, "paused": false, "logins": [] });
            let (status, answer) = fleet[0].post(&project_path(), Some(clear)).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["factory"]["logins"], json!([]), "{answer}");
            assert!(!factory_of(&fleet[0]).unwrap().follows.login);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_project_already_on_that_is_put_on_the_default_login_takes_it_with_no_login_named()
         {
            let stored = ProjectFactory {
                on: true,
                logins: vec!["mine".into()],
                ..Default::default()
            };
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), Some(stored)).await;
            seed(&fleet);
            let alone = &fleet[0];
            let defaults = Some(with_defaults("ops", true, "normal"));
            let (status, answer) = alone.post("/api/factory/settings", defaults).await;
            assert_eq!(status, 200, "{answer}");
            let edit = |follows: Value| json!({ "on": true, "paused": false, "follows": follows });
            let (status, answer) = alone.post(&project_path(), Some(edit(json!({})))).await;
            assert_eq!(status, 422, "{answer}");
            assert_eq!(answer["field"], json!("logins"), "{answer}");
            let follow = edit(json!({ "login": true }));
            let (status, answer) = alone.post(&project_path(), Some(follow)).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["factory"]["logins"], json!(["ops"]), "{answer}");
            assert_eq!(answer["factory"]["follows"]["login"], json!(true));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_project_does_not_follow_a_default_login_that_is_its_director() {
            let stored = ProjectFactory {
                logins: vec!["bot".into()],
                director: "Boss".into(),
                ..Default::default()
            };
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), Some(stored)).await;
            seed(&fleet);
            let alone = &fleet[0];
            let (status, answer) = alone
                .post(
                    "/api/factory/settings",
                    Some(with_defaults("boss", true, "normal")),
                )
                .await;
            assert_eq!(status, 200, "{answer}");
            let before = factory_of(alone);
            assert_eq!(before.as_ref().unwrap().logins, ["bot"]);
            let (status, answer) = alone
                .post(
                    &project_path(),
                    Some(json!({
                        "on": false,
                        "paused": false,
                        "logins": ["bot"],
                        "follows": { "login": true, "on": false, "priority": false },
                    })),
                )
                .await;
            assert_eq!(status, 422, "{answer}");
            assert_eq!(answer["field"], json!("director"), "{answer}");
            assert_eq!(factory_of(alone), before);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_project_edit_turning_a_flag_on_takes_the_default_and_one_leaving_follows_out_keeps_it()
         {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            seed(&fleet);
            let alone = &fleet[0];
            let (status, answer) = alone
                .post(
                    "/api/factory/settings",
                    Some(with_defaults("softfac-bot", false, "high")),
                )
                .await;
            assert_eq!(status, 200, "{answer}");
            let (status, answer) = alone
                .post(
                    &project_path(),
                    Some(json!({
                        "on": false,
                        "paused": false,
                        "priority": "low",
                        "follows": { "login": false, "on": false, "priority": true },
                    })),
                )
                .await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["factory"]["priority"], json!("high"));
            assert_eq!(
                answer["factory"]["follows"],
                json!({ "login": false, "on": false, "priority": true })
            );

            let (status, answer) = alone
                .post(
                    &project_path(),
                    Some(json!({ "on": false, "paused": true })),
                )
                .await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["factory"]["follows"]["priority"], json!(true));
            until(|| {
                factory_of(alone).is_some_and(|factory| factory.paused && factory.follows.priority)
            })
            .await;

            let (status, answer) = alone
                .post(
                    &project_path(),
                    Some(
                        json!({ "on": false, "paused": false, "priority": "high", "follows": { "login": false, "on": false, "priority": false } }),
                    ),
                )
                .await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["factory"].get("follows"), None, "{answer}");
            assert_eq!(answer["factory"]["priority"], json!("high"));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn defaults_sent_in_part_and_follows_with_an_unknown_key_are_refused() {
            let follower = ProjectFactory {
                follows: Follows::ALL,
                ..Default::default()
            };
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), Some(follower)).await;
            seed(&fleet);
            let alone = &fleet[0];
            let (status, answer) = alone
                .post(
                    "/api/factory/settings",
                    Some(with_defaults("softfac-bot", true, "normal")),
                )
                .await;
            assert_eq!(status, 200, "{answer}");
            until(|| factory_of(alone).is_some_and(|factory| factory.on)).await;
            let (defaults, factory) = (defaults_of(alone), factory_of(alone));
            for sent in [
                json!({ "login": "softfac-bot", "priority": "low" }),
                json!({}),
                json!({ "login": "softfac-bot", "on": true, "priority": "low", "model": "opus" }),
            ] {
                let body = fleet_body(|body| {
                    body.insert("project_defaults".into(), sent.clone());
                });
                let (status, answer) = alone.post("/api/factory/settings", Some(body)).await;
                assert_eq!(status, 422, "{sent}: {answer}");
                assert_eq!(answer["field"], json!("project_defaults"), "{answer}");
            }
            for follows in [
                json!({ "login": true, "on": true, "priority": true, "model": true }),
                json!({ "priority": "yes" }),
            ] {
                let sent = json!({ "on": true, "paused": false, "logins": ["softfac-bot"], "follows": follows });
                let (status, answer) = alone.post(&project_path(), Some(sent.clone())).await;
                assert_eq!(status, 422, "{sent}: {answer}");
            }
            assert_eq!(defaults_of(alone), defaults);
            assert_eq!(factory_of(alone), factory);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_save_that_names_one_flag_keeps_the_others() {
            let follower = ProjectFactory {
                follows: Follows::ALL,
                ..Default::default()
            };
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), Some(follower)).await;
            seed(&fleet);
            let alone = &fleet[0];
            for (follows, kept) in [
                (
                    json!({ "login": true, "on": true, "priority": true }),
                    json!({ "login": true, "on": true, "priority": true }),
                ),
                (
                    json!({ "priority": false }),
                    json!({ "login": true, "on": true, "priority": false }),
                ),
                (
                    json!({}),
                    json!({ "login": true, "on": true, "priority": false }),
                ),
                (
                    json!({ "priority": true, "login": null }),
                    json!({ "login": true, "on": true, "priority": true }),
                ),
            ] {
                let sent = json!({ "on": false, "paused": false, "priority": "normal", "follows": follows });
                let (status, answer) = alone.post(&project_path(), Some(sent.clone())).await;
                assert_eq!(status, 200, "{sent}: {answer}");
                assert_eq!(answer["factory"]["follows"], kept, "{sent}: {answer}");
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_followed_default_that_would_turn_on_a_project_that_cannot_be_on_is_refused() {
            for (repo, login, field) in [
                ("/srv/repos/local".to_owned(), "softfac-bot", "on"),
                (format!("https://github.com/{REPO}"), "", "logins"),
            ] {
                let fleet = fleet(1, &repo, Some(ProjectFactory::default())).await;
                let alone = &fleet[0];
                {
                    let mut store = alone.store.lock().unwrap();
                    let mut settings = store.settings().unwrap();
                    settings.seq += 1;
                    settings.factory = Some(FactorySettings {
                        project_defaults: Some(ProjectDefaults {
                            login: login.into(),
                            on: true,
                            priority: Priority::Normal,
                        }),
                        ..FactorySettings::default()
                    });
                    assert!(store.apply_settings(settings).unwrap());
                }
                let before = factory_of(alone);
                let (status, answer) = alone
                    .post(
                        &project_path(),
                        Some(json!({
                            "on": false,
                            "paused": false,
                            "follows": { "login": true, "on": true, "priority": true },
                        })),
                    )
                    .await;
                assert_eq!(status, 422, "{repo}: {answer}");
                assert_eq!(answer["field"], json!(field), "{repo}: {answer}");
                assert_eq!(factory_of(alone), before);
            }
        }
    }

    mod the_merge_queue_setting {
        use super::*;
        use crate::factory::github::fake::Op;
        use crate::factory::github::{BranchRules, ChecksRule, RulesetView};
        use foundry_proto::factory::MergeQueue;
        use foundry_proto::messages::MERGE_QUEUE_SINCE;

        const TIP: &str = "c0ffee";
        const RULESET: u64 = 7;

        fn configured(machine: &Served, autonomy: &str) {
            let yaml = format!(
                "factory:\n  instructors: [tom]\n  base: main\n  provision: [cargo fetch]\n  gate: [cargo test]\n  limits: {{ minutes: 90, gate_retries: 2 }}\n  autonomy: {autonomy}\n"
            );
            machine.hub.set_tip(REPO, "main", TIP);
            machine.hub.put_file(REPO, ".dw/config.yml", TIP, &yaml);
        }

        fn ruled(machine: &Served, contexts: &[&str], strict: bool, bypass: &str) {
            let checks = ChecksRule {
                ruleset: RULESET,
                contexts: contexts.iter().map(|name| (*name).to_owned()).collect(),
                strict,
            };
            let rules = BranchRules {
                rulesets: vec![RULESET],
                checks: vec![checks],
            };
            machine.hub.put_branch_rules(REPO, "main", rules);
            let ruleset = RulesetView {
                name: "main".to_owned(),
                current_user_can_bypass: Some(bypass.to_owned()),
            };
            machine.hub.put_ruleset(REPO, RULESET, ruleset);
        }

        fn meets_every_condition(machine: &Served) {
            configured(machine, "pr");
            ruled(machine, &["lint"], false, "never");
        }

        fn gate_path() -> String {
            format!("/api/projects/{}/merge-queue", project_id())
        }

        fn listed(machine: &Served, n: u128, name: &str, protocol: Option<u16>) {
            let mut store = machine.store.lock().unwrap();
            let id = MachineId(uuid::Uuid::from_u128(n));
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.machines.push(foundry_proto::settings::Machine {
                id,
                name: name.to_owned(),
                address: "100.64.0.9".to_owned(),
                key: Default::default(),
            });
            assert!(store.apply_settings(settings).unwrap());
            if let Some(protocol) = protocol {
                store.note_factory_link(id, protocol).unwrap();
            }
        }

        fn turn_to(mode: &str) -> Value {
            json!({ "on": false, "paused": false, "merge_queue": mode })
        }

        fn stored(machine: &Served, factory: ProjectFactory) {
            let mut store = machine.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.project_factory.insert(project_id(), factory);
            assert!(store.apply_settings(settings).unwrap());
        }

        fn opened() -> ProjectFactory {
            ProjectFactory {
                merge_queue: MergeQueue::Auto,
                release_manager: false,
                ..ProjectFactory::default()
            }
        }

        async fn refused(machine: &Served, body: Value) -> Value {
            let (status, answer) = machine.post(&project_path(), Some(body.clone())).await;
            assert_eq!(status, 422, "{body}: {answer}");
            answer
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_edit_of_the_priority_alone_keeps_both() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            stored(alone, opened());
            let (status, answer) = alone
                .post(
                    &project_path(),
                    Some(json!({ "on": false, "paused": false, "priority": "high" })),
                )
                .await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["factory"]["merge_queue"], "auto");
            assert_eq!(answer["factory"]["release_manager"], json!(false));
            let kept = ProjectFactory {
                priority: Priority::High,
                ..opened()
            };
            until(|| factory_of(alone).as_ref() == Some(&kept)).await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn press_and_auto_are_saved_through_either_machine_once_all_speak_it() {
            let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
            meets_every_condition(&fleet[0]);
            for (machine, mode, saved) in [
                (&fleet[0], "press", MergeQueue::Press),
                (&fleet[1], "auto", MergeQueue::Auto),
            ] {
                let (status, answer) = machine.post(&project_path(), Some(turn_to(mode))).await;
                assert_eq!(status, 200, "{mode}: {answer}");
                assert_eq!(answer["factory"]["merge_queue"], mode);
                for held in fleet.iter() {
                    until(|| factory_of(held).is_some_and(|held| held.merge_queue == saved)).await;
                }
            }
            assert_eq!(fleet[1].asked.lock().unwrap().len(), 0);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_machine_below_it_or_never_heard_from_is_named_and_nothing_is_saved() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            meets_every_condition(alone);
            listed(alone, 0xA1, "old-one", Some(MERGE_QUEUE_SINCE - 1));
            listed(alone, 0xA2, "new-one", Some(MERGE_QUEUE_SINCE));
            listed(alone, 0xA3, "silent-one", None);
            let waits = "Waits for old-one, silent-one to update.";
            for mode in ["press", "auto"] {
                let answer = refused(alone, turn_to(mode)).await;
                assert_eq!(answer["error"], waits);
                assert_eq!(answer["field"], "merge_queue");
            }
            assert_eq!(factory_of(alone), None);
            let gate = json!({ "open": true, "waits_for": ["old-one", "silent-one"] });
            assert_eq!(alone.get(&gate_path()).await, (200, gate));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn each_condition_that_fails_or_cannot_be_read_refuses_with_its_reason() {
            type Breaks = fn(&Served);
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            let cases: [(Breaks, &str); 5] = [
                (|m| configured(m, "merge"), "`factory.autonomy` is not `pr`"),
                (
                    |m| ruled(m, &[], false, "never"),
                    "no required check is set",
                ),
                (|m| ruled(m, &["lint"], false, "always"), "bypass"),
                (|m| ruled(m, &["lint"], true, "never"), "to be up to date"),
                (|m| *m.tracker.lock().unwrap() = None, "could not be read"),
            ];
            for (breaks, says) in cases {
                meets_every_condition(alone);
                assert_eq!(
                    alone.get(&gate_path()).await,
                    (200, json!({ "open": true }))
                );
                breaks(alone);
                let (status, gate) = alone.get(&gate_path()).await;
                assert_eq!(status, 200);
                assert_eq!(gate["open"], json!(true));
                assert_eq!(gate.get("waits_for"), None);
                assert!(gate["refused"].as_str().unwrap().contains(says), "{gate}");
                for mode in ["press", "auto"] {
                    let answer = refused(alone, turn_to(mode)).await;
                    assert_eq!(answer["error"], gate["refused"]);
                    assert_eq!(answer["field"], "merge_queue");
                }
                assert_eq!(factory_of(alone), None);
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn github_not_answering_refuses_a_turn_on_and_is_said_in_settings() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            meets_every_condition(alone);
            alone.hub.fail(Op::BranchRules, 2);
            let (_, gate) = alone.get(&gate_path()).await;
            let why = "The queue cannot run: the default branch's rules could not be read.";
            assert_eq!(gate["refused"], why);
            assert_eq!(refused(alone, turn_to("auto")).await["error"], why);
            assert_eq!(factory_of(alone), None);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn the_conditions_are_read_as_the_logins_the_edit_leaves_the_project_with() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            meets_every_condition(alone);
            let held = ProjectFactory {
                logins: vec!["held-bot".into()],
                ..ProjectFactory::default()
            };
            stored(alone, held);
            let read_as = || std::mem::take(&mut *alone.asked.lock().unwrap());
            let by = |login: &str| vec![(REPO.to_owned(), vec![login.to_owned()])];
            assert_eq!(alone.get(&gate_path()).await.0, 200);
            assert_eq!(read_as(), by("held-bot"));
            let edits = [
                (json!({}), "press", "held-bot"),
                (json!({ "logins": ["named-bot"] }), "auto", "named-bot"),
            ];
            for (logins, mode, reader) in edits {
                let mut body = turn_to(mode);
                body.as_object_mut()
                    .unwrap()
                    .extend(logins.as_object().unwrap().clone());
                let (status, answer) = alone.post(&project_path(), Some(body)).await;
                assert_eq!(status, 200, "{mode}: {answer}");
                assert_eq!(read_as(), by(reader), "{mode}");
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn turning_the_queue_off_is_never_refused() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            stored(alone, opened());
            *alone.tracker.lock().unwrap() = None;
            refused(alone, turn_to("press")).await;
            let (status, answer) = alone.post(&project_path(), Some(turn_to("off"))).await;
            assert_eq!(status, 200, "{answer}");
            until(|| factory_of(alone).is_some_and(|held| held.merge_queue.is_off())).await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_machine_with_no_credential_leaves_the_conditions_to_the_coordinator() {
            let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
            *fleet[1].tracker.lock().unwrap() = None;
            let gate = (200, json!({ "open": true }));
            assert_eq!(fleet[1].get(&gate_path()).await, gate);
            let answer = refused(&fleet[1], turn_to("auto")).await;
            assert!(
                answer["error"].to_string().contains("could not be read"),
                "{answer}"
            );
            assert_eq!(answer["field"], "merge_queue");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_mode_no_build_has_is_refused_and_the_stored_one_is_kept() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            stored(alone, opened());
            refused(
                alone,
                json!({ "on": false, "paused": true, "merge_queue": "batched" }),
            )
            .await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(factory_of(alone), Some(opened()));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn off_and_the_release_manager_switch_are_taken() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            stored(
                alone,
                ProjectFactory {
                    merge_queue: MergeQueue::Press,
                    ..ProjectFactory::default()
                },
            );
            for (edit, merge_queue, release_manager) in [
                (
                    json!({ "release_manager": false }),
                    MergeQueue::Press,
                    false,
                ),
                (json!({ "merge_queue": "off" }), MergeQueue::Off, false),
                (json!({ "release_manager": true }), MergeQueue::Off, true),
            ] {
                let mut body = json!({ "on": false, "paused": false });
                body.as_object_mut()
                    .unwrap()
                    .extend(edit.as_object().unwrap().clone());
                let asked = std::time::Instant::now();
                let (status, answer) = alone.post(&project_path(), Some(body)).await;
                assert_eq!(status, 200, "{edit}: {answer}");
                assert!(asked.elapsed() < super::super::COPY_WAIT, "{edit}");
                let saved = ProjectFactory {
                    merge_queue,
                    release_manager,
                    ..ProjectFactory::default()
                };
                until(|| factory_of(alone).as_ref() == Some(&saved)).await;
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn the_queue_of_a_project_not_here_is_not_found() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            for id in ["00000000-0000-0000-0000-00000000dead", "not-an-id"] {
                let path = format!("/api/projects/{id}/merge-queue");
                let (status, answer) = fleet[0].get(&path).await;
                assert_eq!(status, 404, "{id}: {answer}");
                assert!(
                    answer["error"].to_string().contains("no project"),
                    "{id}: {answer}"
                );
            }
        }
    }

    mod the_director_login {
        use super::*;
        use crate::factory::github::fake::Op;

        const DIRECTOR: &str = "foundry-director";
        const TIP: &str = "c0ffee";
        const REFUSED_READ: &str = "The instructors in .dw/config.yml could not be read, so the Director login was not saved.";

        fn instructors(machine: &Served, names: &[&str]) {
            let yaml = format!(
                "factory:\n  instructors: [{}]\n  base: main\n  provision: [cargo fetch]\n  gate:\n    - cargo test\n  limits: {{ minutes: 90, gate_retries: 2 }}\n  autonomy: pr\n",
                names.join(", ")
            );
            machine.hub.set_tip(REPO, "main", TIP);
            machine.hub.put_file(REPO, ".dw/config.yml", TIP, &yaml);
        }

        fn reads(machine: &Served) -> usize {
            machine
                .hub
                .calls()
                .iter()
                .filter(|(op, _)| *op == Op::FileAt)
                .count()
        }

        async fn refused(machine: &Served, body: Value, field: &str) -> Value {
            let (status, answer) = machine.post(&project_path(), Some(body.clone())).await;
            assert_eq!(status, 422, "{body}: {answer}");
            assert_eq!(answer["field"], json!(field), "{body}: {answer}");
            assert!(answer["error"].is_string(), "{answer}");
            answer
        }

        async fn saved(machine: &Served, body: Value) -> Value {
            let (status, answer) = machine.post(&project_path(), Some(body.clone())).await;
            assert_eq!(status, 200, "{body}: {answer}");
            answer
        }

        async fn holding(machine: &Served, factory: ProjectFactory) {
            until(|| factory_of(machine).as_ref() == Some(&factory)).await;
        }

        async fn unchanged(machine: &Served, factory: Option<ProjectFactory>) {
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(factory_of(machine), factory);
        }

        fn with_director(director: &str) -> ProjectFactory {
            ProjectFactory {
                director: director.into(),
                ..Default::default()
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_edit_naming_a_director_stores_it_one_leaving_it_out_keeps_it_and_a_blank_clears_it()
         {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            instructors(alone, &["tomkaczocha"]);
            let answer = saved(
                alone,
                json!({ "on": false, "paused": false, "director": format!(" {DIRECTOR} ") }),
            )
            .await;
            assert_eq!(answer["factory"]["director"], DIRECTOR);
            holding(alone, with_director(DIRECTOR)).await;

            let answer = saved(alone, json!({ "on": false, "paused": true })).await;
            assert_eq!(answer["factory"]["director"], DIRECTOR);
            until(|| factory_of(alone).is_some_and(|f| f.paused)).await;
            assert_eq!(factory_of(alone).unwrap().director, DIRECTOR);

            let (_, view) = alone.get("/api/factory").await;
            assert_eq!(view["projects"][0]["factory"]["director"], DIRECTOR);

            let answer = saved(
                alone,
                json!({ "on": false, "paused": true, "director": "" }),
            )
            .await;
            assert!(answer["factory"].get("director").is_none(), "{answer}");
            until(|| factory_of(alone).is_some_and(|f| f.director.is_empty())).await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn the_instructors_are_read_only_when_the_save_changes_the_director_to_a_login() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            instructors(alone, &["tomkaczocha"]);
            saved(
                alone,
                json!({ "on": false, "paused": false, "director": DIRECTOR }),
            )
            .await;
            assert_eq!(reads(alone), 1);
            holding(alone, with_director(DIRECTOR)).await;

            saved(alone, json!({ "on": false, "paused": true })).await;
            saved(
                alone,
                json!({ "on": false, "paused": true, "director": DIRECTOR }),
            )
            .await;
            saved(
                alone,
                json!({ "on": false, "paused": true, "arbiter": "foundry-arbiter" }),
            )
            .await;
            assert_eq!(reads(alone), 1);

            saved(
                alone,
                json!({ "on": false, "paused": true, "director": "" }),
            )
            .await;
            assert_eq!(reads(alone), 1);

            saved(
                alone,
                json!({ "on": false, "paused": true, "director": "other-director" }),
            )
            .await;
            assert_eq!(reads(alone), 2);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_director_that_is_no_login_is_refused_naming_director_and_changes_nothing() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            instructors(alone, &["tomkaczocha"]);
            for director in [
                json!("foundry-app[bot]"),
                json!("Foundry-App[BOT]"),
                json!("bad/name"),
                json!("x".repeat(40)),
                json!(7),
            ] {
                let body = json!({ "on": false, "paused": false, "director": director });
                let (status, answer) = alone.post(&project_path(), Some(body.clone())).await;
                assert_eq!(status, 422, "{body}: {answer}");
            }
            refused(
                alone,
                json!({ "on": false, "paused": false, "director": "foundry-app[bot]" }),
                "director",
            )
            .await;
            assert_eq!(reads(alone), 0);
            unchanged(alone, None).await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_director_equal_to_a_login_the_save_stores_in_any_case_is_refused() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            instructors(alone, &["tomkaczocha"]);
            for body in [
                json!({ "on": true, "paused": false, "logins": ["Builder-Bot"], "director": "builder-bot" }),
                json!({ "on": true, "paused": false, "logins": ["first", "second"], "director": "SECOND" }),
                json!({ "on": true, "paused": false, "login": "solo-bot", "director": "Solo-Bot" }),
            ] {
                refused(alone, body, "director").await;
            }
            unchanged(alone, None).await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_director_equal_to_the_coordinators_default_login_it_takes_is_refused() {
            let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
            let (coordinator, other) = (&fleet[0], &fleet[1]);
            instructors(coordinator, &["tomkaczocha"]);
            instructors(other, &["tomkaczocha"]);
            coordinator
                .secrets
                .set(GITHUB_DEFAULT, "coord-bot")
                .unwrap();
            refused(
                other,
                json!({ "on": true, "paused": false, "director": "COORD-BOT" }),
                "director",
            )
            .await;
            unchanged(coordinator, None).await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_director_equal_to_the_stored_arbiter_in_any_case_is_saved() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            instructors(alone, &["tomkaczocha"]);
            {
                let mut store = alone.store.lock().unwrap();
                let mut settings = store.settings().unwrap();
                settings.seq += 1;
                settings.project_factory.insert(
                    project_id(),
                    ProjectFactory {
                        arbiter: "foundry-arbiter".into(),
                        ..Default::default()
                    },
                );
                assert!(store.apply_settings(settings).unwrap());
            }
            let answer = saved(
                alone,
                json!({ "on": false, "paused": false, "arbiter": "foundry-arbiter", "director": "FOUNDRY-ARBITER" }),
            )
            .await;
            assert_eq!(answer["factory"]["director"], "FOUNDRY-ARBITER", "{answer}");
            holding(
                alone,
                ProjectFactory {
                    arbiter: "foundry-arbiter".into(),
                    director: "FOUNDRY-ARBITER".into(),
                    ..Default::default()
                },
            )
            .await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_director_equal_to_an_instructor_in_any_case_is_refused() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            instructors(alone, &["tomkaczocha", "Foundry-Director"]);
            let answer = refused(
                alone,
                json!({ "on": false, "paused": false, "director": DIRECTOR }),
                "director",
            )
            .await;
            assert!(
                answer["error"].as_str().unwrap().contains("instructor"),
                "{answer}"
            );
            unchanged(alone, None).await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_failed_instructor_read_refuses_the_save_naming_director() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            let body = json!({ "on": false, "paused": false, "director": DIRECTOR });

            let answer = refused(alone, body.clone(), "director").await;
            assert_eq!(answer["error"], REFUSED_READ, "a missing config: {answer}");

            instructors(alone, &["tomkaczocha"]);
            alone.hub.fail(Op::FileAt, 1);
            let answer = refused(alone, body.clone(), "director").await;
            assert_eq!(answer["error"], REFUSED_READ, "a failed read: {answer}");

            *alone.tracker.lock().unwrap() = None;
            let answer = refused(alone, body.clone(), "director").await;
            assert_eq!(answer["error"], REFUSED_READ, "no token: {answer}");
            unchanged(alone, None).await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn logins_that_clash_with_the_held_director_are_refused_and_a_sent_arbiter_is_not_stored()
         {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            instructors(alone, &["tomkaczocha"]);
            saved(
                alone,
                json!({ "on": false, "paused": false, "director": DIRECTOR }),
            )
            .await;
            let stored = with_director(DIRECTOR);
            holding(alone, stored.clone()).await;
            refused(
                alone,
                json!({ "on": true, "paused": false, "logins": ["Foundry-Director"] }),
                "director",
            )
            .await;
            saved(
                alone,
                json!({ "on": false, "paused": false, "arbiter": "FOUNDRY-director" }),
            )
            .await;
            unchanged(alone, Some(stored)).await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_turn_on_taking_the_coordinators_default_equal_to_the_held_director_is_refused() {
            let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
            let (coordinator, other) = (&fleet[0], &fleet[1]);
            instructors(coordinator, &["tomkaczocha"]);
            instructors(other, &["tomkaczocha"]);
            coordinator
                .secrets
                .set(GITHUB_DEFAULT, "coord-bot")
                .unwrap();
            saved(
                other,
                json!({ "on": false, "paused": false, "director": "coord-bot" }),
            )
            .await;
            let stored = with_director("coord-bot");
            holding(coordinator, stored.clone()).await;
            holding(other, stored.clone()).await;
            refused(other, json!({ "on": true, "paused": false }), "director").await;
            unchanged(coordinator, Some(stored.clone())).await;
            unchanged(other, Some(stored)).await;
        }
    }

    // ----- POST /api/factory/settings -----

    /// The fleet's default factory settings as a body, changed by `change`.
    fn fleet_body(change: impl FnOnce(&mut serde_json::Map<String, Value>)) -> Value {
        let mut body = serde_json::to_value(FactorySettings::default()).unwrap();
        change(body.as_object_mut().unwrap());
        body
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_fleets_settings_go_through_the_coordinator_whole_and_a_value_out_of_range_is_refused()
     {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
        let (coordinator, other) = (&fleet[0], &fleet[1]);
        let body = fleet_body(|body| {
            body.insert("paused".into(), json!(true));
            body.insert("max_runs".into(), json!(5));
        });
        let (status, answer) = other.post("/api/factory/settings", Some(body)).await;
        assert_eq!(status, 200, "{answer}");
        let wanted = FactorySettings {
            paused: true,
            max_runs: 5,
            ..FactorySettings::default()
        };
        assert_eq!(answer["settings"], serde_json::to_value(&wanted).unwrap());
        until(|| coordinator.settings().factory.as_ref() == Some(&wanted)).await;
        let wanted = FactorySettings {
            poll_seconds: 15,
            ..wanted
        };
        let (status, _) = coordinator
            .post(
                "/api/factory/settings",
                Some(serde_json::to_value(&wanted).unwrap()),
            )
            .await;
        assert_eq!(status, 200);
        until(|| other.settings().factory.as_ref() == Some(&wanted)).await;

        let set = |name: &str, value: Value| {
            let name = name.to_owned();
            fleet_body(move |body| {
                body.insert(name, value);
            })
        };
        for body in [
            set("poll_seconds", json!(5)),
            set("poll_seconds", json!(61)),
            set("max_runs", json!(-1)),
            set("model", json!("-x")),
            set("effort", json!("two words")),
            set("colour", json!("red")),
            fleet_body(|body| {
                body.remove("model");
            }),
            json!({ "paused": true }),
        ] {
            let (status, answer) = other
                .post("/api/factory/settings", Some(body.clone()))
                .await;
            assert_eq!(status, 422, "{body}: {answer}");
        }
        let (_, answer) = other
            .post("/api/factory/settings", Some(set("poll_seconds", json!(5))))
            .await;
        let said = answer["error"].as_str().unwrap();
        assert!(said.contains("10") && said.contains("60"), "{said}");
        let (_, answer) = other
            .post(
                "/api/factory/settings",
                Some(fleet_body(|body| {
                    body.remove("model");
                })),
            )
            .await;
        let said = answer["error"].as_str().unwrap();
        assert!(said.contains("model"), "{said}");
        assert_eq!(other.settings().factory, Some(wanted));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_fleets_pool_setting_is_taken_kept_when_left_out_and_refused_when_unknown() {
        use foundry_proto::factory::PoolMode;
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        let pool = |settings: &SharedSettings| settings.factory.as_ref().map(|f| f.pool);

        let body = fleet_body(|body| {
            body.insert("pool".into(), json!("defer_bulk"));
        });
        let (status, answer) = alone.post("/api/factory/settings", Some(body)).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["settings"]["pool"], "defer_bulk", "{answer}");
        until(|| pool(&alone.settings()) == Some(PoolMode::DeferBulk)).await;

        let body = fleet_body(|body| {
            body.insert("paused".into(), json!(true));
        });
        assert!(body.get("pool").is_none());
        let (status, answer) = alone.post("/api/factory/settings", Some(body)).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["settings"]["pool"], "defer_bulk", "{answer}");
        until(|| alone.settings().factory.as_ref().is_some_and(|f| f.paused)).await;
        assert_eq!(pool(&alone.settings()), Some(PoolMode::DeferBulk));

        let body = fleet_body(|body| {
            body.insert("pool".into(), json!("ignore"));
        });
        let (status, _) = alone.post("/api/factory/settings", Some(body)).await;
        assert_eq!(status, 200);
        until(|| pool(&alone.settings()) == Some(PoolMode::Ignore)).await;

        let body = fleet_body(|body| {
            body.insert("pool".into(), json!("strict"));
        });
        let (status, answer) = alone.post("/api/factory/settings", Some(body)).await;
        assert_eq!(status, 422, "{answer}");
        assert_eq!(answer["field"], "pool", "{answer}");
        let said = answer["error"].as_str().unwrap();
        assert!(
            said.contains("ignore") && said.contains("defer_bulk"),
            "{said}"
        );
        assert_eq!(pool(&alone.settings()), Some(PoolMode::Ignore));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_builds_codex_is_stored_kept_when_left_out_and_cleared_by_null() {
        use foundry_proto::factory::AgentModel;
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        let codex =
            |settings: &SharedSettings| settings.factory.as_ref().and_then(|f| f.codex.clone());

        let before = alone.settings();
        for lacking in [
            json!({}),
            json!({ "model": "gpt-5.5" }),
            json!({ "effort": "high" }),
        ] {
            let body = fleet_body(|body| {
                body.insert("codex".into(), lacking.clone());
            });
            let (status, answer) = alone.post("/api/factory/settings", Some(body)).await;
            assert_eq!(status, 422, "{lacking} {answer}");
            assert_eq!(
                answer["error"],
                "Choose a Codex model and an effort for builds."
            );
            assert_eq!(answer["field"], "codex");
            assert_eq!(alone.settings(), before);
        }

        let held = AgentModel {
            model: "gpt-5.5".into(),
            effort: "high".into(),
        };
        let body = fleet_body(|body| {
            body.insert(
                "codex".into(),
                json!({ "model": "gpt-5.5", "effort": "high" }),
            );
        });
        let (status, answer) = alone.post("/api/factory/settings", Some(body)).await;
        assert_eq!(status, 200, "{answer}");
        until(|| codex(&alone.settings()) == Some(held.clone())).await;

        let body = fleet_body(|body| {
            body.insert("paused".into(), json!(true));
        });
        assert!(body.get("codex").is_none());
        let (status, answer) = alone.post("/api/factory/settings", Some(body)).await;
        assert_eq!(status, 200, "{answer}");
        until(|| alone.settings().factory.as_ref().is_some_and(|f| f.paused)).await;
        assert_eq!(codex(&alone.settings()), Some(held));

        let body = fleet_body(|body| {
            body.insert("codex".into(), Value::Null);
        });
        let (status, answer) = alone.post("/api/factory/settings", Some(body)).await;
        assert_eq!(status, 200, "{answer}");
        until(|| codex(&alone.settings()).is_none()).await;
        let kept = alone.settings().factory.unwrap_or_default();
        assert_eq!(
            (kept.model, kept.effort),
            (
                FactorySettings::default().model,
                FactorySettings::default().effort
            )
        );
    }

    #[test]
    fn a_codex_choice_for_builds_needs_a_model_and_an_effort_and_is_taken_once_builds_are_open() {
        use foundry_proto::factory::AgentModel;
        let read = |sent: Value, open: bool| {
            codex_sent(Some(&sent), None, CODEX_FOR_BUILDS, "codex", open)
        };
        for sent in [
            json!({}),
            json!({ "model": "gpt-5.5" }),
            json!({ "effort": "high" }),
            json!({ "model": "", "effort": "high" }),
        ] {
            match read(sent.clone(), true) {
                Err(ApiError::Refused { message, field, .. }) => {
                    assert_eq!(message, "Choose a Codex model and an effort for builds.");
                    assert_eq!(field.as_deref(), Some("codex"));
                }
                _ => panic!("{sent} is not refused with its field"),
            }
        }
        let whole = json!({ "model": "gpt-5.5", "effort": "high" });
        assert!(read(whole.clone(), false).is_err());
        assert_eq!(
            read(whole, true).ok().unwrap(),
            Some(AgentModel {
                model: "gpt-5.5".into(),
                effort: "high".into(),
            })
        );
        for sent in [
            json!({ "model": "-m", "effort": "high" }),
            json!({ "model": "gpt-5.5", "effort": "ultra" }),
        ] {
            assert!(read(sent.clone(), true).is_err(), "{sent}");
        }
    }

    #[test]
    fn a_save_that_sends_the_stored_codex_back_unchanged_is_taken_while_builds_are_closed() {
        use foundry_proto::factory::AgentModel;
        let held = AgentModel {
            model: "gpt-5.5".into(),
            effort: "high".into(),
        };
        let sent = serde_json::to_value(&held).unwrap();
        assert_eq!(
            codex_sent(Some(&sent), Some(&held), CODEX_FOR_BUILDS, "codex", false)
                .ok()
                .unwrap(),
            Some(held)
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_setting_the_fleet_does_not_take_is_refused_naming_its_field_and_its_range() {
        use foundry_proto::factory::{POLL_SECONDS_MAX, POLL_SECONDS_MIN};
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        let poll = format!(
            "the poll interval is a whole number of seconds from {POLL_SECONDS_MIN} to {POLL_SECONDS_MAX}"
        );
        let feedback = format!(
            "the feedback interval is a whole number of seconds from 0 to {}",
            u64::MAX
        );
        let runs = format!(
            "the number of runs at once is a whole number from 0 to {}",
            u32::MAX
        );
        let gates = format!(
            "the number of gates at once is a whole number from 0 to {}",
            u32::MAX
        );
        let cases: Vec<(&str, Value, String)> = vec![
            ("paused", json!("yes"), "paused is true or false".into()),
            ("paused", json!(null), "paused is true or false".into()),
            ("poll_seconds", json!(5), poll.clone()),
            ("poll_seconds", json!(61), poll.clone()),
            ("poll_seconds", json!(null), poll.clone()),
            ("poll_seconds", json!(20.5), poll),
            ("feedback_seconds", json!(-1), feedback.clone()),
            ("feedback_seconds", json!(null), feedback),
            ("max_runs", json!(-1), runs.clone()),
            ("max_runs", json!(null), runs),
            ("max_gates", json!(4_294_967_296_u64), gates.clone()),
            ("max_gates", json!(null), gates),
            (
                "model",
                json!("-x"),
                "a model is one word that does not start with \"-\"".into(),
            ),
            (
                "effort",
                json!("two words"),
                "an effort is one of low, medium, high, xhigh or max".into(),
            ),
            (
                "effort",
                json!("hihg"),
                "an effort is one of low, medium, high, xhigh or max".into(),
            ),
        ];
        for (key, value, sentence) in cases {
            let body = fleet_body(|body| {
                body.insert(key.into(), value.clone());
            });
            let (status, answer) = alone.post("/api/factory/settings", Some(body)).await;
            assert_eq!(status, 422, "{key}={value}: {answer}");
            assert_eq!(answer["field"], json!(key), "{key}={value}: {answer}");
            assert_eq!(answer["error"], json!(sentence), "{key}={value}");
        }
        let body = fleet_body(|body| {
            body.insert("max_gates".into(), json!(-1));
            body.insert("poll_seconds".into(), json!(1));
        });
        let (_, answer) = alone.post("/api/factory/settings", Some(body)).await;
        assert_eq!(answer["field"], json!("max_gates"), "{answer}");
        let (status, answer) = alone
            .post("/api/factory/settings", Some(json!({ "paused": true })))
            .await;
        assert_eq!(status, 422, "{answer}");
        assert!(answer.get("field").is_none(), "{answer}");
    }

    mod effort_on_change {
        use super::*;

        fn holding_effort(served: &Served, effort: &str) {
            let mut store = served.store.lock().unwrap();
            let held = store.settings().unwrap();
            let next = SharedSettings {
                seq: held.seq + 1,
                factory: Some(FactorySettings {
                    effort: effort.into(),
                    ..FactorySettings::default()
                }),
                ..held
            };
            assert!(store.apply_settings(next).unwrap());
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_save_changing_only_runs_at_once_over_a_stored_legacy_effort_succeeds() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            holding_effort(alone, "hihg");
            let body = fleet_body(|body| {
                body.insert("effort".into(), json!("hihg"));
                body.insert("max_runs".into(), json!(7));
            });
            let (status, answer) = alone.post("/api/factory/settings", Some(body)).await;
            assert_eq!(status, 200, "{answer}");
            until(|| {
                alone
                    .settings()
                    .factory
                    .is_some_and(|f| f.max_runs == 7 && f.effort == "hihg")
            })
            .await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_changed_effort_outside_the_list_is_422_naming_the_field_and_the_list() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            holding_effort(alone, "hihg");
            let body = fleet_body(|body| {
                body.insert("effort".into(), json!("ultra"));
            });
            let (status, answer) = alone.post("/api/factory/settings", Some(body)).await;
            assert_eq!(status, 422, "{answer}");
            assert_eq!(answer["field"], "effort", "{answer}");
            assert_eq!(
                answer["error"], "an effort is one of low, medium, high, xhigh or max",
                "{answer}"
            );
            assert_eq!(alone.settings().factory.unwrap().effort, "hihg");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn each_listed_effort_is_taken_as_a_change() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            for effort in foundry_proto::settings::EFFORTS {
                let body = fleet_body(|body| {
                    body.insert("effort".into(), json!(effort));
                });
                let (status, answer) = alone.post("/api/factory/settings", Some(body)).await;
                assert_eq!(status, 200, "{effort}: {answer}");
                until(|| alone.settings().factory.is_some_and(|f| f.effort == effort)).await;
            }
        }
    }

    // ----- POST /api/factory/hosts/vims and POST /api/projects/{id}/host -----

    fn vims_body(login: Value, vcpu_limit: Value) -> Value {
        json!({ "login": login, "vcpu_limit": vcpu_limit })
    }

    fn host_path() -> String {
        format!("/api/projects/{}/host", project_id())
    }

    fn host_body(on: bool, paused: bool, template: &str, gate_template: &str) -> Value {
        json!({
            "kind": "vims", "on": on, "paused": paused,
            "template": template, "gate_template": gate_template,
        })
    }

    fn host_of(machine: &Served) -> Option<foundry_proto::factory::ProjectHost> {
        machine.settings().project_host.get(&project_id()).cloned()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_vims_settings_are_trimmed_and_reach_the_shared_settings() {
        use foundry_proto::factory::{HostKind, HostSettings, VimsSettings};
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
        let (coordinator, other) = (&fleet[0], &fleet[1]);
        let body = vims_body(json!(" softfac-bot "), json!(4));
        let (status, answer) = other.post("/api/factory/hosts/vims", Some(body)).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(
            answer,
            json!({ "unreadable": false, "settings": {
                "kind": "vims", "login": "softfac-bot", "vcpu_limit": 4,
            } })
        );
        let wanted = HostSettings::Vims(VimsSettings {
            login: "softfac-bot".into(),
            vcpu_limit: 4,
            relay: false,
        });
        until(|| coordinator.settings().host.get(&HostKind::Vims) == Some(&wanted)).await;
        until(|| other.settings().host.get(&HostKind::Vims) == Some(&wanted)).await;
    }

    mod relay_edit {
        use super::*;
        use foundry_proto::factory::{HostKind, HostSettings};

        fn relay_of(machine: &Served) -> Option<bool> {
            machine
                .settings()
                .host
                .get(&HostKind::Vims)
                .map(|HostSettings::Vims(vims)| vims.relay)
        }

        fn with_relay(relay: Value) -> Value {
            let mut body = vims_body(json!("softfac-bot"), json!(4));
            body["relay"] = relay;
            body
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn the_host_settings_edit_turns_relay_on_and_off() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            let (status, answer) = alone
                .post("/api/factory/hosts/vims", Some(with_relay(json!(true))))
                .await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["settings"]["relay"], true, "{answer}");
            until(|| relay_of(alone) == Some(true)).await;
            let (status, answer) = alone
                .post("/api/factory/hosts/vims", Some(with_relay(json!(false))))
                .await;
            assert_eq!(status, 200, "{answer}");
            assert!(answer["settings"].get("relay").is_none(), "{answer}");
            until(|| relay_of(alone) == Some(false)).await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_edit_that_leaves_relay_out_keeps_what_is_held() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            let (status, answer) = alone
                .post("/api/factory/hosts/vims", Some(with_relay(json!(true))))
                .await;
            assert_eq!(status, 200, "{answer}");
            until(|| relay_of(alone) == Some(true)).await;
            let body = vims_body(json!("softfac-bot"), json!(6));
            let (status, answer) = alone.post("/api/factory/hosts/vims", Some(body)).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["settings"]["relay"], true, "{answer}");
            assert_eq!(answer["settings"]["vcpu_limit"], 6, "{answer}");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_relay_that_is_not_a_boolean_is_422_and_changes_nothing() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            for relay in [json!("on"), json!(1)] {
                let (status, answer) = alone
                    .post("/api/factory/hosts/vims", Some(with_relay(relay.clone())))
                    .await;
                assert_eq!(status, 422, "{relay}: {answer}");
            }
            assert!(alone.settings().host.is_empty());
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_vims_settings_edit_that_leaves_a_field_out_or_is_out_of_range_is_422_and_changes_nothing()
     {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        let token = "ghp_pasted0in0place0of0a0login0000000000";
        for body in [
            json!({ "login": "bot" }),
            json!({ "vcpu_limit": 2 }),
            json!({ "owners": ["a"], "login": "bot", "vcpu_limit": 2 }),
            json!({ "owners": [], "login": "bot", "vcpu_limit": 2, "relay": false }),
            json!({ "login": "bot", "vcpu_limit": 2, "colour": "red" }),
            vims_body(json!("bad/login"), json!(2)),
            vims_body(json!(token), json!(2)),
            vims_body(json!("bot"), json!(0)),
            vims_body(json!("bot"), json!(-1)),
            vims_body(json!("bot"), json!("2")),
            json!(["owners"]),
        ] {
            let (status, answer) = alone
                .post("/api/factory/hosts/vims", Some(body.clone()))
                .await;
            assert_eq!(status, 422, "{body}: {answer}");
            assert!(!answer.to_string().contains(token), "{answer}");
        }
        let (_, answer) = alone
            .post(
                "/api/factory/hosts/vims",
                Some(vims_body(json!("bad/login"), json!(2))),
            )
            .await;
        assert!(
            answer["error"]
                .as_str()
                .unwrap()
                .contains(crate::secrets::LOGIN_RULE),
            "{answer}"
        );
        let (status, _) = alone
            .send("POST", "/api/factory/hosts/vims", None, &[])
            .await;
        assert_eq!(status, 400, "no JSON");
        assert!(alone.settings().host.is_empty());
    }

    mod vims_blank_login {
        use super::*;
        use foundry_proto::factory::{HostKind, HostSettings};

        fn login_of(machine: &Served) -> Option<String> {
            machine
                .settings()
                .host
                .get(&HostKind::Vims)
                .map(|HostSettings::Vims(vims)| vims.login.clone())
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_saved_vims_login_cleared_and_saved_again_is_stored_blank() {
            let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
            let (coordinator, other) = (&fleet[0], &fleet[1]);
            for blank in ["", "  "] {
                let (status, answer) = other
                    .post(
                        "/api/factory/hosts/vims",
                        Some(vims_body(json!("bot"), json!(2))),
                    )
                    .await;
                assert_eq!(status, 200, "{answer}");
                until(|| login_of(coordinator).as_deref() == Some("bot")).await;
                let (status, answer) = other
                    .post(
                        "/api/factory/hosts/vims",
                        Some(vims_body(json!(blank), json!(2))),
                    )
                    .await;
                assert_eq!(status, 200, "{blank:?}: {answer}");
                assert_eq!(answer["settings"]["login"], json!(""), "{answer}");
                until(|| login_of(coordinator).as_deref() == Some("")).await;
                until(|| login_of(other).as_deref() == Some("")).await;
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn the_vims_refusals_name_the_setting_in_plain_words_not_its_key() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            for (body, wanted) in [
                (
                    vims_body(json!("bad/login"), json!(2)),
                    format!(
                        "the Vims login is a GitHub login, which is {}; leave it blank for none",
                        crate::secrets::LOGIN_RULE
                    ),
                ),
                (
                    vims_body(json!("bot"), json!(0)),
                    "the Vims vCPU limit is at least 1".to_owned(),
                ),
            ] {
                let (status, answer) = alone
                    .post("/api/factory/hosts/vims", Some(body.clone()))
                    .await;
                assert_eq!(status, 422, "{body}: {answer}");
                let error = answer["error"].as_str().unwrap();
                assert_eq!(error, wanted, "{body}");
                assert!(!error.contains("host:vims"), "{error}");
            }
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_vims_settings_write_is_refused_while_the_secret_store_cannot_be_read() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        alone.secrets.readable(false);
        let (status, said) = alone
            .post(
                "/api/factory/hosts/vims",
                Some(vims_body(json!("bot"), json!(2))),
            )
            .await;
        assert_eq!(status, 503, "{said}");
        assert!(alone.settings().host.is_empty());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_project_host_edit_that_is_not_whole_or_names_no_known_kind_is_422_and_an_unheld_project_404()
     {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        for body in [
            json!({ "kind": "nope", "on": false, "paused": false, "template": "", "gate_template": "" }),
            json!({ "on": false, "paused": false, "template": "", "gate_template": "" }),
            json!({ "kind": "vims", "paused": false, "template": "", "gate_template": "" }),
            json!({ "kind": "vims", "on": false, "template": "", "gate_template": "" }),
            json!({ "kind": "vims", "on": false, "paused": false, "gate_template": "" }),
            json!({ "kind": "vims", "on": false, "paused": false, "template": "" }),
            json!({ "kind": "vims", "on": "yes", "paused": false, "template": "", "gate_template": "" }),
            json!({ "kind": 7, "on": false, "paused": false, "template": "", "gate_template": "" }),
            json!({ "kind": "vims", "on": false, "paused": false, "template": "", "gate_template": "", "colour": "red" }),
            json!(["vims"]),
        ] {
            let (status, answer) = alone.post(&host_path(), Some(body.clone())).await;
            assert_eq!(status, 422, "{body}: {answer}");
        }
        let (status, _) = alone.send("POST", &host_path(), None, &[]).await;
        assert_eq!(status, 400, "no JSON");
        let unknown = ProjectId(uuid::Uuid::from_u128(0x99));
        let (status, _) = alone
            .post(
                &format!("/api/projects/{unknown}/host"),
                Some(host_body(false, false, "", "")),
            )
            .await;
        assert_eq!(status, 404);
        assert_eq!(host_of(alone), None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_project_host_edit_the_coordinator_refuses_is_409_with_its_reason_and_one_that_holds_is_200()
     {
        use foundry_proto::factory::{HostOptions, ProjectHost, VimsOptions};
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
        let (coordinator, other) = (&fleet[0], &fleet[1]);

        let (status, answer) = other
            .post(
                "/api/factory/hosts/vims",
                Some(vims_body(json!("softfac-bot"), json!(8))),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        until(|| coordinator.settings().host.len() == 1 && other.settings().host.len() == 1).await;

        // On with a blank template, and with one of only white space: decided before Vims.
        for template in ["", "   "] {
            let (status, answer) = other
                .post(&host_path(), Some(host_body(true, false, template, "")))
                .await;
            assert_eq!(status, 409, "{answer}");
            let said = answer["error"].as_str().unwrap();
            assert!(
                said.starts_with("the edit breaks a project rule: "),
                "{said}"
            );
            assert!(
                said.ends_with("cannot have vims on with a blank template"),
                "{said}"
            );
        }
        assert_eq!(host_of(coordinator), None);

        // A pause that holds, with its templates trimmed.
        let (status, answer) = other
            .post(
                &host_path(),
                Some(host_body(false, true, " portal ", " gate ")),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        let wanted = ProjectHost {
            on: false,
            paused: true,
            login: String::new(),
            options: HostOptions::Vims(VimsOptions {
                template: "portal".into(),
                gate_template: "gate".into(),
            }),
        };
        assert_eq!(answer["host"], serde_json::to_value(&wanted).unwrap());
        until(|| host_of(coordinator).as_ref() == Some(&wanted)).await;
        until(|| host_of(other).as_ref() == Some(&wanted)).await;
        // A login a client names that the coordinator would not write is refused.
        let mut named = host_body(false, true, "portal", "gate");
        named["login"] = json!("someone-else");
        let (status, answer) = other.post(&host_path(), Some(named)).await;
        assert_eq!(status, 409, "{answer}");
        assert_eq!(host_of(coordinator), Some(wanted));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_project_host_edit_answers_the_setting_it_wrote_over_an_older_one_from_a_machine_that_does_not_coordinate()
     {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
        let (coordinator, other) = (&fleet[0], &fleet[1]);
        let (status, answer) = other
            .post(
                "/api/factory/hosts/vims",
                Some(vims_body(json!("softfac-bot"), json!(8))),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        until(|| other.settings().host.len() == 1).await;
        // Each edit is accepted over the one before it; the answer is always the one just sent.
        for round in 0..6 {
            let paused = round % 2 == 0;
            let template = format!("portal-{round}");
            let (status, answer) = other
                .post(&host_path(), Some(host_body(false, paused, &template, "")))
                .await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["host"]["paused"], json!(paused), "round {round}");
            assert_eq!(
                answer["host"]["template"],
                json!(template),
                "round {round}: {answer}"
            );
        }
        until(|| host_of(coordinator).is_some_and(|h| !h.paused)).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_project_host_turn_on_answers_the_login_the_coordinator_wrote_from_a_machine_that_does_not_coordinate()
     {
        use crate::factory::vims::fake::real;
        use crate::factory::vims::{FakeVims, Reply};
        use foundry_proto::factory::{FactoryBody, FactoryRecord, MachineHeld};
        let vims = Arc::new(FakeVims::new());
        vims.on(
            "github",
            Reply::ok(real::github(&[("rawphp", "fleet-bot")])),
        );
        vims.on(
            "templates show",
            Reply::ok(real::template(
                "portal",
                None,
                &[("rawphp/softfac", "/w/softfac")],
                Some(4),
            )),
        );
        let project = (project_id(), &*format!("https://github.com/{REPO}"), None);
        let fleet = fleet_asking(2, &[project], Some(vims.clone())).await;
        let (coordinator, other) = (&fleet[0], &fleet[1]);
        {
            let mut store = coordinator.store.lock().unwrap();
            let version = store.own_next_factory_version().unwrap();
            store
                .apply_factory(
                    &FactoryRecord {
                        owner: coordinator.me,
                        version,
                        body: FactoryBody::Held(MachineHeld {
                            agents: Vec::new(),
                            unread_agents: Vec::new(),
                            writes_lessons: false,
                            sandbox: None,
                            sandbox_reason: None,
                            vims: None,
                            logins: vec!["fleet-bot".to_owned()],
                            skill: false,
                            default: None,
                            gateway: None,
                            review: false,
                            session_keys: None,
                            claude: None,
                            hub: None,
                            skipped: Vec::new(),
                            unheard: Vec::new(),
                            cli_updates: Vec::new(),
                            notify_webhook: None,
                        }),
                    },
                    coordinator.me,
                )
                .unwrap();
        }
        let (status, answer) = other
            .post(
                "/api/factory/hosts/vims",
                Some(vims_body(json!("fleet-bot"), json!(8))),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        until(|| other.settings().host.len() == 1).await;
        {
            let mut store = coordinator.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.project_factory.insert(
                project_id(),
                ProjectFactory {
                    logins: vec!["fleet-bot".into()],
                    ..ProjectFactory::default()
                },
            );
            assert!(store.apply_settings(settings).unwrap());
        }
        let (status, answer) = other
            .post(&host_path(), Some(host_body(true, false, "portal", "")))
            .await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["host"]["on"], json!(true), "{answer}");
        assert_eq!(answer["host"]["login"], json!("fleet-bot"), "{answer}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_turn_on_with_fleet_runs_not_ended_is_not_refused_for_them_and_no_refusal_answers_runs()
     {
        use foundry_proto::factory::{FactoryBody, FactoryRecord, RunEvent};
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
        let (coordinator, other) = (&fleet[0], &fleet[1]);
        let (status, answer) = other
            .post(
                "/api/factory/hosts/vims",
                Some(vims_body(json!("softfac-bot"), json!(8))),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        until(|| coordinator.settings().host.len() == 1 && other.settings().host.len() == 1).await;
        {
            let mut store = coordinator.store.lock().unwrap();
            for (issue, event, data) in [
                (
                    915,
                    "state_changed",
                    json!({"from": "ready", "to": "pr-open"}),
                ),
                (
                    5,
                    "state_changed",
                    json!({"from": "building", "to": "stuck"}),
                ),
                (
                    40,
                    "state_changed",
                    json!({"from": "ready", "to": "building"}),
                ),
                (40, "finished", json!({})),
            ] {
                let version = store.own_next_factory_version().unwrap();
                store
                    .apply_factory(
                        &FactoryRecord {
                            owner: coordinator.me,
                            version,
                            body: FactoryBody::RunEvent(RunEvent {
                                run: RunId::new(REPO, issue, 1).unwrap(),
                                generation: 1,
                                ts: "2026-12-07T01:00:00.000Z".into(),
                                ms: 0,
                                event: event.into(),
                                data,
                                cause: None,
                            }),
                        },
                        coordinator.me,
                    )
                    .unwrap();
            }
        }

        let (status, answer) = other
            .post(&host_path(), Some(host_body(true, false, "portal", "")))
            .await;
        assert_eq!(status, 409, "{answer}");
        assert_eq!(answer["field"], json!("on"), "{answer}");
        assert_eq!(
            answer["error"],
            json!(format!(
                "the edit breaks a project rule: {} {}",
                coordinator.me,
                crate::factory::vims::rules::LOGINS_NOT_ALONE
            )),
            "{answer}"
        );
        assert!(answer.get("runs").is_none(), "{answer}");

        let (status, answer) = other
            .post(&host_path(), Some(host_body(true, false, "", "")))
            .await;
        assert_eq!(status, 409, "{answer}");
        assert!(answer.get("runs").is_none(), "{answer}");

        {
            let mut store = coordinator.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.project_factory.insert(
                project_id(),
                ProjectFactory {
                    logins: vec!["softfac-bot".into()],
                    ..ProjectFactory::default()
                },
            );
            settings.machines.push(Machine {
                id: MachineId::random(),
                name: "machine-new".into(),
                address: "100.64.0.9".into(),
                key: Hex::default(),
            });
            assert!(store.apply_settings(settings).unwrap());
        }
        let (status, answer) = other
            .post(&host_path(), Some(host_body(true, false, "portal", "")))
            .await;
        assert_eq!(status, 409, "{answer}");
        assert_eq!(answer["field"], json!("on"), "{answer}");
        assert!(
            answer["error"].as_str().unwrap().ends_with("is not known"),
            "{answer}"
        );
        assert!(answer.get("runs").is_none(), "{answer}");
        assert_eq!(host_of(coordinator), None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_project_host_edit_carried_to_a_machine_that_does_not_act_is_refused_and_sent_nowhere()
     {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
        let (coordinator, other) = (&fleet[0], &fleet[1]);
        let (status, said) = other
            .send(
                "POST",
                &host_path(),
                Some(host_body(false, true, "portal", "")),
                &[(CARRIED, "1")],
            )
            .await;
        assert_eq!(status, 503, "{said}");
        tokio::time::sleep(Duration::from_millis(500)).await;
        for machine in [coordinator, other] {
            assert_eq!(host_of(machine), None);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_new_host_routes_never_echo_a_value_sent_in_the_wrong_place() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        let token = "ghp_pasted0in0place0of0a0value00000000000";
        let vims = "/api/factory/hosts/vims";
        let host = host_path();
        let whole_vims = vims_body(json!("bot"), json!(2));
        let whole_host = host_body(false, true, "t", "g");
        let mut cases: Vec<(&str, Value)> = Vec::new();
        for (field, value) in [
            ("login", json!(7)),
            ("vcpu_limit", json!(token)),
            (token, json!(1)),
        ] {
            let mut body = whole_vims.clone();
            body[field] = value;
            cases.push((vims, body));
        }
        for (field, value) in [
            ("on", json!(token)),
            ("paused", json!(token)),
            ("template", json!(7)),
            ("kind", json!(7)),
            ("login", json!(7)),
            (token, json!(1)),
        ] {
            let mut body = whole_host.clone();
            body[field] = value;
            cases.push((&host, body));
        }
        let mut number_with_token = whole_host.clone();
        number_with_token["template"] = json!(7);
        number_with_token["gate_template"] = json!(token);
        cases.push((&host, number_with_token));
        for (path, body) in cases {
            let (status, answer) = alone.post(path, Some(body.clone())).await;
            assert_eq!(status, 422, "{path}: {body}: {answer}");
            assert!(
                !answer.to_string().contains(token),
                "{path}: {body}: {answer}"
            );
        }
        for path in [vims, host.as_str()] {
            let (status, answer) = alone.send("POST", path, None, &[]).await;
            assert_eq!(status, 400, "{path}: {answer}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_project_host_write_is_refused_while_the_secret_store_cannot_be_read() {
        let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
        let alone = &fleet[0];
        alone.secrets.readable(false);
        let (status, said) = alone
            .post(&host_path(), Some(host_body(false, true, "t", "")))
            .await;
        assert_eq!(status, 503, "{said}");
        assert_eq!(host_of(alone), None);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_project_host_refusal_names_its_field_answered_here_and_carried_from_another_machine()
    {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
        let (coordinator, other) = (&fleet[0], &fleet[1]);
        let (status, answer) = other
            .post(
                "/api/factory/hosts/vims",
                Some(vims_body(json!("softfac-bot"), json!(8))),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
        until(|| coordinator.settings().host.len() == 1 && other.settings().host.len() == 1).await;
        let mut named = host_body(false, true, "portal", "");
        named["login"] = json!("someone-else");
        for machine in [coordinator, other] {
            let (status, answer) = machine
                .post(&host_path(), Some(host_body(true, false, " ", "")))
                .await;
            assert_eq!(status, 409, "{answer}");
            assert_eq!(answer["field"], json!("template"), "{answer}");
            let (status, answer) = machine.post(&host_path(), Some(named.clone())).await;
            assert_eq!(status, 409, "{answer}");
            assert_eq!(answer["field"], json!("login"), "{answer}");
            // The sentence is still there beside it.
            assert!(answer["error"].as_str().unwrap().contains("login"));
            // A kind this build does not know is a 422 that names the kind.
            let mut kind = host_body(false, false, "", "");
            kind["kind"] = json!("nope");
            let (status, answer) = machine.post(&host_path(), Some(kind)).await;
            assert_eq!(status, 422, "{answer}");
            assert_eq!(answer["field"], json!("kind"), "{answer}");
            // A body of another shape names no field.
            let (status, answer) = machine
                .post(&host_path(), Some(json!({ "kind": "vims" })))
                .await;
            assert_eq!(status, 422, "{answer}");
            assert!(answer.get("field").is_none(), "{answer}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_vims_settings_422_names_its_field_and_a_body_of_another_shape_names_none() {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), None).await;
        for machine in &fleet {
            for (body, field) in [
                (vims_body(json!("bad/login"), json!(2)), "login"),
                (vims_body(json!("bad login"), json!(2)), "login"),
                (vims_body(json!("bot"), json!(0)), "vcpu_limit"),
            ] {
                let (status, answer) = machine
                    .post("/api/factory/hosts/vims", Some(body.clone()))
                    .await;
                assert_eq!(status, 422, "{body}: {answer}");
                assert_eq!(answer["field"], json!(field), "{body}: {answer}");
            }
            let (status, answer) = machine
                .post("/api/factory/hosts/vims", Some(json!({ "login": "bot" })))
                .await;
            assert_eq!(status, 422, "{answer}");
            assert!(answer.get("field").is_none(), "{answer}");
        }
    }

    // ----- secrets -----

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn no_answer_holds_a_token() {
        let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
        let (holder, other) = (&fleet[0], &fleet[1]);
        other.secrets.set("github:softfac-bot", TOKEN).unwrap();
        // A writer that did not hide what it wrote.
        holder.write_status(FactoryStatus {
            idle: Some(format!("gh said: bad credentials {TOKEN}")),
            ..holding(1, 1)
        });
        holder.hold(LeaseState::Held { generation: 1 }, Arc::new(AlwaysHeld(1)));
        building_run(holder, 1);
        holder
            .ledger(1)
            .write(
                &run_id(),
                &Event::StepChanged {
                    step: format!("pushing with {TOKEN}"),
                },
                &Cause::new(CauseStep::Pass, "test"),
            )
            .unwrap();
        // The status and each ledger event reach the other machine as records of their own,
        // so both answers there wait for the step that holds the token.
        until(|| other.statuses().len() == 1).await;
        until(|| {
            other
                .store
                .lock()
                .unwrap()
                .run_events(&run_id())
                .unwrap()
                .len()
                == 4
        })
        .await;
        for machine in [holder, other] {
            let answers = [
                machine.send("GET", "/api/factory", None, &[]).await,
                machine
                    .send("GET", &format!("/api/factory/runs/{}", run_id()), None, &[])
                    .await,
            ];
            for (status, body) in answers {
                assert_eq!(status, 200, "{body}");
                assert!(!body.contains(TOKEN), "{body}");
                assert!(body.contains("***"), "{body}");
            }
        }
    }

    mod room {
        use super::*;
        use crate::factory::vims::admission::{AskKind, ROOM_PATH, RoomAsk};

        fn ask() -> Value {
            json!({ "key": "foundry:rawphp__softfac__8__1:build:start:1:1", "kind": "wake", "vcpu": 4 })
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn the_room_route_answers_only_a_carried_call_on_the_acting_coordinator() {
            let fleet = fleet(2, REPO, None).await;
            let (first, second) = (&fleet[0], &fleet[1]);
            let (status, _) = first.send("POST", ROOM_PATH, Some(ask()), &[]).await;
            assert_eq!(status, 404, "a call no peer carried");
            let (status, _) = first
                .send(
                    "POST",
                    ROOM_PATH,
                    Some(ask()),
                    &[(CARRIED, "1"), ("Origin", "http://localhost")],
                )
                .await;
            assert_eq!(status, 404, "a browser's call");
            let (status, body) = first
                .send("POST", ROOM_PATH, Some(ask()), &[(CARRIED, "1")])
                .await;
            assert_eq!(status, 200, "{body}");
            let reply: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(reply["granted"], json!(false), "{body}");
            assert!(reply["reason"].as_str().is_some(), "{body}");
            let (status, body) = first
                .send(
                    "POST",
                    ROOM_PATH,
                    Some(json!({ "key": "k" })),
                    &[(CARRIED, "1")],
                )
                .await;
            assert_eq!(status, 422, "{body}");
            let (status, body) = second
                .send("POST", ROOM_PATH, Some(ask()), &[(CARRIED, "1")])
                .await;
            assert_eq!(status, 503, "{body}");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_ask_is_answered_alike_on_the_acting_coordinator_and_carried_from_a_peer() {
            let fleet = fleet(2, REPO, None).await;
            let (first, second) = (&fleet[0], &fleet[1]);
            for body in [json!({ "key": "k" }), ask()] {
                let body = body.to_string().into_bytes();
                let here = super::super::ask_room(&first.peers, &*first.coordinator, &body)
                    .await
                    .unwrap();
                let carried = super::super::ask_room(&second.peers, &*second.coordinator, &body)
                    .await
                    .unwrap();
                assert_eq!(here.status, carried.status, "{here:?} {carried:?}");
                assert_eq!(here.body, carried.body);
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_ask_is_carried_to_the_acting_coordinator_and_a_later_call_sees_its_grant() {
            let fleet = fleet(2, REPO, None).await;
            let (first, second) = (&fleet[0], &fleet[1]);
            let body = ask().to_string().into_bytes();
            let answer = super::super::ask_room(&second.peers, &*second.coordinator, &body)
                .await
                .unwrap();
            assert_eq!(answer.status, 200);
            let reply: Value = serde_json::from_slice(&answer.body).unwrap();
            assert_eq!(reply["granted"], json!(false));
            let given = first
                .coordinator
                .grant_room(&[], None, 8, Duration::from_secs(100));
            assert_eq!(
                given.iter().map(|g| g.key.as_str()).collect::<Vec<_>>(),
                ["foundry:rawphp__softfac__8__1:build:start:1:1"]
            );
            for machine in [second, first] {
                let answer = super::super::ask_room(&machine.peers, &*machine.coordinator, &body)
                    .await
                    .unwrap();
                let reply: Value = serde_json::from_slice(&answer.body).unwrap();
                assert_eq!(reply["granted"], json!(true), "asked from {}", machine.me);
            }
            assert!(
                !second
                    .coordinator
                    .room(RoomAsk {
                        key: "never".into(),
                        kind: AskKind::Claim,
                        vcpu: 4,
                    })
                    .granted,
                "a machine that does not act holds no grant"
            );
        }
    }

    mod keyboard {
        use super::*;
        use crate::api::ApiError;
        use crate::api::factory::{hand_back_session, take_over_session, view_router};
        use crate::clock::FakeClock;
        use crate::factory::vims::relay::Relay;
        use crate::factory::vims::relay::owner::Plan;
        use crate::factory::vims::relay::schedule::READ_EVERY;
        use crate::factory::vims::relay::scripts::{Kind, Launch};
        use crate::factory::vims::{FakeVims, Vims};
        use axum::extract::{Path, State};
        use axum::http::StatusCode;
        use axum::response::{IntoResponse, Response};
        use foundry_proto::factory::{Power, SessionTask};
        use foundry_proto::ids::{SessionId, WorkspaceId};
        use foundry_proto::state::SessionState;

        const WS: &str = "wsp_keyboard_api";
        const START: &str = r#"{"hook_event_name":"SessionStart","session_id":"cc-1"}"#;

        struct Room;

        impl crate::factory::vims::admission::Carry for Room {
            fn carry(
                &self,
                _body: &[u8],
            ) -> Result<crate::sync::call::Answer, crate::sync::call::CallError> {
                Ok(crate::sync::call::Answer {
                    status: 200,
                    body: bytes::Bytes::from(json!({"granted": true}).to_string()),
                })
            }
        }

        fn view_of(machine: &Served, relay: Option<Arc<Relay>>) -> Arc<View> {
            Arc::new(View {
                store: machine.store.clone(),
                peers: machine.peers.clone(),
                coordinator: machine.coordinator.clone(),
                secrets: machine.secrets.clone(),
                leases: machine.leases.clone(),
                relay,
                github: None,
                bot: None,
                answering: None,
            })
        }

        struct Rig {
            clock: Arc<FakeClock>,
            vims: Arc<FakeVims>,
            relay: Arc<Relay>,
        }

        fn rig(machine: &Served) -> Rig {
            let vims = Arc::new(FakeVims::new());
            vims.workspace(WS);
            let clock = Arc::new(FakeClock::new());
            let client: Arc<dyn Vims> = vims.clone();
            let relay = Arc::new(Relay::new(
                machine.me,
                machine.store.clone(),
                machine._dir.path().join("relay"),
                clock.clone(),
                Box::new(move || Some(client.clone())),
                Some(crate::factory::vims::admission::Asker::new(Arc::new(Room))),
                Arc::new(|text: &str| text.to_owned()),
            ));
            Rig { clock, vims, relay }
        }

        impl Rig {
            fn ticks(&self, n: usize) {
                for _ in 0..n {
                    self.clock.advance(READ_EVERY);
                    self.relay.tick();
                }
            }

            fn idle(&self) -> SessionId {
                let session = SessionId::random();
                self.relay.own(Plan {
                    session,
                    workspace: WorkspaceId(uuid::Uuid::from_u128(77)),
                    vims: WS.into(),
                    project: project_id(),
                    task: SessionTask::Factory { run: run_id() },
                    generation: 1,
                    vcpu: 4,
                    power: Power::Running,
                    launch: Some(Launch {
                        checkout: "/workspace/foundry".into(),
                        model: "claude-opus-5-5".into(),
                        resume: None,
                        kind: Kind::Factory {
                            effort: "high".into(),
                            extra: Vec::new(),
                        },
                        hooks: "{}".into(),
                    }),
                    prompt: None,
                });
                self.ticks(2);
                self.vims.append(WS, session, START);
                self.ticks(3);
                session
            }

            fn queue_a_send(&self, session: SessionId) {
                self.relay
                    .with(session, |owner, _| owner.send(1, "go".into(), None))
                    .unwrap();
            }
        }

        async fn status_of(answer: Result<Response, ApiError>) -> u16 {
            match answer {
                Ok(response) => response.status().as_u16(),
                Err(error) => error.into_response().status().as_u16(),
            }
        }

        async fn take(view: &Arc<View>, id: SessionId) -> Result<Response, ApiError> {
            take_over_session(State(view.clone()), Path(id.0.to_string())).await
        }

        async fn hand(view: &Arc<View>, id: SessionId) -> Result<Response, ApiError> {
            hand_back_session(State(view.clone()), Path(id.0.to_string())).await
        }

        #[tokio::test]
        async fn a_machine_with_no_relay_answers_404_to_take_over_and_hand_back() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let view = view_of(&fleet[0], None);
            let id = SessionId::random();
            assert_eq!(status_of(take(&view, id).await).await, 404);
            assert_eq!(status_of(hand(&view, id).await).await, 404);
        }

        #[tokio::test]
        async fn a_session_no_record_names_is_404_and_a_name_that_is_no_id_is_404() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let rig = rig(&fleet[0]);
            let view = view_of(&fleet[0], Some(rig.relay.clone()));
            let id = SessionId::random();
            assert_eq!(status_of(take(&view, id).await).await, 404);
            assert_eq!(status_of(hand(&view, id).await).await, 404);
            let bad = take_over_session(State(view.clone()), Path("nope".into())).await;
            assert_eq!(status_of(bad).await, 404);
        }

        #[tokio::test]
        async fn take_over_answers_204_and_hand_back_204_and_a_take_over_during_it_409() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let rig = rig(&fleet[0]);
            let view = view_of(&fleet[0], Some(rig.relay.clone()));
            let id = rig.idle();
            let held = fleet[0]
                .store
                .lock()
                .unwrap()
                .newest_host_session(id)
                .unwrap()
                .unwrap();
            assert_eq!(held.state, SessionState::Idle);

            assert_eq!(status_of(hand(&view, id).await).await, 409);
            assert_eq!(status_of(take(&view, id).await).await, 204);
            assert_eq!(status_of(take(&view, id).await).await, 204);
            assert_eq!(status_of(hand(&view, id).await).await, 204);
            assert_eq!(status_of(take(&view, id).await).await, 409);
        }

        async fn post_over_tcp(addr: std::net::SocketAddr, path: &str) -> u16 {
            let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
            let request = format!(
                "POST {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
            );
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut response = Vec::new();
            tokio::time::timeout(WAIT, stream.read_to_end(&mut response))
                .await
                .expect("the routes answer in time")
                .unwrap();
            let response = String::from_utf8(response).unwrap();
            response.split(' ').nth(1).unwrap().parse().unwrap()
        }

        #[tokio::test]
        async fn the_take_over_and_hand_back_routes_answer_204_and_409_over_tcp() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let rig = rig(&fleet[0]);
            let id = rig.idle();
            let view = view_of(&fleet[0], Some(rig.relay.clone()));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let app = view_router(Arc::try_unwrap(view).ok().unwrap());
            let server = tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            });
            let take = format!("/api/sessions/{}/take-over", id.0);
            let hand = format!("/api/sessions/{}/hand-back", id.0);

            assert_eq!(post_over_tcp(addr, &hand).await, 409);
            assert_eq!(post_over_tcp(addr, &take).await, 204);
            assert_eq!(post_over_tcp(addr, &hand).await, 204);
            server.abort();
        }

        #[tokio::test(start_paused = true)]
        async fn a_take_over_whose_message_never_settles_is_409_after_about_a_minute() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let rig = rig(&fleet[0]);
            let view = view_of(&fleet[0], Some(rig.relay.clone()));
            let id = rig.idle();
            rig.queue_a_send(id);

            let began = tokio::time::Instant::now();
            let answer = take(&view, id).await;
            let waited = began.elapsed();

            let Err(ApiError::Rejected(status, message)) = answer else {
                panic!("expected a refusal");
            };
            assert_eq!(status, StatusCode::CONFLICT);
            assert_eq!(
                message,
                "a message to the session has not settled yet; try Take over again"
            );
            assert!(waited >= Duration::from_secs(59), "{waited:?}");
            assert!(waited <= Duration::from_secs(61), "{waited:?}");
        }
    }

    mod resume_route {
        use super::*;
        use crate::factory::github::fake::{FakeIssue, approval_history};
        use crate::factory::github::read::Actor;
        use crate::factory::github::{IssueLabels, OtherKind, Retried, TrackerError};
        use crate::factory::ledger::events::Outcome;
        use crate::factory::messages::BODY_LIMIT;
        use crate::factory::runs::{Stop, StuckCode, StuckStop};
        use foundry_proto::factory::{
            FactoryBody, ResumeAsk, ResumeAsker, ResumeFailure, ResumeState,
        };
        use foundry_proto::ids::{SessionId, TerminalId, WorkspaceId};
        use foundry_proto::messages::FACTORY_RESUME_SINCE;
        use foundry_proto::record::{AnyRecord, MachineSample, Record, Session};
        use foundry_proto::settings::Limits;
        use foundry_proto::state::SessionState;

        const ISSUE: u64 = 8;
        const APPROVED: &str = "2026-12-01T00:00:00Z";
        const TIP: &str = "0123456789abcdef0123456789abcdef01234567";
        const CONFIG: &str = "factory:\n  instructors: [softfac-owner]\n  base: main\n  provision: [cargo fetch]\n  gate:\n    - cargo test\n  limits: { minutes: 90, gate_retries: 2 }\n  autonomy: pr\n";

        fn resume_path() -> String {
            format!("/api/factory/runs/{}/resume", run_id())
        }

        fn session_id() -> SessionId {
            SessionId(uuid::Uuid::from_u128(0x5e55))
        }

        fn workspace_id() -> WorkspaceId {
            WorkspaceId(uuid::Uuid::from_u128(0x3c))
        }

        fn error_of(answer: &Value) -> String {
            answer["error"].as_str().unwrap_or_default().to_owned()
        }

        fn held(machine: &Served, generation: u64) {
            machine.hold(
                LeaseState::Held { generation },
                Arc::new(AlwaysHeld(generation)),
            );
        }

        fn write(machine: &Served, run: &RunId, generation: u64, event: Event) {
            machine
                .ledger(generation)
                .write(run, &event, &Cause::new(CauseStep::Pass, "resume-route"))
                .unwrap();
        }

        fn stuck_events(machine: &Served, run: &RunId, generation: u64, claimed: &str, code: &str) {
            stuck_events_with(machine, run, generation, claimed, code, None);
        }

        fn stuck_events_with(
            machine: &Served,
            run: &RunId,
            generation: u64,
            claimed: &str,
            code: &str,
            answered: Option<&RunId>,
        ) {
            let answered = answered.map(|answered| Event::StepChanged {
                step: format!("director-accepted {answered}"),
            });
            let mut events = vec![
                Event::Claimed {
                    machine: claimed.into(),
                    github_user: "softfac-bot".into(),
                },
                Event::StepChanged {
                    step: format!("approved {APPROVED}"),
                },
                Event::SessionLaunched {
                    thread_id: session_id().0.to_string(),
                    worktree: Some(workspace_id().0.to_string()),
                    branch: Some("fac/8-1".into()),
                    model_instance: None,
                    model: None,
                    model_options: None,
                    resumed_from: None,
                    base: None,
                    title: None,
                },
                Event::StateChanged {
                    from: State::Ready,
                    to: State::Triage,
                },
                Event::StateChanged {
                    from: State::Triage,
                    to: State::Building,
                },
                Event::StateChanged {
                    from: State::Building,
                    to: State::Stuck,
                },
                Event::Stuck {
                    reason: "the gate failed".into(),
                    branch: None,
                    commits_ahead: None,
                },
                Event::StepChanged {
                    step: format!(
                        "stuck-stop {}",
                        serde_json::to_string(&StuckStop {
                            code: StuckCode::from(code),
                            stop: Stop::new("the gate failed"),
                        })
                        .unwrap()
                    ),
                },
                Event::Finished {
                    outcome: Outcome::Stuck,
                    total_ms: 0,
                    gate_attempts: 0,
                    review_cycles: None,
                    pr_url: None,
                    pr_end: None,
                },
            ];
            events.splice(2..2, answered);
            for event in events {
                write(machine, run, generation, event);
            }
        }

        fn the_issue(machine: &Served, labels: &[&str], edits: &[(&str, &str)]) {
            machine.hub.put_issue(
                REPO,
                ISSUE,
                FakeIssue {
                    title: "Resume me".into(),
                    labels: labels.iter().map(|label| (*label).to_owned()).collect(),
                    history: approval_history(APPROVED, "softfac-owner", edits),
                    ..FakeIssue::default()
                },
            );
            machine.hub.put_file(REPO, ".dw/config.yml", TIP, CONFIG);
            machine.hub.set_tip(REPO, "main", TIP);
        }

        fn a_session(since: Option<u64>, conversation: Option<&str>) -> Session {
            Session {
                provider: foundry_proto::factory::Provider::Claude,
                id: session_id(),
                workspace: workspace_id(),
                terminal: TerminalId::random(),
                model: "claude-opus-5-5".into(),
                ran_model: None,
                state: SessionState::Idle,
                name: None,
                since,
                folder: None,
                conversation: conversation.map(str::to_owned),
                transcript: None,
                resumed_from: None,
                account: None,
                run: Some(run_id()),
                origin: None,
                director_thread: false,
                cut_off: false,
            }
        }

        fn stored(machine: &Served, body: Session, deleted: bool) {
            let mut store = machine.store.lock().unwrap();
            let version = store.own_next_version().unwrap();
            let record = AnyRecord::Session(Record {
                owner: machine.me,
                version,
                deleted,
                body,
            });
            store.apply(&record, machine.me).unwrap();
        }

        fn the_session(machine: &Served, since: Option<u64>, conversation: Option<&str>) {
            stored(machine, a_session(since, conversation), false);
        }

        fn a_replacement(since: Option<u64>, conversation: Option<&str>) -> Session {
            Session {
                id: SessionId(uuid::Uuid::from_u128(0x5e56)),
                resumed_from: Some(session_id()),
                run: Some(RunId::new(REPO, ISSUE, 2).unwrap()),
                ..a_session(since, conversation)
            }
        }

        fn handed_over(machine: &Served, replacement: Session) {
            stored(machine, replacement, false);
            stored(machine, a_session(None, Some("conversation-1")), true);
        }

        fn ready(machine: &Served) {
            held(machine, 3);
            stuck_events(machine, &run_id(), 3, "machine-0", "gate-retries-used-up");
            the_issue(machine, &["factory:stuck"], &[]);
            the_session(machine, None, Some("conversation-1"));
        }

        fn configure(machine: &Served, edit: impl FnOnce(&mut SharedSettings)) {
            let mut store = machine.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            edit(&mut settings);
            assert!(store.apply_settings(settings).unwrap());
        }

        fn runs_allowed(machine: &Served, max: u32) {
            configure(machine, |settings| {
                settings.factory = Some(FactorySettings {
                    max_runs: max,
                    ..FactorySettings::default()
                });
            });
        }

        fn free_slots(machine: &Served, max: u32) -> u32 {
            let book = machine.leases.book();
            let ticket = book.ticket(project_id());
            let mut taken = 0;
            while book.take_run(ticket, max) {
                taken += 1;
            }
            for _ in 0..taken {
                book.give_run(ticket);
            }
            taken
        }

        fn ask_of(machine: &Served) -> Option<ResumeAsk> {
            machine
                .store
                .lock()
                .unwrap()
                .resume_ask(&run_id())
                .unwrap()
                .map(|held| held.record)
        }

        fn events_held(machine: &Served) -> usize {
            machine
                .store
                .lock()
                .unwrap()
                .run_events(&run_id())
                .unwrap()
                .len()
        }

        async fn refused(machine: &Served, says: &str) {
            let before = events_held(machine);
            let (status, answer) = machine.post(&resume_path(), None).await;
            assert_eq!(status, 409, "{answer}");
            assert!(error_of(&answer).contains(says), "{answer}");
            assert_eq!(ask_of(machine), None, "nothing is written on a refusal");
            assert_eq!(events_held(machine), before);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_stuck_run_is_asked_to_resume_with_its_message_and_holds_a_slot() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            ready(holder);
            runs_allowed(holder, 2);
            let before = events_held(holder);

            let (status, answer) = holder
                .post(
                    &resume_path(),
                    Some(json!({ "message": "try the other way" })),
                )
                .await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["asked"], json!(true), "{answer}");
            let ask = ask_of(holder).expect("the ask is written");
            assert_eq!(ask.run, run_id());
            assert_eq!(ask.generation, 3);
            assert_eq!(ask.session, session_id());
            assert_eq!(ask.message.as_deref(), Some("try the other way"));
            assert_eq!(ask.state, ResumeState::Starting);
            assert_eq!(ask.asked_by, ResumeAsker::Card { machine: holder.me });
            assert_eq!(
                events_held(holder),
                before,
                "the route writes no ledger event"
            );
            assert_eq!(
                free_slots(holder, 2),
                1,
                "the ask holds one of two run slots"
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_run_that_is_not_the_newest_attempt_is_refused() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            ready(holder);
            let newer = RunId::new(REPO, ISSUE, 2).unwrap();
            stuck_events(holder, &newer, 3, "machine-0", "gate-retries-used-up");
            refused(holder, "newest attempt").await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_run_that_is_not_stuck_is_refused() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            building_run(holder, 3);
            the_issue(holder, &["factory:stuck"], &[]);
            the_session(holder, None, Some("conversation-1"));
            refused(holder, "not stuck").await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_card_moved_off_stuck_or_closed_is_refused() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            ready(holder);
            holder.hub.set_labels(REPO, ISSUE, &["factory:ready"]);
            refused(holder, "factory:stuck").await;
            holder.hub.set_labels(REPO, ISSUE, &["factory:stuck"]);
            holder.hub.set_closed(REPO, ISSUE, true);
            refused(holder, "closed").await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_run_stopped_over_its_issue_text_is_refused() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            stuck_events(
                holder,
                &run_id(),
                3,
                "machine-0",
                "text-changed-during-build",
            );
            the_issue(holder, &["factory:stuck"], &[]);
            the_session(holder, None, Some("conversation-1"));
            refused(holder, "text").await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_issue_text_changed_by_a_stranger_since_approval_is_refused() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            ready(holder);
            the_issue(
                holder,
                &["factory:stuck"],
                &[("2026-12-02T00:00:00Z", "stranger")],
            );
            refused(holder, "text").await;
        }

        mod an_issue_whose_pull_request_merged {
            use super::*;
            use std::collections::BTreeSet;
            use std::sync::atomic::{AtomicU64, Ordering};

            use crate::factory::github::MergedHold;
            use crate::factory::worker::LeaseLost;

            const MERGED: &str = "2026-12-02T00:00:00Z";
            const AFTER: &str = "2026-12-03T00:00:00Z";

            fn merged(machine: &Served, edits: &[(&str, &str)]) {
                ready(machine);
                the_issue(machine, &["factory:stuck"], edits);
                machine.hub.merge_at(REPO, 12, "fac/8-1", MERGED);
            }

            fn said(machine: &Served) -> Vec<String> {
                machine
                    .hub
                    .comments(REPO, ISSUE)
                    .into_iter()
                    .filter(|body| body.contains("what is still owed"))
                    .collect()
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn is_refused_on_the_card_moved_to_proposed_and_told_once() {
                let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
                let holder = &fleet[0];
                merged(holder, &[]);
                runs_allowed(holder, 2);

                refused(holder, "#12").await;
                assert_eq!(holder.hub.labels(REPO, ISSUE), ["factory:proposed"]);
                let told = said(holder);
                assert_eq!(told.len(), 1, "{told:?}");
                assert!(told[0].contains("#12"), "{told:?}");
                assert_eq!(free_slots(holder, 2), 2, "no run slot is taken");

                holder.hub.set_labels(REPO, ISSUE, &["factory:stuck"]);
                refused(holder, "#12").await;
                assert_eq!(said(holder).len(), 1, "the comment is posted once");
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn is_resumed_on_the_card_once_an_instructor_has_edited_the_body() {
                let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
                let holder = &fleet[0];
                merged(holder, &[(AFTER, "softfac-owner")]);
                runs_allowed(holder, 2);

                let (status, answer) = holder.post(&resume_path(), None).await;
                assert_eq!(status, 200, "{answer}");
                assert_eq!(holder.hub.labels(REPO, ISSUE), ["factory:stuck"]);
                assert_eq!(said(holder), Vec::<String>::new());
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn is_refused_with_the_reason_and_not_moved_while_its_edits_are_cut_off() {
                let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
                let holder = &fleet[0];
                merged(holder, &[]);
                runs_allowed(holder, 2);
                let mut history =
                    approval_history(APPROVED, "softfac-owner", &[(AFTER, "someone")]);
                history.user_content_edits.total_count = 150;
                holder.hub.set_history(REPO, ISSUE, history);

                refused(holder, "cut off").await;
                assert_eq!(holder.hub.labels(REPO, ISSUE), ["factory:stuck"]);
                assert_eq!(said(holder), Vec::<String>::new());
                assert_eq!(free_slots(holder, 2), 2, "no run slot is taken");
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn is_left_alone_by_a_second_ask_while_the_first_is_starting() {
                let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
                let holder = &fleet[0];
                ready(holder);
                the_issue(holder, &["factory:stuck"], &[]);
                runs_allowed(holder, 2);
                let (status, answer) = holder.post(&resume_path(), None).await;
                assert_eq!(status, 200, "{answer}");

                holder.hub.merge_at(REPO, 12, "fac/8-1", MERGED);
                let (status, answer) = holder.post(&resume_path(), None).await;
                assert_eq!(status, 409, "{answer}");
                let said_no = error_of(&answer);
                assert!(
                    said_no.contains("already has a resume starting"),
                    "{said_no}"
                );
                assert_eq!(holder.hub.labels(REPO, ISSUE), ["factory:stuck"]);
                assert_eq!(said(holder), Vec::<String>::new());
                assert_eq!(ask_of(holder).unwrap().state, ResumeState::Starting);
            }

            struct Generation(AtomicU64);

            impl Guard for Generation {
                fn check(&self) -> Result<u64, LeaseLost> {
                    Ok(self.0.load(Ordering::SeqCst))
                }
            }

            struct TakenOnTheRead {
                hub: Arc<FakeGitHub>,
                lease: Arc<Generation>,
            }

            impl TakenOnTheRead {
                fn hub(&self) -> &FakeGitHub {
                    &self.hub
                }
            }

            impl Tracker for TakenOnTheRead {
                crate::factory::github::forward_tracker!(hub => label_writes, snapshot, list_issues, issue, issue_labels, approval, claimed_approval, text_check, text_edited_since, open_blockers, text_blockers, activity_since, pr_feedback, pull_request, pull_request_text, pull_request_summary, open_pull_requests_on_head, branch_merged, open_pull_requests_closing, checks, pull_request_files, pull_request_change, actions_checks, branch_rules, ruleset, pull_to_merge, pull_head, workflow_run, review_state, instructor_wrote, squash_message, squash_merge, default_branch, branch_tip, file_at, set_state, set_issue_label, assign, unassign, issue_comments, typed_comments, instructor_comments, create_issue_comment, create_pr_comment, edit_issue_comment, label_names, create_label, ensure_labels, mark_pr_ready, mark_pr_draft, put_file, open_pull_request, merge_pull_request, create_queue_ref, delete_queue_ref, merge_into_queue_ref, commit_tree, set_pull_label, commit_shape, tree_links, compare_commits, has_pull_label, queue_refs, ref_checks, cancel_pull_runs, rerun_cancelled_pull_runs, cancel_queue_runs);

                fn merged_hold(
                    &self,
                    repo: &str,
                    issue: u64,
                    prs: &BTreeSet<u64>,
                    branches: &BTreeSet<String>,
                    instructors: &[String],
                ) -> Result<MergedHold, TrackerError> {
                    let read =
                        Tracker::merged_hold(self.hub(), repo, issue, prs, branches, instructors);
                    self.lease.0.store(4, Ordering::SeqCst);
                    read
                }

                fn retry_stuck(
                    &self,
                    repo: &str,
                    issue: u64,
                    approved_at: &str,
                ) -> Result<Retried, TrackerError> {
                    Tracker::retry_stuck(self.hub(), repo, issue, approved_at)
                }
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn is_neither_told_nor_moved_when_the_lease_is_lost_during_the_read() {
                let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
                let holder = &fleet[0];
                merged(holder, &[]);
                runs_allowed(holder, 2);
                let lease = Arc::new(Generation(AtomicU64::new(3)));
                holder.hold(LeaseState::Held { generation: 3 }, lease.clone());
                *holder.tracker.lock().unwrap() = Some(Arc::new(TakenOnTheRead {
                    hub: holder.hub.clone(),
                    lease,
                }));

                refused(holder, "lease was lost").await;
                assert_eq!(holder.hub.labels(REPO, ISSUE), ["factory:stuck"]);
                assert_eq!(holder.hub.comments(REPO, ISSUE), Vec::<String>::new());
                assert_eq!(free_slots(holder, 2), 2, "no run slot is taken");
            }
        }

        type MakeError = fn() -> TrackerError;

        struct Refusing {
            hub: Arc<FakeGitHub>,
            error: MakeError,
        }

        impl Refusing {
            fn hub(&self) -> &FakeGitHub {
                &self.hub
            }
        }

        impl Tracker for Refusing {
            crate::factory::github::forward_tracker!(hub => label_writes, snapshot, list_issues, issue, approval, claimed_approval, text_check, text_edited_since, merged_hold, open_blockers, text_blockers, activity_since, pr_feedback, pull_request, pull_request_text, pull_request_summary, open_pull_requests_on_head, branch_merged, open_pull_requests_closing, checks, pull_request_files, pull_request_change, actions_checks, branch_rules, ruleset, pull_to_merge, pull_head, workflow_run, review_state, instructor_wrote, squash_message, squash_merge, default_branch, branch_tip, file_at, set_state, set_issue_label, assign, unassign, issue_comments, typed_comments, instructor_comments, create_issue_comment, create_pr_comment, edit_issue_comment, label_names, create_label, ensure_labels, mark_pr_ready, mark_pr_draft, put_file, open_pull_request, merge_pull_request, create_queue_ref, delete_queue_ref, merge_into_queue_ref, commit_tree, set_pull_label, commit_shape, tree_links, compare_commits, has_pull_label, queue_refs, ref_checks, cancel_pull_runs, rerun_cancelled_pull_runs, cancel_queue_runs);

            fn issue_labels(
                &self,
                _: &str,
                _: &[u64],
            ) -> Result<BTreeMap<u64, IssueLabels>, TrackerError> {
                Err((self.error)())
            }

            fn retry_stuck(
                &self,
                repo: &str,
                issue: u64,
                approved_at: &str,
            ) -> Result<Retried, TrackerError> {
                Tracker::retry_stuck(self.hub(), repo, issue, approved_at)
            }
        }

        async fn not_asked(machine: &Served, path: &str, status: u16) -> String {
            let (answered, answer) = machine.post(path, None).await;
            assert_eq!(answered, status, "{answer}");
            assert_eq!(ask_of(machine), None, "nothing is written on a refusal");
            assert_eq!(free_slots(machine, 2), 2, "the slot taken is given back");
            error_of(&answer)
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_github_error_is_answered_with_its_status_and_the_token_hidden() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            ready(holder);
            runs_allowed(holder, 2);
            let errors: [(MakeError, u16, &str); 3] = [
                (
                    || TrackerError::Auth {
                        command: "gh api graphql".into(),
                        stderr: format!("HTTP 401: Bad credentials for {TOKEN}"),
                    },
                    409,
                    "Bad credentials for ***",
                ),
                (
                    || TrackerError::Other {
                        kind: OtherKind::Failed,
                        message: format!("gh refused {TOKEN}"),
                    },
                    502,
                    "gh refused ***",
                ),
                (
                    || TrackerError::Other {
                        kind: OtherKind::NoAnswer,
                        message: "gh got no answer".into(),
                    },
                    504,
                    "gh got no answer",
                ),
            ];
            for (error, status, says) in errors {
                *holder.tracker.lock().unwrap() = Some(Arc::new(Refusing {
                    hub: holder.hub.clone(),
                    error,
                }));
                let said = not_asked(holder, &resume_path(), status).await;
                assert!(said.contains(says), "{said}");
                assert!(!said.contains(TOKEN), "{said}");
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_holder_with_no_github_credential_refuses_and_asks_nothing() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            ready(holder);
            runs_allowed(holder, 2);
            *holder.tracker.lock().unwrap() = None;
            let said = not_asked(holder, &resume_path(), 409).await;
            assert!(said.contains("so the resume was not asked"), "{said}");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_run_the_holder_does_not_know_is_not_found() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            ready(holder);
            runs_allowed(holder, 2);
            let unknown = RunId::new(REPO, 999, 1).unwrap();
            let path = format!("/api/factory/runs/{unknown}/resume");
            let said = not_asked(holder, &path, 404).await;
            assert!(said.contains(&unknown.to_string()), "{said}");
            let held = holder.store.lock().unwrap().resume_ask(&unknown).unwrap();
            assert!(held.is_none());
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_vims_run_is_refused() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            stuck_events(holder, &run_id(), 3, "vims", "gate-retries-used-up");
            the_issue(holder, &["factory:stuck"], &[]);
            the_session(holder, None, Some("conversation-1"));
            refused(holder, "Vims").await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_session_settled_over_seven_days_or_without_a_conversation_is_refused() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            ready(holder);
            the_session(holder, Some(1), Some("conversation-1"));
            refused(holder, "seven days").await;
            the_session(holder, None, None);
            refused(holder, "conversation").await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_build_session_not_marked_with_the_stuck_run_is_refused() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            ready(holder);
            for run in [None, Some(RunId::new(REPO, ISSUE + 1, 1).unwrap())] {
                let unmarked = Session {
                    run,
                    ..a_session(None, Some("conversation-1"))
                };
                stored(holder, unmarked, false);
                refused(holder, "not marked").await;
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_replacement_a_lost_reply_left_behind_is_run_ns_build_session() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            ready(holder);
            handed_over(holder, a_replacement(None, Some("conversation-1")));
            let (status, answer) = holder.post(&resume_path(), None).await;
            assert_eq!(status, 200, "{answer}");
            let ask = ask_of(holder).expect("the ask is written");
            assert_eq!(ask.session, session_id(), "the ask names run N's session");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_replacement_is_held_to_the_conversation_and_the_window() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            ready(holder);
            handed_over(holder, a_replacement(Some(1), Some("conversation-1")));
            refused(holder, "seven days").await;
            stored(holder, a_replacement(None, None), false);
            refused(holder, "conversation").await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_session_that_is_not_the_replacement_of_the_next_attempt_does_not_stand_in() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            ready(holder);
            let replacement = a_replacement(None, Some("conversation-1"));
            for other in [
                Session {
                    run: Some(RunId::new(REPO, ISSUE, 3).unwrap()),
                    ..replacement.clone()
                },
                Session {
                    resumed_from: None,
                    ..replacement.clone()
                },
            ] {
                handed_over(holder, other);
                refused(holder, "no longer stored").await;
            }
            handed_over(holder, replacement.clone());
            stored(holder, replacement, true);
            refused(holder, "no longer stored").await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_run_with_no_session_stored_is_refused() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            stuck_events(holder, &run_id(), 3, "machine-0", "gate-retries-used-up");
            the_issue(holder, &["factory:stuck"], &[]);
            refused(holder, "session").await;
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_paused_machine_is_refused_and_one_over_its_session_load_and_disk_limits_is_asked()
         {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            ready(holder);
            runs_allowed(holder, 2);
            let me = holder.me;
            configure(holder, |settings| {
                settings.paused.insert(me);
            });
            refused(holder, "paused").await;
            assert_eq!(free_slots(holder, 2), 2, "a refusal takes no slot");
            configure(holder, |settings| {
                settings.paused.remove(&me);
                settings.limits.insert(
                    me,
                    Limits {
                        max_sessions: 1,
                        max_load_per_core: 1.0,
                        min_free_disk: foundry_proto::units::Bytes(10 * 1024 * 1024 * 1024),
                    },
                );
            });
            {
                let mut store = holder.store.lock().unwrap();
                let version = store.own_next_version().unwrap();
                let record = AnyRecord::MachineSample(Record {
                    owner: me,
                    version,
                    deleted: false,
                    body: MachineSample {
                        sessions: 1,
                        load_per_core: 1.5,
                        free_data_volume: foundry_proto::units::Bytes(5 * 1024 * 1024 * 1024),
                        ..MachineSample::fixture()
                    },
                });
                store.apply(&record, me).unwrap();
            }
            let (status, answer) = holder.post(&resume_path(), None).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["asked"], json!(true), "{answer}");
            let ask = ask_of(holder).expect("the ask is written");
            assert_eq!(ask.state, ResumeState::Starting);
            assert_eq!(free_slots(holder, 2), 1, "the ask holds one slot");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_machine_paused_by_max_sessions_0_is_refused_and_takes_no_slot() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            ready(holder);
            runs_allowed(holder, 2);
            let me = holder.me;
            configure(holder, |settings| {
                settings.limits.insert(
                    me,
                    Limits {
                        max_sessions: 0,
                        max_load_per_core: Limits::NO_MAX_LOAD_PER_CORE,
                        min_free_disk: Limits::NO_MIN_FREE_DISK,
                    },
                );
            });
            {
                let mut store = holder.store.lock().unwrap();
                let version = store.own_next_version().unwrap();
                let record = AnyRecord::MachineSample(Record {
                    owner: me,
                    version,
                    deleted: false,
                    body: MachineSample::fixture(),
                });
                store.apply(&record, me).unwrap();
            }
            refused(holder, "paused").await;
            assert_eq!(free_slots(holder, 2), 2, "a refusal takes no slot");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_offline_machine_is_refused_and_takes_no_slot() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            stuck_events(holder, &run_id(), 3, "machine-0", "gate-retries-used-up");
            the_issue(holder, &["factory:stuck"], &[]);
            runs_allowed(holder, 2);
            let other = MachineId::random();
            configure(holder, |settings| {
                settings.machines.push(foundry_proto::settings::Machine {
                    id: other,
                    name: "machine-away".into(),
                    address: "100.64.0.9".into(),
                    key: Default::default(),
                });
            });
            {
                let mut store = holder.store.lock().unwrap();
                let record = AnyRecord::Session(Record {
                    owner: other,
                    version: 1,
                    deleted: false,
                    body: a_session(None, Some("conversation-1")),
                });
                store.apply(&record, other).unwrap();
            }
            refused(holder, "machine-away: offline").await;
            assert_eq!(free_slots(holder, 2), 2, "a refusal takes no slot");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_fleet_with_a_machine_below_the_resume_protocol_is_refused() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            ready(holder);
            let other = MachineId::random();
            configure(holder, |settings| {
                settings.machines.push(foundry_proto::settings::Machine {
                    id: other,
                    name: "machine-unlinked".into(),
                    address: "100.64.0.9".into(),
                    key: Default::default(),
                });
            });
            refused(holder, "not known").await;
            holder
                .store
                .lock()
                .unwrap()
                .note_factory_link(other, FACTORY_RESUME_SINCE - 1)
                .unwrap();
            refused(holder, "below").await;
            holder
                .store
                .lock()
                .unwrap()
                .note_factory_link(other, FACTORY_RESUME_SINCE)
                .unwrap();
            let (status, answer) = holder.post(&resume_path(), None).await;
            assert_eq!(status, 200, "{answer}");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_run_with_used_comments_waits_for_every_machine_to_keep_them() {
            use crate::factory::resume_asks::{New, ResumeAsks};
            use foundry_proto::factory::ResumeAsker;
            use foundry_proto::messages::RESUME_COMMENTS_SINCE;
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            ready(holder);
            let other = MachineId::random();
            configure(holder, |settings| {
                settings.machines.push(foundry_proto::settings::Machine {
                    id: other,
                    name: "machine-behind".into(),
                    address: "100.64.0.9".into(),
                    key: Default::default(),
                });
            });
            let speaks = |protocol| {
                holder
                    .store
                    .lock()
                    .unwrap()
                    .note_factory_link(other, protocol)
                    .unwrap();
            };
            speaks(FACTORY_RESUME_SINCE);
            let asks = ResumeAsks::new(holder.store.clone(), holder.me, 1, Arc::new(str::to_owned));
            let refusal = asks.refusal(
                New {
                    run: run_id(),
                    session: SessionId::random(),
                    asked_by: ResumeAsker::Comment {
                        id: 991,
                        login: "tom".into(),
                    },
                    message: None,
                },
                "no",
            );
            asks.refuse(&refusal).unwrap();
            let before = asks.read(&run_id()).unwrap();
            let (status, answer) = holder.post(&resume_path(), None).await;
            assert_eq!(status, 409, "{answer}");
            assert!(error_of(&answer).contains("below"), "{answer}");
            assert_eq!(asks.read(&run_id()).unwrap(), before);
            speaks(RESUME_COMMENTS_SINCE);
            let (status, answer) = holder.post(&resume_path(), None).await;
            assert_eq!(status, 200, "{answer}");
            let held = asks.read(&run_id()).unwrap().unwrap().record;
            assert_eq!(held.used, [991]);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_full_fleet_is_refused_and_takes_no_slot() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            ready(holder);
            runs_allowed(holder, 1);
            let book = holder.leases.book();
            assert!(book.take_run(book.ticket(project_id()), 1));
            refused(holder, "run slot").await;
            refused(holder, "try again").await;
            assert_eq!(free_slots(holder, 1), 0);
            book.give_run(book.ticket(project_id()));
            assert_eq!(free_slots(holder, 1), 1);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_ask_already_starting_is_refused_and_takes_no_second_slot() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            ready(holder);
            runs_allowed(holder, 2);
            let (status, answer) = holder.post(&resume_path(), None).await;
            assert_eq!(status, 200, "{answer}");
            let (status, answer) = holder.post(&resume_path(), None).await;
            assert_eq!(status, 409, "{answer}");
            assert!(error_of(&answer).contains("already"), "{answer}");
            assert_eq!(free_slots(holder, 2), 1);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_ask_that_cannot_be_written_gives_its_slot_back() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            ready(holder);
            runs_allowed(holder, 2);
            let newer = ResumeAsk {
                run: run_id(),
                generation: 9,
                session: session_id(),
                asked_by: ResumeAsker::Card { machine: holder.me },
                message: None,
                state: ResumeState::Failed {
                    cause: ResumeFailure::Gone,
                    reason: Some("the session is gone".into()),
                },
                used: Vec::new(),
                public_reason: false,
            };
            holder
                .store
                .lock()
                .unwrap()
                .write_own_factory(holder.me, FactoryBody::ResumeAsk(newer))
                .unwrap();
            let (status, answer) = holder.post(&resume_path(), None).await;
            assert_eq!(status, 409, "{answer}");
            assert!(error_of(&answer).contains("lease"), "{answer}");
            assert_eq!(free_slots(holder, 2), 2, "the slot is given back");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_message_too_long_or_with_a_nul_is_refused_and_one_at_the_limit_is_asked() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            ready(holder);
            runs_allowed(holder, 2);
            for message in ["x".repeat(BODY_LIMIT + 1), "one\0two".to_owned()] {
                let (status, answer) = holder
                    .post(&resume_path(), Some(json!({ "message": message })))
                    .await;
                assert_eq!(status, 422, "{answer}");
                assert!(
                    error_of(&answer).contains("a message's body is at most"),
                    "{answer}"
                );
                assert_eq!(ask_of(holder), None);
                assert_eq!(free_slots(holder, 2), 2);
            }
            let full = "x".repeat(BODY_LIMIT);
            let (status, answer) = holder
                .post(&resume_path(), Some(json!({ "message": full })))
                .await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(ask_of(holder).unwrap().message, Some(full));
        }

        fn edited_by_app(machine: &Served, slug: &str) {
            let mut history = approval_history(
                APPROVED,
                "softfac-owner",
                &[("2026-12-02T00:00:00Z", "somebody")],
            );
            let app = Some(Actor {
                typename: Some("Bot".into()),
                login: slug.into(),
            });
            history.editor = app.clone();
            history.user_content_edits.nodes[0].editor = app;
            machine.hub.put_issue(
                REPO,
                ISSUE,
                FakeIssue {
                    title: "Resume me".into(),
                    labels: ["factory:stuck".to_owned()].into(),
                    history,
                    ..FakeIssue::default()
                },
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_edit_by_the_projects_own_app_is_no_change_of_text_and_another_apps_is() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            ready(holder);
            edited_by_app(holder, "another-app");
            refused(holder, "changed since it was approved").await;
            edited_by_app(holder, "softfac-app");
            let (status, answer) = holder.post(&resume_path(), None).await;
            assert_eq!(status, 200, "{answer}");
            assert!(ask_of(holder).is_some());
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_edit_by_an_app_the_director_s_record_names_is_no_change_of_text() {
            use foundry_proto::factory::{DirectorState, DirectorStop};

            for (accepted, editor, status) in [
                (false, "another-app", 409),
                (true, "another-app", 200),
                (true, "third-app", 409),
            ] {
                let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
                let holder = &fleet[0];
                held(holder, 3);
                let answered = RunId::new(REPO, ISSUE, 7).unwrap();
                holder
                    .ledger(3)
                    .director_records()
                    .write(crate::factory::director_records::New {
                        run: answered.clone(),
                        stop: DirectorStop::NeedsInfo {
                            mode: foundry_proto::settings::NeedsInfoMode::Draft,
                        },
                        title: "Resume me",
                        body: "",
                        approved_at: APPROVED,
                        approved_by: "softfac-owner",
                        apps: &["another-app[bot]".into()],
                        state: DirectorState::Waiting,
                        reason: None,
                    })
                    .unwrap();
                stuck_events_with(
                    holder,
                    &run_id(),
                    3,
                    "machine-0",
                    "gate-retries-used-up",
                    accepted.then_some(&answered),
                );
                the_issue(holder, &["factory:stuck"], &[]);
                the_session(holder, None, Some("conversation-1"));
                edited_by_app(holder, editor);
                let (got, answer) = holder.post(&resume_path(), None).await;
                assert_eq!(got, status, "{accepted} {editor}: {answer}");
                assert_eq!(
                    status == 409,
                    answer.to_string().contains("changed since it was approved"),
                    "{answer}"
                );
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_resume_sent_to_a_machine_that_is_not_the_holder_is_asked_by_the_holder() {
            let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
            let (holder, other) = (&fleet[0], &fleet[1]);
            ready(holder);
            for (machine, peer) in [(holder, other.me), (other, holder.me)] {
                machine
                    .store
                    .lock()
                    .unwrap()
                    .note_factory_link(peer, FACTORY_RESUME_SINCE)
                    .unwrap();
            }
            holder.write_status(holding(3, 4));
            until(|| other.statuses().len() == 1).await;

            let (status, answer) = other
                .post(
                    &resume_path(),
                    Some(json!({ "message": "try the other way" })),
                )
                .await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["asked"], json!(true), "{answer}");
            let ask = ask_of(holder).expect("the holder has the ask");
            assert_eq!(ask.message.as_deref(), Some("try the other way"));
            assert_eq!(ask.asked_by, ResumeAsker::Card { machine: holder.me });
            assert_eq!(other.hub.calls(), [], "only the holder calls GitHub");
            let own = other
                .store
                .lock()
                .unwrap()
                .factory_since(other.me, 0, usize::MAX)
                .unwrap();
            assert_eq!(own, [], "nothing is written on the sender");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_resume_already_carried_or_with_no_holder_is_refused() {
            let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
            let (first, second) = (&fleet[0], &fleet[1]);
            let (status, answer) = second.post(&resume_path(), None).await;
            assert_eq!(status, 409, "{answer}");
            assert!(
                error_of(&answer).contains("no machine is known to hold the lease"),
                "{answer}"
            );
            ready(second);
            second.write_status(holding(3, 4));
            until(|| first.statuses().len() == 1).await;
            let (status, body) = first
                .send("POST", &resume_path(), None, &[(CARRIED, "1")])
                .await;
            assert_eq!(status, 409, "{body}");
            assert!(body.contains("lease"), "{body}");
            assert_eq!(first.hub.calls(), []);
            assert_eq!(second.hub.calls(), [], "the carried ask went no further");
            assert_eq!(ask_of(first), None);
            assert_eq!(ask_of(second), None);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_session_on_an_offline_machine_is_refused_by_name_and_takes_no_slot() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            stuck_events(holder, &run_id(), 3, "machine-away", "gate-retries-used-up");
            the_issue(holder, &["factory:stuck"], &[]);
            runs_allowed(holder, 2);
            let away = MachineId::random();
            configure(holder, |settings| {
                settings.machines.push(Machine {
                    id: away,
                    name: "machine-away".into(),
                    address: "100.64.0.9".into(),
                    key: Hex::default(),
                });
            });
            let put = |record: AnyRecord| {
                holder.store.lock().unwrap().apply(&record, away).unwrap();
            };
            holder
                .store
                .lock()
                .unwrap()
                .note_factory_link(away, FACTORY_RESUME_SINCE)
                .unwrap();
            put(AnyRecord::Session(Record {
                owner: away,
                version: 1,
                deleted: false,
                body: a_session(None, Some("conversation-1")),
            }));
            refused(holder, "machine-away: offline").await;
            assert_eq!(free_slots(holder, 2), 2);
            put(AnyRecord::MachineSample(Record {
                owner: away,
                version: 2,
                deleted: false,
                body: MachineSample::fixture(),
            }));
            refused(holder, "machine-away: offline").await;
            assert_eq!(free_slots(holder, 2), 2);
        }
    }

    mod merge_from_the_board {
        use super::*;
        use crate::factory::github::fake::Op;
        use crate::factory::github::{FakePull, Retried, TrackerError};

        const HEAD: &str = "89abcdef0123456789abcdef0123456789abcdef";
        const MOVED: &str = "0123456789abcdef0123456789abcdef01234567";
        const PR: u64 = 12;

        fn merge_path() -> String {
            format!("/api/factory/runs/{}/merge", run_id())
        }

        fn write(machine: &Served, generation: u64, event: Event, cause: Cause) {
            machine
                .ledger(generation)
                .write(&run_id(), &event, &cause)
                .unwrap();
        }

        fn passed(machine: &Served, generation: u64, sha: &str) {
            write(
                machine,
                generation,
                Event::StepChanged {
                    step: format!("gate-passed {sha} 1"),
                },
                Cause::new(CauseStep::Gate, "gate-passed").attempt(1),
            );
        }

        fn pr_opened(machine: &Served, generation: u64) {
            write(
                machine,
                generation,
                Event::PrOpened {
                    pr: PR,
                    url: format!("https://github.com/{REPO}/pull/{PR}"),
                },
                Cause::new(CauseStep::Pass, "pr-opened"),
            );
        }

        fn made_ready(machine: &Served, generation: u64) {
            write(
                machine,
                generation,
                Event::StateChanged {
                    from: State::Building,
                    to: State::PrOpen,
                },
                Cause::new(CauseStep::Pass, "gate-passed"),
            );
        }

        fn ready_run(machine: &Served, generation: u64, pass: Option<&str>) {
            building_run(machine, generation);
            if let Some(sha) = pass {
                passed(machine, generation, sha);
            }
            pr_opened(machine, generation);
            made_ready(machine, generation);
        }

        fn held(machine: &Served, generation: u64) {
            machine.hold(
                LeaseState::Held { generation },
                Arc::new(AlwaysHeld(generation)),
            );
        }

        fn pull_at(machine: &Served, sha: &str) {
            machine
                .hub
                .put_pull(REPO, FakePull::new(PR, "fac/8-1", sha));
        }

        fn lines(machine: &Served) -> usize {
            machine
                .store
                .lock()
                .unwrap()
                .run_events(&run_id())
                .unwrap()
                .len()
        }

        fn merged(machine: &Served) -> bool {
            machine
                .hub
                .pull_request(REPO, PR)
                .unwrap()
                .is_some_and(|pull| pull.merged)
        }

        fn error_of(answer: &Value) -> String {
            answer["error"].as_str().unwrap_or_default().to_owned()
        }

        struct Refusing {
            hub: Arc<FakeGitHub>,
            error: fn() -> TrackerError,
        }

        impl Refusing {
            fn hub(&self) -> &FakeGitHub {
                &self.hub
            }
        }

        impl Tracker for Refusing {
            crate::factory::github::forward_tracker!(hub => label_writes, snapshot, list_issues, issue, issue_labels, approval, claimed_approval, text_check, text_edited_since, merged_hold, open_blockers, text_blockers, activity_since, pr_feedback, pull_request, pull_request_text, pull_request_summary, open_pull_requests_on_head, branch_merged, open_pull_requests_closing, checks, pull_request_files, pull_request_change, actions_checks, branch_rules, ruleset, pull_to_merge, pull_head, workflow_run, review_state, instructor_wrote, squash_message, squash_merge, default_branch, branch_tip, file_at, set_state, set_issue_label, assign, unassign, issue_comments, typed_comments, instructor_comments, create_issue_comment, create_pr_comment, edit_issue_comment, label_names, create_label, ensure_labels, mark_pr_ready, mark_pr_draft, put_file, open_pull_request, create_queue_ref, delete_queue_ref, merge_into_queue_ref, commit_tree, set_pull_label, commit_shape, tree_links, compare_commits, has_pull_label, queue_refs, ref_checks, cancel_pull_runs, rerun_cancelled_pull_runs, cancel_queue_runs);

            fn retry_stuck(
                &self,
                repo: &str,
                issue: u64,
                approved_at: &str,
            ) -> Result<Retried, TrackerError> {
                Tracker::retry_stuck(self.hub(), repo, issue, approved_at)
            }

            fn merge_pull_request(
                &self,
                _: &str,
                _: u64,
                _: &str,
                _: &mut dyn FnMut() -> bool,
            ) -> Result<bool, TrackerError> {
                Err((self.error)())
            }
        }

        fn refusing(machine: &Served, error: fn() -> TrackerError) {
            let tracker: Arc<dyn Tracker> = Arc::new(Refusing {
                hub: machine.hub.clone(),
                error,
            });
            *machine.tracker.lock().unwrap() = Some(tracker);
        }

        fn finished(machine: &Served, generation: u64) {
            write(
                machine,
                generation,
                Event::Finished {
                    outcome: crate::factory::ledger::events::Outcome::PrOpen,
                    total_ms: 0,
                    gate_attempts: 0,
                    review_cycles: None,
                    pr_url: None,
                    pr_end: None,
                },
                Cause::new(CauseStep::Pass, "stopped"),
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_merge_on_the_holder_squash_merges_at_the_passed_commit_and_writes_no_record() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            ready_run(holder, 3, Some(HEAD));
            pull_at(holder, HEAD);
            let before = lines(holder);

            let (status, answer) = holder.post(&merge_path(), None).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["merged"], json!(true), "{answer}");
            assert_eq!(
                holder.hub.writes(),
                [(Op::MergePullRequest, format!("{PR} {HEAD}"))]
            );
            assert!(merged(holder));
            assert_eq!(lines(holder), before, "the merge writes no ledger record");
            assert_eq!(
                *holder.asked.lock().unwrap(),
                [(REPO.to_owned(), vec!["softfac-bot".to_owned()])],
                "GitHub is asked with the project's logins, as a pass is"
            );
            assert_eq!(
                *holder.pooled.lock().unwrap(),
                [true],
                "the credential is looked up off the async workers"
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_merge_of_a_run_not_at_pr_open_is_refused_without_calling_github() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            pull_at(holder, HEAD);
            let (status, answer) = holder.post(&merge_path(), None).await;
            assert_eq!(status, 409, "no ledger: {answer}");
            assert_eq!(error_of(&answer), "this run is not ready for merge");
            building_run(holder, 3);
            passed(holder, 3, HEAD);
            pr_opened(holder, 3);
            let (status, answer) = holder.post(&merge_path(), None).await;
            assert_eq!(status, 409, "{answer}");
            assert_eq!(error_of(&answer), "this run is not ready for merge");
            assert_eq!(holder.hub.calls(), [], "GitHub is not called");
            assert!(holder.asked.lock().unwrap().is_empty());
            assert!(!merged(holder));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_merge_of_a_finished_run_left_at_pr_open_is_refused_without_calling_github() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            ready_run(holder, 3, Some(HEAD));
            finished(holder, 3);
            pull_at(holder, HEAD);
            let (status, answer) = holder.post(&merge_path(), None).await;
            assert_eq!(status, 409, "{answer}");
            assert_eq!(error_of(&answer), "this run is not ready for merge");
            assert_eq!(holder.hub.calls(), [], "GitHub is not called");
            assert!(holder.asked.lock().unwrap().is_empty());
            assert!(!merged(holder));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_merge_whose_github_error_holds_the_token_answers_with_it_hidden() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            ready_run(holder, 3, Some(HEAD));
            refusing(holder, || TrackerError::Other {
                kind: crate::factory::github::OtherKind::Failed,
                message: format!("gh pr merge refused for credential {TOKEN}"),
            });
            let (status, body) = holder.send("POST", &merge_path(), None, &[]).await;
            assert_eq!(status, 502, "{body}");
            assert!(!body.contains(TOKEN), "{body}");
            assert!(
                body.contains("gh pr merge refused for credential ***"),
                "{body}"
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_merge_refused_for_its_credential_is_409_and_one_with_no_answer_is_504() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            ready_run(holder, 3, Some(HEAD));
            refusing(holder, || TrackerError::Auth {
                command: "gh pr merge".into(),
                stderr: "HTTP 401: Bad credentials".into(),
            });
            let (status, answer) = holder.post(&merge_path(), None).await;
            assert_eq!(status, 409, "{answer}");
            assert!(error_of(&answer).contains("Bad credentials"), "{answer}");
            refusing(holder, || TrackerError::Other {
                kind: crate::factory::github::OtherKind::NoAnswer,
                message: "gh got no answer".into(),
            });
            let (status, answer) = holder.post(&merge_path(), None).await;
            assert_eq!(status, 504, "{answer}");
            assert_eq!(error_of(&answer), "gh got no answer");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_merge_on_a_holder_with_no_github_credential_is_refused() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            ready_run(holder, 3, Some(HEAD));
            pull_at(holder, HEAD);
            *holder.tracker.lock().unwrap() = None;
            let (status, answer) = holder.post(&merge_path(), None).await;
            assert_eq!(status, 409, "{answer}");
            assert_eq!(
                error_of(&answer),
                format!(
                    "this machine holds no GitHub credential for {REPO}, so the merge was not made"
                )
            );
            assert_eq!(holder.hub.calls(), [], "GitHub is not called");
            assert!(!merged(holder));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_merge_of_a_run_with_no_pass_is_refused_without_calling_github() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            ready_run(holder, 3, None);
            pull_at(holder, HEAD);
            let (status, answer) = holder.post(&merge_path(), None).await;
            assert_eq!(status, 409, "{answer}");
            assert_eq!(
                error_of(&answer),
                "the gate has not passed on this pull request's head"
            );
            assert_eq!(holder.hub.calls(), [], "GitHub is not called");
            assert!(!merged(holder));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_merge_of_a_pull_request_already_merged_is_success() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            ready_run(holder, 3, Some(HEAD));
            pull_at(holder, HEAD);
            holder
                .hub
                .merge_pull_request(REPO, PR, HEAD, &mut || true)
                .unwrap();
            let (status, answer) = holder.post(&merge_path(), None).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["merged"], json!(true), "{answer}");
            assert!(merged(holder));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_merge_whose_head_moved_is_refused_by_github_and_can_be_sent_again() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            ready_run(holder, 3, Some(HEAD));
            pull_at(holder, MOVED);
            for _ in 0..2 {
                let (status, answer) = holder.post(&merge_path(), None).await;
                assert_eq!(status, 502, "{answer}");
                assert!(
                    error_of(&answer).contains("Head branch was modified"),
                    "{answer}"
                );
                assert!(!error_of(&answer).contains(TOKEN), "{answer}");
            }
            assert!(!merged(holder));
            assert_eq!(
                holder.hub.writes(),
                [
                    (Op::MergePullRequest, format!("{PR} {HEAD}")),
                    (Op::MergePullRequest, format!("{PR} {HEAD}")),
                ],
                "pinned to the passed commit, never the moved head"
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_merge_sent_to_a_machine_that_is_not_the_holder_is_made_by_the_holder() {
            let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
            let (holder, other) = (&fleet[0], &fleet[1]);
            held(holder, 3);
            holder.write_status(holding(3, 4));
            ready_run(holder, 3, Some(HEAD));
            pull_at(holder, HEAD);
            pull_at(other, HEAD);
            until(|| other.statuses().len() == 1).await;

            let (status, answer) = other.post(&merge_path(), None).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["merged"], json!(true), "{answer}");
            assert_eq!(
                holder.hub.writes(),
                [(Op::MergePullRequest, format!("{PR} {HEAD}"))]
            );
            assert_eq!(other.hub.calls(), [], "only the holder calls GitHub");
        }

        mod while_the_queue_is_on {
            use super::*;
            use foundry_proto::factory::Follows;
            use foundry_proto::factory::MergeQueue;
            use foundry_proto::settings::{KeptFactory, SettingKey, Stamp, StampKey};

            const THROUGH_THE_QUEUE: &str = "This project merges through its queue.";

            fn queued(machine: &Served, mode: MergeQueue) {
                queued_in(&machine.store, project_id(), mode);
            }

            fn changed_in(
                store: &Mutex<Store>,
                project: ProjectId,
                change: impl FnOnce(&mut ProjectFactory),
            ) {
                let mut store = store.lock().unwrap();
                let mut settings = store.settings().unwrap();
                settings.seq += 1;
                change(settings.project_factory.get_mut(&project).unwrap());
                assert!(store.apply_settings(settings).unwrap());
            }

            fn queued_in(store: &Mutex<Store>, project: ProjectId, mode: MergeQueue) {
                changed_in(store, project, |factory| factory.merge_queue = mode);
            }

            fn chosen_by(store: &Mutex<Store>, by: MachineId, mode: MergeQueue) {
                let mut store = store.lock().unwrap();
                let mut settings = store.settings().unwrap();
                settings.seq += 1;
                let at = Stamp {
                    seq: settings.seq,
                    by,
                };
                let key = SettingKey::ProjectQueue(project_id());
                settings.stamps.insert(StampKey::Setting(key), at);
                let factory = settings.project_factory.get_mut(&project_id());
                factory.unwrap().merge_queue = mode;
                assert!(store.apply_settings(settings).unwrap());
            }

            fn off() -> Option<ProjectFactory> {
                on().map(|factory| ProjectFactory {
                    on: false,
                    ..factory
                })
            }

            async fn two_projects_on_one_repo(
                first: Option<ProjectFactory>,
                second: Option<ProjectFactory>,
            ) -> Vec<Served> {
                let repo = format!("https://github.com/{REPO}");
                fleet_of(
                    1,
                    &[
                        (other_project(), &repo, first),
                        (project_id(), &repo, second),
                    ],
                )
                .await
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn the_holder_refuses_the_merge_and_sends_nothing_to_github() {
                for mode in [MergeQueue::Press, MergeQueue::Auto] {
                    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
                    let holder = &fleet[0];
                    held(holder, 3);
                    ready_run(holder, 3, Some(HEAD));
                    pull_at(holder, HEAD);
                    queued(holder, mode);
                    let (status, answer) = holder.post(&merge_path(), None).await;
                    assert_eq!(status, 409, "{answer}");
                    assert_eq!(error_of(&answer), THROUGH_THE_QUEUE);
                    let (status, body) = holder
                        .send("POST", &merge_path(), None, &[(CARRIED, "1")])
                        .await;
                    assert_eq!(status, 409, "{body}");
                    assert!(body.contains(THROUGH_THE_QUEUE), "{body}");
                    assert_eq!(holder.hub.calls(), []);
                    assert!(!merged(holder));

                    queued(holder, MergeQueue::Off);
                    let (status, answer) = holder.post(&merge_path(), None).await;
                    assert_eq!(status, 200, "{answer}");
                }
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn a_merge_carried_from_a_machine_that_sees_no_queue_is_refused_at_the_holder() {
                let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
                let (holder, other) = (&fleet[0], &fleet[1]);
                held(holder, 3);
                holder.write_status(holding(3, 4));
                ready_run(holder, 3, Some(HEAD));
                pull_at(holder, HEAD);
                until(|| other.statuses().len() == 1).await;
                let (store, by) = (holder.store.clone(), holder.me);
                *holder.arrives.lock().unwrap() = Some(Box::new(move || {
                    chosen_by(&store, by, MergeQueue::Auto);
                }));
                assert!(factory_of(other).unwrap().merge_queue.is_off());

                let (status, answer) = other.post(&merge_path(), None).await;
                assert_eq!(status, 409, "{answer}");
                assert_eq!(error_of(&answer), THROUGH_THE_QUEUE);
                assert_eq!(
                    holder.heard.lock().unwrap().clone(),
                    [(merge_path(), true, None)]
                );
                assert_eq!(holder.hub.calls(), []);
                assert_eq!(other.hub.calls(), []);
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn a_machine_that_holds_no_lease_refuses_it_too() {
                let fleet = fleet(1, "https://github.com/RawPHP/SoftFac.git", on()).await;
                let alone = &fleet[0];
                queued(alone, MergeQueue::Press);
                let (status, answer) = alone.post(&merge_path(), None).await;
                assert_eq!(status, 409, "{answer}");
                assert_eq!(error_of(&answer), THROUGH_THE_QUEUE);
                assert_eq!(alone.hub.calls(), []);
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn the_holder_reads_the_queue_of_the_project_it_holds_and_of_no_other_on_the_repo()
             {
                for other in [off(), on()] {
                    let fleet = two_projects_on_one_repo(other, on()).await;
                    let holder = &fleet[0];
                    held(holder, 3);
                    ready_run(holder, 3, Some(HEAD));
                    pull_at(holder, HEAD);

                    queued(holder, MergeQueue::Press);
                    let (status, answer) = holder.post(&merge_path(), None).await;
                    assert_eq!(status, 409, "{answer}");
                    assert_eq!(error_of(&answer), THROUGH_THE_QUEUE);
                    assert_eq!(holder.hub.calls(), []);

                    queued(holder, MergeQueue::Off);
                    queued_in(&holder.store, other_project(), MergeQueue::Press);
                    let (status, answer) = holder.post(&merge_path(), None).await;
                    assert_eq!(status, 200, "{answer}");
                    assert!(merged(holder));
                }
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn with_no_lease_here_the_project_whose_factory_is_on_says_whether_there_is_a_queue()
             {
                for (first, second, asked, refused) in [
                    (off(), on(), other_project(), false),
                    (off(), on(), project_id(), true),
                    (off(), off(), other_project(), true),
                    (off(), off(), project_id(), true),
                ] {
                    let fleet = two_projects_on_one_repo(first, second).await;
                    let alone = &fleet[0];
                    queued_in(&alone.store, asked, MergeQueue::Auto);
                    let (_, answer) = alone.post(&merge_path(), None).await;
                    assert_eq!(
                        error_of(&answer) == THROUGH_THE_QUEUE,
                        refused,
                        "{asked}: {answer}"
                    );
                    assert_eq!(alone.hub.calls(), []);
                }
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn with_no_lease_here_a_project_run_by_its_host_switch_says_whether_there_is_a_queue()
             {
                for (asked, refused) in [(other_project(), false), (project_id(), true)] {
                    let fleet = two_projects_on_one_repo(off(), off()).await;
                    let alone = &fleet[0];
                    {
                        let mut store = alone.store.lock().unwrap();
                        let mut settings = store.settings().unwrap();
                        settings.seq += 1;
                        settings.project_host.insert(
                            project_id(),
                            foundry_proto::factory::ProjectHost {
                                on: true,
                                paused: false,
                                login: "softfac-bot".into(),
                                options: foundry_proto::factory::HostOptions::Vims(
                                    foundry_proto::factory::VimsOptions {
                                        template: "portal".into(),
                                        gate_template: "gate".into(),
                                    },
                                ),
                            },
                        );
                        assert!(store.apply_settings(settings).unwrap());
                    }
                    queued_in(&alone.store, asked, MergeQueue::Auto);
                    let (_, answer) = alone.post(&merge_path(), None).await;
                    assert_eq!(
                        error_of(&answer) == THROUGH_THE_QUEUE,
                        refused,
                        "{asked}: {answer}"
                    );
                    assert_eq!(alone.hub.calls(), []);
                }
            }

            #[derive(PartialEq)]
            enum At {
                ConfigRead,
                Merge,
                UnsentMerge,
            }

            struct Meanwhile {
                hub: Arc<FakeGitHub>,
                at: At,
                happens: Box<dyn Fn() + Send + Sync>,
            }

            fn while_at(machine: &Served, at: At, happens: impl Fn() + Send + Sync + 'static) {
                *machine.tracker.lock().unwrap() = Some(Arc::new(Meanwhile {
                    hub: machine.hub.clone(),
                    at,
                    happens: Box::new(happens),
                }));
            }

            fn meanwhile(machine: &Served, happens: impl Fn() + Send + Sync + 'static) {
                while_at(machine, At::Merge, happens);
            }

            impl Meanwhile {
                fn hub(&self) -> &FakeGitHub {
                    &self.hub
                }
            }

            impl Tracker for Meanwhile {
                crate::factory::github::forward_tracker!(hub => label_writes, snapshot, list_issues, issue, issue_labels, approval, claimed_approval, text_check, text_edited_since, open_blockers, text_blockers, activity_since, pr_feedback, pull_request, pull_request_text, pull_request_summary, open_pull_requests_on_head, branch_merged, open_pull_requests_closing, checks, pull_request_files, pull_request_change, actions_checks, branch_rules, ruleset, pull_to_merge, pull_head, workflow_run, review_state, instructor_wrote, squash_message, squash_merge, branch_tip, file_at, set_state, set_issue_label, assign, unassign, issue_comments, typed_comments, instructor_comments, create_issue_comment, create_pr_comment, edit_issue_comment, label_names, create_label, ensure_labels, mark_pr_ready, mark_pr_draft, put_file, open_pull_request, merged_hold, create_queue_ref, delete_queue_ref, merge_into_queue_ref, commit_tree, set_pull_label, commit_shape, tree_links, compare_commits, has_pull_label, queue_refs, ref_checks, cancel_pull_runs, rerun_cancelled_pull_runs, cancel_queue_runs);

                fn retry_stuck(
                    &self,
                    repo: &str,
                    issue: u64,
                    approved_at: &str,
                ) -> Result<Retried, TrackerError> {
                    Tracker::retry_stuck(self.hub(), repo, issue, approved_at)
                }

                fn default_branch(&self, repo: &str) -> Result<String, TrackerError> {
                    if self.at == At::ConfigRead {
                        (self.happens)();
                    }
                    Tracker::default_branch(self.hub(), repo)
                }

                fn merge_pull_request(
                    &self,
                    repo: &str,
                    pull: u64,
                    sha: &str,
                    may_send: &mut dyn FnMut() -> bool,
                ) -> Result<bool, TrackerError> {
                    (self.happens)();
                    if self.at == At::UnsentMerge {
                        return Ok(false);
                    }
                    Tracker::merge_pull_request(self.hub(), repo, pull, sha, may_send)
                }
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn a_merge_the_tracker_did_not_send_is_never_answered_as_merged() {
                let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
                let holder = &fleet[0];
                held(holder, 3);
                ready_run(holder, 3, Some(HEAD));
                pull_at(holder, HEAD);
                while_at(holder, At::UnsentMerge, || {});
                assert!(factory_of(holder).unwrap().merge_queue.is_off());
                let (status, answer) = holder.post(&merge_path(), None).await;
                assert_eq!(status, 409, "{answer}");
                assert_ne!(answer["merged"], true, "{answer}");
                assert_eq!(holder.hub.writes(), []);
                assert!(!merged(holder));
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn a_save_keeps_and_answers_the_settings_changed_while_it_reads_github_unless_it_names_them()
             {
                for (named, merge_queue, release_manager) in [
                    (json!({}), MergeQueue::Auto, false),
                    (json!({"merge_queue": "off"}), MergeQueue::Off, false),
                    (json!({"release_manager": true}), MergeQueue::Auto, true),
                ] {
                    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
                    let alone = &fleet[0];
                    alone.hub.set_tip(REPO, "main", HEAD);
                    let config = "factory:\n  instructors: [tomkaczocha]\n  base: main\n  \
                                  provision: [cargo fetch]\n  gate:\n    - cargo test\n  \
                                  limits: { minutes: 90, gate_retries: 2 }\n  autonomy: pr\n";
                    alone.hub.put_file(REPO, ".dw/config.yml", HEAD, config);
                    let store = alone.store.clone();
                    let limited = MachineId::random();
                    while_at(alone, At::ConfigRead, move || {
                        changed_in(&store, project_id(), |factory| {
                            factory.merge_queue = MergeQueue::Auto;
                            factory.release_manager = false;
                            factory.machines = [limited].into();
                            factory.priority = Priority::High;
                        });
                    });
                    let mut body = json!({
                        "on": true, "paused": true,
                        "director": "foundry-director",
                        "logins": ["softfac-bot"],
                    });
                    for (field, value) in named.as_object().unwrap() {
                        body[field] = value.clone();
                    }
                    let (status, answer) = alone.post(&project_path(), Some(body)).await;
                    assert_eq!(status, 200, "{answer}");
                    let stored = ProjectFactory {
                        paused: true,
                        director: "foundry-director".into(),
                        merge_queue,
                        release_manager,
                        machines: [limited].into(),
                        priority: Priority::High,
                        ..on().unwrap()
                    };
                    assert_eq!(factory_of(alone).unwrap(), stored, "{named}");
                    let answered: ProjectFactory =
                        serde_json::from_value(answer["factory"].clone()).unwrap();
                    assert_eq!(answered, stored.with_legacy_login(), "{named}");
                }
            }

            #[test]
            fn a_save_keeps_exactly_the_settings_its_body_does_not_name() {
                use super::super::super::ProjectEdit;

                let parsed = |named: Value| {
                    let mut body = json!({"on": true, "paused": false});
                    for (field, value) in named.as_object().unwrap() {
                        body[field] = value.clone();
                    }
                    serde_json::from_value::<ProjectEdit>(body).unwrap()
                };
                let all = KeptFactory {
                    machines: true,
                    director: true,
                    priority: true,
                    logins: false,
                    model: true,
                    effort: true,
                    follows: Follows::ALL,
                };
                let keeps = |named: Value| parsed(named).keeps();
                assert_eq!(keeps(json!({})), all);
                for not_named in [
                    json!({"logins": ["builder"]}),
                    json!({"login": ""}),
                    json!({"login": " "}),
                    json!({"login": null}),
                ] {
                    assert_eq!(keeps(not_named.clone()), all, "{not_named}");
                }
                for (named, kept) in [
                    (
                        json!({"machines": []}),
                        KeptFactory {
                            machines: false,
                            ..all
                        },
                    ),
                    (
                        json!({"director": ""}),
                        KeptFactory {
                            director: false,
                            ..all
                        },
                    ),
                    (
                        json!({"login": "builder"}),
                        KeptFactory {
                            logins: true,
                            ..all
                        },
                    ),
                    (
                        json!({"priority": "normal"}),
                        KeptFactory {
                            priority: false,
                            ..all
                        },
                    ),
                    (
                        json!({"model": ""}),
                        KeptFactory {
                            model: false,
                            ..all
                        },
                    ),
                    (
                        json!({"effort": "low"}),
                        KeptFactory {
                            effort: false,
                            ..all
                        },
                    ),
                    (json!({"model": null, "effort": null}), all),
                    (json!({"follows": null}), all),
                    (json!({"follows": {}}), all),
                    (
                        json!({"follows": {"on": false}}),
                        KeptFactory {
                            follows: Follows {
                                on: false,
                                ..Follows::ALL
                            },
                            ..all
                        },
                    ),
                ] {
                    assert_eq!(keeps(named.clone()), kept, "{named}");
                }
                for (named, fields) in [
                    (json!({}), &[][..]),
                    (json!({"merge_queue": null, "release_manager": null}), &[]),
                    (json!({"merge_queue": "off"}), &["merge_queue"]),
                    (json!({"release_manager": false}), &["release_manager"]),
                    (
                        json!({"merge_queue": "off", "release_manager": true}),
                        &["merge_queue", "release_manager"],
                    ),
                ] {
                    assert_eq!(keeps(named.clone()), all, "{named}");
                    assert_eq!(parsed(named.clone()).queue_fields(), fields, "{named}");
                }
            }

            const CONFIG: &str = "factory:\n  instructors: [tomkaczocha]\n  base: main\n  \
                                  provision: [cargo fetch]\n  gate:\n    - cargo test\n  \
                                  limits: { minutes: 90, gate_retries: 2 }\n  autonomy: pr\n";

            fn answered(answer: &Value) -> ProjectFactory {
                serde_json::from_value(answer["factory"].clone()).unwrap()
            }

            fn changed_there(factory: &mut ProjectFactory, limited: MachineId) {
                factory.logins.push("second-bot".into());
                factory.merge_queue = MergeQueue::Auto;
                factory.release_manager = false;
                factory.machines = [limited].into();
                factory.priority = Priority::High;
            }

            fn runs_sql(
                machine: &Served,
                sql: impl Into<String>,
            ) -> impl Fn() + Send + Sync + 'static {
                let path = machine._dir.path().join("foundry.db");
                let sql = sql.into();
                move || {
                    rusqlite::Connection::open(&path)
                        .unwrap()
                        .execute_batch(&sql)
                        .unwrap();
                }
            }

            const TAKES_NO_COPY: &str = "CREATE TRIGGER takes_no_copy BEFORE UPDATE ON settings \
                                         BEGIN SELECT RAISE(IGNORE); END";

            const UNREADABLE_ONCE_SAVED: &str = "CREATE TRIGGER unreadable_once_saved AFTER UPDATE ON settings \
                 BEGIN UPDATE settings SET settings = 'unreadable'; END";

            async fn saved_through_another_machine(takes_the_copy: bool, named: Value) {
                let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
                let (acting, other) = (&fleet[0], &fleet[1]);
                other.hub.set_tip(REPO, "main", HEAD);
                other.hub.put_file(REPO, ".dw/config.yml", HEAD, CONFIG);
                let limited = MachineId::random();
                let runtime = tokio::runtime::Handle::current();
                let coordinator = acting.coordinator.clone();
                let store = other.store.clone();
                let freeze = runs_sql(other, TAKES_NO_COPY);
                while_at(other, At::ConfigRead, move || {
                    let mut factory = on().unwrap();
                    changed_there(&mut factory, limited);
                    let edit = Edit::SetProjectFactory {
                        project: project_id(),
                        factory,
                        fields: vec![
                            ProjectFactory::MERGE_QUEUE.into(),
                            ProjectFactory::RELEASE_MANAGER.into(),
                        ],
                        keeps: KeptFactory::default(),
                    };
                    let earlier = runtime.block_on(coordinator.edit(edit)).unwrap();
                    if !takes_the_copy {
                        changed_in(&store, project_id(), |factory| {
                            changed_there(factory, limited);
                        });
                        let mut store = store.lock().unwrap();
                        let mut copy = store.settings().unwrap();
                        let key = SettingKey::ProjectFactory(project_id());
                        copy.seq += 1;
                        copy.stamps.insert(StampKey::Setting(key), earlier);
                        assert!(store.apply_settings(copy).unwrap());
                        freeze();
                    }
                });
                let mut body = json!({
                    "on": true, "paused": true,
                    "director": "foundry-director", "login": "softfac-bot",
                });
                let mut stored = ProjectFactory {
                    paused: true,
                    director: "foundry-director".into(),
                    ..on().unwrap()
                };
                changed_there(&mut stored, limited);
                for (field, value) in named.as_object().unwrap() {
                    body[field] = value.clone();
                    match field.as_str() {
                        ProjectFactory::MERGE_QUEUE => {
                            stored.merge_queue = serde_json::from_value(value.clone()).unwrap();
                        }
                        ProjectFactory::RELEASE_MANAGER => {
                            stored.release_manager = value.as_bool().unwrap();
                        }
                        other => panic!("{other} is no queue setting"),
                    }
                }
                let (status, answer) = other.post(&project_path(), Some(body)).await;
                assert_eq!(status, 200, "{answer}");
                assert_eq!(
                    factory_of(acting).unwrap(),
                    stored,
                    "{takes_the_copy} {named}"
                );
                assert_eq!(
                    answered(&answer),
                    stored.with_legacy_login(),
                    "{takes_the_copy} {named}"
                );
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn a_save_through_a_machine_that_does_not_act_answers_what_the_acting_one_stored()
            {
                for takes_the_copy in [true, false] {
                    saved_through_another_machine(takes_the_copy, json!({})).await;
                }
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn a_queue_setting_the_save_names_is_answered_as_sent_when_no_copy_comes() {
                tokio::join!(
                    saved_through_another_machine(false, json!({"merge_queue": "off"})),
                    saved_through_another_machine(false, json!({"release_manager": true})),
                );
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn a_queue_setting_the_save_names_is_answered_as_sent_when_the_copy_came_through_an_older_build()
             {
                let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
                let (acting, other) = (&fleet[0], &fleet[1]);
                let project = project_id();
                let key = StampKey::Setting(SettingKey::ProjectQueue(project));
                let stamp = serde_json::to_value(&key).unwrap();
                runs_sql(
                    other,
                    format!(
                        "CREATE TRIGGER without_the_queue AFTER UPDATE ON settings BEGIN \
                         UPDATE settings SET settings = json_set(\
                         json_remove(settings, '$.stamps.\"{}\"'), \
                         '$.project_factory.\"{project}\".release_manager', json('true')); END",
                        stamp.as_str().unwrap()
                    ),
                )();
                let body = json!({
                    "on": true, "paused": true, "logins": ["softfac-bot"],
                    "release_manager": false,
                });
                let (status, answer) = other.post(&project_path(), Some(body)).await;
                assert_eq!(status, 200, "{answer}");
                let stored = ProjectFactory {
                    paused: true,
                    release_manager: false,
                    ..on().unwrap()
                };
                assert_eq!(factory_of(acting).unwrap(), stored);
                assert!(acting.settings().stamps.contains_key(&key));
                let copy = other.settings();
                assert!(copy.project_factory[&project].paused);
                assert!(copy.project_factory[&project].release_manager);
                assert!(!copy.stamps.contains_key(&key));
                assert_eq!(answered(&answer), stored.with_legacy_login());
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn a_save_that_was_made_is_answered_when_the_settings_cannot_be_read_after_it() {
                let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
                let alone = &fleet[0];
                runs_sql(alone, UNREADABLE_ONCE_SAVED)();
                let body = json!({"on": true, "paused": true, "logins": ["softfac-bot"]});
                let (status, answer) = alone.post(&project_path(), Some(body)).await;
                assert!(alone.store.lock().unwrap().settings().is_err());
                assert_eq!(status, 200, "{answer}");
                let sent = ProjectFactory {
                    paused: true,
                    ..on().unwrap()
                };
                assert_eq!(answered(&answer), sent.with_legacy_login());
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn a_host_save_that_was_made_is_answered_when_the_settings_cannot_be_read_after_it()
             {
                let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
                let alone = &fleet[0];
                runs_sql(alone, UNREADABLE_ONCE_SAVED)();
                let body = host_body(false, true, "portal", "gate");
                let (status, answer) = alone.post(&host_path(), Some(body)).await;
                assert!(alone.store.lock().unwrap().settings().is_err());
                assert_eq!(status, 200, "{answer}");
                assert_eq!(
                    answer["host"],
                    json!({
                        "kind": "vims", "on": false, "paused": true, "login": "",
                        "template": "portal", "gate_template": "gate",
                    })
                );
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn a_queue_turned_on_while_github_is_read_for_the_merge_stops_the_send() {
                let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
                let holder = &fleet[0];
                held(holder, 3);
                ready_run(holder, 3, Some(HEAD));
                pull_at(holder, HEAD);
                let store = holder.store.clone();
                meanwhile(holder, move || {
                    queued_in(&store, project_id(), MergeQueue::Press);
                });
                let (status, answer) = holder.post(&merge_path(), None).await;
                assert_eq!(status, 409, "{answer}");
                assert_eq!(error_of(&answer), THROUGH_THE_QUEUE);
                assert_eq!(holder.hub.writes(), []);
                assert!(!merged(holder));
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn settings_that_cannot_be_read_while_github_is_read_for_the_merge_stop_the_send()
            {
                let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
                let holder = &fleet[0];
                held(holder, 3);
                ready_run(holder, 3, Some(HEAD));
                pull_at(holder, HEAD);
                let path = holder._dir.path().join("foundry.db");
                meanwhile(holder, move || {
                    let hidden = rusqlite::Connection::open(&path)
                        .unwrap()
                        .execute("UPDATE settings SET settings = 'unreadable'", [])
                        .unwrap();
                    assert_eq!(hidden, 1);
                });
                let (status, answer) = holder.post(&merge_path(), None).await;
                assert_eq!(status, 500, "{answer}");
                assert_eq!(holder.hub.writes(), []);
                assert!(!merged(holder));
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn a_queue_turned_on_while_the_merge_is_on_its_way_stops_it_before_github() {
                let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
                let holder = &fleet[0];
                held(holder, 3);
                ready_run(holder, 3, Some(HEAD));
                pull_at(holder, HEAD);
                let (ready, is_ready) = tokio::sync::oneshot::channel::<()>();
                let turned_on = tokio::task::spawn_blocking({
                    let (tracker, asked) = (holder.tracker.clone(), holder.asked.clone());
                    let store = holder.store.clone();
                    move || {
                        let lent = tracker.lock().unwrap();
                        ready.send(()).unwrap();
                        let deadline = std::time::Instant::now() + WAIT;
                        while asked.lock().unwrap().is_empty() {
                            assert!(std::time::Instant::now() < deadline, "not in time");
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        queued_in(&store, project_id(), MergeQueue::Press);
                        drop(lent);
                    }
                });
                is_ready.await.unwrap();
                let (status, answer) = holder.post(&merge_path(), None).await;
                turned_on.await.unwrap();
                assert_eq!(status, 409, "{answer}");
                assert_eq!(error_of(&answer), THROUGH_THE_QUEUE);
                assert_eq!(holder.hub.calls(), []);
                assert!(!merged(holder));
            }
        }

        mod reading_the_pull_request {
            use super::*;

            fn path() -> String {
                format!("/api/factory/runs/{}/pull", run_id())
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn the_holder_reads_it_for_every_machine_with_no_workspace_and_writes_nothing() {
                let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
                let (holder, other) = (&fleet[0], &fleet[1]);
                held(holder, 3);
                holder.write_status(holding(3, 4));
                ready_run(holder, 3, Some(HEAD));
                let mut pull = FakePull::new(PR, "fac/8-1", HEAD);
                pull.files = vec![crate::factory::github::ChangedFile {
                    filename: "src/a.rs".into(),
                    previous_filename: None,
                }];
                holder.hub.put_pull(REPO, pull);
                pull_at(other, HEAD);
                until(|| other.statuses().len() == 1).await;
                let before = lines(holder);
                for asked in [holder, other] {
                    let (status, answer) = asked.post(&path(), None).await;
                    assert_eq!(status, 200, "{answer}");
                    assert_eq!(answer["pr"]["state"], json!("open"), "{answer}");
                    assert_eq!(answer["pr"]["draft"], json!(true), "{answer}");
                    assert_eq!(answer["gated"], json!(true), "{answer}");
                    assert_eq!(answer["mergeable"], json!("mergeable"), "{answer}");
                    assert_eq!(answer["base"], json!("main"), "{answer}");
                    assert_eq!(answer["changed"], json!(1), "{answer}");
                    assert_eq!(answer["files"][0]["path"], json!("src/a.rs"), "{answer}");
                }
                let read = (Op::PullRequestSummary, PR.to_string());
                assert_eq!(holder.hub.calls(), [read.clone(), read]);
                assert_eq!(holder.hub.writes(), []);
                assert_eq!(other.hub.calls(), [], "only the holder calls GitHub");
                assert_eq!(lines(holder), before, "the read writes no ledger record");
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn a_run_that_is_not_ready_is_refused_without_calling_github() {
                let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
                let holder = &fleet[0];
                held(holder, 3);
                pull_at(holder, HEAD);
                building_run(holder, 3);
                pr_opened(holder, 3);
                let (status, answer) = holder.post(&path(), None).await;
                assert_eq!(status, 409, "{answer}");
                assert_eq!(error_of(&answer), "this run is not ready for merge");
                assert_eq!(holder.hub.calls(), []);
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn a_head_the_gate_did_not_pass_is_not_gated() {
                for pass in [Some(HEAD), None] {
                    let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
                    let holder = &fleet[0];
                    held(holder, 3);
                    ready_run(holder, 3, pass);
                    pull_at(holder, &HEAD.chars().rev().collect::<String>());
                    let (status, answer) = holder.post(&path(), None).await;
                    assert_eq!(status, 200, "{answer}");
                    assert_eq!(answer["gated"], json!(false), "{pass:?}: {answer}");
                }
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn a_known_secret_in_the_title_or_a_path_is_hidden() {
                let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
                let holder = &fleet[0];
                held(holder, 3);
                ready_run(holder, 3, Some(HEAD));
                let mut pull = FakePull::new(PR, "fac/8-1", HEAD);
                pull.title = format!("Use {TOKEN}");
                pull.files = vec![crate::factory::github::ChangedFile {
                    filename: format!("src/{TOKEN}.rs"),
                    previous_filename: None,
                }];
                holder.hub.put_pull(REPO, pull);
                let (status, answer) = holder.post(&path(), None).await;
                assert_eq!(status, 200, "{answer}");
                assert!(!answer.to_string().contains(TOKEN), "{answer}");
                assert_eq!(answer["pr"]["title"], json!("Use ***"), "{answer}");
                assert_eq!(answer["files"][0]["path"], json!("src/***.rs"), "{answer}");
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn nothing_is_read_while_the_secret_store_cannot_be_read() {
                let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
                let holder = &fleet[0];
                held(holder, 3);
                ready_run(holder, 3, Some(HEAD));
                pull_at(holder, HEAD);
                holder.secrets.readable(false);
                let (status, answer) = holder.post(&path(), None).await;
                assert_eq!(status, 503, "{answer}");
                assert_eq!(holder.hub.calls(), []);
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn a_pull_request_github_does_not_give_is_an_error_and_not_an_empty_answer() {
                let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
                let holder = &fleet[0];
                held(holder, 3);
                ready_run(holder, 3, Some(HEAD));
                let (status, answer) = holder.post(&path(), None).await;
                assert_eq!(status, 502, "{answer}");
                assert!(error_of(&answer).contains("Not Found"), "{answer}");
                *holder.tracker.lock().unwrap() = None;
                let (status, answer) = holder.post(&path(), None).await;
                assert_eq!(status, 409, "{answer}");
                assert!(
                    error_of(&answer).ends_with("so the pull request was not read"),
                    "{answer}"
                );
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_merge_already_carried_or_with_no_holder_is_refused() {
            let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
            let (first, second) = (&fleet[0], &fleet[1]);
            pull_at(first, HEAD);
            pull_at(second, HEAD);
            let (status, answer) = second.post(&merge_path(), None).await;
            assert_eq!(status, 409, "{answer}");
            assert!(
                error_of(&answer).contains("no machine is known to hold the lease"),
                "{answer}"
            );
            held(second, 1);
            second.write_status(holding(1, 1));
            ready_run(second, 1, Some(HEAD));
            until(|| first.statuses().len() == 1).await;
            let (status, body) = first
                .send("POST", &merge_path(), None, &[(CARRIED, "1")])
                .await;
            assert_eq!(status, 409, "{body}");
            assert!(body.contains("lease"), "{body}");
            assert_eq!(first.hub.calls(), []);
            assert_eq!(second.hub.calls(), [], "the carried merge went no further");
            assert!(!merged(second));
        }

        mod resolve_conflicts {
            use super::*;

            fn path() -> String {
                format!("/api/factory/runs/{}/resolve-conflicts", run_id())
            }

            fn waiting_run(machine: &Served, generation: u64) {
                building_run(machine, generation);
                write(
                    machine,
                    generation,
                    Event::SessionLaunched {
                        thread_id: "00000000-0000-0000-0000-0000000005e6".into(),
                        worktree: Some("/tmp/fac-8-1".into()),
                        branch: Some("fac/8-1".into()),
                        model_instance: None,
                        model: Some("opus".into()),
                        model_options: None,
                        resumed_from: None,
                        base: Some("main".into()),
                        title: None,
                    },
                    Cause::new(CauseStep::Pass, "launched"),
                );
                passed(machine, generation, HEAD);
                pr_opened(machine, generation);
                made_ready(machine, generation);
            }

            fn asks(machine: &Served) -> usize {
                machine
                    .store
                    .lock()
                    .unwrap()
                    .run_events(&run_id())
                    .unwrap()
                    .iter()
                    .filter(|event| event.data["step"] == "resolve-conflicts-asked")
                    .count()
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn a_request_on_the_holder_writes_one_step_and_a_second_writes_nothing() {
                let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
                let holder = &fleet[0];
                held(holder, 3);
                waiting_run(holder, 3);
                let before = lines(holder);
                let (status, answer) = holder.post(&path(), None).await;
                assert_eq!(status, 200, "{answer}");
                assert_eq!(answer["asked"], json!(true), "{answer}");
                assert_eq!(lines(holder), before + 1);
                assert_eq!(asks(holder), 1);
                let events = holder.store.lock().unwrap().run_events(&run_id()).unwrap();
                let asked = events.last().unwrap();
                assert_eq!(asked.event, "step_changed");
                assert_eq!(asked.generation, 3);
                let (status, answer) = holder.post(&path(), None).await;
                assert_eq!(status, 200, "{answer}");
                assert_eq!(answer["asked"], json!(true), "{answer}");
                assert_eq!(lines(holder), before + 1);
                assert_eq!(holder.hub.calls(), [], "GitHub is not called");
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn a_request_for_a_run_not_at_pr_open_or_finished_is_409_and_writes_nothing() {
                let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
                let holder = &fleet[0];
                held(holder, 3);
                let (status, answer) = holder.post(&path(), None).await;
                assert_eq!(status, 409, "no ledger: {answer}");
                assert_eq!(error_of(&answer), "this run is not waiting for merge");
                building_run(holder, 3);
                let before = lines(holder);
                let (status, answer) = holder.post(&path(), None).await;
                assert_eq!(status, 409, "{answer}");
                assert_eq!(error_of(&answer), "this run is not waiting for merge");
                assert_eq!(lines(holder), before);
                pr_opened(holder, 3);
                made_ready(holder, 3);
                finished(holder, 3);
                let before = lines(holder);
                let (status, answer) = holder.post(&path(), None).await;
                assert_eq!(status, 409, "{answer}");
                assert_eq!(error_of(&answer), "this run is not waiting for merge");
                assert_eq!(lines(holder), before);
                assert_eq!(asks(holder), 0);
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn a_request_sent_to_a_machine_that_is_not_the_holder_is_written_by_the_holder() {
                let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
                let (holder, other) = (&fleet[0], &fleet[1]);
                held(holder, 3);
                holder.write_status(holding(3, 4));
                waiting_run(holder, 3);
                until(|| other.statuses().len() == 1).await;
                let (status, answer) = other.post(&path(), None).await;
                assert_eq!(status, 200, "{answer}");
                assert_eq!(answer["asked"], json!(true), "{answer}");
                let events = holder.store.lock().unwrap().run_events(&run_id()).unwrap();
                let asked = events.last().unwrap();
                assert_eq!(asked.data["step"], "resolve-conflicts-asked");
                assert_eq!(asked.generation, 3, "written at the holder's generation");
                let written_by_other = other
                    .store
                    .lock()
                    .unwrap()
                    .run_events_by(&run_id(), other.me, None)
                    .unwrap()
                    .len();
                assert_eq!(
                    written_by_other, 0,
                    "the machine asked writes nothing itself"
                );
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
            async fn a_request_already_carried_or_with_no_holder_is_refused() {
                let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
                let (first, second) = (&fleet[0], &fleet[1]);
                let (status, answer) = second.post(&path(), None).await;
                assert_eq!(status, 409, "{answer}");
                assert!(
                    error_of(&answer).contains("no machine is known to hold the lease"),
                    "{answer}"
                );
                held(second, 1);
                second.write_status(holding(1, 1));
                waiting_run(second, 1);
                until(|| first.statuses().len() == 1).await;
                let (status, body) = first.send("POST", &path(), None, &[(CARRIED, "1")]).await;
                assert_eq!(status, 409, "{body}");
                assert!(body.contains("lease"), "{body}");
                assert_eq!(asks(second), 0, "the carried request went no further");
            }
        }
    }

    mod settle_from_foundry {
        use std::sync::atomic::{AtomicBool, Ordering};

        use foundry_proto::factory::CouncilSettleRecord;
        use foundry_proto::messages::COUNCIL_SETTLE_SINCE;

        use super::*;
        use crate::factory::ledger::events::Outcome;
        use crate::factory::ledger::steps::{CouncilKind, CouncilSettle, CouncilSite, Step};
        use crate::factory::runs::{Stop, StuckCode, StuckStop, recorded_reason};
        use crate::factory::worker::{LeaseLost, Lost};

        const HEAD: &str = "89abcdef0123456789abcdef0123456789abcdef";
        const PR: u64 = 12;

        fn path(route: &str) -> String {
            format!("/api/factory/runs/{}/{route}", run_id())
        }

        fn write(machine: &Served, event: &Event) {
            machine
                .ledger(3)
                .write(&run_id(), event, &Cause::new(CauseStep::Gate, "test"))
                .unwrap();
        }

        fn step(machine: &Served, step: &Step) {
            write(
                machine,
                &Event::StepChanged {
                    step: step.to_string(),
                },
            );
        }

        fn raised(id: &str, site: Option<(&str, u32)>, text: &str) -> Step {
            Step::CouncilFinding {
                pr: PR,
                kind: CouncilKind::Review,
                id: id.to_owned(),
                head: HEAD.to_owned(),
                site: site.map(|(path, line)| CouncilSite {
                    path: path.to_owned(),
                    line,
                }),
                text: text.to_owned(),
            }
        }

        fn configured(machine: &Served, review: &str) {
            machine.hub.set_tip(REPO, "main", HEAD);
            machine.hub.put_file(
                REPO,
                ".dw/config.yml",
                HEAD,
                &format!(
                    "factory:\n  instructors: [softfac-bot]\n  base: main\n  provision: []\n  \
                     gate: [cargo test]\n  review: {review}\n  \
                     limits: {{ minutes: 90, gate_retries: 2 }}\n  autonomy: pr\n"
                ),
            );
        }

        fn stuck(machine: &Served) {
            stuck_after(machine, &[]);
        }

        fn stuck_after(machine: &Served, more: &[Step]) {
            stuck_saying(machine, more, None);
        }

        fn stuck_saying(machine: &Served, more: &[Step], reason: Option<String>) {
            machine.hold(LeaseState::Held { generation: 3 }, Arc::new(AlwaysHeld(3)));
            building_run(machine, 3);
            write(
                machine,
                &Event::PrOpened {
                    pr: PR,
                    url: format!("https://github.com/{REPO}/pull/{PR}"),
                },
            );
            step(machine, &raised("c1", Some(("src/a.rs", 7)), "It leaks."));
            step(machine, &raised("c2", None, "No test covers it."));
            step(machine, &raised("c3", Some(("src/b.rs", 1)), "Wrong name."));
            step(
                machine,
                &Step::CouncilSaved {
                    pr: PR,
                    kind: CouncilKind::Review,
                    review: 1,
                    head: HEAD.to_owned(),
                    base: HEAD.to_owned(),
                    clean: false,
                    open: vec!["c1".to_owned(), "c2".to_owned()],
                    closed: Vec::new(),
                    settled: vec![CouncilSettle {
                        id: "c3".to_owned(),
                        login: "octocat".to_owned(),
                        reason: "fine".to_owned(),
                    }],
                },
            );
            for later in more {
                step(machine, later);
            }
            if let Some(reason) = reason {
                write(
                    machine,
                    &Event::Stuck {
                        reason,
                        branch: None,
                        commits_ahead: None,
                    },
                );
            }
            machine
                .ledger(3)
                .finish(
                    &run_id(),
                    Outcome::Stuck,
                    None,
                    None,
                    &Cause::new(CauseStep::Gate, "test"),
                    None,
                )
                .unwrap();
        }

        struct LostAfterOneCheck(AtomicBool);

        impl Guard for LostAfterOneCheck {
            fn check(&self) -> Result<u64, LeaseLost> {
                if self.0.swap(true, Ordering::SeqCst) {
                    return Lost.check();
                }
                Ok(3)
            }
        }

        async fn one_stuck(review: &str) -> Vec<Served> {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            configured(&fleet[0], review);
            stuck(&fleet[0]);
            fleet
        }

        fn settles(machine: &Served) -> Vec<CouncilSettleRecord> {
            machine
                .store
                .lock()
                .unwrap()
                .council_settles_of_issue(REPO, run_id().issue())
                .unwrap()
        }

        fn states(answer: &Value) -> Vec<(String, String)> {
            answer["findings"]
                .as_array()
                .unwrap_or_else(|| panic!("{answer}"))
                .iter()
                .map(|finding| {
                    (
                        finding["id"].as_str().unwrap().to_owned(),
                        finding["state"].as_str().unwrap().to_owned(),
                    )
                })
                .collect()
        }

        fn held(states: &[(&str, &str)]) -> Vec<(String, String)> {
            states
                .iter()
                .map(|(id, state)| ((*id).to_owned(), (*state).to_owned()))
                .collect()
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn the_findings_of_a_stuck_run_are_its_open_and_settled_ones() {
            let fleet = one_stuck("council").await;
            let (status, answer) = fleet[0].get(&path("findings")).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(
                answer,
                json!({ "findings": [
                    { "id": "c1", "text": "It leaks.", "path": "src/a.rs", "line": 7, "state": "open" },
                    { "id": "c2", "text": "No test covers it.", "state": "open" },
                    { "id": "c3", "text": "Wrong name.", "path": "src/b.rs", "line": 1, "state": "settled" },
                ] })
            );
        }

        async fn stopped(code: StuckCode, reason: &str, session: Option<&str>) -> Vec<Served> {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            configured(&fleet[0], "council");
            let stop = |session_text: Option<&str>| Stop {
                reason: reason.to_owned(),
                session_text: session_text.map(str::to_owned),
                ..Stop::default()
            };
            let decision = StuckStop {
                code,
                stop: stop(None),
            };
            stuck_saying(
                &fleet[0],
                &[Step::StuckStop {
                    decision: serde_json::to_string(&decision).unwrap(),
                }],
                Some(recorded_reason(&stop(session))),
            );
            fleet
        }

        async fn council_stop(machine: &Served) -> Value {
            let (status, answer) = machine.get(&path("findings")).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["findings"].as_array().unwrap().len(), 3, "{answer}");
            answer["council_stop"].clone()
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_stop_over_the_councils_findings_is_said_with_them_and_with_a_settles_answer() {
            let late = format!("{} I dispute c2: it is covered.", "x".repeat(400));
            for (code, reason, session) in [
                (
                    StuckCode::ReviewRoundsSpent,
                    "the rounds ran out, open findings c1, c2",
                    None,
                ),
                (
                    StuckCode::ReviewNoProgress,
                    "no progress, open findings c1, c2",
                    None,
                ),
                (
                    StuckCode::ReviewNoChange,
                    "no change, open findings c2",
                    None,
                ),
                (
                    StuckCode::SessionStuck,
                    "the session stopped and said it was stuck",
                    Some(late.as_str()),
                ),
            ] {
                let fleet = stopped(code.clone(), reason, session).await;
                assert_eq!(council_stop(&fleet[0]).await, json!(true), "{code:?}");
                let ask = json!({ "ids": ["c1", "c2"], "reason": "fine" });
                let (status, answer) = fleet[0].post(&path("settle"), Some(ask)).await;
                assert_eq!(status, 200, "{code:?}: {answer}");
                assert_eq!(answer["council_stop"], json!(true), "{code:?}: {answer}");
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_stop_the_councils_findings_did_not_cause_is_not_said_to_be_theirs() {
            for (code, reason, session) in [
                (
                    StuckCode::ReviewRoundsSpent,
                    "the acceptance receipt was rejected and the review rounds are spent",
                    Some("criterion c1 has no test"),
                ),
                (
                    StuckCode::GateRetriesUsedUp,
                    "the gate failed after c1 was fixed",
                    None,
                ),
                (
                    StuckCode::SessionStuck,
                    "the session stopped and said it was stuck",
                    Some("I dispute c11 and abc1."),
                ),
                (
                    StuckCode::SessionStuck,
                    "the session stopped over a missing credential",
                    Some("c3 was settled by a person, but the credentials are missing."),
                ),
            ] {
                let fleet = stopped(code.clone(), reason, session).await;
                assert_eq!(council_stop(&fleet[0]).await, Value::Null, "{reason}");
            }
        }

        fn retry_run() -> RunId {
            RunId::new(REPO, run_id().issue(), 2).unwrap()
        }

        fn retried(machine: &Served, review: Option<Step>, said: &str) {
            let stop = Stop {
                reason: "the session stopped and said it was stuck".to_owned(),
                ..Stop::default()
            };
            let decision = StuckStop {
                code: StuckCode::SessionStuck,
                stop: stop.clone(),
            };
            let decided = Step::StuckStop {
                decision: serde_json::to_string(&decision).unwrap(),
            };
            let told = recorded_reason(&Stop {
                session_text: Some(said.to_owned()),
                ..stop
            });
            let changed = |step: Step| Event::StepChanged {
                step: step.to_string(),
            };
            let ledger = machine.ledger(3);
            let cause = Cause::new(CauseStep::Gate, "test");
            let events = [
                Event::StateChanged {
                    from: State::Triage,
                    to: State::Building,
                },
                Event::PrOpened {
                    pr: PR,
                    url: format!("https://github.com/{REPO}/pull/{PR}"),
                },
            ]
            .into_iter()
            .chain(review.map(changed))
            .chain([
                changed(decided),
                Event::Stuck {
                    reason: told,
                    branch: None,
                    commits_ahead: None,
                },
            ]);
            for event in events {
                ledger.write(&retry_run(), &event, &cause).unwrap();
            }
            ledger
                .finish(&retry_run(), Outcome::Stuck, None, None, &cause, None)
                .unwrap();
        }

        fn second_review(open: &[&str]) -> Step {
            Step::CouncilSaved {
                pr: PR,
                kind: CouncilKind::Review,
                review: 2,
                head: HEAD.to_owned(),
                base: HEAD.to_owned(),
                clean: open.is_empty(),
                open: open.iter().map(|id| (*id).to_owned()).collect(),
                closed: Vec::new(),
                settled: Vec::new(),
            }
        }

        async fn settled_on(machine: &Served, run: &RunId, ids: &[&str]) {
            let ask = json!({ "ids": ids, "reason": "fine" });
            let route = format!("/api/factory/runs/{run}/settle");
            let (status, answer) = machine.post(&route, Some(ask)).await;
            assert_eq!(status, 200, "{answer}");
        }

        async fn council_stop_of(machine: &Served, run: &RunId) -> Value {
            let route = format!("/api/factory/runs/{run}/findings");
            let (status, answer) = machine.get(&route).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["findings"].as_array().unwrap().len(), 3, "{answer}");
            answer["council_stop"].clone()
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_finding_settled_on_an_earlier_attempt_does_not_make_a_retrys_stop_the_councils()
        {
            let disputed = Some("I dispute c1: it is covered.");
            let fleet = stopped(StuckCode::SessionStuck, "it was stuck", disputed).await;
            let machine = &fleet[0];
            settled_on(machine, &run_id(), &["c1", "c2"]).await;
            let said = "c1 was settled by a person, but the credentials are missing.";
            retried(machine, None, said);
            assert_eq!(council_stop_of(machine, &retry_run()).await, Value::Null);
            assert_eq!(council_stop_of(machine, &run_id()).await, json!(true));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_retrys_stop_over_a_finding_still_open_is_the_councils_after_its_settle_too() {
            let disputed = Some("I dispute c1: it is covered.");
            let fleet = stopped(StuckCode::SessionStuck, "it was stuck", disputed).await;
            let machine = &fleet[0];
            settled_on(machine, &run_id(), &["c1"]).await;
            retried(machine, None, "I dispute c2: it is covered.");
            assert_eq!(council_stop_of(machine, &retry_run()).await, json!(true));
            settled_on(machine, &retry_run(), &["c2"]).await;
            assert_eq!(council_stop_of(machine, &retry_run()).await, json!(true));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_retrys_stop_over_a_finding_its_own_review_left_open_is_the_councils() {
            for (open, expected) in [
                (["c1", "c2"].as_slice(), json!(true)),
                (["c2"].as_slice(), Value::Null),
            ] {
                let fleet = stopped(StuckCode::SessionStuck, "it was stuck", None).await;
                let machine = &fleet[0];
                settled_on(machine, &run_id(), &["c1", "c2"]).await;
                retried(
                    machine,
                    Some(second_review(open)),
                    "I dispute c1: it is covered.",
                );
                assert_eq!(
                    council_stop_of(machine, &retry_run()).await,
                    expected,
                    "{open:?}"
                );
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_run_with_no_council_review_has_no_findings_and_an_unknown_run_is_404() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let alone = &fleet[0];
            configured(alone, "council");
            let (status, answer) = alone.get(&path("findings")).await;
            assert_eq!(status, 404, "{answer}");
            alone.hold(LeaseState::Held { generation: 3 }, Arc::new(AlwaysHeld(3)));
            let ask = json!({ "ids": ["c1"], "reason": "fine" });
            let (status, answer) = alone.post(&path("settle"), Some(ask)).await;
            assert_eq!(status, 404, "{answer}");

            building_run(alone, 3);
            let (status, answer) = alone.get(&path("findings")).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer, json!({ "findings": [] }));
            write(
                alone,
                &Event::PrOpened {
                    pr: PR,
                    url: format!("https://github.com/{REPO}/pull/{PR}"),
                },
            );
            let (status, answer) = alone.get(&path("findings")).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer, json!({ "findings": [] }));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_settle_of_a_finished_run_writes_one_record_per_id_and_answers_the_findings() {
            let fleet = one_stuck("council").await;
            let alone = &fleet[0];
            let ask = json!({ "ids": ["c1", "c2", "c1"], "reason": "  out of scope \n" });
            let (status, answer) = alone.post(&path("settle"), Some(ask)).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(
                states(&answer),
                held(&[("c1", "settled"), ("c2", "settled"), ("c3", "settled")])
            );
            let written = settles(alone);
            assert_eq!(written.len(), 2, "{written:?}");
            for (record, id) in written.iter().zip(["c1", "c2"]) {
                assert_eq!(record.run, run_id());
                assert_eq!(record.repo, REPO);
                assert_eq!(record.pr, PR);
                assert_eq!(record.finding, id);
                assert_eq!(record.reason, "out of scope");
                assert!(record.ms > 0);
            }
            let (_, read) = alone.get(&path("findings")).await;
            assert_eq!(read["findings"], answer["findings"]);
            assert_eq!(alone.hub.writes(), [], "nothing is written to GitHub");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn asking_again_for_a_settled_id_answers_200_and_writes_no_second_record() {
            let fleet = one_stuck("council").await;
            let alone = &fleet[0];
            let first = json!({ "ids": ["c1"], "reason": "first" });
            let (status, answer) = alone.post(&path("settle"), Some(first)).await;
            assert_eq!(status, 200, "{answer}");
            let again = json!({ "ids": ["c1", "c2"], "reason": "second" });
            let (status, answer) = alone.post(&path("settle"), Some(again)).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(
                states(&answer),
                held(&[("c1", "settled"), ("c2", "settled"), ("c3", "settled")])
            );
            let reasons: Vec<(String, String)> = settles(alone)
                .into_iter()
                .map(|record| (record.finding, record.reason))
                .collect();
            assert_eq!(reasons, held(&[("c1", "first"), ("c2", "second")]));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_refused_settle_is_422_names_the_field_and_writes_nothing() {
            let fleet = one_stuck("council").await;
            let alone = &fleet[0];
            for (ask, field, says) in [
                (json!({ "ids": [], "reason": "fine" }), "ids", "finding"),
                (
                    json!({ "ids": ["c1", "c9"], "reason": "fine" }),
                    "ids",
                    "c9",
                ),
                (
                    json!({ "ids": ["c1", "c3"], "reason": "fine" }),
                    "ids",
                    "c3",
                ),
                (
                    json!({ "ids": ["c1"], "reason": " \n\t" }),
                    "reason",
                    "reason",
                ),
            ] {
                let (status, answer) = alone.post(&path("settle"), Some(ask)).await;
                assert_eq!(status, 422, "{answer}");
                assert_eq!(answer["field"], json!(field), "{answer}");
                assert!(answer["error"].as_str().unwrap().contains(says), "{answer}");
                assert_eq!(settles(alone), []);
            }
            let (_, answer) = alone.get(&path("findings")).await;
            assert_eq!(
                states(&answer),
                held(&[("c1", "open"), ("c2", "open"), ("c3", "settled")])
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_settle_in_a_project_without_the_council_is_422_on_review() {
            for review in ["review-gate", "shadow", "off", "nonsense"] {
                let fleet = one_stuck(review).await;
                let ask = json!({ "ids": ["c1"], "reason": "fine" });
                let (status, answer) = fleet[0].post(&path("settle"), Some(ask)).await;
                assert_eq!(status, 422, "{review}: {answer}");
                assert_eq!(answer["field"], json!("review"), "{review}: {answer}");
                assert_eq!(settles(&fleet[0]), [], "{review}");
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_settles_reason_is_cut_and_stored_with_a_known_secret_hidden() {
            let fleet = one_stuck("council").await;
            let alone = &fleet[0];
            let reason = format!("{} {TOKEN} tail", "x".repeat(480));
            let ask = json!({ "ids": ["c1"], "reason": reason });
            let (status, body) = alone.send("POST", &path("settle"), Some(ask), &[]).await;
            assert_eq!(status, 200, "{body}");
            assert!(!body.contains(TOKEN), "{body}");
            let long = json!({ "ids": ["c2"], "reason": "y".repeat(900) });
            let (status, answer) = alone.post(&path("settle"), Some(long)).await;
            assert_eq!(status, 200, "{answer}");
            let written = settles(alone);
            assert_eq!(written[0].reason, format!("{} *** tail", "x".repeat(480)));
            assert_eq!(
                written[1].reason,
                crate::factory::council::settle_reason(&"y".repeat(900))
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_settle_sent_to_a_machine_that_is_not_the_holder_is_written_by_the_holder() {
            let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
            let (holder, other) = (&fleet[0], &fleet[1]);
            configured(holder, "council");
            stuck(holder);
            holder.write_status(holding(3, 4));
            until(|| other.statuses().len() == 1).await;

            let ask = json!({ "ids": ["c2"], "reason": "fine" });
            let (status, answer) = other.post(&path("settle"), Some(ask)).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(
                states(&answer),
                held(&[("c1", "open"), ("c2", "settled"), ("c3", "settled")])
            );
            assert_eq!(settles(holder).len(), 1);
            assert_eq!(other.hub.calls(), [], "only the holder reads GitHub");
            until(|| settles(other).len() == 1).await;
            let (status, answer) = other.get(&path("findings")).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(states(&answer)[1], ("c2".to_owned(), "settled".to_owned()));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_settle_already_carried_or_whose_lease_was_lost_writes_nothing() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let alone = &fleet[0];
            let ask = json!({ "ids": ["c1"], "reason": "fine" });
            let (status, body) = alone
                .send(
                    "POST",
                    &path("settle"),
                    Some(ask.clone()),
                    &[(CARRIED, "1")],
                )
                .await;
            assert_eq!(status, 409, "{body}");
            assert!(body.contains("lease"), "{body}");

            configured(alone, "council");
            stuck(alone);
            alone.hold(
                LeaseState::Held { generation: 3 },
                Arc::new(LostAfterOneCheck(AtomicBool::new(false))),
            );
            let (status, answer) = alone.post(&path("settle"), Some(ask)).await;
            assert_eq!(status, 409, "{answer}");
            assert!(
                answer["error"].as_str().unwrap().contains("lease was lost"),
                "{answer}"
            );
            assert_eq!(settles(alone), []);
        }

        async fn settled_nothing(machine: &Served, ids: &[&str], refusal: u16) -> Value {
            let ask = json!({ "ids": ids, "reason": "fine" });
            let (status, answer) = machine.post(&path("settle"), Some(ask)).await;
            assert_eq!(status, refusal, "{answer}");
            assert_eq!(settles(machine), []);
            answer
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_fleet_with_a_machine_below_the_settle_protocol_is_refused_and_named() {
            let fleet = one_stuck("council").await;
            let alone = &fleet[0];
            let other = MachineId::random();
            let speaks = |protocol: u16| {
                alone
                    .store
                    .lock()
                    .unwrap()
                    .note_factory_link(other, protocol)
                    .unwrap();
            };
            {
                let mut store = alone.store.lock().unwrap();
                let mut settings = store.settings().unwrap();
                settings.seq += 1;
                settings.machines.push(foundry_proto::settings::Machine {
                    id: other,
                    name: "machine-unlinked".into(),
                    address: "100.64.0.9".into(),
                    key: Default::default(),
                });
                assert!(store.apply_settings(settings).unwrap());
            }
            let answer = settled_nothing(alone, &["c1"], 409).await;
            for says in ["machine-unlinked", "not known"] {
                assert!(answer["error"].as_str().unwrap().contains(says), "{answer}");
            }
            speaks(COUNCIL_SETTLE_SINCE - 1);
            let answer = settled_nothing(alone, &["c1"], 409).await;
            for says in ["machine-unlinked", "below"] {
                assert!(answer["error"].as_str().unwrap().contains(says), "{answer}");
            }
            speaks(COUNCIL_SETTLE_SINCE);
            let ask = json!({ "ids": ["c1"], "reason": "fine" });
            let (status, answer) = alone.post(&path("settle"), Some(ask)).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(settles(alone).len(), 1);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_reason_whose_secrets_cannot_be_hidden_is_503_and_writes_nothing() {
            let fleet = one_stuck("council").await;
            let alone = &fleet[0];
            for reads in [0, 1] {
                alone.secrets.readable_for(reads);
                let answer = settled_nothing(alone, &["c1"], 503).await;
                assert!(
                    answer["error"]
                        .as_str()
                        .unwrap()
                        .starts_with("the secret store could not be read, so nothing was done"),
                    "{reads}: {answer}"
                );
            }
            alone.secrets.readable(true);
            let ask = json!({ "ids": ["c1"], "reason": crate::secrets::HIDDEN_UNREADABLE });
            let (status, answer) = alone.post(&path("settle"), Some(ask)).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(settles(alone)[0].reason, crate::secrets::HIDDEN_UNREADABLE);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_settle_whose_answer_cannot_be_hidden_is_still_made_and_says_so() {
            let fleet = one_stuck("council").await;
            let alone = &fleet[0];
            alone.secrets.readable_for(2);
            let ask = json!({ "ids": ["c1"], "reason": "the lock is held" });
            let (status, answer) = alone.post(&path("settle"), Some(ask)).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["unreadable"], json!(true), "{answer}");
            let reasons: Vec<String> = settles(alone).into_iter().map(|s| s.reason).collect();
            assert_eq!(reasons, ["the lock is held"]);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_closed_finding_and_one_no_saved_review_lists_are_neither_read_nor_settled() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let alone = &fleet[0];
            configured(alone, "council");
            let second = Step::CouncilSaved {
                pr: PR,
                kind: CouncilKind::Review,
                review: 2,
                head: HEAD.to_owned(),
                base: HEAD.to_owned(),
                clean: false,
                open: vec!["c1".to_owned()],
                closed: vec!["c2".to_owned()],
                settled: Vec::new(),
            };
            let unsaved = raised("c4", None, "No review saved this one.");
            stuck_after(alone, &[second, unsaved]);
            let (status, answer) = alone.get(&path("findings")).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(states(&answer), held(&[("c1", "open"), ("c3", "settled")]));
            for id in ["c2", "c4"] {
                let answer = settled_nothing(alone, &["c1", id], 422).await;
                assert_eq!(answer["field"], json!("ids"), "{answer}");
                let error = answer["error"].as_str().unwrap();
                assert!(error.contains(id) && !error.contains("c1"), "{answer}");
            }
        }
    }

    mod merge_queue_presses {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use foundry_proto::factory::{MergeQueue, QueuePress, QueueRecord};
        use foundry_proto::settings::{SettingKey, Stamp, StampKey};

        use super::*;
        use crate::factory::github::FakePull;
        use crate::factory::github::fake::{FakeIssue, Op};
        use crate::factory::ledger::events::Outcome;
        use crate::factory::worker::{LeaseLost, Lost};

        const HEAD: &str = "89abcdef0123456789abcdef0123456789abcdef";
        const MOVED: &str = "0123456789abcdef0123456789abcdef01234567";
        const PR: u64 = 12;
        const OUT: &str = "queue:out";

        struct LostAfter {
            checks: AtomicUsize,
            allowed: usize,
        }

        impl Guard for LostAfter {
            fn check(&self) -> Result<u64, LeaseLost> {
                if self.checks.fetch_add(1, Ordering::SeqCst) >= self.allowed {
                    return Lost.check();
                }
                Ok(3)
            }
        }

        fn queue_path() -> String {
            format!("/api/factory/runs/{}/queue", run_id())
        }

        fn again_path() -> String {
            format!("/api/projects/{}/merge-queue/try-again", project_id())
        }

        fn queued(merge_queue: MergeQueue) -> Option<ProjectFactory> {
            Some(ProjectFactory {
                merge_queue,
                ..on().unwrap()
            })
        }

        async fn machines(n: usize) -> Vec<Served> {
            fleet(
                n,
                &format!("https://github.com/{REPO}"),
                queued(MergeQueue::Press),
            )
            .await
        }

        fn held(machine: &Served, generation: u64) {
            machine.hold(
                LeaseState::Held { generation },
                Arc::new(AlwaysHeld(generation)),
            );
        }

        fn lost_after(machine: &Served, allowed: usize) {
            machine.hold(
                LeaseState::Held { generation: 3 },
                Arc::new(LostAfter {
                    checks: AtomicUsize::new(0),
                    allowed,
                }),
            );
        }

        fn write(machine: &Served, event: Event) {
            machine
                .ledger(3)
                .write(&run_id(), &event, &Cause::new(CauseStep::Pass, "test"))
                .unwrap();
        }

        fn step(machine: &Served, step: String) {
            write(machine, Event::StepChanged { step });
        }

        fn ready(machine: &Served, passed: Option<&str>) {
            building_run(machine, 3);
            if let Some(sha) = passed {
                machine
                    .ledger(3)
                    .write(
                        &run_id(),
                        &Event::StepChanged {
                            step: format!("gate-passed {sha} 1"),
                        },
                        &Cause::new(CauseStep::Gate, "gate-passed").attempt(1),
                    )
                    .unwrap();
            }
            write(
                machine,
                Event::PrOpened {
                    pr: PR,
                    url: format!("https://github.com/{REPO}/pull/{PR}"),
                },
            );
            write(
                machine,
                Event::StateChanged {
                    from: State::Building,
                    to: State::PrOpen,
                },
            );
        }

        fn finished(machine: &Served) {
            write(
                machine,
                Event::Finished {
                    outcome: Outcome::PrOpen,
                    total_ms: 0,
                    gate_attempts: 0,
                    review_cycles: None,
                    pr_url: None,
                    pr_end: None,
                },
            );
        }

        fn pull_with(machine: &Served, sha: &str, labels: &[&str]) {
            machine
                .hub
                .put_pull(REPO, FakePull::new(PR, "fac/8-1", sha));
            machine.hub.put_issue(
                REPO,
                PR,
                FakeIssue {
                    title: "t".into(),
                    labels: labels.iter().map(|label| label.to_string()).collect(),
                    ..FakeIssue::default()
                },
            );
        }

        async fn one_ready(labels: &[&str]) -> Vec<Served> {
            let fleet = machines(1).await;
            held(&fleet[0], 3);
            ready(&fleet[0], Some(HEAD));
            pull_with(&fleet[0], HEAD, labels);
            fleet
        }

        fn add(head: &str, waives: &[&str]) -> Option<Value> {
            Some(json!({ "do": "add", "head": head, "waives": waives }))
        }

        fn next() -> Option<Value> {
            Some(json!({ "do": "next" }))
        }

        fn take_out() -> Option<Value> {
            Some(json!({ "do": "take-out" }))
        }

        fn record(machine: &Served) -> Option<QueueRecord> {
            machine
                .store
                .lock()
                .unwrap()
                .queue_record(project_id())
                .unwrap()
                .map(|held| held.record)
        }

        fn records(machine: &Served, owner: MachineId) -> Vec<(u64, QueueRecord)> {
            machine
                .store
                .lock()
                .unwrap()
                .factory_since(owner, 0, 1000)
                .unwrap()
                .into_iter()
                .filter_map(|held| match held.body {
                    FactoryBody::Queue(record) => Some((held.version, record)),
                    _ => None,
                })
                .collect()
        }

        fn press(head: &str, waives: &[&str]) -> QueuePress {
            QueuePress {
                run: run_id(),
                head: head.into(),
                waives: waives.iter().map(|key| key.to_string()).collect(),
            }
        }

        fn error_of(answer: &Value) -> String {
            answer["error"].as_str().unwrap_or_default().to_owned()
        }

        fn label_writes(machine: &Served) -> Vec<(Op, String)> {
            machine.hub.writes()
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_add_takes_the_label_off_and_stores_the_head_and_the_other_keys() {
            let fleet = one_ready(&[OUT, "bug"]).await;
            let holder = &fleet[0];
            let (status, answer) = holder
                .post(&queue_path(), add(HEAD, &["title", "taken-out"]))
                .await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["added"], json!(true), "{answer}");
            assert_eq!(holder.hub.labels(REPO, PR), ["bug"]);
            assert_eq!(
                record(holder),
                Some(QueueRecord {
                    presses: vec![press(HEAD, &["title"])],
                    ..QueueRecord::new(project_id(), 3)
                })
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_add_for_a_head_the_gate_did_not_pass_or_the_pull_left_is_409() {
            let fleet = one_ready(&[OUT]).await;
            let holder = &fleet[0];
            let (status, answer) = holder.post(&queue_path(), add(MOVED, &[])).await;
            assert_eq!(status, 409, "{answer}");
            assert_eq!(
                error_of(&answer),
                "the head sent is not the one the gate passed, so the pull request was not added to the merge queue"
            );

            pull_with(holder, MOVED, &[OUT]);
            let (status, answer) = holder.post(&queue_path(), add(HEAD, &[])).await;
            assert_eq!(status, 409, "{answer}");
            assert!(
                error_of(&answer).contains("has moved past the head"),
                "{answer}"
            );

            let mut closed = FakePull::new(PR, "fac/8-1", HEAD);
            closed.pull.open = false;
            holder.hub.put_pull(REPO, closed);
            let (status, answer) = holder.post(&queue_path(), add(HEAD, &[])).await;
            assert_eq!(status, 409, "{answer}");
            assert!(error_of(&answer).contains("is not open"), "{answer}");

            assert_eq!(holder.hub.labels(REPO, PR), [OUT]);
            assert_eq!(label_writes(holder), []);
            assert_eq!(record(holder), None);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_add_for_a_run_with_no_gate_pass_is_409() {
            let fleet = machines(1).await;
            let holder = &fleet[0];
            held(holder, 3);
            ready(holder, None);
            pull_with(holder, HEAD, &[]);
            let (status, answer) = holder.post(&queue_path(), add(HEAD, &[])).await;
            assert_eq!(status, 409, "{answer}");
            assert_eq!(record(holder), None);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_add_whose_label_stays_on_stores_nothing() {
            let fleet = one_ready(&[OUT]).await;
            let holder = &fleet[0];
            holder.hub.fail(Op::SetIssueLabel, 1);
            let (status, answer) = holder.post(&queue_path(), add(HEAD, &["title"])).await;
            assert!(status >= 400, "{status} {answer}");
            assert!(
                error_of(&answer)
                    .ends_with(", so the pull request was not added to the merge queue"),
                "{answer}"
            );
            assert_eq!(holder.hub.labels(REPO, PR), [OUT]);
            assert_eq!(record(holder), None);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_key_that_holds_a_secret_is_refused_before_anything_is_done() {
            let fleet = one_ready(&[OUT]).await;
            let holder = &fleet[0];
            let (status, answer) = holder.post(&queue_path(), add(HEAD, &[TOKEN])).await;
            assert_eq!(status, 400, "{answer}");
            assert!(!answer.to_string().contains(TOKEN), "{answer}");
            assert_eq!(label_writes(holder), []);
            assert_eq!(record(holder), None);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_waiting_run_is_marked_next_once() {
            let fleet = one_ready(&[]).await;
            let holder = &fleet[0];
            let (status, answer) = holder.post(&queue_path(), next()).await;
            assert_eq!(status, 409, "{answer}");
            assert_eq!(
                error_of(&answer),
                "the pull request is not waiting in the merge queue, so the pull request was not marked to merge next"
            );
            assert_eq!(record(holder), None);

            step(holder, format!("queue-joined {HEAD} press"));
            for already in [false, true] {
                let (status, answer) = holder.post(&queue_path(), next()).await;
                assert_eq!(status, 200, "{answer}");
                assert_eq!(answer["next"], json!(true), "{answer}");
                assert_eq!(answer["already"], json!(already), "{answer}");
                assert_eq!(record(holder).unwrap().next, [run_id()]);
            }

            finished(holder);
            let (status, answer) = holder.post(&queue_path(), next()).await;
            assert_eq!(status, 409, "{answer}");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_take_out_makes_the_label_when_the_repo_lacks_it_and_puts_it_on() {
            let fleet = one_ready(&["bug"]).await;
            let holder = &fleet[0];
            let (status, answer) = holder.post(&queue_path(), take_out()).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["out"], json!(true), "{answer}");
            assert_eq!(
                label_writes(holder),
                [
                    (Op::CreateLabel, OUT.to_owned()),
                    (Op::SetIssueLabel, format!("{PR} {OUT} true")),
                ]
            );
            assert_eq!(holder.hub.labels(REPO, PR), ["bug", OUT]);

            pull_with(holder, HEAD, &[]);
            let (status, answer) = holder.post(&queue_path(), take_out()).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(
                label_writes(holder).len(),
                3,
                "a label the repository has is not made again"
            );
            assert_eq!(holder.hub.labels(REPO, PR), [OUT]);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_take_out_github_refuses_is_not_done() {
            for op in [Op::CreateLabel, Op::SetIssueLabel] {
                let fleet = one_ready(&[]).await;
                let holder = &fleet[0];
                holder.hub.fail(op, 1);
                let (status, answer) = holder.post(&queue_path(), take_out()).await;
                assert!(status >= 400, "{op:?} {status} {answer}");
                assert!(
                    error_of(&answer)
                        .ends_with(", so the pull request was not taken out of the merge queue"),
                    "{op:?} {answer}"
                );
                assert_eq!(holder.hub.labels(REPO, PR), Vec::<String>::new());
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn try_again_is_stored_for_the_next_pass_to_take_once() {
            let fleet = machines(1).await;
            let holder = &fleet[0];
            held(holder, 3);
            let (status, answer) = holder.post(&again_path(), None).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["asked"], json!(true), "{answer}");
            assert!(record(holder).unwrap().try_again);
            let queue = holder.ledger(3).queue_records();
            assert!(queue.take_try_again(project_id()).unwrap());
            assert!(!queue.take_try_again(project_id()).unwrap());

            let unknown = format!("/api/projects/{}/merge-queue/try-again", other_project());
            let (status, answer) = holder.post(&unknown, None).await;
            assert_eq!(status, 404, "{answer}");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn every_ask_is_409_while_the_projects_queue_is_off() {
            for factory in [queued(MergeQueue::Off), None] {
                let fleet = fleet(1, &format!("https://github.com/{REPO}"), factory).await;
                let holder = &fleet[0];
                held(holder, 3);
                ready(holder, Some(HEAD));
                step(holder, format!("queue-joined {HEAD} press"));
                pull_with(holder, HEAD, &[OUT]);
                for (path, body, not_done) in [
                    (
                        queue_path(),
                        add(HEAD, &[]),
                        "was not added to the merge queue",
                    ),
                    (queue_path(), next(), "was not marked to merge next"),
                    (
                        queue_path(),
                        take_out(),
                        "was not taken out of the merge queue",
                    ),
                    (again_path(), None, "was not asked to try again"),
                ] {
                    let (status, answer) = holder.post(&path, body).await;
                    assert_eq!(status, 409, "{answer}");
                    let said = error_of(&answer);
                    assert!(
                        said.starts_with("the merge queue of this project is off, so "),
                        "{said}"
                    );
                    assert!(said.ends_with(not_done), "{said}");
                }
                assert_eq!(label_writes(holder), []);
                assert_eq!(record(holder), None);
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_body_that_is_none_of_the_three_asks_is_400() {
            let fleet = one_ready(&[]).await;
            let holder = &fleet[0];
            for body in [
                None,
                Some(json!({})),
                Some(json!({ "do": "leave" })),
                Some(json!({ "do": "add" })),
            ] {
                let (status, answer) = holder.post(&queue_path(), body).await;
                assert_eq!(status, 400, "{answer}");
            }
            assert_eq!(record(holder), None);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn nothing_is_done_when_the_secret_store_cannot_be_read() {
            let fleet = one_ready(&[OUT]).await;
            let holder = &fleet[0];
            step(holder, format!("queue-joined {HEAD} press"));
            holder.secrets.readable(false);
            for (path, body) in [
                (queue_path(), add(HEAD, &[])),
                (queue_path(), next()),
                (queue_path(), take_out()),
                (again_path(), None),
            ] {
                let (status, answer) = holder.post(&path, body).await;
                assert_eq!(status, 503, "{answer}");
            }
            assert_eq!(label_writes(holder), []);
            assert_eq!(record(holder), None);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_lease_lost_before_the_write_leaves_everything_as_it_was() {
            let fleet = one_ready(&[OUT]).await;
            let holder = &fleet[0];
            step(holder, format!("queue-joined {HEAD} press"));
            for (path, body, not_done) in [
                (
                    queue_path(),
                    add(HEAD, &[]),
                    "was not added to the merge queue",
                ),
                (queue_path(), next(), "was not marked to merge next"),
                (
                    queue_path(),
                    take_out(),
                    "was not taken out of the merge queue",
                ),
                (again_path(), None, "was not asked to try again"),
            ] {
                lost_after(holder, 1);
                let (status, answer) = holder.post(&path, body).await;
                assert_eq!(status, 409, "{answer}");
                let said = error_of(&answer);
                assert!(said.starts_with("the lease is lost"), "{said}");
                assert!(said.ends_with(not_done), "{said}");
            }
            assert_eq!(label_writes(holder), []);
            assert_eq!(record(holder), None);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_lease_lost_between_the_two_writes_says_which_was_made() {
            let fleet = one_ready(&[OUT]).await;
            let holder = &fleet[0];
            lost_after(holder, 2);
            let (status, answer) = holder.post(&queue_path(), add(HEAD, &[])).await;
            assert_eq!(status, 409, "{answer}");
            assert!(
                error_of(&answer).ends_with(
                    "the press was not stored and the pull request was not added to the merge queue; its label queue:out is off"
                ),
                "{answer}"
            );
            assert_eq!(holder.hub.labels(REPO, PR), Vec::<String>::new());
            assert_eq!(record(holder), None);

            lost_after(holder, 2);
            let (status, answer) = holder.post(&queue_path(), take_out()).await;
            assert_eq!(status, 409, "{answer}");
            assert_eq!(holder.hub.labels(REPO, PR), Vec::<String>::new());

            held(holder, 3);
            let (status, answer) = holder.post(&queue_path(), add(HEAD, &["title"])).await;
            assert_eq!(status, 200, "{answer}");
            lost_after(holder, 3);
            let (status, answer) = holder.post(&queue_path(), take_out()).await;
            assert_eq!(status, 409, "{answer}");
            assert!(
                error_of(&answer).ends_with(
                    "the pull request's label queue:out is on, but its press and its mark to merge next were not removed; take it out again to remove them"
                ),
                "{answer}"
            );
            assert_eq!(holder.hub.labels(REPO, PR), [OUT]);
            assert_eq!(record(holder).unwrap().presses, [press(HEAD, &["title"])]);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_take_out_removes_the_runs_press_and_its_next_mark() {
            let fleet = one_ready(&[]).await;
            let holder = &fleet[0];
            step(holder, format!("queue-joined {HEAD} press"));
            for body in [add(HEAD, &["title"]), next()] {
                let (status, answer) = holder.post(&queue_path(), body).await;
                assert_eq!(status, 200, "{answer}");
            }
            let (status, answer) = holder.post(&queue_path(), take_out()).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["out"], json!(true), "{answer}");
            assert_eq!(holder.hub.labels(REPO, PR), [OUT]);
            assert_eq!(
                record(holder),
                Some(QueueRecord::new(project_id(), 3)),
                "a later add must not find what was pressed before"
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_record_a_later_holder_wrote_refuses_every_ask_and_stays_as_it_is() {
            let fleet = one_ready(&[OUT]).await;
            let holder = &fleet[0];
            step(holder, format!("queue-joined {HEAD} press"));
            let later = MachineId::random();
            let theirs = QueueRecord {
                presses: vec![press(MOVED, &["body"])],
                ..QueueRecord::new(project_id(), 4)
            };
            let applied = holder
                .store
                .lock()
                .unwrap()
                .apply_factory(
                    &FactoryRecord {
                        owner: later,
                        version: 1,
                        body: FactoryBody::Queue(theirs.clone()),
                    },
                    later,
                )
                .unwrap();
            assert_eq!(applied, crate::store::Applied::Stored);
            for (path, body, said, labels) in [
                (
                    queue_path(),
                    add(HEAD, &[]),
                    "the press was not stored and the pull request was not added to the merge queue; its label queue:out is off",
                    &[][..],
                ),
                (queue_path(), next(), "was not marked to merge next", &[]),
                (again_path(), None, "was not asked to try again", &[]),
                (
                    queue_path(),
                    take_out(),
                    "the pull request's label queue:out is on, but its press and its mark to merge next were not removed; take it out again to remove them",
                    &[OUT],
                ),
            ] {
                let (status, answer) = holder.post(&path, body).await;
                assert_eq!(status, 409, "{answer}");
                assert!(error_of(&answer).ends_with(said), "{answer}");
                assert_eq!(holder.hub.labels(REPO, PR), labels);
            }
            assert_eq!(record(holder), Some(theirs.clone()));
            assert_eq!(records(holder, later), [(1, theirs)]);
            assert_eq!(records(holder, holder.me), []);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_try_again_for_one_project_is_stored_by_its_holder_not_another_projects() {
            let url = format!("https://github.com/{REPO}");
            let fleet = fleet_of(
                2,
                &[
                    (project_id(), &url, queued(MergeQueue::Press)),
                    (other_project(), &url, queued(MergeQueue::Press)),
                ],
            )
            .await;
            let (first, second) = (&fleet[0], &fleet[1]);
            held(first, 3);
            first.write_status(holding(3, 4));
            second.hold_of(
                other_project(),
                REPO,
                LeaseState::Held { generation: 3 },
                Arc::new(AlwaysHeld(3)),
            );
            second.write_status(FactoryStatus {
                project: other_project(),
                ..holding(3, 4)
            });
            until(|| {
                first.statuses_of(other_project()).len() == 1
                    && second.statuses_of(project_id()).len() == 1
            })
            .await;

            let path = format!("/api/projects/{}/merge-queue/try-again", other_project());
            let (status, answer) = first.post(&path, None).await;
            assert_eq!(status, 200, "{answer}");
            let stored: Vec<QueueRecord> = records(second, second.me)
                .into_iter()
                .map(|(_, record)| record)
                .collect();
            assert_eq!(
                stored,
                [QueueRecord {
                    try_again: true,
                    stops: Vec::new(),
                    ..QueueRecord::new(other_project(), 3)
                }]
            );
            assert_eq!(records(first, first.me), []);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_ask_elsewhere_is_carried_to_the_lease_holder() {
            let fleet = machines(2).await;
            let (first, second) = (&fleet[0], &fleet[1]);
            for (path, body, said) in [
                (
                    queue_path(),
                    add(HEAD, &[]),
                    "was not added to the merge queue",
                ),
                (queue_path(), next(), "was not marked to merge next"),
                (
                    queue_path(),
                    take_out(),
                    "was not taken out of the merge queue",
                ),
                (again_path(), None, "was not asked to try again"),
            ] {
                let (status, answer) = second.post(&path, body).await;
                assert_eq!(status, 409, "{answer}");
                assert!(
                    error_of(&answer).contains("no machine is known"),
                    "{answer}"
                );
                assert!(error_of(&answer).contains(said), "{answer}");
            }

            held(first, 3);
            ready(first, Some(HEAD));
            step(first, format!("queue-joined {HEAD} press"));
            pull_with(first, HEAD, &[]);
            first.write_status(holding(3, 4));
            until(|| second.statuses_of(project_id()).len() == 1).await;
            for (path, body) in [
                (queue_path(), add(HEAD, &["title"])),
                (queue_path(), next()),
                (again_path(), None),
            ] {
                let (status, answer) = second.post(&path, body).await;
                assert_eq!(status, 200, "{answer}");
            }
            assert_eq!(
                record(first),
                Some(QueueRecord {
                    next: vec![run_id()],
                    presses: vec![press(HEAD, &["title"])],
                    try_again: true,
                    stops: Vec::new(),
                    ..QueueRecord::new(project_id(), 3)
                })
            );
            let (status, answer) = second.post(&queue_path(), take_out()).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(
                record(first),
                Some(QueueRecord {
                    try_again: true,
                    stops: Vec::new(),
                    ..QueueRecord::new(project_id(), 3)
                })
            );
            assert_eq!(first.hub.labels(REPO, PR), [OUT]);
            assert_eq!(label_writes(second), []);
            assert_eq!(records(second, second.me), []);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_new_holder_reads_the_firsts_press_and_mark_and_writes_its_own_record() {
            let fleet = machines(2).await;
            let (first, second) = (&fleet[0], &fleet[1]);
            held(first, 3);
            ready(first, Some(HEAD));
            step(first, format!("queue-joined {HEAD} press"));
            pull_with(first, HEAD, &[]);
            for body in [add(HEAD, &["title"]), next()] {
                let (status, answer) = first.post(&queue_path(), body).await;
                assert_eq!(status, 200, "{answer}");
            }
            let firsts = records(first, first.me);
            assert_eq!(firsts.len(), 1);
            until(|| records(second, first.me) == firsts).await;

            first.hold(
                LeaseState::HeldBy {
                    machine: second.me,
                    generation: 4,
                },
                Arc::new(Lost),
            );
            held(second, 4);
            let asked = QueueRecord {
                next: vec![run_id()],
                presses: vec![press(HEAD, &["title"])],
                ..QueueRecord::new(project_id(), 3)
            };
            assert_eq!(record(second), Some(asked.clone()));
            let (status, answer) = second.post(&again_path(), None).await;
            assert_eq!(status, 200, "{answer}");

            let seconds = records(second, second.me);
            assert_eq!(seconds.len(), 1);
            assert_eq!(
                seconds[0].1,
                QueueRecord {
                    generation: 4,
                    try_again: true,
                    stops: Vec::new(),
                    ..asked
                }
            );
            until(|| records(first, second.me) == seconds).await;
            assert_eq!(records(first, first.me), firsts);
            assert_eq!(records(second, first.me), firsts);
            assert_eq!(record(first), Some(seconds[0].1.clone()));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_settings_edit_that_does_not_name_the_queue_keeps_its_setting() {
            let stored = Some(ProjectFactory {
                release_manager: false,
                ..queued(MergeQueue::Auto).unwrap()
            });
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), stored).await;
            let alone = &fleet[0];
            let (status, answer) = alone
                .post(
                    &project_path(),
                    Some(json!({ "on": false, "paused": true, "login": "softfac-bot" })),
                )
                .await;
            assert_eq!(status, 200, "{answer}");
            until(|| factory_of(alone).is_some_and(|factory| factory.paused)).await;
            let kept = factory_of(alone).unwrap();
            assert_eq!(kept.merge_queue, MergeQueue::Auto);
            assert!(!kept.release_manager);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_pause_sent_from_a_copy_behind_the_acting_machines_keeps_the_acting_machines_queue()
         {
            let fleet = machines(2).await;
            let (acting, behind) = (&fleet[0], &fleet[1]);
            until(|| behind.peers.online().contains(&acting.me)).await;
            assert_eq!(behind.coordinator.acting().await.unwrap(), acting.me);
            let mut newer = acting.settings();
            newer.seq += 1;
            let at = Stamp {
                seq: newer.seq,
                by: acting.me,
            };
            for key in [
                SettingKey::ProjectFactory(project_id()),
                SettingKey::ProjectQueue(project_id()),
            ] {
                newer.stamps.insert(StampKey::Setting(key), at);
            }
            let chosen = ProjectFactory {
                release_manager: false,
                ..queued(MergeQueue::Auto).unwrap()
            };
            newer.project_factory.insert(project_id(), chosen.clone());
            assert!(acting.store.lock().unwrap().apply_settings(newer).unwrap());
            assert_eq!(factory_of(behind), queued(MergeQueue::Press));

            let (status, answer) = behind
                .post(
                    &project_path(),
                    Some(json!({ "on": true, "paused": true, "logins": chosen.logins })),
                )
                .await;
            assert_eq!(status, 200, "{answer}");
            let kept = Some(ProjectFactory {
                paused: true,
                ..chosen
            });
            for machine in &fleet {
                until(|| factory_of(machine) == kept).await;
            }
        }
    }

    mod issue_labels_from_the_board {
        use super::*;
        use crate::factory::github::fake::{FakeIssue, Op};
        use crate::factory::github::{OtherKind, Retried, TrackerError};
        use crate::factory::pass::{POSTPONED, PRIORITY_HIGH};

        const ISSUE: u64 = 8;

        fn path() -> String {
            format!("/api/projects/{}/issues/{ISSUE}/labels", project_id().0)
        }

        fn held(machine: &Served, generation: u64) {
            machine.hold(
                LeaseState::Held { generation },
                Arc::new(AlwaysHeld(generation)),
            );
        }

        fn error_of(answer: &Value) -> String {
            answer["error"].as_str().unwrap_or_default().to_owned()
        }

        fn issue_with(machine: &Served, labels: &[&str]) {
            machine.hub.put_issue(
                REPO,
                ISSUE,
                FakeIssue {
                    title: "t".into(),
                    labels: labels.iter().map(|label| label.to_string()).collect(),
                    ..FakeIssue::default()
                },
            );
        }

        fn labels(machine: &Served) -> Vec<String> {
            machine.hub.labels(REPO, ISSUE)
        }

        struct Refusing {
            hub: Arc<FakeGitHub>,
            refuses: &'static str,
            error: fn() -> TrackerError,
            races: bool,
        }

        impl Refusing {
            fn hub(&self) -> &FakeGitHub {
                &self.hub
            }
        }

        impl Tracker for Refusing {
            crate::factory::github::forward_tracker!(hub => label_writes, snapshot, list_issues, issue, issue_labels, approval, claimed_approval, text_check, text_edited_since, merged_hold, open_blockers, text_blockers, activity_since, pr_feedback, pull_request, pull_request_text, pull_request_summary, open_pull_requests_on_head, branch_merged, open_pull_requests_closing, checks, pull_request_files, pull_request_change, actions_checks, branch_rules, ruleset, pull_to_merge, pull_head, workflow_run, review_state, instructor_wrote, squash_message, squash_merge, default_branch, branch_tip, file_at, set_state, assign, unassign, issue_comments, typed_comments, instructor_comments, create_issue_comment, create_pr_comment, edit_issue_comment, label_names, ensure_labels, mark_pr_ready, mark_pr_draft, put_file, open_pull_request, create_queue_ref, delete_queue_ref, merge_into_queue_ref, commit_tree, set_pull_label, commit_shape, tree_links, compare_commits, has_pull_label, queue_refs, ref_checks, cancel_pull_runs, rerun_cancelled_pull_runs, cancel_queue_runs);

            fn retry_stuck(
                &self,
                repo: &str,
                issue: u64,
                approved_at: &str,
            ) -> Result<Retried, TrackerError> {
                Tracker::retry_stuck(self.hub(), repo, issue, approved_at)
            }

            fn merge_pull_request(
                &self,
                repo: &str,
                pull: u64,
                sha: &str,
                may_send: &mut dyn FnMut() -> bool,
            ) -> Result<bool, TrackerError> {
                Tracker::merge_pull_request(self.hub(), repo, pull, sha, may_send)
            }

            fn set_issue_label(
                &self,
                repo: &str,
                issue: u64,
                label: &str,
                on: bool,
            ) -> Result<(), TrackerError> {
                if label == self.refuses {
                    return Err((self.error)());
                }
                Tracker::set_issue_label(self.hub(), repo, issue, label, on)
            }

            fn create_label(
                &self,
                repo: &str,
                name: &str,
                color: &str,
                description: &str,
            ) -> Result<(), TrackerError> {
                if self.races {
                    self.hub.put_repo_label(repo, name);
                }
                Tracker::create_label(self.hub(), repo, name, color, description)
            }
        }

        fn refusing(machine: &Served, refuses: &'static str, error: fn() -> TrackerError) {
            let tracker: Arc<dyn Tracker> = Arc::new(Refusing {
                hub: machine.hub.clone(),
                refuses,
                error,
                races: false,
            });
            *machine.tracker.lock().unwrap() = Some(tracker);
        }

        fn racing(machine: &Served) {
            let tracker: Arc<dyn Tracker> = Arc::new(Refusing {
                hub: machine.hub.clone(),
                refuses: "",
                error: || TrackerError::Other {
                    kind: OtherKind::Failed,
                    message: "unused".to_owned(),
                },
                races: true,
            });
            *machine.tracker.lock().unwrap() = Some(tracker);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_holder_adds_and_removes_priority_high_and_postponed() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            issue_with(holder, &["bug"]);

            let (status, answer) = holder
                .post(&path(), Some(json!({"priority": "high"})))
                .await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(labels(holder), ["bug", "priority:high"]);
            let (status, answer) = holder
                .post(&path(), Some(json!({"priority": "normal"})))
                .await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(labels(holder), ["bug"]);
            let (status, answer) = holder.post(&path(), Some(json!({"postponed": true}))).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(labels(holder), ["bug", "postponed"]);
            let (status, answer) = holder
                .post(&path(), Some(json!({"postponed": false})))
                .await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(labels(holder), ["bug"]);
            assert_eq!(holder.hub.label_writes(REPO), 4);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn both_fields_in_one_body_make_both_changes() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            issue_with(holder, &["priority:high"]);
            let (status, answer) = holder
                .post(
                    &path(),
                    Some(json!({"priority": "normal", "postponed": true})),
                )
                .await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(labels(holder), ["postponed"]);
            assert_eq!(holder.hub.label_writes(REPO), 2);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn adding_a_label_the_issue_has_or_removing_one_it_lacks_is_200_and_writes_nothing() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            issue_with(holder, &["priority:high"]);
            let (status, answer) = holder
                .post(
                    &path(),
                    Some(json!({"priority": "high", "postponed": false})),
                )
                .await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(labels(holder), ["priority:high"]);
            assert_eq!(holder.hub.label_writes(REPO), 0);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_body_with_neither_field_or_another_value_is_400_and_writes_nothing() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            issue_with(holder, &["bug"]);
            for body in [
                Some(json!({})),
                Some(json!({"priority": "urgent"})),
                Some(json!({"postponed": "yes"})),
                Some(json!("not an object")),
                None,
            ] {
                let (status, answer) = holder.post(&path(), body.clone()).await;
                assert_eq!(status, 400, "{body:?}: {answer}");
            }
            assert_eq!(labels(holder), ["bug"]);
            assert_eq!(holder.hub.label_writes(REPO), 0);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_project_not_in_settings_is_404() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            let unknown = format!(
                "/api/projects/{}/issues/{ISSUE}/labels",
                uuid::Uuid::from_u128(0x99)
            );
            let (status, answer) = holder
                .post(&unknown, Some(json!({"postponed": true})))
                .await;
            assert_eq!(status, 404, "{answer}");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_call_to_a_machine_that_is_not_the_holder_is_carried_to_the_holder_with_its_body()
        {
            let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
            let (holder, other) = (&fleet[0], &fleet[1]);
            held(holder, 3);
            holder.write_status(holding(3, 4));
            issue_with(holder, &["bug"]);
            issue_with(other, &["bug"]);
            until(|| other.statuses().len() == 1).await;

            let (status, answer) = other
                .post(
                    &path(),
                    Some(json!({"priority": "high", "postponed": true})),
                )
                .await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(labels(holder), ["bug", "priority:high", "postponed"]);
            assert_eq!(other.hub.calls(), [], "only the holder calls GitHub");
            assert_eq!(labels(other), ["bug"]);
            assert_eq!(
                holder.heard.lock().unwrap().clone(),
                [(path(), true, Some("application/json".to_owned()))],
                "the holder heard the call carried, as JSON"
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_machine_whose_lease_another_holds_carries_the_call_to_the_holder() {
            let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
            let (holder, other) = (&fleet[0], &fleet[1]);
            held(holder, 3);
            holder.write_status(holding(3, 4));
            other.hold(
                LeaseState::HeldBy {
                    machine: holder.me,
                    generation: 3,
                },
                Arc::new(AlwaysHeld(3)),
            );
            issue_with(holder, &["bug"]);
            issue_with(other, &["bug"]);
            until(|| other.statuses().len() == 1).await;

            let (status, answer) = other.post(&path(), Some(json!({"priority": "high"}))).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(labels(holder), ["bug", "priority:high"]);
            assert_eq!(other.hub.calls(), [], "only the holder calls GitHub");
            assert_eq!(labels(other), ["bug"]);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_call_already_carried_or_with_no_holder_is_409() {
            let fleet = fleet(2, &format!("https://github.com/{REPO}"), on()).await;
            let (first, second) = (&fleet[0], &fleet[1]);
            issue_with(first, &["bug"]);
            issue_with(second, &["bug"]);
            let (status, answer) = second.post(&path(), Some(json!({"postponed": true}))).await;
            assert_eq!(status, 409, "{answer}");
            assert!(
                error_of(&answer).contains("no machine is known to hold the lease"),
                "{answer}"
            );
            held(second, 1);
            second.write_status(holding(1, 1));
            until(|| first.statuses().len() == 1).await;
            let (status, body) = first
                .send(
                    "POST",
                    &path(),
                    Some(json!({"postponed": true})),
                    &[(CARRIED, "1")],
                )
                .await;
            assert_eq!(status, 409, "{body}");
            assert!(body.contains("lease"), "{body}");
            assert_eq!(first.hub.calls(), []);
            assert_eq!(labels(second), ["bug"], "the carried call went no further");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_tracker_refusal_is_answered_as_a_merges_is_with_the_token_hidden() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            issue_with(holder, &["bug"]);
            refusing(holder, POSTPONED, || TrackerError::Other {
                kind: OtherKind::Failed,
                message: format!("gh issue edit refused for credential {TOKEN}"),
            });
            let (status, body) = holder
                .send("POST", &path(), Some(json!({"postponed": true})), &[])
                .await;
            assert_eq!(status, 502, "{body}");
            assert!(!body.contains(TOKEN), "{body}");
            assert!(
                body.contains("gh issue edit refused for credential ***"),
                "{body}"
            );
            assert_eq!(labels(holder), ["bug"]);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_refused_postponed_write_after_the_priority_change_names_the_change_made() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            issue_with(holder, &["bug"]);
            refusing(holder, POSTPONED, || TrackerError::Other {
                kind: OtherKind::Failed,
                message: "gh issue edit refused".to_owned(),
            });
            let (status, answer) = holder
                .post(
                    &path(),
                    Some(json!({"priority": "high", "postponed": true})),
                )
                .await;
            assert_eq!(status, 502, "{answer}");
            assert_eq!(
                error_of(&answer),
                "gh issue edit refused, so postponed was not added; the issue has \
                 priority:high, as asked"
            );
            assert_eq!(labels(holder), ["bug", "priority:high"]);
            assert_eq!(holder.hub.label_writes(REPO), 1);

            issue_with(holder, &["bug", "priority:high"]);
            let (status, answer) = holder
                .post(
                    &path(),
                    Some(json!({"priority": "normal", "postponed": false})),
                )
                .await;
            assert_eq!(status, 502, "{answer}");
            assert!(
                error_of(&answer).ends_with(
                    ", so postponed was not removed; the issue does not have priority:high, \
                     as asked"
                ),
                "{answer}"
            );
            assert_eq!(labels(holder), ["bug"]);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_unreadable_secret_store_is_503_and_writes_nothing() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            issue_with(holder, &["bug"]);
            holder.secrets.readable(false);
            let (status, answer) = holder.post(&path(), Some(json!({"postponed": true}))).await;
            assert_eq!(status, 503, "{answer}");
            assert!(
                error_of(&answer)
                    .starts_with("the secret store could not be read, so nothing was done"),
                "{answer}"
            );
            assert_eq!(holder.hub.calls(), []);
            assert_eq!(labels(holder), ["bug"]);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_repo_that_lacks_a_label_being_added_gets_it_created_first() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            issue_with(holder, &["bug"]);
            let (status, answer) = holder
                .post(
                    &path(),
                    Some(json!({"priority": "high", "postponed": true})),
                )
                .await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(labels(holder), ["bug", "priority:high", "postponed"]);
            assert_eq!(holder.hub.repo_labels(REPO), ["priority:high", "postponed"]);
            assert_eq!(
                holder
                    .hub
                    .writes()
                    .into_iter()
                    .filter(|(op, _)| *op == Op::CreateLabel)
                    .count(),
                2
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_label_the_repo_has_in_any_case_or_one_being_removed_is_not_created() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            issue_with(holder, &["bug"]);
            holder.hub.put_repo_label(REPO, "Postponed");
            let (status, answer) = holder
                .post(
                    &path(),
                    Some(json!({"priority": "normal", "postponed": true})),
                )
                .await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(labels(holder), ["bug", "postponed"]);
            assert_eq!(holder.hub.repo_labels(REPO), ["Postponed"]);
            assert!(
                !holder
                    .hub
                    .calls()
                    .iter()
                    .any(|(op, _)| *op == Op::CreateLabel),
                "{:?}",
                holder.hub.calls()
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_machine_holding_another_project_on_the_same_repo_carries_the_call() {
            let url = format!("https://github.com/{REPO}");
            let fleet = fleet_of(
                2,
                &[(project_id(), &url, on()), (other_project(), &url, on())],
            )
            .await;
            let (holder, other) = (&fleet[0], &fleet[1]);
            held(holder, 3);
            holder.write_status(holding(3, 4));
            other.hold_of(
                other_project(),
                REPO,
                LeaseState::Held { generation: 3 },
                Arc::new(AlwaysHeld(3)),
            );
            issue_with(holder, &["bug"]);
            issue_with(other, &["bug"]);
            until(|| other.statuses().len() == 1).await;

            let (status, answer) = other.post(&path(), Some(json!({"postponed": true}))).await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(labels(holder), ["bug", "postponed"]);
            assert_eq!(other.hub.calls(), [], "only the holder calls GitHub");
            assert_eq!(labels(other), ["bug"]);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_refused_priority_write_is_answered_with_the_trackers_reason_alone() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            issue_with(holder, &["bug"]);
            refusing(holder, PRIORITY_HIGH, || TrackerError::Other {
                kind: OtherKind::Failed,
                message: "gh issue edit refused".to_owned(),
            });
            let (status, answer) = holder
                .post(
                    &path(),
                    Some(json!({"priority": "high", "postponed": true})),
                )
                .await;
            assert_eq!(status, 502, "{answer}");
            assert_eq!(error_of(&answer), "gh issue edit refused");
            assert_eq!(labels(holder), ["bug"]);
            assert_eq!(holder.hub.label_writes(REPO), 0);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_unchanged_priority_and_a_refused_postponed_removal_claim_no_change() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            issue_with(holder, &["bug", "priority:high", "postponed"]);
            refusing(holder, POSTPONED, || TrackerError::Other {
                kind: OtherKind::Failed,
                message: "gh issue edit refused".to_owned(),
            });
            let (status, answer) = holder
                .post(
                    &path(),
                    Some(json!({"priority": "high", "postponed": false})),
                )
                .await;
            assert_eq!(status, 502, "{answer}");
            assert_eq!(
                error_of(&answer),
                "gh issue edit refused, so postponed was not removed; the issue has \
                 priority:high, as asked"
            );
            assert_eq!(labels(holder), ["bug", "priority:high", "postponed"]);
            assert_eq!(holder.hub.label_writes(REPO), 0);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_label_another_call_created_after_the_list_is_used_as_it_is() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            issue_with(holder, &["bug"]);
            racing(holder);
            let (status, answer) = holder
                .post(
                    &path(),
                    Some(json!({"priority": "high", "postponed": true})),
                )
                .await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(labels(holder), ["bug", "priority:high", "postponed"]);
            assert_eq!(holder.hub.repo_labels(REPO), ["priority:high", "postponed"]);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_call_for_one_project_is_carried_to_its_holder_not_another_projects() {
            let url = format!("https://github.com/{REPO}");
            let fleet = fleet_of(
                2,
                &[(project_id(), &url, on()), (other_project(), &url, on())],
            )
            .await;
            let (first, second) = (&fleet[0], &fleet[1]);
            held(first, 3);
            first.write_status(holding(3, 4));
            second.hold_of(
                other_project(),
                REPO,
                LeaseState::Held { generation: 3 },
                Arc::new(AlwaysHeld(3)),
            );
            second.write_status(FactoryStatus {
                project: other_project(),
                ..holding(3, 4)
            });
            issue_with(first, &["bug"]);
            issue_with(second, &["bug"]);
            until(|| {
                first.statuses_of(other_project()).len() == 1
                    && second.statuses_of(project_id()).len() == 1
            })
            .await;

            let (status, answer) = first
                .post(
                    &format!("/api/projects/{}/issues/{ISSUE}/labels", other_project().0),
                    Some(json!({"postponed": true})),
                )
                .await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(labels(second), ["bug", "postponed"]);
            assert_eq!(
                first.hub.calls(),
                [],
                "only the project's holder calls GitHub"
            );
            assert_eq!(labels(first), ["bug"]);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_holder_with_no_github_credential_is_409_and_writes_nothing() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), on()).await;
            let holder = &fleet[0];
            held(holder, 3);
            issue_with(holder, &["bug"]);
            *holder.tracker.lock().unwrap() = None;
            let (status, answer) = holder.post(&path(), Some(json!({"postponed": true}))).await;
            assert_eq!(status, 409, "{answer}");
            assert_eq!(
                error_of(&answer),
                format!(
                    "this machine holds no GitHub credential for {REPO}, so the labels were not set"
                )
            );
            assert_eq!(holder.hub.calls(), []);
            assert_eq!(labels(holder), ["bug"]);
        }
    }

    mod login_underscore {
        use super::*;

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn logins_with_an_underscore_are_stored_and_a_sent_arbiter_is_not() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), None).await;
            let alone = &fleet[0];
            let (status, answer) = alone
                .post(
                    &project_path(),
                    Some(json!({
                        "on": true, "paused": false,
                        "logins": ["octo_acme"], "arbiter": "rev_bot",
                    })),
                )
                .await;
            assert_eq!(status, 200, "{answer}");
            assert_eq!(answer["factory"]["logins"], json!(["octo_acme"]));
            assert!(answer["factory"].get("arbiter").is_none(), "{answer}");
            until(|| {
                factory_of(alone).is_some_and(|f| f.logins == ["octo_acme"] && f.arbiter.is_empty())
            })
            .await;
        }
    }

    mod answered_on_the_board {
        use foundry_proto::factory::AnswerKind;

        use super::*;
        use crate::factory::arbiter;
        use crate::factory::decision::{
            self, About, Asked, Choice, ChoiceKind, Decided, Question, SEND_BACK,
            is_answered_comment,
        };
        use crate::factory::github::fake::{DirectorCall, FakeIssue, Op, approval_history};
        use crate::factory::ledger::events::Outcome;
        use crate::factory::ledger::steps::Step;
        use crate::factory::runs::{Stop, StuckCode, StuckStop, recorded_reason};
        use crate::factory::worker::{LeaseLost, Lost};
        use foundry_proto::factory::GivenAnswer;
        use foundry_proto::messages::RUN_ANSWER_SINCE;
        use std::sync::atomic::{AtomicUsize, Ordering};

        const HEAD: &str = "89abcdef0123456789abcdef0123456789abcdef";
        const APPROVED: &str = "2026-12-01T00:00:00Z";
        const DIRECTOR: &str = "para-director";
        const ISSUE: u64 = 8;
        const PR: u64 = 12;

        fn path(route: &str) -> String {
            format!("/api/factory/runs/{}/{route}", run_id())
        }

        fn write(machine: &Served, event: &Event) {
            machine
                .ledger(3)
                .write(&run_id(), event, &Cause::new(CauseStep::Gate, "test"))
                .unwrap();
        }

        fn step(machine: &Served, step: &Step) {
            write(
                machine,
                &Event::StepChanged {
                    step: step.to_string(),
                },
            );
        }

        fn asked() -> Asked {
            Asked {
                k: 1,
                head: HEAD.into(),
                pr: PR,
                url: pull(),
                questions: vec![
                    Question {
                        id: "F1".into(),
                        text: "Should the draft be kept for good?".into(),
                        choices: vec![
                            Choice {
                                kind: ChoiceKind::Settle,
                                text: "Keep the change as it is.".into(),
                            },
                            Choice {
                                kind: ChoiceKind::Fix,
                                text: "Delete the draft after a day.".into(),
                            },
                        ],
                    },
                    Question {
                        id: "F2".into(),
                        text: "Is the slow path worth a test?".into(),
                        choices: vec![Choice {
                            kind: ChoiceKind::Fix,
                            text: SEND_BACK.into(),
                        }],
                    },
                ],
                decided: vec![Decided {
                    id: "F3".into(),
                    stands: false,
                    reason: "The test is there.".into(),
                }],
                about: vec![About {
                    id: "F1".into(),
                    site: "src/draft.rs:7".into(),
                    title: "The draft is lost.".into(),
                    reasoning: "The issue does not say how long.".into(),
                    objection: "The issue asks for one day.".into(),
                }],
                report: "I dispute F1 and F2.".into(),
            }
        }

        fn pull() -> String {
            format!("https://github.com/{REPO}/pull/{PR}")
        }

        fn the_issue(machine: &Served, label: &str, edits: &[(&str, &str)]) {
            machine.hub.put_issue(
                REPO,
                ISSUE,
                FakeIssue {
                    title: "Keep the draft".into(),
                    body: "The brief.".into(),
                    labels: vec![label.into()],
                    history: approval_history(APPROVED, "softfac-bot", edits),
                    ..FakeIssue::default()
                },
            );
        }

        fn unsure(machine: &Served) {
            unsure_of(machine, &asked());
        }

        fn unsure_of(machine: &Served, asked: &Asked) {
            machine.hold(LeaseState::Held { generation: 3 }, Arc::new(AlwaysHeld(3)));
            machine.hub.set_director(Some(DIRECTOR));
            machine.hub.set_tip(REPO, "main", HEAD);
            machine.hub.put_file(
                REPO,
                ".dw/config.yml",
                HEAD,
                "factory:\n  instructors: [softfac-bot]\n  base: main\n  provision: []\n  \
                 gate: [cargo test]\n  limits: { minutes: 90, gate_retries: 2 }\n  autonomy: pr\n",
            );
            the_issue(machine, "factory:stuck", &[]);
            building_run(machine, 3);
            step(
                machine,
                &Step::Approved {
                    at: APPROVED.into(),
                },
            );
            write(
                machine,
                &Event::PrOpened {
                    pr: PR,
                    url: pull(),
                },
            );
            step(
                machine,
                &Step::DirectorAsked {
                    asked: serde_json::to_string(asked).unwrap(),
                },
            );
            let stop = Stop::new("the Director is unsure");
            step(
                machine,
                &Step::StuckStop {
                    decision: serde_json::to_string(&StuckStop {
                        code: StuckCode::ArbiterUnsure,
                        stop: stop.clone(),
                    })
                    .unwrap(),
                },
            );
            write(
                machine,
                &Event::Stuck {
                    reason: recorded_reason(&stop),
                    branch: None,
                    commits_ahead: None,
                },
            );
            let end = Cause::new(CauseStep::Gate, "test");
            machine
                .ledger(3)
                .finish(&run_id(), Outcome::Stuck, None, None, &end, None)
                .unwrap();
        }

        fn directed(director: &str) -> Option<ProjectFactory> {
            on().map(|factory| ProjectFactory {
                director: director.into(),
                ..factory
            })
        }

        async fn waiting_with(director: &str) -> Vec<Served> {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), directed(director)).await;
            unsure(&fleet[0]);
            reviews(&fleet[0]);
            fleet
        }

        fn reviews(machine: &Served) {
            reviews_as(machine, machine.me);
        }

        fn reviews_as(machine: &Served, owner: MachineId) {
            use foundry_proto::factory::MachineHeld;
            use foundry_proto::record::{AnyRecord, MachineSample, Record};
            let mut store = machine.store.lock().unwrap();
            let (version, held_version) = if owner == machine.me {
                (
                    store.own_next_version().unwrap(),
                    store.own_next_factory_version().unwrap(),
                )
            } else {
                (1, 1)
            };
            let sample = AnyRecord::MachineSample(Record {
                owner,
                version,
                deleted: false,
                body: MachineSample::fixture(),
            });
            store.apply(&sample, owner).unwrap();
            let held = FactoryRecord {
                owner,
                version: held_version,
                body: FactoryBody::Held(MachineHeld {
                    logins: vec!["softfac-bot".into()],
                    skill: true,
                    review: true,
                    sandbox: Some(true),
                    ..Default::default()
                }),
            };
            store.apply_factory(&held, owner).unwrap();
        }

        async fn waiting() -> Vec<Served> {
            waiting_with(DIRECTOR).await
        }

        fn both() -> Value {
            json!({ "answers": [
                { "id": "F1", "kind": "settle", "text": "Keep the change as it is." },
                { "id": "F2", "kind": "fix", "text": "Add the slow test." },
            ] })
        }

        async fn show(machine: &Served) -> (u16, Value) {
            machine.post(&path("decision"), Some(json!({}))).await
        }

        async fn go_on(machine: &Served) -> (u16, Value) {
            machine.post(&path("answer"), Some(both())).await
        }

        async fn retry(machine: &Served) -> (u16, Value) {
            machine.post(&path("answer"), Some(json!({}))).await
        }

        fn posts(machine: &Served) -> Vec<String> {
            machine
                .hub
                .director_calls()
                .into_iter()
                .filter_map(|call| match call {
                    DirectorCall::Post {
                        login,
                        repo,
                        issue,
                        text,
                    } => {
                        assert_eq!((login.as_str(), repo.as_str(), issue), (DIRECTOR, REPO, PR));
                        Some(text)
                    }
                    DirectorCall::MoveLabel { .. } => None,
                })
                .collect()
        }

        fn resumes(machine: &Served) -> usize {
            machine
                .hub
                .calls()
                .iter()
                .filter(|(op, _)| *op == Op::RetryStuck)
                .count()
        }

        fn is_ready(machine: &Served) -> bool {
            machine.hub.labels(REPO, ISSUE) == ["factory:ready"]
        }

        fn stored(machine: &Served) -> bool {
            machine
                .store
                .lock()
                .unwrap()
                .run_answer(&run_id())
                .unwrap()
                .is_some()
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_question_is_shown_with_all_a_person_needs_to_answer_it() {
            let fleet = waiting().await;
            let (status, shown) = show(&fleet[0]).await;
            assert_eq!(status, 200, "{shown}");
            assert_eq!(
                shown,
                json!({
                    "issue": 8,
                    "issue_url": format!("https://github.com/{REPO}/issues/8"),
                    "pr": 12,
                    "pr_url": pull(),
                    "questions": [
                        {
                            "id": "F1",
                            "question": "Should the draft be kept for good?",
                            "site": "src/draft.rs:7",
                            "title": "The draft is lost.",
                            "reasoning": "The issue does not say how long.",
                            "objection": "The issue asks for one day.",
                            "choices": [
                                { "kind": "settle", "text": "Keep the change as it is.", "needs_text": false },
                                { "kind": "fix", "text": "Delete the draft after a day.", "needs_text": false },
                            ],
                            "lines": [
                                "settle F1: Keep the change as it is.",
                                "fix F1: Delete the draft after a day.",
                                "settle F1: <reason>",
                                "fix F1: <instruction>",
                            ],
                        },
                        {
                            "id": "F2",
                            "question": "Is the slow path worth a test?",
                            "choices": [{ "kind": "fix", "text": SEND_BACK, "needs_text": true }],
                            "lines": ["fix F2: <instruction>", "settle F2: <reason>"],
                        },
                    ],
                    "decided": [
                        { "id": "F3", "ruling": "wrong", "reason": "The test is there." },
                    ],
                    "report": "I dispute F1 and F2.",
                })
            );
            assert!(posts(&fleet[0]).is_empty());
        }

        fn recorded_cases() -> Vec<Value> {
            let shared: Value = serde_json::from_str(include_str!(
                "../../../../web/src/recorded_decision_cases.json"
            ))
            .unwrap();
            let cases = shared["cases"].as_array().unwrap().clone();
            assert_eq!(cases.len(), 4);
            cases
        }

        fn asked_in(case: &Value) -> Asked {
            let told = |field: &str| case[field].as_str().unwrap();
            let director = told("director");
            let disputed: Vec<String> = director
                .lines()
                .filter_map(|line| line.strip_prefix("FACTORY-RULING: "))
                .map(|line| line.split(' ').next().unwrap().to_string())
                .collect();
            let ruled = arbiter::rulings(director, &disputed);
            let said = case["told"]["report"].as_str().unwrap();
            Asked {
                questions: decision::questions(director, &ruled),
                decided: decision::decided(&ruled),
                about: decision::about(&ruled, &[told("finding").to_string()], said),
                report: decision::report(said),
                ..asked()
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn the_board_is_told_what_the_shared_recorded_cases_say() {
            for case in recorded_cases() {
                let fleet =
                    fleet(1, &format!("https://github.com/{REPO}"), directed(DIRECTOR)).await;
                unsure_of(&fleet[0], &asked_in(&case));
                let (status, shown) = show(&fleet[0]).await;
                assert_eq!(status, 200, "{shown}");
                for field in ["questions", "decided", "report"] {
                    assert_eq!(
                        shown[field], case["told"][field],
                        "{} {field}",
                        case["issue"]
                    );
                }
                let names = |told: &Value| -> Vec<String> {
                    told.as_object().unwrap().keys().cloned().collect()
                };
                assert_eq!(names(&shown), names(&case["told"]), "{}", case["issue"]);
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn each_recorded_case_is_answered_from_the_board_and_resumed() {
            for case in recorded_cases() {
                let question = &case["told"]["questions"][0];
                let id = question["id"].as_str().unwrap();
                for choice in question["choices"].as_array().unwrap() {
                    let kind = choice["kind"].as_str().unwrap();
                    let text = match choice["needs_text"].as_bool().unwrap() {
                        true => "Widen the change.",
                        false => choice["text"].as_str().unwrap(),
                    };
                    let fleet =
                        fleet(1, &format!("https://github.com/{REPO}"), directed(DIRECTOR)).await;
                    unsure_of(&fleet[0], &asked_in(&case));
                    let sent = json!({ "answers": [{ "id": id, "kind": kind, "text": text }] });
                    let (status, shown) = fleet[0].post(&path("answer"), Some(sent)).await;
                    assert_eq!(status, 200, "{shown}");
                    assert_eq!(shown["given"]["resumed"], true, "{shown}");
                    let posts = posts(&fleet[0]);
                    assert_eq!(posts.len(), 1, "{posts:?}");
                    let line = format!("{kind} {id}: {text}");
                    assert!(
                        posts[0].lines().any(|posted| posted == line),
                        "{line} in {posts:?}"
                    );
                    assert!(is_ready(&fleet[0]), "{id} {kind}");
                }
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_answer_is_stored_then_posted_as_the_director_then_resumes_the_run() {
            let fleet = waiting().await;
            let (status, shown) = go_on(&fleet[0]).await;
            assert_eq!(status, 200, "{shown}");
            assert_eq!(shown["given"]["resumed"], true, "{shown}");
            assert_eq!(shown["given"]["working"], false, "{shown}");
            assert_eq!(shown["given"].get("failed"), None, "{shown}");
            let posts = posts(&fleet[0]);
            assert_eq!(posts.len(), 1, "{posts:?}");
            assert!(is_answered_comment(&run_id(), &posts[0]), "{}", posts[0]);
            let lines: Vec<&str> = posts[0].lines().collect();
            assert!(
                lines.contains(&"settle F1: Keep the change as it is."),
                "{posts:?}"
            );
            assert!(lines.contains(&"fix F2: Add the slow test."), "{posts:?}");
            assert_eq!(
                lines
                    .iter()
                    .filter(|line| line.starts_with("settle "))
                    .count(),
                1,
                "{posts:?}"
            );
            assert!(posts[0].contains(crate::factory::decision::NOT_EDITED));
            assert!(is_ready(&fleet[0]));
            let kept = fleet[0]
                .store
                .lock()
                .unwrap()
                .run_answer(&run_id())
                .unwrap()
                .unwrap();
            assert_eq!(kept.record.answers[0].kind, AnswerKind::Settle);
            assert_eq!(kept.record.answers[1].text, "Add the slow test.");
            assert!(kept.record.resumed && kept.record.posted.is_some());
            assert_eq!(
                shown["given"]["posted"].as_str().map(str::to_owned),
                kept.record.posted
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn the_issue_is_only_relabelled_and_never_edited() {
            let fleet = waiting().await;
            go_on(&fleet[0]).await;
            let writes: Vec<Op> = fleet[0]
                .hub
                .calls()
                .into_iter()
                .map(|(op, _)| op)
                .filter(|op| {
                    matches!(
                        op,
                        Op::DirectorPost
                            | Op::DirectorMoveLabel
                            | Op::PostComment
                            | Op::RetryStuck
                            | Op::SetState
                            | Op::Assign
                            | Op::Unassign
                    )
                })
                .collect();
            assert_eq!(writes, [Op::DirectorPost, Op::RetryStuck]);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_failed_post_says_so_and_a_retry_goes_on_without_the_answers() {
            let fleet = waiting().await;
            fleet[0].hub.fail(Op::DirectorPost, 1);
            let (status, shown) = go_on(&fleet[0]).await;
            assert_eq!(status, 200, "{shown}");
            assert_eq!(shown["given"]["failed"]["part"], "post", "{shown}");
            assert!(!is_ready(&fleet[0]), "nothing resumes before the post");
            assert_eq!(resumes(&fleet[0]), 0);
            let (_, again) = show(&fleet[0]).await;
            assert_eq!(again["given"]["failed"]["part"], "post", "{again}");
            let (status, shown) = retry(&fleet[0]).await;
            assert_eq!(status, 200, "{shown}");
            assert_eq!(shown["given"]["resumed"], true, "{shown}");
            assert_eq!(posts(&fleet[0]).len(), 1);
            assert!(is_ready(&fleet[0]));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_post_whose_answer_was_lost_is_found_and_not_made_twice() {
            let fleet = waiting().await;
            fleet[0].hub.lose(Op::DirectorPost, 1);
            let (_, shown) = go_on(&fleet[0]).await;
            assert_eq!(shown["given"]["failed"]["part"], "post", "{shown}");
            assert_eq!(posts(&fleet[0]).len(), 1);
            let (_, shown) = retry(&fleet[0]).await;
            assert_eq!(shown["given"]["resumed"], true, "{shown}");
            assert_eq!(posts(&fleet[0]).len(), 1);
            let id = fleet[0].hub.comments_on(REPO, PR)[0].id;
            assert_eq!(
                shown["given"]["posted"],
                format!("{}#issuecomment-{id}", pull())
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_failed_resume_says_so_and_a_retry_resumes_without_posting_again() {
            let fleet = waiting().await;
            fleet[0].hub.fail(Op::RetryStuck, 1);
            let (status, shown) = go_on(&fleet[0]).await;
            assert_eq!(status, 200, "{shown}");
            assert_eq!(shown["given"]["failed"]["part"], "resume", "{shown}");
            assert!(shown["given"]["posted"].is_string(), "{shown}");
            let (_, shown) = retry(&fleet[0]).await;
            assert_eq!(shown["given"]["resumed"], true, "{shown}");
            assert_eq!(posts(&fleet[0]).len(), 1);
            assert!(is_ready(&fleet[0]));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_resume_whose_answer_was_lost_counts_as_done_on_a_retry() {
            let fleet = waiting().await;
            fleet[0].hub.lose(Op::RetryStuck, 1);
            let (_, shown) = go_on(&fleet[0]).await;
            assert_eq!(shown["given"]["failed"]["part"], "resume", "{shown}");
            let (_, shown) = retry(&fleet[0]).await;
            assert_eq!(shown["given"]["resumed"], true, "{shown}");
            assert_eq!(posts(&fleet[0]).len(), 1);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_resume_of_a_changed_issue_fails_and_says_what_to_do() {
            let fleet = waiting().await;
            the_issue(
                &fleet[0],
                "factory:stuck",
                &[("2026-12-02T00:00:00Z", "a-stranger")],
            );
            let (_, shown) = go_on(&fleet[0]).await;
            assert_eq!(shown["given"]["failed"]["part"], "resume", "{shown}");
            assert_eq!(
                shown["given"]["failed"]["reason"],
                "the text of issue #8 is not as an instructor approved it, or that cannot be \
                 told: review the issue text, then apply factory:ready on GitHub"
            );
            assert!(!is_ready(&fleet[0]));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_resume_of_an_issue_a_person_took_off_the_factory_fails() {
            let fleet = waiting().await;
            fleet[0]
                .hub
                .set_labels(REPO, ISSUE, &["factory:needs-info"]);
            let (_, shown) = go_on(&fleet[0]).await;
            assert_eq!(
                shown["given"]["failed"],
                json!({
                    "part": "resume",
                    "reason": "issue #8 no longer carries factory:stuck: apply factory:ready on GitHub",
                })
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_second_answer_is_told_the_question_is_answered_and_posts_nothing() {
            let fleet = waiting().await;
            go_on(&fleet[0]).await;
            let (status, answer) = go_on(&fleet[0]).await;
            assert_eq!(status, 409, "{answer}");
            assert_eq!(
                answer["error"],
                format!(
                    "the question of run {} is already answered, so nothing more was posted",
                    run_id()
                )
            );
            assert_eq!(posts(&fleet[0]).len(), 1);
            assert_eq!(resumes(&fleet[0]), 1);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn two_answers_at_once_post_one() {
            let fleet = waiting().await;
            let (one, two) = tokio::join!(go_on(&fleet[0]), go_on(&fleet[0]));
            let mut both = [one.0, two.0];
            both.sort_unstable();
            assert_eq!(both, [200, 409], "{one:?} {two:?}");
            assert_eq!(posts(&fleet[0]).len(), 1);
            assert_eq!(resumes(&fleet[0]), 1);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_retry_of_a_finished_answer_does_nothing_more() {
            let fleet = waiting().await;
            go_on(&fleet[0]).await;
            let (status, shown) = retry(&fleet[0]).await;
            assert_eq!(status, 200, "{shown}");
            assert_eq!(shown["given"]["resumed"], true, "{shown}");
            assert_eq!(posts(&fleet[0]).len(), 1);
            assert_eq!(resumes(&fleet[0]), 1);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_retry_with_no_stored_answer_is_refused() {
            let fleet = waiting().await;
            let (status, answer) = retry(&fleet[0]).await;
            assert_eq!(status, 409, "{answer}");
            assert!(posts(&fleet[0]).is_empty());
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn with_no_way_to_post_it_says_why_and_gives_the_lines_and_stores_nothing() {
            for director in ["", DIRECTOR] {
                let fleet = waiting_with(director).await;
                fleet[0].hub.set_director(None);
                let (_, shown) = show(&fleet[0]).await;
                let why = shown["cannot_post"].as_str().unwrap_or_default().to_owned();
                assert!(!why.is_empty(), "{director:?}: {shown}");
                assert_eq!(
                    shown["questions"][0]["lines"][0],
                    "settle F1: Keep the change as it is."
                );
                let (status, shown) = go_on(&fleet[0]).await;
                assert_eq!(status, 200, "{shown}");
                assert_eq!(shown["cannot_post"], why, "{shown}");
                assert!(!stored(&fleet[0]));
                assert!(posts(&fleet[0]).is_empty());
                assert_eq!(resumes(&fleet[0]), 0);
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_blank_director_with_a_usable_connection_posts_the_boards_answer() {
            let fleet = waiting_with("").await;
            fleet[0].hub.set_director(Some(DIRECTOR));
            let (_, shown) = show(&fleet[0]).await;
            assert!(shown["cannot_post"].is_null(), "{shown}");
            let (status, shown) = go_on(&fleet[0]).await;
            assert_eq!(status, 200, "{shown}");
            assert!(shown["cannot_post"].is_null(), "{shown}");
            assert_eq!(shown["given"]["resumed"], true, "{shown}");
            assert!(stored(&fleet[0]));
            let posted = posts(&fleet[0]);
            assert_eq!(posted.len(), 1, "{posted:?}");
            assert!(
                posted[0].contains("settle F1: Keep the change as it is."),
                "{posted:?}"
            );
            assert_eq!(resumes(&fleet[0]), 1);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_blank_director_board_can_not_post_once_its_only_reader_has_been_gone_too_long() {
            let fleet = fleet(1, &format!("https://github.com/{REPO}"), directed("")).await;
            let served = &fleet[0];
            unsure(served);
            served.hub.set_director(Some(DIRECTOR));
            let reader = MachineId::random();
            reviews_as(served, reader);
            {
                let mut store = served.store.lock().unwrap();
                store
                    .note_factory_link(reader, foundry_proto::messages::REVIEW_SETTLES_SINCE)
                    .unwrap();
                let mut settings = store.settings().unwrap();
                settings.seq += 1;
                settings.machines.push(foundry_proto::settings::Machine {
                    id: reader,
                    name: "reader".into(),
                    address: String::new(),
                    key: Hex::default(),
                });
                store.apply_settings(settings).unwrap();
            }
            let gone = crate::factory::gate::MACHINE_GONE_AFTER;
            let offline_for = |span| served.leases.found_unreachable([(reader, span)].into());
            offline_for(gone - Duration::from_secs(1));
            let (_, shown) = show(served).await;
            assert!(shown["cannot_post"].is_null(), "{shown}");
            offline_for(gone);
            let (_, shown) = show(served).await;
            let why = shown["cannot_post"].as_str().unwrap_or_default();
            assert!(why.contains("REVIEW_SETTLES_SINCE"), "{shown}");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_director_login_that_instructs_the_factory_posts_nothing() {
            let fleet = waiting_with("softfac-bot").await;
            let (_, shown) = go_on(&fleet[0]).await;
            assert!(shown["cannot_post"].is_string(), "{shown}");
            assert!(!stored(&fleet[0]));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_answer_that_leaves_a_question_open_is_refused_and_stores_nothing() {
            let fleet = waiting().await;
            for (answers, why) in [
                (
                    json!([{ "id": "F1", "kind": "settle", "text": "Keep it." }]),
                    "answer every open question: F2 has none",
                ),
                (
                    json!([
                        { "id": "F1", "kind": "settle", "text": "Keep it." },
                        { "id": "F2", "kind": "fix", "text": " " },
                    ]),
                    "give the answer to F2 a text",
                ),
                (
                    json!([
                        { "id": "F1", "kind": "settle", "text": "Keep it." },
                        { "id": "F3", "kind": "fix", "text": "Redo it." },
                    ]),
                    "F3 is not one open question of this run, answered once",
                ),
            ] {
                let (status, answer) = fleet[0]
                    .post(&path("answer"), Some(json!({ "answers": answers })))
                    .await;
                assert_eq!(status, 422, "{answer}");
                assert_eq!(answer["error"], why);
                assert_eq!(answer["field"], "answers");
            }
            assert!(!stored(&fleet[0]));
            assert!(posts(&fleet[0]).is_empty());
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_run_a_later_attempt_replaced_takes_no_answer() {
            let fleet = waiting().await;
            replaced(&fleet[0]);
            for (status, answer) in [show(&fleet[0]).await, go_on(&fleet[0]).await] {
                assert_eq!(status, 409, "{answer}");
                assert_eq!(
                    answer["error"],
                    format!(
                        "run {} no longer waits for an answer, so nothing was posted",
                        run_id()
                    )
                );
            }
            assert!(!stored(&fleet[0]));
        }

        fn answer_stored(machine: &Served) {
            let given = |id: &str, kind, text: &str| GivenAnswer {
                id: id.into(),
                kind,
                text: text.into(),
            };
            machine
                .ledger(3)
                .run_answers()
                .answer(
                    &run_id(),
                    vec![
                        given("F1", AnswerKind::Settle, "Keep it."),
                        given("F2", AnswerKind::Fix, "Add it."),
                    ],
                )
                .unwrap();
        }

        fn post_recorded(machine: &Served) {
            machine
                .ledger(3)
                .run_answers()
                .posted(&run_id(), "https://github.com/a/b/pull/12#issuecomment-1")
                .unwrap();
        }

        fn replaced(machine: &Served) {
            let later = RunId::new(REPO, ISSUE, 2).unwrap();
            let step = Step::Approved {
                at: APPROVED.into(),
            }
            .to_string();
            machine
                .ledger(3)
                .write(
                    &later,
                    &Event::StepChanged { step },
                    &Cause::new(CauseStep::Gate, "test"),
                )
                .unwrap();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_recorded_post_is_never_made_again_even_when_its_comment_is_gone() {
            let fleet = waiting().await;
            answer_stored(&fleet[0]);
            post_recorded(&fleet[0]);
            assert!(fleet[0].hub.comments_on(REPO, PR).is_empty());
            let (_, shown) = retry(&fleet[0]).await;
            assert_eq!(shown["given"]["resumed"], true, "{shown}");
            assert!(posts(&fleet[0]).is_empty());
            assert_eq!(resumes(&fleet[0]), 1);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_stored_answer_of_a_run_that_went_on_is_not_posted() {
            let fleet = waiting().await;
            answer_stored(&fleet[0]);
            replaced(&fleet[0]);
            let (_, shown) = retry(&fleet[0]).await;
            assert_eq!(
                shown["given"]["failed"],
                json!({
                    "part": "post",
                    "reason": format!(
                        "run {} went on without this answer, so nothing was posted",
                        run_id()
                    ),
                }),
                "{shown}"
            );
            assert!(posts(&fleet[0]).is_empty());
            assert_eq!(resumes(&fleet[0]), 0);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_posted_answer_of_a_run_that_went_on_counts_as_resumed_and_moves_no_label() {
            let fleet = waiting().await;
            answer_stored(&fleet[0]);
            post_recorded(&fleet[0]);
            replaced(&fleet[0]);
            let (_, shown) = retry(&fleet[0]).await;
            assert_eq!(shown["given"]["resumed"], true, "{shown}");
            assert_eq!(resumes(&fleet[0]), 0);
            assert!(!is_ready(&fleet[0]));
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn only_the_directors_own_comment_with_the_marker_counts_as_the_post() {
            let given = [GivenAnswer {
                id: "F1".into(),
                kind: AnswerKind::Settle,
                text: "Keep it.".into(),
            }];
            let marked = decision::answered_comment(&run_id(), &given);
            for (author, body) in [
                ("a-stranger", marked.as_str()),
                (DIRECTOR, "settle F9: No."),
            ] {
                let fleet = waiting().await;
                fleet[0].hub.add_comment(REPO, PR, Some(author), body);
                let (_, shown) = go_on(&fleet[0]).await;
                assert_eq!(shown["given"]["resumed"], true, "{author}: {shown}");
                assert_eq!(posts(&fleet[0]).len(), 1, "{author}");
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_machine_too_old_to_keep_an_answer_stops_it_before_it_is_stored() {
            let fleet = waiting().await;
            let other = MachineId::random();
            {
                let mut store = fleet[0].store.lock().unwrap();
                let mut settings = store.settings().unwrap();
                settings.seq += 1;
                settings.machines.push(foundry_proto::settings::Machine {
                    id: other,
                    name: "machine-behind".into(),
                    address: "100.64.0.9".into(),
                    key: Default::default(),
                });
                assert!(store.apply_settings(settings).unwrap());
            }
            let speaks = |protocol| {
                fleet[0]
                    .store
                    .lock()
                    .unwrap()
                    .note_factory_link(other, protocol)
                    .unwrap();
            };
            speaks(RUN_ANSWER_SINCE - 1);
            let why = format!(
                "machine machine-behind speaks protocol {}, below {RUN_ANSWER_SINCE}, so an answer \
                 given here could be lost: update that machine",
                RUN_ANSWER_SINCE - 1
            );
            let (_, shown) = show(&fleet[0]).await;
            assert_eq!(shown["cannot_post"], why, "{shown}");
            let (_, shown) = go_on(&fleet[0]).await;
            assert_eq!(shown["cannot_post"], why, "{shown}");
            assert!(!stored(&fleet[0]));
            assert!(posts(&fleet[0]).is_empty());
            speaks(RUN_ANSWER_SINCE);
            let (_, shown) = go_on(&fleet[0]).await;
            assert_eq!(shown["given"]["resumed"], true, "{shown}");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_posted_answer_never_asks_for_a_line_to_paste() {
            let fleet = waiting().await;
            fleet[0].hub.fail(Op::RetryStuck, 1);
            go_on(&fleet[0]).await;
            fleet[0].hub.set_director(None);
            let (_, shown) = show(&fleet[0]).await;
            assert_eq!(shown["given"]["failed"]["part"], "resume", "{shown}");
            assert_eq!(shown.get("cannot_post"), None, "{shown}");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_director_login_the_config_names_an_instructor_posts_nothing() {
            let fleet = waiting().await;
            fleet[0].hub.put_file(
                REPO,
                ".dw/config.yml",
                HEAD,
                "factory:\n  instructors: [softfac-bot, para-director]\n  base: main\n  \
                 provision: []\n  gate: [cargo test]\n  limits: { minutes: 90, gate_retries: 2 }\n  \
                 autonomy: pr\n",
            );
            let (_, before) = show(&fleet[0]).await;
            assert!(before["cannot_post"].is_string(), "{before}");
            let (_, shown) = go_on(&fleet[0]).await;
            assert_eq!(shown["cannot_post"], before["cannot_post"], "{shown}");
            assert!(!stored(&fleet[0]));
            assert!(posts(&fleet[0]).is_empty());
        }

        const NEXT_DIRECTOR: &str = "next-director";

        fn now_directed_by(machine: &Served, login: &str) {
            let mut store = machine.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            for factory in settings.project_factory.values_mut() {
                factory.director = login.into();
            }
            assert!(store.apply_settings(settings).unwrap());
            machine.hub.set_director(Some(login));
        }

        fn marked(machine: &Served) -> Vec<(Option<String>, u64)> {
            machine
                .hub
                .comments_on(REPO, PR)
                .into_iter()
                .filter(|comment| is_answered_comment(&run_id(), &comment.body))
                .map(|comment| (comment.author, comment.id))
                .collect()
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_post_whose_reply_was_lost_is_found_after_the_director_login_changes() {
            let fleet = waiting().await;
            fleet[0].hub.lose(Op::DirectorPost, 1);
            let (_, shown) = go_on(&fleet[0]).await;
            assert_eq!(shown["given"]["failed"]["part"], "post", "{shown}");
            now_directed_by(&fleet[0], NEXT_DIRECTOR);
            let (_, shown) = retry(&fleet[0]).await;
            assert_eq!(shown["given"]["resumed"], true, "{shown}");
            let marked = marked(&fleet[0]);
            assert_eq!(marked.len(), 1, "{marked:?}");
            assert_eq!(marked[0].0.as_deref(), Some(DIRECTOR));
            let posted = shown["given"]["posted"].as_str().unwrap();
            assert!(
                posted.ends_with(&format!("#issuecomment-{}", marked[0].1)),
                "{posted}"
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_post_whose_reply_was_lost_is_found_by_its_words_as_github_shows_them() {
            for named in ["a_rollback_to_protocol_59_is_refused", HEAD] {
                let fleet = waiting().await;
                fleet[0].hub.lose(Op::DirectorPost, 1);
                let said = format!("Make {named} pass.");
                let answers = json!({ "answers": [
                    { "id": "F1", "kind": "settle", "text": "Keep the change as it is." },
                    { "id": "F2", "kind": "fix", "text": said },
                ] });
                let (_, shown) = fleet[0].post(&path("answer"), Some(answers)).await;
                assert_eq!(shown["given"]["failed"]["part"], "post", "{shown}");
                let body = &fleet[0].hub.comments(REPO, PR)[0];
                assert!(body.contains("fix F2: Make ••• pass."), "{body}");
                let (_, shown) = retry(&fleet[0]).await;
                assert_eq!(shown["given"]["resumed"], true, "{shown}");
                assert_eq!(shown["given"]["answers"][1]["text"], said, "{shown}");
                let marked = marked(&fleet[0]);
                assert_eq!(marked.len(), 1, "{marked:?}");
                let posted = shown["given"]["posted"].as_str().unwrap();
                assert!(
                    posted.ends_with(&format!("#issuecomment-{}", marked[0].1)),
                    "{posted}"
                );
            }
        }

        fn config_reads(machine: &Served) -> usize {
            machine
                .hub
                .calls()
                .iter()
                .filter(|(op, _)| *op == Op::FileAt)
                .count()
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn one_press_works_out_once_who_may_post() {
            let fleet = waiting().await;
            fleet[0].hub.fail(Op::DirectorPost, 2);
            let (_, shown) = go_on(&fleet[0]).await;
            assert_eq!(shown["given"]["failed"]["part"], "post", "{shown}");
            assert_eq!(config_reads(&fleet[0]), 1);
            let (_, shown) = retry(&fleet[0]).await;
            assert_eq!(shown["given"]["failed"]["part"], "post", "{shown}");
            assert_eq!(config_reads(&fleet[0]), 2);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_look_while_the_answer_is_being_sent_does_not_ask_who_may_post() {
            let fleet = waiting().await;
            let (arrived, release) = fleet[0].hub.hold(Op::DirectorPost);
            let (first, (before, looked, after)) = tokio::join!(go_on(&fleet[0]), async {
                arrived.await.unwrap();
                let before = config_reads(&fleet[0]);
                let looked = show(&fleet[0]).await;
                let after = config_reads(&fleet[0]);
                release.send(()).unwrap();
                (before, looked, after)
            });
            assert_eq!(looked.1["given"]["working"], true, "{}", looked.1);
            assert_eq!(after, before);
            assert_eq!(first.1["given"]["resumed"], true, "{}", first.1);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_marked_comment_of_the_director_with_other_words_is_not_this_answers_post() {
            let fleet = waiting().await;
            let other = [GivenAnswer {
                id: "F1".into(),
                kind: AnswerKind::Settle,
                text: "Drop the change.".into(),
            }];
            fleet[0].hub.add_comment(
                REPO,
                PR,
                Some(DIRECTOR),
                &decision::answered_comment(&run_id(), &other),
            );
            let id = marked(&fleet[0])[0].1;
            for (_, shown) in [go_on(&fleet[0]).await, retry(&fleet[0]).await] {
                assert_eq!(shown["given"]["failed"]["part"], "post", "{shown}");
                let reason = shown["given"]["failed"]["reason"].as_str().unwrap();
                assert!(reason.contains(&format!("#issuecomment-{id}")), "{reason}");
                assert!(posts(&fleet[0]).is_empty());
                assert_eq!(resumes(&fleet[0]), 0);
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_stored_answer_that_can_no_longer_be_posted_gives_its_own_lines_to_paste() {
            let fleet = waiting().await;
            fleet[0].hub.fail(Op::DirectorPost, 1);
            go_on(&fleet[0]).await;
            fleet[0].hub.set_director(None);
            for (status, shown) in [show(&fleet[0]).await, retry(&fleet[0]).await] {
                assert_eq!(status, 200, "{shown}");
                assert!(shown["cannot_post"].is_string(), "{shown}");
                assert_eq!(shown["given"]["failed"]["part"], "post", "{shown}");
                assert_eq!(
                    shown["given"]["lines"],
                    json!([
                        "settle F1: Keep the change as it is.",
                        "fix F2: Add the slow test."
                    ]),
                    "{shown}"
                );
                assert!(posts(&fleet[0]).is_empty());
                assert_eq!(resumes(&fleet[0]), 0);
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_second_retry_while_the_first_is_posting_is_refused() {
            let fleet = waiting().await;
            fleet[0].hub.fail(Op::DirectorPost, 1);
            go_on(&fleet[0]).await;
            assert!(posts(&fleet[0]).is_empty());
            let (arrived, release) = fleet[0].hub.hold(Op::DirectorPost);
            let (first, second) = tokio::join!(retry(&fleet[0]), async {
                arrived.await.unwrap();
                let second = retry(&fleet[0]).await;
                release.send(()).unwrap();
                second
            });
            assert_eq!(second.0, 409, "{}", second.1);
            assert_eq!(
                second.1["error"],
                format!(
                    "the answer to run {} is already being sent, so nothing more was done",
                    run_id()
                )
            );
            assert_eq!(first.1["given"]["resumed"], true, "{}", first.1);
            assert_eq!(posts(&fleet[0]).len(), 1);
            assert_eq!(resumes(&fleet[0]), 1);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_fault_that_may_pass_before_the_post_keeps_the_answer_for_a_retry() {
            let config: fn(&Served) = |machine| machine.hub.fail(Op::FileAt, 1);
            let token: fn(&Served) = |machine| machine.hub.director_later(1);
            for (fault, says) in [(config, "could not be read"), (token, "no token")] {
                let fleet = waiting().await;
                fault(&fleet[0]);
                let (status, shown) = go_on(&fleet[0]).await;
                assert_eq!(status, 200, "{shown}");
                assert!(stored(&fleet[0]), "{says}");
                assert_eq!(shown["given"]["failed"]["part"], "post", "{shown}");
                let reason = shown["given"]["failed"]["reason"].as_str().unwrap();
                assert!(reason.contains(says), "{reason}");
                assert_eq!(shown.get("cannot_post"), None, "{shown}");
                assert!(posts(&fleet[0]).is_empty());
                assert_eq!(resumes(&fleet[0]), 0);
                let (_, shown) = retry(&fleet[0]).await;
                assert_eq!(shown["given"]["resumed"], true, "{shown}");
                assert_eq!(posts(&fleet[0]).len(), 1);
                assert_eq!(resumes(&fleet[0]), 1);
            }
        }

        struct HeldFor(AtomicUsize);

        impl Guard for HeldFor {
            fn check(&self) -> Result<u64, LeaseLost> {
                let left = |left: usize| left.checked_sub(1);
                match self.0.try_update(Ordering::SeqCst, Ordering::SeqCst, left) {
                    Ok(_) => Ok(3),
                    Err(_) => Lost.check(),
                }
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_lease_lost_at_any_step_stops_the_answer_before_that_steps_write() {
            for (checks, status, part, posted, resumed) in [
                (2, 409, Value::Null, 0, 0),
                (3, 200, json!("post"), 0, 0),
                (4, 200, json!("post"), 0, 0),
                (5, 200, json!("resume"), 1, 0),
                (6, 200, Value::Null, 1, 1),
            ] {
                let fleet = waiting().await;
                fleet[0].hold(
                    LeaseState::Held { generation: 3 },
                    Arc::new(HeldFor(AtomicUsize::new(checks))),
                );
                let (answered, shown) = go_on(&fleet[0]).await;
                assert_eq!(answered, status, "{checks}: {shown}");
                assert_eq!(shown["given"]["failed"]["part"], part, "{checks}: {shown}");
                assert_eq!(stored(&fleet[0]), status == 200, "{checks}");
                assert_eq!(posts(&fleet[0]).len(), posted, "{checks}");
                assert_eq!(resumes(&fleet[0]), resumed, "{checks}");
            }
        }

        struct NeverHeld;

        impl Guard for NeverHeld {
            fn check(&self) -> Result<u64, LeaseLost> {
                Lost.check()
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn a_machine_that_lost_the_lease_stores_and_posts_nothing() {
            let fleet = waiting().await;
            fleet[0].hold(LeaseState::Held { generation: 3 }, Arc::new(NeverHeld));
            let (status, answer) = go_on(&fleet[0]).await;
            assert_eq!(status, 409, "{answer}");
            assert!(!stored(&fleet[0]));
            assert!(posts(&fleet[0]).is_empty());
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_answer_cut_off_by_a_restart_is_shown_as_failed_with_the_part_left() {
            let fleet = waiting().await;
            answer_stored(&fleet[0]);
            let (_, shown) = show(&fleet[0]).await;
            assert_eq!(
                shown["given"]["failed"],
                json!({ "part": "post", "reason": "Foundry stopped before it finished" })
            );
            post_recorded(&fleet[0]);
            let (_, shown) = show(&fleet[0]).await;
            assert_eq!(shown["given"]["failed"]["part"], "resume", "{shown}");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn an_answer_given_on_another_machine_is_carried_to_the_holder_of_the_lease() {
            let fleet = fleet(2, &format!("https://github.com/{REPO}"), directed(DIRECTOR)).await;
            unsure(&fleet[1]);
            fleet[1].write_status(holding(3, 4));
            until(|| fleet[0].statuses().len() == 1).await;
            let (status, shown) = show(&fleet[0]).await;
            assert_eq!(status, 200, "{shown}");
            assert_eq!(shown["pr"], 12);
            let (status, shown) = go_on(&fleet[0]).await;
            assert_eq!(status, 200, "{shown}");
            assert_eq!(shown["given"]["resumed"], true, "{shown}");
            assert_eq!(posts(&fleet[1]).len(), 1);
            assert!(posts(&fleet[0]).is_empty());
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod account_refusal {
    use super::*;

    #[tokio::test]
    async fn a_factory_start_refused_for_its_account_is_503_with_the_sentence_and_the_reason() {
        let said = "a@example.com hit its usage limit on box. Wait for the limit to reset.";
        let response = start_refused(SessionError::Account {
            reason: "account_at_limit",
            said: said.into(),
        })
        .into_response();

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 16)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            body,
            serde_json::json!({ "error": said, "reason": "account_at_limit" })
        );
    }

    #[tokio::test]
    async fn a_factory_start_refused_for_the_sandbox_is_503_with_the_sentence_and_the_reason() {
        let response = start_refused(SessionError::Sandbox("no bwrap".into())).into_response();

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 16)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            body,
            serde_json::json!({ "error": "no bwrap", "reason": "sandbox_refused" })
        );
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod gone_and_not_routed {
    use super::*;

    #[tokio::test]
    async fn a_call_whose_owner_is_not_known_is_refused_with_the_not_routed_words() {
        let dir = tempfile::tempdir().unwrap();
        let api = super::review_session::api(dir.path());
        let path = format!("/api/workspaces/{}/factory/end", WorkspaceId::random());
        let refused = call(&api, &path, b"").await.unwrap_err();
        let said = refused.to_string();
        assert!(matches!(refused, CallError::Refused(_)), "{said}");
        assert_eq!(
            said,
            format!(
                "the record of what {path} names has not reached this machine yet, so its \
                 owner is not known; nothing was sent"
            )
        );
        assert!(said.contains(NOT_ROUTED), "{said}");
        assert_eq!(NOT_ROUTED, "has not reached this machine yet");
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod workspace_owned_elsewhere {
    use axum::http::StatusCode;
    use foundry_proto::record::{AnyRecord, Record, Workspace};

    use super::super::council_review::{Councils, test_hosts::Parked};
    use super::arbiter::{HEAD, a_repo_in, answer, held, review_body, start as ruling};
    use super::council_review_routes::council;
    use super::director::{start as directing, waiting};
    use super::*;

    const BUSY: &str = "fedcba9876543210fedcba9876543210fedcba98";

    fn file_ask(commit: &str) -> Bytes {
        let path = FactoryFile::AcReceipt.path();
        Bytes::from(serde_json::json!({ "path": path, "commit": commit }).to_string())
    }

    fn here_and_elsewhere(dir: &std::path::Path) -> (Api, WorkspaceId, WorkspaceId) {
        let (mut api, _held, ours) = held(dir);
        waiting(&mut api);
        api.councils = Councils::new(Arc::new(Parked));
        let (other, id) = (MachineId::random(), WorkspaceId::random());
        let record = AnyRecord::Workspace(Record {
            owner: other,
            version: 1,
            deleted: false,
            body: Workspace {
                id,
                project: ProjectId(uuid::Uuid::from_u128(5)),
                name: "fac/9-1-g1".into(),
                branch: String::new(),
                base: "main".into(),
                setup: None,
            },
        });
        let mut store = crate::lock::lock(&api.store);
        store.apply(&record, other).unwrap();
        assert_eq!(store.workspace(id).unwrap().unwrap().owner, other);
        drop(store);
        (api, ours, id)
    }

    fn start_jobs(api: &Api, id: WorkspaceId) {
        let mut review: ReviewAsk = serde_json::from_slice(&review_body()).unwrap();
        review.review.head = BUSY.into();
        api.rounds.begin(
            id,
            ReviewStart {
                project: review.project,
                model: review.model,
                effort: review.effort,
                review: review.review,
            },
        );
        let head = |body: &mut Value| body["head"] = BUSY.into();
        assert!(
            api.arbiters
                .begin(id, serde_json::from_slice(&ruling(head)).unwrap())
        );
        api.directors
            .begin(id, serde_json::from_slice(&directing(head)).unwrap());
        api.councils
            .begin(id, serde_json::from_slice(&council(head)).unwrap());
    }

    fn jobs(api: &Api, id: WorkspaceId, head: &str) -> [bool; 4] {
        [
            api.rounds.has(id, head, 1),
            api.arbiters.has(id, "9-1-a1", head),
            api.directors.has(id, "9-1-d1", head),
            api.councils.has(id, "9-1-a1", head),
        ]
    }

    async fn refused_with_no_side_effect(worker: fn(WorkspaceId) -> Worker, body: Bytes) {
        let dir = tempfile::tempdir().unwrap();
        let (api, _, foreign) = here_and_elsewhere(dir.path());
        for id in [foreign, WorkspaceId::random()] {
            start_jobs(&api, id);

            let (status, said) = answer(&api, worker(id), body.clone()).await;

            assert_eq!(status, StatusCode::NOT_FOUND, "{said}");
            assert_eq!(
                serde_json::from_str::<Value>(&said).unwrap(),
                serde_json::json!({ "error": format!("no workspace {id} here") })
            );
            assert_eq!(jobs(&api, id, BUSY), [true; 4], "a job was stopped");
            assert_eq!(jobs(&api, id, HEAD), [false; 4], "a job was started");
            assert_eq!(api.sessions.factory_ends(id), 0, "sessions were ended");
        }
    }

    #[tokio::test]
    async fn an_end_is_404_and_stops_nothing() {
        refused_with_no_side_effect(Worker::End, Bytes::new()).await;
    }

    #[tokio::test]
    async fn a_review_start_is_404_and_touches_no_job() {
        refused_with_no_side_effect(Worker::Review, review_body()).await;
    }

    #[tokio::test]
    async fn a_ruling_start_is_404_and_touches_no_job() {
        refused_with_no_side_effect(Worker::Arbiter, ruling(|_| {})).await;
    }

    #[tokio::test]
    async fn a_ruling_stop_is_404_and_stops_nothing() {
        refused_with_no_side_effect(Worker::ArbiterStop, Bytes::new()).await;
    }

    #[tokio::test]
    async fn a_director_start_is_404_and_touches_no_job() {
        refused_with_no_side_effect(Worker::Director, directing(|_| {})).await;
    }

    #[tokio::test]
    async fn a_file_read_is_404_and_touches_no_job() {
        refused_with_no_side_effect(Worker::File, file_ask(HEAD)).await;
    }

    #[tokio::test]
    async fn the_same_requests_are_taken_for_a_workspace_of_this_machine() {
        type Ask = (fn(WorkspaceId) -> Worker, Bytes, StatusCode);
        let asks: [Ask; 5] = [
            (Worker::End, Bytes::new(), StatusCode::NO_CONTENT),
            (Worker::Review, review_body(), StatusCode::ACCEPTED),
            (Worker::Arbiter, ruling(|_| {}), StatusCode::ACCEPTED),
            (Worker::ArbiterStop, Bytes::new(), StatusCode::OK),
            (Worker::Director, directing(|_| {}), StatusCode::ACCEPTED),
        ];
        for (worker, body, taken) in asks {
            let dir = tempfile::tempdir().unwrap();
            let (api, ours, _) = here_and_elsewhere(dir.path());
            let (status, said) = answer(&api, worker(ours), body).await;
            assert_eq!(status, taken, "{:?}: {said}", worker(ours));
        }
        let dir = tempfile::tempdir().unwrap();
        let (api, ours, _) = here_and_elsewhere(dir.path());
        let (_, head) = a_repo_in(&api, ours).await;
        let (status, said) = answer(&api, Worker::File(ours), file_ask(&head)).await;
        assert_eq!(status, StatusCode::OK, "{said}");
    }

    fn source_of(name: &str) -> &'static str {
        let source = include_str!("factory.rs");
        let from = source.find(&format!("\nasync fn {name}(")).unwrap();
        let body = &source[from..];
        &body[..body.find("\n}\n").unwrap()]
    }

    #[test]
    fn six_routes_ask_owned_here_and_repeat_no_owner_check() {
        let compares = |name: &str| source_of(name).matches(".owner == ").count();
        let repeat: Vec<&str> = [
            "end",
            "review",
            "arbiter",
            "arbiter_stop",
            "director",
            "file",
        ]
        .into_iter()
        .filter(|name| {
            let asks = source_of(name)
                .matches("owned_here(api, id).await?;")
                .count();
            compares(name) != 0 || asks != 1
        })
        .collect();
        assert!(repeat.is_empty(), "these do not use owned_here: {repeat:?}");
        assert_eq!(compares("owned_here"), 1);
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod the_owner_of_a_deleted_session {
    use super::*;
    use foundry_proto::record::{AnyRecord, Record, Session};
    use foundry_proto::state::SessionState;

    #[tokio::test]
    async fn is_asked_to_resume_it_and_whether_it_did_and_is_sent_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let api = super::review_session::api(dir.path());
        let (owner, id) = (MachineId::random(), SessionId::random());
        let deleted = AnyRecord::Session(Record {
            owner,
            version: 1,
            deleted: true,
            body: Session {
                id,
                workspace: WorkspaceId::random(),
                terminal: TerminalId::random(),
                provider: foundry_proto::factory::Provider::Claude,
                model: "opus".into(),
                ran_model: None,
                state: SessionState::Working,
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
        });
        api.store.lock().unwrap().apply(&deleted, owner).unwrap();
        for (worker, answered) in [
            (Worker::Resume(id), Owner::There(owner)),
            (Worker::Resumed(id), Owner::There(owner)),
            (Worker::Message(id), Owner::Unknown),
            (Worker::Turn(id), Owner::Unknown),
        ] {
            assert_eq!(
                carry::worker_owner(&api, worker, &Bytes::new())
                    .await
                    .unwrap(),
                answered,
                "{worker:?}"
            );
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod refusal_log {
    use axum::http::StatusCode;

    use super::arbiter::{answer, owned, start};
    use super::*;
    use crate::test_log::Logged;

    const TOKEN: &str = "ghs_refusalLogToken0123456789abcdefXYZ";

    fn from_here(logged: &Logged) -> Vec<String> {
        logged
            .warnings()
            .into_iter()
            .filter(|line| line.contains("worker route"))
            .collect()
    }

    #[tokio::test]
    async fn a_refused_ruling_start_logs_one_line_with_the_route_the_status_and_the_reason() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        let logged = Logged::default();
        let _capture = logged.capture();

        let (status, said) = answer(
            &api,
            Worker::Arbiter(id),
            start(|body| body["effort"] = "".into()),
        )
        .await;

        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{said}");
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        let line = &warnings[0];
        assert!(line.contains("Arbiter("), "{line}");
        assert!(line.contains(&id.to_string()), "{line}");
        assert!(line.contains("422"), "{line}");
        assert!(line.contains("an effort is one word"), "{line}");
    }

    #[tokio::test]
    async fn a_refused_ruling_start_logs_no_token_it_was_sent() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        type Change = Box<dyn Fn(&mut Value)>;
        let bad: Vec<Change> = vec![
            Box::new(|body| body["effort"] = "".into()),
            Box::new(|body| body["head"] = "abc123".into()),
            Box::new(|body| body["pull_request"] = TOKEN.into()),
            Box::new(|body| body[TOKEN] = "x".into()),
            Box::new(|body| body["login"] = serde_json::json!([TOKEN])),
        ];
        for change in bad {
            let logged = Logged::default();
            let _capture = logged.capture();

            let (status, said) = answer(
                &api,
                Worker::Arbiter(id),
                start(|body| {
                    body["token"] = TOKEN.into();
                    change(body);
                }),
            )
            .await;

            assert!(status.is_client_error(), "{status}: {said}");
            assert_eq!(from_here(&logged).len(), 1, "{}", logged.text());
            assert!(!logged.text().contains(TOKEN), "{}", logged.text());
        }
    }

    #[tokio::test]
    async fn a_route_answered_202_logs_no_line_from_here() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        let logged = Logged::default();
        let _capture = logged.capture();

        let (status, said) = answer(&api, Worker::Arbiter(id), start(|_| {})).await;

        assert_eq!(status, StatusCode::ACCEPTED, "{said}");
        assert!(from_here(&logged).is_empty(), "{}", logged.text());
    }

    #[tokio::test]
    async fn a_5xx_a_worker_route_answers_is_logged_once() {
        let id = WorkspaceId::random();
        let logged = Logged::default();
        let _capture = logged.capture();

        let response = refused(
            Worker::Arbiter(id),
            ApiError::Rejected(
                StatusCode::INTERNAL_SERVER_ERROR,
                "the store is gone".into(),
            ),
        );

        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 16)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body, serde_json::json!({ "error": "the store is gone" }));
        let warnings = logged.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        let line = &warnings[0];
        assert!(line.contains("Arbiter("), "{line}");
        assert!(line.contains("500"), "{line}");
        assert!(line.contains("the store is gone"), "{line}");
    }

    fn a_live_session_of_mine(api: &Api) -> SessionId {
        let me = api.peers.me();
        let id = SessionId::random();
        let mut store = crate::lock::lock(&api.store);
        let version = store.own_next_version().unwrap();
        let record = foundry_proto::record::AnyRecord::Session(foundry_proto::record::Record {
            owner: me,
            version,
            deleted: false,
            body: foundry_proto::record::Session {
                provider: foundry_proto::factory::Provider::Claude,
                id,
                workspace: WorkspaceId::random(),
                terminal: TerminalId::random(),
                model: "claude-opus-5-5".into(),
                ran_model: None,
                state: foundry_proto::state::SessionState::Working,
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
        });
        store.apply(&record, me).unwrap();
        id
    }

    #[tokio::test]
    async fn a_turn_read_answered_not_written_yet_logs_no_line() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _) = owned(dir.path());
        let session = a_live_session_of_mine(&api);
        let logged = Logged::default();
        let _capture = logged.capture();

        let (status, said) = answer(
            &api,
            Worker::Turn(session),
            Bytes::from(serde_json::json!({ "turn": 1 }).to_string()),
        )
        .await;

        assert_eq!(status, StatusCode::NOT_FOUND, "{said}");
        let body: Value = serde_json::from_str(&said).unwrap();
        assert_eq!(
            body,
            serde_json::json!({
                "error": format!("turn 1 of factory session {session} is not written yet")
            })
        );
        assert!(logged.warnings().is_empty(), "{}", logged.text());
        assert!(from_here(&logged).is_empty(), "{}", logged.text());
    }

    #[tokio::test]
    async fn a_turn_read_answered_gone_still_logs_one_line_from_here() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _) = owned(dir.path());
        let session = SessionId::random();
        let logged = Logged::default();
        let _capture = logged.capture();

        let (status, said) = answer(
            &api,
            Worker::Turn(session),
            Bytes::from(serde_json::json!({ "turn": 1 }).to_string()),
        )
        .await;

        assert_eq!(status, StatusCode::GONE, "{said}");
        let lines = from_here(&logged);
        assert_eq!(lines.len(), 1, "{}", logged.text());
        assert!(lines[0].contains("Turn("), "{}", lines[0]);
        assert!(lines[0].contains("410"), "{}", lines[0]);
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod council_review_routes {
    use axum::http::StatusCode;

    use super::super::council_review::Councils;
    use super::super::council_review::test_hosts::{Parked, Unfound};
    use super::arbiter::{HEAD, a_repo_in, answer, archive, owned};
    use super::*;

    const BASE: &str = "89abcdef0123456789abcdef0123456789abcdef";
    const RESULT: &str = ".factory/council-result.json";

    fn state(run: &str, commit: &str) -> Bytes {
        Bytes::from(serde_json::json!({ "run": run, "commit": commit }).to_string())
    }

    fn parked(dir: &std::path::Path) -> (Api, WorkspaceId) {
        let (mut api, id) = owned(dir);
        api.councils = Councils::new(Arc::new(Parked));
        (api, id)
    }

    async fn settled(api: &Api, id: WorkspaceId, head: &str) {
        for _ in 0..500 {
            if !api.councils.has(id, "9-1-a1", head) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("the council review did not end");
    }

    pub(super) fn council(change: impl FnOnce(&mut Value)) -> Bytes {
        let mut body = serde_json::json!({
            "project": uuid::Uuid::from_u128(5).to_string(),
            "repo": "rawphp/softfac",
            "pull_request": 12,
            "run": "9-1-a1",
            "review": 1,
            "base": BASE,
            "head": HEAD,
            "issue_body": "Make the widget turn.",
            "title": "feat: the widget turns",
            "pull_request_body": "Closes #9",
            "findings": [],
            "next_free": 1,
            "seats": [
                {"lens": "correctness", "model": "opus", "effort": "high"},
                {"lens": "shipping_risk", "model": "opus", "effort": "high"},
                {"lens": "intent", "model": "sonnet", "effort": "medium"},
            ],
        });
        change(&mut body);
        Bytes::from(body.to_string())
    }

    #[tokio::test]
    async fn a_start_on_an_owned_workspace_is_202_and_begins_one_review_per_run_and_head() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = parked(dir.path());

        let (status, said) = answer(&api, Worker::Council(id), council(|_| {})).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{said}");
        assert!(api.councils.has(id, "9-1-a1", HEAD));

        let (status, said) = answer(&api, Worker::Council(id), council(|_| {})).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{said}");
        assert!(api.councils.has(id, "9-1-a1", HEAD));
    }

    #[tokio::test]
    async fn a_shadow_run_is_a_council_run_and_no_arbiter_run() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = parked(dir.path());

        let (status, said) = answer(
            &api,
            Worker::Council(id),
            council(|body| body["run"] = "9-1-s1".into()),
        )
        .await;

        assert_eq!(status, StatusCode::ACCEPTED, "{said}");
        assert!(api.councils.has(id, "9-1-s1", HEAD));
        assert!(!api.councils.has(id, "9-1-a1", HEAD));
        for refused in ["9-1-s0", "9-1-s01", "9-1-s", "9-1-a1-s1", "9-1-s1-a1"] {
            let (status, said) = answer(
                &api,
                Worker::Council(id),
                council(|body| body["run"] = refused.into()),
            )
            .await;
            assert_eq!(
                status,
                StatusCode::UNPROCESSABLE_ENTITY,
                "{refused}: {said}"
            );
        }
        assert_eq!(
            crate::api::arbiter::run_name("rawphp/softfac", "9-1-s1"),
            None
        );
    }

    #[tokio::test]
    async fn a_council_start_ends_no_factory_session_of_the_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        let ended = api.sessions.factory_ends(id);

        let (status, said) = answer(&api, Worker::Council(id), council(|_| {})).await;

        assert_eq!(status, StatusCode::ACCEPTED, "{said}");
        assert_eq!(api.sessions.factory_ends(id), ended);
    }

    #[tokio::test]
    async fn archiving_a_workspace_stops_its_council_review() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = parked(dir.path());
        answer(&api, Worker::Council(id), council(|_| {})).await;
        assert!(api.councils.has(id, "9-1-a1", HEAD));

        assert_eq!(archive(&api, id, true).await, StatusCode::NO_CONTENT);

        assert!(!api.councils.has(id, "9-1-a1", HEAD));
    }

    #[tokio::test]
    async fn a_workspace_this_machine_does_not_own_is_404_for_each_council_route() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _) = owned(dir.path());
        let other = WorkspaceId::random();

        let (status, said) = answer(&api, Worker::Council(other), council(|_| {})).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{said}");
        let (status, said) = answer(&api, Worker::CouncilStop(other), Bytes::new()).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{said}");
        let (status, said) = answer(&api, Worker::CouncilState(other), state("9-1-a1", HEAD)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{said}");
    }

    #[tokio::test]
    async fn a_council_start_with_a_seat_on_codex_is_taken_and_begins_the_review() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = parked(dir.path());
        let body = council(|body| body["seats"][1]["provider"] = "codex".into());

        let (status, said) = answer(&api, Worker::Council(id), body).await;

        assert_eq!(status, StatusCode::ACCEPTED, "{said}");
        assert!(api.councils.has(id, "9-1-a1", HEAD));
    }

    #[test]
    fn a_seat_on_codex_is_taken_once_seats_are_open() {
        let seat: crate::factory::worker::CouncilSeatStart =
            serde_json::from_value(serde_json::json!({
                "lens": "intent",
                "model": "gpt-5.5",
                "effort": "high",
                "provider": "codex",
            }))
            .unwrap();
        let seats = |codex| SeatsOpen {
            codex,
            grok: false,
            antigravity: false,
        };
        assert!(check_seat(&seat, seats(false)).is_err());
        assert!(check_seat(&seat, seats(true)).is_ok());
    }

    mod council_seat_agents {
        use foundry_proto::factory::Provider;

        use super::super::{ApiError, SeatsOpen, check_seat};
        use crate::factory::worker::CouncilSeatStart;

        const SHUT: SeatsOpen = SeatsOpen {
            codex: false,
            grok: false,
            antigravity: false,
        };
        const OPEN: SeatsOpen = SeatsOpen {
            codex: true,
            grok: true,
            antigravity: true,
        };

        fn refusal(provider: Provider, effort: &str, open: SeatsOpen) -> Option<String> {
            let seat = CouncilSeatStart {
                lens: foundry_proto::settings::CouncilLens::Intent,
                provider,
                model: "a-model".into(),
                effort: effort.into(),
            };
            match check_seat(&seat, open) {
                Ok(()) => None,
                Err(ApiError::Rejected(_, message)) => Some(message),
                Err(_) => panic!("{provider:?} is refused another way"),
            }
        }

        #[test]
        fn a_seat_starts_when_the_flag_its_setting_is_read_with_is_open() {
            for (provider, only, why) in [
                (
                    Provider::Codex,
                    SeatsOpen {
                        codex: true,
                        ..SHUT
                    },
                    "This build cannot run Codex yet.",
                ),
                (
                    Provider::Grok,
                    SeatsOpen { grok: true, ..SHUT },
                    "This build cannot run Grok seats yet.",
                ),
                (
                    Provider::Antigravity,
                    SeatsOpen {
                        antigravity: true,
                        ..SHUT
                    },
                    "This build cannot run Antigravity seats yet.",
                ),
            ] {
                assert_eq!(refusal(provider, "high", only), None, "{provider:?}");
                assert_eq!(refusal(provider, "high", SHUT).as_deref(), Some(why));
            }
            assert_eq!(refusal(Provider::Claude, "high", SHUT), None);
            assert!(refusal(Provider::Unknown, "high", OPEN).is_some());
        }

        #[test]
        fn only_an_antigravity_seat_starts_with_no_effort() {
            assert_eq!(refusal(Provider::Antigravity, "", OPEN), None);
            assert!(refusal(Provider::Antigravity, "two words", OPEN).is_some());
            for provider in [Provider::Claude, Provider::Codex, Provider::Grok] {
                assert!(refusal(provider, "", OPEN).is_some(), "{provider:?}");
            }
        }
    }

    mod unknown_lens {
        use super::*;

        #[tokio::test]
        async fn a_council_with_a_seat_of_a_lens_this_build_does_not_know_is_not_begun() {
            let dir = tempfile::tempdir().unwrap();
            let (api, id) = owned(dir.path());

            let later = council(|body| body["seats"][1]["lens"] = "performance".into());
            let (status, said) = answer(&api, Worker::Council(id), later).await;

            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
            assert!(
                said.contains("a council seat names a lens this build does not know"),
                "{said}"
            );
            assert!(!api.councils.has(id, "9-1-a1", HEAD));
        }
    }

    mod grok_seat {
        use super::*;

        const OPEN: SeatsOpen = SeatsOpen {
            codex: false,
            grok: true,
            antigravity: false,
        };

        #[test]
        fn an_open_grok_seat_still_needs_a_model_of_one_word() {
            let seat = |model: &str| -> CouncilSeatStart {
                serde_json::from_value(serde_json::json!({
                    "lens": "intent",
                    "model": model,
                    "effort": "high",
                    "provider": "grok",
                }))
                .unwrap()
            };
            assert!(check_seat(&seat("grok-build"), OPEN).is_ok());
            assert!(check_seat(&seat("two words"), OPEN).is_err());
        }

        #[tokio::test]
        async fn this_build_begins_a_council_that_has_a_grok_seat() {
            let dir = tempfile::tempdir().unwrap();
            let (api, id) = parked(dir.path());

            let on_grok = council(|body| body["seats"][1]["provider"] = "grok".into());
            let (status, said) = answer(&api, Worker::Council(id), on_grok).await;

            assert_eq!(status, StatusCode::ACCEPTED, "{said}");
            assert!(api.councils.has(id, "9-1-a1", HEAD));
        }
    }

    mod antigravity_seats {
        use foundry_proto::factory::ANTIGRAVITY_SEATS_OPEN;

        use super::*;

        fn seat(change: impl Fn(&mut Value)) -> CouncilSeatStart {
            let mut seat = serde_json::json!({
                "lens": "intent",
                "model": "gemini-4-neon-low",
                "effort": "",
                "provider": "antigravity",
            });
            change(&mut seat);
            serde_json::from_value(seat).unwrap()
        }

        fn refusal(seat: &CouncilSeatStart, open: bool) -> Option<String> {
            let open = SeatsOpen {
                codex: true,
                grok: false,
                antigravity: open,
            };
            match check_seat(seat, open) {
                Ok(()) => None,
                Err(ApiError::Rejected(StatusCode::UNPROCESSABLE_ENTITY, said)) => Some(said),
                Err(_) => panic!("a refused seat is unprocessable"),
            }
        }

        #[test]
        fn a_seat_is_refused_while_antigravity_seats_are_closed() {
            assert_eq!(
                refusal(&seat(|_| {}), false).as_deref(),
                Some("This build cannot run Antigravity seats yet.")
            );
        }

        #[test]
        fn an_open_seat_needs_no_effort() {
            assert_eq!(refusal(&seat(|_| {}), true), None);
            assert_eq!(
                refusal(&seat(|seat| seat["effort"] = "low".into()), true),
                None
            );
        }

        #[test]
        fn an_open_seat_still_names_one_model_and_at_most_one_effort() {
            assert!(refusal(&seat(|seat| seat["model"] = "".into()), true).is_some());
            assert!(refusal(&seat(|seat| seat["model"] = "two words".into()), true).is_some());
            assert!(refusal(&seat(|seat| seat["effort"] = "two words".into()), true).is_some());
        }

        #[test]
        fn a_seat_on_claude_or_codex_still_needs_an_effort() {
            for provider in ["claude", "codex"] {
                let seat = seat(|seat| seat["provider"] = provider.into());
                assert!(refusal(&seat, true).is_some(), "{provider}");
            }
        }

        #[tokio::test]
        async fn a_council_with_a_seat_on_antigravity_follows_the_builds_const() {
            let dir = tempfile::tempdir().unwrap();
            let (api, id) = owned(dir.path());
            let body = council(|body| {
                body["seats"][1]["provider"] = "antigravity".into();
                body["seats"][1]["effort"] = "".into();
            });

            let (status, said) = answer(&api, Worker::Council(id), body).await;

            if ANTIGRAVITY_SEATS_OPEN {
                assert_eq!(status, StatusCode::ACCEPTED, "{said}");
            } else {
                assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{said}");
                assert!(
                    said.contains("This build cannot run Antigravity seats yet."),
                    "{said}"
                );
                assert!(!api.councils.has(id, "9-1-a1", HEAD));
            }
        }
    }

    #[tokio::test]
    async fn a_bad_head_base_run_seat_model_or_effort_is_422() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        type Change = Box<dyn Fn(&mut Value)>;
        let bad: Vec<Change> = vec![
            Box::new(|body| body["head"] = "abc123".into()),
            Box::new(|body| body["base"] = "main".into()),
            Box::new(|body| body["run"] = "9-1".into()),
            Box::new(|body| body["run"] = "9-1-g1".into()),
            Box::new(|body| body["seats"] = serde_json::json!([])),
            Box::new(|body| body["seats"][0]["effort"] = "two words".into()),
            Box::new(|body| body["seats"][1]["model"] = "".into()),
            Box::new(|body| body["next_free"] = 0.into()),
        ];
        for change in bad {
            let (status, said) = answer(&api, Worker::Council(id), council(change)).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{said}");
        }
        assert!(!api.councils.has(id, "9-1-a1", HEAD));
        let (status, _) = answer(
            &api,
            Worker::Council(id),
            council(|body| body["token"] = "ghs_x".into()),
        )
        .await;
        assert!(status.is_client_error());
    }

    mod council_list {
        use super::*;

        #[tokio::test]
        async fn a_start_with_any_number_of_seats_and_several_on_a_lens_is_taken() {
            for lenses in [
                vec!["correctness"],
                vec!["correctness", "correctness", "intent"],
                vec!["intent"; 12],
            ] {
                let dir = tempfile::tempdir().unwrap();
                let (api, id) = parked(dir.path());
                let seats: Vec<Value> = lenses
                    .iter()
                    .map(
                        |lens| serde_json::json!({"lens": lens, "model": "opus", "effort": "high"}),
                    )
                    .collect();
                let body = council(|body| body["seats"] = seats.into());

                let (status, said) = answer(&api, Worker::Council(id), body).await;

                assert_eq!(status, StatusCode::ACCEPTED, "{lenses:?}: {said}");
                assert!(api.councils.has(id, "9-1-a1", HEAD));
            }
        }

        fn a_result_of(seats: usize, words: usize) -> Value {
            let verdict = |seat: usize| {
                let findings: Vec<Value> = (0..20)
                    .map(|n| {
                        serde_json::json!({
                            "id": format!("c{}", seat * 20 + n + 1), "text": "x".repeat(words)
                        })
                    })
                    .collect();
                serde_json::json!({
                    "ready": false, "win": "high", "risk": "low", "findings": findings
                })
            };
            let seats: Vec<Value> = (0..seats)
                .map(|seat| {
                    serde_json::json!({
                        "lens": "correctness", "model": "opus", "effort": "high",
                        "turn_one": verdict(seat).to_string(),
                        "turn_two": verdict(seat).to_string(),
                        "verdicts": [verdict(seat), verdict(seat)]
                    })
                })
                .collect();
            serde_json::json!({
                "state": "done", "clean_pass": false, "seats": seats, "next_free": 241
            })
        }

        async fn read_back(outcome: &Value) -> (usize, Value) {
            let dir = tempfile::tempdir().unwrap();
            let (api, id) = owned(dir.path());
            let (worktree, head) = a_repo_in(&api, id).await;
            std::fs::create_dir_all(worktree.join(".factory")).unwrap();
            let text = format!("head {head}\nrun 9-1-a1\n{outcome}\n");
            std::fs::write(worktree.join(RESULT), &text).unwrap();
            let (status, said) =
                answer(&api, Worker::CouncilState(id), state("9-1-a1", &head)).await;
            assert_eq!(status, StatusCode::OK, "{said}");
            (text.len(), serde_json::from_str(&said).unwrap())
        }

        #[tokio::test]
        async fn a_result_of_many_seats_at_the_finding_limit_is_read_back_whole() {
            for (seats, over) in [(12, 256 * 1024), (60, 2 * 1024 * 1024)] {
                let (size, said) = read_back(&a_result_of(seats, 500)).await;

                assert!(size > over, "{size}");
                assert_eq!(said["state"], "done", "{seats}");
                assert_eq!(said["seats"].as_array().unwrap().len(), seats);
            }
        }

        #[test]
        fn a_kept_result_over_the_carry_limit_could_not_run_and_a_smaller_one_is_unchanged() {
            let saying = |bytes: usize| CouncilReviewRead::CouldNotRun {
                kind: CouncilNoRun::NoVerdict,
                reason: "x".repeat(bytes),
                turn: Some(1),
            };
            let limit = crate::api::carry::CARRIED_FILE;

            assert_eq!(carried_whole(saying(limit - 200)), saying(limit - 200));
            assert_eq!(carried_whole(saying(limit)), result_too_large());
        }

        #[tokio::test]
        async fn a_result_too_large_to_read_back_could_not_run_and_is_not_lost() {
            let (_, said) = read_back(&a_result_of(2, 256 * 1024)).await;

            assert_eq!(
                said,
                serde_json::json!({
                    "state": "could_not_run", "kind": "unprepared",
                    "reason": "the council's result is too large to read back"
                })
            );
        }

        #[tokio::test]
        async fn a_result_kept_in_memory_is_held_to_the_same_size() {
            let dir = tempfile::tempdir().unwrap();
            let (api, id) = parked(dir.path());
            let read = async |outcome: Value| {
                let size = outcome.to_string().len();
                let kept = serde_json::from_value(outcome).unwrap();
                api.councils.hold(id, "9-1-a1", HEAD, kept);
                let (status, said) =
                    answer(&api, Worker::CouncilState(id), state("9-1-a1", HEAD)).await;
                assert_eq!(status, StatusCode::OK);
                (size, serde_json::from_str::<Value>(&said).unwrap())
            };

            let (size, said) = read(a_result_of(1, 500)).await;
            assert!(size < crate::api::carry::CARRIED_FILE, "{size}");
            assert_eq!(said["state"], "done");

            let (size, said) = read(a_result_of(1, 64 * 1024)).await;
            assert!(size > crate::api::carry::CARRIED_FILE, "{size}");
            assert_eq!(
                said,
                serde_json::json!({
                    "state": "could_not_run", "kind": "unprepared",
                    "reason": "the council's result is too large to read back"
                })
            );
        }
    }

    #[tokio::test]
    async fn the_state_with_no_review_is_lost_and_a_bad_commit_is_422() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        let (_, head) = a_repo_in(&api, id).await;

        let (status, said) = answer(&api, Worker::CouncilState(id), state("9-1-a1", &head)).await;

        assert_eq!(status, StatusCode::OK, "{said}");
        assert_eq!(
            serde_json::from_str::<Value>(&said).unwrap(),
            serde_json::json!({"state": "lost"})
        );
        let (status, _) = answer(&api, Worker::CouncilState(id), state("9-1-a1", "HEAD")).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        let (status, _) = answer(&api, Worker::CouncilState(id), state("two words", &head)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        let (status, _) = answer(
            &api,
            Worker::CouncilState(id),
            Bytes::from(serde_json::json!({ "commit": head }).to_string()),
        )
        .await;
        assert!(status.is_client_error());
    }

    #[tokio::test]
    async fn a_result_that_names_the_head_is_read_back_and_one_for_another_head_is_lost() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        let (worktree, head) = a_repo_in(&api, id).await;
        std::fs::create_dir_all(worktree.join(".factory")).unwrap();
        let outcome = serde_json::json!({
            "state": "could_not_run", "kind": "timed_out", "reason": "turn 1", "turn": 1
        });
        std::fs::write(
            worktree.join(RESULT),
            format!("head {head}\nrun 9-1-a1\n{outcome}\n"),
        )
        .unwrap();

        let (status, said) = answer(&api, Worker::CouncilState(id), state("9-1-a1", &head)).await;

        assert_eq!(status, StatusCode::OK, "{said}");
        assert_eq!(serde_json::from_str::<Value>(&said).unwrap(), outcome);
        let (_, said) = answer(&api, Worker::CouncilState(id), state("9-1-a2", &head)).await;
        assert_eq!(
            serde_json::from_str::<Value>(&said).unwrap()["state"],
            "lost"
        );

        std::fs::write(
            worktree.join(RESULT),
            format!("head {BASE}\nrun 9-1-a1\n{outcome}\n"),
        )
        .unwrap();
        let (_, said) = answer(&api, Worker::CouncilState(id), state("9-1-a1", &head)).await;
        assert_eq!(
            serde_json::from_str::<Value>(&said).unwrap()["state"],
            "lost"
        );
    }

    #[tokio::test]
    async fn the_state_answer_hides_a_secret_in_the_result() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        let (worktree, head) = a_repo_in(&api, id).await;
        std::fs::create_dir_all(worktree.join(".factory")).unwrap();
        let outcome = serde_json::json!({
            "state": "waits", "reason": "see https://bot:pw0123@github.com/a"
        });
        std::fs::write(
            worktree.join(RESULT),
            format!("head {head}\nrun 9-1-a1\n{outcome}\n"),
        )
        .unwrap();

        let (status, said) = answer(&api, Worker::CouncilState(id), state("9-1-a1", &head)).await;

        assert_eq!(status, StatusCode::OK, "{said}");
        assert!(!said.contains("pw0123"), "{said}");
    }

    #[tokio::test]
    async fn stopping_a_review_forgets_it_and_ends_no_factory_session_of_the_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = parked(dir.path());
        answer(&api, Worker::Council(id), council(|_| {})).await;
        let ended = api.sessions.factory_ends(id);

        let (status, said) = answer(&api, Worker::CouncilStop(id), Bytes::new()).await;

        assert!(status.is_success(), "{status} {said}");
        assert!(!api.councils.has(id, "9-1-a1", HEAD));
        assert_eq!(api.sessions.factory_ends(id), ended);
    }

    #[tokio::test]
    async fn ending_the_workspace_stops_its_review() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = parked(dir.path());
        answer(&api, Worker::Council(id), council(|_| {})).await;
        assert!(api.councils.has(id, "9-1-a1", HEAD));

        let (status, said) = answer(&api, Worker::End(id), Bytes::new()).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{said}");
        assert!(!api.councils.has(id, "9-1-a1", HEAD));
    }

    #[tokio::test]
    async fn a_review_still_running_answers_running_only_for_its_run_and_head() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = parked(dir.path());
        let (_, head) = a_repo_in(&api, id).await;
        let (status, said) = answer(
            &api,
            Worker::Council(id),
            council(|body| body["head"] = head.clone().into()),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{said}");

        let (status, said) = answer(&api, Worker::CouncilState(id), state("9-1-a1", &head)).await;
        assert_eq!(status, StatusCode::OK, "{said}");
        assert_eq!(
            serde_json::from_str::<Value>(&said).unwrap(),
            serde_json::json!({"state": "running"})
        );

        for (run, commit) in [("9-1-a2", head.as_str()), ("9-1-a1", BASE)] {
            let (_, said) = answer(&api, Worker::CouncilState(id), state(run, commit)).await;
            assert_eq!(
                serde_json::from_str::<Value>(&said).unwrap()["state"],
                "lost",
                "{run} {commit}"
            );
        }
    }

    #[tokio::test]
    async fn a_review_the_workspace_could_not_hold_answers_could_not_run_for_its_run_and_head() {
        let dir = tempfile::tempdir().unwrap();
        let (mut api, id) = owned(dir.path());
        api.councils = Councils::new(Arc::new(Unfound));
        let (_, head) = a_repo_in(&api, id).await;
        let (status, said) = answer(
            &api,
            Worker::Council(id),
            council(|body| body["head"] = head.clone().into()),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{said}");
        settled(&api, id, &head).await;

        let (status, said) = answer(&api, Worker::CouncilState(id), state("9-1-a1", &head)).await;

        assert_eq!(status, StatusCode::OK, "{said}");
        let read = serde_json::from_str::<Value>(&said).unwrap();
        assert_eq!(read["state"], "could_not_run", "{said}");
        assert_eq!(read["kind"], "unprepared", "{said}");
        assert_eq!(read["reason"], "no workspace", "{said}");
        let (_, said) = answer(&api, Worker::CouncilState(id), state("9-1-a2", &head)).await;
        assert_eq!(
            serde_json::from_str::<Value>(&said).unwrap()["state"],
            "lost"
        );
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod release_manager {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::http::StatusCode;

    use super::arbiter::{HEAD, a_repo_in, answer, archive, owned};
    use super::*;
    use crate::api::release_manager::{Files, ReleaseManager, ReleaseManagers};
    use crate::api::session_job::{SessionHost, Unprepared};
    use crate::factory::release_manager::Placed;
    use crate::factory::worker::ReleaseManagerResult;

    const RESULT: &str = FactoryFile::ReleaseManagerResult.path();
    const TOKEN: &str = "ghs_releaseManagerRouteToken0123456789abcd";

    #[derive(Default)]
    struct Waits {
        prepared: AtomicUsize,
    }

    impl SessionHost<ReleaseManager> for Arc<Waits> {
        fn prepare(
            &self,
            _: WorkspaceId,
            _: Files,
        ) -> futures::future::BoxFuture<'static, Result<std::path::PathBuf, Unprepared>> {
            self.prepared.fetch_add(1, Ordering::SeqCst);
            Box::pin(futures::future::pending())
        }

        fn start(
            &self,
            _: WorkspaceId,
            _: crate::sessions::factory::ArbiterStart,
            _: crate::factory::messages::Message,
            _: Arc<std::sync::atomic::AtomicBool>,
        ) -> futures::future::BoxFuture<'static, Result<SessionId, String>> {
            Box::pin(futures::future::pending())
        }

        fn look(
            &self,
            _: SessionId,
        ) -> futures::future::BoxFuture<'static, crate::api::arbiter::Look> {
            Box::pin(futures::future::pending())
        }

        fn transcript(&self, _: SessionId) -> Option<String> {
            None
        }

        fn end(&self, _: WorkspaceId) -> futures::future::BoxFuture<'static, ()> {
            Box::pin(async {})
        }
    }

    fn waiting(api: &mut Api) -> Arc<Waits> {
        let waits = Arc::new(Waits::default());
        api.release_managers = ReleaseManagers::new(Arc::new(waits.clone()));
        waits
    }

    fn start(change: impl FnOnce(&mut Value)) -> Bytes {
        let mut body = serde_json::json!({
            "project": uuid::Uuid::from_u128(5).to_string(),
            "effort": "high",
            "head": HEAD,
            "waiting": [{
                "number": 7,
                "title": "feat: a",
                "kind": "feat",
                "issue_title": "a",
                "paths": [{ "path": "src/a.rs", "added": 1, "removed": 0 }],
                "blocks": [],
                "waited_minutes": 3,
            }],
        });
        change(&mut body);
        Bytes::from(body.to_string())
    }

    fn state(commit: &str) -> Bytes {
        Bytes::from(serde_json::json!({ "commit": commit }).to_string())
    }

    fn read(said: &str) -> ReleaseManagerRead {
        serde_json::from_str(said).unwrap_or_else(|e| panic!("{e}: {said}"))
    }

    #[tokio::test]
    async fn a_start_sent_twice_is_202_both_times_and_begins_one_job() {
        let dir = tempfile::tempdir().unwrap();
        let (mut api, id) = owned(dir.path());
        let waits = waiting(&mut api);
        for _ in 0..2 {
            let (status, said) = answer(&api, Worker::ReleaseManager(id), start(|_| {})).await;
            assert_eq!(status, StatusCode::ACCEPTED, "{said}");
            tokio::task::yield_now().await;
        }
        assert!(api.release_managers.has(id, HEAD));
        assert_eq!(waits.prepared.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn ending_a_workspaces_factory_sessions_stops_its_release_manager() {
        let dir = tempfile::tempdir().unwrap();
        let (mut api, id) = owned(dir.path());
        waiting(&mut api);
        answer(&api, Worker::ReleaseManager(id), start(|_| {})).await;
        assert!(api.release_managers.has(id, HEAD));

        let (status, said) = answer(&api, Worker::End(id), Bytes::new()).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{said}");
        assert!(!api.release_managers.has(id, HEAD));
    }

    #[tokio::test]
    async fn archiving_a_workspace_stops_its_release_manager() {
        let dir = tempfile::tempdir().unwrap();
        let (mut api, id) = owned(dir.path());
        waiting(&mut api);
        answer(&api, Worker::ReleaseManager(id), start(|_| {})).await;
        assert!(api.release_managers.has(id, HEAD));

        assert_eq!(archive(&api, id, true).await, StatusCode::NO_CONTENT);

        assert!(!api.release_managers.has(id, HEAD));
    }

    #[tokio::test]
    async fn a_start_or_a_stop_for_a_workspace_this_machine_does_not_own_is_404() {
        let dir = tempfile::tempdir().unwrap();
        let (mut api, _) = owned(dir.path());
        waiting(&mut api);
        let id = WorkspaceId::random();
        let (status, said) = answer(&api, Worker::ReleaseManager(id), start(|_| {})).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{said}");
        assert!(!api.release_managers.has(id, HEAD));
        let (status, said) = answer(&api, Worker::ReleaseManagerStop(id), Bytes::new()).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{said}");
    }

    #[tokio::test]
    async fn a_bad_start_is_422_begins_nothing_and_never_quotes_a_token() {
        let dir = tempfile::tempdir().unwrap();
        let (mut api, id) = owned(dir.path());
        waiting(&mut api);
        type Change = Box<dyn Fn(&mut Value)>;
        let bad: Vec<Change> = vec![
            Box::new(|body| body["head"] = "abc123".into()),
            Box::new(|body| body["effort"] = "two words".into()),
            Box::new(|body| body["waiting"] = serde_json::json!([])),
            Box::new(|body| body["token"] = TOKEN.into()),
        ];
        for (i, change) in bad.into_iter().enumerate() {
            let (status, said) = answer(&api, Worker::ReleaseManager(id), start(change)).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{i}: {said}");
            assert!(!said.contains(TOKEN), "{said}");
        }
        assert!(!api.release_managers.has(id, HEAD));
    }

    #[tokio::test]
    async fn a_begun_job_is_running_until_it_is_stopped_and_then_it_is_lost() {
        let dir = tempfile::tempdir().unwrap();
        let (mut api, id) = owned(dir.path());
        waiting(&mut api);
        let (_, head) = a_repo_in(&api, id).await;
        answer(
            &api,
            Worker::ReleaseManager(id),
            start(|body| body["head"] = head.clone().into()),
        )
        .await;
        let (status, said) = answer(&api, Worker::ReleaseManagerState(id), state(&head)).await;
        assert_eq!(status, StatusCode::OK, "{said}");
        assert_eq!(read(&said).state, ReleaseManagerState::Running);
        assert_eq!(read(&said).head, head);

        let (status, said) = answer(&api, Worker::ReleaseManagerStop(id), Bytes::new()).await;

        assert_eq!(status, StatusCode::NO_CONTENT, "{said}");
        let (_, said) = answer(&api, Worker::ReleaseManagerState(id), state(&head)).await;
        assert_eq!(read(&said).state, ReleaseManagerState::Lost);
    }

    #[tokio::test]
    async fn a_result_in_the_worktree_is_read_with_the_worktrees_head_and_a_bad_commit_is_422() {
        let dir = tempfile::tempdir().unwrap();
        let (mut api, id) = owned(dir.path());
        waiting(&mut api);
        let (worktree, head) = a_repo_in(&api, id).await;
        let result = ReleaseManagerResult::Order {
            order: vec![Placed {
                number: 7,
                why: "it is alone".into(),
            }],
        };
        std::fs::create_dir_all(worktree.join(".factory")).unwrap();
        std::fs::write(
            worktree.join(RESULT),
            format!("head {head}\n{}\n", serde_json::to_string(&result).unwrap()),
        )
        .unwrap();
        let (status, said) = answer(&api, Worker::ReleaseManagerState(id), state(&head)).await;
        assert_eq!(status, StatusCode::OK, "{said}");
        assert_eq!(read(&said).state, ReleaseManagerState::Done { result });
        assert_eq!(read(&said).head, head);

        let (status, said) = answer(&api, Worker::ReleaseManagerState(id), state("abc")).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{said}");
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod base_merge {
    use axum::http::StatusCode;

    use super::arbiter::{answer, owned};
    use super::*;

    const TOKEN: &str = "ghs_baseMergeRouteToken0123456789abcdefg";

    fn ask(base: &str) -> Bytes {
        Bytes::from(serde_json::json!({ "base": base }).to_string())
    }

    #[tokio::test]
    async fn a_merge_for_a_workspace_this_machine_does_not_own_is_404() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _) = owned(dir.path());
        let id = WorkspaceId::random();
        let (status, said) = answer(&api, Worker::MergeBase(id), ask("main")).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{said}");
    }

    #[tokio::test]
    async fn a_base_that_is_no_branch_name_or_a_body_of_another_shape_is_422_and_quotes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        for body in [
            ask("--upload-pack=x"),
            ask(""),
            ask("a..b"),
            Bytes::from(serde_json::json!({ "base": "main", "token": TOKEN }).to_string()),
            Bytes::from(serde_json::json!({ "base": [TOKEN] }).to_string()),
        ] {
            let (status, said) = answer(&api, Worker::MergeBase(id), body).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{said}");
            assert!(!said.contains(TOKEN), "{said}");
        }
    }

    #[tokio::test]
    async fn a_merge_in_a_workspace_the_factory_did_not_make_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        let (status, said) = answer(&api, Worker::MergeBase(id), ask("main")).await;
        assert_eq!(status, StatusCode::CONFLICT, "{said}");
        assert!(
            said.contains("the workspace is not the factory's"),
            "{said}"
        );
    }

    #[tokio::test]
    async fn a_merge_that_could_not_be_taken_back_is_answered_as_one_to_ask_for_again() {
        let Ok(again) = base_merge_refused(BaseMergeRefused::Again("half merged".into())) else {
            panic!("the coordinator was told the merge failed");
        };
        assert_eq!(again.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = axum::body::to_bytes(again.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({ "error": "half merged", "reason": UNANSWERED })
        );
        assert!(matches!(
            base_merge_refused(BaseMergeRefused::Failed("no".into())),
            Err(ApiError::Rejected(StatusCode::CONFLICT, _))
        ));
    }
}
