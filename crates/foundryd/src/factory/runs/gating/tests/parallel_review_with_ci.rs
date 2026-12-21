use super::gate_session_in_ci::{PASSING, green, gsession, idle, placed, receipt, red, view_at};
use super::review_session::{Flow, result};
use super::*;
use crate::factory::github::read::ACTIONS_APP_ID;
use crate::factory::worker::ReviewState;

const MINUTE: Duration = Duration::from_secs(60);

fn pending(hub: &Hub) {
    hub.set_runs(
        HEAD,
        &[
            ("lint", "completed", Some("success"), ACTIONS_APP_ID),
            ("test", "in_progress", None, ACTIONS_APP_ID),
        ],
    );
}

fn ready(flow: &Flow) -> bool {
    !flow.hub.lock().pulls[&12].draft
}

fn done_again(rig: &mut Rig, run: &RunId, turn: u64) {
    rig.write(
        run,
        Event::PrOpened {
            pr: 12,
            url: URL12.into(),
        },
    );
    rig.step(run, &format!("turn-read {turn}"));
    view_at(rig, run, SessionState::Idle, None, None, turn);
}

fn receipt_passed_while_ci_pending() -> Flow {
    let mut flow = Flow::ci();
    pending(&flow.hub);
    placed(&mut flow.rig, &flow.run, 1);
    flow.show(SessionState::Finished);
    flow.rig.worker.on_factory_file(Ok(receipt(PASSING)));
    assert_eq!(flow.go(), GateStep::Running);
    assert!(has_step(&flow.rig, &flow.run, "gate-receipt-passed 1"));
    assert!(has_step(
        &flow.rig,
        &flow.run,
        "review-session-requested 1 "
    ));
    assert!(!has_step(&flow.rig, &flow.run, "gate-passed"));
    flow
}

fn started_while_ci_pending() -> Flow {
    let flow = receipt_passed_while_ci_pending();
    assert_eq!(flow.go(), GateStep::Running);
    assert!(has_step(&flow.rig, &flow.run, "review-session-started "));
    assert_eq!(flow.rig.worker.review_starts().len(), 1);
    assert!(!has_step(&flow.rig, &flow.run, "gate-passed"));
    assert!(!ready(&flow));
    flow
}

#[test]
fn ci_pending_and_receipt_passed_starts_review_immediately() {
    let flow = started_while_ci_pending();
    assert!(review_running(&flow.rig.events(&flow.run)));
    assert!(gate_holds_slot(&flow.rig.events(&flow.run)));
    assert!(!has_step(&flow.rig, &flow.run, "gate-passed"));
    assert!(!has_step(&flow.rig, &flow.run, "gate-ready-marked"));
    assert!(!ready(&flow));
}

#[test]
fn review_open_findings_while_ci_pending_sends_back_immediately() {
    let mut flow = started_while_ci_pending();
    let step = flow.finishes(ReviewState::Done, Some(result(10, "open", 1, (1, 0))));
    assert_eq!(step, GateStep::SentBack { attempt: 1 });
    assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 review"));
    assert!(!has_step(&flow.rig, &flow.run, "gate-passed"));
    assert!(!has_step(&flow.rig, &flow.run, "gate-ready-marked"));
    assert!(!ready(&flow));
    assert!(archived(&flow.rig).contains(&gate_ws(1)));
    assert!(!gate_holds_slot(&flow.rig.events(&flow.run)));
    let events = flow.rig.events(&flow.run);
    let tally = Log::read(&events).tally(2);
    assert_eq!(tally.review_rounds, 1);
    assert_eq!(tally.gate_retries, 0);
}

#[test]
fn review_passes_5_of_5_while_ci_pending_waits_for_ci_then_marks_ready() {
    let mut flow = started_while_ci_pending();
    let step = flow.finishes(ReviewState::Done, Some(result(0, "done", 1, (0, 0))));
    assert_eq!(step, GateStep::ChecksPending);
    assert!(has_step(&flow.rig, &flow.run, "review-passed "));
    assert!(!has_step(&flow.rig, &flow.run, "gate-passed"));
    assert!(!has_step(&flow.rig, &flow.run, "gate-ready-marked"));
    assert!(!ready(&flow));

    assert_eq!(flow.go(), GateStep::ChecksPending);
    assert_eq!(flow.rig.worker.review_starts().len(), 1);
    assert!(!ready(&flow));

    green(&flow.hub);
    assert_eq!(flow.go(), GateStep::Passed { pr: 12 });
    assert!(has_step(&flow.rig, &flow.run, "gate-passed "));
    assert!(has_step(&flow.rig, &flow.run, "gate-ready-marked 1"));
    assert!(ready(&flow));
    assert!(
        flow.rig
            .sim
            .comments()
            .iter()
            .any(|c| c.contains("**Factory gate: passed**")
                && c.contains("review-gate: round 1, 5/5")),
        "{:?}",
        flow.rig.sim.comments()
    );
}

#[test]
fn review_passes_5_of_5_while_ci_pending_then_ci_fails_sends_back_checks() {
    let mut flow = started_while_ci_pending();
    assert_eq!(
        flow.finishes(ReviewState::Done, Some(result(0, "done", 1, (0, 0)))),
        GateStep::ChecksPending
    );
    assert!(!ready(&flow));

    red(&flow.hub);
    assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 });
    assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 checks"));
    assert!(!has_step(&flow.rig, &flow.run, "gate-ready-marked"));
    assert!(!ready(&flow));
    assert!(archived(&flow.rig).contains(&gate_ws(1)));
    assert!(!gate_holds_slot(&flow.rig.events(&flow.run)));
    let events = flow.rig.events(&flow.run);
    let tally = Log::read(&events).tally(2);
    assert_eq!(tally.gate_retries, 1);
    assert_eq!(tally.review_rounds, 0);
}

#[test]
fn red_ci_before_review_starts_sends_back_without_starting_review() {
    let mut flow = Flow::ci();
    red(&flow.hub);
    placed(&mut flow.rig, &flow.run, 1);
    idle(&mut flow.rig, &flow.run, 1);
    flow.rig.worker.on_factory_file(Ok(receipt(PASSING)));
    assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 });
    assert!(has_step(&flow.rig, &flow.run, "gate-receipt-passed 1"));
    assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 checks"));
    assert!(flow.rig.worker.review_starts().is_empty());
    assert!(!has_step(&flow.rig, &flow.run, "review-session-requested"));
    let events = flow.rig.events(&flow.run);
    let tally = Log::read(&events).tally(2);
    assert_eq!(tally.gate_retries, 1);
    assert_eq!(tally.review_rounds, 0);
}

#[test]
fn red_ci_during_running_review_stops_review_and_sends_back_without_double_spending() {
    let flow = started_while_ci_pending();
    flow.rig.worker.on_review_state(Ok(ReviewState::Running));
    assert_eq!(flow.go(), GateStep::Running);

    let ends_before = calls(&flow.rig)
        .iter()
        .filter(|call| matches!(call, Call::EndSessions { workspace } if *workspace == gate_ws(1)))
        .count();

    red(&flow.hub);
    assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 });
    assert!(has_step(&flow.rig, &flow.run, "review-dropped "));
    assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 checks"));
    assert!(!has_step(&flow.rig, &flow.run, "gate-ready-marked"));
    assert!(!ready(&flow));
    let ends_after = calls(&flow.rig)
        .iter()
        .filter(|call| matches!(call, Call::EndSessions { workspace } if *workspace == gate_ws(1)))
        .count();
    assert!(ends_after > ends_before);
    assert!(archived(&flow.rig).contains(&gate_ws(1)));
    assert!(!gate_holds_slot(&flow.rig.events(&flow.run)));
    let events = flow.rig.events(&flow.run);
    let tally = Log::read(&events).tally(2);
    assert_eq!(tally.gate_retries, 1);
    assert_eq!(tally.review_rounds, 0);
}

#[test]
fn ci_turns_green_while_review_is_running_still_rereads_after_5_of_5() {
    let mut flow = started_while_ci_pending();
    green(&flow.hub);
    flow.rig.worker.on_review_state(Ok(ReviewState::Running));
    assert_eq!(flow.go(), GateStep::Running);
    assert!(has_step(&flow.rig, &flow.run, "gate-passed "));
    assert!(!ready(&flow));

    red(&flow.hub);
    assert_eq!(
        flow.finishes(ReviewState::Done, Some(result(0, "done", 1, (0, 0)))),
        GateStep::SentBack { attempt: 1 }
    );
    assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 checks"));
    assert!(!ready(&flow));
}

#[test]
fn head_moved_while_parallel_review_running_stops_review_and_spends_one_gate_retry() {
    let flow = started_while_ci_pending();
    flow.hub.set_head(MOVED);
    let step = flow.go();
    assert_eq!(step, GateStep::NotReady);
    assert!(has_step(&flow.rig, &flow.run, "review-dropped "));
    assert!(has_step(&flow.rig, &flow.run, "gate-head-moved 1 "));
    assert!(!has_step(&flow.rig, &flow.run, "gate-moved-while-pending"));
    assert!(archived(&flow.rig).contains(&gate_ws(1)));
    assert!(!gate_holds_slot(&flow.rig.events(&flow.run)));
    let events = flow.rig.events(&flow.run);
    let tally = Log::read(&events).tally(2);
    assert_eq!(tally.gate_retries, 1);
    assert_eq!(tally.review_rounds, 0);
}

#[test]
fn head_moved_after_parallel_review_5_of_5_while_ci_pending_spends_one_gate_retry() {
    let mut flow = started_while_ci_pending();
    assert_eq!(
        flow.finishes(ReviewState::Done, Some(result(0, "done", 1, (0, 0)))),
        GateStep::ChecksPending
    );
    flow.hub.set_head(MOVED);
    assert_eq!(flow.go(), GateStep::NotReady);
    assert!(has_step(&flow.rig, &flow.run, "gate-head-moved 1 "));
    assert!(!has_step(&flow.rig, &flow.run, "gate-moved-while-pending"));
    assert!(!ready(&flow));
    assert!(archived(&flow.rig).contains(&gate_ws(1)));
    let events = flow.rig.events(&flow.run);
    let tally = Log::read(&events).tally(2);
    assert_eq!(tally.gate_retries, 1);
    assert_eq!(tally.review_rounds, 0);
}

#[test]
fn review_passes_5_of_5_while_ci_pending_then_ci_times_out_sticks_checks_timed_out() {
    let mut flow = started_while_ci_pending();
    assert_eq!(
        flow.finishes(ReviewState::Done, Some(result(0, "done", 1, (0, 0)))),
        GateStep::ChecksPending
    );
    flow.rig.clock.advance(31 * MINUTE);
    let step = flow.go();
    assert_stuck(
        &flow.rig,
        &flow.run,
        &step,
        "checks-timed-out",
        "the required checks did not finish within 30 minutes",
    );
    assert!(!ready(&flow));
}

#[test]
fn review_open_findings_while_ci_pending_then_arbiter_rules_wrong_allows_regate_on_same_head() {
    let mut flow = started_while_ci_pending();
    assert_eq!(
        flow.finishes(ReviewState::Done, Some(result(10, "open", 1, (1, 0)))),
        GateStep::SentBack { attempt: 1 }
    );
    flow.rig.step(
        &flow.run,
        &format!(
            "ruling-requested 1 {HEAD} {} f1",
            Target::Machine(machine())
        ),
    );
    flow.rig.step(
        &flow.run,
        r#"ruling-saved 1 https://github.com/rawphp/softfac/pull/12#issuecomment-88 [{"id":"f1","ruling":"wrong","reason":"already covered"}]"#,
    );
    flow.hub.set_tip(BRANCH, HEAD);
    done_again(&mut flow.rig, &flow.run, 2);
    flow.rig.worker.on_create(Ok(gate_ws(3)));
    flow.rig.worker.on_start_session(Ok(gsession(3)));
    let step = flow.go();
    assert_eq!(step, GateStep::Running);
    assert!(has_step(&flow.rig, &flow.run, "ci-waiting 2 "));
}

#[test]
fn local_attempt_still_waits_for_setup_exit_0_before_receipt_and_review() {
    let flow = Flow::local();
    flow.rig.worker.on_create(Ok(gate_ws(1)));
    assert_eq!(flow.go(), GateStep::Running);
    assert!(!has_step(&flow.rig, &flow.run, "gate-session-requested"));
    assert!(!has_step(&flow.rig, &flow.run, "review-session-requested"));
    assert!(flow.rig.worker.review_starts().is_empty());
}
