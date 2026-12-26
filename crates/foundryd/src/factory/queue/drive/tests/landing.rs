use super::*;
use crate::factory::github::fake::FakeMerge;

pub(super) const OTHER_TREE: &str = "dddddddddddddddddddddddddddddddddddddddd";

fn one_whose_landing_is_asked(answer: impl Fn(&Queue, &str) -> Option<FakeMerge>) -> Queue {
    let queue = Queue::with(&[12, 13]);
    queue.passes(2);
    queue.candidate_says(12, "success");
    queue.candidate_says(13, "failure");
    queue.tests_only(|| {
        queue.pass();
        queue.candidate_says(13, "failure");
        queue.pass();
    });
    assert_eq!(queue.built(13).unwrap().0, 2, "{:?}", queue.steps(13));
    let landed = queue.main_carries(12);
    if let Some(answer) = answer(&queue, &landed) {
        queue.rig.fake.put_merge(REPO, &landed, &head(13), answer);
    }
    queue
}

fn says(queue: &Queue, word: &str) -> Vec<String> {
    let steps = queue.steps(13);
    steps
        .into_iter()
        .filter(|step| step.starts_with(word))
        .collect()
}

#[test]
fn a_landing_that_conflicts_sends_it_back_for_the_conflict() {
    let queue = one_whose_landing_is_asked(|_, _| Some(FakeMerge::Conflict));
    queue.passes(3);
    assert_eq!(
        says(&queue, "queue-sent-back"),
        [format!("queue-sent-back {} conflict", head(13))],
        "{:?}",
        queue.steps(13)
    );
}

#[test]
fn a_landing_with_another_tree_is_built_again_on_the_tip_and_not_sent_back() {
    let queue = one_whose_landing_is_asked(|_, _| Some(FakeMerge::Tree(OTHER_TREE.into())));
    queue.passes(3);
    assert_eq!(says(&queue, "queue-sent-back"), Vec::<String>::new());
    let (k, _, tree, on) = queue.built(13).unwrap();
    assert_eq!(k, 3, "{:?}", queue.steps(13));
    assert_eq!(tree, OTHER_TREE);
    let tip = queue.rig.fake.branch_tip(REPO, "main").unwrap();
    assert_eq!(on, tip);
}

#[test]
fn a_landing_that_changes_nothing_waits_for_a_person() {
    let queue = one_whose_landing_is_asked(|queue, landed| {
        let shape = queue.rig.fake.commit_shape(REPO, landed).unwrap();
        Some(FakeMerge::Tree(shape.tree))
    });
    let board = queue.passes(3);
    let card = queue.card(&board, 13);
    assert_eq!(card.state, RunQueueState::Person, "{:?}", queue.steps(13));
    assert!(keys(&card)[0].starts_with("nothing-to-merge:"), "{card:?}");
    assert_eq!(says(&queue, "queue-sent-back"), Vec::<String>::new());
}

#[test]
fn a_landing_github_refuses_holds_it_with_githubs_words_and_leaves_no_branch() {
    let words = "Resource not accessible by integration";
    let queue = one_whose_landing_is_asked(|_, _| Some(FakeMerge::Refused(words.into())));
    let board = queue.passes(3);
    let card = queue.card(&board, 13);
    assert_eq!(card.state, RunQueueState::Person, "{:?}", queue.steps(13));
    assert_eq!(keys(&card), ["build-refused:2"]);
    assert_eq!(
        card.holds[0].text,
        format!("GitHub refused to build its candidate: {words}")
    );
    assert_eq!(says(&queue, "queue-sent-back"), Vec::<String>::new());
    assert_eq!(queue.refs(), Vec::<String>::new());
}
