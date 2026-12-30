use super::direct::landed;
use super::*;

const CANDIDATE: &str = "foundry-queue/12-1";
const BUILD: &str = "foundry-queue-build/12-1";
const LANDING: &str = "foundry-queue-build/12-1-tip";

fn left_by_an_older_build(pulls: &[u64]) -> Queue {
    let queue = Queue::with(pulls);
    for pr in pulls {
        queue.built_by_an_older_build(*pr, 1);
    }
    queue
}

#[test]
fn the_branches_an_older_build_made_are_deleted_once_and_said_so() {
    let queue = left_by_an_older_build(&[12, 13]);
    queue.has_branch(BUILD, TIP);
    queue.has_branch(LANDING, TIP);
    queue.pass();
    assert_eq!(queue.refs(), Vec::<String>::new());
    for pr in [12, 13] {
        assert_eq!(queue.last_step(pr), format!("queue-cleared {} 1", head(pr)));
    }
    let listed = queue.calls(Op::QueueRefs).len();
    queue.passes(2);
    assert_eq!(queue.calls(Op::QueueRefs).len(), listed);
    assert_eq!(landed(&queue), [12, 13]);
}

#[test]
fn a_project_with_no_branch_of_an_older_build_never_lists_them() {
    let queue = Queue::with(&[12, 13]);
    queue.pass();
    assert_eq!(landed(&queue), [12, 13]);
    assert_eq!(queue.calls(Op::QueueRefs), Vec::<String>::new());
}

#[test]
fn every_candidate_the_ledger_names_is_deleted() {
    let queue = left_by_an_older_build(&[12]);
    queue.built_by_an_older_build(12, 2);
    queue.pass();
    assert_eq!(queue.refs(), Vec::<String>::new());
}

#[test]
fn a_branch_no_step_of_this_project_names_is_left() {
    let strangers = [
        "foundry-queue-build/12-9",
        "foundry-queue-build/99-1",
        "foundry-queue/12-9",
        "foundry-queue/99-1",
    ];
    let queue = left_by_an_older_build(&[12]);
    for branch in strangers {
        queue.has_branch(branch, TIP);
    }
    queue.passes(2);
    let mut left = queue.refs();
    left.sort();
    assert_eq!(left, strangers);
}

mod the_push_runs_of_a_deleted_branch {
    use super::*;

    fn cancels_and_deletes(queue: &Queue) -> Vec<(Op, String)> {
        let calls = queue.rig.fake.calls().into_iter();
        calls
            .filter(|(op, _)| matches!(op, Op::CancelQueueRuns | Op::DeleteQueueRef))
            .collect()
    }

    fn check_of(queue: &Queue, commit: &str, branch: &str) -> String {
        let names = ["lint".to_owned()];
        let mut checks = queue
            .rig
            .fake
            .ref_checks(REPO, commit, "push", branch, &names)
            .unwrap();
        checks.remove(0).conclusion
    }

    #[test]
    fn are_cancelled_before_the_branch_is_deleted() {
        let queue = Queue::with(&[12]);
        let commit = queue.built_by_an_older_build(12, 1);
        queue.run_said(&commit, CANDIDATE, "running");
        queue.run_said(MOVED, "foundry-queue/99-1", "running");
        queue.pass();
        assert_eq!(
            cancels_and_deletes(&queue),
            [
                (Op::CancelQueueRuns, CANDIDATE.to_owned()),
                (Op::DeleteQueueRef, CANDIDATE.to_owned()),
            ]
        );
        assert_eq!(check_of(&queue, &commit, CANDIDATE), "cancelled");
        assert_ne!(check_of(&queue, MOVED, "foundry-queue/99-1"), "cancelled");
    }

    #[test]
    fn are_not_asked_about_for_a_build_or_landing_branch() {
        let queue = left_by_an_older_build(&[12]);
        queue.has_branch(BUILD, TIP);
        queue.has_branch(LANDING, TIP);
        queue.pass();
        assert_eq!(
            cancels_and_deletes(&queue),
            [
                (Op::CancelQueueRuns, CANDIDATE.to_owned()),
                (Op::DeleteQueueRef, CANDIDATE.to_owned()),
                (Op::DeleteQueueRef, BUILD.to_owned()),
                (Op::DeleteQueueRef, LANDING.to_owned()),
            ]
        );
    }

    #[test]
    fn that_cannot_be_cancelled_do_not_keep_the_branch() {
        let queue = Queue::with(&[12]);
        let commit = queue.built_by_an_older_build(12, 1);
        queue.run_said(&commit, CANDIDATE, "running");
        queue.rig.fake.fail(Op::CancelQueueRuns, 1);
        queue.pass();
        assert_eq!(queue.calls(Op::CancelQueueRuns), [CANDIDATE]);
        assert_ne!(check_of(&queue, &commit, CANDIDATE), "cancelled");
        assert_eq!(queue.refs(), Vec::<String>::new());
        assert_eq!(queue.last_step(12), format!("queue-cleared {} 1", head(12)));
        queue.passes(2);
        assert_eq!(queue.calls(Op::CancelQueueRuns), [CANDIDATE]);
    }
}

#[test]
fn a_finished_runs_branch_is_deleted_after_a_restart() {
    let mut queue = left_by_an_older_build(&[12]);
    queue.ends(&run_of(12, 1));
    queue.restart();
    queue.pass();
    assert_eq!(queue.refs(), Vec::<String>::new());
    let listed = queue.calls(Op::QueueRefs).len();
    queue.passes(2);
    assert_eq!(queue.calls(Op::QueueRefs).len(), listed);
}

#[test]
fn a_delete_github_did_not_answer_is_tried_again() {
    let queue = left_by_an_older_build(&[12]);
    queue.rig.fake.fail(Op::DeleteQueueRef, 1);
    queue.try_pass().unwrap();
    assert_eq!(queue.refs(), [CANDIDATE]);
    assert!(!queue.words(12).contains(&"queue-cleared".to_owned()));
    queue.pass();
    assert_eq!(queue.refs(), Vec::<String>::new());
    assert!(queue.words(12).contains(&"queue-cleared".to_owned()));
}

#[test]
fn a_branch_that_cannot_be_deleted_keeps_no_other_from_being_deleted() {
    let queue = left_by_an_older_build(&[12, 13]);
    queue.rig.fake.fail(Op::DeleteQueueRef, 1);
    queue.try_pass().unwrap();
    assert_eq!(queue.refs(), [CANDIDATE]);
    assert_eq!(queue.last_step(13), format!("queue-cleared {} 1", head(13)));
}

#[test]
fn a_branch_of_an_ended_run_that_is_not_deleted_is_deleted_on_the_next_pass() {
    let queue = left_by_an_older_build(&[12, 13]);
    queue.ends(&run_of(12, 1));
    queue.ends(&run_of(13, 1));
    queue.rig.fake.fail(Op::DeleteQueueRef, 1);
    queue.try_pass().unwrap();
    assert_eq!(queue.refs(), [CANDIDATE]);
    queue.pass();
    assert_eq!(queue.refs(), Vec::<String>::new());
}
