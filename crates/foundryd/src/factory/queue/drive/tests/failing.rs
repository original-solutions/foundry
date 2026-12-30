use super::direct::github_says;
use super::*;
use crate::factory::github::read::Mergeable;

const WAITS: &str = "Waiting for GitHub to answer";

fn two_that_wait() -> Queue {
    let queue = Queue::with(&[12, 13]);
    github_says(&queue, 12, Mergeable::Unknown);
    github_says(&queue, 13, Mergeable::Unknown);
    queue
}

fn no_answer(queue: &Queue, op: Op) -> QueueLine {
    queue.rig.fake.fail(op, 1);
    queue.try_pass().unwrap().line.unwrap()
}

fn said(board: Board) -> (Option<String>, bool) {
    board
        .line
        .map_or((None, false), |line| (line.line, line.try_again))
}

#[test]
fn a_pass_github_does_not_answer_says_so_on_the_board() {
    let queue = two_that_wait();
    queue.main_is_at(MOVED);
    queue.main_says(MOVED, "running");
    assert_eq!(queue.passes(2).line, None);
    let unread = "the default branch's tip could not be read";
    for (op, said) in [
        (Op::BranchTip, unread),
        (Op::RefChecks, WAITS),
        (Op::PullToMerge, WAITS),
        (Op::HasPullLabel, WAITS),
    ] {
        let line = no_answer(&queue, op);
        assert_eq!(line.line.as_deref(), Some(said), "{op:?}");
        assert!(!line.try_again);
        assert_eq!(queue.pass().line, None);
    }
}

#[test]
fn one_whose_mergeability_cannot_be_read_does_not_hold_up_the_next() {
    let queue = Queue::with(&[12, 13]);
    queue.rig.fake.fail(Op::PullToMerge, 1);
    queue.try_pass().unwrap();
    assert_eq!(direct::landed(&queue), [13]);
    queue.pass();
    assert_eq!(direct::landed(&queue), [12, 13]);
}

pub(super) fn in_the_store(queue: &Queue, statement: &str) {
    rusqlite::Connection::open(queue.rig._dir.path().join("foundry.db"))
        .unwrap()
        .execute_batch(statement)
        .unwrap();
}

#[test]
fn a_pass_that_cannot_read_the_queues_own_record_says_it_did_not_finish() {
    let queue = two_that_wait();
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
    let mut queue = two_that_wait();
    queue.passes(2);
    queue.ends(&run_of(12, 1));
    queue.restart();
    in_the_store(&queue, "DROP INDEX factory_records_run_event_name");
    let board = queue.try_pass().unwrap();
    let did_not = "Waiting: the last pass could not finish";
    assert_eq!(said(board), (Some(did_not.into()), false));
}
