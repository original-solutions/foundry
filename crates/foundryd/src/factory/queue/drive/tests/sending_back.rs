use super::direct::that_wait;
use super::*;
use crate::factory::github::fake::FakeMerge;
use crate::factory::ledger::steps::QueueSentBack;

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
fn a_send_back_whose_round_was_not_asked_is_asked_on_the_next_pass() {
    let mut queue = that_wait(&[12]);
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
