
use super::*;

fn pass(rig: &Rig, run: &RunId) -> StopStep {
    advance(&rig.ctx(), run).unwrap()
}

fn requested() -> (Rig, RunId) {
    let mut rig = Rig::on_fake();
    let run = run_id(1);
    built(&mut rig, &run);
    rig.write(&run, stop_line());
    (rig, run)
}

#[test]
fn is_stuck_on_the_next_pass_with_its_session_ended_and_its_workspace_kept() {
    let (rig, run) = requested();
    assert_eq!(
        pass(&rig, &run),
        StopStep::Stuck {
            reason: STOPPED_BY_HAND.into()
        }
    );
    assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
    assert_eq!(rig.fake.assignees(REPO, ISSUE), Vec::<String>::new());
    assert_eq!(stuck_comments(&rig), 1);
    assert!(
        rig.fake
            .comments(REPO, ISSUE)
            .iter()
            .any(|c| c.contains(STOPPED_BY_HAND))
    );
    assert_eq!(calls(&rig), vec![Call::EndSessions { workspace: ws() }]);
    assert!(rig.finished(&run));
    let causes: Vec<_> = rig
        .events(&run)
        .into_iter()
        .skip_while(|e| e.event != "stop_requested")
        .filter(|e| ["stuck", "state_changed", "finished"].contains(&e.event.as_str()))
        .map(|e| e.cause.unwrap())
        .collect();
    assert_eq!(causes.len(), 3);
    assert!(
        causes
            .iter()
            .all(|cause| cause
                == &serde_json::json!({"step": "advance", "reason": "stop-requested"}))
    );
}

const ROUND_WS: &str = "00000000-0000-0000-0000-000000000f11";

fn round_ws() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0xf11))
}

fn round_being_set_up(steps: &[String]) -> (Rig, RunId) {
    let (mut rig, run) = (Rig::on_fake(), run_id(1));
    built(&mut rig, &run);
    rig.write(
        &run,
        Event::PrOpened {
            pr: 12,
            url: "https://github.com/rawphp/softfac/pull/12".into(),
        },
    );
    rig.moved(&run, State::Building, State::PrOpen);
    let decision = Event::FeedbackRelaunching {
        n: 1,
        branch: BRANCH.into(),
        items: vec!["review:11".into()],
        left: vec![],
        message: "Please rename it.".into(),
    };
    rig.write(&run, decision.clone());
    rig.moved(&run, State::PrOpen, State::Building);
    rig.write(&run, decision);
    for step in steps {
        rig.step(&run, step);
    }
    rig.write(&run, stop_line());
    rig.fake.set_labels(REPO, ISSUE, &["factory:building"]);
    rig.fake.set_assignees(REPO, ISSUE, &[LOGIN]);
    let mut view = StoreView::builder().online(rig.machine);
    if steps
        .iter()
        .any(|step| step.starts_with("feedback-workspace"))
    {
        view = view.workspace(workspace_record(rig.machine, round_ws(), "fac/8-1-f1"));
    }
    rig.view = view.build();
    (rig, run)
}

#[test]
fn during_a_rounds_set_up_ends_the_sessions_of_the_rounds_workspace_not_the_old_one() {
    let (rig, run) = round_being_set_up(&[
        "feedback-requested 1 fac/8-1-f1".into(),
        format!("feedback-workspace 1 {ROUND_WS}"),
        "feedback-sending 1".into(),
    ]);
    assert_eq!(
        pass(&rig, &run),
        StopStep::Stuck {
            reason: STOPPED_BY_HAND.into()
        }
    );
    assert_eq!(
        calls(&rig),
        vec![Call::EndSessions {
            workspace: round_ws()
        }]
    );
    assert!(rig.finished(&run));
    assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
}

#[test]
fn before_a_round_has_a_workspace_ends_nothing_and_still_goes_stuck() {
    let (rig, run) = round_being_set_up(&["feedback-requested 1 fac/8-1-f1".into()]);
    assert_eq!(
        pass(&rig, &run),
        StopStep::Stuck {
            reason: STOPPED_BY_HAND.into()
        }
    );
    assert!(calls(&rig).is_empty(), "{:?}", calls(&rig));
    assert!(rig.finished(&run));
    assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
}

const RESUME_WS: &str = "00000000-0000-0000-0000-000000000b11";

fn resume_ws() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0xb11))
}

fn resume_being_set_up(steps: &[String]) -> (Rig, RunId) {
    let (mut rig, run) = requested();
    rig.write(
        &run,
        Event::SessionInterrupted {
            resumes: 1,
            relaunch: false,
            run_ordinal: None,
            branch: Some(BRANCH.into()),
            t3_error: None,
            ended_in_pass: 1,
        },
    );
    for step in steps {
        rig.step(&run, step);
    }
    if steps
        .iter()
        .any(|step| step.starts_with("resume-workspace"))
    {
        rig.view = StoreView::builder()
            .online(rig.machine)
            .workspace(workspace_record(rig.machine, resume_ws(), "fac/8-1-r1"))
            .build();
    }
    (rig, run)
}

#[test]
fn during_a_resumes_set_up_ends_the_sessions_of_the_resumes_workspace_not_the_old_one() {
    let (rig, run) = resume_being_set_up(&[
        "resume-requested 1 fac/8-1-r1".into(),
        format!("resume-workspace 1 {RESUME_WS}"),
        "resume-sending 1".into(),
    ]);
    assert_eq!(
        pass(&rig, &run),
        StopStep::Stuck {
            reason: STOPPED_BY_HAND.into()
        }
    );
    assert_eq!(
        calls(&rig),
        vec![Call::EndSessions {
            workspace: resume_ws()
        }]
    );
    assert!(rig.finished(&run));
}

#[test]
fn a_stop_after_a_resume_started_ending_its_sessions_ends_them_again() {
    let (rig, run) = resume_being_set_up(&[
        format!("resume-workspace 1 {RESUME_WS}"),
        "resume-sending 1".into(),
        "resume-ending-sessions 1".into(),
    ]);
    assert!(matches!(pass(&rig, &run), StopStep::Stuck { .. }));
    assert_eq!(
        calls(&rig),
        vec![Call::EndSessions {
            workspace: resume_ws()
        }]
    );
}

#[test]
fn a_stop_after_a_resumes_ending_sessions_step_alone_ends_them() {
    let (rig, run) = resume_being_set_up(&[
        format!("resume-workspace 1 {RESUME_WS}"),
        "resume-ending-sessions 1".into(),
    ]);
    assert!(matches!(pass(&rig, &run), StopStep::Stuck { .. }));
    assert_eq!(
        calls(&rig),
        vec![Call::EndSessions {
            workspace: resume_ws()
        }]
    );
}

#[test]
fn a_stop_after_a_resume_workspace_and_before_its_start_ends_nothing() {
    let (rig, run) = resume_being_set_up(&[
        "resume-requested 1 fac/8-1-r1".into(),
        format!("resume-workspace 1 {RESUME_WS}"),
    ]);
    assert!(matches!(pass(&rig, &run), StopStep::Stuck { .. }));
    assert!(calls(&rig).is_empty(), "{:?}", calls(&rig));
    assert!(rig.finished(&run));
}

#[test]
fn a_stop_after_a_new_machines_resume_workspace_and_before_its_start_ends_nothing() {
    const NEXT_MACHINE: &str = "00000000-0000-0000-0000-000000000c22";
    for moved in ["resume-machine", "resume-machine-given-up"] {
        for ended in [false, true] {
            let mut steps = vec![
                "resume-requested 1 fac/8-1-r1".to_owned(),
                format!("resume-workspace 1 {RESUME_WS}"),
                "resume-sending 1".to_owned(),
            ];
            if ended {
                steps.push("resume-ending-sessions 1".into());
            }
            steps.extend([
                format!("{moved} 1 {NEXT_MACHINE}"),
                "resume-requested 1 fac/8-1-r1".into(),
                format!("resume-workspace 1 {RESUME_WS}"),
            ]);
            let (rig, run) = resume_being_set_up(&steps);
            assert!(matches!(pass(&rig, &run), StopStep::Stuck { .. }));
            assert!(calls(&rig).is_empty(), "{moved} {ended}: {:?}", calls(&rig));
            assert!(rig.finished(&run));
        }
    }
}

#[test]
fn a_machine_given_up_after_a_resume_workspace_is_not_the_stops_target() {
    let (rig, run) = resume_being_set_up(&[
        "resume-requested 1 fac/8-1-r1".into(),
        format!("resume-workspace 1 {RESUME_WS}"),
        "resume-sending 1".into(),
        format!("resume-machine-given-up 1 {RESUME_WS}"),
    ]);
    assert!(matches!(pass(&rig, &run), StopStep::Stuck { .. }));
    assert_eq!(calls(&rig), vec![Call::EndSessions { workspace: ws() }]);
}

#[test]
fn a_rate_limited_interruption_after_an_older_resume_does_not_aim_the_stop_at_its_workspace() {
    let (rig, run) = resume_being_set_up(&[
        "resume-requested 1 fac/8-1-r1".into(),
        format!("resume-workspace 1 {RESUME_WS}"),
        "resume-sending 1".into(),
    ]);
    rig.write(
        &run,
        Event::SessionRateLimited {
            run_ordinal: 2,
            branch: None,
            resumes: 1,
            model: None,
        },
    );
    assert!(matches!(pass(&rig, &run), StopStep::Stuck { .. }));
    assert_eq!(calls(&rig), vec![Call::EndSessions { workspace: ws() }]);
}

#[test]
fn before_a_resume_has_a_workspace_a_stop_keeps_ending_the_builds_session() {
    let (rig, run) = resume_being_set_up(&["resume-requested 1 fac/8-1-r1".into()]);
    assert!(matches!(pass(&rig, &run), StopStep::Stuck { .. }));
    assert_eq!(calls(&rig), vec![Call::EndSessions { workspace: ws() }]);
}

mod the_live_location {
    use super::*;

    fn stuck_comment(rig: &Rig) -> String {
        rig.fake
            .comments(REPO, ISSUE)
            .into_iter()
            .find(|body| body.contains("could not finish this issue"))
            .expect("a stuck comment")
    }

    #[test]
    fn a_stop_during_a_resumes_set_up_names_the_machine_of_the_session_it_placed() {
        let (rig, run) = resume_being_set_up(&[
            "resume-requested 1 fac/8-1-r1".into(),
            format!("resume-workspace 1 {RESUME_WS}"),
        ]);
        assert!(matches!(pass(&rig, &run), StopStep::Stuck { .. }));
        let comment = stuck_comment(&rig);
        assert!(comment.contains("Machine:"), "{comment}");
    }

    #[test]
    fn a_stop_before_a_round_has_a_workspace_names_the_machine_of_the_session_it_placed() {
        let (rig, run) = round_being_set_up(&["feedback-requested 1 fac/8-1-f1".into()]);
        assert!(matches!(pass(&rig, &run), StopStep::Stuck { .. }));
        let comment = stuck_comment(&rig);
        assert!(comment.contains("Machine:"), "{comment}");
    }

    #[test]
    fn a_stop_of_the_builds_session_names_its_machine_in_its_comment() {
        let (rig, run) = resume_being_set_up(&["resume-requested 1 fac/8-1-r1".into()]);
        assert!(matches!(pass(&rig, &run), StopStep::Stuck { .. }));
        let comment = stuck_comment(&rig);
        assert!(comment.contains("Machine:"), "{comment}");
    }
}

#[test]
fn is_never_stuck_twice() {
    let (rig, run) = requested();
    pass(&rig, &run);
    let events = rig.events(&run).len();
    let writes = rig.fake.writes().len();
    assert_eq!(pass(&rig, &run), StopStep::Skipped { why: "finished" });
    assert_eq!(rig.events(&run).len(), events);
    assert_eq!(rig.fake.writes().len(), writes);
    assert_eq!(calls(&rig).len(), 1);
}

#[test]
fn cut_short_is_finished_once_from_the_ledger() {
    let (rig, run) = requested();
    rig.fake.fail(Op::CreateIssueComment, 1);
    assert!(advance(&rig.ctx(), &run).is_err());
    assert!(
        rig.steps(&run)
            .iter()
            .any(|step| step.starts_with("stuck-stop"))
    );
    assert!(
        rig.steps(&run)
            .iter()
            .any(|step| step.starts_with("stuck-commenting"))
    );
    assert_eq!(stuck_comments(&rig), 0);
    assert!(!rig.finished(&run));
    assert_eq!(
        pass(&rig, &run),
        StopStep::Stuck {
            reason: STOPPED_BY_HAND.into()
        }
    );
    assert!(rig.finished(&run));
    assert_eq!(stuck_comments(&rig), 1);
    assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
    assert_eq!(pass(&rig, &run), StopStep::Skipped { why: "finished" });
    assert_eq!(stuck_comments(&rig), 1);
}

#[test]
fn finishes_the_stuck_decision_another_step_began_with_its_words() {
    let (rig, run) = requested();
    rig.step(
                &run,
                "stuck-stop {\"code\":\"session-stuck\",\"stop\":{\"reason\":\"the session said it was stuck\"}}",
            );
    assert_eq!(
        pass(&rig, &run),
        StopStep::Stuck {
            reason: "the session said it was stuck".into()
        }
    );
    assert!(rig.finished(&run));
    assert_eq!(stuck_comments(&rig), 1);
}

mod a_stuck_decision_replayed {
    use super::*;

    #[test]
    fn finishes_with_the_newest_detail_step_in_the_ledger_and_keeps_it_off_the_issue() {
        let (rig, run) = requested();
        rig.step(&run, "stuck-detail the private words");
        rig.step(
            &run,
            "stuck-stop {\"code\":\"session-stuck\",\"stop\":{\"reason\":\"said so\"}}",
        );
        assert_eq!(
            pass(&rig, &run),
            StopStep::Stuck {
                reason: "the private words".into()
            }
        );
        let stuck = rig
            .events(&run)
            .into_iter()
            .rfind(|e| e.event == "stuck")
            .unwrap();
        assert_eq!(stuck.data["reason"], "the private words");
        let comments = rig.fake.comments(REPO, ISSUE);
        assert!(
            comments.iter().any(|c| c.contains("Reason: said so")),
            "{comments:?}"
        );
        assert!(
            comments.iter().all(|c| !c.contains("the private words")),
            "{comments:?}"
        );
    }

    #[test]
    fn a_stuck_line_with_no_decision_is_finished_as_resumed_with_its_words_and_no_second_comment() {
        let (rig, run) = requested();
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
            StopStep::Stuck {
                reason: "gave up".into()
            }
        );
        assert!(rig.finished(&run));
        let finished = rig
            .events(&run)
            .into_iter()
            .rfind(|e| e.event == "finished")
            .unwrap();
        assert_eq!(
            finished.cause.unwrap()["reason"],
            StuckCode::StuckResumed.as_str()
        );
        assert!(
            rig.events(&run)[before..]
                .iter()
                .all(|e| e.event != "stuck")
        );
        assert_eq!(stuck_comments(&rig), 0);
        assert_eq!(rig.fake.labels(REPO, ISSUE), vec!["factory:stuck"]);
        assert!(rig.fake.assignees(REPO, ISSUE).is_empty());
    }
}

#[test]
fn a_stuck_decision_begun_on_an_issue_a_person_closed_abandons_the_run() {
    let (mut rig, run) = requested();
    rig.step(
        &run,
        "stuck-stop {\"code\":\"session-stuck\",\"stop\":{\"reason\":\"said so\"}}",
    );
    rig.fake.set_closed(REPO, ISSUE, true);
    rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
    assert_eq!(pass(&rig, &run), StopStep::Abandoned);
    assert!(rig.finished(&run));
    assert!(rig.fake.writes().is_empty());
}

#[test]
fn is_left_to_gating_while_the_gate_holds_the_run() {
    let (rig, run) = requested();
    rig.step(
        &run,
        &format!("gate-requested 1 1 {SHA} {SHA} {}", rig.machine),
    );
    let events = rig.events(&run).len();
    assert_eq!(pass(&rig, &run), StopStep::GateHolds);
    assert_eq!(rig.events(&run).len(), events);
    assert!(calls(&rig).is_empty());
    assert!(rig.fake.writes().is_empty());
}

#[test]
fn is_left_to_gating_while_a_recorded_pass_is_finished() {
    let (rig, run) = requested();
    rig.ledger
        .write(
            &run,
            &Event::StepChanged {
                step: format!("gate-passed {SHA} 1"),
            },
            &Cause::new(CauseStep::Gate, "gate-passed").attempt(1),
        )
        .unwrap();
    assert_eq!(pass(&rig, &run), StopStep::GateHolds);
    assert!(calls(&rig).is_empty());
    assert!(!rig.finished(&run));
}

#[test]
fn is_dropped_once_the_gate_passed_and_the_run_is_in_pr_open() {
    let (rig, run) = requested();
    rig.moved(&run, State::Building, State::PrOpen);
    let events = rig.events(&run).len();
    assert_eq!(
        pass(&rig, &run),
        StopStep::Skipped {
            why: "not-building"
        }
    );
    assert_eq!(rig.events(&run).len(), events);
    assert!(calls(&rig).is_empty());
    assert!(rig.fake.writes().is_empty());
}

#[test]
fn skips_a_run_nobody_asked_to_stop() {
    let mut rig = Rig::on_fake();
    let run = run_id(1);
    built(&mut rig, &run);
    assert_eq!(
        pass(&rig, &run),
        StopStep::Skipped {
            why: "no-stop-requested"
        }
    );
    assert!(calls(&rig).is_empty());
}

#[test]
fn wins_over_an_interruption_owed_to_the_run() {
    let (rig, run) = requested();
    rig.write(
        &run,
        Event::SessionInterrupted {
            resumes: 1,
            relaunch: false,
            run_ordinal: None,
            branch: Some(BRANCH.into()),
            t3_error: None,
            ended_in_pass: 1,
        },
    );
    assert_eq!(
        pass(&rig, &run),
        StopStep::Stuck {
            reason: STOPPED_BY_HAND.into()
        }
    );
    assert!(rig.finished(&run));
}

#[test]
fn a_person_closing_the_issue_abandons_the_run_before_the_stop() {
    let (rig, run) = requested();
    rig.fake.set_closed(REPO, ISSUE, true);
    assert_eq!(pass(&rig, &run), StopStep::Abandoned);
    assert!(rig.finished(&run));
    assert!(rig.fake.writes().is_empty());
    assert_eq!(calls(&rig), vec![Call::EndSessions { workspace: ws() }]);
}

#[test]
fn a_person_closing_the_issue_the_snapshot_still_holds_abandons_the_run_before_the_stop() {
    let (mut rig, run) = requested();
    rig.fake.set_closed(REPO, ISSUE, true);
    rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
    assert_eq!(pass(&rig, &run), StopStep::Abandoned);
    assert!(rig.finished(&run));
    assert!(rig.fake.writes().is_empty());
    assert_eq!(counted(&rig.fake, Op::Issue, ISSUE), 1);
}

#[test]
fn a_person_closing_the_issue_abandons_a_run_whose_workspace_is_archived_in_one_pass() {
    let (mut rig, run) = requested();
    rig.fake.set_closed(REPO, ISSUE, true);
    let mut archived = workspace_record(rig.machine, ws(), BRANCH);
    archived.deleted = true;
    rig.view = StoreView::builder()
        .online(rig.machine)
        .workspace(archived)
        .build();
    rig.worker
        .on_end_sessions(Err(crate::factory::worker::WorkerError::Failed(
            "no workspace here".into(),
        )));
    assert_eq!(pass(&rig, &run), StopStep::Abandoned);
    assert!(rig.finished(&run));
    assert!(calls(&rig).is_empty(), "nothing asked of the owner");
}

#[test]
fn the_runs_own_merged_pull_request_that_closed_the_issue_ends_it() {
    let (rig, run) = requested();
    rig.write(
        &run,
        Event::PrOpened {
            pr: 12,
            url: "https://github.com/rawphp/softfac/pull/12".into(),
        },
    );
    rig.fake.set_closed(REPO, ISSUE, true);
    let mut merged = pull(PullState::Merged);
    merged.is_draft = false;
    rig.fake.set_pull(REPO, merged);
    assert_eq!(pass(&rig, &run), StopStep::Ended);
    assert!(rig.finished(&run));
    assert!(rig.fake.writes().is_empty());
}

#[test]
fn asks_nothing_of_a_machine_unreachable_for_fifteen_minutes() {
    let (mut rig, run) = requested();
    rig.view = cut_off(&rig, crate::factory::runs::progress::UNREACHABLE_FOR);
    assert_eq!(
        pass(&rig, &run),
        StopStep::Stuck {
            reason: STOPPED_BY_HAND.into()
        }
    );
    assert!(calls(&rig).is_empty());
    assert!(rig.finished(&run));
}

#[test]
fn asks_a_machine_unreachable_for_less_and_is_cut_short_when_it_cannot_be_reached() {
    let (mut rig, run) = requested();
    rig.view = cut_off(&rig, Duration::from_secs(60));
    rig.worker
        .on_end_sessions(Err(crate::factory::worker::WorkerError::Unreachable(
            "timed out".into(),
        )));
    let events = rig.events(&run).len();
    assert!(advance(&rig.ctx(), &run).is_err());
    assert_eq!(rig.events(&run).len(), events);
    assert!(rig.fake.writes().is_empty());
    assert!(matches!(pass(&rig, &run), StopStep::Stuck { .. }));
    assert_eq!(calls(&rig).len(), 2);
}

#[test]
fn does_nothing_when_the_lease_is_lost() {
    let (mut rig, run) = requested();
    rig.guard = Box::new(Lost);
    let events = rig.events(&run).len();
    let error = advance(&rig.ctx(), &run).unwrap_err();
    assert!(matches!(error, RunError::LeaseLost(_)), "{error}");
    assert_eq!(rig.events(&run).len(), events);
    assert!(calls(&rig).is_empty());
}
