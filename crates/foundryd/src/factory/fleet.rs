//! The real worker, over local calls and peer calls.
//!
//! [`FleetWorker`] is the [`Worker`] the daemon's passes use. Each call is a `POST` to one of the
//! worker routes of task 18 through [`Carrier::call`], which answers it here, by the same
//! code a carried call runs, when this machine owns what the call names, and otherwise carries
//! it to the owner over [`Peers::call`](crate::sync::Peers::call). A forced archive is P1's
//! archive route, `POST /api/workspaces/{id}/archive` `{"force": true}`: run here through
//! [`Workspaces::archive`](crate::workspaces::Workspaces::archive) for a workspace this machine
//! owns, else carried to the owner the workspace's record names.
//!
//! The trait is blocking: each call waits on the runtime the worker was made on. A call that
//! could not reach its machine, or whose owner is not known here yet, is
//! [`WorkerError::Unreachable`], which a run asks again next pass, save an end or an archive whose
//! owner is not known here yet, which is [`WorkerError::NotRouted`]. A refusal is
//! [`WorkerError::Failed`] with the reason the answer gives, save an end or an archive whose
//! workspace its owner does not know, which is [`WorkerError::Gone`]. A turn not written yet
//! (`404`) is unreachable for now; one never written (`410`) is [`WorkerError::NotWritten`], which
//! the resume step reads as an interruption. Any other refusal of a turn read is failed. No answer
//! holds a token, and every reason is passed through [`redact`](crate::secrets::redact) first.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::ids::{MachineId, ProjectId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::messages::{COUNCIL_ASK_SINCE, DIRECTOR_SIGHT_SINCE};
use foundry_proto::settings::SharedSettings;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Answering;
use super::council::ready::too_old;
use super::director_thread::message::{MessageAsk, Told};
use super::director_thread::question::{QuestionAsk, QuestionRead, QuestionStart};
use super::director_thread::sessions::{
    LastMessages, NotPlaced, QuestionPlace, ThreadFile, ThreadKind, ThreadRead, ThreadSession,
    ThreadSessions, ThreadStart, ThreadState,
};
use super::held::SANDBOX_REFUSED;
use super::messages::Message;
use super::pass::Book;
use super::release_manager::Placed;
use super::worker::{
    CouncilReviewRead, CouncilReviewStart, CreateWorkspace, DirectorCitation, DirectorRead,
    DirectorResult, DirectorStart, DirectorState, FactoryFile, FileRead, ReleaseManagerRead,
    ReleaseManagerResult, ReleaseManagerStart, ReleaseManagerState, ResumeRefused, Resumed,
    ReviewRead, ReviewStart, RulingRead, RulingStart, RulingStop, RulingStopRead, StoreView,
    Target, Worker, WorkerError, fleet_machine,
};
use crate::lock::lock;
use crate::secrets::redact;
use crate::sessions::factory::{FactoryStart, GateStart, SendRefused};
use crate::sessions::turns::TurnText;
use crate::store::Store;
use crate::sync::Peers;
use crate::sync::call::{Answer, CallError, UNANSWERED};
use crate::workspaces::{BaseMerge, WorkspaceError, Workspaces};

pub const TAIL_LIMIT: usize = 64 * 1024;

pub(crate) const NOT_ROUTED: &str = "has not reached this machine yet";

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

pub trait Carrier: Send + Sync {
    fn call<'a>(
        &'a self,
        path: &'a str,
        body: &'a [u8],
    ) -> Answering<'a, Result<Answer, CallError>>;
}

#[derive(Clone)]
pub struct Reach {
    pub(crate) store: Arc<Mutex<Store>>,
    pub(crate) peers: Peers,
    pub(crate) workspaces: Arc<Workspaces>,
    pub(crate) carrier: Arc<dyn Carrier>,
}

#[derive(Clone)]
pub struct FleetWorker {
    reach: Reach,
    runtime: tokio::runtime::Handle,
}

impl FleetWorker {
    pub fn new(reach: Reach, runtime: tokio::runtime::Handle) -> Self {
        Self { reach, runtime }
    }
}

/// What a call that was not answered by its owner is to a run: one that never reached the
/// machine, or may not have, is unreachable and asked again next pass; a machine that is not in
/// the list, or runs a Foundry too old for the call, will not take it.
fn not_answered(error: &CallError) -> WorkerError {
    let said = redact(&error.to_string());
    match error {
        CallError::NotListed(_) | CallError::Older(_) => WorkerError::Failed(said),
        CallError::Offline(_)
        | CallError::Down(_)
        | CallError::Lost(_)
        | CallError::Unread(_)
        | CallError::Refused(_) => WorkerError::Unreachable(said),
    }
}

/// The reason an answer gives: its `error` when it is JSON with one, else its text, with the
/// passwords of URLs hidden.
fn reason(answer: &Answer) -> String {
    let text = String::from_utf8_lossy(&answer.body);
    let said = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|value| {
            value
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| text.trim().to_owned());
    let said = if said.is_empty() {
        format!("the machine answered {}", answer.status)
    } else {
        said
    };
    redact(&said)
}

fn success(answer: &Answer) -> bool {
    (200..300).contains(&answer.status)
}

fn accepted(answer: &Answer) -> Result<(), WorkerError> {
    if success(answer) {
        Ok(())
    } else {
        Err(WorkerError::Failed(reason(answer)))
    }
}

fn decoded<T: serde::de::DeserializeOwned>(answer: &Answer, what: &str) -> Result<T, WorkerError> {
    accepted(answer)?;
    serde_json::from_slice(&answer.body)
        .map_err(|e| WorkerError::Failed(format!("the machine's answer is not {what}: {e}")))
}

fn json(answer: &Answer) -> Result<Value, WorkerError> {
    serde_json::from_slice(&answer.body)
        .map_err(|e| WorkerError::Failed(format!("the machine's answer is not JSON: {e}")))
}

/// The id a create or a session start answered with. A create whose setup could not be started
/// is still made, and answers its id beside an `error`.
fn created_id(answer: &Answer) -> Result<uuid::Uuid, WorkerError> {
    if refused_for(answer, SANDBOX_REFUSED) {
        return Err(WorkerError::Held(reason(answer)));
    }
    if !success(answer) {
        return Err(WorkerError::Failed(reason(answer)));
    }
    json(answer)?
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| uuid::Uuid::parse_str(id).ok())
        .ok_or_else(|| WorkerError::Failed("the machine's answer names no id".into()))
}

/// What a send's answer says: the count of prompts before the send, or why it was not sent. A
/// call that did not reach the machine, or an answer that is no refusal of the route's, is
/// failed with no count, so nothing guards a resend by one.
fn sent(answer: Result<Answer, CallError>) -> Result<u64, SendRefused> {
    let failed = |reason: String| SendRefused::Failed {
        reason,
        prompts: None,
    };
    let answer = answer.map_err(|error| failed(redact(&error.to_string())))?;
    if success(&answer) {
        return serde_json::from_slice::<Value>(&answer.body)
            .ok()
            .and_then(|value| value.get("prompts").and_then(Value::as_u64))
            .ok_or_else(|| failed("the machine's answer names no count".into()));
    }
    if answer.status != 409 {
        return Err(failed(reason(&answer)));
    }
    let Ok(said) = serde_json::from_slice::<NotSent>(&answer.body) else {
        return Err(failed(reason(&answer)));
    };
    Err(match said.reason {
        NotSentReason::NotIdle => SendRefused::NotIdle,
        NotSentReason::CountRose { now } => SendRefused::CountRose { now },
        NotSentReason::NoSuchSession => SendRefused::NoSuchSession,
        NotSentReason::BodyWithoutPath => SendRefused::BodyWithoutPath,
        NotSentReason::SecretsUnreadable => SendRefused::SecretsUnreadable,
        NotSentReason::Failed { prompts } => SendRefused::Failed {
            reason: reason(&answer),
            prompts,
        },
    })
}

fn already_resumed_answer(
    answer: Result<Answer, CallError>,
) -> Result<Option<Resumed>, ResumeRefused> {
    match &answer {
        Ok(said) if success(said) && started_nothing(said) => Ok(None),
        _ => match resumed(answer) {
            Err(ResumeRefused::Refused(said)) => Err(ResumeRefused::Failed(said)),
            said => said.map(Some),
        },
    }
}

fn started_nothing(answer: &Answer) -> bool {
    serde_json::from_slice::<Value>(&answer.body)
        .is_ok_and(|body| body["started"].as_bool() == Some(false))
}

fn unanswered(answer: &Answer) -> bool {
    refused_for(answer, UNANSWERED)
}

fn base_merge_read(answer: &Answer) -> Result<BaseMerge, WorkerError> {
    if unanswered(answer) {
        return Err(WorkerError::Unreachable(reason(answer)));
    }
    decoded(answer, "a base merge")
}

fn refused_for(answer: &Answer, why: &str) -> bool {
    !success(answer)
        && serde_json::from_slice::<Value>(&answer.body)
            .is_ok_and(|body| body["reason"].as_str() == Some(why))
}

pub(super) fn resumed_by(
    answer: Result<Answer, CallError>,
    comment: Option<u64>,
) -> Result<Resumed, ResumeRefused> {
    match answer {
        Err(error @ (CallError::NotListed(_) | CallError::Older(_))) if comment.is_some() => {
            Err(ResumeRefused::Unreachable(redact(&error.to_string())))
        }
        answer => resumed(answer),
    }
}

fn resumed(answer: Result<Answer, CallError>) -> Result<Resumed, ResumeRefused> {
    let answer = match answer {
        Ok(answer) => answer,
        Err(error) => {
            let said = redact(&error.to_string());
            return Err(match error {
                CallError::NotListed(_) | CallError::Older(_) => ResumeRefused::Refused(said),
                _ => ResumeRefused::Unreachable(said),
            });
        }
    };
    if success(&answer) {
        let value = serde_json::from_slice::<Value>(&answer.body).ok();
        let id = |key: &str| {
            value
                .as_ref()
                .and_then(|value| value.get(key))
                .and_then(Value::as_str)
                .and_then(|id| uuid::Uuid::parse_str(id).ok())
        };
        return match (id("session"), id("terminal")) {
            (Some(session), Some(terminal)) => Ok(Resumed {
                session: SessionId(session),
                terminal: TerminalId(terminal),
                comment: value.as_ref().and_then(|value| value["comment"].as_u64()),
            }),
            _ => Err(ResumeRefused::Failed(
                "the machine's answer names no session and terminal".into(),
            )),
        };
    }
    let said = reason(&answer);
    if unanswered(&answer) {
        return Err(ResumeRefused::Unreachable(said));
    }
    Err(match answer.status {
        410 => ResumeRefused::Gone(said),
        404 => ResumeRefused::Unknown(said),
        409 | 426 => ResumeRefused::Refused(said),
        _ => ResumeRefused::Failed(said),
    })
}

/// What a turn read's answer says. `404` is a turn not written yet while its session runs: asked
/// again. `410` is a turn that will never be written. Any other refusal, a `5xx` included, is
/// failed.
fn turn_read(answer: &Answer) -> Result<TurnText, WorkerError> {
    if answer.status == 404 {
        return Err(WorkerError::Unreachable(reason(answer)));
    }
    if answer.status == 410 {
        return Err(WorkerError::NotWritten(reason(answer)));
    }
    if !success(answer) {
        return Err(WorkerError::Failed(reason(answer)));
    }
    let value = json(answer)?;
    let message = value
        .get("message")
        .and_then(Value::as_str)
        .ok_or_else(|| WorkerError::Failed("the machine's answer has no message".into()))?
        .to_owned();
    let question = value
        .get("question")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let api_error = value
        .get("api_error")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Ok(TurnText {
        message,
        question,
        api_error,
    })
}

fn done(answer: &Answer, workspace: WorkspaceId) -> Result<(), WorkerError> {
    if success(answer) {
        return Ok(());
    }
    let said = reason(answer);
    if answer.status == 404 && said == WorkspaceError::Unknown(workspace).to_string() {
        Err(WorkerError::Gone(said))
    } else {
        Err(WorkerError::Failed(said))
    }
}

fn end_not_answered(error: &CallError) -> WorkerError {
    match error {
        CallError::Refused(said) if said.contains(NOT_ROUTED) => {
            WorkerError::NotRouted(redact(&error.to_string()))
        }
        _ => not_answered(error),
    }
}

fn not_known(workspace: WorkspaceId) -> WorkerError {
    WorkerError::NotRouted(format!("the record of workspace {workspace} {NOT_ROUTED}"))
}

fn archived_here(archived: Result<(), WorkspaceError>) -> Result<(), WorkerError> {
    archived.map_err(|e| match e {
        WorkspaceError::Unknown(_) => WorkerError::Gone(redact(&e.to_string())),
        _ => WorkerError::Failed(redact(&e.to_string())),
    })
}

fn message_json(message: &Message) -> Value {
    serde_json::json!({ "line": message.line, "body": message.body })
}

/// A call to a worker route: its path and its body, with the fields the route takes.
#[derive(Debug, PartialEq)]
struct Request {
    path: String,
    body: Option<Value>,
}

fn create_request(machine: MachineId, request: &CreateWorkspace) -> Request {
    let mut body = serde_json::json!({
        "machine": machine,
        "project": request.project,
        "name": request.name,
        "checkout": request.checkout,
        "setup": request.setup,
        "tag": request.tag,
    });
    if let Some(login) = &request.login {
        body["login"] = Value::from(login.as_str());
    }
    Request {
        path: "/api/factory/workspaces".into(),
        body: Some(body),
    }
}

fn start_request(workspace: WorkspaceId, start: &FactoryStart, first: &Message) -> Request {
    let mut body = serde_json::json!({
        "project": start.project,
        "login": start.login,
        "model": start.model,
        "effort": start.effort,
        "message": message_json(first),
    });
    if let Some(run) = &start.run {
        body["run"] = Value::from(run.to_string());
    }
    if start.suite_elsewhere {
        body["suite_elsewhere"] = true.into();
    }
    if !start.builder.is_empty() {
        body["builder"] = start.builder.as_str().into();
    }
    if !start.provider.is_claude() {
        body["provider"] = start.provider.as_str().into();
    }
    Request {
        path: format!("/api/workspaces/{workspace}/factory/session"),
        body: Some(body),
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
pub(crate) fn start_body(start: &FactoryStart, first: &Message) -> Value {
    start_request(WorkspaceId(uuid::Uuid::nil()), start, first)
        .body
        .unwrap_or_default()
}

fn resume_request(
    session: SessionId,
    start: &FactoryStart,
    first: &Message,
    comment: Option<u64>,
) -> Request {
    let mut request = start_request(WorkspaceId(uuid::Uuid::nil()), start, first);
    request.path = format!("/api/sessions/{session}/factory/resume");
    if let (Some(comment), Some(body)) = (comment, request.body.as_mut()) {
        body["comment"] = comment.into();
    }
    request
}

fn resumed_request(session: SessionId, run: &foundry_proto::factory::RunId) -> Request {
    Request {
        path: format!("/api/sessions/{session}/factory/resumed"),
        body: Some(serde_json::json!({ "run": run.to_string() })),
    }
}

fn gate_start_request(workspace: WorkspaceId, start: &GateStart, first: &Message) -> Request {
    let mut body = serde_json::json!({
        "project": start.project,
        "model": start.model,
        "effort": start.effort,
        "message": message_json(first),
    });
    if let Some(run) = &start.run {
        body["run"] = run.to_string().into();
    }
    Request {
        path: format!("/api/workspaces/{workspace}/factory/session"),
        body: Some(body),
    }
}

fn send_request(session: SessionId, message: &Message, only_if_prompts: Option<u64>) -> Request {
    Request {
        path: format!("/api/sessions/{session}/factory/message"),
        body: Some(serde_json::json!({
            "message": message_json(message),
            "only_if_prompts": only_if_prompts,
        })),
    }
}

fn turn_request(session: SessionId, n: u64) -> Request {
    Request {
        path: format!("/api/sessions/{session}/factory/turn"),
        body: Some(serde_json::json!({ "turn": n })),
    }
}

fn tail_request(terminal: TerminalId) -> Request {
    Request {
        path: format!("/api/terminals/{terminal}/tail"),
        body: None,
    }
}

fn file_request(workspace: WorkspaceId, file: FactoryFile, commit: &str) -> Request {
    Request {
        path: format!("/api/workspaces/{workspace}/factory/file"),
        body: Some(serde_json::json!({
            "path": file.path(),
            "commit": commit,
        })),
    }
}

fn review_start_request(workspace: WorkspaceId, start: &ReviewStart) -> Request {
    Request {
        path: format!("/api/workspaces/{workspace}/factory/review"),
        body: Some(serde_json::json!({
            "project": start.project,
            "model": start.model,
            "effort": start.effort,
            "review": start.review,
        })),
    }
}

fn review_state_request(workspace: WorkspaceId, commit: &str) -> Request {
    Request {
        path: format!("/api/workspaces/{workspace}/factory/review/state"),
        body: Some(serde_json::json!({ "commit": commit })),
    }
}

fn arbiter_start_request(workspace: WorkspaceId, start: &RulingStart) -> Request {
    Request {
        path: format!("/api/workspaces/{workspace}/factory/arbiter"),
        body: Some(serde_json::to_value(start).unwrap_or_default()),
    }
}

fn arbiter_state_request(workspace: WorkspaceId, commit: &str) -> Request {
    Request {
        path: format!("/api/workspaces/{workspace}/factory/arbiter/state"),
        body: Some(serde_json::json!({ "commit": commit })),
    }
}

fn arbiter_stop_request(workspace: WorkspaceId) -> Request {
    Request {
        path: format!("/api/workspaces/{workspace}/factory/arbiter/stop"),
        body: None,
    }
}

fn arbiter_stop_read(answer: &Answer) -> Result<RulingStop, WorkerError> {
    decoded::<RulingStopRead>(answer, "a ruling stop").map(|read| read.stop)
}

fn arbiter_state_read(answer: &Answer) -> Result<RulingRead, WorkerError> {
    let read = decoded::<RulingRead>(answer, "a ruling state")?;
    Ok(RulingRead {
        result: read.result.map(|result| crate::secrets::redact(&result)),
        transcript: read.transcript.map(|path| crate::secrets::redact(&path)),
        ..read
    })
}

fn council_start_request(workspace: WorkspaceId, start: &CouncilReviewStart) -> Request {
    Request {
        path: format!("/api/workspaces/{workspace}/factory/council"),
        body: Some(serde_json::to_value(start).unwrap_or_default()),
    }
}

fn council_state_request(workspace: WorkspaceId, run: &str, head: &str) -> Request {
    Request {
        path: format!("/api/workspaces/{workspace}/factory/council/state"),
        body: Some(serde_json::json!({ "run": run, "commit": head })),
    }
}

fn council_stop_request(workspace: WorkspaceId) -> Request {
    Request {
        path: format!("/api/workspaces/{workspace}/factory/council/stop"),
        body: None,
    }
}

fn council_state_read(answer: &Answer) -> Result<CouncilReviewRead, WorkerError> {
    decoded(answer, "a council review state").map(CouncilReviewRead::redacted)
}

fn director_start_request(workspace: WorkspaceId, start: &DirectorStart) -> Request {
    Request {
        path: format!("/api/workspaces/{workspace}/factory/director"),
        body: Some(serde_json::to_value(start).unwrap_or_default()),
    }
}

fn director_state_request(workspace: WorkspaceId, run: &str, commit: &str) -> Request {
    Request {
        path: format!("/api/workspaces/{workspace}/factory/director/state"),
        body: Some(serde_json::json!({ "run": run, "commit": commit })),
    }
}

fn director_state_read(answer: &Answer) -> Result<DirectorRead, WorkerError> {
    let read = decoded::<DirectorRead>(answer, "a director state")?;
    let state = match read.state {
        DirectorState::Done { result } => DirectorState::Done {
            result: match result {
                DirectorResult::Answer {
                    text,
                    citations,
                    learnings,
                    transcript,
                } => DirectorResult::Answer {
                    text: redact(&text),
                    transcript: transcript.map(|path| redact(&path)),
                    citations: citations
                        .into_iter()
                        .map(|cited| match cited {
                            DirectorCitation::Read(path) => DirectorCitation::Read(redact(&path)),
                            DirectorCitation::Unknown(_) => {
                                DirectorCitation::Unknown(serde_json::Value::Null)
                            }
                            other => other,
                        })
                        .collect(),
                    learnings: learnings
                        .into_iter()
                        .map(|learning| foundry_proto::factory::DirectorLearning {
                            text: redact(&learning.text),
                            ..learning
                        })
                        .collect(),
                },
                DirectorResult::Person { reason } => DirectorResult::Person {
                    reason: redact(&reason),
                },
                DirectorResult::Council {
                    question,
                    choices,
                    leaning,
                    why,
                } => DirectorResult::Council {
                    question: redact(&question),
                    choices: choices.iter().map(|choice| redact(choice)).collect(),
                    leaning,
                    why: redact(&why),
                },
                other @ (DirectorResult::Failed { .. } | DirectorResult::Unknown) => other,
            },
        },
        other => other,
    };
    Ok(DirectorRead { state, ..read })
}

fn release_manager_start_request(workspace: WorkspaceId, start: &ReleaseManagerStart) -> Request {
    Request {
        path: format!("/api/workspaces/{workspace}/factory/release-manager"),
        body: Some(serde_json::to_value(start).unwrap_or_default()),
    }
}

fn release_manager_state_request(workspace: WorkspaceId, commit: &str) -> Request {
    Request {
        path: format!("/api/workspaces/{workspace}/factory/release-manager/state"),
        body: Some(serde_json::json!({ "commit": commit })),
    }
}

fn release_manager_stop_request(workspace: WorkspaceId) -> Request {
    Request {
        path: format!("/api/workspaces/{workspace}/factory/release-manager/stop"),
        body: None,
    }
}

fn base_merge_request(workspace: WorkspaceId, base: &str) -> Request {
    Request {
        path: format!("/api/workspaces/{workspace}/factory/merge-base"),
        body: Some(serde_json::json!({ "base": base })),
    }
}

fn redacted(order: Vec<Placed>) -> Vec<Placed> {
    let hide = |placed: Placed| Placed {
        why: redact(&placed.why),
        ..placed
    };
    order.into_iter().map(hide).collect()
}

fn release_manager_state_read(answer: &Answer) -> Result<ReleaseManagerRead, WorkerError> {
    let read = decoded::<ReleaseManagerRead>(answer, "a release manager state")?;
    let state = match read.state {
        ReleaseManagerState::Done { result } => ReleaseManagerState::Done {
            result: match result {
                ReleaseManagerResult::Order { order } => ReleaseManagerResult::Order {
                    order: redacted(order),
                },
                ReleaseManagerResult::Noted { reply, order, why } => ReleaseManagerResult::Noted {
                    reply: reply.map(|reply| redact(&reply)),
                    order: redacted(order),
                    why: redact(&why),
                },
                ReleaseManagerResult::NoAnswer { why } => {
                    ReleaseManagerResult::NoAnswer { why: redact(&why) }
                }
                ReleaseManagerResult::Unknown => ReleaseManagerResult::Unknown,
            },
        },
        other => other,
    };
    Ok(ReleaseManagerRead { state, ..read })
}

const LAST_MESSAGES_FOR: Duration = Duration::from_secs(10);
const MESSAGE_FOR: Duration = Duration::from_secs(10);
const REVIEW_WHY_CHARS: usize = 200;

fn review_state_read(answer: &Answer) -> Result<ReviewRead, WorkerError> {
    let read = decoded::<ReviewRead>(answer, "a review state")?;
    let shown = |why: String| -> String {
        crate::secrets::redact(&why)
            .chars()
            .take(REVIEW_WHY_CHARS)
            .collect()
    };
    Ok(ReviewRead {
        state: read.state,
        why: read.why.map(shown),
        posted: read.posted,
    })
}

fn file_read(answer: &Answer) -> Result<FileRead, WorkerError> {
    decoded(answer, "a file read")
}

fn end_request(workspace: WorkspaceId) -> Request {
    Request {
        path: format!("/api/workspaces/{workspace}/factory/end"),
        body: None,
    }
}

/// Where a forced archive of a workspace is run, from the owner its record names.
#[derive(Debug, PartialEq, Eq)]
enum ArchiveAt {
    /// The record has not reached this machine: asked again next pass, never taken as done.
    NotKnown,
    /// This machine owns the workspace: P1's archive runs here.
    Here,
    /// Carried to the owner.
    Owner(MachineId),
}

fn archive_at(owner: Option<MachineId>, me: MachineId) -> ArchiveAt {
    match owner {
        None => ArchiveAt::NotKnown,
        Some(owner) if owner == me => ArchiveAt::Here,
        Some(owner) => ArchiveAt::Owner(owner),
    }
}

/// P1's archive route, forced, as a carried call to the workspace's owner sends it.
fn archive_request(workspace: WorkspaceId) -> Request {
    Request {
        path: format!("/api/workspaces/{workspace}/archive"),
        body: Some(serde_json::json!({ "force": true })),
    }
}

pub struct FleetThreads {
    worker: FleetWorker,
    book: Arc<Book>,
}

impl FleetThreads {
    pub fn new(reach: Reach, runtime: tokio::runtime::Handle, book: Arc<Book>) -> Self {
        Self {
            worker: FleetWorker::new(reach, runtime),
            book,
        }
    }

    fn ask(&self, machine: MachineId, call: &str, body: Value) -> Result<Answer, WorkerError> {
        thread_answered(self.worker.answered(Request {
            path: thread_path(machine, call),
            body: Some(body),
        })?)
    }

    fn started(&self, machine: MachineId, body: Value) -> Result<ThreadSession, WorkerError> {
        thread_answer(&self.ask(machine, "start", body)?)
    }
}

fn thread_path(machine: MachineId, call: &str) -> String {
    format!("/api/machines/{machine}/director-thread/{call}")
}

fn thread_answered(answer: Answer) -> Result<Answer, WorkerError> {
    if success(&answer) {
        return Ok(answer);
    }
    let said = reason(&answer);
    Err(match answer.status {
        _ if refused_for(&answer, SANDBOX_REFUSED) => WorkerError::Held(said),
        409 => WorkerError::Held(said),
        404 | 410 => WorkerError::Gone(said),
        _ => WorkerError::Failed(said),
    })
}

fn thread_answer<T: serde::de::DeserializeOwned>(answer: &Answer) -> Result<T, WorkerError> {
    serde_json::from_slice(&answer.body).map_err(|_| {
        WorkerError::Failed("the machine's answer is not the one this call has".into())
    })
}

fn speaks_sight(protocols: &BTreeMap<MachineId, u16>, machine: MachineId) -> bool {
    protocols
        .get(&machine)
        .is_some_and(|speaks| *speaks >= DIRECTOR_SIGHT_SINCE)
}

fn too_old_to_ask(
    settings: &SharedSettings,
    protocols: &BTreeMap<MachineId, u16>,
) -> Option<String> {
    too_old(settings, COUNCIL_ASK_SINCE, |machine| {
        protocols.get(&machine).copied()
    })
}

impl FleetThreads {
    fn council(
        &self,
        machine: MachineId,
        step: &str,
        body: Value,
    ) -> Result<QuestionRead, WorkerError> {
        let answer = self.ask(machine, &format!("question/{step}"), body)?;
        thread_answer(&answer)
    }
}

impl ThreadSessions for FleetThreads {
    fn takes_sight(&self, machine: MachineId) -> bool {
        speaks_sight(&self.worker.reach.peers.protocols(), machine)
    }

    fn place(&self, kind: ThreadKind) -> Result<MachineId, NotPlaced> {
        let Reach { store, peers, .. } = &self.worker.reach;
        let me = peers.me();
        let online = peers.online();
        let read = {
            let store = lock(store);
            StoreView::read(&store, me, online, BTreeMap::new())
                .and_then(|view| Ok((view, store.settings()?)))
        };
        let (view, settings) = read.map_err(|error| NotPlaced {
            reason: redact(&format!("the store could not be read: {error}")),
            paused: false,
        })?;
        self.book
            .place_thread(&view, &settings, me, kind == ThreadKind::HandOff)
            .map_err(|refused| NotPlaced {
                reason: refused.reasons.join("; "),
                paused: refused.paused,
            })
    }

    fn start(&self, machine: MachineId, start: ThreadStart) -> Result<ThreadSession, WorkerError> {
        if start.kind == ThreadKind::Conversation {
            return self.started(machine, serde_json::json!({ "start": start }));
        }
        if !self.book.starting_thread(machine) {
            return Err(WorkerError::Failed(format!(
                "no gate slot was taken for a hand-off on machine {machine}"
            )));
        }
        let workspace = WorkspaceId::random();
        let body = serde_json::json!({ "workspace": workspace, "start": start });
        let started = self.started(machine, body);
        match &started {
            Ok(session) => self
                .book
                .thread_started(machine, session.workspace, session.session),
            Err(_) => {
                let body = serde_json::json!({ "kind": start.kind, "workspace": workspace });
                if let Err(error) = self.ask(machine, "end", body) {
                    tracing::debug!(%machine, %workspace, %error, "a hand-off that did not start was not ended");
                }
                self.book.thread_not_started(machine);
            }
        }
        started
    }

    fn send(
        &self,
        session: &ThreadSession,
        files: Vec<ThreadFile>,
        line: String,
    ) -> Result<(), WorkerError> {
        let body = serde_json::json!({ "session": session, "files": files, "line": line });
        self.ask(session.machine, "send", body).map(drop)
    }

    fn read(&self, session: &ThreadSession) -> Result<ThreadRead, WorkerError> {
        let body = serde_json::json!({ "session": session });
        let read = self
            .ask(session.machine, "read", body)
            .and_then(|answer| thread_answer::<ThreadRead>(&answer));
        let over = match &read {
            Ok(read) => matches!(read.state, ThreadState::Ended { .. }),
            Err(error) => matches!(error, WorkerError::Gone(_)),
        };
        if over {
            self.book.thread_ended(session.session);
        }
        read
    }

    fn end(&self, session: &ThreadSession) -> Result<(), WorkerError> {
        let body = serde_json::json!({
            "kind": session.kind,
            "workspace": session.workspace,
            "session": session.session,
        });
        let ended = self.ask(session.machine, "end", body).map(drop);
        self.book.thread_ended(session.session);
        ended
    }

    fn last_messages(
        &self,
        machine: MachineId,
        sessions: &[SessionId],
    ) -> Result<LastMessages, WorkerError> {
        let asked = self.worker.call_within(
            LAST_MESSAGES_FOR,
            Request {
                path: thread_path(machine, "last-messages"),
                body: Some(serde_json::json!({ "sessions": sessions })),
            },
        );
        thread_answer(&thread_answered(asked?)?)
    }

    fn message(&self, machine: MachineId, ask: &MessageAsk) -> Told {
        let request = Request {
            path: thread_path(machine, "message"),
            body: Some(serde_json::json!(ask)),
        };
        let asked = self.worker.runtime.block_on(async {
            tokio::time::timeout(MESSAGE_FOR, self.worker.sent(&request)).await
        });
        match asked {
            Err(_) => Told::MaybeSent("Its machine did not answer in time.".to_owned()),
            Ok(Err(error)) => {
                let said = redact(&error.to_string());
                match error {
                    CallError::NotListed(_) | CallError::Older(_) => Told::Refused(said),
                    CallError::Offline(_) | CallError::Down(_) | CallError::Refused(_) => {
                        Told::NotSent(said)
                    }
                    CallError::Lost(_) | CallError::Unread(_) => Told::MaybeSent(said),
                }
            }
            Ok(Ok(answer)) => thread_answered(answer)
                .and_then(|answer| thread_answer(&answer))
                .map_or_else(
                    |error| Told::MaybeSent(redact(&error.to_string())),
                    Told::Read,
                ),
        }
    }

    fn place_question(&self, project: ProjectId) -> QuestionPlace {
        let Reach { store, peers, .. } = &self.worker.reach;
        let me = peers.me();
        let online = peers.online();
        let protocols = peers.protocols();
        let read = {
            let store = lock(store);
            StoreView::read(&store, me, online, BTreeMap::new())
                .and_then(|view| Ok((view, store.settings()?)))
        };
        let (view, settings) = match read {
            Ok(read) => read,
            Err(error) => {
                let said = format!("the store could not be read: {error}");
                return QuestionPlace::Waits(redact(&said));
            }
        };
        if let Some(old) = too_old_to_ask(&settings, &protocols) {
            return QuestionPlace::Never(old);
        }
        self.book.place_question(&view, &settings, project)
    }

    fn hold_question(&self, machine: Option<MachineId>) {
        self.book.hold_question(machine);
    }

    fn ask_council(
        &self,
        machine: MachineId,
        start: &QuestionStart,
    ) -> Result<QuestionRead, WorkerError> {
        self.council(machine, "start", serde_json::json!(start))
    }

    fn council_read(
        &self,
        machine: MachineId,
        ask: &QuestionAsk,
    ) -> Result<QuestionRead, WorkerError> {
        self.council(machine, "read", serde_json::json!(ask))
    }

    fn council_stop(
        &self,
        machine: MachineId,
        ask: &QuestionAsk,
    ) -> Result<QuestionRead, WorkerError> {
        self.council(machine, "stop", serde_json::json!(ask))
    }
}

impl FleetWorker {
    /// A `POST` of `body` to the worker route `path`, answered by its owner.
    fn call(&self, request: Request) -> Result<Answer, CallError> {
        self.runtime.block_on(self.sent(&request))
    }

    async fn sent(&self, request: &Request) -> Result<Answer, CallError> {
        let bytes = request
            .body
            .as_ref()
            .map(|body| body.to_string().into_bytes())
            .unwrap_or_default();
        self.reach.carrier.call(&request.path, &bytes).await
    }

    fn call_within(&self, time: Duration, request: Request) -> Result<Answer, WorkerError> {
        self.runtime
            .block_on(async { tokio::time::timeout(time, self.sent(&request)).await })
            .map_err(|_| WorkerError::Unreachable("its machine did not answer in time".into()))?
            .map_err(|error| not_answered(&error))
    }

    fn answered(&self, request: Request) -> Result<Answer, WorkerError> {
        self.call(request).map_err(|error| not_answered(&error))
    }
}

impl Worker for FleetWorker {
    fn create(&self, target: Target, request: CreateWorkspace) -> Result<WorkspaceId, WorkerError> {
        let machine = fleet_machine(target)?;
        let answer = self.answered(create_request(machine, &request))?;
        created_id(&answer).map(WorkspaceId)
    }

    fn start_session(
        &self,
        workspace: WorkspaceId,
        start: FactoryStart,
        first: Message,
    ) -> Result<SessionId, WorkerError> {
        let answer = self.answered(start_request(workspace, &start, &first))?;
        created_id(&answer).map(SessionId)
    }

    fn factory_file(
        &self,
        workspace: WorkspaceId,
        file: FactoryFile,
        commit: &str,
    ) -> Result<FileRead, WorkerError> {
        let answer = self.answered(file_request(workspace, file, commit))?;
        file_read(&answer)
    }

    fn start_review(&self, workspace: WorkspaceId, start: ReviewStart) -> Result<(), WorkerError> {
        let answer = self.answered(review_start_request(workspace, &start))?;
        accepted(&answer)
    }

    fn review_state(
        &self,
        workspace: WorkspaceId,
        commit: &str,
    ) -> Result<ReviewRead, WorkerError> {
        let answer = self.answered(review_state_request(workspace, commit))?;
        review_state_read(&answer)
    }

    fn start_arbiter(&self, workspace: WorkspaceId, start: RulingStart) -> Result<(), WorkerError> {
        let answer = self.answered(arbiter_start_request(workspace, &start))?;
        accepted(&answer)
    }

    fn arbiter_state(
        &self,
        workspace: WorkspaceId,
        commit: &str,
    ) -> Result<RulingRead, WorkerError> {
        let answer = self.answered(arbiter_state_request(workspace, commit))?;
        arbiter_state_read(&answer)
    }

    fn stop_arbiter(&self, workspace: WorkspaceId) -> Result<RulingStop, WorkerError> {
        let answer = self.answered(arbiter_stop_request(workspace))?;
        arbiter_stop_read(&answer)
    }

    fn start_council(
        &self,
        workspace: WorkspaceId,
        start: CouncilReviewStart,
    ) -> Result<(), WorkerError> {
        let answer = self.answered(council_start_request(workspace, &start))?;
        accepted(&answer)
    }

    fn council_state(
        &self,
        workspace: WorkspaceId,
        run: &str,
        head: &str,
    ) -> Result<CouncilReviewRead, WorkerError> {
        let answer = self.answered(council_state_request(workspace, run, head))?;
        council_state_read(&answer)
    }

    fn stop_council(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        let answer = self.answered(council_stop_request(workspace))?;
        accepted(&answer)
    }

    fn start_director(
        &self,
        workspace: WorkspaceId,
        start: DirectorStart,
    ) -> Result<(), WorkerError> {
        let answer = self.answered(director_start_request(workspace, &start))?;
        accepted(&answer)
    }

    fn director_state(
        &self,
        workspace: WorkspaceId,
        run: &str,
        commit: &str,
    ) -> Result<DirectorRead, WorkerError> {
        let answer = self.answered(director_state_request(workspace, run, commit))?;
        director_state_read(&answer)
    }

    fn start_release_manager(
        &self,
        workspace: WorkspaceId,
        start: ReleaseManagerStart,
    ) -> Result<(), WorkerError> {
        let answer = self.answered(release_manager_start_request(workspace, &start))?;
        accepted(&answer)
    }

    fn release_manager_state(
        &self,
        workspace: WorkspaceId,
        commit: &str,
    ) -> Result<ReleaseManagerRead, WorkerError> {
        let answer = self.answered(release_manager_state_request(workspace, commit))?;
        release_manager_state_read(&answer)
    }

    fn stop_release_manager(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        let answer = self.answered(release_manager_stop_request(workspace))?;
        accepted(&answer)
    }

    fn merge_base(&self, workspace: WorkspaceId, base: &str) -> Result<BaseMerge, WorkerError> {
        base_merge_read(&self.answered(base_merge_request(workspace, base))?)
    }

    fn start_gate_session(
        &self,
        workspace: WorkspaceId,
        start: GateStart,
        first: Message,
    ) -> Result<SessionId, WorkerError> {
        let answer = self.answered(gate_start_request(workspace, &start, &first))?;
        created_id(&answer).map(SessionId)
    }

    fn send(
        &self,
        session: SessionId,
        message: Message,
        only_if_prompts: Option<u64>,
    ) -> Result<u64, SendRefused> {
        sent(self.call(send_request(session, &message, only_if_prompts)))
    }

    fn already_resumed(
        &self,
        session: SessionId,
        run: &foundry_proto::factory::RunId,
    ) -> Result<Option<Resumed>, ResumeRefused> {
        already_resumed_answer(self.call(resumed_request(session, run)))
    }

    fn resume_session(
        &self,
        session: SessionId,
        start: FactoryStart,
        first: Message,
        comment: Option<u64>,
    ) -> Result<Resumed, ResumeRefused> {
        let request = resume_request(session, &start, &first, comment);
        resumed_by(self.call(request), comment)
    }

    fn turn(&self, session: SessionId, n: u64) -> Result<TurnText, WorkerError> {
        let answer = self.answered(turn_request(session, n))?;
        turn_read(&answer)
    }

    fn tail(&self, terminal: TerminalId) -> Result<String, WorkerError> {
        let answer = self.answered(tail_request(terminal))?;
        if !success(&answer) {
            return Err(WorkerError::Failed(reason(&answer)));
        }
        let text = String::from_utf8_lossy(&answer.body);
        Ok(crate::tail::tail_bytes(&text, TAIL_LIMIT).to_owned())
    }

    fn end_sessions(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        let answer = self
            .call(end_request(workspace))
            .map_err(|error| end_not_answered(&error))?;
        done(&answer, workspace)
    }

    fn archive(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        let reach = self.reach.clone();
        self.runtime.block_on(async move {
            let store = reach.store.clone();
            let owner = tokio::task::spawn_blocking(move || {
                lock(&store)
                    .workspace(workspace)
                    .map(|record| record.map(|record| record.owner))
            })
            .await
            .map_err(|e| WorkerError::Failed(format!("the store read did not finish: {e}")))?
            .map_err(|e| {
                WorkerError::Failed(redact(&format!("the store could not be read: {e}")))
            })?;
            match archive_at(owner, reach.peers.me()) {
                ArchiveAt::NotKnown => Err(not_known(workspace)),
                ArchiveAt::Here => archived_here(reach.workspaces.archive(workspace, true).await),
                ArchiveAt::Owner(owner) => {
                    let request = archive_request(workspace);
                    let body = request.body.map(|b| b.to_string()).unwrap_or_default();
                    let answer = reach
                        .peers
                        .call(
                            owner,
                            &request.path,
                            Some("application/json"),
                            body.as_bytes(),
                        )
                        .await
                        .map_err(|error| not_answered(&error))?;
                    done(&answer, workspace)
                }
            }
        })
    }

    fn advance(&self, _workspace: WorkspaceId) -> Result<(), WorkerError> {
        Ok(())
    }

    fn rest(&self, _workspace: WorkspaceId) -> Result<(), WorkerError> {
        Ok(())
    }

    fn wake(&self, _workspace: WorkspaceId) -> Result<(), WorkerError> {
        Ok(())
    }

    fn keep(&self, _workspace: WorkspaceId) -> Result<(), WorkerError> {
        Ok(())
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use axum::body::Bytes;

    use super::*;

    fn answer(status: u16, body: &str) -> Answer {
        Answer {
            status,
            body: Bytes::copy_from_slice(body.as_bytes()),
        }
    }

    #[test]
    fn a_forced_archive_runs_here_for_this_machines_workspace_and_is_carried_to_any_other_owner() {
        let me = MachineId(uuid::Uuid::from_u128(1));
        let other = MachineId(uuid::Uuid::from_u128(2));
        assert_eq!(archive_at(Some(me), me), ArchiveAt::Here);
        assert_eq!(archive_at(Some(other), me), ArchiveAt::Owner(other));
        assert_eq!(
            archive_at(None, me),
            ArchiveAt::NotKnown,
            "a workspace whose record has not come is not taken as archived"
        );
    }

    #[test]
    fn a_call_that_never_reached_its_machine_is_unreachable_and_one_it_refused_is_failed() {
        for error in [
            CallError::Offline("mac".into()),
            CallError::Down("mac".into()),
            CallError::Lost("mac".into()),
            CallError::Refused("the owner is not known yet".into()),
        ] {
            assert!(
                matches!(not_answered(&error), WorkerError::Unreachable(_)),
                "{error}"
            );
        }
        for error in [
            CallError::NotListed(MachineId(uuid::Uuid::from_u128(7))),
            CallError::Older("mac".into()),
        ] {
            assert!(
                matches!(not_answered(&error), WorkerError::Failed(_)),
                "{error}"
            );
        }
    }

    #[test]
    fn a_create_or_a_start_answers_its_id_also_beside_an_error() {
        let id = uuid::Uuid::from_u128(0x55);
        assert_eq!(
            created_id(&answer(201, &format!(r#"{{"id":"{id}"}}"#))).unwrap(),
            id
        );
        assert_eq!(
            created_id(&answer(201, &format!(r#"{{"id":"{id}","error":"setup"}}"#))).unwrap(),
            id
        );
        assert_eq!(
            created_id(&answer(200, &format!(r#"{{"id":"{id}"}}"#))).unwrap(),
            id
        );
        let refused = created_id(&answer(422, r#"{"error":"no token for x"}"#)).unwrap_err();
        assert_eq!(refused, WorkerError::Failed("no token for x".into()));
        assert!(matches!(
            created_id(&answer(201, "not json")),
            Err(WorkerError::Failed(_))
        ));
    }

    mod skills_hub {
        use super::*;

        #[test]
        fn a_start_refused_for_a_hub_with_no_factory_build_fails_with_the_machine_s_words() {
            let said = serde_json::json!({
                "error": "this machine's skills hub has no factory-build"
            })
            .to_string();
            assert_eq!(
                created_id(&answer(503, &said)),
                Err(WorkerError::Failed(
                    "this machine's skills hub has no factory-build".into()
                ))
            );
        }
    }

    mod sandbox {
        use super::*;
        use crate::factory::held::SANDBOX_REFUSED;
        use crate::sandbox::SANDBOX_REASON;

        #[test]
        fn a_start_refused_for_the_sandbox_is_held_with_the_machine_s_words() {
            let said = serde_json::json!({ "error": SANDBOX_REASON, "reason": SANDBOX_REFUSED })
                .to_string();
            assert_eq!(
                created_id(&answer(503, &said)),
                Err(WorkerError::Held(SANDBOX_REASON.into()))
            );
        }

        #[test]
        fn a_refusal_with_another_reason_or_none_is_failed() {
            for said in [
                serde_json::json!({ "error": SANDBOX_REASON }),
                serde_json::json!({ "error": SANDBOX_REASON, "reason": "no_account" }),
            ] {
                assert_eq!(
                    created_id(&answer(503, &said.to_string())),
                    Err(WorkerError::Failed(SANDBOX_REASON.into())),
                    "{said}"
                );
            }
        }
    }

    #[test]
    fn a_send_answers_the_count_or_the_refusal_with_its_reason() {
        assert_eq!(sent(Ok(answer(200, r#"{"prompts":3}"#))), Ok(3));
        assert_eq!(
            sent(Ok(answer(409, r#"{"error":"x","reason":"not_idle"}"#))),
            Err(SendRefused::NotIdle)
        );
        assert_eq!(
            sent(Ok(answer(
                409,
                r#"{"error":"x","reason":"count_rose","now":5}"#
            ))),
            Err(SendRefused::CountRose { now: 5 })
        );
        assert_eq!(
            sent(Ok(answer(
                409,
                r#"{"error":"x","reason":"no_such_session"}"#
            ))),
            Err(SendRefused::NoSuchSession)
        );
        assert_eq!(
            sent(Ok(answer(
                409,
                r#"{"error":"x","reason":"body_without_path"}"#
            ))),
            Err(SendRefused::BodyWithoutPath)
        );
        assert_eq!(
            sent(Ok(answer(
                409,
                r#"{"error":"x","reason":"secrets_unreadable"}"#
            ))),
            Err(SendRefused::SecretsUnreadable)
        );
        assert_eq!(
            sent(Ok(answer(
                409,
                r#"{"error":"typed?","reason":"failed","prompts":2}"#
            ))),
            Err(SendRefused::Failed {
                reason: "typed?".into(),
                prompts: Some(2)
            })
        );
        // A call that did not reach the machine typed nothing that a count could guard.
        assert!(matches!(
            sent(Err(CallError::Lost("mac".into()))),
            Err(SendRefused::Failed { prompts: None, .. })
        ));
        assert!(matches!(
            sent(Ok(answer(500, "boom"))),
            Err(SendRefused::Failed { prompts: None, .. })
        ));
    }

    #[test]
    fn every_send_refusal_reads_back_as_the_refusal_it_was() {
        let refusals = [
            SendRefused::NotIdle,
            SendRefused::CountRose { now: 5 },
            SendRefused::NoSuchSession,
            SendRefused::BodyWithoutPath,
            SendRefused::SecretsUnreadable,
            SendRefused::Failed {
                reason: "https://u:secret@example.com/x".into(),
                prompts: Some(2),
            },
            SendRefused::Failed {
                reason: "the count was not read".into(),
                prompts: None,
            },
        ];
        for refused in refusals {
            let written = serde_json::to_vec(&NotSent::from(&refused)).unwrap();
            let read = sent(Ok(Answer {
                status: 409,
                body: Bytes::from(written),
            }));
            match &refused {
                SendRefused::Failed { prompts, .. } => assert_eq!(
                    read,
                    Err(SendRefused::Failed {
                        reason: redact(&refused.to_string()),
                        prompts: *prompts,
                    })
                ),
                _ => assert_eq!(read, Err(refused)),
            }
        }
    }

    #[test]
    fn a_refusal_that_does_not_read_as_one_is_failed_with_no_count() {
        for body in [
            r#"{"error":"x","reason":"rate_limited"}"#,
            r#"{"error":"x","reason":"count_rose"}"#,
            r#"{"error":"x","reason":"count_rose","now":-1}"#,
            r#"{"error":"x","reason":"failed","prompts":"2"}"#,
            r#"{"error":"x"}"#,
        ] {
            assert_eq!(
                sent(Ok(answer(409, body))),
                Err(SendRefused::Failed {
                    reason: "x".into(),
                    prompts: None
                }),
                "{body}"
            );
        }
        for body in [r#"{"reason":"not_idle"}"#, "boom"] {
            assert!(
                matches!(
                    sent(Ok(answer(409, body))),
                    Err(SendRefused::Failed { prompts: None, .. })
                ),
                "{body}"
            );
        }
    }

    #[test]
    fn a_sent_answer_that_names_no_count_is_failed_with_no_count() {
        for body in ["{}", r#"{"prompts":"3"}"#, r#"{"prompts":-1}"#, "boom"] {
            assert_eq!(
                sent(Ok(answer(200, body))),
                Err(SendRefused::Failed {
                    reason: "the machine's answer names no count".into(),
                    prompts: None
                }),
                "{body}"
            );
        }
    }

    mod turn_api_error {
        use super::*;

        #[test]
        fn a_turn_read_keeps_the_api_error_the_owner_names() {
            let read = turn_read(&answer(
                200,
                r#"{"message":"API Error: Request rejected (429)","question":null,"api_error":"rate_limit"}"#,
            ));
            assert_eq!(
                read.unwrap(),
                TurnText {
                    message: "API Error: Request rejected (429)".into(),
                    question: None,
                    api_error: Some("rate_limit".into()),
                }
            );
        }

        #[test]
        fn an_owner_on_an_older_release_that_names_none_is_read_as_none() {
            let read = turn_read(&answer(200, r#"{"message":"working","question":"which?"}"#));
            assert_eq!(read.unwrap().api_error, None);
        }
    }

    #[test]
    fn a_turn_not_written_yet_is_asked_again_and_only_a_gone_one_is_not_written() {
        let read = turn_read(&answer(
            200,
            r#"{"message":"FACTORY-DONE: x","question":null}"#,
        ));
        assert_eq!(
            read.unwrap(),
            TurnText {
                message: "FACTORY-DONE: x".into(),
                question: None,
                api_error: None,
            }
        );
        assert!(matches!(
            turn_read(&answer(404, r#"{"error":"not yet"}"#)),
            Err(WorkerError::Unreachable(_))
        ));
        assert_eq!(
            turn_read(&answer(410, r#"{"error":"will not be written"}"#)),
            Err(WorkerError::NotWritten("will not be written".into()))
        );
        for status in [500, 502, 503] {
            assert_eq!(
                turn_read(&answer(status, r#"{"error":"store"}"#)),
                Err(WorkerError::Failed("store".into())),
                "{status}"
            );
        }
    }

    #[test]
    fn an_end_or_an_archive_is_done_on_2xx_and_keeps_the_owner_s_words_otherwise() {
        let id = WorkspaceId(uuid::Uuid::from_u128(0x77));
        assert_eq!(done(&answer(204, ""), id), Ok(()));
        let unknown = WorkspaceError::Unknown(id).to_string();
        let said = serde_json::json!({ "error": unknown }).to_string();
        assert_eq!(
            done(&answer(404, &said), id),
            Err(WorkerError::Gone(unknown))
        );
        assert_eq!(reason(&answer(500, "plain words")), "plain words");
    }

    mod gone_and_not_routed {
        use super::*;

        fn id(n: u128) -> WorkspaceId {
            WorkspaceId(uuid::Uuid::from_u128(n))
        }

        fn not_found(said: &str) -> Answer {
            answer(404, &serde_json::json!({ "error": said }).to_string())
        }

        #[test]
        fn a_404_that_says_the_named_workspace_is_unknown_is_gone() {
            let named = id(0x10);
            let said = WorkspaceError::Unknown(named).to_string();
            assert_eq!(
                done(&not_found(&said), named),
                Err(WorkerError::Gone(said.clone()))
            );
            assert_eq!(
                WorkerError::Gone(said.clone()).to_string(),
                WorkerError::Failed(said).to_string()
            );
        }

        #[test]
        fn a_404_with_any_other_reason_is_still_failed() {
            let named = id(0x10);
            let other = WorkspaceError::Unknown(id(0x11)).to_string();
            assert_eq!(
                done(&not_found(&other), named),
                Err(WorkerError::Failed(other))
            );
            let near = format!("{} again", WorkspaceError::Unknown(named));
            assert_eq!(
                done(&not_found(&near), named),
                Err(WorkerError::Failed(near))
            );
            assert_eq!(
                done(&not_found("no workspace here"), named),
                Err(WorkerError::Failed("no workspace here".into()))
            );
            let unknown = WorkspaceError::Unknown(named).to_string();
            let said = serde_json::json!({ "error": unknown }).to_string();
            assert_eq!(
                done(&answer(422, &said), named),
                Err(WorkerError::Failed(unknown))
            );
        }

        #[test]
        fn an_archive_whose_owner_is_not_known_is_not_routed_with_today_s_words() {
            let named = id(0x12);
            assert_eq!(
                archive_at(None, MachineId(uuid::Uuid::from_u128(1))),
                ArchiveAt::NotKnown
            );
            let not_known = not_known(named);
            assert_eq!(
                not_known,
                WorkerError::NotRouted(format!(
                    "the record of workspace {named} has not reached this machine yet"
                ))
            );
            assert_eq!(
                not_known.to_string(),
                WorkerError::Unreachable(format!(
                    "the record of workspace {named} has not reached this machine yet"
                ))
                .to_string()
            );
        }

        #[test]
        fn an_archive_here_of_an_unknown_workspace_is_gone_and_any_other_refusal_is_failed() {
            let named = id(0x13);
            assert_eq!(archived_here(Ok(())), Ok(()));
            assert_eq!(
                archived_here(Err(WorkspaceError::Unknown(named))),
                Err(WorkerError::Gone(
                    WorkspaceError::Unknown(named).to_string()
                ))
            );
            let other = WorkspaceError::UnknownProject(foundry_proto::ids::ProjectId(
                uuid::Uuid::from_u128(0x14),
            ));
            let said = other.to_string();
            assert_eq!(archived_here(Err(other)), Err(WorkerError::Failed(said)));
        }

        #[test]
        fn an_end_refused_because_its_owner_is_not_known_is_not_routed_and_other_refusals_keep_today_s_mapping()
         {
            let named = id(0x15);
            let path = format!("/api/workspaces/{named}/factory/end");
            let said = format!(
                "the record of what {path} names {NOT_ROUTED}, so its owner is not known; \
                 nothing was sent"
            );
            assert_eq!(
                end_not_answered(&CallError::Refused(said.clone())),
                WorkerError::NotRouted(said.clone())
            );
            assert_eq!(
                WorkerError::NotRouted(said.clone()).to_string(),
                not_answered(&CallError::Refused(said)).to_string()
            );
            for error in [
                CallError::Refused("the owner could not be read: disk".into()),
                CallError::Offline("mac".into()),
                CallError::Down("mac".into()),
                CallError::Lost("mac".into()),
                CallError::Older("mac".into()),
                CallError::NotListed(MachineId(uuid::Uuid::from_u128(7))),
            ] {
                assert_eq!(end_not_answered(&error), not_answered(&error), "{error}");
            }
        }

        mod through_the_worker {
            use std::sync::{Arc, Mutex};

            use futures::future::BoxFuture;

            use super::*;
            use crate::api::Api;
            use crate::sessions::{self, Sessions};
            use crate::store::Store;
            use crate::sync::{Conn, Peers};
            use crate::terminals::Terminals;
            use crate::workspaces::Workspaces;

            struct NoDial;

            impl crate::sync::Dialer for NoDial {
                fn dial(
                    &self,
                    _: &foundry_proto::settings::Machine,
                ) -> BoxFuture<'static, std::io::Result<Conn>> {
                    Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
                }
            }

            fn worker(dir: &std::path::Path, runtime: &tokio::runtime::Runtime) -> FleetWorker {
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
                let workspaces =
                    Arc::new(Workspaces::new(me, store.clone(), dir, terminals.clone()));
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
                let api = Api::new(store, peers, terminals, workspaces, sessions, Vec::new());
                FleetWorker::new(crate::api::factory::reach(&api), runtime.handle().clone())
            }

            fn runtime() -> tokio::runtime::Runtime {
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(1)
                    .enable_all()
                    .build()
                    .unwrap()
            }

            struct TooOld;

            impl Carrier for TooOld {
                fn call<'a>(
                    &'a self,
                    _: &'a str,
                    _: &'a [u8],
                ) -> Answering<'a, Result<Answer, CallError>> {
                    Box::pin(async { Err(CallError::Older("mac".into())) })
                }
            }

            #[test]
            fn only_a_cards_resume_is_refused_by_a_machine_too_old_to_be_sent_it() {
                let dir = tempfile::tempdir().unwrap();
                let runtime = runtime();
                let mut worker = worker(dir.path(), &runtime);
                worker.reach.carrier = Arc::new(TooOld);
                let resume = |comment| {
                    let start = FactoryStart {
                        builder: String::new(),
                        project: foundry_proto::ids::ProjectId(uuid::Uuid::from_u128(0x16)),
                        login: "octocat".into(),
                        model: "opus".into(),
                        effort: "high".into(),
                        run: None,
                        suite_elsewhere: false,
                        provider: foundry_proto::factory::Provider::Claude,
                    };
                    let first = crate::factory::messages::resume_first(None);
                    worker
                        .resume_session(SessionId(uuid::Uuid::from_u128(9)), start, first, comment)
                        .unwrap_err()
                };
                let why = CallError::Older("mac".into()).to_string();

                assert_eq!(resume(Some(31)), ResumeRefused::Unreachable(why.clone()));
                assert_eq!(resume(None), ResumeRefused::Refused(why));
            }

            #[test]
            fn an_end_of_a_workspace_whose_record_has_not_come_is_a_not_routed_error() {
                let dir = tempfile::tempdir().unwrap();
                let runtime = runtime();
                let workspace = WorkspaceId::random();

                let ended = worker(dir.path(), &runtime).end_sessions(workspace);

                let Err(WorkerError::NotRouted(said)) = ended else {
                    panic!("an end with no known owner is not routed, got {ended:?}");
                };
                assert!(said.contains(NOT_ROUTED), "{said}");
            }

            #[test]
            fn an_archive_of_a_workspace_whose_record_has_not_come_is_a_not_routed_error() {
                let dir = tempfile::tempdir().unwrap();
                let runtime = runtime();
                let workspace = WorkspaceId::random();

                assert_eq!(
                    worker(dir.path(), &runtime).archive(workspace),
                    Err(not_known(workspace))
                );
            }

            #[test]
            fn an_archive_of_this_machine_s_workspace_that_is_no_longer_live_is_gone() {
                use foundry_proto::record::{AnyRecord, Record, Workspace};

                let dir = tempfile::tempdir().unwrap();
                let runtime = runtime();
                let worker = worker(dir.path(), &runtime);
                let me = worker.reach.peers.me();
                let workspace = WorkspaceId::random();
                worker
                    .reach
                    .store
                    .lock()
                    .unwrap()
                    .write_own(|version| {
                        AnyRecord::Workspace(Record {
                            owner: me,
                            version,
                            deleted: true,
                            body: Workspace {
                                id: workspace,
                                project: foundry_proto::ids::ProjectId(uuid::Uuid::from_u128(0x16)),
                                name: "archived".into(),
                                branch: "fac/archived".into(),
                                base: "main".into(),
                                setup: None,
                            },
                        })
                    })
                    .unwrap();

                assert_eq!(
                    worker.archive(workspace),
                    Err(WorkerError::Gone(
                        WorkspaceError::Unknown(workspace).to_string()
                    ))
                );
            }
        }
    }

    #[test]
    fn a_reason_has_the_password_of_a_url_hidden() {
        let said = reason(&answer(
            500,
            "fetch https://user:hunter2@github.com/o/r failed",
        ));
        assert!(!said.contains("hunter2"), "{said}");
    }
    mod create_login {
        use super::*;
        use crate::workspaces::{Checkout, FactoryTag, Setup};

        fn create(login: Option<&str>) -> Request {
            let id = uuid::Uuid::from_u128(0x55);
            create_request(
                MachineId(uuid::Uuid::from_u128(0x2)),
                &CreateWorkspace {
                    project: foundry_proto::ids::ProjectId(id),
                    name: "fac/5-2".into(),
                    checkout: Checkout::Commit {
                        sha: "0123456789abcdef0123456789abcdef01234567".into(),
                    },
                    setup: Setup::None,
                    tag: FactoryTag {
                        project: foundry_proto::ids::ProjectId(id),
                        run: "rawphp__softfac__5__1".into(),
                    },
                    turn_mode: Default::default(),
                    login: login.map(str::to_owned),
                },
            )
        }

        #[test]
        fn a_create_that_carries_a_login_sends_it() {
            let sent = create(Some("rawphp"));
            assert_eq!(sent.body.as_ref().unwrap()["login"], "rawphp");
        }

        #[test]
        fn a_create_with_no_login_sends_no_login_field() {
            let sent = create(None);
            assert!(sent.body.as_ref().unwrap().get("login").is_none());
        }
    }

    #[test]
    fn each_call_names_its_worker_route_and_the_fields_the_route_takes() {
        use crate::workspaces::{Checkout, FactoryTag, Setup};
        let id = uuid::Uuid::from_u128(0x55);
        let machine = MachineId(uuid::Uuid::from_u128(0x2));
        let keys = |request: &Request| -> Vec<String> {
            let mut keys: Vec<String> = request
                .body
                .as_ref()
                .and_then(Value::as_object)
                .map(|o| o.keys().cloned().collect())
                .unwrap_or_default();
            keys.sort();
            keys
        };
        let create = create_request(
            machine,
            &CreateWorkspace {
                project: foundry_proto::ids::ProjectId(id),
                name: "fac/5-1".into(),
                checkout: Checkout::Commit {
                    sha: "0123456789abcdef0123456789abcdef01234567".into(),
                },
                setup: Setup::None,
                tag: FactoryTag {
                    project: foundry_proto::ids::ProjectId(id),
                    run: "rawphp__softfac__5__1".into(),
                },
                turn_mode: Default::default(),
                login: None,
            },
        );
        assert_eq!(create.path, "/api/factory/workspaces");
        assert_eq!(
            keys(&create),
            ["checkout", "machine", "name", "project", "setup", "tag"]
        );
        assert_eq!(
            create.body.as_ref().unwrap()["machine"],
            machine.to_string()
        );
        let message = Message {
            line: "/factory-build o/r#5 {body}".into(),
            body: Some("brief".into()),
        };
        let start = start_request(
            WorkspaceId(id),
            &FactoryStart {
                builder: String::new(),
                project: foundry_proto::ids::ProjectId(id),
                login: "bot".into(),
                model: "opus".into(),
                effort: "high".into(),
                run: None,
                suite_elsewhere: false,
                provider: foundry_proto::factory::Provider::Claude,
            },
            &message,
        );
        assert_eq!(start.path, format!("/api/workspaces/{id}/factory/session"));
        assert_eq!(
            keys(&start),
            ["effort", "login", "message", "model", "project"]
        );
        assert_eq!(
            start.body.as_ref().unwrap()["message"],
            serde_json::json!({"line": message.line, "body": "brief"})
        );
        let send = send_request(SessionId(id), &message, Some(3));
        assert_eq!(send.path, format!("/api/sessions/{id}/factory/message"));
        assert_eq!(keys(&send), ["message", "only_if_prompts"]);
        assert_eq!(send.body.as_ref().unwrap()["only_if_prompts"], 3);
        let turn = turn_request(SessionId(id), 4);
        assert_eq!(turn.path, format!("/api/sessions/{id}/factory/turn"));
        assert_eq!(turn.body, Some(serde_json::json!({"turn": 4})));
        assert_eq!(
            tail_request(TerminalId(id)),
            Request {
                path: format!("/api/terminals/{id}/tail"),
                body: None
            }
        );
        assert_eq!(
            end_request(WorkspaceId(id)),
            Request {
                path: format!("/api/workspaces/{id}/factory/end"),
                body: None
            }
        );
        assert_eq!(
            archive_request(WorkspaceId(id)),
            Request {
                path: format!("/api/workspaces/{id}/archive"),
                body: Some(serde_json::json!({"force": true}))
            }
        );
    }

    mod factory_build_session {
        use super::*;
        use foundry_proto::factory::RunId;

        fn start_naming(run: Option<RunId>) -> serde_json::Value {
            let id = uuid::Uuid::from_u128(0x56);
            let message = Message {
                line: "/factory-build o/r#5".into(),
                body: None,
            };
            start_request(
                WorkspaceId(id),
                &FactoryStart {
                    builder: String::new(),
                    project: foundry_proto::ids::ProjectId(id),
                    login: "bot".into(),
                    model: "opus".into(),
                    effort: "high".into(),
                    run,
                    suite_elsewhere: false,
                    provider: foundry_proto::factory::Provider::Claude,
                },
                &message,
            )
            .body
            .unwrap()
        }

        #[test]
        fn a_start_naming_its_run_sends_the_run_id() {
            let run = RunId::new("acme/widgets", 2056, 1).unwrap();
            let body = start_naming(Some(run.clone()));
            assert_eq!(body["run"], run.to_string());
        }

        #[test]
        fn a_start_naming_no_run_sends_no_run_key() {
            let body = start_naming(None);
            assert!(body.as_object().unwrap().get("run").is_none());
        }
    }

    mod whole_suite_elsewhere {
        use super::*;

        fn bodies(suite_elsewhere: bool) -> [Request; 2] {
            let id = uuid::Uuid::from_u128(0x56);
            let start = FactoryStart {
                builder: String::new(),
                project: foundry_proto::ids::ProjectId(id),
                login: "bot".into(),
                model: "opus".into(),
                effort: "high".into(),
                run: None,
                suite_elsewhere,
                provider: foundry_proto::factory::Provider::Claude,
            };
            let first = Message {
                line: "/factory-build o/r#5".into(),
                body: None,
            };
            [
                start_request(WorkspaceId(id), &start, &first),
                resume_request(SessionId(id), &start, &first, None),
            ]
        }

        #[test]
        fn a_start_and_a_resume_say_so_when_the_suite_runs_elsewhere() {
            for request in bodies(true) {
                assert_eq!(request.body.unwrap()["suite_elsewhere"], true);
            }
        }

        #[test]
        fn a_start_and_a_resume_carry_no_such_key_when_it_does_not() {
            for request in bodies(false) {
                let body = request.body.unwrap();
                assert!(body.get("suite_elsewhere").is_none(), "{body}");
            }
        }
    }

    mod codex_builds;

    mod project_builder {
        use super::*;

        fn bodies(builder: &str) -> [serde_json::Value; 2] {
            let id = uuid::Uuid::from_u128(0x56);
            let start = FactoryStart {
                builder: builder.into(),
                project: foundry_proto::ids::ProjectId(id),
                login: "bot".into(),
                model: "opus".into(),
                effort: "high".into(),
                run: None,
                suite_elsewhere: false,
                provider: foundry_proto::factory::Provider::Claude,
            };
            let first = Message {
                line: "/acme-build o/r#5".into(),
                body: None,
            };
            [
                start_request(WorkspaceId(id), &start, &first),
                resume_request(SessionId(id), &start, &first, None),
            ]
            .map(|request| request.body.unwrap())
        }

        #[test]
        fn a_start_and_a_resume_name_the_skill_only_when_the_project_has_one() {
            for body in bodies("acme-build") {
                assert_eq!(body["builder"], "acme-build");
            }
            for body in bodies("") {
                assert!(body.get("builder").is_none(), "{body}");
            }
        }
    }

    mod gate_session {
        use super::*;
        use crate::sessions::factory::GateStart;

        #[test]
        fn a_gate_start_is_the_session_route_with_no_login() {
            let id = uuid::Uuid::from_u128(0x55);
            let message = Message {
                line: "/gate".into(),
                body: None,
            };
            let request = gate_start_request(
                WorkspaceId(id),
                &GateStart {
                    project: foundry_proto::ids::ProjectId(id),
                    model: "opus".into(),
                    effort: "high".into(),
                    run: None,
                },
                &message,
            );
            assert_eq!(
                request.path,
                format!("/api/workspaces/{id}/factory/session")
            );
            let body = request.body.unwrap();
            let mut keys: Vec<&String> = body.as_object().unwrap().keys().collect();
            keys.sort();
            assert_eq!(keys, ["effort", "message", "model", "project"]);
        }

        #[test]
        fn a_gate_start_names_the_run_it_checks() {
            let id = uuid::Uuid::from_u128(0x55);
            let message = Message {
                line: "/gate".into(),
                body: None,
            };
            let start = GateStart {
                project: foundry_proto::ids::ProjectId(id),
                model: "opus".into(),
                effort: "high".into(),
                run: Some("owner__repo__7__1".parse().unwrap()),
            };
            let body = gate_start_request(WorkspaceId(id), &start, &message)
                .body
                .unwrap();
            assert_eq!(body["run"], "owner__repo__7__1");
            assert!(body.get("login").is_none(), "{body}");
        }
    }

    mod job_replies {
        use std::fmt::Debug;

        use super::*;

        const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

        fn failed<T>(said: &str) -> Result<T, WorkerError> {
            Err(WorkerError::Failed(said.to_owned()))
        }

        fn reads_only_a_2xx<T: Debug + PartialEq>(
            read: fn(&Answer) -> Result<T, WorkerError>,
            what: &str,
            body: &str,
        ) {
            for status in [200, 299] {
                assert!(read(&answer(status, body)).is_ok(), "{what}: {status}");
            }
            for status in [199, 300] {
                assert_eq!(
                    read(&answer(status, body)),
                    failed(body),
                    "{what}: {status}"
                );
            }
            assert_eq!(
                read(&answer(200, "not json")),
                failed(&format!(
                    "the machine's answer is not {what}: expected ident at line 1 column 2"
                )),
            );
        }

        #[test]
        fn every_reader_decodes_a_2xx_alone_and_names_what_it_could_not_read() {
            reads_only_a_2xx(arbiter_stop_read, "a ruling stop", r#"{"stop":"stopped"}"#);
            reads_only_a_2xx(arbiter_state_read, "a ruling state", r#"{"state":"done"}"#);
            reads_only_a_2xx(
                council_state_read,
                "a council review state",
                r#"{"state":"running"}"#,
            );
            reads_only_a_2xx(
                director_state_read,
                "a director state",
                r#"{"state":"running"}"#,
            );
            reads_only_a_2xx(
                release_manager_state_read,
                "a release manager state",
                r#"{"state":"lost"}"#,
            );
            reads_only_a_2xx(review_state_read, "a review state", r#"{"state":"done"}"#);
            reads_only_a_2xx(
                file_read,
                "a file read",
                &format!(r#"{{"text":null,"head":"{HEAD}","status":[],"blobs":[],"texts":{{}}}}"#),
            );
        }

        #[test]
        fn an_acknowledgement_is_a_2xx_and_any_other_answer_says_why() {
            for status in [200, 299] {
                assert_eq!(accepted(&answer(status, "")), Ok(()), "{status}");
            }
            for status in [199, 300] {
                assert_eq!(
                    accepted(&answer(status, "")),
                    failed(&format!("the machine answered {status}"))
                );
                assert_eq!(
                    accepted(&answer(status, r#"{"error":"a session runs"}"#)),
                    failed("a session runs"),
                    "{status}"
                );
            }
        }

        #[test]
        fn a_refusal_is_never_decoded_even_when_its_body_would_read() {
            let read = |status, body: &str| decoded::<u64>(&answer(status, body), "a count");
            for status in [200, 299] {
                assert_eq!(read(status, "7"), Ok(7), "{status}");
            }
            for status in [199, 300] {
                assert_eq!(read(status, "7"), failed("7"), "{status}");
                assert_eq!(
                    read(status, ""),
                    failed(&format!("the machine answered {status}"))
                );
            }
        }

        #[test]
        fn a_success_that_does_not_read_names_what_was_asked_for() {
            let read = |body: &str| decoded::<u64>(&answer(200, body), "a count");
            assert_eq!(
                read("not json"),
                failed("the machine's answer is not a count: expected ident at line 1 column 2")
            );
            assert_eq!(
                read(""),
                failed(
                    "the machine's answer is not a count: EOF while parsing a value at line 1 column 0"
                )
            );
        }
    }

    mod review_session {
        use super::*;
        use crate::factory::worker::{ReviewRead, ReviewStart, ReviewState};
        use crate::workspaces::ReviewSetup;

        const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

        #[test]
        fn a_review_start_is_the_review_route_with_the_project_the_model_the_effort_and_the_setup()
        {
            let id = uuid::Uuid::from_u128(0x55);
            let request = review_start_request(
                WorkspaceId(id),
                &ReviewStart {
                    project: foundry_proto::ids::ProjectId(id),
                    model: "opus".into(),
                    effort: "high".into(),
                    review: ReviewSetup {
                        head: HEAD.into(),
                        token: "ghs_x".into(),
                        ..ReviewSetup::default()
                    },
                },
            );

            assert_eq!(request.path, format!("/api/workspaces/{id}/factory/review"));
            let body = request.body.unwrap();
            let mut keys: Vec<&String> = body.as_object().unwrap().keys().collect();
            keys.sort();
            assert_eq!(keys, ["effort", "model", "project", "review"]);
            assert_eq!(body["review"]["head"], HEAD);
            assert_eq!(body["review"]["token"], "ghs_x");
        }

        #[test]
        fn a_review_state_read_is_the_state_route_with_the_commit() {
            let id = uuid::Uuid::from_u128(0x55);

            assert_eq!(
                review_state_request(WorkspaceId(id), HEAD),
                Request {
                    path: format!("/api/workspaces/{id}/factory/review/state"),
                    body: Some(serde_json::json!({ "commit": HEAD })),
                }
            );
        }

        #[test]
        fn a_started_round_is_a_2xx_and_any_other_answer_is_a_failure_with_the_owners_words() {
            assert_eq!(accepted(&answer(202, "")), Ok(()));
            assert_eq!(
                accepted(&answer(409, r#"{"error":"a session runs"}"#)),
                Err(WorkerError::Failed("a session runs".into()))
            );
        }

        #[test]
        fn each_state_is_read_and_a_refusal_or_an_unreadable_answer_is_a_failure() {
            for (text, state) in [
                ("running", ReviewState::Running),
                ("done", ReviewState::Done),
                ("lost", ReviewState::Lost),
                ("timed_out", ReviewState::TimedOut),
            ] {
                let body = format!(r#"{{"state":"{text}"}}"#);
                assert_eq!(
                    review_state_read(&answer(200, &body)),
                    Ok(ReviewRead::from(state)),
                    "{text}"
                );
            }
            assert_eq!(
                review_state_read(&answer(404, r#"{"error":"no workspace"}"#)),
                Err(WorkerError::Failed("no workspace".into()))
            );
            assert!(matches!(
                review_state_read(&answer(200, r#"{"why":"x"}"#)),
                Err(WorkerError::Failed(_))
            ));
            assert!(matches!(
                review_state_read(&answer(200, "not json")),
                Err(WorkerError::Failed(_))
            ));
        }

        #[test]
        fn a_state_a_later_worker_adds_reads_as_unknown() {
            assert_eq!(
                review_state_read(&answer(200, r#"{"state":"paused"}"#)),
                Ok(ReviewRead::from(ReviewState::Unknown))
            );
        }

        #[test]
        fn a_read_carries_the_workers_sentence_when_it_says_one() {
            assert_eq!(
                review_state_read(&answer(
                    200,
                    r#"{"state":"lost","why":"the machine has no gateway key"}"#
                )),
                Ok(ReviewRead {
                    state: ReviewState::Lost,
                    why: Some("the machine has no gateway key".into()),
                    ..ReviewRead::from(ReviewState::Lost)
                })
            );
        }

        mod posted {
            use super::*;

            #[test]
            fn a_round_whose_post_wrote_nothing_is_read_so_and_silence_is_not() {
                let read = |body: &str| review_state_read(&answer(200, body)).unwrap();
                assert_eq!(
                    read(r#"{"state":"done","posted":false}"#).posted,
                    Some(false)
                );
                assert_eq!(read(r#"{"state":"done"}"#).posted, None);
            }
        }

        #[test]
        fn a_workers_sentence_is_read_with_its_secrets_hidden_and_cut_short() {
            let said = format!(
                "fetch https://bot:ghs_secret0123@github.com/a/b failed {}",
                "é".repeat(400)
            );
            let body = serde_json::json!({ "state": "lost", "why": said }).to_string();
            let read = review_state_read(&answer(200, &body)).unwrap();
            let why = read.why.unwrap();
            assert!(!why.contains("ghs_secret0123"), "{why}");
            assert!(
                why.starts_with("fetch https://***@github.com/a/b failed"),
                "{why}"
            );
            assert!(why.chars().count() <= 200, "{}", why.chars().count());
        }
    }

    mod arbiter {
        use super::*;
        use crate::factory::worker::{RulingRead, RulingStart, RulingState};

        const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
        const BASE: &str = "89abcdef0123456789abcdef0123456789abcdef";
        const TOKEN: &str = "ghs_arbiterFleetToken0123456789abcdef";

        fn start() -> RulingStart {
            RulingStart {
                project: foundry_proto::ids::ProjectId(uuid::Uuid::from_u128(5)),
                effort: "high".into(),
                token: TOKEN.into(),
                login: "foundry-arbiter".into(),
                repo: "rawphp/softfac".into(),
                pull_request: 12,
                issue_body: "the issue".into(),
                title: "the title".into(),
                pull_request_body: "the pr body".into(),
                findings: vec!["f1 | blocker | src/a.rs:3 | t | fix".into()],
                message: "f1 is wrong".into(),
                base: BASE.into(),
                head: HEAD.into(),
                run: "9-1-a1".into(),
                unseen_commits: None,
            }
        }

        #[test]
        fn an_arbiter_start_is_the_arbiter_route_with_every_field_of_the_start() {
            let id = uuid::Uuid::from_u128(0x55);
            let request = arbiter_start_request(WorkspaceId(id), &start());

            assert_eq!(
                request.path,
                format!("/api/workspaces/{id}/factory/arbiter")
            );
            let body = request.body.unwrap();
            let mut keys: Vec<&String> = body.as_object().unwrap().keys().collect();
            keys.sort();
            assert_eq!(
                keys,
                [
                    "base",
                    "effort",
                    "findings",
                    "head",
                    "issue_body",
                    "login",
                    "message",
                    "project",
                    "pull_request",
                    "pull_request_body",
                    "repo",
                    "run",
                    "title",
                    "token",
                ]
            );
            assert_eq!(body["token"], TOKEN);
            assert_eq!(body["run"], "9-1-a1");
            assert_eq!(body["pull_request"], 12);
            assert_eq!(
                serde_json::from_value::<RulingStart>(body).unwrap(),
                start()
            );
        }

        #[test]
        fn a_start_that_says_what_the_review_saw_carries_it_and_reads_back() {
            for unseen in [true, false] {
                let start = RulingStart {
                    unseen_commits: Some(unseen),
                    ..start()
                };
                let request =
                    arbiter_start_request(WorkspaceId(uuid::Uuid::from_u128(0x55)), &start);
                let body = request.body.unwrap();
                assert_eq!(body["unseen_commits"], unseen);
                assert_eq!(serde_json::from_value::<RulingStart>(body).unwrap(), start);
            }
        }

        #[test]
        fn a_start_shown_for_a_log_hides_the_token() {
            let shown = format!("{:?}", start());
            assert!(!shown.contains(TOKEN), "{shown}");
            assert!(shown.contains("9-1-a1"), "{shown}");
        }

        #[test]
        fn an_arbiter_state_read_is_the_state_route_with_the_commit() {
            let id = uuid::Uuid::from_u128(0x55);

            assert_eq!(
                arbiter_state_request(WorkspaceId(id), HEAD),
                Request {
                    path: format!("/api/workspaces/{id}/factory/arbiter/state"),
                    body: Some(serde_json::json!({ "commit": HEAD })),
                }
            );
        }

        #[test]
        fn an_arbiter_stop_is_the_stop_route_with_no_body() {
            let id = uuid::Uuid::from_u128(0x56);

            assert_eq!(
                arbiter_stop_request(WorkspaceId(id)),
                Request {
                    path: format!("/api/workspaces/{id}/factory/arbiter/stop"),
                    body: None,
                }
            );
        }

        #[test]
        fn a_started_ruling_is_a_2xx_and_any_other_answer_is_a_failure_with_the_owners_words() {
            assert_eq!(accepted(&answer(202, "")), Ok(()));
            assert_eq!(
                accepted(&answer(404, r#"{"error":"no workspace here"}"#)),
                Err(WorkerError::Failed("no workspace here".into()))
            );
            let stopped = serde_json::json!({ "error": crate::factory::arbiter::RULING_STOPPED });
            assert_eq!(
                accepted(&answer(409, &stopped.to_string())),
                Err(WorkerError::Failed(
                    crate::factory::arbiter::RULING_STOPPED.into()
                ))
            );
        }

        #[test]
        fn each_state_is_read_with_the_result_the_head_and_the_status() {
            for (text, state) in [
                ("running", RulingState::Running),
                ("done", RulingState::Done),
                ("lost", RulingState::Lost),
                ("paused", RulingState::Unknown),
            ] {
                let body = format!(r#"{{"state":"{text}"}}"#);
                assert_eq!(
                    arbiter_state_read(&answer(200, &body)),
                    Ok(RulingRead {
                        state,
                        result: None,
                        head: String::new(),
                        status: Vec::new(),
                        transcript: None,
                    }),
                    "{text}"
                );
            }
            let body = serde_json::json!({
                "state": "done",
                "result": format!("head {HEAD}\nruling f1 wrong: no\n"),
                "head": HEAD,
                "status": ["?? x"],
            })
            .to_string();
            assert_eq!(
                arbiter_state_read(&answer(200, &body)),
                Ok(RulingRead {
                    state: RulingState::Done,
                    result: Some(format!("head {HEAD}\nruling f1 wrong: no\n")),
                    head: HEAD.into(),
                    status: vec!["?? x".into()],
                    transcript: None,
                })
            );
        }

        #[test]
        fn a_rulings_transcript_is_read_with_its_secrets_hidden() {
            let body = serde_json::json!({
                "state": "done",
                "result": "ruling f1 wrong: no",
                "transcript": "/t/https://bot:ghs_secret0123@github.com/a.jsonl",
            })
            .to_string();
            let read = arbiter_state_read(&answer(200, &body)).unwrap();
            let path = read.transcript.unwrap();
            assert!(path.ends_with("github.com/a.jsonl"), "{path}");
            assert!(!path.contains("ghs_secret0123"), "{path}");
        }

        #[test]
        fn a_refused_or_unreadable_state_is_a_failure_and_a_result_has_its_secrets_hidden() {
            assert_eq!(
                arbiter_state_read(&answer(404, r#"{"error":"no workspace"}"#)),
                Err(WorkerError::Failed("no workspace".into()))
            );
            assert!(matches!(
                arbiter_state_read(&answer(200, "not json")),
                Err(WorkerError::Failed(_))
            ));
            let body = serde_json::json!({
                "state": "done",
                "result": "ruling f1 wrong: see https://bot:ghs_secret0123@github.com/a/b",
            })
            .to_string();
            let read = arbiter_state_read(&answer(200, &body)).unwrap();
            let result = read.result.unwrap();
            assert!(!result.contains("ghs_secret0123"), "{result}");
        }
    }

    mod council {
        use super::*;
        use crate::factory::council::{Risk, Win};
        use crate::factory::worker::{
            CouncilDone, CouncilFindingGiven, CouncilNoRun, CouncilReviewRead, CouncilReviewStart,
            CouncilSeatDone, CouncilSeatStart, CouncilVerdict,
        };
        use foundry_proto::settings::CouncilLens;

        const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
        const BASE: &str = "89abcdef0123456789abcdef0123456789abcdef";

        fn start() -> CouncilReviewStart {
            CouncilReviewStart {
                project: foundry_proto::ids::ProjectId(uuid::Uuid::from_u128(5)),
                repo: "rawphp/softfac".into(),
                pull_request: 12,
                run: "9-1-a1".into(),
                review: 1,
                base: BASE.into(),
                head: HEAD.into(),
                issue_body: "the issue".into(),
                title: "the title".into(),
                pull_request_body: "the pr body".into(),
                findings: Vec::new(),
                closed: Vec::new(),
                next_free: 1,
                seats: CouncilLens::ALL
                    .into_iter()
                    .map(|lens| CouncilSeatStart {
                        provider: foundry_proto::factory::Provider::Claude,
                        lens,
                        model: "opus".into(),
                        effort: "high".into(),
                        account: None,
                        added: None,
                    })
                    .collect(),
            }
        }

        #[test]
        fn a_council_start_is_the_council_route_with_the_whole_start() {
            let id = uuid::Uuid::from_u128(0x57);
            let request = council_start_request(WorkspaceId(id), &start());

            assert_eq!(
                request.path,
                format!("/api/workspaces/{id}/factory/council")
            );
            let body = request.body.unwrap();
            assert_eq!(body["run"], "9-1-a1");
            assert_eq!(body["seats"].as_array().unwrap().len(), 3);
            assert_eq!(
                serde_json::from_value::<CouncilReviewStart>(body).unwrap(),
                start()
            );
        }

        #[test]
        fn a_council_state_read_is_the_state_route_with_the_run_and_commit() {
            let id = uuid::Uuid::from_u128(0x57);

            assert_eq!(
                council_state_request(WorkspaceId(id), "9-1-a1", HEAD),
                Request {
                    path: format!("/api/workspaces/{id}/factory/council/state"),
                    body: Some(serde_json::json!({ "run": "9-1-a1", "commit": HEAD })),
                }
            );
        }

        #[test]
        fn a_council_stop_is_the_stop_route_with_no_body() {
            let id = uuid::Uuid::from_u128(0x58);

            assert_eq!(
                council_stop_request(WorkspaceId(id)),
                Request {
                    path: format!("/api/workspaces/{id}/factory/council/stop"),
                    body: None,
                }
            );
        }

        #[test]
        fn a_started_or_stopped_council_is_a_2xx_and_any_other_answer_is_the_owners_words() {
            assert_eq!(accepted(&answer(202, "")), Ok(()));
            assert_eq!(accepted(&answer(204, "")), Ok(()));
            assert_eq!(
                accepted(&answer(404, r#"{"error":"no workspace here"}"#)),
                Err(WorkerError::Failed("no workspace here".into()))
            );
        }

        #[test]
        fn a_council_state_is_read_and_a_refused_or_unreadable_one_is_a_failure() {
            assert_eq!(
                council_state_read(&answer(200, r#"{"state":"running"}"#)),
                Ok(CouncilReviewRead::Running)
            );
            assert_eq!(
                council_state_read(&answer(
                    200,
                    r#"{"state":"could_not_run","kind":"wrote","reason":"HEAD moved"}"#
                )),
                Ok(CouncilReviewRead::CouldNotRun {
                    kind: CouncilNoRun::Wrote,
                    reason: "HEAD moved".into(),
                    quoted: None,
                    turn: None,
                })
            );
            assert_eq!(
                council_state_read(&answer(404, r#"{"error":"no workspace"}"#)),
                Err(WorkerError::Failed("no workspace".into()))
            );
            assert!(matches!(
                council_state_read(&answer(200, "not json")),
                Err(WorkerError::Failed(_))
            ));
        }

        #[test]
        fn every_text_of_a_council_state_has_its_secrets_hidden() {
            let secret = "https://bot:ghs_secret0123@github.com/a/b";
            let waits = serde_json::json!({ "state": "waits", "reason": secret }).to_string();
            let shown = format!("{:?}", council_state_read(&answer(200, &waits)).unwrap());
            assert!(!shown.contains("ghs_secret0123"), "{shown}");
            let failed = serde_json::json!({
                "state": "could_not_run", "kind": "no_verdict", "reason": secret,
            })
            .to_string();
            let shown = format!("{:?}", council_state_read(&answer(200, &failed)).unwrap());
            assert!(!shown.contains("ghs_secret0123"), "{shown}");
            let done = serde_json::to_string(&CouncilReviewRead::Done(CouncilDone {
                seats: vec![CouncilSeatDone {
                    lens: CouncilLens::Correctness,
                    model: "opus".into(),
                    effort: "high".into(),
                    turn_one: format!("COUNCIL-READY: no\n{secret}"),
                    turn_two: Some(secret.into()),
                    verdicts: vec![CouncilVerdict {
                        ready: false,
                        win: Some(Win::High),
                        risk: Some(Risk::Low),
                        findings: vec![CouncilFindingGiven {
                            id: "c1".into(),
                            site: None,
                            text: secret.into(),
                        }],
                        still_open: None,
                    }],
                }],
                clean_pass: false,
                next_free: 2,
                diff_facts: None,
                diff_facts_failed: secret.into(),
            }))
            .unwrap();
            let shown = format!("{:?}", council_state_read(&answer(200, &done)).unwrap());
            assert!(!shown.contains("ghs_secret0123"), "{shown}");
            assert!(shown.contains("c1"), "{shown}");
        }
    }

    mod release_manager {
        use super::*;
        use crate::factory::release_manager::Candidate;
        use crate::factory::worker::{ReleaseManagerResult, ReleaseManagerState};

        const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

        #[test]
        fn each_call_is_its_own_route_and_a_start_carries_no_token() {
            let id = uuid::Uuid::from_u128(0x59);
            let start = ReleaseManagerStart {
                project: foundry_proto::ids::ProjectId(uuid::Uuid::from_u128(5)),
                effort: "high".into(),
                head: HEAD.into(),
                waiting: vec![Candidate {
                    number: 7,
                    title: "feat: a".into(),
                    ..Candidate::default()
                }],
                testing: vec![Candidate {
                    number: 6,
                    title: "feat: b".into(),
                    ..Candidate::default()
                }],
                note: None,
            };
            let request = release_manager_start_request(WorkspaceId(id), &start);
            assert_eq!(
                request.path,
                format!("/api/workspaces/{id}/factory/release-manager")
            );
            let body = request.body.unwrap();
            let mut keys: Vec<&String> = body.as_object().unwrap().keys().collect();
            keys.sort();
            assert_eq!(keys, ["effort", "head", "project", "testing", "waiting"]);
            assert_eq!(
                serde_json::from_value::<ReleaseManagerStart>(body).unwrap(),
                start
            );
            assert_eq!(
                release_manager_state_request(WorkspaceId(id), HEAD),
                Request {
                    path: format!("/api/workspaces/{id}/factory/release-manager/state"),
                    body: Some(serde_json::json!({ "commit": HEAD })),
                }
            );
            assert_eq!(
                release_manager_stop_request(WorkspaceId(id)),
                Request {
                    path: format!("/api/workspaces/{id}/factory/release-manager/stop"),
                    body: None,
                }
            );
        }

        #[test]
        fn a_started_or_stopped_session_is_a_2xx_and_any_other_answer_is_the_owners_words() {
            assert_eq!(accepted(&answer(202, "")), Ok(()));
            assert_eq!(
                accepted(&answer(404, r#"{"error":"no workspace here"}"#)),
                Err(WorkerError::Failed("no workspace here".into()))
            );
        }

        #[test]
        fn a_secret_anywhere_in_the_answer_to_a_note_is_hidden() {
            let said = "see https://bot:pw0123secret@github.com/a/b";
            let body = serde_json::json!({
                "state": "done",
                "result": {
                    "kind": "noted",
                    "reply": said,
                    "order": [{"number": 7, "why": said}],
                    "why": said,
                },
                "head": HEAD,
            })
            .to_string();
            let read = release_manager_state_read(&answer(200, &body)).unwrap();
            let ReleaseManagerState::Done {
                result: ReleaseManagerResult::Noted { reply, order, why },
            } = &read.state
            else {
                panic!("{read:?}");
            };
            let [
                Placed {
                    number: 7,
                    why: placed,
                },
            ] = order.as_slice()
            else {
                panic!("{order:?}");
            };
            for text in [reply.as_ref().unwrap(), placed, why] {
                assert!(text.starts_with("see "), "{text}");
                assert!(!text.contains("pw0123secret"), "{text}");
            }
        }

        #[test]
        fn each_state_is_read_a_reasons_secret_is_hidden_and_an_unreadable_one_is_a_failure() {
            assert_eq!(
                release_manager_state_read(&answer(200, r#"{"state":"lost"}"#)),
                Ok(ReleaseManagerRead::from(ReleaseManagerState::Lost))
            );
            let body = serde_json::json!({
                "state": "done",
                "result": {"kind": "order", "order": [
                    {"number": 7, "why": "see https://bot:pw0123secret@github.com/a/b"},
                ]},
                "head": HEAD,
            })
            .to_string();
            let read = release_manager_state_read(&answer(200, &body)).unwrap();
            let ReleaseManagerState::Done {
                result: ReleaseManagerResult::Order { order },
            } = &read.state
            else {
                panic!("{read:?}");
            };
            let [Placed { number: 7, why }] = order.as_slice() else {
                panic!("{order:?}");
            };
            assert!(why.starts_with("see "), "{why}");
            assert!(!why.contains("pw0123secret"), "{why}");
            assert_eq!(read.head, HEAD);
            assert_eq!(
                release_manager_state_read(&answer(503, r#"{"error":"it is starting"}"#)),
                Err(WorkerError::Failed("it is starting".into()))
            );
            assert!(matches!(
                release_manager_state_read(&answer(200, "[]")),
                Err(WorkerError::Failed(_))
            ));
        }
    }

    mod base_merge {
        use super::*;
        use crate::workspaces::BaseMerge;

        #[test]
        fn a_base_merge_names_the_workspace_in_its_path_and_the_base_in_its_body() {
            let id = uuid::Uuid::new_v4();
            assert_eq!(
                base_merge_request(WorkspaceId(id), "main"),
                Request {
                    path: format!("/api/workspaces/{id}/factory/merge-base"),
                    body: Some(serde_json::json!({ "base": "main" })),
                }
            );
        }

        #[test]
        fn each_answer_is_read_one_from_a_later_build_is_unknown_and_a_refusal_is_a_failure() {
            let read = |body: &str| base_merge_read(&answer(200, body));
            assert_eq!(read(r#"{"state":"not_needed"}"#), Ok(BaseMerge::NotNeeded));
            assert_eq!(read(r#"{"state":"left_alone"}"#), Ok(BaseMerge::LeftAlone));
            assert_eq!(
                read(r#"{"state":"merged","commit":"abc"}"#),
                Ok(BaseMerge::Merged {
                    commit: "abc".into()
                })
            );
            assert_eq!(
                read(r#"{"state":"in_progress","paths":["src/a.rs"]}"#),
                Ok(BaseMerge::InProgress {
                    paths: vec!["src/a.rs".into()]
                })
            );
            assert_eq!(
                read(r#"{"state":"closed","paths":[".agents/a.md"]}"#),
                Ok(BaseMerge::Closed {
                    paths: vec![".agents/a.md".into()]
                })
            );
            assert_eq!(
                read(r#"{"state":"half_merged","worktree":"/w","reason":"no room"}"#),
                Ok(BaseMerge::HalfMerged {
                    worktree: "/w".into(),
                    reason: "no room".into()
                })
            );
            assert_eq!(read(r#"{"state":"later"}"#), Ok(BaseMerge::Unknown));
            assert!(matches!(read("[]"), Err(WorkerError::Failed(_))));
            assert_eq!(
                base_merge_read(&answer(404, r#"{"error":"no route"}"#)),
                Err(WorkerError::Failed("no route".into()))
            );
        }

        #[test]
        fn an_answer_that_none_came_in_time_is_a_lost_one_and_not_a_refusal() {
            for status in [500, 502, 503, 504] {
                assert_eq!(
                    base_merge_read(&answer(
                        status,
                        r#"{"error":"no answer in time","reason":"unanswered"}"#
                    )),
                    Err(WorkerError::Unreachable("no answer in time".into()))
                );
                assert_eq!(
                    base_merge_read(&answer(status, r#"{"error":"why"}"#)),
                    Err(WorkerError::Failed("why".into()))
                );
            }
        }
    }

    mod director {
        use super::*;
        use crate::factory::worker::{
            DirectorCitation, DirectorRead, DirectorRequest, DirectorResult, DirectorStart,
            DirectorState,
        };
        use foundry_proto::factory::DirectorLearning;

        const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

        fn start() -> DirectorStart {
            DirectorStart {
                run: "9-1-d1".into(),
                project: foundry_proto::ids::ProjectId(uuid::Uuid::from_u128(5)),
                effort: "high".into(),
                head: HEAD.into(),
                request: DirectorRequest {
                    issue: 9.into(),
                    title: "the title".into(),
                    issue_body: "the issue".into(),
                    instructor_comments: Vec::new(),
                    other_comments: Vec::new(),
                    pull_request: None,
                    question: "which way?".into(),
                    learnings: vec![DirectorLearning {
                        number: 3,
                        text: "clockwise".into(),
                    }],
                    council: None,
                },
            }
        }

        #[test]
        fn a_director_start_is_the_director_route_with_the_start_and_no_token() {
            let id = uuid::Uuid::from_u128(0x55);
            let request = director_start_request(WorkspaceId(id), &start());

            assert_eq!(
                request.path,
                format!("/api/workspaces/{id}/factory/director")
            );
            let body = request.body.unwrap();
            let mut keys: Vec<&String> = body.as_object().unwrap().keys().collect();
            keys.sort();
            assert_eq!(keys, ["effort", "head", "project", "request", "run"]);
            assert_eq!(
                serde_json::from_value::<DirectorStart>(body).unwrap(),
                start()
            );
        }

        #[test]
        fn a_director_state_read_is_the_state_route_with_the_run_and_the_commit() {
            let id = uuid::Uuid::from_u128(0x55);
            assert_eq!(
                director_state_request(WorkspaceId(id), "9-1-d1", HEAD),
                Request {
                    path: format!("/api/workspaces/{id}/factory/director/state"),
                    body: Some(serde_json::json!({ "run": "9-1-d1", "commit": HEAD })),
                }
            );
        }

        #[test]
        fn a_started_director_is_a_2xx_and_any_other_answer_is_a_failure_with_the_owners_words() {
            assert_eq!(accepted(&answer(202, "")), Ok(()));
            assert_eq!(
                accepted(&answer(404, r#"{"error":"no workspace here"}"#)),
                Err(WorkerError::Failed("no workspace here".into()))
            );
        }

        #[test]
        fn each_state_is_read_and_a_refused_or_unreadable_one_is_a_failure() {
            assert_eq!(
                director_state_read(&answer(200, r#"{"state":"running"}"#)),
                Ok(DirectorRead::from(DirectorState::Running))
            );
            assert_eq!(
                director_state_read(&answer(200, r#"{"state":"lost"}"#)),
                Ok(DirectorRead::from(DirectorState::Lost))
            );
            let body = serde_json::json!({
                "state": "done",
                "result": {"kind": "failed", "code": "timed-out"},
                "head": HEAD,
                "status": ["?? x"],
            })
            .to_string();
            assert_eq!(
                director_state_read(&answer(200, &body)),
                Ok(DirectorRead {
                    state: DirectorState::Done {
                        result: DirectorResult::Failed {
                            code: "timed-out".into()
                        }
                    },
                    head: HEAD.into(),
                    status: vec!["?? x".into()],
                })
            );
            assert_eq!(
                director_state_read(&answer(404, r#"{"error":"no workspace"}"#)),
                Err(WorkerError::Failed("no workspace".into()))
            );
            assert!(matches!(
                director_state_read(&answer(200, "not json")),
                Err(WorkerError::Failed(_))
            ));
        }

        #[test]
        fn a_later_builds_state_result_or_citation_reads_as_unknown() {
            assert_eq!(
                director_state_read(&answer(200, r#"{"state":"queued","head":"x"}"#)),
                Ok(DirectorRead {
                    head: "x".into(),
                    ..DirectorRead::from(DirectorState::Unknown)
                })
            );
            let body = serde_json::json!({
                "state": "done",
                "result": {"kind": "deferred", "until": 3},
            })
            .to_string();
            assert_eq!(
                director_state_read(&answer(200, &body)),
                Ok(DirectorRead::from(DirectorState::Done {
                    result: DirectorResult::Unknown
                }))
            );
            let body = serde_json::json!({
                "state": "done",
                "result": {
                    "kind": "answer",
                    "text": "Turn it left.",
                    "citations": [
                        {"pull_request": "ghs_secret0123"},
                        "commit",
                        {"learning": 2},
                    ],
                },
            })
            .to_string();
            let read = director_state_read(&answer(200, &body)).unwrap();
            assert!(
                !serde_json::to_string(&read)
                    .unwrap()
                    .contains("ghs_secret0123")
            );
            assert_eq!(
                read.state,
                DirectorState::Done {
                    result: DirectorResult::Answer {
                        text: "Turn it left.".into(),
                        citations: vec![
                            DirectorCitation::Unknown(serde_json::Value::Null),
                            DirectorCitation::Unknown(serde_json::Value::Null),
                            DirectorCitation::Learning(2),
                        ],
                        learnings: Vec::new(),
                        transcript: None,
                    }
                }
            );
        }

        #[test]
        fn a_done_answer_or_person_has_its_secrets_hidden() {
            const SECRET: &str = "https://bot:ghs_secret0123@github.com/a/b";
            for result in [
                serde_json::json!({
                    "kind": "answer",
                    "text": format!("see {SECRET}"),
                    "citations": [{"read": format!("src/{SECRET}")}, {"learning": 3}, "issue"],
                }),
                serde_json::json!({"kind": "person", "reason": format!("see {SECRET}")}),
                serde_json::json!({
                    "kind": "council",
                    "question": format!("which of {SECRET}"),
                    "choices": ["left", format!("right {SECRET}")],
                    "leaning": 2,
                    "why": format!("see {SECRET}"),
                }),
            ] {
                let body = serde_json::json!({"state": "done", "result": result}).to_string();
                let read = director_state_read(&answer(200, &body)).unwrap();
                let shown = serde_json::to_string(&read).unwrap();
                assert!(!shown.contains("ghs_secret0123"), "{shown}");
                match read.state {
                    DirectorState::Done {
                        result: DirectorResult::Answer { citations, .. },
                    } => {
                        assert_eq!(citations.len(), 3);
                        assert_eq!(citations[1], DirectorCitation::Learning(3));
                        assert_eq!(citations[2], DirectorCitation::Issue);
                    }
                    DirectorState::Done {
                        result:
                            DirectorResult::Council {
                                choices, leaning, ..
                            },
                    } => {
                        assert_eq!((choices.len(), leaning), (2, 2));
                        assert_eq!(choices[0], "left");
                    }
                    _ => {}
                }
            }
        }

        #[test]
        fn a_done_answers_transcript_is_read_with_its_secrets_hidden() {
            let body = serde_json::json!({
                "state": "done",
                "result": {
                    "kind": "answer",
                    "text": "Turn it left.",
                    "citations": [],
                    "transcript": "/t/https://bot:ghs_secret0123@github.com/a.jsonl",
                },
            })
            .to_string();
            let read = director_state_read(&answer(200, &body)).unwrap();
            let DirectorState::Done {
                result:
                    DirectorResult::Answer {
                        transcript: Some(path),
                        ..
                    },
            } = read.state
            else {
                panic!("no transcript");
            };
            assert!(path.ends_with("github.com/a.jsonl"), "{path}");
            assert!(!path.contains("ghs_secret0123"), "{path}");
        }

        #[test]
        fn a_done_answers_cited_learning_has_its_secrets_hidden() {
            let body = serde_json::json!({
                "state": "done",
                "result": {
                    "kind": "answer",
                    "text": "Turn it left.",
                    "citations": [{"learning": 3}],
                    "learnings": [{
                        "number": 3,
                        "text": "see https://bot:ghs_secret0123@github.com/a/b",
                    }],
                },
            })
            .to_string();
            let read = director_state_read(&answer(200, &body)).unwrap();
            let shown = serde_json::to_string(&read).unwrap();
            assert!(!shown.contains("ghs_secret0123"), "{shown}");
            let DirectorState::Done {
                result: DirectorResult::Answer { learnings, .. },
            } = read.state
            else {
                panic!("{shown}");
            };
            assert_eq!(learnings.len(), 1, "{shown}");
            assert_eq!(learnings[0].number, 3);
            assert_eq!(learnings[0].text, "see https://***@github.com/a/b");
        }
    }

    mod director_thread {
        use std::collections::VecDeque;
        use std::sync::{Arc, Mutex};

        use foundry_proto::record::{AnyRecord, MachineSample, Record};
        use foundry_proto::settings::{Limits, SharedSettings};
        use foundry_proto::units::Bytes as Size;
        use futures::future::BoxFuture;
        use serde_json::json;

        use super::*;
        use crate::api::Api;
        use crate::factory::director_thread::message::{MessageAsk, MessageRead, Told};
        use crate::factory::director_thread::sessions::{
            LastMessages, NotPlaced, ThreadFile, ThreadKind, ThreadRead, ThreadSession,
            ThreadSessions, ThreadStart, ThreadState, ThreadTranscript,
        };
        use crate::factory::pass::Book;
        use crate::sessions::{self, Sessions};
        use crate::sync::{Conn, Dialer};
        use crate::terminals::Terminals;

        struct NoDial;

        impl Dialer for NoDial {
            fn dial(
                &self,
                _: &foundry_proto::settings::Machine,
            ) -> BoxFuture<'static, std::io::Result<Conn>> {
                Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
            }
        }

        #[derive(Default)]
        struct Answers {
            asked: Mutex<Vec<(String, Value)>>,
            answers: Mutex<VecDeque<Result<Answer, CallError>>>,
        }

        impl Carrier for Answers {
            fn call<'a>(
                &'a self,
                path: &'a str,
                body: &'a [u8],
            ) -> Answering<'a, Result<Answer, CallError>> {
                let asked = (path.to_owned(), serde_json::from_slice(body).unwrap());
                self.asked.lock().unwrap().push(asked);
                let answer = self.answers.lock().unwrap().pop_front();
                Box::pin(async move { answer.expect("a call the test expects") })
            }
        }

        struct Fx {
            _dir: tempfile::TempDir,
            _runtime: tokio::runtime::Runtime,
            me: MachineId,
            store: Arc<Mutex<Store>>,
            carrier: Arc<Answers>,
            book: Arc<Book>,
            threads: FleetThreads,
        }

        impl Fx {
            fn new() -> Fx {
                let dir = tempfile::tempdir().unwrap();
                let path = dir.path();
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(1)
                    .enable_all()
                    .build()
                    .unwrap();
                let me = MachineId::random();
                let store = Arc::new(Mutex::new(Store::open(path.join("foundry.db")).unwrap()));
                let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
                let terminals = Arc::new(Terminals::new(
                    me,
                    store.clone(),
                    path,
                    path.join("no-holder"),
                ));
                let workspaces =
                    Arc::new(Workspaces::new(me, store.clone(), path, terminals.clone()));
                let sessions = Arc::new(Sessions::new(
                    me,
                    store.clone(),
                    terminals.clone(),
                    path,
                    sessions::Config {
                        claude: vec!["claude".into()],
                        codex: vec!["codex".into()],
                        agy: vec!["agy".into()],
                        grok: vec!["grok".into()],
                        foundryd: "foundryd".into(),
                        claude_json: path.join(".claude.json"),
                        hook_port: 9,
                        gateway_url: None,
                        sandbox: None,
                    },
                ));
                let api = Api::new(
                    store.clone(),
                    peers,
                    terminals,
                    workspaces,
                    sessions,
                    Vec::new(),
                );
                let carrier = Arc::new(Answers::default());
                let book = Arc::new(Book::default());
                let reach = Reach {
                    carrier: carrier.clone(),
                    ..crate::api::factory::reach(&api)
                };
                let threads = FleetThreads::new(reach, runtime.handle().clone(), book.clone());
                let f = Fx {
                    _dir: dir,
                    _runtime: runtime,
                    me,
                    store,
                    carrier,
                    book,
                    threads,
                };
                f.sampled();
                f.settings(1, |settings| settings);
                f
            }

            fn sampled(&self) {
                self.store
                    .lock()
                    .unwrap()
                    .write_own(|version| {
                        AnyRecord::MachineSample(Record {
                            owner: self.me,
                            version,
                            deleted: false,
                            body: MachineSample {
                                free_memory: Size(8_000_000_000),
                                free_data_volume: Size(100_000_000_000),
                                ..MachineSample::fixture()
                            },
                        })
                    })
                    .unwrap();
            }

            fn settings(&self, seq: u64, with: impl FnOnce(SharedSettings) -> SharedSettings) {
                let mut settings = SharedSettings {
                    seq,
                    ..SharedSettings::default()
                };
                settings
                    .factory
                    .get_or_insert_with(Default::default)
                    .max_gates = 1;
                settings.limits.insert(
                    self.me,
                    Limits {
                        max_sessions: 4,
                        max_load_per_core: 1.0,
                        min_free_disk: Size(10_000_000_000),
                    },
                );
                assert!(
                    self.store
                        .lock()
                        .unwrap()
                        .apply_settings(with(settings))
                        .unwrap()
                );
            }

            fn answers(&self, answer: Result<Answer, CallError>) {
                self.carrier.answers.lock().unwrap().push_back(answer);
            }

            fn asked(&self) -> Vec<(String, Value)> {
                std::mem::take(&mut *self.carrier.asked.lock().unwrap())
            }

            fn path(&self, call: &str) -> String {
                format!("/api/machines/{}/director-thread/{call}", self.me)
            }

            fn session(&self, kind: ThreadKind) -> ThreadSession {
                ThreadSession {
                    kind,
                    machine: self.me,
                    workspace: WorkspaceId::random(),
                    session: SessionId::random(),
                }
            }

            fn started(&self) -> ThreadSession {
                let session = self.session(ThreadKind::HandOff);
                assert_eq!(self.threads.place(ThreadKind::HandOff), Ok(self.me));
                self.answers(Ok(says(201, &json!(session))));
                assert_eq!(
                    self.threads.start(self.me, start(ThreadKind::HandOff)),
                    Ok(session.clone())
                );
                self.asked();
                session
            }
        }

        fn says(status: u16, body: &Value) -> Answer {
            answer(status, &body.to_string())
        }

        fn files() -> Vec<ThreadFile> {
            vec![ThreadFile {
                name: "note-1.txt".to_owned(),
                text: "the note".to_owned(),
            }]
        }

        fn start(kind: ThreadKind) -> ThreadStart {
            ThreadStart {
                kind,
                effort: "high".to_owned(),
                files: files(),
                line: "Read note-1.txt.".to_owned(),
            }
        }

        fn no_slot() -> Result<MachineId, NotPlaced> {
            Err(NotPlaced {
                reason: "no gate slot is free".to_owned(),
                paused: false,
            })
        }

        #[test]
        fn a_thread_is_still_placed_after_a_panic_poisoned_the_store() {
            let f = Fx::new();
            let store = f.store.clone();
            let panicked = std::thread::spawn(move || {
                let _held = store.lock().unwrap();
                panic!("panics while holding the store");
            })
            .join();
            assert!(panicked.is_err());
            assert!(f.store.is_poisoned());
            assert_eq!(f.threads.place(ThreadKind::Conversation), Ok(f.me));
        }

        #[test]
        fn each_kind_is_placed_and_only_a_hand_off_takes_a_gate_slot() {
            let f = Fx::new();
            for _ in 0..2 {
                assert_eq!(f.threads.place(ThreadKind::Conversation), Ok(f.me));
            }
            assert_eq!(f.book.thread_slots(), 0);
            assert_eq!(f.threads.place(ThreadKind::HandOff), Ok(f.me));
            assert_eq!(f.book.thread_slots(), 1);
            assert_eq!(f.threads.place(ThreadKind::HandOff), no_slot());
            assert_eq!(f.threads.place(ThreadKind::Conversation), Ok(f.me));
            assert_eq!(f.asked(), []);
        }

        #[test]
        fn a_fleet_whose_only_machine_is_paused_says_so_and_one_out_of_disk_does_not() {
            let f = Fx::new();
            f.settings(2, |mut settings| {
                settings.paused.insert(f.me);
                settings
            });
            for kind in [ThreadKind::Conversation, ThreadKind::HandOff] {
                let refused = f.threads.place(kind).unwrap_err();
                assert!(refused.paused, "{refused:?}");
                assert!(!refused.reason.is_empty());
            }
            f.settings(3, |mut settings| {
                settings.limits.get_mut(&f.me).unwrap().min_free_disk = Size(200_000_000_000);
                settings
            });
            for kind in [ThreadKind::Conversation, ThreadKind::HandOff] {
                let refused = f.threads.place(kind).unwrap_err();
                assert!(!refused.paused, "{refused:?}");
                assert!(!refused.reason.is_empty());
            }
            assert_eq!(f.book.thread_slots(), 0);
        }

        #[test]
        fn only_a_machine_known_to_speak_the_sight_protocol_takes_its_files() {
            let f = Fx::new();
            let (older, newer, unknown) = (
                MachineId::random(),
                MachineId::random(),
                MachineId::random(),
            );
            assert!(f.threads.takes_sight(f.me));
            assert!(!f.threads.takes_sight(unknown));
            let protocols = BTreeMap::from([
                (older, DIRECTOR_SIGHT_SINCE - 1),
                (newer, DIRECTOR_SIGHT_SINCE),
            ]);
            assert!(!speaks_sight(&protocols, older));
            assert!(speaks_sight(&protocols, newer));
            assert!(!speaks_sight(&protocols, unknown));
        }

        #[test]
        fn a_listed_machine_known_to_be_too_old_keeps_the_council_from_being_asked() {
            let (old, new, unknown) = (
                MachineId::random(),
                MachineId::random(),
                MachineId::random(),
            );
            let listed = |id, name: &str| foundry_proto::settings::Machine {
                id,
                name: name.to_owned(),
                address: String::new(),
                key: Default::default(),
            };
            let mut settings = SharedSettings {
                machines: vec![
                    listed(old, "mac"),
                    listed(new, "vps"),
                    listed(unknown, "pi"),
                ],
                ..SharedSettings::default()
            };
            let protocols =
                BTreeMap::from([(old, COUNCIL_ASK_SINCE - 1), (new, COUNCIL_ASK_SINCE)]);
            assert_eq!(
                too_old_to_ask(&settings, &protocols),
                Some("mac runs a Foundry too old to ask the council; update it".to_owned())
            );
            settings.machines.remove(0);
            assert_eq!(too_old_to_ask(&settings, &protocols), None);
        }

        #[test]
        fn a_conversations_start_is_carried_with_no_workspace_and_takes_no_slot() {
            let f = Fx::new();
            let session = f.session(ThreadKind::Conversation);
            f.answers(Ok(says(201, &json!(session))));
            assert_eq!(
                f.threads.start(f.me, start(ThreadKind::Conversation)),
                Ok(session)
            );
            assert_eq!(
                f.asked(),
                [(
                    f.path("start"),
                    json!({"start": {
                        "kind": "conversation",
                        "effort": "high",
                        "files": [{"name": "note-1.txt", "text": "the note"}],
                        "line": "Read note-1.txt.",
                    }})
                )]
            );
            assert_eq!(f.book.thread_slots(), 0);
        }

        #[test]
        fn a_conversation_that_could_not_start_leaves_a_hand_offs_slot_alone() {
            let f = Fx::new();
            assert_eq!(f.threads.place(ThreadKind::HandOff), Ok(f.me));
            f.answers(Ok(says(500, &json!({"error": "no holder"}))));
            assert_eq!(
                f.threads.start(f.me, start(ThreadKind::Conversation)),
                Err(WorkerError::Failed("no holder".to_owned()))
            );
            assert_eq!(f.asked().len(), 1);
            assert_eq!(f.book.thread_slots(), 1);
        }

        #[test]
        fn each_hand_off_starts_in_a_workspace_of_its_own_and_ends_with_its_slot_given_back() {
            let f = Fx::new();
            let mut workspaces = Vec::new();
            for _ in 0..2 {
                let session = f.session(ThreadKind::HandOff);
                assert_eq!(f.threads.place(ThreadKind::HandOff), Ok(f.me));
                f.answers(Ok(says(201, &json!(session))));
                assert_eq!(
                    f.threads.start(f.me, start(ThreadKind::HandOff)),
                    Ok(session.clone())
                );
                let asked = f.asked();
                assert_eq!(asked.len(), 1);
                assert_eq!(asked[0].0, f.path("start"));
                assert_eq!(asked[0].1["start"], json!(start(ThreadKind::HandOff)));
                workspaces.push(asked[0].1["workspace"].as_str().unwrap().to_owned());
                assert_eq!(f.threads.place(ThreadKind::HandOff), no_slot());

                f.answers(Ok(answer(204, "")));
                assert_eq!(f.threads.end(&session), Ok(()));
                assert_eq!(
                    f.asked(),
                    [(
                        f.path("end"),
                        json!({
                            "kind": "hand-off",
                            "workspace": session.workspace,
                            "session": session.session,
                        })
                    )]
                );
                assert_eq!(f.book.thread_slots(), 0);
            }
            assert_ne!(workspaces[0], workspaces[1]);
        }

        #[test]
        fn a_hand_off_whose_start_fails_is_ended_by_its_workspace_and_gives_its_slot_back() {
            let f = Fx::new();
            for (refused, expected) in [
                (
                    Ok(says(500, &json!({"error": "no holder"}))),
                    WorkerError::Failed("no holder".to_owned()),
                ),
                (
                    Ok(says(
                        503,
                        &json!({"error": "no bwrap", "reason": SANDBOX_REFUSED}),
                    )),
                    WorkerError::Held("no bwrap".to_owned()),
                ),
                (
                    Err(CallError::Lost("mac".into())),
                    not_answered(&CallError::Lost("mac".into())),
                ),
                (
                    Ok(answer(201, "{}")),
                    WorkerError::Failed(
                        "the machine's answer is not the one this call has".to_owned(),
                    ),
                ),
            ] {
                assert_eq!(f.threads.place(ThreadKind::HandOff), Ok(f.me));
                f.answers(refused);
                f.answers(Err(CallError::Down("mac".into())));
                assert_eq!(
                    f.threads.start(f.me, start(ThreadKind::HandOff)),
                    Err(expected)
                );
                let asked = f.asked();
                assert_eq!(asked.len(), 2);
                assert_eq!(asked[1].0, f.path("end"));
                assert_eq!(
                    asked[1].1,
                    json!({"kind": "hand-off", "workspace": asked[0].1["workspace"]})
                );
                assert_eq!(f.book.thread_slots(), 0);
            }
        }

        #[test]
        fn a_hand_off_that_was_not_placed_is_not_started() {
            let f = Fx::new();
            let refused = f.threads.start(f.me, start(ThreadKind::HandOff));
            assert!(
                matches!(refused, Err(WorkerError::Failed(_))),
                "{refused:?}"
            );
            assert_eq!(f.asked(), []);
        }

        #[test]
        fn an_end_that_did_not_reach_its_machine_still_gives_the_slot_back() {
            let f = Fx::new();
            let session = f.started();
            f.answers(Err(CallError::Offline("mac".into())));
            assert!(matches!(
                f.threads.end(&session),
                Err(WorkerError::Unreachable(_))
            ));
            assert_eq!(f.book.thread_slots(), 0);
        }

        #[test]
        fn a_message_is_carried_with_its_files_and_a_refusal_keeps_the_machines_words() {
            let f = Fx::new();
            let session = f.session(ThreadKind::Conversation);
            let send = || {
                f.threads
                    .send(&session, files(), "Read note-1.txt.".to_owned())
            };
            f.answers(Ok(answer(204, "")));
            assert_eq!(send(), Ok(()));
            assert_eq!(
                f.asked(),
                [(
                    f.path("send"),
                    json!({
                        "session": session,
                        "files": [{"name": "note-1.txt", "text": "the note"}],
                        "line": "Read note-1.txt.",
                    })
                )]
            );
            for (status, expected) in [
                (409, WorkerError::Held("said".to_owned())),
                (500, WorkerError::Failed("said".to_owned())),
                (410, WorkerError::Gone("said".to_owned())),
                (404, WorkerError::Gone("said".to_owned())),
            ] {
                f.answers(Ok(says(status, &json!({"error": "said"}))));
                assert_eq!(send(), Err(expected));
            }
            f.answers(Err(CallError::Older("mac".into())));
            assert!(matches!(send(), Err(WorkerError::Failed(_))));
        }

        #[test]
        fn a_read_gives_what_the_machine_said_and_an_ended_part_gives_its_slot_back() {
            let f = Fx::new();
            let session = f.started();
            let rest = ThreadRead {
                state: ThreadState::Rest {
                    turn: 2,
                    text: "done".to_owned(),
                },
                path: Some("/t.jsonl".to_owned()),
                transcript: Some(ThreadTranscript {
                    tokens: 6543,
                    compacted: true,
                }),
            };
            f.answers(Ok(says(200, &json!(rest))));
            assert_eq!(f.threads.read(&session), Ok(rest));
            assert_eq!(f.asked(), [(f.path("read"), json!({"session": session}))]);
            f.answers(Ok(answer(200, "[]")));
            assert!(matches!(
                f.threads.read(&session),
                Err(WorkerError::Failed(_))
            ));
            f.answers(Err(CallError::Offline("mac".into())));
            assert!(matches!(
                f.threads.read(&session),
                Err(WorkerError::Unreachable(_))
            ));
            assert_eq!(f.book.thread_slots(), 1);

            let ended = ThreadRead {
                state: ThreadState::Ended {
                    reason: "it exited".to_owned(),
                },
                path: None,
                transcript: None,
            };
            f.answers(Ok(says(200, &json!(ended))));
            assert_eq!(f.threads.read(&session), Ok(ended));
            assert_eq!(f.book.thread_slots(), 0);
        }

        #[test]
        fn the_last_messages_of_a_machine_s_sessions_are_asked_of_it_in_one_call() {
            let f = Fx::new();
            let session = f.started();
            let said = LastMessages {
                messages: [(session.session, "done".to_owned())].into(),
            };
            let ask = || f.threads.last_messages(session.machine, &[session.session]);
            f.answers(Ok(says(200, &json!(said))));
            assert_eq!(ask(), Ok(said));
            assert_eq!(
                f.asked(),
                [(
                    f.path("last-messages"),
                    json!({"sessions": [session.session]})
                )]
            );
            f.answers(Err(CallError::Older("mac".into())));
            assert!(matches!(ask(), Err(WorkerError::Failed(said)) if said.contains("mac")));
        }

        struct Silent;

        impl Carrier for Silent {
            fn call<'a>(
                &'a self,
                _path: &'a str,
                _body: &'a [u8],
            ) -> Answering<'a, Result<Answer, CallError>> {
                Box::pin(std::future::pending())
            }
        }

        #[test]
        fn a_machine_that_never_answers_for_last_messages_is_given_up_on() {
            let mut f = Fx::new();
            f.threads.worker.reach.carrier = Arc::new(Silent);
            let (told, hears) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let asked = f.threads.last_messages(f.me, &[SessionId::random()]);
                let _ = told.send(asked);
            });
            let asked = hears.recv_timeout(std::time::Duration::from_secs(30));
            assert!(
                matches!(&asked, Ok(Err(WorkerError::Unreachable(_)))),
                "{asked:?}"
            );
        }

        fn told(answer: Result<Answer, CallError>) -> Told {
            let f = Fx::new();
            let session = f.started();
            f.answers(answer);
            f.threads.message(session.machine, &ask(session.session))
        }

        fn ask(session: SessionId) -> MessageAsk {
            MessageAsk {
                key: "k-1-0".into(),
                session,
                text: "Rebase it.".into(),
                answer: true,
                send: true,
            }
        }

        #[test]
        fn a_message_is_asked_of_the_session_s_machine_and_its_answer_read() {
            let f = Fx::new();
            let session = f.started();
            let read = MessageRead::Answered {
                text: "Done.".into(),
            };
            f.answers(Ok(says(200, &json!(read))));
            assert_eq!(
                f.threads.message(session.machine, &ask(session.session)),
                Told::Read(read)
            );
            assert_eq!(
                f.asked(),
                [(
                    f.path("message"),
                    json!({
                        "key": "k-1-0",
                        "session": session.session,
                        "text": "Rebase it.",
                        "answer": true,
                        "send": true
                    })
                )]
            );
        }

        #[test]
        fn a_machine_below_the_message_protocol_refuses_it_by_name() {
            let told = told(Err(CallError::Older("mac".into())));
            assert!(
                matches!(&told, Told::Refused(said) if said.contains("mac")),
                "{told:?}"
            );
        }

        #[test]
        fn a_message_is_only_called_unsent_when_no_machine_can_have_it() {
            for error in [
                CallError::Offline("mac".into()),
                CallError::Down("mac".into()),
            ] {
                let told = told(Err(error));
                assert!(matches!(told, Told::NotSent(_)), "{told:?}");
            }
            for answer in [
                Err(CallError::Lost("mac".into())),
                Err(CallError::Unread("mac".into())),
                Ok(says(500, &json!({"error": "the disk is full"}))),
                Ok(says(200, &json!("nonsense"))),
            ] {
                let told = told(answer);
                assert!(matches!(told, Told::MaybeSent(_)), "{told:?}");
            }
        }

        #[test]
        fn a_machine_that_never_answers_for_a_message_may_have_sent_it() {
            let mut f = Fx::new();
            f.threads.worker.reach.carrier = Arc::new(Silent);
            let (tell, hears) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tell.send(f.threads.message(f.me, &ask(SessionId::random())));
            });
            let told = hears.recv_timeout(std::time::Duration::from_secs(30));
            assert!(matches!(&told, Ok(Told::MaybeSent(_))), "{told:?}");
        }

        #[test]
        fn a_part_its_machine_no_longer_knows_gives_its_slot_back() {
            let f = Fx::new();
            let session = f.started();
            f.answers(Ok(says(404, &json!({"error": "no such session"}))));
            assert_eq!(
                f.threads.read(&session),
                Err(WorkerError::Gone("no such session".to_owned()))
            );
            assert_eq!(f.book.thread_slots(), 0);
        }
    }

    mod factory_file {
        use super::*;

        #[test]
        fn a_file_read_is_the_file_route_with_the_path_and_the_commit() {
            let id = uuid::Uuid::from_u128(0x55);

            let request = file_request(WorkspaceId(id), FactoryFile::AcReceipt, "abc123");

            assert_eq!(
                request,
                Request {
                    path: format!("/api/workspaces/{id}/factory/file"),
                    body: Some(serde_json::json!({
                        "path": ".factory/ac-receipt.txt",
                        "commit": "abc123",
                    })),
                }
            );
        }

        #[test]
        fn the_answer_is_read_into_a_file_read_and_a_missing_file_has_no_text() {
            let read = file_read(&answer(
                200,
                r#"{"text":null,"head":"abc","status":["a.rs"],"blobs":["a.rs"],"texts":{"a.rs":"x"}}"#,
            ))
            .unwrap();

            assert_eq!(
                read,
                FileRead {
                    text: None,
                    head: "abc".into(),
                    status: vec!["a.rs".into()],
                    blobs: ["a.rs".to_owned()].into(),
                    texts: [("a.rs".to_owned(), "x".to_owned())].into(),
                    too_large: Vec::new(),
                }
            );
        }

        #[test]
        fn a_refused_or_unreadable_answer_is_a_failure_naming_the_reason() {
            let refused = file_read(&answer(404, "no workspace x here"));
            let unreadable = file_read(&answer(200, "not json"));

            assert_eq!(
                refused,
                Err(WorkerError::Failed("no workspace x here".into()))
            );
            assert!(
                matches!(unreadable, Err(WorkerError::Failed(_))),
                "{unreadable:?}"
            );
        }
    }

    mod factory_resume {
        use super::*;
        use crate::factory::worker::{ResumeRefused, Resumed};

        fn session() -> SessionId {
            SessionId(uuid::Uuid::from_u128(0x51))
        }

        fn start() -> FactoryStart {
            FactoryStart {
                builder: String::new(),
                project: foundry_proto::ids::ProjectId(uuid::Uuid::from_u128(9)),
                login: "bot".into(),
                model: "opus".into(),
                effort: "high".into(),
                run: Some(foundry_proto::factory::RunId::new("a/b", 7, 2).unwrap()),
                suite_elsewhere: false,
                provider: foundry_proto::factory::Provider::Claude,
            }
        }

        #[test]
        fn the_request_names_the_session_and_carries_the_start_and_the_first_message() {
            let first = Message {
                line: "go".into(),
                body: None,
            };
            let request = resume_request(session(), &start(), &first, None);
            assert_eq!(
                request.path,
                format!("/api/sessions/{}/factory/resume", session())
            );
            let body = request.body.unwrap();
            assert_eq!(body["login"], "bot");
            assert_eq!(body["model"], "opus");
            assert_eq!(body["message"]["line"], "go");
            assert!(body["run"].is_string());
            assert!(body.get("comment").is_none());

            let request = resume_request(session(), &start(), &first, Some(31));
            assert_eq!(request.body.unwrap()["comment"], 31);
        }

        #[test]
        fn asking_whether_it_started_names_the_session_and_the_run_alone() {
            let run = foundry_proto::factory::RunId::new("a/b", 7, 2).unwrap();
            let request = resumed_request(session(), &run);
            assert_eq!(
                request.path,
                format!("/api/sessions/{}/factory/resumed", session())
            );
            assert_eq!(
                request.body.unwrap(),
                serde_json::json!({ "run": run.to_string() })
            );
        }

        #[test]
        fn only_a_machine_that_says_so_has_started_nothing() {
            let (s, t) = (uuid::Uuid::from_u128(0xa), uuid::Uuid::from_u128(0xb));
            let ids = format!(r#"{{"session":"{s}","terminal":"{t}","comment":31}}"#);
            assert_eq!(
                already_resumed_answer(Ok(answer(200, r#"{"started":false}"#))).unwrap(),
                None
            );
            assert_eq!(
                already_resumed_answer(Ok(answer(200, &ids))).unwrap(),
                Some(Resumed {
                    session: SessionId(s),
                    terminal: TerminalId(t),
                    comment: Some(31)
                })
            );
            for status in [409, 426, 500, 503] {
                assert!(
                    matches!(
                        already_resumed_answer(Ok(answer(status, r#"{"error":"x"}"#))),
                        Err(ResumeRefused::Failed(_))
                    ),
                    "{status}"
                );
            }
            assert!(matches!(
                already_resumed_answer(Ok(answer(200, "{}"))),
                Err(ResumeRefused::Failed(_))
            ));
            for never_asked in [
                CallError::Older("peer".into()),
                CallError::NotListed(MachineId(uuid::Uuid::from_u128(7))),
            ] {
                let why = never_asked.to_string();
                assert!(
                    matches!(
                        already_resumed_answer(Err(never_asked)),
                        Err(ResumeRefused::Failed(_))
                    ),
                    "{why}"
                );
            }
            assert!(matches!(
                already_resumed_answer(Ok(answer(
                    503,
                    &format!(r#"{{"error":"x","reason":"{UNANSWERED}"}}"#)
                ))),
                Err(ResumeRefused::Unreachable(_))
            ));
        }

        #[test]
        fn an_answer_names_the_comment_the_session_was_started_with() {
            let (s, t) = (uuid::Uuid::from_u128(0xa), uuid::Uuid::from_u128(0xb));
            let body = format!(r#"{{"session":"{s}","terminal":"{t}","comment":31}}"#);
            assert_eq!(resumed(Ok(answer(200, &body))).unwrap().comment, Some(31));
        }

        #[test]
        fn an_answer_with_ids_is_a_resumed_session() {
            let (s, t) = (uuid::Uuid::from_u128(0xa), uuid::Uuid::from_u128(0xb));
            let body = format!(r#"{{"session":"{s}","terminal":"{t}"}}"#);
            assert_eq!(
                resumed(Ok(answer(200, &body))).unwrap(),
                Resumed {
                    session: SessionId(s),
                    terminal: TerminalId(t),
                    comment: None
                }
            );
        }

        #[test]
        fn an_answer_without_ids_is_failed() {
            assert!(matches!(
                resumed(Ok(answer(200, "{}"))),
                Err(ResumeRefused::Failed(_))
            ));
        }

        #[test]
        fn each_refusal_of_the_route_has_its_own_kind() {
            let kind = |status: u16| resumed(Ok(answer(status, r#"{"error":"why"}"#))).unwrap_err();
            assert_eq!(kind(410), ResumeRefused::Gone("why".into()));
            assert_eq!(kind(404), ResumeRefused::Unknown("why".into()));
            assert_eq!(kind(409), ResumeRefused::Refused("why".into()));
            assert_eq!(kind(426), ResumeRefused::Refused("why".into()));
            assert_eq!(kind(500), ResumeRefused::Failed("why".into()));
            assert_eq!(kind(400), ResumeRefused::Failed("why".into()));
        }

        #[test]
        fn an_answer_no_route_gave_is_unreachable_and_the_routes_own_503_is_failed() {
            for status in [500, 502, 503, 504] {
                let body = r#"{"error":"why","reason":"unanswered"}"#;
                assert_eq!(
                    resumed(Ok(answer(status, body))).unwrap_err(),
                    ResumeRefused::Unreachable("why".into()),
                    "{status}"
                );
            }
            assert_eq!(
                resumed(Ok(answer(503, r#"{"error":"why"}"#))).unwrap_err(),
                ResumeRefused::Failed("why".into())
            );
        }

        #[test]
        fn a_call_with_no_answer_is_unreachable_and_one_to_an_older_machine_is_refused() {
            for error in [
                CallError::Offline("mac".into()),
                CallError::Down("mac".into()),
                CallError::Lost("mac".into()),
                CallError::Refused("the owner is not known yet".into()),
            ] {
                assert!(
                    matches!(resumed(Err(error)), Err(ResumeRefused::Unreachable(_))),
                    "unreachable"
                );
            }
            for error in [
                CallError::NotListed(MachineId(uuid::Uuid::from_u128(7))),
                CallError::Older("mac".into()),
            ] {
                assert!(
                    matches!(resumed(Err(error)), Err(ResumeRefused::Refused(_))),
                    "refused"
                );
            }
        }

        #[test]
        fn a_comments_resume_that_could_not_be_sent_is_not_refused_by_the_machine() {
            let never_sent: [fn() -> CallError; 2] = [
                || CallError::NotListed(MachineId(uuid::Uuid::from_u128(7))),
                || CallError::Older("mac".into()),
            ];
            for error in never_sent {
                let why = error().to_string();
                assert_eq!(
                    resumed_by(Err(error()), Some(31)).unwrap_err(),
                    ResumeRefused::Unreachable(why.clone())
                );
                assert_eq!(
                    resumed_by(Err(error()), None).unwrap_err(),
                    ResumeRefused::Refused(why)
                );
            }
            assert_eq!(
                resumed_by(Ok(answer(409, r#"{"error":"why"}"#)), Some(31)).unwrap_err(),
                ResumeRefused::Refused("why".into())
            );
        }
    }
}
