use std::cell::Cell;
use std::time::Duration;

use foundry_proto::factory::{MachineHeld, RunEvent};
use foundry_proto::ids::{MachineId, TerminalId, WorkspaceId};
use foundry_proto::record::{Record, Terminal};
use foundry_proto::settings::{Limits, Machine};
use foundry_proto::state::{SessionState, TerminalState};
use serde_json::{Value, json};

use super::super::pending_send;
use super::super::progress::{UNREACHABLE_FOR, read_progress};
use super::super::testing::*;
use super::*;
use crate::factory::github::fake::Op;
use crate::factory::github::read::{
    Activity, Comment, Feedback as Item, FeedbackKind as ItemKind, InlineComment as ItemInline,
};
use crate::factory::github::{FakeIssue, MergeState, Mergeable, PullRequest};
use crate::factory::ledger::events::{Cause, CauseStep, Event, ResumedFrom};
use crate::factory::lifecycle::State;
use crate::factory::messages::{self, LAUNCH_FAILED};
use crate::factory::runs::Calls;
use crate::factory::runs::resume::BRANCH_REFUSED;
use crate::factory::worker::{
    Call, CreateWorkspace, FleetView, FleetViewBuilder, HostCall, StoreView, Target, WorkerError,
};
use crate::sessions::factory::BODY_PATH;
use crate::workspaces::{Checkout, FactoryTag, Setup};
use foundry_proto::hex::Hex;
use foundry_proto::units::Bytes;

const SESSION: &str = "00000000-0000-0000-0000-0000000005e5";
const OLD: &str = "00000000-0000-0000-0000-000000000a11";
const BRANCH: &str = "feat/pr-12";
const URL12: &str = "https://github.com/rawphp/softfac/pull/12";
const HEAD: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";
const TEN_MINUTES: Duration = Duration::from_secs(600);
const ONE_MINUTE: Duration = Duration::from_secs(60);

fn m1() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x2))
}

fn old() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0xa11))
}

fn fresh() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0xb22))
}

fn round_session() -> SessionId {
    SessionId(uuid::Uuid::from_u128(0x5e9))
}

fn setup_terminal() -> TerminalId {
    TerminalId(uuid::Uuid::from_u128(0x7e1))
}

fn fleet_with(sessions: u32) -> FleetViewBuilder {
    StoreView::builder()
        .online(m1())
        .sample(sample(m1(), sessions))
        .held(
            m1(),
            MachineHeld {
                logins: vec![LOGIN.into()],
                skill: true,
                sandbox: Some(true),
                ..Default::default()
            },
        )
}

fn fleet() -> FleetViewBuilder {
    fleet_with(0)
}

fn shared_with(max_sessions: u32) -> SharedSettings {
    SharedSettings {
        machines: vec![Machine {
            id: m1(),
            name: "mac".into(),
            address: String::new(),
            key: Hex::default(),
        }],
        limits: [(
            m1(),
            Limits {
                max_sessions,
                max_load_per_core: 1.0,
                min_free_disk: Bytes(10_000_000_000),
            },
        )]
        .into(),
        ..SharedSettings::default()
    }
}

fn shared() -> SharedSettings {
    shared_with(4)
}

fn terminal_record(state: TerminalState, exit_code: Option<i32>) -> Record<Terminal> {
    Record {
        owner: m1(),
        version: 1,
        deleted: false,
        body: Terminal {
            id: setup_terminal(),
            workspace: fresh(),
            state,
            exit_code,
        },
    }
}

fn round_view() -> StoreView {
    round_view_in(fresh(), "fac/8-1-f1")
}

fn round_view_in(id: WorkspaceId, name: &str) -> StoreView {
    fleet()
        .workspace(workspace_record(m1(), id, name).with(|w| {
            w.branch = BRANCH.into();
            w.setup = Some(setup_terminal());
        }))
        .terminal(terminal_record(TerminalState::Exited, Some(0)))
        .build()
}

fn pr_open_after(rig: &Rig, run: &RunId, early: &[&str]) {
    pr_open_on(rig, run, early, "main");
}

fn pr_open_on(rig: &Rig, run: &RunId, early: &[&str], base: &str) {
    pr_open_at(rig, run, early, base, &Target::Machine(m1()));
}

fn pr_open_at(rig: &Rig, run: &RunId, early: &[&str], base: &str, claimed: &Target) {
    started_at(rig, run, base, claimed);
    for step in early {
        rig.step(run, step);
    }
    rig.write(
        run,
        Event::PrOpened {
            pr: 12,
            url: URL12.into(),
        },
    );
    passed_gate(rig, run);
    rig.moved(run, State::Building, State::PrOpen);
    if run.issue() != ISSUE {
        rig.fake.put_issue(
            REPO,
            run.issue(),
            FakeIssue {
                history: approval_history(LABELED_AT, "tom", &[]),
                ..FakeIssue::default()
            },
        );
    }
    rig.fake.set_labels(REPO, run.issue(), &["factory:pr-open"]);
    rig.fake.set_assignees(REPO, run.issue(), &[LOGIN]);
    rig.fake.set_pull(REPO, pull("OPEN", false, BRANCH, base));
}

fn pull(state: &str, draft: bool, head: &str, base: &str) -> PullRequest {
    PullRequest {
        number: 12,
        is_draft: draft,
        open: state == "OPEN",
        merged: state == "MERGED",
        head_ref: head.into(),
        cross_repository: false,
        base_ref: base.into(),
        head_sha: SHA.into(),
        mergeable: Mergeable::Mergeable,
        merge_state: MergeState::Clean,
        created_at: LABELED_AT.into(),
    }
}

fn started(rig: &Rig, run: &RunId, base: &str) {
    started_at(rig, run, base, &Target::Machine(m1()));
}

fn started_at(rig: &Rig, run: &RunId, base: &str, claimed: &Target) {
    rig.step(run, &format!("approved {LABELED_AT}"));
    rig.write(
        run,
        Event::Claimed {
            machine: claimed.to_string(),
            github_user: LOGIN.into(),
        },
    );
    rig.moved(run, State::Ready, State::Triage);
    rig.step(run, "launch-model opus");
    rig.step(run, "workspace-requested fac/8-1");
    rig.step(run, &format!("workspace-created {OLD}"));
    rig.step(run, "approval-rechecked");
    rig.write(
        run,
        Event::SessionLaunched {
            thread_id: SESSION.into(),
            worktree: Some(OLD.into()),
            branch: Some("fac/8-1".into()),
            model_instance: None,
            model: Some("opus".into()),
            model_options: None,
            resumed_from: None::<ResumedFrom>,
            base: Some(base.into()),
            title: Some("Make it faster".into()),
        },
    );
    rig.moved(run, State::Triage, State::Building);
}

fn passed_gate(rig: &Rig, run: &RunId) {
    rig.write(
        run,
        Event::GateCommand {
            attempt: 1,
            command: "cargo test".into(),
            exit_code: 0,
            duration_ms: 1000,
        },
    );
    rig.write(
        run,
        Event::StepChanged {
            step: format!("gate-passed {HEAD} 1"),
        },
    );
    rig.step(run, "build-session-ended");
    rig.step(run, "build-archiving");
    rig.step(run, "build-archived");
    rig.step(run, "gate-results-posted");
}

struct World {
    rig: Rig,
    run: RunId,
    mark: Cell<usize>,
}

fn slots(runs_free: u32) -> Slots {
    Slots {
        runs_free,
        gates_free: 2,
    }
}

impl World {
    fn new() -> Self {
        Self::after(&[])
    }

    fn after(early: &[&str]) -> Self {
        Self::after_at(early, &Target::Machine(m1()))
    }

    fn after_at(early: &[&str], claimed: &Target) -> Self {
        let mut rig = Rig::on_fake();
        rig.view = fleet().build();
        let run = run_id(1);
        pr_open_at(&rig, &run, early, "main", claimed);
        Self::of(rig, run)
    }

    fn of(rig: Rig, run: RunId) -> Self {
        Self {
            rig,
            run,
            mark: Cell::new(0),
        }
    }

    fn reads(&self) -> Vec<String> {
        self.rig.fake.feedback_reads()[self.mark.get()..]
            .iter()
            .map(|(op, line)| match op {
                Op::PrFeedback => format!("feedback {line}"),
                Op::ActivitySince => format!("activity {line}"),
                other => unreachable!("{other:?} is not a feedback read"),
            })
            .collect()
    }

    fn forget_reads(&self) {
        self.mark.set(self.rig.fake.feedback_reads().len());
    }

    fn counted(&self) -> usize {
        self.rig.fake.calls().len()
    }

    fn counted_of(&self, op: Op, line: Option<&str>) -> usize {
        self.rig
            .fake
            .calls()
            .iter()
            .filter(|(made, said)| *made == op && line.is_none_or(|line| said == line))
            .count()
    }

    fn issue_views(&self) -> usize {
        self.counted_of(Op::Issue, Some(&ISSUE.to_string()))
    }

    fn pull_views(&self) -> usize {
        self.counted_of(Op::PullRequest, None)
    }

    fn approval_reads(&self) -> usize {
        self.counted_of(Op::Approval, None)
            + self.counted_of(Op::ClaimedApproval, None)
            + self.counted_of(Op::TextCheck, None)
            + self.counted_of(Op::TextEditedSince, None)
    }

    fn fail_at(&self, index: usize, lose: bool) {
        self.rig.fake.fail_at(index, lose);
    }

    fn set_feedback(&self, items: Vec<Item>) {
        self.rig.fake.set_feedback(REPO, 12, items);
    }

    fn set_activity(&self, activity: Activity) {
        self.rig.fake.set_activity(REPO, ISSUE, activity);
    }

    fn set_closed(&self, closed: bool) {
        self.rig.fake.set_closed(REPO, ISSUE, closed);
    }

    fn labels(&self) -> Vec<String> {
        self.rig.fake.labels(REPO, ISSUE)
    }

    fn assignees(&self) -> Vec<String> {
        self.rig.fake.assignees(REPO, ISSUE)
    }

    fn comments(&self) -> Vec<String> {
        self.rig.fake.comments(REPO, ISSUE)
    }

    fn reviewed() -> Self {
        let world = Self::new();
        world.set_feedback(vec![review(11, "2026-10-04T11:00:00Z")]);
        world
    }

    fn ctx(&self) -> RunContext<'_> {
        RunContext {
            calls: Calls::new(&self.rig.tracker, &self.rig.worker, self.rig.guard.as_ref()),
            view: &self.rig.view,
            ledger: &self.rig.ledger,
            project: &self.rig.project,
            config: &self.rig.config,
            settings: &self.rig.settings,
            clock: &self.rig.clock,
            snapshot: self.rig.snapshot.clone(),
            reads: self.rig.reads.clone(),
            director: self.rig.ledger.director_records(),
        }
    }

    fn try_pass(
        &self,
        slots: &mut Slots,
        reserved: &mut Reserved,
    ) -> Result<FeedbackStep, RunError> {
        advance(&self.ctx(), &self.run, &shared(), slots, reserved)
    }

    fn try_go(&self) -> Result<FeedbackStep, RunError> {
        self.try_pass(&mut slots(1), &mut Reserved::default())
    }

    fn go(&self) -> FeedbackStep {
        self.try_go().unwrap()
    }

    fn events(&self) -> Vec<RunEvent> {
        self.rig.events(&self.run)
    }

    fn count(&self) -> usize {
        self.events().len()
    }

    fn seen(&self) -> super::super::progress::Seen {
        read_progress(&self.events())
    }

    fn steps(&self) -> Vec<String> {
        self.rig.steps(&self.run)
    }

    fn steps_of(&self, prefix: &str) -> Vec<String> {
        self.steps()
            .into_iter()
            .filter(|step| step.starts_with(prefix))
            .collect()
    }

    fn decisions(&self) -> Vec<Value> {
        self.events()
            .into_iter()
            .filter(|event| event.event == "feedback_relaunching")
            .map(|event| event.data)
            .collect()
    }

    fn launches(&self) -> Vec<Value> {
        self.events()
            .into_iter()
            .filter(|event| event.event == "session_launched")
            .map(|event| event.data)
            .collect()
    }

    fn calls(&self, wanted: impl Fn(&Call) -> bool) -> Vec<Call> {
        self.rig
            .worker
            .calls()
            .into_iter()
            .filter(|call| wanted(call))
            .collect()
    }

    fn creates(&self) -> Vec<Call> {
        self.calls(|call| matches!(call, Call::Create { .. }))
    }

    fn starts(&self) -> Vec<Call> {
        self.calls(|call| matches!(call, Call::StartSession { .. }))
    }

    fn archives(&self) -> Vec<Call> {
        self.calls(|call| matches!(call, Call::Archive { .. }))
    }

    fn sends(&self) -> Vec<Call> {
        self.calls(|call| matches!(call, Call::Send { .. }))
    }

    fn wait(&self, by: Duration) {
        self.rig.clock.advance(by);
    }

    fn pad(&self, n: usize) {
        for _ in 0..n {
            self.rig.step(&self.run, "padding");
        }
    }

    fn writes(&self) -> Vec<String> {
        self.rig
            .fake
            .writes()
            .into_iter()
            .map(|(op, line)| format!("{op:?} {line}"))
            .collect()
    }

    fn round(&mut self) -> SessionId {
        assert!(matches!(self.go(), FeedbackStep::Decided { .. }));
        self.rig.worker.on_create(Ok(fresh()));
        assert_eq!(self.go(), FeedbackStep::Preparing(Wait::Workspace));
        self.rig.view = round_view();
        self.rig.worker.on_start_session(Ok(round_session()));
        assert_eq!(
            self.go(),
            FeedbackStep::Started {
                round: 1,
                session: round_session()
            }
        );
        round_session()
    }
}

fn item(id: &str, kind: ItemKind, created_at: &str, body: &str) -> Item {
    Item {
        id: id.into(),
        author: "tom".into(),
        kind,
        created_at: created_at.into(),
        body: body.into(),
        inline: vec![],
        inline_unread: 0,
    }
}

fn review(id: u64, created_at: &str) -> Item {
    Item {
        inline: vec![ItemInline {
            id: Some(21),
            path: "src/a.rs".into(),
            line: Some(7),
            body: "use a better name".into(),
        }],
        ..item(
            &format!("review:{id}"),
            ItemKind::Review {
                state: "CHANGES_REQUESTED".into(),
            },
            created_at,
            "Please rename it.",
        )
    }
}

fn pr_comment(id: u64, created_at: &str, body: &str) -> Item {
    item(
        &format!("pr-comment:{id}"),
        ItemKind::PrComment,
        created_at,
        body,
    )
}

fn issue_comment(id: &str, created_at: &str, body: &str) -> Comment {
    Comment {
        id: id.into(),
        author: "tom".into(),
        created_at: created_at.into(),
        body: body.into(),
    }
}

fn activity(comments: Vec<Comment>) -> Activity {
    Activity {
        comments,
        body_edit: None,
        dropped: vec![],
    }
}

fn block(items: &[Item]) -> messages::Message {
    let items: Vec<messages::Feedback> = items
        .iter()
        .map(|item| messages::Feedback {
            author: item.author.clone(),
            kind: match &item.kind {
                ItemKind::Review { state } => messages::FeedbackKind::Review {
                    state: state.clone(),
                },
                ItemKind::PrComment => messages::FeedbackKind::PrComment,
                ItemKind::IssueComment => messages::FeedbackKind::IssueComment,
                ItemKind::IssueBody => messages::FeedbackKind::IssueBody,
            },
            body: item.body.clone(),
            inline: item
                .inline
                .iter()
                .map(|inline| messages::InlineComment {
                    path: inline.path.clone(),
                    line: inline.line,
                    body: inline.body.clone(),
                    read_with: None,
                })
                .collect(),
            inline_unread: 0,
            read_with: Some(format!(
                "gh api repos/{REPO}/issues/comments/{} --jq .body",
                item.id.rsplit(':').next().unwrap()
            )),
        })
        .collect();
    messages::feedback(REPO, ISSUE.into(), LOGIN, BRANCH, URL12, &items, BODY_PATH)
}

fn second_before(ms: u64) -> String {
    let text = crate::factory::ledger::format_ts(ms - 1_000);
    format!("{}Z", &text[..19])
}

fn reads(since: &str, floor: &str) -> Vec<String> {
    vec![
        format!("feedback 12 {since} {floor} tom"),
        format!("activity {ISSUE} {since} tom"),
    ]
}

fn first_reads(world: &World) -> Vec<String> {
    let seen = world.seen();
    let since = second_before(seen.pr_open_since.expect("a pr-open run"));
    let reached = second_before(seen.pr_open_reached_ms.expect("a pr-open run"));
    vec![
        format!("feedback 12 {reached} {reached} tom"),
        format!("activity {ISSUE} {since} tom"),
    ]
}

fn reads_after(world: &World, floor: &str) -> Vec<String> {
    let seen = world.seen();
    let since = second_before(seen.pr_open_since.expect("a pr-open run"));
    let reached = second_before(seen.pr_open_reached_ms.expect("a pr-open run"));
    vec![
        format!("feedback 12 {reached} {floor} tom"),
        format!("activity {ISSUE} {since} tom"),
    ]
}

fn time_of(world: &World, prefix: &str, suffix: &str) -> u64 {
    world
        .events()
        .into_iter()
        .rev()
        .find(|event| {
            event.data["step"]
                .as_str()
                .is_some_and(|step| step.starts_with(prefix) && step.ends_with(suffix))
        })
        .expect("such a step")
        .ms
}

mod feedback_the_window {
    use super::*;

    #[test]
    fn the_window_starts_at_the_pull_request_report_that_came_before_the_gate_pass() {
        let world = World::new();
        let pass_at = world.seen().pass.expect("a pass").at_ms;
        let report_at = world
            .events()
            .into_iter()
            .find(|event| event.event == "pr_opened")
            .expect("a report")
            .ms;
        let start = report_at.min(pass_at);
        assert_eq!(world.seen().pr_open_since, Some(start));
        assert_eq!(world.go(), FeedbackStep::None);
        assert_eq!(world.reads(), first_reads(&world));
    }
}

mod feedback_the_report_window;

mod feedback_the_step {
    use super::*;

    #[test]
    fn no_feedback_leaves_the_run_untouched() {
        let world = World::new();
        let before = world.count();
        let calls_before = world.counted();
        assert_eq!(world.go(), FeedbackStep::None);
        assert_eq!(world.reads(), first_reads(&world));
        let made: Vec<Op> = world.rig.fake.calls()[calls_before..]
            .iter()
            .map(|(op, _)| *op)
            .collect();
        assert_eq!(made, [Op::PrFeedback, Op::ActivitySince]);
        assert!(world.writes().is_empty());
        assert!(world.rig.worker.calls().is_empty());
        assert_eq!(world.count(), before + 1);
        assert_eq!(world.steps_of("feedback-read").len(), 1);
        let after = world.count();
        assert_eq!(world.go(), FeedbackStep::None);
        assert_eq!(world.count(), after);
        assert_eq!(world.reads().len(), 2);
    }

    #[test]
    fn feedback_is_read_at_most_once_every_ten_minutes_per_run() {
        let world = World::new();
        assert_eq!(world.go(), FeedbackStep::None);
        assert_eq!(world.reads(), first_reads(&world));
        assert_eq!(world.steps_of("feedback-read"), ["feedback-read 1 0 clean"]);
        world.forget_reads();
        let count = world.count();
        world.wait(TEN_MINUTES - Duration::from_millis(1));
        assert_eq!(world.go(), FeedbackStep::None);
        assert!(world.reads().is_empty());
        assert_eq!(world.count(), count);
        assert!(world.rig.worker.calls().is_empty());
        world.wait(Duration::from_millis(1));
        assert_eq!(world.go(), FeedbackStep::None);
        assert_eq!(world.reads().len(), 2);
        assert_eq!(
            world.steps_of("feedback-read"),
            ["feedback-read 1 0 clean", "feedback-read 1 600000 clean"]
        );
    }

    #[test]
    fn feedback_seconds_of_0_reads_on_every_pass() {
        let mut world = World::new();
        world.rig.settings.fleet.feedback_seconds = 0;
        assert_eq!(world.go(), FeedbackStep::None);
        world.forget_reads();
        world.wait(Duration::from_secs(60));
        assert_eq!(world.go(), FeedbackStep::None);
        assert_eq!(world.reads().len(), 2);
        assert_eq!(
            world.steps_of("feedback-read"),
            ["feedback-read 1 0 clean", "feedback-read 1 60000 clean"]
        );
    }

    #[test]
    fn feedback_seconds_of_120_waits_120_seconds_between_reads() {
        let mut world = World::new();
        world.rig.settings.fleet.feedback_seconds = 120;
        assert_eq!(world.go(), FeedbackStep::None);
        world.forget_reads();
        world.wait(Duration::from_secs(119));
        assert_eq!(world.go(), FeedbackStep::None);
        assert!(world.reads().is_empty());
        assert_eq!(world.steps_of("feedback-read"), ["feedback-read 1 0 clean"]);
        world.wait(Duration::from_secs(1));
        assert_eq!(world.go(), FeedbackStep::None);
        assert_eq!(world.reads().len(), 2);
        assert_eq!(
            world.steps_of("feedback-read"),
            ["feedback-read 1 0 clean", "feedback-read 1 120000 clean"]
        );
    }

    #[test]
    fn feedback_that_arrives_between_two_reads_waits_for_the_next_one() {
        let world = World::reviewed();
        world.rig.step(&world.run, "feedback-read 1 0 clean");
        world.wait(Duration::from_secs(60));
        assert_eq!(world.go(), FeedbackStep::None);
        assert!(world.reads().is_empty());
        assert!(world.rig.worker.calls().is_empty());
        world.wait(TEN_MINUTES);
        assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
    }

    #[test]
    fn a_read_that_fails_also_waits_for_the_next_one() {
        let world = World::new();
        world.fail_at(0, false);
        assert!(world.try_go().is_err());
        assert_eq!(world.steps_of("feedback-read"), ["feedback-read 1 0"]);
        world.forget_reads();
        assert_eq!(world.go(), FeedbackStep::None);
        assert!(world.reads().is_empty());
    }

    #[test]
    fn a_missing_or_unreadable_time_of_the_last_read_or_a_clock_set_back_means_the_read_is_due() {
        for (name, step) in [
            ("missing", None),
            ("garbage", Some("feedback-read soon")),
            ("empty", Some("feedback-read ")),
            ("negative", Some("feedback-read 1 -5")),
            ("padded with zeros", Some("feedback-read 1 00001")),
            ("another generation", Some("feedback-read 2 59000")),
            ("later than now", Some("feedback-read 1 1000000000")),
        ] {
            let world = World::new();
            if let Some(step) = step {
                world.rig.step(&world.run, step);
            }
            world.wait(Duration::from_secs(60));
            assert_eq!(world.go(), FeedbackStep::None, "{name}");
            assert_eq!(world.reads(), first_reads(&world), "{name}");
            assert_eq!(
                world.steps_of("feedback-read").last().map(String::as_str),
                Some("feedback-read 1 60000 clean"),
                "{name}"
            );
        }
    }

    #[test]
    fn a_read_that_finds_nothing_is_where_the_next_read_stops_paging() {
        let world = World::new();
        world.pad(100);
        world.wait(TEN_MINUTES);
        assert_eq!(world.go(), FeedbackStep::None);
        let clean = time_of(&world, "feedback-read", " clean");
        assert!(clean > world.seen().pr_open_since.unwrap() + 90_000);
        world.forget_reads();
        world.wait(TEN_MINUTES);
        assert_eq!(world.go(), FeedbackStep::None);
        assert_eq!(
            world.reads(),
            reads_after(&world, &second_before(clean - 60_000))
        );
    }

    #[test]
    fn a_read_that_fails_does_not_move_the_last_clean_read() {
        let world = World::new();
        world.pad(100);
        world.wait(TEN_MINUTES);
        assert_eq!(world.go(), FeedbackStep::None);
        let clean = time_of(&world, "feedback-read", " clean");
        world.wait(TEN_MINUTES);
        world.fail_at(world.counted(), false);
        assert!(world.try_go().is_err());
        assert_eq!(
            world.steps_of("feedback-read").last().map(String::as_str),
            Some("feedback-read 1 1200000")
        );
        world.forget_reads();
        world.wait(TEN_MINUTES);
        assert_eq!(world.go(), FeedbackStep::None);
        assert_eq!(
            world.reads(),
            reads_after(&world, &second_before(clean - 60_000))
        );
    }

    #[test]
    fn a_read_that_finds_feedback_is_not_a_clean_read() {
        let world = World::reviewed();
        assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
        assert_eq!(world.steps_of("feedback-read"), ["feedback-read 1 0 found"]);
    }

    #[test]
    fn a_clean_read_from_before_the_run_reached_pr_open_is_ignored() {
        let world = World::after(&["feedback-read 1 0 clean"]);
        world.wait(TEN_MINUTES);
        assert_eq!(world.go(), FeedbackStep::None);
        assert_eq!(world.reads(), first_reads(&world));
    }

    #[test]
    fn a_garbled_clean_time_means_no_clean_read() {
        for (name, step) in [
            ("garbage", "feedback-read 1 0 soon"),
            ("empty", "feedback-read 1 0 "),
            ("none", "feedback-read 1 0"),
            ("more", "feedback-read 1 0 clean again"),
        ] {
            let world = World::new();
            world.pad(100);
            world.rig.step(&world.run, step);
            world.wait(TEN_MINUTES);
            assert_eq!(world.go(), FeedbackStep::None, "{name}");
            assert_eq!(world.reads(), first_reads(&world), "{name}");
        }
    }

    #[test]
    fn the_time_of_a_new_read_keeps_the_clean_time_of_the_read_before() {
        let world = World::new();
        world.pad(100);
        world.wait(TEN_MINUTES);
        assert_eq!(world.go(), FeedbackStep::None);
        let clean = time_of(&world, "feedback-read", " clean");
        world.rig.step(&world.run, "feedback-read 1 1200000");
        world.forget_reads();
        world.wait(TEN_MINUTES * 2);
        assert_eq!(world.go(), FeedbackStep::None);
        assert_eq!(
            world.reads(),
            reads_after(&world, &second_before(clean - 60_000))
        );
    }

    #[test]
    fn a_decided_relaunch_is_finished_within_the_ten_minutes_without_a_read() {
        let world = World::reviewed();
        assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
        let reads_made = world.reads();
        assert_eq!(reads_made.len(), 2);
        world.rig.worker.on_create(Ok(fresh()));
        assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
        assert_eq!(world.reads(), reads_made);
        assert_eq!(world.steps_of("feedback-read"), ["feedback-read 1 0 found"]);
        assert_eq!(world.labels(), ["factory:building"]);
    }

    #[test]
    fn after_a_feedback_relaunch_feedback_is_read_from_the_pass_the_run_came_back_to_pr_open_on() {
        let mut world = World::reviewed();
        world.round();
        world.pad(100);
        passed_gate(&world.rig, &world.run);
        world.rig.moved(&world.run, State::Building, State::PrOpen);
        world.forget_reads();
        world.set_feedback(vec![]);
        world.wait(TEN_MINUTES);
        assert_eq!(world.go(), FeedbackStep::None);
        let again = world.seen().pr_open_since.unwrap();
        assert_eq!(again, world.seen().pass.unwrap().at_ms);
        let since = second_before(again);
        assert_eq!(world.reads(), reads(&since, &since));
    }

    #[test]
    fn the_feedback_is_asked_of_the_instructors_only() {
        let mut world = World::new();
        world.rig.config.instructors = vec!["rawphp".into(), "tom".into()];
        assert_eq!(world.go(), FeedbackStep::None);
        let seen = world.seen();
        let since = second_before(seen.pr_open_since.unwrap());
        let reached = second_before(seen.pr_open_reached_ms.unwrap());
        assert_eq!(
            world.reads(),
            vec![
                format!("feedback 12 {reached} {reached} rawphp,tom"),
                format!("activity {ISSUE} {since} rawphp,tom"),
            ]
        );
    }
}

mod feedback_a_round;

mod factory_build_session {
    use super::*;
    use foundry_proto::messages::FACTORY_RUN_SINCE;

    fn round_view_speaking(protocol: u16) -> StoreView {
        fleet()
            .speaks(m1(), protocol)
            .workspace(workspace_record(m1(), fresh(), "fac/8-1-f1").with(|w| {
                w.branch = BRANCH.into();
                w.setup = Some(setup_terminal());
            }))
            .terminal(terminal_record(TerminalState::Exited, Some(0)))
            .build()
    }

    fn started_on(protocol: u16) -> World {
        let mut world = World::reviewed();
        assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
        world.rig.worker.on_create(Ok(fresh()));
        assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
        world.rig.view = round_view_speaking(protocol);
        world.rig.worker.on_start_session(Ok(round_session()));
        assert_eq!(
            world.go(),
            FeedbackStep::Started {
                round: 1,
                session: round_session()
            }
        );
        world
    }

    #[test]
    fn a_feedback_rounds_session_names_its_run_on_a_machine_that_speaks_factory_run() {
        let world = started_on(FACTORY_RUN_SINCE);
        assert_eq!(world.rig.worker.started_runs(), [Some(world.run.clone())]);
    }

    #[test]
    fn a_feedback_rounds_session_on_an_older_machine_names_no_run() {
        let world = started_on(FACTORY_RUN_SINCE - 1);
        assert_eq!(world.rig.worker.started_runs(), [None]);
    }
}

mod codex_builds;

mod whole_suite_elsewhere {
    use super::*;
    use foundry_proto::messages::SUITE_ELSEWHERE_SINCE;

    fn told_on(protocol: u16, review: bool) -> Vec<bool> {
        let mut world = World::reviewed();
        world.rig.config.review_gate = review;
        assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
        world.rig.worker.on_create(Ok(fresh()));
        assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
        world.rig.view = fleet()
            .speaks(m1(), protocol)
            .workspace(workspace_record(m1(), fresh(), "fac/8-1-f1").with(|w| {
                w.branch = BRANCH.into();
                w.setup = Some(setup_terminal());
            }))
            .terminal(terminal_record(TerminalState::Exited, Some(0)))
            .build();
        world.rig.worker.on_start_session(Ok(round_session()));
        assert!(matches!(world.go(), FeedbackStep::Started { .. }));
        world.rig.worker.started_suites_elsewhere()
    }

    #[test]
    fn a_feedback_rounds_new_session_is_told_when_review_is_on() {
        assert_eq!(told_on(SUITE_ELSEWHERE_SINCE, true), [true]);
    }

    #[test]
    fn a_feedback_rounds_new_session_is_not_told_when_review_is_off() {
        assert_eq!(told_on(SUITE_ELSEWHERE_SINCE, false), [false]);
    }

    #[test]
    fn a_feedback_rounds_new_session_on_an_older_machine_is_not_told() {
        assert_eq!(told_on(SUITE_ELSEWHERE_SINCE - 1, true), [false]);
    }
}

mod sent_back_by_the_queue {
    use super::*;

    const HEAD: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";
    const LINK: &str = "https://github.com/o/r/actions/runs/7";

    fn sent_back(world: &World, why: &str) {
        world
            .rig
            .step(&world.run, &format!("queue-sent-back {HEAD} {why}"));
        world.rig.step(&world.run, "resolve-conflicts-asked");
    }

    fn told(world: &World) -> String {
        assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
        let decisions = world.decisions();
        let last = decisions.last().unwrap();
        assert_eq!(last["items"], json!(["resolve-conflicts"]));
        last["message"].as_str().unwrap().to_owned()
    }

    #[test]
    fn the_session_is_told_the_checks_the_run_and_to_merge_the_default_branch_first() {
        let world = World::new();
        sent_back(&world, &format!("checks {LINK} rust, web tests"));
        let message = told(&world);
        let merge = message
            .find("git fetch origin main && git merge origin/main")
            .unwrap_or_else(|| panic!("no merge in {message}"));
        let fix = message
            .find("Then make them pass")
            .unwrap_or_else(|| panic!("no fix in {message}"));
        assert!(merge < fix, "{message}");
        assert!(message.contains("rust, web tests"), "{message}");
        assert!(message.contains(LINK), "{message}");
        assert!(
            !message.contains("conflicts with its base branch"),
            "{message}"
        );
    }

    #[test]
    fn a_step_with_no_link_names_the_checks_and_links_nothing() {
        let world = World::new();
        sent_back(&world, "checks rust");
        let message = told(&world);
        assert!(message.contains("failed on it: rust."), "{message}");
        assert!(!message.contains("Its run"), "{message}");
    }

    #[test]
    fn a_conflict_gets_the_words_of_a_press_on_resolve_conflicts() {
        let world = World::new();
        sent_back(&world, "conflict");
        let message = told(&world);
        assert!(
            message.contains(&messages::resolve_conflicts_text("main")),
            "{message}"
        );
    }

    #[test]
    fn a_round_that_asks_for_a_merge_says_once_what_to_do_about_a_closed_folder() {
        for why in ["conflict", "checks rust"] {
            for review_gate in [false, true] {
                let mut world = World::new();
                world.rig.config.review_gate = review_gate;
                sent_back(&world, why);
                let message = told(&world);
                assert!(message.contains("git merge origin/main"), "{message}");
                assert_eq!(
                    message
                        .matches("the sandbox keeps that folder closed to this session")
                        .count(),
                    1,
                    "{message}"
                );
                assert_eq!(message.matches("under .claude/").count(), 1, "{message}");
            }
        }
    }

    #[test]
    fn a_later_press_does_not_repeat_the_checks_an_earlier_round_was_told() {
        let world = World::new();
        world
            .rig
            .step(&world.run, &format!("queue-sent-back {HEAD} checks rust"));
        world.rig.write(
            &world.run,
            Event::FeedbackRelaunching {
                n: 1,
                branch: BRANCH.into(),
                items: vec!["resolve-conflicts".into()],
                left: vec![],
                message: "earlier".into(),
            },
        );
        world.rig.step(&world.run, "resolve-conflicts-asked");
        let events = world.rig.ledger.read(&world.run).unwrap();
        assert_eq!(why_asked(&events), None);
    }
}

mod the_round_a_review_is_carried_through {
    use super::*;

    const TIP: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn asked(world: World, why: Option<&str>) -> World {
        world.rig.fake.set_tip(REPO, "main", TIP);
        if let Some(why) = why {
            world
                .rig
                .step(&world.run, &format!("queue-sent-back {SHA} {why}"));
        }
        world.rig.step(&world.run, "resolve-conflicts-asked");
        world
    }

    fn records(world: &World) -> Vec<String> {
        world.steps_of("resolve-conflicts-from")
    }

    #[test]
    fn is_recorded_with_the_head_it_started_on_and_the_commit_it_merges_in() {
        for why in [None, Some("conflict")] {
            let world = asked(World::new(), why);
            assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
            assert_eq!(
                records(&world),
                [format!("resolve-conflicts-from 1 {SHA} {TIP}")],
                "{why:?}"
            );
        }
    }

    #[test]
    fn is_not_recorded_when_it_also_carries_feedback_or_failed_checks() {
        let feedback = asked(World::reviewed(), None);
        assert!(matches!(
            feedback.go(),
            FeedbackStep::Decided { items: 2, .. }
        ));
        let checks = asked(World::new(), Some("checks rust"));
        assert!(matches!(
            checks.go(),
            FeedbackStep::Decided { items: 1, .. }
        ));
        let plain = World::reviewed();
        plain.rig.fake.set_tip(REPO, "main", TIP);
        assert!(matches!(plain.go(), FeedbackStep::Decided { items: 1, .. }));
        for world in [feedback, checks, plain] {
            assert_eq!(records(&world), Vec::<String>::new());
        }
    }

    #[test]
    fn waits_for_the_tip_to_be_read_and_is_decided_once() {
        let world = asked(World::new(), None);
        world.rig.fake.fail(Op::BranchTip, 1);
        assert!(world.try_go().is_err());
        assert!(world.decisions().is_empty());
        world.wait(ONE_MINUTE);
        assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
        assert_eq!(world.decisions().len(), 2, "one round, decided once");
        assert_eq!(records(&world).len(), 1);
    }

    fn just_before_the_decision(world: &World) -> Option<String> {
        let events = world.events();
        let decided = events
            .iter()
            .position(|event| event.event == names::FEEDBACK_RELAUNCHING)?;
        step_text(&events[decided.checked_sub(1)?])
    }

    #[test]
    fn is_recorded_just_before_it_is_decided() {
        let world = asked(World::new(), None);
        assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
        assert_eq!(
            just_before_the_decision(&world),
            Some(format!("resolve-conflicts-from 1 {SHA} {TIP}"))
        );
    }

    #[test]
    fn is_recorded_again_when_the_decision_was_cut_off_after_its_record() {
        let world = asked(World::new(), None);
        let cut_off = format!("resolve-conflicts-from 1 {SHA} {}", "b".repeat(40));
        world.rig.step(&world.run, &cut_off);
        assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
        let decided_on = format!("resolve-conflicts-from 1 {SHA} {TIP}");
        assert_eq!(records(&world), [cut_off, decided_on.clone()]);
        assert_eq!(just_before_the_decision(&world), Some(decided_on));
    }

    #[test]
    fn is_not_recorded_when_the_pull_request_is_on_another_branch_than_the_runs() {
        for (on, recorded) in [("main", true), ("release-7", false)] {
            let mut world = asked(World::new(), None);
            world.rig.config.base = "release-7".into();
            world.rig.fake.set_tip(REPO, on, TIP);
            world
                .rig
                .fake
                .set_pull(REPO, pull("OPEN", false, BRANCH, on));
            assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
            assert_eq!(!records(&world).is_empty(), recorded, "{on}");
        }
    }

    #[test]
    fn starts_without_the_record_when_the_base_branch_has_no_tip() {
        let world = World::new();
        world.rig.step(&world.run, "resolve-conflicts-asked");
        assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
        assert_eq!(records(&world), Vec::<String>::new());
    }
}

mod base_merge {
    use super::*;
    use crate::workspaces::BaseMerge;

    const CLOSED: &str = ".agents/skills/release/SKILL.md";

    fn decided_on(base: &str) -> World {
        let mut world = World::new();
        world
            .rig
            .fake
            .set_pull(REPO, pull("OPEN", false, BRANCH, base));
        assert_eq!(
            ask_to_resolve_conflicts(
                &world.rig.ledger,
                world.rig.guard.as_ref(),
                &world.run,
                CauseStep::Operator,
            )
            .unwrap(),
            ConflictsAsk::Recorded
        );
        assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
        world.rig.worker.on_create(Ok(fresh()));
        assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
        assert_eq!(world.rig.worker.base_merges(), vec![]);
        world.rig.view = round_view();
        world
    }

    #[test]
    fn a_round_asked_to_merge_the_base_starts_after_the_merge_in_its_worktree() {
        let world = decided_on("release-7");
        world.rig.worker.on_merge_base(Ok(BaseMerge::InProgress {
            paths: vec!["src/lib.rs".into()],
        }));
        world.rig.worker.on_start_session(Ok(round_session()));
        assert_eq!(
            world.go(),
            FeedbackStep::Started {
                round: 1,
                session: round_session()
            }
        );
        let merges = world.rig.worker.base_merges();
        assert_eq!(merges.len(), 1, "{merges:?}");
        assert_eq!((merges[0].1, merges[0].2.as_str()), (fresh(), "release-7"));
        let started = world
            .rig
            .worker
            .calls()
            .iter()
            .position(|call| matches!(call, Call::StartSession { .. }))
            .unwrap();
        assert!(merges[0].0 <= started, "{merges:?} {started}");
        let Call::StartSession { first, .. } = world.starts().remove(0) else {
            unreachable!()
        };
        let first = first.body.unwrap();
        assert!(
            first.contains("The factory has already started merging origin/release-7"),
            "{first}"
        );
        assert!(first.ends_with("\n  src/lib.rs"), "{first}");
    }

    #[test]
    fn a_round_whose_merge_conflicts_in_a_closed_folder_is_stuck_naming_the_file() {
        let world = decided_on("release-7");
        world.rig.worker.on_merge_base(Ok(BaseMerge::Closed {
            paths: vec![CLOSED.into()],
        }));
        let FeedbackStep::Stuck { reason } = world.go() else {
            panic!("the round is stuck")
        };
        assert!(reason.contains(CLOSED), "{reason}");
        assert!(reason.contains("release-7"), "{reason}");
        assert_eq!(world.starts().len(), 0);
    }

    #[test]
    fn a_round_asked_again_after_a_closed_file_stopped_the_merge_ends_stuck() {
        let mut world = decided_on("release-7");
        world.rig.worker.on_start_session(Ok(round_session()));
        assert!(matches!(world.go(), FeedbackStep::Started { .. }));
        world.rig.view = session_view(SessionState::Idle, None);
        world.rig.worker.on_merge_base(Ok(BaseMerge::Closed {
            paths: vec![CLOSED.into()],
        }));
        let step = world.go();
        let FeedbackStep::Stuck { reason } = step else {
            panic!("{step:?}")
        };
        assert!(reason.contains(CLOSED), "{reason}");
        assert_eq!(world.sends(), vec![]);
        assert!(world.rig.finished(&world.run));
    }

    #[test]
    fn a_round_that_answers_a_review_merges_nothing() {
        let mut world = World::reviewed();
        world.round();
        assert_eq!(world.rig.worker.base_merges(), vec![]);
    }
}

mod resolve_conflicts;

mod feedback_turn_mode {
    use super::*;
    use foundry_proto::factory::TurnMode;

    fn round_mode(relay: bool) -> TurnMode {
        let world = World::reviewed();
        if relay {
            world.rig.step(&world.run, "turn-mode relay");
        }
        assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
        world.rig.worker.on_create(Ok(fresh()));
        assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
        let Call::Create { request, .. } = world.creates().remove(0) else {
            unreachable!()
        };
        request.turn_mode
    }

    #[test]
    fn a_feedback_round_of_a_relay_run_asks_for_its_workspace_on_the_relay() {
        assert_eq!(round_mode(true), TurnMode::Relay);
    }

    #[test]
    fn a_feedback_round_of_a_headless_run_stays_headless() {
        assert_eq!(round_mode(false), TurnMode::Headless);
    }
}

mod feedback_one_carry_on {
    use super::*;

    fn cause_of(world: &World, wanted: impl Fn(&RunEvent) -> bool) -> Value {
        world
            .events()
            .into_iter()
            .rfind(|event| wanted(event))
            .and_then(|event| event.cause)
            .unwrap()
    }

    #[test]
    fn a_feedback_round_is_launched_under_the_forward_step_as_resumed_from_branch() {
        let mut world = World::reviewed();
        world.round();
        let cause = cause_of(&world, |event| event.event == "session_launched");
        assert_eq!(cause["step"], "forward");
        assert_eq!(cause["reason"], "resumed-from-branch");
    }

    #[test]
    fn a_feedback_round_sent_its_first_message_again_is_caused_feedback_resend() {
        let mut world = World::reviewed();
        world.round();
        world.rig.view = session_view(SessionState::Idle, None);
        world.rig.worker.on_send(Ok(0));
        assert_eq!(
            world.go(),
            FeedbackStep::Resent {
                session: round_session()
            }
        );
        let cause = cause_of(&world, |event| {
            event.event == "step_changed" && event.data["step"] == "feedback-resending 1 0"
        });
        assert_eq!(cause["step"], "forward");
        assert_eq!(cause["reason"], "feedback-resend");
    }

    fn ready_to_launch_with_no_approval() -> World {
        let mut world = World::reviewed();
        assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
        world.rig.worker.on_create(Ok(fresh()));
        assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
        let written = world.events();
        let Rig { _dir, ledger, .. } = Rig::on_fake();
        world.rig.ledger = ledger;
        world.rig._dir = _dir;
        for event in written {
            if event.event == "step_changed"
                && event.data["step"]
                    .as_str()
                    .is_some_and(|step| step.starts_with("approved "))
            {
                continue;
            }
            let replayed: Event = serde_json::from_value(serde_json::json!({
                "event": event.event,
                "data": event.data,
            }))
            .unwrap();
            world.rig.write(&world.run, replayed);
        }
        world.rig.view = round_view();
        world
    }

    #[test]
    fn a_feedback_round_reaching_its_launch_with_no_recorded_approval_is_stuck_unconfirmed() {
        let world = ready_to_launch_with_no_approval();
        world.rig.worker.on_start_session(Ok(round_session()));
        assert_eq!(
            world.go(),
            FeedbackStep::Stuck {
                reason: messages::CANNOT_CONFIRM.into()
            }
        );
        assert!(world.starts().is_empty());
        assert!(world.sends().is_empty());
    }
}

mod feedback_stopping_a_round;

fn session_view(state: SessionState, turn: Option<(u64, u64)>) -> StoreView {
    let mut builder = fleet()
        .workspace(workspace_record(m1(), fresh(), "fac/8-1-f1").with(|w| {
            w.branch = BRANCH.into();
            w.setup = Some(setup_terminal());
        }))
        .terminal(terminal_record(TerminalState::Exited, Some(0)))
        .session(session_record(m1(), round_session(), fresh(), state));
    if let Some((turn, prompts)) = turn {
        builder = builder.turn(foundry_proto::factory::SessionTurn {
            session: round_session(),
            workspace: fresh(),
            project: project_id(),
            turn,
            prompts,
            question: false,
        });
    }
    builder.build()
}

fn drive(world: &mut World) -> Vec<Result<FeedbackStep, String>> {
    let mut steps = Vec::new();
    for _ in 0..14 {
        let shown = !world
            .rig
            .view
            .workspaces_named(project_id(), "fac/8-1-f1")
            .is_empty();
        if !world.creates().is_empty() && !shown {
            world.rig.view = round_view();
        }
        let step = world.try_go().map_err(|error| error.to_string());
        steps.push(step);
        if world.launches().len() == 2 {
            break;
        }
        world.wait(TEN_MINUTES);
    }
    steps
}

fn healthy() -> World {
    let world = World::reviewed();
    for _ in 0..8 {
        world.rig.worker.on_create(Ok(fresh()));
        world.rig.worker.on_start_session(Ok(round_session()));
    }
    world
}

mod feedback_carrying_a_round_on;

mod feedback_the_budgets_start_again {
    use super::*;

    #[test]
    fn the_stint_the_time_limit_measures_starts_at_the_move_to_building() {
        let mut world = World::reviewed();
        world.round();
        let moved = world
            .events()
            .into_iter()
            .rev()
            .find(|event| event.event == "state_changed")
            .unwrap()
            .ms;
        let seen = world.seen();
        assert!(seen.worked_ms < 60_000, "{}", seen.worked_ms);
        assert_eq!(seen.working_since, Some(moved));
        world.pad(100);
        assert_eq!(world.seen().worked_ms, seen.worked_ms);
    }

    #[test]
    fn a_round_is_a_return_to_building_after_pr_open_which_is_where_the_gate_starts_its_budget_again()
     {
        let mut world = World::reviewed();
        world.round();
        let moves: Vec<_> = world
            .events()
            .into_iter()
            .filter(|event| event.event == "state_changed")
            .map(|event| (event.data["from"].clone(), event.data["to"].clone()))
            .collect();
        assert_eq!(moves.last(), Some(&(json!("pr-open"), json!("building"))),);
        assert_eq!(
            moves
                .iter()
                .filter(|(from, to)| *from == json!("pr-open") && *to == json!("building"))
                .count(),
            1
        );
    }
}

const EDITED: &str = "2026-10-04T10:15:00Z";

fn the_session() -> SessionId {
    SessionId(uuid::Uuid::from_u128(0x5e5))
}

fn building_view(state: SessionState, turn: Option<(u64, u64)>) -> StoreView {
    building_over(fleet(), state, turn)
}

fn building_over(
    fleet: FleetViewBuilder,
    state: SessionState,
    turn: Option<(u64, u64)>,
) -> StoreView {
    let mut builder = fleet
        .workspace(workspace_record(m1(), old(), "fac/8-1").with(|w| w.branch = BRANCH.into()))
        .session(session_record(m1(), the_session(), old(), state));
    if let Some((turn, prompts)) = turn {
        builder = builder.turn(foundry_proto::factory::SessionTurn {
            session: the_session(),
            workspace: old(),
            project: project_id(),
            turn,
            prompts,
            question: false,
        });
    }
    builder.build()
}

fn forwarding() -> World {
    let mut rig = Rig::on_fake();
    rig.view = building_view(SessionState::Idle, Some((1, 1)));
    let run = run_id(1);
    started(&rig, &run, "main");
    rig.step(&run, "turn-read 1");
    rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
    rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
    World::of(rig, run)
}

fn instructor_activity(world: &World) {
    script(
        world,
        vec![bare_comment("101", "tom", "one")],
        Some(edit(EDITED, "tom", "new")),
    );
}

fn bare_comment(id: &str, author: &str, body: &str) -> Comment {
    Comment {
        id: id.into(),
        author: author.into(),
        created_at: "2026-10-04T11:00:00Z".into(),
        body: body.into(),
    }
}

fn edit(at: &str, editor: &str, body: &str) -> crate::factory::github::BodyEdit {
    crate::factory::github::BodyEdit {
        edited_at: at.into(),
        editor: editor.into(),
        body: body.into(),
    }
}

fn script(
    world: &World,
    comments: Vec<Comment>,
    body_edit: Option<crate::factory::github::BodyEdit>,
) {
    world.set_activity(Activity {
        comments,
        body_edit,
        dropped: vec![],
    });
}

fn script_dropped(world: &World, dropped: &[(&str, crate::factory::github::DropReason)]) {
    world.set_activity(Activity {
        comments: vec![],
        body_edit: None,
        dropped: dropped
            .iter()
            .map(|(id, reason)| crate::factory::github::Dropped {
                id: (*id).into(),
                reason: *reason,
            })
            .collect(),
    });
}

fn allow(world: &World, sends: usize) {
    for _ in 0..sends {
        world.rig.worker.on_send(Ok(1));
    }
}

fn forward_in(world: &World) -> ForwardStep {
    forward(&world.ctx(), &world.run).unwrap()
}

fn outcome(comments: usize, body_edit: bool) -> ForwardStep {
    ForwardStep {
        comments,
        body_edit,
        skipped: None,
        held_back: false,
    }
}

fn skipped(why: Skip) -> ForwardStep {
    ForwardStep {
        comments: 0,
        body_edit: false,
        skipped: Some(why),
        held_back: false,
    }
}

fn comment_send(author: &str, body: &str) -> Call {
    Call::Send {
        session: the_session(),
        message: messages::Message::new(
            FORWARD_COMMENT_LINE.into(),
            messages::comment_text(REPO, ISSUE.into(), "1", author, body),
        ),
        only_if_prompts: Some(1),
    }
}

fn body_send(editor: &str, body: &str) -> Call {
    Call::Send {
        session: the_session(),
        message: messages::Message::new(
            FORWARD_BODY_LINE.into(),
            messages::body_edit_text(REPO, ISSUE.into(), editor, body),
        ),
        only_if_prompts: Some(1),
    }
}

fn comment_forwarded_line(id: &str) -> Event {
    Event::CommentForwarded {
        comment_id: id.into(),
    }
}

fn after(world: &World, n: usize) -> Vec<(String, Value)> {
    world
        .events()
        .into_iter()
        .skip(n)
        .map(|event| {
            let shown = event
                .data
                .get("step")
                .cloned()
                .unwrap_or_else(|| event.data.clone());
            (event.event, shown)
        })
        .collect()
}

fn forwarded_ids(world: &World) -> Vec<String> {
    world
        .events()
        .into_iter()
        .filter(|event| event.event == "comment_forwarded")
        .map(|event| event.data["comment_id"].as_str().unwrap().to_owned())
        .collect()
}

fn since_first(world: &World) -> String {
    let first = world.events()[0].ms;
    let text = crate::factory::ledger::format_ts(first);
    format!("{}Z", &text[..19])
}

fn activity_reads(world: &World) -> Vec<String> {
    world.reads()
}

fn reported(world: &World) {
    world.rig.write(
        &world.run,
        Event::PrOpened {
            pr: 12,
            url: "https://github.com/rawphp/softfac/pull/12".into(),
        },
    );
}

mod a_send_that_overtakes_a_reported_pull_request {
    use super::*;

    fn sends(world: &World) -> usize {
        world
            .rig
            .worker
            .calls()
            .iter()
            .filter(|call| matches!(call, Call::Send { .. }))
            .count()
    }

    #[test]
    fn is_not_made_once_the_run_waits_in_the_gate_queue_or_for_the_checks() {
        for asked in [
            "gate-queued 1 gate 1000".to_string(),
            format!("ci-waiting 1 {HEAD} 1 1000 {HEAD}"),
        ] {
            let world = forwarding();
            instructor_activity(&world);
            reported(&world);
            world.rig.step(&world.run, &asked);
            allow(&world, 2);
            assert_eq!(forward_in(&world), skipped(Skip::NotBuilding), "{asked}");
            assert_eq!(sends(&world), 0, "{asked}");
            assert_eq!(activity_reads(&world), Vec::<String>::new(), "{asked}");
            assert!(world.seen().pr_reported, "{asked}");
        }
    }

    #[test]
    fn is_not_made_after_the_workspace_of_a_requested_gate_was_archived() {
        let world = forwarding();
        instructor_activity(&world);
        reported(&world);
        for step in [
            format!("gate-requested 1 1 {HEAD} {HEAD} 00000000-0000-0000-0000-000000000002"),
            "gate-archived 1".to_string(),
        ] {
            world.rig.step(&world.run, &step);
        }
        allow(&world, 2);
        assert_eq!(forward_in(&world), skipped(Skip::NotBuilding));
        assert_eq!(sends(&world), 0);
        assert_eq!(activity_reads(&world), Vec::<String>::new());
    }

    fn unreachable_for(away: Duration) -> World {
        let mut world = forwarding();
        script(&world, vec![bare_comment("101", "tom", "one")], None);
        reported(&world);
        world.rig.view = building_over(
            StoreView::builder().unreachable(m1(), away),
            SessionState::Unreachable,
            Some((1, 1)),
        );
        world
    }

    #[test]
    fn is_waited_for_while_the_machine_of_the_session_is_away_for_a_short_time() {
        let world = unreachable_for(UNREACHABLE_FOR - Duration::from_millis(1));
        let step = forward_in(&world);
        assert_eq!((step.comments, step.held_back), (0, true));
        assert!(step.holds_the_gate());
    }

    #[test]
    fn is_not_waited_for_once_the_machine_of_the_session_is_away_for_long() {
        let world = unreachable_for(UNREACHABLE_FOR);
        let step = forward_in(&world);
        assert_eq!(step, skipped(Skip::SessionGone));
        assert!(!step.holds_the_gate());
        assert_eq!(sends(&world), 0);
    }

    #[test]
    fn refused_for_good_leaves_the_pull_request_reported() {
        let world = forwarding();
        script(&world, vec![bare_comment("101", "tom", "one")], None);
        reported(&world);
        world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
        let step = forward_in(&world);
        assert_eq!((step.comments, step.held_back), (0, false));
        assert!(!step.holds_the_gate());
        assert!(world.seen().pr_reported);
    }

    #[test]
    fn is_held_back_while_the_session_cannot_take_it() {
        let mut world = forwarding();
        script(&world, vec![bare_comment("101", "tom", "one")], None);
        reported(&world);
        world.rig.view = building_view(SessionState::Working, Some((1, 1)));
        let step = forward_in(&world);
        assert_eq!((step.comments, step.held_back), (0, true));
        assert!(step.holds_the_gate());
        assert_eq!(sends(&world), 0);
        assert!(world.seen().pr_reported);
    }

    #[test]
    fn is_not_waited_for_when_the_session_has_ended() {
        for state in [SessionState::Finished, SessionState::Failed] {
            let mut world = forwarding();
            script(&world, vec![bare_comment("101", "tom", "one")], None);
            reported(&world);
            world.rig.view = building_view(state, Some((1, 1)));
            assert_eq!(forward_in(&world), skipped(Skip::SessionGone), "{state:?}");
            assert_eq!(sends(&world), 0);
        }
    }

    #[test]
    fn is_left_unread_once_for_a_session_that_has_ended_or_is_not_shown() {
        for view in [
            building_view(SessionState::Finished, Some((1, 1))),
            fleet().build(),
        ] {
            let mut world = forwarding();
            script(&world, vec![bare_comment("101", "tom", "one")], None);
            reported(&world);
            world.rig.view = view;
            for _ in 0..2 {
                assert_eq!(forward_in(&world), skipped(Skip::SessionGone));
            }
            assert_eq!(world.steps_of("comments-unread-from").len(), 1);
        }
    }

    #[test]
    fn is_not_looked_for_on_an_unmoved_issue_whose_snapshot_is_older_than_the_report() {
        for (age, left) in [(Duration::from_secs(59), 1), (Duration::ZERO, 0)] {
            let mut world = forwarding();
            reported(&world);
            world.rig.snapshot = Some(snapshot_holding(
                &["factory:building"],
                &[LOGIN],
                "2026-01-01T00:00:00Z",
            ));
            world.rig.clock.advance(age);
            assert_eq!(forward_in(&world), outcome(0, false));
            assert_eq!(activity_reads(&world), Vec::<String>::new());
            assert_eq!(world.steps_of("comments-unread-from").len(), left);
        }
    }

    #[test]
    fn whose_comment_is_gone_before_it_landed_gives_the_report_back() {
        let world = forwarding();
        script(&world, vec![bare_comment("101", "tom", "one")], None);
        reported(&world);
        world.rig.worker.on_send(Err(SendRefused::Failed {
            reason: "timed out".into(),
            prompts: None,
        }));
        assert!(forward(&world.ctx(), &world.run).is_err());
        assert!(!world.seen().pr_reported);
        script(&world, vec![], None);
        assert_eq!(forward_in(&world), outcome(0, false));
        assert!(world.seen().pr_reported);
    }
}

mod reads_from_the_snapshot {
    use super::super::super::RUN_READS_BACKSTOP;
    use super::super::super::stop::{PR_EVERY, ReconcileStep, reconcile};
    use super::*;

    const LATER: &str = "2026-10-04T10:45:00Z";
    const PASS: Duration = Duration::from_secs(30);

    fn building_pass(world: &World) {
        assert_eq!(
            reconcile(&world.ctx(), &world.run).unwrap(),
            ReconcileStep::Unchanged
        );
        assert_eq!(forward_in(world), outcome(0, false));
    }

    fn building_in_the_snapshot(updated_at: &str) -> World {
        let mut world = forwarding();
        world.rig.snapshot = Some(snapshot_holding(
            &["factory:building"],
            &[LOGIN],
            updated_at,
        ));
        world
    }

    #[test]
    fn a_building_run_in_the_snapshot_reads_no_issue_in_its_watch_or_forward_across_ten_passes() {
        let world = building_in_the_snapshot(UPDATED);
        for _ in 0..10 {
            building_pass(&world);
            world.rig.clock.advance(PASS);
        }
        assert_eq!(world.issue_views(), 0);
    }

    #[test]
    fn a_building_run_whose_issue_left_the_snapshot_reads_it_once_live() {
        let mut world = forwarding();
        world.rig.snapshot = Some(snapshot_without_the_issue());
        assert_eq!(
            reconcile(&world.ctx(), &world.run).unwrap(),
            ReconcileStep::Unchanged
        );
        assert_eq!(world.issue_views(), 1);
    }

    #[test]
    fn a_closed_issue_that_left_the_snapshot_abandons_the_run_as_before() {
        let mut world = forwarding();
        world.rig.snapshot = Some(snapshot_without_the_issue());
        world.set_closed(true);
        assert_eq!(
            forward_in(&world).skipped,
            Some(Skip::Abandoned),
            "{:?}",
            world.steps()
        );
        assert_eq!(world.issue_views(), 1);
        assert!(world.rig.finished(&world.run));
    }

    #[test]
    fn the_text_and_activity_reads_run_once_per_change_and_again_after_the_backstop() {
        let mut world = building_in_the_snapshot(UPDATED);
        let reads = |world: &World| (world.approval_reads(), activity_reads(world).len());
        building_pass(&world);
        assert_eq!(reads(&world), (1, 1));
        for _ in 0..10 {
            world.rig.clock.advance(PASS);
            building_pass(&world);
        }
        assert_eq!(reads(&world), (1, 1));
        world.rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], LATER));
        building_pass(&world);
        assert_eq!(reads(&world), (2, 2));
        world.rig.clock.advance(PASS);
        building_pass(&world);
        assert_eq!(reads(&world), (2, 2));
        world.rig.clock.advance(RUN_READS_BACKSTOP - PASS);
        building_pass(&world);
        assert_eq!(reads(&world), (3, 3));
        world.rig.clock.advance(PASS);
        building_pass(&world);
        assert_eq!(reads(&world), (3, 3));
        assert_eq!(world.issue_views(), 0);
    }

    #[test]
    fn with_no_snapshot_the_text_and_activity_reads_run_every_pass() {
        let world = forwarding();
        for _ in 0..3 {
            building_pass(&world);
            world.rig.clock.advance(PASS);
        }
        assert_eq!(world.approval_reads(), 3);
        assert_eq!(activity_reads(&world).len(), 3);
    }

    #[test]
    fn a_change_of_instructors_alone_reads_nothing_until_the_issue_changes_or_the_backstop() {
        let mut world = building_in_the_snapshot(UPDATED);
        building_pass(&world);
        world.rig.config.instructors = vec!["tom".into(), "rawphp".into()];
        world.rig.clock.advance(PASS);
        building_pass(&world);
        assert_eq!(world.approval_reads(), 1);
        assert_eq!(activity_reads(&world).len(), 1);
        world.rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], LATER));
        world.rig.clock.advance(PASS);
        building_pass(&world);
        assert_eq!(world.approval_reads(), 2);
        assert_eq!(activity_reads(&world).len(), 2);
        world.rig.clock.advance(RUN_READS_BACKSTOP);
        building_pass(&world);
        assert_eq!(world.approval_reads(), 3);
        assert_eq!(activity_reads(&world).len(), 3);
    }

    #[test]
    fn an_activity_read_that_found_something_to_send_is_read_again_next_pass() {
        let world = building_in_the_snapshot(UPDATED);
        script(
            &world,
            vec![
                bare_comment("101", "tom", "Use serde here."),
                bare_comment("102", "tom", "And add a test."),
            ],
            None,
        );
        allow(&world, 2);
        assert_eq!(forward_in(&world), outcome(1, false));
        world.rig.clock.advance(PASS);
        assert_eq!(forward_in(&world), outcome(1, false));
        world.rig.clock.advance(PASS);
        assert_eq!(forward_in(&world), outcome(0, false));
        world.rig.clock.advance(PASS);
        assert_eq!(forward_in(&world), outcome(0, false));
        assert_eq!(forwarded_ids(&world), ["101", "102"]);
        assert_eq!(activity_reads(&world).len(), 3);
    }

    #[test]
    fn an_activity_read_held_back_is_read_again_next_pass() {
        let mut world = building_in_the_snapshot(UPDATED);
        script(
            &world,
            vec![bare_comment("101", "tom", "Use serde here.")],
            None,
        );
        world.rig.view = building_view(SessionState::Idle, None);
        assert!(forward_in(&world).held_back);
        assert!(world.sends().is_empty());
        world.rig.view = building_view(SessionState::Idle, Some((1, 1)));
        allow(&world, 1);
        world.rig.clock.advance(PASS);
        assert_eq!(forward_in(&world), outcome(1, false));
        assert_eq!(forwarded_ids(&world), ["101"]);
        assert_eq!(activity_reads(&world).len(), 2);
    }

    #[test]
    fn a_forgotten_run_is_read_again() {
        let world = building_in_the_snapshot(UPDATED);
        building_pass(&world);
        world
            .rig
            .reads
            .lock()
            .unwrap()
            .retain(|run| *run != world.run);
        world.rig.clock.advance(PASS);
        building_pass(&world);
        assert_eq!(activity_reads(&world).len(), 2);
        assert_eq!(world.approval_reads(), 2);
    }

    fn pr_open_in_the_snapshot() -> World {
        let mut world = World::new();
        world.rig.snapshot = Some(snapshot_holding(&["factory:pr-open"], &[LOGIN], UPDATED));
        world
    }

    fn merged(world: &World) {
        world
            .rig
            .fake
            .set_pull(REPO, pull("MERGED", false, BRANCH, "main"));
    }

    #[test]
    fn a_pr_open_run_reads_its_pull_request_once_in_five_minutes_and_its_issue_never() {
        let world = pr_open_in_the_snapshot();
        assert_eq!(
            reconcile(&world.ctx(), &world.run).unwrap(),
            ReconcileStep::Unchanged
        );
        assert_eq!(world.pull_views(), 1);
        for _ in 0..9 {
            world.rig.clock.advance(PASS);
            assert_eq!(
                reconcile(&world.ctx(), &world.run).unwrap(),
                ReconcileStep::Unchanged
            );
        }
        assert_eq!(world.pull_views(), 1);
        world.rig.clock.advance(PR_EVERY - 9 * PASS);
        assert_eq!(
            reconcile(&world.ctx(), &world.run).unwrap(),
            ReconcileStep::Unchanged
        );
        assert_eq!(world.pull_views(), 2);
        assert_eq!(world.issue_views(), 0);
    }

    #[test]
    fn a_merged_pull_request_still_ends_the_run_at_the_next_read() {
        let world = pr_open_in_the_snapshot();
        reconcile(&world.ctx(), &world.run).unwrap();
        merged(&world);
        world.rig.clock.advance(PASS);
        assert_eq!(
            reconcile(&world.ctx(), &world.run).unwrap(),
            ReconcileStep::Unchanged
        );
        assert!(!world.rig.finished(&world.run));
        world.rig.clock.advance(PR_EVERY - PASS);
        let step = reconcile(&world.ctx(), &world.run).unwrap();
        assert_eq!(step, ReconcileStep::Ended, "{:?}", world.steps());
        assert!(world.rig.finished(&world.run));
        assert_eq!(world.pull_views(), 2);
    }

    #[test]
    fn a_closed_issue_between_reads_reads_the_pull_request_at_once() {
        let mut world = pr_open_in_the_snapshot();
        reconcile(&world.ctx(), &world.run).unwrap();
        merged(&world);
        world.set_closed(true);
        world.rig.snapshot = Some(snapshot_without_the_issue());
        world.rig.clock.advance(PASS);
        let step = reconcile(&world.ctx(), &world.run).unwrap();
        assert_eq!(step, ReconcileStep::Ended, "{:?}", world.steps());
        assert_eq!(world.issue_views(), 1);
        assert_eq!(world.pull_views(), 2);
    }

    #[test]
    fn an_open_issue_that_left_the_snapshot_between_reads_leaves_the_run_unchanged() {
        let mut world = pr_open_in_the_snapshot();
        reconcile(&world.ctx(), &world.run).unwrap();
        world.rig.snapshot = Some(snapshot_without_the_issue());
        world.rig.clock.advance(PASS);
        assert_eq!(
            reconcile(&world.ctx(), &world.run).unwrap(),
            ReconcileStep::Unchanged
        );
        assert_eq!(world.issue_views(), 1);
        assert_eq!(world.pull_views(), 1);
    }

    #[test]
    fn with_no_snapshot_a_pr_open_run_reads_its_pull_request_and_issue_every_pass() {
        let world = World::new();
        for _ in 0..3 {
            assert_eq!(
                reconcile(&world.ctx(), &world.run).unwrap(),
                ReconcileStep::Unchanged
            );
            world.rig.clock.advance(PASS);
        }
        assert_eq!(world.issue_views(), 3);
        assert_eq!(world.pull_views(), 3);
    }
}

mod forward_comments {
    use super::*;

    #[test]
    fn sends_each_new_comment_once_in_order_and_records_it() {
        let world = forwarding();
        script(
            &world,
            vec![
                bare_comment("101", "tom", "Use serde here."),
                bare_comment("102", "tom", "And add a test."),
            ],
            None,
        );
        allow(&world, 2);
        let before = world.count();
        assert_eq!(forward_in(&world), outcome(1, false));
        assert_eq!(forward_in(&world), outcome(1, false));
        assert_eq!(
            world.sends(),
            vec![
                comment_send("tom", "Use serde here."),
                comment_send("tom", "And add a test."),
            ]
        );
        assert_eq!(forwarded_ids(&world), ["101", "102"]);
        assert_eq!(
            activity_reads(&world),
            vec![
                format!("activity {ISSUE} {} tom", since_first(&world)),
                format!("activity {ISSUE} {} tom", since_first(&world)),
            ]
        );
        assert!(world.writes().is_empty());
        assert!(world.count() > before);
    }

    #[test]
    fn writes_each_line_under_the_forward_step_with_the_reason_that_names_it() {
        let world = forwarding();
        script(
            &world,
            vec![bare_comment("101", "tom", "one")],
            Some(edit(EDITED, "tom", "new")),
        );
        allow(&world, 2);
        let before = world.count();
        forward_in(&world);
        forward_in(&world);
        let causes: Vec<String> = world
            .events()
            .into_iter()
            .skip(before)
            .map(|event| {
                let cause = event.cause.unwrap();
                format!(
                    "{} {}",
                    cause["step"].as_str().unwrap(),
                    cause["reason"].as_str().unwrap()
                )
            })
            .collect();
        assert_eq!(
            causes,
            [
                "forward send-intent",
                "forward send-typed",
                "forward comment-forwarded",
                "forward send-intent",
                "forward send-typed",
                "forward body-edit-forwarded",
            ]
        );
    }

    #[test]
    fn a_second_forward_sends_nothing_and_writes_nothing() {
        let world = forwarding();
        script(
            &world,
            vec![
                bare_comment("101", "tom", "one"),
                bare_comment("102", "tom", "two"),
            ],
            None,
        );
        allow(&world, 2);
        forward_in(&world);
        forward_in(&world);
        let count = world.count();
        let sends = world.sends().len();
        assert_eq!(forward_in(&world), outcome(0, false));
        assert_eq!(world.sends().len(), sends);
        assert_eq!(world.count(), count);
        assert_eq!(activity_reads(&world).len(), 3);
    }

    #[test]
    fn a_comment_the_ledger_already_has_is_not_sent_again_but_a_new_one_after_it_is() {
        let world = forwarding();
        world.rig.write(&world.run, comment_forwarded_line("101"));
        script(
            &world,
            vec![
                bare_comment("101", "tom", "one"),
                bare_comment("102", "tom", "two"),
            ],
            None,
        );
        allow(&world, 1);
        assert_eq!(forward_in(&world), outcome(1, false));
        assert_eq!(world.sends(), vec![comment_send("tom", "two")]);
        assert_eq!(forwarded_ids(&world), ["101", "102"]);
    }

    mod a_cut_comment {
        use super::*;

        #[test]
        fn names_its_own_id_to_read_the_rest() {
            let world = forwarding();
            script(
                &world,
                vec![bare_comment("101", "tom", &"x".repeat(20_001))],
                None,
            );
            allow(&world, 1);
            assert_eq!(forward_in(&world), outcome(1, false));
            let sends = world.sends();
            let [Call::Send { message, .. }] = sends.as_slice() else {
                panic!("{sends:?}");
            };
            let body = message.body.as_deref().unwrap();
            assert!(
                body.ends_with(&format!(
                    "Read the full text with: gh api repos/{REPO}/issues/comments/101 --jq .body]"
                )),
                "{}",
                &body[body.len() - 200..]
            );
        }
    }

    #[test]
    fn a_comment_forwarded_out_of_order_is_still_skipped_by_its_id() {
        let world = forwarding();
        world.rig.write(&world.run, comment_forwarded_line("102"));
        script(
            &world,
            vec![
                bare_comment("101", "tom", "one"),
                bare_comment("102", "tom", "two"),
            ],
            None,
        );
        allow(&world, 2);
        assert_eq!(forward_in(&world), outcome(1, false));
        assert_eq!(forward_in(&world), outcome(0, false));
        assert_eq!(world.sends(), vec![comment_send("tom", "one")]);
    }

    #[test]
    fn sends_a_comment_id_that_github_lists_twice_only_once() {
        let world = forwarding();
        script(
            &world,
            vec![
                bare_comment("101", "tom", "one"),
                bare_comment("101", "tom", "one"),
            ],
            None,
        );
        allow(&world, 2);
        assert_eq!(forward_in(&world), outcome(1, false));
        assert_eq!(forward_in(&world), outcome(0, false));
        assert_eq!(world.sends(), vec![comment_send("tom", "one")]);
    }

    #[test]
    fn since_is_the_first_ledger_line_cut_to_whole_seconds_and_the_instructors_are_the_configs() {
        let mut world = forwarding();
        world.rig.config.instructors = vec!["tom".into(), "Amy".into()];
        assert_eq!(forward_in(&world), outcome(0, false));
        assert_eq!(
            activity_reads(&world),
            vec![format!("activity {ISSUE} 2026-10-04T10:13:16Z tom,Amy")]
        );
        assert!(world.sends().is_empty());
    }

    #[test]
    fn since_stays_the_runs_start_after_comments_were_forwarded() {
        let world = forwarding();
        script(&world, vec![bare_comment("101", "tom", "one")], None);
        allow(&world, 1);
        forward_in(&world);
        forward_in(&world);
        let since = since_first(&world);
        assert_eq!(
            activity_reads(&world),
            vec![
                format!("activity {ISSUE} {since} tom"),
                format!("activity {ISSUE} {since} tom"),
            ]
        );
    }

    #[test]
    fn uses_the_configs_spelling_of_the_repo_in_the_message() {
        let mut world = forwarding();
        world.rig.project.repo = "RawPHP/SoftFac".into();
        script(&world, vec![bare_comment("101", "tom", "one")], None);
        allow(&world, 1);
        assert_eq!(forward_in(&world), outcome(1, false));
        let Call::Send { message, .. } = world.sends().remove(0) else {
            unreachable!()
        };
        let body = message.body.unwrap();
        assert!(
            body.contains("Forwarded instructor comment on RawPHP/SoftFac#8 from"),
            "{body}"
        );
    }
}

mod resume_comment_floor {
    use super::*;

    #[test]
    fn a_resumed_runs_activity_is_read_from_its_comment_floor_cut_to_whole_seconds() {
        let world = forwarding();
        world.rig.write(
            &world.run,
            Event::CommentFloor {
                at: "2026-10-04T09:59:59.750Z".into(),
            },
        );
        assert_eq!(forward_in(&world), outcome(0, false));
        assert_eq!(
            activity_reads(&world),
            vec![format!("activity {ISSUE} 2026-10-04T09:59:59Z tom")]
        );
    }

    #[test]
    fn the_newest_comment_floor_is_the_one_read() {
        let world = forwarding();
        for at in ["2026-10-04T09:00:00Z", "2026-10-04T09:30:00Z"] {
            world
                .rig
                .write(&world.run, Event::CommentFloor { at: at.into() });
        }
        forward_in(&world);
        assert_eq!(
            activity_reads(&world),
            vec![format!("activity {ISSUE} 2026-10-04T09:30:00Z tom")]
        );
    }

    #[test]
    fn a_comment_forwarded_by_the_stuck_run_is_not_sent_again_from_below_the_floor() {
        let world = forwarding();
        world.rig.write(
            &world.run,
            Event::CommentFloor {
                at: "2026-10-04T09:59:59Z".into(),
            },
        );
        world.rig.write(
            &world.run,
            Event::CommentForwarded {
                comment_id: "101".into(),
            },
        );
        script(&world, vec![bare_comment("101", "tom", "one")], None);
        assert_eq!(forward_in(&world), outcome(0, false));
        assert!(world.sends().is_empty());
    }
}

mod forward_a_body_edit {
    use super::*;

    #[test]
    fn is_sent_once_with_its_exact_message_and_step() {
        let world = forwarding();
        script(
            &world,
            vec![],
            Some(edit(EDITED, "tom", "## Outcome\nthe new body")),
        );
        allow(&world, 1);
        let before = world.count();
        assert_eq!(forward_in(&world), outcome(0, true));
        assert_eq!(
            world.sends(),
            vec![body_send("tom", "## Outcome\nthe new body")]
        );
        let written = after(&world, before);
        assert_eq!(
            written.last().unwrap(),
            &(
                "step_changed".to_owned(),
                json!(format!("body-edit-forwarded {EDITED}"))
            )
        );
    }

    #[test]
    fn the_same_edit_again_sends_nothing_and_a_later_edit_is_sent_again() {
        let world = forwarding();
        script(&world, vec![], Some(edit(EDITED, "tom", "v1")));
        allow(&world, 2);
        forward_in(&world);
        let count = world.count();
        assert_eq!(forward_in(&world), outcome(0, false));
        assert_eq!(world.sends().len(), 1);
        assert_eq!(world.count(), count);
        let later = "2026-10-04T10:20:00Z";
        script(&world, vec![], Some(edit(later, "tom", "v2")));
        assert_eq!(forward_in(&world), outcome(0, true));
        assert_eq!(
            world.sends(),
            vec![body_send("tom", "v1"), body_send("tom", "v2")]
        );
        assert_eq!(
            world.steps_of("body-edit-forwarded"),
            [
                format!("body-edit-forwarded {EDITED}"),
                format!("body-edit-forwarded {later}")
            ]
        );
    }

    #[test]
    fn goes_in_after_the_comments_of_its_call() {
        let world = forwarding();
        script(
            &world,
            vec![
                bare_comment("101", "tom", "one"),
                bare_comment("102", "tom", "two"),
            ],
            Some(edit(EDITED, "tom", "new")),
        );
        allow(&world, 3);
        assert_eq!(forward_in(&world), outcome(1, false));
        assert_eq!(forward_in(&world), outcome(1, false));
        assert_eq!(forward_in(&world), outcome(0, true));
        assert_eq!(
            world.sends(),
            vec![
                comment_send("tom", "one"),
                comment_send("tom", "two"),
                body_send("tom", "new"),
            ]
        );
    }

    #[test]
    fn with_a_time_that_is_not_githubs_form_is_refused_before_anything_is_sent() {
        for bad in [
            "",
            "x",
            "2026-10-04 10:15:00",
            "2026-10-04T10:15:00.123Z",
            "2026-10-04T10:15:00+00:00",
            "2026-10-04T10:15:00Z\n",
            "2026-10-04T10:15:00Z:evil",
            "2026-10-04T10:15:0\u{0}Z",
        ] {
            let world = forwarding();
            script(
                &world,
                vec![bare_comment("101", "tom", "one")],
                Some(edit(bad, "tom", "new")),
            );
            allow(&world, 2);
            let count = world.count();
            let error = forward(&world.ctx(), &world.run).unwrap_err();
            assert!(
                error.to_string().contains("YYYY-MM-DDTHH:MM:SSZ"),
                "{bad:?}: {error}"
            );
            assert!(world.sends().is_empty(), "{bad:?}");
            assert_eq!(world.count(), count, "{bad:?}");
        }
    }

    #[test]
    fn that_may_have_typed_goes_in_before_the_comments_of_its_call() {
        let world = forwarding();
        world.rig.step(
            &world.run,
            &format!("send-intent forward-body-edit body-edit-forwarded {EDITED} 1"),
        );
        script(
            &world,
            vec![bare_comment("101", "tom", "one")],
            Some(edit(EDITED, "tom", "new")),
        );
        allow(&world, 2);
        assert_eq!(forward_in(&world), outcome(0, true));
        assert_eq!(world.sends(), vec![body_send("tom", "new")]);
    }

    #[test]
    fn is_not_sent_twice_for_a_step_that_only_looks_like_a_forwarded_edit() {
        let world = forwarding();
        world
            .rig
            .step(&world.run, "body-edit-forwarded 2026-10-04T10:15:00");
        world
            .rig
            .step(&world.run, "body-edit-forwarded 2026-10-04T10:15:00Z ");
        world
            .rig
            .step(&world.run, &format!("body-edit-forwarded{EDITED}"));
        script(&world, vec![], Some(edit(EDITED, "tom", "new")));
        allow(&world, 1);
        assert_eq!(forward_in(&world), outcome(0, true));
    }
}

fn guarded(extra: impl FnOnce(&World)) -> World {
    let world = forwarding();
    extra(&world);
    instructor_activity(&world);
    allow(&world, 4);
    world
}

fn assert_skips(world: &World, why: Skip) {
    let count = world.count();
    assert_eq!(forward_in(world), skipped(why), "{why:?}");
    assert!(activity_reads(world).is_empty(), "{why:?}");
    assert!(world.sends().is_empty(), "{why:?}");
    assert!(world.rig.worker.calls().is_empty(), "{why:?}");
    assert_eq!(world.count(), count, "{why:?}");
}

mod forward_guards_and_failures;

mod forward_a_closed_issue {
    use super::*;

    #[test]
    fn closed_by_a_person_abandons_the_run_and_sends_nothing() {
        let world = guarded(|_| {});
        world.set_closed(true);
        assert_eq!(forward_in(&world), skipped(Skip::Abandoned));
        assert!(activity_reads(&world).is_empty());
        assert!(world.sends().is_empty());
        assert_eq!(
            world.rig.worker.calls(),
            vec![Call::EndSessions { workspace: old() }]
        );
        let end = world.events().pop().unwrap();
        assert_eq!(end.event, "finished");
        assert_eq!(end.cause.unwrap()["reason"], "issue-closed");
    }

    #[test]
    fn closed_by_the_runs_own_merged_pull_request_sends_nothing_and_writes_nothing() {
        let world = guarded(|world| {
            world.rig.write(
                &world.run,
                Event::PrOpened {
                    pr: 12,
                    url: URL12.into(),
                },
            );
        });
        world.set_closed(true);
        world
            .rig
            .fake
            .set_pull(REPO, pull("MERGED", false, BRANCH, "main"));
        let count = world.count();
        assert_eq!(forward_in(&world), skipped(Skip::PrMerged));
        assert!(activity_reads(&world).is_empty());
        assert!(world.sends().is_empty());
        assert!(world.rig.worker.calls().is_empty());
        assert_eq!(world.count(), count);
    }
}

mod forward_dropped_comments {
    use super::*;
    use crate::factory::github::DropReason;

    fn dropped_text(id: &str, reason: messages::CommentDropReason) -> String {
        messages::dropped_comment(REPO, ISSUE.into(), id, reason)
    }

    fn posted(world: &World) -> Vec<String> {
        world.comments()
    }

    #[test]
    fn a_dropped_comment_is_reported_once_with_the_factorys_fixed_words() {
        let world = forwarding();
        script_dropped(&world, &[("7", DropReason::EditedByOther)]);
        assert_eq!(forward_in(&world), outcome(0, false));
        assert!(world.sends().is_empty());
        let said = posted(&world);
        assert_eq!(said.len(), 1);
        assert!(
            said[0].starts_with(&dropped_text(
                "7",
                messages::CommentDropReason::EditedByOther
            )),
            "{}",
            said[0]
        );
        assert!(world.steps().contains(&"comment-dropped 7".to_string()));
        assert_eq!(
            world.events().pop().unwrap().cause.unwrap()["reason"],
            "comment-dropped"
        );
        let count = world.count();
        assert_eq!(forward_in(&world), outcome(0, false));
        assert_eq!(posted(&world).len(), 1);
        assert_eq!(world.count(), count);
    }

    #[test]
    fn each_reason_has_its_own_fixed_words_and_each_drop_its_own_comment_in_order() {
        let world = forwarding();
        script_dropped(
            &world,
            &[
                ("8", DropReason::Unverifiable),
                ("7", DropReason::EditedByOther),
            ],
        );
        forward_in(&world);
        let said = posted(&world);
        assert_eq!(said.len(), 2);
        assert!(said[0].starts_with(&dropped_text(
            "8",
            messages::CommentDropReason::Unverifiable
        )));
        assert!(said[1].starts_with(&dropped_text(
            "7",
            messages::CommentDropReason::EditedByOther
        )));
        assert_eq!(
            world.steps_of("comment-dropped"),
            ["comment-dropped 8", "comment-dropped 7"]
        );
    }

    #[test]
    fn a_dropped_comment_comes_after_what_is_sent_and_changes_nothing_about_it() {
        let world = forwarding();
        world.set_activity(Activity {
            comments: vec![bare_comment("101", "tom", "Use serde here.")],
            body_edit: Some(edit(EDITED, "tom", "new")),
            dropped: vec![crate::factory::github::Dropped {
                id: "7".into(),
                reason: DropReason::EditedByOther,
            }],
        });
        allow(&world, 2);
        assert_eq!(forward_in(&world), outcome(1, false));
        assert_eq!(forward_in(&world), outcome(0, true));
        assert_eq!(
            world.sends(),
            vec![
                comment_send("tom", "Use serde here."),
                body_send("tom", "new")
            ]
        );
        assert_eq!(posted(&world).len(), 1, "said once, with the first pass");
        let steps = world.steps();
        let sent = steps
            .iter()
            .position(|s| s == &format!("body-edit-forwarded {EDITED}"));
        let dropped = steps.iter().position(|s| s == "comment-dropped 7").unwrap();
        let first_send = steps
            .iter()
            .position(|s| s.starts_with("send-typed"))
            .unwrap();
        assert!(first_send < dropped);
        assert!(sent.is_some());
    }

    #[test]
    fn a_failed_send_leaves_the_drop_for_the_next_pass_and_it_is_still_said_once() {
        let world = forwarding();
        world.set_activity(Activity {
            comments: vec![bare_comment("101", "tom", "one")],
            body_edit: None,
            dropped: vec![crate::factory::github::Dropped {
                id: "7".into(),
                reason: DropReason::EditedByOther,
            }],
        });
        world
            .rig
            .worker
            .on_send(Err(crate::sessions::factory::SendRefused::Failed {
                reason: "timed out".into(),
                prompts: None,
            }));
        assert!(forward(&world.ctx(), &world.run).is_err());
        assert!(posted(&world).is_empty());
        allow(&world, 1);
        assert_eq!(forward_in(&world), outcome(1, false));
        assert_eq!(posted(&world).len(), 1);
    }

    #[test]
    fn a_drop_the_ledger_already_records_is_not_said_again() {
        let world = forwarding();
        world.rig.step(&world.run, "comment-dropped 7");
        script_dropped(
            &world,
            &[
                ("7", DropReason::EditedByOther),
                ("8", DropReason::EditedByOther),
            ],
        );
        forward_in(&world);
        let said = posted(&world);
        assert_eq!(said.len(), 1);
        assert!(said[0].starts_with(&dropped_text(
            "8",
            messages::CommentDropReason::EditedByOther
        )));
    }

    #[test]
    fn a_comment_the_issue_was_told_about_as_dropped_is_never_sent_later() {
        let world = forwarding();
        world.rig.step(&world.run, "comment-dropped 7");
        script(&world, vec![bare_comment("7", "tom", "one")], None);
        allow(&world, 1);
        let count = world.count();
        assert_eq!(forward_in(&world), outcome(0, false));
        assert!(world.sends().is_empty());
        assert_eq!(world.count(), count);
    }

    #[test]
    fn a_comment_that_was_already_forwarded_and_was_edited_since_is_not_reported() {
        let world = forwarding();
        world.rig.write(&world.run, comment_forwarded_line("7"));
        script_dropped(&world, &[("7", DropReason::EditedByOther)]);
        forward_in(&world);
        assert!(posted(&world).is_empty());
    }

    #[test]
    fn an_issue_comment_sent_as_feedback_is_not_reported_as_dropped_when_someone_else_edits_it() {
        let world = forwarding();
        world.rig.write(
            &world.run,
            Event::FeedbackRelaunching {
                n: 1,
                branch: BRANCH.into(),
                items: vec!["issue-comment:42".into()],
                left: vec![],
                message: "Feedback 1 of 1".into(),
            },
        );
        world.rig.write(
            &world.run,
            Event::SessionLaunched {
                thread_id: SESSION.into(),
                worktree: Some(OLD.into()),
                branch: Some(BRANCH.into()),
                model_instance: None,
                model: Some("opus".into()),
                model_options: None,
                resumed_from: None::<ResumedFrom>,
                base: Some("main".into()),
                title: None,
            },
        );
        script_dropped(&world, &[("42", DropReason::EditedByOther)]);
        let count = world.count();
        forward_in(&world);
        assert!(posted(&world).is_empty());
        assert_eq!(world.count(), count);
    }

    #[test]
    fn a_comment_that_is_both_dropped_and_listed_twice_is_said_once() {
        let world = forwarding();
        script_dropped(
            &world,
            &[
                ("7", DropReason::EditedByOther),
                ("7", DropReason::EditedByOther),
            ],
        );
        forward_in(&world);
        assert_eq!(posted(&world).len(), 1);
        assert_eq!(world.steps_of("comment-dropped"), ["comment-dropped 7"]);
    }

    #[test]
    fn a_run_forward_skips_reports_no_drops() {
        for (why, setup) in [(Skip::NotBuilding, 0), (Skip::GateSendPending, 1)] {
            let world = forwarding();
            if setup == 0 {
                world.rig.write(
                    &world.run,
                    Event::QuestionsPosted {
                        questions: "1. why".into(),
                    },
                );
            } else {
                world.rig.step(&world.run, "gate-sending 1 1");
            }
            script_dropped(&world, &[("7", DropReason::EditedByOther)]);
            let count = world.count();
            assert_eq!(forward_in(&world), skipped(why), "{why:?}");
            assert!(activity_reads(&world).is_empty(), "{why:?}");
            assert!(posted(&world).is_empty(), "{why:?}");
            assert_eq!(world.count(), count, "{why:?}");
        }
    }

    #[test]
    fn a_thread_t3_no_longer_has_skips_the_call_and_reports_no_drops() {
        let mut world = forwarding();
        world.rig.view = fleet().build();
        world.set_activity(Activity {
            comments: vec![bare_comment("101", "tom", "one")],
            body_edit: None,
            dropped: vec![crate::factory::github::Dropped {
                id: "7".into(),
                reason: DropReason::EditedByOther,
            }],
        });
        assert_eq!(forward_in(&world), skipped(Skip::SessionGone));
        assert!(posted(&world).is_empty());
    }

    #[test]
    fn a_failing_comment_call_is_an_error_with_no_ledger_line_and_the_next_pass_says_it() {
        let world = forwarding();
        script_dropped(&world, &[("7", DropReason::Unverifiable)]);
        let count = world.count();
        world.rig.fake.fail(Op::CreateIssueComment, 1);
        assert!(forward(&world.ctx(), &world.run).is_err());
        assert_eq!(world.count(), count);
        forward_in(&world);
        let said = posted(&world);
        assert_eq!(said.len(), 1);
        assert!(said[0].starts_with(&dropped_text(
            "7",
            messages::CommentDropReason::Unverifiable
        )));
        assert_eq!(world.steps_of("comment-dropped"), ["comment-dropped 7"]);
    }
}

mod forward_a_send_that_is_refused {
    use super::*;
    use crate::sessions::factory::SendRefused;

    #[test]
    fn a_refused_body_edit_is_dropped_with_a_notice_and_its_step_and_a_newer_edit_is_still_sent() {
        let world = forwarding();
        script(&world, vec![], Some(edit(EDITED, "tom", "new")));
        world
            .rig
            .worker
            .on_send(Err(SendRefused::SecretsUnreadable));
        assert_eq!(forward_in(&world), outcome(0, false));
        assert_eq!(world.sends(), vec![body_send("tom", "new")]);
        assert_eq!(world.comments().len(), 1);
        assert!(
            world.comments()[0].starts_with(messages::REFUSED_BODY_EDIT),
            "{}",
            world.comments()[0]
        );
        assert!(
            world
                .steps()
                .contains(&format!("body-edit-dropped {EDITED}"))
        );
        assert_eq!(
            world.events().pop().unwrap().cause.unwrap()["reason"],
            "body-edit-dropped"
        );
        let count = world.count();
        assert_eq!(forward_in(&world), outcome(0, false));
        assert_eq!(world.sends().len(), 1);
        assert_eq!(world.count(), count);
        let later = "2026-10-04T10:20:00Z";
        script(&world, vec![], Some(edit(later, "tom", "newer")));
        allow(&world, 1);
        assert_eq!(forward_in(&world), outcome(0, true));
        assert_eq!(world.sends().last(), Some(&body_send("tom", "newer")));
        assert!(
            world
                .steps()
                .contains(&format!("body-edit-forwarded {later}"))
        );
    }

    #[test]
    fn a_refusal_between_two_sendable_comments_stops_nothing() {
        let world = forwarding();
        script(
            &world,
            vec![
                bare_comment("101", "tom", "one"),
                bare_comment("102", "tom", "two"),
                bare_comment("103", "tom", "three"),
            ],
            None,
        );
        allow(&world, 1);
        world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
        allow(&world, 1);
        assert_eq!(forward_in(&world), outcome(1, false));
        assert_eq!(forward_in(&world), outcome(1, false));
        assert_eq!(
            world.sends(),
            vec![
                comment_send("tom", "one"),
                comment_send("tom", "two"),
                comment_send("tom", "three"),
            ]
        );
        assert_eq!(forwarded_ids(&world), ["101", "103"]);
        assert_eq!(world.steps_of("comment-dropped"), ["comment-dropped 102"]);
        let said = world.comments();
        assert_eq!(said.len(), 1);
        assert!(said[0].starts_with(&messages::dropped_comment(
            REPO,
            ISSUE.into(),
            "102",
            messages::CommentDropReason::Refused
        )));
    }

    #[test]
    fn a_refused_comment_followed_by_a_sendable_edit_sends_the_edit() {
        let world = forwarding();
        instructor_activity(&world);
        world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
        allow(&world, 1);
        assert_eq!(forward_in(&world), outcome(0, true));
        assert_eq!(
            world.sends(),
            vec![comment_send("tom", "one"), body_send("tom", "new")]
        );
        assert_eq!(world.comments().len(), 1);
        assert_eq!(world.steps_of("comment-dropped"), ["comment-dropped 101"]);
        assert!(
            world
                .steps()
                .contains(&format!("body-edit-forwarded {EDITED}"))
        );
    }

    #[test]
    fn a_call_whose_every_send_was_refused_sends_nothing_and_tells_the_issue_of_each() {
        let world = forwarding();
        instructor_activity(&world);
        world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
        world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
        assert_eq!(forward_in(&world), outcome(0, false));
        assert_eq!(world.comments().len(), 2);
        assert_eq!(
            world.steps_of("comment-dropped").len() + world.steps_of("body-edit-dropped").len(),
            2
        );
        let count = world.count();
        assert_eq!(forward_in(&world), outcome(0, false));
        assert_eq!(world.count(), count);
    }

    #[test]
    fn a_crash_before_the_notice_says_it_on_the_next_call_and_the_step_comes_after_the_comment() {
        let world = forwarding();
        world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
        script(&world, vec![bare_comment("101", "tom", "one")], None);
        world.rig.fake.fail(Op::CreateIssueComment, 1);
        assert!(forward(&world.ctx(), &world.run).is_err());
        assert!(world.steps_of("comment-dropped").is_empty());
        assert!(world.comments().is_empty());
        world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
        assert_eq!(forward_in(&world), outcome(0, false));
        assert_eq!(world.comments().len(), 1);
        assert_eq!(world.steps_of("comment-dropped"), ["comment-dropped 101"]);
        let world = forwarding();
        world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
        world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
        script(&world, vec![bare_comment("101", "tom", "one")], None);
        world.rig.fake.lose(Op::CreateIssueComment, 1);
        assert!(forward(&world.ctx(), &world.run).is_err());
        assert_eq!(world.comments().len(), 1, "the comment landed");
        assert!(world.steps_of("comment-dropped").is_empty());
        assert_eq!(forward_in(&world), outcome(0, false));
        assert_eq!(world.steps_of("comment-dropped"), ["comment-dropped 101"]);
    }

    #[test]
    fn a_transport_failure_after_a_refusal_still_stops_the_call_and_the_refused_item_is_told_next_time()
     {
        let world = forwarding();
        script(
            &world,
            vec![
                bare_comment("101", "tom", "one"),
                bare_comment("102", "tom", "two"),
            ],
            None,
        );
        world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
        world.rig.worker.on_send(Err(SendRefused::Failed {
            reason: "timed out".into(),
            prompts: None,
        }));
        assert!(forward(&world.ctx(), &world.run).is_err());
        assert!(world.comments().is_empty(), "nothing was told yet");
        assert!(world.steps_of("comment-dropped").is_empty());
        allow(&world, 1);
        assert_eq!(forward_in(&world), outcome(1, false));
        assert_eq!(forwarded_ids(&world), ["102"]);
        assert!(world.comments().is_empty());
        world.rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
        assert_eq!(forward_in(&world), outcome(0, false));
        assert_eq!(world.steps_of("comment-dropped"), ["comment-dropped 101"]);
        assert_eq!(world.comments().len(), 1);
    }

    #[test]
    fn a_session_that_is_not_idle_when_the_worker_looks_is_tried_again_next_pass() {
        let world = forwarding();
        script(&world, vec![bare_comment("101", "tom", "one")], None);
        world.rig.worker.on_send(Err(SendRefused::NotIdle));
        let step = forward_in(&world);
        assert_eq!(
            step,
            ForwardStep {
                held_back: true,
                ..outcome(0, false)
            }
        );
        assert!(forwarded_ids(&world).is_empty());
        allow(&world, 1);
        assert_eq!(forward_in(&world), outcome(1, false));
    }
}
#[test]
fn the_feedback_round_reader_ignores_the_machine_steps_of_a_resume() {
    let (a, b, w) = (0xa, 0xb, 0xc);
    let id = |n: u128| uuid::Uuid::from_u128(n);
    let rig = Rig::on_fake();
    let run = run_id(1);
    rig.write(
        &run,
        Event::FeedbackRelaunching {
            n: 1,
            branch: BRANCH.into(),
            items: vec!["review:11".into()],
            left: vec![],
            message: "m".into(),
        },
    );
    rig.step(&run, &format!("feedback-machine 1 {}", id(a)));
    rig.step(&run, &format!("feedback-workspace 1 {}", id(w)));
    rig.step(&run, &format!("resume-machine 1 {}", id(b)));
    rig.step(&run, &format!("resume-machine-given-up 1 {}", id(b)));
    let round = Round::read(&rig.events(&run)).unwrap();
    assert_eq!(round.target, Some(Target::Machine(MachineId(id(a)))));
    assert_eq!(round.workspace, Some(WorkspaceId(id(w))));
}

mod typed_round_step {
    use super::*;
    use crate::factory::ledger::steps::round_forms::{ACCEPTED, LENIENT, REJECTED};
    use crate::factory::ledger::testing::run;

    const M0: &str = "00000000-0000-0000-0000-0000000000a0";
    const W0: &str = "00000000-0000-0000-0000-0000000000b0";
    const KS: &[u32] = &[0, 1, 2, 5, u32::MAX];
    const READ_BY_THE_ROUND: &[&str] = &[
        "RoundArchiving",
        "RoundArchiveAsked",
        "RoundMachine",
        "RoundMachineGivenUp",
        "RoundRequested",
        "RoundWorkspace",
        "RoundEndingSessions",
        "RoundSending",
    ];

    fn event(name: &str, data: Value) -> RunEvent {
        RunEvent {
            run: run(8),
            generation: 1,
            ts: String::new(),
            ms: 7,
            event: name.into(),
            data,
            cause: None,
        }
    }

    fn event_of(text: &str) -> RunEvent {
        let event = event("step_changed", json!({ "step": text }));
        assert_eq!(step_text(&event).as_deref(), Some(text));
        event
    }

    fn accepted() -> impl Iterator<Item = &'static (&'static str, &'static str)> {
        ACCEPTED.iter().chain(LENIENT)
    }

    fn count_of(text: &str) -> u32 {
        text.split(' ').nth(1).unwrap().parse().unwrap()
    }

    fn primed(n: u32) -> Vec<RunEvent> {
        vec![
            event(
                names::FEEDBACK_RELAUNCHING,
                json!({ "n": n, "branch": "fac/8-1", "items": [], "message": "Look again." }),
            ),
            event_of(&format!("feedback-machine {n} {M0}")),
            event_of(&format!("feedback-workspace {n} {W0}")),
        ]
    }

    fn round_after(n: u32, text: &str) -> String {
        let mut events = primed(n);
        events.push(event_of(text));
        format!("{:?}", Round::read(&events).unwrap())
    }

    fn round_of(n: u32) -> String {
        format!("{:?}", Round::read(&primed(n)).unwrap())
    }

    #[test]
    fn a_newest_round_line_that_does_not_decode_leaves_no_round_to_read() {
        let mut events = primed(1);
        events.push(event(names::FEEDBACK_RELAUNCHING, json!({ "n": 2 })));
        assert!(Round::read(&events).is_none());
    }

    #[test]
    fn a_second_decision_line_keeps_the_round_read_from_its_first() {
        let mut events = primed(1);
        events.push(primed(1).remove(0));
        assert_eq!(format!("{:?}", Round::read(&events).unwrap()), round_of(1));
    }

    #[test]
    fn an_accepted_round_step_of_a_feedback_round_is_read_by_its_round() {
        let mut read = 0;
        for (variant, text) in accepted() {
            if !READ_BY_THE_ROUND.contains(variant) || !text.starts_with("feedback-") {
                continue;
            }
            let n = count_of(text);
            assert_ne!(round_after(n, text), round_of(n), "{text:?}");
            read += 1;
        }
        assert!(read > 0);
    }

    #[test]
    fn an_accepted_round_step_of_another_count_is_not_read_by_a_feedback_round() {
        let mut passed = 0;
        for (variant, text) in accepted() {
            if !READ_BY_THE_ROUND.contains(variant) || !text.starts_with("feedback-") {
                continue;
            }
            let other = count_of(text).wrapping_add(1);
            assert_eq!(round_after(other, text), round_of(other), "{text:?}");
            passed += 1;
        }
        assert!(passed > 0);
    }

    #[test]
    fn a_round_step_of_a_resume_is_not_read_by_a_feedback_round() {
        let mut passed = 0;
        for (variant, text) in accepted() {
            if !READ_BY_THE_ROUND.contains(variant) || !text.starts_with("resume-") {
                continue;
            }
            let n = count_of(text);
            assert_eq!(round_after(n, text), round_of(n), "{text:?}");
            passed += 1;
        }
        assert!(passed > 0);
    }

    #[test]
    fn a_rejected_step_is_not_read_by_a_feedback_round_of_any_number() {
        assert!(!REJECTED.is_empty());
        for (_, text) in REJECTED {
            for &n in KS {
                assert_eq!(round_after(n, text), round_of(n), "{text:?} {n}");
            }
        }
    }

    #[test]
    fn an_accepted_feedback_read_step_is_the_newest_read() {
        let mut read = 0;
        for (variant, text) in accepted() {
            if *variant != "FeedbackRead" {
                continue;
            }
            let parts: Vec<&str> = text.split(' ').collect();
            let log = ReadLog::read(&[event_of(text)]);
            assert_eq!(
                log.last,
                Some((parts[1].parse().unwrap(), parts[2].parse().unwrap())),
                "{text:?}"
            );
            assert_eq!(log.found, parts.get(3) == Some(&"found"), "{text:?}");
            assert_eq!(
                log.clean,
                (parts.get(3) == Some(&"clean")).then_some(7),
                "{text:?}"
            );
            read += 1;
        }
        assert!(read > 0);
    }

    #[test]
    fn a_rejected_step_and_any_other_round_step_is_no_read() {
        for (variant, text) in ACCEPTED.iter().chain(LENIENT).chain(REJECTED) {
            if *variant == "FeedbackRead" && !REJECTED.contains(&(*variant, *text)) {
                continue;
            }
            let log = ReadLog::read(&[event_of(text)]);
            assert_eq!(log.last, None, "{text:?}");
            assert!(!log.found, "{text:?}");
            assert_eq!(log.clean, None, "{text:?}");
        }
    }

    #[test]
    fn a_conflict_request_that_failed_is_tried_at_once_after_a_takeover() {
        let log = ReadLog::read(&[event_of("feedback-read 1 60000")]);
        assert!(log.backs_off(1, 60_000));
        assert!(log.backs_off(1, 119_999));
        assert!(!log.backs_off(1, 120_000));
        assert!(!log.backs_off(2, 60_000));
        assert!(!log.backs_off(1, 0));
    }

    #[test]
    fn a_read_that_works_clears_the_failures_before_it() {
        let failed = event_of("feedback-read 1 0");
        let worked = event_of("feedback-read 1 0 clean");
        let twice = [failed.clone(), failed.clone()];
        assert!(ReadLog::read(&twice).backs_off(1, 119_999));
        let cleared = [
            failed.clone(),
            failed.clone(),
            worked.clone(),
            worked.clone(),
        ];
        assert!(!ReadLog::read(&cleared).backs_off(1, 0));
        let again = [&cleared[..], &[failed]].concat();
        assert!(!ReadLog::read(&again).backs_off(1, 60_000));
    }
}

mod found_feedback_is_owed_a_round {
    use super::*;

    fn waits_after(steps: &[&str]) -> bool {
        let world = World::after(steps);
        waiting(&world.events())
    }

    #[test]
    fn a_found_read_waits_until_a_read_finds_nothing() {
        let found = "feedback-read 1 0 found";
        let failed = "feedback-read 1 600000";
        assert!(!waits_after(&[failed]));
        assert!(waits_after(&[found]));
        assert!(waits_after(&[found, failed]));
        assert!(waits_after(&[found, failed, "feedback-read 1 1200000"]));
        assert!(!waits_after(&[found, "feedback-read 1 600000 clean"]));
        assert!(!waits_after(&[
            found,
            failed,
            "feedback-read 1 1200000 clean"
        ]));
    }

    #[test]
    fn the_round_that_was_decided_settles_the_read_that_found_it() {
        let mut world = World::reviewed();
        let mut none_free = slots(0);
        let step = world
            .try_pass(&mut none_free, &mut Reserved::default())
            .unwrap();
        assert!(matches!(step, FeedbackStep::Waiting { .. }), "{step:?}");
        assert!(waiting(&world.events()));
        world.round();
        world.pad(100);
        passed_gate(&world.rig, &world.run);
        world.rig.moved(&world.run, State::Building, State::PrOpen);
        assert_eq!(world.seen().state, Some(State::PrOpen));
        assert!(!waiting(&world.events()));
    }

    #[test]
    fn a_failed_read_after_a_found_one_is_not_made_again_before_the_next_is_due() {
        let world = World::reviewed();
        let mut none_free = slots(0);
        world
            .try_pass(&mut none_free, &mut Reserved::default())
            .unwrap();
        world.wait(TEN_MINUTES);
        world.fail_at(world.counted(), false);
        assert!(world.try_go().is_err());
        assert!(waiting(&world.events()));
        world.forget_reads();
        assert_eq!(world.go(), FeedbackStep::None);
        assert!(world.reads().is_empty());
        world.wait(TEN_MINUTES);
        assert!(matches!(world.go(), FeedbackStep::Decided { items: 1, .. }));
    }

    #[test]
    fn a_round_that_fails_to_start_after_its_read_is_still_owed() {
        for fails in [Op::PullRequest, Op::Issue] {
            for waited in [true, false] {
                let world = World::reviewed();
                if waited {
                    no_slot_free(&world);
                }
                world.rig.fake.fail(fails, 1);
                assert!(world.try_go().is_err(), "{fails:?} {waited}");
                assert!(world.decisions().is_empty(), "{fails:?} {waited}");
                assert!(waiting(&world.events()), "{fails:?} {waited}");
                assert_eq!(world.go(), FeedbackStep::None, "{fails:?} {waited}");
                world.wait(TEN_MINUTES);
                assert!(
                    matches!(world.go(), FeedbackStep::Decided { items: 1, .. }),
                    "{fails:?} {waited}"
                );
            }
        }
    }

    fn no_slot_free(world: &World) {
        let step = world
            .try_pass(&mut slots(0), &mut Reserved::default())
            .unwrap();
        assert!(matches!(step, FeedbackStep::Waiting { .. }), "{step:?}");
    }

    fn found_then_lost(fails: Op, waited: bool) -> World {
        let world = World::reviewed();
        if waited {
            no_slot_free(&world);
        }
        if fails == Op::PrFeedback {
            world.wait(TEN_MINUTES);
        }
        world.rig.fake.fail(fails, 1);
        assert!(world.try_go().is_err(), "{fails:?}");
        world.rig.step(&world.run, "resolve-conflicts-asked");
        world.wait(ONE_MINUTE);
        world
    }

    #[test]
    fn a_conflict_round_carries_the_feedback_a_failed_read_left_owed() {
        for (fails, waited) in [
            (Op::PrFeedback, true),
            (Op::PullRequest, true),
            (Op::Issue, true),
            (Op::PrFeedback, false),
            (Op::PullRequest, false),
            (Op::Issue, false),
        ] {
            let world = found_then_lost(fails, waited);
            assert!(
                matches!(world.go(), FeedbackStep::Decided { items: 2, .. }),
                "{fails:?} {waited}"
            );
            let decisions = world.decisions();
            let items = decisions[0]["items"].as_array().unwrap();
            assert_eq!(items[0], "resolve-conflicts", "{fails:?} {waited}");
            assert!(
                items[1].as_str().unwrap().starts_with("review:"),
                "{items:?}"
            );
        }
    }

    #[test]
    fn no_conflict_round_starts_while_the_owed_feedback_cannot_be_read() {
        let world = found_then_lost(Op::PrFeedback, true);
        world.rig.fake.fail(Op::PrFeedback, 1);
        assert!(world.try_go().is_err());
        assert!(world.decisions().is_empty());
        assert!(waiting(&world.events()));
        world.wait(2 * ONE_MINUTE);
        assert!(matches!(world.go(), FeedbackStep::Decided { items: 2, .. }));
    }

    fn commented_on_between_reads() -> World {
        let world = World::new();
        assert_eq!(world.go(), FeedbackStep::None);
        assert_eq!(world.steps_of("feedback-read"), ["feedback-read 1 0 clean"]);
        world.wait(Duration::from_secs(60));
        let reached = world.seen().pr_open_reached_ms.unwrap();
        let wrote = pr_comment(9, &second_before(reached + 5_000), "Rename it, please.");
        world.set_feedback(vec![wrote]);
        world.rig.step(&world.run, "resolve-conflicts-asked");
        world
    }

    #[test]
    fn a_conflict_round_between_two_reads_carries_a_comment_not_read_yet() {
        let world = commented_on_between_reads();
        assert!(matches!(world.go(), FeedbackStep::Decided { items: 2, .. }));
        assert_eq!(
            world.decisions()[0]["items"],
            json!(["resolve-conflicts", "pr-comment:9"])
        );
    }

    #[test]
    fn no_conflict_round_starts_between_two_reads_while_the_feedback_cannot_be_read() {
        let world = commented_on_between_reads();
        world.rig.fake.fail(Op::PrFeedback, 1);
        assert!(world.try_go().is_err());
        assert!(world.decisions().is_empty());
        assert!(waiting(&world.events()));
        world.wait(ONE_MINUTE);
        assert!(matches!(world.go(), FeedbackStep::Decided { items: 2, .. }));
    }

    const EVERY_PASS: Duration = Duration::from_secs(10);

    fn asked_while_failing(fails: Op, times: usize, commented: bool) -> World {
        let world = if commented {
            commented_on_between_reads()
        } else {
            let world = World::new();
            assert_eq!(world.go(), FeedbackStep::None);
            world.wait(ONE_MINUTE);
            world.rig.step(&world.run, "resolve-conflicts-asked");
            world
        };
        world.rig.fake.fail(fails, times);
        world
    }

    fn failures_in(world: &World, time: Duration) -> Vec<u64> {
        let mut failed = Vec::new();
        for pass in 0..time.as_secs() / EVERY_PASS.as_secs() {
            match world.try_go() {
                Err(_) => failed.push(pass * EVERY_PASS.as_secs()),
                Ok(step) => assert_eq!(step, FeedbackStep::None),
            }
            world.wait(EVERY_PASS);
        }
        failed
    }

    #[test]
    fn a_conflict_request_that_keeps_failing_is_tried_less_and_less_often() {
        for (fails, commented) in [
            (Op::PrFeedback, true),
            (Op::PrFeedback, false),
            (Op::PullRequest, true),
            (Op::PullRequest, false),
            (Op::Issue, true),
            (Op::Issue, false),
            (Op::BranchTip, false),
        ] {
            let world = asked_while_failing(fails, 1000, commented);
            let failed = failures_in(&world, Duration::from_secs(3600));
            assert_eq!(
                failed,
                [0, 60, 180, 420, 900, 1500, 2100, 2700, 3300],
                "{fails:?} {commented}"
            );
            let lines = world.steps_of("feedback-read").len();
            assert!(
                lines <= 1 + 2 * failed.len(),
                "{fails:?} {commented} {lines}"
            );
            assert!(waiting(&world.events()), "{fails:?} {commented}");
        }
    }

    #[test]
    fn a_conflict_request_starts_its_round_on_the_first_try_that_works() {
        for (fails, commented, started_on) in [
            (Op::PrFeedback, true, 2),
            (Op::PullRequest, true, 2),
            (Op::Issue, true, 2),
            (Op::BranchTip, false, 1),
        ] {
            let world = asked_while_failing(fails, 2, commented);
            assert_eq!(failures_in(&world, 3 * ONE_MINUTE), [0, 60], "{fails:?}");
            assert!(
                matches!(world.go(), FeedbackStep::Decided { items, .. } if items == started_on),
                "{fails:?}"
            );
        }
    }

    #[test]
    fn a_decided_round_leaves_the_next_read_to_its_interval() {
        let mut world = World::reviewed();
        world.round();
        world.pad(100);
        passed_gate(&world.rig, &world.run);
        world.rig.moved(&world.run, State::Building, State::PrOpen);
        world.forget_reads();
        assert_eq!(world.go(), FeedbackStep::None);
        assert!(world.reads().is_empty());
    }
}

mod feedback_recovery_gaps;

mod feedback_round_after_gate_send_back {
    use foundry_proto::factory::SessionTurn;

    use super::*;
    use crate::factory::runs::{building, resume, stop};
    use crate::sessions::turns::TurnText;

    #[test]
    fn a_gate_send_back_in_a_feedback_round_leaves_building_resume_stop_and_forward_working() {
        let mut world = World::reviewed();
        assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
        world.rig.worker.on_create(Ok(fresh()));
        assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
        world.rig.view = round_view();
        world.rig.worker.on_start_session(Ok(round_session()));
        assert!(matches!(world.go(), FeedbackStep::Started { .. }));
        world.rig.write(
            &world.run,
            Event::PrOpened {
                pr: 12,
                url: URL12.into(),
            },
        );
        world.rig.step(&world.run, "turn-read 1");
        world.rig.step(&world.run, "gate-failing 2 command");
        world.rig.step(&world.run, "gate-sending 2 1");
        world.rig.write(
            &world.run,
            Event::GateSentBack {
                attempt: 2,
                run_ordinal: 1,
            },
        );
        assert_eq!(
            crate::factory::runs::progress::pending_relaunch(&world.seen()),
            None
        );
        assert!(!round_pending(&world.events()));

        world.rig.view = fleet()
            .workspace(workspace_record(m1(), fresh(), "fac/8-1-f1"))
            .session(session_record(
                m1(),
                round_session(),
                fresh(),
                SessionState::Idle,
            ))
            .turn(SessionTurn {
                session: round_session(),
                workspace: fresh(),
                project: project_id(),
                turn: 2,
                prompts: 2,
                question: false,
            })
            .build();
        world.rig.worker.on_turn(Ok(TurnText {
            message: format!("Fixed.\nFACTORY-DONE: {URL12}"),
            question: None,
            api_error: None,
        }));
        world
            .rig
            .fake
            .set_pull(REPO, pull("OPEN", true, BRANCH, "main"));

        assert_eq!(
            stop::reconcile(&world.ctx(), &world.run).unwrap(),
            stop::ReconcileStep::Unchanged
        );
        let fwd = forward(&world.ctx(), &world.run).unwrap();
        assert_ne!(fwd.skipped, Some(Skip::Relaunching));
        let res = resume::advance(&world.ctx(), &world.run).unwrap();
        assert!(
            matches!(&res, resume::ResumeStep::Skipped { reason } if !reason.contains("relaunch")),
            "{res:?}"
        );
        assert_eq!(
            building::advance(&world.ctx(), &world.run).unwrap(),
            building::BuildStep::ReadyForGate {
                pr: 12,
                url: URL12.into(),
            }
        );
    }
}

mod allowed_machines {
    use foundry_proto::factory::ProjectFactory;

    use super::*;

    fn round_with(studio: MachineId, allowed: MachineId) -> FeedbackStep {
        let world = World::reviewed();
        let mut settings = shared();
        settings.machines.push(Machine {
            id: studio,
            name: "studio".into(),
            ..settings.machines[0].clone()
        });
        settings.project_factory.insert(
            world.ctx().project.id,
            ProjectFactory {
                machines: [allowed].into(),
                ..ProjectFactory::default()
            },
        );
        advance(
            &world.ctx(),
            &world.run,
            &settings,
            &mut slots(1),
            &mut Reserved::default(),
        )
        .unwrap()
    }

    #[test]
    fn a_round_that_waits_for_its_allowed_machine_writes_when_the_wait_began() {
        let mut world = World::reviewed();
        world.rig.guard = Box::new(HeldFor::new(8));
        assert!(world.try_go().is_err());
        world.rig.guard = Box::new(crate::factory::worker::AlwaysHeld(1));
        assert_eq!(world.decisions().len(), 1);
        assert!(world.steps_of("feedback-machine").is_empty());
        let mini = MachineId::random();
        let mut settings = shared();
        settings.machines.push(Machine {
            id: mini,
            name: "mini".into(),
            ..settings.machines[0].clone()
        });
        settings.project_factory.insert(
            world.ctx().project.id,
            ProjectFactory {
                machines: [mini].into(),
                ..ProjectFactory::default()
            },
        );
        for _ in 0..2 {
            let waits = advance(
                &world.ctx(),
                &world.run,
                &settings,
                &mut slots(1),
                &mut Reserved::default(),
            )
            .unwrap();
            let FeedbackStep::Waiting { reason } = waits else {
                panic!("{waits:?}");
            };
            assert_eq!(reason, "mini: offline");
        }
        let written = world
            .events()
            .iter()
            .filter(|event| event.data["step"] == "machine-waiting")
            .count();
        assert_eq!(written, 1);
    }

    fn only_m1(world: &World) -> SharedSettings {
        let mut settings = shared();
        settings.project_factory.insert(
            world.ctx().project.id,
            ProjectFactory {
                machines: [m1()].into(),
                ..ProjectFactory::default()
            },
        );
        settings
    }

    fn pass(world: &World, settings: &SharedSettings, free: &mut Slots) -> FeedbackStep {
        advance(
            &world.ctx(),
            &world.run,
            settings,
            free,
            &mut Reserved::default(),
        )
        .unwrap()
    }

    fn written(world: &World, step: &str) -> usize {
        world
            .events()
            .iter()
            .filter(|event| event.data["step"] == step)
            .count()
    }

    fn given_up_with_only_its_machine_allowed() -> (World, SharedSettings) {
        let mut world = World::reviewed();
        let settings = only_m1(&world);
        world.rig.worker.on_create(Ok(fresh()));
        let first = pass(&world, &settings, &mut slots(1));
        assert!(matches!(first, FeedbackStep::Decided { .. }), "{first:?}");
        assert_eq!(
            pass(&world, &settings, &mut slots(1)),
            FeedbackStep::Preparing(Wait::Workspace)
        );
        world.rig.view = StoreView::builder()
            .unreachable(m1(), UNREACHABLE_FOR)
            .build();
        let gives_up = pass(&world, &settings, &mut slots(0));
        assert!(
            matches!(gives_up, FeedbackStep::Waiting { .. }),
            "{gives_up:?}"
        );
        assert_eq!(world.steps_of("feedback-machine-given-up").len(), 1);
        assert_eq!(written(&world, "machine-waiting"), 1);
        (world, settings)
    }

    #[test]
    fn a_round_that_gives_up_its_only_allowed_machine_writes_once_when_the_wait_began() {
        let (world, settings) = given_up_with_only_its_machine_allowed();
        let mut free = slots(1);
        let waits = pass(&world, &settings, &mut free);
        assert!(matches!(waits, FeedbackStep::Waiting { .. }), "{waits:?}");
        assert_eq!(free.runs_free, 1);
        assert_eq!(written(&world, "machine-waiting"), 1);
        assert_eq!(written(&world, "machine-wait-over"), 0);
    }

    #[test]
    fn a_round_that_waited_for_its_allowed_machine_takes_a_run_slot_to_go_on() {
        let (mut world, settings) = given_up_with_only_its_machine_allowed();
        world.rig.view = fleet().build();
        let before = world.count();
        assert_eq!(
            pass(&world, &settings, &mut slots(0)),
            FeedbackStep::Waiting {
                reason: NO_SLOT.into()
            }
        );
        assert_eq!(world.count(), before);
        let mut free = slots(1);
        pass(&world, &settings, &mut free);
        assert_eq!(free.runs_free, 0);
        assert_eq!(world.steps_of("feedback-machine 1 ").len(), 2);
    }

    #[test]
    fn a_round_whose_list_is_cleared_while_it_waits_keeps_the_slot_it_took() {
        let (world, _) = given_up_with_only_its_machine_allowed();
        let mut free = slots(1);
        let waits = pass(&world, &shared(), &mut free);
        assert!(matches!(waits, FeedbackStep::Waiting { .. }), "{waits:?}");
        assert_eq!(free.runs_free, 0);
        assert_eq!(written(&world, "machine-wait-over"), 1);
    }

    #[test]
    fn a_feedback_round_waits_for_an_allowed_machine_though_another_is_free() {
        let studio = MachineId::random();
        assert!(matches!(
            round_with(studio, m1()),
            FeedbackStep::Decided { .. }
        ));
        let waits = round_with(studio, studio);
        assert!(matches!(waits, FeedbackStep::Waiting { .. }), "{waits:?}");
    }
}

mod review_gate_post_ignored;

mod first_build_activity {
    use foundry_proto::factory::RunActivity;

    use super::*;
    use crate::factory::runs::activity::live_activity;

    #[test]
    fn the_events_a_feedback_round_writes_never_read_as_building_before_its_session_is_sent() {
        let mut world = World::reviewed();
        world.round();
        let events = world.events();
        let moved = events
            .iter()
            .rposition(|e| e.event == "state_changed")
            .unwrap();
        assert_eq!(events[moved].data["from"], "pr-open");
        assert_eq!(events[moved].data["to"], "building");
        let launched = events
            .iter()
            .rposition(|e| e.event == "session_launched")
            .unwrap();
        assert!(moved < launched);
        for upto in moved + 1..=launched {
            assert_ne!(
                live_activity(&events[..upto]).0,
                Some(RunActivity::Building),
                "{}",
                events[upto - 1].event
            );
        }
    }
}

mod project_builder {
    use foundry_proto::factory::HubSkill;
    use foundry_proto::messages::BUILDER_SINCE;

    use super::*;

    fn holding_the_skill() -> FleetViewBuilder {
        StoreView::builder()
            .online(m1())
            .speaks(m1(), BUILDER_SINCE)
            .sample(sample(m1(), 0))
            .held(
                m1(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    sandbox: Some(true),
                    hub: Some(vec![HubSkill {
                        name: "acme-build".into(),
                        description: String::new(),
                        alias: None,
                    }]),
                    ..Default::default()
                },
            )
    }

    fn first_line(builder: Option<&str>) -> String {
        let mut world = World::new();
        if let Some(builder) = builder {
            world.rig.step(&world.run, &format!("builder {builder}"));
        }
        world.rig.view = holding_the_skill().build();
        world.rig.step(&world.run, "resolve-conflicts-asked");
        assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
        world.rig.worker.on_create(Ok(fresh()));
        assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
        world.rig.view = holding_the_skill()
            .workspace(workspace_record(m1(), fresh(), "fac/8-1-f1").with(|w| {
                w.branch = BRANCH.into();
                w.setup = Some(setup_terminal());
            }))
            .terminal(terminal_record(TerminalState::Exited, Some(0)))
            .build();
        world.rig.worker.on_start_session(Ok(round_session()));
        assert!(matches!(world.go(), FeedbackStep::Started { .. }));
        assert_eq!(
            world.rig.worker.started_builders(),
            [builder.unwrap_or_default()]
        );
        let Call::StartSession { first, .. } = world.starts().remove(0) else {
            unreachable!()
        };
        first.line
    }

    #[test]
    fn a_round_starts_with_the_skill_its_run_was_claimed_with() {
        let plain = first_line(None);
        assert!(plain.starts_with("/factory-build "), "{plain}");
        assert_eq!(
            first_line(Some("acme-build")),
            plain.replacen("/factory-build ", "/acme-build ", 1)
        );
    }
    #[test]
    fn a_round_waits_when_no_machine_holds_the_skill_its_run_was_claimed_with() {
        let world = World::new();
        world.rig.step(&world.run, "builder acme-build");
        world.rig.step(&world.run, "resolve-conflicts-asked");
        let step = format!("{:?}", world.go());
        assert!(step.contains("no acme-build skill"), "{step}");
        assert!(world.starts().is_empty());
    }
}

mod a_ticket_s_text {
    use super::*;
    use crate::factory::github::Hiding;
    use crate::factory::ledger::steps::QueueSentBack;
    use crate::factory::runs::RUN_READS_BACKSTOP;
    use crate::factory::tests::tickets::{SECTION, TITLE, Tickets, ticket};
    use std::sync::Arc;

    const CUT: &str =
        "[The factory cut this body to fit its message. Read the rest at the address above.]";

    fn labelled(label: &str) -> Tickets {
        Tickets::new(REPO, LOGIN, label, LABELED_AT)
    }

    fn over(mut rig: Rig, tickets: Tickets) -> (World, Arc<Tickets>) {
        let run = RunId::new(REPO, ticket(), 1).unwrap();
        let tickets = Arc::new(tickets);
        rig.tracker = Hiding::new(
            tickets.over(rig.fake.clone()),
            Arc::new(|text: &str| text.to_owned()),
        );
        (World::of(rig, run), tickets)
    }

    fn open(tickets: Tickets) -> (World, Arc<Tickets>) {
        let mut rig = Rig::on_fake();
        rig.view = fleet().build();
        let run = RunId::new(REPO, ticket(), 1).unwrap();
        pr_open_at(&rig, &run, &[], "main", &Target::Machine(m1()));
        over(rig, tickets)
    }

    fn built() -> (World, Arc<Tickets>) {
        let mut rig = Rig::on_fake();
        rig.view = building_view(SessionState::Idle, Some((1, 1)));
        let run = RunId::new(REPO, ticket(), 1).unwrap();
        started(&rig, &run, "main");
        rig.step(&run, "turn-read 1");
        over(rig, labelled("factory:building"))
    }

    fn happened(comments: Vec<Comment>) -> Activity {
        Activity {
            comments,
            body_edit: Some(edit(EDITED, "tom", "EDITED-TEXT")),
            dropped: vec![],
        }
    }

    fn asked(feedback: &str) -> String {
        let (mut world, tickets) = open(labelled("factory:pr-open"));
        tickets.edited();
        let mut said = review(11, "2026-10-04T11:00:00Z");
        feedback.clone_into(&mut said.body);
        world.set_feedback(vec![said]);
        assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
        first_message(&mut world)
    }

    fn first_message(world: &mut World) -> String {
        workspace_ready(world);
        session_s_message(world)
    }

    fn workspace_ready(world: &mut World) {
        world.rig.worker.on_create(Ok(fresh()));
        assert_eq!(world.go(), FeedbackStep::Preparing(Wait::Workspace));
        let Call::Create { request, .. } = world.creates().remove(0) else {
            unreachable!()
        };
        world.rig.view = round_view_in(fresh(), &request.name);
    }

    fn session_s_message(world: &mut World) -> String {
        world.rig.worker.on_start_session(Ok(round_session()));
        assert!(matches!(world.go(), FeedbackStep::Started { .. }));
        let named = world
            .rig
            .ledger
            .read(&world.run)
            .unwrap()
            .into_iter()
            .rev()
            .find_map(
                |event| match Event::from_parts(&event.event, &event.data)? {
                    Event::SessionLaunched { title, .. } => title,
                    _ => None,
                },
            );
        assert_eq!(named.as_deref(), Some(TITLE));
        let Call::StartSession { first, .. } = world.starts().remove(0) else {
            unreachable!()
        };
        first.body.unwrap()
    }

    #[test]
    fn a_feedback_round_gets_the_claimed_text_last_in_its_brief() {
        let body = asked("Please rename it.");
        assert!(body.contains("Please rename it."), "{body}");
        assert!(body.ends_with(&format!("\n\n{SECTION}")), "{body}");
    }

    #[test]
    fn long_feedback_leaves_the_ticket_s_text_whole_and_the_message_within_its_limit() {
        let body = asked(&"🦀".repeat(20_000));
        assert!(body.len() <= messages::BODY_LIMIT, "{}", body.len());
        assert!(body.ends_with(&format!("\n\n{SECTION}")), "{body}");
    }

    #[test]
    fn a_comment_reaches_the_live_session_and_a_body_edit_does_not() {
        let (world, tickets) = built();
        tickets.activity(happened(vec![bare_comment("101", "tom", "one")]));
        allow(&world, 2);
        assert_eq!(forward_in(&world), outcome(1, false));
        assert_eq!(forward_in(&world), outcome(0, false));
        let sent = format!("{:?}", world.rig.worker.calls());
        assert!(sent.contains("one"), "{sent}");
        assert!(!sent.contains("EDITED-TEXT"), "{sent}");
    }

    #[test]
    fn a_body_edit_alone_starts_no_feedback_round_and_a_comment_does() {
        let (world, tickets) = open(labelled("factory:pr-open"));
        tickets.activity(happened(vec![]));
        let step = world.go();
        assert!(!matches!(step, FeedbackStep::Decided { .. }), "{step:?}");
        world.rig.clock.advance(RUN_READS_BACKSTOP);
        tickets.activity(happened(vec![bare_comment("101", "tom", "one")]));
        let step = world.go();
        assert!(
            matches!(step, FeedbackStep::Decided { items: 1, .. }),
            "{step:?}"
        );
    }

    #[test]
    fn a_long_ticket_is_cut_and_the_feedback_and_the_queue_s_words_are_not() {
        let long = "CLAIMED-TEXT ".repeat(messages::BODY_LIMIT / 13);
        for (sent_back, words) in [
            (
                QueueSentBack::Conflict,
                messages::resolve_conflicts_text("main"),
            ),
            (
                QueueSentBack::Checks {
                    names: "lint".into(),
                    run: None,
                },
                messages::queue_checks_text("main", "lint", None),
            ),
        ] {
            let (mut world, _) = open(labelled("factory:pr-open").with_body(&long));
            world.set_feedback(vec![review(11, "2026-10-04T11:00:00Z")]);
            let step = Step::QueueSentBack {
                head: SHA.into(),
                why: sent_back,
            };
            world.rig.step(&world.run, &step.to_string());
            world.rig.step(&world.run, "resolve-conflicts-asked");
            assert!(matches!(world.go(), FeedbackStep::Decided { items: 2, .. }));
            let body = first_message(&mut world);
            assert!(body.len() <= messages::BODY_LIMIT, "{}", body.len());
            assert!(body.contains(&words), "{body}");
            assert!(body.contains("Please rename it."), "{body}");
            assert!(body.contains(CUT), "{body}");
            assert!(body.contains("Do it in Rust."), "{body}");
        }
    }

    #[test]
    fn a_ticket_that_cannot_be_read_holds_the_session_of_a_decided_round_until_it_can() {
        type Fail = fn(&Tickets);
        let fails: [(&str, Fail); 3] = [
            ("the title", |tickets| tickets.fail_text(1)),
            ("the section's text", |tickets| tickets.fail_text_after(1)),
            ("the section's comments", |tickets| tickets.fail_comments(1)),
        ];
        for (what, fail) in fails {
            let (mut world, tickets) = open(labelled("factory:pr-open"));
            world.set_feedback(vec![review(11, "2026-10-04T11:00:00Z")]);
            assert!(matches!(world.go(), FeedbackStep::Decided { .. }));
            workspace_ready(&mut world);
            fail(&tickets);
            assert!(world.try_go().is_err(), "{what}");
            assert!(world.starts().is_empty(), "{what}");
            let body = session_s_message(&mut world);
            assert!(body.ends_with(&format!("\n\n{SECTION}")), "{what}: {body}");
        }
    }

    #[test]
    fn a_ticket_that_cannot_be_read_holds_the_round_until_it_can() {
        for fail in [Tickets::fail_text, Tickets::fail_comments] {
            let (mut world, tickets) = open(labelled("factory:pr-open"));
            world.set_feedback(vec![review(11, "2026-10-04T11:00:00Z")]);
            fail(&tickets, 1);
            assert!(world.try_go().is_err());
            let steps = world.steps();
            assert!(
                !steps.iter().any(|step| {
                    step.starts_with("feedback-requested") || step.starts_with("feedback-sending")
                }),
                "{steps:?}"
            );
            assert!(world.creates().is_empty());
            assert!(world.starts().is_empty());
            world.rig.clock.advance(RUN_READS_BACKSTOP);
            let step = world.go();
            assert!(
                matches!(step, FeedbackStep::Decided { .. }),
                "{step:?} {:?}",
                world.steps()
            );
            let body = first_message(&mut world);
            assert!(body.ends_with(&format!("\n\n{SECTION}")), "{body}");
        }
    }
}
