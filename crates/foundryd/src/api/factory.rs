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
//! - `POST /api/factory/workspaces` `{machine, project, name, checkout, setup, tag}`: makes a
//!   workspace on `machine` with
//!   [`Workspaces::create_with`](crate::workspaces::Workspaces::create_with), `201 {id}`. A
//!   second create with the same `tag` and `name` answers with the first workspace. A workspace
//!   made whose setup could not be started is still `201`, with an `error` beside the `id`.
//! - `POST /api/workspaces/{id}/factory/session` `{project, login, model, effort, message}`:
//!   starts a factory session in the workspace on `message`, `201 {id}`; with no `login`, a gate
//!   session with no GitHub token. A factory session of the project started the same way that
//!   runs in the workspace is `200 {id}` and nothing starts, so a resend starts no second one; one
//!   started the other way is `409`. A login this machine holds no token for is `422`.
//! - `POST /api/workspaces/{id}/factory/file` `{path, commit}`: `.factory/ac-receipt.txt` or
//!   `.factory/review-result.txt` and the worktree read at `commit`, `200 {text, head, status,
//!   blobs, texts, too_large}` with the known secrets hidden; `422`, `404` or `503` otherwise.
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
//!   a tail. Any other is `404`: a session's, whose child holds a token, is read through its
//!   turns.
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
//!   through the coordinator as every shared setting is, `200 {settings}`. A field left out or
//!   one it does not have, a value out of range (`poll_seconds` from 10 to 60), or one Claude
//!   Code would not take as one word (`model`, `effort`), is `422`.
//! - `POST /api/projects/{id}/factory` `{on, paused, logins, priority}`: the project's factory
//!   setting, sent through the coordinator, `200 {factory}`. `priority` is `high`, `normal` or
//!   `low`; left out or `null`, the stored one is kept, and any other value is `422`. `logins`
//!   is the logins in order (duplicates, compared without case, drop all but the first; `login`,
//!   one login, is still read from older clients, and sending both is `422`); it may be left out,
//!   `null` or empty, which names none. Turning a project on is `422` unless
//!   its repo URL starts `https://github.com/` and names a repo: SSH and other hosts are out of
//!   scope. A login is letters, digits and `-`. Turning a project on with no login named takes the
//!   acting coordinator's default login at that moment (`foundryd github default`), and is `422`
//!   when it names none, `503` when its secret store cannot be read. Only that machine's secret
//!   store holds it, so such a request is carried there and decided there, against its copy as the
//!   request reads it; one carried to a machine that no longer acts is `503`, never carried on. A
//!   project that is on acts as its login, so an edit that keeps it on and names none is `422`, and
//!   changes nothing: a turn-on sent again after its answer was lost gets that `422` when the first
//!   was made, which `GET /api/factory` then shows. A turn-on that took the default login answers
//!   it as `default_login`, hidden like any other string while the store reads and given in the clear
//!   only when the answer is `unreadable`; an edit that named logins answers none.
//!   A refusal's answer is `{error, field}`, `field` the key of the field it names: `logins` for
//!   `login` and `logins` sent together, a login that is not one (`secrets::LOGIN_RULE`), a project that is on with none
//!   named, and a turn-on the coordinator has no default login for; `on` for a turn-on of a repo
//!   that is not on GitHub over HTTPS, and for the coordinator's `409` of a fleet switch turned on
//!   beside the host switch. A body of another shape, a project not held and a `503` name none. Any other edit goes through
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
//!   it does not have, a login that is not one (`login` is [`secrets::LOGIN_RULE`]) or a
//!   `vcpu_limit` under 1 is `422`. A refusal's answer, `422` or the `409` of a rule the
//!   coordinator holds, is `{error, field}`, `field` the key of the field it names (`login`,
//!   `vcpu_limit`, `relay`) when it names one; a body of another shape names none.
//! - `POST /api/projects/{id}/host` `{kind, on, paused, template, gate_template}` and an
//!   optional `login`: the project's host setting for the host `kind` (`vims`; any other is
//!   `422`), `200 {host}` with the setting as the coordinator wrote it, login included. The
//!   coordinator writes the login, so the request is carried to the acting coordinator and
//!   made there, as a turn-on of `POST /api/projects/{id}/factory` with no login is; one carried
//!   to a machine that no longer acts is `503`, never carried on. The templates are
//!   trimmed. A field left out or one it does not have is `422`, a
//!   project not held is `404`, and an edit that breaks a project rule (a blank template while
//!   on, a repo not on GitHub, a host turned on beside the fleet switch, and so on) is `409`
//!   with that rule's reason in the coordinator's words. A refusal's answer, that `409` or the
//!   `422` of a kind not known, is `{error, field}`, `field` the key of the field it names
//!   (`kind`, `on`, `paused`, `template`, `gate_template`, `login`, `factory`) when it
//!   names one, also when carried; a turn-on refused for fleet runs not ended adds `runs`, each
//!   `{run, step}` in issue order, also when passed on from `REFUSED_RUNS_SINCE`; no other does.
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
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use foundry_proto::factory::{
    FactorySettings, FactoryStatus, HostKind, HostOptions, HostSettings, POLL_SECONDS_MAX,
    POLL_SECONDS_MIN, PoolMode, Priority, ProjectFactory, ProjectHost, RunId, VimsOptions,
    VimsSettings,
};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::settings::{Edit, SettingKey, SharedSettings, Stamp, StampKey};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::carry::{self, Owner, Worker};
use super::{
    Api, ApiError, created, edit_status, error, no_route, on_store, parse_id, unprocessable,
    unprocessable_field,
};
use crate::coordinator::{Coordinator, CoordinatorError};
use crate::factory::ledger::Ledger;
use crate::factory::messages::{BODY_LIMIT, LINE_LIMIT, Message};
use crate::factory::receipt;
use crate::factory::runs::RunError;
use crate::factory::runs::stop::{self, StopAnswer};
use crate::factory::vims::admission::{ROOM_PATH, RoomAsk};
use crate::factory::vims::relay::Relay;
use crate::factory::vims::relay::keyboard::{self, TakeOver};
use crate::factory::vims::rules;
use crate::factory::worker::{FactoryFile, FileRead, Guard};
use crate::factory::{ActingCoordinator, Leased, Leases, github_repo, status};
use crate::git_auth::NoToken;
use crate::secrets::{self, Secrets, redact};
use crate::sessions::SessionError;
use crate::sessions::factory::{FactoryStart, GateStart, SendRefused, runs_in, runs_on};
use crate::sessions::turns::TurnText;
use crate::store::{Store, StoreError};
use crate::sync::Peers;
use crate::sync::call::{Answer, CARRIED, CallError};
use crate::workspaces::{Checkout, FactoryTag, Setup, WorkspaceError};

/// The most bytes of a terminal's tail answered.
pub const TAIL_LIMIT: usize = 64 * 1024;

/// The factory's routes, merged into [`super::router`].
pub fn router() -> Router<Api> {
    Router::new().merge(worker())
}

/// The routes a run's calls take, [`carry::WORKER_ROUTES`], answered only when carried, each by
/// [`here`].
fn worker() -> Router<Api> {
    let mut router = Router::new();
    for path in carry::WORKER_ROUTES {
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
        Worker::Start(id) => start(api, id, &body).await,
        Worker::End(id) => end(api, id).await,
        Worker::File(id) => file(api, id, &body).await,
        Worker::Message(id) => message(api, id, &body).await,
        Worker::Turn(id) => turn(api, id, &body).await,
        Worker::Tail(id) => tail(api, id).await,
    };
    answered.unwrap_or_else(IntoResponse::into_response)
}

/// `body` as the JSON a route takes: `422` when it is JSON of another shape, `400` when it is
/// no JSON.
fn read<T: DeserializeOwned>(body: &Bytes) -> Result<T, ApiError> {
    serde_json::from_slice(body).map_err(|e| {
        let status = if e.is_data() {
            StatusCode::UNPROCESSABLE_ENTITY
        } else {
            StatusCode::BAD_REQUEST
        };
        ApiError::Rejected(
            status,
            format!("the body is not what this route takes: {e}"),
        )
    })
}

/// [`read`] for a route whose answer must not quote the body: serde's text may hold a string
/// sent in a field of another type or an unknown key, which may be a token pasted in its place.
/// The status is [`read`]'s; the sentence is fixed and names the `fields` the route takes.
fn read_fields<T: DeserializeOwned>(body: &Bytes, fields: &str) -> Result<T, ApiError> {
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

pub async fn ask_room(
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
            "the record of what {path} names has not reached this machine yet, so its owner \
             is not known; nothing was sent"
        ))),
    }
}

/// A message as a call carries it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sent {
    line: String,
    #[serde(default)]
    body: Option<String>,
}

impl Sent {
    /// The message, when its line is one line and its body fits.
    fn checked(self) -> Result<Message, ApiError> {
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
        if body
            .as_ref()
            .is_some_and(|body| body.len() > BODY_LIMIT || body.contains('\0'))
        {
            return Err(unprocessable(format!(
                "a message's body is at most {BODY_LIMIT} bytes, with no NUL"
            )));
        }
        Ok(Message { line, body })
    }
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
}

async fn create(api: &Api, body: &Bytes) -> Result<Response, ApiError> {
    let create: Create = read(body)?;
    if create.machine != api.peers.me() {
        return Ok(error(
            StatusCode::MISDIRECTED_REQUEST,
            format!(
                "this call names machine {}, not this one, and is not carried on",
                create.machine
            ),
        ));
    }
    let made = api
        .workspaces
        .create_with(
            create.project,
            &create.name,
            create.checkout,
            create.setup,
            create.tag,
        )
        .await;
    match made {
        Ok(id) => Ok(created(id)),
        // The workspace exists, so the caller needs its id: a retry would answer with it too.
        Err(
            e @ (WorkspaceError::SetupNotStarted { workspace, .. }
            | WorkspaceError::SetupNotRecorded { workspace, .. }),
        ) => {
            let message = redact(&e.to_string());
            tracing::warn!("api: {message}");
            Ok((
                StatusCode::CREATED,
                Json(serde_json::json!({ "id": workspace.to_string(), "error": message })),
            )
                .into_response())
        }
        Err(e) => Err(e.into()),
    }
}

/// A word Claude Code takes as an option's value: not blank, no white space or control
/// character, and not starting with `-`, so it is never read as an option of its own.
fn one_word(what: &str, text: &str) -> Result<(), ApiError> {
    if text.is_empty()
        || text.starts_with('-')
        || text.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(unprocessable(format!(
            "{what} is one word that does not start with \"-\""
        )));
    }
    Ok(())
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
}

async fn start(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let start: Start = read(body)?;
    one_word("a model", &start.model)?;
    one_word("an effort", &start.effort)?;
    let first = start.message.checked()?;
    let project = start.project;
    let factory = match start.login {
        Some(login) => Begin::Login(FactoryStart {
            project,
            login,
            model: start.model,
            effort: start.effort,
        }),
        None => Begin::Gate(GateStart {
            project,
            model: start.model,
            effort: start.effort,
        }),
    };
    let (sessions, store, me) = (api.sessions.clone(), api.store.clone(), api.peers.me());
    // The workspace's lifecycle lock is held from the look to the start, so two starts of one
    // workspace never both find none running.
    let started = api
        .workspaces
        .start_in(id, move |worktree| async move {
            // Only the project's factory sessions that run here are read, each by its id, and
            // the one with the lowest version answers.
            let running = sessions.factory_sessions(project);
            let found = on_store(&store, move |store| {
                let mut found: Option<(u64, SessionId)> = None;
                for session in running {
                    let Some(record) = store.session(session)? else {
                        continue;
                    };
                    if runs_in(&record, me, id)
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
                    return Err(ApiError::Rejected(
                        StatusCode::CONFLICT,
                        "a factory session of another kind already runs in this workspace"
                            .to_owned(),
                    ));
                }
                return Ok(Started::Running(session));
            }
            match factory {
                Begin::Login(factory) => {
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
fn start_refused(e: SessionError) -> ApiError {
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
    let me = api.peers.me();
    let owned = on_store(&api.store, move |store| store.workspace(id))
        .await?
        .is_some_and(|record| record.owner == me);
    if !owned {
        return Err(ApiError::NotFound(format!("no workspace {id} here")));
    }
    api.sessions.end_factory(id).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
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

fn is_commit(commit: &str) -> bool {
    commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit())
}

async fn file(api: &Api, id: WorkspaceId, body: &Bytes) -> Result<Response, ApiError> {
    let ask: FileAsk = read(body)?;
    let Some(file) = factory_file_named(&ask.path) else {
        return Err(ApiError::Rejected(
            StatusCode::UNPROCESSABLE_ENTITY,
            "path is not a factory file this route reads".to_owned(),
        ));
    };
    if !is_commit(&ask.commit) {
        return Err(ApiError::Rejected(
            StatusCode::UNPROCESSABLE_ENTITY,
            "commit is not a commit sha".to_owned(),
        ));
    }
    let me = api.peers.me();
    let owned = on_store(&api.store, move |store| store.workspace(id))
        .await?
        .is_some_and(|record| record.owner == me);
    if !owned {
        return Err(ApiError::NotFound(format!("no workspace {id} here")));
    }
    let commit = ask.commit;
    let found = api
        .workspaces
        .start_in(id, move |worktree| async move {
            Ok::<_, ApiError>(file_read(&Git::new(), &worktree, file, &commit).await)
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
    let value = blocking(move || hidden(value, secrets.as_deref())).await??;
    Ok(Json(value).into_response())
}

fn hidden(mut value: Value, secrets: Option<&dyn Secrets>) -> Result<Value, ApiError> {
    secrets
        .map_or(Err(Unreadable), |secrets| {
            hide_answer(&mut value, &|text| secrets::hide_known(text, secrets))
        })
        .map(|()| value)
        .map_err(|Unreadable| {
            ApiError::Rejected(
                StatusCode::SERVICE_UNAVAILABLE,
                "the secret store could not be read, so the answer, which must have the known \
                 secrets hidden, is not shown"
                    .to_owned(),
            )
        })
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

const RECEIPT_CAP: usize = 256 * 1024;
const TEXT_CAP: u64 = 1024 * 1024;
const TEXTS_CAP: u64 = 3 * 1024 * 1024;
const NAMED_CAP: usize = 500;
const GIT_LIMIT: Duration = Duration::from_secs(30);
const READ_LIMIT: Duration = Duration::from_secs(60);

struct Git {
    program: std::ffi::OsString,
    limit: Duration,
    total: Duration,
}

#[derive(Debug)]
enum ReadError {
    BadCommit,
    Failed(&'static str),
}

impl Git {
    fn new() -> Self {
        Self {
            program: "git".into(),
            limit: GIT_LIMIT,
            total: READ_LIMIT,
        }
    }

    async fn run(
        &self,
        worktree: &std::path::Path,
        args: &[&str],
    ) -> Result<std::process::Output, ReadError> {
        self.run_with(worktree, args, std::process::Stdio::null())
            .await
    }

    async fn run_with(
        &self,
        worktree: &std::path::Path,
        args: &[&str],
        stdin: std::process::Stdio,
    ) -> Result<std::process::Output, ReadError> {
        let mut command = std::process::Command::new(&self.program);
        command.env_clear();
        if let Some(path) = std::env::var_os("PATH") {
            command.env("PATH", path);
        }
        crate::git_auth::harden(&mut command);
        command
            .arg("--literal-pathspecs")
            .args(args)
            .current_dir(worktree)
            .stdin(stdin);
        let mut command = tokio::process::Command::from(command);
        match crate::process::output_within(&mut command, self.limit).await {
            None => Err(ReadError::Failed("a git call did not finish in time")),
            Some(Err(_)) => Err(ReadError::Failed("a git call could not run")),
            Some(Ok(out)) => Ok(out),
        }
    }

    async fn out(&self, worktree: &std::path::Path, args: &[&str]) -> Result<String, ReadError> {
        let out = self.run(worktree, args).await?;
        if !out.status.success() {
            return Err(ReadError::Failed("a git call failed"));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }
}

async fn file_read(
    git: &Git,
    worktree: &std::path::Path,
    file: FactoryFile,
    commit: &str,
) -> Result<FileRead, ReadError> {
    tokio::time::timeout(git.total, read_at(git, worktree, file, commit))
        .await
        .unwrap_or(Err(ReadError::Failed("the read did not finish in time")))
}

async fn read_at(
    git: &Git,
    worktree: &std::path::Path,
    file: FactoryFile,
    commit: &str,
) -> Result<FileRead, ReadError> {
    let verified = git
        .run(
            worktree,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{commit}^{{commit}}"),
            ],
        )
        .await?;
    match verified.status.code() {
        Some(0) => {}
        Some(1) => return Err(ReadError::BadCommit),
        _ => return Err(ReadError::Failed("a git call failed")),
    }
    let mut text = file_text(worktree, file);
    let mut too_large = Vec::new();
    if text.as_ref().is_some_and(|text| text.len() > RECEIPT_CAP) {
        text = None;
        too_large.push(file.path().to_owned());
    }
    let mut found = FileRead {
        head: git
            .out(worktree, &["rev-parse", "HEAD"])
            .await?
            .trim()
            .to_owned(),
        status: status_paths(
            &git.out(
                worktree,
                &["status", "--porcelain=v1", "-z", "--untracked-files=normal"],
            )
            .await?,
        ),
        ..FileRead::default()
    };
    if let (FactoryFile::AcReceipt, Some(text)) = (file, &text) {
        let named = receipt::named_paths(text);
        let plain: Vec<&str> = named
            .paths
            .iter()
            .map(String::as_str)
            .filter(|path| plain_path(path))
            .collect();
        let (wanted, skipped) = plain.split_at(plain.len().min(NAMED_CAP));
        too_large.extend(skipped.iter().map(|path| (*path).to_owned()));
        if !wanted.is_empty() {
            let mut args = vec!["ls-tree", "-z", "--long", commit, "--"];
            args.extend(wanted);
            let listed = git.out(worktree, &args).await?;
            let mut entries = tree_blobs(&listed);
            entries.sort();
            let mut total = 0u64;
            let mut read = Vec::new();
            for (path, object, size) in entries {
                if !named.paths.contains(&path) {
                    continue;
                }
                found.blobs.insert(path.clone());
                if !named.tests.contains(&path) {
                    continue;
                }
                if size > TEXT_CAP || total + size > TEXTS_CAP {
                    too_large.push(path);
                    continue;
                }
                total += size;
                read.push((path, object));
            }
            let texts = blob_texts(git, worktree, &read).await?;
            found
                .texts
                .extend(read.into_iter().map(|(path, _)| path).zip(texts));
        }
    }
    found.text = text;
    found.too_large = too_large;
    fit(&mut found, super::carry::CARRIED_FILE)?;
    Ok(found)
}

async fn blob_texts(
    git: &Git,
    worktree: &std::path::Path,
    blobs: &[(String, String)],
) -> Result<Vec<String>, ReadError> {
    use std::io::Write;

    if blobs.is_empty() {
        return Ok(Vec::new());
    }
    let (reader, mut writer) =
        std::io::pipe().map_err(|_| ReadError::Failed("a git call could not run"))?;
    let objects: String = blobs
        .iter()
        .map(|(_, object)| format!("{object}\n"))
        .collect();
    std::thread::spawn(move || writer.write_all(objects.as_bytes()));
    let out = git
        .run_with(worktree, &["cat-file", "--batch"], reader.into())
        .await?;
    if !out.status.success() {
        return Err(ReadError::Failed("a git call failed"));
    }
    let mut rest = out.stdout.as_slice();
    let mut texts = Vec::with_capacity(blobs.len());
    for (_, object) in blobs {
        let text = batch_blob(&mut rest, object)
            .ok_or(ReadError::Failed("a git call answered what was not asked"))?;
        texts.push(String::from_utf8_lossy(text).into_owned());
    }
    Ok(texts)
}

fn batch_blob<'a>(rest: &mut &'a [u8], object: &str) -> Option<&'a [u8]> {
    let end = rest.iter().position(|b| *b == b'\n')?;
    let header = std::str::from_utf8(&rest[..end]).ok()?;
    let size: usize = header
        .strip_prefix(object)?
        .strip_prefix(" blob ")?
        .parse()
        .ok()?;
    let body = rest.get(end + 1..end + 1 + size)?;
    *rest = rest.get(end + 1 + size..)?.strip_prefix(b"\n")?;
    Some(body)
}

fn fit(found: &mut FileRead, cap: usize) -> Result<(), ReadError> {
    let over = |found: &FileRead| {
        serde_json::to_vec(found)
            .map_or(usize::MAX, |bytes| bytes.len() + 1)
            .saturating_sub(cap)
    };
    let mut left = over(found);
    while left > 0 {
        let Some((path, text)) = found.texts.pop_last() else {
            return Err(ReadError::Failed(
                "the answer is too large to carry even with no test texts",
            ));
        };
        let freed = serde_json::to_vec(&text).map_or(0, |bytes| bytes.len());
        found.too_large.push(path);
        left = left.saturating_sub(freed);
        if left == 0 {
            left = over(found);
        }
    }
    Ok(())
}

fn tree_blobs(listed: &str) -> Vec<(String, String, u64)> {
    listed
        .split('\0')
        .filter_map(|entry| {
            let (meta, path) = entry.split_once('\t')?;
            let mut fields = meta.split_whitespace();
            let (_mode, kind, object, size) = (
                fields.next()?,
                fields.next()?,
                fields.next()?,
                fields.next()?,
            );
            if kind != "blob" {
                return None;
            }
            Some((path.to_owned(), object.to_owned(), size.parse().ok()?))
        })
        .collect()
}

fn file_text(worktree: &std::path::Path, file: FactoryFile) -> Option<String> {
    use nix::fcntl::{OFlag, open, openat};
    use nix::sys::stat::{Mode, SFlag, fstat};
    use std::io::Read;

    let (dir, name) = file.path().split_once('/')?;
    let root = open(
        worktree,
        OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC,
        Mode::empty(),
    )
    .ok()?;
    let factory = openat(
        &root,
        dir,
        OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
        Mode::empty(),
    )
    .ok()?;
    let handle = openat(
        &factory,
        name,
        OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
        Mode::empty(),
    )
    .ok()?;
    if fstat(&handle).ok()?.st_mode & SFlag::S_IFMT.bits() != SFlag::S_IFREG.bits() {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::from(handle)
        .take(RECEIPT_CAP as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn plain_path(path: &str) -> bool {
    !path.is_empty()
        && std::path::Path::new(path)
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
}

fn status_paths(porcelain: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let mut entries = porcelain.split('\0');
    while let Some(entry) = entries.next() {
        let (Some(code), Some(path)) = (entry.get(..2), entry.get(3..)) else {
            continue;
        };
        if code.contains(['R', 'C']) {
            entries.next();
        }
        paths.push(path.to_owned());
    }
    paths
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

#[derive(Serialize, Deserialize)]
pub(crate) struct NotSent {
    pub(crate) error: String,
    #[serde(flatten)]
    pub(crate) reason: NotSentReason,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub(crate) enum NotSentReason {
    NotIdle,
    CountRose { now: u64 },
    NoSuchSession,
    BodyWithoutPath,
    SecretsUnreadable,
    Failed { prompts: Option<u64> },
}

impl From<&SendRefused> for NotSent {
    fn from(refused: &SendRefused) -> Self {
        let reason = match refused {
            SendRefused::NotIdle => NotSentReason::NotIdle,
            SendRefused::CountRose { now } => NotSentReason::CountRose { now: *now },
            SendRefused::NoSuchSession => NotSentReason::NoSuchSession,
            SendRefused::BodyWithoutPath => NotSentReason::BodyWithoutPath,
            SendRefused::SecretsUnreadable => NotSentReason::SecretsUnreadable,
            SendRefused::Failed { prompts, .. } => NotSentReason::Failed { prompts: *prompts },
        };
        Self {
            error: redact(&refused.to_string()),
            reason,
        }
    }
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
        .is_some_and(|record| runs_on(&record, me));
    if runs {
        return Err(ApiError::NotFound(format!(
            "turn {} of factory session {id} is not written yet",
            asked.turn
        )));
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
    last_bytes(&redact(fetched), TAIL_LIMIT).to_owned()
}

/// The last `max` bytes of `text` at most, cut on a character boundary.
fn last_bytes(text: &str, max: usize) -> &str {
    let mut at = text.len().saturating_sub(max);
    while !text.is_char_boundary(at) {
        at += 1;
    }
    &text[at..]
}

/// The start every repo URL a factory may be turned on for has.
pub const GITHUB_HTTPS: &str = "https://github.com/";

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
}

/// The Factory view's routes. The caller guards them as it guards the rest of the API.
pub fn view_router(view: View) -> Router {
    Router::new()
        .route("/api/factory", get(overview))
        .route("/api/factory/runs/{id}", get(run_events))
        .route("/api/factory/runs/{id}/stop", post(stop_run))
        .route("/api/sessions/{id}/take-over", post(take_over_session))
        .route("/api/sessions/{id}/hand-back", post(hand_back_session))
        .route("/api/factory/settings", post(fleet_settings))
        .route("/api/projects/{id}/factory", post(project_factory))
        .route("/api/factory/hosts/vims", post(vims_settings))
        .route("/api/projects/{id}/host", post(project_host))
        .route(ROOM_PATH, post(room))
        .with_state(Arc::new(view))
}

/// The status believed of each project of `settings`, with the machine that wrote it, read from
/// `store`, with `online` the machines heard from: see [`status::believed`]. A project none is
/// believed of is left out.
pub(super) fn believed_statuses(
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

/// What joins the strings of a value into the one text [`hide_strings`] hides: a line break on
/// each side, so the password of a URL is read within its own string, and between them a
/// character that is no gap and in no secret, so no secret is matched across two strings.
pub(super) const JOINT: &str = "\n\u{E000}\n";

/// The character between the line breaks of [`JOINT`].
pub(super) const JOINT_MARK: char = '\u{E000}';

/// The secret store could not be read, so nothing that was to be hidden may be shown.
#[derive(Debug)]
pub(super) struct Unreadable;

/// Every string of `value` in order, its objects' keys left out.
fn strings_of<'a>(value: &'a mut Value, texts: &mut Vec<&'a mut String>) {
    match value {
        Value::String(text) => texts.push(text),
        Value::Array(items) => {
            for item in items {
                strings_of(item, texts);
            }
        }
        Value::Object(fields) => {
            for field in fields.values_mut() {
                strings_of(field, texts);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

fn all_unreadable(mut value: Value) -> Value {
    let mut texts = Vec::new();
    strings_of(&mut value, &mut texts);
    for text in texts {
        *text = secrets::HIDDEN_UNREADABLE.to_owned();
    }
    value
}

/// Every string in `value` passed through `hide`, which reads the secret store each time it is
/// called: the strings are joined by [`JOINT`] and hidden in one call, or each in a call of its
/// own when one of them holds the joint's middle character or the hidden text no longer splits
/// into as many. The
/// keys of its objects stay as they are. A `hide` that answers
/// [`HIDDEN_UNREADABLE`](secrets::HIDDEN_UNREADABLE) for text that did not say so is a store
/// that could not be read: [`Unreadable`], and `value` is left as it was, never half hidden.
pub(super) fn hide_strings(
    value: &mut Value,
    hide: &dyn Fn(&str) -> String,
) -> Result<(), Unreadable> {
    let mut texts = Vec::new();
    strings_of(value, &mut texts);
    texts.retain(|text| !text.is_empty());
    if texts.is_empty() {
        return Ok(());
    }
    let unread = |text: &str, hidden: &str| {
        hidden == secrets::HIDDEN_UNREADABLE && text != secrets::HIDDEN_UNREADABLE
    };
    // A string with the joint's middle in it is hidden on its own: one that ended with the
    // joint's start would split back at the wrong place.
    if !texts.iter().any(|text| text.contains(JOINT_MARK)) {
        let joined = texts
            .iter()
            .map(|text| text.as_str())
            .collect::<Vec<_>>()
            .join(JOINT);
        let hidden = hide(&joined);
        if unread(&joined, &hidden) {
            return Err(Unreadable);
        }
        let parts: Vec<&str> = hidden.split(JOINT).collect();
        if parts.len() == texts.len() {
            for (text, part) in texts.into_iter().zip(parts) {
                *text = part.to_owned();
            }
            return Ok(());
        }
    }
    let mut hidden = Vec::with_capacity(texts.len());
    for text in &texts {
        let one = hide(text);
        if unread(text, &one) {
            return Err(Unreadable);
        }
        hidden.push(one);
    }
    for (text, one) in texts.into_iter().zip(hidden) {
        *text = one;
    }
    Ok(())
}

/// Runs `work` on the blocking pool, as a read of the secret store may block.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(work).await.map_err(|e| {
        ApiError::Rejected(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("the work did not finish: {e}"),
        )
    })
}

impl View {
    /// `value` with every string in it hidden as [`secrets::hide_known`] hides it, or `503`
    /// when the secret store cannot be read, so nothing of it is shown.
    async fn hidden(&self, mut value: Value) -> Result<Value, ApiError> {
        let secrets = self.secrets.clone();
        blocking(move || {
            hide_strings(&mut value, &|text| secrets::hide_known(text, &*secrets)).map(|()| value)
        })
        .await?
        .map_err(|Unreadable| {
            ApiError::Rejected(
                StatusCode::SERVICE_UNAVAILABLE,
                "the secret store could not be read, so the answer, which must have the known \
                 secrets hidden, is not shown"
                    .to_owned(),
            )
        })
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
        if self.hide(probe.to_owned()).await == secrets::HIDDEN_UNREADABLE {
            return Err(ApiError::Rejected(
                StatusCode::SERVICE_UNAVAILABLE,
                "the secret store could not be read, so nothing was done: the answer must have \
                 the known secrets hidden"
                    .to_owned(),
            ));
        }
        Ok(())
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

    /// Where an edit that needs the acting coordinator's own secret store is made: on that
    /// machine. `None` there. On any other, the acting coordinator's answer to the request,
    /// `path` with `body`, carried there; a request carried here is `503`, never carried on.
    async fn at_coordinator(
        &self,
        headers: &HeaderMap,
        path: &str,
        body: &Bytes,
    ) -> Result<Option<Response>, ApiError> {
        let acting = self.coordinator.acting().await?;
        if acting == self.peers.me() {
            return Ok(None);
        }
        if headers.contains_key(CARRIED) {
            return Err(ApiError::Rejected(
                StatusCode::SERVICE_UNAVAILABLE,
                "this machine no longer acts as coordinator, so the edit was not made here; send \
                 it again"
                    .to_owned(),
            ));
        }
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
                    _ => return Err(ApiError::Rejected(edit_status(&e), e.to_string())),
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

fn conflict(message: String) -> ApiError {
    ApiError::Rejected(StatusCode::CONFLICT, message)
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
    let repo = run.repo().to_owned();
    // A carried stop is answered where it landed, and never carried on.
    if headers.contains_key(CARRIED) {
        return Err(conflict(format!(
            "this machine does not hold the lease of {repo}, so the stop was not written: only \
             the lease holder writes it"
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
            .filter_map(|project| believed.get(&project.id))
            .find(|(_, status)| status.holds)
            .map(|(writer, _)| *writer))
    })
    .await?;
    match holder {
        Some(holder) if holder != me => {
            let path = format!("/api/factory/runs/{run}/stop");
            Ok(view.carry_to(holder, &path, None, &[]).await)
        }
        Some(_) => Err(conflict(format!(
            "this machine's status says it holds the lease of {repo}, but it no longer does, \
             so the stop was not written; try again once the lease is held"
        ))),
        None => Err(conflict(format!(
            "no machine is known to hold the lease of {repo}, so the stop was not written; try \
             again once its factory holds its lease"
        ))),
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
    let secrets = view.secrets.clone();
    let hide: crate::factory::ledger::Hide =
        Arc::new(move |text: &str| secrets::hide_known(text, &*secrets));
    let ledger = Ledger::new(view.store.clone(), view.peers.me(), generation, hide);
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
        "model" => Some("a model is one word that does not start with \"-\"".to_owned()),
        "effort" => Some("an effort is one word that does not start with \"-\"".to_owned()),
        "pool" => Some(format!(
            "the pool setting is {}",
            PoolMode::ALL
                .map(|mode| format!("{:?}", mode.name()))
                .join(" or ")
        )),
        _ => None,
    }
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
    let held_pool = on_store(&view.store, |store| {
        Ok(store.settings()?.factory.unwrap_or_default().pool)
    })
    .await?;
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
    for (key, text) in [("model", &settings.model), ("effort", &settings.effort)] {
        if one_word(key, text).is_err() {
            return Err(fleet_field_refused(key));
        }
    }
    view.readable().await?;
    view.edit(Edit::SetFactory {
        settings: settings.clone(),
    })
    .await?;
    view.answer_made(serde_json::json!({ "settings": to_json(&settings)? }))
        .await
}

/// Whether a project on `repo` may have its factory on: an `https://github.com/` URL that
/// names a repo.
fn on_github_https(repo: &str) -> bool {
    repo.starts_with(GITHUB_HTTPS) && github_repo(repo).is_some()
}

/// A project's factory setting as an edit sends it: whole, but for a login it may leave out.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectEdit {
    on: bool,
    paused: bool,
    /// Absent, `null` or blank names none. Older clients send this one.
    #[serde(default)]
    login: Option<String>,
    /// The logins in order. Absent, `null` or an empty list names none.
    #[serde(default)]
    logins: Option<Vec<String>>,
    /// Absent or `null` keeps the stored priority, so a client that does not know the field
    /// never resets it.
    #[serde(default)]
    priority: Option<Priority>,
}

async fn project_factory(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let project = parse_id(&id, "project", ProjectId)?;
    let edit: ProjectEdit = read(&body)?;
    if edit.login.is_some() && edit.logins.is_some() {
        return Err(unprocessable_field(
            "send either login or logins, not both: name the logins in logins".to_owned(),
            rules::field::LOGINS,
        ));
    }
    // What a client on the previous release sends: the whole setting with `login` alone.
    let login_only = edit.logins.is_none() && edit.login.is_some();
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
        if !named.iter().any(|kept| kept.eq_ignore_ascii_case(login)) {
            named.push(login.to_owned());
        }
    }
    let settings = on_store(&view.store, |store| store.settings()).await?;
    let Some(held_project) = settings.projects.iter().find(|p| p.id == project) else {
        return Err(ApiError::NotFound(format!("no project {project} here")));
    };
    let refused_url = || {
        unprocessable_field(
            format!(
                "the factory of {:?} cannot be turned on: its repo URL does not start \
                 {GITHUB_HTTPS} and name a repo there, and a factory reaches GitHub only over HTTPS",
                held_project.name
            ),
            rules::field::ON,
        )
    };
    let held_on = settings
        .project_factory
        .get(&project)
        .is_some_and(|factory| factory.on);
    let mut default_login = None;
    let logins = match named {
        named if !named.is_empty() => {
            if edit.on && !held_on && !on_github_https(&held_project.repo) {
                return Err(refused_url());
            }
            // A `login`-only edit naming the stored first login keeps the stored list, so a
            // client on the previous release that toggles the pause does not cut it to one.
            let stored = settings
                .project_factory
                .get(&project)
                .map(|factory| &factory.logins)
                .filter(|stored| {
                    login_only
                        && stored
                            .first()
                            .is_some_and(|first| first.eq_ignore_ascii_case(&named[0]))
                });
            stored.cloned().unwrap_or(named)
        }
        _ if !edit.on => Vec::new(),
        _ => {
            // On with no login: only a turn-on takes one, the acting coordinator's default at
            // that moment (F4), which only that machine's secret store holds. So the edit is
            // decided there, against its copy as read now.
            let path = format!("/api/projects/{project}/factory");
            if let Some(answer) = view.at_coordinator(&headers, &path, &body).await? {
                return Ok(answer);
            }
            if held_on {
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
            if !on_github_https(&held_project.repo) {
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
    let factory = ProjectFactory {
        on: edit.on,
        logins,
        paused: edit.paused,
        priority: edit
            .priority
            .unwrap_or_else(|| settings.priority_of(project)),
        ..ProjectFactory::default()
    };
    view.readable().await?;
    view.edit(Edit::SetProjectFactory {
        project,
        factory: factory.clone(),
    })
    .await?;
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
    if !secrets::is_login(login) {
        return Err(unprocessable_field(
            format!(
                "the login of host:vims is a GitHub login, which is {}",
                secrets::LOGIN_RULE
            ),
            rules::field::LOGIN,
        ));
    }
    if sent.vcpu_limit < 1 {
        return Err(unprocessable_field(
            "the vCPU limit of host:vims is at least 1".to_owned(),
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
#[serde(deny_unknown_fields)]
struct ProjectHostEdit {
    kind: String,
    on: bool,
    paused: bool,
    template: String,
    gate_template: String,
    /// Absent names none; the coordinator writes the login, and refuses one it would not write.
    #[serde(default)]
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
    if !settings.projects.iter().any(|p| p.id == project) {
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
    // Numbered here, so this machine's copy holds it already, unless the role moved on while
    // the edit was made: then the answer is the setting as sent.
    let key = StampKey::Setting(SettingKey::ProjectHost(project));
    let held = on_store(&view.store, |store| store.settings()).await?;
    if held.stamps.get(&key).is_some_and(|at| *at >= stamp)
        && let Some(stored) = held.project_host.get(&project)
    {
        host = stored.clone();
    }
    view.answer_made(serde_json::json!({ "host": to_json(&host)? }))
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn strings_are_hidden_in_one_read_each_on_its_own_and_an_unreadable_store_hides_the_whole() {
        let reads = std::sync::atomic::AtomicUsize::new(0);
        let token = "ghp_0123456789abcdefghij";
        let hide = |text: &str| {
            reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            text.replace(token, "***")
        };
        let mut value = serde_json::json!({
            "a": format!("x {token} y"),
            "b": ["", "plain", {"c": token}],
            "n": 3,
        });
        hide_strings(&mut value, &hide).unwrap();
        assert_eq!(
            value,
            serde_json::json!({"a": "x *** y", "b": ["", "plain", {"c": "***"}], "n": 3})
        );
        assert_eq!(
            reads.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "one read"
        );

        // A string that holds the joint, or any of its middle, is hidden on its own, so no
        // text moves from one string to the next.
        let mut value = serde_json::json!([format!("a{JOINT}b {token}"), "c"]);
        hide_strings(&mut value, &hide).unwrap();
        assert_eq!(value, serde_json::json!([format!("a{JOINT}b ***"), "c"]));
        assert_eq!(JOINT, format!("\n{JOINT_MARK}\n"));
        let mut value = serde_json::json!([format!("a\n{JOINT_MARK}"), format!("b {token}")]);
        hide_strings(&mut value, &hide).unwrap();
        assert_eq!(
            value,
            serde_json::json!([format!("a\n{JOINT_MARK}"), "b ***"])
        );

        let unreadable = |_: &str| crate::secrets::HIDDEN_UNREADABLE.to_owned();
        let mut value = serde_json::json!({"a": "one", "b": "two"});
        assert!(hide_strings(&mut value, &unreadable).is_err());
        let mut value = serde_json::json!({"a": "one"});
        assert!(hide_strings(&mut value, &unreadable).is_err());
        // Text that already says so is not taken for a store that cannot be read.
        let mut value = serde_json::json!({"a": crate::secrets::HIDDEN_UNREADABLE});
        hide_strings(&mut value, &|text: &str| text.to_owned()).unwrap();
        let mut value = serde_json::json!({"a": "", "n": 1});
        hide_strings(&mut value, &unreadable).unwrap();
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

            let Ok(shown) = hidden(answer(), Some(&store)) else {
                panic!("a readable store refused the answer");
            };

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

            assert!(refused(hidden(answer(), Some(&store))));
        }

        #[test]
        fn the_route_answers_503_and_shows_nothing_with_no_secret_store() {
            assert!(refused(hidden(answer(), None)));
        }
    }

    #[test]
    fn a_tail_is_cut_to_its_last_bytes_on_a_character_boundary() {
        let text = format!("é{}", "x".repeat(10));
        assert_eq!(last_bytes(&text, 11), "x".repeat(10));
        assert_eq!(last_bytes(&text, 12), text);
        assert_eq!(last_bytes("short", TAIL_LIMIT), "short");
    }

    mod factory_file {
        use std::path::Path;

        use tempfile::TempDir;

        use super::*;

        fn git(dir: &Path, args: &[&str]) {
            let out = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
                .args(args)
                .current_dir(dir)
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {out:?}");
        }

        fn write(dir: &Path, path: &str, text: &str) {
            let file = dir.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }

        fn repo() -> TempDir {
            let dir = tempfile::tempdir().unwrap();
            git(dir.path(), &["init", "-q", "-b", "main"]);
            write(dir.path(), "src/a.rs", "fn a() {}\n");
            write(dir.path(), "tests/a.rs", "#[test]\nfn a() {}\n");
            write(dir.path(), "old.txt", "old\n");
            git(dir.path(), &["add", "."]);
            git(dir.path(), &["commit", "-q", "-m", "first"]);
            dir
        }

        fn head(dir: &Path) -> String {
            let out = std::process::Command::new("git")
                .args(["rev-parse", "HEAD"])
                .current_dir(dir)
                .output()
                .unwrap();
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        }

        #[tokio::test]
        async fn a_missing_file_has_no_text_and_the_head_is_read_with_a_clean_status() {
            let dir = repo();

            let read = file_read(
                &Git::new(),
                dir.path(),
                FactoryFile::ReviewResult,
                &head(dir.path()),
            )
            .await
            .unwrap();

            assert_eq!(read.text, None);
            assert_eq!(read.head, head(dir.path()));
            assert_eq!(read.status, Vec::<String>::new());
            assert!(read.blobs.is_empty() && read.texts.is_empty());
        }

        #[tokio::test]
        async fn a_review_result_is_read_as_text_and_names_no_blobs() {
            let dir = repo();
            write(dir.path(), ".factory/review-result.txt", "pass\n");
            let sha = head(dir.path());

            let read = file_read(&Git::new(), dir.path(), FactoryFile::ReviewResult, &sha)
                .await
                .unwrap();

            assert_eq!(read.text.as_deref(), Some("pass\n"));
            assert_eq!(read.status, vec![".factory/".to_owned()]);
            assert!(read.blobs.is_empty() && read.texts.is_empty());
        }

        #[tokio::test]
        async fn the_status_names_each_changed_path_an_untracked_directory_and_a_rename_by_its_new_path()
         {
            let dir = repo();
            write(dir.path(), "src/a.rs", "fn changed() {}\n");
            write(dir.path(), "new/one.txt", "1\n");
            write(dir.path(), "new/two.txt", "2\n");
            git(dir.path(), &["mv", "old.txt", "renamed.txt"]);
            let sha = head(dir.path());

            let read = file_read(&Git::new(), dir.path(), FactoryFile::AcReceipt, &sha)
                .await
                .unwrap();

            let mut status = read.status;
            status.sort();
            assert_eq!(status, vec!["new/", "renamed.txt", "src/a.rs"]);
        }

        #[tokio::test]
        async fn a_receipt_names_the_blobs_of_the_commit_and_the_text_of_its_tests_only() {
            let dir = repo();
            let receipt = "criterion: One.\n\
                test: tests/a.rs\n\
                test: verified old.txt\n\
                implementation: src/a.rs\n\
                implementation: src\n\
                implementation: missing.rs\n\
                implementation: ../outside.rs\n\
                implementation: /etc/passwd\n\
                result: pass\n";
            write(dir.path(), ".factory/ac-receipt.txt", receipt);
            let sha = head(dir.path());

            let read = file_read(&Git::new(), dir.path(), FactoryFile::AcReceipt, &sha)
                .await
                .unwrap();

            assert_eq!(read.text.as_deref(), Some(receipt));
            let blobs: Vec<&str> = read.blobs.iter().map(String::as_str).collect();
            assert_eq!(blobs, vec!["old.txt", "src/a.rs", "tests/a.rs"]);
            assert_eq!(
                read.texts.into_iter().collect::<Vec<_>>(),
                vec![("tests/a.rs".to_owned(), "#[test]\nfn a() {}\n".to_owned())]
            );
        }

        #[tokio::test]
        async fn a_path_is_blob_of_the_named_commit_not_of_the_worktree() {
            let dir = repo();
            let first = head(dir.path());
            write(dir.path(), "later.rs", "fn later() {}\n");
            git(dir.path(), &["add", "later.rs"]);
            git(dir.path(), &["commit", "-q", "-m", "second"]);
            write(
                dir.path(),
                ".factory/ac-receipt.txt",
                "criterion: One.\ntest: later.rs\nimplementation: src/a.rs\nresult: pass\n",
            );

            let read = file_read(&Git::new(), dir.path(), FactoryFile::AcReceipt, &first)
                .await
                .unwrap();

            let blobs: Vec<&str> = read.blobs.iter().map(String::as_str).collect();
            assert_eq!(blobs, vec!["src/a.rs"]);
            assert_eq!(read.head, head(dir.path()));
        }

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
            assert!(is_commit("0123456789abcdef0123456789abcdef01234567"));
            assert!(!is_commit("abc123"));
            assert!(is_commit("0123456789ABCDEF0123456789abcdef01234567"));
            assert!(!is_commit("0123456789abcdef0123456789abcdef0123456"));
            assert!(!is_commit("0123456789abcdef0123456789abcdef0123456g"));
            assert!(!is_commit(""));
            assert!(!is_commit("--all"));
            assert!(!is_commit("HEAD"));
            assert!(!is_commit(&"a".repeat(41)));
        }

        #[tokio::test]
        async fn a_linked_factory_file_that_leaves_the_worktree_is_not_read() {
            let dir = repo();
            let outside = tempfile::tempdir().unwrap();
            write(outside.path(), "secret.txt", "outside\n");
            std::fs::create_dir_all(dir.path().join(".factory")).unwrap();
            std::os::unix::fs::symlink(
                outside.path().join("secret.txt"),
                dir.path().join(".factory/review-result.txt"),
            )
            .unwrap();

            let read = file_read(
                &Git::new(),
                dir.path(),
                FactoryFile::ReviewResult,
                &head(dir.path()),
            )
            .await
            .unwrap();

            assert_eq!(read.text, None);
        }

        async fn read_ac(dir: &Path) -> FileRead {
            tokio::time::timeout(
                std::time::Duration::from_secs(20),
                file_read(&Git::new(), dir, FactoryFile::AcReceipt, &head(dir)),
            )
            .await
            .expect("the read must not hang")
            .unwrap()
        }

        #[tokio::test]
        async fn a_factory_directory_that_is_a_link_is_not_read_even_inside_the_worktree() {
            let dir = repo();
            write(dir.path(), "elsewhere/ac-receipt.txt", "criterion: One.\n");
            std::os::unix::fs::symlink(dir.path().join("elsewhere"), dir.path().join(".factory"))
                .unwrap();

            assert_eq!(read_ac(dir.path()).await.text, None);
        }

        #[tokio::test]
        async fn a_factory_file_that_is_a_link_to_a_file_inside_the_worktree_is_not_read() {
            let dir = repo();
            write(dir.path(), "elsewhere/real.txt", "criterion: One.\n");
            std::fs::create_dir_all(dir.path().join(".factory")).unwrap();
            std::os::unix::fs::symlink(
                dir.path().join("elsewhere/real.txt"),
                dir.path().join(".factory/ac-receipt.txt"),
            )
            .unwrap();

            assert_eq!(read_ac(dir.path()).await.text, None);
        }

        #[tokio::test]
        async fn a_fifo_at_the_factory_file_name_is_not_read_and_does_not_hang() {
            let dir = repo();
            std::fs::create_dir_all(dir.path().join(".factory")).unwrap();
            nix::unistd::mkfifo(
                &dir.path().join(".factory/ac-receipt.txt"),
                nix::sys::stat::Mode::from_bits_truncate(0o600),
            )
            .unwrap();

            assert_eq!(read_ac(dir.path()).await.text, None);
        }

        #[tokio::test]
        async fn a_fifo_at_the_factory_directory_name_is_not_read_and_does_not_hang() {
            let dir = repo();
            nix::unistd::mkfifo(
                &dir.path().join(".factory"),
                nix::sys::stat::Mode::from_bits_truncate(0o600),
            )
            .unwrap();

            assert_eq!(read_ac(dir.path()).await.text, None);
        }

        #[tokio::test]
        async fn a_directory_at_the_factory_file_name_is_not_read() {
            let dir = repo();
            std::fs::create_dir_all(dir.path().join(".factory/ac-receipt.txt")).unwrap();

            assert_eq!(read_ac(dir.path()).await.text, None);
        }

        #[tokio::test]
        async fn a_plain_factory_file_is_still_read() {
            let dir = repo();
            write(dir.path(), ".factory/ac-receipt.txt", "criterion: One.\n");

            assert_eq!(
                read_ac(dir.path()).await.text.as_deref(),
                Some("criterion: One.\n")
            );
        }

        fn script(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        }

        fn receipt_for(dir: &Path) -> String {
            let receipt =
                "criterion: One.\ntest: tests/a.rs\nimplementation: src/a.rs\nresult: pass\n";
            write(dir, ".factory/ac-receipt.txt", receipt);
            head(dir)
        }

        #[tokio::test]
        async fn a_replace_ref_in_the_worktree_does_not_change_what_is_read_at_the_commit() {
            let dir = repo();
            let sha = receipt_for(dir.path());
            let blob = |text: &str| {
                let path = dir.path().join("swap.txt");
                std::fs::write(&path, text).unwrap();
                let out = std::process::Command::new("git")
                    .args(["hash-object", "-w", "swap.txt"])
                    .current_dir(dir.path())
                    .output()
                    .unwrap();
                String::from_utf8(out.stdout).unwrap().trim().to_owned()
            };
            let original = blob("#[test]\nfn a() {}\n");
            let other = blob("fn swapped() {}\n");
            git(dir.path(), &["replace", &original, &other]);
            let shown = std::process::Command::new("git")
                .args(["show", &format!("{sha}:tests/a.rs")])
                .current_dir(dir.path())
                .output()
                .unwrap();
            assert_eq!(String::from_utf8_lossy(&shown.stdout), "fn swapped() {}\n");

            let read = file_read(&Git::new(), dir.path(), FactoryFile::AcReceipt, &sha)
                .await
                .unwrap();

            assert_eq!(
                read.texts.get("tests/a.rs").map(String::as_str),
                Some("#[test]\nfn a() {}\n")
            );
        }

        #[tokio::test]
        async fn a_repo_config_that_names_an_fsmonitor_command_is_not_run() {
            let dir = repo();
            let sha = receipt_for(dir.path());
            let ran = dir
                .path()
                .join("..")
                .join(format!("ran-{}", uuid::Uuid::new_v4()));
            let hook = script(dir.path(), "hook.sh", &format!("touch '{}'", ran.display()));
            git(
                dir.path(),
                &["config", "core.fsmonitor", &hook.display().to_string()],
            );

            file_read(&Git::new(), dir.path(), FactoryFile::AcReceipt, &sha)
                .await
                .unwrap();

            assert!(!ran.exists(), "the fsmonitor command ran");
        }

        #[tokio::test]
        async fn every_call_is_hardened_and_blob_text_is_read_with_cat_file_not_show() {
            let dir = repo();
            let sha = receipt_for(dir.path());
            let tools = tempfile::tempdir().unwrap();
            let log = tools.path().join("log");
            let program = script(
                tools.path(),
                "git",
                &format!(
                    "printf '%s|%s|%s\\n' \"$*\" \"$GIT_NO_REPLACE_OBJECTS\" \"$GIT_NO_LAZY_FETCH\" >> '{}'\nexec git \"$@\"",
                    log.display()
                ),
            );
            let git_run = Git {
                program: program.into(),
                limit: std::time::Duration::from_secs(30),
                ..Git::new()
            };

            file_read(&git_run, dir.path(), FactoryFile::AcReceipt, &sha)
                .await
                .unwrap();

            let calls = std::fs::read_to_string(&log).unwrap();
            assert!(calls.lines().count() >= 4, "{calls}");
            for call in calls.lines() {
                for flag in [
                    "core.fsmonitor=false",
                    "core.hooksPath=/dev/null",
                    "core.attributesFile=/dev/null",
                ] {
                    assert!(call.contains(&format!("-c {flag}")), "{call}");
                }
                assert!(call.ends_with("|1|1"), "{call}");
            }
            assert!(calls.contains("cat-file --batch"), "{calls}");
            assert!(!calls.contains(" show "), "{calls}");
        }

        #[tokio::test]
        async fn a_git_call_carries_none_of_the_daemons_environment_but_its_path() {
            let dir = repo();
            let sha = head(dir.path());
            let tools = tempfile::tempdir().unwrap();
            let log = tools.path().join("env");
            let program = script(
                tools.path(),
                "git",
                &format!("env >> '{}'\nexec git \"$@\"", log.display()),
            );
            let git_run = Git {
                program: program.into(),
                limit: std::time::Duration::from_secs(30),
                ..Git::new()
            };

            file_read(&git_run, dir.path(), FactoryFile::ReviewResult, &sha)
                .await
                .unwrap();

            assert!(std::env::var_os("HOME").is_some());
            let seen = std::fs::read_to_string(&log).unwrap();
            let names: std::collections::BTreeSet<&str> = seen
                .lines()
                .filter_map(|line| line.split_once('=').map(|(name, _)| name))
                .collect();
            assert!(names.contains("PATH"), "{seen}");
            for name in names {
                assert!(
                    name.starts_with("GIT_")
                        || ["PATH", "LC_ALL", "PWD", "OLDPWD", "SHLVL", "_"].contains(&name),
                    "{name} reached git: {seen}"
                );
            }
        }

        #[tokio::test]
        async fn a_commit_that_is_not_a_commit_here_is_a_bad_commit() {
            let dir = repo();
            let blob = std::process::Command::new("git")
                .args(["rev-parse", "HEAD:old.txt"])
                .current_dir(dir.path())
                .output()
                .unwrap();
            let blob = String::from_utf8(blob.stdout).unwrap().trim().to_owned();
            for commit in [blob.as_str(), &"1".repeat(40)] {
                let read = file_read(&Git::new(), dir.path(), FactoryFile::AcReceipt, commit).await;

                assert!(
                    matches!(read, Err(ReadError::BadCommit)),
                    "{commit}: {read:?}"
                );
            }
        }

        #[tokio::test]
        async fn a_read_whose_calls_each_finish_in_time_still_fails_past_the_limit_in_all() {
            let dir = repo();
            let sha = receipt_for(dir.path());
            let tools = tempfile::tempdir().unwrap();
            let program = script(tools.path(), "git", "sleep 0.4\nexec git \"$@\"");
            let slow = Git {
                program: program.into(),
                limit: std::time::Duration::from_secs(30),
                total: std::time::Duration::from_secs(1),
            };

            let read = file_read(&slow, dir.path(), FactoryFile::AcReceipt, &sha).await;

            assert!(
                matches!(read, Err(ReadError::Failed(why)) if why == "the read did not finish in time"),
                "{read:?}"
            );
        }

        #[tokio::test]
        async fn many_test_texts_are_read_in_one_git_call_each_with_its_own_text() {
            let dir = repo();
            let names: Vec<String> = (0..300).map(|n| format!("tests/t{n:03}.rs")).collect();
            for (n, name) in names.iter().enumerate() {
                write(dir.path(), name, &format!("fn t{n}() {{}}\n"));
            }
            write(dir.path(), "tests/same.rs", "fn t0() {}\n");
            let sha = commit_all(dir.path());
            let mut tests: Vec<&str> = names.iter().map(String::as_str).collect();
            tests.push("tests/same.rs");
            write(
                dir.path(),
                ".factory/ac-receipt.txt",
                &tests_receipt(&tests),
            );
            let tools = tempfile::tempdir().unwrap();
            let log = tools.path().join("log");
            let program = script(
                tools.path(),
                "git",
                &format!("echo \"$*\" >> '{}'\nexec git \"$@\"", log.display()),
            );
            let counted = Git {
                program: program.into(),
                limit: std::time::Duration::from_secs(30),
                ..Git::new()
            };

            let read = file_read(&counted, dir.path(), FactoryFile::AcReceipt, &sha)
                .await
                .unwrap();

            assert_eq!(read.texts.len(), 301);
            assert_eq!(read.texts["tests/t007.rs"], "fn t7() {}\n");
            assert_eq!(read.texts["tests/t299.rs"], "fn t299() {}\n");
            assert_eq!(read.texts["tests/same.rs"], "fn t0() {}\n");
            let calls = std::fs::read_to_string(&log).unwrap();
            assert_eq!(calls.matches("cat-file").count(), 1, "{calls}");
        }

        #[tokio::test]
        async fn a_call_past_its_limit_is_killed_and_fails_without_holding_the_read() {
            let dir = repo();
            let sha = head(dir.path());
            let tools = tempfile::tempdir().unwrap();
            let program = script(tools.path(), "git", "sleep 30");
            let slow = Git {
                program: program.into(),
                limit: std::time::Duration::from_millis(300),
                ..Git::new()
            };
            let began = std::time::Instant::now();

            let read = file_read(&slow, dir.path(), FactoryFile::AcReceipt, &sha).await;

            assert!(matches!(read, Err(ReadError::Failed(_))), "{read:?}");
            assert!(began.elapsed() < std::time::Duration::from_secs(10));
        }

        #[tokio::test]
        async fn a_failed_status_or_head_is_a_failed_read_not_an_empty_answer() {
            let dir = repo();
            let sha = head(dir.path());
            let tools = tempfile::tempdir().unwrap();
            for failing in ["status", "rev-parse HEAD"] {
                let program = script(
                    tools.path(),
                    "git",
                    &format!("case \"$*\" in *'{failing}'*) exit 1;; esac\nexec git \"$@\""),
                );
                let broken = Git {
                    program: program.into(),
                    limit: std::time::Duration::from_secs(30),
                    ..Git::new()
                };

                let read = file_read(&broken, dir.path(), FactoryFile::AcReceipt, &sha).await;

                assert!(
                    matches!(read, Err(ReadError::Failed(_))),
                    "{failing}: {read:?}"
                );
            }
        }

        fn tests_receipt(tests: &[&str]) -> String {
            let lines: String = tests.iter().map(|t| format!("test: {t}\n")).collect();
            format!("criterion: One.\n{lines}implementation: src/a.rs\nresult: pass\n")
        }

        fn commit_all(dir: &Path) -> String {
            git(dir, &["add", "."]);
            git(dir, &["commit", "-q", "-m", "more"]);
            head(dir)
        }

        #[tokio::test]
        async fn a_receipt_over_256_kib_is_answered_with_no_text_and_named_too_large() {
            let dir = repo();
            let sha = head(dir.path());
            let big = format!("{}\n", "x".repeat(256 * 1024));
            write(dir.path(), ".factory/ac-receipt.txt", &big);

            let read = file_read(&Git::new(), dir.path(), FactoryFile::AcReceipt, &sha)
                .await
                .unwrap();

            assert_eq!(read.text, None);
            assert!(read.blobs.is_empty() && read.texts.is_empty());
            assert_eq!(
                read.too_large
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
                vec![".factory/ac-receipt.txt"]
            );
        }

        #[tokio::test]
        async fn a_receipt_of_exactly_256_kib_is_read() {
            let dir = repo();
            let sha = head(dir.path());
            let edge = "x".repeat(256 * 1024);
            write(dir.path(), ".factory/ac-receipt.txt", &edge);

            let read = file_read(&Git::new(), dir.path(), FactoryFile::AcReceipt, &sha)
                .await
                .unwrap();

            assert_eq!(read.text.as_deref(), Some(edge.as_str()));
            assert!(read.too_large.is_empty());
        }

        #[tokio::test]
        async fn a_test_text_over_1_mib_is_left_out_and_named_but_its_blob_is_still_named() {
            let dir = repo();
            write(dir.path(), "tests/big.rs", &"a".repeat(1024 * 1024 + 1));
            write(dir.path(), "tests/edge.rs", &"b".repeat(1024 * 1024));
            let sha = commit_all(dir.path());
            write(
                dir.path(),
                ".factory/ac-receipt.txt",
                &tests_receipt(&["tests/big.rs", "tests/edge.rs"]),
            );

            let read = file_read(&Git::new(), dir.path(), FactoryFile::AcReceipt, &sha)
                .await
                .unwrap();

            assert!(read.blobs.contains("tests/big.rs") && read.blobs.contains("tests/edge.rs"));
            assert_eq!(read.texts.keys().collect::<Vec<_>>(), vec!["tests/edge.rs"]);
            assert_eq!(
                read.too_large
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
                vec!["tests/big.rs"]
            );
        }

        #[tokio::test]
        async fn test_texts_past_3_mib_in_total_are_left_out_in_path_order_and_the_answer_fits() {
            let dir = repo();
            let names = ["tests/t1.rs", "tests/t2.rs", "tests/t3.rs", "tests/t4.rs"];
            for name in names {
                write(dir.path(), name, &"c".repeat(900 * 1024));
            }
            let sha = commit_all(dir.path());
            write(
                dir.path(),
                ".factory/ac-receipt.txt",
                &tests_receipt(&names),
            );

            let read = file_read(&Git::new(), dir.path(), FactoryFile::AcReceipt, &sha)
                .await
                .unwrap();

            assert_eq!(
                read.texts.keys().map(String::as_str).collect::<Vec<_>>(),
                vec!["tests/t1.rs", "tests/t2.rs", "tests/t3.rs"]
            );
            assert_eq!(
                read.too_large
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
                vec!["tests/t4.rs"]
            );
            let answer = serde_json::to_vec(&read).unwrap();
            assert!(
                answer.len() < crate::api::carry::CARRIED_FILE,
                "{}",
                answer.len()
            );
        }

        #[tokio::test]
        async fn texts_that_grow_when_escaped_are_dropped_last_first_until_the_answer_fits() {
            let dir = repo();
            let names = ["tests/q1.rs", "tests/q2.rs", "tests/q3.rs"];
            for name in names {
                write(dir.path(), name, &"\"".repeat(1024 * 1024));
            }
            let sha = commit_all(dir.path());
            write(
                dir.path(),
                ".factory/ac-receipt.txt",
                &tests_receipt(&names),
            );

            let read = file_read(&Git::new(), dir.path(), FactoryFile::AcReceipt, &sha)
                .await
                .unwrap();

            assert_eq!(
                read.texts.keys().map(String::as_str).collect::<Vec<_>>(),
                vec!["tests/q1.rs"]
            );
            assert_eq!(
                read.too_large
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
                vec!["tests/q3.rs", "tests/q2.rs"]
            );
            let answer = serde_json::to_vec(&read).unwrap();
            assert!(
                answer.len() < crate::api::carry::CARRIED_FILE,
                "{}",
                answer.len()
            );
        }

        #[test]
        fn an_answer_still_too_large_with_no_test_texts_is_a_failed_read() {
            let mut found = FileRead {
                status: vec!["s".repeat(100)],
                texts: [("tests/a.rs".to_owned(), "a".to_owned())].into(),
                ..FileRead::default()
            };

            assert!(matches!(fit(&mut found, 100), Err(ReadError::Failed(_))));
            assert!(found.texts.is_empty());

            let mut small = FileRead {
                status: vec!["s".to_owned()],
                ..FileRead::default()
            };
            fit(&mut small, 100).unwrap();
            assert_eq!(small.status, vec!["s"]);
        }

        #[tokio::test]
        async fn at_most_500_named_paths_are_looked_up_and_the_rest_are_named_too_large() {
            let dir = repo();
            let mut lines = String::from("criterion: One.\ntest: tests/a.rs\n");
            for n in 0..600 {
                write(dir.path(), &format!("many/f{n:03}.txt"), "x\n");
                lines.push_str(&format!("implementation: many/f{n:03}.txt\n"));
            }
            lines.push_str("result: pass\n");
            let sha = commit_all(dir.path());
            write(dir.path(), ".factory/ac-receipt.txt", &lines);

            let read = file_read(&Git::new(), dir.path(), FactoryFile::AcReceipt, &sha)
                .await
                .unwrap();

            assert_eq!(read.blobs.len(), 500);
            assert_eq!(read.too_large.len(), 601 - 500);
            assert!(read.blobs.iter().all(|path| !read.too_large.contains(path)));
        }
    }
}

/// The Factory view's routes, served for one or more machines on loopback ports over peers
/// linked in memory, and called the way the UI calls them.
#[cfg(test)]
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
    use foundry_proto::settings::{Machine, Project, SharedSettings};
    use futures::future::BoxFuture;
    use serde_json::{Value, json};
    use tempfile::TempDir;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::task::JoinHandle;

    use super::{View, view_router};
    use crate::coordinator::Coordinator;
    use crate::factory::lease::LeaseState;
    use crate::factory::ledger::Ledger;
    use crate::factory::ledger::events::{Cause, CauseStep, Event};
    use crate::factory::lifecycle::State;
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
        addr: SocketAddr,
        tasks: Vec<JoinHandle<()>>,
        _dir: TempDir,
    }

    impl Drop for Served {
        fn drop(&mut self) {
            for task in &self.tasks {
                task.abort();
            }
        }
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
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            peers.serve_calls(addr, crate::api::carries);
            let app = view_router(View {
                store: store.clone(),
                peers: peers.clone(),
                coordinator: coordinator.clone(),
                secrets: secrets.clone(),
                leases: leases.clone(),
                relay: None,
            });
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
                "an effort is one word that does not start with \"-\"".into(),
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
            vims_body(json!(""), json!(2)),
            vims_body(json!("  "), json!(2)),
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
        vims.on("profile show", Reply::ok(real::profile(&["factory-build"])));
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
                            vims: None,
                            logins: vec!["fleet-bot".to_owned()],
                            skill: false,
                            default: None,
                            gateway: None,
                            review: false,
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
        let (status, answer) = other
            .post(&host_path(), Some(host_body(true, false, "portal", "")))
            .await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["host"]["on"], json!(true), "{answer}");
        assert_eq!(answer["host"]["login"], json!("fleet-bot"), "{answer}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_turn_on_refused_for_unended_runs_answers_them_in_issue_order_and_other_refusals_answer_none()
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
                "the edit breaks a project rule: {} cannot turn vims on while the project has \
                 fleet runs that have not ended: #5 (stuck), #915 (pr-open)",
                coordinator.me
            )),
            "{answer}"
        );
        assert_eq!(
            answer["runs"],
            json!([
                { "run": RunId::new(REPO, 5, 1).unwrap().to_string(), "step": "stuck" },
                { "run": RunId::new(REPO, 915, 1).unwrap().to_string(), "step": "pr-open" },
            ]),
            "{answer}"
        );

        let (status, answer) = other
            .post(&host_path(), Some(host_body(true, false, "", "")))
            .await;
        assert_eq!(status, 409, "{answer}");
        assert!(answer.get("runs").is_none(), "{answer}");

        {
            let mut store = coordinator.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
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
                (vims_body(json!(""), json!(2)), "login"),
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
            json!({ "key": "foundry/rawphp__softfac__8__1/build/start:1/1", "kind": "wake", "vcpu": 4 })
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
                ["foundry/rawphp__softfac__8__1/build/start:1/1"]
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
                self.ticks(2);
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
}
