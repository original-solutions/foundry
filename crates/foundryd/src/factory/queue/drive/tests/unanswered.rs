use super::*;
use crate::factory::github::fake::FakeMerge;

const WAITS: &str = "Waiting for GitHub to answer";
const SILENT: &str = "GitHub is not answering";

fn silent(prs: &[u64]) -> Queue {
    let queue = Queue::with(prs);
    goes_silent(&queue);
    queue
}

fn goes_silent(queue: &Queue) {
    let fake = &queue.rig.fake;
    fake.put_merge(REPO, TIP, &head(12), FakeMerge::NoAnswer);
}

fn aside_after(prs: &[u64], conclusion: &str) -> Queue {
    let queue = Queue::with(prs);
    answers(&queue, 12);
    queue.passes(prs.len());
    queue.candidate_says(12, conclusion);
    goes_silent(&queue);
    until_it_steps_aside(&queue);
    answers(&queue, 12);
    queue
}

fn answers(queue: &Queue, pr: u64) {
    let tree = FakeMerge::Tree(format!("{pr:0>40}"));
    queue.rig.fake.put_merge(REPO, TIP, &head(pr), tree);
}

fn tries(queue: &Queue) -> usize {
    queue
        .calls(Op::MergeIntoQueueRef)
        .iter()
        .filter(|call| call.contains(&head(12)))
        .count()
}

fn stepped_out(queue: &Queue, k: u32) -> String {
    let step = format!("queue-stepped-out {} {k} unanswered", head(12));
    assert_eq!(
        queue.last_of(12, "queue-stepped-out"),
        step,
        "{:?}",
        queue.steps(12)
    );
    step
}

fn until_it_steps_aside(queue: &Queue) -> Board {
    let last = tries(queue) + 7;
    queue.try_pass().unwrap();
    queue.try_pass().unwrap();
    for _ in 0..4 {
        queue.later(2 * MINUTE);
        queue.try_pass().unwrap();
        assert!(!queue.words(12).contains(&"queue-stepped-out".to_owned()));
    }
    queue.later(2 * MINUTE);
    let board = queue.try_pass().unwrap();
    assert_eq!(tries(queue), last);
    stepped_out(queue, u32::try_from(last).unwrap());
    board
}

fn never_refused(queue: &Queue, pr: u64) {
    let steps = queue.steps(pr);
    let held = |step: &String| step.starts_with("queue-unbuilt") || step.starts_with("queue-held");
    assert!(!steps.iter().any(held), "{steps:?}");
}

impl Queue {
    fn last_of(&self, pr: u64, word: &str) -> String {
        let steps = self.steps(pr);
        let last = steps.iter().rfind(|step| step.starts_with(word));
        last.cloned().unwrap_or_default()
    }
}

#[test]
fn it_steps_aside_with_no_hold_and_its_card_says_github_is_not_answering() {
    let queue = silent(&[12, 13]);
    let board = until_it_steps_aside(&queue);
    let line = board.line.unwrap();
    assert_eq!((line.line.as_deref(), line.try_again), (Some(WAITS), false));
    let board = queue.pass();
    never_refused(&queue, 12);
    let card = queue.card(&board, 12);
    assert_eq!(card.state, RunQueueState::Waiting);
    assert_eq!(card.why.as_deref(), Some(SILENT));
    assert_eq!(card.place, Some(2));
    assert_eq!(keys(&card), Vec::<&str>::new());
}

#[test]
fn an_error_that_is_not_a_refusal_steps_aside_too() {
    let queue = Queue::with(&[12, 13]);
    for step in 0..7 {
        queue.rig.fake.fail(Op::CommitTree, 1);
        queue.try_pass().unwrap();
        if step > 0 {
            queue.later(2 * MINUTE);
        }
    }
    stepped_out(&queue, 7);
    never_refused(&queue, 12);
}

#[test]
fn the_ones_behind_it_are_built_and_tested_while_it_is_aside() {
    let queue = silent(&[12, 13, 14]);
    until_it_steps_aside(&queue);
    let board = queue.passes(3);
    for pr in [13, 14] {
        assert_eq!(queue.card(&board, pr).state, RunQueueState::Testing);
        assert!(queue.built(pr).is_some(), "{:?}", queue.steps(pr));
        assert_eq!(queue.card(&board, pr).why, None);
    }
    assert_eq!(queue.built(13).unwrap().3, TIP);
}

#[test]
fn it_is_tried_again_ten_minutes_later_and_joins_the_window_with_no_press() {
    let queue = silent(&[12]);
    until_it_steps_aside(&queue);
    answers(&queue, 12);
    queue.later(10 * MINUTE - 1);
    queue.passes(3);
    assert_eq!(tries(&queue), 7);
    queue.later(1);
    let board = queue.passes(2);
    assert_eq!(tries(&queue), 8);
    let card = queue.card(&board, 12);
    assert_eq!((card.state, card.why), (RunQueueState::Testing, None));
    assert_eq!(queue.built(12).unwrap().0, 8);
}

#[test]
fn while_github_stays_silent_it_is_tried_once_every_ten_minutes() {
    let queue = silent(&[12]);
    until_it_steps_aside(&queue);
    for round in 1..4 {
        queue.later(10 * MINUTE - 1);
        queue.passes(2);
        assert_eq!(tries(&queue), 6 + round);
        queue.later(1);
        let board = queue.try_pass().unwrap();
        assert_eq!(board.line.unwrap().line.as_deref(), Some(WAITS));
        let board = queue.passes(3);
        assert_eq!(tries(&queue), 7 + round);
        stepped_out(&queue, u32::try_from(7 + round).unwrap());
        let card = queue.card(&board, 12);
        assert_eq!(card.why.as_deref(), Some(SILENT));
    }
    never_refused(&queue, 12);
}

#[test]
fn a_restart_keeps_it_aside_and_waits_ten_minutes_from_the_restart() {
    let mut queue = silent(&[12]);
    until_it_steps_aside(&queue);
    answers(&queue, 12);
    queue.later(9 * MINUTE);
    queue.restart();
    let board = queue.passes(2);
    let card = queue.card(&board, 12);
    assert_eq!(card.state, RunQueueState::Waiting);
    assert_eq!(card.why.as_deref(), Some(SILENT));
    queue.later(10 * MINUTE - 1);
    queue.passes(2);
    assert_eq!(tries(&queue), 7);
    queue.later(1);
    queue.pass();
    assert_eq!(tries(&queue), 8);
    assert!(queue.built(12).is_some(), "{:?}", queue.steps(12));
}

#[test]
fn all_three_are_built_with_no_press_after_every_write_failed_for_thirty_minutes() {
    let queue = Queue::with(&[12, 13, 14]);
    queue.rig.fake.fail(Op::CreateQueueRef, 500);
    queue.rig.fake.fail(Op::DeleteQueueRef, 500);
    for _ in 0..=30 {
        queue.try_pass().unwrap();
        queue.later(MINUTE);
    }
    for pr in [12, 13, 14] {
        assert_eq!(queue.built(pr), None);
        never_refused(&queue, pr);
    }
    let gone = "foundry-queue/99-1";
    while queue.rig.fake.delete_queue_ref(REPO, gone).is_err() {}
    while queue.rig.fake.create_queue_ref(REPO, gone, TIP).is_err() {}
    queue.rig.fake.delete_queue_ref(REPO, gone).unwrap();
    for _ in 0..11 {
        queue.pass();
        queue.later(MINUTE);
    }
    let board = queue.pass();
    for pr in [12, 13, 14] {
        let steps = queue.steps(pr);
        assert!(queue.built(pr).is_some(), "{steps:?}");
        assert_eq!(queue.card(&board, pr).state, RunQueueState::Testing);
    }
}

#[test]
fn a_refusal_when_it_is_tried_again_holds_it_for_a_person() {
    let queue = silent(&[12]);
    until_it_steps_aside(&queue);
    let refused = FakeMerge::Refused("Not accessible".into());
    queue.rig.fake.put_merge(REPO, TIP, &head(12), refused);
    queue.later(10 * MINUTE);
    let board = queue.passes(2);
    let card = queue.card(&board, 12);
    assert_eq!(card.state, RunQueueState::Person);
    assert_eq!(keys(&card), ["build-refused:8"]);
}

#[test]
fn one_that_left_and_joined_again_gets_every_try_again() {
    let queue = silent(&[12]);
    until_it_steps_aside(&queue);
    queue.head_says(12, CheckState::Pending);
    queue.pass();
    assert!(queue.words(12).contains(&"queue-left".to_owned()));
    queue.head_says(12, CheckState::Passed);
    for _ in 0..4 {
        queue.try_pass().unwrap();
    }
    assert_eq!(tries(&queue), 9);
    let building = format!("queue-building {} 9", head(12));
    assert_eq!(queue.last_of(12, "queue-building"), building);
    stepped_out(&queue, 7);
}

#[test]
fn a_rebuild_that_steps_aside_keeps_its_first_failure_and_a_second_sends_it_back() {
    let queue = aside_after(&[12], "failure");
    queue.later(10 * MINUTE);
    queue.pass();
    assert_eq!(queue.built(12).unwrap().0, 9);
    queue.candidate_says(12, "failure");
    queue.passes(2);
    let steps = queue.steps(12);
    assert_eq!(queue.built(12).unwrap().0, 9, "{steps:?}");
    let sent_back = format!("queue-sent-back {} checks", head(12));
    let last = queue.last_of(12, "queue-sent-back");
    assert!(last.starts_with(&sent_back), "{steps:?}");
}

#[test]
fn a_rebuild_that_steps_aside_keeps_that_its_check_did_not_run() {
    let queue = aside_after(&[12], "cancelled");
    queue.later(10 * MINUTE);
    queue.pass();
    queue.candidate_says(12, "cancelled");
    let board = queue.passes(2);
    assert_eq!(queue.built(12).unwrap().0, 9, "{:?}", queue.steps(12));
    assert!(board.line.unwrap().try_again);
}

#[test]
fn the_one_built_on_its_failed_candidate_is_built_on_the_tip_and_it_returns_behind() {
    let queue = aside_after(&[12, 13], "failure");
    queue.passes(2);
    let (k, ahead, _, on) = queue.built(13).unwrap();
    assert_eq!((k, on.as_str()), (2, TIP), "{:?}", queue.steps(13));
    queue.later(10 * MINUTE);
    queue.passes(2);
    let (k, _, _, on) = queue.built(12).unwrap();
    assert_eq!((k, on), (9, ahead), "{:?}", queue.steps(12));
    queue.candidate_says(12, "failure");
    queue.passes(2);
    assert_eq!(queue.built(12).unwrap().0, 10, "{:?}", queue.steps(12));
    assert_eq!(queue.last_of(12, "queue-sent-back"), "");
}
