use std::sync::Arc;

use foundry_proto::factory::Provider;
use foundry_proto::ids::{ProjectId, SessionId, WorkspaceId};
use futures::future::BoxFuture;

use super::live_seat;
use crate::review_gate::run::{ReviewHost, STOPPED};
use crate::seats::{FailedTurn, Look, Refused, SeatHost, Unsent};
use crate::sessions::Sessions;
use crate::sessions::factory::GateStart;
use crate::sessions::message::Message;
use crate::workspaces::Workspaces;

const MODEL: &str = "opus";
const EFFORT: &str = "high";
const NAME_CHARS: usize = 60;

pub(super) struct LiveReview {
    pub(super) workspaces: Arc<Workspaces>,
    pub(super) sessions: Arc<Sessions>,
    pub(super) project: ProjectId,
    pub(super) of: Option<(u64, u32)>,
}

fn named(of: Option<(u64, u32)>, who: &str) -> String {
    let whole = match of {
        Some((pr, round)) => format!("PR #{pr} round {round}: {who}"),
        None => who.to_owned(),
    };
    whole.chars().take(NAME_CHARS).collect()
}

impl SeatHost for LiveReview {
    type Start = String;

    fn start_seat(
        &self,
        workspace: WorkspaceId,
        name: String,
        first: Message,
    ) -> BoxFuture<'static, Result<SessionId, Refused>> {
        let workspaces = self.workspaces.clone();
        let sessions = self.sessions.clone();
        let start = GateStart {
            project: self.project,
            model: MODEL.to_owned(),
            effort: EFFORT.to_owned(),
            run: None,
        };
        let name = named(self.of, &name);
        Box::pin(async move {
            live_seat::start(&workspaces, workspace, move |worktree| async move {
                sessions
                    .start_seat(workspace, &worktree, Provider::Claude, &name, start, first)
                    .await
            })
            .await
            .map_err(|failed| failed.refused(Provider::Claude, STOPPED))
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
