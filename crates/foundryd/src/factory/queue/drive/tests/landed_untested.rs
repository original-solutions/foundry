use super::landing::OTHER_TREE;
use super::*;
use crate::factory::github::fake::FakeMerge;

fn passed(prs: &[u64]) -> Queue {
    let queue = Queue::with(prs);
    queue.passes(prs.len());
    for pr in prs {
        queue.candidate_says(*pr, "success");
    }
    queue.tests_only(|| drop(queue.pass()));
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
    use crate::factory::queue::history::Made;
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

fn rebuilt_after_the_branch_moved(says: Option<&str>) -> Queue {
    let queue = passed(&[12, 13]);
    queue.main_is_at(MOVED);
    queue.main_says(MOVED, "success");
    queue.passes(2);
    let (k, _, _, on) = queue.built(12).unwrap();
    assert_eq!((k, on.as_str()), (2, MOVED), "{:?}", queue.steps(12));
    if let Some(says) = says {
        queue.candidate_says(12, says);
        queue.tests_only(|| drop(queue.pass()));
    }
    queue
}

#[test]
fn one_a_person_merged_while_its_next_build_had_not_passed_is_named() {
    for says in [None, Some("failure")] {
        for ends in [false, true] {
            for onto in [MOVED.to_owned(), "d".repeat(40)] {
                let case = format!("says: {says:?}, ended: {ends}, onto: {onto}");
                let queue = rebuilt_after_the_branch_moved(says);
                queue.main_is_at(&onto);
                let other = FakeMerge::Tree(OTHER_TREE.into());
                queue.rig.fake.put_merge(REPO, &onto, &head(12), other);
                a_person_merges(&queue, 12);
                if ends {
                    queue.ends(&run_of(12, 1));
                }
                let board = queue.passes(2);
                assert_eq!(line(&board), Some((OTHER_COMMIT, false)), "{case}");
            }
        }
    }
}

#[test]
fn one_a_person_merged_with_another_tree_after_two_builds_passed_is_held_to_the_last() {
    for ends in [false, true] {
        let queue = rebuilt_after_the_branch_moved(Some("success"));
        let past = crate::factory::queue::history::read(&queue.rig.events(&run_of(12, 1))).past;
        assert_eq!(past.passed, BTreeSet::from([1, 2]), "ended: {ends}");
        let other = FakeMerge::Tree(OTHER_TREE.into());
        queue.rig.fake.put_merge(REPO, MOVED, &head(12), other);
        a_person_merges(&queue, 12);
        if ends {
            queue.ends(&run_of(12, 1));
        }
        let board = queue.passes(2);
        assert_eq!(line(&board), Some((OTHER_CONTENT, true)), "ended: {ends}");
    }
}

#[test]
fn one_read_that_fails_does_not_hide_another_that_landed_untested() {
    let queue = passed(&[12, 13]);
    lands_with_another_tree(&queue);
    for pr in [12, 13] {
        queue.ends(&run_of(pr, 1));
    }
    let before = asked(&queue);
    queue.rig.fake.fail(Op::PullToMerge, 1);
    let board = queue.pass();
    assert_eq!(queue.calls(Op::PullToMerge).split_off(before), ["13", "12"]);
    assert_eq!(line(&board), Some((OTHER_CONTENT, true)));
}

#[test]
fn one_github_does_not_know_does_not_hold_the_queue_back() {
    let queue = passed(&[12, 13]);
    for pr in [12, 13] {
        queue.ends(&run_of(pr, 1));
    }
    queue.rig.fake.remove_pull(REPO, 13);
    queue.main_is_at(MOVED);
    queue.main_says(MOVED, "success");
    queue.ready(14);
    let before = asked(&queue);
    let board = queue.passes(2);
    let read = queue.calls(Op::PullToMerge).split_off(before);
    assert!(read.contains(&"13".to_owned()), "{read:?}");
    assert_eq!(line(&board), None);
    let (_, _, _, on) = queue.built(14).unwrap();
    assert_eq!(on, MOVED);
}

fn twelve_that_passed_and_ended() -> Queue {
    let queue = Queue::new();
    let prs: Vec<u64> = (12..24).collect();
    for three in prs.chunks(3) {
        for pr in three {
            queue.ready(*pr);
        }
        queue.passes(3);
        for pr in three {
            queue.candidate_says(*pr, "success");
        }
        queue.tests_only(|| drop(queue.pass()));
        for pr in three {
            queue.ends(&run_of(*pr, 1));
        }
    }
    queue
}

#[test]
fn a_branch_read_for_every_pull_request_does_not_wait_when_they_are_asked_about_again() {
    let queue = twelve_that_passed_and_ended();
    queue.main_is_at(MOVED);
    queue.main_says(MOVED, "success");
    queue.passes(2);
    assert_eq!(line(&queue.pass()), None);
    queue.later(2 * MINUTE);
    queue.ready(24);
    let before = asked(&queue);
    assert_eq!(line(&queue.pass()), None);
    let read = queue.calls(Op::PullToMerge).split_off(before);
    let ended = read.iter().filter(|pr| *pr != "24").count();
    assert_eq!(ended, 10, "{read:?}");
    let (_, _, _, on) = queue.built(24).unwrap();
    assert_eq!(on, MOVED);
}

#[test]
fn a_pass_reads_ten_that_may_have_landed_and_builds_nothing_until_it_has_read_them_all() {
    let queue = twelve_that_passed_and_ended();
    lands_with_another_tree(&queue);
    queue.ready(24);
    let before = asked(&queue);
    let board = queue.pass();
    let read = queue.calls(Op::PullToMerge).split_off(before);
    let ended = read.iter().filter(|pr| *pr != "24").count();
    assert_eq!(ended, 10, "{read:?}");
    assert_eq!(line(&board), Some(("Waiting for GitHub to answer", false)));
    assert_eq!(queue.built(24), None);
    assert_eq!(line(&queue.pass()), Some((OTHER_CONTENT, true)));
    assert_eq!(queue.built(24), None);
}

#[test]
fn a_stopped_queue_keeps_its_line_while_a_moved_branch_is_not_all_read() {
    let queue = twelve_that_passed_and_ended();
    let stop = QueueStop {
        why: QueueStopWhy::OtherContent {
            pull: 12,
            commit: TIP.into(),
        },
        tip: TIP.into(),
        tried_again: false,
    };
    let records = queue.rig.ledger.queue_records();
    records.stop(project_id(), stop).unwrap();
    queue.main_is_at(MOVED);
    queue.main_says(MOVED, "success");
    let before = asked(&queue);
    let board = queue.pass();
    assert_eq!(asked(&queue), before + 10);
    assert_eq!(line(&board), Some((OTHER_CONTENT, true)));
    assert_eq!(line(&queue.pass()), Some((OTHER_CONTENT, true)));
    assert_eq!(asked(&queue), before + 12);
}
