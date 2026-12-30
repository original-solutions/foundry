use super::*;
use crate::factory::github::fake::{FakeMerge, SQUASHED_AS};
use crate::factory::github::read::Mergeable;
use crate::factory::runs::feedback;

pub(super) fn github_says(queue: &Queue, pr: u64, mergeable: Mergeable) {
    let fake = &queue.rig.fake;
    let mut pull = fake
        .quietly(|| fake.pull_request(REPO, pr))
        .unwrap()
        .unwrap();
    pull.mergeable = mergeable;
    fake.set_pull(REPO, pull);
}

pub(super) fn that_wait(prs: &[u64]) -> Queue {
    let queue = Queue::with(prs);
    for pr in prs {
        github_says(&queue, *pr, Mergeable::Unknown);
    }
    queue
}

pub(super) fn joins_and_waits(queue: &Queue, pr: u64) {
    queue.ready(pr);
    github_says(queue, pr, Mergeable::Unknown);
}

pub(super) fn a_new_head_waits(queue: &Queue, pr: u64) {
    queue.next_run_at(pr, &"e".repeat(40));
    github_says(queue, pr, Mergeable::Unknown);
}

pub(super) fn landed(queue: &Queue) -> Vec<u64> {
    let known = queue.pulls.borrow().clone();
    known
        .into_iter()
        .filter(|pr| queue.landed_as(*pr).is_some())
        .collect()
}

pub(super) fn merge_order(queue: &Queue) -> Vec<String> {
    let sent = queue.calls(Op::SquashMerge);
    sent.iter()
        .filter_map(|line| line.split(' ').next().map(str::to_owned))
        .collect()
}

fn asks(queue: &Queue, run: &RunId) -> usize {
    let steps = queue.rig.steps(run);
    steps
        .iter()
        .filter(|step| step.starts_with("resolve-conflicts-asked"))
        .count()
}

fn makes_nothing(queue: &Queue) {
    for op in [Op::MergeIntoQueueRef, Op::CreateQueueRef, Op::CommitTree] {
        assert_eq!(queue.calls(op), Vec::<String>::new());
    }
    assert_eq!(queue.refs(), Vec::<String>::new());
}

#[test]
fn two_pull_requests_go_from_joining_to_merged_with_no_ref_and_no_commit_made() {
    let queue = Queue::with(&[12, 13]);
    let mut seen = Vec::new();
    for _ in 0..3 {
        queue.pass();
        seen.extend(queue.refs());
    }
    assert_eq!(landed(&queue), [12, 13]);
    assert_eq!(seen, Vec::<String>::new());
    makes_nothing(&queue);
}

#[test]
fn one_alone_merges_its_gated_head_on_the_pass_it_joins() {
    let queue = Queue::with(&[12]);
    queue.pass();
    assert_eq!(landed(&queue), [12]);
    let sent = queue.calls(Op::SquashMerge);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].contains(&head(12)), "{sent:?}");
    let steps = queue.rig.steps(&run_of(12, 1));
    let sent = steps.iter().filter(|step| step.starts_with("merge-sent"));
    assert_eq!(sent.count(), 1, "{steps:?}");
}

#[test]
fn everything_mergeable_goes_in_one_pass_in_the_order_of_the_queue() {
    let queue = Queue::with(&[12, 13, 14, 15]);
    queue.pass();
    assert_eq!(landed(&queue), [12, 13, 14, 15]);
    assert_eq!(merge_order(&queue), ["12", "13", "14", "15"]);
}

#[test]
fn one_github_has_not_worked_out_holds_nobody_and_is_asked_about_again() {
    let queue = Queue::with(&[12, 13]);
    github_says(&queue, 12, Mergeable::Unknown);
    let board = queue.pass();
    assert_eq!(landed(&queue), [13]);
    let card = queue.card(&board, 12);
    assert_eq!(card.state, RunQueueState::Waiting);
    assert_eq!(card.holds, []);
    assert_eq!(queue.words(12), ["queue-joined"]);
    github_says(&queue, 12, Mergeable::Mergeable);
    queue.pass();
    assert_eq!(landed(&queue), [12, 13]);
}

#[test]
fn one_that_conflicts_gets_its_round_on_that_pass_and_the_others_merge() {
    let queue = Queue::with(&[12, 13]);
    github_says(&queue, 12, Mergeable::Conflicting);
    let board = queue.pass();
    assert_eq!(landed(&queue), [13]);
    let run = run_of(12, 1);
    assert_eq!(
        queue.last_step(12),
        format!("queue-sent-back {} conflict", head(12))
    );
    assert_eq!(asks(&queue, &run), 1);
    assert!(feedback::waiting(&queue.rig.events(&run)));
    let card = queue.card(&board, 12);
    assert_eq!(card.state, RunQueueState::Out);
    assert_eq!(
        card.why.as_deref(),
        Some("a round of feedback or a conflict is waiting")
    );
}

#[test]
fn one_that_comes_to_conflict_with_the_one_that_just_merged_gets_its_round_in_the_same_pass() {
    let queue = Queue::with(&[12, 13]);
    queue
        .rig
        .fake
        .put_merge(REPO, SQUASHED_AS, &head(13), FakeMerge::Conflict);
    queue.pass();
    assert_eq!(landed(&queue), [12]);
    assert_eq!(
        queue.last_step(13),
        format!("queue-sent-back {} conflict", head(13))
    );
}

#[test]
fn a_third_conflict_on_one_pull_request_starts_a_third_round_and_its_next_head_merges() {
    let queue = Queue::with(&[12]);
    let heads = ["1", "2", "3"].map(|digit| digit.repeat(40));
    for (index, next) in heads.iter().enumerate() {
        github_says(&queue, 12, Mergeable::Conflicting);
        queue.pass();
        let run = queue.run(12);
        assert_eq!(asks(&queue, &run), 1, "conflict {}", index + 1);
        queue.pass();
        assert_eq!(asks(&queue, &run), 1, "conflict {}", index + 1);
        queue.next_run_at(12, next);
    }
    queue.pass();
    assert_eq!(landed(&queue), [12], "{:?}", queue.steps(12));
    assert!(queue.calls(Op::SquashMerge)[0].contains(&heads[2]));
}

#[test]
fn a_red_default_branch_is_named_and_stops_nothing() {
    for conclusion in ["failure", "running", "cancelled"] {
        let queue = Queue::with(&[12, 13]);
        queue.main_says(TIP, conclusion);
        queue.pass();
        assert_eq!(landed(&queue), [12, 13], "{conclusion}");
    }
}

#[test]
fn the_column_says_the_default_branch_is_red_while_a_required_check_failed_on_its_tip() {
    let queue = Queue::with(&[12]);
    github_says(&queue, 12, Mergeable::Unknown);
    queue.main_says(TIP, "failure");
    let board = queue.pass();
    let says = board.line.and_then(|line| line.line);
    assert_eq!(says.as_deref(), Some("main is red: lint"));
    queue.main_is_at(MOVED);
    let board = queue.pass();
    assert_eq!(board.line, None);
}

#[test]
fn no_run_on_the_default_branch_stops_nothing_and_says_nothing() {
    let queue = Queue::with(&[12, 13]);
    queue.main_is_at(MOVED);
    github_says(&queue, 13, Mergeable::Unknown);
    let board = queue.pass();
    assert_eq!(landed(&queue), [12]);
    assert_eq!(board.line, None);
}

mod refused {
    use super::*;

    #[test]
    fn because_the_default_branch_moved_it_merges_on_the_next_pass() {
        let queue = Queue::with(&[12, 13]);
        queue.rig.fake.refuse_merge(
            REPO,
            12,
            "Base branch was modified. Review and try the merge again.",
        );
        let board = queue.pass();
        assert_eq!(landed(&queue), [13]);
        assert_eq!(queue.card(&board, 12).state, RunQueueState::Waiting);
        assert_eq!(queue.card(&board, 12).holds, []);
        queue.rig.fake.accept_merge(REPO, 12);
        queue.pass();
        assert_eq!(landed(&queue), [12, 13]);
    }

    #[test]
    fn because_it_came_to_conflict_it_gets_its_round_on_the_next_pass() {
        let queue = Queue::with(&[12, 13]);
        queue
            .rig
            .fake
            .refuse_merge(REPO, 12, "Pull Request has merge conflicts");
        queue.rig.fake.before(Op::SquashMerge, |fake| {
            let mut pull = fake
                .quietly(|| fake.pull_request(REPO, 12))
                .unwrap()
                .unwrap();
            pull.mergeable = Mergeable::Conflicting;
            fake.set_pull(REPO, pull);
        });
        let board = queue.pass();
        assert_eq!(landed(&queue), [13]);
        assert_eq!(queue.card(&board, 12).holds, []);
        queue.pass();
        assert_eq!(asks(&queue, &run_of(12, 1)), 1, "{:?}", queue.steps(12));
    }

    #[test]
    fn for_a_conflict_its_mergeability_does_not_show_yet_it_gets_its_round() {
        let queue = Queue::with(&[12, 13]);
        queue
            .rig
            .fake
            .refuse_merge(REPO, 12, "Pull Request has merge conflicts");
        let board = queue.pass();
        assert_eq!(landed(&queue), [13]);
        let card = queue.card(&board, 12);
        assert_eq!(card.state, RunQueueState::Waiting);
        assert_eq!(card.holds, []);
        github_says(&queue, 12, Mergeable::Conflicting);
        queue.pass();
        assert_eq!(asks(&queue, &run_of(12, 1)), 1, "{:?}", queue.steps(12));
    }

    #[test]
    fn while_its_mergeability_is_unknown_it_merges_once_github_knows() {
        let queue = Queue::with(&[12, 13]);
        queue
            .rig
            .fake
            .refuse_merge(REPO, 12, "Pull Request is not mergeable");
        queue.rig.fake.before(Op::SquashMerge, |fake| {
            let mut pull = fake
                .quietly(|| fake.pull_request(REPO, 12))
                .unwrap()
                .unwrap();
            pull.mergeable = Mergeable::Unknown;
            fake.set_pull(REPO, pull);
        });
        let board = queue.pass();
        assert_eq!(landed(&queue), [13]);
        let card = queue.card(&board, 12);
        assert_eq!(card.state, RunQueueState::Waiting);
        assert_eq!(card.holds, []);
        github_says(&queue, 12, Mergeable::Mergeable);
        queue.rig.fake.accept_merge(REPO, 12);
        queue.pass();
        assert_eq!(landed(&queue), [12, 13]);
        let sent = queue.calls(Op::SquashMerge);
        let of_12 = sent.iter().filter(|line| line.contains(&head(12)));
        assert_eq!(of_12.count(), 2, "{sent:?}");
    }

    #[test]
    fn for_another_reason_it_is_held_with_githubs_words_and_the_ones_behind_go_on() {
        let queue = Queue::with(&[12, 13]);
        queue
            .rig
            .fake
            .refuse_merge(REPO, 12, "2 of 3 required status checks are expected.");
        let board = queue.passes(3);
        assert_eq!(landed(&queue), [13]);
        let card = queue.card(&board, 12);
        assert_eq!(card.state, RunQueueState::Person);
        assert_eq!(card.holds.len(), 1, "{card:?}");
        assert_eq!(
            card.holds[0].text,
            "GitHub refused the merge: 2 of 3 required status checks are expected."
        );
        let sent = queue.calls(Op::SquashMerge);
        let of_12 = sent.iter().filter(|line| line.contains(&head(12)));
        assert_eq!(of_12.count(), 1, "{sent:?}");
    }
}
