use super::failing::in_the_store;
use super::*;
use crate::store::Store;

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

fn rows_read(queue: &Queue) -> usize {
    let before = Store::run_rows_read();
    queue.pass();
    Store::run_rows_read() - before
}

#[test]
fn a_queue_that_is_off_and_cleared_reads_no_ledger_again() {
    let queue = turned_off();
    queue.ends(&run_of(13, 1));
    assert_ne!(rows_read(&queue), 0);
    assert_eq!(queue.refs(), Vec::<String>::new());
    assert_eq!(rows_read(&queue), 0);
}

#[test]
fn a_project_whose_queue_was_never_on_has_no_ledger_read() {
    let mut queue = Queue::with(&[12, 13]);
    queue.rig.settings.project.merge_queue = MergeQueue::Off;
    has_a_long_history(&queue, 13);
    queue.ends(&run_of(13, 1));
    assert_eq!(rows_read(&queue), 0);
}

fn has_a_long_history(queue: &Queue, pull: u64) {
    for k in 0..50 {
        queue
            .rig
            .step(&run_of(pull, 1), &format!("queue-left {} {k}", head(pull)));
    }
}

#[test]
fn a_branch_that_is_never_deleted_does_not_have_the_ended_runs_read_each_pass() {
    let rows = |long: bool| {
        let queue = turned_off();
        queue.rig.fake.fail(Op::DeleteQueueRef, 100);
        if long {
            has_a_long_history(&queue, 99);
        }
        queue.ends(&run_of(99, 1));
        queue.try_pass().unwrap();
        let before = Store::run_rows_read();
        queue.try_pass().unwrap();
        assert_ne!(queue.refs(), Vec::<String>::new());
        Store::run_rows_read() - before
    };
    let short = rows(false);
    assert_ne!(short, 0);
    assert_eq!(rows(true), short);
}

#[test]
fn a_new_coordinator_deletes_the_branches_the_last_one_left() {
    let mut queue = turned_off();
    queue.rig.fake.fail(Op::QueueRefs, 1);
    queue.try_pass().unwrap();
    assert_eq!(queue.refs().len(), 2);
    queue.restart();
    queue.pass();
    assert_eq!(queue.refs(), Vec::<String>::new());
}

#[test]
fn a_queue_turned_off_a_second_time_clears_what_it_built_since() {
    let mut queue = turned_off();
    queue.pass();
    queue.rig.settings.project.merge_queue = MergeQueue::Auto;
    queue.passes(2);
    assert_eq!(queue.refs().len(), 2);
    queue.rig.settings.project.merge_queue = MergeQueue::Off;
    queue.pass();
    assert_eq!(queue.refs(), Vec::<String>::new());
}

#[test]
fn one_whose_leaving_is_not_written_leaves_on_the_next_pass() {
    let mut queue = Queue::with(&[12, 13, 14, 15]);
    queue.pass();
    assert_eq!(queue.built(15), None);
    queue.rig.settings.project.merge_queue = MergeQueue::Off;
    let full = format!(
        "CREATE TRIGGER full BEFORE INSERT ON factory_records \
         WHEN instr(NEW.id, '{}') BEGIN SELECT RAISE(ABORT, 'full'); END",
        run_of(15, 1)
    );
    in_the_store(&queue, &full);
    queue.try_pass().unwrap();
    assert!(!queue.words(15).contains(&"queue-left".to_owned()));
    in_the_store(&queue, "DROP TRIGGER full");
    queue.pass();
    assert!(queue.words(15).contains(&"queue-left".to_owned()));
}
