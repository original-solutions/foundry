use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use foundry_proto::ids::{SessionId, TerminalId, WorkspaceId};
use foundry_proto::record::{AnyRecord, Record, Session};

use super::{SessionError, Sessions, blocking, lock, wall_ms};
use crate::terminals::TerminalError;

const RESUMABLE_MS: u64 = 7 * 24 * 60 * 60 * 1000;

pub(super) type Turns = Mutex<HashMap<SessionId, Arc<tokio::sync::Mutex<()>>>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resume {
    pub workspace: WorkspaceId,
    pub model: String,
    pub from: SessionId,
    pub folder: Option<String>,
    pub conversation: String,
    pub transcript: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Unsettled {
    Started(TerminalId),
    Unknown,
    Gone,
    Archived,
}

struct Turn<'a> {
    turns: &'a Turns,
    id: SessionId,
    held: Arc<tokio::sync::Mutex<()>>,
}

impl<'a> Turn<'a> {
    fn take(turns: &'a Turns, id: SessionId) -> Self {
        let held = lock(turns).entry(id).or_default().clone();
        Self { turns, id, held }
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let mut turns = lock(self.turns);
        let last = Arc::strong_count(&self.held) == 2
            && turns
                .get(&self.id)
                .is_some_and(|held| Arc::ptr_eq(held, &self.held));
        if last {
            turns.remove(&self.id);
        }
    }
}

struct Found {
    record: Record<Session>,
    terminal_there: bool,
    archived: bool,
}

enum Transcript {
    There,
    Missing,
}

impl Sessions {
    pub async fn unsettle<E, F, Fut>(&self, id: SessionId, start: F) -> Result<Unsettled, E>
    where
        E: From<SessionError>,
        F: FnOnce(Resume) -> Fut,
        Fut: Future<Output = Result<SessionId, E>>,
    {
        let turn = Turn::take(&self.inner.unsettle, id);
        let _held = turn.held.lock().await;
        let Some(found) = self.resumable(id).await? else {
            return Ok(Unsettled::Unknown);
        };
        let Some(conversation) = found.record.body.conversation.clone() else {
            return Ok(Unsettled::Unknown);
        };
        if let Some(path) = found.record.body.transcript.clone()
            && let Transcript::Missing = transcript(path).await?
        {
            self.forget(found.record.body, !found.terminal_there)
                .await?;
            return Ok(Unsettled::Gone);
        }
        if found.archived {
            return Ok(Unsettled::Archived);
        }
        let old = found.record.body;
        let new = start(Resume {
            workspace: old.workspace,
            model: old.model.clone(),
            from: id,
            folder: old.folder.clone(),
            conversation,
            transcript: old.transcript.clone(),
        })
        .await?;
        let terminal = self.terminal_of(new).await?;
        if let Some(live) = self.inner.live(id) {
            live.ended_on_purpose.store(true, Ordering::SeqCst);
        }
        if found.terminal_there {
            match self.inner.terminals.close(old.terminal).await {
                Ok(()) | Err(TerminalError::Unknown(_)) => {}
                Err(error) => return Err(SessionError::from(error).into()),
            }
        }
        self.forget(old, true).await?;
        Ok(Unsettled::Started(terminal))
    }

    async fn resumable(&self, id: SessionId) -> Result<Option<Found>, SessionError> {
        let me = self.inner.me;
        let now = wall_ms();
        self.inner
            .on_store(move |store| {
                let Some(record) = store.session(id)? else {
                    return Ok(None);
                };
                let body = &record.body;
                let fresh = body
                    .since
                    .is_some_and(|since| now.saturating_sub(since) < RESUMABLE_MS);
                if record.owner != me
                    || record.deleted
                    || !body.state.is_ended()
                    || body.conversation.is_none()
                    || !fresh
                {
                    return Ok(None);
                }
                let terminal_there = store
                    .terminal(body.terminal)?
                    .is_some_and(|terminal| !terminal.deleted);
                let archived = store
                    .workspace(body.workspace)?
                    .is_some_and(|workspace| workspace.deleted);
                Ok(Some(Found {
                    record,
                    terminal_there,
                    archived,
                }))
            })
            .await
    }

    async fn forget(&self, body: Session, deleted: bool) -> Result<(), SessionError> {
        let cleared = Session {
            folder: None,
            conversation: None,
            transcript: None,
            resumed_from: None,
            ..body
        };
        let live = self.inner.live(cleared.id);
        let mut held = match &live {
            Some(live) => Some(live.body.lock().await),
            None => None,
        };
        let me = self.inner.me;
        let written = cleared.clone();
        self.inner
            .on_store(move |store| {
                store.write_own(|version| {
                    AnyRecord::Session(Record {
                        owner: me,
                        version,
                        deleted,
                        body: written,
                    })
                })?;
                Ok(())
            })
            .await?;
        if let Some(body) = held.as_deref_mut() {
            *body = cleared;
        }
        Ok(())
    }

    async fn terminal_of(&self, id: SessionId) -> Result<TerminalId, SessionError> {
        self.inner
            .on_store(move |store| Ok(store.session(id)?.map(|record| record.body.terminal)))
            .await?
            .ok_or_else(|| SessionError::Io {
                what: format!("session {id}: the resumed session has no record"),
                source: io::Error::from(io::ErrorKind::NotFound),
            })
    }
}

async fn transcript(path: String) -> Result<Transcript, SessionError> {
    let read = blocking(move || std::fs::metadata(&path).map_err(|e| (path, e))).await?;
    match read {
        Ok(_) => Ok(Transcript::There),
        Err((_, error)) if error.kind() == io::ErrorKind::NotFound => Ok(Transcript::Missing),
        Err((path, source)) => Err(SessionError::Io {
            what: format!("{path}: read the conversation's transcript"),
            source,
        }),
    }
}
