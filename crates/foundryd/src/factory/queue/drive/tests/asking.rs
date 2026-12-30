use super::direct::that_wait;
use super::*;
use crate::factory::github::fake::FakeMerge;
use crate::factory::github::read::{IssueSnapshot, SnapshotIssue};

const FACTS: [Op; 3] = [Op::ReviewState, Op::InstructorWords, Op::PullToMerge];

fn asked(queue: &Queue) -> Vec<usize> {
    FACTS.iter().map(|op| queue.calls(*op).len()).collect()
}

fn under_press(pr: u64) -> Queue {
    let mut queue = Queue::with(&[pr]);
    queue.rig.settings.project.merge_queue = MergeQueue::Press;
    let board = queue.pass();
    assert_eq!(keys(&queue.card(&board, pr)), ["press"]);
    queue
}

fn open_issue(number: u64) -> SnapshotIssue {
    SnapshotIssue {
        number,
        title: "Open".into(),
        body: "Do it.\n".into(),
        updated_at: LABELED_AT.into(),
        author: None,
        assignees: Vec::new(),
        labels: vec!["factory:pr-open".into()],
    }
}

#[test]
fn one_that_waits_for_a_person_is_read_from_github_once_in_two_minutes() {
    let queue = under_press(12);
    let first = asked(&queue);
    assert!(first.iter().all(|times| *times > 0), "{first:?}");
    let board = queue.passes(3);
    assert_eq!(keys(&queue.card(&board, 12)), ["press"]);
    assert_eq!(asked(&queue), first);
    queue.later(2 * MINUTE);
    queue.pass();
    let again: Vec<usize> = first.iter().map(|times| times * 2).collect();
    assert_eq!(asked(&queue), again);
}

#[test]
fn a_press_is_judged_on_what_github_says_now_and_not_on_the_kept_answer() {
    let queue = under_press(12);
    let first = asked(&queue);
    queue.head_says(12, CheckState::Pending);
    queue.press(12, &["press"]);
    let board = queue.pass();
    assert_ne!(asked(&queue), first);
    assert_eq!(queue.steps(12), Vec::<String>::new());
    let card = queue.card(&board, 12);
    assert_eq!(card.state, RunQueueState::Out, "{card:?}");
}

#[test]
fn one_with_a_round_waiting_costs_github_nothing() {
    let queue = Queue::with(&[12]);
    let fake = &queue.rig.fake;
    fake.put_merge(REPO, TIP, &head(12), FakeMerge::Conflict);
    queue.passes(2);
    let label = queue.calls(Op::HasPullLabel).len();
    let first = asked(&queue);
    queue.later(2 * MINUTE);
    let board = queue.pass();
    let card = queue.card(&board, 12);
    assert_eq!(card.why.as_deref(), Some(entry::ROUND_WAITING), "{card:?}");
    assert_eq!(asked(&queue), first);
    assert_eq!(queue.calls(Op::HasPullLabel).len(), label);
}

#[test]
fn an_issue_the_pass_already_read_as_open_is_not_asked_for_again() {
    let mut queue = that_wait(&[12]);
    queue.rig.snapshot = Some(Arc::new(IssueSnapshot {
        read_at: std::time::Duration::ZERO,
        label_writes: 0,
        issues: vec![open_issue(issue_of(12))],
        cut: false,
    }));
    let board = queue.pass();
    assert_eq!(queue.card(&board, 12).state, RunQueueState::Waiting);
    assert_eq!(queue.calls(Op::Issue), Vec::<String>::new());
}
