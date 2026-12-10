use super::*;
use crate::factory::vims::relay::sends::TurnRead;

fn idle(rig: &Rig, session: SessionId) -> Owner {
    let mut owner = Owner::new(factory_plan(session, 1));
    rig.ticks(&mut owner, a(), 2);
    rig.append(session, START);
    rig.ticks(&mut owner, a(), 3);
    assert_eq!(
        rig.record(session).unwrap().state,
        SessionState::Idle,
        "{:?}",
        rig.record(session)
    );
    owner
}

fn sends(rig: &Rig) -> usize {
    rig.execs("send").len()
}

fn reads(rig: &Rig) -> usize {
    rig.execs("read").len()
}

#[test]
fn a_queued_send_goes_out_as_send_one_once_the_session_is_idle() {
    let rig = Rig::new();
    let session = SessionId::random();
    let mut owner = idle(&rig, session);

    owner.send(1, "[foundry message 1] go".into(), Some("BODY".into()));
    rig.ticks(&mut owner, a(), 3);

    let kept = rig.kept(session);
    assert_eq!(kept.typed, vec!["[foundry message 1] go".to_owned()]);
    assert_eq!(kept.bodies.get(&1).map(String::as_str), Some("BODY"));
    assert_eq!(rig.record(session).unwrap().sent, Some(1));
    rig.ticks(&mut owner, a(), 3);
    assert_eq!(sends(&rig), 1, "a sent message is not sent again");
}

#[test]
fn a_queued_send_waits_while_the_session_works() {
    let rig = Rig::new();
    let session = SessionId::random();
    let mut owner = idle(&rig, session);
    owner.send(1, "[foundry message 1] go".into(), None);
    rig.ticks(&mut owner, a(), 2);
    rig.append(session, &marked(1));
    rig.ticks(&mut owner, a(), 2);
    assert_eq!(rig.record(session).unwrap().state, SessionState::Working);

    owner.send(2, "[foundry message 2] more".into(), None);
    rig.ticks(&mut owner, a(), 3);

    assert_eq!(sends(&rig), 1);
    assert_eq!(rig.record(session).unwrap().sent, Some(1));
}

#[test]
fn a_send_whose_answer_was_lost_settles_by_its_key_and_is_recorded_once() {
    let rig = Rig::new();
    let session = SessionId::random();
    let mut owner = idle(&rig, session);
    rig.vims.lose("foundry-relay-send");

    owner.send(1, "[foundry message 1] go".into(), None);
    rig.ticks(&mut owner, a(), 3);

    assert_eq!(rig.kept(session).typed.len(), 1);
    assert_eq!(rig.record(session).unwrap().sent, Some(1));
    assert_eq!(sends(&rig), 1);
}

#[test]
fn a_send_the_script_refuses_makes_the_owner_read_the_journal_exactly_once() {
    let rig = Rig::new();
    let session = SessionId::random();
    let mut owner = idle(&rig, session);
    rig.append(session, PROMPT);
    rig.append(session, &stopped("a person's turn"));

    owner.send(1, "[foundry message 1] go".into(), None);
    let before = reads(&rig);
    rig.ticks(&mut owner, a(), 2);
    assert_eq!(sends(&rig), 1);
    assert_eq!(rig.kept(session).typed.len(), 0, "the count was stale");
    assert_eq!(reads(&rig) - before, 1, "exactly one read after a refusal");
    rig.ticks(&mut owner, a(), 5);
    assert_eq!(sends(&rig), 2, "the send repeats once the read is in");
    assert_eq!(rig.kept(session).typed.len(), 1);
    assert_eq!(rig.record(session).unwrap().sent, Some(1));
}

#[test]
fn a_turn_is_written_pending_or_never_by_what_the_owner_stored() {
    let rig = Rig::new();
    let session = SessionId::random();
    let mut owner = idle(&rig, session);
    owner.send(1, "[foundry message 1] go".into(), None);
    rig.ticks(&mut owner, a(), 2);
    rig.append(session, &marked(1));
    rig.append(session, &stopped("the answer"));
    rig.ticks(&mut owner, a(), 2);
    let ctx = rig.ctx(a());

    assert_eq!(
        owner.turn(&ctx, 1),
        TurnRead::Written {
            message: "the answer".into(),
            error: None
        }
    );
    assert_eq!(owner.turn(&ctx, 2), TurnRead::Pending);

    owner.send(2, "[foundry message 2] next".into(), None);
    rig.ticks(&mut owner, a(), 2);
    rig.append(session, &marked(2));
    rig.append(session, PROMPT);
    rig.append(session, &stopped("a person's answer"));
    rig.ticks(&mut owner, a(), 2);
    assert_eq!(owner.turn(&rig.ctx(a()), 2), TurnRead::Never);
}

#[test]
fn a_message_queued_before_a_new_owner_settles_at_or_below_its_count_is_dropped_untyped() {
    let rig = Rig::new();
    let session = SessionId::random();
    let mut owner = idle(&rig, session);
    owner.send(1, "[foundry message 1] go".into(), None);
    rig.ticks(&mut owner, a(), 2);
    rig.append(session, &marked(1));
    rig.append(session, &stopped("one done"));
    rig.ticks(&mut owner, a(), 2);
    owner.send(2, "[foundry message 2] next".into(), None);
    rig.ticks(&mut owner, a(), 2);
    rig.append(session, &marked(2));
    rig.append(session, &stopped("two done"));
    rig.ticks(&mut owner, a(), 2);
    assert_eq!(rig.record(session).unwrap().sent, Some(2));
    let typed = rig.kept(session).typed.len();
    let sent = sends(&rig);

    let mut restarted = Owner::new(factory_plan(session, 2));
    restarted.send(1, "[foundry message 1] go".into(), None);
    rig.ticks(&mut restarted, a(), 3);

    assert_eq!(restarted.sent(), Some(2));
    assert_eq!(rig.record(session).unwrap().sent, Some(2));
    assert!(!restarted.send_waiting());
    assert_eq!(sends(&rig), sent);
    assert_eq!(rig.kept(session).typed.len(), typed);
}

#[test]
fn a_message_queued_after_a_rest_that_never_paused_wakes_the_sleeping_workspace() {
    let rig = Rig::new();
    let session = SessionId::random();
    let mut owner = idle(&rig, session);
    owner.rest();
    rig.ticks(&mut owner, a(), 5);
    assert!(owner.ready_to_end());
    rig.vims.sleep(WS);
    owner.set_power(Power::Asleep, &rig.ctx(a()));
    rig.ticks(&mut owner, a(), 2);
    let wakes = |rig: &Rig| {
        rig.asks()
            .iter()
            .filter(|ask| ask.kind == AskKind::Wake)
            .count()
    };
    assert_eq!(wakes(&rig), 0, "a build resting asleep is left asleep");

    owner.send(1, "[foundry message 1] go".into(), None);
    assert!(!owner.ready_to_end(), "the rest is dropped");
    rig.tick(&mut owner, a());

    assert_eq!(wakes(&rig), 1);
}

#[test]
fn a_turn_that_ended_in_an_api_error_is_read_with_it() {
    let rig = Rig::new();
    let session = SessionId::random();
    let mut owner = idle(&rig, session);
    owner.send(1, "[foundry message 1] go".into(), None);
    rig.ticks(&mut owner, a(), 2);
    rig.append(session, &marked(1));
    rig.append(
        session,
        &json!({
            "hook_event_name": "StopFailure",
            "last_assistant_message": "API Error: 429",
            "error": "rate_limit",
        })
        .to_string(),
    );
    rig.ticks(&mut owner, a(), 2);

    assert_eq!(
        owner.turn(&rig.ctx(a()), 1),
        TurnRead::Written {
            message: "API Error: 429".into(),
            error: Some("rate_limit".into())
        }
    );
}

mod settled_by_exit_code {
    use super::*;

    #[test]
    fn a_send_whose_only_attempt_exited_not_ready_is_not_counted_sent_by_a_new_owner() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = idle(&rig, session);
        rig.append(session, PROMPT);
        rig.append(session, &stopped("a person's turn"));
        owner.send(1, "[foundry message 1] go".into(), None);
        rig.ticks(&mut owner, a(), 2);
        assert_eq!(sends(&rig), 1);
        assert_eq!(rig.kept(session).typed.len(), 0);
        assert_eq!(rig.record(session).unwrap().sent, None);

        let mut restarted = Owner::new(factory_plan(session, 1));
        rig.ticks(&mut restarted, a(), 3);
        assert_eq!(restarted.sent(), None);
        assert_eq!(rig.record(session).unwrap().sent, None);
        assert_eq!(rig.kept(session).typed.len(), 0);
    }

    fn restarted_after(code: i32) -> (Rig, SessionId, Owner) {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = idle(&rig, session);
        rig.vims.when(
            "exec",
            "foundry-relay-send",
            Reply::ok(
                json!({"id": "op_send", "status": "succeeded", "exitCode": code}).to_string(),
            ),
        );
        owner.send(1, "[foundry message 1] go".into(), None);
        rig.ticks(&mut owner, a(), 2);
        assert_eq!(sends(&rig), 1);
        assert_eq!(rig.record(session).unwrap().sent, None);

        let mut restarted = Owner::new(factory_plan(session, 1));
        rig.ticks(&mut restarted, a(), 3);
        (rig, session, restarted)
    }

    #[test]
    fn a_send_whose_only_attempt_failed_is_not_counted_sent_by_a_new_owner() {
        let (rig, session, restarted) = restarted_after(1);
        assert_eq!(restarted.sent(), None);
        assert_eq!(rig.record(session).unwrap().sent, None);
    }

    #[test]
    fn a_send_whose_only_attempt_exited_not_owner_is_not_counted_sent_by_a_new_owner() {
        let (rig, session, restarted) = restarted_after(EXIT_NOT_OWNER);
        assert_eq!(restarted.sent(), None);
        assert_eq!(rig.record(session).unwrap().sent, None);
    }

    #[test]
    fn a_send_refused_not_ready_and_then_typed_is_counted_sent_by_a_new_owner() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = idle(&rig, session);
        rig.append(session, PROMPT);
        rig.append(session, &stopped("a person's turn"));
        owner.send(1, "[foundry message 1] go".into(), None);
        rig.ticks(&mut owner, a(), 6);
        assert_eq!(sends(&rig), 2);
        assert_eq!(rig.kept(session).typed.len(), 1);

        let mut restarted = Owner::new(factory_plan(session, 1));
        rig.ticks(&mut restarted, a(), 3);
        assert_eq!(restarted.sent(), Some(1));
        assert_eq!(rig.record(session).unwrap().sent, Some(1));
    }
}

mod send_exits {
    use super::*;

    fn finished(code: i32) -> Reply {
        Reply::exit(
            code,
            crate::factory::vims::fake::real::exec_streamed(
                &format!("op_send_{code}"),
                WS,
                "",
                code,
            ),
            "",
        )
    }

    fn exits(rig: &Rig, code: i32) {
        rig.vims.when("exec", "foundry-relay-send", finished(code));
        rig.vims
            .when("operation logs", &format!("op_send_{code}"), Reply::ok(""));
    }

    #[test]
    fn a_send_that_exits_seven_is_recorded_sent_once_and_leaves_the_queue() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = idle(&rig, session);
        exits(&rig, EXIT_SENT_ALREADY);

        owner.send(1, "[foundry message 1] go".into(), None);
        rig.ticks(&mut owner, a(), 2);

        assert_eq!(owner.sent(), Some(1));
        assert_eq!(rig.record(session).unwrap().sent, Some(1));
        assert!(!owner.send_waiting());
        rig.ticks(&mut owner, a(), 3);
        assert_eq!(sends(&rig), 1);
        assert!(rig.kept(session).typed.is_empty());
    }

    #[test]
    fn a_send_that_exits_three_leaves_the_owner_overtaken_with_nothing_typed() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = idle(&rig, session);
        exits(&rig, EXIT_NOT_OWNER);

        owner.send(1, "[foundry message 1] go".into(), None);
        rig.ticks(&mut owner, a(), 2);

        assert_eq!(owner.standing(), Standing::Overtaken);
        rig.ticks(&mut owner, a(), 3);
        assert_eq!(sends(&rig), 1);
        assert!(rig.kept(session).typed.is_empty());
        assert_eq!(rig.record(session).unwrap().sent, None);
    }

    #[test]
    fn a_send_that_fails_keeps_its_message_queued_with_the_failure_and_waits_before_the_next_attempt()
     {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = idle(&rig, session);
        rig.vims.when("exec", "foundry-relay-send", finished(1));
        rig.vims.when(
            "operation logs",
            "op_send_1",
            Reply::ok("the line of message 1 could not be typed\n"),
        );

        owner.send(1, "[foundry message 1] go".into(), None);
        rig.ticks(&mut owner, a(), 2);

        assert_eq!(sends(&rig), 1);
        assert!(owner.send_waiting());
        assert_eq!(owner.sent(), None);
        assert!(
            owner
                .waiting
                .as_deref()
                .is_some_and(|why| why.contains("could not be typed")),
            "{:?}",
            owner.waiting
        );
        rig.ticks(&mut owner, a(), 3);
        assert_eq!(sends(&rig), 1, "no attempt goes before the refusal wait");

        rig.clock.advance(REFUSED_WAIT);
        rig.ticks(&mut owner, a(), 2);
        assert_eq!(sends(&rig), 2);
        rig.ticks(&mut owner, a(), 2);
        let keys: Vec<String> = rig
            .execs("send")
            .iter()
            .filter_map(|call| call.key().map(str::to_owned))
            .collect();
        assert!(keys[0].ends_with(":send:1:1"), "{keys:?}");
        assert!(keys[1].ends_with(":send:1:2"), "{keys:?}");
        assert_eq!(rig.kept(session).typed.len(), 1);
        assert_eq!(owner.sent(), Some(1));
        assert!(!owner.send_waiting());
    }

    #[test]
    fn a_send_whose_stream_ends_in_a_failed_operation_is_typed_once_under_its_next_key() {
        let rig = Rig::new();
        let session = SessionId::random();
        let mut owner = idle(&rig, session);
        rig.vims.when(
            "exec",
            "foundry-relay-send",
            Reply::exit(
                1,
                crate::factory::vims::fake::real::exec_streamed_failed(
                    "op_send_late",
                    WS,
                    "HOST_COMMAND_TIMEOUT",
                ),
                "",
            ),
        );

        owner.send(1, "[foundry message 1] go".into(), None);
        rig.ticks(&mut owner, a(), 2);

        assert_eq!(sends(&rig), 1);
        assert!(owner.send_waiting());
        assert_eq!(owner.sent(), None);
        assert!(rig.kept(session).typed.is_empty());

        rig.clock.advance(REFUSED_WAIT);
        rig.ticks(&mut owner, a(), 4);

        let keys: Vec<String> = rig
            .execs("send")
            .iter()
            .filter_map(|call| call.key().map(str::to_owned))
            .collect();
        assert_eq!(keys.len(), 2, "{keys:?}");
        assert!(keys[0].ends_with(":send:1:1"), "{keys:?}");
        assert!(keys[1].ends_with(":send:1:2"), "{keys:?}");
        assert_eq!(rig.kept(session).typed.len(), 1);
        assert_eq!(owner.sent(), Some(1));
        assert!(!owner.send_waiting());
    }
}
