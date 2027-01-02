use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use foundry_proto::ids::{MachineId, SessionId};
use foundry_proto::record::{AnyRecord, Record, Session};

use super::{Inner, Sessions, antigravity, codex, grok, is_busy, lock, told};
use crate::store::{Store, StoreError};

pub(crate) const SETTLED_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);

const EXPIRED_A_PASS: usize = 50;

pub(crate) fn past_window(since: Option<u64>, now: u64) -> bool {
    ended_for(SETTLED_FOR, since, now)
}

pub(super) fn ended_for(window: Duration, since: Option<u64>, now: u64) -> bool {
    let window = u64::try_from(window.as_millis()).unwrap_or(u64::MAX);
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

fn workspace_kept(store: &Store, body: &Session) -> Result<bool, StoreError> {
    match store.workspace(body.workspace) {
        Ok(workspace) => Ok(matches!(workspace, Some(w) if !w.deleted)),
        Err(error) if is_busy(&error) => Err(error),
        Err(error) => {
            tracing::warn!(session = %body.id, %error, "the session's workspace cannot be read, so the session is not expired");
            Ok(true)
        }
    }
}

fn kept(store: &Store, body: &Session) -> Result<bool, StoreError> {
    Ok(terminal_kept(store, body)? || (!settled(body) && workspace_kept(store, body)?))
}

fn expire(
    store: &mut Store,
    dir: &Path,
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
        if deleted.len() == EXPIRED_A_PASS {
            break;
        }
        let body = record.body;
        if body.review.is_some() || !body.state.is_ended() || live.contains(&body.id) {
            continue;
        }
        if settled(&body) && !past_window(body.since, now) {
            continue;
        }
        match kept(store, &body) {
            Ok(true) => continue,
            Ok(false) => {}
            Err(error) => return (deleted, Some(error)),
        }
        if told::holds_open(dir, body.id, now) {
            continue;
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
        grok::remove_seat(&gone);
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
        let (me, dir) = (self.me, self.dir.clone());
        let outcome = self
            .on_store(move |store| Ok(expire(store, &dir, me, now, &live)))
            .await;
        let (deleted, failure) = match outcome {
            Ok((deleted, failure)) => (deleted, failure.map(|error| error.to_string())),
            Err(error) => (Vec::new(), Some(error.to_string())),
        };
        for id in &deleted {
            tracing::info!(session = %id, "an ended session expired and its record was deleted");
        }
        let (data, dir, gone) = (self.data.clone(), self.dir.clone(), deleted);
        let _ = super::blocking(move || {
            for id in gone {
                antigravity::remove_folder(&data, id);
                told::remove(&dir, id);
            }
        })
        .await;
        if let Some(error) = failure {
            tracing::warn!(%error, "the rest of the ended sessions could not be expired this pass");
        }
    }
}

impl Sessions {
    pub async fn expire_settled(&self) {
        self.inner.expire_settled().await;
        self.expire_reviews().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use foundry_proto::ids::{ProjectId, TerminalId, WorkspaceId};
    use foundry_proto::record::{Terminal, Workspace};
    use foundry_proto::state::{SessionState, TerminalState};

    const SINCE: u64 = 1_764_547_200_000;

    struct Held {
        dir: tempfile::TempDir,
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
                dir,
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
            self.terminal(true)
        }

        fn terminal(&mut self, deleted: bool) -> TerminalId {
            let id = TerminalId::random();
            let (me, workspace) = (self.me, self.workspace);
            self.store
                .write_own(|version| {
                    AnyRecord::Terminal(Record {
                        owner: me,
                        version,
                        deleted,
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
            self.spoil("terminal", id.to_string());
            assert!(self.store.terminal(id).is_err());
            id
        }

        fn spoil(&self, kind: &str, id: String) {
            let spoilt = rusqlite::Connection::open(&self.path)
                .unwrap()
                .execute(
                    "UPDATE records SET record = '{}' WHERE kind = ?1 AND id = ?2",
                    [kind.to_owned(), id],
                )
                .unwrap();
            assert_eq!(spoilt, 1);
        }

        fn in_a_workspace(&mut self, deleted: bool) {
            let id = WorkspaceId::random();
            let me = self.me;
            self.store
                .write_own(|version| {
                    AnyRecord::Workspace(Record {
                        owner: me,
                        version,
                        deleted,
                        body: Workspace {
                            id,
                            project: ProjectId::random(),
                            name: "w".into(),
                            branch: "feature".into(),
                            base: "main".into(),
                            setup: None,
                        },
                    })
                })
                .unwrap();
            self.workspace = id;
        }

        fn in_an_unreadable_workspace(&mut self) {
            self.in_a_workspace(true);
            self.spoil("workspace", self.workspace.to_string());
            assert!(self.store.workspace(self.workspace).is_err());
        }

        fn unsettled(&mut self, terminal: TerminalId, since: Option<u64>) -> SessionId {
            let id = self.settled_since(terminal, since);
            self.rewrite(id, |body| body.conversation = None);
            id
        }

        fn rewrite(&mut self, id: SessionId, change: impl FnOnce(&mut Session)) {
            let mut record = self.store.session(id).unwrap().unwrap();
            change(&mut record.body);
            self.store
                .write_own(|version| AnyRecord::Session(Record { version, ..record }))
                .unwrap();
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
                            id,
                            workspace,
                            terminal,
                            model: "claude-opus-5-5".into(),
                            state: SessionState::Finished,
                            since,
                            folder: Some("/work/folder".into()),
                            conversation: Some("conversation-1".into()),
                            ..Session::fixture()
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
            expire(&mut self.store, self.dir.path(), self.me, now, live)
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

            let (deleted, failure) = expire(
                &mut held.store,
                held.dir.path(),
                held.me,
                u64::MAX,
                &HashSet::new(),
            );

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

    mod a_message_s_answer {
        use super::*;

        const A_DAY: u64 = 24 * 60 * 60 * 1000;

        #[test]
        fn keeps_its_session_until_its_24_hours_end() {
            let mut held = Held::new();
            let id = held.unsettled(TerminalId::random(), None);
            told::answered_at(held.dir.path(), id, SINCE);
            let mut expire_at = |now| {
                let (deleted, failure) = expire(
                    &mut held.store,
                    held.dir.path(),
                    held.me,
                    now,
                    &HashSet::new(),
                );
                assert!(failure.is_none());
                deleted
            };

            assert_eq!(expire_at(SINCE + A_DAY - 1), Vec::new());
            assert_eq!(expire_at(SINCE + A_DAY), vec![id]);
        }
    }

    mod unsettled_expiry {
        use super::*;
        use crate::store::Op;

        const A_PASS: usize = 50;

        fn expire_at_since(held: &mut Held) -> (Vec<SessionId>, Option<StoreError>) {
            expire(
                &mut held.store,
                held.dir.path(),
                held.me,
                SINCE,
                &HashSet::new(),
            )
        }

        fn assert_kept(held: &mut Held, ids: &[SessionId]) {
            let (deleted, failure) = expire(
                &mut held.store,
                held.dir.path(),
                held.me,
                u64::MAX,
                &HashSet::new(),
            );

            assert_eq!(deleted, Vec::new());
            assert!(failure.is_none());
            assert_eq!(sorted(held.kept()), sorted(ids.to_vec()));
        }

        fn sorted(mut ids: Vec<SessionId>) -> Vec<SessionId> {
            ids.sort();
            ids
        }

        #[test]
        fn a_deleted_terminal_and_workspace_expire_it_at_once_with_or_without_a_since() {
            let mut held = Held::new();
            held.in_a_workspace(true);
            let closed = held.closed_terminal();
            let dated = held.unsettled(closed, Some(SINCE));
            let undated = held.unsettled(closed, None);
            held.rewrite(undated, |body| body.state = SessionState::Failed);

            let (deleted, failure) = expire_at_since(&mut held);

            assert_eq!(sorted(deleted), sorted(vec![dated, undated]));
            assert!(failure.is_none());
            for id in [dated, undated] {
                let record = held.store.session(id).unwrap().unwrap();
                assert!(record.deleted);
                assert_eq!(record.body.folder, None);
            }
        }

        #[test]
        fn a_terminal_and_a_workspace_with_no_record_expire_it() {
            let mut held = Held::new();
            let id = held.unsettled(TerminalId::random(), None);

            let (deleted, failure) = expire_at_since(&mut held);

            assert_eq!(deleted, vec![id]);
            assert!(failure.is_none());
        }

        #[test]
        fn a_live_workspace_keeps_it() {
            let mut held = Held::new();
            held.in_a_workspace(false);
            let closed = held.closed_terminal();
            let ids = [Some(SINCE), None].map(|since| held.unsettled(closed, since));

            assert_kept(&mut held, &ids);
        }

        #[test]
        fn a_live_terminal_keeps_it() {
            let mut held = Held::new();
            held.in_a_workspace(true);
            let open = held.terminal(false);
            let ids = [Some(SINCE), None].map(|since| held.unsettled(open, since));

            assert_kept(&mut held, &ids);
        }

        #[test]
        fn a_session_that_has_not_ended_is_kept() {
            let mut held = Held::new();
            held.in_a_workspace(true);
            let closed = held.closed_terminal();
            let id = held.unsettled(closed, Some(SINCE));
            held.rewrite(id, |body| body.state = SessionState::Idle);

            assert_kept(&mut held, &[id]);
        }

        #[test]
        fn a_session_still_live_in_sessions_is_kept() {
            let mut held = Held::new();
            held.in_a_workspace(true);
            let closed = held.closed_terminal();
            let live = held.unsettled(closed, None);

            let (deleted, failure) = held.expire(&HashSet::from([live]));

            assert!(deleted.is_empty());
            assert!(failure.is_none());
            assert_eq!(held.kept(), vec![live]);
        }

        #[test]
        fn an_unreadable_workspace_keeps_its_session_and_the_next_one_still_expires() {
            let mut held = Held::new();
            let closed = held.closed_terminal();
            held.in_an_unreadable_workspace();
            let first = held.unsettled(closed, None);
            held.in_a_workspace(true);
            let second = held.unsettled(closed, None);

            let (deleted, failure) = expire_at_since(&mut held);

            assert_eq!(deleted, vec![second]);
            assert!(failure.is_none());
            assert_eq!(held.kept(), vec![first]);
        }

        #[test]
        fn an_unreadable_terminal_keeps_its_session_and_the_next_one_still_expires() {
            let mut held = Held::new();
            held.in_a_workspace(true);
            let unreadable = held.unreadable_terminal();
            let first = held.unsettled(unreadable, None);
            let closed = held.closed_terminal();
            let second = held.unsettled(closed, None);

            let (deleted, failure) = expire_at_since(&mut held);

            assert_eq!(deleted, vec![second]);
            assert!(failure.is_none());
            assert_eq!(held.kept(), vec![first]);
        }

        #[test]
        fn a_busy_read_of_the_workspace_ends_the_pass_and_the_next_pass_expires_it() {
            let mut held = Held::new();
            held.in_a_workspace(true);
            let closed = held.closed_terminal();
            let id = held.unsettled(closed, None);
            held.store.fail(Op::Workspace, 1);

            let (deleted, failure) = expire_at_since(&mut held);

            assert!(deleted.is_empty());
            assert!(failure.is_some_and(|error| is_busy(&error)));
            assert_eq!(held.kept(), vec![id]);
            assert_eq!(expire_at_since(&mut held).0, vec![id]);
        }

        #[test]
        fn a_backlog_goes_fifty_a_pass_with_the_oldest_records_first() {
            let mut held = Held::new();
            held.in_a_workspace(true);
            let closed = held.closed_terminal();
            let ids: Vec<_> = (0..A_PASS + 1)
                .map(|_| held.unsettled(closed, None))
                .collect();

            let (deleted, failure) = expire_at_since(&mut held);

            assert_eq!(deleted, ids[..A_PASS]);
            assert!(failure.is_none());
            assert_eq!(held.kept(), ids[A_PASS..]);
            assert_eq!(expire_at_since(&mut held).0, ids[A_PASS..]);
        }

        #[test]
        fn sessions_that_are_kept_do_not_use_up_a_pass() {
            let mut held = Held::new();
            let closed = held.closed_terminal();
            held.in_a_workspace(false);
            for _ in 0..A_PASS {
                held.unsettled(closed, None);
            }
            held.in_a_workspace(true);
            let last = held.unsettled(closed, None);

            let (deleted, failure) = expire_at_since(&mut held);

            assert_eq!(deleted, vec![last]);
            assert!(failure.is_none());
        }

        #[test]
        fn a_settled_session_on_the_deleted_workspace_still_waits_seven_days() {
            let mut held = Held::new();
            held.in_a_workspace(true);
            let closed = held.closed_terminal();
            let settled = held.settled(closed);
            let before = held.now() - 1;

            let (deleted, _) = expire(
                &mut held.store,
                held.dir.path(),
                held.me,
                before,
                &HashSet::new(),
            );
            assert!(deleted.is_empty());
            assert_eq!(held.kept(), vec![settled]);

            assert_eq!(held.expire(&HashSet::new()).0, vec![settled]);
        }

        #[test]
        fn a_settled_session_past_seven_days_expires_whatever_its_workspace_is() {
            let mut held = Held::new();
            let closed = held.closed_terminal();
            held.in_a_workspace(false);
            let on_live = held.settled(closed);
            held.in_an_unreadable_workspace();
            let on_unreadable = held.settled(closed);

            let (deleted, failure) = held.expire(&HashSet::new());

            assert_eq!(sorted(deleted), sorted(vec![on_live, on_unreadable]));
            assert!(failure.is_none());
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

    mod grok_seats {
        use foundry_proto::factory::{IdentityKey, Provider};
        use foundry_proto::record::SessionAccount;

        use super::*;

        fn seat(held: &mut Held, home: &std::path::Path, terminal: TerminalId) -> SessionId {
            let id = held.settled(terminal);
            held.rewrite(id, |body| {
                body.provider = Provider::Grok;
                body.account = Some(SessionAccount {
                    identity: IdentityKey::new("grok", "a"),
                    directory: home.to_string_lossy().into_owned(),
                    past_gateway: false,
                });
            });
            let effort = "high".to_owned();
            grok::Seat { effort, first: id }.keep(home, id).unwrap();
            id
        }

        #[test]
        fn a_seats_record_goes_with_its_session_and_a_live_ones_stays() {
            let home = tempfile::tempdir().unwrap();
            let mut held = Held::new();
            let closed = held.closed_terminal();
            let [gone, live] = [(), ()].map(|()| seat(&mut held, home.path(), closed));

            let (deleted, failure) = held.expire(&HashSet::from([live]));

            assert_eq!(deleted, vec![gone]);
            assert!(failure.is_none());
            assert!(!grok::is_a_seats(home.path(), gone));
            assert!(grok::is_a_seats(home.path(), live));
        }
    }
}
