use super::*;
use crate::factory::github::fake::FakeMerge;

fn is_sent_back(queue: &Queue, pr: u64) {
    let steps = queue.steps(pr);
    let back = steps
        .iter()
        .filter(|step| step.starts_with("queue-sent-back"))
        .count();
    assert_eq!(back, 1, "{steps:?}");
}

pub(super) fn sent_back_in_two_runs() -> Queue {
    let queue = Queue::with(&[12]);
    queue.fails_on_the_tip(12);
    is_sent_back(&queue, 12);
    queue.next_run(12);
    queue.fails_on_the_tip(12);
    is_sent_back(&queue, 12);
    queue
}

fn waits_for(queue: &Queue, pr: u64, key: &str, text: &str) {
    let board = queue.passes(3);
    let card = queue.card(&board, pr);
    assert_eq!(card.state, RunQueueState::Person, "{card:?}");
    assert_eq!(keys(&card), [key]);
    assert_eq!(card.holds[0].text, text);
    assert_eq!(queue.refs(), Vec::<String>::new());
}

fn a_press_lets_it_join_again(queue: &Queue, pr: u64, key: &str) {
    let before = queue.built(pr).map(|built| built.0);
    let held = queue.steps(pr);
    queue.press(pr, &[]);
    queue.passes(2);
    assert_eq!(queue.steps(pr), held);
    queue.press(pr, &[key]);
    let board = queue.passes(2);
    let card = queue.card(&board, pr);
    assert_eq!(card.state, RunQueueState::Testing, "{:?}", queue.steps(pr));
    assert!(
        queue
            .steps(pr)
            .contains(&format!("queue-joined {} press", head(pr)))
    );
    assert!(queue.built(pr).map(|built| built.0) > before);
}

#[test]
fn one_sent_back_once_in_each_of_two_runs_is_held_the_third_time() {
    let mut queue = sent_back_in_two_runs();
    let third = queue.next_run(12);
    queue.fails_on_the_tip(12);
    let held = queue.steps_of(&third);
    assert!(
        !held.iter().any(|step| step.starts_with("queue-sent-back")),
        "{held:?}"
    );
    let words = "The queue sent it back twice, and it failed again: lint.";
    waits_for(&queue, 12, "sent-back-twice:6", words);
    queue.restart();
    waits_for(&queue, 12, "sent-back-twice:6", words);
    a_press_lets_it_join_again(&queue, 12, "sent-back-twice:6");
}

#[test]
fn a_new_run_does_not_clear_that_it_was_sent_back_twice() {
    let queue = sent_back_in_two_runs();
    queue.next_run(12);
    queue.fails_on_the_tip(12);
    queue.next_run(12);
    waits_for(
        &queue,
        12,
        "sent-back-twice:6",
        "The queue sent it back twice, and it failed again: lint.",
    );
    a_press_lets_it_join_again(&queue, 12, "sent-back-twice:6");
}

#[test]
fn one_that_conflicts_after_two_send_backs_is_held_with_that_said() {
    let queue = sent_back_in_two_runs();
    queue.next_run(12);
    queue
        .rig
        .fake
        .put_merge(REPO, TIP, &head(12), FakeMerge::Conflict);
    waits_for(
        &queue,
        12,
        "sent-back-twice:5",
        "The queue sent it back twice, and it conflicts with main again.",
    );
}

#[test]
fn one_with_nothing_to_merge_against_the_tip_waits_for_a_person() {
    let mut queue = Queue::with(&[12]);
    let tree = queue
        .rig
        .ctx()
        .tracker()
        .unwrap()
        .commit_shape(REPO, TIP)
        .unwrap()
        .tree;
    queue
        .rig
        .fake
        .put_merge(REPO, TIP, &head(12), FakeMerge::Tree(tree));
    let words = "It adds nothing to main.";
    waits_for(&queue, 12, "nothing-to-merge:1", words);
    queue.restart();
    waits_for(&queue, 12, "nothing-to-merge:1", words);
    queue
        .rig
        .fake
        .put_merge(REPO, TIP, &head(12), FakeMerge::Tree("d".repeat(40)));
    a_press_lets_it_join_again(&queue, 12, "nothing-to-merge:1");
}

#[test]
fn one_github_refused_to_build_waits_for_a_person_and_stops_no_other() {
    let queue = Queue::with(&[12, 13]);
    queue
        .rig
        .fake
        .refuse_queue_ref(REPO, "Resource not accessible by integration");
    let board = queue.passes(3);
    let card = queue.card(&board, 12);
    assert_eq!(card.state, RunQueueState::Person);
    assert_eq!(keys(&card), ["build-refused:1"]);
    assert_eq!(
        card.holds[0].text,
        "GitHub refused to build its candidate: Resource not accessible by integration"
    );
    assert_eq!(board.line, None);
    assert_eq!(queue.card(&board, 13).state, RunQueueState::Testing);
    a_press_lets_it_join_again(&queue, 12, "build-refused:1");
}
