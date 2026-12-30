use super::gate_session_in_ci::{
    PASSING, green, gsession, idle, placed, receipt, receipt_on, red, view_at,
};
use super::review_session::{Flow, result};
use super::*;
use crate::factory::github::read::ACTIONS_APP_ID;
use crate::factory::worker::{FileRead, ReviewState};

const MINUTE: Duration = Duration::from_secs(60);

fn pending_on(hub: &Hub, sha: &str) {
    hub.set_runs(
        sha,
        &[
            ("lint", "completed", Some("success"), ACTIONS_APP_ID),
            ("test", "in_progress", None, ACTIONS_APP_ID),
        ],
    );
}

pub(super) fn pending(hub: &Hub) {
    pending_on(hub, HEAD);
}

fn green_on(hub: &Hub, sha: &str) {
    hub.set_runs(
        sha,
        &[
            ("lint", "completed", Some("success"), ACTIONS_APP_ID),
            ("test", "completed", Some("success"), ACTIONS_APP_ID),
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

fn end_sessions_count(rig: &Rig, workspace: WorkspaceId) -> usize {
    calls(rig)
        .iter()
        .filter(|call| matches!(call, Call::EndSessions { workspace: ws } if *ws == workspace))
        .count()
}

fn gate_session_starts(rig: &Rig) -> usize {
    calls(rig)
        .iter()
        .filter(|call| matches!(call, Call::StartGateSession { .. }))
        .count()
}

pub(super) fn last_send_body(rig: &Rig) -> String {
    calls(rig)
        .into_iter()
        .rev()
        .find_map(|call| match call {
            Call::Send { message, .. } => Some(message.body.unwrap_or(message.line)),
            _ => None,
        })
        .unwrap_or_default()
}

fn result_with_state(code: i32, status: &str, round: u64, open: (u64, u64), state: &str) -> String {
    let score = if status == "done" { 5 } else { 3 };
    let mut text = format!("commit: {HEAD}\nexit: {code}\n{state}");
    if status == "open" {
        text.push_str(&format!(
            "finding: F{round} | blocker | src/a.rs:1 | it breaks | fix: mend it\n"
        ));
    }
    text.push_str(&format!(
        "last: review-gate: {status} round {round} score {score}/5 head {HEAD} open {}/{} comment https://github.com/rawphp/softfac/pull/12#issuecomment-77\n",
        open.0, open.1
    ));
    text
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

pub(super) fn started_while_ci_pending() -> Flow {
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

    let ends_before = end_sessions_count(&flow.rig, gate_ws(1));

    red(&flow.hub);
    assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 });
    assert!(has_step(&flow.rig, &flow.run, "review-dropped "));
    assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 checks"));
    assert!(!has_step(&flow.rig, &flow.run, "gate-ready-marked"));
    assert!(!ready(&flow));
    assert!(end_sessions_count(&flow.rig, gate_ws(1)) > ends_before);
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
fn ci_turns_green_during_review_then_5_of_5_and_green_reread_marks_ready() {
    let mut flow = started_while_ci_pending();
    green(&flow.hub);
    flow.rig.worker.on_review_state(Ok(ReviewState::Running));
    assert_eq!(flow.go(), GateStep::Running);
    assert!(has_step(&flow.rig, &flow.run, "gate-passed "));
    assert!(!ready(&flow));

    assert_eq!(
        flow.finishes(ReviewState::Done, Some(result(0, "done", 1, (0, 0)))),
        GateStep::Passed { pr: 12 }
    );
    assert!(has_step(&flow.rig, &flow.run, "checks-rereading 1 "));
    assert!(has_step(&flow.rig, &flow.run, "gate-ready-marked 1"));
    assert!(ready(&flow));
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
fn head_moved_between_review_requested_and_started_is_free_and_ends_worker_sessions() {
    let flow = receipt_passed_while_ci_pending();
    assert!(!has_step(&flow.rig, &flow.run, "review-session-started "));
    let ends_before = end_sessions_count(&flow.rig, gate_ws(1));

    flow.hub.set_head(MOVED);
    assert_eq!(flow.go(), GateStep::NotReady);
    assert!(has_step(
        &flow.rig,
        &flow.run,
        "gate-moved-while-pending 1 "
    ));
    assert!(!has_step(&flow.rig, &flow.run, "gate-head-moved "));
    assert!(end_sessions_count(&flow.rig, gate_ws(1)) > ends_before);
    assert!(archived(&flow.rig).contains(&gate_ws(1)));
    let events = flow.rig.events(&flow.run);
    let tally = Log::read(&events).tally(2);
    assert_eq!(tally.gate_retries, 0);
    assert_eq!(tally.review_rounds, 0);
}

#[test]
fn head_moved_after_post_start_review_could_not_run_spends_one_gate_retry() {
    let mut flow = started_while_ci_pending();
    assert_eq!(
        flow.finishes(ReviewState::Lost, None),
        GateStep::BackingOff { passes_left: 1 }
    );
    assert!(has_step(&flow.rig, &flow.run, "review-could-not-run 1 "));

    flow.hub.set_head(MOVED);
    assert_eq!(flow.go(), GateStep::NotReady);
    assert!(has_step(&flow.rig, &flow.run, "gate-head-moved 1 "));
    assert!(!has_step(&flow.rig, &flow.run, "gate-moved-while-pending"));
    let events = flow.rig.events(&flow.run);
    assert_eq!(Log::read(&events).tally(2).gate_retries, 1);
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
fn stale_pass_from_moved_attempt_does_not_mark_new_head_ready_while_ci_pending() {
    let mut flow = started_while_ci_pending();
    green(&flow.hub);
    flow.rig.worker.on_review_state(Ok(ReviewState::Running));
    assert_eq!(flow.go(), GateStep::Running);
    assert!(has_step(&flow.rig, &flow.run, "gate-passed "));

    flow.hub.set_head(MOVED);
    pending_on(&flow.hub, MOVED);
    assert_eq!(flow.go(), GateStep::NotReady);
    assert!(has_step(&flow.rig, &flow.run, "gate-head-moved 1 "));
    assert!(!ready(&flow));

    flow.head = MOVED.into();
    flow.rig.worker.on_create(Ok(gate_ws(3)));
    flow.rig.worker.on_start_session(Ok(gsession(3)));
    assert_eq!(flow.go(), GateStep::Running);
    assert!(has_step(&flow.rig, &flow.run, "ci-waiting 2 "));
    assert!(has_step(
        &flow.rig,
        &flow.run,
        "gate-session-requested 2 3 "
    ));

    view_at(
        &mut flow.rig,
        &flow.run,
        SessionState::Idle,
        Some((3, SessionState::Finished)),
        None,
        1,
    );
    flow.rig
        .worker
        .on_factory_file(Ok(receipt_on(PASSING, MOVED)));
    assert_eq!(flow.go(), GateStep::Running);
    assert!(has_step(&flow.rig, &flow.run, "gate-receipt-passed 3"));
    assert!(has_step(
        &flow.rig,
        &flow.run,
        "review-session-requested 2 4 "
    ));

    assert_eq!(flow.go(), GateStep::Running);
    assert!(has_step(&flow.rig, &flow.run, "review-session-started 4"));

    assert_eq!(
        flow.finishes(ReviewState::Done, Some(result(0, "done", 1, (0, 0)))),
        GateStep::ChecksPending
    );
    assert!(has_step(&flow.rig, &flow.run, "review-passed 4"));
    assert!(!has_step(&flow.rig, &flow.run, "gate-ready-marked"));
    assert!(!ready(&flow));

    green_on(&flow.hub, MOVED);
    assert_eq!(flow.go(), GateStep::Passed { pr: 12 });
    assert!(has_step(&flow.rig, &flow.run, "gate-ready-marked 2"));
    assert!(ready(&flow));
}

#[test]
fn red_ci_interrupted_after_review_dropped_finishes_checks_send_back_even_if_ci_reruns() {
    let flow = started_while_ci_pending();
    red(&flow.hub);
    flow.rig
        .worker
        .on_end_sessions(Err(WorkerError::Unreachable("gone".into())));
    flow.rig
        .worker
        .on_end_sessions(Err(WorkerError::Unreachable("gone".into())));
    assert_eq!(flow.go(), GateStep::NotReady);
    assert!(has_step(&flow.rig, &flow.run, "review-dropped 2"));
    assert!(!has_step(&flow.rig, &flow.run, "gate-archived 2"));
    assert_eq!(flow.rig.worker.review_starts().len(), 1);
    assert!(!has_step(&flow.rig, &flow.run, "gate-failing 1 checks"));

    pending(&flow.hub);
    let ends_before = end_sessions_count(&flow.rig, gate_ws(1));
    assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 });
    assert!(end_sessions_count(&flow.rig, gate_ws(1)) > ends_before);
    assert!(has_step(&flow.rig, &flow.run, "gate-archived 2"));
    assert_eq!(flow.rig.worker.review_starts().len(), 1);
    assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 checks"));
    assert!(!has_step(&flow.rig, &flow.run, "gate-passed"));
    assert!(!ready(&flow));
    let events = flow.rig.events(&flow.run);
    let tally = Log::read(&events).tally(2);
    assert_eq!(tally.gate_retries, 1);
    assert_eq!(tally.review_rounds, 0);
}

#[test]
fn red_ci_interrupted_after_review_dropped_and_green_rerun_still_sends_back_checks() {
    let flow = started_while_ci_pending();
    red(&flow.hub);
    flow.rig
        .worker
        .on_archive(Err(WorkerError::Unreachable("gone".into())));
    assert_eq!(flow.go(), GateStep::NotReady);
    assert!(has_step(&flow.rig, &flow.run, "review-dropped 2"));

    green(&flow.hub);
    assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 });
    assert_eq!(flow.rig.worker.review_starts().len(), 1);
    assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 checks"));
    assert!(!has_step(&flow.rig, &flow.run, "gate-passed"));
    assert!(!ready(&flow));
    let events = flow.rig.events(&flow.run);
    let tally = Log::read(&events).tally(2);
    assert_eq!(tally.gate_retries, 1);
    assert_eq!(tally.review_rounds, 0);
}

#[test]
fn archived_gate_workspace_does_not_request_replacement_review() {
    let flow = receipt_passed_while_ci_pending();
    flow.rig.step(&flow.run, "review-dropped 2");
    flow.rig.step(&flow.run, "gate-archived 2");
    flow.rig.step(&flow.run, "gate-archived 1");
    assert_eq!(flow.go(), GateStep::BackingOff { passes_left: 1 });
    assert!(has_step(&flow.rig, &flow.run, "review-could-not-run 1 3 "));
    assert!(!has_step(
        &flow.rig,
        &flow.run,
        "review-session-requested 1 3 "
    ));
}

#[test]
fn open_findings_interrupted_on_archive_wait_resumes_ahead_of_red_green_and_timeout_ci() {
    for mode in ["red", "green", "timeout"] {
        let mut flow = started_while_ci_pending();
        flow.rig
            .worker
            .on_archive(Err(WorkerError::Unreachable("gone".into())));
        assert_eq!(
            flow.finishes(ReviewState::Done, Some(result(10, "open", 1, (1, 0)))),
            GateStep::NotReady,
            "{mode}"
        );
        assert!(has_step(&flow.rig, &flow.run, "review-saved 2 "), "{mode}");
        assert!(
            has_step(&flow.rig, &flow.run, "gate-failing 1 review"),
            "{mode}"
        );

        match mode {
            "red" => red(&flow.hub),
            "green" => green(&flow.hub),
            "timeout" => flow.rig.clock.advance(31 * MINUTE),
            _ => unreachable!(),
        }
        assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 }, "{mode}");
        assert!(
            last_send_body(&flow.rig).contains("F1 | blocker"),
            "{mode}: {}",
            last_send_body(&flow.rig)
        );
        assert!(!has_step(&flow.rig, &flow.run, "gate-passed"), "{mode}");
        assert!(
            !has_step(&flow.rig, &flow.run, "gate-failing 1 checks"),
            "{mode}"
        );
        assert!(!ready(&flow), "{mode}");
        let events = flow.rig.events(&flow.run);
        let tally = Log::read(&events).tally(2);
        assert_eq!(tally.review_rounds, 1, "{mode}");
        assert_eq!(tally.gate_retries, 0, "{mode}");
    }
}

#[test]
fn open_findings_interrupted_on_unreachable_builder_resumes_ahead_of_ci() {
    for mode in ["red", "green"] {
        let mut flow = started_while_ci_pending();
        flow.rig.worker.on_review_state(Ok(ReviewState::Done));
        let text = result(10, "open", 1, (1, 0));
        flow.rig.worker.on_factory_file(Ok(FileRead {
            head: HEAD.into(),
            text: Some(text),
            ..FileRead::default()
        }));
        view_at(
            &mut flow.rig,
            &flow.run,
            SessionState::Unreachable,
            Some((1, SessionState::Finished)),
            None,
            1,
        );
        assert_eq!(flow.go(), GateStep::NotReady, "{mode}");
        assert!(
            has_step(&flow.rig, &flow.run, "gate-failing 1 review"),
            "{mode}"
        );

        match mode {
            "red" => red(&flow.hub),
            "green" => green(&flow.hub),
            _ => unreachable!(),
        }
        view_at(&mut flow.rig, &flow.run, SessionState::Idle, None, None, 1);
        assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 }, "{mode}");
        assert!(
            last_send_body(&flow.rig).contains("F1 | blocker"),
            "{mode}: {}",
            last_send_body(&flow.rig)
        );
        assert!(!has_step(&flow.rig, &flow.run, "gate-passed"), "{mode}");
        let events = flow.rig.events(&flow.run);
        let tally = Log::read(&events).tally(2);
        assert_eq!(tally.review_rounds, 1, "{mode}");
        assert_eq!(tally.gate_retries, 0, "{mode}");
    }
}

fn open_findings_resume_ahead_of_ci(saved: bool) {
    let flow = started_while_ci_pending();
    let text = result(10, "open", 1, (1, 0));
    flow.rig.write(
        &flow.run,
        Event::GateCleanupFailed {
            dir: gate::name(&flow.run, 2),
            error: text,
        },
    );
    flow.rig.step(&flow.run, "gate-ended 2 10");
    flow.rig.step(&flow.run, "gate-archived 2");
    if saved {
        flow.rig.step(
            &flow.run,
            &format!(
                "review-saved 2 open 1 3 {HEAD} 1 0 0 https://github.com/rawphp/softfac/pull/12#issuecomment-77 F1"
            ),
        );
    }
    assert!(!has_step(&flow.rig, &flow.run, "gate-failing 1 review"));

    red(&flow.hub);
    assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 });
    assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 review"));
    assert_eq!(step_count(&flow.rig, &flow.run, "review-saved "), 1);
    assert!(last_send_body(&flow.rig).contains("F1 | blocker"));
    assert!(!has_step(&flow.rig, &flow.run, "gate-passed"));
    let events = flow.rig.events(&flow.run);
    let tally = Log::read(&events).tally(2);
    assert_eq!(tally.review_rounds, 1);
    assert_eq!(tally.gate_retries, 0);
}

#[test]
fn open_findings_interrupted_between_review_saved_and_gate_failing_resumes_ahead_of_ci() {
    open_findings_resume_ahead_of_ci(true);
}

#[test]
fn open_findings_interrupted_before_review_saved_resumes_ahead_of_ci() {
    open_findings_resume_ahead_of_ci(false);
}

#[test]
fn review_open_findings_while_ci_pending_then_arbiter_rules_wrong_reuses_receipt_to_ready() {
    let mut flow = started_while_ci_pending();
    let gate_starts_before = gate_session_starts(&flow.rig);
    assert_eq!(
        flow.finishes(ReviewState::Done, Some(result(10, "open", 1, (1, 0)))),
        GateStep::SentBack { attempt: 1 }
    );
    flow.rig.step(
        &flow.run,
        &format!(
            "ruling-requested 1 {HEAD} {} F1",
            Target::Machine(machine())
        ),
    );
    flow.rig.step(
        &flow.run,
        r#"ruling-saved 1 https://github.com/rawphp/softfac/pull/12#issuecomment-88 [{"id":"F1","ruling":"wrong","reason":"already covered"}]"#,
    );
    flow.hub.set_tip(BRANCH, HEAD);
    done_again(&mut flow.rig, &flow.run, 2);

    assert_eq!(flow.go(), GateStep::Running);
    assert!(has_step(
        &flow.rig,
        &flow.run,
        &format!("ruling-gate-requested 2 3 {HEAD} ")
    ));
    assert!(has_step(&flow.rig, &flow.run, "ci-waiting 2 "));
    assert!(!has_step(&flow.rig, &flow.run, "gate-passed "));
    assert!(!has_step(&flow.rig, &flow.run, "gate-session-requested 2 "));

    flow.rig.worker.on_create(Ok(gate_ws(3)));
    assert_eq!(flow.go(), GateStep::Running);
    assert!(has_step(
        &flow.rig,
        &flow.run,
        &format!("gate-created 3 {}", gate_ws(3).0)
    ));
    assert!(has_step(
        &flow.rig,
        &flow.run,
        &format!("review-session-requested 2 4 {HEAD} ")
    ));
    assert_eq!(gate_session_starts(&flow.rig), gate_starts_before);

    assert_eq!(flow.go(), GateStep::Running);
    assert!(has_step(&flow.rig, &flow.run, "review-session-started 4"));

    let state = format!("review-gate-state: round 1 head {HEAD} settled 1\n");
    let pass_text = result_with_state(0, "done", 2, (0, 0), &state);
    flow.rig.worker.on_review_state(Ok(ReviewState::Done));
    flow.posts_pass();
    flow.rig.worker.on_factory_file(Ok(FileRead {
        head: HEAD.into(),
        text: Some(pass_text),
        ..FileRead::default()
    }));
    assert_eq!(flow.go(), GateStep::ChecksPending);
    assert!(has_step(&flow.rig, &flow.run, "review-passed 4"));
    assert!(!ready(&flow));

    green(&flow.hub);
    assert_eq!(flow.go(), GateStep::Passed { pr: 12 });
    assert!(has_step(&flow.rig, &flow.run, "gate-ready-marked 2"));
    assert!(ready(&flow));
    assert_eq!(gate_session_starts(&flow.rig), gate_starts_before);
    let events = flow.rig.events(&flow.run);
    let tally = Log::read(&events).tally(2);
    assert_eq!(tally.review_rounds, 1);
    assert_eq!(tally.gate_retries, 0);
    assert!(
        flow.rig
            .sim
            .comments()
            .iter()
            .any(|c| c.contains("**Factory gate: passed**")
                && c.contains("review-gate: round 2, 5/5")),
        "{:?}",
        flow.rig.sim.comments()
    );
}

#[test]
fn fresh_open_findings_on_ruled_attempt_then_done_again_sticks_gate_no_change() {
    let mut flow = started_while_ci_pending();
    assert_eq!(
        flow.finishes(ReviewState::Done, Some(result(10, "open", 1, (1, 0)))),
        GateStep::SentBack { attempt: 1 }
    );
    flow.rig.step(
        &flow.run,
        &format!(
            "ruling-requested 1 {HEAD} {} F1",
            Target::Machine(machine())
        ),
    );
    flow.rig.step(
        &flow.run,
        r#"ruling-saved 1 https://github.com/rawphp/softfac/pull/12#issuecomment-88 [{"id":"F1","ruling":"wrong","reason":"already covered"}]"#,
    );
    flow.hub.set_tip(BRANCH, HEAD);
    done_again(&mut flow.rig, &flow.run, 2);

    assert_eq!(flow.go(), GateStep::Running);
    flow.rig.worker.on_create(Ok(gate_ws(3)));
    assert_eq!(flow.go(), GateStep::Running);
    assert_eq!(flow.go(), GateStep::Running);

    let state = format!("review-gate-state: round 1 head {HEAD} settled 1\n");
    let open_text = result_with_state(10, "open", 2, (1, 0), &state);
    flow.rig.worker.on_review_state(Ok(ReviewState::Done));
    flow.rig.worker.on_factory_file(Ok(FileRead {
        head: HEAD.into(),
        text: Some(open_text),
        ..FileRead::default()
    }));
    assert_eq!(flow.go(), GateStep::SentBack { attempt: 2 });

    done_again(&mut flow.rig, &flow.run, 3);
    let step = flow.go();
    assert_stuck(
        &flow.rig,
        &flow.run,
        &step,
        "gate-no-change",
        "the session reported the same commit again after the gate sent it back",
    );
}

#[test]
fn red_ci_dropping_already_posted_review_saves_round_without_charging_review_round() {
    let flow = started_while_ci_pending();
    flow.rig.worker.on_review_state(Ok(ReviewState::Done));
    flow.rig.worker.on_factory_file(Ok(FileRead {
        head: HEAD.into(),
        text: Some(result(10, "open", 1, (1, 0))),
        ..FileRead::default()
    }));

    red(&flow.hub);
    assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 });
    assert!(has_step(&flow.rig, &flow.run, "review-saved 2 "));
    assert!(has_step(&flow.rig, &flow.run, "review-dropped 2"));
    assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 checks"));
    let events = flow.rig.events(&flow.run);
    let tally = Log::read(&events).tally(2);
    assert_eq!(tally.gate_retries, 1);
    assert_eq!(tally.review_rounds, 0);
}

mod review_facts {
    use super::*;
    use crate::factory::worker::ReviewRead;

    #[test]
    fn a_posted_review_saved_as_it_is_dropped_keeps_its_facts() {
        let flow = started_while_ci_pending();
        flow.rig.worker.on_review_read(Ok(ReviewRead {
            diff_facts: Some("3a00".into()),
            ..ReviewRead::from(ReviewState::Done)
        }));
        flow.rig.worker.on_factory_file(Ok(FileRead {
            head: HEAD.into(),
            text: Some(result(10, "open", 1, (1, 0))),
            ..FileRead::default()
        }));

        red(&flow.hub);
        assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 });
        let steps = flow.rig.steps(&flow.run);
        let at = |prefix: &str| steps.iter().position(|step| step.starts_with(prefix));
        let facts = at(&format!(r#"review-facts 2 {HEAD} {{"diff_facts":"3a00"}}"#));
        assert!(facts.is_some(), "{steps:#?}");
        assert!(facts < at("review-saved 2 "), "{steps:#?}");
        assert!(at("review-saved 2 ") < at("review-dropped 2"), "{steps:#?}");
    }

    fn dropped_while_running(posted: bool, text: Option<String>) -> Vec<String> {
        dropped_at(ReviewState::Running, Some(posted), text)
    }

    fn dropped_at(state: ReviewState, posted: Option<bool>, text: Option<String>) -> Vec<String> {
        let flow = started_while_ci_pending();
        flow.rig.worker.on_review_read(Ok(ReviewRead {
            posted,
            ..ReviewRead::from(state)
        }));
        flow.rig.worker.on_factory_file(Ok(FileRead {
            head: HEAD.into(),
            text,
            ..FileRead::default()
        }));

        red(&flow.hub);
        assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 });
        flow.rig.steps(&flow.run)
    }

    #[test]
    fn a_review_dropped_after_its_post_but_before_its_facts_is_saved_with_the_reason() {
        let steps = dropped_while_running(true, Some(result(10, "open", 1, (1, 0))));
        let at = |prefix: &str| steps.iter().position(|step| step.starts_with(prefix));
        let facts = at(&format!(
            r#"review-facts 2 {HEAD} {{"diff_facts":null,"diff_facts_failed":"the worker sent no diff facts"}}"#
        ));
        assert!(facts.is_some(), "{steps:#?}");
        assert!(facts < at("review-saved 2 "), "{steps:#?}");
        assert!(at("review-saved 2 ") < at("review-dropped 2"), "{steps:#?}");
    }

    #[test]
    fn a_review_dropped_before_it_posted_on_this_commit_saves_nothing() {
        let other = result(10, "open", 1, (1, 0)).replace(HEAD, &"9".repeat(40));
        for (posted, text) in [
            (true, None),
            (true, Some(other)),
            (false, Some(result(10, "open", 1, (1, 0)))),
            (false, Some(result(0, "done", 1, (0, 0)))),
        ] {
            let steps = dropped_while_running(posted, text);
            let has = |prefix: &str| steps.iter().any(|step| step.starts_with(prefix));
            assert!(has("review-dropped 2"), "{steps:#?}");
            assert!(!has("review-saved 2 "), "{steps:#?}");
            assert!(!has("review-facts 2 "), "{steps:#?}");
        }
    }

    #[test]
    fn a_review_dropped_once_done_is_saved_unless_its_worker_says_post_wrote_nothing() {
        for (posted, saved) in [(None, true), (Some(true), true), (Some(false), false)] {
            for text in [result(10, "open", 1, (1, 0)), result(0, "done", 1, (0, 0))] {
                let steps = dropped_at(ReviewState::Done, posted, Some(text));
                let has = |prefix: &str| steps.iter().any(|step| step.starts_with(prefix));
                assert!(has("review-dropped 2"), "{steps:#?}");
                assert_eq!(has("review-saved 2 "), saved, "{posted:?} {steps:#?}");
                assert_eq!(has("review-facts 2 "), saved, "{posted:?} {steps:#?}");
            }
        }
    }

    #[test]
    fn a_review_dropped_while_running_is_not_saved_when_its_worker_does_not_say_it_posted() {
        let steps = dropped_at(
            ReviewState::Running,
            None,
            Some(result(10, "open", 1, (1, 0))),
        );
        let has = |prefix: &str| steps.iter().any(|step| step.starts_with(prefix));
        assert!(has("review-dropped 2"), "{steps:#?}");
        assert!(!has("review-saved 2 "), "{steps:#?}");
    }
}

mod posted_findings {
    use super::*;
    use crate::factory::github::{Hider, Hiding, Poster};
    use crate::factory::messages::BODY_LIMIT;
    use crate::factory::worker::ReviewRead;
    use std::sync::atomic::{AtomicBool, Ordering};

    const F1: &str = "F1 | blocker | src/a.rs:1 | it breaks | fix: mend it";
    const SECRET: &str = "ghp_posted0123456789";
    const THIRD: &str = "cccccccccccccccccccccccccccccccccccccccc";

    fn lost() -> WorkerError {
        WorkerError::Unreachable("gone".into())
    }

    fn conflicting(hub: &Hub) {
        hub.set_mergeable("CONFLICTING");
    }

    fn open_round() -> String {
        result(10, "open", 1, (1, 0))
    }

    fn reviewed_with(flow: &Flow, posted: bool, read: FileRead) {
        flow.rig.worker.on_review_read(Ok(ReviewRead {
            posted: Some(posted),
            ..ReviewRead::from(ReviewState::Running)
        }));
        flow.rig.worker.on_factory_file(Ok(read));
    }

    fn reviewed(flow: &Flow, posted: bool, text: String) {
        let read = FileRead {
            head: flow.head.clone(),
            text: Some(text.replace(HEAD, &flow.head)),
            ..FileRead::default()
        };
        reviewed_with(flow, posted, read);
    }

    fn sent_after(posted: bool, text: String, fail: fn(&Hub)) -> (Flow, String) {
        let flow = started_while_ci_pending();
        reviewed(&flow, posted, text);
        fail(&flow.hub);
        assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 });
        let body = last_send_body(&flow.rig);
        (flow, body)
    }

    fn without_findings(fail: fn(&Hub)) -> String {
        let flow = started_while_ci_pending();
        fail(&flow.hub);
        assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 });
        last_send_body(&flow.rig)
    }

    fn interrupted_after_the_drop(text: String, fail: fn(&Hub)) -> Flow {
        let flow = started_while_ci_pending();
        reviewed(&flow, true, text);
        fail(&flow.hub);
        flow.rig.worker.on_end_sessions(Err(lost()));
        flow.rig.worker.on_end_sessions(Err(lost()));
        assert_eq!(flow.go(), GateStep::NotReady);
        assert!(has_step(&flow.rig, &flow.run, "review-dropped 2"));
        assert!(!has_step(&flow.rig, &flow.run, "gate-sending 1 "));
        flow
    }

    fn reviewing_the_next_push(flow: &mut Flow) {
        reviewing_push(flow, 2, MOVED);
    }

    fn reviewing_push(flow: &mut Flow, attempt: u32, sha: &str) {
        let k = 2 * attempt - 1;
        let turn = u64::from(attempt);
        flow.hub.set_head(sha);
        flow.hub.set_tip(BRANCH, sha);
        flow.hub.set_mergeable("MERGEABLE");
        pending_on(&flow.hub, sha);
        flow.head = sha.into();
        done_again(&mut flow.rig, &flow.run, turn);
        flow.rig.worker.on_create(Ok(gate_ws(k)));
        flow.rig.worker.on_start_session(Ok(gsession(k)));
        assert_eq!(flow.go(), GateStep::Running);
        view_at(
            &mut flow.rig,
            &flow.run,
            SessionState::Idle,
            Some((k, SessionState::Finished)),
            None,
            turn,
        );
        flow.rig
            .worker
            .on_factory_file(Ok(receipt_on(PASSING, sha)));
        assert_eq!(flow.go(), GateStep::Running);
        assert_eq!(flow.go(), GateStep::Running);
        assert!(has_step(
            &flow.rig,
            &flow.run,
            &format!("review-session-started {}", k + 1)
        ));
    }

    fn red_on_the_next_push(hub: &Hub) {
        hub.set_runs(
            MOVED,
            &[
                ("lint", "completed", Some("success"), ACTIONS_APP_ID),
                ("test", "completed", Some("failure"), ACTIONS_APP_ID),
            ],
        );
    }

    #[test]
    fn red_checks_go_back_with_the_findings_the_dropped_review_posted() {
        let (_, body) = sent_after(true, open_round(), red);
        let today = without_findings(red);
        assert!(today.contains("Check: test"), "{today}");
        assert!(
            body.starts_with(&format!("{today}\n\nreview-gate ")),
            "{body}"
        );
        assert!(body.contains("round 1"), "{body}");
        assert!(body.contains("3/5"), "{body}");
        assert!(
            body.contains("https://github.com/rawphp/softfac/pull/12#issuecomment-77"),
            "{body}"
        );
        assert!(body.ends_with(&format!("\n\n{F1}")), "{body}");
    }

    #[test]
    fn a_merge_conflict_goes_back_with_the_findings_the_dropped_review_posted() {
        let (flow, body) = sent_after(true, open_round(), conflicting);
        let today = without_findings(conflicting);
        assert!(today.contains("conflict"), "{today}");
        assert!(
            body.starts_with(&format!("{today}\n\nreview-gate ")),
            "{body}"
        );
        assert!(body.ends_with(&format!("\n\n{F1}")), "{body}");
        assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 conflict"));
        let tally = Log::read(&flow.rig.events(&flow.run)).tally(2);
        assert_eq!(tally.review_rounds, 0);
    }

    #[test]
    fn the_findings_are_read_from_the_ledger_after_a_restart() {
        for fail in [red as fn(&Hub), conflicting] {
            let flow = interrupted_after_the_drop(open_round(), fail);
            for _ in 0..4 {
                flow.rig.worker.on_review_read(Err(lost()));
                flow.rig.worker.on_factory_file(Err(lost()));
            }
            assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 });
            let body = last_send_body(&flow.rig);
            assert!(body.ends_with(&format!("\n\n{F1}")), "{body}");
        }
    }

    #[test]
    fn the_result_is_on_record_before_the_round_it_holds() {
        let (flow, _) = sent_after(true, open_round(), red);
        let events = flow.rig.events(&flow.run);
        let text = events
            .iter()
            .position(|event| {
                event.event == "gate_cleanup_failed" && event.data.to_string().contains(F1)
            })
            .expect("the result is on record");
        let saved = events
            .iter()
            .position(|event| {
                event.data["step"]
                    .as_str()
                    .is_some_and(|step| step.starts_with("review-saved 2 "))
            })
            .expect("the round is saved");
        assert!(text < saved, "{text} {saved}");
    }

    #[test]
    fn a_dropped_review_with_nothing_to_send_leaves_the_message_as_it_was() {
        let other = open_round().replace(HEAD, &"9".repeat(40));
        let listed =
            result(0, "done", 1, (0, 0)).replace("last: ", &format!("finding: {F1}\nlast: "));
        let unlisted = open_round().replace(&format!("finding: {F1}\n"), "");
        for fail in [red as fn(&Hub), conflicting] {
            let today = without_findings(fail);
            for (why, posted, text, saved) in [
                ("not posted", false, open_round(), false),
                ("done", true, result(0, "done", 1, (0, 0)), true),
                ("done with a finding line", true, listed.clone(), true),
                ("open with no finding line", true, unlisted.clone(), true),
                ("another commit", true, other.clone(), false),
            ] {
                let (flow, body) = sent_after(posted, text, fail);
                assert_eq!(body, today, "{why}");
                assert_eq!(
                    has_step(&flow.rig, &flow.run, "review-saved 2 "),
                    saved,
                    "{why}"
                );
            }
        }
    }

    fn conflict_message(flow: &Flow, attempt: u32) -> String {
        let ctx = flow.rig.ctx();
        let seen = read_progress(&flow.rig.events(&flow.run));
        let gate = Gate::of_the_ledger(&ctx, &flow.run, &seen)
            .unwrap()
            .expect("the run has a gate");
        let (seen, log) = gate.fresh().unwrap();
        let pull = ctx
            .tracker()
            .unwrap()
            .pull_request(ctx.repo(), 12)
            .unwrap()
            .expect("the pull request is there");
        gate.failure_message(&seen, &log, attempt, Kind::Conflict, &pull, None)
            .unwrap()
            .body
            .unwrap()
    }

    #[test]
    fn only_a_round_dropped_on_this_attempt_and_commit_goes_back() {
        let today = without_findings(conflicting);
        let flow = interrupted_after_the_drop(open_round(), conflicting);
        assert!(conflict_message(&flow, 1).ends_with(&format!("\n\n{F1}")));
        assert_eq!(conflict_message(&flow, 2), today, "another attempt");

        flow.hub.set_head(MOVED);
        assert_eq!(
            conflict_message(&flow, 1),
            format!("{today}\n\n{CONFIG_DIFFERS}"),
            "another commit"
        );

        flow.hub.set_head(HEAD);
        assert!(conflict_message(&flow, 1).ends_with(&format!("\n\n{F1}")));
        flow.rig.step(&flow.run, "gate-ended 2 10");
        assert_eq!(conflict_message(&flow, 1), today, "a review that ended");
    }

    #[test]
    fn a_round_an_earlier_attempt_dropped_is_not_sent_again() {
        let second = |text: Option<String>| {
            let mut flow = started_while_ci_pending();
            if let Some(text) = text {
                reviewed(&flow, true, text);
            }
            red(&flow.hub);
            assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 });
            reviewing_the_next_push(&mut flow);
            red_on_the_next_push(&flow.hub);
            assert_eq!(flow.go(), GateStep::SentBack { attempt: 2 });
            last_send_body(&flow.rig)
        };
        let body = second(Some(open_round()));
        assert!(body.contains("Check: test"), "{body}");
        assert_eq!(body, second(None));
    }

    #[test]
    fn the_dropped_round_is_neither_spent_nor_the_round_the_next_one_is_measured_against() {
        let (mut flow, body) = sent_after(true, open_round(), red);
        assert!(body.contains(F1), "{body}");
        assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 checks"));
        let tally = Log::read(&flow.rig.events(&flow.run)).tally(2);
        assert_eq!(tally.gate_retries, 1);
        assert_eq!(tally.review_rounds, 0);

        reviewing_the_next_push(&mut flow);
        flow.rig.worker.on_review_state(Ok(ReviewState::Done));
        flow.rig.worker.on_factory_file(Ok(FileRead {
            head: MOVED.into(),
            text: Some(
                result(10, "open", 2, (1, 0))
                    .replace("F2", "F1")
                    .replace(HEAD, MOVED),
            ),
            ..FileRead::default()
        }));
        assert_eq!(flow.go(), GateStep::SentBack { attempt: 2 });
        assert!(has_step(&flow.rig, &flow.run, "gate-failing 2 review"));
        let tally = Log::read(&flow.rig.events(&flow.run)).tally(3);
        assert_eq!(tally.gate_retries, 1);
        assert_eq!(tally.review_rounds, 1);
    }

    #[test]
    fn a_secret_held_after_the_result_was_recorded_is_hidden_in_the_findings() {
        let mut flow = interrupted_after_the_drop(
            open_round().replace("mend it", &format!("mend it {SECRET}")),
            red,
        );
        let hider: Hider = Arc::new(|text: &str| text.replace(SECRET, "***"));
        flow.rig.tracker = Hiding::new(flow.hub.clone(), hider).with_poster(Arc::new(|| {
            Ok(Poster {
                login: "softfac".into(),
                token: "a-token".into(),
            })
        }));
        assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 });
        let body = last_send_body(&flow.rig);
        assert!(!body.contains(SECRET), "{body}");
        assert!(body.ends_with(&format!("\n\n{F1} ***")), "{body}");
    }

    #[test]
    fn a_stopped_review_that_changed_its_workspace_sends_no_findings_and_its_round_is_saved() {
        let clean = || FileRead {
            head: HEAD.into(),
            text: Some(open_round()),
            ..FileRead::default()
        };
        for fail in [red as fn(&Hub), conflicting] {
            let today = without_findings(fail);
            for (why, read, trusted) in [
                (
                    "a changed file",
                    FileRead {
                        status: vec!["src/a.rs".into()],
                        ..clean()
                    },
                    false,
                ),
                (
                    "a moved head",
                    FileRead {
                        head: MOVED.into(),
                        ..clean()
                    },
                    false,
                ),
                (
                    "only its own report",
                    FileRead {
                        status: vec![".factory/review-result.txt".into()],
                        ..clean()
                    },
                    true,
                ),
            ] {
                let flow = started_while_ci_pending();
                reviewed_with(&flow, true, read);
                fail(&flow.hub);
                assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 }, "{why}");
                let body = last_send_body(&flow.rig);
                assert_eq!(body.contains(F1), trusted, "{why} {body}");
                assert_eq!(body == today, !trusted, "{why} {body}");
                assert!(has_step(&flow.rig, &flow.run, "review-dropped 2"), "{why}");
                assert!(has_step(&flow.rig, &flow.run, "review-saved 2 "), "{why}");
                assert_eq!(
                    flow.rig
                        .events(&flow.run)
                        .iter()
                        .any(|event| event.data.to_string().contains(F1)),
                    trusted,
                    "{why}"
                );
            }
        }
    }

    #[test]
    fn a_round_whose_findings_were_kept_back_is_the_one_the_next_review_names() {
        for fail in [red_on_the_next_push as fn(&Hub), conflicting] {
            for (head, status) in [(MOVED, vec!["src/a.rs".to_owned()]), (THIRD, vec![])] {
                let mut flow = started_while_ci_pending();
                assert_eq!(
                    flow.finishes(ReviewState::Done, Some(open_round())),
                    GateStep::SentBack { attempt: 1 }
                );
                reviewing_the_next_push(&mut flow);
                let second = result(10, "open", 2, (1, 0)).replace(HEAD, MOVED);
                reviewed_with(
                    &flow,
                    true,
                    FileRead {
                        head: head.into(),
                        status,
                        text: Some(second),
                        ..FileRead::default()
                    },
                );
                fail(&flow.hub);
                assert_eq!(flow.go(), GateStep::SentBack { attempt: 2 });
                assert!(!last_send_body(&flow.rig).contains("F2 | "));

                reviewing_push(&mut flow, 3, THIRD);
                let named = format!("review-gate-state: round 2 head {MOVED} settled 0\n");
                let third = result_with_state(0, "done", 3, (0, 0), &named);
                let step = flow.finishes(ReviewState::Done, Some(third));
                assert_eq!(
                    step,
                    GateStep::ChecksPending,
                    "{:?}",
                    flow.rig.steps(&flow.run)
                );
                assert!(has_step(&flow.rig, &flow.run, "review-passed 6"));
            }
        }
    }

    #[test]
    fn the_failure_waits_until_the_secret_store_can_be_read() {
        for fail in [red as fn(&Hub), conflicting] {
            let mut flow = interrupted_after_the_drop(open_round(), fail);
            let unreadable = Arc::new(AtomicBool::new(true));
            let read = unreadable.clone();
            let hider: Hider = Arc::new(move |text: &str| {
                if text.contains(F1) && read.load(Ordering::SeqCst) {
                    crate::secrets::HIDDEN_UNREADABLE.to_owned()
                } else {
                    text.to_owned()
                }
            });
            flow.rig.tracker = Hiding::new(flow.hub.clone(), hider).with_poster(Arc::new(|| {
                Ok(Poster {
                    login: "softfac".into(),
                    token: "a-token".into(),
                })
            }));
            let sent = sends(&flow.rig).len();
            for _ in 0..2 {
                match try_go(&flow.rig, &flow.run) {
                    Err(RunError::Invalid(why)) => {
                        assert!(why.ends_with("the secret store could not be read"), "{why}");
                    }
                    other => panic!("{other:?}"),
                }
                assert_eq!(sends(&flow.rig).len(), sent);
                assert!(!has_step(&flow.rig, &flow.run, "gate-sending 1 "));
            }

            unreadable.store(false, Ordering::SeqCst);
            assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 });
            assert_eq!(sends(&flow.rig).len(), sent + 1);
            let body = last_send_body(&flow.rig);
            assert!(body.ends_with(&format!("\n\n{F1}")), "{body}");
        }
    }

    #[test]
    fn the_config_note_stays_last_after_the_findings() {
        let flow = started_while_ci_pending();
        reviewed(&flow, true, open_round());
        flow.hub.set_file(HEAD, "factory:\n  gate:\n    - true\n");
        red(&flow.hub);
        assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 });
        let body = last_send_body(&flow.rig);
        assert!(
            body.ends_with(&format!("\n\n{F1}\n\n{CONFIG_DIFFERS}")),
            "{body}"
        );
    }

    #[test]
    fn findings_longer_than_the_room_left_are_counted_and_the_failure_is_kept() {
        let long: String = (1..=6)
            .map(|n| {
                format!(
                    "finding: F{n} | blocker | src/a.rs:{n} | {} | fix: mend\n",
                    "x".repeat(120)
                )
            })
            .collect();
        for (fail, kind) in [(red as fn(&Hub), "checks"), (conflicting, "conflict")] {
            let today = without_findings(fail).replace(
                &messages::merge_conflict_text("main", &[]),
                &messages::merge_conflict_text_for(messages::Reader::Launch, "main", &[]),
            );
            let mut flow = started_while_ci_pending();
            reviewed(
                &flow,
                true,
                open_round().replace(&format!("finding: {F1}\n"), &long),
            );
            fail(&flow.hub);
            view_at(
                &mut flow.rig,
                &flow.run,
                SessionState::Finished,
                None,
                None,
                1,
            );
            assert_eq!(flow.go(), GateStep::Resuming { attempt: 1 });
            assert!(has_step(
                &flow.rig,
                &flow.run,
                &format!("gate-failing 1 {kind}")
            ));
            let owed = |room: usize| {
                crate::factory::runs::gating::owed_failure(
                    &flow.rig.ctx(),
                    &flow.run,
                    &flow.rig.events(&flow.run),
                    room,
                )
                .unwrap()
                .expect("the failure is owed")
                .body
                .unwrap()
            };
            let all = owed(BODY_LIMIT);
            assert!(all.starts_with(&format!("{today}\n\n")), "{all}");
            assert!(all.contains("\nF6 "), "{all}");
            let room = all.len() - 200;
            let cut = owed(room);
            assert!(cut.len() <= room, "{} > {room}", cut.len());
            assert!(cut.starts_with(&format!("{today}\n\n")), "{cut}");
            assert!(cut.contains("\nF1 "), "{cut}");
            assert!(!cut.contains("\nF6 "), "{cut}");
            assert!(cut.ends_with(" more"), "{cut}");
            assert_eq!(owed(today.len()), today);
        }
    }
}

#[test]
fn review_could_not_run_exhausts_while_ci_pending() {
    let mut flow = started_while_ci_pending();
    let mut step = GateStep::Running;
    for _ in 0..40 {
        step = flow.finishes(ReviewState::Lost, None);
        if matches!(step, GateStep::Stuck { .. }) {
            break;
        }
        while matches!(step, GateStep::BackingOff { .. }) {
            step = flow.go();
        }
        if matches!(step, GateStep::Stuck { .. }) {
            break;
        }
        step = flow.go();
    }
    assert_stuck(
        &flow.rig,
        &flow.run,
        &step,
        "review-could-not-run",
        "the review could not run",
    );
    assert_eq!(
        step_count(&flow.rig, &flow.run, "review-could-not-run 1 "),
        5
    );
    assert!(!ready(&flow));
    let events = flow.rig.events(&flow.run);
    let tally = Log::read(&events).tally(1);
    assert_eq!(tally.gate_retries, 0);
    assert_eq!(tally.review_rounds, 0);
}

#[test]
fn mergeable_conflicting_during_running_review_stops_review_and_sends_back_conflict() {
    let flow = started_while_ci_pending();
    let ends_before = end_sessions_count(&flow.rig, gate_ws(1));
    flow.hub.set_mergeable("CONFLICTING");

    assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 });
    assert!(has_step(&flow.rig, &flow.run, "review-dropped 2"));
    assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 conflict"));
    assert!(end_sessions_count(&flow.rig, gate_ws(1)) > ends_before);
    assert!(archived(&flow.rig).contains(&gate_ws(1)));
    assert!(!gate_holds_slot(&flow.rig.events(&flow.run)));
    let events = flow.rig.events(&flow.run);
    let tally = Log::read(&events).tally(2);
    assert_eq!(tally.gate_retries, 1);
    assert_eq!(tally.review_rounds, 0);
}

#[test]
fn review_gate_and_gate_in_ci_toggled_off_mid_review_drops_held_review() {
    let mut flow = started_while_ci_pending();
    flow.rig.config.review_gate = false;
    green(&flow.hub);
    assert_eq!(flow.go(), GateStep::Passed { pr: 12 });
    assert!(has_step(&flow.rig, &flow.run, "review-dropped 2"));
    assert!(archived(&flow.rig).contains(&gate_ws(1)));
    assert!(ready(&flow));

    let mut both = started_while_ci_pending();
    both.rig.config.review_gate = false;
    both.rig.config.gate_in_ci = false;
    both.rig.worker.on_create(Ok(gate_ws(3)));
    assert_eq!(both.go(), GateStep::Running);
    assert!(has_step(&both.rig, &both.run, "review-dropped 2"));
    assert!(archived(&both.rig).contains(&gate_ws(1)));
    assert!(has_step(&both.rig, &both.run, "gate-requested 1 3 "));
}

#[test]
fn idle_gate_session_transitions_through_not_ready_to_review_start() {
    let mut flow = Flow::ci();
    pending(&flow.hub);
    placed(&mut flow.rig, &flow.run, 1);
    idle(&mut flow.rig, &flow.run, 1);
    flow.rig.worker.on_factory_file(Ok(receipt(PASSING)));
    assert_eq!(flow.go(), GateStep::NotReady);
    assert!(has_step(&flow.rig, &flow.run, "gate-receipt-passed 1"));
    assert!(!has_step(
        &flow.rig,
        &flow.run,
        "review-session-requested 1 "
    ));

    flow.show(SessionState::Finished);
    assert_eq!(flow.go(), GateStep::Running);
    assert!(has_step(
        &flow.rig,
        &flow.run,
        "review-session-requested 1 "
    ));
    assert_eq!(flow.go(), GateStep::Running);
    assert!(has_step(&flow.rig, &flow.run, "review-session-started "));
    assert_eq!(flow.rig.worker.review_starts().len(), 1);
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

fn attempt_2_passed_ci_then_ruling_2_wrong() -> Flow {
    let mut flow = started_while_ci_pending();
    assert_eq!(
        flow.finishes(ReviewState::Done, Some(result(10, "open", 1, (1, 0)))),
        GateStep::SentBack { attempt: 1 }
    );
    flow.rig.step(
        &flow.run,
        &format!(
            "ruling-requested 1 {HEAD} {} F1",
            Target::Machine(machine())
        ),
    );
    flow.rig.step(
        &flow.run,
        r#"ruling-saved 1 https://github.com/rawphp/softfac/pull/12#issuecomment-88 [{"id":"F1","ruling":"wrong","reason":"already covered"}]"#,
    );
    flow.hub.set_tip(BRANCH, HEAD);
    done_again(&mut flow.rig, &flow.run, 2);

    assert_eq!(flow.go(), GateStep::Running);
    assert!(has_step(&flow.rig, &flow.run, "ci-waiting 2 "));
    flow.rig.worker.on_create(Ok(gate_ws(3)));
    assert_eq!(flow.go(), GateStep::Running);
    assert_eq!(flow.go(), GateStep::Running);
    assert!(has_step(&flow.rig, &flow.run, "review-session-started 4"));

    green(&flow.hub);
    flow.rig.worker.on_review_state(Ok(ReviewState::Running));
    assert_eq!(flow.go(), GateStep::Running);
    assert!(has_step(&flow.rig, &flow.run, "gate-passed "));

    let state = format!("review-gate-state: round 1 head {HEAD} settled 1\n");
    let open_text = result_with_state(10, "open", 2, (1, 0), &state);
    flow.rig.worker.on_review_state(Ok(ReviewState::Done));
    flow.rig.worker.on_factory_file(Ok(FileRead {
        head: HEAD.into(),
        text: Some(open_text),
        ..FileRead::default()
    }));
    assert_eq!(flow.go(), GateStep::SentBack { attempt: 2 });

    flow.rig.step(
        &flow.run,
        &format!(
            "ruling-requested 2 {HEAD} {} F2",
            Target::Machine(machine())
        ),
    );
    flow.rig.step(
        &flow.run,
        r#"ruling-saved 2 https://github.com/rawphp/softfac/pull/12#issuecomment-89 [{"id":"F2","ruling":"wrong","reason":"already covered"}]"#,
    );
    done_again(&mut flow.rig, &flow.run, 3);
    flow
}

fn finish_ruled_attempt_3(flow: &mut Flow) {
    assert!(has_step(
        &flow.rig,
        &flow.run,
        &format!("ruling-gate-requested 3 5 {HEAD} ")
    ));
    assert!(!has_step(&flow.rig, &flow.run, "ci-waiting 3 "));
    let events = flow.rig.events(&flow.run);
    assert!(read_progress(&events).passed_attempts.contains(&3));

    flow.rig.worker.on_create(Ok(gate_ws(5)));
    assert_eq!(flow.go(), GateStep::Running);
    assert!(has_step(
        &flow.rig,
        &flow.run,
        &format!("review-session-requested 3 6 {HEAD} ")
    ));
    assert_eq!(flow.go(), GateStep::Running);
    assert!(has_step(&flow.rig, &flow.run, "review-session-started 6"));

    let state = format!("review-gate-state: round 2 head {HEAD} settled 1\n");
    let pass_text = result_with_state(0, "done", 3, (0, 0), &state);
    flow.rig.worker.on_review_state(Ok(ReviewState::Done));
    flow.posts_pass();
    flow.rig.worker.on_factory_file(Ok(FileRead {
        head: HEAD.into(),
        text: Some(pass_text),
        ..FileRead::default()
    }));
    assert_eq!(flow.go(), GateStep::Passed { pr: 12 });
    assert!(has_step(&flow.rig, &flow.run, "review-passed 6"));
    assert!(has_step(&flow.rig, &flow.run, "gate-ready-marked 3"));
    assert!(!has_step(&flow.rig, &flow.run, "ci-waiting 3 "));
    assert!(ready(flow));
    assert!(
        flow.rig
            .sim
            .comments()
            .iter()
            .any(|c| c.contains("**Factory gate: passed**")
                && c.contains("review-gate: round 3, 5/5")),
        "{:?}",
        flow.rig.sim.comments()
    );
}

#[test]
fn chained_ruling_reuses_intermediate_ci_pass_to_ready() {
    let mut flow = attempt_2_passed_ci_then_ruling_2_wrong();
    assert_eq!(flow.go(), GateStep::Running);
    finish_ruled_attempt_3(&mut flow);
}

#[test]
fn chained_ruling_interrupted_after_ruling_gate_requested_reuses_intermediate_ci_pass() {
    let mut flow = attempt_2_passed_ci_then_ruling_2_wrong();
    flow.rig
        .ctx()
        .record(
            &flow.run,
            Event::StepChanged {
                step: Step::RulingGateRequested {
                    attempt: 3,
                    k: 5,
                    head: HEAD.into(),
                    target: Target::Machine(machine()).to_string(),
                    from: 2,
                }
                .to_string(),
            },
            &Cause::new(CauseStep::Gate, "ruling-gate-requested").attempt(3),
        )
        .unwrap();
    assert_eq!(flow.go(), GateStep::Running);
    finish_ruled_attempt_3(&mut flow);
}

#[test]
fn toggling_gate_in_ci_off_after_ruled_ci_waiting_transitions_to_local_without_looping() {
    let mut flow = started_while_ci_pending();
    assert_eq!(
        flow.finishes(ReviewState::Done, Some(result(10, "open", 1, (1, 0)))),
        GateStep::SentBack { attempt: 1 }
    );
    flow.rig.step(
        &flow.run,
        &format!(
            "ruling-requested 1 {HEAD} {} F1",
            Target::Machine(machine())
        ),
    );
    flow.rig.step(
        &flow.run,
        r#"ruling-saved 1 https://github.com/rawphp/softfac/pull/12#issuecomment-88 [{"id":"F1","ruling":"wrong","reason":"already covered"}]"#,
    );
    flow.hub.set_tip(BRANCH, HEAD);
    done_again(&mut flow.rig, &flow.run, 2);

    assert_eq!(flow.go(), GateStep::Running);
    assert!(has_step(
        &flow.rig,
        &flow.run,
        &format!("ruling-gate-requested 2 3 {HEAD} ")
    ));
    assert_eq!(step_count(&flow.rig, &flow.run, "ci-waiting 2 "), 1);

    flow.rig.config.gate_in_ci = false;
    flow.rig.worker.on_create(Ok(gate_ws(4)));
    for _ in 0..6 {
        let step = flow.go();
        if has_step(&flow.rig, &flow.run, "gate-requested 2 ") {
            assert_eq!(step, GateStep::Running);
            break;
        }
        assert_eq!(step, GateStep::NotReady);
    }
    assert_eq!(step_count(&flow.rig, &flow.run, "gate-requested 2 "), 1);
    assert_eq!(step_count(&flow.rig, &flow.run, "ci-waiting 2 "), 1);

    assert_eq!(flow.go(), GateStep::Running);
    assert_eq!(step_count(&flow.rig, &flow.run, "gate-requested 2 "), 1);
    assert_eq!(step_count(&flow.rig, &flow.run, "ci-waiting 2 "), 1);

    super::gate_sessions::local_gate_session::show_local(
        &mut flow.rig,
        &flow.run,
        &[exited(4, 0)],
        None,
    );
    flow.rig.worker.on_tail(Ok("$ cargo test\nok\n".into()));
    flow.rig.worker.on_create(Ok(gate_ws(5)));
    flow.rig.worker.on_start_session(Ok(gsession(5)));
    assert_eq!(flow.go(), GateStep::Running);
    assert!(has_step(&flow.rig, &flow.run, "gate-ended 4 0"));
    assert!(has_step(
        &flow.rig,
        &flow.run,
        "gate-session-requested 2 5 "
    ));

    super::gate_sessions::local_gate_session::show_local(
        &mut flow.rig,
        &flow.run,
        &[],
        Some((5, SessionState::Finished)),
    );
    flow.rig.worker.on_factory_file(Ok(receipt(PASSING)));
    assert_eq!(flow.go(), GateStep::Running);
    assert!(has_step(&flow.rig, &flow.run, "gate-receipt-passed 5"));
    assert!(has_step(
        &flow.rig,
        &flow.run,
        &format!("gate-passed {HEAD} ")
    ));

    assert_eq!(flow.go(), GateStep::Running);
    assert!(has_step(
        &flow.rig,
        &flow.run,
        "review-session-requested 2 6 "
    ));
    assert_eq!(flow.go(), GateStep::Running);
    assert!(has_step(&flow.rig, &flow.run, "review-session-started 6"));

    assert_eq!(
        flow.finishes(ReviewState::Done, Some(result(0, "done", 2, (0, 0)))),
        GateStep::Passed { pr: 12 }
    );
    assert!(ready(&flow));
    assert_eq!(step_count(&flow.rig, &flow.run, "ci-waiting 2 "), 1);
}

#[test]
fn red_ci_during_parallel_review_while_builder_unreachable_persists_across_rerun() {
    for mode in ["pending", "green"] {
        let mut flow = started_while_ci_pending();
        view_at(
            &mut flow.rig,
            &flow.run,
            SessionState::Unreachable,
            None,
            None,
            1,
        );
        red(&flow.hub);
        assert_eq!(flow.go(), GateStep::NotReady, "{mode}");

        match mode {
            "pending" => pending(&flow.hub),
            "green" => green(&flow.hub),
            _ => unreachable!(),
        }
        assert_eq!(flow.go(), GateStep::NotReady, "{mode}");
        assert_eq!(flow.rig.worker.review_starts().len(), 1, "{mode}");

        view_at(&mut flow.rig, &flow.run, SessionState::Idle, None, None, 1);
        assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 }, "{mode}");
        assert!(
            has_step(&flow.rig, &flow.run, "gate-failing 1 checks"),
            "{mode}"
        );
        assert!(!ready(&flow), "{mode}");
        assert_eq!(flow.rig.worker.review_starts().len(), 1, "{mode}");
        let events = flow.rig.events(&flow.run);
        let tally = Log::read(&events).tally(2);
        assert_eq!(tally.gate_retries, 1, "{mode}");
        assert_eq!(tally.review_rounds, 0, "{mode}");
    }
}

#[test]
fn red_ci_on_reread_while_builder_working_persists_across_rerun() {
    for mode in ["pending", "green"] {
        let mut flow = started_while_ci_pending();
        green(&flow.hub);
        flow.rig.worker.on_review_state(Ok(ReviewState::Running));
        assert_eq!(flow.go(), GateStep::Running, "{mode}");
        assert!(has_step(&flow.rig, &flow.run, "gate-passed "), "{mode}");

        red(&flow.hub);
        flow.posts_pass();
        flow.rig.worker.on_review_state(Ok(ReviewState::Done));
        flow.rig.worker.on_factory_file(Ok(FileRead {
            head: HEAD.into(),
            text: Some(result(0, "done", 1, (0, 0))),
            ..FileRead::default()
        }));
        view_at(
            &mut flow.rig,
            &flow.run,
            SessionState::Working,
            None,
            None,
            1,
        );
        assert_eq!(flow.go(), GateStep::NotReady, "{mode}");

        match mode {
            "pending" => pending(&flow.hub),
            "green" => green(&flow.hub),
            _ => unreachable!(),
        }
        assert_eq!(flow.go(), GateStep::NotReady, "{mode}");
        assert_eq!(flow.rig.worker.review_starts().len(), 1, "{mode}");

        view_at(&mut flow.rig, &flow.run, SessionState::Idle, None, None, 1);
        assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 }, "{mode}");
        assert!(
            has_step(&flow.rig, &flow.run, "gate-failing 1 checks"),
            "{mode}"
        );
        assert!(!ready(&flow), "{mode}");
        assert_eq!(flow.rig.worker.review_starts().len(), 1, "{mode}");
        let events = flow.rig.events(&flow.run);
        let tally = Log::read(&events).tally(2);
        assert_eq!(tally.gate_retries, 1, "{mode}");
        assert_eq!(tally.review_rounds, 0, "{mode}");
    }
}
