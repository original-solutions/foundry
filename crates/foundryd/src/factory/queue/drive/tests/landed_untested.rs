use super::landing::OTHER_TREE;
use super::*;
use crate::factory::github::fake::FakeMerge;

fn passed(prs: &[u64]) -> Queue {
    let queue = Queue::with(prs);
    queue.passes(prs.len());
    for pr in prs {
        queue.candidate_says(*pr, "success");
    }
    queue.pass();
    queue
}

fn lands(queue: &Queue, pr: u64) -> String {
    let landed = queue.merges_at_its_candidate(pr);
    let recorded = format!("merge-recorded {} {landed}", head(pr));
    queue.rig.step(&run_of(pr, 1), &recorded);
    queue.ends(&run_of(pr, 1));
    queue.main_says(&landed, "running");
    landed
}

fn line(board: &Board) -> Option<(&str, bool)> {
    let line = board.line.as_ref()?;
    Some((line.line.as_deref()?, line.try_again))
}

#[test]
fn one_that_landed_on_its_own_base_with_another_tree_stops_the_queue() {
    let queue = passed(&[12, 13]);
    let other = FakeMerge::Tree(OTHER_TREE.into());
    queue.rig.fake.put_merge(REPO, TIP, &head(12), other);
    let landed = lands(&queue, 12);
    let said = "Stopped: #12 landed with content that was not tested.";
    assert_eq!(line(&queue.passes(2)), Some((said, true)));
    let records = queue.rig.ledger.queue_records();
    records.ask_try_again(project_id()).unwrap();
    queue.main_says(&landed, "success");
    assert_eq!(line(&queue.passes(2)), None);
}

#[test]
fn one_that_landed_on_another_commit_is_named_until_the_branch_is_checked() {
    let queue = passed(&[12, 13]);
    queue.main_is_at(MOVED);
    let landed = lands(&queue, 12);
    let said = "#12 landed on a commit it was not tested on";
    assert_eq!(line(&queue.passes(2)), Some((said, false)));
    queue.main_says(&landed, "success");
    assert_eq!(line(&queue.passes(2)), None);
}

#[test]
fn one_built_on_the_one_ahead_landed_as_tested_once_that_one_landed() {
    let queue = passed(&[12, 13, 14]);
    let last = queue.built(14);
    assert!(last.is_some(), "{:?}", queue.steps(14));
    for pr in [12, 13] {
        lands(&queue, pr);
        let board = queue.passes(3);
        assert_eq!(line(&board), None, "after #{pr}");
        assert_eq!(queue.built(14), last, "after #{pr}");
    }
}
