use super::*;
use crate::factory::github::read::{ComparedFile, Comparison};
use crate::factory::queue::candidate::{Asked, Outcome};

const NO_CALLS: [(Op, String); 0] = [];

fn holding(pulls: &[u64]) -> Queue {
    let queue = Queue::with(pulls);
    for pull in pulls {
        queue.rig.fake.put_head_on(REPO, &head(*pull), TIP);
    }
    queue
}

fn made_on_github(queue: &Queue) -> Vec<(Op, String)> {
    let made = [
        Op::CreateQueueRef,
        Op::MergeIntoQueueRef,
        Op::CommitTree,
        Op::DeleteQueueRef,
    ];
    let mut calls = queue.rig.fake.calls();
    calls.retain(|(op, _)| made.contains(op));
    calls
}

fn push_checks_read(queue: &Queue) -> Vec<String> {
    let mut calls = queue.calls(Op::RefChecks);
    calls.retain(|line| line.contains(&head(12)) || line.contains("foundry-queue"));
    calls
}

fn shape(queue: &Queue, commit: &str) -> CommitShape {
    let ctx = queue.rig.ctx();
    ctx.tracker().unwrap().commit_shape(REPO, commit).unwrap()
}

fn made_of(queue: &Queue, gated: &str, tip: &str) -> Outcome {
    let asked = Asked {
        entered: 1,
        head: gated,
        k: 1,
        on: tip,
        tip,
        failed: None,
        misses: 0,
    };
    candidate::make(&queue.rig.ctx(), 12, &asked).unwrap()
}

#[test]
fn a_head_ahead_of_or_identical_to_the_tip_is_made_of_itself() {
    let ahead = holding(&[12]);
    let empty = Queue::with(&[12]);
    empty.rig.fake.put_empty_head_on(REPO, &head(12), TIP);
    let gated = head(12);
    for (queue, tip) in [(&ahead, TIP), (&empty, TIP), (&ahead, gated.as_str())] {
        let own = Outcome::Built {
            commit: gated.clone(),
            tree: shape(queue, &gated).tree,
        };
        assert_eq!(made_of(queue, &gated, tip), own);
        assert_eq!(made_on_github(queue), NO_CALLS);
    }
}

#[test]
fn a_front_head_that_holds_the_tip_is_its_own_candidate() {
    let queue = holding(&[12]);
    queue.pass();
    let gated = head(12);
    let tree = shape(&queue, &gated).tree;
    assert_eq!(
        queue.steps(12),
        [
            format!("queue-joined {gated} itself"),
            format!("queue-window {gated} 1 1 {TIP} 0"),
            format!("queue-building {gated} 1"),
            format!("queue-built {gated} 1 {gated} {tree} {TIP}"),
        ]
    );
    assert_eq!(made_on_github(&queue), NO_CALLS);
    assert_eq!(queue.refs(), Vec::<String>::new());
}

#[test]
fn a_front_head_that_holds_the_tip_and_changes_more_files_than_github_lists_is_its_own_candidate() {
    let queue = holding(&[12]);
    let part = Comparison {
        files: Vec::new(),
        complete: false,
        holds_base: true,
    };
    queue.rig.fake.put_comparison(REPO, TIP, &head(12), part);
    queue.pass();
    assert_eq!(queue.built(12).unwrap().1, head(12));
    assert_eq!(made_on_github(&queue), NO_CALLS);
}

#[test]
fn it_merges_on_its_own_green_checks_with_no_push_run() {
    let queue = holding(&[12]);
    queue.pass();
    assert_eq!(queue.landed_as(12), None);
    queue.pass();
    let landed = queue.landed_as(12).expect("it merges on the next pass");
    assert_eq!(push_checks_read(&queue), Vec::<String>::new());
    assert_eq!(made_on_github(&queue), NO_CALLS);
    let landed = shape(&queue, &landed);
    assert_eq!(landed.parents, [TIP]);
    assert_eq!(landed.tree, shape(&queue, &head(12)).tree);
    let words = queue.words(12);
    assert!(words.contains(&"queue-result".to_owned()), "{words:?}");
    let board = queue.passes(2);
    assert_eq!(board.line.and_then(|line| line.line), None);
}

#[test]
fn a_front_head_behind_the_tip_is_built_on_a_branch() {
    let queue = Queue::with(&[12]);
    queue.pass();
    let (k, commit, _, on) = queue.built(12).unwrap();
    assert_eq!((k, on.as_str()), (1, TIP));
    assert_ne!(commit, head(12));
    assert_eq!(queue.refs(), [candidate::branch(12, 1)]);
    queue.passes(2);
    assert_eq!(queue.landed_as(12), None);
    queue.candidate_says(12, "success");
    queue.pass();
    assert!(queue.landed_as(12).is_some(), "{:?}", queue.steps(12));
}

#[test]
fn the_one_behind_it_is_built_on_the_front_head_and_waits_for_its_push_run() {
    let queue = holding(&[12, 13]);
    queue.passes(2);
    let (k, commit, _, on) = queue.built(13).unwrap();
    assert_eq!((k, on), (1, head(12)));
    assert_ne!(commit, head(13));
    assert_eq!(queue.refs(), [candidate::branch(13, 1)]);
    assert_eq!(shape(&queue, &commit).parents, [head(12)]);
    queue.passes(2);
    assert!(queue.landed_as(12).is_some(), "{:?}", queue.steps(12));
    assert_eq!(queue.landed_as(13), None);
    queue.candidate_says(13, "success");
    queue.passes(2);
    assert!(queue.landed_as(13).is_some(), "{:?}", queue.steps(13));
    assert_eq!(queue.built(13).unwrap().0, 1, "{:?}", queue.steps(13));
}

#[test]
fn one_whose_head_holds_the_front_head_is_still_built_on_a_branch() {
    let queue = holding(&[12]);
    queue.ready(13);
    queue.rig.fake.put_head_on(REPO, &head(13), &head(12));
    queue.passes(2);
    let (k, commit, _, on) = queue.built(13).unwrap();
    assert_eq!((k, on), (1, head(12)));
    assert_ne!(commit, head(13));
}

#[test]
fn a_tip_that_moves_before_the_merge_has_it_built_again_on_a_branch() {
    let queue = holding(&[12]);
    queue.pass();
    assert_eq!(queue.built(12).unwrap().1, head(12));
    queue.main_is_at(MOVED);
    queue.main_says(MOVED, "success");
    queue.passes(3);
    assert_eq!(queue.landed_as(12), None);
    let (k, commit, _, on) = queue.built(12).unwrap();
    assert_eq!((k, on.as_str()), (2, MOVED));
    assert_ne!(commit, head(12));
    assert_eq!(queue.refs(), [candidate::branch(12, 2)]);
    queue.candidate_says(12, "success");
    queue.pass();
    assert!(queue.landed_as(12).is_some(), "{:?}", queue.steps(12));
}

#[test]
fn a_head_whose_checks_are_no_longer_green_does_not_merge() {
    for state in [CheckState::Failed, CheckState::Pending, CheckState::Missing] {
        let queue = holding(&[12]);
        queue.pass();
        queue.head_says(12, state);
        queue.passes(3);
        assert_eq!(queue.landed_as(12), None, "{state:?}");
        assert_eq!(queue.calls(Op::SquashMerge), Vec::<String>::new());
    }
}

#[test]
fn a_comparison_github_does_not_answer_builds_nothing_and_is_asked_again() {
    let queue = holding(&[12]);
    queue.rig.fake.fail(Op::CompareCommits, 1);
    queue.try_pass().unwrap();
    assert_eq!(queue.built(12), None);
    assert_eq!(made_on_github(&queue), NO_CALLS);
    queue.passes(2);
    let (k, commit, ..) = queue.built(12).unwrap();
    assert_eq!((k, commit), (2, head(12)));
    assert_eq!(made_on_github(&queue), NO_CALLS);
}

#[test]
fn a_head_that_holds_the_tip_and_adds_nothing_waits_for_a_person() {
    let queue = Queue::with(&[12]);
    queue.rig.fake.put_empty_head_on(REPO, &head(12), TIP);
    let board = queue.passes(4);
    let card = queue.card(&board, 12);
    assert_eq!(card.state, RunQueueState::Person, "{:?}", queue.steps(12));
    assert_eq!(keys(&card), ["nothing-to-merge:1"]);
    assert_eq!(card.holds[0].text, "It adds nothing to main.");
    assert_eq!(queue.built(12), None);
    assert_eq!(queue.calls(Op::SquashMerge), Vec::<String>::new());
    assert_eq!(made_on_github(&queue), NO_CALLS);
}

#[test]
fn a_head_that_is_the_tip_waits_for_a_person() {
    let queue = holding(&[12]);
    queue.main_is_at(&head(12));
    queue.main_says(&head(12), "success");
    let board = queue.passes(4);
    let card = queue.card(&board, 12);
    assert_eq!(card.state, RunQueueState::Person, "{:?}", queue.steps(12));
    assert_eq!(keys(&card), ["nothing-to-merge:1"]);
    assert_eq!(queue.calls(Op::SquashMerge), Vec::<String>::new());
    assert_eq!(made_on_github(&queue), NO_CALLS);
}

#[test]
fn a_tip_moved_to_another_commit_the_head_holds_merges_whatever_files_it_changes() {
    let queue = Queue::with(&[12]);
    queue.rig.fake.put_head_on(REPO, MOVED, TIP);
    queue.rig.fake.put_head_on(REPO, &head(12), MOVED);
    queue.config_at(MOVED, CONFIG);
    queue.main_says(MOVED, "success");
    let protected = Comparison {
        files: vec![ComparedFile {
            filename: ".github/workflows/check.yml".into(),
            previous_filename: None,
            status: "modified".into(),
        }],
        complete: true,
        holds_base: true,
    };
    for on in [TIP, MOVED] {
        let fake = &queue.rig.fake;
        fake.put_comparison(REPO, on, &head(12), protected.clone());
    }
    queue.pass();
    let (_, commit, _, on) = queue.built(12).unwrap();
    assert_eq!((commit, on.as_str()), (head(12), TIP));
    queue.rig.fake.before(Op::SquashMessage, |fake| {
        fake.set_tip(REPO, "main", MOVED);
    });
    queue.pass();
    assert_eq!(queue.landed_as(12), None);
    for _ in 0..4 {
        let board = queue.passes(1);
        if queue.landed_as(12).is_some() {
            assert_eq!(board.line, None);
            break;
        }
        assert_ne!(queue.card(&board, 12).state, RunQueueState::Person);
    }
    let (k, commit, _, on) = queue.built(12).unwrap();
    assert_eq!((k, commit, on.as_str()), (2, head(12), MOVED));
    assert!(queue.landed_as(12).is_some(), "{:?}", queue.steps(12));
}

#[test]
fn checks_that_change_after_the_head_is_judged_are_the_ones_recorded() {
    let gated = head(12);
    for (state, result, built) in [
        (CheckState::Failed, Some("failed lint"), 2),
        (CheckState::Pending, None, 1),
        (CheckState::Missing, Some("no-result lint"), 2),
    ] {
        let queue = holding(&[12]);
        queue.pass();
        let before = queue.steps(12).len();
        queue.rig.fake.before(Op::ActionsChecks, move |fake| {
            fake.before(Op::ActionsChecks, move |fake| {
                let changed = CheckStatus {
                    name: "lint".into(),
                    state,
                    conclusion: String::new(),
                    url: Some(lint(12)),
                };
                fake.put_actions_checks(REPO, &head(12), vec![changed]);
            });
        });
        queue.pass();
        let steps = queue.steps(12);
        let recorded: Vec<&String> = steps[before..]
            .iter()
            .filter(|step| step.starts_with("queue-result"))
            .collect();
        let expected: Vec<String> = result
            .map(|result| format!("queue-result {gated} 1 {result}"))
            .into_iter()
            .collect();
        assert_eq!(recorded, expected.iter().collect::<Vec<_>>(), "{state:?}");
        assert_eq!(queue.built(12).unwrap().0, built, "{state:?}");
        assert_eq!(queue.calls(Op::SquashMerge), Vec::<String>::new());
    }
}
