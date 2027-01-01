use super::gate_session_in_ci::{FAILING, on};
use super::review_session::{Flow, result};
use super::*;
use crate::factory::worker::ReviewState;

fn spent(rig: &Rig, run: &RunId, attempt: u32) -> u64 {
    Log::read(&rig.events(run)).tally(attempt).gate_retries
}

fn conflicts(rig: &Rig, run: &RunId, hub: &Hub) -> GateStep {
    hub.set_mergeable("CONFLICTING");
    let step = go(rig, run);
    hub.set_mergeable("MERGEABLE");
    step
}

fn next_turn(rig: &mut Rig, run: &RunId, hub: &Hub, attempt: u32) {
    reported_again(rig, run, hub, u64::from(attempt) + 1);
}

fn command_fails(rig: &mut Rig, run: &RunId, turn: u64, k: u32) -> GateStep {
    place(rig, run, turn, k);
    ends(rig, run, turn, k, 101, FAIL_TAIL)
}

fn review_starts(flow: &mut Flow) {
    flow.accepted();
    let before = flow.rig.worker.review_starts().len();
    flow.show(SessionState::Finished);
    for _ in 0..4 {
        flow.go();
        if flow.rig.worker.review_starts().len() > before {
            break;
        }
    }
    assert_eq!(flow.rig.worker.review_starts().len(), before + 1);
}

fn review_fails(flow: &mut Flow, round: u64) -> GateStep {
    review_starts(flow);
    flow.finishes(ReviewState::Done, Some(result(10, "open", round, (1, 0))))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fails {
    Review,
    Conflict,
    ConflictUnderReview,
    ConflictAfterReview,
    Receipt,
}

fn replayed(fails: [Fails; 8]) {
    let mut flow = Flow::ci_on(on());
    flow.rig.config.limits.gate_retries = 2;
    flow.rig.config.limits.review_rounds = 20;
    let mut round = 0;
    for (attempt, fail) in (1..).zip(fails) {
        let step = match fail {
            Fails::Review => {
                round += 1;
                review_fails(&mut flow, round)
            }
            Fails::Receipt => flow.ci_receipt(FAILING),
            Fails::Conflict => conflicts(&flow.rig, &flow.run, &flow.hub),
            Fails::ConflictUnderReview => {
                flow.accepted();
                flow.show(SessionState::Finished);
                flow.go();
                conflicts(&flow.rig, &flow.run, &flow.hub)
            }
            Fails::ConflictAfterReview => {
                review_starts(&mut flow);
                flow.hub.set_mergeable("CONFLICTING");
                round += 1;
                let step = flow.finishes(ReviewState::Done, Some(result(0, "done", round, (0, 0))));
                flow.hub.set_mergeable("MERGEABLE");
                step
            }
        };
        assert_eq!(step, GateStep::SentBack { attempt });
        assert_eq!(spent(&flow.rig, &flow.run, attempt + 1), 0, "{attempt}");
        assert!(!has_step(&flow.rig, &flow.run, "stuck"));
        flow.reported();
    }
    assert_eq!(spent(&flow.rig, &flow.run, 9), 0);
    flow.accepted();
}

#[test]
fn the_recorded_run_of_reviews_a_receipt_and_lone_conflicts_spends_no_gate_retry() {
    use Fails::{Conflict, Receipt, Review};
    replayed([
        Review, Conflict, Review, Review, Conflict, Receipt, Review, Conflict,
    ]);
}

#[test]
fn the_recorded_run_spends_no_gate_retry_wherever_its_conflicts_are_found() {
    use Fails::{ConflictAfterReview, ConflictUnderReview, Receipt, Review};
    replayed([
        Review,
        ConflictUnderReview,
        Review,
        Review,
        ConflictAfterReview,
        Receipt,
        Review,
        ConflictUnderReview,
    ]);
}

fn conflict_and_command_twice() -> (Rig, RunId, Arc<Hub>) {
    let (mut rig, run, hub) = built();
    rig.config.limits.gate_retries = 2;
    for (k, attempt) in [(1, 1), (2, 3)] {
        assert_eq!(conflicts(&rig, &run, &hub), GateStep::SentBack { attempt });
        next_turn(&mut rig, &run, &hub, attempt);
        let failed = attempt + 1;
        assert_eq!(
            command_fails(&mut rig, &run, u64::from(failed), k),
            GateStep::SentBack { attempt: failed }
        );
        assert_eq!(spent(&rig, &run, failed + 1), u64::from(k));
        next_turn(&mut rig, &run, &hub, failed);
    }
    (rig, run, hub)
}

#[test]
fn a_later_failed_command_does_not_count_the_earlier_lone_conflicts() {
    let (mut rig, run, _hub) = conflict_and_command_twice();
    assert_eq!(spent(&rig, &run, 5), 2);
    assert!(!has_step(&rig, &run, "stuck"));
    let step = command_fails(&mut rig, &run, 5, 3);
    assert_stuck(
        &rig,
        &run,
        &step,
        "gate-retries-used-up",
        "the gate failed after 5 attempts: `cargo test` failed (exit code 101)",
    );
}

#[test]
fn a_lone_conflict_is_sent_back_with_every_gate_retry_spent() {
    let (rig, run, hub) = conflict_and_command_twice();
    assert_eq!(
        conflicts(&rig, &run, &hub),
        GateStep::SentBack { attempt: 5 }
    );
    assert_eq!(spent(&rig, &run, 6), 2);
}

#[test]
fn conflicts_in_a_row_spend_a_gate_retry_each_after_the_first() {
    for (retries, sent_back) in [(2, 3), (0, 1)] {
        let (mut rig, run, hub) = built();
        rig.config.limits.gate_retries = retries;
        for attempt in 1..=sent_back {
            assert_eq!(conflicts(&rig, &run, &hub), GateStep::SentBack { attempt });
            assert_eq!(spent(&rig, &run, attempt + 1), u64::from(attempt) - 1);
            next_turn(&mut rig, &run, &hub, attempt);
        }
        let step = conflicts(&rig, &run, &hub);
        assert_stuck(
            &rig,
            &run,
            &step,
            "gate-retries-used-up",
            &format!(
                "the gate failed after {} attempts: the branch conflicts with the base branch main",
                sent_back + 1
            ),
        );
    }
}

#[test]
fn a_conflict_that_ended_the_round_before_is_not_the_attempt_before() {
    let (rig, run, _hub) = built();
    rig.step(&run, "gate-failing 1 conflict");
    rig.moved(&run, State::PrOpen, State::Building);
    rig.step(&run, "gate-failing 2 conflict");
    assert_eq!(spent(&rig, &run, 3), 0);
    rig.step(&run, "gate-failing 3 conflict");
    assert_eq!(spent(&rig, &run, 4), 1);
}

#[test]
fn a_conflict_whose_head_then_moved_is_taken_off_the_count_once() {
    for moved in ["gate-moved-while-pending", "gate-head-moved"] {
        let (rig, run, _hub) = built();
        rig.step(&run, "gate-failing 1 command");
        rig.step(&run, "gate-failing 2 conflict");
        assert_eq!(spent(&rig, &run, 2), 1, "{moved}");
        rig.step(&run, &format!("{moved} 2 {MOVED}"));
        assert_eq!(spent(&rig, &run, 3), 1, "{moved}");
    }
}

#[test]
fn a_head_that_moved_spends_what_it_did_beside_a_lone_conflict() {
    let (rig, run, _hub) = built();
    rig.step(&run, "gate-failing 1 conflict");
    rig.step(&run, &format!("gate-head-moved 2 {MOVED}"));
    assert_eq!(spent(&rig, &run, 3), 1);
    rig.step(&run, "gate-failing 3 conflict");
    assert_eq!(spent(&rig, &run, 4), 1);
}

const MERGED_BADLY: (&str, i32) = ("merge", 1);
const MERGED_CLEANLY: (&str, i32) = ("merge", 0);

fn lines_then(rig: &mut Rig, run: &RunId, attempt: u32, lines: &[(&str, i32)], step: &str) {
    for (command, exit_code) in lines {
        rig.write(
            run,
            Event::GateCommand {
                attempt,
                command: (*command).into(),
                exit_code: *exit_code,
                duration_ms: 0,
            },
        );
    }
    rig.step(run, step);
}

#[test]
fn a_recorded_conflict_whose_head_moved_before_it_was_marked_counts_as_one() {
    for moved in ["gate-head-moved", "gate-moved-while-pending"] {
        let (mut rig, run, _hub) = built();
        let first = format!("{moved} 1 {MOVED}");
        lines_then(&mut rig, &run, 1, &[MERGED_BADLY], &first);
        assert_eq!(spent(&rig, &run, 2), 0, "{moved}");

        rig.step(&run, "gate-failing 2 command");
        assert_eq!(spent(&rig, &run, 3), 1, "{moved}");
    }
}

#[test]
fn a_recorded_conflict_whose_head_moved_is_the_attempt_before_the_next_conflict() {
    let (mut rig, run, _hub) = built();
    let first = format!("gate-head-moved 1 {MOVED}");
    lines_then(&mut rig, &run, 1, &[MERGED_BADLY], &first);
    let second = format!("gate-head-moved 2 {MOVED}");
    lines_then(&mut rig, &run, 2, &[MERGED_BADLY], &second);
    assert_eq!(spent(&rig, &run, 3), 1);
}

#[test]
fn a_head_that_moved_after_its_conflict_was_gone_spends_a_gate_retry() {
    let (mut rig, run, _hub) = built();
    let moved = format!("gate-head-moved 1 {MOVED}");
    let lines = [MERGED_BADLY, MERGED_CLEANLY];
    lines_then(&mut rig, &run, 1, &lines, &moved);
    assert_eq!(spent(&rig, &run, 2), 1);
}

#[test]
fn a_recorded_conflict_beside_another_failure_leaves_what_that_failure_spends() {
    let (mut rig, run, _hub) = built();
    rig.step(&run, "gate-failing 1 checks");
    let moved = format!("gate-head-moved 1 {MOVED}");
    lines_then(&mut rig, &run, 1, &[MERGED_BADLY], &moved);
    assert_eq!(spent(&rig, &run, 2), 1);
}

mod beside_a_council {
    use super::super::council::{Flow, begin, checks, finds, passed};
    use super::super::gate_sessions::gate_session_in_ci::view_at;
    use super::*;
    use crate::factory::config::Review;
    use crate::factory::github::CodeHost;
    use crate::factory::github::fake::{FakeMerge, Op};
    use crate::factory::github::read::CheckState;

    fn started_after_the_pass() -> Flow {
        let mut flow = begin(Review::Council);
        flow.started();
        assert!(flow.has("gate-passed "), "{:#?}", flow.steps());
        flow
    }

    fn started_while_ci_pending() -> Flow {
        let mut flow = begin(Review::Council);
        checks(&flow.rig.fake, HEAD, CheckState::Pending);
        flow.gate_passes();
        for _ in 0..6 {
            if flow.has("council-started ") {
                break;
            }
            flow.gate_is(SessionState::Finished);
            flow.go();
        }
        assert!(flow.has("council-started "), "{:#?}", flow.steps());
        flow
    }

    fn comes_to_conflict(flow: &Flow) {
        let later = "c".repeat(40);
        let fake = &flow.rig.fake;
        fake.put_merge(REPO, &later, HEAD, FakeMerge::Conflict);
        fake.put_file(REPO, ".dw/config.yml", &later, DEFAULT_CONFIG);
        fake.set_tip(REPO, "main", &later);
    }

    fn moves_off_the_recorded_conflict(flow: &mut Flow) -> GateStep {
        assert!(Log::read(&flow.rig.events(&flow.run)).conflict_recorded(1));
        assert!(!flow.has("gate-failing "), "{:#?}", flow.steps());
        let fake = &flow.rig.fake;
        fake.forget_merges(REPO);
        let mut pull = fake.pull_request(REPO, 12).unwrap().unwrap();
        pull.mergeable = Mergeable::Mergeable;
        fake.set_pull(REPO, pull);
        flow.pushes(MOVED);
        let step = flow.go();
        assert!(flow.has("gate-head-moved 1 "), "{:#?}", flow.steps());
        step
    }

    #[test]
    fn a_new_head_after_council_findings_wait_beside_a_conflict_spends_a_gate_retry() {
        for start in [started_after_the_pass, started_while_ci_pending] {
            for retries in [0, 1] {
                let mut flow = start();
                flow.rig.config.limits.gate_retries = retries;
                flow.rig.fake.fail(Op::CouncilPost, 1);
                flow.rig.worker.on_council_state(Ok(finds(&["c1"])));
                assert_eq!(flow.go(), GateStep::Running, "{:#?}", flow.steps());
                assert!(flow.has("council-saved "), "{:#?}", flow.steps());

                comes_to_conflict(&flow);
                flow.rig.fake.fail(Op::CouncilPost, 1);
                assert_eq!(flow.go(), GateStep::Running, "{:#?}", flow.steps());

                let step = moves_off_the_recorded_conflict(&mut flow);
                assert_eq!(
                    matches!(step, GateStep::Stuck { .. }),
                    retries == 0,
                    "{step:?}"
                );
                assert_eq!(spent(&flow.rig, &flow.run, 2), 1);
            }
        }
    }

    #[test]
    fn a_new_head_after_a_conflict_that_followed_a_clean_council_spends_no_gate_retry() {
        let mut flow = started_while_ci_pending();
        flow.rig.config.limits.gate_retries = 0;
        flow.rig.worker.on_council_state(Ok(passed()));
        assert_eq!(flow.go(), GateStep::ChecksPending, "{:#?}", flow.steps());
        assert_eq!(flow.count("council-posted "), 1);

        comes_to_conflict(&flow);
        let turn = flow.turn;
        let unreachable = SessionState::Unreachable;
        view_at(&mut flow.rig, &flow.run, unreachable, None, None, turn);
        assert_eq!(flow.go(), GateStep::NotReady, "{:#?}", flow.steps());

        let step = moves_off_the_recorded_conflict(&mut flow);
        assert!(!matches!(step, GateStep::Stuck { .. }), "{step:?}");
        assert_eq!(spent(&flow.rig, &flow.run, 2), 0);
    }
}
