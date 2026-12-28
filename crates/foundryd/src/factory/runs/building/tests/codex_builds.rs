use super::*;
use crate::factory::ledger::steps::SERVER_ERROR_RETRIES;
use crate::factory::runs::recorded_decision;
use crate::factory::runs::testing::ON_CODEX;

fn failed_turn(kind: &str) -> TurnText {
    TurnText {
        message: "the model request failed".into(),
        question: None,
        api_error: Some(kind.into()),
    }
}

fn on_codex() -> (Rig, RunId, Arc<AtomicU64>) {
    let (rig, run, cell) = timed_built();
    rig.step(&run, ON_CODEX);
    (rig, run, cell)
}

fn failed(rig: &mut Rig, run: &RunId, turn: u64, kind: &str) -> BuildStep {
    show(rig, SessionState::Idle, turn, turn);
    rig.worker.on_turn(Ok(failed_turn(kind)));
    pass(rig, run)
}

fn ended_on(rig: &Rig, run: &RunId) -> (String, Option<String>) {
    let decision = recorded_decision(run, &rig.ctx().seen(run).unwrap())
        .unwrap()
        .expect("a stuck-stop decision");
    (decision.code.as_str().to_owned(), decision.stop.api_error)
}

fn starts(rig: &Rig) -> usize {
    rig.worker
        .calls()
        .iter()
        .filter(|call| matches!(call, Call::StartSession { .. }))
        .count()
}

#[test]
fn a_server_error_is_retried_in_the_same_codex_session_and_then_ends_the_run() {
    let (mut rig, run, cell) = on_codex();
    let started = starts(&rig);
    let retries = u64::from(SERVER_ERROR_RETRIES);
    for turn in 1..=retries {
        clock_to(&cell, turn * 1000 * MINUTE);
        assert_eq!(
            failed(&mut rig, &run, turn, "server_error"),
            BuildStep::Running
        );
        clock_to(&cell, turn * 1000 * MINUTE + 60 * MINUTE);
        rig.worker.on_turn(Ok(failed_turn("server_error")));
        assert_eq!(pass(&rig, &run), BuildStep::Running);
        assert_eq!(sends(&rig).len() as u64, turn);
    }
    assert!(sends(&rig).iter().all(|call| matches!(
        call,
        Call::Send { session: to, .. } if *to == session()
    )));
    let step = failed(&mut rig, &run, retries + 1, "server_error");
    assert!(matches!(step, BuildStep::Stuck { .. }), "{step:?}");
    assert_eq!(
        ended_on(&rig, &run),
        (
            "session-api-error".to_owned(),
            Some("server_error".to_owned())
        )
    );
    assert_eq!(sends(&rig).len() as u64, retries);
    assert_eq!(starts(&rig), started);
}

#[test]
fn any_other_failed_call_ends_a_codex_run_at_once_and_starts_nothing_again() {
    for kind in [
        "authentication_failed",
        "billing_error",
        "rate_limit",
        "unknown",
    ] {
        let (mut rig, run, _) = on_codex();
        let started = starts(&rig);
        let step = failed(&mut rig, &run, 1, kind);
        assert!(matches!(step, BuildStep::Stuck { .. }), "{kind}: {step:?}");
        assert_eq!(
            ended_on(&rig, &run),
            ("session-api-error".to_owned(), Some(kind.to_owned()))
        );
        assert!(sends(&rig).is_empty(), "{kind}");
        assert_eq!(starts(&rig), started, "{kind}");
    }
}
