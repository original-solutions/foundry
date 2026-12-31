use super::*;
use crate::clock::FakeClock;
use crate::sessions::expiry::SETTLED_FOR;
use crate::sessions::{Config, Sessions};
use crate::wall::WallClock;
use crate::workspaces::tidy::{ArchiveRefusals, Tidy, UNSHIPPED_QUIET_FOR};
use std::sync::atomic::{AtomicU64, Ordering};

const T: u64 = 1_764_547_200_000;

fn window() -> u64 {
    u64::try_from(SETTLED_FOR.as_millis()).unwrap()
}

fn past_the_window() -> u64 {
    T + window() + 24 * 60 * 60 * 1000
}

struct FakeWall(AtomicU64);

impl FakeWall {
    fn set(&self, now: u64) {
        self.0.store(now, Ordering::SeqCst);
    }
}

impl WallClock for FakeWall {
    fn now(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

struct Expiring {
    setup: Setup,
    remote: Remote,
    wall: Arc<FakeWall>,
    clock: Arc<FakeClock>,
    sessions: Arc<Sessions>,
}

impl Expiring {
    fn new() -> Self {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let wall = Arc::new(FakeWall(AtomicU64::new(T)));
        let sessions = Arc::new(
            Sessions::new(
                setup.me,
                setup.store.clone(),
                setup.terminals.clone(),
                setup.data.path(),
                Config {
                    codex: vec!["codex".into()],
                    agy: vec!["agy".into()],
                    grok: vec!["grok".into()],
                    foundryd: "foundryd".into(),
                    claude: vec!["false".into()],
                    claude_json: setup.data.path().join(".claude.json"),
                    hook_port: 9,
                    gateway_url: None,
                    sandbox: None,
                },
            )
            .with_wall(wall.clone()),
        );
        Expiring {
            setup,
            remote,
            wall,
            clock: Arc::new(FakeClock::new()),
            sessions,
        }
    }

    fn tidy(&self) -> Tidy {
        let (workspaces, _) = with_gh(&self.setup, "[]");
        Tidy::new(
            Arc::new(workspaces),
            self.sessions.clone(),
            self.clock.clone(),
            ArchiveRefusals::default(),
        )
    }

    async fn closed_terminal(&self, id: WorkspaceId, cwd: &Path) -> TerminalId {
        let terminal = self.setup.sleeper(id, cwd).await;
        self.setup.terminals.close(terminal).await.unwrap();
        terminal
    }

    async fn exited(&self, id: WorkspaceId, cwd: &Path) -> TerminalId {
        let argv = ["/bin/sh", "-c", "exit 0"].map(String::from);
        let terminal = self
            .setup
            .terminals
            .start(id, cwd, &argv, &[])
            .await
            .unwrap();
        let deadline = Instant::now() + WAIT;
        while !self
            .setup
            .terminals_of(id)
            .iter()
            .any(|r| r.body.id == terminal && r.body.state == TerminalState::Exited)
        {
            assert!(Instant::now() < deadline, "the terminal never exited");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        terminal
    }

    fn settled(&self, id: WorkspaceId, terminal: TerminalId) -> Session {
        Session {
            id: SessionId::random(),
            workspace: id,
            terminal,
            model: "claude-opus-5-5".into(),
            state: SessionState::Finished,
            name: Some("a name".into()),
            since: Some(T),
            folder: Some("/work/folder".into()),
            conversation: Some("conversation-1".into()),
            transcript: Some("/work/transcript.jsonl".into()),
            resumed_from: Some(SessionId::random()),
            ..Session::fixture()
        }
    }

    fn write(&self, owner: MachineId, body: Session) -> SessionId {
        let session = body.id;
        let mut store = self.setup.store.lock().unwrap();
        let version = if owner == self.setup.me {
            store.own_next_version().unwrap()
        } else {
            1
        };
        let record = AnyRecord::Session(Record {
            owner,
            version,
            deleted: false,
            body,
        });
        store.apply(&record, owner).unwrap();
        session
    }

    fn record(&self, session: SessionId, owner: MachineId) -> Record<Session> {
        let store = self.setup.store.lock().unwrap();
        store
            .since(owner, 0)
            .unwrap()
            .into_iter()
            .filter_map(|record| match record {
                AnyRecord::Session(r) if r.body.id == session => Some(r),
                _ => None,
            })
            .next_back()
            .unwrap()
    }

    async fn workspace(&self) -> (WorkspaceId, PathBuf) {
        let id = self.setup.create(&self.remote, "main", "expiring").await;
        let worktree = self.setup.workspaces.worktree(id).await.unwrap();
        (id, worktree)
    }
}

#[tokio::test]
async fn a_settled_session_is_kept_a_millisecond_short_of_seven_days_and_deleted_at_seven() {
    let t = Expiring::new();
    let (id, worktree) = t.workspace().await;
    let terminal = t.closed_terminal(id, &worktree).await;
    let body = t.settled(id, terminal);
    let before = body.clone();
    let session = t.write(t.setup.me, body);
    let mut tidy = t.tidy();
    assert_eq!(window(), 7 * 24 * 60 * 60 * 1000);

    t.wall.set(T + window() - 1);
    tidy.pass().await;
    assert!(!t.record(session, t.setup.me).deleted, "deleted early");

    t.wall.set(T + window());
    tidy.pass().await;
    let after = t.record(session, t.setup.me);
    assert!(after.deleted, "kept at seven days");
    assert_eq!(
        after.body,
        Session {
            folder: None,
            conversation: None,
            transcript: None,
            resumed_from: None,
            ..before
        }
    );
}

#[tokio::test]
async fn an_ended_session_whose_terminal_is_still_there_is_not_deleted_and_its_terminal_stays() {
    let t = Expiring::new();
    let (id, worktree) = t.workspace().await;
    let terminal = t.setup.sleeper(id, &worktree).await;
    let session = t.write(t.setup.me, t.settled(id, terminal));
    let mut tidy = t.tidy();

    t.wall.set(past_the_window());
    tidy.pass().await;

    assert!(!t.record(session, t.setup.me).deleted);
    let records = t.setup.terminals_of(id);
    let record = records.iter().rfind(|r| r.body.id == terminal).unwrap();
    assert!(!record.deleted);
    assert_eq!(record.body.state, TerminalState::Running);
}

#[tokio::test]
async fn a_session_on_an_exited_terminal_that_is_not_closed_is_not_deleted_and_its_terminal_stays()
{
    let t = Expiring::new();
    let (id, worktree) = t.workspace().await;
    let terminal = t.exited(id, &worktree).await;
    let session = t.write(t.setup.me, t.settled(id, terminal));
    let mut tidy = t.tidy();

    t.wall.set(past_the_window());
    tidy.pass().await;

    let after = t.record(session, t.setup.me);
    assert!(!after.deleted);
    assert_eq!(after.body.conversation.as_deref(), Some("conversation-1"));
    let records = t.setup.terminals_of(id);
    let record = records.iter().rfind(|r| r.body.id == terminal).unwrap();
    assert!(!record.deleted);
    assert_eq!(record.body.state, TerminalState::Exited);
}

#[tokio::test]
async fn another_machines_settled_session_is_never_touched() {
    let t = Expiring::new();
    let (id, worktree) = t.workspace().await;
    let terminal = t.closed_terminal(id, &worktree).await;
    let peer = MachineId::random();
    let session = t.write(peer, t.settled(id, terminal));
    let before = t.record(session, peer);
    let mut tidy = t.tidy();

    t.wall.set(past_the_window());
    tidy.pass().await;

    assert_eq!(t.record(session, peer), before);
    assert!(!before.deleted);
}

#[tokio::test]
async fn a_session_with_no_conversation_or_one_that_is_not_ended_is_not_deleted() {
    let t = Expiring::new();
    let (id, worktree) = t.workspace().await;
    let terminal = t.closed_terminal(id, &worktree).await;
    let mut bare = t.settled(id, terminal);
    bare.conversation = None;
    let mut idle = t.settled(id, terminal);
    idle.state = SessionState::Idle;
    let bare = t.write(t.setup.me, bare);
    let idle = t.write(t.setup.me, idle);
    let mut tidy = t.tidy();

    t.wall.set(past_the_window());
    tidy.pass().await;

    assert!(!t.record(bare, t.setup.me).deleted, "no conversation");
    assert!(!t.record(idle, t.setup.me).deleted, "not ended");
}

#[tokio::test]
async fn once_expiry_deletes_a_workspaces_last_session_record_it_qualifies_for_the_day_archive() {
    let t = Expiring::new();
    let (id, worktree) = t.workspace().await;
    let exited = ["/bin/sh", "-c", "exit 0"].map(String::from);
    t.setup
        .terminals
        .start(id, &worktree, &exited, &[])
        .await
        .unwrap();
    let terminal = t.closed_terminal(id, &worktree).await;
    t.write(t.setup.me, t.settled(id, terminal));
    let mut tidy = t.tidy();

    tidy.pass().await;
    t.clock.advance(UNSHIPPED_QUIET_FOR * 2);
    tidy.pass().await;
    assert!(
        !t.setup.record(id).unwrap().deleted,
        "archived under a settled session"
    );

    t.wall.set(T + window());
    tidy.pass().await;
    t.clock.advance(UNSHIPPED_QUIET_FOR);
    tidy.pass().await;
    assert!(
        t.setup.record(id).unwrap().deleted,
        "kept after the session expired"
    );
}
