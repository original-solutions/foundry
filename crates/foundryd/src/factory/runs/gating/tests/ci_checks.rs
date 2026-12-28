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
                    project: project_id(),
                    login: LOGIN.into(),
                    model: "opus".into(),
                    effort: "high".into(),
                    run: None,
                    suite_elsewhere: false,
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
                    project: project_id(),
                    login: LOGIN.into(),
                    model: "opus".into(),
                    effort: "high".into(),
                    run: None,
                    suite_elsewhere: false,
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
                &Cause::new(CauseStep::Gate, CHECKS_TIMED_OUT).attempt(1),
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

mod cancel_ci_on_send_back {
    use super::gate_session_in_ci::{FAILING, PASSING, idle, on, placed, receipt, view_at};
    use super::review_session::{Flow, result};
    use super::*;
    use crate::factory::github::read::ACTIONS_APP_ID;
    use crate::factory::messages;
    use crate::factory::worker::ReviewState;

    const MINUTE: Duration = Duration::from_secs(60);

    fn checks(hub: &Hub, sha: &str, status: &str, conclusion: Option<&str>) {
        hub.set_runs(
            sha,
            &[
                ("lint", "completed", Some("success"), ACTIONS_APP_ID),
                ("test", status, conclusion, ACTIONS_APP_ID),
            ],
        );
    }

    fn running(hub: &Hub) {
        checks(hub, HEAD, "in_progress", None);
        for (sha, id) in [(HEAD, 71), (MOVED, 72)] {
            hub.set_workflow_runs(
                sha,
                json!([{
                    "id": id,
                    "status": "in_progress",
                    "run_attempt": 1,
                    "workflow_id": 5,
                    "same_repo": true,
                }]),
            );
        }
    }

    fn ci_built() -> (Rig, RunId, Arc<Hub>) {
        let (mut rig, run, hub) = built();
        rig.config.gate_in_ci = true;
        rig.config.required_checks = vec!["lint".into(), "test".into()];
        hub.set_changed(&[("src/lib.rs", None)]);
        running(&hub);
        (rig, run, hub)
    }

    fn waiting() -> (Rig, RunId, Arc<Hub>) {
        let (rig, run, hub) = ci_built();
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        assert_eq!(actions(&hub), Vec::<String>::new());
        (rig, run, hub)
    }

    fn actions(hub: &Hub) -> Vec<String> {
        hub.reads()
            .iter()
            .filter(|read| read.contains("/actions/runs"))
            .map(|read| {
                read.split(" --paginate")
                    .next()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect()
    }

    fn stopped_at_head() -> [String; 2] {
        [
            format!(
                "api repos/{REPO}/actions/runs?head_sha={HEAD}&event=pull_request&per_page=100"
            ),
            format!("api -X POST repos/{REPO}/actions/runs/71/cancel"),
        ]
    }

    fn cancelled_at_head() -> [String; 3] {
        let [listed, cancelled] = stopped_at_head();
        [listed.clone(), cancelled, listed]
    }

    #[test]
    fn a_failed_check_sent_back_cancels_the_runs_on_its_commit_once() {
        let (rig, run, hub) = waiting();
        checks(&hub, HEAD, "completed", Some("failure"));
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(actions(&hub), cancelled_at_head());
        go(&rig, &run);
        assert_eq!(actions(&hub), cancelled_at_head());
    }

    #[test]
    fn a_send_tried_again_does_not_cancel_again() {
        let (rig, run, hub) = waiting();
        checks(&hub, HEAD, "completed", Some("failure"));
        rig.worker.on_send(Err(SendRefused::Failed {
            reason: "the terminal did not answer".into(),
            prompts: Some(1),
        }));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Send(_))));
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(actions(&hub), cancelled_at_head());
    }

    #[test]
    fn a_newer_push_is_never_cancelled() {
        let (rig, run, hub) = waiting();
        checks(&hub, HEAD, "completed", Some("failure"));
        hub.set_head_after_pull_reads(2, MOVED);
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(hub.lock().pulls[&12].head, MOVED);
        assert_eq!(actions(&hub), cancelled_at_head());
    }

    #[test]
    fn a_rejected_receipt_cancels_the_runs_still_going() {
        let (mut rig, run, hub) = on();
        running(&hub);
        placed(&mut rig, &run, 1);
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(receipt(FAILING)));
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert!(has_step(&rig, &run, "gate-failing 1 receipt"));
        assert_eq!(actions(&hub), cancelled_at_head());
    }

    #[test]
    fn open_review_findings_cancel_the_runs_still_going() {
        let mut flow = Flow::ci();
        running(&flow.hub);
        placed(&mut flow.rig, &flow.run, 1);
        flow.show(SessionState::Finished);
        flow.rig.worker.on_factory_file(Ok(receipt(PASSING)));
        assert_eq!(flow.go(), GateStep::Running);
        assert_eq!(flow.go(), GateStep::Running);
        assert_eq!(actions(&flow.hub), Vec::<String>::new());
        let step = flow.finishes(ReviewState::Done, Some(result(10, "open", 1, (1, 0))));
        assert_eq!(step, GateStep::SentBack { attempt: 1 });
        assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 review"));
        assert_eq!(actions(&flow.hub), cancelled_at_head());
    }

    #[test]
    fn a_token_that_may_not_cancel_logs_a_redacted_warning_and_the_send_back_lands() {
        let (rig, run, hub) = waiting();
        let key = format!("fsk_{}", "a1B2".repeat(11));
        hub.refuse(
            "/cancel",
            &format!("https://bot:hunter2@github.com {key} not accessible (HTTP 403)"),
        );
        checks(&hub, HEAD, "completed", Some("failure"));
        let logged = crate::test_log::Logged::default();
        {
            let _capture = logged.capture();
            assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        }
        assert_eq!(event_count(&rig, &run, "gate_sent_back"), 1);
        assert_eq!(sends(&rig).len(), 1);
        assert_eq!(actions(&hub), stopped_at_head());
        let text = logged.text();
        assert!(text.contains("WARN"), "{text}");
        assert!(text.contains("HTTP 403"), "{text}");
        assert!(text.contains("***@github.com"), "{text}");
        for secret in ["hunter2", &key] {
            assert!(!text.contains(secret), "{text}");
        }
        assert!(
            text.contains("factory: the pull request's workflow runs could not be cancelled: "),
            "{text}"
        );
        assert!(
            text.contains(&format!("project={}", rig.ctx().project.id)),
            "{text}"
        );
    }

    #[test]
    fn checks_that_time_out_cancel_the_runs_still_going_and_the_run_is_stuck() {
        let (rig, run, hub) = waiting();
        rig.clock.advance(31 * MINUTE);
        let step = go(&rig, &run);
        assert_stuck(
            &rig,
            &run,
            &step,
            "checks-timed-out",
            "the required checks did not finish within 30 minutes",
        );
        assert_eq!(actions(&hub), stopped_at_head());
    }

    #[test]
    fn a_failure_with_no_retry_left_cancels_the_runs_still_going() {
        let (mut rig, run, hub) = waiting();
        rig.config.limits.gate_retries = 0;
        checks(&hub, HEAD, "completed", Some("failure"));
        let step = go(&rig, &run);
        assert!(matches!(step, GateStep::Stuck { .. }), "{step:?}");
        assert_eq!(actions(&hub), stopped_at_head());
    }

    #[test]
    fn a_stuck_run_whose_head_moved_cancels_only_the_commit_it_waited_on() {
        let (mut rig, run, hub) = on();
        running(&hub);
        placed(&mut rig, &run, 1);
        rig.step(&run, "gate-session-stuck 1 1 gate-session-wrote");
        hub.set_head(MOVED);
        let step = go(&rig, &run);
        assert!(matches!(step, GateStep::Stuck { .. }), "{step:?}");
        assert_eq!(actions(&hub), stopped_at_head());
    }

    #[test]
    fn a_run_stuck_after_its_send_back_cancels_nothing_more() {
        let (mut rig, run, hub) = waiting();
        checks(&hub, HEAD, "completed", Some("failure"));
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        rig.view = gate_machine(StoreView::builder()).build();
        let step = go(&rig, &run);
        assert_stuck(&rig, &run, &step, "session-gone", SESSION_GONE);
        assert_eq!(actions(&hub), cancelled_at_head());
    }

    #[test]
    fn an_arbiters_ruling_sent_back_cancels_nothing_more() {
        let mut flow = Flow::ci();
        running(&flow.hub);
        placed(&mut flow.rig, &flow.run, 1);
        flow.show(SessionState::Finished);
        flow.rig.worker.on_factory_file(Ok(receipt(PASSING)));
        assert_eq!(flow.go(), GateStep::Running);
        assert_eq!(flow.go(), GateStep::Running);
        let step = flow.finishes(ReviewState::Done, Some(result(10, "open", 1, (1, 0))));
        assert_eq!(step, GateStep::SentBack { attempt: 1 });
        view_at(&mut flow.rig, &flow.run, SessionState::Idle, None, None, 2);
        let message = messages::arbiter_ruled(HEAD, "", &[], &[], "/body.md");
        let step = flow
            .rig
            .ctx()
            .send_ruling_back(&flow.run, 1, 2, message)
            .unwrap();
        assert_eq!(step, GateStep::SentBack { attempt: 1 });
        assert_eq!(sends(&flow.rig).len(), 2);
        assert_eq!(actions(&flow.hub), cancelled_at_head());
    }

    #[test]
    fn a_run_stuck_after_its_commit_passed_cancels_nothing() {
        let mut flow = Flow::ci();
        running(&flow.hub);
        checks(&flow.hub, HEAD, "completed", Some("success"));
        flow.started();
        assert!(has_step(
            &flow.rig,
            &flow.run,
            &format!("gate-passed {HEAD} 2")
        ));
        running(&flow.hub);
        let step = flow.finishes(ReviewState::Done, Some(result(0, "done", 1, (0, 0))));
        assert_eq!(step, GateStep::ChecksPending);
        flow.rig.clock.advance(31 * MINUTE);
        let step = flow.go();
        assert_stuck(
            &flow.rig,
            &flow.run,
            &step,
            "checks-timed-out",
            "the required checks did not finish within 30 minutes",
        );
        assert_eq!(actions(&flow.hub), Vec::<String>::new());
    }

    #[test]
    fn a_refused_cancel_still_leaves_the_run_stuck() {
        let (rig, run, hub) = waiting();
        hub.refuse(
            "/cancel",
            "Resource not accessible by integration (HTTP 403)",
        );
        rig.clock.advance(31 * MINUTE);
        let step = go(&rig, &run);
        assert_stuck(
            &rig,
            &run,
            &step,
            "checks-timed-out",
            "the required checks did not finish within 30 minutes",
        );
        assert_eq!(actions(&hub), stopped_at_head());
    }

    #[test]
    fn a_gate_outside_ci_never_cancels_on_a_send_back_or_when_stuck() {
        for retries in [1, 0] {
            let (mut rig, run, hub) = waiting();
            rig.config.gate_in_ci = false;
            rig.config.limits.gate_retries = retries;
            let step = gated(&mut rig, &run, 1, PASS_TAIL);
            if retries == 0 {
                assert!(matches!(step, GateStep::Stuck { .. }), "{step:?}");
            } else {
                assert_eq!(step, GateStep::SentBack { attempt: 1 });
            }
            assert_eq!(actions(&hub), Vec::<String>::new());
        }
    }

    fn cancelled_at_moved() -> [String; 3] {
        let listed = format!(
            "api repos/{REPO}/actions/runs?head_sha={MOVED}&event=pull_request&per_page=100"
        );
        [
            listed.clone(),
            format!("api -X POST repos/{REPO}/actions/runs/72/cancel"),
            listed,
        ]
    }

    fn second_attempt_waits_on_a_new_commit() -> (Rig, RunId, Arc<Hub>) {
        let (mut rig, run, hub) = waiting();
        checks(&hub, HEAD, "completed", Some("failure"));
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(actions(&hub), cancelled_at_head());
        hub.set_head(MOVED);
        checks(&hub, MOVED, "in_progress", None);
        reported_again(&mut rig, &run, &hub, 2);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        assert_eq!(actions(&hub), cancelled_at_head());
        (rig, run, hub)
    }

    #[test]
    fn a_second_attempt_sent_back_cancels_only_its_own_commit() {
        let (rig, run, hub) = second_attempt_waits_on_a_new_commit();
        checks(&hub, MOVED, "completed", Some("failure"));
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 2 });
        assert_eq!(actions(&hub)[3..], cancelled_at_moved());
    }

    #[test]
    fn a_second_attempt_that_times_out_cancels_only_its_own_commit() {
        let (rig, run, hub) = second_attempt_waits_on_a_new_commit();
        rig.clock.advance(31 * MINUTE);
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(actions(&hub)[3..], cancelled_at_moved()[..2]);
    }

    #[test]
    fn a_second_attempt_that_conflicts_before_its_checks_cancels_nothing_more() {
        let (mut rig, run, hub) = waiting();
        checks(&hub, HEAD, "completed", Some("failure"));
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        hub.set_head(MOVED);
        hub.set_mergeable("CONFLICTING");
        reported_again(&mut rig, &run, &hub, 2);
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 2 });
        assert!(has_step(&rig, &run, "gate-failing 2 conflict"));
        assert_eq!(actions(&hub), cancelled_at_head());
    }

    #[test]
    fn the_send_back_goes_before_the_cancel() {
        let (rig, run, hub) = waiting();
        checks(&hub, HEAD, "completed", Some("failure"));
        let (ledger, of) = (rig.ledger.clone(), run.clone());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let at = seen.clone();
        hub.at_cancel(move || {
            let events = ledger.read(&of).unwrap();
            let sent = events.iter().filter(|e| e.event == "gate_sent_back");
            lock(&at).push(sent.count());
        });
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(*lock(&seen), [1]);
    }

    #[test]
    fn a_stuck_run_is_labelled_before_the_cancel() {
        let (rig, run, hub) = waiting();
        let (sim, seen) = (rig.sim.clone(), Arc::new(Mutex::new(Vec::new())));
        let at = seen.clone();
        hub.at_cancel(move || lock(&at).push(sim.labels()));
        rig.clock.advance(31 * MINUTE);
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(*lock(&seen), [["factory:stuck"]]);
    }

    #[test]
    fn a_failed_check_a_resume_takes_cancels_the_runs_once() {
        let (mut rig, run, hub) = waiting();
        checks(&hub, HEAD, "completed", Some("failure"));
        show(&mut rig, &run, SessionState::Finished, 1, &[]);
        assert_eq!(go(&rig, &run), GateStep::Resuming { attempt: 1 });
        assert_eq!(sends(&rig), vec![]);
        assert_eq!(actions(&hub), cancelled_at_head());
        go(&rig, &run);
        assert_eq!(actions(&hub), cancelled_at_head());
    }

    #[test]
    fn open_review_findings_a_resume_takes_cancel_the_runs() {
        let mut flow = Flow::ci();
        running(&flow.hub);
        placed(&mut flow.rig, &flow.run, 1);
        flow.show(SessionState::Finished);
        flow.rig.worker.on_factory_file(Ok(receipt(PASSING)));
        assert_eq!(flow.go(), GateStep::Running);
        assert_eq!(flow.go(), GateStep::Running);
        flow.rig.worker.on_review_state(Ok(ReviewState::Done));
        flow.rig
            .worker
            .on_factory_file(Ok(crate::factory::worker::FileRead {
                head: HEAD.into(),
                text: Some(result(10, "open", 1, (1, 0))),
                ..Default::default()
            }));
        view_at(
            &mut flow.rig,
            &flow.run,
            SessionState::Finished,
            Some((1, SessionState::Finished)),
            None,
            1,
        );
        assert_eq!(flow.go(), GateStep::Resuming { attempt: 1 });
        assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 review"));
        assert_eq!(actions(&flow.hub), cancelled_at_head());
    }

    #[test]
    fn an_arbiters_ruling_a_resume_takes_cancels_nothing_more() {
        let mut flow = Flow::ci();
        running(&flow.hub);
        placed(&mut flow.rig, &flow.run, 1);
        flow.show(SessionState::Finished);
        flow.rig.worker.on_factory_file(Ok(receipt(PASSING)));
        assert_eq!(flow.go(), GateStep::Running);
        assert_eq!(flow.go(), GateStep::Running);
        let step = flow.finishes(ReviewState::Done, Some(result(10, "open", 1, (1, 0))));
        assert_eq!(step, GateStep::SentBack { attempt: 1 });
        view_at(
            &mut flow.rig,
            &flow.run,
            SessionState::Finished,
            None,
            None,
            2,
        );
        let message = messages::arbiter_ruled(HEAD, "", &[], &[], "/body.md");
        let step = flow
            .rig
            .ctx()
            .send_ruling_back(&flow.run, 1, 2, message)
            .unwrap();
        assert_eq!(step, GateStep::Resuming { attempt: 1 });
        assert_eq!(actions(&flow.hub), cancelled_at_head());
    }

    #[test]
    fn a_gate_outside_ci_never_cancels_when_a_resume_takes_the_failure() {
        let (mut rig, run, hub) = waiting();
        rig.config.gate_in_ci = false;
        place(&mut rig, &run, 1, 1);
        show(&mut rig, &run, SessionState::Finished, 1, &[exited(1, 101)]);
        rig.worker.on_tail(Ok(FAIL_TAIL.into()));
        assert_eq!(go(&rig, &run), GateStep::Resuming { attempt: 1 });
        assert_eq!(actions(&hub), Vec::<String>::new());
    }

    fn ended_at(hub: &Hub, run_attempt: u32, conclusion: &str) {
        hub.set_workflow_runs(
            HEAD,
            json!([{
                "id": 71,
                "status": "completed",
                "conclusion": conclusion,
                "run_attempt": run_attempt,
                "workflow_id": 5,
                "same_repo": true,
            }]),
        );
    }

    fn rerun_at_head() -> [String; 2] {
        [
            cancelled_at_head()[0].clone(),
            format!("api -X POST repos/{REPO}/actions/runs/71/rerun"),
        ]
    }

    fn gated_again_after_a_cancel(conclusion: &str) -> (Rig, RunId, Arc<Hub>) {
        let (mut rig, run, hub) = waiting();
        checks(&hub, HEAD, "completed", Some("failure"));
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(actions(&hub), cancelled_at_head());
        checks(&hub, HEAD, "completed", Some(conclusion));
        ended_at(&hub, 1, "cancelled");
        reported_again(&mut rig, &run, &hub, 2);
        (rig, run, hub)
    }

    #[test]
    fn a_commit_gated_again_reruns_what_its_send_back_cancelled_and_passes() {
        let (rig, run, hub) = gated_again_after_a_cancel("cancelled");
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        assert_eq!(actions(&hub)[3..], rerun_at_head());
        assert!(!has_step(&rig, &run, "gate-failing 2"));
        checks(&hub, HEAD, "completed", Some("success"));
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(sends(&rig).len(), 1);
    }

    #[test]
    fn checks_skipped_behind_a_cancelled_run_are_run_again() {
        let (rig, run, hub) = gated_again_after_a_cancel("skipped");
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        assert_eq!(actions(&hub)[3..], rerun_at_head());
    }

    #[test]
    fn a_rerun_that_fails_is_sent_back() {
        for conclusion in ["failure", "cancelled"] {
            let (rig, run, hub) = gated_again_after_a_cancel("cancelled");
            assert_eq!(go(&rig, &run), GateStep::ChecksPending);
            checks(&hub, HEAD, "completed", Some(conclusion));
            ended_at(&hub, 2, conclusion);
            assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 2 });
            let reruns = actions(&hub)
                .iter()
                .filter(|call| call.ends_with("/rerun"))
                .count();
            assert_eq!(reruns, 1, "{conclusion}");
        }
    }

    #[test]
    fn a_refused_rerun_is_warned_of_and_the_checks_fail_as_before() {
        let (rig, run, hub) = gated_again_after_a_cancel("cancelled");
        let key = format!("fsk_{}", "a1B2".repeat(11));
        hub.refuse("/rerun", &format!("{key} not accessible (HTTP 403)"));
        let logged = crate::test_log::Logged::default();
        {
            let _capture = logged.capture();
            assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 2 });
        }
        let text = logged.text();
        assert!(
            text.contains(
                "factory: the pull request's cancelled workflow runs could not be started again: "
            ),
            "{text}"
        );
        assert!(text.contains("HTTP 403"), "{text}");
        assert!(!text.contains(&key), "{text}");
    }

    #[test]
    fn a_first_attempt_never_reruns_a_cancelled_run() {
        let (rig, run, hub) = waiting();
        checks(&hub, HEAD, "completed", Some("cancelled"));
        ended_at(&hub, 1, "cancelled");
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert!(!actions(&hub).iter().any(|call| call.ends_with("/rerun")));
    }

    fn reruns(hub: &Hub) -> usize {
        actions(hub)
            .iter()
            .filter(|call| call.ends_with("/rerun"))
            .count()
    }

    fn at_head(hub: &Hub, runs: &[(u64, &str, Option<&str>, u32)]) {
        let runs: Vec<_> = runs
            .iter()
            .map(|(id, status, conclusion, run_attempt)| {
                json!({
                    "id": id,
                    "status": status,
                    "conclusion": conclusion,
                    "run_attempt": run_attempt,
                    "workflow_id": id,
                    "same_repo": true,
                })
            })
            .collect();
        hub.set_workflow_runs(HEAD, json!(runs));
    }

    fn jobs(hub: &Hub, lint: (&str, u64), test: (&str, u64)) {
        let url = |run: u64| format!("https://github.com/{REPO}/actions/runs/{run}/job/{run}");
        for (id, status) in [(71, "completed"), (72, "completed")] {
            hub.answer(
                &format!("repos/{REPO}/actions/runs/{id}"),
                json!({"id": id, "status": status, "run_attempt": 1, "workflow_id": id}),
            );
            hub.answer(
                &format!("repos/{REPO}/actions/jobs/{id}"),
                json!({"id": id, "run_id": id, "run_attempt": 1}),
            );
        }
        hub.set_run_pages(
            HEAD,
            &[
                ("lint", "completed", Some(lint.0), &url(lint.1)),
                ("test", "completed", Some(test.0), &url(test.1)),
            ],
        );
    }

    #[test]
    fn a_run_someone_had_rerun_before_the_cancel_is_still_started_again() {
        let (rig, run, hub) = gated_again_after_a_cancel("cancelled");
        ended_at(&hub, 2, "cancelled");
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        assert_eq!(actions(&hub)[3..], rerun_at_head());
        assert!(has_step(&rig, &run, "ci-rerunning 2 71 2"));
    }

    #[test]
    fn a_cancelled_run_is_started_again_while_a_required_check_is_missing() {
        let (rig, run, hub) = gated_again_after_a_cancel("cancelled");
        hub.set_run_pages(HEAD, &[("lint", "completed", Some("success"), "")]);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        assert_eq!(reruns(&hub), 1);
        assert!(has_step(&rig, &run, "ci-rerunning 2 71 1"));
        ended_at(&hub, 2, "success");
        checks(&hub, HEAD, "completed", Some("success"));
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(reruns(&hub), 1);
    }

    #[test]
    fn a_third_attempt_on_the_commit_starts_the_cancelled_run_again() {
        let (mut rig, run, hub) = gated_again_after_a_cancel("cancelled");
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        checks(&hub, HEAD, "completed", Some("failure"));
        at_head(&hub, &[(71, "in_progress", None, 2)]);
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 2 });
        checks(&hub, HEAD, "completed", Some("cancelled"));
        ended_at(&hub, 2, "cancelled");
        reported_again(&mut rig, &run, &hub, 3);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        assert_eq!(reruns(&hub), 2);
        assert!(!has_step(&rig, &run, "gate-failing 3"));
    }

    #[test]
    fn an_unrelated_run_still_going_hides_no_failed_check() {
        for going in [true, false] {
            let (rig, run, hub) = gated_again_after_a_cancel("failure");
            let other = if going {
                (72, "in_progress", None, 1)
            } else {
                (72, "completed", Some("cancelled"), 1)
            };
            at_head(&hub, &[(71, "completed", Some("failure"), 1), other]);
            assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 2 });
            assert_eq!(reruns(&hub), 0);
        }
    }

    #[test]
    fn a_failed_check_of_a_run_that_ended_is_not_hidden_by_a_cancelled_one() {
        let (rig, run, hub) = gated_again_after_a_cancel("failure");
        jobs(&hub, ("cancelled", 72), ("failure", 71));
        at_head(
            &hub,
            &[
                (71, "completed", Some("failure"), 1),
                (72, "completed", Some("cancelled"), 1),
            ],
        );
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 2 });
        assert_eq!(reruns(&hub), 0);
    }

    #[test]
    fn of_a_run_still_going_only_a_cancelled_check_is_waited_for() {
        for (conclusion, step) in [
            ("failure", GateStep::SentBack { attempt: 2 }),
            ("cancelled", GateStep::ChecksPending),
        ] {
            let (rig, run, hub) = gated_again_after_a_cancel(conclusion);
            jobs(&hub, ("success", 72), (conclusion, 71));
            at_head(
                &hub,
                &[
                    (71, "in_progress", None, 2),
                    (72, "completed", Some("success"), 1),
                ],
            );
            assert_eq!(go(&rig, &run), step, "{conclusion}");
            assert_eq!(reruns(&hub), 0, "{conclusion}");
        }
    }

    #[test]
    fn a_check_that_fails_because_its_run_was_cancelled_is_run_again() {
        for test in ["cancelled", "skipped", "success"] {
            let (rig, run, hub) = gated_again_after_a_cancel("failure");
            jobs(&hub, ("failure", 71), (test, 71));
            ended_at(&hub, 1, "cancelled");
            assert_eq!(go(&rig, &run), GateStep::ChecksPending, "{test}");
            assert_eq!(reruns(&hub), 1, "{test}");
        }
    }

    #[test]
    fn a_check_that_failed_before_its_run_was_cancelled_still_fails() {
        for status in ["completed", "in_progress"] {
            let (rig, run, hub) = gated_again_after_a_cancel("failure");
            jobs(&hub, ("cancelled", 71), ("failure", 71));
            let conclusion = (status == "completed").then_some("cancelled");
            at_head(&hub, &[(71, status, conclusion, 1)]);
            let step = go(&rig, &run);
            assert_eq!(step, GateStep::SentBack { attempt: 2 }, "{status}");
            assert_eq!(reruns(&hub), 0, "{status}");
        }
    }

    #[test]
    fn a_failure_on_another_commit_is_not_held_against_this_one() {
        let (mut rig, run, hub) = second_attempt_waits_on_a_new_commit();
        hub.set_runs(
            MOVED,
            &[
                ("lint", "completed", Some("failure"), ACTIONS_APP_ID),
                ("test", "completed", Some("success"), ACTIONS_APP_ID),
            ],
        );
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 2 });
        hub.set_head(HEAD);
        jobs(&hub, ("failure", 71), ("cancelled", 71));
        ended_at(&hub, 1, "cancelled");
        reported_again(&mut rig, &run, &hub, 3);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        assert_eq!(reruns(&hub), 1);
    }

    #[test]
    fn a_send_back_records_the_runs_it_cancelled_and_a_stop_records_none() {
        let (rig, run, hub) = waiting();
        checks(&hub, HEAD, "completed", Some("failure"));
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert!(has_step(&rig, &run, "ci-cancelled 1 71 1"));

        let (rig, run, hub) = waiting();
        rig.clock.advance(31 * MINUTE);
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(actions(&hub), stopped_at_head());
        assert_eq!(step_count(&rig, &run, "ci-cancelled "), 0);
    }

    #[test]
    fn a_send_back_records_a_run_already_stopped_and_not_one_that_finished() {
        let (rig, run, hub) = waiting();
        checks(&hub, HEAD, "completed", Some("failure"));
        at_head(
            &hub,
            &[
                (71, "in_progress", None, 2),
                (72, "completed", Some("success"), 1),
                (73, "completed", Some("cancelled"), 1),
            ],
        );
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert!(has_step(&rig, &run, "ci-cancelled 1 71 2"));
        assert!(has_step(&rig, &run, "ci-cancelled 1 73 1"));
        assert_eq!(step_count(&rig, &run, "ci-cancelled "), 2);
    }

    #[test]
    fn a_send_back_that_found_nothing_to_cancel_names_no_run() {
        let (rig, run, hub) = waiting();
        checks(&hub, HEAD, "completed", Some("failure"));
        ended_at(&hub, 1, "cancelled");
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(actions(&hub), stopped_at_head()[..1]);
        assert_eq!(step_count(&rig, &run, "ci-cancelled "), 0);
        assert!(has_step(&rig, &run, "ci-cancel-settled 1"));
    }

    #[test]
    fn a_send_back_is_unsure_of_its_runs_before_it_cancels_any() {
        let (rig, run, hub) = waiting();
        checks(&hub, HEAD, "completed", Some("failure"));
        let (ledger, of) = (rig.ledger.clone(), run.clone());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let at = seen.clone();
        hub.at_cancel(move || {
            let recorded = |step: &str| {
                let events = ledger.read(&of).unwrap();
                events
                    .iter()
                    .any(|event| serde_json::to_string(event).unwrap().contains(step))
            };
            lock(&at).push((
                recorded("ci-cancel-unsure 1"),
                recorded("ci-cancel-settled 1"),
            ));
        });
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(*lock(&seen), [(true, false)]);
        assert!(has_step(&rig, &run, "ci-cancel-settled 1"));
    }

    #[test]
    fn a_refused_cancel_names_no_run_and_stays_unsure_and_one_with_no_answer_names_its_run() {
        for refused in [true, false] {
            let (rig, run, hub) = waiting();
            checks(&hub, HEAD, "completed", Some("failure"));
            if refused {
                hub.refuse("/cancel", "Not accessible (HTTP 403)");
            } else {
                hub.drop_answer("/cancel", 1);
            }
            assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
            let recorded = step_count(&rig, &run, "ci-cancelled 1 71 1");
            assert_eq!(recorded, usize::from(!refused), "{refused}");
            assert_eq!(step_count(&rig, &run, "ci-cancel-unsure 1"), 1);
            let settled = step_count(&rig, &run, "ci-cancel-settled 1");
            assert_eq!(settled, usize::from(!refused), "{refused}");
        }
    }

    #[test]
    fn cancelled_runs_that_cannot_be_listed_are_warned_of_and_the_send_back_lands() {
        let (rig, run, hub) = waiting();
        checks(&hub, HEAD, "completed", Some("failure"));
        hub.refuse(
            "workflow_id",
            "https://bot:hunter2@github.com not accessible (HTTP 403)",
        );
        let logged = crate::test_log::Logged::default();
        {
            let _capture = logged.capture();
            assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        }
        assert_eq!(actions(&hub), cancelled_at_head());
        assert_eq!(step_count(&rig, &run, "ci-cancelled "), 0);
        assert_eq!(step_count(&rig, &run, "ci-cancel-settled "), 0);
        let text = logged.text();
        assert!(
            text.contains("factory: the cancelled workflow runs could not be listed: "),
            "{text}"
        );
        assert!(text.contains("***@github.com"), "{text}");
        assert!(!text.contains("hunter2"), "{text}");
    }

    #[test]
    fn a_run_still_stopping_is_waited_for_and_then_started_again() {
        for (lint, test) in [("success", "success"), ("failure", "cancelled")] {
            let (rig, run, hub) = gated_again_after_a_cancel("success");
            jobs(&hub, (lint, 71), (test, 71));
            at_head(&hub, &[(71, "in_progress", None, 1)]);
            assert_eq!(go(&rig, &run), GateStep::ChecksPending, "{lint}");
            assert_eq!(reruns(&hub), 0, "{lint}");
            ended_at(&hub, 1, "cancelled");
            assert_eq!(go(&rig, &run), GateStep::ChecksPending, "{lint}");
            assert_eq!(reruns(&hub), 1, "{lint}");
            jobs(&hub, ("success", 71), ("success", 71));
            ended_at(&hub, 2, "success");
            assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 }, "{lint}");
        }
    }

    #[test]
    fn checks_that_passed_wait_for_a_stopping_run_no_longer_than_the_time_for_checks() {
        let (rig, run, hub) = gated_again_after_a_cancel("success");
        at_head(&hub, &[(71, "in_progress", None, 1)]);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        rig.clock.advance(31 * MINUTE);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(reruns(&hub), 0);
    }

    #[test]
    fn checks_that_passed_do_not_wait_for_a_run_the_send_back_did_not_cancel() {
        for going in [(71, "in_progress", None, 2), (72, "in_progress", None, 1)] {
            let (rig, run, hub) = gated_again_after_a_cancel("success");
            jobs(&hub, ("success", 72), ("success", 71));
            at_head(&hub, &[going]);
            assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 }, "{going:?}");
        }
    }

    #[test]
    fn checks_that_passed_are_read_again_once_their_own_run_has_rerun() {
        let (rig, run, hub) = gated_again_after_a_cancel("success");
        jobs(&hub, ("success", 72), ("success", 71));
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        assert_eq!(reruns(&hub), 1);
        at_head(&hub, &[(71, "in_progress", None, 2)]);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        jobs(&hub, ("success", 72), ("failure", 71));
        at_head(&hub, &[(71, "completed", Some("failure"), 2)]);
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 2 });
        assert_eq!(reruns(&hub), 1);
    }

    #[test]
    fn checks_that_passed_wait_for_their_own_rerun_no_longer_than_the_time_for_checks() {
        let (rig, run, hub) = gated_again_after_a_cancel("success");
        jobs(&hub, ("success", 72), ("success", 71));
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        at_head(&hub, &[(71, "in_progress", None, 2)]);
        rig.clock.advance(31 * MINUTE);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
    }

    #[test]
    fn a_rerun_without_a_required_check_holds_no_pass() {
        let (rig, run, hub) = gated_again_after_a_cancel("success");
        jobs(&hub, ("success", 72), ("success", 72));
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(reruns(&hub), 1);
    }

    #[test]
    fn a_rerun_with_no_answer_is_tried_again_and_the_attempt_goes_on() {
        for needle in ["/rerun", "actions/runs?head_sha"] {
            let (rig, run, hub) = gated_again_after_a_cancel("cancelled");
            hub.drop_answer(needle, 1);
            assert_eq!(go(&rig, &run), GateStep::ChecksPending, "{needle}");
            assert!(!has_step(&rig, &run, "gate-failing 2"), "{needle}");
            let before = reruns(&hub);
            assert_eq!(go(&rig, &run), GateStep::ChecksPending, "{needle}");
            assert_eq!(reruns(&hub), before + 1, "{needle}");
            assert_eq!(step_count(&rig, &run, "ci-rerunning 2 71 1"), 1, "{needle}");
            checks(&hub, HEAD, "completed", Some("success"));
            ended_at(&hub, 2, "success");
            assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 }, "{needle}");
        }
    }

    #[test]
    fn a_rerun_that_never_gets_an_answer_ends_with_the_time_for_checks() {
        let (rig, run, hub) = gated_again_after_a_cancel("cancelled");
        hub.drop_answer("/rerun", 9);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        rig.clock.advance(31 * MINUTE);
        let step = go(&rig, &run);
        assert_stuck(
            &rig,
            &run,
            &step,
            "checks-timed-out",
            "the required checks did not finish within 30 minutes",
        );
    }

    #[test]
    fn one_refused_rerun_does_not_fail_the_checks_of_another() {
        for (cancelled, step) in [
            (71, GateStep::ChecksPending),
            (72, GateStep::SentBack { attempt: 2 }),
        ] {
            let (rig, run, hub) = gated_again_after_a_cancel("cancelled");
            jobs(&hub, ("success", 71), ("cancelled", cancelled));
            at_head(
                &hub,
                &[
                    (71, "completed", Some("cancelled"), 1),
                    (72, "completed", Some("cancelled"), 1),
                ],
            );
            hub.refuse("runs/72/rerun", "Resource not accessible (HTTP 403)");
            assert_eq!(go(&rig, &run), step, "{cancelled}");
            assert_eq!(reruns(&hub), 2, "{cancelled}");
        }
    }

    #[test]
    fn a_refused_listing_fails_the_checks_as_before() {
        let (rig, run, hub) = gated_again_after_a_cancel("cancelled");
        hub.refuse("actions/runs?head_sha", "Not accessible (HTTP 403)");
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 2 });
        assert_eq!(reruns(&hub), 0);
    }

    #[test]
    fn checks_that_passed_still_have_the_commits_cancelled_run_started_again() {
        let (rig, run, hub) = gated_again_after_a_cancel("success");
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(actions(&hub)[3..], rerun_at_head());
    }

    #[test]
    fn checks_that_passed_wait_for_the_rerun_to_be_answered_and_no_longer() {
        let (rig, run, hub) = gated_again_after_a_cancel("success");
        hub.drop_answer("/rerun", 1);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(reruns(&hub), 2);

        let (rig, run, hub) = gated_again_after_a_cancel("success");
        hub.drop_answer("/rerun", 9);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        rig.clock.advance(31 * MINUTE);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });

        let (rig, run, hub) = gated_again_after_a_cancel("success");
        hub.drop_answer("actions/runs?head_sha", 1);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(reruns(&hub), 1);

        for needle in ["/rerun", "actions/runs?head_sha"] {
            let (rig, run, hub) = gated_again_after_a_cancel("success");
            hub.refuse(needle, "Not accessible (HTTP 403)");
            assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 }, "{needle}");
        }
    }

    #[test]
    fn a_stop_whose_label_or_comment_fails_still_cancels_once() {
        for write in ["--add-label", "/comments"] {
            let (rig, run, hub) = waiting();
            rig.sim.fail(write, 1);
            rig.clock.advance(31 * MINUTE);
            assert!(try_go(&rig, &run).is_err(), "{write}");
            assert_eq!(actions(&hub), stopped_at_head(), "{write}");
            ended_at(&hub, 1, "cancelled");
            assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }), "{write}");
            let cancels = actions(&hub);
            let cancels = cancels.iter().filter(|call| call.ends_with("/cancel"));
            assert_eq!(cancels.count(), 1, "{write}");
        }
    }

    fn failed_checks_sent_back_with_a_session() -> Flow {
        let mut flow = Flow::ci();
        running(&flow.hub);
        placed(&mut flow.rig, &flow.run, 1);
        checks(&flow.hub, HEAD, "completed", Some("failure"));
        idle(&mut flow.rig, &flow.run, 1);
        flow.rig.worker.on_factory_file(Ok(receipt(PASSING)));
        assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 });
        assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 checks"));
        ended_at(&flow.hub, 1, "cancelled");
        flow.hub.set_tip(BRANCH, HEAD);
        reported_again(&mut flow.rig, &flow.run, &flow.hub, 2);
        view_at(&mut flow.rig, &flow.run, SessionState::Idle, None, None, 2);
        flow
    }

    #[test]
    fn a_check_the_factory_cancelled_does_not_make_the_commit_unchanged() {
        let flow = failed_checks_sent_back_with_a_session();
        checks(&flow.hub, HEAD, "completed", Some("cancelled"));
        assert_eq!(flow.go(), GateStep::Running);
        assert!(has_step(&flow.rig, &flow.run, "ci-waiting 2 "));
        assert_eq!(reruns(&flow.hub), 0);
    }

    #[test]
    fn a_check_still_failed_beside_a_cancelled_one_leaves_the_commit_unchanged() {
        let flow = failed_checks_sent_back_with_a_session();
        flow.hub.set_runs(
            HEAD,
            &[
                ("lint", "completed", Some("cancelled"), ACTIONS_APP_ID),
                ("test", "completed", Some("failure"), ACTIONS_APP_ID),
            ],
        );
        let step = flow.go();
        assert!(matches!(step, GateStep::Stuck { .. }), "{step:?}");
        assert!(!has_step(&flow.rig, &flow.run, "ci-waiting 2 "));
    }

    #[test]
    fn a_check_that_failed_in_the_cancelled_run_leaves_the_commit_unchanged() {
        let flow = failed_checks_sent_back_with_a_session();
        jobs(&flow.hub, ("cancelled", 71), ("failure", 71));
        assert!(matches!(flow.go(), GateStep::Stuck { .. }));
        assert_eq!(reruns(&flow.hub), 0);
    }

    #[test]
    fn a_commit_is_judged_unchanged_only_once_its_runs_are_read() {
        let flow = failed_checks_sent_back_with_a_session();
        checks(&flow.hub, HEAD, "completed", Some("cancelled"));
        flow.hub.drop_answer("actions/runs?head_sha", 1);
        assert!(try_go(&flow.rig, &flow.run).is_err());
        assert_eq!(flow.go(), GateStep::Running);

        let flow = failed_checks_sent_back_with_a_session();
        checks(&flow.hub, HEAD, "completed", Some("cancelled"));
        flow.hub
            .refuse("actions/runs?head_sha", "Not accessible (HTTP 403)");
        assert!(matches!(flow.go(), GateStep::Stuck { .. }));
    }

    fn ruled_wrong(flow: &mut Flow) {
        ended_at(&flow.hub, 1, "cancelled");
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
        reported_again(&mut flow.rig, &flow.run, &flow.hub, 2);
        view_at(&mut flow.rig, &flow.run, SessionState::Idle, None, None, 2);
    }

    fn found_after_its_commit_passed(github: impl FnOnce(&Hub)) -> Flow {
        let mut flow = Flow::ci();
        running(&flow.hub);
        checks(&flow.hub, HEAD, "completed", Some("success"));
        flow.started();
        github(&flow.hub);
        let step = flow.finishes(ReviewState::Done, Some(result(10, "open", 1, (1, 0))));
        assert_eq!(step, GateStep::SentBack { attempt: 1 });
        flow
    }

    fn ruled_after_its_commit_passed() -> Flow {
        let mut flow = found_after_its_commit_passed(|_| {});
        assert_eq!(actions(&flow.hub), cancelled_at_head());
        ruled_wrong(&mut flow);
        flow
    }

    fn ruled_though_no_run_was_named(github: impl FnOnce(&Hub)) {
        let mut flow = found_after_its_commit_passed(github);
        assert_eq!(step_count(&flow.rig, &flow.run, "ci-cancelled "), 0);
        assert_eq!(step_count(&flow.rig, &flow.run, "ci-cancel-unsure 1"), 1);
        ruled_wrong(&mut flow);
        assert_eq!(flow.go(), GateStep::Running);
        assert!(has_step(&flow.rig, &flow.run, "ci-waiting 2 "));
        assert_eq!(passes(&flow), 1);
        flow.rig.worker.on_create(Ok(gate_ws(3)));
        flow.go();
        assert_eq!(reruns(&flow.hub), 1);
        assert!(has_step(&flow.rig, &flow.run, "ci-rerunning 2 71 1"));
        assert_eq!(passes(&flow), 2);
    }

    #[test]
    fn a_ruled_attempt_reruns_runs_whose_listing_got_no_answer() {
        ruled_though_no_run_was_named(|hub| hub.drop_answer("workflow_id", 1));
        ruled_though_no_run_was_named(|hub| hub.time_out_once("workflow_id"));
    }

    #[test]
    fn a_ruled_attempt_reruns_runs_whose_cancel_and_listing_got_no_answer() {
        ruled_though_no_run_was_named(|hub| {
            hub.time_out_once("/cancel");
            hub.time_out_once("workflow_id");
        });
    }

    #[test]
    fn a_ruled_attempt_reruns_a_run_cancelled_beside_a_refused_one() {
        ruled_though_no_run_was_named(|hub| {
            at_head(
                hub,
                &[(71, "in_progress", None, 1), (72, "in_progress", None, 1)],
            );
            hub.refuse("72/cancel", "Not accessible (HTTP 403)");
        });
    }

    #[test]
    fn a_ruled_attempt_passes_when_the_refused_cancel_stopped_nothing() {
        let mut flow = found_after_its_commit_passed(|hub| {
            hub.refuse("/cancel", "Not accessible (HTTP 403)");
        });
        assert_eq!(actions(&flow.hub), stopped_at_head());
        ruled_wrong(&mut flow);
        running(&flow.hub);
        checks(&flow.hub, HEAD, "completed", Some("success"));
        assert_eq!(flow.go(), GateStep::Running);
        assert_eq!(passes(&flow), 1);
        flow.rig.worker.on_create(Ok(gate_ws(3)));
        flow.go();
        assert_eq!(passes(&flow), 2);
        assert_eq!(reruns(&flow.hub), 0);
    }

    #[test]
    fn a_cancel_that_timed_out_still_names_its_run() {
        let flow = found_after_its_commit_passed(|hub| hub.time_out_once("/cancel"));
        assert!(has_step(&flow.rig, &flow.run, "ci-cancelled 1 71 1"));
        assert!(has_step(&flow.rig, &flow.run, "ci-cancel-settled 1"));
    }

    fn passes(flow: &Flow) -> usize {
        step_count(&flow.rig, &flow.run, &format!("gate-passed {HEAD} "))
    }

    fn ruled_and_waiting() -> Flow {
        let flow = ruled_after_its_commit_passed();
        assert_eq!(flow.go(), GateStep::Running);
        assert!(has_step(&flow.rig, &flow.run, "ci-waiting 2 "));
        assert_eq!(passes(&flow), 1);
        flow.rig.worker.on_create(Ok(gate_ws(3)));
        flow
    }

    #[test]
    fn a_ruled_attempt_on_a_commit_that_passed_reruns_what_the_findings_cancelled() {
        let flow = ruled_and_waiting();
        flow.go();
        assert_eq!(actions(&flow.hub)[3..], rerun_at_head());
        assert_eq!(passes(&flow), 2);
    }

    #[test]
    fn a_check_skipped_by_the_cancel_is_run_again_though_it_failed_before() {
        let (rig, run, hub) = gated_again_after_a_cancel("failure");
        jobs(&hub, ("cancelled", 71), ("skipped", 71));
        at_head(&hub, &[(71, "completed", Some("cancelled"), 1)]);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        assert_eq!(reruns(&hub), 1);
    }

    #[test]
    fn a_check_that_passed_before_its_run_was_cancelled_is_not_held_as_failed() {
        let flow = ruled_and_waiting();
        jobs(&flow.hub, ("cancelled", 71), ("failure", 71));
        at_head(&flow.hub, &[(71, "completed", Some("cancelled"), 1)]);
        flow.go();
        assert_eq!(reruns(&flow.hub), 1);
        assert_eq!(step_count(&flow.rig, &flow.run, "gate-failing 2"), 0);
    }

    #[test]
    fn a_ruled_attempt_interrupted_before_its_wait_opens_it_on_the_next_pass() {
        let flow = ruled_after_its_commit_passed();
        let target = Target::Machine(machine());
        flow.rig.step(
            &flow.run,
            &format!("ruling-gate-requested 2 3 {HEAD} {target} 1"),
        );
        assert_eq!(flow.go(), GateStep::Running);
        assert_eq!(step_count(&flow.rig, &flow.run, "ci-waiting 2 "), 1);
        assert_eq!(passes(&flow), 1);
    }

    #[test]
    fn a_ruled_attempt_whose_findings_cancelled_nothing_passes_at_once() {
        for cancelled_by_another_attempt in [false, true] {
            ruled_with_nothing_cancelled(cancelled_by_another_attempt);
        }
    }

    fn ruled_with_nothing_cancelled(cancelled_by_another_attempt: bool) {
        let mut flow = Flow::ci();
        running(&flow.hub);
        checks(&flow.hub, HEAD, "completed", Some("success"));
        ended_at(&flow.hub, 1, "success");
        flow.started();
        let step = flow.finishes(ReviewState::Done, Some(result(10, "open", 1, (1, 0))));
        assert_eq!(step, GateStep::SentBack { attempt: 1 });
        assert_eq!(step_count(&flow.rig, &flow.run, "ci-cancelled "), 0);
        assert!(has_step(&flow.rig, &flow.run, "ci-cancel-settled 1"));
        if cancelled_by_another_attempt {
            flow.rig.step(&flow.run, "ci-cancelled 3 71 1");
            flow.rig.step(&flow.run, "ci-cancel-unsure 3");
        }
        ruled_wrong(&mut flow);
        assert_eq!(flow.go(), GateStep::Running);
        assert_eq!(passes(&flow), 2);
        assert_eq!(step_count(&flow.rig, &flow.run, "ci-waiting 2 "), 0);
    }

    #[test]
    fn a_ruled_attempt_tries_a_rerun_with_no_answer_again_before_it_passes() {
        let flow = ruled_and_waiting();
        flow.hub.drop_answer("/rerun", 1);
        flow.go();
        assert_eq!(passes(&flow), 1);
        flow.go();
        assert_eq!(reruns(&flow.hub), 2);
        assert_eq!(passes(&flow), 2);
    }

    #[test]
    fn a_ruled_attempt_waits_for_an_answer_no_longer_than_the_time_for_checks() {
        for needle in ["/rerun", "actions/runs?head_sha"] {
            let flow = ruled_and_waiting();
            flow.hub.drop_answer(needle, 9);
            flow.go();
            assert_eq!(passes(&flow), 1, "{needle}");
            flow.rig.clock.advance(31 * MINUTE);
            flow.go();
            assert_eq!(passes(&flow), 2, "{needle}");
        }
    }

    #[test]
    fn a_ruled_attempt_passes_though_its_rerun_is_refused() {
        let flow = ruled_and_waiting();
        flow.hub.refuse("/rerun", "Not accessible (HTTP 403)");
        flow.go();
        assert_eq!(passes(&flow), 2);
    }

    fn ruled_before_its_commit_passed() -> Flow {
        let mut flow = Flow::ci();
        running(&flow.hub);
        placed(&mut flow.rig, &flow.run, 1);
        flow.show(SessionState::Finished);
        flow.rig.worker.on_factory_file(Ok(receipt(PASSING)));
        assert_eq!(flow.go(), GateStep::Running);
        assert_eq!(flow.go(), GateStep::Running);
        let step = flow.finishes(ReviewState::Done, Some(result(10, "open", 1, (1, 0))));
        assert_eq!(step, GateStep::SentBack { attempt: 1 });
        checks(&flow.hub, HEAD, "completed", Some("cancelled"));
        ruled_wrong(&mut flow);
        assert_eq!(flow.go(), GateStep::Running);
        assert!(has_step(&flow.rig, &flow.run, "ci-waiting 2 "));
        flow.rig.worker.on_create(Ok(gate_ws(3)));
        assert_eq!(flow.go(), GateStep::Running);
        flow
    }

    #[test]
    fn a_ruled_attempt_on_the_same_commit_reruns_what_the_findings_cancelled() {
        let flow = ruled_before_its_commit_passed();
        assert_eq!(actions(&flow.hub)[3..], rerun_at_head());
        assert!(!has_step(&flow.rig, &flow.run, "gate-failing 2"));
        assert_eq!(sends(&flow.rig).len(), 1);
    }

    fn rerun_after_its_checks_passed() -> (Rig, RunId, Arc<Hub>) {
        let (rig, run, hub) = gated_again_after_a_cancel("success");
        jobs(&hub, ("success", 71), ("success", 71));
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        assert_eq!(reruns(&hub), 1);
        at_head(&hub, &[(71, "in_progress", None, 2)]);
        (rig, run, hub)
    }

    #[test]
    fn a_pass_is_on_record_before_its_workflow_is_run_again() {
        let (rig, run, hub) = gated_again_after_a_cancel("success");
        let (ledger, of) = (rig.ledger.clone(), run.clone());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let at = seen.clone();
        hub.at_rerun(move || {
            let events = ledger.read(&of).unwrap();
            let read = events.iter().filter(|event| event.event == "checks_read");
            lock(&at).push(read.count());
        });
        let before = event_count(&rig, &run, "checks_read");
        go(&rig, &run);
        assert_eq!(*lock(&seen), [before + 1]);
    }

    #[test]
    fn a_pass_with_no_workflow_to_run_again_is_recorded_once() {
        let (rig, run, hub) = gated_again_after_a_cancel("success");
        at_head(&hub, &[(71, "completed", Some("success"), 2)]);
        let before = event_count(&rig, &run, "checks_read");
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(event_count(&rig, &run, "checks_read"), before + 1);
    }

    #[test]
    fn a_rerun_still_going_at_the_limit_keeps_the_pass_read_before_it() {
        type Row = (&'static str, &'static str, Option<&'static str>, u64);
        let states: [&[Row]; 3] = [
            &[
                ("lint", "in_progress", None, ACTIONS_APP_ID),
                ("test", "in_progress", None, ACTIONS_APP_ID),
            ],
            &[("lint", "completed", Some("success"), ACTIONS_APP_ID)],
            &[
                ("lint", "completed", Some("success"), ACTIONS_APP_ID),
                ("test", "queued", None, ACTIONS_APP_ID),
            ],
        ];
        for state in states {
            let (rig, run, hub) = rerun_after_its_checks_passed();
            hub.set_runs(HEAD, state);
            assert_eq!(go(&rig, &run), GateStep::ChecksPending, "{state:?}");
            rig.clock.advance(31 * MINUTE);
            assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 }, "{state:?}");
            assert!(has_step(&rig, &run, &format!("gate-passed {HEAD} ")));
        }
    }

    #[test]
    fn a_cancelled_or_skipped_check_in_a_rerun_still_going_keeps_no_pass() {
        for check in ["cancelled", "skipped"] {
            let (rig, run, hub) = rerun_after_its_checks_passed();
            jobs(&hub, ("success", 71), (check, 71));
            at_head(&hub, &[(71, "in_progress", None, 2)]);
            assert_eq!(go(&rig, &run), GateStep::ChecksPending, "{check}");
            rig.clock.advance(31 * MINUTE);
            timed_out(&go(&rig, &run));
            assert!(!has_step(&rig, &run, &format!("gate-passed {HEAD} ")));
        }
    }

    fn timed_out(step: &GateStep) {
        assert!(
            matches!(step, GateStep::Stuck { reason } if reason.ends_with(" within 30 minutes")),
            "{step:?}"
        );
    }

    fn unreported(hub: &Hub, run: u64) {
        let url = format!("https://github.com/{REPO}/actions/runs/{run}/job/{run}");
        hub.set_run_pages(HEAD, &[("lint", "completed", Some("success"), &url)]);
    }

    fn reviewed_after_a_rerun() -> Flow {
        let flow = ruled_before_its_commit_passed();
        assert_eq!(reruns(&flow.hub), 1);
        jobs(&flow.hub, ("success", 71), ("success", 71));
        ended_at(&flow.hub, 2, "success");
        assert_eq!(flow.go(), GateStep::Running);
        assert_eq!(flow.go(), GateStep::Running);
        flow
    }

    fn review_done(flow: &mut Flow) -> GateStep {
        flow.finishes(ReviewState::Done, Some(result(0, "done", 2, (0, 0))))
    }

    #[test]
    fn a_rerun_that_failed_beside_a_cancelled_check_is_sent_back() {
        for conclusion in ["failure", "timed_out", "startup_failure"] {
            let (rig, run, hub) = rerun_after_its_checks_passed();
            jobs(&hub, ("success", 71), ("cancelled", 71));
            at_head(&hub, &[(71, "completed", Some(conclusion), 2)]);
            assert_eq!(
                go(&rig, &run),
                GateStep::SentBack { attempt: 2 },
                "{conclusion}"
            );
        }
    }

    #[test]
    fn a_rerun_that_failed_beside_a_skipped_or_unreported_check_keeps_no_pass() {
        for reported in [true, false] {
            let (rig, run, hub) = rerun_after_its_checks_passed();
            jobs(&hub, ("success", 71), ("skipped", 71));
            if !reported {
                unreported(&hub, 71);
            }
            at_head(&hub, &[(71, "completed", Some("failure"), 2)]);
            assert_eq!(go(&rig, &run), GateStep::ChecksPending, "{reported}");
            rig.clock.advance(31 * MINUTE);
            timed_out(&go(&rig, &run));
        }
    }

    #[test]
    fn a_rerun_that_failed_after_a_review_beside_a_cancelled_or_skipped_check_keeps_no_pass() {
        for check in ["cancelled", "skipped"] {
            let mut flow = reviewed_after_a_rerun();
            jobs(&flow.hub, ("success", 71), (check, 71));
            ended_at(&flow.hub, 2, "failure");
            flow.rig.worker.on_send(Ok(3));
            let step = review_done(&mut flow);
            if check == "cancelled" {
                assert_eq!(step, GateStep::SentBack { attempt: 2 });
            } else {
                assert_eq!(step, GateStep::ChecksPending);
                flow.rig.clock.advance(31 * MINUTE);
                timed_out(&flow.go());
            }
        }
    }

    #[test]
    fn a_rerun_that_ended_cancelled_after_a_review_keeps_the_pass_at_once() {
        for check in ["cancelled", "skipped", ""] {
            let mut flow = reviewed_after_a_rerun();
            jobs(&flow.hub, ("success", 71), (check, 71));
            if check.is_empty() {
                unreported(&flow.hub, 71);
            }
            ended_at(&flow.hub, 2, "cancelled");
            assert_eq!(
                review_done(&mut flow),
                GateStep::Passed { pr: 12 },
                "{check}"
            );
        }
    }

    #[test]
    fn a_check_not_reported_yet_belongs_to_the_run_it_was_read_as_passed_in() {
        for (recorded, kept) in [(71, true), (72, false)] {
            let (rig, run, hub) = gated_again_after_a_cancel("success");
            jobs(&hub, ("success", 71), ("success", recorded));
            assert_eq!(go(&rig, &run), GateStep::ChecksPending);
            assert_eq!(reruns(&hub), 1);
            at_head(
                &hub,
                &[(71, "in_progress", None, 2), (72, "in_progress", None, 1)],
            );
            unreported(&hub, 71);
            assert_eq!(go(&rig, &run), GateStep::ChecksPending, "{recorded}");
            rig.clock.advance(31 * MINUTE);
            let step = go(&rig, &run);
            if kept {
                assert_eq!(step, GateStep::Passed { pr: 12 });
            } else {
                timed_out(&step);
            }
        }
    }

    #[test]
    fn a_rerun_github_does_not_list_keeps_no_pass() {
        let (rig, run, hub) = rerun_after_its_checks_passed();
        jobs(&hub, ("success", 71), ("skipped", 71));
        at_head(&hub, &[(72, "completed", Some("cancelled"), 2)]);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        rig.clock.advance(31 * MINUTE);
        timed_out(&go(&rig, &run));
    }

    #[test]
    fn a_rerun_still_going_that_github_does_not_answer_for_keeps_no_pass() {
        let (rig, run, hub) = rerun_after_its_checks_passed();
        running(&hub);
        hub.drop_answer("actions/runs?head_sha", 9);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        rig.clock.advance(31 * MINUTE);
        timed_out(&go(&rig, &run));
    }

    #[test]
    fn a_rerun_that_fails_after_a_pass_was_read_is_sent_back() {
        let (rig, run, hub) = rerun_after_its_checks_passed();
        jobs(&hub, ("success", 71), ("failure", 71));
        at_head(&hub, &[(71, "completed", Some("failure"), 2)]);
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 2 });
    }

    #[test]
    fn a_rerun_still_going_at_the_limit_with_no_pass_read_before_it_is_stuck() {
        let (rig, run, hub) = gated_again_after_a_cancel("cancelled");
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        assert_eq!(reruns(&hub), 1);
        running(&hub);
        rig.clock.advance(31 * MINUTE);
        assert_stuck(
            &rig,
            &run,
            &go(&rig, &run),
            "checks-timed-out",
            "the required checks did not finish within 30 minutes",
        );
    }

    #[test]
    fn a_rerun_still_going_after_a_review_keeps_the_pass_and_a_check_with_no_rerun_is_stuck() {
        for rerun in [true, false] {
            let mut flow = Flow::ci();
            flow.started();
            if rerun {
                flow.rig.step(&flow.run, "ci-rerunning 1 71 1");
            }
            running(&flow.hub);
            let url = format!("https://github.com/{REPO}/actions/runs/71/job/71");
            flow.hub.set_run_pages(
                HEAD,
                &[
                    ("lint", "completed", Some("success"), &url),
                    ("test", "in_progress", None, &url),
                ],
            );
            assert_eq!(
                flow.finishes(ReviewState::Done, Some(result(0, "done", 1, (0, 0)))),
                GateStep::ChecksPending
            );
            flow.rig.clock.advance(31 * MINUTE);
            let step = flow.go();
            if rerun {
                assert_eq!(step, GateStep::Passed { pr: 12 });
            } else {
                assert!(matches!(step, GateStep::Stuck { .. }), "{step:?}");
            }
        }
    }

    #[test]
    fn a_stop_between_the_cancel_and_its_record_still_reruns_for_a_ruled_attempt() {
        let mut flow = Flow::ci();
        running(&flow.hub);
        checks(&flow.hub, HEAD, "completed", Some("success"));
        ended_at(&flow.hub, 1, "success");
        flow.started();
        let step = flow.finishes(ReviewState::Done, Some(result(10, "open", 1, (1, 0))));
        assert_eq!(step, GateStep::SentBack { attempt: 1 });
        flow.rig.step(&flow.run, "ci-cancel-unsure 1");
        ended_at(&flow.hub, 1, "cancelled");
        ruled_wrong(&mut flow);
        assert_eq!(flow.go(), GateStep::Running);
        assert!(has_step(&flow.rig, &flow.run, "ci-waiting 2 "));
        flow.rig.worker.on_create(Ok(gate_ws(3)));
        flow.go();
        assert_eq!(reruns(&flow.hub), 1);
    }

    #[test]
    fn a_ruled_attempt_whose_checks_time_out_cancels_the_runs_still_going() {
        let flow = ruled_and_waiting();
        running(&flow.hub);
        flow.go();
        let before = actions(&flow.hub).len();
        flow.rig.clock.advance(31 * MINUTE);
        let step = flow.go();
        assert!(matches!(step, GateStep::Stuck { .. }), "{step:?}");
        assert_eq!(actions(&flow.hub)[before..], stopped_at_head());
        assert_eq!(passes(&flow), 1);
    }

    #[test]
    fn a_resume_that_takes_findings_after_a_pass_and_goes_stuck_cancels_once() {
        let mut flow = Flow::ci();
        flow.rig.config.limits.interruption_resumes = 0;
        running(&flow.hub);
        checks(&flow.hub, HEAD, "completed", Some("success"));
        flow.started();
        view_at(
            &mut flow.rig,
            &flow.run,
            SessionState::Finished,
            Some((1, SessionState::Finished)),
            None,
            1,
        );
        flow.rig.worker.on_review_state(Ok(ReviewState::Done));
        flow.rig
            .worker
            .on_factory_file(Ok(crate::factory::worker::FileRead {
                head: HEAD.into(),
                text: Some(result(10, "open", 1, (1, 0))),
                ..Default::default()
            }));
        assert_eq!(passes(&flow), 1);
        let step = flow.go();
        assert!(matches!(step, GateStep::Stuck { .. }), "{step:?}");
        assert_eq!(actions(&flow.hub), stopped_at_head());
    }

    fn refusing(rig: &Rig, text: &str) -> rusqlite::Connection {
        let db = rusqlite::Connection::open(rig._dir.path().join("foundry.db")).unwrap();
        db.execute_batch(&format!(
            "CREATE TRIGGER refuse_event BEFORE INSERT ON factory_records \
             WHEN NEW.kind = 'run_event' AND NEW.record LIKE '%{text}%' \
             BEGIN SELECT RAISE(ABORT, 'the write failed'); END;"
        ))
        .unwrap();
        db
    }

    #[test]
    fn a_check_that_failed_in_a_rerun_is_never_kept_as_a_pass_when_github_does_not_answer() {
        let (rig, run, hub) = rerun_after_its_checks_passed();
        jobs(&hub, ("success", 71), ("failure", 71));
        hub.drop_answer("actions/runs?head_sha", 9);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        rig.clock.advance(31 * MINUTE);
        let step = go(&rig, &run);
        assert!(matches!(step, GateStep::Stuck { .. }), "{step:?}");
        assert!(!has_step(&rig, &run, &format!("gate-passed {HEAD} ")));
    }

    #[test]
    fn a_check_that_failed_in_a_rerun_after_a_review_is_never_kept_as_a_pass() {
        let mut flow = ruled_before_its_commit_passed();
        assert_eq!(reruns(&flow.hub), 1);
        jobs(&flow.hub, ("success", 71), ("success", 71));
        ended_at(&flow.hub, 2, "success");
        assert_eq!(flow.go(), GateStep::Running);
        assert_eq!(flow.go(), GateStep::Running);
        jobs(&flow.hub, ("success", 71), ("failure", 71));
        flow.hub.drop_answer("actions/runs?head_sha", 9);
        let step = flow.finishes(ReviewState::Done, Some(result(0, "done", 2, (0, 0))));
        assert!(
            has_step(&flow.rig, &flow.run, "checks-rereading 2 "),
            "{:#?}",
            flow.rig.steps(&flow.run)
        );
        assert_eq!(step, GateStep::ChecksPending);
        flow.rig.clock.advance(31 * MINUTE);
        let step = flow.go();
        assert!(matches!(step, GateStep::Stuck { .. }), "{step:?}");
    }

    #[test]
    fn a_rerun_that_ended_cancelled_keeps_the_pass_read_before_it_at_once() {
        for (lint, test) in [
            ("success", "cancelled"),
            ("cancelled", "skipped"),
            ("success", "skipped"),
        ] {
            let (rig, run, hub) = rerun_after_its_checks_passed();
            jobs(&hub, (lint, 71), (test, 71));
            at_head(&hub, &[(71, "completed", Some("cancelled"), 2)]);
            assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 }, "{lint} {test}");
            assert_eq!(reruns(&hub), 1);
            assert!(!has_step(&rig, &run, "gate-failing 2"));
        }
    }

    #[test]
    fn a_failure_beside_a_rerun_that_ended_cancelled_is_sent_back() {
        for (lint, test) in [
            (("failure", 72), "cancelled"),
            (("skipped", 72), "cancelled"),
        ] {
            let (rig, run, hub) = rerun_after_its_checks_passed();
            jobs(&hub, lint, (test, 71));
            at_head(
                &hub,
                &[
                    (71, "completed", Some("cancelled"), 2),
                    (72, "completed", Some("failure"), 1),
                ],
            );
            assert_eq!(
                go(&rig, &run),
                GateStep::SentBack { attempt: 2 },
                "{lint:?}"
            );
        }
    }

    #[test]
    fn a_check_still_going_beside_a_rerun_that_ended_cancelled_is_waited_for() {
        let (rig, run, hub) = rerun_after_its_checks_passed();
        jobs(&hub, ("success", 71), ("cancelled", 71));
        let url = format!("https://github.com/{REPO}/actions/runs/71/job/71");
        hub.set_run_pages(
            HEAD,
            &[
                ("lint", "in_progress", None, &url),
                ("test", "completed", Some("cancelled"), &url),
            ],
        );
        at_head(&hub, &[(71, "completed", Some("cancelled"), 2)]);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        rig.clock.advance(31 * MINUTE);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
    }

    #[test]
    fn a_check_not_reported_by_a_rerun_that_ended_cancelled_keeps_the_pass_at_once() {
        let (rig, run, hub) = rerun_after_its_checks_passed();
        unreported(&hub, 71);
        at_head(&hub, &[(71, "completed", Some("cancelled"), 2)]);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
    }

    #[test]
    fn a_rerun_first_answered_at_the_limit_keeps_the_pass_read_before_it() {
        let (rig, run, hub) = gated_again_after_a_cancel("success");
        jobs(&hub, ("success", 71), ("success", 71));
        hub.drop_answer("actions/runs?head_sha", 1);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        assert_eq!(reruns(&hub), 0);
        jobs(&hub, ("success", 71), ("cancelled", 71));
        rig.clock.advance(31 * MINUTE);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(reruns(&hub), 1);
    }

    #[test]
    fn a_cancelled_check_of_a_run_this_attempt_never_reran_keeps_no_pass() {
        let (rig, run, hub) = rerun_after_its_checks_passed();
        jobs(&hub, ("success", 71), ("cancelled", 72));
        at_head(
            &hub,
            &[
                (71, "completed", Some("success"), 2),
                (72, "in_progress", None, 2),
            ],
        );
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        rig.clock.advance(31 * MINUTE);
        let step = go(&rig, &run);
        assert!(matches!(step, GateStep::Stuck { .. }), "{step:?}");
    }

    #[test]
    fn a_wait_taken_up_by_a_new_coordinator_starts_again_once() {
        let (mut rig, run, hub) = rerun_after_its_checks_passed();
        running(&hub);
        rig.guard = Box::new(AlwaysHeld(2));
        let before = step_count(&rig, &run, "checks-waiting ");
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        assert_eq!(step_count(&rig, &run, "checks-waiting "), before + 1);
    }

    #[test]
    fn a_stop_between_a_kept_pass_and_its_read_still_keeps_the_pass() {
        for still_going in [false, true] {
            let (rig, run, hub) = rerun_after_its_checks_passed();
            jobs(&hub, ("success", 71), ("cancelled", 71));
            at_head(&hub, &[(71, "completed", Some("cancelled"), 2)]);
            let db = refusing(&rig, "checks_read");
            assert!(try_go(&rig, &run).is_err());
            assert!(has_step(&rig, &run, &format!("gate-passed {HEAD} ")));
            db.execute_batch("DROP TRIGGER refuse_event").unwrap();
            if still_going {
                checks(&hub, HEAD, "in_progress", None);
            }
            assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 }, "{still_going}");
        }
    }

    #[test]
    fn a_failure_after_a_stop_between_a_kept_pass_and_its_read_is_sent_back() {
        let (rig, run, hub) = rerun_after_its_checks_passed();
        jobs(&hub, ("success", 71), ("cancelled", 71));
        at_head(&hub, &[(71, "completed", Some("cancelled"), 2)]);
        let db = refusing(&rig, "checks_read");
        assert!(try_go(&rig, &run).is_err());
        db.execute_batch("DROP TRIGGER refuse_event").unwrap();
        jobs(&hub, ("success", 71), ("failure", 71));
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 2 });
    }

    #[test]
    fn a_pass_kept_before_a_stop_is_asked_about_again_when_github_does_not_answer() {
        let (rig, run, hub) = rerun_after_its_checks_passed();
        jobs(&hub, ("success", 71), ("cancelled", 71));
        at_head(&hub, &[(71, "completed", Some("cancelled"), 2)]);
        let db = refusing(&rig, "checks_read");
        assert!(try_go(&rig, &run).is_err());
        db.execute_batch("DROP TRIGGER refuse_event").unwrap();
        hub.drop_answer("actions/runs?head_sha", 1);
        assert!(try_go(&rig, &run).is_err());
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
    }

    #[test]
    fn a_run_list_from_before_the_rerun_is_waited_on() {
        let (rig, run, hub) = rerun_after_its_checks_passed();
        jobs(&hub, ("success", 71), ("cancelled", 71));
        at_head(&hub, &[(71, "completed", Some("cancelled"), 1)]);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        at_head(&hub, &[(71, "completed", Some("failure"), 2)]);
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 2 });
    }

    #[test]
    fn a_cancel_that_cannot_be_recorded_first_is_not_made() {
        let (rig, run, hub) = waiting();
        checks(&hub, HEAD, "completed", Some("failure"));
        let _db = refusing(&rig, "ci-cancel-unsure");
        let logged = crate::test_log::Logged::default();
        {
            let _capture = logged.capture();
            assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        }
        assert_eq!(actions(&hub), Vec::<String>::new());
        let text = logged.text();
        assert!(
            text.contains("factory: the cancel of the workflow runs could not be recorded: "),
            "{text}"
        );
    }

    #[test]
    fn a_ruled_attempt_reruns_a_run_whose_cancel_could_not_be_recorded() {
        let mut flow = Flow::ci();
        running(&flow.hub);
        checks(&flow.hub, HEAD, "completed", Some("success"));
        flow.started();
        let db = refusing(&flow.rig, "ci-cancelled");
        let step = flow.finishes(ReviewState::Done, Some(result(10, "open", 1, (1, 0))));
        assert_eq!(step, GateStep::SentBack { attempt: 1 });
        db.execute_batch("DROP TRIGGER refuse_event").unwrap();
        assert_eq!(actions(&flow.hub), cancelled_at_head());
        assert!(!has_step(&flow.rig, &flow.run, "ci-cancelled "));
        assert!(!has_step(&flow.rig, &flow.run, "ci-cancel-settled 1"));
        ruled_wrong(&mut flow);
        assert_eq!(flow.go(), GateStep::Running);
        assert!(has_step(&flow.rig, &flow.run, "ci-waiting 2 "));
        flow.rig.worker.on_create(Ok(gate_ws(3)));
        flow.go();
        assert_eq!(reruns(&flow.hub), 1);
    }
}
