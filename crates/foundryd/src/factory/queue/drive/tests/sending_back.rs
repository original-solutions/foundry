use super::*;
use crate::factory::github::fake::FakeMerge;
use crate::factory::ledger::steps::QueueSentBack;
use crate::factory::runs::feedback;

fn two_that_break_together() -> Queue {
    let queue = Queue::with(&[12, 13]);
    queue.passes(2);
    queue.candidate_says(12, "success");
    queue.candidate_says(13, "failure");
    queue.tests_only(|| drop(queue.pass()));
    assert_eq!(queue.built(13).unwrap().0, 2, "{:?}", queue.steps(13));
    queue.candidate_says(13, "failure");
    queue
}

fn sent_back(queue: &Queue, pr: u64) -> Vec<QueueSentBack> {
    queue
        .rig
        .events(&queue.run(pr))
        .iter()
        .filter_map(Step::of)
        .filter_map(|step| match step {
            Step::QueueSentBack { why, .. } => Some(why),
            _ => None,
        })
        .collect()
}

#[test]
fn one_that_fails_on_a_pull_request_ahead_is_not_sent_back_while_that_one_has_not_merged() {
    let queue = two_that_break_together();
    let mut board = Board::default();
    queue.tests_only(|| board = queue.passes(4));
    assert_eq!(sent_back(&queue, 13), []);
    let card = queue.card(&board, 13);
    assert_eq!(card.state, RunQueueState::Waiting);
    assert_eq!(card.holds, []);
    assert_eq!(queue.card(&board, 12).state, RunQueueState::Testing);
    assert!(!queue.words(12).contains(&"queue-left".to_owned()));
}

#[test]
fn one_that_failed_twice_on_a_pull_request_that_then_merged_at_its_candidate_is_sent_back() {
    let queue = two_that_break_together();
    queue.tests_only(|| drop(queue.pass()));
    let landed = queue.merges_at_its_candidate(12);
    queue.ends(&run_of(12, 1));
    let (k, commit, ..) = queue.built(13).unwrap();
    queue.main_says(&landed, "success");
    let board = queue.passes(3);
    assert_eq!(
        sent_back(&queue, 13),
        [QueueSentBack::Checks {
            names: "lint".into(),
            run: Some(run_url(&candidate::branch(13, k))),
        }],
        "{commit} {:?}",
        queue.steps(13)
    );
    let card = queue.card(&board, 13);
    assert_eq!(card.state, RunQueueState::Out);
    assert_eq!(
        card.why.as_deref(),
        Some("a round of feedback or a conflict is waiting")
    );
}

#[test]
fn one_that_fails_twice_on_the_tip_gets_a_round_with_no_press() {
    let queue = Queue::with(&[12]);
    queue.fails_on_the_tip(12);
    assert_eq!(
        sent_back(&queue, 12),
        [QueueSentBack::Checks {
            names: "lint".into(),
            run: Some(run_url("foundry-queue/12-2")),
        }]
    );
    let steps = queue.rig.steps(&run_of(12, 1));
    let back = steps
        .iter()
        .position(|step| step.starts_with("queue-sent-back"))
        .unwrap();
    assert!(
        steps[back + 1].starts_with("resolve-conflicts-asked"),
        "{steps:?}"
    );
    assert!(feedback::waiting(&queue.rig.events(&run_of(12, 1))));
    queue.passes(3);
    assert_eq!(sent_back(&queue, 12).len(), 1);
    assert_eq!(queue.refs(), Vec::<String>::new());
}

#[test]
fn one_failure_builds_it_once_more_and_a_pass_then_keeps_it() {
    let queue = Queue::with(&[12]);
    queue.pass();
    queue.candidate_says(12, "failure");
    queue.pass();
    assert_eq!(queue.built(12).unwrap().0, 2);
    queue.candidate_says(12, "success");
    queue.passes(3);
    assert_eq!(sent_back(&queue, 12), []);
    assert_eq!(queue.built(12).unwrap().0, 2);
}

#[test]
fn one_that_conflicts_with_the_default_branch_gets_the_round_with_no_press() {
    let queue = Queue::with(&[12]);
    queue
        .rig
        .fake
        .put_merge(REPO, TIP, &head(12), FakeMerge::Conflict);
    let board = queue.passes(3);
    assert_eq!(sent_back(&queue, 12), [QueueSentBack::Conflict]);
    let steps = queue.rig.steps(&run_of(12, 1));
    assert!(
        steps
            .iter()
            .any(|step| step.starts_with("resolve-conflicts-asked")),
        "{steps:?}"
    );
    assert_eq!(queue.card(&board, 12).state, RunQueueState::Out);
}

#[test]
fn one_that_conflicts_with_a_pull_request_ahead_steps_out_until_that_one_left() {
    let queue = Queue::with(&[12, 13]);
    queue.pass();
    let (_, ahead, ..) = queue.built(12).unwrap();
    queue
        .rig
        .fake
        .put_merge(REPO, &ahead, &head(13), FakeMerge::Conflict);
    queue.passes(4);
    assert_eq!(sent_back(&queue, 13), []);
    assert_eq!(queue.built(13), None);
    assert!(queue.words(13).contains(&"queue-stepped-out".to_owned()));
    queue.head_says(12, CheckState::Pending);
    queue.passes(2);
    assert_eq!(queue.built(13).unwrap().3, TIP, "{:?}", queue.steps(13));
}

#[test]
fn a_send_back_whose_round_was_not_asked_is_asked_on_the_next_pass() {
    let mut queue = Queue::with(&[12]);
    queue.pass();
    queue.rig.step(
        &run_of(12, 1),
        &Step::QueueSentBack {
            head: head(12),
            why: QueueSentBack::Conflict,
        }
        .to_string(),
    );
    queue.restart();
    queue.pass();
    queue.pass();
    let steps = queue.rig.steps(&run_of(12, 1));
    let asked = steps
        .iter()
        .filter(|step| step.starts_with("resolve-conflicts-asked"))
        .count();
    assert_eq!(asked, 1, "{steps:?}");
}

#[test]
fn a_round_the_queue_asks_for_names_the_pass_as_its_cause() {
    let queue = Queue::with(&[12]);
    queue
        .rig
        .fake
        .put_merge(REPO, TIP, &head(12), FakeMerge::Conflict);
    queue.passes(2);
    let events = queue.rig.events(&run_of(12, 1));
    let causes: Vec<&str> = events
        .iter()
        .filter_map(|event| event.cause.as_ref())
        .filter(|cause| cause["reason"] == "resolve-conflicts")
        .filter_map(|cause| cause["step"].as_str())
        .collect();
    assert_eq!(causes, ["pass"], "{:?}", queue.steps(12));
}
