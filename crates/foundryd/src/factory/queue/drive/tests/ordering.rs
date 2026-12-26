use super::order::waits_for;
use super::*;
use crate::factory::github::FakeMerge;
use crate::factory::github::read::IssueSnapshot;
use crate::factory::queue_records::OUT_LABEL;
use crate::factory::release_manager::{Candidate, ChangedPath, Placed};
use crate::factory::runs::release_managing::{Answer, Asking};
use crate::factory::runs::testing::HeldFor;
use crate::factory::worker::LeaseLost;
use crate::test_log::Logged;

const HOURS_4: u64 = 4 * 60 * MINUTE;

#[derive(Debug)]
struct Question {
    waiting: Vec<Candidate>,
    testing: Vec<Candidate>,
}

#[derive(Default)]
pub(super) struct Scripted {
    questions: RefCell<Vec<Question>>,
    refuses: RefCell<Option<Asking>>,
    running: Cell<bool>,
    answer: RefCell<Option<Answer>>,
    stops: Cell<usize>,
}

impl Manager for Scripted {
    fn ask(&self, waiting: Vec<Candidate>, testing: Vec<Candidate>) -> Result<Asking, LeaseLost> {
        assert!(!self.running.get(), "one is asked at a time");
        self.questions
            .borrow_mut()
            .push(Question { waiting, testing });
        if let Some(refused) = self.refuses.borrow().clone() {
            return Ok(refused);
        }
        self.running.set(true);
        Ok(Asking::Started)
    }

    fn follow(&self) -> Result<Answer, LeaseLost> {
        if !self.running.get() {
            return Ok(Answer::Nothing);
        }
        let Some(answer) = self.answer.take() else {
            return Ok(Answer::Running);
        };
        self.running.set(false);
        Ok(answer)
    }

    fn stop(&self) -> Result<(), LeaseLost> {
        if self.running.replace(false) {
            self.stops.set(self.stops.get() + 1);
        }
        Ok(())
    }
}

impl Scripted {
    pub(super) fn forgets(&self) {
        self.running.set(false);
        self.answer.take();
    }

    fn asked(&self) -> Vec<Vec<u64>> {
        self.questions
            .borrow()
            .iter()
            .map(|question| numbers(&question.waiting))
            .collect()
    }

    pub(super) fn orders(&self, order: &[u64]) {
        let placed = order.iter().map(|number| Placed {
            number: *number,
            why: format!("Reason {number}."),
        });
        *self.answer.borrow_mut() = Some(Answer::Order(placed.collect()));
    }

    fn says_nothing_useful(&self) {
        *self.answer.borrow_mut() = Some(Answer::NoAnswer("its order was not the set".into()));
    }
}

fn numbers(told: &[Candidate]) -> Vec<u64> {
    told.iter().map(|one| one.number).collect()
}

fn order_kept(queue: &Queue) -> Vec<(RunId, String)> {
    let record = queue.rig.ledger.queue_records().read(project_id()).unwrap();
    record
        .map(|record| record.order)
        .unwrap_or_default()
        .into_iter()
        .map(|place| (place.run, place.why))
        .collect()
}

fn kept(pulls: &[u64]) -> Vec<(RunId, String)> {
    pulls
        .iter()
        .map(|pull| (run_of(*pull, 1), format!("Reason {pull}.")))
        .collect()
}

fn ordered(queue: &Queue, pull: u64) -> Vec<String> {
    queue
        .steps(pull)
        .into_iter()
        .filter(|step| step.starts_with("queue-ordered"))
        .collect()
}

fn line(queue: &Queue, board: &Board) -> Vec<u64> {
    let mut placed: Vec<(u32, u64)> = queue
        .pulls
        .borrow()
        .iter()
        .filter_map(|pull| {
            let card = board.runs.get(&queue.run(*pull))?;
            Some((card.place?, *pull))
        })
        .collect();
    placed.sort_unstable();
    placed.into_iter().map(|(_, pull)| pull).collect()
}

fn take_out(queue: &Queue, pull: u64) {
    queue
        .rig
        .fake
        .set_pull_label(REPO, pull, OUT_LABEL, true)
        .unwrap();
}

mod asked {
    use super::*;

    #[test]
    fn one_waiting_behind_the_window_is_no_reason_to_ask() {
        let queue = Queue::with(&[12, 13]);
        queue.passes(3);
        assert_eq!(queue.manager.asked(), Vec::<Vec<u64>>::new());
    }

    #[test]
    fn two_waiting_behind_the_window_are_asked_about_with_what_each_changes() {
        let mut queue = Queue::with(&[12, 13]);
        let mut mine = waits_for(issue_of(13), 700);
        mine.title = "Make it faster".into();
        queue.rig.snapshot = Some(Arc::new(IssueSnapshot {
            read_at: std::time::Duration::ZERO,
            label_writes: 0,
            issues: vec![
                mine,
                waits_for(101, issue_of(13)),
                waits_for(102, issue_of(12)),
                waits_for(103, issue_of(12)),
            ],
            cut: false,
        }));
        queue.later(7 * MINUTE);
        queue.ready(14);
        queue.pass();
        let questions = queue.manager.questions.borrow();
        let [question] = questions.as_slice() else {
            panic!("{questions:?}");
        };
        assert_eq!(numbers(&question.testing), [12]);
        assert_eq!(numbers(&question.waiting), [13, 14]);
        let told = &question.waiting[0];
        assert_eq!(told.issue_title, "Make it faster");
        assert_eq!(told.blocks, [101]);
        assert_eq!(told.waited_minutes, 7);
        assert_eq!(question.waiting[1].waited_minutes, 0);
        assert_eq!(
            told.paths,
            [ChangedPath {
                path: "src/lib.rs".into(),
                added: 1,
                removed: 0,
            }]
        );
    }

    #[test]
    fn one_moving_into_the_window_is_no_reason_to_ask_again() {
        let queue = Queue::with(&[12, 13, 14, 15, 16]);
        queue.pass();
        queue.manager.orders(&[13, 14, 15, 16]);
        queue.passes(3);
        assert!(queue.built(14).is_some());
        assert_eq!(queue.manager.asked(), [[13, 14, 15, 16]]);
    }

    #[test]
    fn one_that_joined_or_left_or_changed_its_head_is_a_reason_to_ask_again() {
        type Change = fn(&Queue);
        let changes: [(&str, Change, &[u64]); 3] = [
            ("joined", |queue| drop(queue.ready(18)), &[15, 16, 17, 18]),
            ("left", |queue| take_out(queue, 17), &[15, 16]),
            (
                "changed its head",
                |queue| {
                    let head = "e".repeat(40);
                    queue.next_run_at(17, &head);
                },
                &[15, 16, 17],
            ),
        ];
        for (name, change, waiting) in changes {
            let queue = Queue::with(&[12, 13, 14, 15, 16, 17]);
            queue.pass();
            queue.manager.orders(&[13, 14, 15, 16, 17]);
            queue.passes(3);
            assert_eq!(queue.manager.asked().len(), 1, "{name}");
            change(&queue);
            queue.passes(2);
            let asked = queue.manager.asked();
            assert_eq!(asked.len(), 2, "{name}: {asked:?}");
            assert_eq!(asked[1], waiting, "{name}");
        }
    }

    #[test]
    fn changes_while_it_runs_are_taken_together_by_the_next() {
        let queue = Queue::with(&[12, 13, 14, 15, 16]);
        queue.pass();
        queue.ready(17);
        queue.pass();
        queue.ready(18);
        take_out(&queue, 16);
        queue.passes(2);
        assert_eq!(queue.manager.asked().len(), 1);
        queue.manager.orders(&[13, 14, 15, 16]);
        queue.pass();
        assert_eq!(
            queue.manager.asked(),
            [vec![13, 14, 15, 16], vec![15, 17, 18]]
        );
        queue.manager.orders(&[15, 17, 18]);
        queue.passes(3);
        assert_eq!(queue.manager.asked().len(), 2);
    }

    #[test]
    fn one_that_two_orders_name_has_a_step_for_each() {
        let queue = Queue::with(&[12, 13, 14, 15, 16]);
        queue.pass();
        queue.manager.orders(&[13, 14, 15, 16]);
        queue.pass();
        let first = format!(
            "queue-ordered {} 13,14,15,16 13,14,15,16 Reason 15.",
            head(15)
        );
        assert_eq!(ordered(&queue, 15), std::slice::from_ref(&first));
        queue.ready(17);
        queue.ready(18);
        queue.pass();
        queue.manager.orders(&[18, 15, 16, 17]);
        queue.passes(2);
        assert_eq!(queue.manager.asked()[1], [15, 16, 17, 18]);
        let second = format!(
            "queue-ordered {} 18,15,16,17 15,16,17,18 Reason 15.",
            head(15)
        );
        assert_eq!(ordered(&queue, 15), [first, second]);
    }

    #[test]
    fn one_that_stepped_out_until_one_ahead_leaves_waits_behind_the_window() {
        let queue = Queue::with(&[12]);
        queue.pass();
        let (_, ahead, ..) = queue.built(12).unwrap();
        let conflicts = |pull: u64| {
            let fake = &queue.rig.fake;
            fake.put_merge(REPO, &ahead, &head(pull), FakeMerge::Conflict);
            queue.ready(pull);
        };
        conflicts(13);
        conflicts(14);
        queue.passes(3);
        for pull in [13, 14] {
            let words = queue.words(pull);
            assert!(words.contains(&"queue-stepped-out".to_owned()), "{words:?}");
        }
        queue.manager.orders(&[14, 13]);
        queue.pass();
        assert_eq!(queue.manager.asked(), [[13, 14]]);
        conflicts(15);
        queue.passes(2);
        assert_eq!(queue.manager.asked(), [vec![13, 14], vec![14, 13, 15]]);
    }

    #[test]
    fn a_restart_asks_again_only_when_no_order_was_given() {
        for answered in [false, true] {
            let mut queue = Queue::with(&[12, 13, 14, 15, 16]);
            queue.pass();
            if answered {
                queue.manager.orders(&[13, 14, 16, 15]);
                queue.pass();
            }
            queue.restart();
            queue.manager.running.set(false);
            queue.passes(2);
            let asked = queue.manager.asked().len();
            assert_eq!(asked, if answered { 1 } else { 2 }, "answered: {answered}");
            assert_eq!(order_kept(&queue).is_empty(), !answered);
        }
    }

    #[test]
    fn a_restart_after_an_order_asks_again_when_the_set_changed_before_its_first_pass() {
        type Change = fn(&Queue);
        let changes: [(&str, Change, &[u64]); 2] = [
            ("joined", |queue| drop(queue.ready(18)), &[16, 15, 17, 18]),
            ("left", |queue| take_out(queue, 15), &[16, 17]),
        ];
        for (name, change, waiting) in changes {
            let mut queue = Queue::with(&[12, 13, 14, 15, 16, 17]);
            queue.pass();
            queue.manager.orders(&[13, 14, 16, 15, 17]);
            queue.pass();
            queue.restart();
            change(&queue);
            queue.passes(2);
            let asked = queue.manager.asked();
            assert_eq!(asked.len(), 2, "{name}: {asked:?}");
            assert_eq!(asked[1], waiting, "{name}");
        }
    }

    #[test]
    fn a_session_that_went_without_an_answer_is_asked_again_about_those_that_still_wait() {
        let queue = Queue::with(&[12, 13, 14, 15, 16]);
        queue.pass();
        queue.manager.forgets();
        queue.passes(3);
        assert_eq!(queue.manager.asked().len(), 2);
        let waiting = |at: usize| numbers(&queue.manager.questions.borrow()[at].waiting);
        assert_eq!(waiting(0), [13, 14, 15, 16]);
        assert_eq!(waiting(1), [14, 15, 16]);
    }

    #[test]
    fn a_start_that_fails_is_tried_again_after_a_longer_wait_each_time() {
        let queue = Queue::with(&[12, 13, 14, 15, 16, 17]);
        queue.passes(3);
        queue.manager.orders(&[13, 14, 15, 16, 17]);
        queue.pass();
        *queue.manager.refuses.borrow_mut() = Some(Asking::Later);
        queue.ready(18);
        let asked = || queue.manager.asked().len();
        queue.passes(3);
        assert_eq!(asked(), 2);
        for (minute, so_far) in [(1, 3), (2, 3), (3, 4), (4, 4), (6, 4), (7, 5)] {
            let waits = if minute == 6 { 2 } else { 1 };
            queue.later(waits * MINUTE);
            queue.passes(2);
            assert_eq!(asked(), so_far, "minute {minute}");
        }
    }

    #[test]
    fn the_wait_after_a_failed_start_never_grows_past_about_half_an_hour() {
        let queue = Queue::with(&[12, 13, 14, 15]);
        *queue.manager.refuses.borrow_mut() = Some(Asking::Later);
        for _ in 0..12 {
            queue.pass();
            queue.later(32 * MINUTE);
        }
        assert_eq!(queue.manager.asked().len(), 12);
    }

    #[test]
    fn one_that_joins_or_a_start_that_works_ends_the_wait_after_a_failed_start() {
        let queue = Queue::with(&[12, 13, 14, 15, 16, 17]);
        queue.passes(3);
        queue.manager.forgets();
        *queue.manager.refuses.borrow_mut() = Some(Asking::Later);
        queue.passes(2);
        assert_eq!(queue.manager.asked().len(), 2);
        queue.ready(18);
        queue.passes(2);
        assert_eq!(queue.manager.asked().len(), 3);
        queue.later(MINUTE);
        *queue.manager.refuses.borrow_mut() = None;
        queue.passes(2);
        assert_eq!(queue.manager.asked().len(), 4);
        queue.manager.forgets();
        *queue.manager.refuses.borrow_mut() = Some(Asking::Later);
        queue.pass();
        queue.later(MINUTE);
        queue.pass();
        assert_eq!(queue.manager.asked().len(), 6);
    }

    #[test]
    fn why_no_session_can_start_is_logged_once_for_each_change_of_reason() {
        let queue = Queue::with(&[12, 13, 14, 15, 16, 17]);
        queue.manager.forgets();
        queue.passes(3);
        queue.manager.forgets();
        let paused = || Asking::NoMachine("vps: paused".into());
        let logged = Logged::default();
        let _guard = logged.capture();
        for refused in [paused(), Asking::NoSlot, paused()] {
            *queue.manager.refuses.borrow_mut() = Some(refused);
            queue.passes(2);
        }
        let text = logged.text();
        let said: Vec<&str> = text
            .lines()
            .filter(|line| line.contains("no Release Manager can start"))
            .collect();
        assert_eq!(said.len(), 3, "{text}");
        let project = project_id().to_string();
        assert!(said.iter().all(|line| line.contains(&project)), "{text}");
        for (line, why) in said
            .iter()
            .zip(["vps: paused", "no slot is free", "vps: paused"])
        {
            assert!(line.contains(why), "{line}");
        }
    }

    #[test]
    fn nothing_is_asked_while_the_factory_is_paused() {
        let mut queue = Queue::with(&[12, 13, 14, 15]);
        queue.rig.settings.fleet.paused = true;
        queue.passes(2);
        assert_eq!(queue.manager.asked(), Vec::<Vec<u64>>::new());
        queue.rig.settings.fleet.paused = false;
        queue.pass();
        assert_eq!(queue.manager.asked().len(), 1);
    }

    #[test]
    fn a_change_github_does_not_say_leaves_the_question_for_the_next_pass() {
        let queue = Queue::with(&[12, 13, 14, 15]);
        queue.rig.fake.fail(Op::PullRequestChange, 1);
        let board = queue.try_pass().unwrap();
        assert_eq!(queue.manager.asked(), Vec::<Vec<u64>>::new());
        assert_eq!(queue.faults().len(), 1);
        assert_eq!(line(&queue, &board), [12, 13, 14, 15]);
        assert_eq!(queue.card(&board, 13).why, None);
        queue.pass();
        assert_eq!(queue.manager.asked().len(), 1);
    }
}

mod given {
    use super::*;

    #[test]
    fn its_order_is_the_order_they_enter_the_window_and_each_card_says_why() {
        let queue = Queue::with(&[12, 13, 14, 15, 16]);
        queue.pass();
        queue.manager.orders(&[16, 14, 15, 13]);
        let board = queue.pass();
        assert_eq!(line(&queue, &board), [12, 16, 14, 15, 13]);
        assert_eq!(queue.built(16).unwrap().3, queue.built(12).unwrap().1);
        let card = queue.card(&board, 14);
        assert_eq!(card.state, RunQueueState::Waiting);
        assert_eq!(card.why.as_deref(), Some("Reason 14."));
        assert_eq!(queue.card(&board, 16).why, None);
        queue.pass();
        assert_eq!(queue.built(14).unwrap().3, queue.built(16).unwrap().1);
        assert_eq!(queue.built(13), None);
    }

    #[test]
    fn an_order_moves_no_one_that_is_being_tested() {
        let queue = Queue::with(&[12, 13, 14, 15, 16, 17]);
        queue.passes(3);
        let before = [12, 13, 14].map(|pull| queue.built(pull));
        queue.manager.orders(&[17, 16, 15, 14, 13]);
        let board = queue.passes(2);
        assert_eq!(line(&queue, &board), [12, 13, 14, 17, 16, 15]);
        assert_eq!([12, 13, 14].map(|pull| queue.built(pull)), before);
    }

    #[test]
    fn one_marked_and_one_that_waited_over_4_hours_go_before_its_order() {
        let queue = Queue::with(&[]);
        for pull in [12, 13, 14] {
            queue.ready(pull);
            queue.later(MINUTE);
        }
        queue.later(HOURS_4);
        for pull in [15, 16, 17] {
            queue.ready(pull);
        }
        let records = queue.rig.ledger.queue_records();
        records.next(project_id(), &run_of(15, 1)).unwrap();
        queue.pass();
        assert_eq!(queue.manager.asked(), [[12, 13, 14, 16, 17]]);
        queue.manager.orders(&[17, 16, 14, 13, 12]);
        let board = queue.pass();
        assert_eq!(line(&queue, &board), [15, 12, 13, 14, 17, 16]);
        assert_eq!(
            ordered(&queue, 16),
            [format!(
                "queue-ordered {} 12,13,14,17,16 12,13,14,16,17 Reason 16.",
                head(16)
            )]
        );
    }

    #[test]
    fn one_that_left_or_changed_its_head_is_dropped_and_one_that_joined_goes_behind() {
        let queue = Queue::with(&[12, 13, 14, 15, 16, 17]);
        queue.passes(3);
        take_out(&queue, 16);
        queue.next_run_at(15, &"e".repeat(40));
        queue.ready(18);
        queue.manager.orders(&[17, 16, 15, 14, 13]);
        let board = queue.pass();
        assert_eq!(order_kept(&queue), kept(&[17, 14, 13]));
        assert_eq!(ordered(&queue, 16), Vec::<String>::new());
        assert_eq!(line(&queue, &board), [12, 13, 14, 17, 15, 18]);
        assert_eq!(queue.manager.asked()[1], [17, 15, 18]);
    }

    #[test]
    fn a_question_that_ends_with_no_answer_leaves_the_rule_order_until_the_set_changes() {
        let queue = Queue::with(&[12, 13, 14, 15, 16]);
        queue.pass();
        queue.manager.orders(&[16, 15, 14, 13]);
        queue.pass();
        queue.ready(17);
        queue.pass();
        assert_eq!(queue.manager.asked().len(), 2);
        queue.manager.says_nothing_useful();
        let board = queue.passes(3);
        assert_eq!(line(&queue, &board), [12, 16, 15, 13, 14, 17]);
        assert_eq!(queue.card(&board, 13).why, None);
        assert_eq!(order_kept(&queue), []);
        assert_eq!(queue.manager.asked().len(), 2);
        queue.ready(18);
        queue.pass();
        assert_eq!(queue.manager.asked().len(), 3);
    }

    #[test]
    fn the_queue_goes_on_in_the_rule_order_while_none_answers_or_none_can_start() {
        for refused in [
            None,
            Some(Asking::NoSlot),
            Some(Asking::NoMachine("none".into())),
        ] {
            let queue = Queue::with(&[12, 13, 14, 15, 16]);
            let started = refused.is_none();
            *queue.manager.refuses.borrow_mut() = refused;
            let board = queue.passes(3);
            assert_eq!(line(&queue, &board), [12, 13, 14, 15, 16]);
            assert!(queue.built(14).is_some());
            let asked = queue.manager.asked().len();
            assert_eq!(asked, if started { 1 } else { 3 });
        }
    }

    #[test]
    fn an_order_that_arrives_while_the_factory_is_paused_is_used_when_it_goes_on() {
        let mut queue = Queue::with(&[12, 13, 14, 15, 16]);
        queue.pass();
        queue.rig.settings.fleet.paused = true;
        queue.manager.orders(&[16, 14, 15, 13]);
        queue.passes(2);
        queue.rig.settings.fleet.paused = false;
        let board = queue.pass();
        assert_eq!(line(&queue, &board), [12, 16, 14, 15, 13]);
        assert_eq!(order_kept(&queue), kept(&[16, 14, 15, 13]));
        for pull in [13, 14, 15, 16] {
            assert_eq!(ordered(&queue, pull).len(), 1, "{pull}");
        }
        assert_eq!(queue.manager.asked().len(), 1);
    }

    #[test]
    fn an_order_cut_short_is_finished_by_the_next_pass_with_each_step_once() {
        let (mut cut_before, mut cut_between) = (0, 0);
        for held in 10..100 {
            let mut queue = Queue::with(&[12, 13, 14, 15]);
            queue.pass();
            queue.manager.orders(&[15, 13, 14]);
            queue.rig.guard = Box::new(HeldFor::new(held));
            let done = queue.try_pass();
            assert!(matches!(done, Err(RunError::LeaseLost(_))), "{held}");
            let noted = |queue: &Queue| [13, 14, 15].map(|pull| ordered(queue, pull).len());
            let before = noted(&queue);
            let stored = order_kept(&queue) == kept(&[15, 13, 14]);
            if before == [0, 0, 0] && !stored {
                cut_before += 1;
                continue;
            }
            cut_between += usize::from(!stored);
            queue.rig.guard = Box::new(AlwaysHeld(queue.generation));
            queue.pass();
            assert_eq!(order_kept(&queue), kept(&[15, 13, 14]), "{held}");
            assert_eq!(noted(&queue), [1, 1, 1], "{held}");
            if stored {
                break;
            }
        }
        assert!(
            cut_before > 0 && cut_between >= 3,
            "{cut_before} {cut_between}"
        );
    }

    #[test]
    fn each_order_is_kept_in_the_ledger_with_the_rule_order_and_the_reasons() {
        let queue = Queue::with(&[12, 13, 14, 15]);
        queue.pass();
        queue.manager.orders(&[15, 13, 14]);
        queue.passes(3);
        for pull in [13, 14, 15] {
            assert_eq!(
                ordered(&queue, pull),
                [format!(
                    "queue-ordered {} 15,13,14 13,14,15 Reason {pull}.",
                    head(pull)
                )]
            );
        }
        assert_eq!(ordered(&queue, 12), Vec::<String>::new());
    }
}

mod stopped {
    use super::*;

    fn asked_with_an_order() -> Queue {
        let queue = Queue::with(&[12, 13, 14, 15, 16]);
        queue.pass();
        queue.manager.orders(&[16, 15, 14, 13]);
        queue.pass();
        queue.ready(17);
        queue.pass();
        assert!(queue.manager.running.get());
        assert!(!order_kept(&queue).is_empty());
        queue
    }

    #[test]
    fn turning_the_switch_off_stops_the_session_and_goes_back_to_the_rule_order() {
        let mut queue = asked_with_an_order();
        queue.rig.settings.project.release_manager = false;
        let board = queue.passes(2);
        assert_eq!(queue.manager.stops.get(), 1);
        assert_eq!(order_kept(&queue), []);
        assert_eq!(line(&queue, &board), [12, 16, 15, 13, 14, 17]);
        assert_eq!(queue.card(&board, 13).why, None);
        assert_eq!(queue.manager.asked().len(), 2);
        queue.rig.settings.project.release_manager = true;
        queue.pass();
        assert_eq!(queue.manager.asked().len(), 3);
    }

    #[test]
    fn the_pass_that_finds_the_switch_off_uses_the_rule_order() {
        let mut queue = asked_with_an_order();
        queue.rig.settings.project.release_manager = false;
        let board = queue.pass();
        assert_eq!(line(&queue, &board), [12, 16, 15, 13, 14, 17]);
        assert_eq!(queue.card(&board, 13).why, None);
    }

    #[test]
    fn the_switch_stops_the_session_while_the_factory_is_paused() {
        let mut queue = asked_with_an_order();
        queue.rig.settings.fleet.paused = true;
        queue.pass();
        assert_eq!(queue.manager.stops.get(), 0);
        queue.rig.settings.project.release_manager = false;
        queue.pass();
        assert_eq!(queue.manager.stops.get(), 1);
    }

    #[test]
    fn turning_the_queue_off_stops_the_session_and_clears_its_order() {
        let mut queue = asked_with_an_order();
        queue.rig.settings.project.merge_queue = MergeQueue::Off;
        queue.pass();
        assert_eq!(queue.manager.stops.get(), 1);
        assert_eq!(order_kept(&queue), []);
    }
}

mod in_a_session {
    use std::sync::Mutex;

    use foundry_proto::ids::{MachineId, WorkspaceId};
    use foundry_proto::messages::RELEASE_MANAGER_SINCE;
    use foundry_proto::settings::SharedSettings;

    use super::*;
    use crate::factory::placing::Refused;
    use crate::factory::runs::release_managing::{Asked, Asker, Room};
    use crate::factory::worker::{
        Call, FleetView, ReleaseManagerResult, ReleaseManagerState, StoreView,
    };

    struct OneSlot {
        free: Cell<bool>,
        machine: MachineId,
    }

    impl Room for OneSlot {
        fn take(&self) -> bool {
            self.free.replace(false)
        }

        fn give(&self) {
            self.free.set(true);
        }

        fn place(
            &self,
            _: &dyn FleetView,
            _: &SharedSettings,
            _: &str,
            _: &str,
        ) -> Result<MachineId, Refused> {
            Ok(self.machine)
        }
    }

    struct Desk {
        queue: Queue,
        room: OneSlot,
        asked: Mutex<Option<Asked>>,
        workspace: WorkspaceId,
    }

    impl Desk {
        fn with(pulls: &[u64]) -> Self {
            let machine = MachineId::random();
            let workspace = WorkspaceId::random();
            let mut queue = Queue::with(pulls);
            queue.rig.view = StoreView::builder()
                .online(machine)
                .speaks(machine, RELEASE_MANAGER_SINCE)
                .build();
            queue.rig.worker.on_create(Ok(workspace));
            Self {
                queue,
                room: OneSlot {
                    free: Cell::new(true),
                    machine,
                },
                asked: Mutex::new(None),
                workspace,
            }
        }

        fn pass(&self) -> Board {
            let rig = &self.queue.rig;
            let board = self
                .queue
                .pass_asking(&Asker {
                    project: &rig.project,
                    guard: rig.guard.as_ref(),
                    tracker: &*rig.fake,
                    worker: &rig.worker,
                    view: &rig.view,
                    shared: &self.queue.shared,
                    clock: &rig.clock,
                    effort: "high".into(),
                    room: &self.room,
                    asked: &self.asked,
                })
                .unwrap();
            assert_eq!(self.queue.faults(), BTreeMap::new());
            board
        }

        fn ended(&self) -> bool {
            let workspace = self.workspace;
            let calls = self.queue.rig.worker.calls();
            calls.contains(&Call::EndSessions { workspace })
        }
    }

    #[test]
    fn its_answer_is_the_order_and_its_slot_is_given_back() {
        let desk = Desk::with(&[12, 13, 14, 15, 16]);
        let board = desk.pass();
        assert_eq!(line(&desk.queue, &board), [12, 13, 14, 15, 16]);
        assert_eq!(desk.queue.rig.worker.release_manager_starts().len(), 1);
        assert!(!desk.room.free.get());
        let order = [16, 14, 15, 13].map(|number| Placed {
            number,
            why: format!("Reason {number}."),
        });
        desk.queue
            .rig
            .worker
            .on_release_manager_state(Ok(ReleaseManagerState::Done {
                result: ReleaseManagerResult::Order {
                    order: order.into(),
                },
            }
            .into()));
        let board = desk.pass();
        assert_eq!(line(&desk.queue, &board), [12, 16, 14, 15, 13]);
        assert!(desk.ended());
        assert!(desk.room.free.get());
        assert_eq!(desk.queue.rig.worker.release_manager_starts().len(), 1);
    }

    #[test]
    fn turning_the_switch_off_ends_it_and_gives_its_slot_back() {
        let mut desk = Desk::with(&[12, 13, 14, 15]);
        desk.pass();
        assert!(!desk.ended());
        desk.queue.rig.settings.project.release_manager = false;
        desk.pass();
        assert!(desk.ended());
        assert!(desk.room.free.get());
        assert_eq!(*desk.asked.lock().unwrap(), None);
    }
}
