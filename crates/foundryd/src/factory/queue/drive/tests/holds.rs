use foundry_proto::factory::MergeQueue;

use super::direct::{github_says, landed, that_wait};
use super::*;
use crate::factory::github::read::Mergeable;

const KEY: &str = "merge-refused:1";
const WORDS: &str = "Required status check \"check\" is expected.";

fn is_sent_back(queue: &Queue, pr: u64) {
    let steps = queue.steps(pr);
    let back = steps
        .iter()
        .filter(|step| step.starts_with("queue-sent-back"))
        .count();
    assert_eq!(back, 1, "{steps:?}");
}

fn conflicts_once() -> Queue {
    let queue = that_wait(&[12]);
    github_says(&queue, 12, Mergeable::Conflicting);
    queue.passes(3);
    is_sent_back(&queue, 12);
    queue
}

fn one_github_refuses() -> Queue {
    let queue = Queue::with(&[12]);
    queue.rig.fake.refuse_merge(REPO, 12, WORDS);
    queue.passes(3);
    queue
}

fn waits_for_a_person(queue: &Queue, held: &[&str]) {
    let sent = queue.calls(Op::SquashMerge).len();
    let board = queue.passes(3);
    let card = queue.card(&board, 12);
    assert_eq!(card.state, RunQueueState::Person, "{card:?}");
    assert_eq!(keys(&card), held);
    assert!(card.holds[0].text.contains(WORDS), "{card:?}");
    assert_eq!(queue.calls(Op::SquashMerge).len(), sent);
    assert_eq!(landed(queue), Vec::<u64>::new());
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

#[test]
fn a_press_that_names_the_refusal_sends_it_again() {
    let queue = one_github_refuses();
    waits_for_a_person(&queue, &[KEY]);
    queue.press(12, &[]);
    waits_for_a_person(&queue, &[KEY]);
    queue.rig.fake.accept_merge(REPO, 12);
    waits_for_a_person(&queue, &[KEY]);
    queue.press(12, &[KEY]);
    queue.passes(2);
    let joined = format!("queue-joined {} press", head(12));
    assert!(queue.steps(12).contains(&joined), "{:?}", queue.steps(12));
    assert_eq!(landed(&queue), [12]);
}

#[test]
fn one_refused_again_after_its_press_waits_for_a_press_of_its_own() {
    let queue = one_github_refuses();
    queue.press(12, &[KEY]);
    queue.passes(3);
    assert_eq!(queue.calls(Op::SquashMerge).len(), 2);
    waits_for_a_person(&queue, &["merge-refused:2"]);
}

#[test]
fn the_refusal_stays_on_the_board_while_paused_and_after_a_restart_while_paused() {
    let mut queue = one_github_refuses();
    waits_for_a_person(&queue, &[KEY]);
    queue.rig.settings.fleet.paused = true;
    waits_for_a_person(&queue, &[KEY]);
    queue.restart();
    waits_for_a_person(&queue, &[KEY]);
}

#[test]
fn the_refusal_stays_on_the_board_when_the_project_stops() {
    let mut queue = one_github_refuses();
    waits_for_a_person(&queue, &[KEY]);
    the_project_stops(&queue);
    waits_for_a_person(&queue, &[KEY]);
    queue.restart();
    waits_for_a_person(&queue, &[KEY]);
}

#[test]
fn under_press_it_waits_for_the_press_and_the_hold() {
    let mut queue = one_github_refuses();
    queue.rig.fake.accept_merge(REPO, 12);
    queue.rig.settings.project.merge_queue = MergeQueue::Press;
    waits_for_a_person(&queue, &[KEY, "press"]);
    queue.press(12, &["press"]);
    waits_for_a_person(&queue, &[KEY]);
    queue.press(12, &["press", KEY]);
    queue.passes(2);
    assert_eq!(landed(&queue), [12]);
}

#[test]
fn under_press_a_press_on_one_head_does_not_let_a_later_head_join() {
    let mut queue = one_github_refuses();
    queue.rig.settings.project.merge_queue = MergeQueue::Press;
    queue.press(12, &["press", KEY]);
    queue.passes(3);
    queue.rig.fake.accept_merge(REPO, 12);
    let moved = "9".repeat(40);
    queue.next_run_at(12, &moved);
    let waits = |queue: &Queue| {
        let board = queue.passes(3);
        let card = queue.card(&board, 12);
        assert_eq!(card.state, RunQueueState::Person, "{:?}", queue.steps(12));
        assert_eq!(
            (card.head.as_str(), keys(&card)),
            (moved.as_str(), vec!["press"])
        );
        assert_eq!(landed(queue), Vec::<u64>::new());
    };
    waits(&queue);
    queue.restart();
    waits(&queue);
    queue.press(12, &["press"]);
    queue.passes(2);
    assert_eq!(landed(&queue), [12]);
}

fn waits_for_its_round(queue: &Queue) {
    let board = queue.passes(2);
    let card = queue.card(&board, 12);
    assert_eq!(card.state, RunQueueState::Out, "{:?}", queue.steps(12));
    is_sent_back(queue, 12);
}

#[test]
fn its_round_still_waits_after_a_restart_while_paused() {
    let mut queue = conflicts_once();
    waits_for_its_round(&queue);
    queue.rig.settings.fleet.paused = true;
    waits_for_its_round(&queue);
    queue.restart();
    waits_for_its_round(&queue);
}

#[test]
fn its_round_still_waits_after_a_restart_while_the_project_is_stopped() {
    let mut queue = conflicts_once();
    waits_for_its_round(&queue);
    the_project_stops(&queue);
    waits_for_its_round(&queue);
    queue.restart();
    waits_for_its_round(&queue);
}

mod a_round_starts_unasked {
    use super::*;
    use crate::factory::ledger::events::{Cause, CauseStep};
    use crate::factory::queue_records::OUT_LABEL;
    use crate::factory::runs::{feedback, stop};

    pub(super) fn conflicts(queue: &Queue) {
        github_says(queue, 12, Mergeable::Conflicting);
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

    pub(super) fn sent_back(times: usize) -> Queue {
        let queue = that_wait(&[12]);
        for _ in 0..times {
            conflicts(&queue);
            queue.passes(3);
            is_sent_back(&queue, 12);
            queue.next_run(12);
            github_says(&queue, 12, Mergeable::Unknown);
        }
        queue
    }

    pub(super) fn a_check_fails(queue: &Queue) {
        queue.head_says(12, CheckState::Failed);
    }

    fn it_is_labelled_out(queue: &Queue) {
        let fake = &queue.rig.fake;
        fake.set_pull_label(REPO, 12, OUT_LABEL, true).unwrap();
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
    fn for_one_outside_the_queue_however_often_it_was_sent_back() {
        for times in [0, 1, 2, 3] {
            for (what, change, state, held) in CARDS {
                let mut queue = sent_back(times);
                conflicts(&queue);
                change(&queue);
                shows(&queue, state, held);
                assert!(starts_its_round(&queue), "{what}, sent back {times}");
                queue.restart();
                shows(&queue, state, held);
                assert!(starts_its_round(&queue), "{what}, {times}, restarted");
            }
        }
    }

    #[test]
    fn for_one_github_refused_to_merge() {
        let queue = one_github_refuses();
        conflicts(&queue);
        shows(&queue, RunQueueState::Person, &[KEY]);
        assert!(starts_its_round(&queue));
    }

    #[test]
    fn for_one_whose_round_was_asked_for_and_waits() {
        for asked_by in [CauseStep::Pass, CauseStep::Operator] {
            let mut queue = sent_back(1);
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
}

mod a_card_the_queue_no_longer_stands_by_starts_no_round {
    use super::a_round_starts_unasked::{
        a_check_fails, conflicts, sent_back, shows, starts_its_round,
    };
    use super::*;
    use std::sync::Mutex;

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
        github_says(queue, 12, Mergeable::Unknown);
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

    #[test]
    fn once_it_joins_after_it_was_out() {
        let queue = that_wait(&[12]);
        out_and_conflicting(&queue);
        its_check_passes(&queue);
        shows(&queue, RunQueueState::Waiting, &[]);
        assert_eq!(kept(&queue), None);
        conflicts(&queue);
        assert!(!starts_its_round(&queue));
    }

    #[test]
    fn once_it_joins_after_it_was_sent_back() {
        let queue = sent_back(1);
        out_and_conflicting(&queue);
        its_check_passes(&queue);
        shows(&queue, RunQueueState::Waiting, &[]);
        assert_eq!(kept(&queue), None);
        conflicts(&queue);
        assert!(!starts_its_round(&queue));
    }

    #[test]
    fn while_its_own_events_show_it_joined() {
        let queue = that_wait(&[12]);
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
        let queue = that_wait(&[12]);
        out_and_conflicting(&queue);
        let run = queue.run(12);
        let card = queue.rig.reads.lock().unwrap().queue.shown(&run).cloned();
        its_check_passes(&queue);
        shows(&queue, RunQueueState::Waiting, &[]);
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
        let mut queue = that_wait(&[12]);
        out_and_conflicting(&queue);
        while_another_machine_leads(&mut queue, |_| {});
        assert_eq!(kept(&queue), Some(RunQueueState::Out));
        assert!(!starts_its_round(&queue), "not judged yet");
        queue.rig.fake.fail(Op::HasPullLabel, 1);
        assert!(queue.try_pass().unwrap().runs.is_empty());
        assert_eq!(queue.faults().len(), 1);
        assert_eq!(kept(&queue), None);
        assert!(!starts_its_round(&queue), "the queue could not judge it");
        shows(&queue, RunQueueState::Out, &[]);
        assert!(starts_its_round(&queue), "judged again");
    }

    #[test]
    fn after_another_machine_let_it_join() {
        let mut queue = that_wait(&[12]);
        out_and_conflicting(&queue);
        while_another_machine_leads(&mut queue, |queue| {
            its_check_passes(queue);
            shows(queue, RunQueueState::Waiting, &[]);
        });
        conflicts(&queue);
        assert_eq!(kept(&queue), Some(RunQueueState::Out));
        assert!(!starts_its_round(&queue));
    }
}
