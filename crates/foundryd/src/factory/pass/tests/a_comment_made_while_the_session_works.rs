use std::sync::atomic::AtomicU64;

use super::a_comment_made_while_the_gate_waits::{
    Honouring, events_named, github_time, pass_with, said_of,
};
use super::following_a_building_run::building_with_report;
use super::*;
use crate::factory::github::read::{BodyEdit, Comment};
use crate::factory::runs::progress::UNREACHABLE_FOR;
use crate::factory::worker::FleetViewBuilder;
use crate::wall::system_ms;

const GATE_ASKED: [&str; 9] = [
    "gate-queued",
    "gate-waiting",
    "gate-requested",
    "gate-session-requested",
    "ci-waiting",
    "checks-waiting",
    "review-requested",
    "review-session-requested",
    "council-requested",
];

struct Building {
    rig: Rig,
    run: RunId,
    tracker: Honouring,
    now: Arc<AtomicU64>,
    t0: u64,
    moves: AtomicU64,
}

fn reported() -> String {
    format!("Done.\nFACTORY-DONE: https://github.com/{REPO}/pull/12")
}

impl Building {
    fn new() -> Self {
        let t0 = system_ms();
        let now = Arc::new(AtomicU64::new(t0));
        let mut rig = Rig::new();
        let wall = now.clone();
        rig.ledger = rig
            .ledger
            .at(1)
            .with_wall(Arc::new(move || wall.load(Ordering::SeqCst)));
        let run = building_with_report(&mut rig);
        rig.hub.lock().pulls.insert(12, "fac/5-1".into());
        let tracker = Honouring::over(rig.hub.clone());
        Self {
            rig,
            run,
            tracker,
            now,
            t0,
            moves: AtomicU64::new(0),
        }
    }

    fn is(&mut self, state: SessionState, turn: u64, prompts: u64) {
        self.seen_over(StoreView::builder(), state, turn, prompts);
    }

    fn is_away(&mut self, away: Duration, turn: u64, prompts: u64) {
        let away = StoreView::builder().unreachable(builder_machine(), away);
        self.seen_over(away, SessionState::Unreachable, turn, prompts);
    }

    fn seen_over(&mut self, view: FleetViewBuilder, state: SessionState, turn: u64, prompts: u64) {
        let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
        let session = SessionId(uuid::Uuid::from_u128(0x56));
        let view = match state {
            SessionState::Unreachable => view,
            _ => view.online(builder_machine()),
        };
        self.rig.view = view
            .online(me())
            .sample(sample(builder_machine(), 1))
            .held(builder_machine(), builder_held())
            .workspace(workspace_record(builder_machine(), workspace, "fac/5-1"))
            .session(session_record(builder_machine(), session, workspace, state).at(2 + prompts))
            .turn(SessionTurn {
                session,
                workspace,
                project: project_id(),
                turn,
                prompts,
                question: false,
            })
            .build();
    }

    fn says(&self, message: &str) {
        self.rig.worker.inner.on_turn(Ok(TurnText {
            message: message.into(),
            question: None,
            api_error: None,
        }));
    }

    fn answers(&mut self, turn: u64, message: &str) {
        self.is(SessionState::Idle, turn, turn);
        self.says(message);
    }

    fn moved(&self) {
        let moves = self.moves.fetch_add(1, Ordering::SeqCst);
        let at = self.now.load(Ordering::SeqCst) + 10_000 + moves * 1_000;
        self.rig
            .hub
            .edit(5, |issue| issue.updated_at = github_time(at));
        self.rig.clock.advance(crate::factory::pass::SNAPSHOT_EVERY);
    }

    fn comments(&self, id: u64, body: &str) {
        self.comments_unseen(id, body);
        self.moved();
    }

    fn comments_unseen(&self, id: u64, body: &str) {
        self.tracker.comments.lock().unwrap().push(Comment {
            id: id.to_string(),
            author: "tom".into(),
            created_at: github_time(self.t0 + 5_000 + id * 1_000),
            body: body.into(),
        });
    }

    fn pass(&mut self) -> String {
        self.now.fetch_add(60_000, Ordering::SeqCst);
        let report = pass_with(&mut self.rig, &self.tracker);
        assert_eq!(report.failed, None, "{report:?}");
        said_of(&report, &self.run).join("; ")
    }

    fn takes_over(&mut self) {
        self.rig.memo = Memo::default();
    }

    fn takes_the_next(&self) {
        self.rig.worker.inner.on_send(Ok(1));
    }

    fn steps(&self) -> Vec<String> {
        events_named(&self.rig, &self.run, "step_changed")
            .iter()
            .filter_map(|data| data["step"].as_str().map(str::to_owned))
            .collect()
    }

    fn asked_for_the_gate(&self) -> Vec<String> {
        self.steps()
            .into_iter()
            .filter(|step| {
                GATE_ASKED
                    .iter()
                    .any(|asked| step.split(' ').next() == Some(asked))
            })
            .collect()
    }

    fn forwarded(&self) -> Vec<String> {
        events_named(&self.rig, &self.run, "comment_forwarded")
            .iter()
            .map(|data| data["comment_id"].as_str().unwrap().to_owned())
            .collect()
    }

    fn sent(&self) -> Vec<String> {
        self.rig
            .worker
            .inner
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                Call::Send { message, .. } => Some(format!("{message:?}")),
                _ => None,
            })
            .collect()
    }

    fn reads_the_issue_in_pr_open_from(&self) -> u64 {
        self.rig
            .ledger
            .write(
                &self.run,
                &Event::StateChanged {
                    from: State::Building,
                    to: State::PrOpen,
                },
                &Cause::new(CauseStep::Gate, "gate-passed"),
            )
            .unwrap();
        read_progress(&self.rig.ledger.read(&self.run).unwrap())
            .pr_open_since
            .unwrap()
    }

    fn after_the_turn_was_read(&self) -> Vec<Call> {
        let calls = self.rig.worker.inner.calls();
        let read = calls
            .iter()
            .position(|call| matches!(call, Call::Turn { .. }))
            .unwrap();
        calls[read + 1..].to_vec()
    }

    fn reported_over_a_comment() -> Self {
        let mut at = Self::new();
        at.is(SessionState::Working, 0, 1);
        at.pass();
        at.comments(1, "use the other rule");
        at.pass();
        assert!(at.sent().is_empty(), "a session at work is not sent to");
        at.answers(1, &reported());
        at
    }

    fn reported_with_a_comment_not_sent() -> Self {
        let mut at = Self::reported_over_a_comment();
        at.rig.worker.inner.on_send(Err(SendRefused::NotIdle));
        at.pass();
        assert_eq!(events_named(&at.rig, &at.run, "pr_opened").len(), 1);
        assert_eq!(at.asked_for_the_gate(), Vec::<String>::new());
        at
    }
}

#[test]
fn is_sent_before_the_gate_of_the_pull_request_that_turn_reported() {
    let mut at = Building::reported_over_a_comment();
    at.takes_the_next();

    let said = at.pass();

    let next = at.after_the_turn_was_read();
    assert!(
        matches!(next.first(), Some(Call::Send { message, .. })
                if format!("{message:?}").contains("use the other rule")),
        "{next:?}"
    );
    assert_eq!(at.asked_for_the_gate(), Vec::<String>::new(), "{said}");
    assert_eq!(at.forwarded(), ["1"]);
    assert!(!said.contains("gate:"), "{said}");
}

#[test]
fn an_edit_of_the_body_is_sent_before_the_gate_too() {
    let mut at = Building::new();
    *at.tracker.body_edit.lock().unwrap() = Some(BodyEdit {
        edited_at: github_time(at.t0 + 8_000),
        editor: "tom".into(),
        body: "the new brief".into(),
    });
    at.moved();
    at.says(&reported());
    at.takes_the_next();

    let said = at.pass();

    assert_eq!(at.sent().len(), 1, "{said}");
    assert!(at.sent()[0].contains("the new brief"), "{:?}", at.sent());
    assert_eq!(at.asked_for_the_gate(), Vec::<String>::new(), "{said}");
}

#[test]
fn the_run_waits_for_the_session_s_answer_and_gates_the_new_report_once() {
    let mut at = Building::reported_over_a_comment();
    at.takes_the_next();
    at.pass();

    at.is(SessionState::Working, 1, 2);
    at.pass();
    assert_eq!(at.asked_for_the_gate(), Vec::<String>::new());

    at.answers(2, &reported());
    let said = at.pass();
    let asked = at.asked_for_the_gate();
    assert_eq!(asked.len(), 1, "{said}: {asked:?}");
    at.pass();
    assert_eq!(at.asked_for_the_gate(), asked);
    assert_eq!(at.sent().len(), 1);
    assert_eq!(events_named(&at.rig, &at.run, "pr_opened").len(), 2);
}

#[test]
fn questions_in_the_session_s_answer_stop_the_run_with_no_gate_made() {
    let mut at = Building::reported_over_a_comment();
    at.takes_the_next();
    at.pass();

    at.answers(2, "1. Which rule?\nFACTORY-STOP: needs-info");
    at.pass();

    assert_eq!(
        events_named(&at.rig, &at.run, "questions_posted").len(),
        1,
        "{:?}",
        at.steps()
    );
    assert_eq!(at.asked_for_the_gate(), Vec::<String>::new());
    at.pass();
    assert_eq!(at.asked_for_the_gate(), Vec::<String>::new());
}

#[test]
fn several_are_sent_in_order_one_a_pass_and_the_gate_waits_for_the_last_answer() {
    let mut at = Building::reported_over_a_comment();
    at.comments(2, "and rename it");
    at.comments(3, "and test it");

    for (turn, id) in [(1, "1"), (2, "2"), (3, "3")] {
        if turn > 1 {
            at.answers(turn, &reported());
        }
        at.takes_the_next();
        at.pass();
        assert_eq!(at.forwarded().last().map(String::as_str), Some(id));
        assert_eq!(at.forwarded().len() as u64, turn);
        assert_eq!(at.asked_for_the_gate(), Vec::<String>::new());
    }
    at.answers(4, &reported());
    at.pass();

    assert_eq!(at.asked_for_the_gate().len(), 1);
    assert_eq!(at.forwarded(), ["1", "2", "3"]);
    assert_eq!(at.sent().len(), 3);
}

#[test]
fn the_send_is_not_a_gate_retry() {
    let mut at = Building::reported_over_a_comment();
    at.takes_the_next();
    at.pass();
    at.answers(2, &reported());
    at.pass();

    assert_eq!(at.sent().len(), 1);
    assert_eq!(at.asked_for_the_gate().len(), 1);
    assert_eq!(
        events_named(&at.rig, &at.run, "gate_sent_back"),
        Vec::<serde_json::Value>::new()
    );
    assert!(
        !at.steps().iter().any(|step| step.contains("sent-back")),
        "{:?}",
        at.steps()
    );
}

#[test]
fn one_the_session_can_never_be_sent_does_not_hold_the_gate_back() {
    let mut at = Building::reported_over_a_comment();
    at.rig
        .worker
        .inner
        .on_send(Err(SendRefused::BodyWithoutPath));

    let said = at.pass();

    assert_eq!(at.forwarded(), Vec::<String>::new());
    assert_eq!(at.asked_for_the_gate().len(), 1, "{said}: {:?}", at.steps());
}

#[test]
fn a_takeover_after_the_send_s_intent_sends_it_and_does_not_gate_the_earlier_report() {
    let mut at = Building::reported_over_a_comment();
    at.rig.worker.inner.on_send(Err(SendRefused::Failed {
        reason: "the machine went away".into(),
        prompts: None,
    }));
    at.pass();
    assert_eq!(at.forwarded(), Vec::<String>::new());
    assert_eq!(at.asked_for_the_gate(), Vec::<String>::new());

    at.takes_over();
    at.takes_the_next();
    at.pass();

    assert_eq!(at.forwarded(), ["1"]);
    assert_eq!(at.asked_for_the_gate(), Vec::<String>::new());
    at.answers(2, &reported());
    at.pass();
    assert_eq!(at.asked_for_the_gate().len(), 1);
    assert_eq!(at.forwarded(), ["1"]);
}

#[test]
fn a_takeover_after_the_send_neither_sends_it_again_nor_gates_the_earlier_report() {
    let mut at = Building::reported_over_a_comment();
    at.rig.worker.inner.on_send(Err(SendRefused::Failed {
        reason: "the answer was lost".into(),
        prompts: None,
    }));
    at.pass();

    at.takes_over();
    at.is(SessionState::Working, 1, 2);
    at.pass();
    assert_eq!(at.sent().len(), 1);
    assert_eq!(at.asked_for_the_gate(), Vec::<String>::new());

    at.answers(2, &reported());
    for _ in 0..3 {
        at.pass();
    }
    assert_eq!(at.sent().len(), 1, "{:?}", at.steps());
    assert_eq!(at.forwarded(), ["1"]);
    assert_eq!(at.asked_for_the_gate().len(), 1);
}

#[test]
fn with_nothing_unsent_the_report_is_gated_in_its_own_pass_with_no_read() {
    let mut at = Building::new();
    at.is(SessionState::Working, 0, 1);
    at.pass();
    let reads = at.tracker.reads.load(Ordering::SeqCst);
    assert_eq!(reads, 1);

    at.answers(1, &reported());
    let said = at.pass();

    assert_eq!(at.asked_for_the_gate().len(), 1, "{said}");
    assert_eq!(at.tracker.reads.load(Ordering::SeqCst), reads);
}

#[test]
fn one_made_after_the_last_snapshot_and_before_the_report_is_read_in_pr_open() {
    let mut at = Building::new();
    at.is(SessionState::Working, 0, 1);
    at.pass();
    at.comments_unseen(1, "use the other rule");
    let made = at.t0 + 6_000;
    at.rig
        .clock
        .advance(crate::factory::pass::SNAPSHOT_EVERY - Duration::from_secs(1));

    at.answers(1, &reported());
    let said = at.pass();
    assert_eq!(at.asked_for_the_gate().len(), 1, "{said}");
    assert_eq!(at.sent(), Vec::<String>::new());

    assert!(at.reads_the_issue_in_pr_open_from() <= made);
}

#[test]
fn one_whose_session_is_away_is_waited_for_and_sent_once_the_session_is_back() {
    let mut at = Building::reported_with_a_comment_not_sent();
    at.is_away(Duration::from_secs(60), 1, 1);
    for _ in 0..3 {
        let said = at.pass();
        assert_eq!(at.asked_for_the_gate(), Vec::<String>::new(), "{said}");
        assert_eq!(at.sent().len(), 1, "{said}");
    }

    at.is(SessionState::Idle, 1, 1);
    at.takes_the_next();
    for _ in 0..3 {
        at.pass();
    }

    assert_eq!(at.sent().len(), 2, "one refused, then one taken");
    assert_eq!(at.forwarded(), ["1"]);
    assert_eq!(at.asked_for_the_gate(), Vec::<String>::new());
}

#[test]
fn one_whose_session_is_away_for_long_leaves_the_gate_and_is_read_in_pr_open() {
    let mut at = Building::reported_with_a_comment_not_sent();
    at.is_away(Duration::from_secs(60), 1, 1);
    at.pass();
    assert_eq!(at.asked_for_the_gate(), Vec::<String>::new());

    at.is_away(UNREACHABLE_FOR, 1, 1);
    let said = at.pass();

    assert!(!said.contains("waits"), "{said}");
    assert_eq!(at.sent().len(), 1);
    assert_eq!(at.forwarded(), Vec::<String>::new());
    assert!(at.reads_the_issue_in_pr_open_from() <= at.t0 + 6_000);
}

#[test]
fn an_edit_of_the_body_whose_session_is_away_for_long_starts_a_round_in_pr_open() {
    let mut at = Building::new();
    let edited_at = github_time(at.t0 + 6_000);
    *at.tracker.body_edit.lock().unwrap() = Some(BodyEdit {
        edited_at: edited_at.clone(),
        editor: "tom".into(),
        body: "the new brief".into(),
    });
    at.moved();
    at.rig.worker.inner.on_send(Err(SendRefused::NotIdle));
    at.answers(1, &reported());
    at.pass();
    assert_eq!(at.asked_for_the_gate(), Vec::<String>::new());
    at.is_away(UNREACHABLE_FOR, 1, 1);
    let said = at.pass();
    assert!(!said.contains("waits"), "{said}");
    assert_eq!(at.sent().len(), 1, "refused, and not tried again");

    assert!(at.reads_the_issue_in_pr_open_from() <= at.t0 + 6_000);
    at.rig
        .hub
        .edit(5, |issue| issue.labels = vec!["factory:pr-open".into()]);
    at.is(SessionState::Idle, 1, 1);
    let said = [at.pass(), at.pass(), at.pass()];

    let rounds = events_named(&at.rig, &at.run, "feedback_relaunching");
    assert!(!rounds.is_empty(), "{said:?}");
    assert!(rounds.iter().all(|round| round["n"] == 1), "{rounds:?}");
    assert_eq!(
        rounds[0]["items"],
        serde_json::json!([format!("issue-body:{edited_at}")])
    );
    let message = rounds[0]["message"].as_str().unwrap();
    assert!(message.contains("the new brief"), "{message}");
}
