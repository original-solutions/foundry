use std::future::Future;
use std::path::PathBuf;

use foundry_proto::factory::Provider;
use foundry_proto::ids::{SessionId, WorkspaceId};

use super::session_job::{Failed, look_at};
use crate::seats::{FailedTurn, Look, Refused, Unsent};
use crate::secrets::redact;
use crate::sessions::factory::SendRefused;
use crate::sessions::message::Message;
use crate::sessions::{SessionError, Sessions};
use crate::workspaces::Workspaces;

impl Failed {
    pub(crate) fn refused(self, provider: Provider, stopped: &str) -> Refused {
        match self {
            Failed::Session(SessionError::Account { said, .. })
                if matches!(provider, Provider::Codex | Provider::Grok) =>
            {
                Refused::Account(redact(&said))
            }
            Failed::Session(SessionError::Account { reason, .. }) => {
                Refused::Account(reason.to_owned())
            }
            failed => Refused::Other(failed.said(stopped)),
        }
    }
}

pub(crate) async fn start<Fut>(
    workspaces: &Workspaces,
    workspace: WorkspaceId,
    begin: impl FnOnce(PathBuf) -> Fut + Send + 'static,
) -> Result<SessionId, Failed>
where
    Fut: Future<Output = Result<SessionId, SessionError>> + Send + 'static,
{
    workspaces
        .start_in(workspace, move |worktree| async move {
            begin(worktree).await.map_err(Failed::Session)
        })
        .await
}

pub(crate) async fn look(
    sessions: &Sessions,
    session: SessionId,
    turn: u64,
) -> Result<Look, FailedTurn> {
    let looked = look_at(
        || async {
            sessions
                .turn_text(session, turn)
                .await
                .map(|text| text.message)
        },
        || sessions.all_factory_sessions().contains(&session),
    )
    .await;
    if !matches!(looked, Look::Ended(_)) {
        return Ok(looked);
    }
    let ended = sessions.turn_text(session, turn).await;
    match ended.and_then(|text| text.api_error) {
        Some(cause) => Err(FailedTurn(redact(&cause))),
        None => Ok(looked),
    }
}

pub(crate) async fn send(
    sessions: &Sessions,
    session: SessionId,
    message: Message,
) -> Result<(), Unsent> {
    match sessions.send_factory(session, message, None).await {
        Ok(_) => Ok(()),
        Err(SendRefused::NotIdle) => Err(Unsent::Busy),
        Err(SendRefused::NoSuchSession) => Err(Unsent::Gone),
        Err(other) => Err(Unsent::Failed(redact(&other.to_string()))),
    }
}

pub(crate) async fn end(sessions: &Sessions, session: SessionId, not_ended: &'static str) {
    if let Err(error) = sessions.end_factory_session(session).await {
        tracing::warn!(%session, error = %redact(&error.to_string()), "{not_ended}");
    }
}
