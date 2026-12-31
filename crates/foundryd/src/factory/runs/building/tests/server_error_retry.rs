use super::*;
use crate::factory::ledger::list::holds_slot;

const CUT: &str = "API Error: The response stopped arriving. The response above may be incomplete.";
const WORDS: &str = "The last turn was cut off by an API error, so its response may be incomplete. Carry on from where it stopped, and end with a result line.";
const WAITS: [u64; 12] = [0, 1, 2, 5, 10, 20, 40, 60, 60, 60, 60, 60];

fn failed_turn() -> TurnText {
    TurnText {
        message: CUT.into(),
        question: None,
        api_error: Some("server_error".into()),
    }
}

fn retry_sent(prompts: u64) -> Call {
    Call::Send {
        session: session(),
        message: messages::server_error_retry(),
        only_if_prompts: Some(prompts),
    }
}

fn holding(rig: &Rig, run: &RunId) -> bool {
    rig.ctx()
        .ledger
        .runs(REPO)
        .unwrap()
        .iter()
        .any(|info| &info.id == run && holds_slot(info))
}

fn read_failed(rig: &Rig, run: &RunId) -> BuildStep {
    rig.worker.on_turn(Ok(failed_turn()));
    advance(&rig.ctx(), run).unwrap()
}

fn fail(rig: &mut Rig, run: &RunId, n: u64) -> BuildStep {
    show(rig, SessionState::Idle, n, n);
    read_failed(rig, run)
}

fn retry_steps(rig: &Rig, run: &RunId) -> Vec<String> {
    rig.steps(run)
        .into_iter()
        .filter(|step| step.starts_with("server-error-retry "))
        .collect()
}

fn went_on(rig: &Rig, run: &RunId) {
    assert!(
        !rig.names(run)
            .iter()
            .any(|name| name == "stuck" || name == "finished"),
        "{:?}",
        rig.names(run)
    );
    assert!(rig.sim.comments().is_empty());
    assert!(holding(rig, run));
}

fn retried(rig: &mut Rig, run: &RunId, cell: &AtomicU64, t: &mut u64, k: u64) {
    clock_to(cell, *t);
    assert_eq!(fail(rig, run, k), BuildStep::Running);
    let wait = WAITS[usize::try_from(k - 1).unwrap()] * MINUTE;
    if wait > 0 {
        *t += wait;
        clock_to(cell, *t);
        assert_eq!(read_failed(rig, run), BuildStep::Running);
    }
    assert_eq!(
        sends(rig),
        (1..=k).map(retry_sent).collect::<Vec<_>>(),
        "retry {k}"
    );
}

#[test]
fn an_idle_session_whose_turn_ended_on_a_server_error_is_asked_once_to_carry_on() {
    let (mut rig, run) = built();
    assert!(holding(&rig, &run));
    let before = rig.events(&run).len();
    assert_eq!(fail(&mut rig, &run, 1), BuildStep::Running);
    assert_eq!(sends(&rig), vec![retry_sent(1)]);
    let Call::Send { message, .. } = &sends(&rig)[0] else {
        unreachable!()
    };
    assert_eq!(message.line, WORDS);
    assert_eq!(message.body, None);
    assert_eq!(
        steps_after(&rig, &run, before),
        ["server-error-retry 1 of 12 turn 1", "turn-read 1"]
    );
    went_on(&rig, &run);
    assert_eq!(pass(&rig, &run), BuildStep::Running);
    assert_eq!(sends(&rig), vec![retry_sent(1)]);
}

#[test]
fn the_second_retry_in_a_row_waits_one_minute_from_the_line_that_recorded_its_failure() {
    let (mut rig, run, cell) = timed_built();
    clock_to(&cell, 0);
    assert_eq!(fail(&mut rig, &run, 1), BuildStep::Running);
    let failed = 7 * MINUTE;
    clock_to(&cell, failed);
    assert_eq!(fail(&mut rig, &run, 2), BuildStep::Running);
    assert_eq!(sends(&rig), vec![retry_sent(1)]);
    clock_to(&cell, failed + 59_000);
    assert_eq!(read_failed(&rig, &run), BuildStep::Running);
    assert_eq!(sends(&rig), vec![retry_sent(1)]);
    went_on(&rig, &run);
    clock_to(&cell, failed + 60_000);
    assert_eq!(read_failed(&rig, &run), BuildStep::Running);
    assert_eq!(sends(&rig), vec![retry_sent(1), retry_sent(2)]);
    assert_eq!(
        retry_steps(&rig, &run),
        [
            "server-error-retry 1 of 12 turn 1",
            "server-error-retry 2 of 12 turn 2"
        ]
    );
    went_on(&rig, &run);
}

#[test]
fn a_context_built_again_mid_wait_sends_the_retry_once_at_its_time() {
    let (mut rig, run, cell) = timed_built();
    let mut t = 0;
    retried(&mut rig, &run, &cell, &mut t, 1);
    retried(&mut rig, &run, &cell, &mut t, 2);
    clock_to(&cell, t);
    assert_eq!(fail(&mut rig, &run, 3), BuildStep::Running);
    assert_eq!(sends(&rig).len(), 2);
    for at in [t + 1, t + MINUTE, t + 2 * MINUTE - 1] {
        clock_to(&cell, at);
        let ctx = rig.ctx();
        rig.worker.on_turn(Ok(failed_turn()));
        assert_eq!(advance(&ctx, &run).unwrap(), BuildStep::Running);
        assert_eq!(sends(&rig).len(), 2);
    }
    clock_to(&cell, t + 2 * MINUTE);
    let ctx = rig.ctx();
    rig.worker.on_turn(Ok(failed_turn()));
    assert_eq!(advance(&ctx, &run).unwrap(), BuildStep::Running);
    clock_to(&cell, t + 3 * MINUTE);
    assert_eq!(advance(&rig.ctx(), &run).unwrap(), BuildStep::Running);
    assert_eq!(
        sends(&rig),
        vec![retry_sent(1), retry_sent(2), retry_sent(3)]
    );
    assert_eq!(retry_steps(&rig, &run).len(), 3);
}

#[test]
fn a_send_cut_short_before_its_ledger_line_is_not_typed_twice() {
    for delivered in [false, true] {
        let (mut rig, run) = built();
        show(&mut rig, SessionState::Idle, 1, 1);
        rig.worker.on_turn(Ok(failed_turn()));
        rig.worker.on_send(Err(SendRefused::Failed {
            reason: "no answer".into(),
            prompts: Some(1),
        }));
        assert!(advance(&rig.ctx(), &run).is_err());
        rig.worker.on_send(if delivered {
            Err(SendRefused::CountRose { now: 2 })
        } else {
            Ok(1)
        });
        assert_eq!(read_failed(&rig, &run), BuildStep::Running);
        assert_eq!(
            sends(&rig),
            vec![retry_sent(1), retry_sent(1)],
            "delivered {delivered}"
        );
        assert_eq!(
            retry_steps(&rig, &run),
            ["server-error-retry 1 of 12 turn 1"]
        );
        assert_eq!(rig.ctx().seen(&run).unwrap().turn_read, Some(1));
        went_on(&rig, &run);
    }
}

#[test]
fn a_retry_typed_and_not_yet_read_is_not_sent_again() {
    let (mut rig, run) = built();
    rig.step(&run, "server-error-retry 1 of 12 turn 1");
    rig.step(&run, "send-intent server-error-retry 1 1");
    rig.step(&run, "send-typed server-error-retry 1");
    assert_eq!(fail(&mut rig, &run, 1), BuildStep::Running);
    assert!(sends(&rig).is_empty());
    assert_eq!(
        retry_steps(&rig, &run),
        ["server-error-retry 1 of 12 turn 1"]
    );
    assert_eq!(rig.ctx().seen(&run).unwrap().turn_read, Some(1));
    went_on(&rig, &run);
}

#[test]
fn a_turn_with_no_api_error_ends_the_streak() {
    let (mut rig, run, cell) = timed_built();
    clock_to(&cell, 0);
    assert_eq!(fail(&mut rig, &run, 1), BuildStep::Running);
    end_turn(&mut rig, 2, WORKING_MESSAGE);
    assert_eq!(pass(&rig, &run), BuildStep::Reminded);
    assert_eq!(fail(&mut rig, &run, 3), BuildStep::Running);
    assert_eq!(
        sends(&rig),
        vec![retry_sent(1), reminder_sent(2), retry_sent(3)]
    );
    assert_eq!(
        retry_steps(&rig, &run),
        [
            "server-error-retry 1 of 12 turn 1",
            "server-error-retry 1 of 12 turn 3"
        ]
    );
    went_on(&rig, &run);
}

#[test]
fn the_thirteenth_server_error_in_a_row_goes_stuck_after_twelve_retries() {
    let (mut rig, run, cell) = timed_built();
    let mut t = 0;
    for k in 1..=12 {
        retried(&mut rig, &run, &cell, &mut t, k);
        went_on(&rig, &run);
    }
    assert_eq!(t, (6 * 60 + 18) * MINUTE);
    clock_to(&cell, t);
    let step = fail(&mut rig, &run, 13);
    assert_stuck(
        &rig,
        &run,
        &step,
        "session-api-error",
        &messages::output_reason(
            "the build session's model request failed after 12 retries",
            CUT,
        ),
        None,
        Some(CUT),
    );
    assert_eq!(sends(&rig), (1..=12).map(retry_sent).collect::<Vec<_>>());
    assert_eq!(
        retry_steps(&rig, &run),
        (1..=12)
            .map(|k| format!("server-error-retry {k} of 12 turn {k}"))
            .collect::<Vec<_>>()
    );
    assert!(!holding(&rig, &run));
}

#[test]
fn another_kind_of_api_error_after_a_retry_still_goes_stuck_at_once() {
    let (mut rig, run) = built();
    assert_eq!(fail(&mut rig, &run, 1), BuildStep::Running);
    show(&mut rig, SessionState::Idle, 2, 2);
    rig.worker.on_turn(Ok(TurnText {
        message: CUT.into(),
        question: None,
        api_error: Some("unknown".into()),
    }));
    let step = pass(&rig, &run);
    assert_stuck(
        &rig,
        &run,
        &step,
        "session-api-error",
        &messages::output_reason(messages::MODEL_REQUEST_FAILED, CUT),
        None,
        Some(CUT),
    );
    assert_eq!(sends(&rig), vec![retry_sent(1)]);
}

#[test]
fn the_waits_do_not_count_toward_the_time_limit() {
    let (mut rig, run, cell) = timed_built();
    rig.config.limits.minutes = 30;
    let mut t = 0;
    for k in 1..=7 {
        retried(&mut rig, &run, &cell, &mut t, k);
    }
    clock_to(&cell, t);
    assert_eq!(fail(&mut rig, &run, 8), BuildStep::Running);
    clock_to(&cell, t + 60 * MINUTE - 1);
    assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
    assert_eq!(read_failed(&rig, &run), BuildStep::Running);
    assert_eq!(sends(&rig).len(), 7);
    t += 60 * MINUTE;
    clock_to(&cell, t);
    assert_eq!(read_failed(&rig, &run), BuildStep::Running);
    assert_eq!(sends(&rig).len(), 8);
    assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
    clock_to(&cell, t + 30 * MINUTE);
    assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
    clock_to(&cell, t + 31 * MINUTE);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
}

#[test]
fn a_new_session_launched_mid_streak_starts_without_it() {
    let (mut rig, run) = built();
    assert_eq!(fail(&mut rig, &run, 1), BuildStep::Running);
    assert_eq!(fail(&mut rig, &run, 2), BuildStep::Running);
    assert_eq!(sends(&rig), vec![retry_sent(1)]);
    rig.write(&run, launch(Some(BRANCH), None, Some("main")));
    end_turn(&mut rig, 2, WORKING_MESSAGE);
    assert_eq!(pass(&rig, &run), BuildStep::Reminded);
    assert_eq!(sends(&rig), vec![retry_sent(1), reminder_sent(2)]);
    assert_eq!(fail(&mut rig, &run, 3), BuildStep::Running);
    assert_eq!(
        sends(&rig),
        vec![retry_sent(1), reminder_sent(2), retry_sent(3)]
    );
    assert_eq!(
        retry_steps(&rig, &run),
        [
            "server-error-retry 1 of 12 turn 1",
            "server-error-retry 2 of 12 turn 2",
            "server-error-retry 1 of 12 turn 3"
        ]
    );
    went_on(&rig, &run);
}

#[test]
fn a_wait_ends_when_a_new_session_launches() {
    let (mut rig, run, cell) = timed_built();
    rig.config.limits.minutes = 30;
    clock_to(&cell, 0);
    assert_eq!(fail(&mut rig, &run, 1), BuildStep::Running);
    assert_eq!(fail(&mut rig, &run, 2), BuildStep::Running);
    assert_eq!(sends(&rig), vec![retry_sent(1)]);
    rig.write(&run, launch(Some(BRANCH), None, Some("main")));
    clock_to(&cell, 30 * MINUTE);
    assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
    clock_to(&cell, 31 * MINUTE);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
}

#[test]
fn a_retry_to_a_session_that_is_gone_goes_stuck_as_gone() {
    let (mut rig, run) = built();
    show(&mut rig, SessionState::Idle, 1, 1);
    rig.worker.on_turn(Ok(failed_turn()));
    rig.worker.on_send(Err(SendRefused::NoSuchSession));
    let step = advance(&rig.ctx(), &run).unwrap();
    assert_stuck(&rig, &run, &step, "session-gone", SESSION_GONE, None, None);
    assert!(!holding(&rig, &run));
}

#[test]
fn a_retry_the_worker_refuses_goes_stuck_with_the_refusal_in_its_detail() {
    for refused in [SendRefused::SecretsUnreadable, SendRefused::BodyWithoutPath] {
        let (mut rig, run) = built();
        show(&mut rig, SessionState::Idle, 1, 1);
        rig.worker.on_turn(Ok(failed_turn()));
        rig.worker.on_turn(Ok(failed_turn()));
        let error = refused.to_string();
        rig.worker.on_send(Err(refused));
        let step = advance(&rig.ctx(), &run).unwrap();
        let reason = messages::output_reason(messages::MODEL_REQUEST_FAILED, CUT);
        let detail = format!("{reason}; Foundry refused the retry: {error}");
        assert_stuck(
            &rig,
            &run,
            &step,
            "session-api-error",
            &reason,
            Some(&detail),
            Some(CUT),
        );
        assert!(!holding(&rig, &run), "{error}");
    }
}
