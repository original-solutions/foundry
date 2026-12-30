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

fn never_joined(queue: &Queue, run: &RunId) {
    let steps = queue.steps_of(run);
    assert!(
        !steps
            .iter()
            .any(|step| step.starts_with("queue-joined") || step.starts_with("queue-building")),
        "{steps:?}"
    );
}

const FAILED_LAST: &str = "The queue sent it back twice, the last time because it failed: lint.";

#[test]
fn one_sent_back_once_in_each_of_two_runs_is_held_the_third_time() {
    let mut queue = sent_back_in_two_runs();
    let third = queue.next_run(12);
    waits_for(&queue, 12, "sent-back-twice:4", FAILED_LAST);
    never_joined(&queue, &third);
    assert_eq!(queue.built(12), None);
    queue.restart();
    waits_for(&queue, 12, "sent-back-twice:4", FAILED_LAST);
    never_joined(&queue, &third);
    a_press_lets_it_join_again(&queue, 12, "sent-back-twice:4");
}

#[test]
fn a_new_run_does_not_clear_that_it_was_sent_back_twice() {
    let queue = sent_back_in_two_runs();
    queue.next_run(12);
    a_press_lets_it_join_again(&queue, 12, "sent-back-twice:4");
    queue.fails_on_the_tip(12);
    let held = queue.steps(12);
    assert!(
        !held.iter().any(|step| step.starts_with("queue-sent-back")),
        "{held:?}"
    );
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
    waits_for(&queue, 12, "sent-back-twice:4", FAILED_LAST);
    queue.press(12, &["sent-back-twice:4"]);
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
    a_press_lets_it_join_again(&queue, 12, "sent-back-twice:4");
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

mod sent_back_twice_waits_for_a_press {
    use super::*;

    fn round_at(queue: &Queue, pr: u64, moved: &str, round: u32) {
        let run = queue.run(pr);
        queue.heads.borrow_mut().insert(pr, moved.to_owned());
        queue.opened(pr);
        let branch = format!("fac/{}-1", issue_of(pr));
        queue.rig.write(
            &run,
            Event::FeedbackRelaunching {
                n: round - 1,
                branch: branch.clone(),
                items: vec!["resolve-conflicts".into()],
                left: vec![],
                message: "Resolve the conflicts.".into(),
            },
        );
        queue.told(
            &run,
            "session_launched",
            json!({
                "base": "main", "branch": branch, "model": "opus", "model_instance": null,
                "model_options": null, "resumed_from": null,
                "thread_id": "00000000-0000-0000-0000-0000000005e6", "title": "Make it faster",
                "worktree": "00000000-0000-0000-0000-000000000a11",
            }),
        );
        queue.rig.moved(&run, State::PrOpen, State::Building);
        queue.reviewed(&run, pr, moved, round);
    }

    fn joins(queue: &Queue, pr: u64) -> usize {
        queue
            .steps(pr)
            .iter()
            .filter(|step| step.starts_with("queue-joined"))
            .count()
    }

    #[test]
    fn one_sent_back_once_joins_its_next_run_by_itself() {
        let queue = Queue::with(&[12]);
        queue.fails_on_the_tip(12);
        is_sent_back(&queue, 12);
        queue.next_run(12);
        let board = queue.passes(2);
        assert_eq!(queue.card(&board, 12).state, RunQueueState::Testing);
        assert!(
            queue
                .steps(12)
                .contains(&format!("queue-joined {} itself", head(12)))
        );
        assert!(queue.built(12).is_some());
    }

    #[test]
    fn a_new_head_on_the_same_run_after_two_send_backs_waits_too() {
        let mut queue = sent_back_in_two_runs();
        let joined = joins(&queue, 12);
        let moved = "8".repeat(40);
        round_at(&queue, 12, &moved, 2);
        let waits = |queue: &Queue| {
            let board = queue.passes(3);
            let card = queue.card(&board, 12);
            assert_eq!(card.state, RunQueueState::Person, "{:?}", queue.steps(12));
            assert_eq!(
                (card.head.as_str(), keys(&card)),
                (moved.as_str(), vec!["sent-back-twice:4"])
            );
            assert_eq!(card.holds[0].text, FAILED_LAST);
            assert_eq!(joins(queue, 12), joined);
            assert_eq!(queue.refs(), Vec::<String>::new());
        };
        waits(&queue);
        queue.restart();
        waits(&queue);
        queue.press(12, &["sent-back-twice:2"]);
        waits(&queue);
        queue.press(12, &["sent-back-twice:4"]);
        let board = queue.passes(2);
        assert_eq!(queue.card(&board, 12).state, RunQueueState::Testing);
        assert!(
            queue
                .steps(12)
                .contains(&format!("queue-joined {moved} press"))
        );
    }

    #[test]
    fn the_hold_gives_a_conflict_when_that_was_the_last_send_back() {
        let queue = Queue::with(&[12]);
        queue.fails_on_the_tip(12);
        queue.next_run(12);
        queue
            .rig
            .fake
            .put_merge(REPO, TIP, &head(12), FakeMerge::Conflict);
        queue.passes(3);
        is_sent_back(&queue, 12);
        let third = queue.next_run(12);
        waits_for(
            &queue,
            12,
            "sent-back-twice:3",
            "The queue sent it back twice, the last time because it conflicted with main.",
        );
        never_joined(&queue, &third);
    }

    #[test]
    fn a_press_on_the_held_head_lets_a_later_head_wait_for_its_own() {
        let queue = sent_back_in_two_runs();
        queue.next_run(12);
        a_press_lets_it_join_again(&queue, 12, "sent-back-twice:4");
        let moved = "7".repeat(40);
        queue.next_run_at(12, &moved);
        let board = queue.passes(3);
        let card = queue.card(&board, 12);
        assert_eq!(card.state, RunQueueState::Person, "{:?}", queue.steps(12));
        assert_eq!(
            (card.head.as_str(), keys(&card)),
            (moved.as_str(), vec!["sent-back-twice:4"])
        );
        assert_eq!(joins(&queue, 12), 0);
    }

    #[test]
    fn the_hold_stays_on_the_board_while_paused_and_after_a_restart_while_paused() {
        let mut queue = sent_back_in_two_runs();
        let third = queue.next_run(12);
        waits_for(&queue, 12, "sent-back-twice:4", FAILED_LAST);
        queue.rig.settings.fleet.paused = true;
        waits_for(&queue, 12, "sent-back-twice:4", FAILED_LAST);
        queue.restart();
        waits_for(&queue, 12, "sent-back-twice:4", FAILED_LAST);
        never_joined(&queue, &third);
    }

    #[test]
    fn the_hold_stays_on_the_board_when_the_project_stops() {
        let mut queue = sent_back_in_two_runs();
        let third = queue.next_run(12);
        waits_for(&queue, 12, "sent-back-twice:4", FAILED_LAST);
        queue.rig.fake.put_ruleset(
            REPO,
            RULESET,
            RulesetView {
                name: "main".into(),
                current_user_can_bypass: Some("always".into()),
            },
        );
        waits_for(&queue, 12, "sent-back-twice:4", FAILED_LAST);
        queue.restart();
        waits_for(&queue, 12, "sent-back-twice:4", FAILED_LAST);
        never_joined(&queue, &third);
    }

    fn not_held(queue: &Queue, board: &Board) {
        let card = board.runs.get(&queue.run(12));
        assert!(
            card.is_none_or(|card| card.state != RunQueueState::Person
                && !keys(card)
                    .iter()
                    .any(|key| key.starts_with("sent-back-twice"))),
            "{card:?} {:?}",
            queue.steps(12)
        );
    }

    fn waits_for_its_round(queue: &Queue) {
        let board = queue.passes(2);
        let card = queue.card(&board, 12);
        assert_eq!(card.state, RunQueueState::Out, "{:?}", queue.steps(12));
        not_held(queue, &board);
    }

    #[test]
    fn its_round_still_waits_after_a_restart_while_paused() {
        let mut queue = sent_back_in_two_runs();
        waits_for_its_round(&queue);
        queue.rig.settings.fleet.paused = true;
        waits_for_its_round(&queue);
        queue.restart();
        waits_for_its_round(&queue);
    }

    #[test]
    fn its_round_still_waits_after_a_restart_while_the_project_is_stopped() {
        let mut queue = sent_back_in_two_runs();
        waits_for_its_round(&queue);
        queue.rig.fake.put_ruleset(
            REPO,
            RULESET,
            RulesetView {
                name: "main".into(),
                current_user_can_bypass: Some("always".into()),
            },
        );
        waits_for_its_round(&queue);
        queue.restart();
        waits_for_its_round(&queue);
    }

    #[test]
    fn one_merged_after_its_press_is_not_held() {
        let mut queue = sent_back_in_two_runs();
        queue.next_run(12);
        a_press_lets_it_join_again(&queue, 12, "sent-back-twice:4");
        queue.candidate_says(12, "success");
        let board = queue.pass();
        assert!(queue.landed_as(12).is_some(), "{:?}", queue.steps(12));
        not_held(&queue, &board);
        not_held(&queue, &queue.passes(2));
        queue.restart();
        not_held(&queue, &queue.passes(2));
    }

    fn held_again_after_its_press() -> Queue {
        let queue = sent_back_in_two_runs();
        queue.next_run(12);
        a_press_lets_it_join_again(&queue, 12, "sent-back-twice:4");
        queue.fails_on_the_tip(12);
        queue
    }

    #[test]
    fn one_merged_after_a_press_on_its_written_hold_is_not_held() {
        let mut queue = held_again_after_its_press();
        a_press_lets_it_join_again(&queue, 12, "sent-back-twice:6");
        queue.candidate_says(12, "success");
        let board = queue.pass();
        assert!(queue.landed_as(12).is_some(), "{:?}", queue.steps(12));
        not_held(&queue, &board);
        not_held(&queue, &queue.passes(2));
        queue.rig.settings.fleet.paused = true;
        queue.restart();
        not_held(&queue, &queue.passes(2));
    }

    #[test]
    fn its_round_still_waits_beside_a_written_hold_after_a_restart_while_paused() {
        let mut queue = held_again_after_its_press();
        let run = queue.run(12);
        queue.rig.write(
            &run,
            Event::StepChanged {
                step: Step::ConflictsAsked.to_string(),
            },
        );
        waits_for_its_round(&queue);
        queue.rig.settings.fleet.paused = true;
        queue.restart();
        waits_for_its_round(&queue);
    }

    #[test]
    fn its_round_still_waits_beside_a_written_hold_after_a_restart_while_the_project_is_stopped() {
        let mut queue = held_again_after_its_press();
        let run = queue.run(12);
        queue.rig.write(
            &run,
            Event::StepChanged {
                step: Step::ConflictsAsked.to_string(),
            },
        );
        waits_for_its_round(&queue);
        queue.rig.fake.put_ruleset(
            REPO,
            RULESET,
            RulesetView {
                name: "main".into(),
                current_user_can_bypass: Some("always".into()),
            },
        );
        queue.restart();
        waits_for_its_round(&queue);
    }

    #[test]
    fn a_second_send_back_whose_round_is_not_yet_asked_waits_for_it_after_a_restart_while_paused() {
        let mut queue = Queue::with(&[12]);
        queue.fails_on_the_tip(12);
        is_sent_back(&queue, 12);
        let second = queue.next_run(12);
        queue.rig.settings.fleet.paused = true;
        queue.rig.write(
            &second,
            Event::StepChanged {
                step: format!("queue-sent-back {} checks lint", head(12)),
            },
        );
        queue.restart();
        waits_for_its_round(&queue);
        queue.rig.settings.fleet.paused = false;
        waits_for_its_round(&queue);
        never_joined(&queue, &second);
    }

    #[test]
    fn two_send_backs_in_one_run_hold_it_with_the_second_build_and_cause() {
        let queue = Queue::with(&[12]);
        queue.fails_on_the_tip(12);
        is_sent_back(&queue, 12);
        let moved = "6".repeat(40);
        round_at(&queue, 12, &moved, 2);
        queue
            .rig
            .fake
            .put_merge(REPO, TIP, &moved, FakeMerge::Conflict);
        queue.passes(3);
        let back = queue
            .steps(12)
            .iter()
            .filter(|step| step.starts_with("queue-sent-back"))
            .count();
        assert_eq!(back, 2, "{:?}", queue.steps(12));
        let resolved = "5".repeat(40);
        round_at(&queue, 12, &resolved, 3);
        waits_for(
            &queue,
            12,
            "sent-back-twice:3",
            "The queue sent it back twice, the last time because it conflicted with main.",
        );
        assert_eq!(queue.card(&queue.pass(), 12).head, resolved);
    }

    #[test]
    fn under_press_it_waits_for_the_press_and_the_hold() {
        let mut queue = sent_back_in_two_runs();
        queue.rig.settings.project.merge_queue = MergeQueue::Press;
        let third = queue.next_run(12);
        let board = queue.passes(3);
        let card = queue.card(&board, 12);
        assert_eq!(card.state, RunQueueState::Person, "{:?}", queue.steps(12));
        assert_eq!(keys(&card), ["sent-back-twice:4", "press"]);
        queue.press(12, &["press"]);
        let board = queue.passes(2);
        let card = queue.card(&board, 12);
        assert_eq!(card.state, RunQueueState::Person, "{:?}", queue.steps(12));
        assert_eq!(keys(&card), ["sent-back-twice:4"]);
        never_joined(&queue, &third);
        queue.press(12, &["press", "sent-back-twice:4"]);
        let board = queue.passes(2);
        assert_eq!(queue.card(&board, 12).state, RunQueueState::Testing);
        assert!(
            queue
                .steps(12)
                .contains(&format!("queue-joined {} press", head(12)))
        );
    }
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
            holds_base: true,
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

mod sent_back_twice_starts_no_round_unasked {
    use super::*;
    use crate::factory::github::Mergeable;
    use crate::factory::ledger::events::{Cause, CauseStep};
    use crate::factory::queue::rules::BETWEEN_ASKS_MS;
    use crate::factory::queue_records::OUT_LABEL;
    use crate::factory::runs::{feedback, stop};

    pub(super) fn github_says(queue: &Queue, mergeable: Mergeable) {
        let tracker = &queue.rig.tracker;
        let mut pull = tracker.pull_request(REPO, 12).unwrap().unwrap();
        pull.mergeable = mergeable;
        queue.rig.fake.set_pull(REPO, pull);
    }

    pub(super) fn conflicts(queue: &Queue) {
        github_says(queue, Mergeable::Conflicting);
    }

    pub(super) fn starts_its_round(queue: &Queue) -> bool {
        let run = queue.run(12);
        let ctx = queue.rig.ctx();
        let step = stop::reconcile(&ctx, &run).unwrap();
        assert_eq!(step, stop::ReconcileStep::Unchanged);
        assert!(ctx.reads().should_auto_resolve(&run), "it conflicts");
        feedback::resolves_unasked(&ctx, &run, &queue.rig.events(&run))
    }

    pub(super) fn shows(queue: &Queue, state: RunQueueState, held: &[&str]) {
        queue.later(BETWEEN_ASKS_MS);
        let board = queue.passes(2);
        let card = queue.card(&board, 12);
        assert_eq!(card.state, state, "{card:?} {:?}", queue.steps(12));
        assert_eq!(keys(&card), held);
    }

    pub(super) fn sent_back_once() -> Queue {
        let queue = Queue::with(&[12]);
        queue.fails_on_the_tip(12);
        is_sent_back(&queue, 12);
        queue.next_run(12);
        queue
    }

    pub(super) fn sent_back_twice() -> Queue {
        let queue = sent_back_in_two_runs();
        queue.next_run(12);
        queue
    }

    pub(super) fn a_check_fails(queue: &Queue) {
        queue.head_says(12, CheckState::Failed);
    }

    fn it_is_labelled_out(queue: &Queue) {
        let fake = &queue.rig.fake;
        fake.set_pull_label(REPO, 12, OUT_LABEL, true).unwrap();
    }

    fn the_project_stops(queue: &Queue) {
        queue.rig.fake.put_ruleset(
            REPO,
            RULESET,
            RulesetView {
                name: "main".into(),
                current_user_can_bypass: Some("always".into()),
            },
        );
    }

    type Change = fn(&Queue);
    const CARDS: [(&str, Change, RunQueueState, &[&str]); 2] = [
        ("a failed check", a_check_fails, RunQueueState::Out, &[]),
        (
            "the label",
            it_is_labelled_out,
            RunQueueState::Person,
            &[TAKEN_OUT],
        ),
    ];

    #[test]
    fn whatever_its_card_says_in_its_place() {
        for (what, change, state, held) in CARDS {
            let mut queue = sent_back_twice();
            conflicts(&queue);
            shows(&queue, RunQueueState::Person, &["sent-back-twice:4"]);
            assert!(!starts_its_round(&queue), "held");
            change(&queue);
            shows(&queue, state, held);
            assert!(!starts_its_round(&queue), "{what}");
            queue.restart();
            shows(&queue, state, held);
            assert!(!starts_its_round(&queue), "{what}, after a restart");
        }
    }

    #[test]
    fn one_sent_back_once_starts_its_round() {
        for (what, change, state, held) in CARDS {
            let queue = sent_back_once();
            conflicts(&queue);
            change(&queue);
            shows(&queue, state, held);
            assert!(starts_its_round(&queue), "{what}");
        }
    }

    #[test]
    fn a_press_that_waives_the_hold_lets_that_head_start_its_round() {
        for (what, change, state, held) in CARDS {
            let queue = sent_back_twice();
            conflicts(&queue);
            change(&queue);
            queue.press(12, &["sent-back-twice:2"]);
            shows(&queue, state, held);
            assert!(!starts_its_round(&queue), "{what}, another hold waived");
            queue.press(12, &["sent-back-twice:4"]);
            shows(&queue, state, held);
            assert!(starts_its_round(&queue), "{what}, its own hold waived");
        }
    }

    #[test]
    fn a_press_lets_neither_a_later_head_nor_a_later_run_start_its_round() {
        type Later = fn(&Queue);
        let later: [(&str, Later); 2] = [
            ("the run's next head", |queue| {
                let moved = "9".repeat(40);
                queue.heads.borrow_mut().insert(12, moved.clone());
                queue.opened(12);
                queue.reviewed(&queue.run(12), 12, &moved, 2);
            }),
            ("the next run on that head", |queue| {
                queue.next_run(12);
            }),
        ];
        for (what, comes) in later {
            let queue = sent_back_twice();
            conflicts(&queue);
            a_check_fails(&queue);
            queue.press(12, &["sent-back-twice:4"]);
            shows(&queue, RunQueueState::Out, &[]);
            assert!(starts_its_round(&queue), "pressed");
            comes(&queue);
            conflicts(&queue);
            a_check_fails(&queue);
            shows(&queue, RunQueueState::Out, &[]);
            assert!(!starts_its_round(&queue), "{what}");
            queue.press(12, &["sent-back-twice:4"]);
            shows(&queue, RunQueueState::Out, &[]);
            assert!(starts_its_round(&queue), "{what}, pressed again");
        }
    }

    #[test]
    fn a_hold_an_earlier_run_was_given_counts_too() {
        let queue = sent_back_twice();
        queue.press(12, &["sent-back-twice:4"]);
        queue.fails_on_the_tip(12);
        queue.next_run(12);
        conflicts(&queue);
        a_check_fails(&queue);
        shows(&queue, RunQueueState::Out, &[]);
        assert!(!starts_its_round(&queue));
        queue.press(12, &["sent-back-twice:6"]);
        shows(&queue, RunQueueState::Out, &[]);
        assert!(starts_its_round(&queue));
    }

    #[test]
    fn a_hold_of_another_kind_lets_it_start_its_round() {
        let queue = Queue::with(&[12]);
        let shape = queue.rig.tracker.commit_shape(REPO, TIP).unwrap();
        let fake = &queue.rig.fake;
        fake.put_merge(REPO, TIP, &head(12), FakeMerge::Tree(shape.tree));
        queue.passes(3);
        conflicts(&queue);
        shows(&queue, RunQueueState::Person, &["nothing-to-merge:1"]);
        assert!(starts_its_round(&queue));
    }

    #[test]
    fn while_a_round_asked_for_it_waits() {
        for stopped in [false, true] {
            let mut queue = sent_back_twice();
            conflicts(&queue);
            queue.rig.write(
                &queue.run(12),
                Event::StepChanged {
                    step: Step::ConflictsAsked.to_string(),
                },
            );
            if stopped {
                the_project_stops(&queue);
            }
            shows(&queue, RunQueueState::Out, &[]);
            assert!(!starts_its_round(&queue), "stopped: {stopped}");
            queue.restart();
            shows(&queue, RunQueueState::Out, &[]);
            assert!(!starts_its_round(&queue), "restarted, stopped: {stopped}");
        }
    }

    #[test]
    fn below_the_cap_a_round_that_waits_can_still_start() {
        for asked_by in [CauseStep::Pass, CauseStep::Operator] {
            let mut queue = sent_back_once();
            conflicts(&queue);
            let asked = Event::StepChanged {
                step: Step::ConflictsAsked.to_string(),
            };
            let cause = Cause::new(asked_by, "test");
            let ledger = &queue.rig.ledger;
            ledger.write(&queue.run(12), &asked, &cause).unwrap();
            if asked_by == CauseStep::Pass {
                a_check_fails(&queue);
            }
            for restarted in [false, true] {
                if restarted {
                    queue.restart();
                }
                shows(&queue, RunQueueState::Out, &[]);
                assert!(starts_its_round(&queue), "{asked_by:?} {restarted}");
            }
        }
    }

    #[test]
    fn a_waived_hold_stays_waived_when_the_project_stops() {
        let mut queue = sent_back_twice();
        conflicts(&queue);
        queue.press(12, &["sent-back-twice:4"]);
        queue.rig.write(
            &queue.run(12),
            Event::StepChanged {
                step: Step::ConflictsAsked.to_string(),
            },
        );
        the_project_stops(&queue);
        queue.restart();
        shows(&queue, RunQueueState::Out, &[]);
        assert!(starts_its_round(&queue));
    }
}

mod a_card_the_queue_no_longer_stands_by_starts_no_round {
    use super::sent_back_twice_starts_no_round_unasked::{
        a_check_fails, conflicts, github_says, sent_back_once, sent_back_twice, shows,
        starts_its_round,
    };
    use super::*;
    use std::sync::Mutex;

    use crate::factory::github::Mergeable;
    use crate::factory::queue::rules::BETWEEN_ASKS_MS;
    use crate::factory::runs::RunReads;

    fn kept(queue: &Queue) -> Option<RunQueueState> {
        let reads = queue.rig.reads.lock().unwrap();
        reads.queue.shown(&queue.run(12)).map(|card| card.state)
    }

    fn out_and_conflicting(queue: &Queue) {
        a_check_fails(queue);
        conflicts(queue);
        shows(queue, RunQueueState::Out, &[]);
        assert!(starts_its_round(queue), "out");
    }

    fn its_check_passes(queue: &Queue) {
        github_says(queue, Mergeable::Mergeable);
        queue.head_says(12, CheckState::Passed);
    }

    fn leads_again(queue: &mut Queue, reads: Arc<Mutex<RunReads>>) {
        queue.restart();
        queue.rig.reads = reads;
    }

    fn while_another_machine_leads(queue: &mut Queue, leads: impl FnOnce(&Queue)) {
        let reads = queue.rig.reads.clone();
        queue.restart();
        leads(queue);
        leads_again(queue, reads);
    }

    fn its_last_tip_read(queue: &Queue) -> usize {
        let start = queue.rig.fake.calls().len();
        queue.pass();
        let calls = queue.rig.fake.calls();
        let last = calls[start..]
            .iter()
            .rposition(|(op, _)| *op == Op::BranchTip);
        last.unwrap()
    }

    #[test]
    fn once_it_joins_after_it_was_out() {
        let queue = Queue::with(&[12]);
        out_and_conflicting(&queue);
        its_check_passes(&queue);
        shows(&queue, RunQueueState::Testing, &[]);
        assert_eq!(kept(&queue), None);
        conflicts(&queue);
        assert!(!starts_its_round(&queue));
    }

    #[test]
    fn once_it_joins_after_a_press_waived_its_hold() {
        let queue = sent_back_twice();
        shows(&queue, RunQueueState::Person, &["sent-back-twice:4"]);
        assert_eq!(kept(&queue), Some(RunQueueState::Person));
        queue.press(12, &["sent-back-twice:4"]);
        shows(&queue, RunQueueState::Testing, &[]);
        assert_eq!(kept(&queue), None);
        conflicts(&queue);
        assert!(!starts_its_round(&queue));
    }

    #[test]
    fn while_its_own_events_show_it_joined() {
        let queue = Queue::with(&[12]);
        out_and_conflicting(&queue);
        let joined = Step::QueueJoined {
            head: head(12),
            by: QueueJoinedBy::Itself,
        };
        queue.rig.write(
            &queue.run(12),
            Event::StepChanged {
                step: joined.to_string(),
            },
        );
        assert_eq!(kept(&queue), Some(RunQueueState::Out));
        assert!(!starts_its_round(&queue));
    }

    #[test]
    fn a_judge_that_leaves_it_in_drops_the_card() {
        let queue = Queue::with(&[12]);
        out_and_conflicting(&queue);
        let run = queue.run(12);
        let card = queue.rig.reads.lock().unwrap().queue.shown(&run).cloned();
        its_check_passes(&queue);
        shows(&queue, RunQueueState::Testing, &[]);
        let joined = queue.steps(12);
        let generation = queue.generation;
        let reads = queue.rig.reads.clone();
        reads
            .lock()
            .unwrap()
            .queue
            .show(generation, &run, card.unwrap());
        queue.pass();
        assert_eq!(queue.steps(12), joined, "it does not join again");
        assert_eq!(kept(&queue), None);
    }

    #[test]
    fn after_another_machine_led_until_the_queue_judges_it_again() {
        let mut queue = Queue::with(&[12]);
        out_and_conflicting(&queue);
        let last_before_it_judges = its_last_tip_read(&queue);
        while_another_machine_leads(&mut queue, |_| {});
        assert_eq!(kept(&queue), Some(RunQueueState::Out));
        assert!(!starts_its_round(&queue), "not judged yet");
        let failed = queue.rig.fake.calls().len() + last_before_it_judges;
        queue.rig.fake.fail_at(failed, false);
        assert!(queue.try_pass().unwrap().runs.is_empty());
        assert_eq!(queue.rig.fake.calls()[failed].0, Op::BranchTip);
        assert_eq!(kept(&queue), None);
        assert!(!starts_its_round(&queue), "the queue could not judge it");
        shows(&queue, RunQueueState::Out, &[]);
        assert!(starts_its_round(&queue), "judged again");
    }

    #[test]
    fn after_another_machine_let_it_join() {
        let mut queue = Queue::with(&[12]);
        out_and_conflicting(&queue);
        while_another_machine_leads(&mut queue, |queue| {
            its_check_passes(queue);
            shows(queue, RunQueueState::Testing, &[]);
        });
        conflicts(&queue);
        assert_eq!(kept(&queue), Some(RunQueueState::Out));
        assert!(!starts_its_round(&queue));
    }

    #[test]
    fn after_another_machine_sent_it_back_the_second_time() {
        let mut queue = sent_back_once();
        out_and_conflicting(&queue);
        while_another_machine_leads(&mut queue, |queue| {
            its_check_passes(queue);
            queue.later(BETWEEN_ASKS_MS);
            queue.fails_on_the_tip(12);
            is_sent_back(queue, 12);
        });
        a_check_fails(&queue);
        conflicts(&queue);
        assert!(!starts_its_round(&queue), "before the queue judges it");
        shows(&queue, RunQueueState::Out, &[]);
        assert!(!starts_its_round(&queue), "after");
    }
}
