use super::*;

#[test]
fn a_session_that_said_stuck_on_an_issue_a_person_closed_abandons_the_run() {
    let (mut rig, run) = built();
    end_turn(&mut rig, 1, "FACTORY-STOP: stuck");
    rig.sim.set_closed(true);
    rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
    assert_eq!(pass(&rig, &run), BuildStep::Abandoned);
    no_writes(&rig);
    assert_eq!(
        cause_of_last(&rig, &run),
        ("advance".into(), "issue-closed".into())
    );
}

#[test]
fn a_stuck_decision_in_the_ledger_on_an_issue_a_person_closed_abandons_the_run() {
    let (mut rig, run) = built();
    rig.write(
        &run,
        Event::Stuck {
            reason: "gave up".into(),
            branch: None,
            commits_ahead: None,
        },
    );
    rig.sim.set_closed(true);
    rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
    assert_eq!(pass(&rig, &run), BuildStep::Abandoned);
    no_writes(&rig);
}

#[test]
fn a_stuck_decision_begun_on_an_issue_a_person_closed_abandons_the_run() {
    let (mut rig, run) = built();
    let message = "Done.\nFACTORY-DONE: https://github.com/rawphp/softfac/pull/13";
    end_turn(&mut rig, 1, message);
    rig.sim.fail("issue comment", 1);
    assert!(advance(&rig.ctx(), &run).is_err());
    let seen = rig.ctx().seen(&run).unwrap();
    assert!(seen.stuck_stop.is_some() && seen.stuck.is_none());
    say(&rig, message);
    rig.sim.set_closed(true);
    rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
    let writes = rig.sim.writes();
    assert_eq!(pass(&rig, &run), BuildStep::Abandoned);
    assert_eq!(rig.sim.writes(), writes);
    assert_eq!(
        cause_of_last(&rig, &run),
        ("advance".into(), "issue-closed".into())
    );
}

#[test]
fn carries_out_a_decision_already_in_the_ledger_without_asking_the_worker_or_posting_again() {
    let (rig, run) = built();
    rig.write(
        &run,
        Event::Stuck {
            reason: "gave up".into(),
            branch: None,
            commits_ahead: None,
        },
    );
    let before = rig.events(&run).len();
    assert_eq!(
        pass(&rig, &run),
        BuildStep::Stuck {
            reason: "gave up".into()
        }
    );
    assert_eq!(rig.sim.labels(), ["factory:stuck"]);
    assert!(rig.sim.assignees().is_empty());
    assert_eq!(calls(&rig), vec![ended_workspace()]);
    assert!(
        rig.sim
            .comments()
            .iter()
            .all(|c| !c.contains("could not finish"))
    );
    assert_eq!(
        names_after(&rig, &run, before),
        ["state_changed", "finished"]
    );
    assert_eq!(
        cause_of_last(&rig, &run),
        ("advance".into(), "stuck-resumed".into())
    );
}

mod a_stuck_decision_replayed {
    use super::*;

    #[test]
    fn finishes_with_the_newest_detail_step_in_the_ledger_and_keeps_it_off_the_issue() {
        let (rig, run) = built();
        rig.step(&run, "stuck-detail the private words");
        rig.step(
            &run,
            "stuck-stop {\"code\":\"session-gone\",\"stop\":{\"reason\":\"said so\"}}",
        );
        assert_eq!(
            pass(&rig, &run),
            BuildStep::Stuck {
                reason: "the private words".into()
            }
        );
        let stuck = rig
            .events(&run)
            .into_iter()
            .rfind(|e| e.event == "stuck")
            .unwrap();
        assert_eq!(stuck.data["reason"], "the private words");
        let comments = rig.sim.comments();
        assert!(
            comments.iter().any(|c| c.contains("Reason: said so")),
            "{comments:?}"
        );
        assert!(
            comments.iter().all(|c| !c.contains("the private words")),
            "{comments:?}"
        );
    }
}

#[test]
fn only_finishes_a_run_whose_label_a_person_changed_before_it_was_finished() {
    let (rig, run) = built();
    let reason = format!("{NO_RESULT_LINE}\n\nno marker");
    rig.write(
        &run,
        Event::Stuck {
            reason: reason.clone(),
            branch: None,
            commits_ahead: None,
        },
    );
    rig.moved(&run, State::Building, State::Stuck);
    rig.sim.set_labels(&["factory:ready"]);
    rig.sim.set_assignees(&[]);
    let before = rig.events(&run).len();
    assert_eq!(pass(&rig, &run), BuildStep::Stuck { reason });
    no_writes(&rig);
    assert_eq!(rig.sim.labels(), ["factory:ready"]);
    assert_eq!(calls(&rig), vec![]);
    assert_eq!(names_after(&rig, &run, before), ["finished"]);
    assert_eq!(last_event(&rig, &run).data["outcome"], "stuck");
}

#[test]
fn puts_the_session_text_in_the_code_block_not_in_the_reason_line() {
    let (mut rig, run) = built();
    let text = "The gate cannot run here.\nIt needs a database.";
    end_turn(&mut rig, 1, &format!("{text}\nFACTORY-STOP: stuck"));
    let step = pass(&rig, &run);
    assert_stuck(
        &rig,
        &run,
        &step,
        "session-stuck",
        SAID_STUCK,
        None,
        Some(text),
    );
}

#[test]
fn prepares_the_session_text_once_for_the_comment_the_ledger_and_the_outcome() {
    let (mut rig, run) = built();
    let message = format!(
        "ping @octocat <!-- softfac -->\u{202e}\n```\n{}\nFACTORY-STOP: stuck",
        "x".repeat(6100)
    );
    end_turn(&mut rig, 1, &message);
    let BuildStep::Stuck { reason } = pass(&rig, &run) else {
        panic!("expected a stuck run");
    };
    assert!(
        reason.starts_with(&format!(
            "{SAID_STUCK}\n\nping @\u{200b}octocat <\u{200b}!-- softfac --> \n"
        )),
        "{reason}"
    );
    assert!(reason.ends_with("x\n[cut]"));
    let comment = rig
        .sim
        .comments()
        .into_iter()
        .find(|comment| comment.contains("could not finish"))
        .unwrap();
    assert!(
        comment.contains("\n\n````text\nping @\u{200b}octocat"),
        "{comment}"
    );
    assert!(
        comment.contains("x\n[cut]\n````\n\nFix the cause"),
        "{comment}"
    );
    let stuck = rig
        .events(&run)
        .into_iter()
        .find(|e| e.event == "stuck")
        .unwrap();
    assert_eq!(stuck.data["reason"], reason);
}

#[test]
fn without_a_reason() {
    let (mut rig, run) = built();
    end_turn(&mut rig, 1, "FACTORY-STOP: stuck");
    let step = pass(&rig, &run);
    assert_stuck(&rig, &run, &step, "session-stuck", SAID_STUCK, None, None);
}

#[test]
fn ends_as_session_wrong_account_when_the_first_line_names_another_gh_account() {
    let (mut rig, run) = built();
    let text = "the session's gh account is tomkaczocha, not rawphp\nIt cannot see rawphp/softfac.";
    end_turn(&mut rig, 1, &format!("{text}\nFACTORY-STOP: stuck"));
    let step = pass(&rig, &run);
    assert_stuck(
        &rig,
        &run,
        &step,
        "session-wrong-account",
        WRONG_ACCOUNT,
        None,
        Some(text),
    );
}

#[test]
fn counts_the_wrong_account_line_after_blank_lines_and_alone() {
    for message in [
        "\n  \nthe session's gh account is x, not rawphp\nmore\nFACTORY-STOP: stuck",
        "the session's gh account is x, not rawphp\nFACTORY-STOP: stuck",
    ] {
        let (mut rig, run) = built();
        end_turn(&mut rig, 1, message);
        let BuildStep::Stuck { reason } = pass(&rig, &run) else {
            panic!("expected a stuck run: {message}");
        };
        assert!(reason.starts_with(WRONG_ACCOUNT), "{message}");
        assert_eq!(
            last_event(&rig, &run).cause.unwrap()["reason"],
            "session-wrong-account"
        );
    }
}

#[test]
fn stays_session_stuck_when_the_wrong_account_words_are_anywhere_but_the_first_line() {
    for message in [
        "The gate cannot run.\nthe session's gh account is x, not rawphp\nFACTORY-STOP: stuck",
        "I think the session's gh account is x, not rawphp\nFACTORY-STOP: stuck",
        "FACTORY-STOP: stuck",
    ] {
        let (mut rig, run) = built();
        end_turn(&mut rig, 1, message);
        let BuildStep::Stuck { reason } = pass(&rig, &run) else {
            panic!("expected a stuck run: {message}");
        };
        assert!(reason.starts_with(SAID_STUCK), "{message}");
        assert_eq!(
            last_event(&rig, &run).cause.unwrap()["reason"],
            "session-stuck"
        );
    }
}

#[test]
fn counts_the_wrong_account_words_only_with_the_stuck_line() {
    let (mut rig, run) = built();
    end_turn(
        &mut rig,
        1,
        "the session's gh account is x, not rawphp\nFACTORY-DONE: not a url",
    );
    let BuildStep::Stuck { reason } = pass(&rig, &run) else {
        panic!("expected a stuck run");
    };
    assert!(reason.starts_with(MALFORMED_URL), "{reason}");
    assert_eq!(
        last_event(&rig, &run).cause.unwrap()["reason"],
        "session-stuck"
    );
}

#[test]
fn when_the_message_has_no_usable_marker_after_the_one_reminder() {
    for message in [
        "I changed some files.",
        "FACTORY-STOP: stuck\nThanks for waiting.",
        "FACTORY-STOP: stuck, sorry",
        "FACTORY-STOP: needs-info\n1. Why?",
        &format!("FACTORY-DONE: {URL12}\nbye"),
    ] {
        let (rig, run) = reminded_run(message);
        let step = pass(&rig, &run);
        assert_stuck(
            &rig,
            &run,
            &step,
            "session-stuck",
            NO_RESULT_LINE,
            None,
            Some(message),
        );
        assert!(steps_after(&rig, &run, 0).contains(&"result-line-reminded".to_owned()));
    }
}

#[test]
fn when_there_is_no_final_message_after_the_one_reminder() {
    for message in ["", "  \n"] {
        let (rig, run) = reminded_run(message);
        let step = pass(&rig, &run);
        assert_stuck(&rig, &run, &step, "session-stuck", NO_MESSAGE, None, None);
    }
}

#[test]
fn counts_only_the_known_terminal_statuses_as_ended() {
    for state in [
        SessionState::Idle,
        SessionState::Finished,
        SessionState::Failed,
        SessionState::Working,
    ] {
        let (mut rig, run) = built();
        show(&mut rig, state, 1, 1);
        say(&rig, "no marker");
        let step = pass(&rig, &run);
        match state {
            SessionState::Idle => assert_eq!(step, BuildStep::Reminded),
            SessionState::Working => assert_eq!(step, BuildStep::Running),
            _ => assert_eq!(step, BuildStep::Interrupted, "{state:?}"),
        }
    }
}

#[test]
fn when_the_run_ended_badly_with_its_status_and_no_reminder() {
    for state in [SessionState::Failed, SessionState::Finished] {
        let (mut rig, run) = built();
        show(&mut rig, state, 1, 1);
        say(&rig, "it crashed");
        let before = rig.events(&run).len();
        assert_eq!(pass(&rig, &run), BuildStep::Interrupted);
        no_writes(&rig);
        assert!(sends(&rig).is_empty());
        assert_eq!(rig.events(&run).len(), before);
    }
}

#[test]
fn when_the_thread_no_longer_exists() {
    let (mut rig, run) = built();
    rig.view = StoreView::builder().online(rig.machine).build();
    let before = rig.events(&run).len();
    assert_eq!(pass(&rig, &run), BuildStep::Interrupted);
    no_writes(&rig);
    assert_eq!(calls(&rig), vec![]);
    assert_eq!(rig.events(&run).len(), before);
}

#[test]
fn is_never_decided_by_a_transient_t3_error_which_writes_nothing() {
    for (state, question) in [
        (SessionState::Idle, false),
        (SessionState::Finished, false),
        (SessionState::WaitingForYou, true),
    ] {
        let (mut rig, run) = built();
        show_with(&mut rig, state, 1, 1, question);
        rig.worker
            .on_turn(Err(WorkerError::Unreachable("the machine is away".into())));
        let before = rig.events(&run).len();
        let error = advance(&rig.ctx(), &run).unwrap_err();
        assert!(matches!(error, RunError::Worker(_)), "{state:?}: {error}");
        no_writes(&rig);
        assert_eq!(rig.events(&run).len(), before, "{state:?}");
        assert!(sends(&rig).is_empty(), "{state:?}");
        if state == SessionState::Idle {
            say(&rig, DONE_MESSAGE);
            assert!(matches!(
                pass(&rig, &run),
                BuildStep::ReadyForGate { pr: 12, .. }
            ));
        }
    }
}
