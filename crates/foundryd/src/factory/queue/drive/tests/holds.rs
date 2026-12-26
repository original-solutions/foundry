use super::*;
use crate::factory::github::fake::FakeMerge;

fn is_sent_back(queue: &Queue, pr: u64) {
    let steps = queue.steps(pr);
    let back = steps
        .iter()
        .filter(|step| step.starts_with("queue-sent-back"))
        .count();
    assert_eq!(back, 1, "{steps:?}");
}

pub(super) fn sent_back_in_two_runs() -> Queue {
    let queue = Queue::with(&[12]);
    queue.fails_on_the_tip(12);
    is_sent_back(&queue, 12);
    queue.next_run(12);
    queue.fails_on_the_tip(12);
    is_sent_back(&queue, 12);
    queue
}

fn waits_for(queue: &Queue, pr: u64, key: &str, text: &str) {
    let board = queue.passes(3);
    let card = queue.card(&board, pr);
    assert_eq!(card.state, RunQueueState::Person, "{card:?}");
    assert_eq!(keys(&card), [key]);
    assert_eq!(card.holds[0].text, text);
    assert_eq!(queue.refs(), Vec::<String>::new());
}

fn a_press_lets_it_join_again(queue: &Queue, pr: u64, key: &str) {
    let before = queue.built(pr).map(|built| built.0);
    let held = queue.steps(pr);
    queue.press(pr, &[]);
    queue.passes(2);
    assert_eq!(queue.steps(pr), held);
    queue.press(pr, &[key]);
    let board = queue.passes(2);
    let card = queue.card(&board, pr);
    assert_eq!(card.state, RunQueueState::Testing, "{:?}", queue.steps(pr));
    assert!(
        queue
            .steps(pr)
            .contains(&format!("queue-joined {} press", head(pr)))
    );
    assert!(queue.built(pr).map(|built| built.0) > before);
}

#[test]
fn one_sent_back_once_in_each_of_two_runs_is_held_the_third_time() {
    let mut queue = sent_back_in_two_runs();
    let third = queue.next_run(12);
    queue.fails_on_the_tip(12);
    let held = queue.steps_of(&third);
    assert!(
        !held.iter().any(|step| step.starts_with("queue-sent-back")),
        "{held:?}"
    );
    let words = "The queue sent it back twice, and it failed again: lint.";
    waits_for(&queue, 12, "sent-back-twice:6", words);
    queue.restart();
    waits_for(&queue, 12, "sent-back-twice:6", words);
    a_press_lets_it_join_again(&queue, 12, "sent-back-twice:6");
}

#[test]
fn a_new_run_does_not_clear_that_it_was_sent_back_twice() {
    let queue = sent_back_in_two_runs();
    queue.next_run(12);
    queue.fails_on_the_tip(12);
    queue.next_run(12);
    waits_for(
        &queue,
        12,
        "sent-back-twice:6",
        "The queue sent it back twice, and it failed again: lint.",
    );
    a_press_lets_it_join_again(&queue, 12, "sent-back-twice:6");
}

#[test]
fn one_that_conflicts_after_two_send_backs_is_held_with_that_said() {
    let queue = sent_back_in_two_runs();
    queue.next_run(12);
    queue
        .rig
        .fake
        .put_merge(REPO, TIP, &head(12), FakeMerge::Conflict);
    waits_for(
        &queue,
        12,
        "sent-back-twice:5",
        "The queue sent it back twice, and it conflicts with main again.",
    );
}

#[test]
fn one_with_nothing_to_merge_against_the_tip_waits_for_a_person() {
    let mut queue = Queue::with(&[12]);
    let tree = queue
        .rig
        .ctx()
        .tracker()
        .unwrap()
        .commit_shape(REPO, TIP)
        .unwrap()
        .tree;
    queue
        .rig
        .fake
        .put_merge(REPO, TIP, &head(12), FakeMerge::Tree(tree));
    let words = "It adds nothing to main.";
    waits_for(&queue, 12, "nothing-to-merge:1", words);
    queue.restart();
    waits_for(&queue, 12, "nothing-to-merge:1", words);
    queue
        .rig
        .fake
        .put_merge(REPO, TIP, &head(12), FakeMerge::Tree("d".repeat(40)));
    a_press_lets_it_join_again(&queue, 12, "nothing-to-merge:1");
}

#[test]
fn one_github_refused_to_build_waits_for_a_person_and_stops_no_other() {
    let queue = Queue::with(&[12, 13]);
    queue
        .rig
        .fake
        .refuse_queue_ref(REPO, "Resource not accessible by integration");
    let board = queue.passes(3);
    let card = queue.card(&board, 12);
    assert_eq!(card.state, RunQueueState::Person);
    assert_eq!(keys(&card), ["build-refused:1"]);
    assert_eq!(
        card.holds[0].text,
        "GitHub refused to build its candidate: Resource not accessible by integration"
    );
    assert_eq!(board.line, None);
    assert_eq!(queue.card(&board, 13).state, RunQueueState::Testing);
    a_press_lets_it_join_again(&queue, 12, "build-refused:1");
}

#[test]
fn a_press_on_one_head_does_not_let_a_later_head_join() {
    let mut queue = sent_back_in_two_runs();
    queue.next_run(12);
    queue.fails_on_the_tip(12);
    a_press_lets_it_join_again(&queue, 12, "sent-back-twice:6");
    let moved = "9".repeat(40);
    queue.next_run_at(12, &moved);
    let words = "The queue sent it back twice, and it failed again: lint.";
    let waits = |queue: &Queue| {
        let board = queue.passes(3);
        let card = queue.card(&board, 12);
        assert_eq!(card.state, RunQueueState::Person, "{:?}", queue.steps(12));
        assert_eq!(
            (card.head.as_str(), keys(&card)),
            (moved.as_str(), vec!["sent-back-twice:6"])
        );
        assert_eq!(card.holds[0].text, words);
        assert_eq!(
            queue.steps(12),
            [format!("queue-cleared {} 7", head(12))],
            "only the old head's branch is cleared"
        );
    };
    waits(&queue);
    queue.restart();
    waits(&queue);
    queue.press(12, &["sent-back-twice:6"]);
    let board = queue.passes(2);
    assert_eq!(queue.card(&board, 12).state, RunQueueState::Testing);
    assert_eq!(queue.steps(12)[1], format!("queue-joined {moved} press"));
}

mod candidate_files {
    use super::*;
    use crate::factory::github::read::{ComparedFile, Comparison};

    const KEY: &str = "path:.github/workflows/check.yml";
    const WORDS: &str = "Merged with the default branch, it changes the protected file \
                         .github/workflows/check.yml, which its own diff does not.";
    const UNREAD: &str =
        "The files it changes once merged with the default branch could not all be read.";

    fn changes(path: &str, complete: bool) -> Comparison {
        Comparison {
            files: vec![ComparedFile {
                filename: path.into(),
                previous_filename: None,
                status: "modified".into(),
            }],
            complete,
        }
    }

    fn compared(comparison: Comparison) -> Queue {
        let queue = Queue::with(&[12, 13]);
        queue.pass();
        let commit = queue.built(12).unwrap().1;
        queue
            .rig
            .fake
            .put_comparison(REPO, TIP, &commit, comparison);
        queue
    }

    fn is_held(queue: &Queue, key: &str, words: &str) {
        let board = queue.passes(4);
        let card = queue.card(&board, 12);
        assert_eq!(card.state, RunQueueState::Person, "{:?}", queue.steps(12));
        assert_eq!(keys(&card), [key]);
        assert_eq!(card.holds[0].text, words);
        assert_eq!(
            *queue.steps(12).last().unwrap(),
            format!("queue-cleared {} 1", head(12)),
            "{:?}",
            queue.steps(12)
        );
        assert!(
            queue
                .steps(12)
                .contains(&format!("queue-left {} {words}", head(12)))
        );
        assert_eq!(queue.built(12).unwrap().0, 1);
        assert_eq!(queue.card(&board, 13).state, RunQueueState::Testing);
        assert_eq!(queue.built(13).unwrap().3, TIP);
    }

    fn the_press_lets_it_in(queue: &Queue, key: &str) {
        a_press_lets_it_join_again(queue, 12, key);
        let board = queue.passes(3);
        assert_eq!(queue.card(&board, 12).state, RunQueueState::Testing);
        assert_eq!(queue.built(12).unwrap().0, 2);
    }

    #[test]
    fn a_protected_file_only_the_candidate_changes_waits_for_a_person() {
        let mut queue = compared(changes(".github/workflows/check.yml", true));
        is_held(&queue, KEY, WORDS);
        queue.restart();
        is_held(&queue, KEY, WORDS);
        the_press_lets_it_in(&queue, KEY);
    }

    #[test]
    fn a_comparison_github_cut_short_waits_for_a_person() {
        let queue = compared(changes("src/lib.rs", false));
        is_held(&queue, "candidate-unread", UNREAD);
        the_press_lets_it_in(&queue, "candidate-unread");
    }

    #[test]
    fn a_comparison_github_does_not_have_waits_for_a_person() {
        let queue = Queue::with(&[12, 13]);
        queue.pass();
        let commit = queue.built(12).unwrap().1;
        queue.rig.fake.lose_comparison(REPO, TIP, &commit);
        is_held(&queue, "candidate-unread", UNREAD);
        the_press_lets_it_in(&queue, "candidate-unread");
    }

    #[test]
    fn a_new_head_joins_without_the_old_heads_candidate() {
        let queue = compared(changes(".github/workflows/check.yml", true));
        is_held(&queue, KEY, WORDS);
        queue.next_run_at(12, &"9".repeat(40));
        let board = queue.passes(2);
        assert_eq!(queue.card(&board, 12).state, RunQueueState::Testing);
        assert_eq!(
            queue.steps(12)[0],
            format!("queue-joined {} itself", "9".repeat(40))
        );
    }
}
