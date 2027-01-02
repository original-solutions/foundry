use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, BufRead as _, BufReader, ErrorKind};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::{Path as Named, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use foundry_proto::director_thread::{
    CouncilAsked, CouncilPlace, DirectorAct, DirectorActionState, DirectorAnswer, DirectorEvent,
    DirectorEventKind, DirectorMessageId, DirectorWork,
};
use foundry_proto::factory::{FactoryBody, IssueKey, Provider, RunId};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::settings::Stamp;
use foundry_proto::state::SessionState;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;
use uuid::fmt::Hyphenated;

use super::{
    ApiError, acting_elsewhere, answered, hidden, not_carried, on_store, parse_id, untaken,
};
use crate::coordinator::Coordinator;
use crate::factory::director_thread::acts::Results;
use crate::factory::director_thread::conversation::{running, waiting};
use crate::factory::director_thread::sessions::{ThreadKind, ThreadSessions, conversation_folder};
use crate::factory::director_thread::{DirectorThread, DirectorThreadError, settled};
use crate::factory::gate::is_directors;
use crate::factory::ledger::Hide;
use crate::secrets::{Hider, Secrets};
use crate::store::{Store, StoreError};
use crate::sync::Peers;
use crate::sync::call::CallError;

const REMOVED_PROJECT: &str = "a removed project";
const LATER_STATE: &str = "A later build wrote the result.";
const PROJECTS: &str = "projects";
const MESSAGES: &str = "/api/director/messages";
pub(crate) const MESSAGE_LIMIT: usize = 8_000;
const NOT_REACHED: &str = "The Director cannot be reached. Your message was not sent";

struct Held {
    store: Arc<Mutex<Store>>,
    me: MachineId,
    secrets: Arc<dyn Secrets>,
    claude: Option<PathBuf>,
    data: PathBuf,
    sessions: Arc<dyn ThreadSessions>,
}

pub fn router(
    store: Arc<Mutex<Store>>,
    me: MachineId,
    secrets: Arc<dyn Secrets>,
    claude: Option<PathBuf>,
    data: PathBuf,
    sessions: Arc<dyn ThreadSessions>,
) -> Router {
    Router::new()
        .route("/api/director/thread", get(thread))
        .route("/api/machines/{id}/director/work", post(work))
        .with_state(Arc::new(Held {
            store,
            me,
            secrets,
            claude,
            data,
            sessions,
        }))
}

struct Sending {
    coordinator: Arc<Coordinator>,
    thread: Arc<DirectorThread>,
    peers: Peers,
}

pub fn messages(
    coordinator: Arc<Coordinator>,
    store: Arc<Mutex<Store>>,
    peers: Peers,
    hide: Hide,
) -> Router {
    let wall = Arc::new(crate::wall::system_ms);
    let thread = Arc::new(DirectorThread::new(store, peers.me(), hide, wall));
    Router::new()
        .route(MESSAGES, post(message))
        .with_state(Arc::new(Sending {
            coordinator,
            thread,
            peers,
        }))
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct DirectorMessageSent {
    id: DirectorMessageId,
}

#[derive(Deserialize)]
struct Written {
    text: String,
}

async fn message(
    State(sending): State<Arc<Sending>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let refused = |status, why: &str| ApiError::Rejected(status, why.to_owned());
    let Ok(Written { text }) = serde_json::from_slice(&body) else {
        return Err(refused(
            StatusCode::BAD_REQUEST,
            "the body must be {\"text\": \"...\"}",
        ));
    };
    if text.trim().is_empty() {
        return Err(refused(
            StatusCode::UNPROCESSABLE_ENTITY,
            "the message is empty",
        ));
    }
    if text.chars().count() > MESSAGE_LIMIT {
        return Err(refused(
            StatusCode::UNPROCESSABLE_ENTITY,
            &format!(
                "the message is longer than {},{:03} characters",
                MESSAGE_LIMIT / 1_000,
                MESSAGE_LIMIT % 1_000
            ),
        ));
    }
    let not_reached = || refused(StatusCode::SERVICE_UNAVAILABLE, NOT_REACHED);
    if let Some(acting) =
        acting_elsewhere(&sending.coordinator, &sending.peers, &headers, NOT_REACHED).await?
    {
        return match sending.peers.call(acting, MESSAGES, None, &body).await {
            Ok(answer) if untaken(&answer) => Err(not_reached()),
            Ok(answer) => Ok(answered(answer)),
            Err(
                CallError::NotListed(_)
                | CallError::Offline(_)
                | CallError::Older(_)
                | CallError::Down(_),
            ) => Err(not_reached()),
            Err(unsure @ (CallError::Lost(_) | CallError::Unread(_) | CallError::Refused(_))) => {
                Ok(not_carried(&unsure))
            }
        };
    }
    let id = DirectorMessageId(Uuid::new_v4());
    let thread = sending.thread.clone();
    let stored = tokio::task::spawn_blocking(move || thread.message(id, &text))
        .await
        .map_err(|error| refused(StatusCode::INTERNAL_SERVER_ERROR, &error.to_string()))?;
    match stored {
        Ok(_) => Ok(Json(DirectorMessageSent { id }).into_response()),
        Err(DirectorThreadError::Store(error)) => Err(error.into()),
        Err(error @ DirectorThreadError::NotStored { .. }) => Err(refused(
            StatusCode::INTERNAL_SERVER_ERROR,
            &error.to_string(),
        )),
    }
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct DirectorThreadList {
    entries: Vec<DirectorThreadEntry>,
    paused: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    conversation: Option<DirectorConversation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    replying: Option<DirectorMessageId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    held: Option<String>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub(crate) struct DirectorConversation {
    machine: MachineId,
    workspace: WorkspaceId,
    terminal: TerminalId,
    session: SessionId,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
enum DirectorThreadEntry {
    Event(DirectorEventEntry),
    Message(DirectorMessageEntry),
    Reply(DirectorReplyEntry),
    Summary(DirectorSummaryEntry),
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
struct DirectorEventEntry {
    stamp: Stamp,
    at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    project: Option<ProjectId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    project_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    issue: Option<IssueKey>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    run: Option<RunId>,
    event: DirectorEventKind,
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    work: Option<MachineId>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(optional, as = "Option<Vec<DirectorActionLine>>"))]
    actions: Vec<DirectorActionLine>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
struct DirectorMessageEntry {
    stamp: Stamp,
    at: String,
    id: DirectorMessageId,
    text: String,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
struct DirectorReplyEntry {
    stamp: Stamp,
    at: String,
    message: DirectorMessageId,
    asked: String,
    #[serde(flatten)]
    answer: DirectorAnswer,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    work: Option<MachineId>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(optional, as = "Option<Vec<DirectorActionLine>>"))]
    actions: Vec<DirectorActionLine>,
    #[serde(skip_serializing_if = "none_left")]
    #[cfg_attr(test, ts(optional, as = "Option<u32>"))]
    left: u32,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(test, ts(optional, as = "Option<bool>"))]
    follow_up: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    decision: Option<CouncilPlace>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
struct DirectorActionLine {
    act: DirectorAct,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(optional, as = "Option<Vec<String>>"))]
    releases: Vec<String>,
    #[serde(flatten)]
    state: DirectorActionState,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    result: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    council: Option<CouncilAsked>,
}

fn none_left(left: &u32) -> bool {
    *left == 0
}

fn action_lines(place: &Stamp, acts: &[DirectorAct], results: &Results) -> Vec<DirectorActionLine> {
    (0..)
        .zip(acts)
        .map(|(index, act)| {
            let held = results.held_at(place, index);
            DirectorActionLine {
                act: act.clone(),
                releases: held.map(|held| held.releases.clone()).unwrap_or_default(),
                result: held.and_then(|held| held.result.clone()),
                council: held.and_then(|held| held.council.clone()),
                state: held.map_or(DirectorActionState::Asked, |held| known(&held.state)),
            }
        })
        .collect()
}

pub(super) fn known(state: &DirectorActionState) -> DirectorActionState {
    match state {
        DirectorActionState::Later => DirectorActionState::Unknown {
            reason: LATER_STATE.to_owned(),
        },
        known => known.clone(),
    }
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
struct DirectorSummaryEntry {
    stamp: Stamp,
    at: String,
    text: String,
    learnings: Vec<DirectorProposedLearning>,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
struct DirectorProposedLearning {
    project: ProjectId,
    project_name: String,
    text: String,
    events: Vec<String>,
    saved: bool,
}

async fn thread(State(held): State<Arc<Held>>) -> Result<Json<DirectorThreadList>, ApiError> {
    let (mut list, waits) = on_store(&held.store, |store| {
        let settings = store.settings()?;
        let names = settings
            .projects
            .into_iter()
            .map(|project| (project.id, project.name))
            .collect();
        let saved = store
            .director_saved()?
            .into_iter()
            .map(|saved| (saved.summary, saved.proposal))
            .collect();
        let thread = settled(store.director_thread()?);
        let results = Results::of(store.director_actions()?);
        let session = running(store, &thread)?;
        let waits = waiting(&thread).map(|message| message.id);
        let works = session
            .as_ref()
            .is_some_and(|session| session.body.state == SessionState::Working);
        let replying = waits.filter(|_| works);
        let list = DirectorThreadList {
            entries: entries(thread, &names, &saved, &results),
            paused: settings.director.paused,
            conversation: session.map(|session| DirectorConversation {
                machine: session.owner,
                workspace: session.body.workspace,
                terminal: session.body.terminal,
                session: session.body.id,
            }),
            replying,
            held: None,
        };
        Ok((list, waits.is_some() && !works))
    })
    .await?;
    if waits {
        let sessions = held.sessions.clone();
        list.held = tokio::task::spawn_blocking(move || sessions.place(ThreadKind::Conversation))
            .await
            .map_err(|error| {
                ApiError::Rejected(StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
            })?
            .err()
            .map(|refused| refused.reason);
    }
    Ok(Json(list))
}

fn entries(
    thread: Vec<FactoryBody>,
    names: &HashMap<ProjectId, String>,
    saved: &HashSet<(Stamp, u32)>,
    results: &Results,
) -> Vec<DirectorThreadEntry> {
    let asked: HashMap<DirectorMessageId, String> = thread
        .iter()
        .filter_map(|body| match body {
            FactoryBody::DirectorMessage(message) => Some((message.id, message.text.clone())),
            _ => None,
        })
        .collect();
    thread
        .into_iter()
        .filter_map(|body| match body {
            FactoryBody::DirectorEvent(event) => Some(DirectorThreadEntry::Event(event_entry(
                event, names, results,
            ))),
            FactoryBody::DirectorMessage(message) => {
                Some(DirectorThreadEntry::Message(DirectorMessageEntry {
                    stamp: message.place,
                    at: message.at,
                    id: message.id,
                    text: message.text,
                }))
            }
            FactoryBody::DirectorReply(reply) => {
                let asked = asked.get(&reply.message)?.clone();
                let actions = action_lines(&reply.place, &reply.actions, results);
                Some(DirectorThreadEntry::Reply(DirectorReplyEntry {
                    stamp: reply.place,
                    at: reply.at,
                    message: reply.message,
                    asked,
                    actions,
                    left: reply.left,
                    follow_up: reply.follow_up,
                    decision: reply.decision,
                    answer: reply.answer,
                    work: reply.work.map(|work| work.machine),
                }))
            }
            FactoryBody::DirectorSummary(summary) => {
                let learnings = (0..)
                    .zip(summary.learnings)
                    .map(|(proposal, learning)| DirectorProposedLearning {
                        project: learning.project,
                        project_name: names
                            .get(&learning.project)
                            .cloned()
                            .unwrap_or_else(|| REMOVED_PROJECT.to_owned()),
                        text: learning.text,
                        events: learning
                            .quotes
                            .into_iter()
                            .map(|quote| quote.text)
                            .collect(),
                        saved: saved.contains(&(summary.place, proposal)),
                    })
                    .collect();
                Some(DirectorThreadEntry::Summary(DirectorSummaryEntry {
                    stamp: summary.place,
                    at: summary.at,
                    text: summary.text,
                    learnings,
                }))
            }
            _ => None,
        })
        .collect()
}

fn event_entry(
    event: DirectorEvent,
    names: &HashMap<ProjectId, String>,
    results: &Results,
) -> DirectorEventEntry {
    DirectorEventEntry {
        actions: action_lines(&event.place, &event.actions, results),
        stamp: event.place,
        at: event.at,
        project: event.project,
        project_name: event.project.and_then(|id| names.get(&id).cloned()),
        issue: event.issue,
        run: event.run,
        event: event.event,
        text: event.text,
        work: event.work.map(|work| work.machine),
    }
}

#[derive(Deserialize)]
struct Asked {
    stamp: Stamp,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum DirectorWorkShown {
    Kept { steps: Vec<DirectorStep> },
    Gone,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum DirectorStep {
    Said { text: String },
    Call { line: String },
}

async fn work(
    State(held): State<Arc<Held>>,
    Named(id): Named<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let machine = parse_id(&id, "machine", MachineId)?;
    if machine != held.me {
        return Err(ApiError::NotFound(format!(
            "machine {machine} keeps its own Director sessions' work, not this one"
        )));
    }
    let Ok(Asked { stamp }) = serde_json::from_slice(&body) else {
        return Ok((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "the body must be {\"stamp\": {\"seq\": N, \"by\": \"<machine id>\"}}",
                "reason": "bad_stamp",
            })),
        )
            .into_response());
    };
    let me = held.me;
    let conversation = conversation_folder(&held.data);
    let found = on_store(&held.store, move |store| {
        let Some(kept) = store
            .director_thread()?
            .into_iter()
            .find(|entry| entry.place() == Some(stamp))
            .and_then(work_of)
            .filter(|work| work.machine == me)
        else {
            return Ok(None);
        };
        let Some(session) = director_folder(store, me, &conversation, &kept.transcript)? else {
            return Ok(None);
        };
        Ok(Some((kept, session, store.accounts()?)))
    })
    .await?;
    let Some((kept, session, accounts)) = found else {
        return Err(not_held());
    };
    let folders = accounts
        .into_iter()
        .filter(|account| account.owner == held.me && account.provider == Provider::Claude)
        .map(|account| PathBuf::from(account.directory))
        .chain(held.claude.clone())
        .map(|claude| claude.join(PROJECTS))
        .collect::<Vec<_>>();
    let secrets = held.secrets.clone();
    let shown = tokio::task::spawn_blocking(move || shown(&kept, &folders, &session, &*secrets))
        .await
        .map_err(|error| unread(&io::Error::other(error)))??;
    Ok(Json(shown).into_response())
}

fn director_folder(
    store: &Store,
    me: MachineId,
    conversation: &Path,
    transcript: &str,
) -> Result<Option<String>, StoreError> {
    let Some(folder) = Path::new(transcript)
        .parent()
        .and_then(Path::file_name)
        .and_then(OsStr::to_str)
    else {
        return Ok(None);
    };
    if folder == encoded(conversation) {
        return Ok(Some(folder.to_owned()));
    }
    let Some(id) = folder
        .len()
        .checked_sub(Hyphenated::LENGTH)
        .and_then(|start| folder.get(start..))
        .and_then(|id| id.parse().ok())
    else {
        return Ok(None);
    };
    let its = store.workspace(WorkspaceId(id))?.is_some_and(|held| {
        held.owner == me
            && is_directors(&held.body.name)
            && folder.ends_with(&format!(
                "-worktrees-{}-{}",
                held.body.project, held.body.id
            ))
    });
    Ok(its.then(|| folder.to_owned()))
}

fn encoded(folder: &Path) -> String {
    folder
        .canonicalize()
        .unwrap_or_else(|_| folder.to_owned())
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

fn not_held() -> ApiError {
    ApiError::NotFound(
        "this machine holds no work for that entry of the Director thread".to_owned(),
    )
}

fn unread(error: &io::Error) -> ApiError {
    ApiError::Rejected(
        StatusCode::INTERNAL_SERVER_ERROR,
        format!(
            "the session's transcript could not be read: {}",
            error.kind()
        ),
    )
}

fn shown(
    work: &DirectorWork,
    folders: &[PathBuf],
    session: &str,
    secrets: &dyn Secrets,
) -> Result<DirectorWorkShown, ApiError> {
    let steps = match find(work, folders, session).map_err(|error| unread(&error))? {
        Found::Outside => return Err(not_held()),
        Found::Gone => None,
        Found::At(file) => read_steps(&file, work).map_err(|error| unread(&error))?,
    };
    let Some(steps) = steps else {
        return Ok(DirectorWorkShown::Gone);
    };
    let hider = hidden::hider(secrets).map_err(|hidden::Unreadable| hidden::not_shown("work"))?;
    Ok(DirectorWorkShown::Kept {
        steps: hide_steps(steps, &hider),
    })
}

fn work_of(entry: FactoryBody) -> Option<DirectorWork> {
    match entry {
        FactoryBody::DirectorEvent(event) => event.work,
        FactoryBody::DirectorReply(reply) => reply.work.map(|work| DirectorWork {
            turn: Some(reply.message),
            ..work
        }),
        _ => None,
    }
}

fn hide_steps(steps: Vec<DirectorStep>, hider: &Hider) -> Vec<DirectorStep> {
    steps
        .into_iter()
        .map(|step| match step {
            DirectorStep::Said { text } => DirectorStep::Said {
                text: hider.hide(&text),
            },
            DirectorStep::Call { line } => DirectorStep::Call {
                line: hider.hide(&line),
            },
        })
        .collect()
}

enum Found {
    At(PathBuf),
    Gone,
    Outside,
}

fn find(work: &DirectorWork, folders: &[PathBuf], session: &str) -> io::Result<Found> {
    let named = Path::new(&work.transcript);
    if !named.is_absolute()
        || named.extension().is_none_or(|kind| kind != "jsonl")
        || named.components().any(|part| part == Component::ParentDir)
        || !folders
            .iter()
            .any(|folder| named.starts_with(folder.join(session)))
    {
        return Ok(Found::Outside);
    }
    let real = match named.canonicalize() {
        Ok(real) => real,
        Err(error) if no_file(&error) => return Ok(Found::Gone),
        Err(error) => return Err(error),
    };
    let inside = folders
        .iter()
        .filter_map(|folder| folder.canonicalize().ok())
        .any(|folder| real.starts_with(folder.join(session)));
    Ok(match inside {
        false => Found::Outside,
        true if real.is_file() => Found::At(real),
        true => Found::Gone,
    })
}

fn read_steps(file: &Path, work: &DirectorWork) -> io::Result<Option<Vec<DirectorStep>>> {
    let file = match File::open(file) {
        Ok(file) => file,
        Err(error) if no_file(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut lines = BufReader::new(file);
    let turn = work.turn.map(|id| id.0.to_string());
    let mut steps = turn.is_none().then(Vec::new);
    let mut line = Vec::new();
    loop {
        line.clear();
        if lines.read_until(b'\n', &mut line)? == 0 {
            return Ok(steps);
        }
        let Ok(entry) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        if ["isSidechain", "isCompactSummary", "isMeta"]
            .iter()
            .any(|mark| entry[*mark] == Value::Bool(true))
        {
            continue;
        }
        match entry["type"].as_str() {
            Some("user") => {
                let (Some(turn), Some(prompt)) = (&turn, prompt(&entry)) else {
                    continue;
                };
                if steps.is_some() {
                    return Ok(steps);
                }
                if prompt.contains(turn) {
                    steps = Some(Vec::new());
                }
            }
            Some("assistant") => {
                if let Some(steps) = &mut steps {
                    steps.extend(blocks(&entry).iter().filter_map(step));
                }
            }
            _ => {}
        }
    }
}

fn no_file(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

fn blocks(entry: &Value) -> &[Value] {
    entry["message"]["content"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn prompt(entry: &Value) -> Option<String> {
    if let Some(text) = entry["message"]["content"].as_str() {
        return Some(text.to_owned());
    }
    let texts: Vec<&str> = blocks(entry)
        .iter()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .collect();
    (!texts.is_empty()).then(|| texts.join("\n"))
}

fn step(block: &Value) -> Option<DirectorStep> {
    match block["type"].as_str()? {
        "text" => {
            let text = block["text"].as_str()?.trim();
            (!text.is_empty()).then(|| DirectorStep::Said {
                text: text.to_owned(),
            })
        }
        "tool_use" => {
            let name = block["name"].as_str()?;
            let subject = match name {
                "Read" => block["input"]["file_path"].as_str(),
                "Grep" | "Glob" => block["input"]["pattern"].as_str(),
                _ => None,
            };
            let line = format!("{name} {}", subject.unwrap_or_default());
            Some(DirectorStep::Call {
                line: line.split_whitespace().collect::<Vec<_>>().join(" "),
            })
        }
        _ => None,
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    mod director_thread {
        use std::path::{Path, PathBuf};
        use std::sync::{Arc, Mutex};
        use std::time::Duration;

        use foundry_proto::director_thread::{
            DirectorAnswer, DirectorEvent, DirectorEventKind, DirectorMessage, DirectorMessageId,
            DirectorQuote, DirectorReply, DirectorSaved, DirectorSummary, DirectorWork,
            ProposedLearning,
        };
        use foundry_proto::factory::{
            AccountRecord, AccountStatus, FactoryBody, FactoryRecord, IdentityKey, Plan, Provider,
            RunId,
        };
        use foundry_proto::ids::{AccountId, MachineId, ProjectId, WorkspaceId};
        use foundry_proto::record::{AnyRecord, Record, Workspace};
        use foundry_proto::settings::{Project, Stamp};
        use serde_json::{Value, json};
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        use uuid::Uuid;

        use super::super::router;
        use crate::api::test_secrets::Switch;
        use crate::factory::director_thread::sessions::FakeThreads;
        use crate::secrets::Secrets as _;
        use crate::store::Store;

        const AT: &str = "2026-12-22T09:00:00.000Z";
        const DRAFT: u128 = 0xd1;
        const PROJECT: u128 = 7;
        const TOKEN: &str = "ghp_director0thread0token0value012345";

        struct Served {
            dir: tempfile::TempDir,
            store: Arc<Mutex<Store>>,
            secrets: Arc<Switch>,
            threads: Arc<FakeThreads>,
            me: MachineId,
            addr: std::net::SocketAddr,
            server: tokio::task::JoinHandle<()>,
        }

        impl Drop for Served {
            fn drop(&mut self) {
                self.server.abort();
            }
        }

        impl Served {
            async fn new() -> Self {
                let dir = tempfile::tempdir().unwrap();
                let me = machine(1);
                let store = Store::open(dir.path().join("foundry.db")).unwrap();
                let store = Arc::new(Mutex::new(store));
                let secrets = Arc::new(Switch::default());
                secrets.set("github:octocat", TOKEN).unwrap();
                let claude = dir.path().join(".claude");
                std::fs::create_dir_all(claude.join("projects").join(folder(DRAFT))).unwrap();
                let threads = Arc::new(FakeThreads::default());
                let app = router(
                    store.clone(),
                    me,
                    secrets.clone(),
                    Some(claude),
                    dir.path().join("data"),
                    threads.clone(),
                );
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let addr = listener.local_addr().unwrap();
                let server = tokio::spawn(async move {
                    axum::serve(listener, app).await.unwrap();
                });
                let served = Self {
                    dir,
                    store,
                    secrets,
                    threads,
                    me,
                    addr,
                    server,
                };
                served.workspace(me, DRAFT, "fac/12-1-d1", false);
                served
            }

            fn workspace(&self, owner: MachineId, id: u128, name: &str, deleted: bool) {
                let record = |version| {
                    AnyRecord::Workspace(Record {
                        owner,
                        version,
                        deleted,
                        body: Workspace {
                            id: WorkspaceId(Uuid::from_u128(id)),
                            project: ProjectId(Uuid::from_u128(PROJECT)),
                            name: name.into(),
                            branch: String::new(),
                            base: "main".into(),
                            setup: None,
                        },
                    })
                };
                let mut store = self.store.lock().unwrap();
                if owner == self.me {
                    store.write_own(record).unwrap();
                } else {
                    store.apply(&record(1), owner).unwrap();
                }
            }

            fn ran_in(&self, id: u128) -> PathBuf {
                self.dir.path().join(".claude/projects").join(folder(id))
            }

            fn project(&self, id: ProjectId, name: &str) {
                let mut store = self.store.lock().unwrap();
                let mut held = store.settings().unwrap();
                held.seq += 1;
                held.projects.push(Project {
                    id,
                    name: name.into(),
                    repo: format!("acme/{name}"),
                    login: None,
                });
                store.apply_settings(held).unwrap();
            }

            fn own(&self, body: FactoryBody) {
                self.store
                    .lock()
                    .unwrap()
                    .write_own_factory(self.me, body)
                    .unwrap();
            }

            fn from(&self, peer: MachineId, version: u64, body: FactoryBody) {
                let record = FactoryRecord {
                    owner: peer,
                    version,
                    body,
                };
                self.store
                    .lock()
                    .unwrap()
                    .apply_factory(&record, peer)
                    .unwrap();
            }

            fn sessions(&self) -> PathBuf {
                self.ran_in(DRAFT)
            }

            fn transcript(&self, lines: &[Value]) -> PathBuf {
                self.transcript_at(self.sessions().join("session.jsonl"), lines)
            }

            fn transcript_at(&self, path: PathBuf, lines: &[Value]) -> PathBuf {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                let mut text = String::new();
                for line in lines {
                    text.push_str(&line.to_string());
                    text.push('\n');
                }
                std::fs::write(&path, text).unwrap();
                path
            }

            async fn send(&self, method: &str, path: &str, body: &str) -> (u16, Value) {
                let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
                let request = format!(
                    "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\
                     Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    self.addr,
                    body.len()
                );
                stream.write_all(request.as_bytes()).await.unwrap();
                let mut response = Vec::new();
                tokio::time::timeout(Duration::from_secs(20), stream.read_to_end(&mut response))
                    .await
                    .expect("the route answers in time")
                    .unwrap();
                let response = String::from_utf8(response).unwrap();
                let (head, body) = response.split_once("\r\n\r\n").unwrap();
                (
                    head.split(' ').nth(1).unwrap().parse().unwrap(),
                    serde_json::from_str(body).unwrap_or(Value::String(body.to_owned())),
                )
            }

            async fn entries(&self) -> Vec<Value> {
                let (status, answer) = self.send("GET", "/api/director/thread", "").await;
                assert_eq!(status, 200, "{answer}");
                answer["entries"].as_array().unwrap().clone()
            }

            async fn work(&self, stamp: Stamp) -> (u16, Value) {
                let path = format!("/api/machines/{}/director/work", self.me);
                self.send("POST", &path, &json!({ "stamp": stamp }).to_string())
                    .await
            }

            async fn steps(&self, stamp: Stamp) -> Value {
                let (status, answer) = self.work(stamp).await;
                assert_eq!(status, 200, "{answer}");
                assert_eq!(answer["state"], "kept", "{answer}");
                answer["steps"].clone()
            }
        }

        fn folder(id: u128) -> String {
            format!(
                "-home-u-foundry-worktrees-{}-{}",
                Uuid::from_u128(PROJECT),
                Uuid::from_u128(id)
            )
        }

        fn machine(id: u128) -> MachineId {
            MachineId(Uuid::from_u128(id))
        }

        fn message_id(id: u128) -> DirectorMessageId {
            DirectorMessageId(Uuid::from_u128(id))
        }

        fn plain(place: Stamp, text: &str) -> DirectorEvent {
            DirectorEvent {
                place,
                at: AT.into(),
                project: None,
                issue: None,
                run: None,
                event: DirectorEventKind::DraftMade,
                text: text.into(),
                work: None,
                actions: Vec::new(),
            }
        }

        fn worked(
            place: Stamp,
            on: MachineId,
            path: &Path,
            turn: Option<DirectorMessageId>,
        ) -> FactoryBody {
            FactoryBody::DirectorEvent(DirectorEvent {
                work: Some(DirectorWork {
                    machine: on,
                    transcript: path.to_str().unwrap().into(),
                    turn,
                }),
                ..plain(place, "Draft made")
            })
        }

        fn typed(text: &str) -> Value {
            json!({
                "type": "user",
                "message": { "role": "user", "content": text },
            })
        }

        fn assistant(block: Value) -> Value {
            json!({
                "type": "assistant",
                "message": { "role": "assistant", "content": [block] },
            })
        }

        fn wrote(text: &str) -> Value {
            assistant(json!({ "type": "text", "text": text }))
        }

        fn called(name: &str, input: Value) -> Value {
            assistant(json!({ "type": "tool_use", "id": "t1", "name": name, "input": input }))
        }

        fn result(text: &str) -> Value {
            json!({
                "type": "user",
                "message": {
                    "role": "user",
                    "content": [{ "type": "tool_result", "tool_use_id": "t1", "content": text }],
                },
            })
        }

        fn said(text: &str) -> Value {
            json!({ "kind": "said", "text": text })
        }

        fn call(line: &str) -> Value {
            json!({ "kind": "call", "line": line })
        }

        #[tokio::test]
        async fn the_entries_of_two_machines_are_answered_in_thread_order() {
            let served = Served::new().await;
            let (me, peer) = (served.me, machine(2));
            let project = ProjectId(Uuid::from_u128(7));
            served.project(project, "foundry");
            let run = RunId::new("acme/foundry", 12, 1).unwrap();
            served.from(
                peer,
                1,
                FactoryBody::DirectorEvent(plain(Stamp { seq: 2, by: peer }, "third")),
            );
            served.own(FactoryBody::DirectorEvent(plain(
                Stamp { seq: 2, by: me },
                "second",
            )));
            served.from(
                peer,
                2,
                FactoryBody::DirectorEvent(DirectorEvent {
                    project: Some(project),
                    issue: Some(12.into()),
                    run: Some(run.clone()),
                    ..plain(Stamp { seq: 1, by: peer }, "first")
                }),
            );
            served.own(worked(
                Stamp { seq: 10, by: me },
                peer,
                Path::new("/home/a/session.jsonl"),
                None,
            ));

            let entries = served.entries().await;
            assert_eq!(
                entries[..3],
                [
                    json!({
                        "kind": "event",
                        "stamp": { "seq": 1, "by": peer },
                        "at": AT,
                        "project": project,
                        "project_name": "foundry",
                        "issue": 12,
                        "run": run,
                        "event": { "kind": "draft_made" },
                        "text": "first",
                    }),
                    json!({
                        "kind": "event",
                        "stamp": { "seq": 2, "by": me },
                        "at": AT,
                        "event": { "kind": "draft_made" },
                        "text": "second",
                    }),
                    json!({
                        "kind": "event",
                        "stamp": { "seq": 2, "by": peer },
                        "at": AT,
                        "event": { "kind": "draft_made" },
                        "text": "third",
                    }),
                ]
            );
            assert_eq!(entries.len(), 4);
            assert_eq!(entries[3]["work"], json!(peer));
            assert!(!entries[3].to_string().contains("session.jsonl"));
        }

        #[tokio::test]
        async fn a_reply_is_held_back_until_the_message_it_names_arrives() {
            let served = Served::new().await;
            let (me, peer) = (served.me, machine(2));
            served.own(FactoryBody::DirectorReply(DirectorReply {
                message: message_id(5),
                place: Stamp { seq: 9, by: me },
                at: AT.into(),
                answer: DirectorAnswer::Answered {
                    text: "Because it was unclear.".into(),
                },
                work: None,
                actions: Vec::new(),
                left: 0,
                follow_up: false,
                decision: None,
            }));
            assert_eq!(served.entries().await, Vec::<Value>::new());

            served.from(
                peer,
                1,
                FactoryBody::DirectorMessage(DirectorMessage {
                    id: message_id(5),
                    place: Stamp { seq: 8, by: peer },
                    at: AT.into(),
                    text: "Why did you ask?".into(),
                }),
            );
            assert_eq!(
                served.entries().await,
                [
                    json!({
                        "kind": "message",
                        "stamp": { "seq": 8, "by": peer },
                        "at": AT,
                        "id": message_id(5),
                        "text": "Why did you ask?",
                    }),
                    json!({
                        "kind": "reply",
                        "stamp": { "seq": 9, "by": me },
                        "at": AT,
                        "message": message_id(5),
                        "asked": "Why did you ask?",
                        "state": "answered",
                        "text": "Because it was unclear.",
                    }),
                ]
            );
        }

        mod director_acts {
            use foundry_proto::director_thread::{
                CouncilAsked, CouncilPlace, CouncilVote, DirectorAct, DirectorAction,
                DirectorActionState,
            };
            use foundry_proto::factory::Provider;

            use super::*;

            #[tokio::test]
            async fn a_reply_shows_each_action_with_its_result_and_how_many_are_left() {
                let served = Served::new().await;
                let me = served.me;
                served.own(FactoryBody::DirectorMessage(DirectorMessage {
                    id: message_id(5),
                    place: Stamp { seq: 1, by: me },
                    at: AT.into(),
                    text: "Stop them.".into(),
                }));
                let stop = |issue| DirectorAct::Stop {
                    run: RunId::new("acme/app", issue, 1).unwrap(),
                };
                let place = Stamp { seq: 2, by: me };
                served.own(FactoryBody::DirectorReply(DirectorReply {
                    message: message_id(5),
                    place,
                    at: AT.into(),
                    answer: DirectorAnswer::Answered {
                        text: "Stopping.".into(),
                    },
                    work: None,
                    actions: (1..=4).map(stop).collect(),
                    left: 3,
                    follow_up: false,
                    decision: None,
                }));
                let refused = DirectorActionState::Refused {
                    reason: "the run is not live".into(),
                };
                for (index, state) in [
                    (0, DirectorActionState::Done),
                    (1, refused),
                    (2, DirectorActionState::Later),
                ] {
                    served.own(FactoryBody::DirectorAction(DirectorAction {
                        message: message_id(5),
                        reply: place,
                        index,
                        at: AT.into(),
                        act: stop(u64::from(index) + 1),
                        before: None,
                        releases: match index {
                            0 => vec!["acme/app#6".into()],
                            _ => Vec::new(),
                        },
                        result: (index == 0).then(|| "It has stopped.".into()),
                        state,
                        council: None,
                    }));
                }
                let entries = served.entries().await;
                assert_eq!(entries.len(), 2, "{entries:?}");
                assert_eq!(entries[0].get("actions"), None);
                let reply = &entries[1];
                let act = |issue| json!({ "do": "stop", "run": RunId::new("acme/app", issue, 1).unwrap() });
                assert_eq!(
                    reply["actions"],
                    json!([
                        { "act": act(1), "state": "done", "releases": ["acme/app#6"], "result": "It has stopped." },
                        { "act": act(2), "state": "refused", "reason": "the run is not live" },
                        {
                            "act": act(3),
                            "state": "unknown",
                            "reason": "A later build wrote the result.",
                        },
                        { "act": act(4), "state": "asked" },
                    ])
                );
                assert_eq!(reply["left"], 3);
                assert_eq!(reply.get("follow_up"), None);
                assert_eq!(reply.get("decision"), None);
            }

            #[tokio::test]
            async fn a_question_shows_its_votes_and_the_reply_it_gave_says_so() {
                let served = Served::new().await;
                let me = served.me;
                served.own(FactoryBody::DirectorMessage(DirectorMessage {
                    id: message_id(5),
                    place: Stamp { seq: 1, by: me },
                    at: AT.into(),
                    text: "Sort it out.".into(),
                }));
                let council = DirectorAct::Council {
                    question: "Keep the field?".into(),
                    choices: vec!["Keep it".into(), "Drop it".into()],
                    leaning: 2,
                    why: "I think so.".into(),
                    issues: Vec::new(),
                    runs: vec![RunId::new("acme/app", 7, 1).unwrap()],
                    commit: None,
                };
                let place = Stamp { seq: 2, by: me };
                let reply = |place, actions, decision| {
                    FactoryBody::DirectorReply(DirectorReply {
                        message: message_id(5),
                        place,
                        at: AT.into(),
                        answer: DirectorAnswer::Answered {
                            text: "Asking.".into(),
                        },
                        work: None,
                        actions,
                        left: 0,
                        follow_up: false,
                        decision,
                    })
                };
                served.own(reply(place, vec![council.clone()], None));
                served.own(FactoryBody::DirectorAction(DirectorAction {
                    message: message_id(5),
                    reply: place,
                    index: 0,
                    at: AT.into(),
                    act: council.clone(),
                    before: None,
                    releases: Vec::new(),
                    result: None,
                    council: Some(CouncilAsked {
                        votes: vec![CouncilVote {
                            member: "Member 01".into(),
                            provider: Provider::Grok,
                            model: "grok-4.5".into(),
                            choice: Some(1),
                            why: "It is smaller.".into(),
                        }],
                        decided: Some(1),
                        ..CouncilAsked::default()
                    }),
                    state: DirectorActionState::Done,
                }));
                served.own(reply(
                    Stamp { seq: 3, by: me },
                    Vec::new(),
                    Some(CouncilPlace {
                        reply: place,
                        index: 0,
                    }),
                ));
                let entries = served.entries().await;
                assert_eq!(entries.len(), 3, "{entries:?}");
                assert_eq!(
                    entries[1]["actions"][0]["council"],
                    json!({
                        "votes": [{
                            "member": "Member 01", "provider": "grok", "model": "grok-4.5",
                            "choice": 1, "why": "It is smaller.",
                        }],
                        "decided": 1,
                    })
                );
                assert_eq!(entries[1].get("decision"), None);
                assert_eq!(
                    entries[2]["decision"],
                    json!({ "reply": { "seq": place.seq, "by": place.by }, "index": 0 })
                );
            }
        }

        mod a_rulings_question {
            use foundry_proto::director_thread::{
                CouncilAsked, CouncilVote, DirectorAct, DirectorAction, DirectorActionState,
            };

            use super::*;

            #[tokio::test]
            async fn an_event_shows_its_question_its_votes_and_what_was_decided() {
                let served = Served::new().await;
                let me = served.me;
                let place = Stamp { seq: 1, by: me };
                let run = RunId::new("acme/app", 7, 1).unwrap();
                let council = DirectorAct::Council {
                    question: "Does the finding stand?".into(),
                    choices: vec!["The finding stands".into(), "The finding is wrong".into()],
                    leaning: 0,
                    why: "The spec says nothing.".into(),
                    issues: Vec::new(),
                    runs: vec![run.clone()],
                    commit: Some("4f1c2d3e4a5b60718293a4b5c6d7e8f901234567".into()),
                };
                served.own(FactoryBody::DirectorEvent(DirectorEvent {
                    place,
                    at: AT.into(),
                    project: None,
                    issue: None,
                    run: Some(run),
                    event: DirectorEventKind::RulingSaved,
                    text: "F1 is unsure.".into(),
                    work: None,
                    actions: vec![council.clone()],
                }));
                let asked = served.entries().await;
                assert_eq!(asked[0]["actions"][0]["state"], "asked");
                assert_eq!(asked[0]["actions"][0]["act"]["leaning"], 0);
                assert_eq!(asked[0]["actions"][0].get("council"), None);

                served.own(FactoryBody::DirectorAction(DirectorAction {
                    message: message_id(5),
                    reply: place,
                    index: 0,
                    at: AT.into(),
                    act: council,
                    before: None,
                    releases: Vec::new(),
                    result: None,
                    council: Some(CouncilAsked {
                        votes: vec![CouncilVote {
                            member: "Member 01".into(),
                            provider: Provider::Claude,
                            model: "opus".into(),
                            choice: Some(2),
                            why: "The test covers it.".into(),
                        }],
                        decided: Some(2),
                        ..CouncilAsked::default()
                    }),
                    state: DirectorActionState::Done,
                }));
                let ended = served.entries().await;
                assert_eq!(ended[0]["kind"], "event");
                assert_eq!(ended[0]["actions"][0]["state"], "done");
                assert_eq!(
                    ended[0]["actions"][0]["council"],
                    json!({
                        "votes": [{
                            "member": "Member 01", "provider": "claude", "model": "opus",
                            "choice": 2, "why": "The test covers it.",
                        }],
                        "decided": 2,
                    })
                );
            }
        }

        #[tokio::test]
        async fn a_summary_answers_its_learnings_with_what_was_saved() {
            let served = Served::new().await;
            let me = served.me;
            let known = ProjectId(Uuid::from_u128(7));
            let gone = ProjectId(Uuid::from_u128(8));
            served.project(known, "foundry");
            let place = Stamp { seq: 42, by: me };
            let covers = Stamp { seq: 41, by: me };
            let learning = |project, text: &str| ProposedLearning {
                project,
                text: text.into(),
                quotes: vec![DirectorQuote {
                    event: covers,
                    text: "The short text of an event it rests on".into(),
                }],
            };
            served.own(FactoryBody::DirectorSummary(DirectorSummary {
                place,
                at: AT.into(),
                text: "The summary's text".into(),
                learnings: vec![learning(known, "The first"), learning(gone, "The second")],
                covers: vec![covers],
            }));
            served.own(FactoryBody::DirectorSaved(DirectorSaved {
                summary: place,
                proposal: 1,
            }));
            served.own(FactoryBody::DirectorSaved(DirectorSaved {
                summary: Stamp { seq: 43, by: me },
                proposal: 0,
            }));
            served.own(FactoryBody::DirectorSummary(DirectorSummary {
                place: Stamp { seq: 44, by: me },
                at: AT.into(),
                text: "Nothing to learn".into(),
                learnings: Vec::new(),
                covers: vec![covers],
            }));

            let entries = served.entries().await;
            assert_eq!(
                entries[0],
                json!({
                    "kind": "summary",
                    "stamp": { "seq": 42, "by": me },
                    "at": AT,
                    "text": "The summary's text",
                    "learnings": [
                        {
                            "project": known,
                            "project_name": "foundry",
                            "text": "The first",
                            "events": ["The short text of an event it rests on"],
                            "saved": false,
                        },
                        {
                            "project": gone,
                            "project_name": "a removed project",
                            "text": "The second",
                            "events": ["The short text of an event it rests on"],
                            "saved": true,
                        },
                    ],
                })
            );
            assert_eq!(entries[1]["learnings"], json!([]));
        }

        #[tokio::test]
        async fn a_conversation_turn_shows_only_its_own_work() {
            let served = Served::new().await;
            let me = served.me;
            let prompt = |id: u128, text: &str| typed(&format!("{}\n{text}", message_id(id).0));
            let path = served.transcript(&[
                prompt(1, "one"),
                wrote("Answer one"),
                prompt(2, "two"),
                called("Read", json!({ "file_path": "/w/two.md" })),
                result(&format!("quotes {} here", message_id(3).0)),
                wrote("Answer two"),
                typed("typed by hand"),
                wrote("Answer to the typed turn"),
                prompt(3, "three"),
                wrote("Answer three"),
            ]);
            for (seq, turn) in [(1, 1), (2, 2), (3, 3), (4, 4)] {
                served.own(worked(
                    Stamp { seq, by: me },
                    me,
                    &path,
                    Some(message_id(turn)),
                ));
            }
            assert_eq!(
                served.steps(Stamp { seq: 1, by: me }).await,
                json!([said("Answer one")])
            );
            assert_eq!(
                served.steps(Stamp { seq: 2, by: me }).await,
                json!([call("Read /w/two.md"), said("Answer two")])
            );
            assert_eq!(
                served.steps(Stamp { seq: 3, by: me }).await,
                json!([said("Answer three")])
            );
            assert_eq!(
                served.work(Stamp { seq: 4, by: me }).await,
                (200, json!({ "state": "gone" }))
            );
        }

        #[tokio::test]
        async fn a_session_with_no_turn_shows_what_it_wrote_and_a_line_for_each_call() {
            let served = Served::new().await;
            let place = Stamp {
                seq: 1,
                by: served.me,
            };
            let mut aside = wrote("a side chain");
            aside["isSidechain"] = json!(true);
            let path = served.transcript(&[
                json!({ "type": "file-history-snapshot" }),
                typed("Draft an answer"),
                assistant(json!({ "type": "thinking", "thinking": "", "signature": "abc" })),
                assistant(json!({ "type": "thinking", "thinking": "unseen", "signature": "a" })),
                wrote("Looking first"),
                called("Grep", json!({ "pattern": "fn a\nfn b", "path": "/w" })),
                called("Glob", json!({ "pattern": "**/*.rs" })),
                called("Bash", json!({ "command": "secret-looking command" })),
                result("the tool's result"),
                aside,
                wrote("   "),
                wrote("Done"),
            ]);
            served.own(worked(place, served.me, &path, None));
            assert_eq!(
                served.steps(place).await,
                json!([
                    said("Looking first"),
                    call("Grep fn a fn b"),
                    call("Glob **/*.rs"),
                    call("Bash"),
                    said("Done"),
                ])
            );
        }

        #[tokio::test]
        async fn a_compaction_summary_is_never_shown_and_never_ends_a_turn() {
            let served = Served::new().await;
            let place = Stamp {
                seq: 1,
                by: served.me,
            };
            let id = message_id(1).0;
            let mut summary = typed(&format!("The session so far, with {id}"));
            summary["isCompactSummary"] = json!(true);
            let mut written = wrote("The session so far, again");
            written["isCompactSummary"] = json!(true);
            let mut meta = typed("a reminder");
            meta["isMeta"] = json!(true);
            let path = served.transcript(&[
                summary.clone(),
                wrote("Before the turn"),
                typed(&format!("{id} why?")),
                wrote("Before the compaction"),
                json!({ "type": "system", "subtype": "compact_boundary" }),
                summary,
                written,
                meta,
                wrote("After the compaction"),
            ]);
            served.own(worked(place, served.me, &path, Some(message_id(1))));
            assert_eq!(
                served.steps(place).await,
                json!([said("Before the compaction"), said("After the compaction")])
            );
        }

        #[tokio::test]
        async fn a_line_that_cannot_be_read_is_passed_over() {
            let served = Served::new().await;
            let place = Stamp {
                seq: 1,
                by: served.me,
            };
            let path = served.sessions().join("torn.jsonl");
            let mut bytes = b"{\"type\":\"assist\n\xff\xfe\n".to_vec();
            bytes.extend_from_slice(wrote("Kept").to_string().as_bytes());
            std::fs::write(&path, bytes).unwrap();
            served.own(worked(place, served.me, &path, None));
            assert_eq!(served.steps(place).await, json!([said("Kept")]));
        }

        #[tokio::test]
        async fn a_missing_file_is_no_longer_kept() {
            const CLEARED: u128 = 0xd3;
            let served = Served::new().await;
            let me = served.me;
            served.workspace(me, CLEARED, "fac/12-3-d1", false);
            let folder = served.sessions().join("folder.jsonl");
            std::fs::create_dir(&folder).unwrap();
            for (seq, path) in [
                (1, served.sessions().join("gone.jsonl")),
                (2, served.ran_in(CLEARED).join("gone.jsonl")),
                (3, folder),
            ] {
                let place = Stamp { seq, by: me };
                served.own(worked(place, me, &path, None));
                assert_eq!(served.work(place).await, (200, json!({ "state": "gone" })));
            }
        }

        #[tokio::test]
        async fn a_stamp_not_held_or_of_another_machine_is_not_found() {
            let served = Served::new().await;
            let (me, peer) = (served.me, machine(2));
            let path = served.transcript(&[wrote("Not to be served")]);
            served.own(worked(Stamp { seq: 1, by: me }, peer, &path, None));
            served.own(FactoryBody::DirectorEvent(plain(
                Stamp { seq: 2, by: me },
                "no work",
            )));
            for stamp in [
                Stamp { seq: 1, by: me },
                Stamp { seq: 1, by: peer },
                Stamp { seq: 2, by: me },
                Stamp { seq: 3, by: me },
            ] {
                let (status, answer) = served.work(stamp).await;
                assert_eq!(status, 404, "{answer}");
                let said = answer["error"].as_str().unwrap();
                assert!(!said.contains("session.jsonl"), "{said}");
            }
        }

        #[tokio::test]
        async fn a_call_for_another_machine_or_with_no_stamp_is_refused() {
            let served = Served::new().await;
            let me = served.me;
            let path = served.transcript(&[wrote("Not to be served")]);
            let place = Stamp { seq: 1, by: me };
            served.own(worked(place, me, &path, None));
            let body = json!({ "stamp": place }).to_string();
            let other = format!("/api/machines/{}/director/work", machine(2));
            assert_eq!(served.send("POST", &other, &body).await.0, 404);
            let own = format!("/api/machines/{me}/director/work");
            for body in [
                "{}".to_owned(),
                String::new(),
                json!({ "transcript": path }).to_string(),
            ] {
                let (status, answer) = served.send("POST", &own, &body).await;
                assert_eq!(status, 400, "{answer}");
                assert_eq!(answer["reason"], "bad_stamp");
                assert!(answer["error"].is_string());
            }
        }

        #[tokio::test]
        async fn the_work_is_served_after_the_sessions_workspace_is_archived() {
            let served = Served::new().await;
            let me = served.me;
            let place = Stamp { seq: 1, by: me };
            let path = served.transcript(&[wrote("Still here")]);
            served.own(worked(place, me, &path, None));
            for deleted in [false, true] {
                served.workspace(me, DRAFT, "fac/12-1-d1", deleted);
                assert_eq!(served.steps(place).await, json!([said("Still here")]));
            }
        }

        #[tokio::test]
        async fn a_known_secret_in_the_transcript_is_hidden() {
            let served = Served::new().await;
            let place = Stamp {
                seq: 1,
                by: served.me,
            };
            let path = served.transcript(&[
                wrote(&format!("The token is {TOKEN}.")),
                called("Grep", json!({ "pattern": TOKEN })),
            ]);
            served.own(worked(place, served.me, &path, None));
            let steps = served.steps(place).await;
            assert!(!steps.to_string().contains(TOKEN), "{steps}");
            assert_eq!(steps, json!([said("The token is ***."), call("Grep ***")]));
        }

        #[tokio::test]
        async fn a_prompt_of_text_blocks_is_found_by_its_message_and_ends_the_turn_before_it() {
            let served = Served::new().await;
            let place = Stamp {
                seq: 1,
                by: served.me,
            };
            let blocks = |texts: [&str; 2]| {
                json!({
                    "type": "user",
                    "message": {
                        "role": "user",
                        "content": texts.map(|text| json!({ "type": "text", "text": text })),
                    },
                })
            };
            let path = served.transcript(&[
                blocks(["Before", "the turn"]),
                wrote("Before the turn"),
                blocks(["Look at this", &message_id(1).0.to_string()]),
                wrote("The turn's answer"),
                blocks(["typed", "by hand"]),
                wrote("After the turn"),
            ]);
            served.own(worked(place, served.me, &path, Some(message_id(1))));
            assert_eq!(
                served.steps(place).await,
                json!([said("The turn's answer")])
            );
        }

        mod held_here {
            use std::os::unix::fs::PermissionsExt as _;

            use super::*;

            const LINKED: u128 = 0xd2;
            const NOT_HELD: &str =
                "this machine holds no work for that entry of the Director thread";

            async fn is_not_held(served: &Served, seq: u64, path: &Path) {
                let place = Stamp {
                    seq,
                    by: machine(2),
                };
                served.from(machine(2), seq, worked(place, served.me, path, None));
                assert_eq!(
                    served.work(place).await,
                    (404, json!({ "error": NOT_HELD })),
                    "{}",
                    path.display()
                );
            }

            fn account(
                served: &Served,
                owner: MachineId,
                provider: Provider,
                id: u128,
                removed: bool,
            ) -> PathBuf {
                let directory = served.dir.path().join(format!("accounts/{id}"));
                let body = FactoryBody::Account(AccountRecord {
                    kind: foundry_proto::factory::AccountKind::Subscription,
                    id: AccountId(Uuid::from_u128(id)),
                    owner,
                    provider,
                    identity: IdentityKey::new("org", "a@example.com"),
                    email: "a@example.com".into(),
                    plan: Plan::default(),
                    directory: directory.to_str().unwrap().into(),
                    default_login: false,
                    status: AccountStatus::Ready,
                    at_limit: None,
                    removed,
                });
                if owner == served.me {
                    served.own(body);
                } else {
                    served.from(owner, 100, body);
                }
                served.transcript_at(
                    directory
                        .join("projects")
                        .join(folder(DRAFT))
                        .join("session.jsonl"),
                    &[wrote("From an account")],
                )
            }

            #[tokio::test]
            async fn work_another_machine_recorded_is_served_from_this_machines_director_sessions()
            {
                let served = Served::new().await;
                for (seq, id, name) in [
                    (1, DRAFT, "fac/12-1-d1"),
                    (2, 0xa1, "fac/12-1-a1"),
                    (3, 0xa2, "fac/1304-3-a12"),
                ] {
                    let place = Stamp {
                        seq,
                        by: machine(2),
                    };
                    let path = served.transcript_at(
                        served.ran_in(id).join("session.jsonl"),
                        &[wrote(&format!("Work of {name}"))],
                    );
                    served.from(machine(2), seq, worked(place, served.me, &path, None));
                    for deleted in [false, true] {
                        served.workspace(served.me, id, name, deleted);
                        assert_eq!(
                            served.steps(place).await,
                            json!([said(&format!("Work of {name}"))])
                        );
                    }
                }
            }

            #[tokio::test]
            async fn a_peers_entry_opens_no_other_claude_session_of_this_machine() {
                let served = Served::new().await;
                let projects = served.dir.path().join(".claude/projects");
                let lines = [wrote("Not to be served")];
                let of_no_workspace = [
                    "private".to_owned(),
                    folder(0xff),
                    format!("-home-u-notes-{}", Uuid::from_u128(DRAFT)),
                    folder(DRAFT).replace(
                        &Uuid::from_u128(PROJECT).to_string(),
                        &Uuid::from_u128(8).to_string(),
                    ),
                ];
                for (seq, name) in (1..).zip(of_no_workspace) {
                    let path = projects.join(name).join("x.jsonl");
                    is_not_held(&served, seq, &served.transcript_at(path, &lines)).await;
                }
                for (seq, name) in (10..).zip([
                    "my-branch",
                    "notes-d1",
                    "fac/12-1",
                    "fac/12-1-g1",
                    "fac/12-1-v1",
                    "fac/12-1-s1",
                ]) {
                    let id = u128::from(seq);
                    served.workspace(served.me, id, name, false);
                    let path = served.ran_in(id).join("x.jsonl");
                    is_not_held(&served, seq, &served.transcript_at(path, &lines)).await;
                }
                served.workspace(machine(2), 0xe1, "fac/12-1-d1", false);
                let path = served.ran_in(0xe1).join("x.jsonl");
                is_not_held(&served, 20, &served.transcript_at(path, &lines)).await;
            }

            #[tokio::test]
            async fn a_peers_entry_reads_no_file_outside_this_machines_session_folders() {
                let served = Served::new().await;
                let dir = served.dir.path().to_owned();
                let lines = [wrote("Not to be served")];
                for (seq, path) in (1..).zip([
                    dir.join("session.jsonl"),
                    dir.join(".claude")
                        .join(folder(DRAFT))
                        .join("session.jsonl"),
                    dir.join(".claude/projects-old")
                        .join(folder(DRAFT))
                        .join("session.jsonl"),
                    served.sessions().join("notes.txt"),
                ]) {
                    is_not_held(&served, seq, &served.transcript_at(path, &lines)).await;
                }
                for (seq, path) in (10..).zip([
                    served.sessions().join("../../../session.jsonl"),
                    served
                        .sessions()
                        .join(format!("../{}/session.jsonl", folder(DRAFT))),
                    dir.join("missing.jsonl"),
                    dir.join("elsewhere")
                        .join(folder(DRAFT))
                        .join("missing.jsonl"),
                    Path::new(".claude/projects")
                        .join(folder(DRAFT))
                        .join("session.jsonl"),
                    PathBuf::new(),
                ]) {
                    is_not_held(&served, seq, &path).await;
                }
            }

            #[tokio::test]
            async fn a_link_that_leads_outside_the_session_folders_is_not_followed() {
                let served = Served::new().await;
                let secret = served.transcript_at(
                    served
                        .dir
                        .path()
                        .join("elsewhere")
                        .join(folder(LINKED))
                        .join("session.jsonl"),
                    &[wrote("Not to be served")],
                );
                let file = served.sessions().join("link.jsonl");
                std::os::unix::fs::symlink(&secret, &file).unwrap();
                is_not_held(&served, 1, &file).await;
                served.workspace(served.me, LINKED, "fac/12-2-d1", false);
                let linked = served.ran_in(LINKED);
                std::os::unix::fs::symlink(secret.parent().unwrap(), &linked).unwrap();
                is_not_held(&served, 2, &linked.join("session.jsonl")).await;
                let personal = served.transcript_at(
                    served.dir.path().join(".claude/projects/private/x.jsonl"),
                    &[wrote("Not to be served")],
                );
                let into = served.sessions().join("into.jsonl");
                std::os::unix::fs::symlink(&personal, &into).unwrap();
                is_not_held(&served, 3, &into).await;
            }

            #[tokio::test]
            async fn a_session_folder_that_is_itself_a_link_is_served() {
                let served = Served::new().await;
                let projects = served.dir.path().join(".claude/projects");
                let moved = served.dir.path().join("moved");
                std::fs::rename(&projects, &moved).unwrap();
                std::os::unix::fs::symlink(&moved, &projects).unwrap();
                let path = served.transcript(&[wrote("Still served")]);
                let place = Stamp {
                    seq: 1,
                    by: served.me,
                };
                served.own(worked(place, served.me, &path, None));
                assert_eq!(served.steps(place).await, json!([said("Still served")]));
            }

            #[tokio::test]
            async fn this_machines_claude_accounts_are_served_removed_ones_too_and_no_others() {
                let served = Served::new().await;
                let me = served.me;
                for (seq, removed) in [(1, false), (2, true)] {
                    let path = account(&served, me, Provider::Claude, u128::from(seq), removed);
                    let place = Stamp { seq, by: me };
                    served.own(worked(place, me, &path, None));
                    assert_eq!(served.steps(place).await, json!([said("From an account")]));
                }
                let theirs = account(&served, machine(3), Provider::Claude, 3, false);
                is_not_held(&served, 1, &theirs).await;
                let unknown = account(&served, me, Provider::Unknown, 4, false);
                is_not_held(&served, 2, &unknown).await;
            }

            #[tokio::test]
            async fn a_transcript_that_cannot_be_read_is_an_error_without_its_path() {
                let served = Served::new().await;
                let name = "n".repeat(300);
                let locked = served.transcript(&[wrote("Locked away")]);
                std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
                for (seq, path) in [
                    (1, served.sessions().join(format!("{name}.jsonl"))),
                    (2, locked),
                ] {
                    let place = Stamp { seq, by: served.me };
                    served.own(worked(place, served.me, &path, None));
                    let (status, answer) = served.work(place).await;
                    assert_eq!(status, 500, "{answer}");
                    let said = answer["error"].as_str().unwrap();
                    assert!(
                        said.starts_with("the session's transcript could not be read: "),
                        "{said}"
                    );
                    assert!(!said.contains(&name) && !said.contains(".claude"), "{said}");
                }
            }

            #[tokio::test]
            async fn no_work_is_shown_while_the_secret_store_cannot_be_read() {
                let served = Served::new().await;
                let place = Stamp {
                    seq: 1,
                    by: served.me,
                };
                let path = served.transcript(&[
                    wrote(&format!("The token is {TOKEN}.")),
                    wrote("Looking first"),
                    called("Read", json!({ "file_path": "/w/a.md" })),
                ]);
                served.own(worked(place, served.me, &path, None));
                served.secrets.readable(false);
                let (status, answer) = served.work(place).await;
                assert_eq!(status, 503, "{answer}");
                assert_eq!(
                    answer,
                    json!({
                        "error": "the secret store could not be read, so the work, which must \
                                  have the known secrets hidden, is not shown",
                    })
                );
                served.secrets.readable(true);
                let before = served.secrets.reads();
                served.secrets.hider().unwrap();
                let once = served.secrets.reads() - before;
                assert_eq!(
                    served.steps(place).await,
                    json!([
                        said("The token is ***."),
                        said("Looking first"),
                        call("Read /w/a.md")
                    ])
                );
                assert_eq!(served.secrets.reads() - before, 2 * once);
            }
        }

        mod reply_work {
            use super::*;

            fn answered(
                place: Stamp,
                message: DirectorMessageId,
                work: Option<DirectorWork>,
            ) -> FactoryBody {
                FactoryBody::DirectorReply(DirectorReply {
                    message,
                    place,
                    at: AT.into(),
                    answer: DirectorAnswer::Answered {
                        text: "Because it was unclear.".into(),
                    },
                    work,
                    actions: Vec::new(),
                    left: 0,
                    follow_up: false,
                    decision: None,
                })
            }

            fn on(
                machine: MachineId,
                path: &Path,
                turn: Option<DirectorMessageId>,
            ) -> DirectorWork {
                DirectorWork {
                    machine,
                    transcript: path.to_str().unwrap().into(),
                    turn,
                }
            }

            #[tokio::test]
            async fn a_reply_shows_only_the_work_of_the_message_it_answers() {
                let served = Served::new().await;
                let me = served.me;
                let prompt = |id: u128| typed(&format!("{}\nWhy?", message_id(id).0));
                let path = served.transcript(&[
                    prompt(1),
                    wrote("Answer one"),
                    prompt(2),
                    called("Read", json!({ "file_path": "/w/two.md" })),
                    result("the file's text"),
                    wrote("Answer two"),
                    prompt(3),
                    wrote("Answer three"),
                ]);
                let two = json!([call("Read /w/two.md"), said("Answer two")]);
                for (seq, turn) in [(1, Some(message_id(2))), (2, None)] {
                    let place = Stamp { seq, by: me };
                    served.own(answered(place, message_id(2), Some(on(me, &path, turn))));
                    assert_eq!(served.steps(place).await, two);
                }
            }

            #[tokio::test]
            async fn a_failed_replys_work_is_served_and_is_gone_with_its_file() {
                let served = Served::new().await;
                let me = served.me;
                let place = Stamp { seq: 1, by: me };
                let path = served.transcript(&[
                    typed(&format!("{}\nWhy?", message_id(5).0)),
                    wrote("Looking first"),
                ]);
                served.own(FactoryBody::DirectorReply(DirectorReply {
                    message: message_id(5),
                    place,
                    at: AT.into(),
                    answer: DirectorAnswer::Failed {
                        reason: "it timed out".into(),
                    },
                    work: Some(on(me, &path, Some(message_id(5)))),
                    actions: Vec::new(),
                    left: 0,
                    follow_up: false,
                    decision: None,
                }));
                assert_eq!(served.steps(place).await, json!([said("Looking first")]));
                std::fs::remove_file(&path).unwrap();
                assert_eq!(served.work(place).await, (200, json!({ "state": "gone" })));
            }

            #[tokio::test]
            async fn a_reply_with_no_work_or_with_another_machines_is_not_found() {
                let served = Served::new().await;
                let (me, peer) = (served.me, machine(2));
                let path = served.transcript(&[
                    typed(&message_id(5).0.to_string()),
                    wrote("Not to be served"),
                ]);
                let (none, theirs) = (Stamp { seq: 1, by: me }, Stamp { seq: 2, by: me });
                served.own(answered(none, message_id(5), None));
                served.own(answered(
                    theirs,
                    message_id(5),
                    Some(on(peer, &path, Some(message_id(5)))),
                ));
                for stamp in [none, theirs] {
                    let (status, answer) = served.work(stamp).await;
                    assert_eq!(status, 404, "{answer}");
                    assert!(!answer.to_string().contains("session.jsonl"), "{answer}");
                }
            }

            #[tokio::test]
            async fn the_thread_names_the_machine_that_holds_a_replys_work_and_never_the_path() {
                let served = Served::new().await;
                let (me, peer) = (served.me, machine(2));
                served.own(FactoryBody::DirectorMessage(DirectorMessage {
                    id: message_id(5),
                    place: Stamp { seq: 1, by: me },
                    at: AT.into(),
                    text: "Why did you ask?".into(),
                }));
                served.own(answered(
                    Stamp { seq: 2, by: me },
                    message_id(5),
                    Some(on(peer, Path::new("/home/a/session.jsonl"), None)),
                ));
                let entries = served.entries().await;
                assert_eq!(entries[1]["kind"], "reply");
                assert_eq!(entries[1]["work"], json!(peer));
                assert_eq!(entries[1]["state"], "answered");
                assert!(!entries[1].to_string().contains("session.jsonl"));
            }
        }

        mod conversation {
            use foundry_proto::ids::{SessionId, TerminalId};
            use foundry_proto::record::Session;
            use foundry_proto::state::SessionState;

            use super::*;
            use crate::factory::director_thread::sessions::{NotPlaced, ThreadCall, ThreadKind};

            const WHY: &str = "every machine that can take it is paused: w1";

            fn runs(served: &Served, version: u64, folder: &str, state: SessionState) {
                let record = AnyRecord::Session(Record {
                    owner: machine(2),
                    version,
                    deleted: false,
                    body: Session {
                        id: SessionId(Uuid::from_u128(0x51)),
                        workspace: WorkspaceId(Uuid::from_u128(0x52)),
                        terminal: TerminalId(Uuid::from_u128(0x53)),
                        model: "fable".into(),
                        state,
                        transcript: Some(format!("/h/.claude/projects/{folder}/b.jsonl")),
                        director_thread: true,
                        ..Session::fixture()
                    },
                });
                let mut store = served.store.lock().unwrap();
                store.apply(&record, machine(2)).unwrap();
            }

            fn asks(served: &Served, seq: u64, id: u128) {
                served.own(FactoryBody::DirectorMessage(DirectorMessage {
                    id: message_id(id),
                    place: Stamp { seq, by: served.me },
                    at: AT.into(),
                    text: "What is stuck?".into(),
                }));
            }

            fn reply(place: Stamp, id: u128, reason: Option<&str>) -> FactoryBody {
                FactoryBody::DirectorReply(DirectorReply {
                    message: message_id(id),
                    place,
                    at: AT.into(),
                    answer: match reason {
                        Some(reason) => DirectorAnswer::Failed {
                            reason: reason.into(),
                        },
                        None => DirectorAnswer::Answered {
                            text: "Nothing is stuck.".into(),
                        },
                    },
                    work: None,
                    actions: Vec::new(),
                    left: 0,
                    follow_up: false,
                    decision: None,
                })
            }

            async fn list(served: &Served) -> Value {
                let (status, answer) = served.send("GET", "/api/director/thread", "").await;
                assert_eq!(status, 200, "{answer}");
                answer
            }

            fn encoded(folder: &Path) -> String {
                folder
                    .canonicalize()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                    .collect()
            }

            #[tokio::test]
            async fn the_thread_says_where_the_conversation_runs_only_while_it_runs() {
                let served = Served::new().await;
                let before = list(&served).await;
                assert_eq!(before, json!({ "entries": [], "paused": false }));

                runs(&served, 1, "-h-director-conversation", SessionState::Idle);
                assert_eq!(
                    list(&served).await["conversation"],
                    json!({
                        "machine": machine(2),
                        "workspace": Uuid::from_u128(0x52),
                        "terminal": Uuid::from_u128(0x53),
                        "session": Uuid::from_u128(0x51),
                    })
                );

                let ended = SessionState::Finished;
                runs(&served, 2, "-h-director-conversation", ended);
                assert_eq!(list(&served).await, before);
            }

            #[tokio::test]
            async fn a_hand_offs_session_is_not_the_conversation() {
                let served = Served::new().await;
                let folder = "-h-director-hand-off-5";
                runs(&served, 1, folder, SessionState::Working);
                asks(&served, 1, 1);
                let answer = list(&served).await;
                assert_eq!(answer.get("conversation"), None);
                assert_eq!(answer.get("replying"), None);
            }

            #[tokio::test]
            async fn the_oldest_waiting_message_is_being_answered_while_the_session_works() {
                let served = Served::new().await;
                asks(&served, 1, 1);
                served.own(reply(
                    Stamp {
                        seq: 2,
                        by: served.me,
                    },
                    1,
                    None,
                ));
                asks(&served, 3, 2);
                asks(&served, 4, 3);

                runs(&served, 1, "-h-director-conversation", SessionState::Idle);
                assert_eq!(list(&served).await.get("replying"), None);

                runs(
                    &served,
                    2,
                    "-h-director-conversation",
                    SessionState::Working,
                );
                let answer = list(&served).await;
                assert_eq!(answer["replying"], json!(message_id(2)));
                assert_eq!(answer.get("held"), None);
            }

            #[tokio::test]
            async fn a_waiting_message_that_no_machine_can_take_carries_the_reason() {
                let served = Served::new().await;
                assert_eq!(list(&served).await.get("held"), None);
                assert_eq!(served.threads.calls(), []);

                asks(&served, 1, 1);
                served.threads.on_place(Err(NotPlaced {
                    reason: WHY.into(),
                    paused: true,
                }));
                assert_eq!(list(&served).await["held"], WHY);
                assert_eq!(list(&served).await.get("held"), None);
                assert_eq!(
                    served.threads.calls(),
                    [
                        ThreadCall::Place(ThreadKind::Conversation),
                        ThreadCall::Place(ThreadKind::Conversation),
                    ]
                );
            }

            #[tokio::test]
            async fn the_thread_says_the_director_is_paused() {
                let served = Served::new().await;
                {
                    let mut store = served.store.lock().unwrap();
                    let mut held = store.settings().unwrap();
                    held.seq += 1;
                    held.director.paused = true;
                    store.apply_settings(held).unwrap();
                }
                assert_eq!(list(&served).await["paused"], true);
            }

            #[tokio::test]
            async fn of_two_replies_a_split_left_only_the_answered_one_is_shown() {
                let served = Served::new().await;
                asks(&served, 1, 1);
                served.own(reply(
                    Stamp {
                        seq: 2,
                        by: served.me,
                    },
                    1,
                    Some("no reply in 10 minutes"),
                ));
                let by = machine(2);
                served.from(by, 1, reply(Stamp { seq: 3, by }, 1, None));

                let entries = served.entries().await;
                assert_eq!(entries.len(), 2, "{entries:?}");
                assert_eq!(entries[1]["text"], "Nothing is stuck.");
            }

            #[tokio::test]
            async fn the_conversations_turn_is_served_from_its_own_folder_and_no_lookalike() {
                let served = Served::new().await;
                let projects = served.dir.path().join(".claude/projects");
                let folder = served.dir.path().join("data/director/conversation");
                std::fs::create_dir_all(&folder).unwrap();
                let own = encoded(&folder);
                let path = served.transcript_at(
                    projects.join(&own).join("session.jsonl"),
                    &[wrote("Read the records")],
                );
                let place = Stamp {
                    seq: 1,
                    by: machine(2),
                };
                served.from(machine(2), 1, worked(place, served.me, &path, None));
                assert_eq!(served.steps(place).await, json!([said("Read the records")]));

                for (seq, name) in (2..).zip([
                    "-home-x-director-conversation".to_owned(),
                    format!("{own}-2"),
                    format!("-x{own}"),
                    own.replace("-conversation", "-hand-off-1"),
                ]) {
                    let path = served.transcript_at(
                        projects.join(name).join("session.jsonl"),
                        &[wrote("Not to be served")],
                    );
                    let place = Stamp {
                        seq,
                        by: machine(2),
                    };
                    served.from(machine(2), seq, worked(place, served.me, &path, None));
                    let (status, answer) = served.work(place).await;
                    assert_eq!(status, 404, "{answer}");
                }
            }
        }
    }

    mod messages {
        use std::collections::BTreeMap;
        use std::io;
        use std::sync::{Arc, Mutex};
        use std::time::Duration;

        use foundry_proto::factory::FactoryBody;
        use foundry_proto::hex::Hex;
        use foundry_proto::ids::MachineId;
        use foundry_proto::messages::{PROTOCOL, PeerMessage};
        use foundry_proto::settings::Machine;
        use futures::future::BoxFuture;
        use serde_json::{Value, json};
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        use super::super::messages;
        use crate::coordinator::Coordinator;
        use crate::store::Store;
        use crate::sync::call::CARRIED;
        use crate::sync::{Conn, Dialer, Peers};

        const PATH: &str = "/api/director/messages";
        const NOT_REACHED: &str = "The Director cannot be reached. Your message was not sent";

        type Called = Arc<Mutex<Vec<(String, Value)>>>;

        #[derive(Clone)]
        enum Peer {
            Answers(u16, Value),
            Down,
            Silent,
        }

        struct Answers {
            called: Called,
            peer: Peer,
        }

        impl Dialer for Answers {
            fn dial(&self, _: &Machine) -> BoxFuture<'static, io::Result<Conn>> {
                let (near, far) = Conn::pair();
                let called = self.called.clone();
                let answer = match self.peer.clone() {
                    Peer::Down => {
                        return Box::pin(async {
                            Err(io::Error::from(io::ErrorKind::ConnectionRefused))
                        });
                    }
                    Peer::Silent => None,
                    Peer::Answers(status, body) => Some(json!({
                        "type": "answer",
                        "status": status,
                        "body": Hex::of(body.to_string().as_bytes()),
                        "version": 0,
                    })),
                };
                tokio::spawn(async move {
                    let Conn { send, mut recv } = far;
                    let Some(text) = recv.recv().await else {
                        return;
                    };
                    if let Ok(PeerMessage::Call { call, .. }) = serde_json::from_str(&text) {
                        let body = serde_json::from_slice(&call.body.bytes()).unwrap();
                        called.lock().unwrap().push((call.path, body));
                    }
                    if let Some(answer) = answer {
                        let _ = send.send(answer.to_string()).await;
                    }
                });
                Box::pin(async { Ok(near) })
            }
        }

        struct Served {
            _data: tempfile::TempDir,
            store: Arc<Mutex<Store>>,
            peers: Peers,
            called: Called,
            addr: std::net::SocketAddr,
            server: tokio::task::JoinHandle<()>,
        }

        impl Drop for Served {
            fn drop(&mut self) {
                self.server.abort();
            }
        }

        impl Served {
            async fn acting() -> Self {
                Self::with(None).await
            }

            async fn under(peer: Peer) -> Self {
                Self::with(Some(peer)).await
            }

            async fn with(peer: Option<Peer>) -> Self {
                let data = tempfile::tempdir().unwrap();
                let me = MachineId::random();
                let acting = peer.is_some().then(MachineId::random);
                let mut store = Store::open(data.path().join("foundry.db")).unwrap();
                let mut held = store.settings().unwrap();
                held.seq += 1;
                held.priority = acting.into_iter().chain([me]).collect();
                held.machines = held
                    .priority
                    .iter()
                    .map(|id| Machine {
                        id: *id,
                        name: id.to_string(),
                        address: "100.64.0.1".into(),
                        key: Hex::default(),
                    })
                    .collect();
                store.apply_settings(held).unwrap();
                let store = Arc::new(Mutex::new(store));
                let called = Called::default();
                let peers = Peers::new(
                    me,
                    store.clone(),
                    Arc::new(Answers {
                        called: called.clone(),
                        peer: peer.unwrap_or(Peer::Down),
                    }),
                );
                let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
                peers.coordinate(coordinator.clone());
                let hide = Arc::new(|text: &str| text.replace("hunter2", "[hidden]"));
                let app = messages(coordinator, store.clone(), peers.clone(), hide);
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let addr = listener.local_addr().unwrap();
                let server = tokio::spawn(async move {
                    axum::serve(listener, app).await.unwrap();
                });
                let served = Self {
                    _data: data,
                    store,
                    peers,
                    called,
                    addr,
                    server,
                };
                if let Some(peer) = acting {
                    served.link(peer).await;
                }
                served
            }

            async fn link(&self, peer: MachineId) {
                let (ours, theirs) = Conn::pair();
                tokio::spawn({
                    let peers = self.peers.clone();
                    async move { peers.accept(ours).await }
                });
                let Conn { send, mut recv } = theirs;
                let hello = PeerMessage::Hello {
                    protocol: PROTOCOL,
                    machine: peer,
                    versions: BTreeMap::new(),
                    factory_versions: BTreeMap::new(),
                    newer_kinds: None,
                };
                let nothing = PeerMessage::Records {
                    protocol: PROTOCOL,
                    records: Vec::new(),
                };
                for message in [hello, nothing] {
                    let text = serde_json::to_string(&message).unwrap();
                    send.send(text).await.unwrap();
                }
                tokio::spawn(async move {
                    let _send = send;
                    while recv.recv().await.is_some() {}
                });
                let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
                while !self.peers.online().contains(&peer) {
                    assert!(tokio::time::Instant::now() < deadline, "no link");
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }

            fn stored(&self) -> Vec<(Value, String)> {
                let thread = self.store.lock().unwrap().director_thread().unwrap();
                thread
                    .into_iter()
                    .map(|body| match body {
                        FactoryBody::DirectorMessage(message) => (json!(message.id), message.text),
                        other => panic!("{other:?}"),
                    })
                    .collect()
            }

            async fn say(&self, text: &str) -> (u16, Value) {
                self.post(&json!({ "text": text }).to_string(), "").await
            }

            async fn post(&self, body: &str, marked: &str) -> (u16, Value) {
                let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
                let request = format!(
                    "POST {PATH} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n{marked}\
                     Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    self.addr,
                    body.len()
                );
                stream.write_all(request.as_bytes()).await.unwrap();
                let mut response = Vec::new();
                tokio::time::timeout(Duration::from_secs(20), stream.read_to_end(&mut response))
                    .await
                    .expect("the route answers in time")
                    .unwrap();
                let response = String::from_utf8(response).unwrap();
                let (head, body) = response.split_once("\r\n\r\n").unwrap();
                (
                    head.split(' ').nth(1).unwrap().parse().unwrap(),
                    serde_json::from_str(body).unwrap_or(Value::String(body.to_owned())),
                )
            }
        }

        #[tokio::test]
        async fn a_message_to_the_acting_machine_is_stored_there_with_its_secrets_hidden() {
            let served = Served::acting().await;

            let (status, answer) = served.say("Is hunter2 the token?").await;

            assert_eq!(status, 200, "{answer}");
            let text = "Is [hidden] the token?".to_owned();
            assert_eq!(served.stored(), [(answer["id"].clone(), text)]);
        }

        #[tokio::test]
        async fn a_message_of_8000_characters_is_sent_and_a_longer_or_empty_one_is_422() {
            let served = Served::acting().await;
            let longest = "é".repeat(8_000);
            assert_eq!(served.say(&longest).await.0, 200);

            for text in ["é".repeat(8_001), String::new(), " \n".to_owned()] {
                let (status, answer) = served.say(&text).await;
                assert_eq!(status, 422, "{answer}");
                let said = if text.trim().is_empty() {
                    "the message is empty"
                } else {
                    "the message is longer than 8,000 characters"
                };
                assert_eq!(answer["error"], said);
            }
            assert_eq!(served.stored().len(), 1);
            assert_eq!(served.stored()[0].1, longest);

            let other = Served::under(Peer::Answers(200, json!({}))).await;
            assert_eq!(other.say(&"a".repeat(8_001)).await.0, 422);
            assert_eq!(*other.called.lock().unwrap(), []);
        }

        #[tokio::test]
        async fn a_body_that_is_not_a_message_is_400() {
            let served = Served::acting().await;
            for body in ["", "{}", "hello", r#"{"text":7}"#] {
                let (status, answer) = served.post(body, "").await;
                assert_eq!(status, 400, "{body}: {answer}");
            }
            assert_eq!(served.stored(), []);
        }

        #[tokio::test]
        async fn a_message_is_handed_to_the_acting_machine_and_not_stored_here() {
            let served = Served::under(Peer::Answers(200, json!({ "id": "kept" }))).await;

            let answer = served.say("What is stuck?").await;

            assert_eq!(answer, (200, json!({ "id": "kept" })));
            let sent = (PATH.to_owned(), json!({ "text": "What is stuck?" }));
            assert_eq!(*served.called.lock().unwrap(), [sent]);
            assert_eq!(served.stored(), []);
        }

        #[tokio::test]
        async fn a_message_no_acting_machine_can_take_is_refused_and_kept_nowhere() {
            let older = json!({ "error": "not taken", "reason": "not_carried" });
            for peer in [Peer::Down, Peer::Answers(400, older)] {
                let served = Served::under(peer).await;
                let answer = served.say("What is stuck?").await;
                assert_eq!(answer, (503, json!({ "error": NOT_REACHED })));
                assert_eq!(served.stored(), []);
            }
        }

        #[tokio::test]
        async fn a_message_handed_to_a_machine_that_no_longer_acts_goes_no_further() {
            let served = Served::under(Peer::Answers(200, json!({}))).await;
            let marked = format!("{CARRIED}: 1\r\n");

            let answer = served.post(r#"{"text":"What is stuck?"}"#, &marked).await;

            assert_eq!(answer, (503, json!({ "error": NOT_REACHED })));
            assert_eq!(*served.called.lock().unwrap(), []);
            assert_eq!(served.stored(), []);
        }

        #[tokio::test]
        async fn a_message_the_acting_machine_took_without_an_answer_does_not_claim_it_was_not_sent()
         {
            let served = Served::under(Peer::Silent).await;
            let (status, answer) = served.say("What is stuck?").await;
            assert_eq!(status, 504, "{answer}");
            assert_ne!(answer["error"], NOT_REACHED);
        }
    }
}
