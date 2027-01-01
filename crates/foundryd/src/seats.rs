use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use foundry_proto::ids::{SessionId, WorkspaceId};
use futures::future::BoxFuture;

use crate::lock::lock;
use crate::sessions::message::Message;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Look {
    Ended(String),
    Running,
    Gone,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    Account(String),
    Other(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Unsent {
    Busy,
    Gone,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FailedTurn(pub(crate) String);

pub(crate) trait SeatHost: Send + Sync + 'static {
    type Start: Send + 'static;

    fn start_seat(
        &self,
        workspace: WorkspaceId,
        start: Self::Start,
        first: Message,
    ) -> BoxFuture<'static, Result<SessionId, Refused>>;

    fn end_seat(&self, session: SessionId) -> BoxFuture<'static, ()>;
}

#[derive(Default)]
struct Seated {
    closed: bool,
    sessions: Vec<SessionId>,
}

pub(crate) struct Seats<H: SeatHost> {
    host: Arc<H>,
    seated: Arc<Mutex<Seated>>,
    stopped_says: &'static str,
}

impl<H: SeatHost> Seats<H> {
    pub(crate) fn new(host: H, stopped_says: &'static str) -> Self {
        Seats {
            host: Arc::new(host),
            seated: Arc::default(),
            stopped_says,
        }
    }

    pub(crate) async fn open(
        &self,
        workspace: WorkspaceId,
        start: H::Start,
        first: Message,
        stopped: &Arc<AtomicBool>,
    ) -> Result<SessionId, Refused> {
        let host = self.host.clone();
        let seated = self.seated.clone();
        let stopped = stopped.clone();
        let said = self.stopped_says;
        let opening = tokio::spawn(async move {
            if stopped.load(Ordering::SeqCst) {
                return Err(Refused::Other(said.to_owned()));
            }
            let session = host.start_seat(workspace, start, first).await?;
            let kept = {
                let mut seated = lock(&seated);
                let keep = !seated.closed && !stopped.load(Ordering::SeqCst);
                if keep {
                    seated.sessions.push(session);
                }
                keep
            };
            if !kept {
                host.end_seat(session).await;
                return Err(Refused::Other(said.to_owned()));
            }
            Ok(session)
        });
        opening
            .await
            .unwrap_or_else(|_| Err(Refused::Other(said.to_owned())))
    }

    pub(crate) fn host(&self) -> &H {
        &self.host
    }

    pub(crate) async fn end(&self, session: SessionId) {
        let ours = {
            let mut seated = lock(&self.seated);
            let at = seated.sessions.iter().position(|one| *one == session);
            at.map(|at| seated.sessions.remove(at))
        };
        if let Some(session) = ours {
            let _ = tokio::spawn(self.host.end_seat(session)).await;
        }
    }

    fn take(&self) -> Vec<SessionId> {
        let mut seated = lock(&self.seated);
        seated.closed = true;
        std::mem::take(&mut seated.sessions)
    }

    pub(crate) async fn close(&self) {
        for session in self.take() {
            self.host.end_seat(session).await;
        }
    }
}

impl<H: SeatHost> Drop for Seats<H> {
    fn drop(&mut self) {
        let sessions = self.take();
        if sessions.is_empty() {
            return;
        }
        let host = self.host.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                for session in sessions {
                    host.end_seat(session).await;
                }
            });
        }
    }
}
