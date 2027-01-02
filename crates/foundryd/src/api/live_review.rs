use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use foundry_proto::factory::Provider;
use foundry_proto::ids::{ProjectId, SessionId, WorkspaceId};
use foundry_proto::record::{ReviewEnd, ReviewOutcome, ReviewSession};
use futures::future::BoxFuture;

use super::live_seat;
use crate::review_gate::run::{Found, Opening, ReviewHost, Reviewed, STOPPED, count};
use crate::seats::{FailedTurn, Look, Refused, SeatHost, Unsent};
use crate::sessions::factory::{GateStart, REVIEW_EFFORT};
use crate::sessions::message::Message;
use crate::sessions::{Judgement, Running, Sessions};

use crate::workspaces::Workspaces;

const MODEL: &str = "opus";
const NAME_CHARS: usize = 60;

pub(super) struct LiveReview {
    pub(super) workspaces: Arc<Workspaces>,
    pub(super) sessions: Arc<Sessions>,
    pub(super) project: ProjectId,
    pub(super) of: Option<(u64, u32)>,
    pub(super) review: ReviewSession,
    pub(super) started: Arc<AtomicBool>,
}

fn judged(reviewed: &Result<Reviewed, String>, stopped: bool) -> Judgement {
    match reviewed {
        _ if stopped => Judgement::incomplete(STOPPED),
        Err(why) => Judgement::incomplete(why),
        Ok(reviewed) => Judgement {
            outcome: ReviewOutcome::Finished,
            end: Some(ReviewEnd {
                score: Some(reviewed.score),
                open: Some(count(reviewed.open.len())),
                why: None,
            }),
        },
    }
}

pub(super) async fn ended(
    sessions: Arc<Sessions>,
    running: Running,
    reviewed: &Result<Reviewed, String>,
    stopped: &AtomicBool,
) {
    running
        .ended(judged(reviewed, stopped.load(Ordering::Relaxed)))
        .await;
    tokio::spawn(async move { sessions.expire_reviews().await });
}

fn named(of: Option<(u64, u32)>, who: &str) -> String {
    let whole = match of {
        Some((pr, round)) => format!("PR #{pr} round {round}: {who}"),
        None => who.to_owned(),
    };
    whole.chars().take(NAME_CHARS).collect()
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
        let name = named(self.of, &opening.name);
        let review = ReviewSession {
            persona: opening.persona,
            panel: opening.panel,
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

    fn found(&self, session: SessionId, found: Found) -> BoxFuture<'static, ()> {
        let sessions = self.sessions.clone();
        Box::pin(async move { sessions.found(session, found).await })
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use super::*;

    #[test]
    fn a_factory_reviews_session_says_its_pull_request_round_and_persona() {
        assert_eq!(named(Some((12, 3)), "Security"), "PR #12 round 3: Security");
        assert_eq!(named(None, "Security"), "Security");
        assert_eq!(named(Some((12, 3)), &"x".repeat(90)).chars().count(), 60);
    }
}
