use super::*;

#[test]
fn is_sent_once_as_one_fixed_message_to_a_run_that_ended_with_no_result_line() {
    let (mut rig, run) = built();
    let before = rig.events(&run).len();
    end_turn(&mut rig, 1, WORKING_MESSAGE);
    assert_eq!(pass(&rig, &run), BuildStep::Reminded);
    assert_eq!(sends(&rig), vec![reminder_sent(1)]);
    no_writes(&rig);
    assert_eq!(
        steps_after(&rig, &run, before),
        [
            "result-line-reminding 1",
            "turn-read 1",
            "result-line-reminded"
        ]
    );
    let reasons: Vec<String> = rig
        .events(&run)
        .iter()
        .skip(before)
        .map(|e| {
            e.cause.as_ref().unwrap()["reason"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(
        reasons,
        [
            "result-line-reminding",
            "send-intent",
            "send-typed",
            "turn-read",
            "result-line-reminded"
        ]
    );
}

#[test]
fn writes_the_wait_marker_before_the_send_and_the_step_after_it() {
    let (mut rig, run) = built();
    let before = rig.events(&run).len();
    end_turn(&mut rig, 1, WORKING_MESSAGE);
    rig.worker.on_send(Err(SendRefused::Failed {
        reason: "the terminal did not answer".into(),
        prompts: Some(1),
    }));
    assert!(matches!(
        advance(&rig.ctx(), &run).unwrap_err(),
        RunError::Send(SendRefused::Failed { .. })
    ));
    assert_eq!(steps_after(&rig, &run, before), ["result-line-reminding 1"]);
}

#[test]
fn is_not_sent_again_while_the_session_works_on_it() {
    let (mut rig, run) = built();
    end_turn(&mut rig, 1, WORKING_MESSAGE);
    assert_eq!(pass(&rig, &run), BuildStep::Reminded);
    let events = rig.events(&run).len();
    assert_eq!(pass(&rig, &run), BuildStep::Running);
    show(&mut rig, SessionState::Working, 1, 2);
    assert_eq!(pass(&rig, &run), BuildStep::Running);
    assert_eq!(sends(&rig), vec![reminder_sent(1)]);
    assert_eq!(rig.events(&run).len(), events);
}

#[test]
fn is_not_sent_for_a_run_that_is_still_active() {
    for state in [
        SessionState::Starting,
        SessionState::Working,
        SessionState::Unreachable,
    ] {
        let (mut rig, run) = built();
        show(&mut rig, state, 1, 1);
        say(&rig, WORKING_MESSAGE);
        let before = rig.events(&run).len();
        assert_eq!(pass(&rig, &run), BuildStep::Running, "{state:?}");
        assert!(sends(&rig).is_empty(), "{state:?}");
        assert_eq!(rig.events(&run).len(), before, "{state:?}");
    }
}

#[test]
fn is_followed_by_a_newer_run_that_ends_with_done_which_goes_to_the_gate() {
    let (rig, run) = reminded_run(DONE_MESSAGE);
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
    assert!(sends(&rig).is_empty());
    assert_eq!(rig.sim.labels(), ["factory:building"]);
    assert_eq!(rig.names(&run).last().unwrap(), "step_changed");
    assert!(!calls(&rig).contains(&archived()));
}

#[test]
fn is_followed_by_a_newer_run_that_ends_with_questions_which_posts_them() {
    let (rig, run) = reminded_run(&format!("{QUESTIONS}\nFACTORY-STOP: needs-info"));
    assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
    assert_eq!(rig.sim.labels(), ["factory:needs-info"]);
    assert_eq!(questions_comments(&rig), 1);
    assert!(sends(&rig).is_empty());
}

#[test]
fn is_followed_by_a_second_run_with_no_result_line_which_goes_stuck_with_no_second_reminder() {
    let (rig, run) = reminded_run("Still working.");
    let step = pass(&rig, &run);
    assert_stuck(
        &rig,
        &run,
        &step,
        "session-stuck",
        NO_RESULT_LINE,
        None,
        Some("Still working."),
    );
    assert!(sends(&rig).is_empty());
}

#[test]
fn waits_for_the_second_run_in_the_exact_live_sequence_and_releases_nothing() {
    let (mut rig, run) = built();
    end_turn(&mut rig, 1, WORKING_MESSAGE);
    assert_eq!(pass(&rig, &run), BuildStep::Reminded);
    show(&mut rig, SessionState::Working, 1, 2);
    assert_eq!(pass(&rig, &run), BuildStep::Running);
    show(&mut rig, SessionState::Idle, 2, 2);
    say(&rig, &format!("Opened it.\nFACTORY-DONE: {URL12}"));
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
    assert_eq!(rig.sim.labels(), ["factory:building"]);
    assert_eq!(rig.sim.assignees(), [LOGIN]);
    assert!(rig.sim.comments().is_empty());
    assert!(!calls(&rig).contains(&archived()));
    assert!(!rig.names(&run).contains(&"stuck".to_owned()));
}

#[test]
fn treats_a_missing_message_like_one_with_no_result_line() {
    for message in ["", "   \n"] {
        let (mut rig, run) = built();
        end_turn(&mut rig, 1, message);
        assert_eq!(pass(&rig, &run), BuildStep::Reminded);
        assert_eq!(sends(&rig), vec![reminder_sent(1)]);
    }
}

#[test]
fn is_not_sent_for_a_result_line_that_is_present_but_unusable() {
    for message in [
        "FACTORY-DONE: nonsense",
        "FACTORY-DONE: https://github.com/someone/else/pull/3",
        "FACTORY-STOP: needs-info",
    ] {
        let (mut rig, run) = built();
        end_turn(&mut rig, 1, message);
        assert!(
            matches!(pass(&rig, &run), BuildStep::Stuck { .. }),
            "{message}"
        );
        assert!(sends(&rig).is_empty(), "{message}");
    }
}

#[test]
fn is_not_sent_for_a_run_that_ended_badly() {
    for state in [SessionState::Failed, SessionState::Finished] {
        let (mut rig, run) = built();
        show(&mut rig, state, 1, 1);
        say(&rig, WORKING_MESSAGE);
        assert_eq!(pass(&rig, &run), BuildStep::Interrupted, "{state:?}");
        assert!(sends(&rig).is_empty(), "{state:?}");
    }
}

#[test]
fn cut_short_before_its_send_is_sent_on_the_next_call_under_one_reminding_step() {
    let (mut rig, run) = built();
    rig.step(&run, "result-line-reminding 1");
    let before = rig.events(&run).len();
    end_turn(&mut rig, 1, WORKING_MESSAGE);
    assert_eq!(pass(&rig, &run), BuildStep::Reminded);
    assert_eq!(sends(&rig), vec![reminder_sent(1)]);
    assert_eq!(
        steps_after(&rig, &run, before),
        ["turn-read 1", "result-line-reminded"]
    );
}

#[test]
fn whose_step_is_missing_is_not_sent_again_when_the_session_answered_it() {
    let (mut rig, run) = built();
    rig.step(&run, "result-line-reminding 1");
    rig.step(&run, "turn-read 1");
    let before = rig.events(&run).len();
    end_turn(&mut rig, 2, DONE_MESSAGE);
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
    assert!(sends(&rig).is_empty());
    assert_eq!(
        steps_after(&rig, &run, before),
        ["result-line-reminded", "turn-read 2"]
    );
    assert_eq!(rig.names(&run)[before + 1], "pr_opened");
}

#[test]
fn sent_again_after_a_crash_between_the_send_and_its_step_uses_the_same_count() {
    for delivered in [false, true] {
        let (mut rig, run) = built();
        let before = rig.events(&run).len();
        end_turn(&mut rig, 1, WORKING_MESSAGE);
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
        say(&rig, WORKING_MESSAGE);
        assert_eq!(
            pass(&rig, &run),
            BuildStep::Reminded,
            "delivered {delivered}"
        );
        assert_eq!(
            sends(&rig),
            vec![reminder_sent(1), reminder_sent(1)],
            "delivered {delivered}"
        );
        assert_eq!(
            steps_after(&rig, &run, before),
            [
                "result-line-reminding 1",
                "turn-read 1",
                "result-line-reminded"
            ],
            "delivered {delivered}"
        );
    }
}

#[test]
fn with_a_lost_step_and_a_newer_run_that_has_no_line_goes_stuck_and_does_not_hang() {
    let (mut rig, run) = built();
    rig.step(&run, "result-line-reminding 1");
    rig.step(&run, "turn-read 1");
    end_turn(&mut rig, 2, "Nothing yet.");
    assert!(matches!(pass(&rig, &run), BuildStep::Stuck { .. }));
    assert!(sends(&rig).is_empty());
}

#[track_caller]
fn assert_refused_reminder_is_stuck(rig: &Rig, run: &RunId, step: &BuildStep) {
    let error = SendRefused::BodyWithoutPath.to_string();
    let detail = format!("{NO_RESULT_LINE}; Foundry refused the reminder: {error}");
    assert_stuck(
        rig,
        run,
        step,
        "session-stuck",
        NO_RESULT_LINE,
        Some(&detail),
        Some(WORKING_MESSAGE),
    );
    assert!(
        rig.steps(run)
            .contains(&"result-line-reminding 1".to_owned())
    );
    assert!(!rig.steps(run).contains(&"result-line-reminded".to_owned()));
    let sent = sends(rig).len();
    assert!(matches!(pass(rig, run), BuildStep::Skipped { .. }));
    assert_eq!(sends(rig).len(), sent);
}

#[test]
fn goes_stuck_at_once_with_the_marker_written_when_the_worker_refuses_the_message() {
    let (mut rig, run) = built();
    end_turn(&mut rig, 1, WORKING_MESSAGE);
    rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
    let step = pass(&rig, &run);
    assert_refused_reminder_is_stuck(&rig, &run, &step);
}

#[test]
fn goes_stuck_at_once_when_the_worker_refuses_the_message_of_a_reminder_cut_short() {
    let (mut rig, run) = built();
    rig.step(&run, "result-line-reminding 1");
    end_turn(&mut rig, 1, WORKING_MESSAGE);
    rig.worker.on_send(Err(SendRefused::BodyWithoutPath));
    let step = pass(&rig, &run);
    assert_refused_reminder_is_stuck(&rig, &run, &step);
}

#[test]
fn goes_stuck_as_thread_gone_when_the_worker_no_longer_has_the_session_at_the_send() {
    let (mut rig, run) = built();
    end_turn(&mut rig, 1, WORKING_MESSAGE);
    rig.worker.on_send(Err(SendRefused::NoSuchSession));
    let step = pass(&rig, &run);
    assert_stuck(&rig, &run, &step, "session-gone", SESSION_GONE, None, None);
}

#[test]
fn is_not_sent_while_another_send_to_the_session_may_have_typed() {
    for begun in [false, true] {
        let (mut rig, run) = built();
        rig.step(&run, "send-intent forward-comment 77 1");
        if begun {
            rig.step(&run, "result-line-reminding 1");
        }
        end_turn(&mut rig, 1, WORKING_MESSAGE);
        let before = rig.events(&run).len();
        assert_eq!(pass(&rig, &run), BuildStep::Running, "begun {begun}");
        assert!(sends(&rig).is_empty(), "begun {begun}");
        assert_eq!(rig.events(&run).len(), before, "begun {begun}");
        no_writes(&rig);
    }
}

#[test]
fn cut_between_its_turn_read_and_its_reminded_step_neither_hangs_nor_sticks_at_once() {
    let (mut rig, run) = built();
    rig.step(&run, "result-line-reminding 1");
    rig.step(&run, "turn-read 1");
    show(&mut rig, SessionState::Idle, 1, 1);
    let before = rig.events(&run).len();
    assert_eq!(pass(&rig, &run), BuildStep::Running);
    assert_eq!(turn_reads(&rig), 0);
    assert!(sends(&rig).is_empty());
    assert_eq!(rig.events(&run).len(), before);
    end_turn(&mut rig, 2, DONE_MESSAGE);
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
    assert!(steps_after(&rig, &run, before).contains(&"result-line-reminded".to_owned()));
    let (mut rig, run) = built();
    rig.step(&run, "result-line-reminding 1");
    rig.step(&run, "turn-read 1");
    end_turn(&mut rig, 2, "Still nothing.");
    let step = pass(&rig, &run);
    assert_stuck(
        &rig,
        &run,
        &step,
        "session-stuck",
        NO_RESULT_LINE,
        None,
        Some("Still nothing."),
    );
    assert!(sends(&rig).is_empty());
}

#[test]
fn that_finds_the_session_not_idle_is_sent_again_when_the_turn_is_still_the_same() {
    let (mut rig, run) = built();
    let before = rig.events(&run).len();
    end_turn(&mut rig, 1, WORKING_MESSAGE);
    rig.worker.on_send(Err(SendRefused::NotIdle));
    assert_eq!(pass(&rig, &run), BuildStep::Running);
    assert_eq!(steps_after(&rig, &run, before), ["result-line-reminding 1"]);
    no_writes(&rig);
    assert_eq!(pass(&rig, &run), BuildStep::Reminded);
    assert_eq!(sends(&rig), vec![reminder_sent(1), reminder_sent(1)]);
    assert_eq!(
        steps_after(&rig, &run, before),
        [
            "result-line-reminding 1",
            "turn-read 1",
            "result-line-reminded"
        ]
    );
}

#[test]
fn that_finds_the_session_not_idle_and_a_newer_turn_with_no_line_is_stuck_with_the_runs_own_reason()
{
    let (mut rig, run) = built();
    end_turn(&mut rig, 1, WORKING_MESSAGE);
    rig.worker.on_send(Err(SendRefused::NotIdle));
    assert_eq!(pass(&rig, &run), BuildStep::Running);
    end_turn(&mut rig, 2, "Still nothing.");
    let step = pass(&rig, &run);
    assert_stuck(
        &rig,
        &run,
        &step,
        "session-stuck",
        NO_RESULT_LINE,
        None,
        Some("Still nothing."),
    );
    assert_eq!(sends(&rig), vec![reminder_sent(1)]);
}

#[test]
fn that_may_have_typed_holds_back_a_forward_to_the_session() {
    use crate::factory::runs::ForwardPayload;
    let (mut rig, run) = built();
    end_turn(&mut rig, 1, WORKING_MESSAGE);
    rig.worker.on_send(Err(SendRefused::Failed {
        reason: "no answer".into(),
        prompts: Some(1),
    }));
    assert!(advance(&rig.ctx(), &run).is_err());
    let sent = sends(&rig).len();
    let events = rig.events(&run).len();
    let mut at = progress_from(
        &run,
        CauseStep::Forward,
        &rig.ctx().seen(&run).unwrap(),
        State::Building,
    );
    let payload = ActionPayload {
        forward: Some(ForwardPayload {
            message: messages::Message {
                line: "A comment.".into(),
                body: None,
            },
            step: None,
        }),
        ..ActionPayload::default()
    };
    let error = apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &[crate::factory::lifecycle::Action::ForwardComment {
            comment_id: "77".into(),
        }],
        &Cause::new(CauseStep::Forward, "forward"),
        &payload,
    )
    .unwrap_err();
    assert!(
        matches!(&error, RunError::SendPending { key } if key == "result-line-reminder 1"),
        "{error}"
    );
    assert_eq!(sends(&rig).len(), sent);
    assert_eq!(rig.events(&run).len(), events);
}

#[test]
fn is_not_held_back_by_a_settled_forward() {
    for settled in [
        "send-typed forward-comment 77",
        "send-refused forward-comment 77",
    ] {
        let (mut rig, run) = built();
        rig.step(&run, "send-intent forward-comment 77 1");
        rig.step(&run, settled);
        end_turn(&mut rig, 1, WORKING_MESSAGE);
        assert_eq!(pass(&rig, &run), BuildStep::Reminded, "{settled}");
        assert_eq!(sends(&rig), vec![reminder_sent(1)], "{settled}");
    }
}

#[test]
fn is_a_keyed_send_with_its_intent_and_its_typed_line() {
    let (mut rig, run) = built();
    let before = rig.events(&run).len();
    end_turn(&mut rig, 1, WORKING_MESSAGE);
    assert_eq!(pass(&rig, &run), BuildStep::Reminded);
    assert_eq!(
        all_steps_after(&rig, &run, before),
        [
            "result-line-reminding 1",
            "send-intent result-line-reminder 1 1",
            "send-typed result-line-reminder 1",
            "turn-read 1",
            "result-line-reminded"
        ]
    );
}

#[test]
fn that_may_have_typed_and_was_answered_by_a_newer_turn_holds_back_nothing_after() {
    use crate::factory::runs::{ForwardPayload, SendPayload};
    let (mut rig, run) = built();
    end_turn(&mut rig, 1, WORKING_MESSAGE);
    rig.worker.on_send(Err(SendRefused::Failed {
        reason: "no answer".into(),
        prompts: Some(1),
    }));
    assert!(advance(&rig.ctx(), &run).is_err());
    end_turn(&mut rig, 2, DONE_MESSAGE);
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
    assert!(
        rig.steps(&run)
            .contains(&"send-typed result-line-reminder 1".to_owned())
    );
    assert!(!rig.ctx().seen(&run).unwrap().sends["result-line-reminder 1"].pending());
    let sent = sends(&rig).len();
    let mut at = progress_from(
        &run,
        CauseStep::Gate,
        &rig.ctx().seen(&run).unwrap(),
        State::Building,
    );
    let payload = ActionPayload {
        send: Some(SendPayload {
            message: messages::Message {
                line: "The gate failed.".into(),
                body: None,
            },
            attempt: 1,
            run_ordinal: 1,
        }),
        forward: Some(ForwardPayload {
            message: messages::Message {
                line: "A comment.".into(),
                body: None,
            },
            step: None,
        }),
        ..ActionPayload::default()
    };
    apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &[crate::factory::lifecycle::Action::SendGateFailure { output: "x".into() }],
        &Cause::new(CauseStep::Gate, "gate-failed"),
        &payload,
    )
    .unwrap();
    assert_eq!(sends(&rig).len(), sent + 1);
    let mut at = progress_from(
        &run,
        CauseStep::Forward,
        &rig.ctx().seen(&run).unwrap(),
        State::Building,
    );
    apply_actions(
        &rig.ctx(),
        ISSUE.into(),
        &mut at,
        &[crate::factory::lifecycle::Action::ForwardComment {
            comment_id: "77".into(),
        }],
        &Cause::new(CauseStep::Forward, "forward"),
        &payload,
    )
    .unwrap();
    assert_eq!(sends(&rig).len(), sent + 2);
}

#[test]
fn whose_first_try_finds_the_count_risen_is_sent_under_the_risen_count() {
    let (mut rig, run) = built();
    let before = rig.events(&run).len();
    end_turn(&mut rig, 1, WORKING_MESSAGE);
    rig.worker.on_send(Err(SendRefused::CountRose { now: 2 }));
    assert_eq!(pass(&rig, &run), BuildStep::Running);
    assert_eq!(steps_after(&rig, &run, before), ["result-line-reminding 1"]);
    assert_eq!(pass(&rig, &run), BuildStep::Reminded);
    assert_eq!(sends(&rig), vec![reminder_sent(1), reminder_sent(2)]);
}

#[test]
fn whose_first_try_finds_the_count_risen_and_a_newer_turn_with_a_result_is_not_sent_again() {
    let (mut rig, run) = built();
    end_turn(&mut rig, 1, WORKING_MESSAGE);
    rig.worker.on_send(Err(SendRefused::CountRose { now: 2 }));
    assert_eq!(pass(&rig, &run), BuildStep::Running);
    end_turn(&mut rig, 2, DONE_MESSAGE);
    assert!(matches!(
        pass(&rig, &run),
        BuildStep::ReadyForGate { pr: 12, .. }
    ));
    assert!(rig.steps(&run).contains(&"result-line-reminded".to_owned()));
    assert_eq!(sends(&rig), vec![reminder_sent(1)]);
    assert!(
        !all_steps_after(&rig, &run, 0).contains(&"send-typed result-line-reminder 1".to_owned())
    );
}
