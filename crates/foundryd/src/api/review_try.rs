use std::collections::HashMap;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::response::Response;
use foundry_proto::factory::Provider;
use foundry_proto::ids::{ProjectId, SessionId, WorkspaceId};
use foundry_proto::record::{ReviewOutcome, ReviewSession};
use futures::FutureExt as _;
use futures::future::BoxFuture;
use tokio::sync::oneshot;

use super::error::Body;
use super::session_job::Failed;
use super::{Api, ApiError, created, live_seat, parse_id};
use crate::lock::lock;
use crate::review_gate::finding::known;
use crate::review_gate::material::Words;
use crate::review_gate::patch::Heads;
use crate::review_gate::prompts::Prompts;
use crate::review_gate::run::{Asked, Opening, ReviewHost, Reviewed, STOPPED, Times, review};
use crate::review_gate::tried::{TryAsked, TryState};
use crate::seats::{FailedTurn, Look, Refused, SeatHost, Unsent};
use crate::secrets::redact;
use crate::sessions::Sessions;
use crate::sessions::factory::{GateStart, REVIEW_EFFORT};
use crate::sessions::message::Message;
use crate::workspaces::Workspaces;

const COPIES: &str = "review-tries";
const MODEL: &str = "opus";
const KEPT_FOR: Duration = Duration::from_secs(60 * 60);
const NAME_CHARS: usize = 60;
const LEFT: &str = "the caller left before the review began, so it was not started";
const BROKE_OFF: &str = "the review broke off inside the daemon; its log says where";

pub(super) const BODY_LIMIT: usize = 16 * 1024 * 1024;

struct Job {
    state: TryState,
    stopped: Arc<AtomicBool>,
    finished: Option<Instant>,
}

#[derive(Clone, Default)]
struct Jobs(Arc<Mutex<HashMap<WorkspaceId, Job>>>);

impl Jobs {
    fn begin<Fut>(&self, id: WorkspaceId, work: impl FnOnce(Arc<AtomicBool>) -> Fut)
    where
        Fut: Future<Output = Result<Reviewed, String>> + Send + 'static,
    {
        let stopped = Arc::new(AtomicBool::new(false));
        {
            let mut jobs = lock(&self.0);
            jobs.retain(|_, job| job.finished.is_none_or(|at| at.elapsed() < KEPT_FOR));
            jobs.insert(
                id,
                Job {
                    state: TryState::Running,
                    stopped: stopped.clone(),
                    finished: None,
                },
            );
        }
        let work = AssertUnwindSafe(work(stopped.clone())).catch_unwind();
        let jobs = self.0.clone();
        tokio::spawn(async move {
            let state = match work.await {
                _ if stopped.load(Ordering::Relaxed) => TryState::Incomplete {
                    why: STOPPED.to_owned(),
                },
                Ok(Ok(reviewed)) => TryState::Done {
                    result: Box::new(reviewed),
                },
                Ok(Err(why)) => TryState::Incomplete { why: redact(&why) },
                Err(_) => TryState::Incomplete {
                    why: BROKE_OFF.to_owned(),
                },
            };
            if let Some(job) = lock(&jobs).get_mut(&id) {
                job.state = state;
                job.finished = Some(Instant::now());
            }
        });
    }

    fn state(&self, id: WorkspaceId) -> Option<TryState> {
        lock(&self.0).get(&id).map(|job| job.state.clone())
    }

    fn stop(&self, id: WorkspaceId) {
        if let Some(job) = lock(&self.0).get(&id) {
            job.stopped.store(true, Ordering::Relaxed);
        }
    }
}

#[derive(Clone)]
pub(crate) struct Tries {
    workspaces: Arc<Workspaces>,
    sessions: Arc<Sessions>,
    copies: PathBuf,
    jobs: Jobs,
}

impl Tries {
    pub(crate) fn new(workspaces: Arc<Workspaces>, sessions: Arc<Sessions>) -> Self {
        let copies = workspaces.data_dir().join(COPIES);
        if let Err(error) = crate::removal::gone(std::fs::remove_dir_all(&copies)) {
            tracing::warn!(error = %redact(&error.to_string()), "leftover copies of tried reviews were not removed");
        }
        Self {
            workspaces,
            sessions,
            copies,
            jobs: Jobs::default(),
        }
    }

    pub(crate) fn stop(&self, workspace: WorkspaceId) {
        self.jobs.stop(workspace);
    }

    async fn begin(&self, asked: TryAsked, caller: &Caller) -> Result<WorkspaceId, ApiError> {
        let prompts = prompts(&asked)?;
        let short: String = asked.head.chars().take(12).collect();
        let others = [Some(asked.base.clone()), asked.since.clone()]
            .into_iter()
            .flatten()
            .collect();
        let round = match asked.pull_request {
            Some(number) => self.sessions.next_round(asked.project, number).await?,
            None => 1,
        };
        let workspace = self
            .workspaces
            .create_held(
                asked.project,
                &format!("try-{short}"),
                &asked.head,
                others,
                &asked.checkout,
            )
            .await?;
        if caller.gone() {
            put_away(&self.workspaces, workspace).await;
            return Err(ApiError::Rejected(
                StatusCode::REQUEST_TIMEOUT,
                LEFT.to_owned(),
            ));
        }
        let workspaces = self.workspaces.clone();
        let sessions = self.sessions.clone();
        let running = sessions.review_running(workspace);
        let host = LiveReview {
            workspaces: self.workspaces.clone(),
            sessions: self.sessions.clone(),
            project: asked.project,
            review: ReviewSession {
                pull_request: asked.pull_request,
                round,
                persona: String::new(),
                head: asked.head.clone(),
                outcome: None,
            },
            started: Arc::default(),
        };
        let copies = self.copies.join(workspace.to_string());
        self.jobs.begin(workspace, |stopped| async move {
            let reviewed = match workspaces
                .start_in(
                    workspace,
                    |worktree| async move { Ok::<_, Failed>(worktree) },
                )
                .await
            {
                Ok(worktree) => {
                    let asked = Asked {
                        workspace,
                        checkout: &worktree,
                        copies: &copies,
                        heads: Heads {
                            base: &asked.base,
                            head: &asked.head,
                            since: asked.since.as_deref(),
                        },
                        words: Words {
                            pull_request: asked.text,
                            issue: asked.issue,
                            comments: asked.comments,
                        },
                        earlier: asked.earlier,
                        prompts,
                        times: Times::default(),
                    };
                    review(host, asked, &stopped).await
                }
                Err(failed) => Err(failed.said(STOPPED)),
            };
            let finished = reviewed.is_ok() && !stopped.load(Ordering::Relaxed);
            if let Err(error) = crate::removal::gone(tokio::fs::remove_dir_all(&copies).await) {
                tracing::warn!(%workspace, error = %redact(&error.to_string()), "a tried review's copies were not removed");
            }
            if !stopped.load(Ordering::Relaxed) {
                put_away(&workspaces, workspace).await;
            }
            running
                .ended(if finished {
                    ReviewOutcome::Finished
                } else {
                    ReviewOutcome::Incomplete
                })
                .await;
            tokio::spawn(async move { sessions.expire_reviews().await });
            reviewed
        });
        Ok(workspace)
    }
}

async fn put_away(workspaces: &Arc<Workspaces>, workspace: WorkspaceId) {
    if let Err(error) = workspaces.archive(workspace, true).await {
        tracing::warn!(%workspace, error = %redact(&error.to_string()), "a tried review's workspace was not archived");
    }
}

fn prompts(asked: &TryAsked) -> Result<Prompts, ApiError> {
    let bad = |why: String| ApiError::Rejected(StatusCode::BAD_REQUEST, why);
    if !asked.checkout.is_absolute() {
        return Err(bad(
            "`checkout` must be the absolute path of a repository on this machine".to_owned(),
        ));
    }
    known(&asked.earlier).map_err(bad)?;
    let built_in = Prompts::built_in();
    if asked.personas.is_empty() {
        return Ok(built_in);
    }
    built_in.only(&asked.personas).map_err(bad)
}

struct LiveReview {
    workspaces: Arc<Workspaces>,
    sessions: Arc<Sessions>,
    project: ProjectId,
    review: ReviewSession,
    started: Arc<AtomicBool>,
}

impl SeatHost for LiveReview {
    type Start = Opening;

    fn start_seat(
        &self,
        workspace: WorkspaceId,
        opening: Opening,
        first: Message,
    ) -> BoxFuture<'static, Result<SessionId, Refused>> {
        let workspaces = self.workspaces.clone();
        let sessions = self.sessions.clone();
        let start = GateStart {
            project: self.project,
            model: MODEL.to_owned(),
            effort: REVIEW_EFFORT.to_owned(),
            run: None,
        };
        let name: String = opening.name.chars().take(NAME_CHARS).collect();
        let review = ReviewSession {
            persona: opening.persona,
            ..self.review.clone()
        };
        let started = self.started.clone();
        Box::pin(async move {
            let after = sessions.clone();
            let seat = live_seat::start(&workspaces, workspace, move |worktree| async move {
                sessions
                    .start_review_seat(workspace, &worktree, &name, start, first, review)
                    .await
            })
            .await
            .map_err(|failed| failed.refused(Provider::Claude, STOPPED))?;
            if !started.swap(true, Ordering::Relaxed) {
                tokio::spawn(async move { after.expire_reviews().await });
            }
            Ok(seat)
        })
    }

    fn end_seat(&self, session: SessionId) -> BoxFuture<'static, ()> {
        let sessions = self.sessions.clone();
        Box::pin(async move {
            live_seat::end(&sessions, session, "a review session was not ended").await;
        })
    }
}

impl ReviewHost for LiveReview {
    fn look(&self, session: SessionId, turn: u64) -> BoxFuture<'static, Result<Look, FailedTurn>> {
        let sessions = self.sessions.clone();
        Box::pin(async move { live_seat::look(&sessions, session, turn).await })
    }

    fn send(&self, session: SessionId, message: Message) -> BoxFuture<'static, Result<(), Unsent>> {
        let sessions = self.sessions.clone();
        Box::pin(async move { live_seat::send(&sessions, session, message).await })
    }

    fn idle(&self, session: SessionId) -> BoxFuture<'static, bool> {
        let sessions = self.sessions.clone();
        Box::pin(async move { sessions.seat_idle(session).await })
    }
}

pub(super) async fn begin(
    State(api): State<Api>,
    Body(asked): Body<TryAsked>,
) -> Result<Response, ApiError> {
    let begun = for_caller(|caller| async move { api.tries.begin(asked, &caller).await });
    Ok(created(begun.await?))
}

struct Caller(oneshot::Sender<()>);

impl Caller {
    fn gone(&self) -> bool {
        self.0.is_closed()
    }
}

async fn for_caller<T, Fut>(work: impl FnOnce(Caller) -> Fut) -> Result<T, ApiError>
where
    T: Send + 'static,
    Fut: Future<Output = Result<T, ApiError>> + Send + 'static,
{
    let (caller, _waiting) = oneshot::channel();
    tokio::spawn(work(Caller(caller)))
        .await
        .unwrap_or_else(|_| {
            Err(ApiError::Rejected(
                StatusCode::INTERNAL_SERVER_ERROR,
                BROKE_OFF.to_owned(),
            ))
        })
}

pub(super) async fn read(
    State(api): State<Api>,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<TryState>, ApiError> {
    let workspace = parse_id(&id, "review", WorkspaceId)?;
    api.tries
        .jobs
        .state(workspace)
        .map(Json)
        .ok_or_else(|| ApiError::NotFound(format!("no review {id:?} here")))
}

#[cfg(test)]
#[cfg(not(macos_check))]
#[path = "tests/review_try.rs"]
mod tests;
