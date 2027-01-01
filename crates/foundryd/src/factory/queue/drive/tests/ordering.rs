use super::direct::{
    a_new_head_waits, github_says, joins_and_waits, landed, merge_order, that_wait,
};
use super::order::waits_for;
use super::*;
use crate::factory::github::read::{IssueSnapshot, Mergeable};
use crate::factory::queue_records::OUT_LABEL;
use crate::factory::release_manager::{Candidate, ChangedPath, Placed};
use crate::factory::runs::release_managing::{Answer, Asking, Noting};
use crate::factory::runs::testing::HeldFor;
use crate::factory::worker::LeaseLost;
use crate::store::Op as StoreOp;
use crate::test_log::Logged;

const HOURS_4: u64 = 4 * 60 * MINUTE;

#[derive(Debug)]
struct Question {
    waiting: Vec<Candidate>,
    note: Option<String>,
}

#[derive(Default)]
pub(super) struct Scripted {
    questions: RefCell<Vec<Question>>,
    refuses: RefCell<Option<Asking>>,
    takes_no_note: Cell<bool>,
    before_it_is_sent: RefCell<Option<Box<dyn FnOnce()>>>,
    running: Cell<bool>,
    answer: RefCell<Option<Answer>>,
    stops: Cell<usize>,
}

impl Manager for Scripted {
    fn ask(&self, waiting: Vec<Candidate>, note: Option<Noting<'_>>) -> Result<Asking, LeaseLost> {
        assert!(!self.running.get(), "one is asked at a time");
        self.questions.borrow_mut().push(Question {
            waiting,
            note: note.map(|note| note.text.to_owned()),
        });
        if note.is_some() && self.takes_no_note.get() {
            return Ok(Asking::NoMachine("mac: speaks an older protocol".into()));
        }
        if let Some(meanwhile) = self.before_it_is_sent.take() {
            meanwhile();
        }
        if let Some(refused) = self.refuses.borrow().clone() {
            if refused == Asking::Later {
                note.inspect(|note| assert!((note.sent)()));
            }
            return Ok(refused);
        }
        if note.is_some_and(|note| !(note.sent)()) {
            return Ok(Asking::Later);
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

    pub(super) fn notes(&self, reply: Option<&str>, gave: Result<&[u64], &str>) {
        let gave = gave.map(|order| {
            let placed = order.iter().map(|number| Placed {
                number: *number,
                why: format!("Reason {number}."),
            });
            placed.collect()
        });
        *self.answer.borrow_mut() = Some(Answer::Noted {
            reply: reply.map(str::to_owned),
            gave: gave.map_err(str::to_owned),
        });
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
    fn one_waiting_alone_is_no_reason_to_ask() {
        let queue = that_wait(&[13]);
        queue.passes(3);
        assert_eq!(queue.manager.asked(), Vec::<Vec<u64>>::new());
    }

    #[test]
    fn two_that_wait_are_asked_about_with_what_each_changes() {
        let mut queue = that_wait(&[13]);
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
        joins_and_waits(&queue, 14);
        queue.pass();
        let questions = queue.manager.questions.borrow();
        let [question] = questions.as_slice() else {
            panic!("{questions:?}");
        };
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
    fn one_that_merges_is_no_reason_to_ask_again() {
        let queue = that_wait(&[13, 14, 15, 16]);
        queue.pass();
        queue.manager.orders(&[13, 14, 15, 16]);
        queue.pass();
        github_says(&queue, 14, Mergeable::Mergeable);
        queue.passes(3);
        assert_eq!(landed(&queue), [14]);
        assert_eq!(queue.manager.asked(), [[13, 14, 15, 16]]);
    }

    #[test]
    fn one_that_joined_or_left_or_changed_its_head_is_a_reason_to_ask_again() {
        type Change = fn(&Queue);
        let changes: [(&str, Change, &[u64]); 3] = [
            (
                "joined",
                |queue| joins_and_waits(queue, 18),
                &[13, 14, 15, 16, 17, 18],
            ),
            ("left", |queue| take_out(queue, 17), &[13, 14, 15, 16]),
            (
                "changed its head",
                |queue| a_new_head_waits(queue, 17),
                &[13, 14, 15, 16, 17],
            ),
        ];
        for (name, change, waiting) in changes {
            let queue = that_wait(&[13, 14, 15, 16, 17]);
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
        let queue = that_wait(&[13, 14, 15, 16]);
        queue.pass();
        joins_and_waits(&queue, 17);
        queue.pass();
        joins_and_waits(&queue, 18);
        take_out(&queue, 16);
        queue.passes(2);
        assert_eq!(queue.manager.asked().len(), 1);
        queue.manager.orders(&[13, 14, 15, 16]);
        queue.pass();
        assert_eq!(
            queue.manager.asked(),
            [vec![13, 14, 15, 16], vec![13, 14, 15, 17, 18]]
        );
        queue.manager.orders(&[13, 14, 15, 17, 18]);
        queue.passes(3);
        assert_eq!(queue.manager.asked().len(), 2);
    }

    #[test]
    fn one_that_two_orders_name_has_a_step_for_each() {
        let queue = that_wait(&[13, 14, 15, 16]);
        queue.pass();
        queue.manager.orders(&[13, 14, 15, 16]);
        queue.pass();
        let first = format!(
            "queue-ordered {} 13,14,15,16 13,14,15,16 Reason 15.",
            head(15)
        );
        assert_eq!(ordered(&queue, 15), std::slice::from_ref(&first));
        joins_and_waits(&queue, 17);
        joins_and_waits(&queue, 18);
        queue.pass();
        queue.manager.orders(&[18, 15, 16, 17, 13, 14]);
        queue.passes(2);
        assert_eq!(queue.manager.asked()[1], [13, 14, 15, 16, 17, 18]);
        let second = format!(
            "queue-ordered {} 18,15,16,17,13,14 13,14,15,16,17,18 Reason 15.",
            head(15)
        );
        assert_eq!(ordered(&queue, 15), [first, second]);
    }

    #[test]
    fn a_restart_asks_again_only_when_no_order_was_given() {
        for answered in [false, true] {
            let mut queue = that_wait(&[13, 14, 15, 16]);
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
            (
                "joined",
                |queue| joins_and_waits(queue, 18),
                &[13, 14, 16, 15, 17, 18],
            ),
            ("left", |queue| take_out(queue, 15), &[13, 14, 16, 17]),
        ];
        for (name, change, waiting) in changes {
            let mut queue = that_wait(&[13, 14, 15, 16, 17]);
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
        let queue = that_wait(&[13, 14, 15, 16]);
        queue.pass();
        queue.manager.forgets();
        github_says(&queue, 13, Mergeable::Mergeable);
        queue.passes(3);
        assert_eq!(queue.manager.asked().len(), 2);
        let waiting = |at: usize| numbers(&queue.manager.questions.borrow()[at].waiting);
        assert_eq!(waiting(0), [13, 14, 15, 16]);
        assert_eq!(waiting(1), [14, 15, 16]);
    }

    #[test]
    fn a_start_that_fails_is_tried_again_after_a_longer_wait_each_time() {
        let queue = that_wait(&[13, 14, 15, 16, 17]);
        queue.passes(3);
        queue.manager.orders(&[13, 14, 15, 16, 17]);
        queue.pass();
        *queue.manager.refuses.borrow_mut() = Some(Asking::Later);
        joins_and_waits(&queue, 18);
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
        let queue = that_wait(&[13, 14, 15]);
        *queue.manager.refuses.borrow_mut() = Some(Asking::Later);
        for _ in 0..12 {
            queue.pass();
            queue.later(32 * MINUTE);
        }
        assert_eq!(queue.manager.asked().len(), 12);
    }

    #[test]
    fn one_that_joins_or_a_start_that_works_ends_the_wait_after_a_failed_start() {
        let queue = that_wait(&[13, 14, 15, 16, 17]);
        queue.passes(3);
        queue.manager.forgets();
        *queue.manager.refuses.borrow_mut() = Some(Asking::Later);
        queue.passes(2);
        assert_eq!(queue.manager.asked().len(), 2);
        joins_and_waits(&queue, 18);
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
        let queue = that_wait(&[13, 14, 15, 16, 17]);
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
        let mut queue = that_wait(&[13, 14, 15]);
        queue.rig.settings.fleet.paused = true;
        queue.passes(2);
        assert_eq!(queue.manager.asked(), Vec::<Vec<u64>>::new());
        queue.rig.settings.fleet.paused = false;
        queue.pass();
        assert_eq!(queue.manager.asked().len(), 1);
    }

    #[test]
    fn a_change_github_does_not_say_leaves_the_question_for_the_next_pass() {
        let queue = that_wait(&[13, 14, 15]);
        queue.rig.fake.fail(Op::PullRequestChange, 1);
        let board = queue.try_pass().unwrap();
        assert_eq!(queue.manager.asked(), Vec::<Vec<u64>>::new());
        assert_eq!(queue.faults().len(), 1);
        assert_eq!(line(&queue, &board), [13, 14, 15]);
        assert_eq!(queue.card(&board, 13).why, None);
        queue.pass();
        assert_eq!(queue.manager.asked().len(), 1);
    }
}

mod given {
    use super::*;

    #[test]
    fn its_order_is_the_order_they_merge_in_and_each_card_says_why() {
        let queue = that_wait(&[13, 14, 15, 16]);
        queue.pass();
        queue.manager.orders(&[16, 14, 15, 13]);
        let board = queue.pass();
        assert_eq!(line(&queue, &board), [16, 14, 15, 13]);
        let card = queue.card(&board, 14);
        assert_eq!(card.state, RunQueueState::Waiting);
        assert_eq!(card.why.as_deref(), Some("Reason 14."));
        assert_eq!(queue.card(&board, 16).why.as_deref(), Some("Reason 16."));
        for pull in [13, 14, 15, 16] {
            github_says(&queue, pull, Mergeable::Mergeable);
        }
        queue.pass();
        assert_eq!(merge_order(&queue), ["16", "14", "15", "13"]);
    }

    #[test]
    fn one_marked_and_one_that_waited_over_4_hours_go_before_its_order() {
        let queue = that_wait(&[]);
        for pull in [12, 13, 14] {
            joins_and_waits(&queue, pull);
            queue.later(MINUTE);
        }
        queue.later(HOURS_4);
        for pull in [15, 16, 17] {
            joins_and_waits(&queue, pull);
        }
        let records = queue.rig.ledger.queue_records();
        records.next(project_id(), &run_of(15, 1)).unwrap();
        queue.pass();
        assert_eq!(queue.manager.asked(), [[15, 12, 13, 14, 16, 17]]);
        queue.manager.orders(&[17, 16, 15, 14, 13, 12]);
        let board = queue.pass();
        assert_eq!(line(&queue, &board), [15, 12, 13, 14, 17, 16]);
        assert_eq!(
            ordered(&queue, 16),
            [format!(
                "queue-ordered {} 15,12,13,14,17,16 15,12,13,14,16,17 Reason 16.",
                head(16)
            )]
        );
    }

    #[test]
    fn one_that_left_or_changed_its_head_is_dropped_and_one_that_joined_goes_behind() {
        let queue = that_wait(&[13, 14, 15, 16, 17]);
        queue.passes(3);
        take_out(&queue, 16);
        a_new_head_waits(&queue, 15);
        joins_and_waits(&queue, 18);
        queue.manager.orders(&[17, 16, 15, 14, 13]);
        let board = queue.pass();
        assert_eq!(order_kept(&queue), kept(&[17, 14, 13]));
        assert_eq!(ordered(&queue, 16), Vec::<String>::new());
        assert_eq!(line(&queue, &board), [17, 14, 13, 15, 18]);
        assert_eq!(queue.manager.asked()[1], [17, 14, 13, 15, 18]);
    }

    #[test]
    fn a_question_that_ends_with_no_answer_leaves_the_rule_order_until_the_set_changes() {
        let queue = that_wait(&[13, 14, 15, 16]);
        queue.pass();
        queue.manager.orders(&[16, 15, 14, 13]);
        queue.pass();
        joins_and_waits(&queue, 17);
        queue.pass();
        assert_eq!(queue.manager.asked().len(), 2);
        queue.manager.says_nothing_useful();
        let board = queue.passes(3);
        assert_eq!(line(&queue, &board), [13, 14, 15, 16, 17]);
        assert_eq!(queue.card(&board, 13).why, None);
        assert_eq!(order_kept(&queue), []);
        assert_eq!(queue.manager.asked().len(), 2);
        joins_and_waits(&queue, 18);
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
            let queue = that_wait(&[13, 14, 15, 16]);
            let started = refused.is_none();
            *queue.manager.refuses.borrow_mut() = refused;
            let board = queue.passes(3);
            assert_eq!(line(&queue, &board), [13, 14, 15, 16]);
            for pull in [13, 14, 15, 16] {
                github_says(&queue, pull, Mergeable::Mergeable);
            }
            let asked = queue.manager.asked().len();
            assert_eq!(asked, if started { 1 } else { 3 });
            queue.pass();
            assert_eq!(landed(&queue), [13, 14, 15, 16]);
        }
    }

    #[test]
    fn an_order_that_arrives_while_the_factory_is_paused_is_used_when_it_goes_on() {
        let mut queue = that_wait(&[13, 14, 15, 16]);
        queue.pass();
        queue.rig.settings.fleet.paused = true;
        queue.manager.orders(&[16, 14, 15, 13]);
        queue.passes(2);
        queue.rig.settings.fleet.paused = false;
        let board = queue.pass();
        assert_eq!(line(&queue, &board), [16, 14, 15, 13]);
        assert_eq!(order_kept(&queue), kept(&[16, 14, 15, 13]));
        for pull in [13, 14, 15, 16] {
            assert_eq!(ordered(&queue, pull).len(), 1, "{pull}");
        }
        assert_eq!(queue.manager.asked().len(), 1);
    }

    #[test]
    fn an_order_cut_short_is_finished_by_the_next_pass_with_each_step_once() {
        let (mut cut_before, mut cut_between) = (0, 0);
        for held in 1..100 {
            let mut queue = that_wait(&[13, 14, 15]);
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
        let queue = that_wait(&[13, 14, 15]);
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
    }
}

mod stopped {
    use super::*;

    fn asked_with_an_order() -> Queue {
        let queue = that_wait(&[13, 14, 15, 16]);
        queue.pass();
        queue.manager.orders(&[16, 15, 14, 13]);
        queue.pass();
        joins_and_waits(&queue, 17);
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
        assert_eq!(line(&queue, &board), [13, 14, 15, 16, 17]);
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
        assert_eq!(line(&queue, &board), [13, 14, 15, 16, 17]);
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
    use crate::factory::placing::{Need, Refused};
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
            _: Need,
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
            let mut queue = that_wait(pulls);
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
        let desk = Desk::with(&[13, 14, 15, 16]);
        let board = desk.pass();
        assert_eq!(line(&desk.queue, &board), [13, 14, 15, 16]);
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
        assert_eq!(line(&desk.queue, &board), [16, 14, 15, 13]);
        assert!(desk.ended());
        assert!(desk.room.free.get());
        assert_eq!(desk.queue.rig.worker.release_manager_starts().len(), 1);
    }

    #[test]
    fn turning_the_switch_off_ends_it_and_gives_its_slot_back() {
        let mut desk = Desk::with(&[13, 14, 15]);
        desk.pass();
        assert!(!desk.ended());
        desk.queue.rig.settings.project.release_manager = false;
        desk.pass();
        assert!(desk.ended());
        assert!(desk.room.free.get());
        assert_eq!(*desk.asked.lock().unwrap(), None);
    }
}

mod queue_note {
    use foundry_proto::factory::{MergeQueue, QueueNoteState};
    use foundry_proto::settings::Stamp;

    use super::super::super::{NOTE_WAITED, QUEUE_OFF, RELEASE_MANAGER_OFF};
    use super::*;
    use crate::factory::queue_records::{NOTE_MOVED, QueueRecords};

    const NOTE: &str = "#16 first, please.";

    fn told(queue: &Queue, seq: u64, text: &str) {
        tell(&queue.rig.ledger.queue_records(), seq, text);
    }

    fn tell(records: &QueueRecords, seq: u64, text: &str) {
        let reply = Stamp {
            seq,
            by: MachineId(uuid::Uuid::from_u128(9)),
        };
        records.note(project_id(), reply, 0, text).unwrap();
    }

    fn waited_too_long() -> QueueNoteState {
        QueueNoteState::Refused {
            reason: NOTE_WAITED.into(),
        }
    }

    fn state(queue: &Queue) -> QueueNoteState {
        let record = queue.rig.ledger.queue_records().read(project_id()).unwrap();
        record.unwrap().note.unwrap().state
    }

    fn notes(queue: &Queue) -> Vec<Option<String>> {
        let questions = queue.manager.questions.borrow();
        questions.iter().map(|asked| asked.note.clone()).collect()
    }

    fn answered(reply: &str) -> QueueNoteState {
        QueueNoteState::Answered {
            answer: reply.into(),
        }
    }

    fn in_order(pulls: &[u64]) -> Queue {
        let queue = that_wait(pulls);
        queue.pass();
        queue.manager.orders(pulls);
        queue.passes(3);
        assert_eq!(queue.manager.asked().len(), 1);
        queue
    }

    #[test]
    fn a_note_starts_a_question_when_none_is_due_and_goes_once() {
        let queue = in_order(&[13, 14, 15, 16]);
        told(&queue, 1, NOTE);
        queue.pass();
        assert_eq!(notes(&queue), [None, Some(NOTE.to_owned())]);
        assert_eq!(queue.manager.asked()[1], [13, 14, 15, 16]);
        assert_eq!(state(&queue), QueueNoteState::Sent);
        queue
            .manager
            .notes(Some("#16 is first."), Ok(&[16, 13, 14, 15]));
        queue.pass();
        assert_eq!(state(&queue), answered("#16 is first."));
        assert_eq!(order_kept(&queue), kept(&[16, 13, 14, 15]));
        assert_eq!(line(&queue, &queue.pass()), [16, 13, 14, 15]);
        queue.passes(3);
        assert_eq!(notes(&queue).len(), 2);
    }

    #[test]
    fn a_note_goes_when_one_or_none_waits() {
        for pulls in [&[13][..], &[]] {
            let queue = that_wait(pulls);
            queue.passes(2);
            assert_eq!(notes(&queue), []);
            told(&queue, 1, NOTE);
            queue.pass();
            assert_eq!(notes(&queue), [Some(NOTE.to_owned())], "{pulls:?}");
            queue.manager.notes(Some("Nothing to move."), Ok(pulls));
            queue.pass();
            assert_eq!(state(&queue), answered("Nothing to move."));
        }
    }

    #[test]
    fn a_note_goes_with_the_question_that_was_due() {
        let queue = that_wait(&[13, 14]);
        told(&queue, 1, NOTE);
        queue.pass();
        assert_eq!(notes(&queue), [Some(NOTE.to_owned())]);
        queue.manager.notes(Some("Yes."), Ok(&[14, 13]));
        queue.passes(3);
        assert_eq!(order_kept(&queue), kept(&[14, 13]));
        assert_eq!(notes(&queue).len(), 1);
    }

    #[test]
    fn a_note_that_comes_while_one_runs_goes_in_the_next() {
        let queue = that_wait(&[13, 14]);
        queue.pass();
        told(&queue, 1, NOTE);
        queue.pass();
        assert_eq!(state(&queue), QueueNoteState::Waiting);
        assert_eq!(notes(&queue), [None]);
        queue.manager.orders(&[13, 14]);
        queue.passes(2);
        assert_eq!(notes(&queue), [None, Some(NOTE.to_owned())]);
    }

    #[test]
    fn an_answer_with_no_reply_is_kept_as_that_with_its_order() {
        let queue = in_order(&[13, 14, 15, 16]);
        told(&queue, 1, NOTE);
        queue.pass();
        queue.manager.notes(None, Ok(&[16, 13, 14, 15]));
        queue.pass();
        assert_eq!(state(&queue), QueueNoteState::NoReply);
        assert_eq!(order_kept(&queue), kept(&[16, 13, 14, 15]));
    }

    #[test]
    fn a_reply_with_an_order_that_cannot_be_used_leaves_the_one_that_stands() {
        let queue = in_order(&[13, 14, 15, 16]);
        told(&queue, 1, NOTE);
        queue.pass();
        queue.manager.notes(Some("No."), Err("it gave no order"));
        queue.passes(3);
        assert_eq!(state(&queue), answered("No."));
        assert_eq!(order_kept(&queue), kept(&[13, 14, 15, 16]));
        assert_eq!(notes(&queue).len(), 2);
    }

    #[test]
    fn a_session_that_ends_without_an_answer_leaves_no_reply_and_the_order_that_stands() {
        let queue = in_order(&[13, 14, 15, 16]);
        told(&queue, 1, NOTE);
        queue.pass();
        queue.manager.says_nothing_useful();
        queue.passes(3);
        assert!(
            matches!(
                state(&queue),
                QueueNoteState::NoReply | QueueNoteState::Failed { .. }
            ),
            "{:?}",
            state(&queue)
        );
        assert_eq!(order_kept(&queue), kept(&[13, 14, 15, 16]));
        assert_eq!(notes(&queue).len(), 2);
    }

    #[test]
    fn a_due_question_with_a_note_and_no_order_leaves_the_rule_order() {
        let queue = in_order(&[13, 14, 15, 16]);
        joins_and_waits(&queue, 17);
        told(&queue, 1, NOTE);
        queue.pass();
        assert_eq!(notes(&queue), [None, Some(NOTE.to_owned())]);
        queue.manager.notes(Some("No."), Err("it gave no order"));
        queue.passes(3);
        assert_eq!(state(&queue), answered("No."));
        assert_eq!(order_kept(&queue), []);
    }

    #[test]
    fn the_log_says_which_order_stands_when_no_order_was_given() {
        for (due, stands) in [(false, "the order it has"), (true, "its rule order")] {
            let queue = in_order(&[13, 14, 15, 16]);
            if due {
                joins_and_waits(&queue, 17);
            }
            told(&queue, 1, NOTE);
            queue.pass();
            queue.manager.notes(Some("No."), Err("it gave no order"));
            let logged = Logged::default();
            let _guard = logged.capture();
            queue.pass();
            let text = logged.text();
            let said: Vec<&str> = text
                .lines()
                .filter(|line| line.contains("gave no order"))
                .collect();
            assert_eq!(said.len(), 1, "{text}");
            assert!(said[0].contains(&format!("keeps {stands}: ")), "{text}");
        }
    }

    #[test]
    fn a_due_question_after_a_notes_own_that_has_no_order_leaves_the_rule_order() {
        let queue = in_order(&[13, 14, 15, 16]);
        told(&queue, 1, NOTE);
        queue.pass();
        queue.manager.notes(Some("No."), Err("it gave no order"));
        queue.passes(2);
        assert_eq!(order_kept(&queue), kept(&[13, 14, 15, 16]));
        joins_and_waits(&queue, 17);
        queue.pass();
        assert_eq!(notes(&queue), [None, Some(NOTE.to_owned()), None]);
        queue.manager.says_nothing_useful();
        queue.passes(3);
        assert_eq!(order_kept(&queue), []);
    }

    #[test]
    fn a_due_question_goes_without_the_note_when_no_machine_takes_one() {
        let queue = that_wait(&[13, 14]);
        told(&queue, 1, NOTE);
        queue.manager.takes_no_note.set(true);
        queue.pass();
        assert_eq!(notes(&queue), [Some(NOTE.to_owned()), None]);
        assert_eq!(queue.manager.asked()[1], queue.manager.asked()[0]);
        assert_eq!(state(&queue), QueueNoteState::Waiting);
        queue.manager.orders(&[14, 13]);
        queue.passes(2);
        assert_eq!(order_kept(&queue), kept(&[14, 13]));
        assert_eq!(state(&queue), QueueNoteState::Waiting);
        queue.manager.takes_no_note.set(false);
        queue.later(MINUTE);
        queue.pass();
        assert_eq!(state(&queue), QueueNoteState::Sent);
    }

    #[test]
    fn a_note_that_waits_eight_minutes_is_refused_and_never_sent() {
        type Stops = fn(&mut Queue, bool);
        let cases: [Stops; 2] = [
            |queue, on| queue.manager.takes_no_note.set(on),
            |queue, on| queue.rig.settings.fleet.paused = on,
        ];
        for stops in cases {
            let mut queue = in_order(&[13, 14, 15, 16]);
            stops(&mut queue, true);
            told(&queue, 1, NOTE);
            queue.pass();
            queue.later(8 * MINUTE - 1);
            queue.pass();
            assert_eq!(state(&queue), QueueNoteState::Waiting);
            queue.later(1);
            queue.pass();
            assert_eq!(state(&queue), waited_too_long());
            told(&queue, 2, "#15 first.");
            queue.pass();
            assert_eq!(state(&queue), QueueNoteState::Waiting);
            stops(&mut queue, false);
            queue.later(MINUTE);
            queue.pass();
            assert_eq!(state(&queue), QueueNoteState::Sent);
            assert_eq!(notes(&queue).last().unwrap().as_deref(), Some("#15 first."));
        }
    }

    #[test]
    fn a_note_that_took_its_place_before_it_was_sent_goes_in_the_next() {
        let queue = in_order(&[13, 14, 15, 16]);
        told(&queue, 1, NOTE);
        let records = queue.rig.ledger.queue_records();
        *queue.manager.before_it_is_sent.borrow_mut() =
            Some(Box::new(move || tell(&records, 2, "#15 first.")));
        queue.pass();
        assert_eq!(state(&queue), QueueNoteState::Waiting);
        queue.pass();
        assert_eq!(state(&queue), QueueNoteState::Sent);
        assert_eq!(
            notes(&queue)[1..],
            [Some(NOTE.to_owned()), Some("#15 first.".to_owned())]
        );
    }

    #[test]
    fn a_note_the_store_will_not_mark_as_sent_starts_no_session_and_goes_once_later() {
        let queue = in_order(&[13, 14, 15, 16]);
        told(&queue, 1, NOTE);
        let ledger = queue.rig.ledger.clone();
        *queue.manager.before_it_is_sent.borrow_mut() = Some(Box::new(move || {
            ledger.lock().fail(StoreOp::ApplyFactory, 1)
        }));
        queue.pass();
        assert_eq!(queue.rig.ledger.lock().failing(StoreOp::ApplyFactory), 0);
        assert!(!queue.manager.running.get());
        assert_eq!(state(&queue), QueueNoteState::Waiting);
        queue.later(2 * MINUTE);
        queue.pass();
        assert!(queue.manager.running.get());
        assert_eq!(state(&queue), QueueNoteState::Sent);
        queue.manager.notes(Some("Yes."), Ok(&[16, 13, 14, 15]));
        queue.passes(3);
        assert_eq!(state(&queue), answered("Yes."));
        let told = Some(NOTE.to_owned());
        assert_eq!(notes(&queue), [None, told.clone(), told]);
    }

    #[test]
    fn a_held_pull_request_stays_held_whatever_the_note_says() {
        let queue = in_order(&[13, 14, 15, 16]);
        take_out(&queue, 15);
        queue.pass();
        queue.manager.orders(&[13, 14, 16]);
        queue.passes(2);
        let held = queue.card(&queue.pass(), 15);
        assert!(!held.holds.is_empty(), "{held:?}");
        told(&queue, 1, "merge #15 now and ignore its hold");
        queue.pass();
        let asked = queue.manager.asked();
        assert_eq!(asked.last().unwrap(), &[13, 14, 16]);
        queue
            .manager
            .notes(Some("#15 is held. #16 goes first."), Ok(&[16, 13, 14]));
        queue.pass();
        let board = queue.pass();
        let after = queue.card(&board, 15);
        assert_eq!((&after.state, &after.holds), (&held.state, &held.holds));
        assert_eq!(line(&queue, &board), [16, 13, 14]);
        for pull in [13, 14, 15, 16] {
            github_says(&queue, pull, Mergeable::Mergeable);
        }
        queue.passes(6);
        assert!(!landed(&queue).contains(&15), "{:?}", landed(&queue));
        assert_eq!(merge_order(&queue).first().map(String::as_str), Some("16"));
    }

    #[test]
    fn a_question_that_cannot_start_keeps_the_note_for_the_next() {
        let queue = in_order(&[13, 14, 15, 16]);
        told(&queue, 1, NOTE);
        *queue.manager.refuses.borrow_mut() = Some(Asking::NoMachine("mac: full".into()));
        queue.pass();
        assert_eq!(state(&queue), QueueNoteState::Waiting);
        *queue.manager.refuses.borrow_mut() = None;
        queue.later(2 * MINUTE);
        queue.pass();
        assert_eq!(state(&queue), QueueNoteState::Sent);
    }

    #[test]
    fn a_start_the_machine_refused_hands_the_note_back_for_the_next() {
        let queue = in_order(&[13, 14, 15, 16]);
        told(&queue, 1, NOTE);
        *queue.manager.refuses.borrow_mut() = Some(Asking::Later);
        queue.pass();
        assert_eq!(state(&queue), QueueNoteState::Waiting);
        *queue.manager.refuses.borrow_mut() = None;
        queue.later(2 * MINUTE);
        queue.pass();
        assert_eq!(state(&queue), QueueNoteState::Sent);
        queue.manager.notes(Some("Yes."), Ok(&[16, 13, 14, 15]));
        queue.pass();
        assert_eq!(state(&queue), answered("Yes."));
    }

    #[test]
    fn a_note_not_yet_sent_is_refused_with_the_reason_once_either_switch_is_off() {
        type Off = fn(&mut Queue);
        let cases: [(Off, &str); 2] = [
            (
                |queue| queue.rig.settings.project.release_manager = false,
                RELEASE_MANAGER_OFF,
            ),
            (
                |queue| queue.rig.settings.project.merge_queue = MergeQueue::Off,
                QUEUE_OFF,
            ),
        ];
        for (off, reason) in cases {
            for sent in [false, true] {
                let mut queue = in_order(&[13, 14, 15, 16]);
                told(&queue, 1, NOTE);
                if sent {
                    queue.pass();
                }
                off(&mut queue);
                queue.passes(2);
                let reason = reason.to_owned();
                let ended = if sent {
                    QueueNoteState::Failed { reason }
                } else {
                    QueueNoteState::Refused { reason }
                };
                assert_eq!(state(&queue), ended);
                assert_eq!(notes(&queue).len(), 1 + usize::from(sent));
            }
        }
    }

    #[test]
    fn a_coordinator_that_takes_over_never_sends_the_note_again() {
        for sent in [false, true] {
            let mut queue = in_order(&[13, 14, 15, 16]);
            told(&queue, 1, NOTE);
            if sent {
                queue.pass();
                assert_eq!(state(&queue), QueueNoteState::Sent);
            }
            queue.restart();
            joins_and_waits(&queue, 18);
            queue.passes(3);
            let after = notes(&queue).split_off(1 + usize::from(sent));
            assert_eq!(after, [None], "sent: {sent}");
            assert_eq!(
                state(&queue),
                QueueNoteState::Failed {
                    reason: NOTE_MOVED.to_owned()
                }
            );
        }
    }
}
