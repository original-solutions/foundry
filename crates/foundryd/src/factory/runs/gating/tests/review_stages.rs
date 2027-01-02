use super::*;

mod review_a_round_has_its_own_budget {
    use super::*;

    #[test]
    fn a_second_rounds_first_gate_is_not_stuck_with_no_retries() {
        let (mut rig, run, hub) = built();
        rig.config.limits.gate_retries = 0;
        second_round(&mut rig, &run, &hub);
        rig.worker.on_create(Ok(gate_ws(2)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(has_step(&rig, &run, &format!("gate-requested 2 2 {HEAD}")));
    }

    #[test]
    fn a_second_round_that_fails_once_and_moves_once_within_gate_retries_still_passes() {
        let (mut rig, run, hub) = built();
        rig.config.limits.gate_retries = 2;
        second_round(&mut rig, &run, &hub);
        place(&mut rig, &run, 2, 2);
        assert_eq!(
            ends(&mut rig, &run, 2, 2, 101, FAIL_TAIL),
            GateStep::SentBack { attempt: 2 }
        );
        reported_again(&mut rig, &run, &hub, 3);
        place(&mut rig, &run, 3, 3);
        hub.set_head(MOVED);
        assert_eq!(ends(&mut rig, &run, 3, 3, 0, PASS_TAIL), GateStep::NotReady);
        rig.worker.on_create(Ok(gate_ws(4)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        show(&mut rig, &run, SessionState::Idle, 3, &[running(4)]);
        assert_eq!(
            ends(&mut rig, &run, 3, 4, 0, PASS_TAIL),
            GateStep::Passed { pr: 12 }
        );
    }

    #[test]
    fn a_second_round_that_moves_twice_with_one_retry_ends_stuck() {
        let (mut rig, run, hub) = built();
        rig.config.limits.gate_retries = 1;
        second_round(&mut rig, &run, &hub);
        place(&mut rig, &run, 2, 2);
        hub.set_head(MOVED);
        assert_eq!(ends(&mut rig, &run, 2, 2, 0, PASS_TAIL), GateStep::NotReady);
        rig.worker.on_create(Ok(gate_ws(3)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        hub.set_head(HEAD);
        show(&mut rig, &run, SessionState::Idle, 2, &[running(3)]);
        let step = ends(&mut rig, &run, 2, 3, 0, PASS_TAIL);
        assert_stuck_in(
            &rig,
            &run,
            &step,
            "head-kept-moving",
            HEAD_KEPT_MOVING,
            true,
        );
    }

    #[test]
    fn a_second_rounds_gate_is_named_above_every_earlier_one_and_adopts_nothing() {
        let (mut rig, run, hub) = built();
        second_round(&mut rig, &run, &hub);
        show(&mut rig, &run, SessionState::Idle, 2, &[exited(1, 0)]);
        rig.worker.on_create(Ok(gate_ws(2)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        let Call::Create { request, .. } = calls(&rig).pop().unwrap() else {
            panic!("expected a create");
        };
        assert_eq!(request.name, "fac/8-1-g2");
        assert_eq!(step_count(&rig, &run, "gate-passed "), 1);
        assert_eq!(
            calls(&rig)
                .iter()
                .filter(|call| matches!(call, Call::Tail { .. }))
                .count(),
            1,
            "only round one's own gate was read"
        );
    }
}

mod review_nothing_is_marked_ready_on_a_head_that_was_not_gated {
    use super::*;

    #[test]
    fn a_pass_cut_short_after_it_was_recorded_whose_head_then_moves_marks_nothing_ready() {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        rig.sim.fail("pr ready", 1);
        assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
        assert!(has_step(&rig, &run, "gate-passed "));
        hub.set_head(MOVED);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert!(hub.lock().pulls[&12].draft);
        assert_eq!(rig.sim.labels(), ["factory:building"]);
        assert!(has_step(&rig, &run, "gate-head-moved "));
        rig.worker.on_create(Ok(gate_ws(2)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(has_step(&rig, &run, &format!("gate-requested 2 2 {MOVED}")));
    }

    #[test]
    fn the_same_with_required_checks_that_were_already_read_as_passed() {
        let (mut rig, run, hub) = built();
        rig.config.required_checks = vec!["ci".into()];
        hub.set_checks(HEAD, &[("ci", "completed", Some("success"))]);
        place(&mut rig, &run, 1, 1);
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        rig.sim.fail("pr ready", 1);
        assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
        assert_eq!(event_count(&rig, &run, "checks_read"), 1);
        hub.set_head(MOVED);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert!(hub.lock().pulls[&12].draft);
        assert_eq!(rig.sim.labels(), ["factory:building"]);
    }

    #[test]
    fn a_pr_that_a_crashed_gate_already_marked_ready_is_still_the_runs_pr() {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        rig.sim.lose("pr ready", 1);
        assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
        assert!(!hub.lock().pulls[&12].draft);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(rig.sim.labels(), ["factory:pr-open"]);
    }
}

mod review_every_gate_workspace_is_archived {
    use super::*;

    #[test]
    fn a_create_that_failed_after_the_worker_made_the_workspace_has_it_archived() {
        let (mut rig, run, _hub) = built();
        rig.worker
            .on_create(Err(WorkerError::Unreachable("the call timed out".into())));
        assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 1 });
        show(&mut rig, &run, SessionState::Idle, 1, &[running(1)]);
        assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 0 });
        assert_eq!(archived(&rig), vec![gate_ws(1)]);
        assert!(!gate_running(&rig.events(&run)));
    }

    #[test]
    fn reaching_pr_open_archives_a_gate_that_could_not_run_too() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        show(
            &mut rig,
            &run,
            SessionState::Idle,
            1,
            &[G {
                k: 1,
                state: TerminalState::Exited,
                code: None,
            }],
        );
        assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 1 });
        assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 0 });
        show(&mut rig, &run, SessionState::Idle, 1, &[]);
        place(&mut rig, &run, 1, 2);
        assert_eq!(
            ends(&mut rig, &run, 1, 2, 0, PASS_TAIL),
            GateStep::Passed { pr: 12 }
        );
        let mut gone = archived(&rig);
        gone.sort();
        let mut all = vec![workspace(), gate_ws(1), gate_ws(2)];
        all.sort();
        assert_eq!(gone, all);
        let order = calls(&rig);
        let first = order
            .iter()
            .position(|c| *c == archive_of(gate_ws(1)))
            .unwrap();
        let second_create = order
            .iter()
            .rposition(|c| matches!(c, Call::Create { .. }))
            .unwrap();
        assert!(first < second_create, "g1 is archived before g2 is placed");
    }

    #[test]
    fn a_gate_in_flight_is_archived_when_the_run_goes_stuck() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        rig.write(&run, Event::StopRequested { by: "tom".into() });
        let step = go(&rig, &run);
        assert!(matches!(step, GateStep::Stuck { .. }));
        assert!(archived(&rig).contains(&gate_ws(1)));
        assert!(!gate_running(&rig.events(&run)));
    }

    #[test]
    fn a_gate_in_flight_is_archived_when_the_issue_is_closed() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        rig.sim.set_closed(true);
        assert_eq!(go(&rig, &run), GateStep::Abandoned);
        assert!(archived(&rig).contains(&gate_ws(1)));
        assert!(!gate_running(&rig.events(&run)));
    }

    #[test]
    fn a_gate_in_flight_is_archived_when_the_runs_own_merge_ends_it() {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        rig.sim.set_closed(true);
        hub.set_state("MERGED");
        assert_eq!(go(&rig, &run), GateStep::Ended);
        assert!(archived(&rig).contains(&gate_ws(1)));
        assert!(!gate_running(&rig.events(&run)));
    }

    #[test]
    fn a_created_gate_that_vanished_from_the_fleet_does_not_hold_its_slot_forever() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        show(&mut rig, &run, SessionState::Idle, 1, &[]);
        for pass in 1..=5 {
            assert_eq!(go(&rig, &run), GateStep::Running, "pass {pass}");
        }
        assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 1 });
        assert!(!gate_running(&rig.events(&run)));
        assert_eq!(sends(&rig), vec![]);
        assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 0 });
        assert_eq!(archived(&rig), vec![gate_ws(1)]);
    }

    #[test]
    fn an_archive_that_failed_otherwise_is_asked_again_with_the_verdict_kept() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 101)]);
        rig.worker.on_tail(Ok(FAIL_TAIL.into()));
        rig.worker
            .on_archive(Err(WorkerError::Failed("the worktree is busy".into())));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Worker(_))));
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(archived(&rig), vec![gate_ws(1), gate_ws(1)]);
        assert_eq!(
            calls(&rig)
                .iter()
                .filter(|call| matches!(call, Call::Tail { .. }))
                .count(),
            1
        );
    }
}

mod review_the_verdict_does_not_share_a_step_with_the_tail {
    use super::*;

    fn tail_events(rig: &Rig, run: &RunId) -> Vec<String> {
        rig.events(run)
            .into_iter()
            .filter(|event| {
                event.event == "gate_cleanup_failed" && event.data["dir"] == "fac/8-1-g1"
            })
            .map(|event| event.data["error"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn a_tail_of_more_than_64_kb_still_settles_the_gate_once() {
        let (mut rig, run, _hub) = built();
        let tail = format!(
            "$ cargo test\n{}setup failed: cargo test exited 101\n",
            "x\n".repeat(100_000)
        );
        assert_eq!(
            gated(&mut rig, &run, 101, &tail),
            GateStep::SentBack { attempt: 1 }
        );
        assert_eq!(step_count(&rig, &run, "gate-ended 1 101"), 1);
        let kept = tail_events(&rig, &run);
        assert_eq!(kept.len(), 1);
        assert!(kept[0].len() <= 64 * 1024, "{}", kept[0].len());
        show(&mut rig, &run, SessionState::Idle, 1, &[]);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert_eq!(tail_events(&rig, &run).len(), 1);
        assert_eq!(
            calls(&rig)
                .iter()
                .filter(|call| matches!(call, Call::Tail { .. }))
                .count(),
            1
        );
    }

    #[test]
    fn a_tail_that_the_hiding_makes_longer_still_settles_the_gate_once() {
        let mut rig = Rig::new();
        let (dir, store) = crate::factory::ledger::testing::open_store();
        rig.ledger = crate::factory::ledger::Ledger::new(
            store,
            MachineId(uuid::Uuid::from_u128(0x1)),
            1,
            Arc::new(|text: &str| text.replace('#', "HIDDEN-SECRET-")),
        )
        .with_wall(crate::factory::ledger::testing::ticking(
            crate::factory::ledger::testing::T0,
            1000,
        ));
        rig._dir = dir;
        let (mut rig, run, _hub) = built_on(rig);
        let tail = format!(
            "$ cargo test\n{}\nsetup failed: cargo test exited 101\n",
            "#".repeat(30_000)
        );
        assert_eq!(
            gated(&mut rig, &run, 101, &tail),
            GateStep::SentBack { attempt: 1 }
        );
        assert_eq!(step_count(&rig, &run, "gate-ended 1 101"), 1);
        assert_eq!(tail_events(&rig, &run).len(), 1);
        assert_eq!(
            calls(&rig)
                .iter()
                .filter(|call| matches!(call, Call::Tail { .. }))
                .count(),
            1
        );
    }

    #[test]
    fn a_multibyte_tail_is_cut_on_a_character_boundary() {
        let (mut rig, run, _hub) = built();
        let tail = format!(
            "$ cargo test\n{}\nsetup failed: cargo test exited 101\n",
            "é".repeat(70_000)
        );
        assert_eq!(
            gated(&mut rig, &run, 101, &tail),
            GateStep::SentBack { attempt: 1 }
        );
        let kept = tail_events(&rig, &run);
        assert_eq!(kept.len(), 1);
        assert!(kept[0].len() <= 64 * 1024);
        assert!(kept[0].starts_with('é') || kept[0].starts_with("\nsetup"));
    }
}

mod review_the_checks_wait_counts_on_the_sleep_counting_clock {
    use super::*;
    use crate::clock::FakeClock;

    const BUSY: &[(&str, &str, Option<&str>)] = &[("ci", "in_progress", None)];

    fn waiting(rig: &Rig, run: &RunId) -> Vec<String> {
        rig.steps(run)
            .into_iter()
            .filter(|step| step.starts_with("checks-waiting "))
            .collect()
    }

    fn pending(rig: &mut Rig, run: &RunId, hub: &Hub) {
        rig.config.required_checks = vec!["ci".into()];
        hub.set_checks(HEAD, BUSY);
        assert_eq!(gated(rig, run, 0, PASS_TAIL), GateStep::ChecksPending);
    }

    fn after(rig: &Rig, run: &RunId, minutes: u64) -> GateStep {
        rig.clock.advance(Duration::from_secs(minutes * 60));
        go(rig, run)
    }

    #[test]
    fn the_wait_is_recorded_with_the_generation_and_the_clock_and_counted_from_it() {
        let (mut rig, run, hub) = built();
        pending(&mut rig, &run, &hub);
        assert_eq!(waiting(&rig, &run), ["checks-waiting 1 0"]);
        let cause = rig
            .events(&run)
            .into_iter()
            .find(|event| {
                event.event == "step_changed" && event.data["step"] == "checks-waiting 1 0"
            })
            .and_then(|event| event.cause)
            .expect("the checks-waiting step's cause");
        assert_eq!(cause["reason"], "checks-waiting");
        assert_eq!(cause["attempt"], 1);
        assert_eq!(after(&rig, &run, 29), GateStep::ChecksPending);
        assert_eq!(waiting(&rig, &run).len(), 1, "one start, not one per pass");
        let step = after(&rig, &run, 2);
        assert_stuck(
            &rig,
            &run,
            &step,
            "checks-timed-out",
            "the required checks did not finish within 30 minutes",
        );
    }

    #[test]
    fn a_takeover_restarts_the_wait_and_never_ends_it_early() {
        let (mut rig, run, hub) = built();
        pending(&mut rig, &run, &hub);
        assert_eq!(after(&rig, &run, 20), GateStep::ChecksPending);
        rig.guard = Box::new(AlwaysHeld(2));
        assert_eq!(after(&rig, &run, 20), GateStep::ChecksPending);
        assert_eq!(waiting(&rig, &run).len(), 2);
        assert!(waiting(&rig, &run)[1].starts_with("checks-waiting 2 "));
        assert_eq!(after(&rig, &run, 29), GateStep::ChecksPending);
        assert!(matches!(after(&rig, &run, 2), GateStep::Stuck { .. }));
    }

    #[test]
    fn a_clock_reading_below_the_recorded_one_restarts_the_wait() {
        let (mut rig, run, hub) = built();
        rig.clock.advance(Duration::from_secs(10 * 60));
        pending(&mut rig, &run, &hub);
        assert_eq!(waiting(&rig, &run), ["checks-waiting 1 600000"]);
        rig.clock = FakeClock::new();
        assert_eq!(after(&rig, &run, 5), GateStep::ChecksPending);
        assert_eq!(waiting(&rig, &run)[1], "checks-waiting 1 300000");
        assert_eq!(after(&rig, &run, 29), GateStep::ChecksPending);
        assert!(matches!(after(&rig, &run, 2), GateStep::Stuck { .. }));
    }

    #[test]
    fn the_wall_clock_is_not_read_for_the_wait() {
        let (mut rig, run, hub) = built();
        pending(&mut rig, &run, &hub);
        assert_eq!(after(&rig, &run, 1), GateStep::ChecksPending);
        assert!(!rig.finished(&run));
    }
}

mod review_putting_the_pr_back_to_draft {
    use super::*;

    struct Draft {
        hub: Arc<Hub>,
        error: fn() -> TrackerError,
        effect: fn(&Hub),
        read_fails: bool,
        failed: std::sync::atomic::AtomicBool,
    }

    impl crate::factory::github::Gh for Draft {
        fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
            use std::sync::atomic::Ordering;
            if args.iter().any(|arg| arg == "--undo") {
                (self.effect)(&self.hub);
                self.failed.store(true, Ordering::SeqCst);
                return Err((self.error)());
            }
            if self.read_fails
                && self.failed.load(Ordering::SeqCst)
                && args.first().map(String::as_str) == Some("pr")
                && args.get(1).map(String::as_str) == Some("view")
            {
                return Err(TrackerError::Other {
                    kind: OtherKind::NoAnswer,
                    message: "`gh pr view` exited with status 1: HTTP 502: Bad Gateway".into(),
                });
            }
            self.hub.gh(args)
        }
    }

    fn failed_with(message: &'static str) -> fn() -> TrackerError {
        match message {
            "boom" => || TrackerError::Other {
                kind: OtherKind::Failed,
                message: "`gh pr ready 12` exited with status 1: boom".into(),
            },
            "502" => || TrackerError::Other {
                kind: OtherKind::NoAnswer,
                message: "`gh pr ready 12` exited with status 1: HTTP 502: Bad Gateway".into(),
            },
            "connecting" => || TrackerError::Other {
                kind: OtherKind::NoAnswer,
                message:
                    "`gh pr ready 12` exited with status 1: error connecting to api.github.com"
                        .into(),
            },
            "signal" => || TrackerError::Other {
                kind: OtherKind::NoAnswer,
                message: "`gh pr ready 12` exited with status -1: killed".into(),
            },
            "404" => || TrackerError::NotFound {
                command: "gh pr ready".into(),
                status: 1,
                stderr: "HTTP 404: Not Found".into(),
            },
            _ => || TrackerError::Timeout {
                command: "gh pr ready".into(),
                seconds: 30,
            },
        }
    }

    fn drafting(
        error: fn() -> TrackerError,
        effect: fn(&Hub),
        read_fails: bool,
    ) -> (Rig, RunId, Arc<Hub>) {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        hub.set_draft(false);
        rig.tracker = Hiding::new(
            Arc::new(Draft {
                hub: hub.clone(),
                error,
                effect,
                read_fails,
                failed: std::sync::atomic::AtomicBool::new(false),
            }),
            Arc::new(|text: &str| text.to_string()),
        );
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 101)]);
        rig.worker.on_tail(Ok(FAIL_TAIL.into()));
        (rig, run, hub)
    }

    fn nothing(_: &Hub) {}

    #[test]
    fn a_failure_with_the_pull_request_still_not_a_draft_is_stuck() {
        for name in ["boom", "404"] {
            let (rig, run, _hub) = drafting(failed_with(name), nothing, false);
            let step = go(&rig, &run);
            assert_stuck(
                &rig,
                &run,
                &step,
                "pr-not-bound",
                "the session reported PR #12 but it is not a draft",
            );
        }
    }

    #[test]
    fn a_failure_that_got_no_answer_from_github_is_an_error_not_stuck() {
        for name in ["502", "connecting", "signal", "timeout"] {
            let (rig, run, _hub) = drafting(failed_with(name), nothing, false);
            assert!(
                matches!(try_go(&rig, &run), Err(RunError::Tracker(_))),
                "{name}"
            );
            assert!(!rig.finished(&run), "{name}");
            assert_eq!(rig.sim.labels(), ["factory:building"], "{name}");
            assert_eq!(sends(&rig), vec![], "{name}");
        }
    }

    #[test]
    fn a_failure_whose_second_look_fails_is_an_error_not_stuck() {
        let (rig, run, _hub) = drafting(failed_with("boom"), nothing, true);
        assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
        assert!(!rig.finished(&run));
    }

    #[test]
    fn a_failure_after_which_the_pull_request_reads_as_a_draft_goes_on() {
        fn drafts(hub: &Hub) {
            hub.set_draft(true);
        }
        let (rig, run, _hub) = drafting(failed_with("502"), drafts, false);
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(event_count(&rig, &run, "pr_set_draft"), 1);
    }

    #[test]
    fn a_pull_request_merged_before_the_call_ends_the_run() {
        fn merges(hub: &Hub) {
            hub.set_state("MERGED");
        }
        let (rig, run, _hub) = drafting(failed_with("boom"), merges, false);
        assert_eq!(go(&rig, &run), GateStep::Ended);
        assert!(rig.finished(&run));
        assert_eq!(sends(&rig), vec![]);
    }
}

mod review2_nothing_is_finished_on_a_head_that_was_not_gated {
    use super::*;

    fn recorded_and_cut(required: bool, by_someone_else: bool) -> (Rig, RunId, Arc<Hub>) {
        let (mut rig, run, hub) = built();
        if required {
            rig.config.required_checks = vec!["ci".into()];
            hub.set_checks(HEAD, &[("ci", "completed", Some("success"))]);
        }
        place(&mut rig, &run, 1, 1);
        if by_someone_else {
            hub.set_draft(false);
        } else {
            rig.sim.lose("pr ready", 1);
        }
        rig.sim.fail("--add-label factory:pr-open", 1);
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
        assert!(has_step(&rig, &run, "gate-passed "));
        assert!(!hub.lock().pulls[&12].draft);
        (rig, run, hub)
    }

    fn moved_and_gated_again(rig: &mut Rig, run: &RunId, hub: &Hub) {
        hub.set_head(MOVED);
        assert_eq!(go(rig, run), GateStep::NotReady);
        assert!(has_step(rig, run, "gate-head-moved "));
        assert_eq!(rig.sim.labels(), ["factory:building"]);
        assert!(hub.lock().pulls[&12].draft, "put back to draft");
        rig.worker.on_create(Ok(gate_ws(2)));
        assert_eq!(go(rig, run), GateStep::Running);
        assert!(has_step(rig, run, &format!("gate-requested 2 2 {MOVED}")));
    }

    #[test]
    fn a_pass_the_pr_was_marked_ready_for_by_the_pass_is_gated_again_when_the_head_moved() {
        let (mut rig, run, hub) = recorded_and_cut(false, false);
        moved_and_gated_again(&mut rig, &run, &hub);
    }

    #[test]
    fn a_pass_a_person_marked_ready_is_gated_again_when_the_head_moved() {
        let (mut rig, run, hub) = recorded_and_cut(false, true);
        moved_and_gated_again(&mut rig, &run, &hub);
    }

    #[test]
    fn the_same_with_required_checks_already_read_as_passed_by_the_pass() {
        let (mut rig, run, hub) = recorded_and_cut(true, false);
        moved_and_gated_again(&mut rig, &run, &hub);
    }

    #[test]
    fn the_same_with_required_checks_already_read_as_passed_by_a_person() {
        let (mut rig, run, hub) = recorded_and_cut(true, true);
        moved_and_gated_again(&mut rig, &run, &hub);
    }

    #[test]
    fn a_moved_head_with_no_retry_left_is_stuck_with_the_pull_request_back_in_draft() {
        let (mut rig, run, hub) = recorded_and_cut(false, true);
        rig.config.limits.gate_retries = 0;
        hub.set_head(MOVED);
        let step = go(&rig, &run);
        assert_stuck(&rig, &run, &step, "head-kept-moving", HEAD_KEPT_MOVING);
        assert!(hub.lock().pulls[&12].draft);
    }
}

mod review2_the_build_session_is_ended_after_the_ready_mark {
    use super::*;

    #[test]
    fn a_ready_mark_that_is_refused_leaves_the_session_alive_for_a_moved_head_and_a_failure() {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        rig.sim.fail("pr ready", 1);
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
        assert!(hub.lock().pulls[&12].draft);
        assert!(!calls(&rig).contains(&end_of_build()), "not ended yet");
        hub.set_head(MOVED);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        place(&mut rig, &run, 1, 2);
        assert_eq!(
            ends(&mut rig, &run, 1, 2, 101, FAIL_TAIL),
            GateStep::SentBack { attempt: 2 }
        );
        assert_eq!(sends(&rig).len(), 1);
        assert!(!calls(&rig).contains(&end_of_build()));
    }

    #[test]
    fn a_failure_with_the_session_already_ended_is_stuck_and_not_sent() {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        rig.sim.fail("--add-label factory:pr-open", 1);
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
        assert!(calls(&rig).contains(&end_of_build()));
        hub.set_head(MOVED);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        place(&mut rig, &run, 1, 2);
        let step = ends(&mut rig, &run, 1, 2, 101, FAIL_TAIL);
        assert_stuck(&rig, &run, &step, "session-ended", SESSION_ENDED);
        assert_eq!(sends(&rig), vec![]);
    }
}

mod review2_an_archive_never_wedges_a_run_and_is_never_faked {
    use super::*;

    fn refuse_archives(rig: &Rig, times: usize) {
        for _ in 0..times {
            rig.worker
                .on_archive(Err(WorkerError::Failed("the worktree is busy".into())));
        }
    }

    #[test]
    fn a_stop_still_goes_stuck_while_the_gate_workspace_cannot_be_archived() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        rig.write(&run, Event::StopRequested { by: "tom".into() });
        refuse_archives(&rig, 10);
        let step = go(&rig, &run);
        assert!(matches!(step, GateStep::Stuck { .. }));
        assert!(rig.finished(&run));
        assert!(!has_step(&rig, &run, "gate-archived 1"));
    }

    #[test]
    fn a_closed_issue_still_abandons_while_the_gate_workspace_cannot_be_archived() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        rig.sim.set_closed(true);
        refuse_archives(&rig, 10);
        assert_eq!(go(&rig, &run), GateStep::Abandoned);
        assert!(rig.finished(&run));
        assert!(!has_step(&rig, &run, "gate-archived 1"));
    }

    #[test]
    fn an_archive_answered_as_not_a_live_workspace_counts_as_archived() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 101)]);
        rig.worker.on_tail(Ok(FAIL_TAIL.into()));
        rig.worker.on_archive(Err(WorkerError::Gone(format!(
            "workspace {} is not a live workspace of this machine",
            gate_ws(1).0
        ))));
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert!(has_step(&rig, &run, "gate-archived 1"));
    }

    #[test]
    fn a_recorded_gate_the_view_does_not_show_is_still_archived_by_call() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        show(&mut rig, &run, SessionState::Idle, 1, &[]);
        rig.write(&run, Event::StopRequested { by: "tom".into() });
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(archived(&rig), vec![gate_ws(1)]);
        assert!(has_step(&rig, &run, "gate-archived 1"));
    }

    #[test]
    fn three_refused_archives_leave_the_gate_recorded_and_the_run_carries_on() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        show(
            &mut rig,
            &run,
            SessionState::Idle,
            1,
            &[G {
                k: 1,
                state: TerminalState::Exited,
                code: None,
            }],
        );
        refuse_archives(&rig, 10);
        assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 1 });
        assert!(matches!(try_go(&rig, &run), Err(RunError::Worker(_))));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Worker(_))));
        assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 0 });
        assert!(!rig.finished(&run));
        assert_eq!(step_count(&rig, &run, "gate-left "), 1);
        assert!(has_step(
            &rig,
            &run,
            &format!("gate-left 1 {} ", gate_ws(1).0)
        ));
        assert!(!has_step(&rig, &run, "gate-archived 1"));
        assert!(
            rig.steps(&run)
                .iter()
                .filter(|step| step.starts_with("gate-left "))
                .all(|step| !step.contains("busy"))
        );
        show(&mut rig, &run, SessionState::Idle, 1, &[]);
        rig.worker.on_create(Ok(gate_ws(2)));
        assert_eq!(go(&rig, &run), GateStep::Running);
    }

    #[test]
    fn an_exit_path_whose_archive_is_refused_or_unreachable_records_the_gate_left_once() {
        for error in [
            WorkerError::Failed("the worktree is busy".into()),
            WorkerError::Unreachable("no route".into()),
        ] {
            let (mut rig, run, _hub) = built();
            place(&mut rig, &run, 1, 1);
            rig.write(&run, Event::StopRequested { by: "tom".into() });
            rig.worker.on_archive(Err(error));
            assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
            assert_eq!(step_count(&rig, &run, "gate-left "), 1);
            assert!(!has_step(&rig, &run, "gate-archived 1"));
            assert!(!gate_running(&rig.events(&run)));
        }
    }

    #[test]
    fn an_archive_refused_as_unreachable_by_a_machine_that_is_online_is_asked_again() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 101)]);
        rig.worker.on_tail(Ok(FAIL_TAIL.into()));
        rig.worker
            .on_archive(Err(WorkerError::Unreachable("no route".into())));
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert!(!has_step(&rig, &run, "gate-archived 1"));
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert!(has_step(&rig, &run, "gate-archived 1"));
        assert_eq!(archived(&rig), vec![gate_ws(1), gate_ws(1)]);
    }

    #[test]
    fn a_gate_of_a_machine_that_is_gone_is_left_to_the_sweep_and_blocks_nothing() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        show_gone(
            &mut rig,
            &run,
            1,
            &[running(1)],
            Duration::from_secs(6 * 60),
        );
        rig.write(&run, Event::StopRequested { by: "tom".into() });
        let step = go(&rig, &run);
        assert!(matches!(step, GateStep::Stuck { .. }));
        assert_eq!(archived(&rig), vec![]);
        assert_eq!(step_count(&rig, &run, "gate-left "), 1);
    }

    #[test]
    fn a_gate_is_never_found_or_archived_by_asking_for_it_to_be_made_again() {
        let (rig, run, _hub) = built();
        rig.worker.on_create(Err(WorkerError::Unreachable(
            "did not answer in time".into(),
        )));
        assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 1 });
        assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 0 });
        assert_eq!(creates(&rig), 1);
        rig.write(&run, Event::StopRequested { by: "tom".into() });
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(creates(&rig), 1);
        assert_eq!(archived(&rig), vec![]);
        assert_eq!(step_count(&rig, &run, "gate-left "), 1);
    }

    #[test]
    fn a_create_that_got_no_answer_whose_workspace_later_appears_by_name_is_archived() {
        let (mut rig, run, _hub) = built();
        rig.worker.on_create(Err(WorkerError::Unreachable(
            "did not answer in time".into(),
        )));
        assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 1 });
        show(&mut rig, &run, SessionState::Idle, 1, &[running(1)]);
        assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 0 });
        assert_eq!(archived(&rig), vec![gate_ws(1)]);
        assert_eq!(creates(&rig), 1);
    }

    #[test]
    fn a_create_the_worker_refused_that_never_appears_is_recorded_left_and_not_archived() {
        let (mut rig, run, _hub) = built();
        rig.worker
            .on_create(Err(WorkerError::Failed("no disk".into())));
        assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 1 });
        assert_eq!(step_count(&rig, &run, "gate-left 1 - "), 1);
        rig.worker.on_create(Ok(gate_ws(2)));
        assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 0 });
        assert_eq!(go(&rig, &run), GateStep::Running);
        show(&mut rig, &run, SessionState::Idle, 1, &[running(2)]);
        assert_eq!(
            ends(&mut rig, &run, 1, 2, 0, PASS_TAIL),
            GateStep::Passed { pr: 12 }
        );
        assert_eq!(step_count(&rig, &run, "gate-left 1 - "), 1);
        assert!(!has_step(&rig, &run, "gate-archived 1"));
        assert_eq!(creates(&rig), 2);
        assert!(!archived(&rig).contains(&gate_ws(1)));
    }

    #[test]
    fn a_refused_create_is_recorded_could_not_run_before_it_is_recorded_left() {
        for refusals in [1, 5] {
            let (rig, run, _hub) = built();
            for _ in 0..refusals {
                rig.worker
                    .on_create(Err(WorkerError::Failed("no disk".into())));
            }
            for _ in 0..30 {
                if matches!(go(&rig, &run), GateStep::Stuck { .. }) || creates(&rig) == refusals {
                    break;
                }
            }
            let steps = rig.steps(&run);
            let at = |prefix: &str| {
                steps
                    .iter()
                    .rposition(|step| step.starts_with(prefix))
                    .unwrap_or_else(|| panic!("no {prefix:?} in {steps:?}"))
            };
            let last = format!("gate-left {refusals} - {LEFT_CREATE_REFUSED}");
            assert!(at("gate-could-not-run ") < at(&last), "{steps:?}");
        }
    }

    #[test]
    fn a_person_marking_the_pr_ready_while_the_gate_ran_and_a_moved_head_gates_again() {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        hub.set_draft(false);
        hub.set_head(MOVED);
        assert_eq!(ends(&mut rig, &run, 1, 1, 0, PASS_TAIL), GateStep::NotReady);
        assert!(
            hub.lock().pulls[&12].draft,
            "put back to draft by the settle path"
        );
        assert_eq!(rig.sim.labels(), ["factory:building"]);
        assert!(!has_step(&rig, &run, "gate-passed "));
        rig.worker.on_create(Ok(gate_ws(2)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(has_step(&rig, &run, &format!("gate-requested 2 2 {MOVED}")));
    }
}

mod review2_what_was_recorded_is_written_once_and_in_full {
    use super::*;

    #[test]
    fn a_conflict_attempt_cut_before_its_send_then_gated_records_its_own_commands() {
        let (mut rig, run, hub) = built();
        hub.set_mergeable("CONFLICTING");
        hub.fail("api repos/rawphp/softfac", 1);
        assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
        assert_eq!(event_count(&rig, &run, "gate_command"), 1);
        hub.set_mergeable("MERGEABLE");
        assert_eq!(
            gated(&mut rig, &run, 0, PASS_TAIL),
            GateStep::Passed { pr: 12 }
        );
        let comment = rig
            .sim
            .comments()
            .into_iter()
            .find(|comment| comment.contains("Factory gate: passed"))
            .expect("the results");
        assert!(comment.contains("`cargo test` | 0"), "{comment}");
        assert!(!comment.contains("`merge`"), "{comment}");
    }

    #[test]
    fn command_lines_cut_part_way_are_completed_for_the_gate() {
        let (mut rig, run, _hub) = built();
        rig.config.provision = vec!["npm ci".into()];
        rig.config.gate = vec!["cargo fmt".into(), "cargo test".into()];
        place(&mut rig, &run, 1, 1);
        rig.write(
            &run,
            Event::GateCommand {
                attempt: 1,
                command: "npm ci".into(),
                exit_code: 0,
                duration_ms: 0,
            },
        );
        assert_eq!(
            ends(&mut rig, &run, 1, 1, 0, PASS_TAIL),
            GateStep::Passed { pr: 12 }
        );
        let comment = rig
            .sim
            .comments()
            .into_iter()
            .find(|comment| comment.contains("Factory gate: passed"))
            .expect("the results");
        for command in ["npm ci", "cargo fmt", "cargo test"] {
            assert_eq!(
                comment.matches(&format!("`{command}`")).count(),
                1,
                "{comment}"
            );
        }
    }
}

mod review2_the_guards_are_reached {
    use super::*;

    #[test]
    fn a_reported_pull_request_whose_session_has_no_turn_record_is_not_gated() {
        let (mut rig, run, hub) = built();
        assert_eq!(
            gated(&mut rig, &run, 101, FAIL_TAIL),
            GateStep::SentBack { attempt: 1 }
        );
        reported_again(&mut rig, &run, &hub, 2);
        show(&mut rig, &run, SessionState::Idle, 0, &[]);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert_eq!(creates(&rig), 1);
    }

    #[test]
    fn a_send_owed_to_a_session_with_no_turn_record_waits() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        rig.worker.on_send(Err(SendRefused::Failed {
            reason: "the answer was lost".into(),
            prompts: Some(1),
        }));
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 101)]);
        rig.worker.on_tail(Ok(FAIL_TAIL.into()));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Send(_))));
        show(&mut rig, &run, SessionState::Idle, 0, &[]);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert_eq!(sends(&rig).len(), 1);
    }

    #[test]
    fn a_branch_a_launch_was_resumed_from_is_bound_at_gate_time() {
        let (mut rig, run, hub) = built();
        rig.step(&run, "launch-sending resumed-from fac/9-1");
        hub.edit(12, |pull| pull.head_ref = "fac/9-1".into());
        assert_eq!(
            gated(&mut rig, &run, 0, PASS_TAIL),
            GateStep::Passed { pr: 12 }
        );
    }

    #[test]
    fn a_second_rounds_budget_counts_from_the_rounds_first_attempt() {
        let (mut rig, run, hub) = built();
        rig.config.limits.gate_retries = 1;
        second_round(&mut rig, &run, &hub);
        place(&mut rig, &run, 2, 2);
        assert_eq!(
            ends(&mut rig, &run, 2, 2, 101, FAIL_TAIL),
            GateStep::SentBack { attempt: 2 }
        );
        reported_again(&mut rig, &run, &hub, 3);
        place(&mut rig, &run, 3, 3);
        let step = ends(&mut rig, &run, 3, 3, 101, FAIL_TAIL);
        let GateStep::Stuck { .. } = &step else {
            panic!("expected stuck, got {step:?}");
        };
        assert!(
            rig.sim.comments().iter().any(|comment| comment
                .contains("Reason: the gate failed after 2 attempts: `cargo test` failed")),
            "{:?}",
            rig.sim.comments()
        );
    }
}

pub(in crate::factory::runs::gating::tests) mod review4_an_archive_is_only_what_a_call_answered {
    use super::*;

    pub(in crate::factory::runs::gating::tests) fn g1_left_then_g2_ready_to_finish()
    -> (Rig, RunId, Arc<Hub>) {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        show(
            &mut rig,
            &run,
            SessionState::Idle,
            1,
            &[G {
                k: 1,
                state: TerminalState::Exited,
                code: None,
            }],
        );
        for _ in 0..3 {
            rig.worker
                .on_archive(Err(WorkerError::Failed("the worktree is busy".into())));
        }
        assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 1 });
        let _ = try_go(&rig, &run);
        let _ = try_go(&rig, &run);
        assert_eq!(step_count(&rig, &run, "gate-left "), 0);
        assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 0 });
        assert_eq!(step_count(&rig, &run, "gate-left "), 1);
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
        place(&mut rig, &run, 1, 2);
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(2, 0)]);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        (rig, run, hub)
    }

    #[test]
    fn a_gate_with_no_workspace_to_archive_blocks_the_next_until_it_is_left() {
        let (rig, run, _hub) = built();
        rig.worker
            .on_create(Err(WorkerError::Unreachable("no answer".into())));
        assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 1 });
        rig.worker.on_create(Ok(gate_ws(2)));
        for pass in 1..=10 {
            let step = go(&rig, &run);
            if step == GateStep::Running {
                assert_eq!(step_count(&rig, &run, "gate-left "), 1, "pass {pass}");
                return;
            }
            assert_eq!(creates(&rig), 1, "pass {pass}: nothing is placed yet");
        }
        panic!("the second gate was never placed");
    }

    #[test]
    fn a_gate_left_on_an_online_machine_is_archived_again_before_pr_open() {
        let (rig, run, _hub) = g1_left_then_g2_ready_to_finish();
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert!(archived(&rig).contains(&gate_ws(1)));
        assert!(has_step(&rig, &run, "gate-archived 1"));
        assert_eq!(rig.sim.labels(), ["factory:pr-open"]);
    }

    #[test]
    fn a_gate_that_is_still_refused_at_pr_open_holds_it_back_and_ends_the_run_stuck() {
        let (rig, run, hub) = g1_left_then_g2_ready_to_finish();
        rig.worker.on_archive(Ok(()));
        rig.worker
            .on_archive(Err(WorkerError::Failed("the worktree is busy".into())));
        let step = go(&rig, &run);
        assert!(hub.lock().pulls[&12].draft, "no ready mark");
        let GateStep::Stuck { reason } = &step else {
            panic!("expected stuck, got {step:?}");
        };
        assert!(
            reason.contains("a gate workspace could not be archived"),
            "{reason}"
        );
        assert!(
            !rig.events(&run)
                .iter()
                .any(|event| event.event == "state_changed" && event.data["to"] == "pr-open")
        );
    }

    #[test]
    fn a_gate_left_because_its_machine_is_gone_does_not_hold_pr_open() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        show_gone(
            &mut rig,
            &run,
            1,
            &[running(1)],
            Duration::from_secs(6 * 60),
        );
        assert!(matches!(go(&rig, &run), GateStep::BackingOff { .. }));
        assert!(matches!(go(&rig, &run), GateStep::BackingOff { .. }));
        assert_eq!(step_count(&rig, &run, "gate-left "), 1);
        show(&mut rig, &run, SessionState::Idle, 1, &[]);
        let mut passes = 0;
        rig.worker.on_create(Ok(gate_ws(2)));
        while go(&rig, &run) != GateStep::Running {
            passes += 1;
            assert!(passes < 10);
        }
        show(&mut rig, &run, SessionState::Idle, 1, &[running(2)]);
        assert_eq!(
            ends(&mut rig, &run, 1, 2, 0, PASS_TAIL),
            GateStep::Passed { pr: 12 }
        );
        assert!(archived(&rig).contains(&gate_ws(1)));
    }

    #[test]
    fn a_pass_cut_after_the_label_sweeps_the_gates_of_the_run_on_the_next_call() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        rig.moved(&run, State::Building, State::PrOpen);
        rig.step(&run, "build-session-ended");
        rig.step(&run, "build-archived");
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(archived(&rig), vec![gate_ws(1)]);
    }

    #[test]
    fn the_build_workspace_answered_as_not_live_counts_as_archived() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        rig.worker.on_archive(Ok(()));
        rig.worker.on_archive(Err(WorkerError::Gone(format!(
            "workspace {} is not a live workspace of this machine",
            workspace().0
        ))));
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert!(has_step(&rig, &run, "build-archived"));
    }

    #[test]
    fn an_unreachable_answer_from_a_machine_that_is_not_gone_does_not_count_toward_the_tries() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        show(
            &mut rig,
            &run,
            SessionState::Idle,
            1,
            &[G {
                k: 1,
                state: TerminalState::Exited,
                code: None,
            }],
        );
        for _ in 0..5 {
            rig.worker
                .on_archive(Err(WorkerError::Unreachable("no route".into())));
        }
        assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 1 });
        for _ in 0..5 {
            let step = go(&rig, &run);
            assert!(matches!(step, GateStep::BackingOff { .. }), "{step:?}");
        }
        assert_eq!(step_count(&rig, &run, "gate-left "), 0);
        assert_eq!(
            creates(&rig),
            1,
            "nothing is placed while the archive is unanswered"
        );
        rig.worker.on_create(Ok(gate_ws(2)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(step_count(&rig, &run, "gate-left "), 0);
        assert!(has_step(&rig, &run, "gate-archived 1"));
    }
}

mod review5 {
    use super::*;

    #[test]
    fn a_build_workspace_answered_unreachable_is_asked_again_while_its_machine_is_not_gone() {
        let (mut rig, run, _hub) = built();
        rig.moved(&run, State::Building, State::PrOpen);
        rig.step(&run, "build-session-ended");
        show_gone(&mut rig, &run, 1, &[], Duration::from_secs(6 * 60));
        rig.worker
            .on_archive(Err(WorkerError::Unreachable("no route".into())));
        assert_eq!(try_go(&rig, &run).unwrap(), GateStep::NotReady);
        assert!(
            !rig.steps(&run)
                .iter()
                .any(|step| step.contains("build-left"))
        );
        assert_eq!(archived(&rig), vec![workspace()]);
        show(&mut rig, &run, SessionState::Idle, 1, &[]);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(archived(&rig), vec![workspace(), workspace()]);
        assert!(has_step(&rig, &run, "build-archived"));
    }

    #[test]
    fn a_gate_left_unshown_and_shown_live_later_is_archived_before_pr_open() {
        let (mut rig, run, _hub) = built();
        rig.worker
            .on_create(Err(WorkerError::Unreachable("no answer".into())));
        assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 1 });
        rig.worker.on_create(Ok(gate_ws(2)));
        let mut passes = 0;
        while go(&rig, &run) != GateStep::Running {
            passes += 1;
            assert!(passes < 20);
        }
        assert_eq!(step_count(&rig, &run, "gate-left "), 1);
        show(
            &mut rig,
            &run,
            SessionState::Idle,
            1,
            &[running(1), exited(2, 0)],
        );
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert!(archived(&rig).contains(&gate_ws(1)));
    }

    #[test]
    fn a_stuck_sweep_on_the_merged_path_is_returned_and_finishes_the_run_once() {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        show(
            &mut rig,
            &run,
            SessionState::Idle,
            1,
            &[G {
                k: 1,
                state: TerminalState::Exited,
                code: None,
            }],
        );
        for _ in 0..3 {
            rig.worker
                .on_archive(Err(WorkerError::Failed("the worktree is busy".into())));
        }
        assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 1 });
        let _ = try_go(&rig, &run);
        let _ = try_go(&rig, &run);
        assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 0 });
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
        place(&mut rig, &run, 1, 2);
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(2, 0)]);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        hub.set_state("MERGED");
        rig.worker.on_archive(Ok(()));
        rig.worker
            .on_archive(Err(WorkerError::Failed("the worktree is busy".into())));
        let step = go(&rig, &run);
        assert!(matches!(step, GateStep::Stuck { .. }), "{step:?}");
        assert_eq!(event_count(&rig, &run, "finished"), 1);
    }

    #[test]
    fn an_unreachable_archive_from_an_online_machine_waits_5_minutes_on_the_clock_then_is_left() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 101)]);
        rig.worker.on_tail(Ok(FAIL_TAIL.into()));
        for _ in 0..4 {
            rig.worker
                .on_archive(Err(WorkerError::Unreachable("no route".into())));
        }
        for _ in 0..3 {
            assert_eq!(try_go(&rig, &run).unwrap(), GateStep::NotReady);
            rig.clock.advance(Duration::from_secs(60));
        }
        assert_eq!(step_count(&rig, &run, "gate-archive-waiting 1 "), 1);
        assert_eq!(
            step_reasons(&rig, &run, "gate-archive-waiting 1 "),
            ["gate-archive-waiting"]
        );
        assert_eq!(sends(&rig), vec![]);
        rig.clock.advance(Duration::from_secs(2 * 60));
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(
            step_count(
                &rig,
                &run,
                &format!("gate-left 1 {} {LEFT_UNREACHABLE}", gate_ws(1).0)
            ),
            1
        );
        assert!(!has_step(&rig, &run, "gate-archived 1"));
    }
}

mod review6 {
    use super::*;

    #[test]
    fn three_refused_archives_of_the_build_workspace_at_pr_open_end_the_run_stuck() {
        let (mut rig, run, hub) = built();
        rig.moved(&run, State::Building, State::PrOpen);
        rig.sim.set_labels(&["factory:pr-open"]);
        hub.set_draft(false);
        rig.step(&run, "build-session-ended");
        show(&mut rig, &run, SessionState::Idle, 1, &[]);
        for _ in 0..3 {
            rig.worker
                .on_archive(Err(WorkerError::Failed("the worktree is busy".into())));
        }
        assert!(matches!(try_go(&rig, &run), Err(RunError::Worker(_))));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Worker(_))));
        let step = go(&rig, &run);
        let GateStep::Stuck { reason } = &step else {
            panic!("expected stuck, got {step:?}");
        };
        assert!(
            reason.contains("the build workspace could not be archived"),
            "{reason}"
        );
        assert!(!reason.contains("gate workspace"), "{reason}");
        assert!(
            hub.lock().pulls[&12].draft,
            "the pull request is a draft again"
        );
        assert_eq!(rig.sim.labels(), ["factory:stuck"]);
    }

    #[test]
    fn the_unseen_wait_says_the_passes_it_has_left() {
        let (rig, run, _hub) = built();
        rig.worker
            .on_create(Err(WorkerError::Unreachable("no answer".into())));
        assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 1 });
        assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: 0 });
        for left in [3, 2, 1, 0] {
            assert_eq!(go(&rig, &run), GateStep::BackingOff { passes_left: left });
        }
        assert_eq!(go(&rig, &run), GateStep::Running);
    }

    #[test]
    fn a_gate_recorded_at_a_host_and_not_shown_is_waited_on_and_not_refused() {
        let (rig, run, _hub) = built();
        rig.step(&run, &format!("gate-requested 1 1 {HEAD} {BASE_TIP} vims"));
        rig.step(&run, &format!("gate-created 1 {}", gate_ws(1).0));
        assert_eq!(try_go(&rig, &run).unwrap(), GateStep::Running);
        assert!(!has_step(&rig, &run, "gate-could-not-run "));
    }
}

mod review_session_queue_line {
    use foundry_proto::factory::RunEvent;
    use serde_json::json;

    use super::super::queued;
    use crate::factory::ledger::testing::run;

    fn event_of(text: &str) -> RunEvent {
        RunEvent {
            run: run(8),
            generation: 1,
            ts: String::new(),
            ms: 0,
            event: "step_changed".into(),
            data: json!({ "step": text }),
            cause: None,
        }
    }

    const HEAD: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";
    const MACHINE: &str = "00000000-0000-0000-0000-000000000002";
    const WORKSPACE: &str = "00000000-0000-0000-0000-000000000b02";

    #[test]
    fn an_older_builds_review_queue_line_is_cleared_by_review_session_requested() {
        let queued_review = event_of("gate-queued 1 review 5000");
        assert_eq!(
            queued(std::slice::from_ref(&queued_review)),
            Some((1, crate::factory::ledger::steps::QueuedKind::Review, 5000))
        );
        let started = event_of(&format!(
            "review-session-requested 1 2 {HEAD} {MACHINE} {WORKSPACE}"
        ));
        assert_eq!(queued(&[queued_review, started]), None);
    }
}

pub(in crate::factory::runs::gating::tests) mod review_stage {
    use super::*;
    use crate::factory::github::Poster;

    const TOKEN: &str = "ghs_review0123456789abcdefghij";
    const BOT: &str = "softfac-app[bot]";

    fn turned_on(rig: &mut Rig, hub: &Arc<Hub>) {
        turned_on_hiding(rig, hub, Arc::new(|text: &str| text.to_string()));
    }

    fn turned_on_hiding(rig: &mut Rig, hub: &Arc<Hub>, hider: crate::factory::github::Hider) {
        rig.config.review_gate = true;
        rig.sim
            .set_body("## Acceptance criteria\n\n- [ ] It works.\n");
        rig.tracker = Hiding::new(hub.clone(), hider).with_poster(Arc::new(|| {
            Ok(Poster {
                login: BOT.into(),
                token: TOKEN.into(),
            })
        }));
    }

    pub(in crate::factory::runs::gating::tests) fn on() -> (Rig, RunId, Arc<Hub>) {
        let (mut rig, run, hub) = built();
        turned_on(&mut rig, &hub);
        (rig, run, hub)
    }

    pub(in crate::factory::runs::gating::tests) fn view(
        rig: &mut Rig,
        run: &RunId,
        turn: u64,
        gates: &[G],
        reviews: &[G],
        can: bool,
    ) {
        view_in(rig, run, turn, gates, reviews, can, SessionState::Idle);
    }

    fn view_in(
        rig: &mut Rig,
        run: &RunId,
        turn: u64,
        gates: &[G],
        reviews: &[G],
        can: bool,
        state: SessionState,
    ) {
        let mut view = gate_machine(StoreView::builder())
            .speaks(machine(), foundry_proto::messages::PROTOCOL)
            .held(
                machine(),
                MachineHeld {
                    logins: vec![LOGIN.into()],
                    skill: true,
                    review: can,
                    sandbox: Some(true),
                    ..Default::default()
                },
            )
            .session(session_record(builder(), session(), workspace(), state))
            .turn(SessionTurn {
                session: session(),
                workspace: workspace(),
                project: project_id(),
                turn,
                prompts: turn,
                question: false,
            });
        for (workspace, terminal) in gate_records(run, gates) {
            view = view.workspace(workspace).terminal(terminal);
        }
        for (g, (mut workspace, terminal)) in reviews.iter().zip(gate_records(run, reviews)) {
            workspace.body.name = gate::review_name(run, g.k);
            view = view.workspace(workspace).terminal(terminal);
        }
        rig.view = view.build();
    }

    pub(in crate::factory::runs::gating::tests) fn passed_before_gate_sessions(
        rig: &Rig,
        run: &RunId,
        k: u32,
    ) {
        let (attempt, head): (u32, String) = rig
            .steps(run)
            .iter()
            .find_map(|step| {
                let mut part = step.strip_prefix("gate-requested ")?.split(' ');
                let attempt = part.next()?.parse().ok()?;
                if part.next()? != k.to_string() {
                    return None;
                }
                Some((attempt, part.next()?.to_owned()))
            })
            .expect("the gate was requested");
        let cause = |reason: &str| Cause::new(CauseStep::Gate, reason).attempt(attempt);
        rig.ledger
            .write(
                run,
                &Event::GateCleanupFailed {
                    dir: gate::name(run, k),
                    error: PASS_TAIL.into(),
                },
                &cause("gate-output"),
            )
            .unwrap();
        for step in [
            Step::GateEnded { k, code: 0 },
            Step::GateArchiving { k },
            Step::GateArchived { k },
        ] {
            rig.ctx()
                .write_step(run, &step, &cause("gate-ended"))
                .unwrap();
        }
        for event in [
            Event::GateCommand {
                attempt,
                command: "cargo test".into(),
                exit_code: 0,
                duration_ms: 0,
            },
            Event::GateFinished {
                attempt,
                total_ms: 0,
            },
        ] {
            rig.ledger
                .write(run, &event, &cause("gate-passed"))
                .unwrap();
        }
        rig.ctx()
            .write_step(
                run,
                &Step::GatePassed { sha: head, n: 1 },
                &cause("gate-passed"),
            )
            .unwrap();
    }

    #[track_caller]
    pub(in crate::factory::runs::gating::tests) fn stuck_with(
        rig: &Rig,
        run: &RunId,
        step: &GateStep,
        code: &str,
        public: &str,
    ) {
        let GateStep::Stuck { .. } = step else {
            panic!("expected a stuck run, got {step:?}");
        };
        says_reason(rig, public);
        let last = rig.events(run).last().cloned().unwrap();
        assert_eq!(last.event, "finished");
        assert_eq!(last.cause.as_ref().unwrap()["reason"], code);
        assert_eq!(rig.sim.labels(), ["factory:stuck"]);
    }

    #[test]
    fn with_review_gate_off_a_pass_is_ready_with_no_review_and_no_poster_asked() {
        let (mut rig, run, hub) = built();
        rig.tracker = Hiding::new(hub.clone(), Arc::new(|text: &str| text.to_string()))
            .with_poster(Arc::new(|| {
                panic!("no poster is asked for with review_gate off")
            }));
        assert_eq!(
            gated(&mut rig, &run, 0, PASS_TAIL),
            GateStep::Passed { pr: 12 }
        );
        assert!(!has_step(&rig, &run, "review-"));
        assert!(
            !rig.sim
                .comments()
                .iter()
                .any(|comment| comment.contains("review-gate"))
        );
    }

    mod no_gate_session {
        use super::*;

        #[test]
        fn a_pass_with_no_gate_session_sticks_at_once_and_is_never_finished_unreviewed() {
            let (mut rig, run, hub) = on();
            rig.worker.on_create(Ok(gate_ws(1)));
            view(&mut rig, &run, 1, &[], &[], true);
            assert_eq!(go(&rig, &run), GateStep::Running);
            passed_before_gate_sessions(&rig, &run, 1);
            view(&mut rig, &run, 1, &[], &[], true);
            rig.worker.on_create(Ok(gate_ws(2)));
            let step = go(&rig, &run);
            stuck_with(
                &rig,
                &run,
                &step,
                "review-could-not-run",
                "the review could not run",
            );
            let details: Vec<String> = rig
                .steps(&run)
                .into_iter()
                .filter(|step| step.starts_with("stuck-detail "))
                .collect();
            assert!(
                details
                    .iter()
                    .any(|detail| detail.contains("the pass has no gate session to review in")),
                "{details:?}"
            );
            assert!(hub.lock().pulls[&12].draft);
            assert!(!has_step(&rig, &run, "review-requested "));
            assert!(!has_step(&rig, &run, "review-session-requested "));
            assert!(!has_step(&rig, &run, "review-passed"));
            assert!(!has_step(&rig, &run, "gate-created 2 "));
        }
    }
}

mod gate_session_review {
    use std::collections::BTreeSet;

    use super::gate_session_in_ci::{
        FAILING, PASSING, creates_of, green, gsession, idle, on, placed, reads, receipt, red,
        starts, view_at,
    };
    use super::gate_session_retries_writes_and_waits::stuck_code;
    use super::local_gate_session as local;
    use super::review_session::{Flow, result};
    use super::*;
    use crate::factory::github::read::ACTIONS_APP_ID;
    use crate::factory::ledger::events::CheckRead;
    use crate::factory::worker::ReviewState;

    const MINUTE: Duration = Duration::from_secs(60);

    fn check_reads(hub: &Hub) -> usize {
        hub.reads()
            .iter()
            .filter(|read| read.contains("check-runs"))
            .count()
    }

    fn pending(hub: &Hub) {
        hub.set_runs(
            HEAD,
            &[
                ("lint", "completed", Some("success"), ACTIONS_APP_ID),
                ("test", "in_progress", None, ACTIONS_APP_ID),
            ],
        );
    }

    fn passed(flow: &mut Flow) -> GateStep {
        flow.finishes(ReviewState::Done, Some(result(0, "done", 1, (0, 0))))
    }

    fn ready(flow: &Flow) -> bool {
        !flow.hub.lock().pulls[&12].draft
    }

    pub(super) fn done_again(rig: &mut Rig, run: &RunId, turn: u64) {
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

    fn setups(rig: &Rig) -> usize {
        creates_of(rig)
            .iter()
            .filter(|request| matches!(request.setup, Setup::Commands { .. }))
            .count()
    }

    fn review_starts(flow: &mut Flow) {
        flow.show(SessionState::Finished);
        for _ in 0..4 {
            flow.go();
            if !flow.rig.worker.review_starts().is_empty() {
                return;
            }
        }
        panic!("no review started in {:?}", calls(&flow.rig));
    }

    fn failed_receipt() -> (Rig, RunId, Arc<Hub>) {
        let (mut rig, run, hub) = on();
        green(&hub);
        placed(&mut rig, &run, 1);
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(receipt(FAILING)));
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        (rig, run, hub)
    }

    #[test]
    fn a_ci_attempt_reads_the_checks_again_after_the_review_posts_5_of_5() {
        let mut flow = Flow::ci();
        flow.started();
        let before = check_reads(&flow.hub);
        assert_eq!(passed(&mut flow), GateStep::Passed { pr: 12 });
        assert!(check_reads(&flow.hub) > before, "{:?}", flow.hub.reads());
        assert!(ready(&flow));
    }

    #[test]
    fn a_red_check_read_after_5_of_5_sends_the_checks_back_and_spends_a_retry() {
        let mut flow = Flow::ci();
        flow.started();
        red(&flow.hub);
        assert_eq!(passed(&mut flow), GateStep::SentBack { attempt: 1 });
        assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 checks"));
        assert!(!has_step(&flow.rig, &flow.run, "gate-ready-marked"));
        assert!(!ready(&flow));
        let events = flow.rig.events(&flow.run);
        let spent = Log::read(&events).tally(2);
        assert_eq!(spent.gate_retries, 1);
        assert_eq!(spent.review_rounds, 0);
    }

    #[test]
    fn a_conflict_on_the_read_after_5_of_5_sends_the_conflict_back() {
        let mut flow = Flow::ci();
        flow.started();
        flow.hub.set_mergeable("CONFLICTING");
        assert_eq!(passed(&mut flow), GateStep::SentBack { attempt: 1 });
        assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 conflict"));
        assert!(!has_step(&flow.rig, &flow.run, "gate-ready-marked"));
        assert!(!ready(&flow));
    }

    #[test]
    fn done_again_on_the_same_commit_after_a_conflict_is_gated_again() {
        let mut flow = Flow::ci();
        flow.started();
        flow.hub.set_mergeable("CONFLICTING");
        assert_eq!(passed(&mut flow), GateStep::SentBack { attempt: 1 });
        flow.hub.set_mergeable("MERGEABLE");
        flow.hub.set_tip(BRANCH, HEAD);
        done_again(&mut flow.rig, &flow.run, 2);
        flow.rig.worker.on_create(Ok(gate_ws(2)));
        flow.rig.worker.on_start_session(Ok(gsession(2)));
        let step = flow.go();
        assert!(!matches!(step, GateStep::Stuck { .. }), "{step:?}");
    }

    #[test]
    fn with_required_checks_emptied_the_read_after_5_of_5_reads_the_checks_the_ci_wait_passed() {
        let mut flow = Flow::ci();
        flow.started();
        flow.rig.config.gate_in_ci = false;
        flow.rig.config.required_checks = vec![];
        flow.hub.set_runs(
            HEAD,
            &[
                ("lint", "completed", Some("success"), ACTIONS_APP_ID),
                ("test", "in_progress", None, ACTIONS_APP_ID),
                ("docs", "completed", Some("success"), ACTIONS_APP_ID),
            ],
        );
        assert_eq!(passed(&mut flow), GateStep::ChecksPending);
        assert!(!ready(&flow));
        flow.hub.set_runs(
            HEAD,
            &[
                ("lint", "completed", Some("success"), ACTIONS_APP_ID),
                ("test", "completed", Some("success"), ACTIONS_APP_ID),
                ("docs", "in_progress", None, ACTIONS_APP_ID),
            ],
        );
        assert_eq!(flow.go(), GateStep::Passed { pr: 12 });
        assert!(ready(&flow));
    }

    #[test]
    fn a_pending_check_read_after_5_of_5_waits_then_a_green_one_marks_ready() {
        let mut flow = Flow::ci();
        flow.started();
        pending(&flow.hub);
        assert_eq!(passed(&mut flow), GateStep::ChecksPending);
        assert!(!ready(&flow));
        assert_eq!(flow.go(), GateStep::ChecksPending);
        assert!(!ready(&flow));
        green(&flow.hub);
        assert_eq!(flow.go(), GateStep::Passed { pr: 12 });
        assert!(ready(&flow));
    }

    #[test]
    fn a_pending_read_after_5_of_5_waits_checks_minutes_less_the_checks_wait_from_the_post() {
        let mut flow = Flow::ci();
        pending(&flow.hub);
        placed(&mut flow.rig, &flow.run, 1);
        idle(&mut flow.rig, &flow.run, 1);
        flow.rig.worker.on_factory_file(Ok(receipt(PASSING)));
        assert_eq!(flow.go(), GateStep::NotReady);
        flow.rig.clock.advance(10 * MINUTE);
        green(&flow.hub);
        review_starts(&mut flow);
        let steps = flow.rig.steps(&flow.run);
        let pass = steps
            .iter()
            .position(|step| *step == format!("gate-passed {HEAD} 2"))
            .unwrap_or_else(|| panic!("{steps:?}"));
        assert_eq!(steps[pass - 1], format!("checks-spent {}", 10 * 60 * 1000));
        assert_eq!(step_count(&flow.rig, &flow.run, "checks-waiting"), 0);
        flow.rig.clock.advance(20 * MINUTE);
        pending(&flow.hub);
        assert_eq!(passed(&mut flow), GateStep::ChecksPending);
        assert_eq!(step_count(&flow.rig, &flow.run, "checks-rereading 1 "), 1);
        assert_eq!(step_count(&flow.rig, &flow.run, "checks-waiting"), 0);
        flow.rig.clock.advance(15 * MINUTE);
        assert_eq!(flow.go(), GateStep::ChecksPending);
        assert!(!ready(&flow));
        flow.rig.clock.advance(6 * MINUTE);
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
    fn a_green_read_that_came_past_checks_minutes_still_gets_5_minutes_of_read_after_5_of_5() {
        for (minutes, floor) in [(30u32, 5u32), (2, 2)] {
            let mut flow = Flow::ci();
            flow.rig.config.limits.checks_minutes = u64::from(minutes);
            pending(&flow.hub);
            placed(&mut flow.rig, &flow.run, 1);
            idle(&mut flow.rig, &flow.run, 1);
            flow.rig.worker.on_factory_file(Ok(receipt(PASSING)));
            assert_eq!(flow.go(), GateStep::NotReady, "{minutes}");
            flow.rig.clock.advance((minutes + 1) * MINUTE);
            green(&flow.hub);
            review_starts(&mut flow);
            pending(&flow.hub);
            assert_eq!(passed(&mut flow), GateStep::ChecksPending, "{minutes}");
            flow.rig.clock.advance((floor - 1) * MINUTE);
            assert_eq!(flow.go(), GateStep::ChecksPending, "{minutes}");
            assert!(!ready(&flow), "{minutes}");
            flow.rig.clock.advance(2 * MINUTE);
            let step = flow.go();
            assert_stuck(
                &flow.rig,
                &flow.run,
                &step,
                "checks-timed-out",
                &format!("the required checks did not finish within {minutes} minutes"),
            );
        }
    }

    #[test]
    fn a_takeover_during_a_pending_read_after_5_of_5_restarts_the_read_and_never_ends_it_early() {
        let mut flow = Flow::ci();
        flow.started();
        pending(&flow.hub);
        assert_eq!(passed(&mut flow), GateStep::ChecksPending);
        flow.rig.guard = Box::new(AlwaysHeld(2));
        flow.rig.clock.advance(5 * MINUTE);
        assert_eq!(flow.go(), GateStep::ChecksPending);
        assert_eq!(
            step_count(&flow.rig, &flow.run, "checks-rereading 1 2 "),
            1,
            "{:?}",
            flow.rig.steps(&flow.run)
        );
        assert_eq!(step_count(&flow.rig, &flow.run, "checks-waiting 2 "), 0);
        flow.rig.clock.advance(29 * MINUTE);
        assert_eq!(flow.go(), GateStep::ChecksPending);
        assert_eq!(step_count(&flow.rig, &flow.run, "checks-rereading 1 2 "), 1);
        assert_eq!(step_count(&flow.rig, &flow.run, "checks-waiting 2 "), 0);
        assert!(!ready(&flow));
        flow.rig.clock.advance(2 * MINUTE);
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
    fn a_takeover_in_the_checks_wait_before_the_green_read_spends_none_of_the_read_after_5_of_5() {
        let mut flow = Flow::ci();
        pending(&flow.hub);
        placed(&mut flow.rig, &flow.run, 1);
        idle(&mut flow.rig, &flow.run, 1);
        flow.rig.worker.on_factory_file(Ok(receipt(PASSING)));
        assert_eq!(flow.go(), GateStep::NotReady);
        flow.rig.clock.advance(10 * MINUTE);
        flow.rig.guard = Box::new(AlwaysHeld(2));
        green(&flow.hub);
        review_starts(&mut flow);
        let steps = flow.rig.steps(&flow.run);
        assert!(steps.contains(&"checks-spent 0".to_owned()), "{steps:?}");
        assert!(
            steps.contains(&format!("gate-passed {HEAD} 2")),
            "{steps:?}"
        );
        flow.rig.clock.advance(20 * MINUTE);
        pending(&flow.hub);
        assert_eq!(passed(&mut flow), GateStep::ChecksPending);
        flow.rig.clock.advance(29 * MINUTE);
        assert_eq!(flow.go(), GateStep::ChecksPending);
        assert!(!ready(&flow));
        flow.rig.clock.advance(2 * MINUTE);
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
    fn a_check_read_error_after_5_of_5_is_asked_again_next_pass() {
        let mut flow = Flow::ci();
        flow.started();
        flow.hub.fail("check-runs", 1);
        flow.show(SessionState::Finished);
        flow.rig.worker.on_review_state(Ok(ReviewState::Done));
        flow.rig
            .worker
            .on_factory_file(Ok(crate::factory::worker::FileRead {
                text: Some(result(0, "done", 1, (0, 0))),
                head: HEAD.into(),
                ..Default::default()
            }));
        flow.posts_pass();
        let before = check_reads(&flow.hub);
        assert!(try_go(&flow.rig, &flow.run).is_err());
        assert_eq!(check_reads(&flow.hub), before + 1);
        assert!(!ready(&flow));
        assert!(has_step(&flow.rig, &flow.run, "review-passed"));
        let head = flow.head.clone();
        flow.posts_round("softfac-app[bot]", "open", 4, &head);
        assert_eq!(flow.go(), GateStep::Passed { pr: 12 });
        assert_eq!(check_reads(&flow.hub), before + 2);
        assert!(!has_step(&flow.rig, &flow.run, "gate-unseen"));
        assert!(!has_step(&flow.rig, &flow.run, "review-could-not-run"));
    }

    #[test]
    fn read_errors_after_5_of_5_are_asked_again_inside_the_rest_and_stick_past_it() {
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
            let mut flow = Flow::ci();
            flow.started();
            flow.rig.clock.advance(20 * MINUTE);
            pending(&flow.hub);
            assert_eq!(passed(&mut flow), GateStep::ChecksPending, "{needle}");
            green(&flow.hub);
            flow.hub.fail(needle, 1000);
            let per_pass = usize::from(needle == "check-runs");
            let before = check_reads(&flow.hub);
            flow.rig.clock.advance(20 * MINUTE);
            assert!(
                matches!(try_go(&flow.rig, &flow.run), Err(RunError::Tracker(_))),
                "{needle}"
            );
            assert_eq!(check_reads(&flow.hub), before + per_pass, "{needle}");
            flow.rig.clock.advance(11 * MINUTE);
            let step = try_go(&flow.rig, &flow.run).unwrap();
            assert_stuck(&flow.rig, &flow.run, &step, "checks-timed-out", public);
            assert_eq!(check_reads(&flow.hub), before + 2 * per_pass, "{needle}");
            assert!(!ready(&flow), "{needle}");
        }
    }

    #[test]
    fn a_head_moved_while_the_check_read_after_5_of_5_is_pending_spends_a_retry() {
        let mut flow = Flow::ci();
        flow.started();
        pending(&flow.hub);
        assert_eq!(passed(&mut flow), GateStep::ChecksPending);
        flow.hub.set_head(MOVED);
        let step = flow.go();
        assert_ne!(step, GateStep::Passed { pr: 12 });
        assert!(!matches!(step, GateStep::Stuck { .. }), "{step:?}");
        assert!(!ready(&flow));
        assert!(!has_step(&flow.rig, &flow.run, "gate-ready-marked"));
        let events = flow.rig.events(&flow.run);
        let log = Log::read(&events);
        assert_eq!(log.tally(2).gate_retries, 1);
        assert_eq!(log.tally(2).review_rounds, 0);
        let reviews: Vec<&Req> = log.reviews.reqs.iter().filter(|r| r.attempt == 1).collect();
        assert!(!reviews.is_empty());
        assert!(
            reviews.iter().all(|req| req.archived),
            "{:?}",
            flow.rig.steps(&flow.run)
        );
        flow.rig.worker.on_create(Ok(gate_ws(2)));
        flow.rig.worker.on_start_session(Ok(gsession(2)));
        flow.go();
        let requested: Vec<String> = flow
            .rig
            .steps(&flow.run)
            .into_iter()
            .filter(|step| step.starts_with("gate-session-requested 2 "))
            .collect();
        assert_eq!(requested.len(), 1, "{:?}", flow.rig.steps(&flow.run));
        assert!(
            requested[0].contains(&format!(" {MOVED} ")),
            "{requested:?}"
        );
    }

    #[test]
    fn the_next_ci_attempt_starts_with_no_read_after_5_of_5_and_no_checks_time() {
        let mut flow = Flow::ci();
        pending(&flow.hub);
        placed(&mut flow.rig, &flow.run, 1);
        idle(&mut flow.rig, &flow.run, 1);
        flow.rig.worker.on_factory_file(Ok(receipt(PASSING)));
        assert_eq!(flow.go(), GateStep::NotReady);
        flow.rig.clock.advance(10 * MINUTE);
        green(&flow.hub);
        review_starts(&mut flow);
        pending(&flow.hub);
        assert_eq!(passed(&mut flow), GateStep::ChecksPending);
        let log = Log::read(&flow.rig.events(&flow.run));
        assert_eq!(log.checks_spent, 10 * MINUTE);
        assert!(log.reread_since.is_some());
        flow.hub.set_head(MOVED);
        flow.go();
        flow.rig.worker.on_create(Ok(gate_ws(2)));
        flow.rig.worker.on_start_session(Ok(gsession(2)));
        flow.go();
        let events = flow.rig.events(&flow.run);
        let log = Log::read(&events);
        assert!(log.ci_of(2).is_some(), "{:?}", flow.rig.steps(&flow.run));
        assert_eq!(log.checks_spent, Duration::ZERO);
        assert_eq!(log.reread_since, None);
    }

    #[test]
    fn a_pr_closed_while_the_check_read_after_5_of_5_is_pending_ends_without_a_ready_mark() {
        let mut flow = Flow::ci();
        flow.started();
        pending(&flow.hub);
        assert_eq!(passed(&mut flow), GateStep::ChecksPending);
        flow.hub.set_state("CLOSED");
        green(&flow.hub);
        let step = flow.go();
        assert_eq!(step, GateStep::Passed { pr: 12 });
        assert!(!has_step(&flow.rig, &flow.run, "gate-ready-marked"));
        assert!(!ready(&flow));
        assert!(
            !flow
                .rig
                .sim
                .comments()
                .iter()
                .any(|c| c.contains("**Factory gate: passed**")),
            "{:?}",
            flow.rig.sim.comments()
        );
        assert_eq!(flow.rig.sim.labels(), ["factory:pr-open"]);
    }

    #[test]
    fn a_ready_mark_that_fails_after_a_green_read_after_5_of_5_is_made_next_pass_without_a_new_read()
     {
        let mut flow = Flow::ci();
        flow.started();
        pending(&flow.hub);
        assert_eq!(passed(&mut flow), GateStep::ChecksPending);
        green(&flow.hub);
        flow.rig.sim.fail("pr ready", 1);
        assert!(matches!(
            try_go(&flow.rig, &flow.run),
            Err(RunError::Tracker(_))
        ));
        assert!(!ready(&flow));
        assert_eq!(
            Log::read(&flow.rig.events(&flow.run)).reread,
            BTreeSet::from([1])
        );
        let before = check_reads(&flow.hub);
        assert_eq!(flow.go(), GateStep::Passed { pr: 12 });
        assert!(ready(&flow));
        assert_eq!(check_reads(&flow.hub), before);
    }

    #[test]
    fn a_gate_passed_line_without_the_checks_time_gives_the_read_after_5_of_5_all_of_checks_minutes()
     {
        let mut flow = Flow::ci();
        pending(&flow.hub);
        placed(&mut flow.rig, &flow.run, 1);
        idle(&mut flow.rig, &flow.run, 1);
        flow.rig.worker.on_factory_file(Ok(receipt(PASSING)));
        assert_eq!(flow.go(), GateStep::NotReady);
        flow.rig.clock.advance(10 * MINUTE);
        green(&flow.hub);
        flow.rig
            .ledger
            .write(
                &flow.run,
                &Event::StepChanged {
                    step: format!("gate-passed {HEAD} 2"),
                },
                &Cause::new(CauseStep::Gate, "gate-passed").attempt(1),
            )
            .unwrap();
        review_starts(&mut flow);
        let passes: Vec<String> = flow
            .rig
            .steps(&flow.run)
            .into_iter()
            .filter(|step| step.starts_with("gate-passed "))
            .collect();
        assert_eq!(passes, [format!("gate-passed {HEAD} 2")]);
        flow.rig.clock.advance(20 * MINUTE);
        pending(&flow.hub);
        assert_eq!(passed(&mut flow), GateStep::ChecksPending);
        flow.rig.clock.advance(29 * MINUTE);
        assert_eq!(flow.go(), GateStep::ChecksPending);
        assert!(!ready(&flow));
        flow.rig.clock.advance(2 * MINUTE);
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
    fn a_local_attempt_reads_no_checks_after_5_of_5() {
        let mut flow = Flow::local();
        flow.started();
        let before = check_reads(&flow.hub);
        assert_eq!(passed(&mut flow), GateStep::Passed { pr: 12 });
        assert_eq!(check_reads(&flow.hub), before);
    }

    #[test]
    fn only_a_green_read_of_the_posted_commit_counts_as_the_read_after_5_of_5() {
        let read = |state: &str| CheckRead {
            name: "lint".into(),
            state: state.into(),
            conclusion: None,
            url: None,
        };
        let mut log = Log {
            posted: Some((1, HEAD.into())),
            ..Log::default()
        };
        log.checks_read(MOVED, &[read("passed")]);
        log.checks_read(HEAD, &[read("passed"), read("pending")]);
        log.checks_read(HEAD, &[read("passed"), read("failed")]);
        log.checks_read(HEAD, &[]);
        assert!(log.reread.is_empty());
        log.checks_read(&HEAD.to_uppercase(), &[read("passed")]);
        assert_eq!(log.reread, BTreeSet::from([1]));

        let mut flow = Flow::ci();
        flow.started();
        pending(&flow.hub);
        assert_eq!(passed(&mut flow), GateStep::ChecksPending);
        let log = Log::read(&flow.rig.events(&flow.run));
        assert_eq!(log.posted, Some((1, HEAD.to_string())));
        assert!(log.reread.is_empty());
        green(&flow.hub);
        assert_eq!(flow.go(), GateStep::Passed { pr: 12 });
        let log = Log::read(&flow.rig.events(&flow.run));
        assert_eq!(log.reread, BTreeSet::from([1]));
    }

    #[test]
    fn done_again_on_the_same_commit_after_a_failed_receipt_sticks_gate_no_change() {
        let (mut rig, run, hub) = failed_receipt();
        hub.set_tip(BRANCH, HEAD);
        let (receipts, sessions) = (reads(&rig), starts(&rig).len());
        done_again(&mut rig, &run, 2);
        rig.worker.on_create(Ok(gate_ws(2)));
        rig.worker.on_start_session(Ok(gsession(2)));
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(stuck_code(&rig, &run), "gate-no-change");
        assert_eq!(reads(&rig), receipts);
        assert_eq!(starts(&rig).len(), sessions);
    }

    #[test]
    fn done_again_on_a_stale_head_whose_branch_has_moved_is_not_stuck() {
        let (mut rig, run, hub) = failed_receipt();
        hub.set_tip(BRANCH, MOVED);
        done_again(&mut rig, &run, 2);
        rig.worker.on_create(Ok(gate_ws(2)));
        rig.worker.on_start_session(Ok(gsession(2)));
        let step = go(&rig, &run);
        assert!(!matches!(step, GateStep::Stuck { .. }), "{step:?}");
    }

    #[test]
    fn done_again_whose_branch_tip_cannot_be_read_is_asked_again_next_pass() {
        let (mut rig, run, hub) = failed_receipt();
        hub.set_tip(BRANCH, HEAD);
        hub.fail("git/ref/heads", 1);
        done_again(&mut rig, &run, 2);
        assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(stuck_code(&rig, &run), "gate-no-change");
    }

    #[test]
    fn done_again_on_the_same_commit_after_a_red_suite_sticks_gate_no_change() {
        let (mut rig, run, hub) = on();
        hub.set_tip(BRANCH, HEAD);
        placed(&mut rig, &run, 1);
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(receipt(PASSING)));
        red(&hub);
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        let (receipts, sessions) = (reads(&rig), starts(&rig).len());
        done_again(&mut rig, &run, 2);
        rig.worker.on_create(Ok(gate_ws(2)));
        rig.worker.on_start_session(Ok(gsession(2)));
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(stuck_code(&rig, &run), "gate-no-change");
        assert_eq!(reads(&rig), receipts);
        assert_eq!(starts(&rig).len(), sessions);
    }

    #[test]
    fn done_again_on_the_same_commit_after_a_red_local_setup_sticks_gate_no_change() {
        let (mut rig, run, hub) = local::on();
        hub.set_tip(BRANCH, HEAD);
        let step = local::setup_exits(&mut rig, &run, 1, FAIL_TAIL);
        assert_eq!(step, GateStep::SentBack { attempt: 1 });
        let before = setups(&rig);
        done_again(&mut rig, &run, 2);
        rig.worker.on_create(Ok(gate_ws(2)));
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(stuck_code(&rig, &run), "gate-no-change");
        assert_eq!(setups(&rig), before);
    }

    #[test]
    fn done_again_on_the_same_commit_after_open_findings_sticks_gate_no_change() {
        let mut flow = Flow::ci();
        flow.hub.set_tip(BRANCH, HEAD);
        flow.started();
        let step = flow.finishes(ReviewState::Done, Some(result(10, "open", 1, (1, 0))));
        assert_eq!(step, GateStep::SentBack { attempt: 1 });
        let reviews = flow.rig.worker.review_starts().len();
        let (receipts, sessions) = (reads(&flow.rig), starts(&flow.rig).len());
        done_again(&mut flow.rig, &flow.run, 2);
        flow.rig.worker.on_create(Ok(gate_ws(2)));
        flow.rig.worker.on_start_session(Ok(gsession(2)));
        assert!(matches!(flow.go(), GateStep::Stuck { .. }));
        assert_eq!(stuck_code(&flow.rig, &flow.run), "gate-no-change");
        assert_eq!(reads(&flow.rig), receipts);
        assert_eq!(starts(&flow.rig).len(), sessions);
        assert_eq!(flow.rig.worker.review_starts().len(), reviews);
    }

    #[test]
    fn done_again_on_a_new_commit_after_a_failed_receipt_is_gated_again() {
        let (mut rig, run, hub) = failed_receipt();
        done_again(&mut rig, &run, 2);
        hub.set_head(MOVED);
        hub.set_tip(BRANCH, MOVED);
        rig.worker.on_create(Ok(gate_ws(2)));
        rig.worker.on_start_session(Ok(gsession(2)));
        let step = go(&rig, &run);
        assert!(!matches!(step, GateStep::Stuck { .. }), "{step:?}");
        assert!(!has_step(&rig, &run, "gate-no-change"));
    }
}

mod one_failed_reread_past_its_deadline {
    use super::gate_session_in_ci::green;
    use super::review_session::{Flow, result};
    use super::*;
    use crate::factory::github::read::ACTIONS_APP_ID;
    use crate::factory::worker::ReviewState;

    const MINUTE: Duration = Duration::from_secs(60);

    fn rereading() -> Flow {
        let mut flow = Flow::ci();
        flow.started();
        flow.hub.set_runs(
            HEAD,
            &[
                ("lint", "completed", Some("success"), ACTIONS_APP_ID),
                ("test", "in_progress", None, ACTIONS_APP_ID),
            ],
        );
        assert_eq!(
            flow.finishes(ReviewState::Done, Some(result(0, "done", 1, (0, 0)))),
            GateStep::ChecksPending
        );
        flow.rig.clock.advance(29 * MINUTE);
        assert_eq!(flow.go(), GateStep::ChecksPending);
        green(&flow.hub);
        flow
    }

    #[track_caller]
    fn asked_again(flow: &Flow, after: Duration) {
        flow.rig.clock.advance(after);
        let step = try_go(&flow.rig, &flow.run);
        assert!(matches!(step, Err(RunError::Tracker(_))), "{step:?}");
        assert_eq!(event_count(&flow.rig, &flow.run, "stuck"), 0);
    }

    #[test]
    fn it_is_asked_again_and_a_green_read_finishes_the_run() {
        for needle in ["pr view", "check-runs"] {
            let flow = rereading();
            flow.hub.fail(needle, 1);
            asked_again(&flow, 2 * MINUTE);
            flow.rig.clock.advance(MINUTE);
            for _ in 0..3 {
                flow.go();
            }
            assert!(!flow.hub.lock().pulls[&12].draft, "{needle}");
            assert_eq!(event_count(&flow.rig, &flow.run, "stuck"), 0, "{needle}");
        }
    }

    #[test]
    fn it_ends_the_run_once_the_read_has_failed_for_5_minutes() {
        for (needle, public) in [
            (
                "pr view",
                "the pull request could not be read within 30 minutes",
            ),
            (
                "check-runs",
                "the required checks could not be read within 30 minutes",
            ),
        ] {
            let flow = rereading();
            flow.hub.fail(needle, 1000);
            asked_again(&flow, 2 * MINUTE);
            asked_again(&flow, 5 * MINUTE - Duration::from_secs(1));
            flow.rig.clock.advance(Duration::from_secs(1));
            let step = try_go(&flow.rig, &flow.run).unwrap();
            assert_stuck(&flow.rig, &flow.run, &step, "checks-timed-out", public);
        }
    }
}

mod conflict_during_gating {
    use super::gate_session_in_ci::{
        FAILING, PASSING, green, gsession, idle, on, placed, receipt, red, view_at,
    };
    use super::gate_session_retries_writes_and_waits::stuck_code;
    use super::gate_session_review::done_again;
    use super::local_gate_session as local;
    use super::parallel_review_with_ci::{
        last_send_body, pending, started_while_ci_pending, started_while_ci_pending_on,
    };
    use super::review_session::{Flow, result};
    use super::*;
    use crate::factory::ledger::events::CheckRead;
    use crate::factory::worker::{FileRead, ReviewState};

    fn conflict_message() -> messages::Message {
        messages::gate_failed(
            &GateFailure::Conflict {
                base: "main".into(),
                paths: vec![],
            },
            BODY_PATH,
        )
    }

    fn draft(hub: &Hub) -> bool {
        hub.lock().pulls[&12].draft
    }

    fn ends_of(rig: &Rig, k: u32) -> usize {
        calls(rig)
            .iter()
            .filter(|call| {
                **call
                    == Call::EndSessions {
                        workspace: gate_ws(k),
                    }
            })
            .count()
    }

    fn sent_back_for_the_conflict(rig: &Rig, run: &RunId, hub: &Hub, step: &GateStep) {
        assert_eq!(*step, GateStep::SentBack { attempt: 1 });
        assert_eq!(step_count(rig, run, "gate-failing "), 1);
        assert!(has_step(rig, run, "gate-failing 1 conflict"));
        assert!(!has_step(rig, run, "gate-ready-marked"));
        assert_eq!(sends(rig), vec![sent(1, conflict_message())]);
        assert!(!calls(rig).contains(&end_of_build()));
        assert!(draft(hub));
        assert!(!rig.sim.labels().contains(&"factory:pr-open".to_owned()));
        let events = rig.events(run);
        assert!(!gate_holds_slot(&events));
        let tally = Log::read(&events).tally(2);
        assert_eq!(tally.gate_retries, 0);
        assert_eq!(tally.review_rounds, 0);
    }

    fn review_stopped(mut flow: Flow, gate: u32) {
        flow.started();
        assert!(has_step(&flow.rig, &flow.run, "gate-passed "));
        let ends_before = ends_of(&flow.rig, gate);
        flow.hub.set_mergeable("CONFLICTING");

        let step = flow.go();
        sent_back_for_the_conflict(&flow.rig, &flow.run, &flow.hub, &step);
        assert_eq!(step_count(&flow.rig, &flow.run, "review-dropped "), 1);
        assert!(ends_of(&flow.rig, gate) > ends_before);
        assert!(archived(&flow.rig).contains(&gate_ws(gate)));
    }

    #[test]
    fn a_conflict_while_the_review_runs_after_ci_passed_stops_the_review() {
        review_stopped(Flow::ci(), 1);
    }

    #[test]
    fn a_conflict_while_the_review_runs_after_a_local_gate_stops_the_review() {
        review_stopped(Flow::local(), 2);
    }

    #[test]
    fn an_unknown_mergeable_state_leaves_the_running_review_alone() {
        let mut flow = Flow::ci();
        flow.started();
        flow.hub.set_mergeable("UNKNOWN");
        assert_eq!(flow.go(), GateStep::Running);
        assert!(!has_step(&flow.rig, &flow.run, "gate-failing"));
        assert!(!has_step(&flow.rig, &flow.run, "review-dropped"));
    }

    #[test]
    fn a_conflict_at_the_end_of_a_local_gate_with_no_review_is_sent_back_before_the_pr_is_ready() {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        hub.set_mergeable("CONFLICTING");

        let step = ends(&mut rig, &run, 1, 1, 0, PASS_TAIL);
        assert!(has_step(&rig, &run, "gate-passed "));
        sent_back_for_the_conflict(&rig, &run, &hub, &step);
        assert!(archived(&rig).contains(&gate_ws(1)));
        assert!(!rig.sim.writes().iter().any(|w| w.contains("pr ready")));
    }

    #[test]
    fn a_conflict_found_after_marking_the_pr_ready_failed_is_sent_back() {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        rig.sim.fail("pr ready", 1);
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
        assert!(has_step(&rig, &run, "gate-passed "));
        assert!(!has_step(&rig, &run, "gate-ready-marked"));
        hub.set_mergeable("CONFLICTING");

        let step = go(&rig, &run);
        sent_back_for_the_conflict(&rig, &run, &hub, &step);
    }

    #[test]
    fn a_conflict_after_the_pr_was_marked_ready_leaves_the_finish_to_complete() {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        rig.sim.fail("--add-label factory:pr-open", 1);
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
        assert!(has_step(&rig, &run, "gate-ready-marked 1"));
        hub.set_mergeable("CONFLICTING");

        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert!(!has_step(&rig, &run, "gate-failing"));
        assert_eq!(sends(&rig), vec![]);
        assert!(!draft(&hub));
        assert_eq!(rig.sim.labels(), ["factory:pr-open"]);
    }

    #[test]
    fn a_conflict_while_the_acceptance_session_runs_in_ci_stops_the_session() {
        let (mut rig, run, hub) = on();
        green(&hub);
        placed(&mut rig, &run, 1);
        assert_eq!(go(&rig, &run), GateStep::Running);
        let ends_before = ends_of(&rig, 1);
        hub.set_mergeable("CONFLICTING");

        let step = go(&rig, &run);
        sent_back_for_the_conflict(&rig, &run, &hub, &step);
        assert!(ends_of(&rig, 1) > ends_before);
        assert!(archived(&rig).contains(&gate_ws(1)));
        assert!(!has_step(&rig, &run, "gate-receipt"));
        assert!(!has_step(&rig, &run, "gate-passed"));
    }

    #[test]
    fn a_conflict_while_the_local_acceptance_session_runs_stops_the_session() {
        let (mut rig, run, hub) = local::on();
        local::passed_setup(&mut rig, &run, PASS_TAIL);
        assert_eq!(go(&rig, &run), GateStep::Running);
        let ends_before = ends_of(&rig, 2);
        hub.set_mergeable("CONFLICTING");

        let step = go(&rig, &run);
        sent_back_for_the_conflict(&rig, &run, &hub, &step);
        assert!(ends_of(&rig, 2) > ends_before);
        assert!(archived(&rig).contains(&gate_ws(2)));
        assert!(!has_step(&rig, &run, "gate-receipt"));
        assert!(!has_step(&rig, &run, "gate-passed"));
    }

    #[test]
    fn an_unknown_mergeable_state_leaves_the_running_acceptance_sessions_alone() {
        let (mut rig, run, hub) = on();
        placed(&mut rig, &run, 1);
        hub.set_mergeable("UNKNOWN");
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(!has_step(&rig, &run, "gate-failing"));

        let (mut rig, run, hub) = local::on();
        local::passed_setup(&mut rig, &run, PASS_TAIL);
        hub.set_mergeable("UNKNOWN");
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(!has_step(&rig, &run, "gate-failing"));
    }

    fn after_a_conflict((rig, run, hub): (Rig, RunId, Arc<Hub>)) -> (Rig, RunId, Arc<Hub>) {
        rig.step(&run, "gate-failing 1 conflict");
        rig.write(
            &run,
            Event::GateSentBack {
                attempt: 1,
                run_ordinal: 1,
            },
        );
        rig.write(
            &run,
            Event::PrOpened {
                pr: 12,
                url: URL12.into(),
            },
        );
        (rig, run, hub)
    }

    fn started_after_the_pass() -> Flow {
        started_after_the_pass_on(Flow::ci())
    }

    fn started_after_the_pass_on(mut flow: Flow) -> Flow {
        flow.started();
        assert!(has_step(&flow.rig, &flow.run, "gate-passed "));
        flow
    }

    fn builder_is(flow: &mut Flow, state: SessionState) {
        view_at(
            &mut flow.rig,
            &flow.run,
            state,
            Some((1, SessionState::Finished)),
            None,
            1,
        );
    }

    fn conflict_text() -> String {
        messages::merge_conflict_text("main", &[])
    }

    #[test]
    fn a_review_failure_on_record_goes_back_with_the_later_conflict_in_one_message() {
        for start in [started_after_the_pass, started_while_ci_pending] {
            let mut flow = start();
            flow.rig.worker.on_review_state(Ok(ReviewState::Done));
            flow.rig.worker.on_factory_file(Ok(FileRead {
                head: HEAD.into(),
                text: Some(result(10, "open", 1, (1, 0))),
                ..FileRead::default()
            }));
            builder_is(&mut flow, SessionState::Unreachable);
            assert_eq!(flow.go(), GateStep::NotReady);
            assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 review"));
            assert_eq!(sends(&flow.rig), vec![]);

            flow.hub.set_mergeable("CONFLICTING");
            builder_is(&mut flow, SessionState::Idle);
            assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 });
            assert_eq!(sends(&flow.rig).len(), 1);
            let body = last_send_body(&flow.rig);
            assert!(body.contains("F1 | blocker"), "{body}");
            assert!(body.ends_with(&conflict_text()), "{body}");
            assert_eq!(step_count(&flow.rig, &flow.run, "gate-failing "), 1);
            let events = flow.rig.events(&flow.run);
            let tally = Log::read(&events).tally(2);
            assert_eq!(tally.review_rounds, 1);
            assert_eq!(tally.gate_retries, 0);
        }
    }

    #[test]
    fn a_rejected_receipt_on_record_goes_back_with_the_later_conflict_in_one_message() {
        let in_ci = || {
            let (mut rig, run, hub) = on();
            placed(&mut rig, &run, 1);
            idle(&mut rig, &run, 1);
            (rig, run, hub, 1)
        };
        let locally = || {
            let (mut rig, run, hub) = local::on();
            local::passed_setup(&mut rig, &run, PASS_TAIL);
            assert_eq!(go(&rig, &run), GateStep::Running);
            idle(&mut rig, &run, 2);
            (rig, run, hub, 2)
        };
        let cases = [
            (in_ci(), false),
            (locally(), false),
            (in_ci(), true),
            (locally(), true),
        ];
        for ((mut rig, run, hub, k), forgotten) in cases {
            rig.worker.on_factory_file(Ok(receipt(FAILING)));
            rig.worker
                .on_archive(Err(WorkerError::Unreachable("a blip".into())));
            assert_eq!(go(&rig, &run), GateStep::NotReady);
            assert!(has_step(&rig, &run, &format!("gate-receipt-failed {k}")));
            assert_eq!(sends(&rig), vec![]);

            hub.set_mergeable("CONFLICTING");
            if forgotten {
                view_at(&mut rig, &run, SessionState::Unreachable, None, None, 1);
                assert_eq!(go(&rig, &run), GateStep::NotReady);
                assert_eq!(sends(&rig), vec![]);
                hub.set_mergeable("UNKNOWN");
                view_at(&mut rig, &run, SessionState::Idle, None, None, 1);
            }
            assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
            assert_eq!(sends(&rig).len(), 1);
            let body = last_send_body(&rig);
            assert!(body.contains("it breaks"), "{body}");
            assert!(body.ends_with(&conflict_text()), "{body}");
            assert!(has_step(&rig, &run, "gate-failing 1 receipt"));
            assert_eq!(step_count(&rig, &run, "gate-failing "), 1);
        }
    }

    fn stopped_and_owed(rig: &Rig, run: &RunId, gate: u32) {
        assert_eq!(go(rig, run), GateStep::NotReady);
        assert!(has_step(rig, run, "gate-failing 1 conflict"));
        assert!(archived(rig).contains(&gate_ws(gate)));
        assert_eq!(sends(rig), vec![]);
        assert!(!gate_holds_slot(&rig.events(run)));
    }

    #[test]
    fn a_conflict_stops_the_review_at_once_and_waits_only_to_send_the_message() {
        for state in [SessionState::Working, SessionState::Unreachable] {
            let mut flow = started_after_the_pass();
            flow.hub.set_mergeable("CONFLICTING");
            builder_is(&mut flow, state);
            stopped_and_owed(&flow.rig, &flow.run, 1);
            assert_eq!(step_count(&flow.rig, &flow.run, "review-dropped "), 1);

            flow.hub.set_mergeable("UNKNOWN");
            builder_is(&mut flow, SessionState::Idle);
            let step = flow.go();
            sent_back_for_the_conflict(&flow.rig, &flow.run, &flow.hub, &step);
            assert_eq!(step_count(&flow.rig, &flow.run, "review-dropped "), 1);
            assert!(!has_step(&flow.rig, &flow.run, "review-could-not-run"));
        }
    }

    fn review_recorded_as_ended(start: fn() -> Flow, code: i32, saved: bool) -> Flow {
        let mut flow = start();
        let status = if code == 0 { "done" } else { "open" };
        let open = if code == 0 { (0, 0) } else { (1, 0) };
        flow.rig.write(
            &flow.run,
            Event::GateCleanupFailed {
                dir: gate::name(&flow.run, 2),
                error: result(code, status, 1, open),
            },
        );
        flow.rig.step(&flow.run, &format!("gate-ended 2 {code}"));
        if saved {
            let comment = "https://github.com/rawphp/softfac/pull/12#issuecomment-77";
            flow.rig.step(
                &flow.run,
                &format!("review-saved 2 open 1 3 {HEAD} 1 0 0 {comment} F1"),
            );
        }
        assert!(!has_step(&flow.rig, &flow.run, "gate-failing"));
        flow.hub.set_mergeable("CONFLICTING");
        builder_is(&mut flow, SessionState::Idle);
        flow
    }

    fn findings_sent_back_with_the_conflict(flow: &Flow) {
        assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 });
        assert_eq!(step_count(&flow.rig, &flow.run, "gate-failing "), 1);
        assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 review"));
        assert!(!has_step(&flow.rig, &flow.run, "review-dropped"));
        assert_eq!(step_count(&flow.rig, &flow.run, "review-saved "), 1);
        assert_eq!(sends(&flow.rig).len(), 1);
        let body = last_send_body(&flow.rig);
        assert!(body.contains("F1 | blocker"), "{body}");
        assert!(body.ends_with(&conflict_text()), "{body}");
        let tally = Log::read(&flow.rig.events(&flow.run)).tally(2);
        assert_eq!(tally.review_rounds, 1);
        assert_eq!(tally.gate_retries, 0);
    }

    #[test]
    fn open_findings_not_yet_marked_failing_go_back_with_the_conflict_and_spend_a_review_round() {
        for start in [started_after_the_pass, started_while_ci_pending] {
            for saved in [true, false] {
                let flow = review_recorded_as_ended(start, 10, saved);
                findings_sent_back_with_the_conflict(&flow);
            }
        }
    }

    #[test]
    fn open_findings_that_wait_to_be_sent_keep_the_conflict_after_github_forgets_it() {
        let cases: [(fn() -> Flow, SessionState); 3] = [
            (started_after_the_pass, SessionState::Working),
            (started_after_the_pass, SessionState::Unreachable),
            (started_while_ci_pending, SessionState::Unreachable),
        ];
        for (start, state) in cases {
            for saved in [true, false] {
                let mut flow = review_recorded_as_ended(start, 10, saved);
                builder_is(&mut flow, state);
                assert_eq!(flow.go(), GateStep::NotReady);
                assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 review"));
                assert_eq!(sends(&flow.rig), vec![]);

                flow.hub.set_mergeable("UNKNOWN");
                builder_is(&mut flow, SessionState::Idle);
                findings_sent_back_with_the_conflict(&flow);
            }
        }
    }

    #[test]
    fn open_findings_that_spend_the_last_review_round_beside_a_conflict_are_stuck() {
        for start in [started_after_the_pass, started_while_ci_pending] {
            let mut flow = review_recorded_as_ended(start, 10, false);
            flow.rig.config.limits.review_rounds = 1;
            let step = flow.go();
            assert!(matches!(step, GateStep::Stuck { .. }), "{step:?}");
            assert_eq!(stuck_code(&flow.rig, &flow.run), "review-rounds-spent");
            assert!(!has_step(&flow.rig, &flow.run, "gate-failing"));
            assert_eq!(sends(&flow.rig), vec![]);
        }
    }

    #[test]
    fn a_passed_review_not_yet_settled_leaves_the_conflict_to_be_sent_alone() {
        for start in [started_after_the_pass, started_while_ci_pending] {
            let flow = review_recorded_as_ended(start, 0, false);
            let step = flow.go();
            sent_back_for_the_conflict(&flow.rig, &flow.run, &flow.hub, &step);
        }
    }

    #[test]
    fn a_verdict_that_no_longer_counts_leaves_the_conflict_to_be_sent_alone() {
        for start in [started_after_the_pass, started_while_ci_pending] {
            for after in [
                "gate-ended 2 0",
                "review-dropped 2",
                "gate-failing 1 conflict",
            ] {
                let flow = review_recorded_as_ended(start, 10, false);
                flow.rig.step(&flow.run, after);
                let step = flow.go();
                sent_back_for_the_conflict(&flow.rig, &flow.run, &flow.hub, &step);
                assert!(!has_step(&flow.rig, &flow.run, "review-saved"), "{after}");
                assert!(!has_step(&flow.rig, &flow.run, "review-could-not-run"));
            }
        }
    }

    fn reviewed_with_the_checks_read_again() -> Flow {
        reviewed_with_the_checks_read_again_on(Flow::ci(), 1)
    }

    fn reviewed_with_the_checks_read_again_on(flow: Flow, attempt: u32) -> Flow {
        let mut flow = started_while_ci_pending_on(flow, attempt);
        green(&flow.hub);
        flow.rig.worker.on_review_state(Ok(ReviewState::Running));
        assert_eq!(flow.go(), GateStep::Running);
        assert!(has_step(&flow.rig, &flow.run, "gate-passed "));
        pending(&flow.hub);
        assert_eq!(
            flow.finishes(ReviewState::Done, Some(result(0, "done", 1, (0, 0)))),
            GateStep::ChecksPending
        );
        assert!(has_step(
            &flow.rig,
            &flow.run,
            &format!("checks-rereading {attempt} ")
        ));
        flow
    }

    fn reviewed_with_the_archive_to_be_tried_again() -> Flow {
        let mut flow = started_after_the_pass();
        flow.rig
            .worker
            .on_archive(Err(WorkerError::Unreachable("a blip".into())));
        assert_eq!(
            flow.finishes(ReviewState::Done, Some(result(0, "done", 1, (0, 0)))),
            GateStep::NotReady
        );
        assert!(!has_step(&flow.rig, &flow.run, "gate-ready-marked"));
        flow
    }

    const REVIEWED: [fn() -> Flow; 2] = [
        reviewed_with_the_checks_read_again,
        reviewed_with_the_archive_to_be_tried_again,
    ];

    fn conflict_after_the_review_passed(start: fn() -> Flow, state: SessionState) -> Flow {
        let mut flow = start();
        assert!(has_step(&flow.rig, &flow.run, "review-passed "));
        flow.hub.set_mergeable("CONFLICTING");
        builder_is(&mut flow, state);
        assert_eq!(flow.go(), GateStep::NotReady);
        assert_eq!(merge_lines(&flow.rig, &flow.run), [1]);
        assert_eq!(sends(&flow.rig), vec![]);
        flow
    }

    #[test]
    fn a_conflict_found_after_the_review_passed_is_sent_back_after_github_forgets_it() {
        for state in [SessionState::Working, SessionState::Unreachable] {
            for start in REVIEWED {
                let mut flow = conflict_after_the_review_passed(start, state);
                flow.hub.set_mergeable("UNKNOWN");
                green(&flow.hub);
                builder_is(&mut flow, SessionState::Idle);
                let step = flow.go();
                sent_back_for_the_conflict(&flow.rig, &flow.run, &flow.hub, &step);
            }
        }
    }

    #[test]
    fn a_conflict_gone_after_the_review_passed_lets_the_attempt_finish() {
        for state in [SessionState::Working, SessionState::Unreachable] {
            for start in REVIEWED {
                let mut flow = conflict_after_the_review_passed(start, state);
                flow.hub.set_mergeable("MERGEABLE");
                green(&flow.hub);
                builder_is(&mut flow, SessionState::Idle);
                assert_eq!(flow.go(), GateStep::Passed { pr: 12 });
                assert!(!draft(&flow.hub));
                assert_eq!(sends(&flow.rig), vec![]);
                assert!(!has_step(&flow.rig, &flow.run, "gate-failing"));
                assert_eq!(merge_lines(&flow.rig, &flow.run), [1, 0]);
            }
        }
    }

    fn conflict_after_a_local_pass_with_nothing_running(
        state: SessionState,
    ) -> (Rig, RunId, Arc<Hub>) {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        rig.sim.fail("pr ready", 1);
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
        assert!(has_step(&rig, &run, "gate-passed "));

        hub.set_mergeable("CONFLICTING");
        view_at(&mut rig, &run, state, None, None, 1);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert_eq!(merge_lines(&rig, &run), [1]);
        assert!(!has_step(&rig, &run, "gate-failing"));
        assert_eq!(sends(&rig), vec![]);
        (rig, run, hub)
    }

    #[test]
    fn a_conflict_after_a_local_pass_with_nothing_running_is_kept_until_the_builder_is_free() {
        for state in [SessionState::Working, SessionState::Unreachable] {
            let (mut rig, run, hub) = conflict_after_a_local_pass_with_nothing_running(state);
            hub.set_mergeable("UNKNOWN");
            view_at(&mut rig, &run, SessionState::Idle, None, None, 1);
            let step = go(&rig, &run);
            sent_back_for_the_conflict(&rig, &run, &hub, &step);
        }
    }

    #[test]
    fn a_conflict_gone_after_a_local_pass_with_nothing_running_lets_the_attempt_finish() {
        for state in [SessionState::Working, SessionState::Unreachable] {
            let (mut rig, run, hub) = conflict_after_a_local_pass_with_nothing_running(state);
            hub.set_mergeable("MERGEABLE");
            view_at(&mut rig, &run, SessionState::Idle, None, None, 1);
            assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
            assert!(!draft(&hub));
            assert_eq!(sends(&rig), vec![]);
            assert!(!has_step(&rig, &run, "gate-failing"));
        }
    }

    #[test]
    fn a_conflict_that_stops_a_review_whose_gate_session_was_left_is_still_sent_back() {
        let mut flow = started_after_the_pass();
        let left = format!("gate-left 1 {} gone", gate_ws(1).0);
        flow.rig.step(&flow.run, &left);
        flow.hub.set_mergeable("CONFLICTING");
        builder_is(&mut flow, SessionState::Unreachable);
        assert_eq!(flow.go(), GateStep::NotReady);
        assert_eq!(step_count(&flow.rig, &flow.run, "review-dropped "), 1);
        assert_eq!(sends(&flow.rig), vec![]);

        flow.hub.set_mergeable("UNKNOWN");
        builder_is(&mut flow, SessionState::Idle);
        let step = flow.go();
        sent_back_for_the_conflict(&flow.rig, &flow.run, &flow.hub, &step);
        assert!(!has_step(&flow.rig, &flow.run, "review-could-not-run"));
    }

    #[test]
    fn a_conflict_stops_the_acceptance_session_at_once_when_the_builder_is_out_of_reach() {
        let in_ci = || {
            let (mut rig, run, hub) = on();
            placed(&mut rig, &run, 1);
            (rig, run, hub, 1)
        };
        let locally = || {
            let (mut rig, run, hub) = local::on();
            local::passed_setup(&mut rig, &run, PASS_TAIL);
            (rig, run, hub, 2)
        };
        for (mut rig, run, hub, gate) in [in_ci(), locally()] {
            assert_eq!(go(&rig, &run), GateStep::Running);
            let working = Some((gate, SessionState::Working));
            view_at(&mut rig, &run, SessionState::Unreachable, working, None, 1);
            hub.set_mergeable("CONFLICTING");
            stopped_and_owed(&rig, &run, gate);

            hub.set_mergeable("UNKNOWN");
            view_at(&mut rig, &run, SessionState::Idle, None, None, 1);
            let step = go(&rig, &run);
            sent_back_for_the_conflict(&rig, &run, &hub, &step);
        }
    }

    #[test]
    fn a_new_head_pushed_while_the_conflict_waits_to_be_sent_is_gated_in_its_place() {
        gated_in_place_of_the_conflict(started_after_the_pass());
    }

    #[test]
    fn a_new_head_pushed_while_a_lone_conflict_waits_does_not_end_a_run_with_no_gate_retries() {
        let mut flow = started_after_the_pass();
        flow.rig.config.limits.gate_retries = 0;
        gated_in_place_of_the_conflict(flow);
    }

    fn gated_in_place_of_the_conflict(mut flow: Flow) {
        flow.hub.set_mergeable("CONFLICTING");
        builder_is(&mut flow, SessionState::Working);
        stopped_and_owed(&flow.rig, &flow.run, 1);

        flow.hub.set_mergeable("MERGEABLE");
        flow.hub.set_head(MOVED);
        done_again(&mut flow.rig, &flow.run, 2);
        for _ in 0..3 {
            flow.go();
        }
        assert_eq!(sends(&flow.rig), vec![]);
        assert_eq!(step_count(&flow.rig, &flow.run, "gate-failing "), 1);
        let events = flow.rig.events(&flow.run);
        assert!(
            Log::read(&events).is_ci(2),
            "{:?}",
            flow.rig.steps(&flow.run)
        );
    }

    fn moved_off_the_recorded_conflict(mut rig: Rig, run: &RunId, hub: &Hub) {
        rig.config.limits.gate_retries = 0;
        hub.set_mergeable("MERGEABLE");
        hub.set_head(MOVED);
        done_again(&mut rig, run, 2);
        rig.worker.on_create(Ok(gate_ws(2)));
        for _ in 0..3 {
            let step = go(&rig, run);
            assert!(!matches!(step, GateStep::Stuck { .. }), "{step:?}");
        }
        assert!(has_step(&rig, run, "gate-head-moved 1 "));
        assert!(!has_step(&rig, run, "gate-failing"));
        assert_eq!(sends(&rig), vec![]);
        let log = Log::read(&rig.events(run));
        assert_eq!(log.max_attempt, 2, "{:?}", rig.steps(run));
        assert_eq!(log.tally(2).gate_retries, 0);
    }

    #[test]
    fn a_new_head_after_a_conflict_recorded_while_ci_ran_is_gated_with_no_gate_retries() {
        let (rig, run, hub) = conflict_recorded_while_ci_runs();
        moved_off_the_recorded_conflict(rig, &run, &hub);
    }

    #[test]
    fn a_new_head_after_a_conflict_that_followed_the_review_is_gated_with_no_gate_retries() {
        for state in [SessionState::Working, SessionState::Unreachable] {
            for start in REVIEWED {
                let flow = conflict_after_the_review_passed(start, state);
                moved_off_the_recorded_conflict(flow.rig, &flow.run, &flow.hub);
            }
        }
    }

    #[test]
    fn a_new_head_after_a_conflict_that_followed_a_local_pass_is_gated_with_no_gate_retries() {
        for state in [SessionState::Working, SessionState::Unreachable] {
            let (rig, run, hub) = conflict_after_a_local_pass_with_nothing_running(state);
            moved_off_the_recorded_conflict(rig, &run, &hub);
        }
    }

    #[test]
    fn a_new_head_after_a_receipt_failed_beside_a_conflict_spends_a_gate_retry() {
        let (mut rig, run, hub) = on();
        placed(&mut rig, &run, 1);
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(receipt(FAILING)));
        rig.worker
            .on_archive(Err(WorkerError::Unreachable("a blip".into())));
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        hub.set_mergeable("CONFLICTING");
        view_at(&mut rig, &run, SessionState::Unreachable, None, None, 1);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert_eq!(merge_lines(&rig, &run), [1]);
        assert!(!has_step(&rig, &run, "gate-failing"));
        rig.step(&run, &format!("gate-head-moved 1 {MOVED}"));
        assert_eq!(Log::read(&rig.events(&run)).tally(2).gate_retries, 1);
    }

    fn moved_off_attempt_spends_a_gate_retry(
        attempt: u32,
        start: impl Fn() -> (Rig, RunId, Arc<Hub>),
    ) {
        for retries in [0, 1] {
            let (mut rig, run, hub) = start();
            rig.config.limits.gate_retries = retries;
            hub.set_mergeable("MERGEABLE");
            hub.set_head(MOVED);
            done_again(&mut rig, &run, 2);
            let step = go(&rig, &run);
            assert!(has_step(&rig, &run, &format!("gate-head-moved {attempt} ")));
            if retries == 0 {
                assert!(matches!(step, GateStep::Stuck { .. }), "{step:?}");
                assert_eq!(stuck_code(&rig, &run), "head-kept-moving");
            } else {
                assert!(!matches!(step, GateStep::Stuck { .. }), "{step:?}");
            }
            let tally = Log::read(&rig.events(&run)).tally(attempt + 1);
            assert_eq!(tally.gate_retries, 1);
        }
    }

    #[test]
    fn a_new_head_after_a_second_conflict_in_a_row_spends_a_gate_retry() {
        moved_off_attempt_spends_a_gate_retry(2, || {
            conflict_recorded_while_ci_runs_on(after_a_conflict(on()))
        });
    }

    fn reviewed_in_its_own_workspace() -> Flow {
        let mut flow = Flow::ci();
        flow.accepted();
        let machine = machine().0;
        let workspace = uuid::Uuid::from_u128(0xc02);
        for step in [
            format!("review-requested 1 2 {HEAD} {machine}"),
            format!("gate-created 2 {workspace}"),
        ] {
            flow.rig.step(&flow.run, &step);
        }
        flow
    }

    #[test]
    fn a_new_head_after_open_findings_wait_beside_a_conflict_spends_a_gate_retry() {
        for saved in [true, false] {
            moved_off_attempt_spends_a_gate_retry(1, || {
                let flow = review_recorded_as_ended(reviewed_in_its_own_workspace, 10, saved);
                flow.rig
                    .worker
                    .on_archive(Err(WorkerError::Unreachable("a blip".into())));
                assert_eq!(flow.go(), GateStep::NotReady);
                assert_eq!(merge_lines(&flow.rig, &flow.run), [1]);
                assert!(!has_step(&flow.rig, &flow.run, "gate-failing"));
                (flow.rig, flow.run, flow.hub)
            });
        }
    }

    fn sent_back_after_the_archive_wait(rig: &Rig, run: &RunId, hub: &Hub) {
        rig.worker
            .on_archive(Err(WorkerError::Unreachable("a blip".into())));
        hub.set_mergeable("CONFLICTING");
        assert_eq!(go(rig, run), GateStep::NotReady);
        assert!(has_step(rig, run, "gate-failing 1 conflict"));
        assert_eq!(sends(rig), vec![]);

        hub.set_mergeable("UNKNOWN");
        let step = go(rig, run);
        sent_back_for_the_conflict(rig, run, hub, &step);
        assert!(!has_step(rig, run, "review-could-not-run"));
    }

    #[test]
    fn a_conflict_waiting_for_the_archive_is_sent_back_when_github_no_longer_knows() {
        for start in [started_after_the_pass, started_while_ci_pending] {
            let flow = start();
            sent_back_after_the_archive_wait(&flow.rig, &flow.run, &flow.hub);
        }

        let (mut rig, run, hub) = on();
        placed(&mut rig, &run, 1);
        assert_eq!(go(&rig, &run), GateStep::Running);
        sent_back_after_the_archive_wait(&rig, &run, &hub);

        let (mut rig, run, hub) = local::on();
        local::passed_setup(&mut rig, &run, PASS_TAIL);
        assert_eq!(go(&rig, &run), GateStep::Running);
        sent_back_after_the_archive_wait(&rig, &run, &hub);
    }

    #[test]
    fn a_conflict_with_no_gate_retries_left_is_stuck_and_owes_no_message() {
        let mut flow = started_after_the_pass_on(Flow::ci_on(after_a_conflict(on())));
        flow.rig.config.limits.gate_retries = 0;
        flow.hub.set_mergeable("CONFLICTING");
        let step = flow.go();
        assert!(matches!(step, GateStep::Stuck { .. }), "{step:?}");
        assert!(!has_step(&flow.rig, &flow.run, "gate-failing 2"));
        assert_eq!(sends(&flow.rig), vec![]);
    }

    fn stuck_on_the_conflict(rig: &Rig, run: &RunId, hub: &Hub, step: &GateStep) {
        assert!(matches!(step, GateStep::Stuck { .. }), "{step:?}");
        assert_eq!(stuck_code(rig, run), "gate-retries-used-up");
        assert_eq!(step_count(rig, run, "gate-failing 1 conflict"), 1);
        assert_eq!(step_count(rig, run, "gate-failing "), 1);
        assert!(!has_step(rig, run, "gate-ready-marked"));
        assert_eq!(sends(rig), vec![]);
        assert!(draft(hub));
    }

    #[test]
    fn a_conflict_with_no_gate_retries_left_is_stuck_after_a_wait_in_which_github_forgets_it() {
        for start in [
            started_after_the_pass_on,
            |flow| started_while_ci_pending_on(flow, 2),
            |flow| reviewed_with_the_checks_read_again_on(flow, 2),
        ] {
            let mut flow = start(Flow::ci_on(after_a_conflict(on())));
            flow.rig.config.limits.gate_retries = 0;
            flow.rig
                .worker
                .on_archive(Err(WorkerError::Unreachable("a blip".into())));
            flow.hub.set_mergeable("CONFLICTING");
            assert_eq!(flow.go(), GateStep::NotReady);

            flow.hub.set_mergeable("UNKNOWN");
            green(&flow.hub);
            let step = flow.go();
            stuck_on_the_conflict(&flow.rig, &flow.run, &flow.hub, &step);
        }
    }

    #[test]
    fn a_conflict_with_no_gate_retries_left_is_stuck_after_a_read_that_failed() {
        let (mut rig, run, hub) = after_a_conflict(built());
        place(&mut rig, &run, 1, 1);
        rig.sim.fail("pr ready", 1);
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
        assert!(has_step(&rig, &run, "gate-passed "));

        rig.config.limits.gate_retries = 0;
        hub.set_mergeable("CONFLICTING");
        hub.fail("/contents/", 1);
        assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
        assert!(!has_step(&rig, &run, "stuck"));

        hub.set_mergeable("UNKNOWN");
        let step = go(&rig, &run);
        stuck_on_the_conflict(&rig, &run, &hub, &step);
    }

    #[test]
    fn a_conflict_while_ci_runs_with_no_review_is_sent_back_after_github_forgets_it() {
        let (mut rig, run, hub) = on();
        rig.config.review_gate = false;
        pending(&hub);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        assert!(has_step(&rig, &run, "ci-waiting 1 "));

        hub.set_mergeable("CONFLICTING");
        view_at(&mut rig, &run, SessionState::Unreachable, None, None, 1);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert_eq!(sends(&rig), vec![]);

        hub.set_mergeable("UNKNOWN");
        green(&hub);
        view_at(&mut rig, &run, SessionState::Idle, None, None, 1);
        let step = go(&rig, &run);
        sent_back_for_the_conflict(&rig, &run, &hub, &step);
        assert!(!has_step(&rig, &run, "gate-passed"));
    }

    fn conflict_recorded_while_ci_runs() -> (Rig, RunId, Arc<Hub>) {
        conflict_recorded_while_ci_runs_on(on())
    }

    fn conflict_recorded_while_ci_runs_on(
        (mut rig, run, hub): (Rig, RunId, Arc<Hub>),
    ) -> (Rig, RunId, Arc<Hub>) {
        let failing = step_count(&rig, &run, "gate-failing ");
        rig.config.review_gate = false;
        pending(&hub);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        hub.set_mergeable("CONFLICTING");
        view_at(&mut rig, &run, SessionState::Unreachable, None, None, 1);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert_eq!(merge_lines(&rig, &run), [1]);
        assert_eq!(step_count(&rig, &run, "gate-failing "), failing);
        (rig, run, hub)
    }

    fn merge_lines(rig: &Rig, run: &RunId) -> Vec<i64> {
        Log::read(&rig.events(run))
            .lines
            .iter()
            .filter(|(_, command, _)| command == MERGE_COMMAND)
            .map(|(_, _, code)| *code)
            .collect()
    }

    #[test]
    fn a_conflict_gone_while_ci_runs_lets_the_attempt_pass() {
        for retries in [3, 0] {
            let (mut rig, run, hub) = conflict_recorded_while_ci_runs();
            rig.config.limits.gate_retries = retries;
            hub.set_mergeable("MERGEABLE");
            green(&hub);
            view_at(&mut rig, &run, SessionState::Idle, None, None, 1);
            assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
            assert!(!has_step(&rig, &run, "gate-failing"));
            assert_eq!(sends(&rig), vec![]);
        }
    }

    #[test]
    fn a_conflict_known_to_be_gone_is_not_sent_back_when_github_forgets_the_state() {
        let (mut rig, run, hub) = conflict_recorded_while_ci_runs();
        hub.set_mergeable("MERGEABLE");
        view_at(&mut rig, &run, SessionState::Idle, None, None, 1);
        for _ in 0..2 {
            assert_eq!(go(&rig, &run), GateStep::ChecksPending);
            assert_eq!(merge_lines(&rig, &run), [1, 0]);
        }
        hub.set_mergeable("UNKNOWN");
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        green(&hub);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(sends(&rig), vec![]);
    }

    #[test]
    fn a_conflict_that_comes_back_is_recorded_again_and_sent_back() {
        let (mut rig, run, hub) = conflict_recorded_while_ci_runs();
        hub.set_mergeable("MERGEABLE");
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        hub.set_mergeable("CONFLICTING");
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert_eq!(merge_lines(&rig, &run), [1, 0, 1]);
        hub.set_mergeable("UNKNOWN");
        green(&hub);
        view_at(&mut rig, &run, SessionState::Idle, None, None, 1);
        let step = go(&rig, &run);
        sent_back_for_the_conflict(&rig, &run, &hub, &step);
    }

    #[test]
    fn a_conflict_gone_before_the_local_session_started_leaves_the_results_as_they_ran() {
        let (mut rig, run, hub) = local::on();
        rig.config.limits.gate_retries = 0;
        rig.worker.on_create(Ok(gate_ws(1)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        local::show_local(&mut rig, &run, &[exited(1, 0)], None);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        hub.set_mergeable("CONFLICTING");
        hub.fail("/contents/", 1);
        assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
        assert_eq!(merge_lines(&rig, &run), [1]);
        assert!(!has_step(&rig, &run, "stuck"));

        hub.set_mergeable("MERGEABLE");
        rig.worker.on_create(Ok(gate_ws(2)));
        rig.worker.on_start_session(Ok(gsession(2)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        idle(&mut rig, &run, 2);
        rig.worker.on_factory_file(Ok(receipt(PASSING)));
        go(&rig, &run);
        let pass = read_progress(&rig.events(&run)).pass.unwrap();
        let ran: Vec<String> = commands_ran(&pass)
            .into_iter()
            .map(|result| result.command)
            .collect();
        assert_eq!(ran, rig.config.gate);
    }

    #[test]
    fn a_review_failure_goes_back_without_a_conflict_that_is_gone() {
        for start in [started_after_the_pass, started_while_ci_pending] {
            let mut flow = review_recorded_as_ended(start, 10, true);
            builder_is(&mut flow, SessionState::Unreachable);
            assert_eq!(flow.go(), GateStep::NotReady);
            assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 review"));

            flow.hub.set_mergeable("MERGEABLE");
            builder_is(&mut flow, SessionState::Idle);
            assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 });
            assert_eq!(sends(&flow.rig).len(), 1);
            let body = last_send_body(&flow.rig);
            assert!(body.contains("F1 | blocker"), "{body}");
            assert!(!body.contains(&conflict_text()), "{body}");
        }
    }

    #[test]
    fn a_rejected_receipt_goes_back_without_a_conflict_that_is_gone() {
        let (mut rig, run, hub) = on();
        placed(&mut rig, &run, 1);
        idle(&mut rig, &run, 1);
        rig.worker.on_factory_file(Ok(receipt(FAILING)));
        rig.worker
            .on_archive(Err(WorkerError::Unreachable("a blip".into())));
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        hub.set_mergeable("CONFLICTING");
        view_at(&mut rig, &run, SessionState::Unreachable, None, None, 1);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert_eq!(merge_lines(&rig, &run), [1]);

        hub.set_mergeable("MERGEABLE");
        view_at(&mut rig, &run, SessionState::Idle, None, None, 1);
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        let body = last_send_body(&rig);
        assert!(body.contains("it breaks"), "{body}");
        assert!(!body.contains(&conflict_text()), "{body}");
        assert!(has_step(&rig, &run, "gate-failing 1 receipt"));
    }

    #[test]
    fn a_conflict_that_stopped_work_is_sent_back_even_when_it_is_gone() {
        for start in [started_after_the_pass, started_while_ci_pending] {
            let mut flow = start();
            flow.hub.set_mergeable("CONFLICTING");
            builder_is(&mut flow, SessionState::Unreachable);
            assert_eq!(flow.go(), GateStep::NotReady);
            assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 conflict"));

            flow.hub.set_mergeable("MERGEABLE");
            green(&flow.hub);
            builder_is(&mut flow, SessionState::Idle);
            let step = flow.go();
            sent_back_for_the_conflict(&flow.rig, &flow.run, &flow.hub, &step);
            assert!(!has_step(&flow.rig, &flow.run, "review-could-not-run"));
        }
    }

    #[test]
    fn a_conflict_that_freed_the_session_before_the_review_is_sent_back_even_when_it_is_gone() {
        let mut flow = Flow::ci();
        pending(&flow.hub);
        placed(&mut flow.rig, &flow.run, 1);
        idle(&mut flow.rig, &flow.run, 1);
        flow.rig.worker.on_factory_file(Ok(receipt(PASSING)));
        assert_eq!(flow.go(), GateStep::NotReady);
        assert!(has_step(&flow.rig, &flow.run, "gate-receipt-passed 1"));
        assert!(!has_step(&flow.rig, &flow.run, "review-session-requested"));

        flow.hub.set_mergeable("CONFLICTING");
        view_at(
            &mut flow.rig,
            &flow.run,
            SessionState::Unreachable,
            Some((1, SessionState::Idle)),
            None,
            1,
        );
        assert_eq!(flow.go(), GateStep::NotReady);
        assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 conflict"));
        assert!(archived(&flow.rig).contains(&gate_ws(1)));
        assert_eq!(sends(&flow.rig), vec![]);

        flow.hub.set_mergeable("MERGEABLE");
        green(&flow.hub);
        builder_is(&mut flow, SessionState::Idle);
        let step = flow.go();
        sent_back_for_the_conflict(&flow.rig, &flow.run, &flow.hub, &step);
        assert!(!has_step(&flow.rig, &flow.run, "review-could-not-run"));
    }

    #[test]
    fn a_conflict_that_stopped_work_with_no_gate_retries_left_is_stuck_even_when_it_is_gone() {
        let blip = |rig: &Rig| {
            rig.worker
                .on_archive(Err(WorkerError::Unreachable("a blip".into())));
        };
        for start in [started_after_the_pass_on, |flow| {
            started_while_ci_pending_on(flow, 2)
        }] {
            let mut flow = start(Flow::ci_on(after_a_conflict(on())));
            flow.rig.config.limits.gate_retries = 0;
            blip(&flow.rig);
            flow.hub.set_mergeable("CONFLICTING");
            assert_eq!(flow.go(), GateStep::NotReady);
            assert!(has_step(&flow.rig, &flow.run, "review-dropped "));

            flow.hub.set_mergeable("MERGEABLE");
            green(&flow.hub);
            let step = flow.go();
            stuck_on_the_conflict(&flow.rig, &flow.run, &flow.hub, &step);
        }

        let in_ci = || {
            let (mut rig, run, hub) = after_a_conflict(on());
            placed(&mut rig, &run, 1);
            (rig, run, hub)
        };
        let locally = || {
            let (mut rig, run, hub) = after_a_conflict(local::on());
            local::passed_setup(&mut rig, &run, PASS_TAIL);
            (rig, run, hub)
        };
        for (mut rig, run, hub) in [in_ci(), locally()] {
            assert_eq!(go(&rig, &run), GateStep::Running);
            rig.config.limits.gate_retries = 0;
            blip(&rig);
            hub.set_mergeable("CONFLICTING");
            assert_eq!(go(&rig, &run), GateStep::NotReady);

            hub.set_mergeable("MERGEABLE");
            let step = go(&rig, &run);
            stuck_on_the_conflict(&rig, &run, &hub, &step);
        }
    }

    #[test]
    fn a_conflict_that_is_gone_leaves_a_session_that_could_not_run_to_be_started_again() {
        let (mut rig, run, hub) = on();
        rig.worker.on_create(Ok(gate_ws(1)));
        rig.worker
            .on_start_session(Err(WorkerError::Failed("refused".into())));
        assert!(matches!(go(&rig, &run), GateStep::BackingOff { .. }));
        assert_eq!(step_count(&rig, &run, "gate-could-not-run "), 1);
        hub.set_mergeable("CONFLICTING");
        view_at(&mut rig, &run, SessionState::Unreachable, None, None, 1);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert_eq!(merge_lines(&rig, &run), [1]);

        hub.set_mergeable("MERGEABLE");
        view_at(&mut rig, &run, SessionState::Idle, None, None, 1);
        rig.worker.on_create(Ok(gate_ws(2)));
        rig.worker.on_start_session(Ok(gsession(2)));
        for _ in 0..10 {
            go(&rig, &run);
        }
        assert!(has_step(&rig, &run, "gate-session-requested 1 2"));
        assert!(!has_step(&rig, &run, "gate-failing"));
        assert_eq!(sends(&rig), vec![]);
    }

    #[test]
    fn a_conflict_that_left_the_acceptance_session_behind_is_sent_back_even_when_it_is_gone() {
        let (mut rig, run, hub) = on();
        placed(&mut rig, &run, 1);
        assert_eq!(go(&rig, &run), GateStep::Running);
        rig.write(
            &run,
            Event::GateCommand {
                attempt: 1,
                command: MERGE_COMMAND.into(),
                exit_code: 1,
                duration_ms: 0,
            },
        );
        rig.step(&run, &format!("gate-left 1 {} gone", gate_ws(1).0));

        hub.set_mergeable("MERGEABLE");
        view_at(&mut rig, &run, SessionState::Idle, None, None, 1);
        let step = go(&rig, &run);
        sent_back_for_the_conflict(&rig, &run, &hub, &step);
    }

    #[test]
    fn a_failed_check_on_record_is_not_taken_for_a_conflict() {
        let (mut rig, run, hub) = on();
        rig.config.review_gate = false;
        pending(&hub);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        rig.write(
            &run,
            Event::GateCommand {
                attempt: 1,
                command: "test".into(),
                exit_code: 1,
                duration_ms: 0,
            },
        );
        red(&hub);
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert!(has_step(&rig, &run, "gate-failing 1 checks"));
        assert!(!last_send_body(&rig).contains(&conflict_text()));
    }

    #[test]
    fn a_conflict_gone_before_the_attempt_was_gated_does_not_fail_its_gate() {
        let (mut rig, run, hub) = on();
        rig.config.review_gate = false;
        green(&hub);
        hub.set_mergeable("CONFLICTING");
        view_at(&mut rig, &run, SessionState::Unreachable, None, None, 1);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        hub.set_mergeable("MERGEABLE");
        view_at(&mut rig, &run, SessionState::Idle, None, None, 1);
        pending(&hub);
        assert_eq!(go(&rig, &run), GateStep::ChecksPending);
        green(&hub);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert!(!has_step(&rig, &run, "gate-failing"));
        assert_eq!(sends(&rig), vec![]);

        let (mut rig, run, hub) = built();
        hub.set_mergeable("CONFLICTING");
        view_at(&mut rig, &run, SessionState::Unreachable, None, None, 1);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        hub.set_mergeable("MERGEABLE");
        show(&mut rig, &run, SessionState::Idle, 1, &[]);
        place(&mut rig, &run, 1, 1);
        let step = ends(&mut rig, &run, 1, 1, 0, PASS_TAIL);
        assert_eq!(step, GateStep::Passed { pr: 12 });
        assert!(!has_step(&rig, &run, "gate-failing"));
        assert_eq!(sends(&rig), vec![]);
    }

    fn checks_recorded(rig: &Rig, run: &RunId, test: &str, reason: &'static str) {
        let read = |name: &str, state: &str, conclusion: Option<&str>| CheckRead {
            name: name.into(),
            state: state.into(),
            conclusion: conclusion.map(Into::into),
            url: None,
        };
        let failed = (test == "failed").then_some("failure");
        rig.ctx()
            .record(
                run,
                Event::ChecksRead {
                    sha: HEAD.into(),
                    checks: vec![
                        read("lint", "passed", Some("success")),
                        read("test", test, failed),
                    ],
                },
                &Cause::new(CauseStep::Gate, reason).attempt(1),
            )
            .unwrap();
    }

    fn decided(rig: &Rig, run: &RunId, failed: bool) {
        if failed {
            checks_recorded(rig, run, "failed", "required-checks-failed");
        } else {
            checks_recorded(rig, run, "missing", causes::CHECKS_TIMED_OUT);
        }
    }

    fn the_check_decision_stands(rig: &Rig, run: &RunId, failed: bool) {
        let step = go(rig, run);
        assert!(!has_step(rig, run, "gate-failing 1 conflict"));
        if failed {
            assert_eq!(step, GateStep::SentBack { attempt: 1 });
            assert!(has_step(rig, run, "gate-failing 1 checks"));
        } else {
            assert_stuck(
                rig,
                run,
                &step,
                "checks-timed-out",
                "a required check was not reported within 30 minutes",
            );
        }
    }

    #[test]
    fn a_check_decision_recorded_while_waiting_for_ci_is_not_replaced_by_a_conflict() {
        for failed in [true, false] {
            let (mut rig, run, hub) = on();
            placed(&mut rig, &run, 1);
            decided(&rig, &run, failed);
            hub.set_mergeable("CONFLICTING");
            assert_eq!(go(&rig, &run), GateStep::Running);
            assert!(!has_step(&rig, &run, "gate-failing"));
            idle(&mut rig, &run, 1);
            rig.worker.on_factory_file(Ok(receipt(PASSING)));
            the_check_decision_stands(&rig, &run, failed);
        }
    }

    #[test]
    fn a_check_decision_recorded_after_the_pass_is_not_replaced_by_a_conflict() {
        for failed in [true, false] {
            let (mut rig, run, hub) = built();
            rig.config.required_checks = vec!["lint".into(), "test".into()];
            assert_eq!(gated(&mut rig, &run, 0, PASS_TAIL), GateStep::ChecksPending);
            decided(&rig, &run, failed);
            hub.set_mergeable("CONFLICTING");
            the_check_decision_stands(&rig, &run, failed);
        }
    }

    mod with_its_base_merged {
        use super::*;
        use crate::workspaces::BaseMerge;

        const LEFT: &str = "src/lib.rs";

        fn left_in_progress(rig: &Rig) {
            rig.worker.on_merge_base(Ok(BaseMerge::InProgress {
                paths: vec![LEFT.into()],
            }));
        }

        fn merged_once_then_told_last(rig: &Rig, failure: &str) {
            let merges = rig.worker.base_merges();
            assert_eq!(merges.len(), 1, "{merges:?}");
            assert_eq!((merges[0].1, merges[0].2.as_str()), (workspace(), "main"));
            let sent = rig
                .worker
                .calls()
                .iter()
                .position(|call| matches!(call, Call::Send { .. }))
                .expect("a message was sent");
            assert!(merges[0].0 <= sent, "{merges:?} {sent}");
            assert_eq!(sends(rig).len(), 1);
            let body = last_send_body(rig);
            let note = messages::base_merge_in_progress("main", &[LEFT.into()]);
            let before = body.strip_suffix(&note).unwrap_or_else(|| panic!("{body}"));
            assert!(before.trim_end().ends_with(&conflict_text()), "{body}");
            assert!(before.contains(failure), "{body}");
        }

        fn receipt_recorded_as_failed() -> (Rig, RunId, Arc<Hub>) {
            let (mut rig, run, hub) = on();
            placed(&mut rig, &run, 1);
            idle(&mut rig, &run, 1);
            rig.worker.on_factory_file(Ok(receipt(FAILING)));
            rig.worker
                .on_archive(Err(WorkerError::Unreachable("a blip".into())));
            assert_eq!(go(&rig, &run), GateStep::NotReady);
            (rig, run, hub)
        }

        #[test]
        fn a_review_sent_back_while_a_conflict_stands_has_its_base_merged_first() {
            for start in [started_after_the_pass, started_while_ci_pending] {
                let flow = review_recorded_as_ended(start, 10, true);
                left_in_progress(&flow.rig);
                assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 });
                assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 review"));
                merged_once_then_told_last(&flow.rig, "F1 | blocker");
            }
        }

        #[test]
        fn a_receipt_sent_back_while_a_conflict_stands_has_its_base_merged_first() {
            let (rig, run, hub) = receipt_recorded_as_failed();
            hub.set_mergeable("CONFLICTING");
            left_in_progress(&rig);
            assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
            assert!(has_step(&rig, &run, "gate-failing 1 receipt"));
            merged_once_then_told_last(&rig, "it breaks");
        }

        #[test]
        fn a_review_or_a_receipt_sent_back_with_no_conflict_merges_nothing() {
            let mut flow = review_recorded_as_ended(started_after_the_pass, 10, true);
            flow.hub.set_mergeable("MERGEABLE");
            builder_is(&mut flow, SessionState::Idle);
            assert_eq!(flow.go(), GateStep::SentBack { attempt: 1 });
            assert!(has_step(&flow.rig, &flow.run, "gate-failing 1 review"));
            assert_eq!(flow.rig.worker.base_merges(), vec![]);

            let (rig, run, _hub) = receipt_recorded_as_failed();
            assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
            assert!(has_step(&rig, &run, "gate-failing 1 receipt"));
            assert_eq!(rig.worker.base_merges(), vec![]);
        }
    }
}

mod ci_rerun {
    use super::gate_session_in_ci::{
        PASSING, green, gsession, idle, on, placed, receipt, red, view,
    };
    use super::gate_session_retries_writes_and_waits::stuck_code;
    use super::gate_session_review::done_again;
    use super::*;
    use crate::factory::github::read::ACTIONS_APP_ID;

    fn first(name: &str) -> String {
        format!("https://github.com/{REPO}/actions/runs/77/job/{name}")
    }

    fn check_reads(hub: &Hub) -> usize {
        hub.reads()
            .iter()
            .filter(|read| read.contains("check-runs"))
            .count()
    }

    fn red_on_its_first_attempt(hub: &Hub) {
        hub.set_run_pages(
            HEAD,
            &[
                ("lint", "completed", Some("success"), &first("500")),
                ("test", "completed", Some("failure"), &first("501")),
            ],
        );
        hub.answer(
            &format!("repos/{REPO}/actions/jobs/501"),
            json!({"status": "completed", "run_attempt": 1}),
        );
    }

    fn run_on(hub: &Hub, status: &str, run_attempt: u64) {
        hub.answer(
            &format!("repos/{REPO}/actions/runs/77"),
            json!({"status": status, "run_attempt": run_attempt}),
        );
    }

    fn rerun_queued(hub: &Hub) {
        hub.set_runs(
            HEAD,
            &[
                ("lint", "completed", Some("success"), ACTIONS_APP_ID),
                ("test", "queued", None, ACTIONS_APP_ID),
            ],
        );
    }

    fn received(rig: &mut Rig, run: &RunId) {
        placed(rig, run, 1);
        idle(rig, run, 1);
        rig.worker.on_factory_file(Ok(receipt(PASSING)));
    }

    fn sent_back_red() -> (Rig, RunId, Arc<Hub>) {
        let (mut rig, run, hub) = on();
        hub.set_tip(BRANCH, HEAD);
        received(&mut rig, &run);
        red(&hub);
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        (rig, run, hub)
    }

    fn reported_again(rig: &mut Rig, run: &RunId) {
        done_again(rig, run, 2);
        rig.worker.on_create(Ok(gate_ws(2)));
        rig.worker.on_start_session(Ok(gsession(2)));
    }

    #[test]
    fn red_then_a_later_attempt_in_progress_then_green_waits_and_passes() {
        let (mut rig, run, hub) = on();
        hub.set_tip(BRANCH, HEAD);
        received(&mut rig, &run);
        red_on_its_first_attempt(&hub);
        run_on(&hub, "in_progress", 2);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert!(!has_step(&rig, &run, "gate-failing"));
        assert!(!has_step(&rig, &run, "gate-passed"));
        green(&hub);
        go(&rig, &run);
        assert!(has_step(&rig, &run, "gate-passed"));
        assert!(!has_step(&rig, &run, "gate-failing"));
    }

    #[test]
    fn red_on_a_run_with_no_later_attempt_is_sent_back() {
        let (mut rig, run, hub) = on();
        received(&mut rig, &run);
        red_on_its_first_attempt(&hub);
        run_on(&hub, "completed", 1);
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert!(has_step(&rig, &run, "gate-failing 1 checks"));
    }

    #[test]
    fn red_then_the_same_commit_then_green_on_the_reread_is_gated_again() {
        let (mut rig, run, hub) = sent_back_red();
        green(&hub);
        let before = check_reads(&hub);
        reported_again(&mut rig, &run);
        let step = go(&rig, &run);
        assert!(!matches!(step, GateStep::Stuck { .. }), "{step:?}");
        assert!(check_reads(&hub) > before, "{:?}", hub.reads());
        assert_ne!(rig.events(&run).last().unwrap().event, "finished");
        view(
            &mut rig,
            &run,
            SessionState::Idle,
            Some((2, SessionState::Idle)),
            None,
        );
        rig.worker.on_factory_file(Ok(receipt(PASSING)));
        go(&rig, &run);
        assert!(has_step(&rig, &run, "gate-passed"));
    }

    #[test]
    fn red_then_the_same_commit_while_the_rerun_is_queued_is_gated_again() {
        let (mut rig, run, hub) = sent_back_red();
        rerun_queued(&hub);
        reported_again(&mut rig, &run);
        let step = go(&rig, &run);
        assert!(!matches!(step, GateStep::Stuck { .. }), "{step:?}");
        assert_ne!(rig.events(&run).last().unwrap().event, "finished");
    }

    #[test]
    fn red_and_still_red_on_the_same_commit_sticks_gate_no_change_after_reading_again() {
        let (mut rig, run, hub) = sent_back_red();
        let before = check_reads(&hub);
        reported_again(&mut rig, &run);
        assert!(matches!(go(&rig, &run), GateStep::Stuck { .. }));
        assert_eq!(stuck_code(&rig, &run), "gate-no-change");
        assert!(check_reads(&hub) > before, "{:?}", hub.reads());
    }

    #[test]
    fn a_reread_that_cannot_be_read_is_asked_again_next_pass() {
        let (mut rig, run, hub) = sent_back_red();
        reported_again(&mut rig, &run);
        hub.fail("check-runs", 1);
        assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
        assert_ne!(rig.events(&run).last().unwrap().event, "finished");
        green(&hub);
        let step = go(&rig, &run);
        assert!(!matches!(step, GateStep::Stuck { .. }), "{step:?}");
    }
}

mod review_posted_on_github {
    use super::review_session::{Flow, result};
    use super::*;
    use crate::factory::github::{NoPoster, Poster};
    use crate::factory::worker::ReviewState;

    const BOT: &str = "softfac-app[bot]";
    const OTHER_HEAD: &str = "fedcba9876543210fedcba9876543210fedcba98";

    fn done(flow: &mut Flow) -> GateStep {
        flow.finishes(ReviewState::Done, Some(result(0, "done", 1, (0, 0))))
    }

    fn refused(flow: &Flow, why: &str) {
        let steps = flow.rig.steps(&flow.run);
        assert_eq!(
            steps
                .iter()
                .filter(|step| step.starts_with("review-could-not-run ")
                    && step.contains("GitHub does not show review-gate's 5/5 on this head")
                    && step.contains(why))
                .count(),
            1,
            "{steps:?}"
        );
        assert!(flow.hub.lock().pulls[&12].draft);
        assert!(!has_step(&flow.rig, &flow.run, "review-passed "));
        assert_eq!(
            step_count(&flow.rig, &flow.run, "review-saved 2 done 1 5 "),
            1
        );
        assert!(!flow.rig.sim.labels().iter().any(|l| l == "factory:pr-open"));
    }

    fn poster(flow: &mut Flow, answer: fn() -> Result<Poster, NoPoster>) {
        flow.rig.tracker = Hiding::new(flow.hub.clone(), Arc::new(|text: &str| text.to_string()))
            .with_poster(Arc::new(answer));
    }

    #[test]
    fn a_forged_5_of_5_file_with_no_comment_on_github_could_not_run_and_leaves_the_pr_draft() {
        let mut flow = Flow::ci();
        flow.forges();
        flow.started();
        let step = done(&mut flow);
        assert_ne!(step, GateStep::Passed { pr: 12 });
        refused(
            &flow,
            &format!("the pull request has no review-gate comment from {BOT}"),
        );
    }

    #[test]
    fn a_5_of_5_comment_from_another_login_could_not_run() {
        let mut flow = Flow::ci();
        flow.forges();
        flow.started();
        let head = flow.head.clone();
        flow.posts_round("mallory", "done", 5, &head);
        assert_ne!(done(&mut flow), GateStep::Passed { pr: 12 });
        refused(&flow, &format!("no review-gate comment from {BOT}"));
    }

    #[test]
    fn a_posted_5_of_5_on_another_head_could_not_run() {
        let mut flow = Flow::ci();
        flow.forges();
        flow.started();
        flow.posts_round(BOT, "done", 5, OTHER_HEAD);
        assert_ne!(done(&mut flow), GateStep::Passed { pr: 12 });
        refused(&flow, "on another head");
    }

    #[test]
    fn a_posted_round_that_scored_4_of_5_could_not_run() {
        let mut flow = Flow::ci();
        flow.forges();
        flow.started();
        let head = flow.head.clone();
        flow.posts_round(BOT, "done", 4, &head);
        assert_ne!(done(&mut flow), GateStep::Passed { pr: 12 });
        refused(&flow, "scored 4/5");
    }

    #[test]
    fn a_posted_round_that_is_still_open_could_not_run() {
        let mut flow = Flow::ci();
        flow.forges();
        flow.started();
        let head = flow.head.clone();
        flow.posts_round(BOT, "open", 5, &head);
        assert_ne!(done(&mut flow), GateStep::Passed { pr: 12 });
        refused(&flow, "not done");
    }

    #[test]
    fn a_5_of_5_on_github_for_this_head_by_the_poster_marks_the_pr_ready() {
        let mut flow = Flow::ci();
        flow.started();
        assert_eq!(done(&mut flow), GateStep::Passed { pr: 12 });
        assert!(!flow.hub.lock().pulls[&12].draft);
        assert!(has_step(&flow.rig, &flow.run, "review-passed 2"));
        assert_eq!(step_count(&flow.rig, &flow.run, "review-could-not-run "), 0);
    }

    #[test]
    fn comments_github_cannot_answer_wait_and_pass_once_it_answers() {
        let mut flow = Flow::ci();
        flow.started();
        flow.rig.sim.fail("/comments", 1);
        let step = done(&mut flow);
        assert_eq!(step, GateStep::Running, "{:?}", flow.rig.steps(&flow.run));
        assert!(has_step(&flow.rig, &flow.run, "gate-unseen 2"));
        assert!(flow.hub.lock().pulls[&12].draft);
        assert!(!has_step(&flow.rig, &flow.run, "review-passed "));
        let mut step = GateStep::Running;
        for _ in 0..4 {
            step = flow.go();
            if step == (GateStep::Passed { pr: 12 }) {
                break;
            }
        }
        assert_eq!(step, GateStep::Passed { pr: 12 });
        assert!(!flow.hub.lock().pulls[&12].draft);
        assert_eq!(step_count(&flow.rig, &flow.run, "review-could-not-run "), 0);
    }

    #[test]
    fn a_pass_no_login_can_check_could_not_run_and_leaves_the_pr_draft() {
        let mut flow = Flow::ci();
        flow.started();
        poster(&mut flow, || {
            Err(NoPoster::Never(
                "the App is not installed on the repo".into(),
            ))
        });
        assert_ne!(done(&mut flow), GateStep::Passed { pr: 12 });
        let steps = flow.rig.steps(&flow.run);
        assert!(
            steps
                .iter()
                .any(|step| step.starts_with("review-could-not-run ")
                    && step.contains("no login can post the review")),
            "{steps:?}"
        );
        assert!(flow.hub.lock().pulls[&12].draft);
        assert!(!has_step(&flow.rig, &flow.run, "review-passed "));
    }

    #[test]
    fn a_pass_whose_poster_cannot_be_named_yet_waits_with_the_pr_draft() {
        let mut flow = Flow::ci();
        flow.started();
        poster(&mut flow, || {
            Err(NoPoster::from(
                crate::factory::github::app::MintError::Refused {
                    owner: "o".into(),
                    call: "POST /app/installations/{id}/access_tokens",
                    status: 502,
                },
            ))
        });
        assert_eq!(done(&mut flow), GateStep::Running);
        assert!(has_step(&flow.rig, &flow.run, "gate-unseen 2"));
        assert!(flow.hub.lock().pulls[&12].draft);
        assert!(!has_step(&flow.rig, &flow.run, "review-passed "));
        assert_eq!(step_count(&flow.rig, &flow.run, "review-could-not-run "), 0);
    }
}

mod review_progress_baseline {
    use foundry_proto::factory::RunEvent;
    use serde_json::json;

    use super::super::Log;
    use crate::factory::config::Limits;
    use crate::factory::gate_spend::{Event, Open, Stuck};
    use crate::factory::ledger::testing::run;

    const MACHINE: &str = "00000000-0000-0000-0000-000000000002";
    const FIRST: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";
    const MOVED: &str = "5a2b3c4d5e6f708192a3b4c5d6e7f80912345678";
    const COMMENT: &str = "https://github.com/o/r/pull/7#issuecomment-99";

    fn limits() -> Limits {
        Limits {
            minutes: 60,
            gate_retries: 3,
            checks_minutes: 30,
            interruption_resumes: 3,
            review_rounds: 10,
            stuck_rounds: 3,
            stuck_window_hours: 24,
        }
    }

    fn step_events(steps: &[String]) -> Vec<RunEvent> {
        steps
            .iter()
            .map(|step| RunEvent {
                run: run(8),
                generation: 1,
                ts: String::new(),
                ms: 0,
                event: "step_changed".into(),
                data: json!({ "step": step }),
                cause: None,
            })
            .collect()
    }

    fn log(steps: &[String]) -> Log {
        Log::read(&step_events(steps))
    }

    fn rounds_then_second(second_ending: &str) -> Vec<String> {
        let mut steps = vec![
            format!("review-requested 1 1 {FIRST} {MACHINE}"),
            format!("review-saved 1 open 1 3 {FIRST} 1 0 0 {COMMENT} f1"),
            "gate-failing 1 review".to_string(),
            format!("review-requested 2 2 {MOVED} {MACHINE}"),
            format!("review-saved 2 open 2 3 {MOVED} 1 0 0 {COMMENT} f2"),
        ];
        steps.push(second_ending.to_string());
        steps
    }

    fn third_round_opens_f2(steps: &[String]) -> Option<Stuck> {
        let mut tally = log(steps).tally(3);
        tally
            .spend(
                Event::ReviewOpen(Open {
                    blockers: 1,
                    actions: 0,
                    ids: vec!["f2".into()],
                }),
                &limits(),
            )
            .stuck
    }

    #[test]
    fn a_round_saved_then_dropped_for_a_moved_head_is_not_the_next_rounds_baseline() {
        let steps = rounds_then_second("review-dropped 2");
        assert_eq!(
            log(&steps).tally(3).last_review.map(|open| open.ids),
            Some(vec!["f1".to_string()])
        );
        assert_eq!(third_round_opens_f2(&steps), None);
    }

    #[test]
    fn a_round_saved_and_sent_back_is_the_next_rounds_baseline() {
        let steps = rounds_then_second("gate-failing 2 review");
        assert_eq!(
            log(&steps).tally(3).last_review.map(|open| open.ids),
            Some(vec!["f2".to_string()])
        );
        assert_eq!(third_round_opens_f2(&steps), None);
    }

    fn round(attempt: u32, k: u32, ids: &str, ending: &str) -> Vec<String> {
        vec![
            format!("review-requested {attempt} {k} {MOVED} {MACHINE}"),
            format!("review-saved {k} open {k} 3 {MOVED} 1 0 0 {COMMENT} {ids}"),
            ending.to_string(),
        ]
    }

    fn opens(steps: &[Vec<String>], attempt: u32, ids: &[&str]) -> Option<Stuck> {
        opens_after(&step_events(&steps.concat()), attempt, ids)
    }

    fn opens_after(events: &[RunEvent], attempt: u32, ids: &[&str]) -> Option<Stuck> {
        Log::read(events)
            .tally(attempt)
            .spend(
                Event::ReviewOpen(Open {
                    blockers: 1,
                    actions: 0,
                    ids: ids.iter().map(|id| (*id).to_owned()).collect(),
                }),
                &limits(),
            )
            .stuck
    }

    const STOPPED: Option<Stuck> = Some(Stuck::ReviewNoProgress);

    #[test]
    fn a_third_round_with_the_same_ids_in_any_order_stops_from_the_recorded_steps() {
        let steps = [
            round(1, 1, "f1,f2", "gate-failing 1 review"),
            round(2, 2, "f2,f1", "gate-failing 2 review"),
        ];
        assert_eq!(opens(&steps, 3, &["f1", "f2"]), STOPPED);
        assert_eq!(opens(&steps, 3, &["f1"]), None);
        assert_eq!(opens(&steps[..1], 2, &["f1", "f2"]), None);
    }

    #[test]
    fn a_new_set_after_a_repeat_gets_its_own_second_try_from_the_recorded_steps() {
        let steps = [
            round(1, 1, "f1", "gate-failing 1 review"),
            round(2, 2, "f1", "gate-failing 2 review"),
            round(3, 3, "f2", "gate-failing 3 review"),
        ];
        assert_eq!(opens(&steps, 4, &["f2"]), None);
    }

    #[test]
    fn a_round_dropped_for_a_moved_head_does_not_count_toward_the_third() {
        let first = round(1, 1, "f1", "gate-failing 1 review");
        let dropped = round(2, 2, "f1", "review-dropped 2");
        assert_eq!(opens(&[first.clone(), dropped.clone()], 3, &["f1"]), None);
        let second = round(3, 3, "f1", "gate-failing 3 review");
        assert_eq!(opens(&[first, dropped, second], 4, &["f1"]), STOPPED);
    }

    #[test]
    fn a_round_dropped_in_an_attempt_that_was_sent_back_later_counts_once() {
        let steps = [
            round(1, 1, "f1", "review-dropped 1"),
            round(1, 2, "f1", "gate-failing 1 review"),
        ];
        assert_eq!(opens(&steps, 2, &["f1"]), None);
    }

    #[test]
    fn a_failed_receipt_between_rounds_does_not_reset_the_count_to_the_third() {
        let steps = [
            round(1, 1, "f1", "gate-failing 1 review"),
            vec!["gate-failing 2 receipt".to_string()],
            round(3, 2, "f1", "gate-failing 3 review"),
            vec!["gate-failing 4 receipt".to_string()],
        ];
        assert_eq!(opens(&steps, 5, &["f1"]), STOPPED);
    }

    #[test]
    fn a_feedback_round_starts_the_count_to_the_third_again() {
        let mut events = step_events(
            &[
                round(1, 1, "f1", "gate-failing 1 review"),
                round(2, 2, "f1", "gate-failing 2 review"),
            ]
            .concat(),
        );
        events.push(RunEvent {
            event: "state_changed".into(),
            data: json!({ "from": "pr-open", "to": "building" }),
            ..events[0].clone()
        });
        events.extend(step_events(&round(3, 3, "f1", "gate-failing 3 review")));
        assert_eq!(opens_after(&events, 4, &["f1"]), None);
        events.extend(step_events(&round(4, 4, "f1", "gate-failing 4 review")));
        assert_eq!(opens_after(&events, 5, &["f1"]), STOPPED);
    }

    #[test]
    fn rounds_with_no_ids_recorded_never_reach_a_third() {
        let bare = |attempt: u32| {
            vec![
                format!("review-requested {attempt} {attempt} {MOVED} {MACHINE}"),
                format!("review-saved {attempt} open {attempt} 3 {MOVED} 1 0 0 {COMMENT}"),
                format!("gate-failing {attempt} review"),
            ]
        };
        assert_eq!(opens(&[bare(1), bare(2)], 3, &[]), None);
    }
}
