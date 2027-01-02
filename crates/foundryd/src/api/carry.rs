//! The layer that carries a call to the machine that owns what it acts on, before any route
//! runs, so no handler knows about other machines.
//!
//! - `POST /api/workspaces` whose `machine` names another machine.
//! - `POST /api/workspaces/{id}/sessions`, `/shells`, `/archive` and `/pr` for a workspace
//!   another machine owns. An owner on a build from before `/pr` was carried answers it `400`,
//!   as it answers any route it does not carry.
//! - `POST /api/workspaces/{id}/changes` and `/commits/{hash}` for a workspace another machine
//!   owns: the read of what its branch changed, and of one commit's diff, each answered as its
//!   `GET` is. An owner on a build from before they were carried answers them `400`.
//! - `POST /api/workspaces/{id}/files?name=<name>` for a workspace another machine owns, its
//!   query carried with it, and its body at most [`CARRIED_FILE`] bytes, a longer one `413` and
//!   never sent. An owner on a build from before it was carried answers it `400`, and that
//!   answer comes back unchanged.
//! - `POST /api/terminals/{id}/close` for a terminal another machine owns.
//! - `POST /api/sessions/{id}/rename`, `/stop` and `/resume` for a session another machine owns,
//!   and `POST /api/sessions/{id}/trail`, the read of its steps, answered as its `GET` is. An
//!   owner on a build from before the trail was carried answers it `400`.
//! - `POST /api/machines/{id}/update` for another machine: it installs that machine's ready
//!   release ([`super::machine_update`]).
//! - `POST /api/machines/{id}/secrets` and `/github/default` for another machine: it stores a
//!   secret or a default login there ([`super::machine_settings`]). Their body is read up to [`SETTINGS_BODY_LIMIT`] bytes, a longer one `413`.
//! - `POST /api/machines/{id}/accounts/sign-in` and `.../sign-in/{sign_in}` for another machine: a
//!   Claude sign-in there and how it ended ([`super::accounts`]), only on a link that speaks
//!   [`ACCOUNTS_SINCE`](foundry_proto::messages::ACCOUNTS_SINCE) or later.
//! - `POST /api/machines/{id}/usage` for another machine: its utilisation history
//!   ([`super::machine_usage`]). An owner too old to carry it answers `400`, passed back as is.
//!
//! Each goes to its owner over [`Peers::call`](crate::sync::Peers::call), its body as bytes, and
//! the owner's status and body come back unchanged. A call for a machine that is unlisted, offline,
//! unlinked or on an older Foundry is `503`, names the cause and was never sent; one whose link
//! went down after it was sent may have run there, and is `504`. A request marked [`CARRIED`] came
//! from another machine: it runs here, where a handler refuses what this machine does not own, and
//! is never carried on. Any other request runs here.
//!
//! Ten Factory view routes are taken from a peer too, and carried by their own handlers, never
//! by this layer ([`super::factory::view_router`], [`super::attention`], [`super::projects`]):
//! `POST /api/factory/runs/{id}/stop`, `.../merge` and `.../pull`, to the machine believed to hold the run's lease, and to
//! the acting coordinator `POST /api/projects/{id}/factory` when it must fill in its default
//! login, `POST /api/projects/{id}/host`, which writes the host's login, and, as they need the project's
//! login, `POST /api/attention/run_stuck:{run}/retry`, a drafted answer's `POST /api/attention/{kind}:{run}/send`
//! and `.../leave`, and a project's factory config proposal and read, `POST /api/projects/{id}/factory-config` and `.../factory-config/read`.
//!
//! The factory's worker routes ([`super::factory`]) are carried too, but never by this layer: a
//! request to one runs here, where it is `404` unless marked. A run carries its own call with
//! [`super::factory::call`], which finds the owner with [`worker_owner`]: the machine a factory
//! create names, and the owner of the workspace, the terminal or, through its session record,
//! the session the path names. This file is the one place a worker route's path is read
//! ([`worker`]) and listed ([`WORKER_ROUTES`]).
//!
//! A create carried to a machine over its limits is still made there, and its `201` gets the
//! `warning` this machine gives of it, as a create made here does.

use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::uri::PathAndQuery;
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use foundry_proto::factory::Provider;
use foundry_proto::ids::{MachineId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::messages::{
    ACCOUNTS_SINCE, AGENT_PROVIDERS_SINCE, ANTIGRAVITY_ACCOUNTS_SINCE, ANTIGRAVITY_SINCE,
    GROK_SINCE,
};
use serde::Deserialize;

use super::{Api, ApiError, error, on_store, redact};
use crate::attention::{Acting, acting_for};
use crate::coordinator::Coordinator;
use crate::store::StoreError;
use crate::store::factory::relay_read;
use crate::sync::Peers;
use crate::sync::call::{Answer, CARRIED, CallError};

/// The most bytes of a body carried, as axum's own default body limit.
const BODY_LIMIT: usize = 2 * 1024 * 1024;

/// The most bytes of a body carried for a machine's secret or default login, as read here: far
/// over any token, and the body holds a secret, so no more is held in memory than needed.
pub(super) const SETTINGS_BODY_LIMIT: usize = 4 * 1024;

/// The most bytes of a file carried to another machine: what the link carries. `Peers::call`
/// sends the body as hex, two characters a byte, in one JSON text frame, and waits
/// [`OFFLINE_AFTER`](crate::sync::OFFLINE_AFTER) for the first answer, as the owner does for the
/// frame. So the cap keeps the frame under tungstenite's 16 MiB limit, which the server side of
/// the link uses, and its hex within that time on a link of 5 Mbit/s.
pub(super) const CARRIED_FILE: usize = 4 * 1024 * 1024;

/// The path a call is carried with: a workspace's files route keeps its query, which holds the
/// name, and every other route its path alone, so a query never changes what the owner reads.
fn carried_path(uri: &Uri) -> &str {
    if is_files(uri.path()) {
        uri.path_and_query()
            .map_or_else(|| uri.path(), PathAndQuery::as_str)
    } else {
        uri.path()
    }
}

/// Whether `path` is a workspace's files route.
fn is_files(path: &str) -> bool {
    matches!(
        path.strip_prefix("/api/workspaces/")
            .map(|rest| rest.split('/').collect::<Vec<_>>())
            .as_deref(),
        Some([_, "files"])
    )
}

/// The answer to a body over `limit` bytes, or one that could not be read whole: one sentence
/// for the carry layer and for the handler it carries to.
pub(super) fn too_large(limit: usize) -> Response {
    error(
        StatusCode::PAYLOAD_TOO_LARGE,
        format!("the body is over {limit} bytes, or could not be read whole"),
    )
}

pub(super) fn misdirected(named: impl Into<Option<MachineId>>) -> Response {
    let named = named
        .into()
        .map_or_else(|| "no machine".to_owned(), |id| format!("machine {id}"));
    error(
        StatusCode::MISDIRECTED_REQUEST,
        format!("this call names {named}, not this one, and is not carried on"),
    )
}

/// The most bytes of the body of a `POST` to `path` that is carried.
fn body_limit(path: &str) -> usize {
    match path
        .strip_prefix("/api/machines/")
        .map(|rest| rest.split('/').collect::<Vec<_>>())
        .as_deref()
    {
        Some([_, "secrets"] | [_, "secrets", "clear"] | [_, "github", "default"]) => {
            SETTINGS_BODY_LIMIT
        }
        _ if is_files(path) => super::files::MAX_FILE,
        _ => BODY_LIMIT,
    }
}

/// What a carried route acts on.
enum Target {
    Create,
    Workspace(WorkspaceId),
    Terminal(TerminalId),
    Session(SessionId),
    /// A machine's install, secret, default login or usage, which runs on the machine it names.
    Machine(MachineId),
    /// A factory worker route, which only a run carries.
    Worker(Worker),
    /// A Factory view route whose handler carries it: a stop, to the lease holder, and to the
    /// acting coordinator a project's factory edit (when it must fill in its default login), its
    /// host edit, a stuck run's retry, a drafted answer's send or leave, and its factory config read or proposal.
    View,
}

/// A factory worker route, with what its path names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Worker {
    /// A factory create, for the machine its body names.
    Create,
    /// A factory session start in a workspace.
    Start(WorkspaceId),
    /// The end of a workspace's factory sessions.
    End(WorkspaceId),
    File(WorkspaceId),
    Review(WorkspaceId),
    ReviewState(WorkspaceId),
    Arbiter(WorkspaceId),
    ArbiterState(WorkspaceId),
    ArbiterStop(WorkspaceId),
    Council(WorkspaceId),
    CouncilState(WorkspaceId),
    CouncilStop(WorkspaceId),
    Director(WorkspaceId),
    DirectorState(WorkspaceId),
    ReleaseManager(WorkspaceId),
    ReleaseManagerState(WorkspaceId),
    ReleaseManagerStop(WorkspaceId),
    MergeBase(WorkspaceId),
    /// A message to a factory session.
    Message(SessionId),
    /// A read of a factory session's turn.
    Turn(SessionId),
    Resume(SessionId),
    Resumed(SessionId),
    /// A read of a terminal's tail.
    Tail(TerminalId),
    ThreadStart(MachineId),
    ThreadSend(MachineId),
    ThreadRead(MachineId),
    ThreadEnd(MachineId),
    ThreadLastMessages(MachineId),
    ThreadMessage(MachineId),
    QuestionStart(MachineId),
    QuestionRead(MachineId),
    QuestionStop(MachineId),
}

/// The worker routes' paths, as the router mounts them. [`target`] reads each of them as its
/// own [`Worker`].
pub(super) const WORKER_ROUTES: [&str; 23] = [
    "/api/factory/workspaces",
    "/api/workspaces/{id}/factory/session",
    "/api/workspaces/{id}/factory/end",
    "/api/workspaces/{id}/factory/file",
    "/api/workspaces/{id}/factory/review",
    "/api/workspaces/{id}/factory/review/state",
    "/api/workspaces/{id}/factory/arbiter",
    "/api/workspaces/{id}/factory/arbiter/state",
    "/api/workspaces/{id}/factory/arbiter/stop",
    "/api/workspaces/{id}/factory/council",
    "/api/workspaces/{id}/factory/council/state",
    "/api/workspaces/{id}/factory/council/stop",
    "/api/workspaces/{id}/factory/director",
    "/api/workspaces/{id}/factory/director/state",
    "/api/sessions/{id}/factory/message",
    "/api/sessions/{id}/factory/turn",
    "/api/sessions/{id}/factory/resume",
    "/api/sessions/{id}/factory/resumed",
    "/api/terminals/{id}/tail",
    "/api/machines/{id}/director-thread/start",
    "/api/machines/{id}/director-thread/send",
    "/api/machines/{id}/director-thread/read",
    "/api/machines/{id}/director-thread/end",
];

pub(super) const RELEASE_MANAGER_ROUTES: [&str; 3] = [
    "/api/workspaces/{id}/factory/release-manager",
    "/api/workspaces/{id}/factory/release-manager/state",
    "/api/workspaces/{id}/factory/release-manager/stop",
];

pub(super) const MESSAGE_ROUTE: &str = "/api/machines/{id}/director-thread/message";
pub(super) const LAST_MESSAGES_ROUTE: &str = "/api/machines/{id}/director-thread/last-messages";

pub(super) const QUESTION_ROUTES: [&str; 3] = [
    "/api/machines/{id}/director-thread/question/start",
    "/api/machines/{id}/director-thread/question/read",
    "/api/machines/{id}/director-thread/question/stop",
];

pub(super) const BASE_MERGE_ROUTE: &str = "/api/workspaces/{id}/factory/merge-base";

/// Whether a `POST` to `path` is a route a carried call may name: one this layer carries, a
/// worker route a run carries, or a Factory view route its own handler carries.
pub fn carries(path: &str) -> bool {
    target(path).is_some()
}

/// The worker route a `POST` to `path` is, when it is one.
pub(super) fn worker(path: &str) -> Option<Worker> {
    match target(path)? {
        Target::Worker(worker) => Some(worker),
        _ => None,
    }
}

/// The target of a `POST` to `path`, when it is a route a carried call may name.
fn target(path: &str) -> Option<Target> {
    // Only a workspace's files call keeps a query, which names the file; any other route with
    // one is no target, as the sending side carries none.
    let path = match path.split_once('?') {
        Some((before, _)) if is_files(before) => before,
        Some(_) => return None,
        None => path,
    };
    let parts: Vec<&str> = path.strip_prefix("/api/")?.split('/').collect();
    match parts.as_slice() {
        ["workspaces"] => Some(Target::Create),
        [
            "workspaces",
            id,
            "sessions" | "shells" | "archive" | "pr" | "changes" | "files",
        ]
        | ["workspaces", id, "commits", _] => {
            Some(Target::Workspace(WorkspaceId(id.parse().ok()?)))
        }
        ["terminals", id, "close"] => Some(Target::Terminal(TerminalId(id.parse().ok()?))),
        [
            "sessions",
            id,
            "rename" | "trail" | "stop" | "resume" | "take-over" | "hand-back" | "unsettle"
            | "forget",
        ] => Some(Target::Session(SessionId(id.parse().ok()?))),
        ["machines", id, "update" | "cli-update"]
        | ["machines", id, "secrets"]
        | ["machines", id, "secrets", "clear"]
        | ["machines", id, "usage" | "storage" | "cleanups"]
        | ["machines", id, "director", "work"]
        | [
            "machines",
            id,
            "github",
            "default" | "repos" | "repo-config",
        ]
        | ["machines", id, "accounts", "sign-in"]
        | ["machines", id, "accounts", "sign-in", _]
        | ["machines", id, "accounts", "sign-in", _, "cancel"]
        | ["machines", id, "accounts", "key"]
        | ["machines", id, "accounts", _, "remove"]
        | ["machines", id, "github", "sign-in"]
        | ["machines", id, "github", "sign-in", _]
        | ["machines", id, "github", "sign-in", _, "cancel"] => {
            Some(Target::Machine(MachineId(id.parse().ok()?)))
        }
        ["factory", "workspaces"] => Some(Target::Worker(Worker::Create)),
        ["workspaces", id, "factory", "session"] => {
            Some(Target::Worker(Worker::Start(WorkspaceId(id.parse().ok()?))))
        }
        ["workspaces", id, "factory", "end"] => {
            Some(Target::Worker(Worker::End(WorkspaceId(id.parse().ok()?))))
        }
        ["workspaces", id, "factory", "file"] => {
            Some(Target::Worker(Worker::File(WorkspaceId(id.parse().ok()?))))
        }
        ["workspaces", id, "factory", "review"] => Some(Target::Worker(Worker::Review(
            WorkspaceId(id.parse().ok()?),
        ))),
        ["workspaces", id, "factory", "review", "state"] => Some(Target::Worker(
            Worker::ReviewState(WorkspaceId(id.parse().ok()?)),
        )),
        ["workspaces", id, "factory", "arbiter"] => Some(Target::Worker(Worker::Arbiter(
            WorkspaceId(id.parse().ok()?),
        ))),
        ["workspaces", id, "factory", "arbiter", "state"] => Some(Target::Worker(
            Worker::ArbiterState(WorkspaceId(id.parse().ok()?)),
        )),
        ["workspaces", id, "factory", "arbiter", "stop"] => Some(Target::Worker(
            Worker::ArbiterStop(WorkspaceId(id.parse().ok()?)),
        )),
        ["workspaces", id, "factory", "council"] => Some(Target::Worker(Worker::Council(
            WorkspaceId(id.parse().ok()?),
        ))),
        ["workspaces", id, "factory", "council", "state"] => Some(Target::Worker(
            Worker::CouncilState(WorkspaceId(id.parse().ok()?)),
        )),
        ["workspaces", id, "factory", "council", "stop"] => Some(Target::Worker(
            Worker::CouncilStop(WorkspaceId(id.parse().ok()?)),
        )),
        ["machines", id, "director-thread", "start"] => Some(Target::Worker(Worker::ThreadStart(
            MachineId(id.parse().ok()?),
        ))),
        ["machines", id, "director-thread", "send"] => Some(Target::Worker(Worker::ThreadSend(
            MachineId(id.parse().ok()?),
        ))),
        ["machines", id, "director-thread", "read"] => Some(Target::Worker(Worker::ThreadRead(
            MachineId(id.parse().ok()?),
        ))),
        ["machines", id, "director-thread", "end"] => Some(Target::Worker(Worker::ThreadEnd(
            MachineId(id.parse().ok()?),
        ))),
        ["machines", id, "director-thread", "question", "start"] => Some(Target::Worker(
            Worker::QuestionStart(MachineId(id.parse().ok()?)),
        )),
        ["machines", id, "director-thread", "question", "read"] => Some(Target::Worker(
            Worker::QuestionRead(MachineId(id.parse().ok()?)),
        )),
        ["machines", id, "director-thread", "question", "stop"] => Some(Target::Worker(
            Worker::QuestionStop(MachineId(id.parse().ok()?)),
        )),
        ["machines", id, "director-thread", "message"] => Some(Target::Worker(
            Worker::ThreadMessage(MachineId(id.parse().ok()?)),
        )),
        ["machines", id, "director-thread", "last-messages"] => Some(Target::Worker(
            Worker::ThreadLastMessages(MachineId(id.parse().ok()?)),
        )),
        ["workspaces", id, "factory", "director"] => Some(Target::Worker(Worker::Director(
            WorkspaceId(id.parse().ok()?),
        ))),
        ["workspaces", id, "factory", "director", "state"] => Some(Target::Worker(
            Worker::DirectorState(WorkspaceId(id.parse().ok()?)),
        )),
        ["workspaces", id, "factory", "release-manager"] => Some(Target::Worker(
            Worker::ReleaseManager(WorkspaceId(id.parse().ok()?)),
        )),
        ["workspaces", id, "factory", "release-manager", "state"] => Some(Target::Worker(
            Worker::ReleaseManagerState(WorkspaceId(id.parse().ok()?)),
        )),
        ["workspaces", id, "factory", "release-manager", "stop"] => Some(Target::Worker(
            Worker::ReleaseManagerStop(WorkspaceId(id.parse().ok()?)),
        )),
        ["workspaces", id, "factory", "merge-base"] => Some(Target::Worker(Worker::MergeBase(
            WorkspaceId(id.parse().ok()?),
        ))),
        ["sessions", id, "factory", "message"] => {
            Some(Target::Worker(Worker::Message(SessionId(id.parse().ok()?))))
        }
        ["sessions", id, "factory", "turn"] => {
            Some(Target::Worker(Worker::Turn(SessionId(id.parse().ok()?))))
        }
        ["sessions", id, "factory", "resume"] => {
            Some(Target::Worker(Worker::Resume(SessionId(id.parse().ok()?))))
        }
        ["sessions", id, "factory", "resumed"] => {
            Some(Target::Worker(Worker::Resumed(SessionId(id.parse().ok()?))))
        }
        ["terminals", id, "tail"] => {
            Some(Target::Worker(Worker::Tail(TerminalId(id.parse().ok()?))))
        }
        [
            "factory",
            "runs",
            run,
            "stop" | "merge" | "pull" | "resolve-conflicts" | "resume" | "settle" | "queue"
            | "decision" | "answer",
        ] => {
            run.parse::<foundry_proto::factory::RunId>().ok()?;
            Some(Target::View)
        }
        ["projects", id, "factory" | "host" | "factory-config"]
        | ["projects", id, "factory-config", "read"]
        | ["projects", id, "merge-queue", "try-again" | "note"] => {
            id.parse::<uuid::Uuid>().ok()?;
            Some(Target::View)
        }
        [
            "projects",
            id,
            "issues",
            issue,
            "labels" | "state-label" | "director-comment" | "director-close",
        ] => {
            id.parse::<uuid::Uuid>().ok()?;
            issue.parse::<foundry_proto::factory::IssueKey>().ok()?;
            Some(Target::View)
        }
        ["factory", "room"]
        | ["issues", "search"]
        | ["council", "decides"]
        | ["council", "decides", "read"] => Some(Target::View),
        ["attention", id, "retry"] => {
            id.strip_prefix("run_stuck:")?
                .parse::<foundry_proto::factory::RunId>()
                .ok()?;
            Some(Target::View)
        }
        ["attention", id, "send" | "leave"] => {
            id.strip_prefix("run_needs_info:")
                .or_else(|| id.strip_prefix("run_stuck:"))?
                .parse::<foundry_proto::factory::RunId>()
                .ok()?;
            Some(Target::View)
        }
        ["director", "messages"] => Some(Target::View),
        ["director", "summaries", seq, by, "learnings", index, "save"] => {
            seq.parse::<u64>().ok()?;
            by.parse::<uuid::Uuid>().ok()?;
            index.parse::<u32>().ok()?;
            Some(Target::View)
        }
        _ => None,
    }
}

pub(super) async fn carry(State(api): State<Api>, request: Request, next: Next) -> Response {
    let github_sign_in = is_github_sign_in(request.uri().path());
    let github_repos = is_github_repos(request.uri().path());
    let reads = github_sign_in && request.method() == Method::GET;
    if !(reads || request.method() == Method::POST) || request.headers().contains_key(CARRIED) {
        return next.run(request).await;
    }
    let Some(target) = target(request.uri().path()) else {
        return next.run(request).await;
    };
    if matches!(target, Target::Worker(_) | Target::View) {
        return next.run(request).await;
    }
    let create = matches!(target, Target::Create);
    let (parts, body) = request.into_parts();
    let limit = body_limit(parts.uri.path());
    let files = is_files(parts.uri.path());
    let Ok(body) = axum::body::to_bytes(body, limit).await else {
        return if files {
            super::files::too_large("a workspace")
        } else {
            too_large(limit)
        };
    };
    let resumed = match &target {
        Target::Session(id) if parts.uri.path().ends_with("/unsettle") => Some(*id),
        _ => None,
    };
    let owner = match owner(&api, target, &body).await {
        Ok(Some(owner)) => owner,
        Ok(None) => return next.run(Request::from_parts(parts, Body::from(body))).await,
        Err(e) => return ApiError::from(e).into_response(),
    };
    if files && body.len() > CARRIED_FILE {
        return error(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!(
                "a file sent to a workspace on another machine is at most {} MB, what the link between machines carries",
                CARRIED_FILE >> 20
            ),
        );
    }
    let content_type = parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok());
    let speaks = api.peers.protocols().get(&owner).copied();
    if speaks.is_some_and(|speaks| speaks < GROK_SINCE) {
        let provider = match resumed {
            Some(id) => super::provider_of(&api, id).await,
            None => Ok(None),
        };
        match provider {
            Ok(Some(Provider::Grok)) => {
                return older_for_agent(&machine_name(&api, owner).await, "Grok");
            }
            Ok(_)
                if removes_an_account(parts.uri.path())
                    || names(parts.uri.path(), &body, Provider::Grok) =>
            {
                return older_for_agent(&machine_name(&api, owner).await, "Grok");
            }
            Ok(_) => {}
            Err(e) => return ApiError::from(e).into_response(),
        }
    }
    if speaks.is_some_and(|speaks| speaks < ANTIGRAVITY_SINCE)
        && names(parts.uri.path(), &body, Provider::Antigravity)
    {
        return older_for_agent(&machine_name(&api, owner).await, "Antigravity");
    }
    if speaks.is_some_and(|speaks| speaks < ANTIGRAVITY_ACCOUNTS_SINCE) {
        let on_an_account = match resumed {
            Some(id) => super::on_an_antigravity_account(&api, id).await,
            None => Ok(asks_for_an_antigravity_account(parts.uri.path(), &body)),
        };
        match on_an_account {
            Ok(true) => {
                let name = machine_name(&api, owner).await;
                return error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    format!(
                        "{name} runs an older Foundry, which has one Antigravity login. Update it first."
                    ),
                );
            }
            Ok(false) => {}
            Err(e) => return ApiError::from(e).into_response(),
        }
    }
    let body = if speaks.is_some_and(|speaks| speaks < AGENT_PROVIDERS_SINCE) {
        if names(parts.uri.path(), &body, Provider::Codex) {
            return older_for_agent(&machine_name(&api, owner).await, "Codex");
        }
        if starts(parts.uri.path()) {
            claude_left_out(body)
        } else {
            body
        }
    } else {
        body
    };
    let body = if starts(parts.uri.path()) && older(speaks) {
        if chooses(parts.uri.path(), &body) {
            return older_for_choice(&machine_name(&api, owner).await);
        }
        unchosen_left_out(body)
    } else {
        body
    };
    let warning = if create {
        match api.placements.warning(&api, owner).await {
            Ok(warning) => warning,
            Err(e) => return ApiError::from(e).into_response(),
        }
    } else {
        None
    };
    match api
        .peers
        .call(owner, carried_path(&parts.uri), content_type, &body)
        .await
    {
        Ok(answer) if github_sign_in && untaken(&answer) => {
            older_for_github(&machine_name(&api, owner).await)
        }
        Ok(answer) if github_repos && untaken(&answer) => {
            older_for_github_repos(&machine_name(&api, owner).await)
        }
        Ok(answer) => answered(warned(answer, warning)),
        Err(refused) => not_carried(&refused),
    }
}

fn is_github_sign_in(path: &str) -> bool {
    path.strip_prefix("/api/machines/")
        .and_then(|rest| rest.split_once('/'))
        .is_some_and(|(_, rest)| rest == "github/sign-in" || rest.starts_with("github/sign-in/"))
}

fn is_github_repos(path: &str) -> bool {
    path.strip_prefix("/api/machines/")
        .and_then(|rest| rest.split_once('/'))
        .is_some_and(|(_, rest)| matches!(rest, "github/repos" | "github/repo-config"))
}

pub(super) async fn acting_elsewhere(
    coordinator: &Coordinator,
    peers: &Peers,
    headers: &HeaderMap,
    not_done: &str,
) -> Result<Option<MachineId>, ApiError> {
    match acting_for(
        coordinator.acting().await?,
        peers.me(),
        headers.contains_key(CARRIED),
    ) {
        Acting::Here => Ok(None),
        Acting::Carry(acting) => Ok(Some(acting)),
        Acting::NoLonger => Err(ApiError::Rejected(
            StatusCode::SERVICE_UNAVAILABLE,
            not_done.to_owned(),
        )),
    }
}

pub(crate) fn untaken(answer: &Answer) -> bool {
    answer.status == 400
        && serde_json::from_slice::<serde_json::Value>(&answer.body).is_ok_and(|body| {
            body.get("reason")
                .is_some_and(|reason| reason == "not_carried")
        })
}

fn older_for_github(name: &str) -> Response {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        format!("{name} runs an older Foundry, which cannot sign in with GitHub: update {name}"),
    )
}

fn older_for_github_repos(name: &str) -> Response {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        format!("{name} runs an older Foundry, which cannot read your GitHub repos: update {name}"),
    )
}

fn starts(path: &str) -> bool {
    matches!(
        path.strip_prefix("/api/workspaces/")
            .map(|rest| rest.split('/').collect::<Vec<_>>())
            .as_deref(),
        Some([_, "sessions"])
    )
}

fn signs_in(path: &str) -> bool {
    matches!(
        path.strip_prefix("/api/machines/")
            .map(|rest| rest.split('/').collect::<Vec<_>>())
            .as_deref(),
        Some([_, "accounts", "sign-in"])
    )
}

fn removes_an_account(path: &str) -> bool {
    matches!(
        path.strip_prefix("/api/machines/")
            .map(|rest| rest.split('/').collect::<Vec<_>>())
            .as_deref(),
        Some([_, "accounts", _, "remove"])
    )
}

fn names(path: &str, body: &[u8], provider: Provider) -> bool {
    (starts(path) || signs_in(path))
        && serde_json::from_slice::<serde_json::Value>(body).is_ok_and(|body| {
            body.get("provider")
                .is_some_and(|named| named == provider.as_str())
        })
}

fn asks_for_an_antigravity_account(path: &str, body: &[u8]) -> bool {
    let field = if starts(path) { "account" } else { "label" };
    names(path, body, Provider::Antigravity)
        && serde_json::from_slice::<serde_json::Value>(body)
            .is_ok_and(|body| body.get(field).is_some_and(|value| !value.is_null()))
}

fn chooses(path: &str, body: &[u8]) -> bool {
    if !starts(path) {
        return false;
    }
    let Ok(serde_json::Value::Object(fields)) = serde_json::from_slice(body) else {
        return false;
    };
    let set = |name: &str| fields.get(name).is_some_and(|value| !value.is_null());
    set("account")
        || set("effort")
        || set("provider")
        || fields.get("try_again") == Some(&serde_json::Value::Bool(true))
}

pub(super) fn start_body(
    model: &str,
    prompt: Option<&str>,
    effort: Option<&str>,
    speaks: Option<u16>,
) -> serde_json::Value {
    let mut body = serde_json::Map::new();
    body.insert("model".to_owned(), model.into());
    if let Some(prompt) = prompt {
        body.insert("prompt".to_owned(), prompt.into());
    }
    if let Some(effort) = effort
        && !older(speaks)
    {
        body.insert("effort".to_owned(), effort.into());
    }
    serde_json::Value::Object(body)
}

fn older(speaks: Option<u16>) -> bool {
    speaks.is_some_and(|speak| speak < ACCOUNTS_SINCE)
}

fn older_for_agent(name: &str, agent: &str) -> Response {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        format!("{name} runs an older Foundry, which cannot run {agent}. Update it first."),
    )
}

fn older_for_choice(name: &str) -> Response {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        format!(
            "{name} runs an older Foundry, which cannot start a session on a chosen account, try again at a limit or set its effort: start it without them, or update {name}"
        ),
    )
}

fn claude_left_out(body: Bytes) -> Bytes {
    let Ok(serde_json::Value::Object(mut fields)) = serde_json::from_slice(&body) else {
        return body;
    };
    if !fields
        .get("provider")
        .is_some_and(|provider| provider.is_null() || provider == Provider::Claude.as_str())
    {
        return body;
    }
    fields.remove("provider");
    serde_json::to_vec(&fields).map_or(body, Bytes::from)
}

fn unchosen_left_out(body: Bytes) -> Bytes {
    let Ok(serde_json::Value::Object(mut fields)) = serde_json::from_slice(&body) else {
        return body;
    };
    for name in ["account", "effort"] {
        if fields.get(name).is_some_and(serde_json::Value::is_null) {
            fields.remove(name);
        }
    }
    if fields.get("try_again") == Some(&serde_json::Value::Bool(false)) {
        fields.remove("try_again");
    }
    serde_json::to_vec(&fields).map_or(body, Bytes::from)
}

async fn machine_name(api: &Api, machine: MachineId) -> String {
    on_store(&api.store, |store| store.settings())
        .await
        .ok()
        .and_then(|settings| crate::sessions::account_choice::listed_name(&settings, machine))
        .unwrap_or_else(|| machine.to_string())
}

/// `answer` with `warning` beside its fields, when it is a `201` with a JSON object.
fn warned(answer: Answer, warning: Option<String>) -> Answer {
    let Some(warning) = warning.filter(|_| answer.status == 201) else {
        return answer;
    };
    let Ok(serde_json::Value::Object(mut fields)) = serde_json::from_slice(&answer.body) else {
        return answer;
    };
    fields.insert("warning".to_owned(), warning.into());
    Answer {
        status: answer.status,
        body: serde_json::Value::Object(fields).to_string().into(),
    }
}

/// Where a run's call to a worker route is answered.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Owner {
    /// On this machine: it owns what the call names, or the workspace or terminal it names is
    /// gone, which this machine answers as well as any.
    Here,
    /// On the other machine that owns it.
    There(MachineId),
    /// Nowhere yet: no record of what the call names has reached this machine, so its owner is
    /// not known. A deleted session record names no owner either.
    Unknown,
}

impl Owner {
    /// Where a call for the record `found`, its owner and whether it is deleted, is answered.
    fn of(found: Option<(MachineId, bool)>, me: MachineId) -> Owner {
        match found {
            None => Owner::Unknown,
            Some((owner, deleted)) if owner == me || deleted => Owner::Here,
            Some((owner, _)) => Owner::There(owner),
        }
    }
}

/// Where a run's call to `worker`, with `body`, is answered: the machine a create names, or
/// the owner of the record of the workspace, the session or the terminal it names.
pub(super) async fn worker_owner(
    api: &Api,
    worker: Worker,
    body: &Bytes,
) -> Result<Owner, StoreError> {
    let me = api.peers.me();
    let found = match worker {
        Worker::Create => return Ok(named(body, me).map_or(Owner::Here, Owner::There)),
        Worker::Start(id)
        | Worker::End(id)
        | Worker::File(id)
        | Worker::Review(id)
        | Worker::ReviewState(id)
        | Worker::Arbiter(id)
        | Worker::ArbiterState(id)
        | Worker::ArbiterStop(id)
        | Worker::Council(id)
        | Worker::CouncilState(id)
        | Worker::CouncilStop(id)
        | Worker::Director(id)
        | Worker::DirectorState(id)
        | Worker::ReleaseManager(id)
        | Worker::ReleaseManagerState(id)
        | Worker::ReleaseManagerStop(id)
        | Worker::MergeBase(id) => on_store(&api.store, move |store| store.workspace(id))
            .await?
            .map(|record| (record.owner, record.deleted)),
        // A deleted session record names no owner, as it never did: the call is refused until
        // a live record names one, and is sent nowhere.
        Worker::Message(id) | Worker::Turn(id) | Worker::Resume(id) | Worker::Resumed(id) => {
            let resumes = matches!(worker, Worker::Resume(_) | Worker::Resumed(_));
            on_store(&api.store, move |store| store.session(id))
                .await?
                .and_then(|record| session_owner(record.owner, record.deleted, resumes))
        }
        Worker::Tail(id) => on_store(&api.store, move |store| store.terminal(id))
            .await?
            .map(|record| (record.owner, record.deleted)),
        Worker::ThreadStart(machine)
        | Worker::ThreadSend(machine)
        | Worker::ThreadRead(machine)
        | Worker::ThreadEnd(machine)
        | Worker::ThreadLastMessages(machine)
        | Worker::ThreadMessage(machine)
        | Worker::QuestionStart(machine)
        | Worker::QuestionRead(machine)
        | Worker::QuestionStop(machine) => Some((machine, false)),
    };
    Ok(Owner::of(found, me))
}

fn session_owner(owner: MachineId, deleted: bool, resumes: bool) -> Option<(MachineId, bool)> {
    (resumes || !deleted).then_some((owner, false))
}

/// The other machine a create's `body` names, or `None` when it names this one or none. A body
/// that does not read names none, and runs here, where the route refuses it with its reason.
fn named(body: &Bytes, me: MachineId) -> Option<MachineId> {
    /// Only the field that picks the machine; the route reads the rest.
    #[derive(Deserialize)]
    struct Picked {
        #[serde(default)]
        machine: Option<MachineId>,
    }
    serde_json::from_slice::<Picked>(body)
        .ok()
        .and_then(|picked| picked.machine)
        .filter(|machine| *machine != me)
}

/// The other machine `target` belongs to, or `None` when it runs here.
async fn owner(api: &Api, target: Target, body: &Bytes) -> Result<Option<MachineId>, StoreError> {
    let me = api.peers.me();
    match target {
        Target::Create => Ok(named(body, me)),
        Target::Workspace(id) => Ok(on_store(&api.store, move |store| {
            Ok(match store.workspace(id)? {
                Some(record) => Some((record.owner, record.deleted)),
                None => relay_read("carry", store.manual_workspace(id))?
                    .flatten()
                    .map(|workspace| (workspace.owner, workspace.removed)),
            })
        })
        .await?
        .filter(|(owner, deleted)| !deleted && *owner != me)
        .map(|(owner, _)| owner)),
        Target::Terminal(id) => Ok(api.peers.owner_of(id).await?),
        Target::Session(id) => Ok(on_store(&api.store, move |store| {
            Ok(match store.session(id)? {
                Some(record) => Some((record.owner, record.deleted)),
                None => relay_read("carry", store.newest_host_session(id))?
                    .flatten()
                    .map(|session| (session.owner, false)),
            })
        })
        .await?
        .filter(|(owner, deleted)| !deleted && *owner != me)
        .map(|(owner, _)| owner)),
        Target::Machine(id) => Ok(Some(id).filter(|id| *id != me)),
        // Never carried by this layer: a run's call finds its owner with `worker_owner`, and
        // a Factory view route's handler carries it itself.
        Target::Worker(_) | Target::View => Ok(None),
    }
}

/// The owner's answer, as it gave it.
pub(crate) fn answered(answer: Answer) -> Response {
    let Ok(status) = StatusCode::from_u16(answer.status) else {
        return error(
            StatusCode::BAD_GATEWAY,
            format!("the owner answered with status {}", answer.status),
        );
    };
    if answer.body.is_empty() {
        return status.into_response();
    }
    (
        status,
        [(header::CONTENT_TYPE, "application/json")],
        answer.body,
    )
        .into_response()
}

/// The answer to a call that its owner did not answer.
pub(crate) fn not_carried(refused: &CallError) -> Response {
    let status = match refused {
        // Never sent, so it changed nothing; a machine stays unlisted until someone lists it
        // again, so no `Retry-After` goes with it.
        CallError::NotListed(_)
        | CallError::Offline(_)
        | CallError::Older(_)
        | CallError::Down(_) => StatusCode::SERVICE_UNAVAILABLE,
        // Sent, so it may have run: not the 503 of a call that changed nothing.
        CallError::Lost(_) => StatusCode::GATEWAY_TIMEOUT,
        CallError::Unread(_) | CallError::Refused(_) => StatusCode::BAD_GATEWAY,
    };
    let message = redact(&refused.to_string());
    tracing::info!("api: a call for another machine was not carried: {message}");
    match refused {
        CallError::NotListed(_) | CallError::Offline(_) | CallError::Down(_) => (
            status,
            axum::Json(serde_json::json!({ "error": message, "reason": "offline" })),
        )
            .into_response(),
        CallError::Older(_) | CallError::Lost(_) | CallError::Unread(_) | CallError::Refused(_) => {
            error(status, message)
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use super::*;
    use foundry_proto::hex::Hex;

    #[test]
    fn only_a_call_that_may_have_run_is_504_and_every_refusal_before_any_link_is_503() {
        let id = MachineId(uuid::Uuid::new_v4());
        let name = || "peer".to_owned();
        let cases = [
            (CallError::NotListed(id), 503),
            (CallError::Offline(name()), 503),
            (CallError::Older(name()), 503),
            (CallError::Down(name()), 503),
            (CallError::Lost(name()), 504),
            (CallError::Unread(name()), 502),
            (CallError::Refused("no".into()), 502),
        ];
        for (refused, status) in cases {
            assert_eq!(not_carried(&refused).status().as_u16(), status, "{refused}");
        }
        let lost = CallError::Lost(name()).to_string();
        assert!(lost.contains("may have run"), "{lost}");
    }

    #[tokio::test]
    async fn the_owners_answer_is_given_as_it_gave_it_and_a_status_that_is_none_is_502() {
        let given = |status, body: &'static str| Answer {
            status,
            body: axum::body::Bytes::from_static(body.as_bytes()),
        };
        let cases = [
            (given(204, ""), 204, None, ""),
            (
                given(409, r#"{"error":"no"}"#),
                409,
                Some("application/json"),
                r#"{"error":"no"}"#,
            ),
            (given(504, ""), 504, None, ""),
        ];
        for (answer, status, content_type, body) in cases {
            let response = answered(answer);
            assert_eq!(response.status().as_u16(), status);
            assert_eq!(
                response
                    .headers()
                    .get(header::CONTENT_TYPE)
                    .map(|v| v.to_str().unwrap()),
                content_type,
                "{status}"
            );
            let read = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            assert_eq!(read, body.as_bytes(), "{status}");
        }
        let response = answered(given(1000, r#"{"error":"no"}"#));
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        let read = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let read = String::from_utf8(read.to_vec()).unwrap();
        assert!(read.contains("status 1000"), "{read}");
    }

    #[test]
    fn only_the_carried_routes_have_a_target() {
        let id = uuid::Uuid::new_v4();
        assert!(matches!(target("/api/workspaces"), Some(Target::Create)));
        for action in [
            "sessions",
            "shells",
            "archive",
            "pr",
            "changes",
            "commits/abc1234",
            "files",
            "files?name=a.png",
        ] {
            let path = format!("/api/workspaces/{id}/{action}");
            assert!(matches!(target(&path), Some(Target::Workspace(w)) if w.0 == id));
        }
        let path = format!("/api/terminals/{id}/close");
        assert!(matches!(target(&path), Some(Target::Terminal(t)) if t.0 == id));
        for action in ["rename", "trail"] {
            let path = format!("/api/sessions/{id}/{action}");
            assert!(matches!(target(&path), Some(Target::Session(s)) if s.0 == id));
        }
        let at = |path: String| worker(&path);
        assert_eq!(worker("/api/factory/workspaces"), Some(Worker::Create));
        let (w, s, t) = (WorkspaceId(id), SessionId(id), TerminalId(id));
        let session = at(format!("/api/workspaces/{id}/factory/session"));
        assert_eq!(session, Some(Worker::Start(w)));
        let end = at(format!("/api/workspaces/{id}/factory/end"));
        assert_eq!(end, Some(Worker::End(w)));
        let file = at(format!("/api/workspaces/{id}/factory/file"));
        assert_eq!(file, Some(Worker::File(w)));
        let message = at(format!("/api/sessions/{id}/factory/message"));
        assert_eq!(message, Some(Worker::Message(s)));
        let turn = at(format!("/api/sessions/{id}/factory/turn"));
        assert_eq!(turn, Some(Worker::Turn(s)));
        assert_eq!(
            at(format!("/api/terminals/{id}/tail")),
            Some(Worker::Tail(t))
        );
        let review = at(format!("/api/workspaces/{id}/factory/review"));
        assert_eq!(review, Some(Worker::Review(w)));
        let state = at(format!("/api/workspaces/{id}/factory/review/state"));
        assert_eq!(state, Some(Worker::ReviewState(w)));
        let council = at(format!("/api/workspaces/{id}/factory/council"));
        assert_eq!(council, Some(Worker::Council(w)));
        let council_state = at(format!("/api/workspaces/{id}/factory/council/state"));
        assert_eq!(council_state, Some(Worker::CouncilState(w)));
        let council_stop = at(format!("/api/workspaces/{id}/factory/council/stop"));
        assert_eq!(council_stop, Some(Worker::CouncilStop(w)));
        for path in ["/api/factory/room", "/api/issues/search"] {
            assert!(carries(path), "{path}");
            assert!(matches!(target(path), Some(Target::View)), "{path}");
        }
        for other in [
            "/api/state".to_owned(),
            format!("/api/workspaces/{id}"),
            "/api/workspaces/not-an-id/shells".to_owned(),
            "/api/workspaces/not-an-id/changes".to_owned(),
            format!("/api/workspaces/{id}/commits"),
            format!("/api/workspaces/{id}/commits/abc1234/more"),
            format!("/api/workspaces/{id}/files/more"),
            "/api/sessions/not-an-id/trail".to_owned(),
            format!("/api/terminals/{id}"),
            format!("/elsewhere/workspaces/{id}/shells"),
            "/api/factory".to_owned(),
            format!("/api/factory/runs/{id}"),
            format!("/api/workspaces/{id}/factory"),
            format!("/api/workspaces/{id}/factory/archive"),
            format!("/api/sessions/{id}/factory"),
            "/api/sessions/not-an-id/factory/turn".to_owned(),
            "/api/sessions/not-an-id/rename".to_owned(),
            format!("/api/sessions/{id}/rename/more"),
            format!("/api/terminals/{id}/tail/more"),
            "/api/workspaces/not-an-id/factory/review".to_owned(),
            "/api/workspaces/not-an-id/factory/review/state".to_owned(),
            format!("/api/workspaces/{id}/factory/review/more"),
            format!("/api/workspaces/{id}/factory/review/state/more"),
            "/api/issues".to_owned(),
            "/api/issues/search/more".to_owned(),
            "/api/issues/search?q=a".to_owned(),
        ] {
            assert!(target(&other).is_none(), "{other}");
        }
    }

    #[test]
    fn a_machines_secret_and_default_login_are_carried_to_it_with_a_4_kib_body() {
        let id = uuid::Uuid::new_v4();
        for path in [
            format!("/api/machines/{id}/secrets"),
            format!("/api/machines/{id}/github/default"),
        ] {
            assert!(carries(&path), "{path}");
            assert!(matches!(target(&path), Some(Target::Machine(m)) if m.0 == id));
            assert_eq!(body_limit(&path), 4 * 1024, "{path}");
        }
        for path in [
            format!("/api/machines/{id}/update"),
            "/api/workspaces".to_owned(),
            format!("/api/workspaces/{id}/sessions"),
        ] {
            assert_eq!(body_limit(&path), BODY_LIMIT, "{path}");
        }
        assert_eq!(
            body_limit(&format!("/api/workspaces/{id}/files")),
            crate::api::files::MAX_FILE
        );
        for other in [
            format!("/api/machines/{id}/secrets/more"),
            format!("/api/machines/{id}/github"),
            "/api/machines/not-an-id/secrets".to_owned(),
        ] {
            assert!(target(&other).is_none(), "{other}");
        }
    }

    #[test]
    fn a_machines_install_is_carried_to_the_machine_it_names() {
        let id = uuid::Uuid::new_v4();
        let path = format!("/api/machines/{id}/update");
        assert!(carries(&path));
        assert!(matches!(target(&path), Some(Target::Machine(m)) if m.0 == id));
        assert!(worker(&path).is_none());
        for other in [
            "/api/machines/not-an-id/update".to_owned(),
            format!("/api/machines/{id}/remove"),
            format!("/api/machines/{id}/limits"),
            format!("/api/machines/{id}/update/more"),
            "/api/machines/update".to_owned(),
        ] {
            assert!(!carries(&other), "{other}");
        }
    }

    #[test]
    fn a_machines_usage_is_carried_to_the_machine_it_names() {
        let id = uuid::Uuid::new_v4();
        let path = format!("/api/machines/{id}/usage");
        assert!(carries(&path));
        assert!(matches!(target(&path), Some(Target::Machine(m)) if m.0 == id));
        assert!(worker(&path).is_none());
        assert_eq!(body_limit(&path), BODY_LIMIT);
        for other in [
            "/api/machines/not-an-id/usage".to_owned(),
            format!("/api/machines/{id}/usage/more"),
            "/api/machines/usage".to_owned(),
        ] {
            assert!(!carries(&other), "{other}");
        }
    }

    mod director_thread {
        use super::*;

        #[test]
        fn a_message_to_the_director_is_carried_and_only_by_its_exact_path() {
            assert!(matches!(
                target("/api/director/messages"),
                Some(Target::View)
            ));
            assert!(carries("/api/director/messages"));
            assert!(target("/api/director/messages/1").is_none());
            assert!(!carries("/api/director"));
        }

        #[test]
        fn an_entrys_work_is_carried_to_the_machine_it_names() {
            let id = uuid::Uuid::new_v4();
            let path = format!("/api/machines/{id}/director/work");
            assert!(carries(&path));
            assert!(matches!(target(&path), Some(Target::Machine(m)) if m.0 == id));
            assert!(worker(&path).is_none());
            assert_eq!(body_limit(&path), BODY_LIMIT);
            for other in [
                "/api/machines/not-an-id/director/work".to_owned(),
                format!("/api/machines/{id}/director/work/more"),
                format!("/api/machines/{id}/director"),
                "/api/director/thread".to_owned(),
            ] {
                assert!(!carries(&other), "{other}");
            }
        }

        #[tokio::test]
        async fn a_refusal_names_its_reason_when_the_machine_could_not_be_reached_and_no_other_does()
         {
            let id = MachineId(uuid::Uuid::new_v4());
            let name = || "peer".to_owned();
            let offline = Some("offline");
            for (refused, reason) in [
                (CallError::NotListed(id), offline),
                (CallError::Offline(name()), offline),
                (CallError::Down(name()), offline),
                (CallError::Older(name()), None),
                (CallError::Lost(name()), None),
                (CallError::Refused("no".into()), None),
            ] {
                let body = axum::body::to_bytes(not_carried(&refused).into_body(), usize::MAX)
                    .await
                    .unwrap();
                let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(body["error"], refused.to_string());
                assert_eq!(
                    body.get("reason").and_then(|r| r.as_str()),
                    reason,
                    "{refused}"
                );
            }
        }
    }

    mod machine_storage {
        use super::*;

        #[test]
        fn a_machines_storage_and_cleanups_are_carried_to_the_machine_they_name() {
            let id = uuid::Uuid::new_v4();
            for route in ["storage", "cleanups"] {
                let path = format!("/api/machines/{id}/{route}");
                assert!(carries(&path), "{path}");
                assert!(matches!(target(&path), Some(Target::Machine(m)) if m.0 == id));
                assert!(worker(&path).is_none());
                assert_eq!(body_limit(&path), BODY_LIMIT);
                for other in [
                    format!("/api/machines/not-an-id/{route}"),
                    format!("/api/machines/{id}/{route}/more"),
                    format!("/api/machines/{route}"),
                ] {
                    assert!(!carries(&other), "{other}");
                }
            }
        }
    }

    #[test]
    fn the_review_routes_are_mounted_and_read_as_their_workers() {
        assert!(WORKER_ROUTES.contains(&"/api/workspaces/{id}/factory/review"));
        assert!(WORKER_ROUTES.contains(&"/api/workspaces/{id}/factory/review/state"));
        assert_eq!(WORKER_ROUTES.len(), 23);
    }

    #[test]
    fn each_mounted_worker_route_is_read_as_its_own_worker_and_carried_only_by_a_run() {
        let id = uuid::Uuid::new_v4();
        let mut read = Vec::new();
        for route in WORKER_ROUTES {
            let path = route.replace("{id}", &id.to_string());
            assert!(carries(&path), "{path} is taken from a peer");
            let worker = worker(&path).unwrap_or_else(|| panic!("{route} is read"));
            assert!(!read.contains(&worker), "{route} is read as another route");
            read.push(worker);
        }
        let w = WorkspaceId(id);
        for council in [
            Worker::Council(w),
            Worker::CouncilState(w),
            Worker::CouncilStop(w),
        ] {
            assert!(read.contains(&council), "{council:?} is mounted");
        }
        for path in [
            "/api/workspaces".to_owned(),
            format!("/api/workspaces/{id}/sessions"),
            format!("/api/workspaces/{id}/shells"),
            format!("/api/workspaces/{id}/archive"),
            format!("/api/workspaces/{id}/pr"),
            format!("/api/workspaces/{id}/changes"),
            format!("/api/workspaces/{id}/commits/abc1234"),
            format!("/api/workspaces/{id}/files"),
            format!("/api/terminals/{id}/close"),
            format!("/api/sessions/{id}/rename"),
            format!("/api/sessions/{id}/trail"),
        ] {
            assert!(carries(&path), "{path}");
            assert!(worker(&path).is_none(), "{path}");
        }
    }

    mod the_council_decides {
        use super::*;

        #[test]
        fn its_question_and_its_save_are_taken_from_a_peer_and_carried_by_their_handlers() {
            for path in ["/api/council/decides", "/api/council/decides/read"] {
                assert!(carries(path), "{path}");
                assert!(worker(path).is_none(), "{path}");
            }
            for path in [
                "/api/council",
                "/api/council/decides/more",
                "/api/council/decides/read/more",
                "/api/council/decides?project=p",
            ] {
                assert!(!carries(path), "{path}");
            }
        }
    }

    mod merge_queue_routes {
        use super::*;

        #[test]
        fn its_routes_are_carried_to_the_lease_holder() {
            let project = uuid::Uuid::new_v4();
            for path in [
                "/api/factory/runs/rawphp__softfac__8__1/queue".to_owned(),
                format!("/api/projects/{project}/merge-queue/try-again"),
                format!("/api/projects/{project}/merge-queue/note"),
            ] {
                assert!(carries(&path), "{path} is taken from a peer");
                assert!(matches!(target(&path), Some(Target::View)), "{path}");
                assert!(worker(&path).is_none(), "{path}");
            }
            for path in [
                "/api/factory/runs/not-a-run/queue".to_owned(),
                "/api/factory/runs/rawphp__softfac__8__1/queue/more".to_owned(),
                "/api/projects/not-a-project/merge-queue/try-again".to_owned(),
                format!("/api/projects/{project}/merge-queue"),
                format!("/api/projects/{project}/merge-queue/other"),
            ] {
                assert!(!carries(&path), "{path}");
            }
        }
    }

    mod resume_route {
        use super::*;

        #[test]
        fn the_route_is_carried_to_the_lease_holder() {
            let path = "/api/factory/runs/rawphp__softfac__8__1/resume";
            assert!(carries(path), "{path} is taken from a peer");
            assert!(matches!(target(path), Some(Target::View)));
            assert!(worker(path).is_none());
            assert!(!carries("/api/factory/runs/not-a-run/resume"));
        }
    }

    #[test]
    fn the_factory_views_carried_routes_are_taken_from_a_peer_and_carried_by_their_handlers() {
        let project = uuid::Uuid::new_v4();
        for path in [
            "/api/factory/runs/rawphp__softfac__8__1/stop".to_owned(),
            "/api/factory/runs/rawphp__softfac__8__1/merge".to_owned(),
            "/api/factory/runs/rawphp__softfac__8__1/pull".to_owned(),
            "/api/factory/runs/rawphp__softfac__8__1/resolve-conflicts".to_owned(),
            format!("/api/projects/{project}/factory"),
            format!("/api/projects/{project}/host"),
            "/api/factory/room".to_owned(),
        ] {
            assert!(carries(&path), "{path} is taken from a peer");
            assert!(matches!(target(&path), Some(Target::View)), "{path}");
            assert!(worker(&path).is_none(), "{path}");
        }
        for path in [
            "/api/factory/runs/not-a-run/stop".to_owned(),
            "/api/factory/runs/not-a-run/merge".to_owned(),
            "/api/factory/runs/not-a-run/pull".to_owned(),
            "/api/factory/runs/not-a-run/resolve-conflicts".to_owned(),
            "/api/factory/runs/rawphp__softfac__8__1".to_owned(),
            "/api/projects/not-an-id/factory".to_owned(),
            "/api/projects/not-an-id/host".to_owned(),
            format!("/api/projects/{project}/remove"),
            format!("/api/projects/{project}/rename"),
            format!("/api/projects/{project}/host/more"),
            format!("/api/projects/{project}/factory/more"),
            "/api/factory/settings".to_owned(),
            "/api/factory/room/more".to_owned(),
        ] {
            assert!(!carries(&path), "{path}");
        }
    }

    mod run_answers {
        use super::*;

        #[test]
        fn a_question_and_its_answer_are_taken_from_a_peer_and_carried_by_their_handlers() {
            for part in ["decision", "answer"] {
                let path = format!("/api/factory/runs/rawphp__softfac__8__1/{part}");
                assert!(carries(&path), "{path}");
                assert!(matches!(target(&path), Some(Target::View)));
                assert!(worker(&path).is_none());
                assert!(!carries(&format!("{path}/more")));
                assert!(!carries(&format!("/api/factory/runs/not-a-run/{part}")));
            }
        }
    }

    mod settle_from_foundry {
        use super::*;

        #[test]
        fn a_settle_is_taken_from_a_peer_and_carried_by_its_handler() {
            let path = "/api/factory/runs/rawphp__softfac__8__1/settle";
            assert!(carries(path));
            assert!(matches!(target(path), Some(Target::View)));
            assert!(worker(path).is_none());
            for path in [
                "/api/factory/runs/not-a-run/settle",
                "/api/factory/runs/rawphp__softfac__8__1/settle/more",
                "/api/factory/runs/rawphp__softfac__8__1/findings",
            ] {
                assert!(!carries(path), "{path}");
            }
        }
    }

    #[test]
    fn no_skill_route_is_taken_from_a_peer() {
        let id = uuid::Uuid::new_v4();
        for path in [
            "/api/skills/bundle".to_owned(),
            "/api/skills".to_owned(),
            format!("/api/skills/{id}/remove"),
        ] {
            assert!(!carries(&path), "{path}");
            assert!(target(&path).is_none(), "{path}");
        }
    }

    #[test]
    fn a_stuck_runs_retry_is_taken_from_a_peer_and_carried_by_its_handler() {
        let path = "/api/attention/run_stuck:rawphp__softfac__8__1/retry";
        assert!(carries(path), "{path} is taken from a peer");
        assert!(matches!(target(path), Some(Target::View)), "{path}");
        assert!(worker(path).is_none(), "{path}");
        for path in [
            "/api/attention/run_stuck:not-a-run/retry",
            "/api/attention/gateway_unhealthy:rawphp__softfac__8__1/retry",
            "/api/attention/rawphp__softfac__8__1/retry",
            "/api/attention/run_stuck:rawphp__softfac__8__1/dismiss",
            "/api/attention/run_stuck:rawphp__softfac__8__1/retry/more",
        ] {
            assert!(!carries(path), "{path}");
        }
    }

    #[test]
    fn a_drafted_answers_send_and_leave_are_taken_from_a_peer_and_carried_by_their_handler() {
        for kind in ["run_needs_info", "run_stuck"] {
            for action in ["send", "leave"] {
                let path = format!("/api/attention/{kind}:rawphp__softfac__8__1/{action}");
                assert!(carries(&path), "{path} is taken from a peer");
                assert!(matches!(target(&path), Some(Target::View)), "{path}");
                assert!(worker(&path).is_none(), "{path}");
            }
        }
        for path in [
            "/api/attention/run_needs_info:not-a-run/send",
            "/api/attention/run_stuck:not-a-run/leave",
            "/api/attention/gateway_unhealthy:rawphp__softfac__8__1/send",
            "/api/attention/run_failed:rawphp__softfac__8__1/leave",
            "/api/attention/rawphp__softfac__8__1/send",
            "/api/attention/run_needs_info:rawphp__softfac__8__1/send/more",
            "/api/attention/run_stuck:rawphp__softfac__8__1/leave/more",
        ] {
            assert!(!carries(path), "{path}");
        }
    }

    #[test]
    fn a_runs_call_is_answered_by_the_owner_of_a_live_record_and_here_for_its_own_or_a_gone_one() {
        let (me, other) = (
            MachineId(uuid::Uuid::new_v4()),
            MachineId(uuid::Uuid::new_v4()),
        );
        assert_eq!(Owner::of(None, me), Owner::Unknown);
        assert_eq!(Owner::of(Some((other, false)), me), Owner::There(other));
        assert_eq!(Owner::of(Some((other, true)), me), Owner::Here);
        assert_eq!(Owner::of(Some((me, false)), me), Owner::Here);
        assert_eq!(Owner::of(Some((me, true)), me), Owner::Here);
    }

    mod factory_resume {
        use super::*;

        #[test]
        fn the_resume_route_is_mounted_and_read_as_a_resume_of_the_session_it_names() {
            let id = uuid::Uuid::new_v4();
            assert!(WORKER_ROUTES.contains(&"/api/sessions/{id}/factory/resume"));
            assert_eq!(WORKER_ROUTES.len(), 23);
            let path = format!("/api/sessions/{id}/factory/resume");
            assert!(carries(&path));
            assert_eq!(worker(&path), Some(Worker::Resume(SessionId(id))));
            assert!(!carries("/api/sessions/not-an-id/factory/resume"));
            assert!(!carries(&format!("/api/sessions/{id}/factory/resume/more")));
        }

        #[test]
        fn the_resumed_route_is_mounted_and_read_as_a_question_about_the_session_it_names() {
            let id = uuid::Uuid::new_v4();
            assert!(WORKER_ROUTES.contains(&"/api/sessions/{id}/factory/resumed"));
            let path = format!("/api/sessions/{id}/factory/resumed");
            assert!(carries(&path));
            assert_eq!(worker(&path), Some(Worker::Resumed(SessionId(id))));
            assert!(!carries("/api/sessions/not-an-id/factory/resumed"));
            assert!(!carries(&format!(
                "/api/sessions/{id}/factory/resumed/more"
            )));
        }

        #[test]
        fn a_resume_is_carried_to_the_owner_of_a_session_record_also_when_it_is_deleted() {
            let (me, other) = (MachineId::random(), MachineId::random());
            let found =
                |owner, deleted, resumes| Owner::of(session_owner(owner, deleted, resumes), me);
            assert_eq!(found(other, true, true), Owner::There(other));
            assert_eq!(found(other, false, true), Owner::There(other));
            assert_eq!(found(me, true, true), Owner::Here);
        }

        #[test]
        fn a_message_or_turn_for_a_deleted_session_record_is_still_refused() {
            let (me, other) = (MachineId::random(), MachineId::random());
            assert_eq!(session_owner(other, true, false), None);
            assert_eq!(
                Owner::of(session_owner(other, false, false), me),
                Owner::There(other)
            );
        }
    }

    #[test]
    fn only_the_files_route_may_name_a_query_in_a_carried_call() {
        let id = uuid::Uuid::new_v4();
        assert!(carries(&format!("/api/workspaces/{id}/files?name=a.png")));
        assert!(carries(&format!("/api/workspaces/{id}/files")));
        for path in [
            format!("/api/workspaces/{id}/sessions?x=1"),
            format!("/api/machines/{id}/secrets?x=1"),
            format!("/api/workspaces/{id}/files/x?name=a"),
        ] {
            assert!(!carries(&path), "{path}");
        }
    }

    #[test]
    fn only_a_files_call_is_carried_with_its_query() {
        let id = uuid::Uuid::new_v4();
        let uri = |path: String| path.parse::<axum::http::Uri>().unwrap();
        let files = uri(format!("/api/workspaces/{id}/files?name=a%20b.png"));
        assert_eq!(
            carried_path(&files),
            format!("/api/workspaces/{id}/files?name=a%20b.png")
        );
        let sessions = uri(format!("/api/workspaces/{id}/sessions?x=1"));
        assert_eq!(
            carried_path(&sessions),
            format!("/api/workspaces/{id}/sessions")
        );
        let secrets = uri(format!("/api/machines/{id}/secrets?x=1"));
        assert_eq!(
            carried_path(&secrets),
            format!("/api/machines/{id}/secrets")
        );
        let bare = uri(format!("/api/workspaces/{id}/files"));
        assert_eq!(carried_path(&bare), format!("/api/workspaces/{id}/files"));
    }

    #[test]
    fn a_file_carried_is_capped_at_what_one_frame_of_the_link_holds() {
        use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
        let path = format!(
            "/api/workspaces/{}/files?name={}",
            uuid::Uuid::new_v4(),
            "n".repeat(300)
        );
        // `Peers::call` sends the body as hex, two characters a byte, in one JSON text frame.
        let message = foundry_proto::messages::PeerMessage::Call {
            protocol: foundry_proto::messages::PROTOCOL,
            machine: MachineId(uuid::Uuid::new_v4()),
            call: foundry_proto::messages::Call {
                path,
                content_type: Some("application/octet-stream".to_owned()),
                body: Hex::of(&vec![0; CARRIED_FILE]),
            },
        };
        let frame = serde_json::to_string(&message).unwrap().len();
        let most = WebSocketConfig::default().max_frame_size.unwrap();
        assert!(
            frame < most,
            "{frame} bytes is over the {most} a frame holds"
        );
        // The owner waits `OFFLINE_AFTER` for the whole frame, as does the caller for the first
        // answer: it must cross a link of 5 Mbit/s within that.
        let in_time = crate::sync::OFFLINE_AFTER.as_secs() as usize * 5_000_000 / 8;
        assert!(
            frame <= in_time,
            "{frame} bytes are over the {in_time} a link of 5 Mbit/s carries in OFFLINE_AFTER"
        );
    }

    mod factory_config {
        use super::*;

        #[test]
        fn a_project_config_read_and_proposal_are_taken_from_a_peer_and_carried_by_their_handler() {
            let project = uuid::Uuid::new_v4();
            for path in [
                format!("/api/projects/{project}/factory-config"),
                format!("/api/projects/{project}/factory-config/read"),
            ] {
                assert!(carries(&path), "{path} is taken from a peer");
                assert!(matches!(target(&path), Some(Target::View)), "{path}");
                assert!(worker(&path).is_none(), "{path}");
            }
            for path in [
                "/api/projects/not-an-id/factory-config".to_owned(),
                "/api/projects/not-an-id/factory-config/read".to_owned(),
                format!("/api/projects/{project}/factory-config/more"),
                format!("/api/projects/{project}/factory-config/read/more"),
            ] {
                assert!(!carries(&path), "{path}");
            }
        }
    }

    mod unsettle {
        use super::*;

        #[test]
        fn an_unsettle_is_taken_from_a_peer_and_carried_to_the_sessions_owner() {
            let id = uuid::Uuid::new_v4();
            let path = format!("/api/sessions/{id}/unsettle");
            assert!(carries(&path));
            assert!(matches!(target(&path), Some(Target::Session(s)) if s.0 == id));
            assert!(worker(&path).is_none());
            assert!(!carries("/api/sessions/not-an-id/unsettle"));
            assert!(!carries(&format!("/api/sessions/{id}/unsettle/more")));
        }
    }

    mod forget {
        use super::*;

        #[test]
        fn a_forget_is_taken_from_a_peer_and_carried_to_the_sessions_owner() {
            let id = uuid::Uuid::new_v4();
            let path = format!("/api/sessions/{id}/forget");
            assert!(carries(&path));
            assert!(matches!(target(&path), Some(Target::Session(s)) if s.0 == id));
            assert!(worker(&path).is_none());
            assert!(!carries("/api/sessions/not-an-id/forget"));
            assert!(!carries(&format!("/api/sessions/{id}/forget/more")));
        }
    }

    mod account_sign_in {
        use super::*;

        #[test]
        fn a_cancel_is_carried_to_the_machine_that_runs_the_sign_in() {
            let id = uuid::Uuid::new_v4();
            let path = format!(
                "/api/machines/{id}/accounts/sign-in/{}/cancel",
                uuid::Uuid::new_v4()
            );
            assert!(carries(&path), "{path}");
            assert!(matches!(target(&path), Some(Target::Machine(m)) if m.0 == id));
            assert!(worker(&path).is_none());
            assert_eq!(body_limit(&path), BODY_LIMIT);
            assert!(!carries(&format!("{path}/more")));
            assert!(!carries(&path.replace("cancel", "stop")));
        }

        #[test]
        fn a_machines_sign_in_and_its_outcome_are_carried_to_the_machine_they_name() {
            let id = uuid::Uuid::new_v4();
            let sign_in = uuid::Uuid::new_v4();
            for path in [
                format!("/api/machines/{id}/accounts/sign-in"),
                format!("/api/machines/{id}/accounts/sign-in/{sign_in}"),
            ] {
                assert!(carries(&path), "{path}");
                assert!(matches!(target(&path), Some(Target::Machine(m)) if m.0 == id));
                assert!(worker(&path).is_none());
                assert_eq!(body_limit(&path), BODY_LIMIT);
            }
            for other in [
                "/api/machines/not-an-id/accounts/sign-in".to_owned(),
                format!("/api/machines/{id}/accounts"),
                format!("/api/machines/{id}/accounts/sign-in/{sign_in}/more"),
                "/api/machines/accounts/sign-in".to_owned(),
            ] {
                assert!(!carries(&other), "{other}");
            }
        }
    }

    mod cli_update {
        use super::*;

        #[test]
        fn an_agent_clis_update_is_carried_to_the_machine_it_names() {
            let id = uuid::Uuid::new_v4();
            let path = format!("/api/machines/{id}/cli-update");
            assert!(carries(&path));
            assert!(matches!(target(&path), Some(Target::Machine(m)) if m.0 == id));
            assert!(worker(&path).is_none());
            assert_eq!(body_limit(&path), BODY_LIMIT);
            assert!(!carries(&format!("{path}/more")));
            assert!(!carries("/api/machines/not-an-id/cli-update"));
        }
    }

    mod key_accounts {
        use super::*;

        #[test]
        fn a_key_is_carried_to_the_machine_it_is_for() {
            let id = uuid::Uuid::new_v4();
            let path = format!("/api/machines/{id}/accounts/key");
            assert!(carries(&path));
            assert!(matches!(target(&path), Some(Target::Machine(m)) if m.0 == id));
            assert!(worker(&path).is_none());
            assert_eq!(body_limit(&path), BODY_LIMIT);
            for other in [
                "/api/machines/not-an-id/accounts/key".to_owned(),
                format!("/api/machines/{id}/accounts/key/more"),
                format!("/api/machines/{id}/accounts/keys"),
            ] {
                assert!(!carries(&other), "{other}");
            }
        }
    }

    mod github_repos {
        use super::*;

        #[test]
        fn the_repo_list_and_the_config_check_are_carried_to_the_machine_they_name() {
            let id = uuid::Uuid::new_v4();
            for path in [
                format!("/api/machines/{id}/github/repos"),
                format!("/api/machines/{id}/github/repo-config"),
            ] {
                assert!(carries(&path), "{path}");
                assert!(matches!(target(&path), Some(Target::Machine(m)) if m.0 == id));
                assert!(worker(&path).is_none());
                assert_eq!(body_limit(&path), BODY_LIMIT);
                assert!(is_github_repos(&path), "{path}");
            }
            assert!(!is_github_repos(&format!(
                "/api/machines/{id}/github/default"
            )));
            for other in [
                "/api/machines/not-an-id/github/repos".to_owned(),
                format!("/api/machines/{id}/github/repos/more"),
                format!("/api/machines/{id}/github/repo-configs"),
            ] {
                assert!(!carries(&other), "{other}");
            }
        }
    }

    mod github_sign_in {
        use super::*;

        #[test]
        fn a_sign_in_its_outcome_and_its_cancel_are_carried_to_the_machine_they_name() {
            let id = uuid::Uuid::new_v4();
            let sign_in = uuid::Uuid::new_v4();
            for path in [
                format!("/api/machines/{id}/github/sign-in"),
                format!("/api/machines/{id}/github/sign-in/{sign_in}"),
                format!("/api/machines/{id}/github/sign-in/{sign_in}/cancel"),
            ] {
                assert!(carries(&path), "{path}");
                assert!(matches!(target(&path), Some(Target::Machine(m)) if m.0 == id));
                assert!(worker(&path).is_none());
                assert_eq!(body_limit(&path), BODY_LIMIT);
                assert!(is_github_sign_in(&path), "{path}");
            }
            for other in [
                "/api/machines/not-an-id/github/sign-in".to_owned(),
                format!("/api/machines/{id}/github"),
                format!("/api/machines/{id}/github/sign-in/{sign_in}/more"),
                "/api/machines/github/sign-in".to_owned(),
            ] {
                assert!(!carries(&other), "{other}");
            }
            for other in [
                format!("/api/machines/{id}/github/default"),
                format!("/api/machines/{id}/accounts/sign-in/{sign_in}"),
                format!("/api/machines/{id}/github/sign-ins"),
            ] {
                assert!(!is_github_sign_in(&other), "{other}");
            }
        }
    }

    mod gateway_url_clear {
        use super::*;

        #[test]
        fn a_clear_is_carried_to_the_machine_it_names_with_the_settings_limit() {
            let id = uuid::Uuid::new_v4();
            let path = format!("/api/machines/{id}/secrets/clear");
            assert!(carries(&path), "{path}");
            assert!(matches!(target(&path), Some(Target::Machine(m)) if m.0 == id));
            assert!(worker(&path).is_none());
            assert_eq!(body_limit(&path), SETTINGS_BODY_LIMIT);
            for other in [
                "/api/machines/not-an-id/secrets/clear".to_owned(),
                format!("/api/machines/{id}/secrets/clear/more"),
            ] {
                assert!(!carries(&other), "{other}");
            }
        }
    }

    mod account_choice {
        use foundry_proto::messages::ACCOUNTS_SINCE;

        use super::*;

        async fn said(response: Response) -> (u16, serde_json::Value) {
            let status = response.status().as_u16();
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 16)
                .await
                .unwrap();
            (status, serde_json::from_slice(&bytes).unwrap())
        }

        #[test]
        fn a_start_chooses_only_when_it_names_an_account_asks_to_try_again_or_sets_an_effort() {
            let id = uuid::Uuid::new_v4();
            let start = format!("/api/workspaces/{id}/sessions");
            for body in [
                r#"{"account":{"org":"o","email":"a@example.com"}}"#,
                r#"{"try_again":true}"#,
                r#"{"effort":"high"}"#,
                r#"{"prompt":"go","effort":"low","account":null}"#,
                r#"{"prompt":"go","provider":"codex"}"#,
                r#"{"prompt":"go","provider":"claude"}"#,
            ] {
                assert!(chooses(&start, body.as_bytes()), "{body}");
            }
            for body in [
                "",
                "{}",
                "not json",
                r#"{"prompt":"go","model":"m"}"#,
                r#"{"account":null,"try_again":false,"effort":null}"#,
                r#"{"provider":null}"#,
            ] {
                assert!(!chooses(&start, body.as_bytes()), "{body}");
            }
            for other in [
                format!("/api/workspaces/{id}/shells"),
                format!("/api/workspaces/{id}/archive"),
                format!("/api/sessions/{id}/resume"),
            ] {
                assert!(!chooses(&other, br#"{"effort":"high"}"#), "{other}");
            }
        }

        #[tokio::test]
        async fn a_choice_for_a_machine_below_accounts_since_is_503_naming_it() {
            let (status, body) = said(older_for_choice("trilogy-vps")).await;
            assert_eq!(status, 503);
            let error = body["error"].as_str().unwrap();
            assert!(error.starts_with("trilogy-vps "), "{error}");
            assert!(error.contains("older Foundry"), "{error}");
        }

        #[test]
        fn only_a_machine_linked_below_accounts_since_is_older() {
            assert!(older(Some(ACCOUNTS_SINCE - 1)));
            assert!(!older(Some(ACCOUNTS_SINCE)));
            assert!(!older(Some(ACCOUNTS_SINCE + 1)));
            assert!(!older(None));
        }

        #[test]
        fn a_start_for_an_older_machine_leaves_out_choice_fields_that_choose_nothing() {
            for (body, sent) in [
                (
                    r#"{"prompt":"go","account":null,"try_again":false,"effort":null}"#,
                    serde_json::json!({ "prompt": "go" }),
                ),
                (r#"{"try_again":false}"#, serde_json::json!({})),
                (
                    r#"{"model":"m","prompt":"go"}"#,
                    serde_json::json!({ "model": "m", "prompt": "go" }),
                ),
            ] {
                let left = unchosen_left_out(Bytes::from(body));
                let left: serde_json::Value = serde_json::from_slice(&left).unwrap();
                assert_eq!(left, sent, "{body}");
            }
            for body in ["", "not json", "[1]"] {
                assert_eq!(unchosen_left_out(Bytes::from(body)), body, "{body}");
            }
        }
    }

    mod start_choices {
        use foundry_proto::messages::{ACCOUNTS_SINCE, Capabilities, PROTOCOL};

        use super::*;

        #[test]
        fn the_relay_refuses_a_choice_exactly_where_the_web_is_told_the_machine_takes_none() {
            for protocol in 0..=PROTOCOL.max(ACCOUNTS_SINCE) + 1 {
                assert_eq!(
                    older(Some(protocol)),
                    !Capabilities::of(protocol).start_choices,
                    "protocol {protocol}"
                );
            }
        }
    }

    mod schedule_effort {
        use foundry_proto::messages::{ACCOUNTS_SINCE, PROTOCOL};

        use super::*;

        #[test]
        fn a_placed_start_carries_its_effort_only_to_a_peer_that_takes_one() {
            assert_eq!(
                start_body("sonnet", Some("Fix it."), Some("high"), Some(PROTOCOL)),
                serde_json::json!({"model": "sonnet", "prompt": "Fix it.", "effort": "high"})
            );
            assert_eq!(
                start_body("sonnet", None, Some("high"), None),
                serde_json::json!({"model": "sonnet", "effort": "high"})
            );
            assert_eq!(
                start_body(
                    "sonnet",
                    Some("Fix it."),
                    Some("high"),
                    Some(ACCOUNTS_SINCE - 1)
                ),
                serde_json::json!({"model": "sonnet", "prompt": "Fix it."})
            );
            assert_eq!(
                start_body("sonnet", None, None, Some(PROTOCOL)),
                serde_json::json!({"model": "sonnet"})
            );
        }
    }

    mod relay {
        use std::collections::BTreeMap;
        use std::net::SocketAddr;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Mutex};
        use std::time::Duration;

        use axum::Router;
        use axum::extract::Path;
        use axum::routing::post;
        use foundry_proto::factory::{
            FactoryBody, FactoryRecord, HostSession, Keyboard, ManualWorkspace, Power,
            SessionSteps, SessionTask,
        };
        use foundry_proto::ids::ProjectId;
        use foundry_proto::settings::{Machine, SharedSettings};
        use foundry_proto::state::SessionState;
        use futures::future::BoxFuture;
        use tempfile::TempDir;
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        use super::*;
        use crate::coordinator::Coordinator;
        use crate::sessions::{self, Sessions};
        use crate::store::Store;
        use crate::sync::{Conn, Dialer, Peers};
        use crate::terminals::Terminals;
        use crate::workspaces::Workspaces;

        const WAIT: Duration = Duration::from_secs(20);

        #[derive(Default)]
        struct Net(
            Mutex<BTreeMap<MachineId, Peers>>,
            Mutex<BTreeMap<MachineId, tokio::sync::mpsc::UnboundedSender<Conn>>>,
        );

        struct NetDial(Arc<Net>);

        impl Dialer for NetDial {
            fn dial(&self, peer: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
                let target = self.0.0.lock().unwrap().get(&peer.id).cloned();
                let fake = self.0.1.lock().unwrap().get(&peer.id).cloned();
                Box::pin(async move {
                    let (ours, theirs) = Conn::pair();
                    if let Some(target) = target {
                        tokio::spawn(async move { target.accept(theirs).await });
                    } else {
                        let fake = fake.ok_or_else(|| std::io::Error::other("no such machine"))?;
                        fake.send(theirs)
                            .map_err(|_| std::io::Error::other("no such machine"))?;
                    }
                    Ok(ours)
                })
            }
        }

        struct Machine1 {
            me: MachineId,
            api: Api,
            store: Arc<Mutex<Store>>,
            peers: Peers,
            ran: Arc<AtomicUsize>,
            addr: SocketAddr,
            tasks: Vec<tokio::task::JoinHandle<()>>,
            _dir: TempDir,
        }

        impl Drop for Machine1 {
            fn drop(&mut self) {
                for task in &self.tasks {
                    task.abort();
                }
            }
        }

        async fn machine(me: MachineId, settings: &SharedSettings, net: &Arc<Net>) -> Machine1 {
            let dir = tempfile::tempdir().unwrap();
            let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
            store.apply_settings(settings.clone()).unwrap();
            let store = Arc::new(Mutex::new(store));
            let peers = Peers::new(me, store.clone(), Arc::new(NetDial(net.clone())));
            let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
            peers.coordinate(coordinator.clone());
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
                    codex: vec!["codex".into()],
                    agy: vec!["agy".into()],
                    grok: vec!["grok".into()],
                    foundryd: "foundryd".into(),
                    claude: vec!["claude".into()],
                    claude_json: dir.path().join(".claude.json"),
                    hook_port: 9,
                    gateway_url: None,
                    sandbox: None,
                },
            ));
            let api = Api::new(
                store.clone(),
                peers.clone(),
                terminals,
                workspaces,
                sessions,
                Vec::new(),
            );
            let ran = Arc::new(AtomicUsize::new(0));
            let answer = {
                let ran = ran.clone();
                move |Path(id): Path<String>| {
                    let ran = ran.clone();
                    async move {
                        ran.fetch_add(1, Ordering::SeqCst);
                        (
                            StatusCode::ACCEPTED,
                            axum::Json(serde_json::json!({ "ran_on": me, "id": id })),
                        )
                    }
                }
            };
            let app = Router::new()
                .route("/api/sessions/{id}/stop", post(answer.clone()))
                .route("/api/sessions/{id}/resume", post(answer.clone()))
                .route("/api/sessions/{id}/take-over", post(answer.clone()))
                .route("/api/sessions/{id}/hand-back", post(answer.clone()))
                .route("/api/workspaces/{id}/sessions", post(answer.clone()))
                .route("/api/workspaces/{id}/archive", post(answer))
                .route(
                    "/api/machines/{id}/storage",
                    post(crate::api::machine_storage::storage),
                )
                .route(
                    "/api/machines/{id}/cleanups",
                    post(crate::api::machine_storage::cleanups),
                )
                .with_state(api.clone())
                .layer(axum::middleware::from_fn_with_state(api.clone(), carry));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            peers.serve_calls(addr, crate::api::carries);
            let mut tasks = vec![tokio::spawn(async move {
                axum::serve(listener, app).await.unwrap();
            })];
            let running = peers.clone();
            tasks.push(tokio::spawn(async move { running.run().await }));
            tasks.push(tokio::spawn(async move {
                let _coordinator = coordinator;
                std::future::pending::<()>().await;
            }));
            net.0.lock().unwrap().insert(me, peers.clone());
            Machine1 {
                me,
                api,
                store,
                peers,
                ran,
                addr,
                tasks,
                _dir: dir,
            }
        }

        async fn pair(owner_up: bool) -> (Machine1, MachineId, Option<Machine1>) {
            let (caller, owner) = (MachineId::random(), MachineId::random());
            let settings = SharedSettings {
                seq: 1,
                machines: [(caller, "mac"), (owner, "vps")]
                    .into_iter()
                    .map(|(id, name)| Machine {
                        id,
                        name: name.into(),
                        address: "100.64.0.9".into(),
                        key: foundry_proto::hex::Hex::default(),
                    })
                    .collect(),
                priority: vec![caller, owner],
                ..SharedSettings::default()
            };
            let net = Arc::new(Net::default());
            let calling = machine(caller, &settings, &net).await;
            let owning = if owner_up {
                let owning = machine(owner, &settings, &net).await;
                let deadline = tokio::time::Instant::now() + WAIT;
                while !calling.peers.online().contains(&owner) {
                    assert!(tokio::time::Instant::now() < deadline, "not linked");
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Some(owning)
            } else {
                None
            };
            (calling, owner, owning)
        }

        fn relay_session(owner: MachineId) -> HostSession {
            HostSession {
                session: SessionId::random(),
                generation: 1,
                owner,
                workspace: WorkspaceId::random(),
                project: ProjectId::random(),
                task: SessionTask::Manual,
                state: SessionState::WaitingForYou,
                since: None,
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
                failure: None,
                attempts: Default::default(),
            }
        }

        fn manual(owner: MachineId) -> ManualWorkspace {
            ManualWorkspace {
                workspace: WorkspaceId::random(),
                owner,
                vims_id: Some("wsp_01JRELAY".into()),
                name: "foundry-manual-ab12".into(),
                project: ProjectId::random(),
                branch: "tom/relay".into(),
                source: "tpl_foundry@sha256:aa".into(),
                vcpu: Some(4),
                power: Power::Running,
                created: None,
                setup_failed: false,
                removal_asked: false,
                removed: false,
            }
        }

        fn hold(machine: &Machine1, owner: MachineId, version: u64, body: FactoryBody) {
            let record = FactoryRecord {
                owner,
                version,
                body,
            };
            machine
                .store
                .lock()
                .unwrap()
                .apply_factory(&record, owner)
                .unwrap();
        }

        async fn post_to(machine: &Machine1, path: &str) -> (u16, serde_json::Value) {
            post_body(machine, path, "").await
        }

        async fn post_body(machine: &Machine1, path: &str, body: &str) -> (u16, serde_json::Value) {
            let mut stream = tokio::net::TcpStream::connect(machine.addr).await.unwrap();
            let request = format!(
                "POST {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                machine.addr,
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

        #[test]
        fn a_sessions_stop_and_resume_are_carried_routes() {
            let id = uuid::Uuid::new_v4();
            for action in ["stop", "resume"] {
                let path = format!("/api/sessions/{id}/{action}");
                assert!(matches!(target(&path), Some(Target::Session(s)) if s.0 == id));
                assert!(carries(&path), "{path}");
                assert!(
                    target(&format!("/api/sessions/not-an-id/{action}")).is_none(),
                    "{action}"
                );
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_relay_sessions_stop_and_resume_are_carried_to_the_owner_its_record_names() {
            let (calling, owner, owning) = pair(true).await;
            let owning = owning.unwrap();
            let session = relay_session(owner);
            let id = session.session;
            hold(&calling, owner, 1, FactoryBody::HostSession(session));
            for action in ["stop", "resume"] {
                let (status, body) =
                    post_to(&calling, &format!("/api/sessions/{id}/{action}")).await;
                assert_eq!(status, 202, "{action}: {body}");
                assert_eq!(body["ran_on"], owner.to_string(), "{action}");
                assert_eq!(body["id"], id.to_string(), "{action}");
            }
            assert_eq!(owning.ran.load(Ordering::SeqCst), 2);
            assert_eq!(calling.ran.load(Ordering::SeqCst), 0);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_newer_generations_owner_is_the_one_a_call_is_carried_to() {
            let (calling, owner, owning) = pair(true).await;
            let owning = owning.unwrap();
            let older = relay_session(calling.me);
            let id = older.session;
            hold(
                &calling,
                calling.me,
                1,
                FactoryBody::HostSession(older.clone()),
            );
            let newer = HostSession {
                generation: 2,
                ..relay_session(owner)
            };
            hold(
                &calling,
                owner,
                1,
                FactoryBody::HostSession(HostSession {
                    session: id,
                    ..newer
                }),
            );
            let (status, body) = post_to(&calling, &format!("/api/sessions/{id}/stop")).await;
            assert_eq!(status, 202, "{body}");
            assert_eq!(body["ran_on"], owner.to_string());
            assert_eq!(owning.ran.load(Ordering::SeqCst), 1);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_manual_workspaces_archive_is_carried_to_its_owner() {
            let (calling, owner, owning) = pair(true).await;
            let owning = owning.unwrap();
            let workspace = manual(owner);
            let id = workspace.workspace;
            hold(&calling, owner, 1, FactoryBody::ManualWorkspace(workspace));
            let (status, body) = post_to(&calling, &format!("/api/workspaces/{id}/archive")).await;
            assert_eq!(status, 202, "{body}");
            assert_eq!(body["ran_on"], owner.to_string());
            assert_eq!(owning.ran.load(Ordering::SeqCst), 1);
            assert_eq!(calling.ran.load(Ordering::SeqCst), 0);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_call_for_an_offline_owners_relay_session_or_workspace_waits_and_runs_nowhere() {
            let (calling, owner, _) = pair(false).await;
            let session = relay_session(owner);
            let workspace = manual(owner);
            let (session_id, workspace_id) = (session.session, workspace.workspace);
            hold(&calling, owner, 1, FactoryBody::HostSession(session));
            hold(&calling, owner, 2, FactoryBody::ManualWorkspace(workspace));
            for path in [
                format!("/api/sessions/{session_id}/stop"),
                format!("/api/sessions/{session_id}/resume"),
                format!("/api/workspaces/{workspace_id}/archive"),
            ] {
                let (status, body) = post_to(&calling, &path).await;
                assert_eq!(status, 503, "{path}: {body}");
                assert_eq!(body["error"], "vps is offline", "{path}");
            }
            assert_eq!(calling.ran.load(Ordering::SeqCst), 0, "nothing ran here");
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_removed_manual_workspaces_call_runs_here_as_a_deleted_ones_does() {
            let (calling, owner, owning) = pair(true).await;
            let owning = owning.unwrap();
            let workspace = ManualWorkspace {
                removed: true,
                ..manual(owner)
            };
            let id = workspace.workspace;
            hold(&calling, owner, 1, FactoryBody::ManualWorkspace(workspace));
            let (status, body) = post_to(&calling, &format!("/api/workspaces/{id}/archive")).await;
            assert_eq!(status, 202, "{body}");
            assert_eq!(body["ran_on"], calling.me.to_string());
            assert_eq!(owning.ran.load(Ordering::SeqCst), 0);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_relay_row_this_build_cannot_read_leaves_a_call_to_run_here() {
            let (calling, owner, _) = pair(false).await;
            let session = relay_session(owner);
            let workspace = manual(owner);
            let (session_id, workspace_id) = (session.session, workspace.workspace);
            hold(&calling, owner, 1, FactoryBody::HostSession(session));
            hold(&calling, owner, 2, FactoryBody::ManualWorkspace(workspace));
            let conn = rusqlite::Connection::open(calling._dir.path().join("foundry.db")).unwrap();
            conn.execute("UPDATE factory_records SET record = '{}'", [])
                .unwrap();
            for path in [
                format!("/api/sessions/{session_id}/stop"),
                format!("/api/workspaces/{workspace_id}/archive"),
            ] {
                let (status, body) = post_to(&calling, &path).await;
                assert_eq!(status, 202, "{path}: {body}");
                assert_eq!(body["ran_on"], calling.me.to_string(), "{path}");
            }
        }

        mod account_choice {
            use foundry_proto::messages::{ACCOUNTS_SINCE, PeerMessage};

            use super::*;

            fn owner_speaking(
                net: &Arc<Net>,
                owner: MachineId,
                settings: SharedSettings,
                protocol: u16,
            ) -> Arc<Mutex<Vec<serde_json::Value>>> {
                let (dialed, mut conns) = tokio::sync::mpsc::unbounded_channel::<Conn>();
                net.1.lock().unwrap().insert(owner, dialed);
                let heard = Arc::new(Mutex::new(Vec::new()));
                let hearing = heard.clone();
                tokio::spawn(async move {
                    while let Some(conn) = conns.recv().await {
                        tokio::spawn(answer_as(
                            conn,
                            owner,
                            settings.clone(),
                            hearing.clone(),
                            protocol,
                        ));
                    }
                });
                heard
            }

            async fn answer_as(
                conn: Conn,
                owner: MachineId,
                settings: SharedSettings,
                heard: Arc<Mutex<Vec<serde_json::Value>>>,
                protocol: u16,
            ) {
                let Conn { send, mut recv } = conn;
                let Some(first) = recv.recv().await else {
                    return;
                };
                let replies = match serde_json::from_str::<PeerMessage>(&first) {
                    Ok(PeerMessage::Hello { .. }) => [
                        PeerMessage::Hello {
                            protocol,
                            machine: owner,
                            versions: BTreeMap::new(),
                            factory_versions: BTreeMap::new(),
                            newer_kinds: None,
                        },
                        PeerMessage::Records {
                            protocol,
                            records: Vec::new(),
                        },
                        PeerMessage::Settings {
                            protocol,
                            settings: Box::new(settings),
                        },
                    ]
                    .iter()
                    .map(|message| serde_json::to_string(message).unwrap())
                    .collect(),
                    Ok(PeerMessage::Call { call, .. }) => {
                        let body: serde_json::Value =
                            serde_json::from_slice(&call.body.bytes()).unwrap_or_default();
                        heard.lock().unwrap().push(body.clone());
                        let known = protocol >= ACCOUNTS_SINCE
                            || body.as_object().is_some_and(|fields| {
                                fields.keys().all(|key| key == "model" || key == "prompt")
                            });
                        let (status, answer) = if known {
                            (202, serde_json::json!({ "ran_on": owner }))
                        } else {
                            (422, serde_json::json!({ "error": "unknown field" }))
                        };
                        vec![
                            serde_json::json!({
                                "type": "answer",
                                "status": status,
                                "body": Hex::of(answer.to_string().as_bytes()),
                                "version": 0,
                            })
                            .to_string(),
                        ]
                    }
                    _ => return,
                };
                for reply in replies {
                    if send.send(reply).await.is_err() {
                        return;
                    }
                }
                while recv.recv().await.is_some() {}
            }

            async fn older_pair() -> (Machine1, MachineId, Arc<Mutex<Vec<serde_json::Value>>>) {
                pair_speaking(ACCOUNTS_SINCE - 1).await
            }

            async fn pair_speaking(
                protocol: u16,
            ) -> (Machine1, MachineId, Arc<Mutex<Vec<serde_json::Value>>>) {
                let (caller, owner) = (MachineId::random(), MachineId::random());
                let settings = SharedSettings {
                    seq: 1,
                    machines: [(caller, "mac"), (owner, "vps")]
                        .into_iter()
                        .map(|(id, name)| Machine {
                            id,
                            name: name.into(),
                            address: "100.64.0.9".into(),
                            key: foundry_proto::hex::Hex::default(),
                        })
                        .collect(),
                    priority: vec![caller, owner],
                    ..SharedSettings::default()
                };
                let net = Arc::new(Net::default());
                let heard = owner_speaking(&net, owner, settings.clone(), protocol);
                let calling = machine(caller, &settings, &net).await;
                let deadline = tokio::time::Instant::now() + WAIT;
                while calling.peers.protocols().get(&owner) != Some(&protocol)
                    || !calling.peers.online().contains(&owner)
                {
                    assert!(tokio::time::Instant::now() < deadline, "not linked");
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                (calling, owner, heard)
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn a_start_with_a_choice_is_refused_naming_an_owner_below_accounts_since_and_never_sent()
             {
                let (calling, owner, heard) = older_pair().await;
                let workspace = manual(owner);
                let id = workspace.workspace;
                hold(&calling, owner, 1, FactoryBody::ManualWorkspace(workspace));
                for body in [
                    r#"{"account":{"org":"o","email":"a@example.com"}}"#,
                    r#"{"try_again":true}"#,
                    r#"{"prompt":"go","effort":"high"}"#,
                ] {
                    let (status, answer) =
                        start_on(&calling, &format!("/api/workspaces/{id}/sessions"), body).await;
                    assert_eq!(status, 503, "{body}: {answer}");
                    let error = answer["error"].as_str().unwrap();
                    assert!(error.starts_with("vps runs an older Foundry"), "{error}");
                }
                assert!(heard.lock().unwrap().is_empty(), "a choice was sent");
                assert_eq!(calling.ran.load(Ordering::SeqCst), 0);
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn a_start_without_a_choice_reaches_an_owner_below_accounts_since_with_no_empty_choice_fields()
             {
                let (calling, owner, heard) = older_pair().await;
                let workspace = manual(owner);
                let id = workspace.workspace;
                hold(&calling, owner, 1, FactoryBody::ManualWorkspace(workspace));
                for body in [
                    r#"{"prompt":"go"}"#,
                    r#"{"prompt":"go","account":null,"try_again":false,"effort":null}"#,
                    r#"{"try_again":false}"#,
                ] {
                    let (status, answer) =
                        start_on(&calling, &format!("/api/workspaces/{id}/sessions"), body).await;
                    assert_eq!(status, 202, "{body}: {answer}");
                    assert_eq!(answer["ran_on"], owner.to_string(), "{body}");
                }
                assert_eq!(
                    *heard.lock().unwrap(),
                    vec![
                        serde_json::json!({ "prompt": "go" }),
                        serde_json::json!({ "prompt": "go" }),
                        serde_json::json!({}),
                    ]
                );
                assert_eq!(calling.ran.load(Ordering::SeqCst), 0);
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn a_create_says_it_is_for_a_scheduled_session_only_to_an_owner_that_reads_it() {
                use foundry_proto::messages::SCHEDULED_CREATE_SINCE;

                let project = ProjectId::random();
                for (protocol, scheduled, says) in [
                    (SCHEDULED_CREATE_SINCE, true, true),
                    (SCHEDULED_CREATE_SINCE, false, false),
                    (SCHEDULED_CREATE_SINCE - 1, true, false),
                ] {
                    let (calling, owner, heard) = pair_speaking(protocol).await;
                    crate::api::make_on(&calling.api, owner, project, "main", "nightly", scheduled)
                        .await
                        .unwrap();
                    let mut body = serde_json::json!({
                        "project": project,
                        "base": "main",
                        "name": "nightly",
                        "machine": owner,
                    });
                    if says {
                        body["scheduled"] = true.into();
                    }
                    assert_eq!(*heard.lock().unwrap(), [body], "{protocol} {scheduled}");
                }
            }

            async fn start_on(
                machine: &Machine1,
                path: &str,
                body: &str,
            ) -> (u16, serde_json::Value) {
                let mut stream = tokio::net::TcpStream::connect(machine.addr).await.unwrap();
                let request = format!(
                    "POST {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    machine.addr,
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

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn a_start_with_or_without_a_choice_is_carried_to_an_owner_that_speaks_accounts()
            {
                let (calling, owner, owning) = pair(true).await;
                let owning = owning.unwrap();
                let workspace = manual(owner);
                let id = workspace.workspace;
                hold(&calling, owner, 1, FactoryBody::ManualWorkspace(workspace));
                for body in [
                    r#"{"prompt":"go"}"#,
                    r#"{"account":{"org":"o","email":"a@example.com"},"try_again":true,"effort":"high"}"#,
                ] {
                    let (status, answer) =
                        start_on(&calling, &format!("/api/workspaces/{id}/sessions"), body).await;
                    assert_eq!(status, 202, "{body}: {answer}");
                    assert_eq!(answer["ran_on"], owner.to_string(), "{body}");
                }
                assert_eq!(owning.ran.load(Ordering::SeqCst), 2);
                assert_eq!(calling.ran.load(Ordering::SeqCst), 0);
            }

            mod agent_providers {
                use foundry_proto::messages::AGENT_PROVIDERS_SINCE;

                use super::*;

                const START: &str = r#"{"model":"m","prompt":"go","provider":"codex"}"#;
                const SIGN_IN: &str = r#"{"provider":"codex","label":"work"}"#;

                pub(super) async fn sent(
                    protocol: u16,
                    calls: &[(bool, &str)],
                ) -> (Vec<(u16, serde_json::Value)>, Vec<serde_json::Value>) {
                    let (calling, owner, heard) = pair_speaking(protocol).await;
                    let workspace = manual(owner);
                    let start = format!("/api/workspaces/{}/sessions", workspace.workspace);
                    let sign_in = format!("/api/machines/{owner}/accounts/sign-in");
                    hold(&calling, owner, 1, FactoryBody::ManualWorkspace(workspace));
                    let mut answers = Vec::new();
                    for (starts, body) in calls {
                        let path = if *starts { &start } else { &sign_in };
                        answers.push(start_on(&calling, path, body).await);
                    }
                    assert_eq!(calling.ran.load(Ordering::SeqCst), 0);
                    let heard = heard.lock().unwrap().clone();
                    (answers, heard)
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_call_that_names_codex_is_refused_for_an_older_owner_and_never_sent() {
                    for protocol in [ACCOUNTS_SINCE - 1, AGENT_PROVIDERS_SINCE - 1] {
                        let (answers, heard) =
                            sent(protocol, &[(true, START), (false, SIGN_IN)]).await;
                        for answer in answers {
                            assert_eq!(
                                answer,
                                (
                                    503,
                                    serde_json::json!({
                                        "error": "vps runs an older Foundry, which cannot run Codex. Update it first."
                                    })
                                ),
                                "protocol {protocol}"
                            );
                        }
                        assert_eq!(heard, Vec::<serde_json::Value>::new(), "{protocol}");
                    }
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_call_that_names_codex_is_sent_to_an_owner_at_the_constant() {
                    let (answers, heard) =
                        sent(AGENT_PROVIDERS_SINCE, &[(true, START), (false, SIGN_IN)]).await;
                    assert!(answers.iter().all(|(status, _)| *status == 202));
                    assert_eq!(
                        heard,
                        [START, SIGN_IN]
                            .map(|body| serde_json::from_str::<serde_json::Value>(body).unwrap())
                    );
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_start_that_names_claude_or_no_provider_reaches_an_older_owner_without_it()
                 {
                    let calls = [
                        (true, r#"{"prompt":"go","provider":"claude"}"#),
                        (true, r#"{"prompt":"go","provider":null}"#),
                    ];
                    for protocol in [ACCOUNTS_SINCE - 1, AGENT_PROVIDERS_SINCE - 1] {
                        let (answers, heard) = sent(protocol, &calls).await;
                        assert!(
                            answers.iter().all(|(status, _)| *status == 202),
                            "protocol {protocol}: {answers:?}"
                        );
                        let bare = serde_json::json!({ "prompt": "go" });
                        assert_eq!(heard, [bare.clone(), bare], "protocol {protocol}");
                    }
                    let (_, heard) = sent(AGENT_PROVIDERS_SINCE, &calls).await;
                    assert_eq!(
                        heard,
                        calls.map(|(_, body)| {
                            serde_json::from_str::<serde_json::Value>(body).unwrap()
                        })
                    );
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_call_that_names_no_codex_is_sent_to_an_older_owner() {
                    let calls = [
                        (true, r#"{"prompt":"codex","effort":"high"}"#),
                        (false, r#"{"provider":"claude"}"#),
                    ];
                    let (answers, heard) = sent(AGENT_PROVIDERS_SINCE - 1, &calls).await;
                    assert!(answers.iter().all(|(status, _)| *status == 202));
                    assert_eq!(heard.len(), 2);
                }
            }

            mod cli_update {
                use foundry_proto::messages::CLI_UPDATE_SINCE;

                use super::*;

                async fn update_at(protocol: u16) -> ((u16, serde_json::Value), usize) {
                    let (calling, owner, heard) = pair_speaking(protocol).await;
                    let path = format!("/api/machines/{owner}/cli-update");
                    let answer = start_on(&calling, &path, r#"{"provider":"codex"}"#).await;
                    assert_eq!(calling.ran.load(Ordering::SeqCst), 0);
                    let heard = heard.lock().unwrap().len();
                    (answer, heard)
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn is_503_for_an_older_machine_and_never_sent() {
                    let ((status, body), heard) = update_at(CLI_UPDATE_SINCE - 1).await;
                    assert_eq!((status, heard), (503, 0), "{body}");
                    let error = body["error"].as_str().unwrap();
                    assert!(error.contains("vps runs an older Foundry"), "{error}");
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn is_sent_to_a_machine_at_the_constant() {
                    let (_, heard) = update_at(CLI_UPDATE_SINCE).await;
                    assert_eq!(heard, 1);
                }
            }

            mod grok_accounts {
                use foundry_proto::messages::{ANTIGRAVITY_SINCE, GROK_SINCE};

                use super::*;

                async fn remove_at(protocol: u16) -> ((u16, serde_json::Value), usize) {
                    let (calling, owner, heard) = pair_speaking(protocol).await;
                    let account = uuid::Uuid::new_v4();
                    let path = format!("/api/machines/{owner}/accounts/{account}/remove");
                    let answer = start_on(&calling, &path, "").await;
                    assert_eq!(calling.ran.load(Ordering::SeqCst), 0);
                    let heard = heard.lock().unwrap().len();
                    (answer, heard)
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_remove_is_refused_for_an_older_owner_and_never_sent() {
                    for protocol in [ACCOUNTS_SINCE - 1, ANTIGRAVITY_SINCE, GROK_SINCE - 1] {
                        let sentence =
                            "vps runs an older Foundry, which cannot run Grok. Update it first.";
                        assert_eq!(
                            remove_at(protocol).await,
                            ((503, serde_json::json!({ "error": sentence })), 0),
                            "protocol {protocol}"
                        );
                    }
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_remove_is_sent_to_an_owner_at_the_constant() {
                    let ((status, _), heard) = remove_at(GROK_SINCE).await;
                    assert_eq!((status, heard), (202, 1));
                }
            }

            mod grok {
                use foundry_proto::messages::{ANTIGRAVITY_SINCE, GROK_SINCE};
                use foundry_proto::record::{AnyRecord, Session};
                use serde_json::{Value, json};

                use super::agent_providers::sent;
                use super::*;

                const START: &str = r#"{"model":"m","prompt":"go","provider":"grok"}"#;
                const SIGN_IN: &str = r#"{"provider":"grok","label":"work"}"#;

                fn older(name: &str) -> (u16, Value) {
                    let sentence = format!(
                        "vps runs an older Foundry, which cannot run {name}. Update it first."
                    );
                    (503, json!({ "error": sentence }))
                }

                async fn session_calls(
                    protocol: u16,
                    provider: Provider,
                    action: &str,
                ) -> ((u16, Value), usize) {
                    session_calls_on(protocol, provider, None, action).await
                }

                pub(super) async fn session_calls_on(
                    protocol: u16,
                    provider: Provider,
                    account: Option<foundry_proto::record::SessionAccount>,
                    action: &str,
                ) -> ((u16, Value), usize) {
                    let (calling, owner, heard) = pair_speaking(protocol).await;
                    let id = SessionId::random();
                    let record = AnyRecord::Session(foundry_proto::record::Record {
                        owner,
                        version: 1,
                        deleted: false,
                        body: Session {
                            id,
                            workspace: WorkspaceId::random(),
                            terminal: TerminalId::random(),
                            model: "m".into(),
                            state: SessionState::Finished,
                            conversation: Some("conv-a".into()),
                            provider,
                            account,
                            ..Session::fixture()
                        },
                    });
                    calling.store.lock().unwrap().apply(&record, owner).unwrap();
                    let path = format!("/api/sessions/{id}/{action}");
                    let answer = start_on(&calling, &path, "").await;
                    assert_eq!(calling.ran.load(Ordering::SeqCst), 0);
                    let heard = heard.lock().unwrap().len();
                    (answer, heard)
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_start_and_a_sign_in_are_refused_for_an_older_owner_and_never_sent() {
                    for protocol in [ACCOUNTS_SINCE - 1, ANTIGRAVITY_SINCE, GROK_SINCE - 1] {
                        let (answers, heard) =
                            sent(protocol, &[(true, START), (false, SIGN_IN)]).await;
                        assert_eq!(
                            answers,
                            [older("Grok"), older("Grok")],
                            "protocol {protocol}"
                        );
                        assert_eq!(heard, Vec::<Value>::new(), "protocol {protocol}");
                    }
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_start_and_a_sign_in_are_sent_to_an_owner_at_the_constant() {
                    let (answers, heard) =
                        sent(GROK_SINCE, &[(true, START), (false, SIGN_IN)]).await;
                    assert!(answers.iter().all(|(status, _)| *status == 202));
                    assert_eq!(
                        heard,
                        [START, SIGN_IN].map(|body| serde_json::from_str::<Value>(body).unwrap())
                    );
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_resume_is_refused_for_an_older_owner_and_never_sent() {
                    for protocol in [ANTIGRAVITY_SINCE, GROK_SINCE - 1] {
                        assert_eq!(
                            session_calls(protocol, Provider::Grok, "unsettle").await,
                            (older("Grok"), 0),
                            "protocol {protocol}"
                        );
                    }
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_resume_is_sent_to_an_owner_at_the_constant() {
                    let ((status, _), heard) =
                        session_calls(GROK_SINCE, Provider::Grok, "unsettle").await;
                    assert_eq!((status, heard), (202, 1));
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn only_a_resume_of_a_grok_session_is_held_back() {
                    for (provider, action) in [
                        (Provider::Claude, "unsettle"),
                        (Provider::Codex, "unsettle"),
                        (Provider::Grok, "stop"),
                    ] {
                        let ((status, _), heard) =
                            session_calls(GROK_SINCE - 1, provider, action).await;
                        assert_eq!((status, heard), (202, 1), "{provider:?} {action}");
                    }
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn codex_and_antigravity_keep_their_own_sentence_and_protocol() {
                    let calls = [
                        (true, r#"{"prompt":"go","provider":"codex"}"#),
                        (true, r#"{"prompt":"go","provider":"antigravity"}"#),
                    ];
                    let (answers, heard) = sent(GROK_SINCE - 1, &calls).await;
                    assert!(
                        answers.iter().all(|(status, _)| *status == 202),
                        "{answers:?}"
                    );
                    assert_eq!(heard.len(), 2);

                    let (answers, heard) = sent(ACCOUNTS_SINCE - 1, &calls).await;
                    assert_eq!(answers, [older("Codex"), older("Antigravity")]);
                    assert_eq!(heard, Vec::<Value>::new());
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_call_that_only_mentions_it_is_sent_to_an_older_owner() {
                    let calls = [
                        (true, r#"{"prompt":"grok","model":"grok"}"#),
                        (false, r#"{"provider":"claude"}"#),
                    ];
                    let (answers, heard) = sent(GROK_SINCE - 1, &calls).await;
                    assert!(answers.iter().all(|(status, _)| *status == 202));
                    assert_eq!(heard.len(), 2);
                }
            }

            mod antigravity_accounts {
                use foundry_proto::factory::IdentityKey;
                use foundry_proto::messages::{ANTIGRAVITY_ACCOUNTS_SINCE, ANTIGRAVITY_SINCE};
                use foundry_proto::record::SessionAccount;
                use serde_json::{Value, json};

                use super::agent_providers::sent;
                use super::grok::session_calls_on;
                use super::*;

                const LABELLED: &str = r#"{"provider":"antigravity","label":"Work"}"#;
                const BARE: &str = r#"{"provider":"antigravity"}"#;
                const NO_LABEL: &str = r#"{"label":null,"provider":"antigravity"}"#;

                const START: &str =
                    r#"{"account":"antigravity/one","model":"m","provider":"antigravity"}"#;
                const BARE_START: &str = r#"{"model":"m","provider":"antigravity"}"#;
                const NO_ACCOUNT: &str = r#"{"account":null,"model":"m","provider":"antigravity"}"#;

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_start_on_an_account_is_refused_for_an_older_owner_and_never_sent() {
                    for protocol in [ANTIGRAVITY_SINCE, ANTIGRAVITY_ACCOUNTS_SINCE - 1] {
                        let (answers, heard) = sent(protocol, &[(true, START)]).await;
                        assert_eq!(answers, [refused("has one Antigravity login")]);
                        assert_eq!(heard, Vec::<Value>::new(), "{protocol}");
                    }
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_start_on_an_account_goes_whole_to_an_owner_at_the_constant() {
                    let (_, heard) = sent(ANTIGRAVITY_ACCOUNTS_SINCE, &[(true, START)]).await;
                    assert_eq!(heard, [read(START)]);
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_start_on_the_machines_login_still_goes_to_an_older_owner() {
                    let calls = [(true, BARE_START), (true, NO_ACCOUNT)];
                    let (_, heard) = sent(ANTIGRAVITY_ACCOUNTS_SINCE - 1, &calls).await;
                    assert_eq!(heard, [read(BARE_START), read(NO_ACCOUNT)]);
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_resume_is_refused_for_an_older_owner_only_when_it_is_on_an_account() {
                    let account = || {
                        Some(SessionAccount {
                            identity: IdentityKey::new("antigravity", "one"),
                            directory: "/data/accounts/one".into(),
                            past_gateway: false,
                        })
                    };
                    let old = ANTIGRAVITY_ACCOUNTS_SINCE - 1;
                    let unsettle = |protocol, provider, account| {
                        session_calls_on(protocol, provider, account, "unsettle")
                    };
                    assert_eq!(
                        unsettle(old, Provider::Antigravity, account()).await,
                        (refused("has one Antigravity login"), 0)
                    );
                    for (protocol, provider, account) in [
                        (old, Provider::Antigravity, None),
                        (old, Provider::Claude, account()),
                        (ANTIGRAVITY_ACCOUNTS_SINCE, Provider::Antigravity, account()),
                    ] {
                        let (_, heard) = unsettle(protocol, provider, account).await;
                        assert_eq!(heard, 1, "{protocol} {provider:?}");
                    }
                }

                fn read(body: &str) -> Value {
                    serde_json::from_str(body).unwrap()
                }

                fn refused(why: &str) -> (u16, Value) {
                    let sentence =
                        format!("vps runs an older Foundry, which {why}. Update it first.");
                    (503, json!({ "error": sentence }))
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_labelled_sign_in_is_refused_for_an_older_owner_and_never_sent() {
                    for protocol in [ANTIGRAVITY_SINCE, ANTIGRAVITY_ACCOUNTS_SINCE - 1] {
                        let (answers, heard) = sent(protocol, &[(false, LABELLED)]).await;
                        assert_eq!(
                            answers,
                            [refused("has one Antigravity login")],
                            "{protocol}"
                        );
                        assert_eq!(heard, Vec::<Value>::new(), "{protocol}");
                    }
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn the_machines_own_sign_in_still_goes_to_an_older_owner() {
                    for protocol in [ANTIGRAVITY_SINCE, ANTIGRAVITY_ACCOUNTS_SINCE - 1] {
                        let calls = [(false, BARE), (false, NO_LABEL)];
                        let (answers, heard) = sent(protocol, &calls).await;
                        assert!(answers.iter().all(|(status, _)| *status == 202));
                        assert_eq!(heard, [read(BARE), read(NO_LABEL)], "{protocol}");
                    }
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_labelled_sign_in_goes_with_its_label_to_an_owner_at_the_constant() {
                    let (answers, heard) =
                        sent(ANTIGRAVITY_ACCOUNTS_SINCE, &[(false, LABELLED)]).await;
                    assert_eq!(answers[0].0, 202);
                    assert_eq!(heard, [read(LABELLED)]);
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn an_owner_without_antigravity_still_says_it_cannot_run_it() {
                    let (answers, heard) = sent(ANTIGRAVITY_SINCE - 1, &[(false, LABELLED)]).await;
                    assert_eq!(answers, [refused("cannot run Antigravity")]);
                    assert_eq!(heard, Vec::<Value>::new());
                }
            }

            mod antigravity {
                use foundry_proto::messages::{AGENT_PROVIDERS_SINCE, ANTIGRAVITY_SINCE};
                use serde_json::{Value, json};

                use super::agent_providers::sent;
                use super::*;

                const START: &str = r#"{"model":"m","prompt":"go","provider":"antigravity"}"#;
                const SIGN_IN: &str = r#"{"provider":"antigravity"}"#;
                const CODEX_START: &str = r#"{"model":"m","prompt":"go","provider":"codex"}"#;
                const CODEX_SIGN_IN: &str = r#"{"provider":"codex","label":"work"}"#;

                fn older(name: &str) -> (u16, Value) {
                    let sentence = format!(
                        "vps runs an older Foundry, which cannot run {name}. Update it first."
                    );
                    (503, json!({ "error": sentence }))
                }

                fn read(bodies: [&str; 2]) -> [Value; 2] {
                    bodies.map(|body| serde_json::from_str(body).unwrap())
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_call_that_names_it_is_refused_for_an_older_owner_and_never_sent() {
                    for protocol in [
                        ACCOUNTS_SINCE - 1,
                        AGENT_PROVIDERS_SINCE - 1,
                        AGENT_PROVIDERS_SINCE,
                        ANTIGRAVITY_SINCE - 1,
                    ] {
                        let (answers, heard) =
                            sent(protocol, &[(true, START), (false, SIGN_IN)]).await;
                        assert_eq!(
                            answers,
                            [older("Antigravity"), older("Antigravity")],
                            "protocol {protocol}"
                        );
                        assert_eq!(heard, Vec::<Value>::new(), "protocol {protocol}");
                    }
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_call_that_names_it_is_sent_to_an_owner_at_the_constant() {
                    let (answers, heard) =
                        sent(ANTIGRAVITY_SINCE, &[(true, START), (false, SIGN_IN)]).await;
                    assert!(answers.iter().all(|(status, _)| *status == 202));
                    assert_eq!(heard, read([START, SIGN_IN]));
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn codex_keeps_its_own_sentence_and_its_own_protocol() {
                    let calls = [(true, CODEX_START), (false, CODEX_SIGN_IN)];
                    let (answers, heard) = sent(ANTIGRAVITY_SINCE - 1, &calls).await;
                    assert!(
                        answers.iter().all(|(status, _)| *status == 202),
                        "{answers:?}"
                    );
                    assert_eq!(heard, read([CODEX_START, CODEX_SIGN_IN]));

                    let (answers, heard) = sent(AGENT_PROVIDERS_SINCE - 1, &calls).await;
                    assert_eq!(answers, [older("Codex"), older("Codex")]);
                    assert_eq!(heard, Vec::<Value>::new());
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_call_that_only_mentions_it_is_sent_to_an_older_owner() {
                    let calls = [
                        (true, r#"{"prompt":"antigravity","effort":"high"}"#),
                        (false, r#"{"provider":"claude"}"#),
                    ];
                    let (answers, heard) = sent(ANTIGRAVITY_SINCE - 1, &calls).await;
                    assert!(answers.iter().all(|(status, _)| *status == 202));
                    assert_eq!(heard.len(), 2);
                }
            }

            mod machine_storage {
                use foundry_proto::messages::STORAGE_SINCE;

                use super::*;
                use crate::store::cleanups::Cleaned;

                fn calls(owner: MachineId) -> [String; 2] {
                    ["storage", "cleanups"].map(|call| format!("/api/machines/{owner}/{call}"))
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn both_calls_are_answered_by_the_machine_they_name() {
                    let (calling, owner, owning) = pair(true).await;
                    let owning = owning.unwrap();
                    let rows: Vec<i64> = {
                        let mut store = owning.store.lock().unwrap();
                        store
                            .keep_measurement(&crate::store::Measurement {
                                at: 1_700_000_000,
                                size: 1_000,
                                free: 400,
                                worktrees: 100,
                                build_files: 200,
                                clones: 50,
                                foundry: 25,
                                other: None,
                                unread: 0,
                                workspaces: Vec::new(),
                                unclaimed: Vec::new(),
                                outside: Vec::new(),
                            })
                            .unwrap();
                        (0..2)
                            .map(|at| {
                                let id = store
                                    .start_cleanup(
                                        WorkspaceId::random(),
                                        at,
                                        &Cleaned {
                                            project: None,
                                            workspace: None,
                                            name: None,
                                            kind: "worktree",
                                            reason: "by_hand",
                                        },
                                    )
                                    .unwrap();
                                store.finish_cleanup(id, at).unwrap();
                                id
                            })
                            .collect()
                    };
                    let [storage, cleanups] = calls(owner);

                    let (status, answer) = post_to(&calling, &storage).await;
                    assert_eq!(status, 200, "{answer}");
                    assert_eq!(answer["measured"]["at"], 1_700_000_000);

                    let (status, answer) = post_to(&calling, &cleanups).await;
                    assert_eq!(status, 200, "{answer}");
                    assert_eq!(answer["rows"].as_array().unwrap().len(), 2, "{answer}");

                    let before = format!("{{\"before\":{}}}", rows[1]);
                    let (status, answer) = post_body(&calling, &cleanups, &before).await;
                    assert_eq!(status, 200, "{answer}");
                    assert_eq!(answer["rows"].as_array().unwrap().len(), 1, "{answer}");
                    assert_eq!(answer["rows"][0]["id"], rows[0]);
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn an_offline_owner_is_503_naming_the_cause() {
                    let (calling, owner, _) = pair(false).await;
                    for path in calls(owner) {
                        let (status, answer) = post_to(&calling, &path).await;
                        assert_eq!(status, 503, "{path}: {answer}");
                        assert_eq!(answer["error"], "vps is offline", "{path}");
                    }
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn an_owner_below_storage_since_is_503_naming_the_cause_and_is_never_asked() {
                    let (calling, owner, heard) = pair_speaking(STORAGE_SINCE - 1).await;
                    for path in calls(owner) {
                        let (status, answer) = post_to(&calling, &path).await;
                        assert_eq!(status, 503, "{path}: {answer}");
                        let error = answer["error"].as_str().unwrap();
                        assert!(error.starts_with("vps runs an older Foundry"), "{error}");
                    }
                    assert!(heard.lock().unwrap().is_empty(), "an older owner was asked");
                }
            }

            mod schedule_effort {
                use foundry_proto::ids::WorkspaceId;
                use foundry_proto::messages::PROTOCOL;

                use super::*;

                async fn heard_from_a_placed_start(protocol: u16) -> Vec<serde_json::Value> {
                    heard_from_a_start_placed_with(
                        protocol,
                        crate::placement::Scheduling::default(),
                    )
                    .await
                }

                async fn heard_from_a_start_placed_with(
                    protocol: u16,
                    scheduling: crate::placement::Scheduling,
                ) -> Vec<serde_json::Value> {
                    let (calling, owner, heard) = pair_speaking(protocol).await;
                    let _ = tokio::time::timeout(
                        WAIT,
                        crate::api::actions::start_on(
                            &calling.api,
                            owner,
                            WorkspaceId::random(),
                            "sonnet",
                            Some("go"),
                            Some("high"),
                            scheduling,
                        ),
                    )
                    .await
                    .expect("answered in time");
                    assert_eq!(calling.ran.load(Ordering::SeqCst), 0);
                    heard.lock().unwrap().clone()
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_placed_start_on_a_peer_below_accounts_since_sends_no_effort() {
                    assert_eq!(
                        heard_from_a_placed_start(ACCOUNTS_SINCE - 1).await,
                        vec![serde_json::json!({ "model": "sonnet", "prompt": "go" })]
                    );
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_placed_scheduled_start_carries_its_origin_limit_and_action_to_the_peer()
                {
                    let schedule = foundry_proto::ids::ScheduleId(uuid::Uuid::from_u128(7));
                    let slot = foundry_proto::units::EpochMs(1_766_400_000_000);
                    let scheduling = crate::placement::Scheduling {
                        origin: Some(foundry_proto::record::Origin::Scheduled { schedule, slot }),
                        limit_minutes: Some(45),
                        on_limit: Some(foundry_proto::settings::OnLimit::Stop),
                    };
                    assert_eq!(
                        heard_from_a_start_placed_with(PROTOCOL, scheduling).await,
                        vec![serde_json::json!({
                            "model": "sonnet",
                            "prompt": "go",
                            "effort": "high",
                            "origin": { "kind": "scheduled", "schedule": schedule, "slot": slot },
                            "limit_minutes": 45,
                            "on_limit": "stop",
                        })]
                    );
                }

                #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
                async fn a_placed_start_on_a_peer_that_speaks_this_protocol_sends_its_effort() {
                    assert_eq!(
                        heard_from_a_placed_start(PROTOCOL).await,
                        vec![
                            serde_json::json!({ "model": "sonnet", "prompt": "go", "effort": "high" })
                        ]
                    );
                }
            }
        }

        mod manual_workspace_by_id {
            use super::*;

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn another_workspaces_row_this_build_cannot_read_still_carries_the_call() {
                let (calling, owner, owning) = pair(true).await;
                let owning = owning.unwrap();
                let workspace = manual(owner);
                let other = manual(owner);
                let id = workspace.workspace;
                hold(&calling, owner, 1, FactoryBody::ManualWorkspace(workspace));
                hold(
                    &calling,
                    owner,
                    2,
                    FactoryBody::ManualWorkspace(other.clone()),
                );
                let conn =
                    rusqlite::Connection::open(calling._dir.path().join("foundry.db")).unwrap();
                conn.execute(
                    "UPDATE factory_records SET record = '{}' \
                     WHERE kind = 'host_workspace' AND id = ?1",
                    [format!("{}/{owner}", other.workspace)],
                )
                .unwrap();
                let (status, body) =
                    post_to(&calling, &format!("/api/workspaces/{id}/archive")).await;
                assert_eq!(status, 202, "{body}");
                assert_eq!(body["ran_on"], owner.to_string());
                assert_eq!(owning.ran.load(Ordering::SeqCst), 1);
                assert_eq!(calling.ran.load(Ordering::SeqCst), 0);
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn a_manual_workspace_row_this_build_cannot_read_is_warned_of_as_carrys() {
                let logged = crate::test_log::Logged::everywhere();
                let (calling, owner, _) = pair(false).await;
                let workspace = manual(owner);
                let id = workspace.workspace;
                hold(&calling, owner, 1, FactoryBody::ManualWorkspace(workspace));
                let conn =
                    rusqlite::Connection::open(calling._dir.path().join("foundry.db")).unwrap();
                conn.execute("UPDATE factory_records SET record = '{}'", [])
                    .unwrap();
                let (status, body) =
                    post_to(&calling, &format!("/api/workspaces/{id}/archive")).await;
                assert_eq!(status, 202, "{body}");
                assert_eq!(body["ran_on"], calling.me.to_string());
                let warnings = logged.warnings();
                assert!(
                    warnings.iter().any(|warning| warning
                        .contains("carry: a relay record this build cannot read is left out")),
                    "{warnings:?}"
                );
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_call_for_this_machines_own_relay_session_or_workspace_runs_here() {
            let (calling, _, owning) = pair(true).await;
            let owning = owning.unwrap();
            let me = calling.me;
            let session = relay_session(me);
            let workspace = manual(me);
            let (session_id, workspace_id) = (session.session, workspace.workspace);
            hold(&calling, me, 1, FactoryBody::HostSession(session));
            hold(&calling, me, 2, FactoryBody::ManualWorkspace(workspace));
            for path in [
                format!("/api/sessions/{session_id}/stop"),
                format!("/api/workspaces/{workspace_id}/archive"),
            ] {
                let (status, body) = post_to(&calling, &path).await;
                assert_eq!(status, 202, "{path}: {body}");
                assert_eq!(body["ran_on"], me.to_string(), "{path}");
            }
            assert_eq!(owning.ran.load(Ordering::SeqCst), 0);
        }

        mod keyboard {
            use super::*;

            #[test]
            fn take_over_and_hand_back_are_carried_session_routes() {
                let id = uuid::Uuid::new_v4();
                for action in ["take-over", "hand-back"] {
                    let path = format!("/api/sessions/{id}/{action}");
                    assert!(matches!(target(&path), Some(Target::Session(s)) if s.0 == id));
                    assert!(carries(&path), "{path}");
                    assert!(
                        target(&format!("/api/sessions/not-an-id/{action}")).is_none(),
                        "{action}"
                    );
                }
            }

            #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn take_over_and_hand_back_are_carried_to_the_owner_the_record_names() {
                let (calling, owner, owning) = pair(true).await;
                let owning = owning.unwrap();
                let session = relay_session(owner);
                let id = session.session;
                hold(&calling, owner, 1, FactoryBody::HostSession(session));
                for action in ["take-over", "hand-back"] {
                    let (status, body) =
                        post_to(&calling, &format!("/api/sessions/{id}/{action}")).await;
                    assert_eq!(status, 202, "{action}: {body}");
                    assert_eq!(body["ran_on"], owner.to_string(), "{action}");
                    assert_eq!(body["id"], id.to_string(), "{action}");
                }
                assert_eq!(owning.ran.load(Ordering::SeqCst), 2);
                assert_eq!(calling.ran.load(Ordering::SeqCst), 0);
            }
        }
    }

    mod arbiter {
        use super::super::*;

        #[test]
        fn the_arbiter_routes_are_mounted_and_read_as_their_workers() {
            assert!(WORKER_ROUTES.contains(&"/api/workspaces/{id}/factory/arbiter"));
            assert!(WORKER_ROUTES.contains(&"/api/workspaces/{id}/factory/arbiter/state"));
            assert_eq!(WORKER_ROUTES.len(), 23);
            let id = uuid::Uuid::new_v4();
            assert_eq!(
                worker(&format!("/api/workspaces/{id}/factory/arbiter")),
                Some(Worker::Arbiter(WorkspaceId(id)))
            );
            assert_eq!(
                worker(&format!("/api/workspaces/{id}/factory/arbiter/state")),
                Some(Worker::ArbiterState(WorkspaceId(id)))
            );
        }

        #[test]
        fn an_arbiter_path_with_a_bad_id_or_more_parts_is_no_route() {
            let id = uuid::Uuid::new_v4();
            for path in [
                "/api/workspaces/not-an-id/factory/arbiter".to_owned(),
                "/api/workspaces/not-an-id/factory/arbiter/state".to_owned(),
                format!("/api/workspaces/{id}/factory/arbiter/state/more"),
                format!("/api/workspaces/{id}/factory/arbiter/more"),
                format!("/api/workspaces/{id}/factory/arbiter?token=x"),
            ] {
                assert!(!carries(&path), "{path}");
            }
        }
    }

    mod council {
        use super::super::*;

        #[test]
        fn the_council_routes_are_mounted_and_read_as_their_workers() {
            for route in [
                "/api/workspaces/{id}/factory/council",
                "/api/workspaces/{id}/factory/council/state",
                "/api/workspaces/{id}/factory/council/stop",
            ] {
                assert!(WORKER_ROUTES.contains(&route), "{route}");
            }
            assert_eq!(WORKER_ROUTES.len(), 23);
            let id = uuid::Uuid::new_v4();
            assert!(carries(&format!("/api/workspaces/{id}/factory/council")));
            assert_eq!(
                worker(&format!("/api/workspaces/{id}/factory/council/stop")),
                Some(Worker::CouncilStop(WorkspaceId(id)))
            );
        }

        #[test]
        fn a_council_path_with_a_bad_id_or_more_parts_is_no_route() {
            let id = uuid::Uuid::new_v4();
            for path in [
                "/api/workspaces/not-an-id/factory/council".to_owned(),
                "/api/workspaces/not-an-id/factory/council/state".to_owned(),
                "/api/workspaces/not-an-id/factory/council/stop".to_owned(),
                format!("/api/workspaces/{id}/factory/council/state/more"),
                format!("/api/workspaces/{id}/factory/council/stop/more"),
                format!("/api/workspaces/{id}/factory/council/more"),
                format!("/api/workspaces/{id}/factory/council?token=x"),
            ] {
                assert!(!carries(&path), "{path}");
            }
        }
    }

    mod director_thread_calls {
        use super::super::*;

        #[test]
        fn the_director_thread_routes_are_mounted_and_read_as_their_workers() {
            let machine = MachineId::random();
            for (call, wanted) in [
                ("start", Worker::ThreadStart(machine)),
                ("send", Worker::ThreadSend(machine)),
                ("read", Worker::ThreadRead(machine)),
                ("end", Worker::ThreadEnd(machine)),
            ] {
                let route = format!("/api/machines/{{id}}/director-thread/{call}");
                assert!(WORKER_ROUTES.contains(&route.as_str()), "{route}");
                let path = route.replace("{id}", &machine.to_string());
                assert_eq!(worker(&path), Some(wanted));
                assert!(!carries(&format!("{path}/more")), "{path}");
                assert!(!carries(&format!("{path}?x=1")), "{path}");
            }
            assert!(!carries("/api/machines/not-an-id/director-thread/start"));
            assert!(!carries(&format!(
                "/api/machines/{machine}/director-thread/other"
            )));
        }

        #[tokio::test]
        async fn a_director_thread_call_is_answered_by_the_machine_its_path_names() {
            let dir = tempfile::tempdir().unwrap();
            let api = crate::api::factory::review_session::api(dir.path());
            let me = api.peers.me();
            let there = MachineId::random();
            let body = Bytes::from_static(b"{}");
            for on in [me, there] {
                for worker in [
                    Worker::ThreadStart(on),
                    Worker::ThreadSend(on),
                    Worker::ThreadRead(on),
                    Worker::ThreadEnd(on),
                ] {
                    let owner = worker_owner(&api, worker, &body).await.unwrap();
                    match owner {
                        Owner::Here => assert_eq!(on, me),
                        Owner::There(machine) => assert_eq!((machine, on), (there, there)),
                        Owner::Unknown => panic!("{worker:?} has no owner"),
                    }
                }
            }
        }
    }

    mod ruling_stop {
        use super::super::*;

        #[test]
        fn the_arbiter_stop_route_is_mounted_and_read_as_its_worker() {
            assert!(WORKER_ROUTES.contains(&"/api/workspaces/{id}/factory/arbiter/stop"));
            let id = uuid::Uuid::new_v4();
            assert_eq!(
                worker(&format!("/api/workspaces/{id}/factory/arbiter/stop")),
                Some(Worker::ArbiterStop(WorkspaceId(id)))
            );
            assert!(carries(&format!(
                "/api/workspaces/{id}/factory/arbiter/stop"
            )));
        }

        #[test]
        fn an_arbiter_stop_path_with_a_bad_id_or_more_parts_is_no_route() {
            let id = uuid::Uuid::new_v4();
            for path in [
                "/api/workspaces/not-an-id/factory/arbiter/stop".to_owned(),
                format!("/api/workspaces/{id}/factory/arbiter/stop/more"),
                format!("/api/workspaces/{id}/factory/arbiter/stop?token=x"),
            ] {
                assert!(!carries(&path), "{path}");
            }
        }
    }

    mod director {
        use super::super::*;

        #[test]
        fn the_director_routes_are_mounted_and_read_as_their_workers() {
            assert!(WORKER_ROUTES.contains(&"/api/workspaces/{id}/factory/director"));
            assert!(WORKER_ROUTES.contains(&"/api/workspaces/{id}/factory/director/state"));
            assert_eq!(WORKER_ROUTES.len(), 23);
            let id = uuid::Uuid::new_v4();
            assert_eq!(
                worker(&format!("/api/workspaces/{id}/factory/director")),
                Some(Worker::Director(WorkspaceId(id)))
            );
            assert_eq!(
                worker(&format!("/api/workspaces/{id}/factory/director/state")),
                Some(Worker::DirectorState(WorkspaceId(id)))
            );
        }

        #[test]
        fn a_director_path_with_a_bad_id_or_more_parts_is_no_route() {
            let id = uuid::Uuid::new_v4();
            for path in [
                "/api/workspaces/not-an-id/factory/director".to_owned(),
                "/api/workspaces/not-an-id/factory/director/state".to_owned(),
                format!("/api/workspaces/{id}/factory/director/state/more"),
                format!("/api/workspaces/{id}/factory/director/more"),
                format!("/api/workspaces/{id}/factory/director?token=x"),
            ] {
                assert!(!carries(&path), "{path}");
            }
        }
    }

    mod release_manager {
        use super::super::*;

        #[test]
        fn each_release_manager_route_is_read_as_its_own_worker_and_carried_only_by_the_factory() {
            let id = uuid::Uuid::new_v4();
            let read = RELEASE_MANAGER_ROUTES.map(|route| {
                let path = route.replace("{id}", &id.to_string());
                assert!(carries(&path), "{path} is taken from a peer");
                assert!(!WORKER_ROUTES.contains(&route), "{route} is mounted twice");
                worker(&path)
            });
            let w = WorkspaceId(id);
            assert_eq!(
                read,
                [
                    Some(Worker::ReleaseManager(w)),
                    Some(Worker::ReleaseManagerState(w)),
                    Some(Worker::ReleaseManagerStop(w)),
                ]
            );
        }

        #[test]
        fn a_release_manager_path_with_a_bad_id_or_more_parts_is_no_route() {
            let id = uuid::Uuid::new_v4();
            for path in [
                "/api/workspaces/not-an-id/factory/release-manager".to_owned(),
                format!("/api/workspaces/{id}/factory/release-manager/more"),
                format!("/api/workspaces/{id}/factory/release-manager/state/more"),
                format!("/api/workspaces/{id}/factory/release-manager/stop/more"),
            ] {
                assert!(!carries(&path), "{path}");
            }
        }
    }

    mod council_question {
        use super::super::*;

        #[tokio::test]
        async fn the_machine_a_question_s_path_names_answers_each_of_its_calls() {
            let dir = tempfile::tempdir().unwrap();
            let api = crate::api::factory::review_session::api(dir.path());
            let there = MachineId::random();
            let calls = [
                Worker::QuestionStart(there),
                Worker::QuestionRead(there),
                Worker::QuestionStop(there),
            ];
            for (route, call) in QUESTION_ROUTES.iter().zip(calls) {
                let path = route.replace("{id}", &there.to_string());
                assert!(carries(&path), "{path}");
                assert!(!carries(&format!("{path}/more")));
                assert_eq!(worker(&path), Some(call));
                let body = Bytes::from_static(b"{}");
                let owner = worker_owner(&api, call, &body);
                assert!(matches!(owner.await.unwrap(), Owner::There(machine) if machine == there));
            }
            assert!(!carries(&QUESTION_ROUTES[0].replace("{id}", "not-an-id")));
        }
    }

    mod director_sight {
        use super::super::*;

        #[tokio::test]
        async fn the_last_messages_call_is_its_own_worker_and_the_machine_its_path_names_answers() {
            let dir = tempfile::tempdir().unwrap();
            let api = crate::api::factory::review_session::api(dir.path());
            let there = MachineId::random();
            let path = LAST_MESSAGES_ROUTE.replace("{id}", &there.to_string());
            assert!(carries(&path), "{path}");
            assert!(!carries(&format!("{path}/more")));
            assert!(!WORKER_ROUTES.contains(&LAST_MESSAGES_ROUTE));
            assert_eq!(worker(&path), Some(Worker::ThreadLastMessages(there)));
            let body = Bytes::from_static(b"{}");
            let owner = worker_owner(&api, Worker::ThreadLastMessages(there), &body);
            assert!(matches!(owner.await.unwrap(), Owner::There(machine) if machine == there));
        }
    }

    mod director_message {
        use super::super::*;

        #[tokio::test]
        async fn the_message_call_is_its_own_worker_and_the_machine_its_path_names_answers() {
            let dir = tempfile::tempdir().unwrap();
            let api = crate::api::factory::review_session::api(dir.path());
            let there = MachineId::random();
            let path = MESSAGE_ROUTE.replace("{id}", &there.to_string());
            assert!(carries(&path), "{path}");
            assert!(!carries(&format!("{path}/more")));
            assert!(!WORKER_ROUTES.contains(&MESSAGE_ROUTE));
            assert_eq!(worker(&path), Some(Worker::ThreadMessage(there)));
            let body = Bytes::from_static(b"{}");
            let owner = worker_owner(&api, Worker::ThreadMessage(there), &body);
            assert!(matches!(owner.await.unwrap(), Owner::There(machine) if machine == there));
        }
    }

    mod base_merge {
        use super::super::*;

        #[test]
        fn the_base_merge_route_is_read_as_its_own_worker_and_is_mounted_once() {
            let id = uuid::Uuid::new_v4();
            let path = BASE_MERGE_ROUTE.replace("{id}", &id.to_string());
            assert!(carries(&path), "{path} is taken from a peer");
            assert!(!WORKER_ROUTES.contains(&BASE_MERGE_ROUTE));
            assert_eq!(worker(&path), Some(Worker::MergeBase(WorkspaceId(id))));
        }

        #[test]
        fn a_base_merge_path_with_a_bad_id_or_more_parts_is_no_route() {
            let id = uuid::Uuid::new_v4();
            for path in [
                "/api/workspaces/not-an-id/factory/merge-base".to_owned(),
                format!("/api/workspaces/{id}/factory/merge-base/more"),
                format!("/api/workspaces/{id}/merge-base"),
            ] {
                assert!(!carries(&path), "{path}");
            }
        }
    }

    mod issue_labels_from_the_board {
        use super::*;

        #[test]
        fn a_project_issue_label_call_is_a_view_target() {
            let project = uuid::Uuid::new_v4();
            let path = format!("/api/projects/{project}/issues/12/labels");
            assert!(carries(&path), "{path}");
            assert!(matches!(target(&path), Some(Target::View)), "{path}");
            assert!(worker(&path).is_none(), "{path}");
        }

        #[test]
        fn a_key_with_a_prefix_is_an_issue_and_one_written_wrong_is_not() {
            let project = uuid::Uuid::new_v4();
            let path = |issue: &str| format!("/api/projects/{project}/issues/{issue}/labels");
            assert!(carries(&path("ISS-12")));
            assert!(matches!(target(&path("ISS-12")), Some(Target::View)));
            for issue in ["iss-12", "ISS-012", "ISS12", "-12"] {
                assert!(!carries(&path(issue)), "{issue}");
            }
        }

        #[test]
        fn a_bad_project_a_bad_issue_or_an_extra_segment_is_not() {
            let project = uuid::Uuid::new_v4();
            for path in [
                "/api/projects/not-an-id/issues/12/labels".to_owned(),
                format!("/api/projects/{project}/issues/twelve/labels"),
                format!("/api/projects/{project}/issues/12/labels/more"),
            ] {
                assert!(!carries(&path), "{path}");
            }
        }
    }
    mod director_acts {
        use super::*;

        #[test]
        fn a_state_label_call_is_a_view_target_and_a_longer_path_is_not() {
            let project = uuid::Uuid::new_v4();
            let path = format!("/api/projects/{project}/issues/12/state-label");
            assert!(carries(&path), "{path}");
            assert!(matches!(target(&path), Some(Target::View)), "{path}");
            for path in [
                format!("/api/projects/{project}/issues/twelve/state-label"),
                format!("/api/projects/{project}/issues/12/state-label/more"),
            ] {
                assert!(!carries(&path), "{path}");
            }
        }
    }

    mod director_comments {
        use super::*;

        #[test]
        fn a_directors_comment_and_close_are_view_targets_and_a_longer_path_is_not() {
            let project = uuid::Uuid::new_v4();
            for act in ["director-comment", "director-close"] {
                let path = format!("/api/projects/{project}/issues/12/{act}");
                assert!(carries(&path), "{path}");
                assert!(matches!(target(&path), Some(Target::View)), "{path}");
                let longer = format!("{path}/more");
                assert!(!carries(&longer), "{longer}");
            }
        }
    }

    mod hand_off {
        use super::*;

        #[test]
        fn a_save_of_a_proposed_learning_is_a_view_target() {
            let by = uuid::Uuid::new_v4();
            let path = format!("/api/director/summaries/42/{by}/learnings/2/save");
            assert!(carries(&path), "{path}");
            assert!(matches!(target(&path), Some(Target::View)), "{path}");
            assert!(worker(&path).is_none(), "{path}");
        }

        #[test]
        fn a_bad_count_a_bad_machine_a_bad_number_or_an_extra_segment_is_not() {
            let by = uuid::Uuid::new_v4();
            for path in [
                format!("/api/director/summaries/last/{by}/learnings/2/save"),
                "/api/director/summaries/42/not-an-id/learnings/2/save".to_owned(),
                format!("/api/director/summaries/42/{by}/learnings/two/save"),
                format!("/api/director/summaries/42/{by}/learnings/2/save/more"),
                format!("/api/director/summaries/42/{by}/learnings/2"),
            ] {
                assert!(!carries(&path), "{path}");
            }
        }
    }
}
