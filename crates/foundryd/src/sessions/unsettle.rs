use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::io;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use foundry_proto::ids::{SessionId, TerminalId, WorkspaceId};
use foundry_proto::record::{AnyRecord, Record, Session};

use super::expiry::{cleared, past_window, settled};
use super::{Inner, SessionError, Sessions, blocking, leftover_markers, lock, terminal_exit};
use crate::store::{Store, StoreError};
use crate::terminals::TerminalError;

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
        Fut: Future<Output = Result<TerminalId, E>>,
    {
        let turn = Turn::take(&self.inner.unsettle, id);
        let _held = turn.held.lock().await;
        let mut half_done = self.half_done(id).await?;
        if half_done.is_none() && self.inner.recover_resumed_from(id).await? {
            half_done = self.half_done(id).await?;
        }
        if let Some((old, replacement, terminal_there)) = half_done {
            if !replacement.state.is_ended() && self.inner.live(replacement.id).is_none() {
                self.inner.pick_up(replacement.clone()).await?;
            }
            self.hand_over(old, terminal_there).await?;
            return Ok(Unsettled::Started(replacement.terminal));
        }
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
        let terminal = start(Resume {
            workspace: old.workspace,
            model: old.model.clone(),
            from: id,
            folder: old.folder.clone(),
            conversation,
            transcript: old.transcript.clone(),
        })
        .await?;
        self.hand_over(old, found.terminal_there).await?;
        Ok(Unsettled::Started(terminal))
    }

    async fn hand_over(&self, old: Session, terminal_there: bool) -> Result<(), SessionError> {
        for (before, there) in self.resumed_before(&old).await?.into_iter().rev() {
            self.close_and_forget(before, there).await?;
        }
        self.close_and_forget(old, terminal_there).await
    }

    async fn resumed_before(&self, old: &Session) -> Result<Vec<(Session, bool)>, SessionError> {
        let me = self.inner.me;
        let mut next = old.resumed_from;
        let mut seen = HashSet::from([old.id]);
        self.inner
            .on_store(move |store| {
                let mut found = Vec::new();
                while let Some(id) = next.filter(|id| seen.insert(*id)) {
                    let Some(record) = store.session(id)? else {
                        break;
                    };
                    if record.owner != me || record.deleted {
                        break;
                    }
                    let there = terminal_there(store, record.body.terminal)?;
                    next = record.body.resumed_from;
                    found.push((record.body, there));
                }
                Ok(found)
            })
            .await
    }

    async fn close_and_forget(
        &self,
        old: Session,
        terminal_there: bool,
    ) -> Result<(), SessionError> {
        if let Some(live) = self.inner.live(old.id) {
            live.ended_on_purpose.store(true, Ordering::SeqCst);
        }
        if terminal_there {
            match self.inner.terminals.close(old.terminal).await {
                Ok(()) | Err(TerminalError::Unknown(_)) => {}
                Err(error) => return Err(error.into()),
            }
        }
        self.forget(old, true).await
    }

    async fn half_done(
        &self,
        id: SessionId,
    ) -> Result<Option<(Session, Session, bool)>, SessionError> {
        let me = self.inner.me;
        self.inner
            .on_store(move |store| {
                let Some(old) = store.session(id)? else {
                    return Ok(None);
                };
                if old.owner != me || old.deleted {
                    return Ok(None);
                }
                let replacement = store
                    .sessions_of(me)?
                    .into_iter()
                    .filter(|r| r.body.resumed_from == Some(id))
                    .max_by_key(|r| r.version);
                let Some(replacement) = replacement else {
                    return Ok(None);
                };
                let there = terminal_there(store, old.body.terminal)?;
                Ok(Some((old.body, replacement.body, there)))
            })
            .await
    }

    async fn resumable(&self, id: SessionId) -> Result<Option<Found>, SessionError> {
        let me = self.inner.me;
        let now = self.inner.wall_now();
        self.inner
            .on_store(move |store| {
                let Some(record) = store.session(id)? else {
                    return Ok(None);
                };
                let body = &record.body;
                let fresh = body.since.is_some() && !past_window(body.since, now);
                if record.owner != me || record.deleted || !settled(body) || !fresh {
                    return Ok(None);
                }
                let terminal_there = terminal_there(store, body.terminal)?;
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
        let cleared = cleared(body);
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
}

impl Inner {
    async fn recover_resumed_from(self: &Arc<Self>, from: SessionId) -> Result<bool, SessionError> {
        let dir = self.dir.clone();
        let starting: HashSet<SessionId> = lock(&self.live).keys().copied().collect();
        let (found, mut unread) =
            blocking(move || leftover_markers(&dir, &starting, false)).await?;
        let mut recovered = false;
        for (path, body) in found {
            if body.resumed_from != Some(from) {
                continue;
            }
            let id = body.id;
            self.record_resumed(body).await?;
            recovered = true;
            let removed = blocking(move || std::fs::remove_file(path)).await?;
            if let Err(error) = removed
                && error.kind() != io::ErrorKind::NotFound
            {
                tracing::warn!(session = %id, %error, "the resume marker was not removed after its record was written");
            }
        }
        if recovered || unread.is_empty() {
            return Ok(recovered);
        }
        let me = self.me;
        let ids: Vec<Option<SessionId>> = unread.iter().map(|(id, _)| *id).collect();
        let unrecorded = self
            .on_store(move |store| {
                for (at, id) in ids.into_iter().enumerate() {
                    let recorded = match id {
                        Some(id) => store.session(id)?.is_some_and(|record| record.owner == me),
                        None => false,
                    };
                    if !recorded {
                        return Ok(Some(at));
                    }
                }
                Ok(None)
            })
            .await?;
        let Some(at) = unrecorded else {
            return Ok(false);
        };
        let (id, source) = unread.swap_remove(at);
        let what = match id {
            Some(id) => format!(
                "{}: read the resume marker of session {id}",
                self.dir.display()
            ),
            None => format!("{}: read the resume markers", self.dir.display()),
        };
        Err(SessionError::Io { what, source })
    }

    async fn pick_up(self: &Arc<Self>, session: Session) -> Result<(), SessionError> {
        let (me, terminal) = (self.me, session.terminal);
        let (cursor, exit) = self
            .on_store(move |store| {
                let cursor = store.versions()?.get(&me).copied().unwrap_or(0);
                Ok((cursor, terminal_exit(store.terminal(terminal)?)))
            })
            .await?;
        self.take_up_or_end(session, exit, cursor).await;
        Ok(())
    }
}

fn terminal_there(store: &mut Store, terminal: TerminalId) -> Result<bool, StoreError> {
    Ok(store
        .terminal(terminal)?
        .is_some_and(|terminal| !terminal.deleted))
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
