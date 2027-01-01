use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use foundry_proto::director_thread::CloseReason;
use foundry_proto::factory::IssueKey;
use foundry_proto::ids::ProjectId;
use foundry_proto::settings::SharedSettings;
use serde::Deserialize;
use serde_json::{Map, Value};

use super::super::{Refused, View, logins_of, on_tracker};
use super::{IssuePost, IssueRoute, issue_ids, issue_route, taken};
use crate::api::actions::conflict;
use crate::api::{ApiError, blocking};
use crate::factory::director_comments::{self, Closing, Named};
use crate::factory::github::write::has_own_marked;
use crate::factory::github::{
    CodeHost, Commenting, FactoryIdentity, Hiding, Hosts, IssueHost, TrackerError,
};
use crate::factory::ledger::list::issue_runs;
use crate::factory::ledger::read::events;
use crate::factory::lifecycle::State as LifecycleState;
use crate::factory::lifecycle::depends_on;
use crate::factory::runs::progress::read_progress;
use crate::lock::lock;
use crate::store::{Store, StoreError};

const NOT_CLOSED: &str = "the issue was not closed";

const NOT_POSTED: &str = "the comment was not posted";

const TOLD: &str = "The reason was already posted as a comment.";

#[derive(Deserialize)]
struct CommentAsk {
    key: String,
    text: String,
}

#[derive(Deserialize)]
struct CloseAsk {
    key: String,
    reason: CloseReason,
    #[serde(default)]
    other: Option<String>,
    #[serde(default)]
    why: Option<String>,
}

fn bad(why: impl Into<String>) -> ApiError {
    ApiError::Rejected(StatusCode::BAD_REQUEST, why.into())
}

pub(crate) async fn issue_director_comment(
    State(view): State<Arc<View>>,
    Path((id, issue)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let ids @ (project, issue) = issue_ids(&id, &issue)?;
    let asked = serde_json::from_slice::<CommentAsk>(&body)
        .ok()
        .and_then(|ask| {
            Some((
                director_comments::marker(&ask.key)?,
                director_comments::comment(&ask.text)?,
            ))
        });
    let Some((marker, text)) = asked else {
        return Err(bad("send key as the action's key, and text"));
    };
    let post = IssuePost {
        suffix: "director-comment",
        not_done: NOT_POSTED,
        holder_does: "posts it",
    };
    let (repo, settings) = match issue_route(&view, &headers, &body, ids, post).await? {
        IssueRoute::Answered(answer) => return Ok(answer),
        IssueRoute::Here { repo, settings } => (repo, settings),
    };
    let own = Own::read(&view, &settings, project, &repo, marker).await?;
    let refused = on_tracker(
        &view,
        &settings,
        project,
        &repo,
        NOT_POSTED,
        move |hosts, repo| {
            let tracker = own.tracker(hosts);
            let known = tracker.issue_labels(repo, &[issue])?;
            if !known.contains_key(&issue) {
                return Ok(Some(format!(
                    "issue {} is not on GitHub, so {NOT_POSTED}",
                    issue.shown()
                )));
            }
            if !own.posted(&tracker, repo, issue)? {
                tracker.post_marked(repo, issue, &own.marker, &text)?;
            }
            Ok(None)
        },
    )
    .await?;
    if let Some(why) = refused {
        return Err(conflict(why));
    }
    let mut done = Map::new();
    done.insert("posted".to_owned(), Value::from(true));
    view.answer_made(Value::Object(done)).await
}

pub(crate) async fn issue_director_close(
    State(view): State<Arc<View>>,
    Path((id, issue)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let ids @ (project, issue) = issue_ids(&id, &issue)?;
    let ask = serde_json::from_slice::<CloseAsk>(&body)
        .map_err(|_| bad("send key as the action's key, and reason"))?;
    let marker = director_comments::marker(&ask.key)
        .ok_or_else(|| bad("send key as the action's key, and reason"))?;
    let post = IssuePost {
        suffix: "director-close",
        not_done: NOT_CLOSED,
        holder_does: "closes it",
    };
    let (repo, settings) = match issue_route(&view, &headers, &body, ids, post).await? {
        IssueRoute::Answered(answer) => return Ok(answer),
        IssueRoute::Here { repo, settings } => (repo, settings),
    };
    let closing = director_comments::closing(
        &repo,
        issue,
        ask.reason,
        ask.other.as_deref(),
        ask.why.as_deref(),
    )
    .map_err(bad)?;
    let runs = Runs {
        store: view.store.clone(),
        repo: repo.clone(),
        issue,
    };
    let own = Own::read(&view, &settings, project, &repo, marker).await?;
    let closed = on_tracker(
        &view,
        &settings,
        project,
        &repo,
        NOT_CLOSED,
        move |hosts, _| match close(&own.tracker(hosts), &own, &closing, &runs) {
            Ok(releases) => Ok(Ok(releases)),
            Err(Unclosed::Answered(answer)) => Ok(Err(answer)),
            Err(Unclosed::Tracker(refused)) => Err(refused),
        },
    )
    .await?;
    let releases = closed?;
    let mut done = Map::new();
    done.insert("closed".to_owned(), Value::from(true));
    done.insert("releases".to_owned(), Value::from(releases));
    view.answer_made(Value::Object(done)).await
}

enum Unclosed {
    Answered(ApiError),
    Tracker(Refused),
}

impl Unclosed {
    fn why(why: impl Into<String>) -> Self {
        Self::Answered(conflict(why.into()))
    }
}

impl From<TrackerError> for Unclosed {
    fn from(error: TrackerError) -> Self {
        Self::Tracker(error.into())
    }
}

impl From<StoreError> for Unclosed {
    fn from(error: StoreError) -> Self {
        Self::Answered(error.into())
    }
}

struct Runs {
    store: Arc<Mutex<Store>>,
    repo: String,
    issue: IssueKey,
}

impl Runs {
    fn pulls(&self) -> Result<Vec<u64>, StoreError> {
        let store = lock(&self.store);
        let mut pulls = Vec::new();
        for run in store.runs_of_issue(&self.repo, self.issue)? {
            let seen = read_progress(&events(&store, &run)?);
            pulls.extend(seen.opened);
            pulls.extend(seen.left.iter().map(|pull| pull.pr));
        }
        pulls.sort_unstable();
        pulls.dedup();
        Ok(pulls)
    }

    fn live(&self, tracker: &Hiding) -> Result<Option<String>, Unclosed> {
        if let Some(run) = issue_runs(&self.store, &self.repo, self.issue)?.first() {
            return Ok(Some(format!(
                "run {} of the issue is live, so {NOT_CLOSED}: {}",
                run.id,
                once_free(run.state)
            )));
        }
        let now = tracker.issue_labels(&self.repo, &[self.issue])?;
        Ok(now
            .get(&self.issue)
            .and_then(|now| taken(&now.labels))
            .map(|state| {
                format!(
                    "the issue carries {}, so a run of it is live and {NOT_CLOSED}: {}",
                    state.label(),
                    once_free(Some(state))
                )
            }))
    }
}

fn once_free(state: Option<LifecycleState>) -> &'static str {
    match state {
        Some(LifecycleState::Building) => "stop the run first",
        Some(LifecycleState::PrOpen) => {
            "the run ends once the factory sees its pull request merged or closed, so ask again then"
        }
        _ => {
            "only a building run can be stopped, so ask again once the run is building or has ended"
        }
    }
}

struct Own {
    identity: FactoryIdentity,
    hider: crate::factory::ledger::Hide,
    marker: String,
}

impl Own {
    async fn read(
        view: &View,
        settings: &SharedSettings,
        project: ProjectId,
        repo: &str,
        marker: String,
    ) -> Result<Self, ApiError> {
        let owner = repo.split('/').next().unwrap_or(repo).to_owned();
        let bot = view.bot.clone();
        let bots = blocking(move || bot.and_then(|bot| bot(&owner))).await?;
        Ok(Own {
            identity: FactoryIdentity {
                logins: logins_of(settings, project),
                bots: bots.into_iter().collect(),
            },
            hider: view.ledger_hide(),
            marker,
        })
    }

    fn tracker(&self, hosts: &Hosts) -> Hiding {
        Hiding::new(hosts.clone(), self.hider.clone())
    }

    fn posted(&self, tracker: &Hiding, repo: &str, issue: IssueKey) -> Result<bool, TrackerError> {
        let comments = tracker.issue_comments(repo, issue)?;
        Ok(has_own_marked(&comments, &self.identity, &self.marker))
    }
}

fn close(
    tracker: &Hiding,
    own: &Own,
    closing: &Closing,
    runs: &Runs,
) -> Result<Vec<String>, Unclosed> {
    let (repo, issue) = (runs.repo.as_str(), runs.issue);
    let Some(now) = tracker.issue_labels(repo, &[issue])?.remove(&issue) else {
        return Err(Unclosed::why(format!(
            "issue {} is not on GitHub, so {NOT_CLOSED}",
            issue.shown()
        )));
    };
    let told = own.posted(tracker, repo, issue)?;
    if now.closed && told {
        return Ok(releases(tracker, repo, issue)?);
    }
    let refused = if now.closed {
        Some(format!("issue {} is already closed", issue.shown()))
    } else {
        not_closed(tracker, closing.other.as_ref(), runs)?
    };
    if let Some(why) = refused {
        return Err(Unclosed::why(if told {
            format!("{why}. {TOLD}")
        } else {
            why
        }));
    }
    let releases = releases(tracker, repo, issue)?;
    if !told {
        if let Some(why) = taken_up(tracker, runs)? {
            return Err(Unclosed::why(why));
        }
        tracker.post_marked(repo, issue, &own.marker, &closing.comment())?;
    }
    if let Some(why) = taken_up(tracker, runs).map_err(after_the_comment)? {
        return Err(Unclosed::why(format!("{why}. {TOLD}")));
    }
    tracker
        .close_not_planned(repo, issue)
        .map_err(|error| after_the_comment(error.into()))?;
    Ok(releases)
}

fn after_the_comment(unclosed: Unclosed) -> Unclosed {
    let after = format!("; the reason was posted as a comment, but {NOT_CLOSED}");
    match unclosed {
        Unclosed::Tracker(refused) => Unclosed::Tracker(Refused { after, ..refused }),
        Unclosed::Answered(ApiError::Store(error)) => Unclosed::Answered(ApiError::Rejected(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("{error}{after}"),
        )),
        answered => answered,
    }
}

fn taken_up(tracker: &Hiding, runs: &Runs) -> Result<Option<String>, Unclosed> {
    if let Some(pull) = open_pull(tracker, &runs.repo, runs.issue, &runs.pulls()?)? {
        return Ok(Some(format!(
            "pull request {pull} of the issue is open, so {NOT_CLOSED}: a person closes the pull request first"
        )));
    }
    runs.live(tracker)
}

fn not_closed(
    tracker: &Hiding,
    other: Option<&Named>,
    runs: &Runs,
) -> Result<Option<String>, Unclosed> {
    if let Some(why) = taken_up(tracker, runs)? {
        return Ok(Some(why));
    }
    if let Some(other) = other
        && !exists(tracker, other)?
    {
        return Ok(Some(format!("{other} is not on GitHub, so {NOT_CLOSED}")));
    }
    Ok(None)
}

fn open_pull(
    tracker: &Hiding,
    repo: &str,
    issue: IssueKey,
    of_runs: &[u64],
) -> Result<Option<u64>, TrackerError> {
    let closing = tracker.open_pull_requests_closing(repo, issue)?;
    if let Some(pull) = closing.first() {
        return Ok(Some(pull.number));
    }
    for number in of_runs {
        if tracker
            .pull_request(repo, *number)?
            .is_some_and(|pull| pull.open)
        {
            return Ok(Some(*number));
        }
    }
    Ok(None)
}

fn exists(tracker: &Hiding, other: &Named) -> Result<bool, TrackerError> {
    let issue = other.number.into();
    let issues = tracker.issue_labels(&other.repo, &[issue])?;
    Ok(issues.contains_key(&issue) || tracker.pull_request(&other.repo, other.number)?.is_some())
}

fn releases(tracker: &Hiding, repo: &str, issue: IssueKey) -> Result<Vec<String>, TrackerError> {
    let mut found: Vec<(String, IssueKey)> = tracker
        .open_blocked(repo, issue)?
        .into_iter()
        .map(|blocked| (blocked.repo, blocked.number))
        .collect();
    let open = tracker.snapshot(repo, Duration::ZERO)?;
    for other in &open.issues {
        let waits = depends_on::blockers(&other.body).iter().any(|blocker| {
            let of = blocker.repo.as_deref().unwrap_or(repo);
            issue == blocker.number && of.eq_ignore_ascii_case(repo)
        });
        if waits {
            found.push((repo.to_owned(), other.number));
        }
    }
    found.sort_by_key(|(of, number)| (of.to_ascii_lowercase(), *number));
    found.dedup_by(|a, b| a.1 == b.1 && a.0.eq_ignore_ascii_case(&b.0));
    Ok(found
        .into_iter()
        .map(|(of, issue)| issue.in_repo(&of))
        .collect())
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use super::*;

    #[test]
    fn a_store_error_after_the_comment_says_the_comment_was_posted() {
        let failed = StoreError::TooLarge {
            what: "run",
            value: 1,
        };
        let Unclosed::Answered(ApiError::Rejected(status, said)) = after_the_comment(failed.into())
        else {
            panic!("the store error hides that the comment was posted");
        };
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(said.starts_with("store: run 1 is larger"), "{said}");
        assert!(
            said.ends_with("the reason was posted as a comment, but the issue was not closed"),
            "{said}"
        );
    }
}
