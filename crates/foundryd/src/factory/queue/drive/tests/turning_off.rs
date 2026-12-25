use super::*;

fn turned_off() -> Queue {
    let mut queue = Queue::with(&[12, 13]);
    queue.passes(2);
    assert_eq!(queue.refs(), ["foundry-queue/12-1", "foundry-queue/13-1"]);
    queue.rig.settings.project.merge_queue = MergeQueue::Off;
    queue
}

#[test]
fn turning_the_queue_off_ends_every_place_and_deletes_its_branches() {
    let queue = turned_off();
    let board = queue.pass();
    for pull in [12, 13] {
        let steps = queue.steps(pull);
        let left = format!("queue-left {} the queue was turned off", head(pull));
        assert!(steps.contains(&left), "{steps:?}");
        assert_eq!(
            queue.last_step(pull),
            format!("queue-cleared {} 1", head(pull))
        );
        assert_eq!(board.runs.get(&run_of(pull, 1)), None);
    }
    assert_eq!(board.line, None);
    assert_eq!(queue.refs(), Vec::<String>::new());
}

#[test]
fn a_queue_that_is_off_and_cleared_asks_github_nothing() {
    let queue = turned_off();
    queue.pass();
    let (calls, steps) = (queue.rig.fake.calls().len(), queue.steps(12));
    queue.passes(3);
    assert_eq!(queue.rig.fake.calls().len(), calls);
    assert_eq!(queue.steps(12), steps);
}

#[test]
fn a_branch_left_when_the_queue_is_turned_off_is_deleted_on_a_later_pass() {
    let queue = turned_off();
    queue.rig.fake.fail(Op::DeleteQueueRef, 1);
    queue.try_pass().unwrap();
    assert_eq!(queue.refs().len(), 1);
    queue.pass();
    assert_eq!(queue.refs(), Vec::<String>::new());
}

#[test]
fn a_queue_turned_on_again_starts_from_the_tip_with_a_new_build() {
    let mut queue = turned_off();
    queue.pass();
    queue.rig.settings.project.merge_queue = MergeQueue::Auto;
    queue.passes(2);
    let (k, _, _, on) = queue.built(12).unwrap();
    assert_eq!((k, on.as_str()), (2, TIP));
}
