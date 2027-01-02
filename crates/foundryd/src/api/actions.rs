use std::sync::Arc;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use foundry_proto::factory::{IdentityKey, Provider};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::messages::SCHEDULED_CREATE_SINCE;
use foundry_proto::record::Origin;
use foundry_proto::settings::{OnLimit, Schedule};
use foundry_proto::state::TerminalState;
use futures::FutureExt;
use serde::{Deserialize, Serialize};

use crate::factory::gate::resumed_name;
use crate::factory::vims::relay::ending;
use crate::placement::{Created, Refusal, Scheduling, Started, Want};
use crate::secrets::redact;
use crate::sessions::{ANTIGRAVITY_ACCOUNTS_SHUT, Forgot, Judged, StartChoice, Unsettled};
use crate::sync::call::CallError;
use crate::workspaces::{PrHead, WorkspaceError};

use super::accounts::can_start;
use super::{
    Api, ApiError, Blockers, Body, carry, created, made_without_setup, on_store, parse_id,
    redacted, unread_body,
};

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
pub(super) struct Create {
    project: ProjectId,
    #[serde(default)]
    base: Option<String>,
    name: String,
    #[serde(default)]
    machine: Option<Pick>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    prompt: Option<String>,
    #[serde(default)]
    pr: Option<u64>,
    #[serde(default)]
    effort: Option<String>,
    #[serde(default)]
    scheduled: bool,
}

pub(super) fn conflict(message: String) -> ApiError {
    ApiError::Rejected(StatusCode::CONFLICT, message)
}

pub(super) fn unprocessable(message: String) -> ApiError {
    ApiError::Rejected(StatusCode::UNPROCESSABLE_ENTITY, message)
}

pub(super) fn unprocessable_field(message: String, field: &str) -> ApiError {
    ApiError::Refused {
        status: StatusCode::UNPROCESSABLE_ENTITY,
        message,
        field: Some(field.to_owned()),
        runs: Vec::new(),
    }
}

pub(super) async fn create_workspace(
    State(api): State<Api>,
    headers: HeaderMap,
    Body(create): Body<Create>,
) -> Result<Response, ApiError> {
    let carried = headers.contains_key(crate::sync::call::CARRIED);
    let takes_session = matches!(create.machine, Some(Pick::Choose | Pick::Vims));
    if takes_session && create.pr.is_some() {
        return Err(unprocessable_field(
            "a create that names a pull request picks this machine or a named one, not \
             \"choose\" or \"vims\""
                .to_owned(),
            "machine",
        ));
    }
    if let (Some(pr), Some(_)) = (create.pr, &create.base) {
        return Err(unprocessable_field(
            format!(
                "a create that names pull request #{pr} opens on its branch, so it names no base"
            ),
            "base",
        ));
    }
    if create.pr.is_none() && create.base.is_none() {
        return Err(unprocessable_field(
            "a create names the base its new branch starts from, unless it names a pull request"
                .to_owned(),
            "base",
        ));
    }
    if !takes_session && (create.model.is_some() || create.prompt.is_some()) {
        return Err(unprocessable(
            "only a create with \"machine\": \"choose\" or \"vims\" takes a model and a \
             prompt; the caller of any other starts its session itself"
                .to_owned(),
        ));
    }
    if !takes_session && create.effort.is_some() {
        return Err(unprocessable_field(
            "only a create with \"machine\": \"choose\" takes an effort, and a \"vims\" \
             create checks it, ignores it and says so in its warning; the caller of any other \
             starts its session itself"
                .to_owned(),
            "effort",
        ));
    }
    if create.scheduled && (takes_session || create.pr.is_some()) {
        return Err(unprocessable_field(
            "only a create on a new branch of this machine or a named one is for a scheduled \
             session"
                .to_owned(),
            "scheduled",
        ));
    }
    if create.machine == Some(Pick::Vims) {
        return vims_create(&api, create).await;
    }
    if create.machine == Some(Pick::Choose) && !carried {
        return choose(&api, create).await;
    }
    let me = api.peers.me();
    let machine = match create.machine {
        Some(Pick::Machine(machine)) => Some(machine),
        Some(Pick::Choose | Pick::Vims) | None => None,
    };
    if machine.is_some_and(|m| m != me) || (carried && machine != Some(me)) {
        return Ok(carry::misdirected(machine));
    }
    let warning = if carried {
        None
    } else {
        api.placements.warning(&api, me).await?
    };
    let (status, _, mut made) = match create.pr {
        Some(pr) => create_on_pull_request(&api, create.project, pr, &create.name).await?,
        None => {
            let base = create.base.as_deref().unwrap_or_default();
            create_here(&api, create.project, base, &create.name, create.scheduled).await?
        }
    };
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

async fn create_here(
    api: &Api,
    project: ProjectId,
    base: &str,
    name: &str,
    scheduled: bool,
) -> Result<(StatusCode, WorkspaceId, Made), ApiError> {
    made(if scheduled {
        api.workspaces.create_scheduled(project, base, name).await
    } else {
        api.workspaces.create(project, base, name).await
    })
}

async fn create_on_pull_request(
    api: &Api,
    project: ProjectId,
    pr: u64,
    name: &str,
) -> Result<(StatusCode, WorkspaceId, Made), ApiError> {
    let settings = on_store(&api.store, |store| store.settings()).await?;
    let repo = settings
        .project(project)
        .map(|p| p.repo.clone())
        .ok_or(WorkspaceError::UnknownProject(project))?;
    let Some(github) = crate::factory::github_repo(&repo) else {
        return Err(unprocessable(format!(
            "pull request #{pr} cannot be opened: this project's repository is not on GitHub"
        )));
    };
    let branch = match api.workspaces.pull_request_head(&github, pr).await {
        PrHead::Branch(branch) => branch,
        PrHead::Missing => {
            return Err(unprocessable(format!(
                "pull request #{pr} was not found in {github}"
            )));
        }
        PrHead::Fork => {
            return Err(unprocessable(format!(
                "pull request #{pr} comes from a fork, and a workspace opens only on a branch \
                 of {github}"
            )));
        }
        PrHead::Merged => return Err(ended(pr, "merged")),
        PrHead::Closed => return Err(ended(pr, "closed")),
        PrHead::Unread => {
            return Err(ApiError::Rejected(
                StatusCode::BAD_GATEWAY,
                format!("pull request #{pr} could not be read from GitHub"),
            ));
        }
    };
    match api
        .workspaces
        .create_on_pull_request(project, name, branch.clone())
        .await
    {
        Err(only_here @ WorkspaceError::CommitsOnlyHere { .. }) => Err(conflict(format!(
            "pull request #{pr} opens on branch {branch}, and {only_here}. Push them or \
                 delete the branch, then open the pull request again"
        ))),
        created => made(created),
    }
}

fn ended(pr: u64, how: &str) -> ApiError {
    unprocessable(format!(
        "pull request #{pr} is {how}, so there is no open branch to open"
    ))
}

fn made(
    created: Result<WorkspaceId, WorkspaceError>,
) -> Result<(StatusCode, WorkspaceId, Made), ApiError> {
    match created {
        Ok(id) => Ok((
            StatusCode::CREATED,
            id,
            Made {
                id: id.to_string(),
                error: None,
                warning: None,
            },
        )),
        Err(e) => {
            let (workspace, message) = made_without_setup(e)?;
            Ok((
                StatusCode::CREATED,
                workspace,
                Made {
                    id: workspace.to_string(),
                    error: Some(message),
                    warning: None,
                },
            ))
        }
    }
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "PlacementWaiting"))]
pub(crate) struct Waiting {
    #[cfg_attr(test, ts(type = "string"))]
    request: uuid::Uuid,
    reasons: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    warning: Option<String>,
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
    check_effort(create.effort.as_deref())?;
    let Some(relay) = api.relay.clone() else {
        return Err(unprocessable(
            "this machine runs no relay, so it cannot start a task on Vims".to_owned(),
        ));
    };
    let queue = Arc::clone(&api.placements);
    let start = crate::factory::vims::relay::manual::Start {
        project: create.project,
        base: create.base.unwrap_or_default(),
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
                    runs: Vec::new(),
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
    Ok(vims_answer(begun, create.effort.as_deref()))
}

fn vims_answer(
    begun: crate::factory::vims::relay::manual::Begun,
    effort: Option<&str>,
) -> Response {
    let warning = effort.map(|effort| {
        format!("a start on Vims runs with no --effort, so it ignored effort \"{effort}\"")
    });
    match begun {
        crate::factory::vims::relay::manual::Begun::Going { workspace } => (
            StatusCode::CREATED,
            Json(Made {
                id: workspace.to_string(),
                error: None,
                warning,
            }),
        )
            .into_response(),
        crate::factory::vims::relay::manual::Begun::Waiting { request, reasons } => (
            StatusCode::ACCEPTED,
            Json(Waiting {
                request,
                reasons,
                warning,
            }),
        )
            .into_response(),
    }
}

async fn choose(api: &Api, create: Create) -> Result<Response, ApiError> {
    let Some(model) = create.model.filter(|model| !model.trim().is_empty()) else {
        return Err(unprocessable(
            "a create with \"machine\": \"choose\" names the model of the session it starts \
             when it is placed later"
                .to_owned(),
        ));
    };
    check_prompt(create.prompt.as_deref())?;
    check_effort(create.effort.as_deref())?;
    let settings = on_store(&api.store, |store| store.settings()).await?;
    if settings.project(create.project).is_none() {
        return Err(WorkspaceError::UnknownProject(create.project).into());
    }
    let placements = Arc::clone(&api.placements);
    match placements
        .create(api, create.prompt.as_deref(), |machine| {
            let base = create.base.as_deref().unwrap_or_default();
            create_on(api, machine, create.project, base, &create.name).boxed()
        })
        .await?
    {
        Ok(sent) => {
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
                base: create.base.unwrap_or_default(),
                name: create.name,
                model,
                prompt: create.prompt,
                effort: create.effort,
                origin: None,
                limit_minutes: None,
                on_limit: None,
            };
            let request = api.placements.wait(want, reasons.clone());
            Ok((
                StatusCode::ACCEPTED,
                Json(Waiting {
                    request,
                    reasons,
                    warning: None,
                }),
            )
                .into_response())
        }
    }
}

async fn create_on(
    api: &Api,
    machine: MachineId,
    project: ProjectId,
    base: &str,
    name: &str,
) -> Result<(StatusCode, serde_json::Value), CallError> {
    if machine == api.peers.me() {
        return Ok(match create_here(api, project, base, name, false).await {
            Ok((status, _, made)) => (status, serde_json::json!(made)),
            Err(e) => read(e.into_response()).await,
        });
    }
    send_create(api, machine, project, base, name, false).await
}

pub(crate) async fn make_on(
    api: &Api,
    machine: MachineId,
    project: ProjectId,
    base: &str,
    name: &str,
    scheduled: bool,
) -> Result<Created, CallError> {
    if machine == api.peers.me() {
        return Ok(
            match create_here(api, project, base, name, scheduled).await {
                Ok((_, workspace, _)) => Created::Made(workspace),
                Err(e) => Created::Refused(e.refusal()),
            },
        );
    }
    let (status, answer) = send_create(api, machine, project, base, name, scheduled).await?;
    Ok(read_created(status, &answer))
}

async fn send_create(
    api: &Api,
    machine: MachineId,
    project: ProjectId,
    base: &str,
    name: &str,
    scheduled: bool,
) -> Result<(StatusCode, serde_json::Value), CallError> {
    let mut body = create_body(project, base, name, machine);
    let speaks = api.peers.protocols().get(&machine).copied();
    if scheduled && speaks.is_some_and(|speaks| speaks >= SCHEDULED_CREATE_SINCE) {
        body["scheduled"] = true.into();
    }
    call_on(api, machine, "/api/workspaces", &body).await
}

fn create_body(
    project: ProjectId,
    base: &str,
    name: &str,
    machine: MachineId,
) -> serde_json::Value {
    serde_json::json!({"project": project, "base": base, "name": name, "machine": machine})
}

pub(crate) async fn start_on(
    api: &Api,
    machine: MachineId,
    workspace: WorkspaceId,
    model: &str,
    prompt: Option<&str>,
    effort: Option<&str>,
    scheduling: Scheduling,
) -> Result<Started, CallError> {
    if machine == api.peers.me() {
        let started = start_here(
            api,
            workspace,
            model.to_owned(),
            prompt.map(str::to_owned),
            chosen_here(effort, scheduling),
        );
        return Ok(started.await.map(|_| ()).map_err(|e| e.refusal()));
    }
    let path = format!("/api/workspaces/{workspace}/sessions");
    let speaks = api.peers.protocols().get(&machine).copied();
    let body = scheduled_body(carry::start_body(model, prompt, effort, speaks), scheduling);
    let (status, answer) = call_on(api, machine, &path, &body).await?;
    Ok(read_started(status, &answer))
}

fn chosen_here(effort: Option<&str>, scheduling: Scheduling) -> StartChoice {
    StartChoice {
        effort: effort.map(str::to_owned),
        origin: scheduling.origin,
        limit_minutes: scheduling.limit_minutes,
        on_limit: scheduling.on_limit,
        ..StartChoice::default()
    }
}

fn scheduled_body(mut body: serde_json::Value, scheduling: Scheduling) -> serde_json::Value {
    if let Some(fields) = body.as_object_mut() {
        if let Some(origin) = scheduling.origin {
            fields.insert("origin".to_owned(), serde_json::json!(origin));
        }
        if let Some(limit_minutes) = scheduling.limit_minutes {
            fields.insert("limit_minutes".to_owned(), serde_json::json!(limit_minutes));
        }
        if let Some(on_limit) = scheduling.on_limit {
            fields.insert("on_limit".to_owned(), serde_json::json!(on_limit));
        }
    }
    body
}

fn read_created(status: StatusCode, body: &serde_json::Value) -> Created {
    if status != StatusCode::CREATED {
        return Created::Refused(read_refusal(body));
    }
    body.get("id")
        .and_then(serde_json::Value::as_str)
        .and_then(|id| id.parse().ok())
        .map_or(Created::Unread, |id| Created::Made(WorkspaceId(id)))
}

fn read_started(status: StatusCode, body: &serde_json::Value) -> Started {
    if status == StatusCode::CREATED {
        Ok(())
    } else {
        Err(read_refusal(body))
    }
}

pub(super) fn read_refusal(body: &serde_json::Value) -> Refusal {
    let text = |key: &str| {
        body.get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    };
    Refusal {
        error: text("error"),
        reason: text("reason"),
        field: text("field"),
    }
}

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

pub(super) async fn archive_workspace(
    State(api): State<Api>,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let id = parse_id(&id, "workspace", WorkspaceId)?;
    let archive: Archive = if body.is_empty() {
        Archive::default()
    } else {
        serde_json::from_slice(&body).map_err(|e| unread_body("an archive", &e))?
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
    api.stop_jobs(id);
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub(super) async fn stop_session(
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

pub(super) async fn resume_session(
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
#[cfg_attr(test, derive(ts_rs::TS), ts(rename = "SessionStartAsk"))]
#[serde(deny_unknown_fields)]
pub(crate) struct Start {
    model: String,
    #[serde(default)]
    #[cfg_attr(test, ts(optional, as = "Option<Provider>"))]
    provider: Provider,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    prompt: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    account: Option<IdentityKey>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional, as = "Option<bool>"))]
    try_again: bool,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    effort: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    origin: Option<Origin>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    limit_minutes: Option<u32>,
    #[serde(default)]
    #[cfg_attr(test, ts(optional))]
    on_limit: Option<String>,
}

pub(super) fn check_effort(effort: Option<&str>) -> Result<(), ApiError> {
    if let Some(effort) = effort
        && !foundry_proto::settings::is_effort(effort)
    {
        return Err(unprocessable_field(
            super::factory::known_efforts(),
            "effort",
        ));
    }
    Ok(())
}

pub(super) fn check_limit(limit_minutes: Option<u32>) -> Result<(), ApiError> {
    match limit_minutes {
        Some(minutes) if !Schedule::LIMIT_MINUTES.contains(&minutes) => Err(unprocessable_field(
            Schedule::LIMIT_OUT_OF_RANGE.to_owned(),
            "limit_minutes",
        )),
        _ => Ok(()),
    }
}

pub(super) fn read_on_limit(on_limit: Option<&str>) -> Result<Option<OnLimit>, ApiError> {
    match on_limit {
        None => Ok(None),
        Some("stop") => Ok(Some(OnLimit::Stop)),
        Some("notify") => Ok(Some(OnLimit::Notify)),
        Some(other) => Err(unprocessable_field(
            format!("on_limit {other:?} is not stop or notify"),
            "on_limit",
        )),
    }
}

impl Start {
    fn only_antigravity(&self, accounts_open: bool) -> Result<(), ApiError> {
        if self.account.is_some() && !accounts_open {
            return Err(unprocessable_field(
                ANTIGRAVITY_ACCOUNTS_SHUT.to_owned(),
                "account",
            ));
        }
        let refused = if self.try_again {
            Some(("try_again", "it has no other account to try"))
        } else if self.effort.is_some() {
            Some(("effort", "its model sets how much it thinks"))
        } else if self.origin.is_some() {
            Some(("origin", "a schedule cannot start it"))
        } else {
            None
        };
        match refused {
            Some((field, why)) => Err(unprocessable_field(
                format!("An Antigravity session takes no {field}: {why}."),
                field,
            )),
            None => Ok(()),
        }
    }

    fn only_grok(&self) -> Result<(), ApiError> {
        if self.account.is_none() {
            return Err(unprocessable_field(
                "A Grok session must name its account.".to_owned(),
                "account",
            ));
        }
        if self.origin.is_some() {
            return Err(unprocessable_field(
                "A Grok session cannot start from a schedule.".to_owned(),
                "origin",
            ));
        }
        Ok(())
    }

    fn choice_when(&self, antigravity_accounts_open: bool) -> Result<StartChoice, ApiError> {
        can_start(self.provider)?;
        match self.provider {
            Provider::Antigravity => self.only_antigravity(antigravity_accounts_open)?,
            Provider::Grok => self.only_grok()?,
            Provider::Claude | Provider::Codex | Provider::Unknown => {}
        }
        check_effort(self.effort.as_deref())?;
        if self.origin == Some(Origin::Unknown) {
            return Err(unprocessable_field(
                "an origin's kind is scheduled".to_owned(),
                "origin",
            ));
        }
        let unpaired = match (self.origin, self.limit_minutes, &self.on_limit) {
            (Some(_), Some(_), Some(_)) | (None, None, None) => None,
            (Some(_), None, _) | (None, Some(_), _) => Some("limit_minutes"),
            (Some(_), Some(_), None) | (None, None, Some(_)) => Some("on_limit"),
        };
        if let Some(field) = unpaired {
            return Err(unprocessable_field(
                "a scheduled start carries its origin, limit_minutes and on_limit together"
                    .to_owned(),
                field,
            ));
        }
        check_limit(self.limit_minutes)?;
        let on_limit = read_on_limit(self.on_limit.as_deref())?;
        Ok(StartChoice {
            provider: self.provider,
            account: self.account.clone(),
            try_again: self.try_again,
            effort: self.effort.clone(),
            origin: self.origin,
            limit_minutes: self.limit_minutes,
            on_limit,
        })
    }

    fn chosen_when(&self, antigravity_accounts_open: bool) -> Result<StartChoice, ApiError> {
        let choice = self.choice_when(antigravity_accounts_open)?;
        if choice.provider == Provider::Codex && choice.origin.is_some() {
            return Err(unprocessable_field(
                "A Codex session cannot start from a schedule.".to_owned(),
                "origin",
            ));
        }
        Ok(choice)
    }
}

const MOST_PROMPT: usize = 20_000;

pub(super) fn check_prompt(prompt: Option<&str>) -> Result<(), ApiError> {
    match prompt {
        Some(prompt) if prompt.contains('\0') || prompt.chars().count() > MOST_PROMPT => {
            Err(unprocessable(format!(
                "a first prompt is at most {MOST_PROMPT} characters, with no NUL"
            )))
        }
        _ => Ok(()),
    }
}

pub(super) async fn start_session(
    State(api): State<Api>,
    Path(id): Path<String>,
    Body(start): Body<Start>,
) -> Result<Response, ApiError> {
    let id = parse_id(&id, "workspace", WorkspaceId)?;
    check_prompt(start.prompt.as_deref())?;
    let choice = start.chosen_when(api.sessions.antigravity_accounts_open())?;
    let session = start_here(&api, id, start.model, start.prompt, choice).await?;
    Ok(created(session))
}

async fn start_here(
    api: &Api,
    id: WorkspaceId,
    model: String,
    prompt: Option<String>,
    choice: StartChoice,
) -> Result<SessionId, ApiError> {
    let sessions = Arc::clone(&api.sessions);
    api.workspaces
        .start_in(id, move |worktree| async move {
            Ok::<_, ApiError>(
                sessions
                    .start_chosen(id, &worktree, &model, prompt.as_deref(), &choice)
                    .await?,
            )
        })
        .await
}

fn shell() -> Vec<String> {
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/sh".to_owned());
    vec![shell, "-l".to_owned()]
}

pub(super) async fn start_shell(
    State(api): State<Api>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let id = parse_id(&id, "workspace", WorkspaceId)?;
    let terminals = Arc::clone(&api.terminals);
    let workspaces = Arc::clone(&api.workspaces);
    let terminal = api
        .workspaces
        .start_in(id, move |worktree| async move {
            let env = workspaces.shell_env(id, &worktree).await;
            Ok::<_, ApiError>(terminals.start(id, &worktree, &shell(), &env).await?)
        })
        .await?;
    Ok(created(terminal))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rename {
    name: String,
}

pub(super) async fn rename_session(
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

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct Resumed {
    terminal: TerminalId,
}

impl Api {
    async fn gate_ended(&self, workspace: WorkspaceId) -> Result<(), ApiError> {
        let setting_up = on_store(&self.store, move |store| {
            let Some(setup) = store
                .workspace(workspace)?
                .and_then(|record| record.body.setup)
            else {
                return Ok(false);
            };
            Ok(store.terminal(setup)?.is_some_and(|terminal| {
                !terminal.deleted && terminal.body.state == TerminalState::Running
            }))
        })
        .await?;
        if setting_up
            || self.rounds.at_work(workspace)
            || self.councils.at_work(workspace)
            || self.sessions.gate_session_open(workspace).await?
        {
            return Err(conflict(
                "its gate is still running; it can be resumed once the gate has ended".into(),
            ));
        }
        Ok(())
    }
}

pub(super) async fn unsettle_session(
    State(api): State<Api>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let id = parse_id(&id, "session", SessionId)?;
    let (sessions, workspaces) = (Arc::clone(&api.sessions), api.workspaces.clone());
    let gates = api.clone();
    let unsettled = tokio::spawn(async move {
        let starting = Arc::clone(&sessions);
        let restoring = workspaces.clone();
        let judged = sessions.judged(id).await?;
        if let Some(Judged::Gate { workspace, .. }) = &judged {
            gates.gate_ended(*workspace).await?;
        }
        sessions
            .unsettle(
                id,
                move |workspace, folder| async move {
                    let restored = match judged {
                        Some(Judged::Review { head }) => {
                            restoring.restore_at(workspace, folder, head).await?
                        }
                        Some(Judged::Gate {
                            head: Some(head),
                            run,
                            k,
                            ..
                        }) => {
                            restoring
                                .restore_at_as(workspace, folder, head, resumed_name(&run, k))
                                .await?
                        }
                        Some(Judged::Gate { head: None, .. }) | None => {
                            restoring.restore(workspace, folder).await?
                        }
                    };
                    Ok::<_, ApiError>(restored.ready())
                },
                move |resume| async move {
                    workspaces
                        .start_in(resume.workspace, move |worktree| async move {
                            if resume.gate.is_some() {
                                gates.gate_ended(resume.workspace).await?;
                            }
                            Ok::<_, ApiError>(starting.start_resumed(&worktree, &resume).await?)
                        })
                        .await
                },
            )
            .await
    })
    .await
    .map_err(crate::sessions::SessionError::from)??;
    match unsettled {
        Unsettled::Started(terminal) => Ok(Json(Resumed { terminal }).into_response()),
        Unsettled::Unknown => Err(ApiError::NotFound(format!(
            "no resumable session {id} on this machine"
        ))),
        Unsettled::Gone => Err(ApiError::Rejected(
            StatusCode::GONE,
            "The conversation is gone".into(),
        )),
        Unsettled::Unrestored(reason) => Err(conflict(reason)),
        Unsettled::Factory => Err(conflict(
            "This is a factory session. It resumes through its run.".into(),
        )),
    }
}

pub(super) async fn forget_session(
    State(api): State<Api>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let id = parse_id(&id, "session", SessionId)?;
    let sessions = Arc::clone(&api.sessions);
    let forgotten = tokio::spawn(async move { sessions.forget_settled(id).await })
        .await
        .map_err(crate::sessions::SessionError::from)??;
    match forgotten {
        Forgot::Done => Ok(StatusCode::NO_CONTENT.into_response()),
        Forgot::Unknown => Err(ApiError::NotFound(format!(
            "no resumable session {id} on this machine"
        ))),
        Forgot::Factory => Err(conflict("This is a factory session.".into())),
    }
}

pub(super) async fn close_terminal(
    State(api): State<Api>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let id = parse_id(&id, "terminal", TerminalId)?;
    api.sessions.close_terminal(id).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod session_ending {
    use std::net::SocketAddr;
    use std::sync::Mutex;
    use std::time::Duration;

    use foundry_proto::factory::{
        FactoryBody, FactoryRecord, HostSession, ManualWorkspace, Power, SessionTask,
    };
    use foundry_proto::state::SessionState;
    use futures::future::BoxFuture;
    use serde_json::json;
    use tempfile::TempDir;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;
    use crate::api::{bind, router};
    use crate::clock::FakeClock;
    use crate::factory::vims::relay::Relay;
    use crate::factory::vims::relay::owner::Plan;
    use crate::factory::vims::relay::schedule::READ_EVERY;
    use crate::factory::vims::relay::scripts::{Kind, Launch};
    use crate::factory::vims::{FakeVims, Reply, Vims};
    use crate::sessions;
    use crate::sessions::Sessions;
    use crate::store::Store;
    use crate::sync::Peers;
    use crate::sync::{Conn, Dialer};
    use crate::terminals::Terminals;
    use crate::workspaces::Workspaces;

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
                    codex: vec!["codex".into()],
                    agy: vec!["agy".into()],
                    grok: vec!["grok".into()],
                    foundryd: "foundryd".into(),
                    claude: vec!["claude".into()],
                    claude_json: dir.path().join(".claude.json"),
                    hook_port: 9,
                    gateway_url: Some("http://127.0.0.1:9/gateway".into()),
                    sandbox: None,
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
            self.ticks(3);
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

#[cfg(test)]
#[cfg(not(macos_check))]
mod typed_answers {
    use serde_json::json;

    use super::*;
    use crate::placement::{Created, Refusal};

    #[test]
    fn a_peers_201_with_a_workspace_id_is_made_with_that_id() {
        let id = WorkspaceId::random();
        let made = read_created(StatusCode::CREATED, &json!({ "id": id.to_string() }));
        assert!(matches!(made, Created::Made(made) if made == id));
        let made = read_created(
            StatusCode::CREATED,
            &json!({ "id": id.to_string(), "error": "setup did not start" }),
        );
        assert!(matches!(made, Created::Made(made) if made == id));
    }

    #[test]
    fn a_peers_201_whose_id_cannot_be_read_is_unread() {
        for body in [
            json!({ "id": "not-an-id" }),
            json!({ "id": 7 }),
            json!({}),
            serde_json::Value::Null,
        ] {
            assert!(
                matches!(read_created(StatusCode::CREATED, &body), Created::Unread),
                "{body}"
            );
        }
    }

    #[test]
    fn a_peers_other_status_is_refused_with_each_string_field_it_wrote() {
        let refused = read_created(
            StatusCode::SERVICE_UNAVAILABLE,
            &json!({ "error": "no", "reason": "account_failed", "field": "model", "later": 1 }),
        );
        let Created::Refused(refusal) = refused else {
            panic!("a 503 was not a refusal");
        };
        assert_eq!(
            refusal,
            Refusal {
                error: Some("no".into()),
                reason: Some("account_failed".into()),
                field: Some("model".into()),
            }
        );
    }

    #[test]
    fn a_field_of_another_type_is_dropped_and_keeps_the_sentence() {
        assert_eq!(
            read_refusal(&json!({ "error": "no", "reason": 3, "field": ["model"] })),
            Refusal {
                error: Some("no".into()),
                ..Refusal::default()
            }
        );
        assert_eq!(read_refusal(&json!("no")), Refusal::default());
        assert_eq!(read_refusal(&serde_json::Value::Null), Refusal::default());
    }

    #[test]
    fn a_peers_201_start_is_started_whatever_its_body_and_another_status_is_refused() {
        assert_eq!(
            read_started(StatusCode::CREATED, &json!({ "id": 1 })),
            Ok(())
        );
        assert_eq!(
            read_started(StatusCode::CREATED, &serde_json::Value::Null),
            Ok(())
        );
        assert_eq!(
            read_started(
                StatusCode::CONFLICT,
                &json!({ "error": "busy", "reason": "may_have_run" })
            ),
            Err(Refusal {
                error: Some("busy".into()),
                reason: Some("may_have_run".into()),
                field: None,
            })
        );
    }

    #[test]
    fn a_create_sent_to_a_peer_carries_the_project_base_name_and_machine() {
        let project = ProjectId::random();
        let machine = MachineId::random();
        assert_eq!(
            create_body(project, "main", "fix", machine),
            json!({ "project": project, "base": "main", "name": "fix", "machine": machine })
        );
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod agent_providers {
    use serde_json::json;

    use super::*;

    fn asked(body: serde_json::Value) -> Start {
        serde_json::from_value(body).unwrap()
    }

    fn said(refused: Result<StartChoice, ApiError>) -> String {
        match refused {
            Err(ApiError::Rejected(status, message)) => {
                assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{message}");
                message
            }
            Err(_) => panic!("not a refusal with a sentence"),
            Ok(_) => panic!("the start was taken"),
        }
    }

    #[test]
    fn a_start_that_names_no_provider_means_claude() {
        let start = asked(json!({ "model": "opus" }));
        assert_eq!(start.provider, Provider::Claude);
        assert!(start.choice().is_ok());
    }

    #[test]
    fn a_start_on_codex_is_taken() {
        let start = asked(json!({ "model": "gpt-5.5", "provider": "codex" }));
        let choice = start.choice().ok();
        assert_eq!(choice.map(|choice| choice.provider), Some(Provider::Codex));
    }

    #[test]
    fn a_start_on_a_provider_this_build_does_not_know_is_refused() {
        let start = asked(json!({ "model": "opus", "provider": "gemini" }));
        assert_eq!(
            said(start.choice()),
            "no provider this build knows is named"
        );
    }

    #[test]
    fn a_create_that_names_a_provider_is_refused_as_an_unknown_field() {
        let body = json!({
            "project": ProjectId::random(),
            "name": "fix",
            "provider": "codex",
        });
        let refused = match serde_json::from_value::<Create>(body) {
            Err(refused) => refused.to_string(),
            Ok(_) => panic!("the create was taken"),
        };
        assert!(refused.contains("unknown field `provider`"), "{refused}");
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod vims_effort {
    use crate::factory::vims::relay::manual::Begun;

    use super::*;

    async fn answered(begun: Begun, effort: Option<&str>) -> (StatusCode, serde_json::Value) {
        let response = vims_answer(begun, effort);
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, serde_json::from_slice(&body).unwrap())
    }

    #[tokio::test]
    async fn a_vims_start_that_goes_with_an_effort_warns_that_it_ran_without_it() {
        let workspace = WorkspaceId::random();
        let (status, json) = answered(Begun::Going { workspace }, Some("max")).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(json["id"], workspace.to_string());
        let warning = json["warning"].as_str().unwrap_or_default();
        assert!(warning.contains("\"max\""), "{json}");
        assert!(warning.contains("--effort"), "{json}");
    }

    #[tokio::test]
    async fn a_vims_start_that_waits_with_an_effort_warns_that_it_will_run_without_it() {
        let request = uuid::Uuid::new_v4();
        let reasons = vec!["Vims is full".to_owned()];
        let (status, json) = answered(Begun::Waiting { request, reasons }, Some("high")).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(json["request"], request.to_string());
        assert_eq!(json["reasons"][0], "Vims is full");
        let warning = json["warning"].as_str().unwrap_or_default();
        assert!(warning.contains("\"high\""), "{json}");
        assert!(warning.contains("--effort"), "{json}");
    }

    #[tokio::test]
    async fn a_vims_start_with_no_effort_has_no_warning() {
        let workspace = WorkspaceId::random();
        let (_, going) = answered(Begun::Going { workspace }, None).await;
        assert!(going.get("warning").is_none(), "{going}");
        let request = uuid::Uuid::new_v4();
        let (_, waiting) = answered(
            Begun::Waiting {
                request,
                reasons: Vec::new(),
            },
            None,
        )
        .await;
        assert!(waiting.get("warning").is_none(), "{waiting}");
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod scheduled {
    use foundry_proto::ids::ScheduleId;
    use foundry_proto::settings::OnLimit;
    use foundry_proto::units::EpochMs;
    use serde_json::{Value, json};

    use super::*;

    const TOGETHER: &str =
        "a scheduled start carries its origin, limit_minutes and on_limit together";
    const LIMIT: &str = "a schedule's limit is 1 to 1440 minutes";
    const UNKNOWN_ORIGIN: &str = "an origin's kind is scheduled";

    fn origin() -> Origin {
        Origin::Scheduled {
            schedule: ScheduleId::random(),
            slot: EpochMs(1_766_000_000_000),
        }
    }

    fn ask(extra: Value) -> Start {
        let mut body = json!({"model": "claude-opus-5-5"});
        for (key, value) in extra.as_object().unwrap() {
            body[key] = value.clone();
        }
        serde_json::from_value(body).unwrap()
    }

    fn refusal(start: &Start) -> (StatusCode, String, Option<String>) {
        match start.choice() {
            Err(ApiError::Refused {
                status,
                message,
                field,
                ..
            }) => (status, message, field),
            Err(_) => panic!("not a refusal with a field"),
            Ok(choice) => panic!("taken: {choice:?}"),
        }
    }

    #[test]
    fn a_start_with_an_origin_a_limit_and_an_action_chooses_all_three() {
        let origin = origin();
        let choice = ask(json!({"origin": origin, "limit_minutes": 45, "on_limit": "notify"}))
            .choice()
            .ok()
            .expect("chosen");
        assert_eq!(choice.origin, Some(origin));
        assert_eq!(choice.limit_minutes, Some(45));
        assert_eq!(choice.on_limit, Some(OnLimit::Notify));
    }

    #[test]
    fn a_start_with_none_of_them_chooses_none() {
        let choice = ask(json!({})).choice().ok().expect("chosen");
        assert_eq!(choice.origin, None);
        assert_eq!(choice.limit_minutes, None);
        assert_eq!(choice.on_limit, None);
    }

    #[test]
    fn a_codex_start_from_a_schedule_is_422_naming_origin() {
        let scheduled = json!({"origin": origin(), "limit_minutes": 45, "on_limit": "stop"});
        let mut on_codex = scheduled.clone();
        on_codex["provider"] = json!("codex");
        match ask(on_codex).chosen() {
            Err(ApiError::Refused {
                status,
                message,
                field,
                ..
            }) => {
                assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
                assert_eq!(message, "A Codex session cannot start from a schedule.");
                assert_eq!(field.as_deref(), Some("origin"));
            }
            Err(_) => panic!("not a refusal with a field"),
            Ok(choice) => panic!("taken: {choice:?}"),
        }
        assert!(ask(json!({"provider": "codex"})).chosen().is_ok());
        assert!(ask(scheduled).chosen().is_ok());
    }

    #[test]
    fn an_origin_without_both_limit_fields_is_422_naming_the_missing_one() {
        let origin = origin();
        for (extra, field) in [
            (json!({"origin": origin}), "limit_minutes"),
            (
                json!({"origin": origin, "on_limit": "stop"}),
                "limit_minutes",
            ),
            (json!({"origin": origin, "limit_minutes": 30}), "on_limit"),
        ] {
            let (status, message, named) = refusal(&ask(extra.clone()));
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{extra}");
            assert_eq!(message, TOGETHER, "{extra}");
            assert_eq!(named.as_deref(), Some(field), "{extra}");
        }
    }

    #[test]
    fn a_limit_field_without_an_origin_is_422_naming_the_extra_one() {
        for (extra, field) in [
            (json!({"limit_minutes": 30}), "limit_minutes"),
            (json!({"on_limit": "stop"}), "on_limit"),
        ] {
            let (status, message, named) = refusal(&ask(extra.clone()));
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{extra}");
            assert_eq!(message, TOGETHER, "{extra}");
            assert_eq!(named.as_deref(), Some(field), "{extra}");
        }
    }

    #[test]
    fn a_limit_outside_1_to_1440_is_422_naming_limit_minutes() {
        for limit in [0, 1441] {
            let start =
                ask(json!({"origin": origin(), "limit_minutes": limit, "on_limit": "stop"}));
            let (status, message, named) = refusal(&start);
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{limit}");
            assert_eq!(message, LIMIT, "{limit}");
            assert_eq!(named.as_deref(), Some("limit_minutes"), "{limit}");
        }
        for limit in [1, 1440] {
            let start =
                ask(json!({"origin": origin(), "limit_minutes": limit, "on_limit": "stop"}));
            assert_eq!(
                start.choice().ok().expect("chosen").limit_minutes,
                Some(limit)
            );
        }
    }

    #[test]
    fn an_origin_of_an_unknown_kind_is_422_naming_origin() {
        for extra in [
            json!({"origin": {"kind": "bogus"}, "limit_minutes": 30, "on_limit": "stop"}),
            json!({"origin": {"kind": "bogus"}}),
        ] {
            let (status, message, named) = refusal(&ask(extra.clone()));
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{extra}");
            assert_eq!(message, UNKNOWN_ORIGIN, "{extra}");
            assert_eq!(named.as_deref(), Some("origin"), "{extra}");
        }
    }

    #[test]
    fn an_action_other_than_stop_or_notify_is_422_naming_on_limit() {
        for action in ["bogus", "Stop", ""] {
            let start = ask(json!({"origin": origin(), "limit_minutes": 30, "on_limit": action}));
            let (status, _, named) = refusal(&start);
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{action}");
            assert_eq!(named.as_deref(), Some("on_limit"), "{action}");
        }
        let start = ask(json!({"origin": origin(), "limit_minutes": 30, "on_limit": "stop"}));
        assert_eq!(
            start.choice().ok().expect("chosen").on_limit,
            Some(OnLimit::Stop)
        );
    }

    #[test]
    fn a_start_placed_here_passes_its_origin_limit_and_action_in_its_choice() {
        let origin = origin();
        let choice = chosen_here(
            Some("high"),
            Scheduling {
                origin: Some(origin),
                limit_minutes: Some(45),
                on_limit: Some(OnLimit::Notify),
            },
        );
        assert_eq!(choice.effort.as_deref(), Some("high"));
        assert_eq!(choice.origin, Some(origin));
        assert_eq!(choice.limit_minutes, Some(45));
        assert_eq!(choice.on_limit, Some(OnLimit::Notify));
        let plain = chosen_here(None, Scheduling::default());
        assert_eq!(plain.origin, None);
        assert_eq!(plain.limit_minutes, None);
        assert_eq!(plain.on_limit, None);
    }

    #[test]
    fn a_peer_start_body_holds_the_three_fields_only_when_set() {
        let plain = scheduled_body(json!({"model": "m"}), Scheduling::default());
        assert_eq!(plain, json!({"model": "m"}));

        let origin = origin();
        let body = scheduled_body(
            json!({"model": "m"}),
            Scheduling {
                origin: Some(origin),
                limit_minutes: Some(45),
                on_limit: Some(OnLimit::Notify),
            },
        );
        assert_eq!(body["model"], "m");
        assert_eq!(body["origin"], serde_json::to_value(origin).unwrap());
        assert_eq!(body["limit_minutes"], 45);
        assert_eq!(body["on_limit"], "notify");
        let read: Start = serde_json::from_value(body).unwrap();
        let choice = read.choice().ok().expect("chosen");
        assert_eq!(choice.origin, Some(origin));
        assert_eq!(choice.on_limit, Some(OnLimit::Notify));

        let stop = scheduled_body(
            json!({"model": "m"}),
            Scheduling {
                origin: Some(origin),
                limit_minutes: Some(120),
                on_limit: Some(OnLimit::Stop),
            },
        );
        assert_eq!(stop["on_limit"], "stop");
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod grok {
    use serde_json::{Value, json};

    use super::*;

    fn asked(more: Value) -> Start {
        let mut body = json!({ "model": "grok-4.5", "provider": "grok" });
        for (field, value) in more.as_object().unwrap() {
            body[field] = value.clone();
        }
        serde_json::from_value(body).unwrap()
    }

    fn account() -> foundry_proto::factory::IdentityKey {
        foundry_proto::factory::IdentityKey::new("grok", "work")
    }

    fn scheduled() -> Value {
        json!({
            "account": account(),
            "origin": {
                "kind": "scheduled",
                "schedule": foundry_proto::ids::ScheduleId::random(),
                "slot": 1_766_400_000_000_u64,
            },
            "limit_minutes": 30,
            "on_limit": "stop",
        })
    }

    #[test]
    fn a_start_without_an_account_or_from_a_schedule_is_refused() {
        for (more, named, said) in [
            (
                json!({}),
                "account",
                "A Grok session must name its account.",
            ),
            (
                json!({ "account": null, "effort": "high" }),
                "account",
                "A Grok session must name its account.",
            ),
            (
                scheduled(),
                "origin",
                "A Grok session cannot start from a schedule.",
            ),
        ] {
            match asked(more.clone()).choice() {
                Err(ApiError::Refused {
                    status,
                    message,
                    field,
                    ..
                }) => {
                    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{more}");
                    assert_eq!(field.as_deref(), Some(named), "{more}");
                    assert_eq!(message, said, "{more}");
                }
                _ => panic!("it was taken: {more}"),
            }
        }
    }

    #[test]
    fn a_start_that_names_its_account_is_taken_with_what_it_chose() {
        let more = json!({ "account": account(), "effort": "high", "try_again": true });
        let choice = asked(more).choice().ok().expect("taken");
        assert_eq!(choice.provider, Provider::Grok);
        assert_eq!(choice.account, Some(account()));
        assert_eq!(choice.effort.as_deref(), Some("high"));
    }

    #[test]
    fn the_same_starts_are_still_taken_for_claude_and_codex() {
        for provider in ["claude", "codex"] {
            for more in [json!({}), scheduled()] {
                let mut start = asked(more.clone());
                start.provider = serde_json::from_value(json!(provider)).unwrap();
                assert!(start.choice().is_ok(), "{provider}: {more}");
            }
        }
    }
}

#[cfg(test)]
impl Start {
    fn choice(&self) -> Result<StartChoice, ApiError> {
        self.choice_when(foundry_proto::factory::ANTIGRAVITY_ACCOUNTS_OPEN)
    }

    fn chosen(&self) -> Result<StartChoice, ApiError> {
        self.chosen_when(foundry_proto::factory::ANTIGRAVITY_ACCOUNTS_OPEN)
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod antigravity {
    use serde_json::{Value, json};

    use super::*;

    mod accounts {
        use super::*;

        fn on_an_account(more: &Value) -> Start {
            let identity = foundry_proto::factory::IdentityKey::new("antigravity", "one");
            let mut body = more.clone();
            body["account"] = json!(identity);
            asked(body)
        }

        #[test]
        fn a_closed_build_says_they_are_not_open() {
            match on_an_account(&json!({})).choice() {
                Err(ApiError::Refused { message, .. }) => assert_eq!(
                    message,
                    "Antigravity accounts are not open in this Foundry yet."
                ),
                _ => panic!("not refused"),
            }
        }

        #[test]
        fn an_open_build_takes_the_account_and_still_none_of_the_other_choices() {
            let choice = on_an_account(&json!({})).chosen_when(true).ok().unwrap();
            assert_eq!(choice.account.unwrap().email(), "one");
            for (name, more) in unread() {
                if name != "account" {
                    let refused = on_an_account(&more).choice_when(true).err();
                    assert!(
                        matches!(refused, Some(ApiError::Refused { field: Some(f), .. }) if f == name),
                        "{name}"
                    );
                }
            }
        }
    }

    fn asked(more: Value) -> Start {
        let mut body = json!({ "model": "gemini", "provider": "antigravity" });
        for (field, value) in more.as_object().unwrap() {
            body[field] = value.clone();
        }
        serde_json::from_value(body).unwrap()
    }

    fn unread() -> [(&'static str, Value); 4] {
        let identity = foundry_proto::factory::IdentityKey::new("acme", "dev@acme.dev");
        [
            ("account", json!({ "account": identity })),
            ("try_again", json!({ "try_again": true })),
            ("effort", json!({ "effort": "high" })),
            (
                "origin",
                json!({
                    "origin": {
                        "kind": "scheduled",
                        "schedule": foundry_proto::ids::ScheduleId::random(),
                        "slot": 1_766_400_000_000_u64,
                    },
                    "limit_minutes": 30,
                    "on_limit": "stop",
                }),
            ),
        ]
    }

    #[test]
    fn a_start_is_refused_for_each_choice_antigravity_does_not_take() {
        for (name, more) in unread() {
            match asked(more).choice() {
                Err(ApiError::Refused {
                    status,
                    message,
                    field,
                    ..
                }) => {
                    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{name}");
                    assert_eq!(field.as_deref(), Some(name));
                    assert!(message.contains(name), "{name}: {message}");
                    assert!(message.contains("Antigravity"), "{name}: {message}");
                }
                _ => panic!("{name} was taken"),
            }
        }
    }

    #[test]
    fn a_start_that_names_the_provider_alone_is_taken() {
        for more in [json!({}), json!({ "try_again": false, "prompt": "go" })] {
            let choice = asked(more).choice().ok().expect("taken");
            assert_eq!(choice.provider, Provider::Antigravity);
            assert!(choice.account.is_none() && choice.effort.is_none());
        }
    }

    #[test]
    fn the_same_choices_are_still_taken_for_claude_and_codex() {
        for provider in ["claude", "codex"] {
            for (name, more) in unread() {
                let mut start = asked(more);
                start.provider = serde_json::from_value(json!(provider)).unwrap();
                assert!(start.choice().is_ok(), "{provider}: {name}");
            }
        }
    }
}
