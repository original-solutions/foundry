use super::*;
use crate::factory::runs::testing::HeldFor;

const QUEUE_CALLS: [Op; 4] = [
    Op::CreateQueueRef,
    Op::MergeIntoQueueRef,
    Op::CommitTree,
    Op::DeleteQueueRef,
];

fn queue_calls(queue: &Queue) -> Vec<(Op, String)> {
    queue
        .rig
        .fake
        .calls()
        .into_iter()
        .filter(|(op, _)| QUEUE_CALLS.contains(op))
        .collect()
}

#[test]
fn a_candidate_is_made_with_the_four_calls_between_its_building_and_built_steps() {
    let queue = Queue::with(&[12]);
    queue.pass();
    let gated = head(12);
    let (k, commit, tree, on) = queue.built(12).unwrap();
    assert_eq!((k, on.as_str()), (1, TIP));
    let calls = queue_calls(&queue);
    let merged = &calls[2].1;
    let merged_tree = merged.split(' ').next().unwrap();
    assert_eq!(merged_tree, tree);
    assert_eq!(
        calls,
        [
            (
                Op::CreateQueueRef,
                format!("foundry-queue-build/12-1 {TIP}")
            ),
            (
                Op::MergeIntoQueueRef,
                format!("foundry-queue-build/12-1 {TIP} {gated}")
            ),
            (Op::CommitTree, format!("{tree} {TIP} foundry-queue/12-1")),
            (Op::CreateQueueRef, format!("foundry-queue/12-1 {commit}")),
            (Op::DeleteQueueRef, "foundry-queue-build/12-1".to_owned()),
        ]
    );
    assert_eq!(
        queue.steps(12),
        [
            format!("queue-joined {gated} itself"),
            format!("queue-window {gated} 1 1 {TIP} 0"),
            format!("queue-building {gated} 1"),
            format!("queue-built {gated} 1 {commit} {tree} {TIP}"),
        ]
    );
    let shape = queue
        .rig
        .ctx()
        .tracker()
        .unwrap()
        .commit_shape(REPO, &commit)
        .unwrap();
    assert_eq!(shape.parents, [TIP]);
    assert_eq!(shape.tree, tree);
}

#[test]
fn the_building_step_is_written_before_the_first_call() {
    let queue = Queue::with(&[12]);
    queue.rig.fake.fail(Op::CreateQueueRef, 1);
    queue.try_pass().unwrap();
    assert_eq!(
        queue.words(12),
        ["queue-joined", "queue-window", "queue-building"]
    );
}

#[test]
fn each_is_built_on_the_ones_ahead_of_it() {
    let queue = Queue::with(&[12, 13, 14, 15]);
    queue.passes(5);
    let first = queue.built(12).unwrap();
    let second = queue.built(13).unwrap();
    let third = queue.built(14).unwrap();
    assert_eq!(first.3, TIP);
    assert_eq!(second.3, first.1);
    assert_eq!(third.3, second.1);
    assert_eq!(queue.built(15), None);
    let board = queue.pass();
    let places: Vec<_> = [12, 13, 14, 15]
        .map(|pr| queue.card(&board, pr))
        .iter()
        .map(|card| (card.state, card.place))
        .collect();
    assert_eq!(
        places,
        [
            (RunQueueState::Testing, Some(1)),
            (RunQueueState::Testing, Some(2)),
            (RunQueueState::Testing, Some(3)),
            (RunQueueState::Waiting, Some(4)),
        ]
    );
}

#[test]
fn a_build_that_stopped_part_way_is_made_again_under_the_next_number() {
    for op in QUEUE_CALLS {
        for lose in [false, true] {
            let mut queue = Queue::with(&[12]);
            match lose {
                true => queue.rig.fake.lose(op, 1),
                false => queue.rig.fake.fail(op, 1),
            }
            queue.try_pass().unwrap();
            queue.restart();
            queue.passes(2);
            let built = queue.built(12).unwrap();
            assert_eq!(built.0, 2, "{op:?} {lose} {:?}", queue.steps(12));
            assert_eq!(queue.refs(), [candidate::branch(12, 2)], "{op:?} {lose}");
        }
    }
}

#[test]
fn a_branch_that_is_there_already_is_never_built_on() {
    for left in [candidate::build_branch(12, 1), candidate::branch(12, 1)] {
        let queue = Queue::with(&[12]);
        let made = queue
            .rig
            .ctx()
            .tracker()
            .unwrap()
            .create_queue_ref(REPO, &left, TIP)
            .unwrap();
        assert_eq!(made, crate::factory::github::QueueRef::Made);
        queue.try_pass().unwrap();
        assert_eq!(queue.built(12), None, "{left}");
        queue.passes(2);
        assert_eq!(queue.built(12).unwrap().0, 2, "{left}");
        assert_eq!(queue.refs(), [candidate::branch(12, 2)], "{left}");
    }
}

#[test]
fn a_number_is_never_used_twice_over_restarts_new_heads_and_runs() {
    let mut queue = Queue::with(&[12]);
    queue.pass();
    queue.head_says(12, CheckState::Pending);
    queue.pass();
    queue.restart();
    queue.head_says(12, CheckState::Passed);
    queue.passes(2);
    assert_eq!(queue.built(12).unwrap().0, 2);
    queue.ends(&run_of(12, 1));
    queue.restart();
    let next = queue.passed(12, 2);
    queue.passes(2);
    let steps = queue.steps_of(&next);
    assert!(
        steps.contains(&format!("queue-building {} 3", head(12))),
        "{steps:?}"
    );
}

#[test]
fn a_coordinator_that_lost_its_lease_makes_no_more_calls() {
    let whole = {
        let queue = Queue::with(&[12]);
        queue.pass();
        queue_calls(&queue).len()
    };
    let mut seen = Vec::new();
    for held in 1..80 {
        let mut queue = Queue::with(&[12]);
        queue.rig.guard = Box::new(HeldFor::new(held));
        let done = queue.try_pass();
        let calls = queue_calls(&queue).len();
        match done {
            Err(RunError::LeaseLost(_)) => {
                let after = queue.rig.fake.calls().len();
                assert!(queue.try_pass().is_err());
                assert_eq!(queue.rig.fake.calls().len(), after);
                seen.push(calls);
            }
            Err(error) => panic!("{held}: {error}"),
            Ok(_) => {
                assert_eq!(calls, whole);
                break;
            }
        }
    }
    seen.dedup();
    assert_eq!(seen, (0..=whole).collect::<Vec<_>>());
}

#[test]
fn a_branch_call_github_refuses_holds_the_pull_request_with_its_words() {
    let queue = Queue::with(&[12]);
    queue
        .rig
        .fake
        .refuse_queue_ref(REPO, "Resource not accessible by personal access token");
    let board = queue.passes(2);
    let card = queue.card(&board, 12);
    assert_eq!(card.state, RunQueueState::Person);
    assert_eq!(keys(&card), ["build-refused:1"]);
    assert!(
        card.holds[0]
            .text
            .contains("Resource not accessible by personal access token")
    );
    assert_eq!(board.line, None);
}
