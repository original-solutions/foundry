use super::*;

fn is_there(queue: &Queue, branch: &str) {
    queue.rig.fake.create_queue_ref(REPO, branch, TIP).unwrap();
}

#[test]
fn a_branch_is_deleted_when_its_pull_request_leaves_the_window() {
    let queue = Queue::with(&[12, 13]);
    queue.passes(2);
    assert_eq!(queue.refs(), ["foundry-queue/12-1", "foundry-queue/13-1"]);
    queue.head_says(13, CheckState::Pending);
    queue.pass();
    assert_eq!(queue.refs(), ["foundry-queue/12-1"]);
    let cleared = format!("queue-cleared {} 1", head(13));
    assert_eq!(queue.last_step(13), cleared);
    let listed = queue.calls(Op::QueueRefs).len();
    queue.passes(2);
    assert_eq!(queue.last_step(13), cleared);
    assert_eq!(queue.calls(Op::QueueRefs).len(), listed);
}

#[test]
fn a_replaced_candidates_branch_is_deleted_with_its_build_and_landing_branches() {
    let queue = Queue::with(&[12]);
    queue.pass();
    is_there(&queue, "foundry-queue-build/12-1");
    is_there(&queue, "foundry-queue-build/12-1-tip");
    queue.candidate_says(12, "failure");
    queue.pass();
    assert_eq!(queue.refs(), ["foundry-queue/12-2"]);
}

#[test]
fn a_branch_no_step_of_this_project_names_is_left() {
    let strangers = [
        "foundry-queue-build/12-9",
        "foundry-queue-build/99-1",
        "foundry-queue/12-9",
        "foundry-queue/99-1",
    ];
    let queue = Queue::with(&[12]);
    queue.pass();
    for branch in strangers {
        is_there(&queue, branch);
    }
    queue.head_says(12, CheckState::Pending);
    queue.passes(2);
    let mut left = queue.refs();
    left.sort();
    assert_eq!(left, strangers);
}

mod the_push_runs_of_a_deleted_branch {
    use super::*;

    const CANDIDATE: &str = "foundry-queue/12-1";

    fn cancels_and_deletes(queue: &Queue) -> Vec<(Op, String)> {
        let calls = queue.rig.fake.calls().into_iter();
        calls
            .filter(|(op, _)| matches!(op, Op::CancelQueueRuns | Op::DeleteQueueRef))
            .collect()
    }

    fn since(queue: &Queue, before: usize) -> Vec<(Op, String)> {
        cancels_and_deletes(queue).split_off(before)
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
    fn are_cancelled_before_the_abandoned_branch_is_deleted() {
        let queue = Queue::with(&[12, 13]);
        queue.passes(2);
        let kept = queue.candidate_says(12, "running");
        let left = queue.candidate_says(13, "running");
        let before = cancels_and_deletes(&queue).len();
        queue.head_says(13, CheckState::Pending);
        queue.pass();
        assert_eq!(
            since(&queue, before),
            [
                (Op::CancelQueueRuns, "foundry-queue/13-1".to_owned()),
                (Op::DeleteQueueRef, "foundry-queue/13-1".to_owned()),
            ]
        );
        assert_eq!(check_of(&queue, &left, "foundry-queue/13-1"), "cancelled");
        assert_ne!(check_of(&queue, &kept, CANDIDATE), "cancelled");
        assert_eq!(queue.refs(), [CANDIDATE]);
    }

    #[test]
    fn are_not_asked_about_for_a_build_or_landing_branch() {
        let queue = Queue::with(&[12]);
        queue.pass();
        is_there(&queue, "foundry-queue-build/12-1");
        is_there(&queue, "foundry-queue-build/12-1-tip");
        let before = cancels_and_deletes(&queue).len();
        queue.head_says(12, CheckState::Pending);
        queue.pass();
        assert_eq!(
            since(&queue, before),
            [
                (Op::CancelQueueRuns, CANDIDATE.to_owned()),
                (Op::DeleteQueueRef, CANDIDATE.to_owned()),
                (Op::DeleteQueueRef, "foundry-queue-build/12-1".to_owned()),
                (
                    Op::DeleteQueueRef,
                    "foundry-queue-build/12-1-tip".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn that_cannot_be_cancelled_do_not_keep_the_branch() {
        let queue = Queue::with(&[12]);
        queue.pass();
        let commit = queue.candidate_says(12, "running");
        queue.head_says(12, CheckState::Pending);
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
    let mut queue = Queue::with(&[12]);
    queue.pass();
    queue.ends(&run_of(12, 1));
    queue.restart();
    queue.pass();
    assert_eq!(queue.refs(), Vec::<String>::new());
    let listed = queue.calls(Op::QueueRefs).len();
    queue.passes(2);
    assert_eq!(queue.calls(Op::QueueRefs).len(), listed);
}

#[test]
fn a_branch_one_in_the_window_is_built_on_is_kept_until_that_one_leaves() {
    let queue = Queue::with(&[12, 13]);
    queue.passes(2);
    queue.candidate_says(12, "success");
    queue.pass();
    let landed = queue.merges_at_its_candidate(12);
    queue.main_says(&landed, "success");
    queue.ends(&run_of(12, 1));
    queue.passes(2);
    assert_eq!(queue.built(13).unwrap().0, 1, "{:?}", queue.steps(13));
    assert_eq!(queue.refs(), ["foundry-queue/12-1", "foundry-queue/13-1"]);
    queue.head_says(13, CheckState::Pending);
    queue.passes(2);
    assert_eq!(queue.refs(), Vec::<String>::new());
}

#[test]
fn a_delete_github_did_not_answer_is_tried_again() {
    let queue = Queue::with(&[12]);
    queue.pass();
    queue.head_says(12, CheckState::Pending);
    queue.rig.fake.fail(Op::DeleteQueueRef, 1);
    queue.try_pass().unwrap();
    assert_eq!(queue.refs(), ["foundry-queue/12-1"]);
    assert!(!queue.words(12).contains(&"queue-cleared".to_owned()));
    queue.pass();
    assert_eq!(queue.refs(), Vec::<String>::new());
    assert!(queue.words(12).contains(&"queue-cleared".to_owned()));
}
