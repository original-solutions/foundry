use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::io;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use foundry_proto::factory::{Provider, RunId};
use foundry_proto::ids::{SessionId, TerminalId, WorkspaceId};
use foundry_proto::record::{
    AnyRecord, GateSession, Record, ReviewSession, Session, SessionAccount,
};

use super::expiry::{cleared, past_window, settled};
use super::{
    Inner, SessionError, Sessions, blocking, factory, lock, read_resume_marker, record_marker,
    resumed_file, reviews, terminal_exit,
};
use crate::store::{Store, StoreError};
use crate::terminals::TerminalError;

pub(super) type Turns = Mutex<HashMap<SessionId, Arc<tokio::sync::Mutex<()>>>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resume {
    pub workspace: WorkspaceId,
    pub model: String,
    pub from: SessionId,
    pub name: Option<String>,
    pub folder: Option<String>,
    pub conversation: String,
    pub transcript: Option<String>,
    pub account: Option<SessionAccount>,
    pub provider: Provider,
    pub review: Option<ReviewSession>,
    pub gate: Option<GateSession>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Unsettled {
    Started(TerminalId),
    Unknown,
    Gone,
    Unrestored(String),
    Factory,
}

#[derive(Debug, PartialEq, Eq)]
pub enum FactoryResumed {
    Started {
        session: SessionId,
        terminal: TerminalId,
        comment: Option<u64>,
    },
    Unknown,
    Gone,
    Unrestored(String),
    NotTakenUp(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Forgot {
    Done,
    Unknown,
    Factory,
}

pub(super) struct Turn<'a> {
    turns: &'a Turns,
    id: SessionId,
    pub(super) held: Arc<tokio::sync::Mutex<()>>,
}

impl<'a> Turn<'a> {
    pub(super) fn take(turns: &'a Turns, id: SessionId) -> Self {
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
    pub async fn unsettle<E, R, RFut, F, Fut>(
        &self,
        id: SessionId,
        restore: R,
        start: F,
    ) -> Result<Unsettled, E>
    where
        E: From<SessionError>,
        R: FnOnce(WorkspaceId, Option<String>) -> RFut,
        RFut: Future<Output = Result<Result<(), String>, E>>,
        F: FnOnce(Resume) -> Fut,
        Fut: Future<Output = Result<TerminalId, E>>,
    {
        let turn = Turn::take(&self.inner.unsettle, id);
        let _held = turn.held.lock().await;
        if self.built(id).await? {
            return Ok(Unsettled::Factory);
        }
        if let Some(terminal) = self.finish_half_done(id).await? {
            return Ok(Unsettled::Started(terminal));
        }
        let Some(found) = self.resumable(id).await? else {
            return Ok(Unsettled::Unknown);
        };
        let Some(conversation) = found.record.body.conversation.clone() else {
            return Ok(Unsettled::Unknown);
        };
        if reviews::unjudged(&found.record.body) {
            return Ok(Unsettled::Unrestored(reviews::STILL_RUNNING.to_owned()));
        }
        if let Some(path) = found.record.body.transcript.clone()
            && let Transcript::Missing = transcript(path).await?
        {
            self.forget(found.record.body, !found.terminal_there)
                .await?;
            return Ok(Unsettled::Gone);
        }
        let old = found.record.body;
        if found.archived
            && let Err(reason) = restore(old.workspace, old.folder.clone()).await?
        {
            return Ok(Unsettled::Unrestored(reason));
        }
        let terminal = start(Resume {
            workspace: old.workspace,
            model: old.model.clone(),
            from: id,
            name: old.name.clone(),
            folder: old.folder.clone(),
            conversation,
            transcript: old.transcript.clone(),
            account: old.account.clone(),
            provider: old.provider,
            review: old.review.clone(),
            gate: old.gate.clone(),
        })
        .await?;
        self.hand_over(old, found.terminal_there).await?;
        Ok(Unsettled::Started(terminal))
    }

    pub async fn resume_factory<E, R, RFut, F, Fut>(
        &self,
        id: SessionId,
        run: RunId,
        restore: R,
        start: F,
    ) -> Result<FactoryResumed, E>
    where
        E: From<SessionError>,
        R: FnOnce(WorkspaceId, Option<String>) -> RFut,
        RFut: Future<Output = Result<Result<(), String>, E>>,
        F: FnOnce(Resume) -> Fut,
        Fut: Future<Output = Result<(SessionId, TerminalId), E>>,
    {
        let turn = Turn::take(&self.inner.unsettle, id);
        let _held = turn.held.lock().await;
        if let Some(answer) = self.already_resumed_as(id, &run).await? {
            return Ok(answer);
        }
        let Some(found) = self.resumable(id).await? else {
            return Ok(FactoryResumed::Unknown);
        };
        if found.record.body.run.is_none() {
            return Ok(FactoryResumed::Unknown);
        }
        let Some(conversation) = found.record.body.conversation.clone() else {
            return Ok(FactoryResumed::Unknown);
        };
        if let Some(path) = found.record.body.transcript.clone()
            && let Transcript::Missing = transcript(path).await?
        {
            return Ok(FactoryResumed::Gone);
        }
        let old = found.record.body;
        if found.archived
            && let Err(reason) = restore(old.workspace, old.folder.clone()).await?
        {
            return Ok(FactoryResumed::Unrestored(reason));
        }
        let (session, terminal) = start(Resume {
            workspace: old.workspace,
            model: old.model.clone(),
            from: id,
            name: old.name.clone(),
            folder: old.folder.clone(),
            conversation,
            transcript: old.transcript.clone(),
            account: old.account.clone(),
            provider: old.provider,
            review: old.review.clone(),
            gate: old.gate.clone(),
        })
        .await?;
        if let Err(error) = self.hand_over(old, found.terminal_there).await {
            tracing::warn!("sessions: {id} resumed as {session}, but is not handed over: {error}");
        }
        Ok(self.started(session, terminal).await?)
    }

    pub async fn factory_resumed(
        &self,
        id: SessionId,
        run: RunId,
    ) -> Result<Option<FactoryResumed>, SessionError> {
        let turn = Turn::take(&self.inner.unsettle, id);
        let _held = turn.held.lock().await;
        self.already_resumed_as(id, &run).await
    }

    async fn already_resumed_as(
        &self,
        id: SessionId,
        run: &RunId,
    ) -> Result<Option<FactoryResumed>, SessionError> {
        if let Some(answer) = self.finish_half_done_as(id, run).await? {
            return Ok(Some(answer));
        }
        match self.replacement(id, run.clone()).await? {
            Some((session, terminal)) => Ok(Some(self.started(session, terminal).await?)),
            None => Ok(None),
        }
    }

    async fn started(
        &self,
        session: SessionId,
        terminal: TerminalId,
    ) -> Result<FactoryResumed, SessionError> {
        let folder = factory::folder(&self.inner.dir, session);
        Ok(FactoryResumed::Started {
            session,
            terminal,
            comment: blocking(move || factory::asking_comment(&folder)).await?,
        })
    }

    async fn finish_half_done_as(
        &self,
        id: SessionId,
        run: &RunId,
    ) -> Result<Option<FactoryResumed>, SessionError> {
        let Some((old, replacement, terminal_there)) = self.half_done(id).await? else {
            return Ok(None);
        };
        if replacement.run.as_ref() != Some(run) {
            return Ok(None);
        }
        let (session, terminal) = (replacement.id, replacement.terminal);
        if !replacement.state.is_ended()
            && self.inner.live(session).is_none()
            && let Err(error) = self.inner.pick_up(replacement).await
        {
            tracing::warn!("sessions: {session}, resumed from {id}, is not picked up: {error}");
            return Ok(Some(FactoryResumed::NotTakenUp(format!(
                "the resumed session is not taken up yet: {error}"
            ))));
        }
        if let Err(error) = self.hand_over(old, terminal_there).await {
            tracing::warn!("sessions: {id} resumed as {session}, but is not handed over: {error}");
        }
        Ok(Some(self.started(session, terminal).await?))
    }

    async fn replacement(
        &self,
        id: SessionId,
        run: RunId,
    ) -> Result<Option<(SessionId, TerminalId)>, SessionError> {
        let me = self.inner.me;
        self.inner
            .on_store(move |store| {
                Ok(store
                    .sessions_of(me)?
                    .into_iter()
                    .map(|record| record.body)
                    .find(|body| body.resumed_from == Some(id) && body.run.as_ref() == Some(&run))
                    .map(|body| (body.id, body.terminal)))
            })
            .await
    }

    pub async fn forget_settled(&self, id: SessionId) -> Result<Forgot, SessionError> {
        let turn = Turn::take(&self.inner.unsettle, id);
        let _held = turn.held.lock().await;
        if self.built(id).await? {
            return Ok(Forgot::Factory);
        }
        let Some(found) = self.resumable(id).await? else {
            return Ok(Forgot::Unknown);
        };
        if self.finish_half_done(id).await?.is_some() {
            return Ok(Forgot::Done);
        }
        if found.record.body.review.is_some() {
            let mut conversations = self.conversations().await?;
            self.remove_transcript(&found.record.body, &mut conversations)
                .await?;
        }
        self.close_and_forget(found.record.body, found.terminal_there)
            .await?;
        Ok(Forgot::Done)
    }

    async fn built(&self, id: SessionId) -> Result<bool, SessionError> {
        self.inner
            .on_store(move |store| {
                Ok(store
                    .session(id)?
                    .is_some_and(|record| record.body.run.is_some()))
            })
            .await
    }

    pub(super) async fn finish_half_done(
        &self,
        id: SessionId,
    ) -> Result<Option<TerminalId>, SessionError> {
        let Some((old, replacement, terminal_there)) = self.half_done(id).await? else {
            return Ok(None);
        };
        let terminal = replacement.terminal;
        if !replacement.state.is_ended() && self.inner.live(replacement.id).is_none() {
            self.inner.pick_up(replacement).await?;
        }
        self.hand_over(old, terminal_there).await?;
        Ok(Some(terminal))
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

    pub(super) async fn close_and_forget(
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
        let id = old.id;
        self.forget(old, true).await?;
        self.inner.remove_resume_marker(id).await;
        Ok(())
    }

    async fn half_done(
        &self,
        id: SessionId,
    ) -> Result<Option<(Session, Session, bool)>, SessionError> {
        let me = self.inner.me;
        let mine = self
            .inner
            .on_store(move |store| {
                Ok(store
                    .session(id)?
                    .is_some_and(|old| old.owner == me && !old.deleted))
            })
            .await?;
        if !mine {
            return Ok(None);
        }
        let path = resumed_file(&self.inner.dir, id);
        let read = blocking(move || read_resume_marker(&path, id).map_err(|e| (path, e))).await?;
        let marked = match read {
            Ok(Some(marked)) => marked,
            Ok(None) => return Ok(None),
            Err((path, source)) => {
                return Err(SessionError::Io {
                    what: format!("{}: read the resume marker", path.display()),
                    source,
                });
            }
        };
        self.inner
            .on_store(move |store| {
                let Some(old) = store.session(id)? else {
                    return Ok(None);
                };
                if old.owner != me || old.deleted {
                    return Ok(None);
                }
                record_marker(store, me, marked.clone())?;
                let replacement = match store.session(marked.id)? {
                    Some(record)
                        if record.owner == me
                            && !record.deleted
                            && record.body.resumed_from == Some(id) =>
                    {
                        record.body
                    }
                    _ => return Ok(None),
                };
                let there = terminal_there(store, old.body.terminal)?;
                Ok(Some((old.body, replacement, there)))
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
        if deleted {
            self.inner.remove_agent_files(cleared.clone()).await;
        }
        if let Some(body) = held.as_deref_mut() {
            *body = cleared;
        }
        Ok(())
    }
}

impl Inner {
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

pub(super) fn terminal_there(store: &mut Store, terminal: TerminalId) -> Result<bool, StoreError> {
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

#[cfg(test)]
mod forget {
    use std::io::Write as _;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use foundry_holder::protocol::Request;
    use foundry_proto::ids::MachineId;
    use foundry_proto::record::Terminal;
    use foundry_proto::state::{SessionState, TerminalState};

    use super::super::expiry::SETTLED_FOR;
    use super::super::{Config, Sessions};
    use super::*;
    use crate::terminals::Terminals;
    use crate::wall::WallClock;

    const NOW: u64 = 1_765_000_000_000;
    const HOUR_MS: u64 = 60 * 60 * 1000;

    struct Fixed;

    impl WallClock for Fixed {
        fn now(&self) -> u64 {
            NOW
        }
    }

    fn holder() -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        let path = exe
            .parent()
            .and_then(Path::parent)
            .unwrap()
            .join("foundry-holder");
        assert!(path.exists(), "{} is not built", path.display());
        path
    }

    struct Held {
        data: tempfile::TempDir,
        me: MachineId,
        store: Arc<Mutex<Store>>,
        terminals: Arc<Terminals>,
        sessions: Sessions,
    }

    impl Held {
        fn new() -> Self {
            let data = tempfile::Builder::new()
                .prefix("fg")
                .tempdir_in(crate::test_temp::test_temp_root())
                .unwrap();
            let me = MachineId::random();
            let store = Arc::new(Mutex::new(
                Store::open(data.path().join("foundry.db")).unwrap(),
            ));
            let terminals = Arc::new(Terminals::new(me, store.clone(), data.path(), holder()));
            let config = Config {
                codex: vec!["codex".into()],
                agy: vec!["agy".into()],
                grok: vec!["grok".into()],
                foundryd: "foundryd".into(),
                claude: vec!["claude".into()],
                claude_json: data.path().join(".claude.json"),
                hook_port: 9,
                gateway_url: None,
                sandbox: None,
            };
            let sessions = Sessions::new(me, store.clone(), terminals.clone(), data.path(), config)
                .with_wall(Arc::new(Fixed));
            Held {
                data,
                me,
                store,
                terminals,
                sessions,
            }
        }

        fn closed_terminal(&self, workspace: WorkspaceId) -> TerminalId {
            let id = TerminalId::random();
            let me = self.me;
            lock(&self.store)
                .write_own(|version| {
                    AnyRecord::Terminal(Record {
                        owner: me,
                        version,
                        deleted: true,
                        body: Terminal {
                            id,
                            workspace,
                            state: TerminalState::Exited,
                            exit_code: Some(0),
                        },
                    })
                })
                .unwrap();
            id
        }

        fn settled_body(&self) -> Session {
            let workspace = WorkspaceId::random();
            Session {
                id: SessionId::random(),
                workspace,
                terminal: self.closed_terminal(workspace),
                model: "old-model".into(),
                state: SessionState::Finished,
                name: Some("kept".into()),
                since: Some(NOW - HOUR_MS),
                folder: Some("/work/folder".into()),
                conversation: Some("conv-a".into()),
                transcript: Some("/work/conv-a.jsonl".into()),
                resumed_from: Some(SessionId::random()),
                ..Session::fixture()
            }
        }

        fn put(&self, owner: MachineId, deleted: bool, body: Session) -> SessionId {
            let id = body.id;
            let mut store = lock(&self.store);
            let version = if owner == self.me {
                store.own_next_version().unwrap()
            } else {
                1
            };
            let record = Record {
                owner,
                version,
                deleted,
                body,
            };
            store.apply(&AnyRecord::Session(record), owner).unwrap();
            id
        }

        fn stored(&self, id: SessionId) -> Record<Session> {
            lock(&self.store).session(id).unwrap().unwrap()
        }

        fn terminal_deleted(&self, id: TerminalId) -> bool {
            lock(&self.store).terminal(id).unwrap().unwrap().deleted
        }
    }

    impl Drop for Held {
        fn drop(&mut self) {
            let Ok(entries) = std::fs::read_dir(self.data.path().join("terminals")) else {
                return;
            };
            for entry in entries.flatten() {
                if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(entry.path()) {
                    let _ = stream.write_all(&Request::Close.encode());
                }
            }
        }
    }

    #[tokio::test]
    async fn a_settled_session_of_this_machine_is_deleted_with_its_new_fields_cleared() {
        let held = Held::new();
        let body = held.settled_body();
        let id = held.put(held.me, false, body.clone());

        assert_eq!(
            held.sessions.forget_settled(id).await.unwrap(),
            Forgot::Done
        );

        let record = held.stored(id);
        assert!(record.deleted);
        assert_eq!(record.owner, held.me);
        assert_eq!(record.body, cleared(body));
        assert!(lock(&held.sessions.inner.unsettle).is_empty());
    }

    #[tokio::test]
    async fn a_resumable_session_whose_terminal_is_still_there_has_its_terminal_closed_first() {
        let held = Held::new();
        let mut body = held.settled_body();
        let argv = vec!["sleep".to_owned(), "6173".to_owned()];
        body.terminal = held
            .terminals
            .start(body.workspace, held.data.path(), &argv, &[])
            .await
            .unwrap();
        assert!(!held.terminal_deleted(body.terminal));
        let id = held.put(held.me, false, body.clone());

        assert_eq!(
            held.sessions.forget_settled(id).await.unwrap(),
            Forgot::Done
        );

        assert!(held.terminal_deleted(body.terminal));
        let record = held.stored(id);
        assert!(record.deleted);
        assert_eq!(record.body, cleared(body));
    }

    #[tokio::test]
    async fn a_session_that_is_not_resumable_and_its_own_is_left_as_it_is() {
        let held = Held::new();
        let window = u64::try_from(SETTLED_FOR.as_millis()).unwrap();
        let other = held.put(MachineId::random(), false, held.settled_body());
        let deleted = held.put(held.me, true, held.settled_body());
        let running = held.put(
            held.me,
            false,
            Session {
                state: SessionState::Idle,
                ..held.settled_body()
            },
        );
        let silent = held.put(
            held.me,
            false,
            Session {
                conversation: None,
                ..held.settled_body()
            },
        );
        let old = held.put(
            held.me,
            false,
            Session {
                since: Some(NOW - window),
                ..held.settled_body()
            },
        );
        let unknown = SessionId::random();

        for id in [other, deleted, running, silent, old] {
            let before = held.stored(id);
            assert_eq!(
                held.sessions.forget_settled(id).await.unwrap(),
                Forgot::Unknown,
                "{id}"
            );
            assert_eq!(held.stored(id), before, "{id}");
        }
        assert_eq!(
            held.sessions.forget_settled(unknown).await.unwrap(),
            Forgot::Unknown
        );
        assert!(lock(&held.store).session(unknown).unwrap().is_none());
        assert!(lock(&held.sessions.inner.unsettle).is_empty());
    }

    #[tokio::test]
    async fn a_half_done_resume_is_handed_over_its_replacement_kept_and_the_session_forgotten() {
        let held = Held::new();
        let old = held.settled_body();
        let id = held.put(held.me, false, old.clone());
        let replacement = Session {
            id: SessionId::random(),
            terminal: held.closed_terminal(old.workspace),
            state: SessionState::Finished,
            since: Some(NOW),
            resumed_from: Some(id),
            ..old.clone()
        };
        let marker = resumed_file(&held.sessions.inner.dir, id);
        std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
        std::fs::write(&marker, serde_json::to_vec(&replacement).unwrap()).unwrap();

        assert_eq!(
            held.sessions.forget_settled(id).await.unwrap(),
            Forgot::Done
        );

        let kept = held.stored(replacement.id);
        assert!(!kept.deleted);
        assert_eq!(kept.owner, held.me);
        assert_eq!(kept.body.resumed_from, Some(id));
        assert!(held.stored(id).deleted);
        assert!(!marker.exists());
        assert!(lock(&held.sessions.inner.unsettle).is_empty());
    }

    #[tokio::test]
    async fn a_half_done_resume_of_a_session_past_its_window_is_left_as_it_is_and_answers_unknown()
    {
        let held = Held::new();
        let window = u64::try_from(SETTLED_FOR.as_millis()).unwrap();
        let old = Session {
            since: Some(NOW - window),
            ..held.settled_body()
        };
        let id = held.put(held.me, false, old.clone());
        let replacement = Session {
            id: SessionId::random(),
            terminal: held.closed_terminal(old.workspace),
            state: SessionState::Finished,
            since: Some(NOW),
            resumed_from: Some(id),
            ..old.clone()
        };
        let marker = resumed_file(&held.sessions.inner.dir, id);
        std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
        std::fs::write(&marker, serde_json::to_vec(&replacement).unwrap()).unwrap();
        let before = held.stored(id);

        assert_eq!(
            held.sessions.forget_settled(id).await.unwrap(),
            Forgot::Unknown
        );

        assert_eq!(held.stored(id), before);
        assert!(marker.exists());
        assert!(lock(&held.store).session(replacement.id).unwrap().is_none());
        assert!(lock(&held.sessions.inner.unsettle).is_empty());
    }

    #[tokio::test]
    async fn a_half_done_resume_whose_replacement_runs_is_taken_up_and_the_older_sessions_forgotten()
     {
        let held = Held::new();
        let before = held.settled_body();
        let before_id = held.put(held.me, false, before.clone());
        let old = Session {
            resumed_from: Some(before_id),
            ..held.settled_body()
        };
        let id = held.put(held.me, false, old.clone());
        let argv = vec!["sleep".to_owned(), "6174".to_owned()];
        let running = held
            .terminals
            .start(old.workspace, held.data.path(), &argv, &[])
            .await
            .unwrap();
        let replacement = Session {
            id: SessionId::random(),
            terminal: running,
            state: SessionState::Working,
            since: Some(NOW),
            resumed_from: Some(id),
            ..old.clone()
        };
        let marker = resumed_file(&held.sessions.inner.dir, id);
        std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
        std::fs::write(&marker, serde_json::to_vec(&replacement).unwrap()).unwrap();
        assert!(held.sessions.inner.live(replacement.id).is_none());

        assert_eq!(
            held.sessions.forget_settled(id).await.unwrap(),
            Forgot::Done
        );

        assert!(held.sessions.inner.live(replacement.id).is_some());
        assert!(!held.stored(replacement.id).deleted);
        assert!(!held.terminal_deleted(running));
        assert!(held.stored(id).deleted);
        let older = held.stored(before_id);
        assert!(older.deleted);
        assert_eq!(older.body, cleared(before));
        assert!(!marker.exists());
        assert!(lock(&held.sessions.inner.unsettle).is_empty());
    }

    #[tokio::test]
    async fn a_forget_waits_for_an_unsettle_that_holds_the_sessions_turn() {
        let held = Held::new();
        let id = held.put(held.me, false, held.settled_body());
        let turn = Turn::take(&held.sessions.inner.unsettle, id);
        let guard = turn.held.lock().await;

        let forgetting = held.sessions.forget_settled(id);
        tokio::pin!(forgetting);
        let early = tokio::time::timeout(Duration::from_millis(200), &mut forgetting).await;
        assert!(early.is_err(), "the forget did not wait for the turn");
        assert!(!held.stored(id).deleted);

        drop(guard);
        assert_eq!(forgetting.await.unwrap(), Forgot::Done);
        assert!(held.stored(id).deleted);
        drop(turn);
        assert!(lock(&held.sessions.inner.unsettle).is_empty());
    }

    mod factory_build_session {
        use foundry_proto::factory::RunId;

        use super::*;

        fn built(held: &Held) -> Session {
            Session {
                run: Some(RunId::new("acme/widgets", 2056, 1).unwrap()),
                ..held.settled_body()
            }
        }

        fn restarted(held: &Held) -> Sessions {
            let config = Config {
                codex: vec!["codex".into()],
                agy: vec!["agy".into()],
                grok: vec!["grok".into()],
                foundryd: "foundryd".into(),
                claude: vec!["claude".into()],
                claude_json: held.data.path().join(".claude.json"),
                hook_port: 9,
                gateway_url: None,
                sandbox: None,
            };
            Sessions::new(
                held.me,
                held.store.clone(),
                held.terminals.clone(),
                held.data.path(),
                config,
            )
            .with_wall(Arc::new(Fixed))
        }

        async fn unsettled(sessions: &Sessions, id: SessionId) -> Result<Unsettled, SessionError> {
            sessions
                .unsettle(
                    id,
                    |_, _| async { panic!("nothing is restored") },
                    |_| async { panic!("nothing is started") },
                )
                .await
        }

        #[tokio::test]
        async fn a_build_session_is_neither_resumed_nor_forgotten_by_hand_and_is_left_as_it_is() {
            let held = Held::new();
            let id = held.put(held.me, false, built(&held));
            let before = held.stored(id);

            assert_eq!(
                unsettled(&held.sessions, id).await.unwrap(),
                Unsettled::Factory
            );
            assert_eq!(
                held.sessions.forget_settled(id).await.unwrap(),
                Forgot::Factory
            );

            assert_eq!(held.stored(id), before);
            assert!(lock(&held.sessions.inner.unsettle).is_empty());
        }

        #[tokio::test]
        async fn a_build_session_is_refused_whatever_its_state_and_after_a_restart() {
            let held = Held::new();
            let window = u64::try_from(SETTLED_FOR.as_millis()).unwrap();
            let working = held.put(
                held.me,
                false,
                Session {
                    state: SessionState::Working,
                    ..built(&held)
                },
            );
            let old = held.put(
                held.me,
                false,
                Session {
                    since: Some(NOW - window),
                    ..built(&held)
                },
            );
            let expired = held.put(held.me, true, cleared(built(&held)));
            let restarted = restarted(&held);

            for id in [working, old, expired] {
                let before = held.stored(id);
                for sessions in [&held.sessions, &restarted] {
                    assert_eq!(unsettled(sessions, id).await.unwrap(), Unsettled::Factory);
                    assert_eq!(sessions.forget_settled(id).await.unwrap(), Forgot::Factory);
                }
                assert_eq!(held.stored(id), before, "{id}");
            }
        }

        #[tokio::test]
        async fn a_session_with_no_run_is_still_forgotten() {
            let held = Held::new();
            let id = held.put(held.me, false, held.settled_body());

            assert_eq!(
                held.sessions.forget_settled(id).await.unwrap(),
                Forgot::Done
            );
            assert_eq!(
                held.sessions.forget_settled(id).await.unwrap(),
                Forgot::Unknown
            );
            assert!(held.stored(id).deleted);
        }
    }

    mod factory_resume {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use foundry_proto::factory::RunId;
        use foundry_proto::ids::ProjectId;
        use foundry_proto::record::Workspace;

        use super::*;

        fn attempt(n: u32) -> RunId {
            RunId::new("acme/widgets", 2057, n).unwrap()
        }

        fn stuck(held: &Held) -> Session {
            Session {
                run: Some(attempt(1)),
                transcript: None,
                resumed_from: None,
                ..held.settled_body()
            }
        }

        async fn resumed(
            held: &Held,
            id: SessionId,
            run: RunId,
            starts: &AtomicUsize,
            new: Session,
        ) -> Result<FactoryResumed, SessionError> {
            let me = held.me;
            let store = held.store.clone();
            held.sessions
                .resume_factory(
                    id,
                    run,
                    |_, _| async { panic!("nothing is restored") },
                    |resume| async move {
                        starts.fetch_add(1, Ordering::SeqCst);
                        assert_eq!(resume.from, id);
                        let body = Session {
                            resumed_from: Some(resume.from),
                            conversation: Some(resume.conversation.clone()),
                            model: resume.model.clone(),
                            workspace: resume.workspace,
                            ..new
                        };
                        let (session, terminal) = (body.id, body.terminal);
                        lock(&store)
                            .write_own(|version| {
                                AnyRecord::Session(Record {
                                    owner: me,
                                    version,
                                    deleted: false,
                                    body,
                                })
                            })
                            .unwrap();
                        Ok((session, terminal))
                    },
                )
                .await
        }

        fn replacement(held: &Held, old: &Session, run: RunId) -> Session {
            Session {
                id: SessionId::random(),
                terminal: held.closed_terminal(old.workspace),
                state: SessionState::Starting,
                since: Some(NOW),
                resumed_from: Some(old.id),
                run: Some(run),
                ..old.clone()
            }
        }

        #[tokio::test]
        async fn a_stuck_build_session_is_resumed_as_the_named_attempt_and_handed_over() {
            let held = Held::new();
            let old = stuck(&held);
            let id = held.put(held.me, false, old.clone());
            let new = replacement(&held, &old, attempt(2));
            let starts = AtomicUsize::new(0);

            let answer = resumed(&held, id, attempt(2), &starts, new.clone())
                .await
                .unwrap();

            assert_eq!(
                answer,
                FactoryResumed::Started {
                    session: new.id,
                    terminal: new.terminal,
                    comment: None,
                }
            );
            assert_eq!(starts.load(Ordering::SeqCst), 1);
            let kept = held.stored(new.id);
            assert_eq!(kept.body.conversation.as_deref(), Some("conv-a"));
            assert_eq!(kept.body.model, "old-model");
            assert_eq!(kept.body.workspace, old.workspace);
            assert!(held.stored(id).deleted);
            assert!(lock(&held.sessions.inner.unsettle).is_empty());
        }

        #[tokio::test]
        async fn a_second_ask_after_the_hand_over_answers_the_same_replacement_and_starts_nothing()
        {
            let held = Held::new();
            let old = stuck(&held);
            let id = held.put(held.me, false, old.clone());
            let new = replacement(&held, &old, attempt(2));
            let starts = AtomicUsize::new(0);
            resumed(&held, id, attempt(2), &starts, new.clone())
                .await
                .unwrap();

            factory::write_asking_comment(&factory::folder(&held.sessions.inner.dir, new.id), 31)
                .unwrap();

            let again = resumed(
                &held,
                id,
                attempt(2),
                &starts,
                replacement(&held, &old, attempt(2)),
            )
            .await
            .unwrap();

            assert_eq!(
                again,
                FactoryResumed::Started {
                    session: new.id,
                    terminal: new.terminal,
                    comment: Some(31),
                }
            );
            assert_eq!(starts.load(Ordering::SeqCst), 1);
        }

        #[tokio::test]
        async fn a_replacement_of_another_attempt_is_not_taken_for_the_named_one() {
            let held = Held::new();
            let old = stuck(&held);
            let id = held.put(held.me, true, cleared(old.clone()));
            held.put(held.me, false, replacement(&held, &old, attempt(3)));
            let starts = AtomicUsize::new(0);

            let answer = resumed(
                &held,
                id,
                attempt(2),
                &starts,
                replacement(&held, &old, attempt(2)),
            )
            .await
            .unwrap();

            assert_eq!(answer, FactoryResumed::Unknown);
            assert_eq!(starts.load(Ordering::SeqCst), 0);
        }

        #[tokio::test]
        async fn a_half_done_resume_answers_its_replacement_and_starts_nothing() {
            let held = Held::new();
            let old = stuck(&held);
            let id = held.put(held.me, false, old.clone());
            let new = Session {
                state: SessionState::Finished,
                ..replacement(&held, &old, attempt(2))
            };
            let marker = resumed_file(&held.sessions.inner.dir, id);
            std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
            std::fs::write(&marker, serde_json::to_vec(&new).unwrap()).unwrap();
            factory::write_asking_comment(&factory::folder(&held.sessions.inner.dir, new.id), 31)
                .unwrap();
            let starts = AtomicUsize::new(0);

            let answer = resumed(
                &held,
                id,
                attempt(2),
                &starts,
                replacement(&held, &old, attempt(2)),
            )
            .await
            .unwrap();

            assert_eq!(
                answer,
                FactoryResumed::Started {
                    session: new.id,
                    terminal: new.terminal,
                    comment: Some(31),
                }
            );
            assert_eq!(starts.load(Ordering::SeqCst), 0);
            assert!(!held.stored(new.id).deleted);
            assert!(held.stored(id).deleted);
        }

        async fn half_done_and_running(held: &Held, old: &Session, id: SessionId) -> Session {
            let argv = vec!["sleep".to_owned(), "6175".to_owned()];
            let running = held
                .terminals
                .start(old.workspace, held.data.path(), &argv, &[])
                .await
                .unwrap();
            let new = Session {
                terminal: running,
                state: SessionState::Working,
                ..replacement(held, old, attempt(2))
            };
            let marker = resumed_file(&held.sessions.inner.dir, id);
            std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
            std::fs::write(&marker, serde_json::to_vec(&new).unwrap()).unwrap();
            assert!(held.sessions.inner.live(new.id).is_none());
            new
        }

        mod asked_whether_it_started {
            use super::*;

            #[tokio::test]
            async fn a_session_nothing_was_started_from_answers_none_and_is_left_as_it_was() {
                let held = Held::new();
                let id = held.put(held.me, false, stuck(&held));

                let answer = held.sessions.factory_resumed(id, attempt(2)).await;

                assert_eq!(answer.unwrap(), None);
                assert!(!held.stored(id).deleted);
            }

            #[tokio::test]
            async fn a_started_one_answers_the_same_session_terminal_and_comment() {
                let held = Held::new();
                let old = stuck(&held);
                let id = held.put(held.me, false, old.clone());
                let new = replacement(&held, &old, attempt(2));
                let starts = AtomicUsize::new(0);
                resumed(&held, id, attempt(2), &starts, new.clone())
                    .await
                    .unwrap();
                let folder = factory::folder(&held.sessions.inner.dir, new.id);
                std::fs::create_dir_all(&folder).unwrap();
                factory::write_asking_comment(&folder, 31).unwrap();

                let answer = held.sessions.factory_resumed(id, attempt(2)).await;

                assert_eq!(
                    answer.unwrap(),
                    Some(FactoryResumed::Started {
                        session: new.id,
                        terminal: new.terminal,
                        comment: Some(31),
                    })
                );
                assert_eq!(starts.load(Ordering::SeqCst), 1);
            }

            #[tokio::test]
            async fn one_started_as_another_attempt_answers_none() {
                let held = Held::new();
                let old = stuck(&held);
                let id = held.put(held.me, false, old.clone());
                let new = replacement(&held, &old, attempt(2));
                resumed(&held, id, attempt(2), &AtomicUsize::new(0), new)
                    .await
                    .unwrap();

                let answer = held.sessions.factory_resumed(id, attempt(3)).await;

                assert_eq!(answer.unwrap(), None);
            }

            #[tokio::test]
            async fn a_half_done_one_is_taken_up_and_answered() {
                let held = Held::new();
                let old = stuck(&held);
                let id = held.put(held.me, false, old.clone());
                let new = half_done_and_running(&held, &old, id).await;

                let answer = held.sessions.factory_resumed(id, attempt(2)).await;

                assert_eq!(
                    answer.unwrap(),
                    Some(FactoryResumed::Started {
                        session: new.id,
                        terminal: new.terminal,
                        comment: None,
                    })
                );
                assert!(held.sessions.inner.live(new.id).is_some());
                assert!(held.stored(id).deleted);
            }

            #[tokio::test]
            async fn one_being_started_is_waited_for() {
                let held = Held::new();
                let old = stuck(&held);
                let id = held.put(held.me, false, old.clone());
                let new = replacement(&held, &old, attempt(2));
                let starting = Turn::take(&held.sessions.inner.unsettle, id);
                let being_started = starting.held.lock().await;
                let asking = held.sessions.factory_resumed(id, attempt(2));
                tokio::pin!(asking);
                let early =
                    tokio::time::timeout(std::time::Duration::from_millis(200), &mut asking).await;
                assert!(early.is_err(), "answered while one was being started");
                held.put(held.me, false, new.clone());
                drop(being_started);

                assert!(matches!(
                    asking.await.unwrap(),
                    Some(FactoryResumed::Started { session, .. }) if session == new.id
                ));
            }
        }

        #[tokio::test]
        async fn a_half_done_resume_whose_replacement_runs_is_taken_up_and_answered() {
            let held = Held::new();
            let old = stuck(&held);
            let id = held.put(held.me, false, old.clone());
            let new = half_done_and_running(&held, &old, id).await;
            let starts = AtomicUsize::new(0);

            let answer = resumed(&held, id, attempt(2), &starts, new.clone()).await;

            assert_eq!(
                answer.unwrap(),
                FactoryResumed::Started {
                    session: new.id,
                    terminal: new.terminal,
                    comment: None,
                }
            );
            assert_eq!(starts.load(Ordering::SeqCst), 0);
            assert!(held.sessions.inner.live(new.id).is_some());
            assert!(!held.stored(new.id).deleted);
            assert!(!held.terminal_deleted(new.terminal));
            assert!(held.stored(id).deleted);
            assert!(!resumed_file(&held.sessions.inner.dir, id).exists());
        }

        #[tokio::test]
        async fn a_half_done_resume_not_taken_up_says_so_and_keeps_the_old_session_for_a_later_ask()
        {
            let held = Held::new();
            let old = stuck(&held);
            let id = held.put(held.me, false, old.clone());
            let new = half_done_and_running(&held, &old, id).await;
            let started = FactoryResumed::Started {
                session: new.id,
                terminal: new.terminal,
                comment: None,
            };
            let marker = resumed_file(&held.sessions.inner.dir, id);
            let starts = AtomicUsize::new(0);
            let db = rusqlite::Connection::open(held.data.path().join("foundry.db")).unwrap();
            db.execute_batch(
                "INSERT INTO records (kind, id, owner, version, record)
                 VALUES ('refused', 'by-the-test', 'not-a-machine', 1, '{}')",
            )
            .unwrap();

            let refused = resumed(&held, id, attempt(2), &starts, new.clone()).await;
            assert!(matches!(refused, Ok(FactoryResumed::NotTakenUp(_))));
            assert!(held.sessions.inner.live(new.id).is_none());
            assert!(!held.stored(id).deleted);
            assert!(marker.exists());

            db.execute_batch("DELETE FROM records WHERE kind = 'refused'")
                .unwrap();
            let again = resumed(&held, id, attempt(2), &starts, new.clone()).await;
            assert_eq!(again.unwrap(), started);
            assert!(held.sessions.inner.live(new.id).is_some());
            assert!(held.stored(id).deleted);
            assert!(!marker.exists());
            assert_eq!(starts.load(Ordering::SeqCst), 0);
        }

        #[tokio::test]
        async fn a_missing_transcript_answers_gone_and_the_record_is_not_forgotten() {
            let held = Held::new();
            let old = Session {
                transcript: Some(
                    held.data
                        .path()
                        .join("gone.jsonl")
                        .to_string_lossy()
                        .into_owned(),
                ),
                ..stuck(&held)
            };
            let id = held.put(held.me, false, old.clone());
            let before = held.stored(id);
            let starts = AtomicUsize::new(0);

            let answer = resumed(
                &held,
                id,
                attempt(2),
                &starts,
                replacement(&held, &old, attempt(2)),
            )
            .await
            .unwrap();

            assert_eq!(answer, FactoryResumed::Gone);
            assert_eq!(held.stored(id), before);
            assert_eq!(starts.load(Ordering::SeqCst), 0);
        }

        #[tokio::test]
        async fn a_session_that_is_not_a_settled_build_session_in_its_window_answers_unknown() {
            let held = Held::new();
            let window = u64::try_from(SETTLED_FOR.as_millis()).unwrap();
            let plain = held.put(
                held.me,
                false,
                Session {
                    run: None,
                    ..stuck(&held)
                },
            );
            let running = held.put(
                held.me,
                false,
                Session {
                    state: SessionState::Idle,
                    ..stuck(&held)
                },
            );
            let old = held.put(
                held.me,
                false,
                Session {
                    since: Some(NOW - window),
                    ..stuck(&held)
                },
            );
            let silent = held.put(
                held.me,
                false,
                Session {
                    conversation: None,
                    ..stuck(&held)
                },
            );
            let other = held.put(MachineId::random(), false, stuck(&held));
            let starts = AtomicUsize::new(0);

            for id in [plain, running, old, silent, other, SessionId::random()] {
                let base = stuck(&held);
                let answer = resumed(
                    &held,
                    id,
                    attempt(2),
                    &starts,
                    replacement(&held, &base, attempt(2)),
                )
                .await
                .unwrap();
                assert_eq!(answer, FactoryResumed::Unknown, "{id}");
            }
            assert_eq!(starts.load(Ordering::SeqCst), 0);
        }

        fn archive(held: &Held, workspace: WorkspaceId) {
            let me = held.me;
            lock(&held.store)
                .write_own(|version| {
                    AnyRecord::Workspace(Record {
                        owner: me,
                        version,
                        deleted: true,
                        body: Workspace {
                            id: workspace,
                            project: ProjectId::random(),
                            name: "2057-1".into(),
                            branch: "fac/2057-1".into(),
                            base: "main".into(),
                            setup: None,
                        },
                    })
                })
                .unwrap();
        }

        #[tokio::test]
        async fn an_archived_workspace_is_restored_before_the_one_start() {
            let held = Held::new();
            let old = stuck(&held);
            let id = held.put(held.me, false, old.clone());
            archive(&held, old.workspace);
            let new = replacement(&held, &old, attempt(2));
            let order = Mutex::new(Vec::new());
            let (restores, starts) = (&order, &order);

            let answer: Result<FactoryResumed, SessionError> = held
                .sessions
                .resume_factory(
                    id,
                    attempt(2),
                    |workspace, folder| async move {
                        lock(restores).push(format!("restore {workspace} {folder:?}"));
                        Ok(Ok(()))
                    },
                    |resume| async move {
                        lock(starts).push(format!("start {}", resume.workspace));
                        Ok((new.id, new.terminal))
                    },
                )
                .await;

            assert_eq!(
                answer.unwrap(),
                FactoryResumed::Started {
                    session: new.id,
                    terminal: new.terminal,
                    comment: None,
                }
            );
            assert_eq!(
                *lock(&order),
                [
                    format!("restore {} {:?}", old.workspace, old.folder),
                    format!("start {}", old.workspace),
                ]
            );
        }

        #[tokio::test]
        async fn a_workspace_that_cannot_be_restored_says_why_starts_nothing_and_keeps_the_record()
        {
            let held = Held::new();
            let old = stuck(&held);
            let id = held.put(held.me, false, old.clone());
            archive(&held, old.workspace);
            let before = held.stored(id);

            let answer: Result<FactoryResumed, SessionError> = held
                .sessions
                .resume_factory(
                    id,
                    attempt(2),
                    |_, _| async { Ok(Err("the branch is gone".to_owned())) },
                    |_| async { panic!("nothing is started") },
                )
                .await;

            assert_eq!(
                answer.unwrap(),
                FactoryResumed::Unrestored("the branch is gone".into())
            );
            assert_eq!(held.stored(id), before);
        }

        fn refuse_the_hand_over(held: &Held, old: SessionId) -> rusqlite::Connection {
            let db = rusqlite::Connection::open(held.data.path().join("foundry.db")).unwrap();
            db.execute_batch(&format!(
                "CREATE TRIGGER refuse_hand_over BEFORE UPDATE ON records
                 WHEN NEW.kind = 'session' AND NEW.id = '{old}'
                 BEGIN SELECT RAISE(ABORT, 'refused by the test'); END;"
            ))
            .unwrap();
            db
        }

        #[tokio::test]
        async fn a_session_that_started_is_answered_when_the_old_one_cannot_be_closed() {
            let held = Held::new();
            let old = stuck(&held);
            let id = held.put(held.me, false, old.clone());
            let new = replacement(&held, &old, attempt(2));
            let started = FactoryResumed::Started {
                session: new.id,
                terminal: new.terminal,
                comment: None,
            };
            let starts = AtomicUsize::new(0);
            refuse_the_hand_over(&held, id);

            for _ in 0..2 {
                let answer = resumed(&held, id, attempt(2), &starts, new.clone()).await;
                assert_eq!(answer.unwrap(), started);
                assert!(!held.stored(id).deleted);
            }

            assert_eq!(starts.load(Ordering::SeqCst), 1);
        }

        #[tokio::test]
        async fn a_half_done_resume_is_answered_when_its_hand_over_fails_and_finished_by_a_later_ask()
         {
            let held = Held::new();
            let old = stuck(&held);
            let id = held.put(held.me, false, old.clone());
            let new = Session {
                state: SessionState::Finished,
                ..replacement(&held, &old, attempt(2))
            };
            let started = FactoryResumed::Started {
                session: new.id,
                terminal: new.terminal,
                comment: None,
            };
            let marker = resumed_file(&held.sessions.inner.dir, id);
            std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
            std::fs::write(&marker, serde_json::to_vec(&new).unwrap()).unwrap();
            let starts = AtomicUsize::new(0);
            let db = refuse_the_hand_over(&held, id);

            let refused = resumed(&held, id, attempt(2), &starts, new.clone()).await;
            assert_eq!(refused.unwrap(), started);
            assert!(!held.stored(id).deleted);

            db.execute_batch("DROP TRIGGER refuse_hand_over").unwrap();
            let again = resumed(&held, id, attempt(2), &starts, new.clone()).await;
            assert_eq!(again.unwrap(), started);
            assert!(held.stored(id).deleted);
            assert_eq!(starts.load(Ordering::SeqCst), 0);
        }
    }
}
