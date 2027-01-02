use super::*;
use crate::seats::{FailedTurn, Unsent};
use foundry_proto::factory::IdentityKey;
use foundry_proto::ids::ProjectId;
use futures::future::BoxFuture;

use crate::api::council_review::{Files, Prepared};
use crate::api::session_job::{Look, Unprepared};

const QUICK: Duration = Duration::from_millis(5);

#[derive(Clone, Default)]
struct Script {
    one: Option<String>,
    two: Option<String>,
    gone: bool,
    writes: Option<PathBuf>,
}

#[derive(Default)]
struct Seen {
    copies: Vec<String>,
    started: Vec<(CouncilStart, Message)>,
    sent: Vec<(SessionId, Message)>,
    ended: Vec<SessionId>,
    asked: Vec<(Provider, Option<IdentityKey>)>,
}

#[derive(Clone, Default)]
struct Fake {
    scripts: Vec<Script>,
    unready: Option<Provider>,
    full: bool,
    copies: Option<Arc<Workspaces>>,
    seen: Arc<Mutex<Seen>>,
}

fn copied(copy: &Path) -> String {
    let head = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(copy)
        .output()
        .unwrap();
    String::from_utf8(head.stdout).unwrap().trim().to_owned()
}

fn session(at: usize) -> SessionId {
    SessionId(uuid::Uuid::from_u128(at as u128 + 1))
}

impl Fake {
    fn script(&self, session: SessionId) -> Script {
        self.scripts[session.0.as_u128() as usize - 1].clone()
    }

    fn of(answers: &[(&str, &str)]) -> Self {
        Self {
            scripts: answers
                .iter()
                .map(|(one, two)| Script {
                    one: Some((*one).to_owned()),
                    two: Some((*two).to_owned()),
                    ..Script::default()
                })
                .collect(),
            ..Self::default()
        }
    }
}

impl CouncilHost for Fake {
    fn prepare(
        &self,
        _workspace: WorkspaceId,
        _files: Files,
    ) -> BoxFuture<'static, Result<(PathBuf, Prepared), Unprepared>> {
        unreachable!("a question copies no patch")
    }

    fn start(
        &self,
        workspace: WorkspaceId,
        start: CouncilStart,
        first: Message,
    ) -> BoxFuture<'static, Result<SessionId, Refused>> {
        let fake = self.clone();
        Box::pin(async move {
            if let Some(copies) = &fake.copies {
                let copy = copies.worktree(workspace).await.unwrap();
                lock(&fake.seen).copies.push(copied(&copy));
            }
            if fake.full {
                return Err(Refused::Account("The account is at its limit.".to_owned()));
            }
            let mut seen = lock(&fake.seen);
            seen.started.push((start, first));
            Ok(session(seen.started.len() - 1))
        })
    }

    fn provider_ready(
        &self,
        provider: Provider,
        account: Option<IdentityKey>,
    ) -> BoxFuture<'static, Result<(), Refused>> {
        lock(&self.seen).asked.push((provider, account));
        let unready = self.unready == Some(provider);
        Box::pin(async move {
            if unready {
                return Err(Refused::Other("its command line is missing".to_owned()));
            }
            Ok(())
        })
    }

    fn look(&self, session: SessionId, turn: u64) -> BoxFuture<'static, Result<Look, FailedTurn>> {
        let script = self.script(session);
        Box::pin(async move {
            if script.gone && turn == 2 {
                return Ok(Look::Gone);
            }
            if let Some(path) = script.writes {
                std::fs::write(path, "x").unwrap();
            }
            let said = if turn == 1 { script.one } else { script.two };
            Ok(said.map_or(Look::Running, Look::Ended))
        })
    }

    fn send(&self, session: SessionId, message: Message) -> BoxFuture<'static, Result<(), Unsent>> {
        lock(&self.seen).sent.push((session, message));
        Box::pin(async { Ok(()) })
    }

    fn reads_refused(&self, _session: SessionId) -> u32 {
        0
    }

    fn end(&self, session: SessionId) -> BoxFuture<'static, ()> {
        lock(&self.seen).ended.push(session);
        Box::pin(async {})
    }
}

fn tree() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["commit", "-q", "--allow-empty", "-m", "base"][..],
    ] {
        let done = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t.invalid"])
            .args(args)
            .current_dir(dir.path())
            .status()
            .unwrap();
        assert!(done.success());
    }
    dir
}

fn member(at: usize, provider: Provider) -> QuestionMember {
    QuestionMember {
        name: format!("Member {at:02}"),
        provider,
        model: format!("model-{at}"),
        effort: "high".to_owned(),
        account: None,
    }
}

fn asked(members: Vec<QuestionMember>) -> QuestionStart {
    QuestionStart {
        key: "m-1-0".to_owned(),
        project: ProjectId(uuid::Uuid::from_u128(5)),
        members,
        choices: 2,
        brief: "Keep the amounts?\n1. Yes\n2. No".to_owned(),
        commit: None,
    }
}

async fn run(
    fake: &Fake,
    tree: &Path,
    members: Vec<QuestionMember>,
    limit: Duration,
) -> QuestionRead {
    Asking {
        workspace: WorkspaceId(uuid::Uuid::from_u128(7)),
        start: asked(members),
        host: Arc::new(fake.clone()),
        look_every: QUICK,
        turn_limit: limit,
        cap: Duration::from_secs(20),
    }
    .run(tree, &Arc::new(AtomicBool::new(false)))
    .await
}

const ONE: &str = "I read it.\nCHOICE: 1\nWHY: the seed stays true";
const TWO: &str = "CHOICE: 2\nWHY: it costs less";
const LONG: Duration = Duration::from_secs(10);

fn claude(count: usize) -> Vec<QuestionMember> {
    (1..=count).map(|at| member(at, Provider::Claude)).collect()
}

fn choices(votes: &[CouncilVote]) -> Vec<Option<u32>> {
    votes.iter().map(|vote| vote.choice).collect()
}

#[tokio::test]
async fn members_that_agree_at_once_still_take_the_second_turn_and_have_no_lens() {
    let tree = tree();
    let fake = Fake::of(&[(ONE, ONE), (ONE, ONE), (ONE, ONE)]);
    let read = run(&fake, tree.path(), claude(3), LONG).await;
    let QuestionRead::Answered { votes } = read else {
        panic!("{read:?}");
    };
    assert_eq!(question::decided(&votes), Some(1));
    assert_eq!(votes[1].member, "Member 02");
    assert_eq!(votes[1].model, "model-2");
    assert_eq!(votes[1].why, "the seed stays true");
    let seen = lock(&fake.seen);
    assert_eq!(seen.started.len(), 3);
    assert!(
        seen.started
            .iter()
            .all(|(start, _)| start.lens.is_none() && start.added.is_none())
    );
    assert_eq!(seen.sent.len(), 3);
    assert_eq!(seen.ended.len(), 3);
}

#[tokio::test]
async fn the_second_turn_shows_each_member_the_others_answers_and_its_last_choice_counts() {
    let tree = tree();
    let fake = Fake::of(&[(ONE, TWO), (TWO, TWO)]);
    let read = run(&fake, tree.path(), claude(2), LONG).await;
    let QuestionRead::Answered { votes } = read else {
        panic!("{read:?}");
    };
    assert_eq!(choices(&votes), [Some(2), Some(2)]);
    let seen = lock(&fake.seen);
    let body = format!("{:?}", seen.sent[0].1);
    assert!(body.contains("it costs less"), "{body}");
    assert!(!body.contains("the seed stays true"), "{body}");
}

#[tokio::test]
async fn a_member_gone_in_the_second_turn_leaves_every_last_choice_with_the_reason() {
    let tree = tree();
    let mut fake = Fake::of(&[(ONE, TWO), (TWO, TWO)]);
    fake.scripts[1].gone = true;
    let read = run(&fake, tree.path(), claude(2), LONG).await;
    let QuestionRead::CouldNotRun { reason, votes } = read else {
        panic!("{read:?}");
    };
    assert_eq!(reason, "member 2 ended before its turn 2 answer");
    assert_eq!(choices(&votes), [Some(2), Some(2)]);
    assert_eq!(lock(&fake.seen).ended.len(), 2);
}

#[tokio::test]
async fn an_answer_with_no_choice_is_a_council_that_could_not_run() {
    let tree = tree();
    let fake = Fake::of(&[(ONE, ONE), ("I agree.", ONE)]);
    let read = run(&fake, tree.path(), claude(2), LONG).await;
    let QuestionRead::CouldNotRun { reason, votes } = read else {
        panic!("{read:?}");
    };
    assert_eq!(
        reason,
        "Member 02 ended turn 1 without a choice and a reason."
    );
    assert_eq!(choices(&votes), [Some(1)]);
    assert!(lock(&fake.seen).sent.is_empty());
}

#[tokio::test]
async fn a_member_that_writes_to_its_worktree_ends_the_council() {
    let tree = tree();
    let mut fake = Fake::of(&[(ONE, ONE), (ONE, ONE)]);
    fake.scripts[0].writes = Some(tree.path().join("new.txt"));
    let read = run(&fake, tree.path(), claude(2), LONG).await;
    assert!(matches!(read, QuestionRead::CouldNotRun { .. }), "{read:?}");
    assert!(lock(&fake.seen).sent.is_empty());
}

#[tokio::test]
async fn a_turn_that_passes_its_time_ends_the_council() {
    let tree = tree();
    let mut fake = Fake::of(&[(ONE, ONE), (ONE, ONE)]);
    fake.scripts[1].one = None;
    let read = run(&fake, tree.path(), claude(2), Duration::from_millis(50)).await;
    let QuestionRead::CouldNotRun { reason, votes } = read else {
        panic!("{read:?}");
    };
    assert_eq!(reason, "turn 1 did not end in its time");
    assert_eq!(choices(&votes), [Some(1)]);
}

#[tokio::test]
async fn an_account_at_its_limit_waits_and_ends_what_started() {
    let tree = tree();
    let mut fake = Fake::of(&[(ONE, ONE), (ONE, ONE)]);
    fake.full = true;
    let read = run(&fake, tree.path(), claude(2), LONG).await;
    assert_eq!(
        read,
        QuestionRead::Waits {
            reason: "The account is at its limit.".to_owned()
        }
    );
}

#[tokio::test]
async fn a_member_whose_agent_is_not_ready_starts_no_session() {
    let tree = tree();
    let mut fake = Fake::of(&[(ONE, ONE), (ONE, ONE)]);
    fake.unready = Some(Provider::Codex);
    let members = vec![member(1, Provider::Claude), member(2, Provider::Codex)];
    let read = run(&fake, tree.path(), members, LONG).await;
    assert!(matches!(read, QuestionRead::CouldNotRun { .. }), "{read:?}");
    assert!(lock(&fake.seen).started.is_empty());
}

#[tokio::test]
async fn votes_stay_in_the_members_order_when_codex_starts_last() {
    let tree = tree();
    let fake = Fake::of(&[(ONE, ONE), (TWO, TWO)]);
    let members = vec![member(1, Provider::Codex), member(2, Provider::Claude)];
    let read = run(&fake, tree.path(), members, LONG).await;
    let QuestionRead::Answered { votes } = read else {
        panic!("{read:?}");
    };
    assert_eq!(votes[0].member, "Member 01");
    assert_eq!(choices(&votes), [Some(2), Some(1)]);
    assert_eq!(lock(&fake.seen).started[0].0.label, "Member 02");
}

#[tokio::test]
async fn a_question_starts_once_reads_by_its_key_and_stops() {
    let jobs = Jobs::default();
    assert_eq!(jobs.read("k"), QuestionRead::Unknown);
    let count = Arc::new(Mutex::new(0));
    for _ in 0..2 {
        let counted = count.clone();
        jobs.begin("k", |stopped| async move {
            *lock(&counted) += 1;
            stop_of(&stopped, QUICK).await;
            could(STOPPED.to_owned(), Vec::new())
        });
    }
    tokio::time::sleep(QUICK * 4).await;
    assert_eq!(jobs.read("k"), QuestionRead::Running);
    assert_eq!(*lock(&count), 1);
    jobs.stop("k");
    tokio::time::sleep(QUICK * 10).await;
    assert_eq!(jobs.read("k"), could(STOPPED.to_owned(), Vec::new()));
}

#[tokio::test]
async fn a_question_that_waited_can_start_again() {
    let jobs = Jobs::default();
    let waits = QuestionRead::Waits {
        reason: "full".to_owned(),
    };
    let first = waits.clone();
    jobs.begin("k", |_| async move { first });
    tokio::time::sleep(QUICK * 4).await;
    assert_eq!(jobs.read("k"), waits);
    jobs.begin("k", |_| async { could("x".to_owned(), Vec::new()) });
    tokio::time::sleep(QUICK * 4).await;
    assert_eq!(jobs.read("k"), could("x".to_owned(), Vec::new()));
}

#[tokio::test]
async fn a_council_that_breaks_off_says_so() {
    let jobs = Jobs::default();
    jobs.begin("k", |_| async { panic!("a test's panic") });
    tokio::time::sleep(QUICK * 4).await;
    assert_eq!(jobs.read("k"), could(BROKE_OFF.to_owned(), Vec::new()));
}

#[tokio::test]
async fn a_question_stopped_before_it_answered_starts_again_and_its_late_result_is_dropped() {
    let jobs = Jobs::default();
    let late = could("late".to_owned(), Vec::new());
    let told = late.clone();
    jobs.begin("k", |stopped| async move {
        while !stopped.load(Ordering::Relaxed) {
            tokio::time::sleep(QUICK / 4).await;
        }
        tokio::time::sleep(QUICK * 4).await;
        told
    });
    jobs.stop("k");
    assert_eq!(
        jobs.begin("k", |_| std::future::pending()),
        QuestionRead::Running
    );
    tokio::time::sleep(QUICK * 12).await;
    assert_eq!(jobs.read("k"), QuestionRead::Running);
}

#[tokio::test]
async fn a_question_stopped_after_its_answer_keeps_it() {
    let jobs = Jobs::default();
    let answered = QuestionRead::Answered { votes: Vec::new() };
    let first = answered.clone();
    jobs.begin("k", |_| async move { first });
    tokio::time::sleep(QUICK * 4).await;
    jobs.stop("k");
    assert_eq!(jobs.begin("k", |_| std::future::pending()), answered);
}

#[tokio::test]
async fn a_question_that_ended_by_its_stop_can_start_again() {
    let jobs = Jobs::default();
    jobs.begin("k", |_| async { could(STOPPED.to_owned(), Vec::new()) });
    tokio::time::sleep(QUICK * 4).await;
    jobs.stop("k");
    assert_eq!(
        jobs.begin("k", |_| std::future::pending()),
        QuestionRead::Running
    );
}

#[cfg(not(macos_check))]
mod a_restart {
    use super::*;
    use crate::api::council_review::review_base_fetch::Gate;

    async fn interrupted() -> (Gate, PathBuf) {
        let gate = Gate::new().await;
        let kept = gate.workspaces.data_dir().join(KEPT);
        keep(&kept, gate.workspace).await.unwrap();
        let mark = kept.join(gate.workspace.0.to_string());
        assert!(mark.exists());
        (gate, mark)
    }

    #[tokio::test]
    async fn clears_the_worktree_and_the_mark_an_interrupted_question_left() {
        let (gate, mark) = interrupted().await;
        let _questions = Questions::new(gate.workspaces.clone(), Arc::new(Fake::default()));
        for _ in 0..1000 {
            if !mark.exists() {
                break;
            }
            tokio::time::sleep(QUICK).await;
        }
        assert!(!mark.exists());
        assert!(!gate.worktree.exists());
    }

    #[tokio::test]
    async fn keeps_the_mark_of_a_worktree_it_could_not_clear() {
        let (gate, mark) = interrupted().await;
        let data = gate.workspaces.data_dir().to_owned();
        let terminals = Arc::new(crate::terminals::Terminals::new(
            gate.me,
            gate.store.clone(),
            &data,
            data.join("no-holder"),
        ));
        let broken = Workspaces::new(gate.me, gate.store.clone(), &data, terminals)
            .with_git(&data.join("no-git"));
        let questions = Questions {
            kept: data.join(KEPT),
            workspaces: Arc::new(broken),
            host: Arc::new(Fake::default()),
            jobs: Jobs::default(),
        };
        questions.put_away(gate.workspace).await;
        assert!(mark.exists());
        assert!(gate.worktree.exists());
    }
}

#[cfg(not(macos_check))]
mod a_rulings_commit {
    use super::*;
    use crate::api::council_review::review_base_fetch::{Gate, MISSING, git};

    fn proposed(gate: &Gate, path: &str) -> String {
        let src = gate.dir.path().join("src");
        git(&src, &["checkout", "-q", "-B", "proposed", "origin/main"]);
        let file = src.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "Answer 1.\n").unwrap();
        git(&src, &["add", path]);
        git(&src, &["commit", "-q", "-m", "proposed"]);
        git(&src, &["push", "-q", "-f", "origin", "proposed"]);
        git(&src, &["rev-parse", "HEAD"])
    }

    async fn asks(
        gate: &Gate,
        commit: &str,
        members: Vec<QuestionMember>,
    ) -> (QuestionRead, Vec<String>) {
        let fake = Fake {
            full: true,
            copies: Some(gate.workspaces.clone()),
            ..Fake::default()
        };
        let questions = Questions {
            kept: gate.workspaces.data_dir().join(KEPT),
            workspaces: gate.workspaces.clone(),
            host: Arc::new(fake.clone()),
            jobs: Jobs::default(),
        };
        let start = QuestionStart {
            project: gate.project,
            commit: Some(commit.to_owned()),
            ..asked(members)
        };
        let read = questions.run(start, Arc::new(AtomicBool::new(false))).await;
        let copies = lock(&fake.seen).copies.clone();
        (read, copies)
    }

    fn with_antigravity() -> Vec<QuestionMember> {
        vec![
            member(1, Provider::Claude),
            member(2, Provider::Claude),
            member(3, Provider::Antigravity),
        ]
    }

    #[tokio::test]
    async fn is_what_the_members_read_and_not_the_default_branch() {
        let gate = Gate::new().await;
        let commit = proposed(&gate, "b.rs");
        for members in [claude(3), with_antigravity()] {
            let (read, copies) = asks(&gate, &commit, members).await;
            assert!(matches!(read, QuestionRead::Waits { .. }), "{read:?}");
            assert!(!copies.is_empty());
            assert!(copies.iter().all(|copy| *copy == commit), "{copies:?}");
        }
    }

    #[tokio::test]
    async fn that_cannot_be_checked_out_is_a_council_that_could_not_run() {
        let gate = Gate::new().await;
        let (read, copies) = asks(&gate, MISSING, claude(3)).await;
        let QuestionRead::CouldNotRun { reason, votes } = read else {
            panic!("{read:?}");
        };
        assert!(
            reason.starts_with("The council's copy of the project could not be made: "),
            "{reason}"
        );
        assert!(votes.is_empty());
        assert!(copies.is_empty());
    }

    #[tokio::test]
    async fn that_changes_what_instructs_antigravity_starts_no_antigravity_council() {
        let gate = Gate::new().await;
        for path in ["AGENTS.md", ".agents/rules/style.md"] {
            let commit = proposed(&gate, path);
            let (read, copies) = asks(&gate, &commit, with_antigravity()).await;
            assert_eq!(
                read,
                could(
                    format!(
                        "The pull request changes {path}, which Antigravity would follow as an instruction, so an Antigravity member cannot vote on this finding."
                    ),
                    Vec::new()
                )
            );
            assert!(copies.is_empty());
            let (read, copies) = asks(&gate, &commit, claude(3)).await;
            assert!(matches!(read, QuestionRead::Waits { .. }), "{read:?}");
            assert!(!copies.is_empty());
        }
    }
}
