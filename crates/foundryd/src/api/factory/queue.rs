use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use foundry_proto::factory::{IssueKey, RunId};
use foundry_proto::ids::ProjectId;
use foundry_proto::settings::{SharedSettings, Stamp};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{Carry, Refused, View, ledger_here, on_tracker, run_named, to_json, to_lease_holder};
use crate::api::actions::conflict;
use crate::api::{ApiError, blocking, on_store, parse_id};
use crate::factory::github::write::{
    ApprovedText, approved_text, create_label_if_missing, create_pull_label_if_missing,
};
use crate::factory::github::{Hosts, PullSummary, TrackerError};
use crate::factory::ledger::events::CauseStep;
use crate::factory::ledger::list::issue_runs;
use crate::factory::ledger::read::events;
use crate::factory::lifecycle::State as LifecycleState;
use crate::factory::pass::{BOARD_LABELS, POSTPONED, PRIORITY_HIGH};
use crate::factory::queue_records::{self, QueueError, QueueRecords};
use crate::factory::release_manager::NOTE_LIMIT;
use crate::factory::runs::feedback::{ConflictsAsk, ask_to_resolve_conflicts};
use crate::factory::runs::progress::{Seen, read_progress};
use crate::factory::runs::{RunError, merging};
use crate::factory::worker::{Guard, LeaseLost};
use crate::factory::{Leased, github_repo};
use crate::lock::lock;
use crate::store::{Store, StoreError};

mod director;

pub(super) use director::{issue_director_close, issue_director_comment};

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

pub(super) async fn merge_run(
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

pub(super) async fn pull_run(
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

enum IssueRoute {
    Here {
        repo: String,
        settings: Box<SharedSettings>,
    },
    Answered(Response),
}

struct IssuePost<'a> {
    suffix: &'a str,
    not_done: &'a str,
    holder_does: &'a str,
}

fn issue_ids(id: &str, issue: &str) -> Result<(ProjectId, IssueKey), ApiError> {
    let project = parse_id(id, "project", ProjectId)?;
    let issue = issue
        .parse()
        .map_err(|_| ApiError::NotFound(format!("no issue {issue} here")))?;
    Ok((project, issue))
}

async fn issue_route(
    view: &View,
    headers: &HeaderMap,
    body: &[u8],
    (project, issue): (ProjectId, IssueKey),
    post: IssuePost<'_>,
) -> Result<IssueRoute, ApiError> {
    let settings = on_store(&view.store, |store| store.settings()).await?;
    let Some(known) = settings.project(project) else {
        return Err(ApiError::NotFound(format!("no project {project} here")));
    };
    let Some(repo) = github_repo(&known.repo) else {
        return Err(conflict(format!(
            "project {:?} names no GitHub repo, so {}",
            known.name, post.not_done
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
            view,
            headers,
            &repo,
            Carry {
                path: &format!("/api/projects/{project}/issues/{issue}/{}", post.suffix),
                content_type: Some("application/json"),
                body,
                not_done: post.not_done,
                holder_does: post.holder_does,
                project: Some(project),
            },
        )
        .await
        .map(IssueRoute::Answered);
    }
    view.readable().await?;
    Ok(IssueRoute::Here {
        repo,
        settings: Box::new(settings),
    })
}

pub(super) async fn issue_labels(
    State(view): State<Arc<View>>,
    Path((id, issue)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let ids @ (project, issue) = issue_ids(&id, &issue)?;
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
    let post = IssuePost {
        suffix: "labels",
        not_done: "the labels were not set",
        holder_does: "sets them",
    };
    match issue_route(&view, &headers, &body, ids, post).await? {
        IssueRoute::Answered(answer) => Ok(answer),
        IssueRoute::Here { repo, settings } => {
            issue_labels_here(&view, &settings, project, &repo, issue, change).await
        }
    }
}

#[derive(Deserialize)]
struct StateLabelAsk {
    label: String,
}

pub(super) async fn issue_state_label(
    State(view): State<Arc<View>>,
    Path((id, issue)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let ids @ (project, issue) = issue_ids(&id, &issue)?;
    let asked = serde_json::from_slice::<StateLabelAsk>(&body)
        .ok()
        .and_then(|ask| LifecycleState::from_label(&ask.label));
    let Some(state @ (LifecycleState::Ready | LifecycleState::Proposed)) = asked else {
        return Err(ApiError::Rejected(
            StatusCode::BAD_REQUEST,
            "send label as \"factory:ready\" or \"factory:proposed\"".to_owned(),
        ));
    };
    let post = IssuePost {
        suffix: "state-label",
        not_done: "the label was not set",
        holder_does: "sets it",
    };
    match issue_route(&view, &headers, &body, ids, post).await? {
        IssueRoute::Answered(answer) => Ok(answer),
        IssueRoute::Here { repo, settings } => {
            issue_state_label_here(&view, &settings, project, &repo, issue, state).await
        }
    }
}

async fn issue_state_label_here(
    view: &View,
    settings: &SharedSettings,
    project: ProjectId,
    repo: &str,
    issue: IssueKey,
    state: LifecycleState,
) -> Result<Response, ApiError> {
    let (store, looked) = (view.store.clone(), repo.to_owned());
    let live = blocking(move || issue_runs(&store, &looked, issue)).await??;
    if let Some(run) = live.first() {
        return Err(conflict(format!(
            "run {} of the issue is live, so the label was not set",
            run.id
        )));
    }
    let (store, looked) = (view.store.clone(), repo.to_owned());
    let approved = blocking(move || last_approval(&store, &looked, issue)).await??;
    let refused = on_tracker(
        view,
        settings,
        project,
        repo,
        "the label was not set",
        move |hosts, repo| {
            let tracker = hosts.issues.as_ref();
            let Some(now) = tracker.issue_labels(repo, &[issue])?.remove(&issue) else {
                return Ok(Some(format!(
                    "issue {issue} is not on GitHub, so the label was not set"
                )));
            };
            if now.closed {
                return Ok(Some(format!(
                    "issue {issue} is closed, so the label was not set"
                )));
            }
            if let Some(taken) = taken(&now.labels) {
                return Ok(Some(format!(
                    "the issue carries {}, so a run of it is live and the label was not set",
                    taken.label()
                )));
            }
            if state == LifecycleState::Ready
                && let Some(why) = not_approved(hosts, repo, issue, approved.as_deref())?
            {
                return Ok(Some(why));
            }
            tracker.set_state(repo, issue, state)?;
            Ok(None)
        },
    )
    .await?;
    if let Some(why) = refused {
        return Err(conflict(why));
    }
    let mut done = Map::new();
    done.insert("label".to_owned(), Value::from(state.label()));
    view.answer_made(Value::Object(done)).await
}

fn taken(labels: &[String]) -> Option<LifecycleState> {
    [LifecycleState::Triage, LifecycleState::Building]
        .into_iter()
        .find(|state| labels.iter().any(|label| label == state.label()))
}

fn last_approval(
    store: &Mutex<Store>,
    repo: &str,
    issue: IssueKey,
) -> Result<Option<String>, StoreError> {
    let store = lock(store);
    for run in store.runs_of_issue(repo, issue)?.iter().rev() {
        let approved = read_progress(&events(&store, run)?).approved_at;
        if approved.is_some() {
            return Ok(approved);
        }
    }
    Ok(None)
}

fn not_approved(
    hosts: &Hosts,
    repo: &str,
    issue: IssueKey,
    approved_at: Option<&str>,
) -> Result<Option<String>, TrackerError> {
    let ready = LifecycleState::Ready.label();
    let Some(approved_at) = approved_at else {
        return Ok(Some(format!(
            "no approval of the text of issue {issue} is recorded, so the label was not set: \
             read the issue, then add {ready} to it on GitHub"
        )));
    };
    let (issues, code) = (hosts.issues.as_ref(), hosts.code.as_ref());
    Ok(
        match approved_text(issues, code, repo, issue, approved_at)? {
            ApprovedText::Same => None,
            ApprovedText::Changed => Some(format!(
                "the text of issue {issue} is not as an instructor approved it, or that cannot be \
                 told, so the label was not set: read the issue, then add {ready} to it on GitHub"
            )),
            ApprovedText::NoInstructors(why) => Some(format!(
                "{why}, so the text of issue {issue} cannot be checked against its approval and \
                 the label was not set"
            )),
        },
    )
}

async fn issue_labels_here(
    view: &View,
    settings: &SharedSettings,
    project: ProjectId,
    repo: &str,
    issue: IssueKey,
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
        move |hosts, repo| {
            let tracker = hosts.issues.as_ref();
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
        move |hosts, repo| Ok(hosts.code.pull_request_summary(repo, pr)?),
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
        move |hosts, repo| {
            let mut unqueued = Ok(true);
            let sent = hosts
                .code
                .merge_pull_request(repo, pr, &pass.sha, &mut || {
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

const MERGES_THROUGH_ITS_QUEUE: &str = "This project merges through its queue.";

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
const NOT_NOTED: &str = "the note was not passed on";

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

fn queue_here(view: &View, project: ProjectId, (guard, generation): Holding) -> QueueHere {
    QueueHere {
        project,
        guard,
        records: ledger_here(view, generation).queue_records(),
    }
}

pub(super) async fn queue_run(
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

pub(super) async fn queue_try_again(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let project = parse_id(&id, "project", ProjectId)?;
    let (repo, held) = queue_held(&view, project, NOT_ASKED_AGAIN).await?;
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

type Holding = (Arc<dyn Guard>, u64);

async fn queue_held(
    view: &View,
    project: ProjectId,
    not_done: &str,
) -> Result<(String, Option<Holding>), ApiError> {
    let settings = on_store(&view.store, |store| store.settings()).await?;
    let Some(known) = settings.project(project) else {
        return Err(ApiError::NotFound(format!("no project {project} here")));
    };
    let Some(repo) = github_repo(&known.repo) else {
        return Err(conflict(format!(
            "project {:?} names no GitHub repo, so {not_done}",
            known.name
        )));
    };
    let held = view
        .leases
        .of_repo(&repo)
        .filter(|(leased_project, _): &(ProjectId, Leased)| *leased_project == project)
        .and_then(|(_, leased)| leased.holding());
    Ok((repo, held))
}

#[derive(Deserialize)]
struct QueueNoteAsk {
    reply: Stamp,
    index: u32,
    note: String,
}

pub(super) async fn queue_note(
    State(view): State<Arc<View>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let project = parse_id(&id, "project", ProjectId)?;
    let bad = |why: String| ApiError::Rejected(StatusCode::BAD_REQUEST, why);
    let ask = serde_json::from_slice::<QueueNoteAsk>(&body)
        .map_err(|_| bad("send reply, index and note".to_owned()))?;
    let note = ask.note.trim().to_owned();
    if note.is_empty() {
        return Err(bad("the note is empty".to_owned()));
    }
    if note.chars().count() > NOTE_LIMIT {
        return Err(bad(format!("a note is at most {NOTE_LIMIT} characters")));
    }
    let (repo, held) = queue_held(&view, project, NOT_NOTED).await?;
    let Some(holding) = held else {
        return to_lease_holder(
            &view,
            &headers,
            &repo,
            Carry {
                path: &format!("/api/projects/{project}/merge-queue/note"),
                content_type: Some("application/json"),
                body: &body,
                not_done: NOT_NOTED,
                holder_does: "passes it on",
                project: Some(project),
            },
        )
        .await;
    };
    view.readable().await?;
    queue_is_on(&view, project, NOT_NOTED).await?;
    let settings = on_store(&view.store, |store| store.settings()).await?;
    let ordering = settings
        .project_factory
        .get(&project)
        .is_some_and(|factory| factory.release_manager);
    if !ordering {
        return Err(conflict(format!(
            "the Release Manager is off for this project, so {NOT_NOTED}"
        )));
    }
    if let Some(why) = merging::paused_why(&settings, project, view.peers.me()) {
        return Err(conflict(format!("{why}, so {NOT_NOTED}")));
    }
    let here = queue_here(&view, project, holding);
    queue_stored(&view, here, NOT_NOTED, move |records, project| {
        records.note(project, ask.reply, ask.index, &note)
    })
    .await?;
    view.answer_made(serde_json::json!({ "noted": true })).await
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
        QueueError::Superseded { .. } | QueueError::NoteSent => StatusCode::CONFLICT,
        QueueError::SecretInKey => StatusCode::BAD_REQUEST,
        QueueError::SecretsUnreadable
        | QueueError::ReasonUnreadable
        | QueueError::NoteUnreadable => StatusCode::SERVICE_UNAVAILABLE,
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
        move |hosts, repo| {
            let not_added = |error| Refused {
                error,
                after: format!(", so {NOT_ADDED}"),
            };
            match hosts.code.pull_request(repo, pr).map_err(not_added)? {
                Some(pull) if pull.open && pull.head_sha == head => {}
                Some(pull) if pull.open => return Ok(LabelOff::Moved),
                _ => return Ok(LabelOff::NotOpen),
            }
            if let Err(lost) = guard.check() {
                return Ok(LabelOff::Lost(lost));
            }
            hosts
                .code
                .set_pull_label(repo, pr, queue_records::OUT_LABEL, false)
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
        move |hosts, repo| {
            let host = hosts.code.as_ref();
            let not_taken_out = |error| Refused {
                error,
                after: format!(", so {NOT_TAKEN_OUT}"),
            };
            let known = host.pull_label_names(repo).map_err(not_taken_out)?;
            if let Err(lost) = guard.check() {
                return Ok(Err(lost));
            }
            create_pull_label_if_missing(
                host,
                repo,
                &known,
                queue_records::OUT_LABEL,
                queue_records::OUT_LABEL_COLOR,
                queue_records::OUT_LABEL_DESCRIPTION,
            )
            .map_err(not_taken_out)?;
            if let Err(lost) = guard.check() {
                return Ok(Err(lost));
            }
            host.set_pull_label(repo, pr, queue_records::OUT_LABEL, true)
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

pub(super) async fn resolve_conflicts_run(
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
