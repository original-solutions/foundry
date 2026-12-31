use super::direct::that_wait;
use super::*;
use crate::factory::github::read::{IssueSnapshot, SnapshotIssue};

pub(super) fn waits_for(number: u64, blocker: u64) -> SnapshotIssue {
    SnapshotIssue {
        number: number.into(),
        title: "Waits".into(),
        body: format!("Do it.\n\n## Depends on\n- #{blocker}\n"),
        updated_at: LABELED_AT.into(),
        author: None,
        assignees: Vec::new(),
        labels: vec!["factory:ready".into()],
    }
}

#[test]
fn one_whose_issue_blocks_others_is_ahead_of_an_older_one() {
    let mut queue = that_wait(&[12, 13, 14]);
    queue.rig.snapshot = Some(Arc::new(IssueSnapshot {
        read_at: std::time::Duration::ZERO,
        label_writes: 0,
        issues: vec![
            waits_for(101, issue_of(14)),
            waits_for(102, issue_of(14)),
            waits_for(103, issue_of(13)),
        ],
        cut: false,
    }));
    let board = queue.passes(3);
    let place = |pull| queue.card(&board, pull).place;
    assert_eq!(
        [place(14), place(13), place(12)],
        [Some(1), Some(2), Some(3)]
    );
}

#[test]
fn one_marked_merge_next_is_first_and_its_card_says_so() {
    let queue = that_wait(&[12, 13, 14, 15]);
    let records = queue.rig.ledger.queue_records();
    records.next(project_id(), &run_of(15, 1)).unwrap();
    let board = queue.pass();
    let card = queue.card(&board, 15);
    assert!(card.next, "{card:?}");
    assert_eq!(card.place, Some(1));
    assert!(!queue.card(&board, 12).next);
}

#[test]
fn two_marked_merge_next_are_first_in_the_order_they_were_marked() {
    let queue = that_wait(&[12, 13, 14, 15]);
    let records = queue.rig.ledger.queue_records();
    records.next(project_id(), &run_of(15, 1)).unwrap();
    records.next(project_id(), &run_of(14, 1)).unwrap();
    let board = queue.passes(2);
    for (pull, place) in [(15, 1), (14, 2)] {
        let card = queue.card(&board, pull);
        assert!(card.next, "{card:?}");
        assert_eq!(card.place, Some(place), "#{pull}");
    }
}
