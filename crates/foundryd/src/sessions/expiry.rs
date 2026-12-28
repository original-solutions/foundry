use std::collections::HashSet;
use std::time::Duration;

use foundry_proto::ids::{MachineId, SessionId};
use foundry_proto::record::{AnyRecord, Record, Session};

use super::{Inner, Sessions, antigravity, codex, is_busy, lock};
use crate::store::{Store, StoreError};

pub(crate) const SETTLED_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);

pub(crate) fn past_window(since: Option<u64>, now: u64) -> bool {
    let window = u64::try_from(SETTLED_FOR.as_millis()).unwrap_or(u64::MAX);
    since.is_some_and(|since| now.saturating_sub(since) >= window)
}

pub(super) fn settled(body: &Session) -> bool {
    body.state.is_ended() && body.conversation.is_some()
}

pub(super) fn cleared(body: Session) -> Session {
    Session {
        folder: None,
        conversation: None,
        transcript: None,
        resumed_from: None,
        ..body
    }
}

fn terminal_kept(store: &Store, body: &Session) -> Result<bool, StoreError> {
    match store.terminal(body.terminal) {
        Ok(terminal) => Ok(matches!(terminal, Some(t) if !t.deleted)),
        Err(error) if is_busy(&error) => Err(error),
        Err(error) => {
            tracing::warn!(session = %body.id, %error, "the session's terminal cannot be read, so the session is not expired");
            Ok(true)
        }
    }
}

fn expire(
    store: &mut Store,
    me: MachineId,
    now: u64,
    live: &HashSet<SessionId>,
) -> (Vec<SessionId>, Option<StoreError>) {
    let mut deleted = Vec::new();
    let records = match store.sessions_of(me) {
        Ok(records) => records,
        Err(error) => return (deleted, Some(error)),
    };
    for record in records {
        let body = record.body;
        if !settled(&body) || !past_window(body.since, now) || live.contains(&body.id) {
            continue;
        }
        match terminal_kept(store, &body) {
            Ok(true) => continue,
            Ok(false) => {}
            Err(error) => return (deleted, Some(error)),
        }
        let id = body.id;
        let gone = body.clone();
        let written = store.write_own(|version| {
            AnyRecord::Session(Record {
                owner: me,
                version,
                deleted: true,
                body: cleared(body),
            })
        });
        if let Err(error) = written {
            return (deleted, Some(error));
        }
        codex::remove_profile(&gone);
        deleted.push(id);
    }
    (deleted, None)
}

impl Inner {
    pub(super) fn wall_now(&self) -> u64 {
        self.wall
            .get()
            .map_or_else(crate::wall::system_ms, |w| w.now())
    }

    async fn expire_settled(&self) {
        let now = self.wall_now();
        let live: HashSet<SessionId> = lock(&self.live).keys().copied().collect();
        let me = self.me;
        let outcome = self
            .on_store(move |store| Ok(expire(store, me, now, &live)))
            .await;
        let (deleted, failure) = match outcome {
            Ok((deleted, failure)) => (deleted, failure.map(|error| error.to_string())),
            Err(error) => (Vec::new(), Some(error.to_string())),
        };
        for id in &deleted {
            tracing::info!(session = %id, "a settled session expired and its record was deleted");
        }
        let (data, gone) = (self.data.clone(), deleted);
        let _ = super::blocking(move || {
            gone.iter()
                .for_each(|id| antigravity::remove_folder(&data, *id));
        })
        .await;
        if let Some(error) = failure {
            tracing::warn!(%error, "the rest of the settled sessions could not be expired this pass");
        }
    }
}

impl Sessions {
    pub async fn expire_settled(&self) {
        self.inner.expire_settled().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use foundry_proto::ids::{TerminalId, WorkspaceId};
    use foundry_proto::record::Terminal;
    use foundry_proto::state::{SessionState, TerminalState};

    const SINCE: u64 = 1_764_547_200_000;

    struct Held {
        _dir: tempfile::TempDir,
        path: std::path::PathBuf,
        store: Store,
        me: MachineId,
        workspace: WorkspaceId,
    }

    impl Held {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("store.db");
            let store = Store::open(&path).unwrap();
            Held {
                _dir: dir,
                path,
                store,
                me: MachineId::random(),
                workspace: WorkspaceId::random(),
            }
        }

        fn now(&self) -> u64 {
            SINCE + u64::try_from(SETTLED_FOR.as_millis()).unwrap()
        }

        fn closed_terminal(&mut self) -> TerminalId {
            let id = TerminalId::random();
            let (me, workspace) = (self.me, self.workspace);
            self.store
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

        fn unreadable_terminal(&mut self) -> TerminalId {
            let id = self.closed_terminal();
            rusqlite::Connection::open(&self.path)
                .unwrap()
                .execute(
                    "UPDATE records SET record = '{}' WHERE kind = 'terminal' AND id = ?1",
                    [id.to_string()],
                )
                .unwrap();
            assert!(self.store.terminal(id).is_err());
            id
        }

        fn settled(&mut self, terminal: TerminalId) -> SessionId {
            self.settled_since(terminal, Some(SINCE))
        }

        fn settled_since(&mut self, terminal: TerminalId, since: Option<u64>) -> SessionId {
            let id = SessionId::random();
            let (me, workspace) = (self.me, self.workspace);
            self.store
                .write_own(|version| {
                    AnyRecord::Session(Record {
                        owner: me,
                        version,
                        deleted: false,
                        body: Session {
                            provider: foundry_proto::factory::Provider::Claude,
                            id,
                            workspace,
                            terminal,
                            model: "claude-opus-5-5".into(),
                            ran_model: None,
                            state: SessionState::Finished,
                            name: None,
                            since,
                            folder: Some("/work/folder".into()),
                            conversation: Some("conversation-1".into()),
                            transcript: None,
                            resumed_from: None,
                            account: None,
                            run: None,
                            origin: None,
                            director_thread: false,
                            cut_off: false,
                        },
                    })
                })
                .unwrap();
            id
        }

        fn kept(&self) -> Vec<SessionId> {
            self.store
                .sessions_of(self.me)
                .unwrap()
                .into_iter()
                .map(|record| record.body.id)
                .collect()
        }

        fn expire(&mut self, live: &HashSet<SessionId>) -> (Vec<SessionId>, Option<StoreError>) {
            let now = self.now();
            expire(&mut self.store, self.me, now, live)
        }
    }

    mod settled_expiry {
        use super::*;

        #[test]
        fn an_unreadable_terminal_keeps_its_session_and_the_next_one_still_expires() {
            let mut held = Held::new();
            let unreadable = held.unreadable_terminal();
            let first = held.settled(unreadable);
            let closed = held.closed_terminal();
            let second = held.settled(closed);

            let (deleted, failure) = held.expire(&HashSet::new());

            assert_eq!(deleted, vec![second]);
            assert!(failure.is_none());
            assert_eq!(held.kept(), vec![first]);
        }

        #[test]
        fn a_settled_session_with_no_since_is_never_expired() {
            let mut held = Held::new();
            let closed = held.closed_terminal();
            let undated = held.settled_since(closed, None);

            let (deleted, failure) = expire(&mut held.store, held.me, u64::MAX, &HashSet::new());

            assert!(deleted.is_empty());
            assert!(failure.is_none());
            assert_eq!(held.kept(), vec![undated]);
        }

        #[test]
        fn a_session_still_live_in_sessions_is_not_expired() {
            let mut held = Held::new();
            let closed = held.closed_terminal();
            let live = held.settled(closed);

            let (deleted, failure) = held.expire(&HashSet::from([live]));

            assert!(deleted.is_empty());
            assert!(failure.is_none());
            assert_eq!(held.kept(), vec![live]);
        }
    }

    mod factory_build_session {
        use foundry_proto::factory::RunId;

        use super::*;

        #[test]
        fn a_settled_build_session_past_seven_days_is_still_expired_and_keeps_its_run() {
            let mut held = Held::new();
            let closed = held.closed_terminal();
            let id = held.settled(closed);
            let run = RunId::new("acme/widgets", 2056, 1).unwrap();
            let mut record = held.store.session(id).unwrap().unwrap();
            record.body.run = Some(run.clone());
            held.store
                .write_own(|version| {
                    AnyRecord::Session(Record {
                        version,
                        ..record.clone()
                    })
                })
                .unwrap();

            let (deleted, failure) = held.expire(&HashSet::new());

            assert_eq!(deleted, vec![id]);
            assert!(failure.is_none());
            let kept = held.store.session(id).unwrap().unwrap();
            assert!(kept.deleted);
            assert_eq!(kept.body.run, Some(run));
            assert_eq!(kept.body.conversation, None);
        }
    }
}
