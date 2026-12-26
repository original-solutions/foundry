use super::*;
use crate::factory::github::fake::FakeMerge;

const REFUSAL: &str = "Resource not accessible by integration";

fn refused_while_it_was_built(refuse: impl Fn(&Queue)) {
    let queue = Queue::with(&[12, 13]);
    refuse(&queue);
    let board = queue.passes(3);
    let steps = queue.steps(12);
    let refused = format!("queue-unbuilt {} 1 refused", head(12));
    assert!(
        steps.iter().any(|step| step.starts_with(&refused)),
        "{steps:?}"
    );
    assert!(!queue.words(12).contains(&"queue-sent-back".to_owned()));
    let card = queue.card(&board, 12);
    assert_eq!(card.state, RunQueueState::Person);
    assert_eq!(keys(&card), ["build-refused:1"]);
    assert_eq!(
        card.holds[0].text,
        format!("GitHub refused to build its candidate: {REFUSAL}")
    );
    assert_eq!(queue.card(&board, 13).state, RunQueueState::Testing);
    assert_eq!(queue.refs(), ["foundry-queue/13-1"]);
}

#[test]
fn a_merge_call_github_refuses_holds_it_and_is_no_conflict() {
    refused_while_it_was_built(|queue| {
        let refused = FakeMerge::Refused(REFUSAL.into());
        queue.rig.fake.put_merge(REPO, TIP, &head(12), refused);
    });
}

#[test]
fn a_commit_call_github_refuses_holds_it_and_is_no_conflict() {
    refused_while_it_was_built(|queue| queue.rig.fake.refuse_commit_tree(REPO, REFUSAL));
}

#[test]
fn a_build_github_never_answers_is_tried_a_few_times_then_waits_for_a_person() {
    let queue = Queue::with(&[12, 13]);
    queue
        .rig
        .fake
        .put_merge(REPO, TIP, &head(12), FakeMerge::NoAnswer);
    let merges = || queue.calls(Op::MergeIntoQueueRef).len();
    for _ in 0..5 {
        queue.try_pass().unwrap();
    }
    assert_eq!(merges(), 2);
    queue.later(2 * MINUTE);
    queue.try_pass().unwrap();
    queue.try_pass().unwrap();
    assert_eq!(merges(), 3);
    for _ in 0..4 {
        queue.later(2 * MINUTE);
        queue.try_pass().unwrap();
    }
    let board = queue.passes(3);
    let card = queue.card(&board, 12);
    assert_eq!(card.state, RunQueueState::Person, "{:?}", queue.steps(12));
    assert!(keys(&card)[0].starts_with("build-refused:"), "{card:?}");
    assert_eq!(queue.card(&board, 13).state, RunQueueState::Testing);
    let asked = merges();
    queue.passes(3);
    assert_eq!(merges(), asked);
}

#[test]
fn a_branch_that_cannot_be_deleted_keeps_no_other_from_being_deleted() {
    let queue = Queue::with(&[12, 13]);
    queue.passes(2);
    queue.head_says(12, CheckState::Pending);
    queue.head_says(13, CheckState::Pending);
    queue.rig.fake.fail(Op::DeleteQueueRef, 1);
    queue.try_pass().unwrap();
    assert_eq!(queue.refs(), ["foundry-queue/12-1"]);
    assert_eq!(queue.last_step(13), format!("queue-cleared {} 1", head(13)));
}

#[test]
fn one_that_stepped_out_stays_out_while_its_checks_cannot_be_read() {
    let queue = Queue::with(&[12, 13]);
    queue.passes(2);
    queue.candidate_says(12, "running");
    queue.candidate_says(13, "failure");
    queue.pass();
    queue.candidate_says(13, "failure");
    queue.passes(2);
    let before = queue.steps(13);
    assert!(
        queue.words(13).contains(&"queue-stepped-out".to_owned()),
        "{before:?}"
    );
    let commit = queue.built(13).unwrap().1;
    let start = queue.rig.fake.calls().len();
    queue.pass();
    let calls = queue.rig.fake.calls();
    let read = calls[start..]
        .iter()
        .position(|(op, text)| *op == Op::RefChecks && text.contains(&commit));
    let read = read.unwrap_or_else(|| panic!("{:?}", &calls[start..]));
    queue.rig.fake.fail_at(calls.len() + read, false);
    let board = queue.try_pass().unwrap();
    let failed = queue.rig.fake.calls()[calls.len() + read].clone();
    assert!(
        failed.0 == Op::RefChecks && failed.1.contains(&commit),
        "{failed:?}"
    );
    assert_eq!(queue.steps(13), before, "{board:?}");
    queue.pass();
    assert_eq!(queue.steps(13), before);
}

fn no_answer(queue: &Queue, op: Op) -> QueueLine {
    queue.rig.fake.fail(op, 1);
    queue.try_pass().unwrap().line.unwrap()
}

#[test]
fn a_pass_github_does_not_answer_says_so_on_the_board() {
    let queue = Queue::with(&[12]);
    assert_eq!(queue.passes(2).line, None);
    let unread = "the default branch's tip could not be read";
    let waiting = "Waiting for GitHub to answer";
    for (op, said) in [(Op::BranchTip, unread), (Op::RefChecks, waiting)] {
        let line = no_answer(&queue, op);
        assert_eq!(line.line.as_deref(), Some(said));
        assert!(!line.try_again);
        assert_eq!(queue.pass().line, None);
    }
}

#[test]
fn a_pass_github_does_not_answer_keeps_the_line_of_a_stopped_queue() {
    let queue = board_lines::stopped_queue();
    let said = Some(board_lines::NEVER_RAN);
    for op in [Op::BranchTip, Op::RefChecks] {
        let line = no_answer(&queue, op);
        assert_eq!((line.line.as_deref(), line.try_again), (said, true));
    }
}

const WAITS: &str = "Waiting for GitHub to answer";

fn never_builds() -> Queue {
    let queue = Queue::with(&[12]);
    let silent = FakeMerge::NoAnswer;
    queue.rig.fake.put_merge(REPO, TIP, &head(12), silent);
    queue
}

fn said(board: Board) -> (Option<String>, bool) {
    board
        .line
        .map_or((None, false), |line| (line.line, line.try_again))
}

#[test]
fn a_build_github_never_answers_says_so_on_every_pass_between_the_tries() {
    let queue = never_builds();
    for pass in 0..6 {
        let board = queue.try_pass().unwrap();
        assert_eq!(said(board), (Some(WAITS.into()), false), "pass {pass}");
    }
    assert_eq!(queue.calls(Op::MergeIntoQueueRef).len(), 2);
}

#[test]
fn one_whose_state_github_does_not_give_says_so_on_the_board() {
    let queue = Queue::with(&[12, 13]);
    assert_eq!(queue.passes(2).line, None);
    let line = no_answer(&queue, Op::HasPullLabel);
    assert_eq!(line.line.as_deref(), Some(WAITS));
    assert_eq!(queue.pass().line, None);
}

#[test]
fn time_with_no_try_does_not_count_towards_giving_up_on_a_build() {
    let queue = never_builds();
    queue.try_pass().unwrap();
    for _ in 0..3 {
        queue.later(30 * MINUTE);
        let board = queue.try_pass().unwrap();
        assert_eq!(queue.card(&board, 12).state, RunQueueState::Testing);
    }
    let steps = queue.steps(12);
    assert!(
        !steps.iter().any(|step| step.starts_with("queue-unbuilt")),
        "{steps:?}"
    );
}

#[test]
fn one_that_left_and_joined_again_gets_every_try_of_a_build_again() {
    let queue = never_builds();
    queue.try_pass().unwrap();
    for _ in 0..4 {
        queue.later(2 * MINUTE);
        queue.try_pass().unwrap();
    }
    queue.head_says(12, CheckState::Pending);
    queue.later(2 * MINUTE);
    queue.try_pass().unwrap();
    let words = queue.words(12);
    assert!(words.contains(&"queue-left".to_owned()), "{words:?}");
    queue.head_says(12, CheckState::Passed);
    for _ in 0..3 {
        queue.later(2 * MINUTE);
        queue.try_pass().unwrap();
    }
    let steps = queue.steps(12);
    assert!(
        !steps.iter().any(|step| step.starts_with("queue-unbuilt")),
        "{steps:?}"
    );
}

fn tip_unanswered(queue: &Queue) -> (Option<String>, bool) {
    let fake = &queue.rig.fake;
    let start = fake.calls().len();
    queue.pass();
    let calls = fake.calls();
    let read = calls[start..]
        .iter()
        .position(|(op, text)| *op == Op::RefChecks && text.contains(TIP))
        .unwrap();
    fake.fail_at(calls.len() + read, false);
    said(queue.try_pass().unwrap())
}

#[test]
fn a_pass_that_cannot_read_the_tip_says_so_on_the_board() {
    let queue = Queue::with(&[12, 13]);
    queue.main_says(TIP, "running");
    queue.passes(2);
    assert_eq!(tip_unanswered(&queue), (Some(WAITS.into()), false));
    assert_eq!(queue.pass().line, None);
}

#[test]
fn a_pass_that_cannot_read_the_tip_keeps_the_line_of_a_stopped_queue() {
    let mut queue = board_lines::stopped_queue();
    queue.main_says(TIP, "running");
    queue.restart();
    let stopped = board_lines::NEVER_RAN;
    assert_eq!(tip_unanswered(&queue), (Some(stopped.into()), true));
}

pub(super) fn in_the_store(queue: &Queue, statement: &str) {
    rusqlite::Connection::open(queue.rig._dir.path().join("foundry.db"))
        .unwrap()
        .execute_batch(statement)
        .unwrap();
}

#[test]
fn a_pass_that_cannot_read_the_queues_own_record_says_it_did_not_finish() {
    let queue = Queue::with(&[12, 13]);
    queue.passes(2);
    in_the_store(&queue, "ALTER TABLE factory_records RENAME TO kept_away");
    let board = queue.try_pass().unwrap();
    let did_not = "Waiting: the last pass could not finish";
    assert_eq!(said(board), (Some(did_not.into()), false));
    in_the_store(&queue, "ALTER TABLE kept_away RENAME TO factory_records");
    assert_eq!(queue.pass().line, None);
}

#[test]
fn a_pass_that_cannot_read_the_ledgers_says_it_did_not_finish() {
    let mut queue = Queue::with(&[12, 13]);
    queue.passes(2);
    queue.ends(&run_of(12, 1));
    queue.restart();
    in_the_store(&queue, "DROP INDEX factory_records_run_event_name");
    let board = queue.try_pass().unwrap();
    let did_not = "Waiting: the last pass could not finish";
    assert_eq!(said(board), (Some(did_not.into()), false));
}

#[test]
fn a_branch_of_an_ended_run_that_is_not_deleted_is_deleted_on_the_next_pass() {
    let queue = Queue::with(&[12, 13]);
    queue.passes(2);
    queue.ends(&run_of(12, 1));
    queue.ends(&run_of(13, 1));
    queue.rig.fake.fail(Op::DeleteQueueRef, 1);
    queue.try_pass().unwrap();
    assert_eq!(queue.refs(), ["foundry-queue/12-1"]);
    queue.pass();
    assert_eq!(queue.refs(), Vec::<String>::new());
}
