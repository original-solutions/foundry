use super::*;

mod gate_required_ci_checks {
    use super::*;

    const GREEN: &[(&str, &str, Option<&str>)] = &[("ci", "completed", Some("success"))];
    const RED: &[(&str, &str, Option<&str>)] = &[("ci", "completed", Some("failure"))];
    const BUSY: &[(&str, &str, Option<&str>)] = &[("ci", "in_progress", None)];

    fn gated_with(
        rig: &mut Rig,
        run: &RunId,
        hub: &Hub,
        runs: &[(&str, &str, Option<&str>)],
    ) -> GateStep {
        rig.config.required_checks = vec!["ci".into()];
        hub.set_checks(HEAD, runs);
        gated(rig, run, 0, PASS_TAIL)
    }

    fn go_after(rig: &Rig, run: &RunId, minutes: u64) -> Result<GateStep, RunError> {
        rig.clock.advance(Duration::from_secs(minutes * 60));
        try_go(rig, run)
    }

    fn check_reads(hub: &Hub) -> usize {
        hub.reads()
            .iter()
            .filter(|read| read.contains("check-runs"))
            .count()
    }

    fn red(name: &str) -> FailedCheck {
        FailedCheck {
            name: name.into(),
            conclusion: "failure".into(),
            url: None,
        }
    }

    #[test]
    fn a_pass_with_required_checks_that_have_all_passed_marks_the_pr_ready() {
        let (mut rig, run, hub) = built();
        assert_eq!(
            gated_with(&mut rig, &run, &hub, GREEN),
            GateStep::Passed { pr: 12 }
        );
        let read: Vec<_> = rig
            .events(&run)
            .into_iter()
            .filter(|event| event.event == "checks_read")
            .collect();
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].data["sha"], HEAD);
        assert_eq!(
            read[0].data["checks"],
            json!([{"name": "ci", "state": "passed"}])
        );
        assert_eq!(rig.sim.labels(), ["factory:pr-open"]);
        assert!(!hub.lock().pulls[&12].draft);
    }

    #[test]
    fn the_attempt_shown_stays_the_one_that_passed_until_new_commits_need_the_next() {
        let (mut rig, run, hub) = built();
        let shown = |rig: &Rig| {
            let events = rig.events(&run);
            let seen = read_progress(&events);
            assert_ne!(seen.state, Some(State::PrOpen));
            gate_attempt(&events, &seen)
        };
        assert_eq!(
            gated_with(&mut rig, &run, &hub, &[("ci", "in_progress", None)]),
            GateStep::ChecksPending
        );
        assert!(has_step(&rig, &run, "gate-passed "));
        assert_eq!(shown(&rig), Some(1));
        hub.set_head(MOVED);
        assert_eq!(go_after(&rig, &run, 5).unwrap(), GateStep::NotReady);
        assert_eq!(shown(&rig), Some(2));
    }

    #[test]
    fn a_project_with_no_required_checks_never_reads_them() {
        let (mut rig, run, hub) = built();
        assert_eq!(
            gated(&mut rig, &run, 0, PASS_TAIL),
            GateStep::Passed { pr: 12 }
        );
        assert_eq!(check_reads(&hub), 0);
        assert_eq!(event_count(&rig, &run, "checks_read"), 0);
    }

    #[test]
    fn a_pass_waits_for_checks_that_are_pending_or_missing_and_reads_them_again_on_the_same_commit()
    {
        for (pending, label) in [(BUSY, "pending"), (&[][..], "missing")] {
            let (mut rig, run, hub) = built();
            assert_eq!(
                gated_with(&mut rig, &run, &hub, pending),
                GateStep::ChecksPending,
                "{label}"
            );
            assert!(has_step(&rig, &run, "gate-passed "));
            assert_eq!(event_count(&rig, &run, "checks_read"), 0, "{label}");
            no_writes(&rig);
            assert_eq!(go(&rig, &run), GateStep::ChecksPending, "{label}");
            assert_eq!(check_reads(&hub), 2, "{label}");
            assert_eq!(creates(&rig), 1);
            hub.set_checks(HEAD, GREEN);
            assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 }, "{label}");
            assert_eq!(creates(&rig), 1);
        }
    }

    #[test]
    fn a_failed_check_wakes_the_build_workspace_before_it_is_sent() {
        let (mut rig, run, hub) = built();
        assert_eq!(
            gated_with(&mut rig, &run, &hub, RED),
            GateStep::SentBack { attempt: 1 }
        );
        woke_before_the_send(&rig);
    }

    #[test]
    fn a_failed_check_goes_back_into_the_session_and_uses_a_gate_attempt() {
        let (mut rig, run, hub) = built();
        assert_eq!(
            gated_with(&mut rig, &run, &hub, RED),
            GateStep::SentBack { attempt: 1 }
        );
        assert_eq!(
            sends(&rig),
            vec![sent(
                1,
                messages::check_failed(HEAD, &[red("ci")], BODY_PATH)
            )]
        );
        assert_eq!(event_count(&rig, &run, "gate_sent_back"), 1);
        assert_eq!(event_count(&rig, &run, "checks_read"), 1);
        assert_eq!(rig.sim.labels(), ["factory:building"]);
        reported_again(&mut rig, &run, &hub, 2);
        rig.worker.on_create(Ok(gate_ws(2)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(has_step(&rig, &run, &format!("gate-requested 2 2 {HEAD}")));
    }

    #[test]
    fn a_failed_check_is_reported_even_while_another_is_pending_and_every_failed_one_is_named() {
        let (mut rig, run, hub) = built();
        rig.config.required_checks = vec!["lint".into(), "test".into(), "docs".into()];
        hub.set_checks(
            HEAD,
            &[
                ("lint", "completed", Some("failure")),
                ("test", "completed", Some("failure")),
                ("docs", "in_progress", None),
            ],
        );
        assert_eq!(
            gated(&mut rig, &run, 0, PASS_TAIL),
            GateStep::SentBack { attempt: 1 }
        );
        assert_eq!(
            sends(&rig),
            vec![sent(
                1,
                messages::check_failed(HEAD, &[red("lint"), red("test")], BODY_PATH)
            )]
        );
    }

    #[test]
    fn a_failed_check_on_the_last_attempt_is_stuck_like_a_failed_command() {
        let (mut rig, run, hub) = built();
        rig.config.limits.gate_retries = 0;
        let step = gated_with(&mut rig, &run, &hub, RED);
        assert_stuck(
            &rig,
            &run,
            &step,
            "checks-retries-used-up",
            "the required checks failed after 1 attempt",
        );
        let text = messages::checks_failure_text(HEAD, &[red("ci")]);
        assert_eq!(
            step,
            GateStep::Stuck {
                reason: format!(
                    "the required checks failed after 1 attempt\n\n{}",
                    messages::prepare_output_tail(&text)
                )
            }
        );
        assert_eq!(sends(&rig), vec![]);
    }

    #[test]
    fn a_failed_check_after_the_retries_are_used_says_how_many_attempts_there_were() {
        let (mut rig, run, hub) = built();
        rig.config.limits.gate_retries = 1;
        assert_eq!(
            gated_with(&mut rig, &run, &hub, RED),
            GateStep::SentBack { attempt: 1 }
        );
        reported_again(&mut rig, &run, &hub, 2);
        place(&mut rig, &run, 2, 2);
        let step = ends(&mut rig, &run, 2, 2, 0, PASS_TAIL);
        assert_stuck(
            &rig,
            &run,
            &step,
            "checks-retries-used-up",
            "the required checks failed after 2 attempts",
        );
    }

    #[test]
    fn checks_that_have_not_finished_when_the_limit_ends_send_the_issue_to_stuck() {
        let (mut rig, run, hub) = built();
        assert_eq!(
            gated_with(&mut rig, &run, &hub, BUSY),
            GateStep::ChecksPending
        );
        assert_eq!(go_after(&rig, &run, 29).unwrap(), GateStep::ChecksPending);
        let step = go_after(&rig, &run, 2).unwrap();
        assert_stuck(
            &rig,
            &run,
            &step,
            "checks-timed-out",
            "the required checks did not finish within 30 minutes",
        );
        let read = rig
            .events(&run)
            .into_iter()
            .find(|event| event.event == "checks_read")
            .expect("the read that timed out");
        assert_eq!(read.cause.unwrap()["reason"], "checks-timed-out");
    }

    #[test]
    fn a_check_that_never_appeared_when_the_limit_ends_has_its_own_fixed_reason() {
        let (mut rig, run, hub) = built();
        assert_eq!(
            gated_with(&mut rig, &run, &hub, &[]),
            GateStep::ChecksPending
        );
        let step = go_after(&rig, &run, 31).unwrap();
        assert_stuck(
            &rig,
            &run,
            &step,
            "checks-timed-out",
            "a required check was not reported within 30 minutes",
        );
    }

    #[test]
    fn a_timed_out_read_recorded_before_a_crash_is_the_decision_even_if_the_checks_pass_later() {
        let (mut rig, run, hub) = built();
        gated_with(&mut rig, &run, &hub, BUSY);
        rig.guard = Box::new(HeldFor::new(4));
        assert!(matches!(
            go_after(&rig, &run, 31),
            Err(RunError::LeaseLost(_))
        ));
        assert_eq!(event_count(&rig, &run, "checks_read"), 1);
        rig.guard = Box::new(AlwaysHeld(1));
        hub.set_checks(HEAD, GREEN);
        let step = try_go(&rig, &run).unwrap();
        assert_stuck(
            &rig,
            &run,
            &step,
            "checks-timed-out",
            "the required checks did not finish within 30 minutes",
        );
        assert!(!rig.sim.writes().iter().any(|w| w.contains("pr ready 12")));
    }

    #[test]
    fn checks_that_have_passed_when_the_limit_ends_still_count() {
        let (mut rig, run, hub) = built();
        gated_with(&mut rig, &run, &hub, BUSY);
        hub.set_checks(HEAD, GREEN);
        assert_eq!(
            go_after(&rig, &run, 31).unwrap(),
            GateStep::Passed { pr: 12 }
        );
    }

    #[test]
    fn a_head_that_moved_while_the_checks_ran_is_gated_again_and_nothing_is_marked_ready() {
        let (mut rig, run, hub) = built();
        assert_eq!(
            gated_with(&mut rig, &run, &hub, BUSY),
            GateStep::ChecksPending
        );
        hub.set_head(MOVED);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert!(!rig.sim.writes().iter().any(|w| w.contains("pr ready 12")));
        assert_eq!(rig.sim.labels(), ["factory:building"]);
        rig.worker.on_create(Ok(gate_ws(2)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(has_step(&rig, &run, &format!("gate-requested 2 2 {MOVED}")));
    }

    #[test]
    fn a_pull_request_that_is_no_longer_open_is_not_marked_ready_and_the_checks_are_not_read() {
        let (mut rig, run, hub) = built();
        gated_with(&mut rig, &run, &hub, BUSY);
        let reads = check_reads(&hub);
        hub.set_state("MERGED");
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(check_reads(&hub), reads);
        assert!(
            !rig.sim
                .writes()
                .iter()
                .any(|w| w.contains("pr ready 12") || w.contains("pr comment"))
        );
        assert_eq!(rig.sim.labels(), ["factory:pr-open"]);
    }

    #[test]
    fn a_pass_whose_checks_were_all_read_as_passed_does_not_read_them_again_after_a_crash() {
        let mut cut_after_the_read = 0;
        for checks in 1..=14 {
            let (mut rig, run, hub) = built();
            rig.config.required_checks = vec!["ci".into()];
            hub.set_checks(HEAD, GREEN);
            place(&mut rig, &run, 1, 1);
            show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
            rig.worker.on_tail(Ok(PASS_TAIL.into()));
            rig.guard = Box::new(HeldFor::new(checks));
            let first = try_go(&rig, &run);
            let reads = check_reads(&hub);
            if first.is_err() && event_count(&rig, &run, "checks_read") == 1 {
                cut_after_the_read += 1;
                rig.guard = Box::new(AlwaysHeld(1));
                assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 }, "{checks}");
                assert_eq!(check_reads(&hub), reads, "{checks}");
            }
        }
        assert!(
            cut_after_the_read > 0,
            "a cut fell after the read was recorded"
        );
    }

    #[test]
    fn a_failure_whose_send_reached_the_session_is_recorded_even_though_the_head_moved() {
        let (mut rig, run, hub) = built();
        rig.config.required_checks = vec!["ci".into()];
        hub.set_checks(HEAD, RED);
        place(&mut rig, &run, 1, 1);
        rig.worker.on_send(Err(SendRefused::Failed {
            reason: "the answer was lost".into(),
            prompts: Some(1),
        }));
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Send(_))));
        hub.set_head(MOVED);
        rig.worker.on_send(Err(SendRefused::CountRose { now: 2 }));
        show(&mut rig, &run, SessionState::Idle, 2, &[]);
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(event_count(&rig, &run, "gate_sent_back"), 1);
    }

    #[test]
    fn a_failed_check_waits_while_the_session_is_still_working_and_sends_nothing() {
        let (mut rig, run, hub) = built();
        gated_with(&mut rig, &run, &hub, BUSY);
        hub.set_checks(HEAD, RED);
        show(&mut rig, &run, SessionState::Working, 2, &[]);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert_eq!(sends(&rig), vec![]);
        assert_eq!(event_count(&rig, &run, "gate_sent_back"), 0);
    }

    #[test]
    fn a_failed_check_waits_when_the_session_has_no_run_ordinal() {
        let (mut rig, run, hub) = built();
        gated_with(&mut rig, &run, &hub, BUSY);
        hub.set_checks(HEAD, RED);
        show(&mut rig, &run, SessionState::Idle, 0, &[]);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert_eq!(sends(&rig), vec![]);
    }

    #[test]
    fn a_failure_that_may_not_have_reached_the_session_is_sent_again_under_the_same_command_id() {
        let (mut rig, run, hub) = built();
        rig.config.required_checks = vec!["ci".into()];
        hub.set_checks(HEAD, RED);
        place(&mut rig, &run, 1, 1);
        rig.worker.on_send(Err(SendRefused::Failed {
            reason: "the terminal did not answer".into(),
            prompts: Some(1),
        }));
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Send(_))));
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        let message = messages::check_failed(HEAD, &[red("ci")], BODY_PATH);
        assert_eq!(
            sends(&rig),
            vec![sent(1, message.clone()), sent(1, message)]
        );
        assert_eq!(event_count(&rig, &run, "gate_sent_back"), 1);
    }

    #[test]
    fn a_session_that_is_gone_when_a_failure_may_have_been_sent_is_stuck() {
        let (mut rig, run, hub) = built();
        rig.config.required_checks = vec!["ci".into()];
        hub.set_checks(HEAD, RED);
        place(&mut rig, &run, 1, 1);
        rig.worker.on_send(Err(SendRefused::Failed {
            reason: "the terminal did not answer".into(),
            prompts: Some(1),
        }));
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Send(_))));
        rig.view = gate_machine(StoreView::builder()).build();
        let step = go(&rig, &run);
        assert_stuck(&rig, &run, &step, "session-gone", SESSION_GONE);
    }

    #[test]
    fn a_session_that_is_gone_when_a_check_has_failed_is_stuck() {
        let (mut rig, run, hub) = built();
        gated_with(&mut rig, &run, &hub, BUSY);
        hub.set_checks(HEAD, RED);
        rig.view = gate_machine(StoreView::builder()).build();
        let step = go(&rig, &run);
        assert_stuck(&rig, &run, &step, "session-gone", SESSION_GONE);
    }

    #[test]
    fn a_failing_read_of_the_checks_is_an_error_that_decides_nothing() {
        let (mut rig, run, hub) = built();
        gated_with(&mut rig, &run, &hub, BUSY);
        hub.set_checks(HEAD, GREEN);
        hub.fail("check-runs", 1);
        let before = rig.events(&run).len();
        assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
        assert_eq!(rig.events(&run).len(), before);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
    }

    #[test]
    fn a_failed_check_read_before_a_lost_send_is_the_decision_even_if_the_check_passes_on_a_rerun()
    {
        let (mut rig, run, hub) = built();
        rig.config.required_checks = vec!["ci".into()];
        hub.set_checks(HEAD, RED);
        place(&mut rig, &run, 1, 1);
        rig.worker.on_send(Err(SendRefused::Failed {
            reason: "the terminal did not answer".into(),
            prompts: Some(1),
        }));
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Send(_))));
        hub.set_checks(HEAD, GREEN);
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert!(
            !rig.sim
                .writes()
                .iter()
                .any(|w| w.contains("pr ready 12") && !w.contains("--undo"))
        );
    }

    #[test]
    fn a_failed_check_read_before_a_lost_send_is_not_timed_out_while_the_session_waits() {
        let (mut rig, run, hub) = built();
        rig.config.required_checks = vec!["ci".into()];
        hub.set_checks(HEAD, RED);
        place(&mut rig, &run, 1, 1);
        rig.worker.on_send(Err(SendRefused::Failed {
            reason: "the terminal did not answer".into(),
            prompts: Some(1),
        }));
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Send(_))));
        show(&mut rig, &run, SessionState::Working, 2, &[]);
        assert_eq!(go_after(&rig, &run, 31).unwrap(), GateStep::NotReady);
        assert!(!rig.finished(&run));
    }

    #[test]
    fn a_failed_check_puts_a_pr_someone_marked_ready_while_the_checks_ran_back_to_draft() {
        let (mut rig, run, hub) = built();
        gated_with(&mut rig, &run, &hub, BUSY);
        hub.set_draft(false);
        hub.set_checks(HEAD, RED);
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert!(hub.lock().pulls[&12].draft);
        assert_eq!(event_count(&rig, &run, "pr_set_draft"), 1);
    }

    #[test]
    fn a_failed_check_whose_pr_cannot_be_put_back_to_draft_sends_the_issue_to_stuck() {
        let (mut rig, run, hub) = built();
        gated_with(&mut rig, &run, &hub, BUSY);
        hub.set_draft(false);
        hub.set_checks(HEAD, RED);
        rig.sim.fail("--undo", 2);
        let step = go(&rig, &run);
        assert_stuck(
            &rig,
            &run,
            &step,
            "pr-not-bound",
            "the session reported PR #12 but it is not a draft",
        );
        assert_eq!(sends(&rig), vec![]);
    }
}

mod ci_gate {
    use super::*;
    use crate::factory::github::read::{ACTIONS_APP_ID, MAX_LISTED_FILES};

    const OTHER_APP: u64 = 99;
    const ACTIONS: u64 = ACTIONS_APP_ID;

    fn in_ci(rig: &mut Rig) {
        rig.config.gate_in_ci = true;
        rig.config.required_checks = vec!["lint".into(), "test".into()];
    }

    fn ci_built() -> (Rig, RunId, Arc<Hub>) {
        let (mut rig, run, hub) = built();
        in_ci(&mut rig);
        hub.set_changed(&[("src/lib.rs", None)]);
        (rig, run, hub)
    }

    fn green(hub: &Hub, sha: &str) {
        hub.set_runs(
            sha,
            &[
                ("lint", "completed", Some("success"), ACTIONS),
                ("test", "completed", Some("success"), ACTIONS),
            ],
        );
    }

    fn busy(hub: &Hub, sha: &str) {
        hub.set_runs(
            sha,
            &[
                ("lint", "completed", Some("success"), ACTIONS),
                ("test", "in_progress", None, ACTIONS),
            ],
        );
    }

    fn test_ended(hub: &Hub, sha: &str, conclusion: &str) {
        hub.set_runs(
            sha,
            &[
                ("lint", "completed", Some("success"), ACTIONS),
                ("test", "completed", Some(conclusion), ACTIONS),
            ],
        );
    }

    fn passed(name: &str) -> CheckStatus {
        CheckStatus {
            name: name.into(),
            state: CheckState::Passed,
            conclusion: "success".into(),
            url: Some(run_url(name, ACTIONS)),
        }
    }

    fn ci_comment(sha: &str, attempt: u32) -> String {
        gate::ci_results_comment(&[passed("lint"), passed("test")], attempt, sha)
    }

    fn conflict_message() -> messages::Message {
        messages::gate_failed(
            &GateFailure::Conflict {
                base: "main".into(),
                paths: vec![],
            },
            BODY_PATH,
        )
    }

    fn waits(rig: &Rig, run: &RunId) -> Vec<String> {
        rig.steps(run)
            .into_iter()
            .filter(|step| step.starts_with("ci-waiting "))
            .collect()
    }

    fn wait_of(attempt: u32, sha: &str) -> String {
        format!("ci-waiting {attempt} {sha} 1 0 main")
    }

    fn go_without_a_slot(rig: &Rig, run: &RunId) -> GateStep {
        let mut none = Slots {
            runs_free: 1,
            gates_free: 0,
        };
        advance(
            &rig.ctx(),
            run,
            &shared(),
            &mut none,
            &crate::factory::placing::Alone,
        )
        .unwrap()
    }

    fn go_after(rig: &Rig, run: &RunId, minutes: u64) -> Result<GateStep, RunError> {
        rig.clock.advance(Duration::from_secs(minutes * 60));
        try_go(rig, run)
    }

    fn file_reads(hub: &Hub) -> usize {
        hub.reads()
            .iter()
            .filter(|read| read.contains("/files"))
            .count()
    }

    #[track_caller]
    fn gated_locally(rig: &mut Rig, run: &RunId) {
        rig.worker.on_create(Ok(gate_ws(1)));
        assert_eq!(go(rig, run), GateStep::Running);
        assert_eq!(creates(rig), 1);
        assert!(has_step(rig, run, &format!("gate-requested 1 1 {HEAD}")));
        assert_eq!(waits(rig, run), Vec::<String>::new());
    }

    fn comments_holding(rig: &Rig, needle: &str) -> Vec<String> {
        rig.sim
            .comments()
            .into_iter()
            .filter(|comment| comment.contains(needle))
            .map(|comment| {
                comment
                    .split("\n\n<!-- ")
                    .next()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect()
    }

    #[test]
    fn a_default_branch_pr_that_leaves_github_alone_waits_for_its_checks_with_no_workspace_or_slot()
    {
        let (rig, run, hub) = ci_built();
        busy(&hub, HEAD);
        assert_eq!(go_without_a_slot(&rig, &run), GateStep::ChecksPending);
        assert_eq!(waits(&rig, &run), [wait_of(1, HEAD)]);
        assert_eq!(creates(&rig), 0);
        assert!(!gate_running(&rig.events(&run)));
        assert!(!has_step(&rig, &run, "gate-passed "));
        assert_eq!(rig.sim.labels(), ["factory:building"]);
        assert!(hub.lock().pulls[&12].draft);
        green(&hub, HEAD);
        assert_eq!(go_without_a_slot(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(creates(&rig), 0);
        assert!(
            !host_calls(&rig)
                .iter()
                .any(|call| matches!(call, HostCall::Rest { .. }))
        );
        assert_eq!(calls(&rig), vec![end_of_build(), archive_of(workspace())]);
        assert_eq!(rig.sim.labels(), ["factory:pr-open"]);
        assert!(!hub.lock().pulls[&12].draft);
        assert!(has_step(&rig, &run, &format!("gate-passed {HEAD} 2")));
    }

    #[test]
    fn checks_that_have_all_passed_make_the_pr_ready_in_one_pass_and_the_slot_is_given_back() {
        let (rig, run, hub) = ci_built();
        green(&hub, HEAD);
        let mut slots = open_slots();
        assert_eq!(
            advance(
                &rig.ctx(),
                &run,
                &shared(),
                &mut slots,
                &crate::factory::placing::Alone
            )
            .unwrap(),
            GateStep::Passed { pr: 12 }
        );
        assert_eq!(slots.gates_free, 1, "no gate slot was taken");
        assert_eq!(creates(&rig), 0);
        assert_eq!(rig.sim.labels(), ["factory:pr-open"]);
        let writes = rig.sim.writes();
        assert!(
            written_at(&writes, "pr ready 12") < written_at(&writes, "pr comment 12"),
            "{writes:?}"
        );
        assert!(
            written_at(&writes, "pr comment 12") < written_at(&writes, "factory:pr-open"),
            "{writes:?}"
        );
    }

    #[test]
    fn a_pr_that_changes_anything_under_github_is_gated_locally() {
        let cases: [&[(&str, Option<&str>)]; 3] = [
            &[(".github/workflows/check.yml", None)],
            &[(".github", None)],
            &[("src/lib.rs", None), (".github/CODEOWNERS", None)],
        ];
        for changed in cases {
            let (mut rig, run, hub) = ci_built();
            hub.set_changed(changed);
            green(&hub, HEAD);
            gated_locally(&mut rig, &run);
        }
    }

    #[test]
    fn a_rename_out_of_github_is_gated_locally_by_its_old_path() {
        let (mut rig, run, hub) = ci_built();
        hub.set_changed(&[("ci/check.yml", Some(".github/workflows/check.yml"))]);
        green(&hub, HEAD);
        gated_locally(&mut rig, &run);
    }

    #[test]
    fn a_path_that_only_looks_like_github_is_not_guarded() {
        let (rig, run, hub) = ci_built();
        hub.set_changed(&[
            (".githubx/notes.md", None),
            ("docs/.github/workflows/x.yml", None),
            ("src/new.rs", Some(".github-old/x")),
        ]);
        green(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(creates(&rig), 0);
    }

    #[test]
    fn a_pr_whose_base_is_not_the_default_branch_is_gated_locally_without_reading_its_files() {
        let (mut rig, run, hub) = built_launch(Rig::new(), Some(BRANCH), None, Some("release"));
        in_ci(&mut rig);
        hub.edit(12, |pull| pull.base = "release".into());
        hub.set_tip("release", BASE_TIP);
        green(&hub, HEAD);
        gated_locally(&mut rig, &run);
        assert_eq!(file_reads(&hub), 0);
    }

    #[test]
    fn a_file_list_github_may_have_cut_short_is_gated_locally() {
        let (mut rig, run, hub) = ci_built();
        let names: Vec<String> = (0..MAX_LISTED_FILES)
            .map(|n| format!("src/f{n}.rs"))
            .collect();
        let files: Vec<(&str, Option<&str>)> =
            names.iter().map(|name| (name.as_str(), None)).collect();
        hub.set_changed(&files);
        green(&hub, HEAD);
        gated_locally(&mut rig, &run);
    }

    #[test]
    fn a_head_that_moves_between_the_two_head_reads_records_nothing_and_the_next_pass_decides_again()
     {
        let (rig, run, hub) = ci_built();
        green(&hub, MOVED);
        hub.set_head_after_files(MOVED);
        let before = rig.events(&run).len();
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert_eq!(rig.events(&run).len(), before);
        no_writes(&rig);
        assert_eq!(creates(&rig), 0);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(waits(&rig, &run), [wait_of(1, MOVED)]);
        assert_eq!(file_reads(&hub), 2);
    }

    #[test]
    fn a_base_that_changes_between_the_two_reads_records_nothing() {
        let (rig, run, hub) = ci_built();
        green(&hub, HEAD);
        hub.set_base_after_files("release");
        let before = rig.events(&run).len();
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert_eq!(rig.events(&run).len(), before);
        no_writes(&rig);
        assert_eq!(creates(&rig), 0);
    }

    #[test]
    fn a_changed_files_read_that_fails_places_and_records_nothing_and_the_next_pass_asks_again() {
        let (rig, run, hub) = ci_built();
        green(&hub, HEAD);
        hub.fail("/files", 1);
        let before = rig.events(&run).len();
        assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
        assert_eq!(rig.events(&run).len(), before);
        assert_eq!(creates(&rig), 0);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(file_reads(&hub), 2);
    }

    #[test]
    fn a_read_of_the_default_branch_that_fails_records_nothing_and_reads_no_files() {
        let (rig, run, hub) = ci_built();
        green(&hub, HEAD);
        hub.fail(&format!("api repos/{REPO}"), 1);
        let before = rig.events(&run).len();
        assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
        assert_eq!(rig.events(&run).len(), before);
        assert_eq!(file_reads(&hub), 0);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
    }

    #[test]
    fn a_pr_closed_or_merged_while_it_waits_ends_the_run_with_no_pass_and_no_pr_open_label() {
        for state in ["CLOSED", "MERGED"] {
            let (rig, run, hub) = ci_built();
            busy(&hub, HEAD);
            assert_eq!(go(&rig, &run), GateStep::ChecksPending, "{state}");
            hub.set_state(state);
            green(&hub, HEAD);
            assert_eq!(go(&rig, &run), GateStep::Ended, "{state}");
            assert!(rig.finished(&run));
            assert!(!has_step(&rig, &run, "gate-passed "), "{state}");
            assert!(!rig.sim.labels().contains(&"factory:pr-open".to_string()));
            assert!(!rig.sim.writes().iter().any(|w| w.contains("pr ready 12")));
            let last = rig.events(&run).pop().unwrap();
            assert_eq!(last.data["pr_end"], state.to_lowercase());
        }
    }

    #[test]
    fn a_pr_github_says_conflicts_after_the_first_pass_is_sent_back_on_the_next() {
        let (rig, run, hub) = ci_built();
        busy(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        hub.set_mergeable("CONFLICTING");
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(sends(&rig), vec![sent(1, conflict_message())]);
        assert_eq!(event_count(&rig, &run, "gate_sent_back"), 1);
        assert_eq!(creates(&rig), 0);
    }

    #[test]
    fn an_unknown_mergeable_state_with_every_check_passed_passes() {
        let (rig, run, hub) = ci_built();
        hub.set_mergeable("UNKNOWN");
        busy(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        green(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
    }

    #[test]
    fn a_check_that_failed_was_cancelled_timed_out_or_was_neutral_is_sent_back_and_spends_a_retry()
    {
        for conclusion in ["failure", "cancelled", "timed_out", "neutral"] {
            let (mut rig, run, hub) = ci_built();
            busy(&hub, HEAD);
            assert_eq!(go(&rig, &run), GateStep::ChecksPending, "{conclusion}");
            test_ended(&hub, HEAD, conclusion);
            assert_eq!(
                go(&rig, &run),
                GateStep::SentBack { attempt: 1 },
                "{conclusion}"
            );
            let failed = FailedCheck {
                name: "test".into(),
                conclusion: conclusion.into(),
                url: Some(run_url("test", ACTIONS)),
            };
            assert_eq!(
                sends(&rig),
                vec![sent(1, messages::check_failed(HEAD, &[failed], BODY_PATH))],
                "{conclusion}"
            );
            assert_eq!(event_count(&rig, &run, "gate_sent_back"), 1);
            assert_eq!(rig.sim.labels(), ["factory:building"]);
            hub.set_head(MOVED);
            green(&hub, MOVED);
            reported_again(&mut rig, &run, &hub, 2);
            assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 }, "{conclusion}");
            assert_eq!(waits(&rig, &run).last(), Some(&wait_of(2, MOVED)));
        }
    }

    #[test]
    fn a_failed_check_with_no_retry_left_is_stuck() {
        let (mut rig, run, hub) = ci_built();
        rig.config.limits.gate_retries = 0;
        test_ended(&hub, HEAD, "failure");
        let step = go(&rig, &run);
        assert_stuck(
            &rig,
            &run,
            &step,
            "checks-retries-used-up",
            "the required checks failed after 1 attempt",
        );
        assert_eq!(sends(&rig), vec![]);
    }

    #[test]
    fn only_a_github_actions_success_passes_a_check_and_another_apps_failure_fails_none() {
        let (rig, run, hub) = ci_built();
        hub.set_runs(
            HEAD,
            &[
                ("lint", "completed", Some("success"), ACTIONS),
                ("test", "completed", Some("success"), OTHER_APP),
            ],
        );
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        hub.set_runs(
            HEAD,
            &[
                ("lint", "completed", Some("success"), ACTIONS),
                ("test", "completed", Some("success"), ACTIONS),
                ("test", "completed", Some("failure"), OTHER_APP),
            ],
        );
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(sends(&rig), vec![]);
    }

    #[test]
    fn a_cancelled_run_on_an_old_head_after_a_push_spends_no_retry_and_the_new_head_is_chosen_again()
     {
        let (mut rig, run, hub) = ci_built();
        rig.config.limits.gate_retries = 1;
        busy(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        test_ended(&hub, HEAD, "cancelled");
        hub.set_head(MOVED);
        busy(&hub, MOVED);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert_eq!(sends(&rig), vec![]);
        assert_eq!(event_count(&rig, &run, "gate_sent_back"), 0);
        assert!(has_step(&rig, &run, &format!("gate-head-moved 1 {MOVED}")));
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        assert_eq!(waits(&rig, &run), [wait_of(1, HEAD), wait_of(2, MOVED)]);
        assert_eq!(file_reads(&hub), 2, "its changed files are read again");
        green(&hub, MOVED);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(
            comments_holding(&rig, "**Factory gate: passed**"),
            [ci_comment(MOVED, 2)]
        );
    }

    #[test]
    fn a_new_head_that_changes_github_while_it_waits_is_gated_locally() {
        let (rig, run, hub) = ci_built();
        busy(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        hub.set_head(MOVED);
        hub.set_changed(&[(".github/workflows/check.yml", None)]);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        rig.worker.on_create(Ok(gate_ws(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(has_step(&rig, &run, &format!("gate-requested 2 1 {MOVED}")));
    }

    #[test]
    fn a_base_that_changes_while_it_waits_goes_through_the_binding_check() {
        let (rig, run, hub) = ci_built();
        busy(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        hub.edit(12, |pull| pull.base = "release".into());
        green(&hub, HEAD);
        let step = go(&rig, &run);
        assert_stuck(
            &rig,
            &run,
            &step,
            "pr-not-bound",
            "the session reported PR #12 but its base is not the base branch main",
        );
        assert!(!has_step(&rig, &run, "gate-passed "));
    }

    #[test]
    fn checks_still_pending_at_checks_minutes_are_stuck_timed_out() {
        let (rig, run, hub) = ci_built();
        busy(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        assert_eq!(go_after(&rig, &run, 29).unwrap(), GateStep::ChecksPending);
        let step = go_after(&rig, &run, 2).unwrap();
        assert_stuck(
            &rig,
            &run,
            &step,
            "checks-timed-out",
            "the required checks did not finish within 30 minutes",
        );
        assert!(!rig.sim.writes().iter().any(|w| w.contains("pr ready 12")));
    }

    #[test]
    fn a_skipped_check_counts_as_missing_and_is_stuck_at_the_deadline() {
        let (rig, run, hub) = ci_built();
        test_ended(&hub, HEAD, "skipped");
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        let step = go_after(&rig, &run, 31).unwrap();
        assert_stuck(
            &rig,
            &run,
            &step,
            "checks-timed-out",
            "a required check was not reported within 30 minutes",
        );
    }

    #[test]
    fn reads_that_keep_failing_through_the_wait_decide_nothing_and_end_stuck_at_the_deadline() {
        for (needle, public) in [
            (
                "check-runs",
                "the required checks could not be read within 30 minutes",
            ),
            (
                "pr view",
                "the pull request could not be read within 30 minutes",
            ),
        ] {
            let (rig, run, hub) = ci_built();
            busy(&hub, HEAD);
            assert_eq!(go(&rig, &run), GateStep::ChecksPending, "{needle}");
            green(&hub, HEAD);
            hub.fail(needle, 1000);
            let before = rig.events(&run).len();
            assert!(
                matches!(go_after(&rig, &run, 10), Err(RunError::Tracker(_))),
                "{needle}"
            );
            assert_eq!(rig.events(&run).len(), before, "{needle}");
            assert!(
                matches!(go_after(&rig, &run, 19), Err(RunError::Tracker(_))),
                "{needle}"
            );
            let step = go_after(&rig, &run, 2).unwrap();
            assert_stuck(&rig, &run, &step, "checks-timed-out", public);
            assert!(!has_step(&rig, &run, "gate-passed "));
        }
    }

    #[test]
    fn a_takeover_restarts_the_wait_from_the_step_and_never_ends_it_early() {
        let (mut rig, run, hub) = ci_built();
        busy(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        assert_eq!(go_after(&rig, &run, 20).unwrap(), GateStep::ChecksPending);
        rig.guard = Box::new(AlwaysHeld(2));
        assert_eq!(go_after(&rig, &run, 20).unwrap(), GateStep::ChecksPending);
        assert_eq!(
            waits(&rig, &run).len(),
            1,
            "the resumed run carries on waiting"
        );
        assert!(has_step(&rig, &run, "checks-waiting 2 "));
        assert_eq!(go_after(&rig, &run, 29).unwrap(), GateStep::ChecksPending);
        assert!(matches!(
            go_after(&rig, &run, 2).unwrap(),
            GateStep::Stuck { .. }
        ));
        assert_eq!(creates(&rig), 0);
    }

    #[test]
    fn a_failed_check_owed_to_a_finished_session_resumes_it() {
        let (mut rig, run, hub) = ci_built();
        busy(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        test_ended(&hub, HEAD, "failure");
        show(&mut rig, &run, SessionState::Finished, 1, &[]);
        assert_eq!(go(&rig, &run), GateStep::Resuming { attempt: 1 });
        assert!(has_step(&rig, &run, "gate-failing 1 checks"));
        assert_eq!(
            rig.events(&run)
                .iter()
                .filter(|event| event.event == "session_interrupted")
                .count(),
            1
        );
        assert_eq!(sends(&rig), vec![]);
    }

    #[test]
    fn a_failed_check_waits_while_the_session_works_and_records_nothing() {
        let (mut rig, run, hub) = ci_built();
        busy(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        test_ended(&hub, HEAD, "failure");
        show(&mut rig, &run, SessionState::Working, 1, &[]);
        let before = rig.events(&run).len();
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert_eq!(rig.events(&run).len(), before);
        show(&mut rig, &run, SessionState::Idle, 1, &[]);
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
    }

    #[test]
    fn the_results_comment_lists_each_required_check_with_its_result_and_link() {
        let (rig, run, hub) = ci_built();
        green(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        let comments = comments_holding(&rig, "**Factory gate: passed**");
        assert_eq!(comments, [ci_comment(HEAD, 1)]);
        let comment = &comments[0];
        assert!(comment.contains(&run_url("lint", ACTIONS)), "{comment}");
        assert!(comment.contains(&run_url("test", ACTIONS)), "{comment}");
        assert!(!comment.contains("fresh checkout"), "{comment}");
    }

    #[test]
    fn the_results_comment_is_the_same_when_a_pass_after_a_restart_posts_it() {
        let mut cut_after_the_read = 0;
        for checks in 1..=24 {
            let (mut rig, run, hub) = ci_built();
            green(&hub, HEAD);
            rig.guard = Box::new(HeldFor::new(checks));
            let first = try_go(&rig, &run);
            let posted = !comments_holding(&rig, "**Factory gate: passed**").is_empty();
            if first.is_err() && event_count(&rig, &run, "checks_read") == 1 && !posted {
                cut_after_the_read += 1;
                hub.set_runs(
                    HEAD,
                    &[
                        ("lint", "completed", Some("success"), OTHER_APP),
                        ("test", "completed", Some("failure"), ACTIONS),
                    ],
                );
                rig.guard = Box::new(AlwaysHeld(1));
                assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 }, "{checks}");
                assert_eq!(
                    comments_holding(&rig, "**Factory gate: passed**"),
                    [ci_comment(HEAD, 1)],
                    "{checks}"
                );
            }
            if first.is_err() {
                rig.guard = Box::new(AlwaysHeld(1));
                green(&hub, HEAD);
                let _ = go(&rig, &run);
            }
            assert_eq!(event_count(&rig, &run, "gate_command"), 2, "{checks}");
            assert_eq!(event_count(&rig, &run, "gate_finished"), 1, "{checks}");
        }
        assert!(
            cut_after_the_read > 0,
            "a cut fell after the read was recorded"
        );
    }

    #[test]
    fn a_ci_attempt_is_recorded_as_a_gate_attempt_that_passed_or_failed() {
        let (rig, run, hub) = ci_built();
        test_ended(&hub, HEAD, "failure");
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        let lines = |rig: &Rig| -> Vec<Value> {
            rig.events(&run)
                .into_iter()
                .filter(|event| event.event == "gate_command")
                .map(|event| event.data)
                .collect()
        };
        let failed = lines(&rig);
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0]["attempt"], 1);
        assert_ne!(failed[0]["exit_code"], 0);
        assert_eq!(event_count(&rig, &run, "gate_finished"), 1);
        let (rig, run, hub) = ci_built();
        green(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        let ok = lines(&rig);
        assert_eq!(ok.len(), 2);
        assert!(
            ok.iter()
                .all(|line| line["exit_code"] == 0 && line["attempt"] == 1)
        );
        assert_eq!(event_count(&rig, &run, "gate_finished"), 1);
        let read = rig
            .events(&run)
            .into_iter()
            .find(|event| event.event == "checks_read")
            .expect("the read that decided the pass");
        assert_eq!(read.data["sha"], HEAD);
        assert_eq!(
            read.data["checks"][0],
            json!({"name": "lint", "state": "passed", "conclusion": "success",
                    "url": run_url("lint", ACTIONS)})
        );
    }

    #[test]
    fn a_feedback_round_chooses_the_gate_for_its_new_head_the_same_way() {
        let (mut rig, run, hub) = ci_built();
        green(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        rig.moved(&run, State::PrOpen, State::Building);
        rig.sim.set_labels(&["factory:building"]);
        rig.worker.on_start_session(Ok(session()));
        rig.ctx()
            .start_session(
                workspace(),
                FactoryStart {
                    builder: String::new(),
                    project: project_id(),
                    login: LOGIN.into(),
                    model: "opus".into(),
                    effort: "high".into(),
                    run: None,
                    suite_elsewhere: false,
                    provider: foundry_proto::factory::Provider::Claude,
                },
                messages::reminder(),
            )
            .unwrap();
        hub.set_head(MOVED);
        reported_again(&mut rig, &run, &hub, 2);
        let events = rig.events(&run);
        let seen = read_progress(&events);
        assert!(seen.passed_attempts.contains(&1));
        assert_eq!(gate_attempt(&events, &seen), Some(2));
        busy(&hub, MOVED);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        assert_eq!(waits(&rig, &run).last(), Some(&wait_of(2, MOVED)));
        green(&hub, MOVED);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(creates(&rig), 0);
        rig.moved(&run, State::PrOpen, State::Building);
        rig.sim.set_labels(&["factory:building"]);
        rig.worker.on_start_session(Ok(session()));
        rig.ctx()
            .start_session(
                workspace(),
                FactoryStart {
                    builder: String::new(),
                    project: project_id(),
                    login: LOGIN.into(),
                    model: "opus".into(),
                    effort: "high".into(),
                    run: None,
                    suite_elsewhere: false,
                    provider: foundry_proto::factory::Provider::Claude,
                },
                messages::reminder(),
            )
            .unwrap();
        hub.set_head(HEAD);
        hub.set_changed(&[(".github/workflows/check.yml", None)]);
        reported_again(&mut rig, &run, &hub, 3);
        rig.worker.on_create(Ok(gate_ws(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(has_step(&rig, &run, &format!("gate-requested 3 1 {HEAD}")));
    }

    #[test]
    fn a_project_without_gate_in_ci_reads_no_files_and_no_default_branch() {
        let (mut rig, run, hub) = built();
        rig.config.required_checks = vec!["lint".into()];
        hub.set_changed(&[("src/lib.rs", None)]);
        rig.worker.on_create(Ok(gate_ws(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(file_reads(&hub), 0);
        assert!(
            !hub.reads()
                .iter()
                .any(|read| read == &format!("api repos/{REPO}"))
        );
    }

    #[test]
    fn a_wait_whose_project_no_longer_gates_in_ci_is_gated_locally_and_never_passes_on_no_checks() {
        for keep_checks in [false, true] {
            let (mut rig, run, hub) = ci_built();
            busy(&hub, HEAD);
            assert_eq!(go(&rig, &run), GateStep::ChecksPending);
            rig.config.gate_in_ci = false;
            if !keep_checks {
                rig.config.required_checks = vec![];
            }
            hub.set_runs(
                HEAD,
                &[
                    ("lint", "completed", Some("success"), ACTIONS),
                    ("test", "completed", Some("success"), OTHER_APP),
                ],
            );
            rig.worker.on_create(Ok(gate_ws(1)));
            assert_eq!(go(&rig, &run), GateStep::Running, "{keep_checks}");
            assert!(has_step(&rig, &run, &format!("gate-requested 1 1 {HEAD}")));
            assert!(!has_step(&rig, &run, "gate-passed "));
            assert!(!rig.sim.writes().iter().any(|w| w.contains("pr ready 12")));
            show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
            rig.worker.on_tail(Ok(PASS_TAIL.into()));
            assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 }, "{keep_checks}");
            let comments = comments_holding(&rig, "**Factory gate: passed**");
            assert_eq!(comments.len(), 1, "{keep_checks}");
            assert!(comments[0].contains("fresh checkout"), "{}", comments[0]);
            for read in rig
                .events(&run)
                .into_iter()
                .filter(|event| event.event == "checks_read")
            {
                assert!(read.data["checks"][0].get("url").is_none(), "{keep_checks}");
            }
        }
    }

    #[test]
    fn an_empty_changed_file_list_is_gated_in_ci_as_the_issue_says() {
        let (rig, run, hub) = ci_built();
        hub.set_changed(&[]);
        green(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(creates(&rig), 0);
    }

    #[test]
    fn a_queued_attempt_chosen_locally_records_nothing_and_is_chosen_again_on_a_new_head() {
        let (rig, run, hub) = ci_built();
        hub.set_changed(&[(".github/workflows/check.yml", None)]);
        let before = rig.events(&run).len();
        assert_eq!(go_without_a_slot(&rig, &run), GateStep::Queued);
        assert_eq!(rig.events(&run).len(), before + 1);
        assert_eq!(step_count(&rig, &run, "gate-queued 1 gate "), 1);
        hub.set_head(MOVED);
        hub.set_changed(&[("src/lib.rs", None)]);
        green(&hub, MOVED);
        assert_eq!(go_without_a_slot(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(file_reads(&hub), 2);
    }

    #[test]
    fn a_push_that_lands_between_the_pull_request_read_and_the_checks_read_spends_no_retry() {
        let (rig, run, hub) = ci_built();
        busy(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        test_ended(&hub, HEAD, "cancelled");
        hub.set_head_after_checks(MOVED);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert_eq!(sends(&rig), vec![]);
        assert_eq!(event_count(&rig, &run, "checks_read"), 0);
        assert_eq!(event_count(&rig, &run, "gate_command"), 0);
        assert!(has_step(&rig, &run, &format!("gate-head-moved 1 {MOVED}")));
    }

    #[test]
    fn a_ready_pull_request_whose_head_moves_while_it_waits_goes_back_to_draft() {
        let (rig, run, hub) = ci_built();
        busy(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        hub.set_draft(false);
        hub.set_head(MOVED);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert!(hub.lock().pulls[&12].draft);
        assert!(
            rig.sim
                .writes()
                .iter()
                .any(|w| w.contains("pr ready 12") && w.contains("--undo"))
        );
        assert_eq!(event_count(&rig, &run, "pr_set_draft"), 1);
    }

    #[test]
    fn a_pull_request_marked_ready_outside_is_noted_once_and_its_ci_pass_finishes() {
        let (rig, run, hub) = ci_built();
        hub.set_draft(false);
        green(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(event_count(&rig, &run, "pr_ready_outside"), 1);
        assert_eq!(rig.sim.labels(), ["factory:pr-open"]);
    }

    #[test]
    fn a_failed_check_cut_short_anywhere_is_sent_back_on_the_next_pass_even_if_it_passes_by_then() {
        let mut cut = 0;
        for checks in 1..=24 {
            let (mut rig, run, hub) = ci_built();
            test_ended(&hub, HEAD, "failure");
            rig.guard = Box::new(HeldFor::new(checks));
            if try_go(&rig, &run).is_ok() {
                continue;
            }
            cut += 1;
            let decided = event_count(&rig, &run, "checks_read") == 1;
            green(&hub, HEAD);
            rig.guard = Box::new(AlwaysHeld(1));
            let step = go(&rig, &run);
            if decided {
                assert_eq!(step, GateStep::SentBack { attempt: 1 }, "{checks}");
                assert!(!has_step(&rig, &run, "gate-passed "), "{checks}");
                let failed = rig
                    .events(&run)
                    .into_iter()
                    .filter(|event| event.event == "gate_command")
                    .any(|event| event.data["exit_code"] != 0);
                assert!(failed, "{checks}: the attempt is recorded as failed");
            }
            assert_eq!(event_count(&rig, &run, "gate_finished"), 1, "{checks}");
        }
        assert!(cut > 0);
    }

    #[test]
    fn a_pass_cut_short_after_its_lines_whose_check_then_fails_is_recorded_as_failed() {
        let (rig, run, hub) = ci_built();
        busy(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        for name in ["lint", "test"] {
            rig.write(
                &run,
                Event::GateCommand {
                    attempt: 1,
                    command: format!("required check {name}"),
                    exit_code: 0,
                    duration_ms: 0,
                },
            );
        }
        rig.write(
            &run,
            Event::GateFinished {
                attempt: 1,
                total_ms: 0,
            },
        );
        test_ended(&hub, HEAD, "failure");
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        let failing: Vec<Value> = rig
            .events(&run)
            .into_iter()
            .filter(|event| event.event == "gate_command" && event.data["exit_code"] != 0)
            .map(|event| event.data["command"].clone())
            .collect();
        assert_eq!(failing, [json!("required check test")]);
        assert_eq!(event_count(&rig, &run, "gate_finished"), 1);
    }

    #[test]
    fn a_ci_attempt_then_a_local_one_is_read_and_reported_as_a_local_gate() {
        let (mut rig, run, hub) = ci_built();
        busy(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        hub.set_head(MOVED);
        hub.set_changed(&[(".github/workflows/check.yml", None)]);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        hub.set_runs(
            MOVED,
            &[
                ("lint", "completed", Some("success"), ACTIONS),
                ("test", "completed", Some("success"), OTHER_APP),
            ],
        );
        hub.set_file(MOVED, DEFAULT_CONFIG);
        rig.worker.on_create(Ok(gate_ws(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        let read = rig
            .events(&run)
            .into_iter()
            .find(|event| event.event == "checks_read")
            .expect("the local pass's read");
        assert_eq!(
            read.data["checks"],
            json!([{"name": "lint", "state": "passed"}, {"name": "test", "state": "passed"}])
        );
        let comments = comments_holding(&rig, "**Factory gate: passed**");
        assert_eq!(comments.len(), 1);
        assert!(comments[0].contains("fresh checkout"), "{}", comments[0]);
    }

    #[test]
    fn a_failed_checks_message_names_the_actions_run_beside_another_apps_success() {
        let (rig, run, hub) = ci_built();
        hub.set_runs(
            HEAD,
            &[
                ("lint", "completed", Some("success"), ACTIONS),
                ("test", "completed", Some("failure"), ACTIONS),
                ("test", "completed", Some("success"), OTHER_APP),
            ],
        );
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        let failed = FailedCheck {
            name: "test".into(),
            conclusion: "failure".into(),
            url: Some(run_url("test", ACTIONS)),
        };
        assert_eq!(
            sends(&rig),
            vec![sent(1, messages::check_failed(HEAD, &[failed], BODY_PATH))]
        );
    }

    #[test]
    fn a_push_mid_read_after_a_ci_pass_on_record_wins_over_the_old_heads_cancelled_run() {
        for ready in [false, true] {
            let (rig, run, hub) = ci_built();
            busy(&hub, HEAD);
            assert_eq!(go(&rig, &run), GateStep::ChecksPending);
            pass_cut_before_its_read(&rig, &run);
            hub.set_draft(!ready);
            test_ended(&hub, HEAD, "cancelled");
            hub.set_head_after_checks(MOVED);
            assert_eq!(go(&rig, &run), GateStep::NotReady, "{ready}");
            assert_eq!(sends(&rig), vec![], "{ready}");
            assert_eq!(event_count(&rig, &run, "gate_sent_back"), 0);
            assert!(has_step(&rig, &run, &format!("gate-head-moved 1 {MOVED}")));
            assert!(hub.lock().pulls[&12].draft, "{ready}");
        }
    }

    fn pass_cut_before_its_read(rig: &Rig, run: &RunId) {
        for name in ["lint", "test"] {
            rig.write(
                run,
                Event::GateCommand {
                    attempt: 1,
                    command: format!("required check {name}"),
                    exit_code: 0,
                    duration_ms: 0,
                },
            );
        }
        rig.write(
            run,
            Event::GateFinished {
                attempt: 1,
                total_ms: 0,
            },
        );
        rig.ctx()
            .write_step(
                run,
                &Step::GatePassed {
                    sha: HEAD.into(),
                    n: 2,
                },
                &Cause::new(CauseStep::Gate, "gate-passed").attempt(1),
            )
            .unwrap();
    }

    #[test]
    fn a_pass_resumed_after_a_crash_mid_lines_writes_each_check_line_once() {
        let (rig, run, hub) = ci_built();
        busy(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        rig.write(
            &run,
            Event::GateCommand {
                attempt: 1,
                command: "required check lint".into(),
                exit_code: 0,
                duration_ms: 0,
            },
        );
        green(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        let lines: Vec<Value> = rig
            .events(&run)
            .into_iter()
            .filter(|event| event.event == "gate_command")
            .map(|event| event.data["command"].clone())
            .collect();
        assert_eq!(
            lines,
            [json!("required check lint"), json!("required check test")]
        );
        assert_eq!(event_count(&rig, &run, "gate_finished"), 1);
    }

    #[test]
    fn a_failed_read_recorded_before_a_crash_is_the_decision_even_if_the_check_passes_on_a_rerun() {
        let (rig, run, hub) = ci_built();
        busy(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        rig.ctx()
            .record(
                &run,
                Event::ChecksRead {
                    sha: HEAD.into(),
                    checks: vec![
                        CheckRead {
                            name: "lint".into(),
                            state: "passed".into(),
                            conclusion: Some("success".into()),
                            url: None,
                        },
                        CheckRead {
                            name: "test".into(),
                            state: "failed".into(),
                            conclusion: Some("failure".into()),
                            url: None,
                        },
                    ],
                },
                &Cause::new(CauseStep::Gate, "required-checks-failed").attempt(1),
            )
            .unwrap();
        green(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert!(!has_step(&rig, &run, "gate-passed "));
        assert!(!rig.sim.writes().iter().any(|w| w.contains("pr ready 12")));
    }

    #[test]
    fn a_ci_pass_resumed_after_its_gate_passed_step_counts_the_actions_runs_alone() {
        let (rig, run, hub) = ci_built();
        busy(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        pass_cut_before_its_read(&rig, &run);
        hub.set_runs(
            HEAD,
            &[
                ("lint", "completed", Some("success"), ACTIONS),
                ("test", "completed", Some("success"), OTHER_APP),
            ],
        );
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        assert!(!rig.sim.writes().iter().any(|w| w.contains("pr ready 12")));
        assert_eq!(rig.sim.labels(), ["factory:building"]);
        green(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        let reads: Vec<Value> = rig
            .events(&run)
            .into_iter()
            .filter(|event| event.event == "checks_read")
            .map(|event| event.data["checks"].clone())
            .collect();
        assert_eq!(
            reads.last(),
            Some(&json!([
                {"name": "lint", "state": "passed", "conclusion": "success",
                    "url": run_url("lint", ACTIONS)},
                {"name": "test", "state": "passed", "conclusion": "success",
                    "url": run_url("test", ACTIONS)},
            ]))
        );
        assert_eq!(
            comments_holding(&rig, "**Factory gate: passed**"),
            [ci_comment(HEAD, 1)]
        );
    }

    #[test]
    fn a_wait_that_ran_out_on_record_stays_stuck_even_if_the_checks_pass_by_then() {
        let (rig, run, hub) = ci_built();
        busy(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        rig.ctx()
            .record(
                &run,
                Event::ChecksRead {
                    sha: HEAD.into(),
                    checks: vec![
                        CheckRead {
                            name: "lint".into(),
                            state: "passed".into(),
                            conclusion: Some("success".into()),
                            url: None,
                        },
                        CheckRead {
                            name: "test".into(),
                            state: "missing".into(),
                            conclusion: None,
                            url: None,
                        },
                    ],
                },
                &Cause::new(CauseStep::Gate, causes::CHECKS_TIMED_OUT).attempt(1),
            )
            .unwrap();
        green(&hub, HEAD);
        let step = go(&rig, &run);
        assert_stuck(
            &rig,
            &run,
            &step,
            "checks-timed-out",
            "a required check was not reported within 30 minutes",
        );
        assert!(!has_step(&rig, &run, "gate-passed "));
        assert!(!rig.sim.writes().iter().any(|w| w.contains("pr ready 12")));
    }

    #[test]
    fn a_failure_decided_for_one_attempt_does_not_decide_the_next_on_the_same_head() {
        let (mut rig, run, hub) = ci_built();
        test_ended(&hub, HEAD, "failure");
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        green(&hub, HEAD);
        reported_again(&mut rig, &run, &hub, 2);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(waits(&rig, &run), [wait_of(1, HEAD), wait_of(2, HEAD)]);
        assert_eq!(sends(&rig).len(), 1);
    }

    #[test]
    fn a_ci_pass_cut_before_its_read_whose_check_then_fails_is_recorded_as_failed() {
        let (rig, run, hub) = ci_built();
        busy(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        pass_cut_before_its_read(&rig, &run);
        test_ended(&hub, HEAD, "failure");
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        let failing: Vec<Value> = rig
            .events(&run)
            .into_iter()
            .filter(|event| event.event == "gate_command" && event.data["exit_code"] != 0)
            .map(|event| event.data["command"].clone())
            .collect();
        assert_eq!(failing, [json!("required check test")]);
        assert_eq!(event_count(&rig, &run, "gate_finished"), 1);
    }

    #[test]
    fn a_ci_pass_cut_before_its_read_finishes_on_its_own_checks_once_the_config_drops_them() {
        let (mut rig, run, hub) = ci_built();
        busy(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        pass_cut_before_its_read(&rig, &run);
        rig.config.gate_in_ci = false;
        rig.config.required_checks = vec![];
        green(&hub, HEAD);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(rig.sim.labels(), ["factory:pr-open"]);
        assert_eq!(
            comments_holding(&rig, "**Factory gate: passed**"),
            [ci_comment(HEAD, 1)]
        );
    }
}

mod a_lost_lease_at_the_failed_checks_read {
    use super::*;

    fn check_reads(hub: &Hub) -> usize {
        hub.reads()
            .iter()
            .filter(|read| read.contains("check-runs"))
            .count()
    }

    fn cut_in(
        checks: usize,
        no_retries: bool,
    ) -> (Rig, RunId, Arc<Hub>, Result<GateStep, RunError>) {
        let (mut rig, run, hub) = built();
        rig.config.required_checks = vec!["ci".into()];
        if no_retries {
            rig.config.limits.gate_retries = 0;
        }
        hub.set_checks(HEAD, &[("ci", "completed", Some("failure"))]);
        place(&mut rig, &run, 1, 1);
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        rig.guard = Box::new(HeldFor::new(checks));
        let step = try_go(&rig, &run);
        (rig, run, hub, step)
    }

    fn cut_after(checks: usize) -> (Rig, RunId, Arc<Hub>, Result<GateStep, RunError>) {
        cut_in(checks, false)
    }

    #[test]
    fn a_lost_lease_at_the_live_checks_read_stops_the_send_back_before_it_records_anything() {
        let first = (0..60)
            .find(|checks| {
                let (rig, run, _hub, _step) = cut_after(*checks);
                has_step(&rig, &run, "gate-failing 1 checks")
            })
            .expect("a send back is reached");
        assert!(first > 0);
        let (rig, run, hub, step) = cut_after(first - 1);
        assert!(matches!(step, Err(RunError::LeaseLost(_))));
        assert!(!has_step(&rig, &run, "gate-failing 1 checks"));
        assert!(!has_step(&rig, &run, "gate-sending 1"));
        assert_eq!(sends(&rig), vec![]);
        let (_, _, held, _) = cut_after(first);
        assert_eq!(check_reads(&hub) + 1, check_reads(&held));
    }

    fn at_the_live_read(no_retries: bool) -> usize {
        let first = (0..60)
            .find(|checks| check_reads(&cut_in(*checks, no_retries).2) == 2)
            .expect("the live checks are read after the decision's read");
        assert_eq!(check_reads(&cut_in(first - 1, no_retries).2), 1);
        first - 1
    }

    #[test]
    fn a_github_error_at_the_live_read_still_sends_back_the_recorded_checks() {
        let (mut rig, run, hub, step) = cut_in(at_the_live_read(false), false);
        assert!(matches!(step, Err(RunError::LeaseLost(_))));
        hub.fail("check-runs", 1);
        rig.guard = Box::new(AlwaysHeld(1));
        assert_eq!(
            try_go(&rig, &run).unwrap(),
            GateStep::SentBack { attempt: 1 }
        );
        assert_eq!(check_reads(&hub), 2);
        let recorded = FailedCheck {
            name: "ci".into(),
            conclusion: String::new(),
            url: None,
        };
        assert_eq!(
            sends(&rig),
            vec![sent(
                1,
                messages::check_failed(HEAD, &[recorded], BODY_PATH)
            )]
        );
    }

    #[test]
    fn a_lost_lease_at_the_live_read_stops_an_attempt_with_no_retry_left_before_it_goes_stuck() {
        let (start, _, _, _) = cut_in(0, true);
        let (rig, run, _hub, step) = cut_in(at_the_live_read(true), true);
        assert!(matches!(step, Err(RunError::LeaseLost(_))));
        assert!(!has_step(&rig, &run, "stuck-stop "));
        assert_eq!(event_count(&rig, &run, "stuck"), 0);
        assert_eq!(sends(&rig), vec![]);
        assert_eq!(rig.sim.labels(), start.sim.labels());
        assert_eq!(rig.sim.comments(), start.sim.comments());
    }

    #[test]
    fn a_lost_lease_at_the_live_read_stops_a_resumed_stuck_decision_before_it_goes_stuck() {
        let decided = (0..60)
            .find(|checks| {
                let (rig, run, _hub, step) = cut_in(*checks, true);
                step.is_err() && has_step(&rig, &run, "stuck-stop ")
            })
            .expect("a stuck decision cut short");
        let resumed = |checks: usize| {
            let (mut rig, run, hub, _) = cut_in(decided, true);
            let (labels, comments) = (rig.sim.labels(), rig.sim.comments());
            let before = check_reads(&hub);
            rig.guard = Box::new(HeldFor::new(checks));
            let step = try_go(&rig, &run);
            let read = check_reads(&hub) - before;
            let unchanged = rig.sim.labels() == labels && rig.sim.comments() == comments;
            (rig, run, step, read, unchanged)
        };
        assert!(matches!(resumed(60).2, Ok(GateStep::Stuck { .. })));
        let first = (0..60)
            .find(|checks| resumed(*checks).3 == 1)
            .expect("the resumed decision reads the live checks");
        assert!(first > 0);
        let (rig, run, step, read, unchanged) = resumed(first - 1);
        assert!(matches!(step, Err(RunError::LeaseLost(_))));
        assert_eq!(read, 0);
        assert_eq!(event_count(&rig, &run, "stuck"), 0);
        assert_eq!(sends(&rig), vec![]);
        assert!(unchanged);
    }
}

mod one_failed_read_past_the_ci_deadline {
    use super::super::gate_session_in_ci::{PASSING, green, idle, on, placed, receipt};
    use super::*;
    use crate::factory::github::read::ACTIONS_APP_ID;
    use crate::factory::runs::{CiRead, RunReads};

    const PULL: &str = "pr view";
    const CHECKS: &str = "check-runs";
    const KINDS: [(&str, &str); 2] = [(PULL, "the pull request"), (CHECKS, "the required checks")];

    fn busy(hub: &Hub) {
        hub.set_runs(
            HEAD,
            &[
                ("lint", "completed", Some("success"), ACTIONS_APP_ID),
                ("test", "in_progress", None, ACTIONS_APP_ID),
            ],
        );
    }

    fn waiting(checks_minutes: u64) -> (Rig, RunId, Arc<Hub>) {
        let (mut rig, run, hub) = built();
        rig.config.gate_in_ci = true;
        rig.config.required_checks = vec!["lint".into(), "test".into()];
        rig.config.limits.checks_minutes = checks_minutes;
        hub.set_changed(&[("src/lib.rs", None)]);
        busy(&hub);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        (rig, run, hub)
    }

    fn after(rig: &Rig, run: &RunId, seconds: u64) -> Result<GateStep, RunError> {
        rig.clock.advance(Duration::from_secs(seconds));
        rig.reads.lock().unwrap().begin_pass();
        try_go(rig, run)
    }

    #[track_caller]
    fn asked_again(rig: &Rig, run: &RunId, seconds: u64) {
        let events = rig.events(run).len();
        let step = after(rig, run, seconds);
        assert!(matches!(step, Err(RunError::Tracker(_))), "{step:?}");
        assert_eq!(rig.events(run).len(), events);
        assert_eq!(event_count(rig, run, "stuck"), 0);
    }

    #[track_caller]
    fn sticks(rig: &Rig, run: &RunId, seconds: u64, what: &str, minutes: u64) {
        let step = after(rig, run, seconds).unwrap();
        assert_stuck(
            rig,
            run,
            &step,
            "checks-timed-out",
            &format!("{what} could not be read within {minutes} minutes"),
        );
    }

    fn accepting_with_no_checks_yet() -> (Rig, RunId, Arc<Hub>) {
        let (mut rig, run, hub) = on();
        placed(&mut rig, &run, 1);
        for _ in 0..4 {
            assert_eq!(after(&rig, &run, 10 * 60).unwrap(), GateStep::Running);
        }
        (rig, run, hub)
    }

    fn accepting() -> (Rig, RunId, Arc<Hub>) {
        let (rig, run, hub) = accepting_with_no_checks_yet();
        green(&hub);
        (rig, run, hub)
    }

    #[test]
    fn a_failed_pull_request_read_leaves_a_run_whose_acceptance_session_runs_waiting() {
        let (mut rig, run, hub) = accepting();
        hub.fail(PULL, 1);
        asked_again(&rig, &run, 60);
        assert_eq!(after(&rig, &run, 60).unwrap(), GateStep::Running);
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(receipt(PASSING)));
        for _ in 0..4 {
            go(&rig, &run);
        }
        assert!(has_step(&rig, &run, "gate-passed "));
        assert_eq!(event_count(&rig, &run, "stuck"), 0);
    }

    #[test]
    fn a_failed_checks_read_leaves_the_run_waiting_and_a_green_read_passes_the_gate() {
        let (mut rig, run, hub) = accepting();
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(receipt(PASSING)));
        hub.fail(CHECKS, 1);
        let read = |hub: &Hub| hub.reads().iter().any(|read| read.contains(CHECKS));
        assert!(!read(&hub));
        rig.clock.advance(Duration::from_secs(60));
        let mut step = try_go(&rig, &run);
        for _ in 0..4 {
            if read(&hub) {
                break;
            }
            step = try_go(&rig, &run);
        }
        assert!(matches!(step, Err(RunError::Tracker(_))), "{step:?}");
        assert!(!has_step(&rig, &run, "gate-passed "));
        assert_eq!(event_count(&rig, &run, "stuck"), 0);
        after(&rig, &run, 60).unwrap();
        assert!(has_step(&rig, &run, "gate-passed "));
        assert_eq!(event_count(&rig, &run, "stuck"), 0);
    }

    #[test]
    fn a_read_ends_the_run_once_it_has_failed_for_5_minutes_past_the_deadline() {
        for (needle, what) in KINDS {
            let (rig, run, hub) = waiting(30);
            assert_eq!(after(&rig, &run, 29 * 60).unwrap(), GateStep::ChecksPending);
            green(&hub);
            hub.fail(needle, 1000);
            asked_again(&rig, &run, 2 * 60);
            asked_again(&rig, &run, 2 * 60);
            asked_again(&rig, &run, 2 * 60 + 59);
            sticks(&rig, &run, 1, what, 30);
        }
    }

    #[test]
    fn a_read_that_has_failed_for_5_minutes_does_not_end_the_run_before_the_deadline() {
        for (needle, what) in KINDS {
            let (rig, run, hub) = waiting(30);
            hub.fail(needle, 1000);
            asked_again(&rig, &run, 10 * 60);
            asked_again(&rig, &run, 19 * 60 + 59);
            sticks(&rig, &run, 1, what, 30);
        }
    }

    #[test]
    fn a_wait_shorter_than_5_minutes_gives_a_failing_read_no_longer_than_itself() {
        for (needle, what) in KINDS {
            let (rig, run, hub) = waiting(2);
            assert_eq!(after(&rig, &run, 119).unwrap(), GateStep::ChecksPending);
            hub.fail(needle, 1000);
            asked_again(&rig, &run, 60);
            asked_again(&rig, &run, 119);
            sticks(&rig, &run, 1, what, 2);
        }
    }

    #[test]
    fn a_pull_request_read_that_succeeds_does_not_clear_the_failing_checks_read() {
        let (rig, run, hub) = waiting(30);
        assert_eq!(after(&rig, &run, 29 * 60).unwrap(), GateStep::ChecksPending);
        hub.fail(CHECKS, 1000);
        asked_again(&rig, &run, 2 * 60);
        for _ in 0..4 {
            asked_again(&rig, &run, 60);
        }
        sticks(&rig, &run, 60, "the required checks", 30);
    }

    #[test]
    fn a_read_that_succeeds_in_between_starts_its_5_minutes_again() {
        for (needle, what) in KINDS {
            let (rig, run, hub) = waiting(60);
            assert_eq!(after(&rig, &run, 50 * 60).unwrap(), GateStep::ChecksPending);
            hub.fail(needle, 1);
            asked_again(&rig, &run, 4 * 60);
            assert_eq!(after(&rig, &run, 4 * 60).unwrap(), GateStep::ChecksPending);
            hub.fail(needle, 1000);
            asked_again(&rig, &run, 4 * 60);
            asked_again(&rig, &run, 4 * 60 + 59);
            sticks(&rig, &run, 1, what, 60);
        }
    }

    #[test]
    fn a_pass_that_makes_no_read_starts_the_5_minutes_again() {
        for (needle, what) in KINDS {
            let (mut rig, run, hub) = waiting(60);
            assert_eq!(after(&rig, &run, 50 * 60).unwrap(), GateStep::ChecksPending);
            hub.fail(needle, 1);
            asked_again(&rig, &run, 11 * 60);
            show(&mut rig, &run, SessionState::Working, 1, &[]);
            let read = hub.reads().len();
            assert_eq!(after(&rig, &run, 10 * 60).unwrap(), GateStep::NotReady);
            assert_eq!(hub.reads().len(), read);
            show(&mut rig, &run, SessionState::Idle, 1, &[]);
            hub.fail(needle, 1000);
            asked_again(&rig, &run, 60);
            asked_again(&rig, &run, 4 * 60 + 59);
            sticks(&rig, &run, 1, what, 60);
        }
    }

    #[test]
    fn a_pass_stopped_by_a_failed_pull_request_read_starts_the_checks_5_minutes_again() {
        let (rig, run, hub) = waiting(60);
        assert_eq!(after(&rig, &run, 50 * 60).unwrap(), GateStep::ChecksPending);
        hub.fail(CHECKS, 1);
        asked_again(&rig, &run, 11 * 60);
        hub.fail(PULL, 1);
        asked_again(&rig, &run, 4 * 60);
        hub.fail(CHECKS, 1000);
        asked_again(&rig, &run, 4 * 60);
        asked_again(&rig, &run, 4 * 60 + 59);
        sticks(&rig, &run, 1, "the required checks", 60);
    }

    #[track_caller]
    fn asked_again_with_no_move(rig: &Rig, run: &RunId, seconds: u64) {
        asked_again(rig, run, seconds);
        assert!(!has_step(rig, run, "gate-moved-while-pending"));
        assert!(!has_step(rig, run, "gate-head-moved"));
    }

    #[test]
    fn a_failed_read_of_the_old_heads_checks_after_a_move_leaves_the_run_waiting() {
        let (rig, run, hub) = accepting_with_no_checks_yet();
        hub.set_head(MOVED);
        hub.fail(CHECKS, 1);
        asked_again_with_no_move(&rig, &run, 60);
        after(&rig, &run, 60).unwrap();
        assert!(has_step(&rig, &run, "gate-moved-while-pending 1 "));
        assert!(!has_step(&rig, &run, "gate-head-moved"));
        assert_eq!(event_count(&rig, &run, "stuck"), 0);
    }

    #[test]
    fn the_old_heads_checks_end_the_run_once_their_read_has_failed_for_5_minutes() {
        let (rig, run, hub) = accepting_with_no_checks_yet();
        hub.set_head(MOVED);
        hub.fail(CHECKS, 1000);
        asked_again_with_no_move(&rig, &run, 60);
        asked_again_with_no_move(&rig, &run, 4 * 60 + 59);
        sticks(&rig, &run, 1, "the required checks", 30);
    }

    #[test]
    fn checks_still_pending_at_the_deadline_get_no_extra_time_from_a_failed_read() {
        let (rig, run, hub) = waiting(30);
        hub.fail(CHECKS, 1);
        asked_again(&rig, &run, 29 * 60);
        let step = after(&rig, &run, 60).unwrap();
        assert_stuck(
            &rig,
            &run,
            &step,
            "checks-timed-out",
            "the required checks did not finish within 30 minutes",
        );
    }

    #[test]
    fn a_failing_time_belongs_to_one_read_of_one_attempt_of_one_run() {
        let (_rig, run, _hub) = built();
        let other = RunId::new(REPO, ISSUE, 2).unwrap();
        let mut reads = RunReads::default();
        let failing = |reads: &mut RunReads, read, attempt, now| {
            reads
                .ci_read_failing_for(&run, read, attempt, Duration::from_secs(now))
                .as_secs()
        };
        assert_eq!(failing(&mut reads, CiRead::Checks, 1, 10), 0);
        assert_eq!(failing(&mut reads, CiRead::Checks, 1, 70), 60);
        assert_eq!(failing(&mut reads, CiRead::Checks, 1, 5), 0);
        assert_eq!(failing(&mut reads, CiRead::Pull, 1, 80), 0);
        assert_eq!(failing(&mut reads, CiRead::Checks, 1, 90), 80);
        reads.ci_read_answered(&other, CiRead::Checks);
        reads.ci_read_answered(&run, CiRead::Pull);
        assert_eq!(failing(&mut reads, CiRead::Checks, 1, 100), 90);
        assert_eq!(failing(&mut reads, CiRead::Pull, 1, 110), 0);
        assert_eq!(failing(&mut reads, CiRead::Checks, 2, 120), 0);
        reads.ci_read_answered(&run, CiRead::Checks);
        assert_eq!(failing(&mut reads, CiRead::Checks, 2, 130), 0);
        assert_eq!(
            reads.ci_read_failing_for(&other, CiRead::Pull, 1, Duration::from_secs(140)),
            Duration::ZERO
        );
    }
}

mod cancel_ci_on_send_back {
    use super::super::gate_a_failed_attempt_goes_back_into_the_session::HELD;
    use super::super::gate_session_in_ci::{
        FAILING, PASSING, green, gsession, idle, on, on_hiding, placed, pushed, receipt,
        receipt_on, red, view_at,
    };
    use super::super::review_session::{Flow, result};
    use super::*;
    use crate::factory::github::{Budget, Gh, OtherKind, TrackerError};
    use crate::factory::worker::{FileRead, ReviewState};
    use crate::test_log::Logged;

    const RUN: u64 = 7;
    const LISTING: &str = "/actions/runs?head_sha=";
    const CANCEL: &str = "/actions/runs/7/cancel";
    const RERUN: &str = "/actions/runs/7/rerun";

    fn cancels(hub: &Hub) -> Vec<String> {
        hub.posted_to_runs("cancel")
    }

    fn reruns(hub: &Hub) -> Vec<String> {
        hub.posted_to_runs("rerun")
    }

    fn cancelled_before(hub: &Hub) {
        hub.run_in_progress(HEAD, RUN);
        let args = ["api", "-X", "POST", &format!("repos/{REPO}{CANCEL}")].map(String::from);
        hub.gh(&args).unwrap();
    }

    fn in_ci() -> (Rig, RunId, Arc<Hub>) {
        let (mut rig, run, hub) = built();
        rig.config.gate_in_ci = true;
        rig.config.required_checks = vec!["lint".into(), "test".into()];
        hub.set_changed(&[("src/lib.rs", None)]);
        (rig, run, hub)
    }

    fn receipt_due((mut rig, run, hub): (Rig, RunId, Arc<Hub>)) -> (Rig, RunId, Arc<Hub>) {
        hub.run_in_progress(HEAD, RUN);
        placed(&mut rig, &run, 1);
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(receipt(FAILING)));
        (rig, run, hub)
    }

    fn reviewing() -> Flow {
        let mut flow = Flow::ci();
        flow.hub.run_in_progress(HEAD, RUN);
        placed(&mut flow.rig, &flow.run, 1);
        flow.show(SessionState::Finished);
        flow.rig.worker.on_factory_file(Ok(receipt(PASSING)));
        assert_eq!(flow.go(), GateStep::Running);
        assert_eq!(flow.go(), GateStep::Running);
        assert!(has_step(&flow.rig, &flow.run, "review-session-started "));
        flow
    }

    fn finds_one(flow: &mut Flow) -> GateStep {
        flow.finishes(ReviewState::Done, Some(result(10, "open", 1, (1, 0))))
    }

    fn sent_back_by_review() -> Flow {
        let mut flow = reviewing();
        assert_eq!(finds_one(&mut flow), GateStep::SentBack { attempt: 1 });
        flow
    }

    fn rules_wrong(flow: &mut Flow) {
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
    }

    fn ruled_wrong() -> Flow {
        let mut flow = sent_back_by_review();
        rules_wrong(&mut flow);
        flow.hub.set_tip(BRANCH, HEAD);
        flow.rig.write(
            &flow.run,
            Event::PrOpened {
                pr: 12,
                url: URL12.into(),
            },
        );
        flow.rig.step(&flow.run, "turn-read 2");
        view_at(&mut flow.rig, &flow.run, SessionState::Idle, None, None, 2);
        flow
    }

    #[test]
    fn a_review_send_back_cancels_the_runs_of_the_commit_it_waited_on() {
        let flow = sent_back_by_review();
        assert_eq!(cancels(&flow.hub), ["7"]);
        assert_eq!(flow.hub.run_listings(), [HEAD, HEAD]);
        assert_eq!(event_count(&flow.rig, &flow.run, "gate_sent_back"), 1);
    }

    #[test]
    fn a_failed_receipt_cancels_the_runs_of_the_commit_it_waited_on() {
        let (rig, run, hub) = receipt_due(on());
        assert_eq!(cancels(&hub), Vec::<String>::new());
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(cancels(&hub), ["7"]);
        assert_eq!(hub.run_listings(), [HEAD, HEAD]);
    }

    #[test]
    fn the_message_is_sent_before_the_cancel() {
        let (rig, run, hub) = receipt_due(on());
        rig.worker.on_send(Err(SendRefused::CountRose { now: 2 }));
        let _ = try_go(&rig, &run);
        assert_eq!(event_count(&rig, &run, "gate_sent_back"), 0);
        assert_eq!(cancels(&hub), Vec::<String>::new());
    }

    #[test]
    fn a_receipt_whose_first_send_failed_cancels_when_the_next_pass_sends_it() {
        let (rig, run, hub) = receipt_due(on());
        rig.worker.on_send(Err(SendRefused::Failed {
            reason: "the machine is asleep".into(),
            prompts: Some(1),
        }));
        assert!(try_go(&rig, &run).is_err());
        assert_eq!(event_count(&rig, &run, "gate_sent_back"), 0);
        assert_eq!(cancels(&hub), Vec::<String>::new());
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(event_count(&rig, &run, "gate_sent_back"), 1);
        assert_eq!(cancels(&hub), ["7"]);
    }

    #[test]
    fn a_second_attempt_that_fails_review_cancels_its_own_commit() {
        let Flow {
            mut rig, run, hub, ..
        } = sent_back_by_review();
        let second = pushed(&hub, 2);
        reported_again(&mut rig, &run, &hub, 2);
        view_at(&mut rig, &run, SessionState::Idle, None, None, 2);
        hub.run_in_progress(&second, 8);
        rig.worker.on_create(Ok(gate_ws(3)));
        rig.worker.on_start_session(Ok(gsession(3)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        view_at(
            &mut rig,
            &run,
            SessionState::Idle,
            Some((3, SessionState::Finished)),
            None,
            2,
        );
        rig.worker.on_factory_file(Ok(receipt_on(PASSING, &second)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(has_step(&rig, &run, "review-session-started 4"));
        rig.worker.on_review_state(Ok(ReviewState::Done));
        let text = result(10, "open", 2, (1, 0)).replace(HEAD, &second);
        rig.worker.on_factory_file(Ok(FileRead {
            head: second.clone(),
            text: Some(text),
            ..FileRead::default()
        }));
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 2 });
        assert_eq!(cancels(&hub), ["7", "8"]);
        assert_eq!(hub.run_listings(), [HEAD, HEAD, &second, &second]);
    }

    #[test]
    fn the_cancel_names_the_commit_that_waited_when_the_pull_request_moves_meanwhile() {
        let (rig, run, hub) = receipt_due(on());
        let moved = format!("{:040x}", 9);
        hub.run_in_progress(&moved, 9);
        hub.set_head_after_view(&moved);
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(hub.lock().pulls[&12].head, moved);
        assert_eq!(cancels(&hub), ["7"]);
    }

    #[test]
    fn a_refused_cancel_is_a_warning_with_secrets_hidden_and_still_sends_back() {
        let (rig, run, hub) = receipt_due(on_hiding());
        hub.refuse_saying(CANCEL, &format!("gh: no for {HELD} (HTTP 403)"));
        let logged = Logged::default();
        let step = {
            let _guard = logged.capture();
            go(&rig, &run)
        };
        assert_eq!(step, GateStep::SentBack { attempt: 1 });
        assert_eq!(cancels(&hub), ["7"]);
        assert_eq!(event_count(&rig, &run, "gate_sent_back"), 1);
        let warnings = logged.warnings().join("\n");
        assert!(warnings.contains("no for *** (HTTP 403)"), "{warnings}");
        assert!(!logged.text().contains(HELD), "{warnings}");
    }

    #[test]
    fn a_cancel_github_does_not_answer_still_sends_back() {
        for needle in [CANCEL, LISTING] {
            let (rig, run, hub) = receipt_due(on());
            hub.leave_unanswered(needle, 1);
            assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
            assert_eq!(event_count(&rig, &run, "gate_sent_back"), 1, "{needle}");
        }
    }

    #[test]
    fn failed_checks_cancel_nothing() {
        let (rig, run, hub) = in_ci();
        hub.run_in_progress(HEAD, RUN);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        red(&hub);
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(cancels(&hub), Vec::<String>::new());
    }

    #[test]
    fn a_conflict_cancels_nothing() {
        let (rig, run, hub) = in_ci();
        hub.run_in_progress(HEAD, RUN);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        hub.set_mergeable("CONFLICTING");
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(cancels(&hub), Vec::<String>::new());
    }

    #[test]
    fn a_failed_gate_command_cancels_nothing() {
        let (mut rig, run, hub) = built();
        hub.run_in_progress(HEAD, RUN);
        let tail = "$ cargo test\nfailed\nsetup failed: cargo test exited 101\n";
        assert_eq!(
            gated(&mut rig, &run, 101, tail),
            GateStep::SentBack { attempt: 1 }
        );
        assert_eq!(cancels(&hub), Vec::<String>::new());
    }

    #[test]
    fn a_review_send_back_of_a_locally_gated_attempt_cancels_nothing() {
        let mut flow = Flow::local();
        flow.hub.run_in_progress(HEAD, RUN);
        flow.started();
        assert_eq!(finds_one(&mut flow), GateStep::SentBack { attempt: 1 });
        assert_eq!(cancels(&flow.hub), Vec::<String>::new());
    }

    #[test]
    fn a_review_send_back_after_the_checks_passed_cancels_nothing() {
        let mut flow = Flow::ci();
        flow.hub.run_in_progress(HEAD, RUN);
        flow.started();
        assert!(has_step(&flow.rig, &flow.run, "gate-passed "));
        assert_eq!(finds_one(&mut flow), GateStep::SentBack { attempt: 1 });
        assert_eq!(cancels(&flow.hub), Vec::<String>::new());
    }

    #[test]
    fn a_rulings_send_back_cancels_nothing() {
        let mut flow = sent_back_by_review();
        flow.hub.run_in_progress(HEAD, 9);
        view_at(&mut flow.rig, &flow.run, SessionState::Idle, None, None, 2);
        let sent_before = sends(&flow.rig).len();
        let message = messages::arbiter_ruled(HEAD, "", &[], &[], BODY_PATH);
        assert_eq!(
            flow.rig
                .ctx()
                .send_ruling_back(&flow.run, 1, 2, message)
                .unwrap(),
            GateStep::SentBack { attempt: 1 }
        );
        assert_eq!(sends(&flow.rig).len(), sent_before + 1);
        assert_eq!(cancels(&flow.hub), ["7"]);
    }

    #[test]
    fn a_run_that_goes_stuck_cancels_nothing() {
        let (mut rig, run, hub) = receipt_due(on());
        rig.config.limits.review_rounds = 1;
        let step = go(&rig, &run);
        assert!(matches!(step, GateStep::Stuck { .. }), "{step:?}");
        assert_eq!(cancels(&hub), Vec::<String>::new());
    }

    #[test]
    fn a_build_session_that_has_ended_cancels_nothing() {
        let (mut rig, run, hub) = receipt_due(on());
        view_at(
            &mut rig,
            &run,
            SessionState::Finished,
            Some((1, SessionState::Idle)),
            None,
            1,
        );
        assert_eq!(go(&rig, &run), GateStep::Resuming { attempt: 1 });
        assert!(has_step(&rig, &run, "gate-failing 1 receipt"));
        assert_eq!(sends(&rig), vec![]);
        assert_eq!(cancels(&hub), Vec::<String>::new());
    }

    #[test]
    fn a_commit_whose_runs_were_cancelled_has_them_rerun_before_its_wait_starts() {
        let (rig, run, hub) = in_ci();
        cancelled_before(&hub);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        assert_eq!(reruns(&hub), ["7"]);
        assert_eq!(hub.run_listings(), [HEAD]);
        assert!(has_step(&rig, &run, "ci-waiting 1 "));
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        assert_eq!(reruns(&hub), ["7"]);
        assert_eq!(hub.run_listings(), [HEAD]);
    }

    #[test]
    fn a_refused_rerun_is_a_warning_with_secrets_hidden_and_the_wait_starts() {
        for needle in [RERUN, LISTING] {
            let (rig, run, hub) = on_hiding();
            rig.worker.on_create(Ok(gate_ws(1)));
            rig.worker.on_start_session(Ok(gsession(1)));
            cancelled_before(&hub);
            hub.refuse_saying(needle, &format!("gh: no for {HELD} (HTTP 403)"));
            let logged = Logged::default();
            let step = {
                let _guard = logged.capture();
                go(&rig, &run)
            };
            assert_eq!(step, GateStep::Running, "{needle}");
            assert!(has_step(&rig, &run, "ci-waiting 1 "), "{needle}");
            let warnings = logged.warnings().join("\n");
            assert!(warnings.contains("no for *** (HTTP 403)"), "{warnings}");
            assert!(!logged.text().contains(HELD), "{warnings}");
        }
    }

    #[test]
    fn a_rerun_github_does_not_answer_starts_no_wait_and_is_asked_again() {
        for (needle, asked) in [(RERUN, vec!["7", "7"]), (LISTING, vec!["7"])] {
            let (rig, run, hub) = in_ci();
            cancelled_before(&hub);
            hub.leave_unanswered(needle, 1);
            assert!(try_go(&rig, &run).is_err(), "{needle}");
            assert!(!has_step(&rig, &run, "ci-waiting "), "{needle}");
            assert_eq!(go(&rig, &run), GateStep::ChecksPending, "{needle}");
            assert!(has_step(&rig, &run, "ci-waiting 1 "), "{needle}");
            assert_eq!(reruns(&hub), asked, "{needle}");
        }
    }

    #[test]
    fn a_commit_ruled_wrong_on_every_finding_is_rerun_and_reaches_ready() {
        let mut flow = ruled_wrong();
        assert_eq!(cancels(&flow.hub), ["7"]);
        assert_eq!(flow.go(), GateStep::Running);
        assert_eq!(reruns(&flow.hub), ["7"]);
        assert!(has_step(&flow.rig, &flow.run, "ci-waiting 2 "));

        flow.rig.worker.on_create(Ok(gate_ws(3)));
        assert_eq!(flow.go(), GateStep::Running);
        assert_eq!(flow.go(), GateStep::Running);
        assert!(has_step(&flow.rig, &flow.run, "review-session-started 4"));
        flow.rig.worker.on_review_state(Ok(ReviewState::Done));
        flow.posts_pass();
        let settled = format!("review-gate-state: round 1 head {HEAD} settled 1\nlast: ");
        flow.rig.worker.on_factory_file(Ok(FileRead {
            head: HEAD.into(),
            text: Some(result(0, "done", 2, (0, 0)).replacen("last: ", &settled, 1)),
            ..FileRead::default()
        }));
        assert_eq!(flow.go(), GateStep::ChecksPending);
        assert!(flow.hub.lock().pulls[&12].draft);

        green(&flow.hub);
        assert_eq!(flow.go(), GateStep::Passed { pr: 12 });
        assert!(!flow.hub.lock().pulls[&12].draft);
        let tally = Log::read(&flow.rig.events(&flow.run)).tally(2);
        assert_eq!(tally.gate_retries, 0);
        assert_eq!(tally.review_rounds, 1);
        assert_eq!(cancels(&flow.hub), ["7"]);
        assert_eq!(reruns(&flow.hub), ["7"]);
    }

    #[test]
    fn an_unanswered_rerun_after_a_ruling_starts_no_wait_and_is_asked_again() {
        let flow = ruled_wrong();
        flow.hub.leave_unanswered(RERUN, 1);
        assert!(try_go(&flow.rig, &flow.run).is_err());
        assert!(!has_step(&flow.rig, &flow.run, "ci-waiting 2 "));
        assert_eq!(flow.go(), GateStep::Running);
        assert!(has_step(&flow.rig, &flow.run, "ci-waiting 2 "));
        assert_eq!(reruns(&flow.hub), ["7", "7"]);
    }

    #[test]
    fn a_refused_rerun_after_a_ruling_still_starts_the_wait() {
        let flow = ruled_wrong();
        flow.hub.fail(RERUN, 1);
        assert_eq!(flow.go(), GateStep::Running);
        assert!(has_step(&flow.rig, &flow.run, "ci-waiting 2 "));
        assert_eq!(reruns(&flow.hub), ["7"]);
    }

    fn ruling_gate_was_requested() -> Flow {
        let flow = ruled_wrong();
        flow.rig
            .ctx()
            .record(
                &flow.run,
                Event::StepChanged {
                    step: Step::RulingGateRequested {
                        attempt: 2,
                        k: 3,
                        head: HEAD.into(),
                        target: Target::Machine(machine()).to_string(),
                        from: 1,
                    }
                    .to_string(),
                },
                &Cause::new(CauseStep::Gate, "ruling-gate-requested").attempt(2),
            )
            .unwrap();
        flow
    }

    #[test]
    fn a_ruled_gate_cut_before_its_wait_reruns_first() {
        let flow = ruling_gate_was_requested();
        flow.hub.leave_unanswered(RERUN, 1);
        assert!(try_go(&flow.rig, &flow.run).is_err());
        assert!(!has_step(&flow.rig, &flow.run, "ci-waiting 2 "));
        assert_eq!(flow.go(), GateStep::Running);
        assert!(has_step(&flow.rig, &flow.run, "ci-waiting 2 "));
        assert_eq!(reruns(&flow.hub), ["7", "7"]);
    }

    #[test]
    fn a_ruled_gate_cut_before_its_wait_starts_it_when_the_rerun_is_refused() {
        let flow = ruling_gate_was_requested();
        flow.hub.fail(RERUN, 1);
        assert_eq!(flow.go(), GateStep::Running);
        assert!(has_step(&flow.rig, &flow.run, "ci-waiting 2 "));
        assert_eq!(reruns(&flow.hub), ["7"]);
    }

    #[test]
    fn a_ruled_gate_cut_before_its_wait_starts_none_on_a_commit_the_pull_request_left() {
        let flow = ruling_gate_was_requested();
        flow.hub.leave_unanswered(RERUN, 1);
        assert!(try_go(&flow.rig, &flow.run).is_err());
        assert_eq!(reruns(&flow.hub), ["7"]);
        let next = format!("{:040x}", 9);
        flow.hub.set_head(&next);
        assert_eq!(flow.go(), GateStep::NotReady);
        assert!(has_step(
            &flow.rig,
            &flow.run,
            &format!("gate-moved-while-pending 2 {next}")
        ));
        let mut passes = 0;
        while flow.go() == GateStep::NotReady {
            assert!(!has_step(&flow.rig, &flow.run, "ci-waiting 2 "));
            passes += 1;
            assert!(
                passes <= UNSEEN_PASSES,
                "the ruled session is never dropped"
            );
        }
        assert!(has_step(
            &flow.rig,
            &flow.run,
            &format!("ci-waiting 3 {next}")
        ));
        assert!(!has_step(&flow.rig, &flow.run, "ci-waiting 2 "));
        assert_eq!(reruns(&flow.hub), ["7"]);
    }

    #[test]
    fn a_ruled_gate_left_before_its_wait_is_not_gated_here_while_its_session_is_dropped() {
        let mut flow = ruling_gate_was_requested();
        let next = format!("{:040x}", 9);
        flow.hub.set_head(&next);
        assert_eq!(flow.go(), GateStep::NotReady);
        flow.rig.config.gate_in_ci = false;
        for _ in 1..UNSEEN_PASSES {
            assert_eq!(flow.go(), GateStep::NotReady);
        }
        flow.go();
        assert!(!has_step(&flow.rig, &flow.run, "gate-requested 2 "));
        assert!(has_step(&flow.rig, &flow.run, "gate-requested 3 "));
    }

    #[test]
    fn a_ruled_gate_cut_before_its_wait_asks_again_when_the_moved_heads_checks_are_unread() {
        let flow = ruling_gate_was_requested();
        flow.hub.set_head(&format!("{:040x}", 9));
        flow.hub.leave_unanswered("check-runs", 1);
        assert!(try_go(&flow.rig, &flow.run).is_err());
        assert!(!has_step(&flow.rig, &flow.run, "ci-waiting 2 "));
        assert!(!has_step(
            &flow.rig,
            &flow.run,
            "gate-moved-while-pending 2 "
        ));
        assert_eq!(flow.go(), GateStep::NotReady);
        assert!(has_step(
            &flow.rig,
            &flow.run,
            "gate-moved-while-pending 2 "
        ));
        assert_eq!(reruns(&flow.hub), Vec::<String>::new());
    }

    #[test]
    fn a_ruled_gate_cut_before_its_wait_starts_none_once_the_pull_request_closes() {
        for state in ["CLOSED", "MERGED"] {
            let flow = ruling_gate_was_requested();
            flow.hub.set_state(state);
            assert_eq!(flow.go(), GateStep::Ended, "{state}");
            assert!(!has_step(&flow.rig, &flow.run, "ci-waiting 2 "), "{state}");
            assert_eq!(reruns(&flow.hub), Vec::<String>::new(), "{state}");
        }
    }

    #[test]
    fn a_ruled_gate_cut_before_its_wait_starts_none_while_the_pull_request_is_unread() {
        let flow = ruling_gate_was_requested();
        flow.hub.leave_unanswered("pr view", 1);
        assert!(try_go(&flow.rig, &flow.run).is_err());
        assert!(!has_step(&flow.rig, &flow.run, "ci-waiting 2 "));
        assert_eq!(reruns(&flow.hub), Vec::<String>::new());
        assert_eq!(flow.go(), GateStep::Running);
        assert!(has_step(&flow.rig, &flow.run, "ci-waiting 2 "));
        assert_eq!(reruns(&flow.hub), ["7"]);
    }

    fn command() -> String {
        "gh api".into()
    }

    fn other(kind: OtherKind) -> TrackerError {
        TrackerError::Other {
            kind,
            message: "gh api".into(),
        }
    }

    fn refusals() -> Vec<TrackerError> {
        vec![
            TrackerError::NotFound {
                command: command(),
                status: 1,
                stderr: "HTTP 404: Not Found".into(),
            },
            other(OtherKind::Failed),
            other(OtherKind::InvalidArgument),
        ]
    }

    fn no_answers() -> Vec<TrackerError> {
        vec![
            TrackerError::Timeout {
                command: command(),
                seconds: 60,
            },
            TrackerError::Auth {
                command: command(),
                stderr: "HTTP 401: Bad credentials".into(),
            },
            TrackerError::RateLimited {
                command: command(),
                stderr: "HTTP 429".into(),
            },
            TrackerError::Paused {
                login: "docs-bot".into(),
                budget: Budget::Rest,
                until: "14:00".into(),
            },
            other(OtherKind::NotStarted),
            other(OtherKind::Parse),
            other(OtherKind::NoAnswer),
        ]
    }

    #[test]
    fn a_rerun_error_that_is_a_refusal_starts_the_wait() {
        for error in refusals() {
            assert!(error.refused(), "{error:?}");
            let (rig, run, hub) = in_ci();
            cancelled_before(&hub);
            hub.answer_once_with(RERUN, error.clone());
            assert_eq!(
                go(&rig, &run),
                GateStep::SentBack { attempt: 1 },
                "{error:?}"
            );
            assert!(has_step(&rig, &run, "ci-waiting 1 "), "{error:?}");
            assert_eq!(reruns(&hub), ["7"], "{error:?}");
        }
    }

    #[test]
    fn a_rerun_error_that_is_no_refusal_starts_no_wait_and_is_asked_again() {
        for error in no_answers() {
            assert!(!error.refused(), "{error:?}");
            let (rig, run, hub) = in_ci();
            cancelled_before(&hub);
            hub.answer_once_with(RERUN, error.clone());
            assert!(try_go(&rig, &run).is_err(), "{error:?}");
            assert!(!has_step(&rig, &run, "ci-waiting "), "{error:?}");
            assert_eq!(go(&rig, &run), GateStep::ChecksPending, "{error:?}");
            assert!(has_step(&rig, &run, "ci-waiting 1 "), "{error:?}");
            assert_eq!(reruns(&hub), ["7", "7"], "{error:?}");
        }
    }
}
