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

fn a_person_merges(queue: &Queue, pr: u64) -> String {
    let landed = queue.merges_at_its_candidate(pr);
    queue.main_says(&landed, "running");
    landed
}

fn asked(queue: &Queue) -> usize {
    queue.calls(Op::PullToMerge).len()
}

const OTHER_CONTENT: &str = "Stopped: #12 landed with content that was not tested.";
const OTHER_COMMIT: &str = "#12 landed on a commit it was not tested on";

fn lands_with_another_tree(queue: &Queue) -> String {
    let other = FakeMerge::Tree(OTHER_TREE.into());
    queue.rig.fake.put_merge(REPO, TIP, &head(12), other);
    a_person_merges(queue, 12)
}

#[test]
fn one_a_person_merged_with_another_tree_stops_the_queue_with_no_merge_recorded() {
    for ends in [false, true] {
        let queue = passed(&[12, 13]);
        lands_with_another_tree(&queue);
        if ends {
            queue.ends(&run_of(12, 1));
        }
        let board = queue.passes(2);
        assert_eq!(line(&board), Some((OTHER_CONTENT, true)), "ended: {ends}");
        assert!(!queue.words(12).contains(&"merge-recorded".to_owned()));
    }
}

#[test]
fn one_a_person_merged_on_another_commit_is_named_with_no_merge_recorded() {
    for ends in [false, true] {
        let queue = passed(&[12, 13]);
        queue.main_is_at(MOVED);
        let landed = a_person_merges(&queue, 12);
        if ends {
            queue.ends(&run_of(12, 1));
        }
        let board = queue.passes(2);
        assert_eq!(line(&board), Some((OTHER_COMMIT, false)), "ended: {ends}");
        queue.main_says(&landed, "success");
        assert_eq!(line(&queue.passes(2)), None, "ended: {ends}");
    }
}

#[test]
fn a_restart_still_finds_what_a_person_merged_untested() {
    let mut queue = passed(&[12, 13]);
    lands_with_another_tree(&queue);
    queue.ends(&run_of(12, 1));
    queue.restart();
    assert_eq!(line(&queue.passes(2)), Some((OTHER_CONTENT, true)));
}

#[test]
fn a_pass_waits_when_github_does_not_say_who_landed_and_then_stops() {
    let queue = passed(&[12]);
    lands_with_another_tree(&queue);
    queue.ends(&run_of(12, 1));
    queue.rig.fake.fail(Op::PullToMerge, 1);
    let waits = Some(("Waiting for GitHub to answer", false));
    assert_eq!(line(&queue.try_pass().unwrap()), waits);
    assert_eq!(line(&queue.passes(2)), Some((OTHER_CONTENT, true)));
}

#[test]
fn a_tip_the_queue_did_not_land_is_asked_about_twice_for_each_pull_request() {
    let queue = passed(&[12]);
    queue.ends(&run_of(12, 1));
    let before = asked(&queue);
    queue.passes(2);
    assert_eq!(asked(&queue), before);
    queue.main_is_at(MOVED);
    queue.passes(2);
    assert_eq!(asked(&queue), before + 1);
    for _ in 0..3 {
        queue.later(2 * MINUTE);
        queue.pass();
    }
    assert_eq!(asked(&queue), before + 2);
    queue.main_is_at(&"d".repeat(40));
    queue.pass();
    assert_eq!(asked(&queue), before + 3);
}

#[test]
fn a_pull_request_closed_and_ended_is_not_asked_about_again() {
    let queue = passed(&[12, 13]);
    let mut pull = FakePull::new(13, "fac/9-1", &head(13)).pull;
    pull.open = false;
    queue.rig.fake.set_pull(REPO, pull);
    queue.ends(&run_of(13, 1));
    queue.main_is_at(MOVED);
    queue.pass();
    let before = asked(&queue);
    queue.main_is_at(&"d".repeat(40));
    queue.passes(2);
    let later = queue.calls(Op::PullToMerge).split_off(before);
    assert!(!later.contains(&"13".to_owned()), "{later:?}");
}

#[test]
fn a_merge_commit_is_matched_by_its_first_parent_only_when_it_is_known_to_be_the_pull_request() {
    use crate::factory::github::read::CommitShape;
    use crate::factory::queue::rules::Content;
    let content = |commit: &str, tree: &str| Content {
        commit: commit.into(),
        tree: tree.into(),
    };
    let past = Past {
        made: vec![Made {
            k: 1,
            head: head(12),
            content: content("made", "tree"),
            on: TIP.into(),
        }],
        passed: BTreeSet::from([1]),
        ..Past::default()
    };
    let shape = CommitShape {
        parents: vec![TIP.into(), head(12)],
        tree: "tree".into(),
    };
    let found = |landed: Option<(u64, String)>| {
        members::merged(&[(12, &past)], "landed", &shape, landed.as_ref())
    };
    assert_eq!(found(None), None);
    let merged = found(Some((12, head(12)))).unwrap();
    assert_eq!((merged.pull, merged.parent), (12, TIP.to_owned()));
    assert_eq!(merged.landed, content("landed", "tree"));
    assert_eq!(found(Some((12, head(13)))), None);
}
