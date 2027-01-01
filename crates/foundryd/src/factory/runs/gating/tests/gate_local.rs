use super::*;

mod gate_the_sessions_pr_becomes_ready_or_it_does_not {
    use super::*;

    fn the_gate_request(rig: &Rig, run: &RunId) -> Call {
        Call::Create {
            target: Target::Machine(machine()),
            request: gate::request(&rig.config, project_id(), HEAD, run, 1),
        }
    }

    #[test]
    fn the_build_workspace_is_put_at_rest_before_the_gate_is_placed() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        let rested = rig.worker.host_calls();
        let create = rig
            .worker
            .calls()
            .iter()
            .position(|call| matches!(call, Call::Create { .. }))
            .expect("a create");
        assert_eq!(
            rested,
            [(
                create,
                HostCall::Rest {
                    workspace: workspace()
                }
            )]
        );
        assert_eq!(creates(&rig), 1);
    }

    #[test]
    fn a_rest_that_fails_places_no_gate_and_the_next_pass_rests_again() {
        let (mut rig, run, _hub) = built();
        rig.worker
            .on_rest(Err(WorkerError::Failed("no room".into())));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Worker(_))));
        assert_eq!(creates(&rig), 0);
        place(&mut rig, &run, 1, 1);
        assert_eq!(creates(&rig), 1);
        let rests = host_calls(&rig)
            .into_iter()
            .filter(|call| matches!(call, HostCall::Rest { .. }))
            .count();
        assert_eq!(rests, 2);
    }

    #[test]
    fn a_session_that_is_not_ready_for_a_gate_is_not_put_at_rest() {
        let (mut rig, run, _hub) = built();
        show(&mut rig, &run, SessionState::Working, 1, &[]);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert!(rig.worker.host_calls().is_empty());
    }

    #[test]
    fn a_gate_whose_terminal_runs_is_advanced_with_the_gates_workspace() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        assert!(
            !host_calls(&rig)
                .iter()
                .any(|call| matches!(call, HostCall::Advance { .. }))
        );
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(host_calls(&rig).contains(&HostCall::Advance {
            workspace: gate_ws(1)
        }));
    }

    #[test]
    fn a_gate_whose_terminal_exited_is_not_advanced() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        assert_eq!(
            ends(&mut rig, &run, 1, 1, 0, PASS_TAIL),
            GateStep::Passed { pr: 12 }
        );
        assert!(
            !host_calls(&rig)
                .iter()
                .any(|call| matches!(call, HostCall::Advance { .. }))
        );
    }

    #[test]
    fn a_gate_that_passes_marks_the_pr_ready_posts_the_results_and_moves_the_issue_to_pr_open() {
        let (mut rig, run, hub) = built();
        assert_eq!(
            gated(&mut rig, &run, 0, PASS_TAIL),
            GateStep::Passed { pr: 12 }
        );
        let writes = rig.sim.writes();
        assert!(
            written_at(&writes, "pr ready 12") < written_at(&writes, "pr comment 12"),
            "{writes:?}"
        );
        assert!(
            written_at(&writes, "pr comment 12") < written_at(&writes, "factory:pr-open"),
            "{writes:?}"
        );
        assert!(
            rig.sim
                .comments()
                .iter()
                .any(|c| c.contains("**Factory gate: passed** (attempt 1")),
            "{:?}",
            rig.sim.comments()
        );
        assert_eq!(rig.sim.labels(), ["factory:pr-open"]);
        assert!(!hub.lock().pulls[&12].draft);
        assert_eq!(
            calls(&rig),
            vec![
                the_gate_request(&rig, &run),
                Call::Tail {
                    terminal: gate_term(1)
                },
                archive_of(gate_ws(1)),
                end_of_build(),
                archive_of(workspace()),
            ]
        );
        assert!(has_step(
            &rig,
            &run,
            &format!("gate-requested 1 1 {HEAD} {BASE_TIP}")
        ));
        assert!(has_step(&rig, &run, "gate-passed "));
        assert_eq!(event_count(&rig, &run, "gate_checkout"), 1);
        assert!(
            rig.events(&run)
                .iter()
                .any(|event| event.event == "state_changed" && event.data["to"] == "pr-open")
        );
    }

    #[test]
    fn a_gate_pass_archives_the_session_and_removes_its_worktree_before_the_issue_is_pr_open() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        rig.worker
            .on_end_sessions(Err(WorkerError::Failed("the machine is busy".into())));
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Worker(_))));
        assert_eq!(rig.sim.writes().len(), 1);
        assert!(rig.sim.writes()[0].contains("pr ready 12"));
        assert_eq!(rig.sim.labels(), ["factory:building"]);
        assert!(!calls(&rig).contains(&archive_of(workspace())));
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(rig.sim.labels(), ["factory:pr-open"]);
        let tails = calls(&rig)
            .iter()
            .filter(|call| matches!(call, Call::Tail { .. }))
            .count();
        assert_eq!(tails, 1, "the gate's tail is read once");
        let ended = calls(&rig)
            .iter()
            .filter(|call| **call == end_of_build())
            .count();
        assert_eq!(ended, 2, "the failed call and the one that went through");
    }

    #[test]
    fn a_worktree_that_cannot_be_removed_at_the_pass_is_recorded_and_the_issue_still_moves_on() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        rig.worker.on_archive(Ok(()));
        rig.worker
            .on_archive(Err(WorkerError::Failed("the worktree is busy".into())));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Worker(_))));
        assert_eq!(rig.sim.labels(), ["factory:pr-open"]);
        let writes = rig.sim.writes().len();
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(rig.sim.writes().len(), writes, "nothing is written twice");
        let archives_of_build = calls(&rig)
            .iter()
            .filter(|call| **call == archive_of(workspace()))
            .count();
        assert_eq!(archives_of_build, 2);
        assert_eq!(step_count(&rig, &run, "build-archived"), 1);
        assert_eq!(
            calls(&rig)
                .iter()
                .filter(|call| **call == end_of_build())
                .count(),
            1
        );
    }

    #[test]
    fn a_gate_pass_whose_build_workspace_is_archived_ends_it_with_nothing_asked() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        let mut view = gate_machine(StoreView::builder())
            .session(session_record(
                builder(),
                session(),
                workspace(),
                SessionState::Idle,
            ))
            .turn(SessionTurn {
                session: session(),
                workspace: workspace(),
                project: project_id(),
                turn: 1,
                prompts: 1,
                question: false,
            })
            .workspace(
                workspace_record(builder(), workspace(), "fac/8-1")
                    .at(2)
                    .gone(),
            );
        for (workspace, terminal) in gate_records(&run, &[exited(1, 0)]) {
            view = view.workspace(workspace).terminal(terminal);
        }
        rig.view = view.build();
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        rig.worker
            .on_end_sessions(Err(WorkerError::Failed("no workspace here".into())));
        rig.worker.on_archive(Ok(()));
        rig.worker
            .on_archive(Err(WorkerError::Failed("no workspace here".into())));
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(rig.sim.labels(), ["factory:pr-open"]);
        assert_eq!(step_count(&rig, &run, "build-session-ended"), 1);
        assert_eq!(step_count(&rig, &run, "build-archived"), 1);
        assert!(calls(&rig).contains(&archive_of(gate_ws(1))));
        assert!(!calls(&rig).contains(&end_of_build()));
        assert!(!calls(&rig).contains(&archive_of(workspace())));
    }

    #[test]
    fn the_gate_runs_the_commands_of_the_project_config_the_caller_passed() {
        let (mut rig, run, hub) = built();
        rig.config.provision = vec!["npm ci".into()];
        rig.config.gate = vec!["cargo test".into(), "cargo clippy".into()];
        hub.set_file(HEAD, "factory:\n  gate:\n    - true\n");
        place(&mut rig, &run, 1, 1);
        let request = gate::request(&rig.config, project_id(), HEAD, &run, 1);
        let Call::Create { request: asked, .. } = &calls(&rig)[0] else {
            panic!("expected a create");
        };
        assert_eq!(asked, &request);
        assert_eq!(asked.name, "fac/8-1-g1");
        assert_eq!(asked.checkout, Checkout::Commit { sha: HEAD.into() });
        let Setup::Commands { commands, .. } = &asked.setup else {
            panic!("expected commands");
        };
        assert_eq!(commands, &["npm ci", "cargo test", "cargo clippy"]);
        assert!(!hub.reads().iter().any(|read| read.contains("contents")));
    }

    #[test]
    fn the_results_comment_of_a_pass_found_in_the_ledger_names_the_base_it_ran_against() {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        hub.set_tip("main", MOVED);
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
        assert!(comment.contains("whose tip was `aaaaaaa`"), "{comment}");
    }

    #[test]
    fn a_passed_gate_is_not_run_again_once_the_issue_is_pr_open() {
        let (mut rig, run, hub) = built();
        gated(&mut rig, &run, 0, PASS_TAIL);
        let before = (
            rig.events(&run).len(),
            rig.worker.calls().len(),
            rig.sim.calls().len(),
            hub.reads().len(),
        );
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(
            before,
            (
                rig.events(&run).len(),
                rig.worker.calls().len(),
                rig.sim.calls().len(),
                hub.reads().len()
            )
        );
    }

    #[test]
    fn gate_does_nothing_for_a_run_that_is_not_ready_for_it() {
        let (rig, run, _hub) = built();
        let other = RunId::new(REPO, 9, 1).unwrap();
        assert_eq!(go(&rig, &other), GateStep::NotReady);
        rig.ledger
            .finish(
                &run,
                crate::factory::ledger::events::Outcome::Stuck,
                None,
                None,
                &crate::factory::ledger::events::Cause::new(
                    crate::factory::ledger::events::CauseStep::Gate,
                    "test",
                ),
                None,
            )
            .unwrap();
        let before = rig.events(&run).len();
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert_eq!(rig.events(&run).len(), before);
        no_writes(&rig);
        assert_eq!(calls(&rig), vec![]);
    }

    #[test]
    fn gate_does_nothing_for_a_run_whose_session_reported_no_pull_request() {
        let rig = Rig::new();
        let run = run_id(1);
        rig.step(&run, &format!("approved {LABELED_AT}"));
        rig.moved(&run, State::Ready, State::Triage);
        rig.moved(&run, State::Triage, State::Building);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        no_writes(&rig);
        assert_eq!(calls(&rig), vec![]);
    }

    #[test]
    fn gate_does_nothing_while_the_sessions_run_is_still_going() {
        for state in [
            SessionState::Starting,
            SessionState::Working,
            SessionState::WaitingForYou,
        ] {
            let (mut rig, run, hub) = built();
            show(&mut rig, &run, state, 1, &[]);
            let before = rig.events(&run).len();
            assert_eq!(go(&rig, &run), GateStep::NotReady, "{state:?}");
            no_writes(&rig);
            assert_eq!(calls(&rig), vec![], "{state:?}");
            assert_eq!(rig.events(&run).len(), before, "{state:?}");
            assert_eq!(hub.reads(), Vec::<String>::new(), "{state:?}");
        }
    }

    #[test]
    fn the_reported_pull_request_of_a_session_that_cannot_be_reached_is_gated() {
        let cases: [(&str, u64, &[&str]); 3] = [
            ("its first turn read", 1, &[]),
            (
                "a message refused with nothing typed",
                1,
                &[
                    "send-intent forward-comment c1 1",
                    "send-refused forward-comment c1",
                ],
            ),
            (
                "a message sent earlier and shown",
                2,
                &[
                    "send-intent forward-comment c1 1",
                    "send-typed forward-comment c1",
                    "turn-read 2",
                ],
            ),
        ];
        for (case, turn, steps) in cases {
            let (mut rig, run, _hub) = built();
            for step in steps {
                rig.step(&run, step);
            }
            show(&mut rig, &run, SessionState::Unreachable, turn, &[]);
            rig.worker.on_create(Ok(gate_ws(1)));
            assert_eq!(go(&rig, &run), GateStep::Running, "{case}");
            assert!(
                has_step(&rig, &run, &format!("gate-requested 1 1 {HEAD}")),
                "{case}: {:?}",
                rig.steps(&run)
            );
        }
    }

    #[test]
    fn the_pull_request_of_a_session_that_cannot_be_reached_and_may_be_at_work_is_not_gated() {
        let cases: [(&str, u64, u64, bool, Option<&str>); 4] = [
            ("a prompt after its newest turn", 1, 2, false, None),
            ("a newer turn not read", 2, 2, false, None),
            ("a question waiting", 1, 1, true, None),
            (
                "a message sent and not shown yet",
                1,
                1,
                false,
                Some("send-intent forward-comment c1 1"),
            ),
        ];
        for (case, turn, prompts, question, step) in cases {
            let (mut rig, run, hub) = built();
            if let Some(step) = step {
                rig.step(&run, step);
            }
            show_prompts(
                &mut rig,
                &run,
                SessionState::Unreachable,
                turn,
                prompts,
                question,
                &[],
            );
            let before = rig.events(&run).len();
            assert_eq!(go(&rig, &run), GateStep::NotReady, "{case}");
            no_writes(&rig);
            assert_eq!(calls(&rig), vec![], "{case}");
            assert_eq!(rig.events(&run).len(), before, "{case}");
            assert_eq!(hub.reads(), Vec::<String>::new(), "{case}");
        }
    }

    #[test]
    fn a_failure_found_while_the_session_cannot_be_reached_waits_for_it_and_is_sent_once() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        show(
            &mut rig,
            &run,
            SessionState::Unreachable,
            1,
            &[exited(1, 101)],
        );
        rig.worker.on_tail(Ok(FAIL_TAIL.into()));
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert_eq!(event_count(&rig, &run, "gate_finished"), 1);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert_eq!(sends(&rig), vec![]);
        assert_eq!(step_count(&rig, &run, "send-intent"), 0);
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 101)]);
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(sends(&rig).len(), 1);
        assert_eq!(rig.ctx().seen(&run).unwrap().sent_back_attempts.len(), 1);
    }

    #[test]
    fn a_merged_or_closed_pr_found_before_the_gate_runs_ends_the_run_and_nothing_is_gated() {
        for state in ["MERGED", "CLOSED"] {
            let (rig, run, hub) = built();
            hub.set_state(state);
            assert_eq!(go(&rig, &run), GateStep::Ended, "{state}");
            assert_eq!(creates(&rig), 0);
            no_writes(&rig);
            assert!(rig.finished(&run));
            let last = rig.events(&run).pop().unwrap();
            assert_eq!(
                last.data["pr_end"],
                if state == "MERGED" {
                    "merged"
                } else {
                    "closed"
                }
            );
            assert!(calls(&rig).contains(&end_of_build()));
        }
    }

    #[test]
    fn a_pr_merged_while_the_gate_commands_ran_records_the_pass_and_ends_the_run_as_merged() {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        hub.set_state("MERGED");
        assert_eq!(ends(&mut rig, &run, 1, 1, 0, PASS_TAIL), GateStep::Ended);
        assert!(has_step(&rig, &run, "gate-passed "));
        assert!(
            !rig.sim
                .writes()
                .iter()
                .any(|write| write.contains("pr ready") || write.contains("pr comment"))
        );
        assert!(rig.finished(&run));
        assert_eq!(rig.events(&run).pop().unwrap().data["pr_end"], "merged");
    }

    #[test]
    fn a_pr_merged_with_a_new_head_while_the_gate_commands_ran_gets_no_pass_and_ends_next_call() {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        hub.set_state("MERGED");
        hub.set_head(MOVED);
        assert_eq!(ends(&mut rig, &run, 1, 1, 0, PASS_TAIL), GateStep::NotReady);
        assert!(!has_step(&rig, &run, "gate-passed "));
        assert_eq!(go(&rig, &run), GateStep::Ended);
        assert_eq!(
            creates(&rig),
            1,
            "no second gate is placed on a merged pull request"
        );
        assert!(rig.finished(&run));
    }

    #[test]
    fn a_pr_closed_while_the_gate_commands_ran_ends_the_run_as_closed_without_a_pass() {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        hub.set_state("CLOSED");
        assert_eq!(ends(&mut rig, &run, 1, 1, 0, PASS_TAIL), GateStep::Ended);
        assert!(!has_step(&rig, &run, "gate-passed "));
        no_writes(&rig);
        assert_eq!(rig.events(&run).pop().unwrap().data["pr_end"], "closed");
    }

    #[test]
    fn a_pr_marked_ready_outside_while_the_gate_ran_still_passes_and_is_noted_without_who() {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        hub.set_draft(false);
        assert_eq!(
            ends(&mut rig, &run, 1, 1, 0, PASS_TAIL),
            GateStep::Passed { pr: 12 }
        );
        let noted: Vec<_> = rig
            .events(&run)
            .into_iter()
            .filter(|event| event.event == "pr_ready_outside")
            .collect();
        assert_eq!(noted.len(), 1);
        assert_eq!(noted[0].data["pr"], 12);
        assert!(noted[0].data.get("by").is_none());
    }

    #[test]
    fn a_pr_marked_ready_outside_is_noted_once_for_the_run() {
        let (mut rig, run, hub) = built();
        rig.config.required_checks = vec!["ci".into()];
        hub.set_checks(HEAD, &[("ci", "completed", Some("failure"))]);
        hub.set_draft(false);
        place(&mut rig, &run, 1, 1);
        assert_eq!(
            ends(&mut rig, &run, 1, 1, 0, PASS_TAIL),
            GateStep::SentBack { attempt: 1 }
        );
        assert_eq!(event_count(&rig, &run, "pr_ready_outside"), 1);
        reported_again(&mut rig, &run, &hub, 2);
        hub.set_checks(HEAD, &[("ci", "completed", Some("success"))]);
        hub.set_draft(false);
        place(&mut rig, &run, 2, 2);
        assert_eq!(
            ends(&mut rig, &run, 2, 2, 0, PASS_TAIL),
            GateStep::Passed { pr: 12 }
        );
        assert_eq!(event_count(&rig, &run, "pr_ready_outside"), 1);
    }

    #[test]
    fn a_pr_marked_ready_outside_whose_head_moved_is_no_pass_and_is_not_noted() {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        hub.set_draft(false);
        hub.set_head(MOVED);
        assert_eq!(ends(&mut rig, &run, 1, 1, 0, PASS_TAIL), GateStep::NotReady);
        assert!(!has_step(&rig, &run, "gate-passed "));
        assert_eq!(event_count(&rig, &run, "pr_ready_outside"), 0);
    }

    #[test]
    fn a_failed_gate_puts_a_pr_someone_else_marked_ready_back_to_draft_and_sends_it_back() {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        hub.set_draft(false);
        assert_eq!(
            ends(&mut rig, &run, 1, 1, 101, FAIL_TAIL),
            GateStep::SentBack { attempt: 1 }
        );
        assert!(hub.lock().pulls[&12].draft);
        assert_eq!(event_count(&rig, &run, "pr_set_draft"), 1);
        let writes = rig.sim.writes();
        assert!(
            writes
                .iter()
                .any(|w| w.contains("pr ready 12") && w.contains("--undo"))
        );
        assert_eq!(sends(&rig), vec![sent(1, failed_message(FAIL_OUTPUT))]);
    }

    #[test]
    fn a_failed_gate_whose_pr_cannot_be_put_back_to_draft_sends_the_issue_to_stuck() {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        hub.set_draft(false);
        rig.sim.fail("--undo", 2);
        let step = ends(&mut rig, &run, 1, 1, 101, FAIL_TAIL);
        assert_stuck(
            &rig,
            &run,
            &step,
            "pr-not-bound",
            "the session reported PR #12 but it is not a draft",
        );
        assert_eq!(sends(&rig), vec![]);
    }

    #[test]
    fn a_rate_limit_on_putting_the_pr_back_to_draft_after_a_failed_gate_is_an_error_and_not_stuck()
    {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        hub.set_draft(false);
        rig.tracker = Hiding::new(
            Arc::new(RateLimitedDraft(hub.clone())),
            Arc::new(|text: &str| text.to_string()),
        );
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 101)]);
        rig.worker.on_tail(Ok(FAIL_TAIL.into()));
        let error = try_go(&rig, &run).unwrap_err();
        assert!(matches!(
            error,
            RunError::Tracker(TrackerError::RateLimited { .. })
        ));
        assert!(!rig.finished(&run));
        assert_eq!(rig.sim.labels(), ["factory:building"]);
        assert_eq!(sends(&rig), vec![]);
    }

    struct RateLimitedDraft(Arc<Hub>);

    impl crate::factory::github::Gh for RateLimitedDraft {
        fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
            if args.iter().any(|arg| arg == "--undo") {
                return Err(TrackerError::RateLimited {
                    command: "gh pr ready".into(),
                    stderr: "HTTP 429".into(),
                });
            }
            self.0.gh(args)
        }
    }

    #[test]
    fn a_pr_that_is_gone_at_gate_time_sends_the_issue_to_stuck() {
        let (rig, run, hub) = built();
        hub.remove_pull();
        let step = go(&rig, &run);
        assert_stuck(
            &rig,
            &run,
            &step,
            "pr-not-bound",
            "the session reported PR #12 but it does not exist",
        );
        assert_eq!(creates(&rig), 0);
    }

    #[test]
    fn the_pr_is_checked_again_at_gate_time_and_a_changed_one_sends_the_issue_to_stuck() {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        hub.edit(12, |pull| pull.head_ref = "someone/else".into());
        let step = ends(&mut rig, &run, 1, 1, 0, PASS_TAIL);
        assert_stuck(
            &rig,
            &run,
            &step,
            "pr-not-bound",
            "the session reported PR #12 but its branch is not this session's branch",
        );
        assert!(!has_step(&rig, &run, "gate-passed "));
    }

    #[test]
    fn a_pr_on_another_base_sends_the_issue_to_stuck_before_it_is_gated() {
        let (rig, run, hub) = built();
        hub.edit(12, |pull| pull.base = "release".into());
        let step = go(&rig, &run);
        assert_stuck(
            &rig,
            &run,
            &step,
            "pr-not-bound",
            "the session reported PR #12 but its base is not the base branch main",
        );
        assert_eq!(creates(&rig), 0);
    }

    #[test]
    fn a_thread_that_is_gone_at_gate_time_sends_the_issue_to_stuck() {
        let (mut rig, run, _hub) = built();
        rig.view = gate_machine(StoreView::builder()).build();
        let step = go(&rig, &run);
        assert_stuck(&rig, &run, &step, "session-gone", SESSION_GONE);
        assert_eq!(creates(&rig), 0);
    }

    #[test]
    fn a_failing_pr_read_at_gate_time_is_an_error_and_writes_nothing() {
        let (rig, run, hub) = built();
        hub.fail("pr view", 1);
        let before = rig.events(&run).len();
        assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
        assert_eq!(rig.events(&run).len(), before);
        no_writes(&rig);
        assert_eq!(calls(&rig), vec![]);
        assert_eq!(go(&rig, &run), GateStep::Running);
    }

    #[test]
    fn gate_leaves_a_run_whose_pr_open_state_is_already_written_alone_without_touching_github() {
        let (rig, run, hub) = built();
        rig.step(&run, &format!("gate-passed {HEAD} 1"));
        rig.moved(&run, State::Building, State::PrOpen);
        rig.step(&run, "build-session-ended");
        rig.step(&run, "build-archiving");
        rig.step(&run, "build-archived");
        rig.sim.set_labels(&["factory:pr-open"]);
        let before = (rig.events(&run).len(), rig.sim.calls().len());
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(before, (rig.events(&run).len(), rig.sim.calls().len()));
        assert_eq!(hub.reads(), Vec::<String>::new());
        assert_eq!(calls(&rig), vec![]);
    }
}

mod gate_the_not_bound_stops_are_pinned {
    use super::*;

    fn details(rig: &Rig, run: &RunId) -> Vec<String> {
        rig.steps(run)
            .into_iter()
            .filter(|step| step.starts_with("stuck-detail "))
            .collect()
    }

    #[track_caller]
    fn no_comment_names(rig: &Rig, private: &str) {
        let comments = rig.sim.comments();
        assert!(!comments.is_empty());
        for comment in comments {
            assert!(!comment.contains(private), "{comment}");
        }
    }

    #[test]
    fn a_pr_on_another_branch_is_stuck_with_its_branch_in_the_detail_and_not_in_the_reason() {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        hub.edit(12, |pull| pull.head_ref = "someone/else".into());
        let step = ends(&mut rig, &run, 1, 1, 0, PASS_TAIL);
        assert_stuck(
            &rig,
            &run,
            &step,
            "pr-not-bound",
            "the session reported PR #12 but its branch is not this session's branch",
        );
        let details = details(&rig, &run);
        assert_eq!(details.len(), 1, "{details:?}");
        assert!(
            details[0].contains(
                "the session reported PR #12 but its branch someone/else is not this session's branch"
            ),
            "{details:?}"
        );
        no_comment_names(&rig, "someone/else");
    }

    #[test]
    fn a_pr_on_another_base_is_stuck_with_its_base_in_the_detail_and_not_in_the_reason() {
        let (rig, run, hub) = built();
        hub.edit(12, |pull| pull.base = "stable".into());
        let step = go(&rig, &run);
        assert_stuck(
            &rig,
            &run,
            &step,
            "pr-not-bound",
            "the session reported PR #12 but its base is not the base branch main",
        );
        let details = details(&rig, &run);
        assert_eq!(details.len(), 1, "{details:?}");
        assert!(
            details[0].contains(
                "the session reported PR #12 but its base stable is not the base branch main"
            ),
            "{details:?}"
        );
        no_comment_names(&rig, "stable");
        assert_eq!(creates(&rig), 0);
    }

    struct GoneOnUndo(Arc<Hub>);

    impl crate::factory::github::Gh for GoneOnUndo {
        fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
            if args.iter().any(|arg| arg == "--undo") {
                self.0.remove_pull();
            }
            self.0.gh(args)
        }
    }

    #[test]
    fn a_pr_gone_when_it_is_put_back_to_draft_is_stuck_as_one_that_does_not_exist() {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        hub.set_draft(false);
        rig.tracker = Hiding::new(
            Arc::new(GoneOnUndo(hub.clone())),
            Arc::new(|text: &str| text.to_string()),
        );
        let step = ends(&mut rig, &run, 1, 1, 101, FAIL_TAIL);
        assert!(!hub.lock().pulls.contains_key(&12));
        assert_stuck(
            &rig,
            &run,
            &step,
            "pr-not-bound",
            "the session reported PR #12 but it does not exist",
        );
        assert_eq!(event_count(&rig, &run, "pr_set_draft"), 0);
        assert_eq!(sends(&rig), vec![]);
    }
}

pub(in crate::factory::runs::gating::tests) mod gate_a_failed_attempt_goes_back_into_the_session {
    use super::*;

    fn gate_sent_back_lines(rig: &Rig, run: &RunId) -> Vec<(u64, u64)> {
        rig.events(run)
            .iter()
            .filter(|event| event.event == "gate_sent_back")
            .map(|event| {
                (
                    event.data["attempt"].as_u64().unwrap(),
                    event.data["run_ordinal"].as_u64().unwrap(),
                )
            })
            .collect()
    }

    #[test]
    fn a_failed_attempt_wakes_the_build_workspace_before_it_is_sent_into_the_session() {
        let (mut rig, run, _hub) = built();
        assert_eq!(
            gated(&mut rig, &run, 101, FAIL_TAIL),
            GateStep::SentBack { attempt: 1 }
        );
        woke_before_the_send(&rig);
    }

    #[test]
    fn a_failed_attempt_is_sent_into_the_session_and_the_next_gate_waits_for_a_new_run() {
        let (mut rig, run, hub) = built();
        assert_eq!(
            gated(&mut rig, &run, 101, FAIL_TAIL),
            GateStep::SentBack { attempt: 1 }
        );
        assert_eq!(sends(&rig), vec![sent(1, failed_message(FAIL_OUTPUT))]);
        assert_eq!(gate_sent_back_lines(&rig, &run), [(1, 1)]);
        assert!(has_step(&rig, &run, "gate-sending 1 1"));
        assert!(calls(&rig).contains(&archive_of(gate_ws(1))));
        assert!(!calls(&rig).contains(&end_of_build()));
        assert_eq!(rig.sim.labels(), ["factory:building"]);
        show(&mut rig, &run, SessionState::Idle, 1, &[]);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        show(&mut rig, &run, SessionState::Working, 2, &[]);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert_eq!(creates(&rig), 1);
        reported_again(&mut rig, &run, &hub, 2);
        rig.worker.on_create(Ok(gate_ws(2)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(has_step(&rig, &run, &format!("gate-requested 2 2 {HEAD}")));
        let Call::Create { request, .. } = calls(&rig).pop().unwrap() else {
            panic!("expected a create");
        };
        assert_eq!(request.name, "fac/8-1-g2");
    }

    #[test]
    fn a_send_that_reached_the_session_is_recorded_once_its_next_run_ended_and_gated_as_the_next_attempt()
     {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        rig.worker.on_send(Err(SendRefused::Failed {
            reason: "the answer was lost".into(),
            prompts: Some(1),
        }));
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 101)]);
        rig.worker.on_tail(Ok(FAIL_TAIL.into()));
        assert!(matches!(
            try_go(&rig, &run),
            Err(RunError::Send(SendRefused::Failed { .. }))
        ));
        assert_eq!(gate_sent_back_lines(&rig, &run), []);
        rig.worker.on_send(Err(SendRefused::CountRose { now: 2 }));
        show(&mut rig, &run, SessionState::Idle, 2, &[]);
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(gate_sent_back_lines(&rig, &run), [(1, 1)]);
        assert_eq!(sends(&rig).len(), 2);
        reported_again(&mut rig, &run, &hub, 2);
        rig.worker.on_create(Ok(gate_ws(2)));
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(has_step(&rig, &run, &format!("gate-requested 2 2 {HEAD}")));
    }

    #[test]
    fn the_second_failure_is_sent_with_its_own_command_id_and_the_ordinal_it_read() {
        let (mut rig, run, hub) = built();
        gated(&mut rig, &run, 101, FAIL_TAIL);
        reported_again(&mut rig, &run, &hub, 2);
        place(&mut rig, &run, 2, 2);
        assert_eq!(
            ends(&mut rig, &run, 2, 2, 101, FAIL_TAIL),
            GateStep::SentBack { attempt: 2 }
        );
        assert_eq!(gate_sent_back_lines(&rig, &run), [(1, 1), (2, 2)]);
        assert_eq!(
            sends(&rig),
            vec![
                sent(1, failed_message(FAIL_OUTPUT)),
                sent(2, failed_message(FAIL_OUTPUT))
            ]
        );
        assert!(has_step(&rig, &run, "send-typed gate-failure 1 1"));
        assert!(has_step(&rig, &run, "send-typed gate-failure 2 2"));
    }

    #[test]
    fn the_attempt_shown_is_the_one_the_gate_is_on_and_once_ready_the_one_that_passed() {
        let (mut rig, run, hub) = built();
        let shown = |rig: &Rig| {
            let events = rig.events(&run);
            gate_attempt(&events, &read_progress(&events))
        };
        assert_eq!(shown(&rig), Some(1));
        gated(&mut rig, &run, 101, FAIL_TAIL);
        assert_eq!(shown(&rig), Some(2));
        reported_again(&mut rig, &run, &hub, 2);
        place(&mut rig, &run, 2, 2);
        assert_eq!(shown(&rig), Some(2));
        assert_eq!(
            ends(&mut rig, &run, 2, 2, 0, PASS_TAIL),
            GateStep::Passed { pr: 12 }
        );
        assert_eq!(shown(&rig), Some(2));
    }

    #[test]
    fn a_timed_out_command_counts_as_a_failure_and_the_message_says_so() {
        let (mut rig, run, _hub) = built();
        let tail = "$ cargo test\nsetup failed: cargo test ran past 1800 s and was stopped\n";
        assert_eq!(
            gated(&mut rig, &run, 124, tail),
            GateStep::SentBack { attempt: 1 }
        );
        let expected = messages::gate_failed(&failure_of("cargo test", 124, ""), BODY_PATH);
        assert_eq!(sends(&rig), vec![sent(1, expected.clone())]);
        assert!(expected.body.unwrap().contains("timed out after 1800 s"));
    }

    #[test]
    fn the_first_failing_command_is_the_one_sent_and_the_commands_after_it_never_ran() {
        let (mut rig, run, _hub) = built();
        rig.config.gate = vec!["cargo fmt".into(), "cargo test".into()];
        let tail = "$ cargo fmt\nDiff in main.rs\nsetup failed: cargo fmt exited 1\n";
        assert_eq!(
            gated(&mut rig, &run, 1, tail),
            GateStep::SentBack { attempt: 1 }
        );
        let expected =
            messages::gate_failed(&failure_of("cargo fmt", 1, "Diff in main.rs\n"), BODY_PATH);
        assert_eq!(sends(&rig), vec![sent(1, expected)]);
        let lines: Vec<_> = rig
            .events(&run)
            .into_iter()
            .filter(|event| event.event == "gate_command")
            .collect();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].data["command"], "cargo fmt");
        assert_eq!(lines[0].data["exit_code"], 1);
    }

    #[test]
    fn a_failed_gate_whose_tail_names_no_command_is_sent_as_the_gates_commands_as_a_whole() {
        let (mut rig, run, _hub) = built();
        rig.config.gate = vec!["cargo fmt".into(), "cargo test".into()];
        assert_eq!(
            gated(&mut rig, &run, 2, "garbage the code printed\n"),
            GateStep::SentBack { attempt: 1 }
        );
        let expected = messages::gate_failed(
            &failure_of("cargo fmt && cargo test", 2, "garbage the code printed\n"),
            BODY_PATH,
        );
        assert_eq!(sends(&rig), vec![sent(1, expected)]);
        let line = rig
            .events(&run)
            .into_iter()
            .find(|event| event.event == "gate_command")
            .expect("a command line");
        assert_eq!(line.data["command"], "cargo fmt && cargo test");
        assert_eq!(line.data["exit_code"], 2);
    }

    pub(in crate::factory::runs::gating::tests) const HELD: &str = "ghp_held0123456789";

    pub(in crate::factory::runs::gating::tests) fn built_hiding() -> (Rig, RunId, Arc<Hub>) {
        let hider = || Arc::new(|text: &str| text.replace(HELD, "***"));
        let mut rig = Rig::new();
        let (dir, store) = crate::factory::ledger::testing::open_store();
        rig.ledger = crate::factory::ledger::Ledger::new(
            store,
            MachineId(uuid::Uuid::from_u128(0x1)),
            1,
            hider(),
        )
        .with_wall(crate::factory::ledger::testing::ticking(
            crate::factory::ledger::testing::T0,
            1000,
        ));
        rig._dir = dir;
        let (mut rig, run, hub) = built_on(rig);
        rig.tracker = Hiding::new(hub.clone(), hider());
        (rig, run, hub)
    }

    #[test]
    fn a_failed_command_that_holds_a_known_secret_is_sent_with_the_secret_hidden() {
        let (mut rig, run, _hub) = built_hiding();
        let command = format!("cargo test --token {HELD}");
        rig.config.gate = vec![command.clone()];
        let tail = format!("$ {command}\nfailed with {HELD}\nsetup failed: {command} exited 101\n");
        assert_eq!(
            gated(&mut rig, &run, 101, &tail),
            GateStep::SentBack { attempt: 1 }
        );
        let expected = messages::gate_failed(
            &failure_of("cargo test --token ***", 101, "failed with ***\n"),
            BODY_PATH,
        );
        assert_eq!(sends(&rig), vec![sent(1, expected)]);
    }

    #[test]
    fn the_gates_commands_as_a_whole_are_sent_with_a_known_secret_hidden() {
        let (mut rig, run, _hub) = built_hiding();
        rig.config.gate = vec!["cargo fmt".into(), format!("cargo test --token {HELD}")];
        assert_eq!(
            gated(&mut rig, &run, 2, "garbage the code printed\n"),
            GateStep::SentBack { attempt: 1 }
        );
        let expected = messages::gate_failed(
            &failure_of(
                "cargo fmt && cargo test --token ***",
                2,
                "garbage the code printed\n",
            ),
            BODY_PATH,
        );
        assert_eq!(sends(&rig), vec![sent(1, expected)]);
    }

    #[test]
    fn a_failed_command_with_no_secret_is_sent_unchanged_by_the_hiding() {
        let (mut rig, run, _hub) = built_hiding();
        rig.config.gate = vec!["cargo fmt".into(), format!("cargo test --token {HELD}")];
        let tail = "$ cargo fmt\nDiff in main.rs\nsetup failed: cargo fmt exited 1\n";
        assert_eq!(
            gated(&mut rig, &run, 1, tail),
            GateStep::SentBack { attempt: 1 }
        );
        let expected =
            messages::gate_failed(&failure_of("cargo fmt", 1, "Diff in main.rs\n"), BODY_PATH);
        assert_eq!(sends(&rig), vec![sent(1, expected)]);
    }

    #[test]
    fn the_failed_command_on_record_is_the_one_that_holds_the_secret_hidden() {
        let (mut rig, run, _hub) = built_hiding();
        let command = format!("cargo test --token {HELD}");
        rig.config.gate = vec!["cargo fmt".into(), command.clone()];
        let tail = format!("$ cargo fmt\n$ {command}\nsetup failed: {command} exited 101\n");
        assert_eq!(
            gated(&mut rig, &run, 101, &tail),
            GateStep::SentBack { attempt: 1 }
        );
        let lines: Vec<_> = rig
            .events(&run)
            .into_iter()
            .filter(|event| event.event == "gate_command")
            .collect();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].data["command"], "cargo test --token ***");
    }

    #[test]
    fn a_secret_the_machine_came_to_hold_after_the_tail_was_recorded_is_hidden_in_the_message() {
        let (mut rig, run, hub) = built();
        rig.tracker = Hiding::new(
            hub.clone(),
            Arc::new(|text: &str| text.replace(HELD, "***")),
        );
        let command = format!("cargo test --token {HELD}");
        rig.config.gate = vec![command.clone()];
        let tail = format!("$ {command}\nfailed with {HELD}\nsetup failed: {command} exited 101\n");
        assert_eq!(
            gated(&mut rig, &run, 101, &tail),
            GateStep::SentBack { attempt: 1 }
        );
        let expected = messages::gate_failed(
            &failure_of("cargo test --token ***", 101, "failed with ***\n"),
            BODY_PATH,
        );
        assert_eq!(sends(&rig), vec![sent(1, expected)]);
    }

    #[test]
    fn a_gate_whose_retries_are_used_up_names_its_command_with_the_secret_hidden() {
        let (mut rig, run, hub) = built();
        rig.tracker = Hiding::new(
            hub.clone(),
            Arc::new(|text: &str| text.replace(HELD, "***")),
        );
        rig.config.limits.gate_retries = 0;
        let command = format!("cargo test --token {HELD}");
        rig.config.gate = vec![command.clone()];
        let tail = format!("$ {command}\nfailed with {HELD}\nsetup failed: {command} exited 101\n");
        let step = gated(&mut rig, &run, 101, &tail);
        let GateStep::Stuck { reason } = &step else {
            panic!("expected stuck, got {step:?}");
        };
        assert!(reason.contains("cargo test --token ***"), "{reason}");
        assert!(!reason.contains(HELD), "{reason}");
        let details: Vec<_> = rig
            .steps(&run)
            .into_iter()
            .filter(|step| step.starts_with("stuck-detail "))
            .collect();
        assert_eq!(details.len(), 1, "{details:?}");
        assert!(details[0].contains("failed with ***"), "{details:?}");
        assert!(!details[0].contains(HELD), "{details:?}");
    }

    #[test]
    fn a_passed_gate_read_while_the_secret_store_cannot_be_read_records_no_command() {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        rig.tracker = Hiding::new(
            hub.clone(),
            Arc::new(|_: &str| crate::secrets::HIDDEN_UNREADABLE.to_owned()),
        );
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        assert!(try_go(&rig, &run).is_err());
        assert_eq!(event_count(&rig, &run, "gate_command"), 0);
        rig.tracker = Hiding::new(hub.clone(), Arc::new(|text: &str| text.to_owned()));
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        let recorded: Vec<Value> = rig
            .events(&run)
            .into_iter()
            .filter(|event| event.event == "gate_command")
            .map(|event| event.data["command"].clone())
            .collect();
        let expected: Vec<Value> = rig.config.gate.iter().map(|c| json!(c)).collect();
        assert_eq!(recorded, expected);
    }

    #[test]
    fn a_gate_read_while_the_secret_store_cannot_be_read_records_and_sends_nothing() {
        let (mut rig, run, hub) = built();
        let command = format!("cargo test --token {HELD}");
        rig.config.gate = vec![command.clone()];
        let tail = format!("$ {command}\nfailed with {HELD}\nsetup failed: {command} exited 101\n");
        place(&mut rig, &run, 1, 1);
        rig.tracker = Hiding::new(
            hub.clone(),
            Arc::new(|_: &str| crate::secrets::HIDDEN_UNREADABLE.to_owned()),
        );
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 101)]);
        rig.worker.on_tail(Ok(tail.clone()));
        assert!(try_go(&rig, &run).is_err());
        assert_eq!(event_count(&rig, &run, "gate_command"), 0);
        assert_eq!(sends(&rig), vec![]);
        rig.tracker = Hiding::new(
            hub.clone(),
            Arc::new(|text: &str| text.replace(HELD, "***")),
        );
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        let lines: Vec<_> = rig
            .events(&run)
            .into_iter()
            .filter(|event| event.event == "gate_command")
            .collect();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].data["command"], "cargo test --token ***");
        let expected = messages::gate_failed(
            &failure_of("cargo test --token ***", 101, "failed with ***\n"),
            BODY_PATH,
        );
        assert_eq!(sends(&rig), vec![sent(1, expected)]);
    }

    #[test]
    fn a_failed_provision_goes_back_into_the_session_like_a_failed_gate() {
        let (mut rig, run, _hub) = built();
        rig.config.provision = vec!["npm ci".into()];
        let tail = "$ npm ci\nnpm ERR! offline\nsetup failed: npm ci exited 1\n";
        assert_eq!(
            gated(&mut rig, &run, 1, tail),
            GateStep::SentBack { attempt: 1 }
        );
        let expected =
            messages::gate_failed(&failure_of("npm ci", 1, "npm ERR! offline\n"), BODY_PATH);
        assert_eq!(sends(&rig), vec![sent(1, expected)]);
    }

    #[test]
    fn a_send_that_fails_leaves_the_attempt_open_and_a_retry_sends_under_the_same_command_id() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        rig.worker.on_send(Err(SendRefused::Failed {
            reason: "the terminal did not answer".into(),
            prompts: Some(1),
        }));
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 101)]);
        rig.worker.on_tail(Ok(FAIL_TAIL.into()));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Send(_))));
        assert_eq!(gate_sent_back_lines(&rig, &run), []);
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(gate_sent_back_lines(&rig, &run), [(1, 1)]);
        let message = failed_message(FAIL_OUTPUT);
        assert_eq!(
            sends(&rig),
            vec![sent(1, message.clone()), sent(1, message)]
        );
        assert_eq!(step_count(&rig, &run, "send-typed gate-failure 1 1"), 1);
        let tails = calls(&rig)
            .iter()
            .filter(|call| matches!(call, Call::Tail { .. }))
            .count();
        assert_eq!(tails, 1);
    }
}

mod gate_the_retries_run_out {
    use super::*;

    fn failed_after(attempts: usize) -> String {
        format!(
            "the gate failed after {attempts} attempt{}",
            if attempts == 1 { "" } else { "s" }
        )
    }

    fn recorded(attempts: usize, output: &str) -> String {
        let text = messages::failure_text(&CommandFailure {
            command: "cargo test".into(),
            ended: gate::ended(101),
            output: output.into(),
            truncated: false,
        });
        format!(
            "{}\n\n{}",
            failed_after(attempts),
            messages::prepare_output_tail(&text)
        )
    }

    #[test]
    fn gate_retries_is_how_many_failed_attempts_may_go_back_into_the_session() {
        let (mut rig, run, hub) = built();
        rig.config.limits.gate_retries = 1;
        assert_eq!(
            gated(&mut rig, &run, 101, FAIL_TAIL),
            GateStep::SentBack { attempt: 1 }
        );
        reported_again(&mut rig, &run, &hub, 2);
        place(&mut rig, &run, 2, 2);
        let step = ends(&mut rig, &run, 2, 2, 101, FAIL_TAIL);
        assert_stuck(
            &rig,
            &run,
            &step,
            "gate-retries-used-up",
            &format!("{}: `cargo test` failed (exit code 101)", failed_after(2)),
        );
        assert_eq!(
            step,
            GateStep::Stuck {
                reason: recorded(2, FAIL_OUTPUT)
            }
        );
        assert_eq!(sends(&rig).len(), 1);
    }

    #[test]
    fn a_run_whose_retries_run_out_keeps_its_build_workspace_once_after_its_session_ends() {
        let (mut rig, run, _hub) = built();
        rig.config.limits.gate_retries = 0;
        let step = gated(&mut rig, &run, 101, FAIL_TAIL);
        assert!(matches!(step, GateStep::Stuck { .. }), "{step:?}");
        let kept: Vec<usize> = rig
            .worker
            .host_calls()
            .into_iter()
            .filter(|(_, call)| {
                *call
                    == HostCall::Keep {
                        workspace: workspace(),
                    }
            })
            .map(|(before, _)| before)
            .collect();
        assert_eq!(kept.len(), 1, "{:?}", rig.worker.host_calls());
        let ended = rig
            .worker
            .calls()
            .iter()
            .position(|call| *call == end_of_build())
            .expect("the build session is ended");
        assert!(
            kept[0] > ended,
            "kept after call {} but ended at {ended}",
            kept[0]
        );
    }

    #[test]
    fn a_failed_attempt_is_stuck_at_once_when_no_retries_are_allowed() {
        let (mut rig, run, _hub) = built();
        rig.config.limits.gate_retries = 0;
        let step = gated(&mut rig, &run, 101, FAIL_TAIL);
        assert_stuck(
            &rig,
            &run,
            &step,
            "gate-retries-used-up",
            &format!("{}: `cargo test` failed (exit code 101)", failed_after(1)),
        );
        assert_eq!(sends(&rig), vec![]);
    }

    #[test]
    fn the_failing_output_is_kept_from_the_stuck_comment_and_prepared_for_the_ledger() {
        let (mut rig, run, _hub) = built();
        rig.config.limits.gate_retries = 0;
        let tail =
            "$ cargo test\nthe output names SECRET-OUTPUT\nsetup failed: cargo test exited 101\n";
        let step = gated(&mut rig, &run, 101, tail);
        let GateStep::Stuck { reason } = &step else {
            panic!("expected stuck, got {step:?}");
        };
        assert!(reason.contains("SECRET-OUTPUT"), "{reason}");
        assert_eq!(*reason, recorded(1, "the output names SECRET-OUTPUT\n"));
        assert!(
            rig.sim
                .comments()
                .iter()
                .all(|comment| !comment.contains("SECRET-OUTPUT"))
        );
    }

    #[test]
    fn a_timed_out_command_is_named_in_the_stuck_comment_with_its_time_limit() {
        let (mut rig, run, _hub) = built();
        rig.config.limits.gate_retries = 0;
        let tail = "$ cargo test\nsetup failed: cargo test ran past 1800 s and was stopped\n";
        let step = gated(&mut rig, &run, 124, tail);
        assert_stuck(
            &rig,
            &run,
            &step,
            "gate-retries-used-up",
            &format!(
                "{}: `cargo test` failed (ran longer than 30 minutes)",
                failed_after(1)
            ),
        );
    }

    #[test]
    fn a_gate_failure_fixed_in_one_cycle_spends_one_retry() {
        let (mut rig, run, hub) = built();
        rig.config.limits.gate_retries = 1;
        assert_eq!(
            gated(&mut rig, &run, 101, FAIL_TAIL),
            GateStep::SentBack { attempt: 1 }
        );
        reported_again(&mut rig, &run, &hub, 2);
        place(&mut rig, &run, 2, 2);
        assert_eq!(
            ends(&mut rig, &run, 2, 2, 0, PASS_TAIL),
            GateStep::Passed { pr: 12 }
        );
        let attempts: Vec<u64> = rig
            .events(&run)
            .iter()
            .filter(|event| event.event == "gate_checkout")
            .map(|event| event.data["attempt"].as_u64().unwrap())
            .collect();
        assert_eq!(attempts, [1, 2]);
        assert!(calls(&rig).contains(&archive_of(gate_ws(1))));
        assert!(calls(&rig).contains(&archive_of(gate_ws(2))));
    }

    #[test]
    fn a_moved_head_spends_a_retry_like_a_failed_gate() {
        let (mut rig, run, hub) = built();
        rig.config.limits.gate_retries = 0;
        place(&mut rig, &run, 1, 1);
        hub.set_head(MOVED);
        let step = ends(&mut rig, &run, 1, 1, 0, PASS_TAIL);
        assert_stuck(&rig, &run, &step, "head-kept-moving", HEAD_KEPT_MOVING);
        assert_eq!(creates(&rig), 1);
        assert!(!has_step(&rig, &run, "gate-passed "));
    }

    fn sha(n: u32) -> String {
        format!("{n:040x}")
    }

    #[test]
    fn a_head_that_keeps_moving_ends_stuck() {
        let (mut rig, run, hub) = built();
        rig.config.limits.gate_retries = 2;
        let mut step = GateStep::NotReady;
        for k in 1..=3u32 {
            rig.worker.on_create(Ok(gate_ws(k)));
            let placed = go(&rig, &run);
            assert_eq!(placed, GateStep::Running, "gate {k}");
            show(&mut rig, &run, SessionState::Idle, 1, &[running(k)]);
            hub.set_head(&sha(k + 100));
            step = ends(&mut rig, &run, 1, k, 0, PASS_TAIL);
            if k < 3 {
                assert_eq!(step, GateStep::NotReady, "gate {k}");
            }
        }
        assert_stuck(&rig, &run, &step, "head-kept-moving", HEAD_KEPT_MOVING);
        assert_eq!(creates(&rig), 3, "no fourth gate is placed");
        assert!(!has_step(&rig, &run, "gate-passed "));
        let requested: Vec<String> = rig
            .steps(&run)
            .into_iter()
            .filter(|step| step.starts_with("gate-requested "))
            .collect();
        assert_eq!(requested.len(), 3);
        assert!(requested[1].contains(&sha(101)), "{requested:?}");
        assert!(requested[2].contains(&sha(102)), "{requested:?}");
    }
}

mod gate_github_says_the_pull_request_conflicts_with_its_base {
    use super::*;

    fn conflict_message() -> messages::Message {
        messages::gate_failed(
            &GateFailure::Conflict {
                base: "main".into(),
                paths: vec![],
            },
            BODY_PATH,
        )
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

    #[test]
    fn a_conflict_wakes_the_build_workspace_before_it_is_sent() {
        let (rig, run, hub) = built();
        hub.set_mergeable("CONFLICTING");
        assert_eq!(
            go_without_a_slot(&rig, &run),
            GateStep::SentBack { attempt: 1 }
        );
        woke_before_the_send(&rig);
    }

    #[test]
    fn a_building_run_is_sent_the_conflict_without_waiting_for_a_gate_slot() {
        let (rig, run, hub) = built();
        hub.set_mergeable("CONFLICTING");
        assert_eq!(
            go_without_a_slot(&rig, &run),
            GateStep::SentBack { attempt: 1 }
        );
        assert_eq!(creates(&rig), 0);
        assert_eq!(sends(&rig), vec![sent(1, conflict_message())]);
        let lines: Vec<_> = rig
            .events(&run)
            .into_iter()
            .filter(|event| event.event == "gate_command")
            .collect();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].data["attempt"], 1);
        assert_eq!(lines[0].data["exit_code"], 1);
        assert_eq!(event_count(&rig, &run, "gate_checkout"), 0);
    }

    #[test]
    fn an_unknown_answer_is_gated_as_before_and_waits_for_a_slot() {
        let (rig, run, hub) = built();
        hub.set_mergeable("UNKNOWN");
        assert_eq!(go_without_a_slot(&rig, &run), GateStep::Queued);
        no_writes(&rig);
        assert_eq!(calls(&rig), vec![]);
        assert_eq!(
            rig.steps(&run)
                .iter()
                .filter(|s| s.starts_with("gate-") && !s.starts_with("gate-queued "))
                .count(),
            0
        );
    }

    fn merge_codes(rig: &Rig, run: &RunId) -> Vec<i64> {
        rig.events(run)
            .iter()
            .filter(|event| event.event == "gate_command" && event.data["command"] == MERGE_COMMAND)
            .map(|event| event.data["exit_code"].as_i64().unwrap())
            .collect()
    }

    #[test]
    fn a_conflict_of_a_queued_attempt_is_recorded_gone_and_recorded_again_when_it_returns() {
        let (mut rig, run, hub) = built();
        assert_eq!(go_without_a_slot(&rig, &run), GateStep::Queued);

        hub.set_mergeable("CONFLICTING");
        show(&mut rig, &run, SessionState::Unreachable, 1, &[]);
        assert_eq!(go_without_a_slot(&rig, &run), GateStep::NotReady);
        assert_eq!(merge_codes(&rig, &run), [1]);

        show(&mut rig, &run, SessionState::Idle, 1, &[]);
        hub.set_mergeable("UNKNOWN");
        assert_eq!(go_without_a_slot(&rig, &run), GateStep::Queued);
        assert_eq!(merge_codes(&rig, &run), [1]);

        hub.set_mergeable("MERGEABLE");
        for _ in 0..2 {
            assert_eq!(go_without_a_slot(&rig, &run), GateStep::Queued);
            assert_eq!(merge_codes(&rig, &run), [1, 0]);
        }
        let queued = |rig: &Rig| {
            rig.steps(&run)
                .iter()
                .filter(|step| step.starts_with("gate-queued "))
                .count()
        };
        assert_eq!(queued(&rig), 1);

        hub.set_mergeable("CONFLICTING");
        show(&mut rig, &run, SessionState::Unreachable, 1, &[]);
        assert_eq!(go_without_a_slot(&rig, &run), GateStep::NotReady);
        assert_eq!(merge_codes(&rig, &run), [1, 0, 1]);
        assert!(!has_step(&rig, &run, "gate-failing"));
    }

    fn placed_after_a_conflict_that_is_gone() -> (Rig, RunId, Arc<Hub>) {
        let (mut rig, run, hub) = built();
        rig.config.gate = vec!["cargo fmt".into(), "cargo test".into()];
        hub.set_mergeable("CONFLICTING");
        show(&mut rig, &run, SessionState::Unreachable, 1, &[]);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        show(&mut rig, &run, SessionState::Idle, 1, &[]);
        hub.set_mergeable("MERGEABLE");
        place(&mut rig, &run, 1, 1);
        assert_eq!(merge_codes(&rig, &run), [1, 0]);
        (rig, run, hub)
    }

    fn gate_lines(rig: &Rig, run: &RunId) -> Vec<(String, i64)> {
        rig.events(run)
            .iter()
            .filter(|event| event.event == "gate_command" && event.data["command"] != MERGE_COMMAND)
            .map(|event| {
                (
                    event.data["command"].as_str().unwrap().to_owned(),
                    event.data["exit_code"].as_i64().unwrap(),
                )
            })
            .collect()
    }

    #[test]
    fn a_gate_that_passes_after_a_conflict_is_gone_records_each_of_its_commands() {
        let (mut rig, run, _hub) = placed_after_a_conflict_that_is_gone();
        assert_eq!(
            ends(&mut rig, &run, 1, 1, 0, "$ cargo fmt\n$ cargo test\n"),
            GateStep::Passed { pr: 12 }
        );
        assert_eq!(
            gate_lines(&rig, &run),
            [("cargo fmt".to_owned(), 0), ("cargo test".to_owned(), 0)]
        );
        let pass = read_progress(&rig.events(&run)).pass.unwrap();
        let ran: Vec<String> = commands_ran(&pass)
            .into_iter()
            .map(|result| result.command)
            .collect();
        assert_eq!(ran, rig.config.gate);
    }

    #[test]
    fn a_gate_that_fails_after_a_conflict_is_gone_records_the_command_that_failed() {
        let (mut rig, run, _hub) = placed_after_a_conflict_that_is_gone();
        assert_eq!(
            ends(&mut rig, &run, 1, 1, 101, FAIL_TAIL),
            GateStep::SentBack { attempt: 1 }
        );
        assert_eq!(gate_lines(&rig, &run), [("cargo test".to_owned(), 101)]);
    }

    #[test]
    fn a_mergeable_answer_runs_the_gates_own_checkout_and_merge() {
        let (rig, run, _hub) = built();
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert_eq!(creates(&rig), 1);
        assert_eq!(sends(&rig), vec![]);
    }

    #[test]
    fn the_conflict_counts_toward_gate_retries_like_a_checkout_conflict() {
        let (mut rig, run, hub) = built();
        rig.config.limits.gate_retries = 1;
        hub.set_mergeable("CONFLICTING");
        for attempt in 1..=2 {
            assert_eq!(go(&rig, &run), GateStep::SentBack { attempt });
            reported_again(&mut rig, &run, &hub, u64::from(attempt) + 1);
        }
        let step = go(&rig, &run);
        assert_stuck(
            &rig,
            &run,
            &step,
            "gate-retries-used-up",
            "the gate failed after 3 attempts: the branch conflicts with the base branch main",
        );
        assert_eq!(sends(&rig).len(), 2);
    }

    #[test]
    fn a_conflict_on_the_last_attempt_is_stuck_with_a_fixed_public_line_and_the_paths_in_the_ledger()
     {
        let (mut rig, run, hub) = built();
        rig.config.limits.gate_retries = 0;
        hub.set_mergeable("CONFLICTING");
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        reported_again(&mut rig, &run, &hub, 2);
        let step = go(&rig, &run);
        assert_stuck(
            &rig,
            &run,
            &step,
            "gate-retries-used-up",
            "the gate failed after 2 attempts: the branch conflicts with the base branch main",
        );
        let GateStep::Stuck { reason } = step else {
            unreachable!()
        };
        assert_eq!(
            reason,
            format!(
                "the gate failed after 2 attempts\n\n{}",
                messages::prepare_output_tail(&messages::merge_conflict_text("main", &[]))
            )
        );
    }
}

mod gate_a_closed_issue {
    use super::*;

    #[test]
    fn held_by_the_snapshot_is_open_with_no_read() {
        let (mut rig, run, _hub) = built();
        rig.sim.set_closed(true);
        rig.snapshot = Some(snapshot_holding(&["factory:building"], &[LOGIN], UPDATED));
        assert_ne!(go(&rig, &run), GateStep::Abandoned);
        assert!(!rig.finished(&run));
        assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 0);
    }

    #[test]
    fn that_left_the_snapshot_is_read_live_and_abandons_the_run() {
        let (mut rig, run, _hub) = built();
        rig.sim.set_closed(true);
        rig.snapshot = Some(snapshot_without_the_issue());
        assert_eq!(go(&rig, &run), GateStep::Abandoned);
        assert!(rig.finished(&run));
        assert_eq!(issue_views(&rig.sim.calls(), ISSUE), 1);
    }

    #[test]
    fn ends_the_run_writes_nothing_on_github_runs_no_command_and_archives_once() {
        let (rig, run, _hub) = built();
        rig.sim.set_closed(true);
        assert_eq!(go(&rig, &run), GateStep::Abandoned);
        no_writes(&rig);
        assert_eq!(calls(&rig), vec![end_of_build()]);
        assert!(rig.finished(&run));
        let last = rig.events(&run).pop().unwrap();
        assert_eq!(last.data["outcome"], "stuck");
        assert_eq!(last.cause.unwrap()["reason"], "issue-closed");
    }

    #[test]
    fn whose_archive_fails_is_an_error_with_nothing_written_and_the_next_call_ends_it() {
        let (rig, run, _hub) = built();
        rig.sim.set_closed(true);
        rig.worker
            .on_end_sessions(Err(WorkerError::Failed("the end was refused".into())));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Worker(_))));
        assert!(!rig.finished(&run));
        no_writes(&rig);
        assert_eq!(go(&rig, &run), GateStep::Abandoned);
        assert!(rig.finished(&run));
    }

    #[test]
    fn that_cannot_be_read_is_an_error_and_never_an_abandon() {
        let (rig, run, _hub) = built();
        rig.sim.set_closed(true);
        rig.sim.fail("issue view", 1);
        assert!(matches!(try_go(&rig, &run), Err(RunError::Tracker(_))));
        assert!(!rig.finished(&run));
        assert_eq!(calls(&rig), vec![]);
    }

    #[test]
    fn is_not_asked_about_for_a_run_the_gate_would_not_look_at() {
        let (rig, run, _hub) = built();
        rig.sim.set_closed(true);
        rig.moved(&run, State::Building, State::PrOpen);
        rig.step(&run, "build-session-ended");
        rig.step(&run, "build-archived");
        let before = rig.sim.calls().len();
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(rig.sim.calls().len(), before);
    }

    #[test]
    fn closed_by_a_merge_before_the_gate_passed_is_the_runs_own_finish_not_an_abandon() {
        let (rig, run, hub) = built();
        rig.sim.set_closed(true);
        hub.set_state("MERGED");
        assert_eq!(go(&rig, &run), GateStep::Ended);
        let last = rig.events(&run).pop().unwrap();
        assert_eq!(last.event, "finished");
        assert_eq!(last.data["pr_end"], "merged");
        assert_ne!(last.data["outcome"], "stuck");
        no_writes(&rig);
    }

    #[test]
    fn closed_by_the_merge_of_a_pull_request_whose_pass_is_recorded_is_finished_without_marking_it_ready()
     {
        let (mut rig, run, hub) = built();
        rig.config.required_checks = vec!["ci".into()];
        hub.set_checks(HEAD, &[("ci", "in_progress", None)]);
        assert_eq!(gated(&mut rig, &run, 0, PASS_TAIL), GateStep::ChecksPending);
        rig.sim.set_closed(true);
        hub.set_state("MERGED");
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert!(
            !rig.sim
                .writes()
                .iter()
                .any(|w| w.contains("pr ready 12") || w.contains("pr comment"))
        );
        assert_eq!(rig.sim.labels(), ["factory:pr-open"]);
        assert!(!rig.finished(&run));
    }

    #[test]
    fn while_its_pull_request_is_closed_unmerged_is_abandoned() {
        let (rig, run, hub) = built();
        rig.sim.set_closed(true);
        hub.set_state("CLOSED");
        assert_eq!(go(&rig, &run), GateStep::Abandoned);
        assert_eq!(creates(&rig), 0);
        no_writes(&rig);
    }
}

mod gate_a_run_stopped_by_hand {
    use super::*;

    fn stop(rig: &Rig, run: &RunId) {
        rig.write(run, Event::StopRequested { by: "tom".into() });
    }

    #[test]
    fn is_finished_as_stuck_by_hand_and_runs_no_command() {
        let (rig, run, _hub) = built();
        stop(&rig, &run);
        let step = go(&rig, &run);
        assert_stuck(&rig, &run, &step, "stop-requested", STOPPED_BY_HAND);
        assert_eq!(creates(&rig), 0);
    }

    #[test]
    fn is_ended_as_a_closed_issue_first_when_the_issue_was_closed_too() {
        let (rig, run, _hub) = built();
        stop(&rig, &run);
        rig.sim.set_closed(true);
        assert_eq!(go(&rig, &run), GateStep::Abandoned);
        no_writes(&rig);
    }

    #[test]
    fn is_not_stopped_by_the_gate_once_its_pull_request_is_open_and_waiting() {
        let (rig, run, _hub) = built();
        rig.moved(&run, State::Building, State::PrOpen);
        rig.step(&run, "build-session-ended");
        rig.step(&run, "build-archived");
        stop(&rig, &run);
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert!(!rig.finished(&run));
        assert_eq!(calls(&rig), vec![]);
    }
}

mod gate_every_call_can_fail_and_the_gate_is_called_again {
    use super::*;

    type Arrange = fn(&mut Rig, &Hub);

    fn complete(rig: &mut Rig, run: &RunId, code: i32, tail: &str) -> GateStep {
        for _ in 0..60 {
            match try_go(rig, run) {
                Err(
                    RunError::LeaseLost(_)
                    | RunError::Tracker(_)
                    | RunError::Worker(_)
                    | RunError::Send(_),
                ) => rig.guard = Box::new(AlwaysHeld(1)),
                Err(error) => panic!("{error:?}"),
                Ok(GateStep::Running) => {
                    show(rig, run, SessionState::Idle, 1, &[exited(1, code)]);
                    for _ in 0..3 {
                        rig.worker.on_tail(Ok(tail.into()));
                    }
                }
                Ok(step) => return step,
            }
        }
        panic!("the pass did not settle");
    }

    fn fresh(arrange: Arrange) -> (Rig, RunId, Arc<Hub>) {
        let (mut rig, run, hub) = built();
        arrange(&mut rig, &hub);
        for _ in 0..3 {
            rig.worker.on_create(Ok(gate_ws(1)));
        }
        (rig, run, hub)
    }

    fn markers(rig: &Rig, run: &RunId) -> Vec<String> {
        rig.steps(run)
            .into_iter()
            .filter(|step| {
                ["gate-", "build-", "send-typed"]
                    .iter()
                    .any(|prefix| step.starts_with(prefix))
            })
            .map(|step| step.lines().next().unwrap_or_default().to_owned())
            .collect()
    }

    fn same_after_a_cut_at_every_check(arrange: Arrange, code: i32, tail: &str) {
        let (mut rig, run, _hub) = fresh(arrange);
        let step = complete(&mut rig, &run, code, tail);
        let (worker, comments, labels) = (calls(&rig), rig.sim.comments(), rig.sim.labels());
        let steps = markers(&rig, &run);
        for checks in 1..=30 {
            let (mut rig, run, _hub) = fresh(arrange);
            rig.guard = Box::new(HeldFor::new(checks));
            assert_eq!(complete(&mut rig, &run, code, tail), step, "{checks}");
            assert_eq!(calls(&rig), worker, "{checks}: worker calls");
            assert_eq!(rig.sim.comments(), comments, "{checks}: comments");
            assert_eq!(rig.sim.labels(), labels, "{checks}");
            assert_eq!(markers(&rig, &run), steps, "{checks}: recorded steps");
        }
    }

    fn same_after_a_failed_call(arrange: Arrange, code: i32, tail: &str, needles: &[&str]) {
        let (mut rig, run, _hub) = fresh(arrange);
        let step = complete(&mut rig, &run, code, tail);
        let (worker, comments, labels) = (calls(&rig), rig.sim.comments(), rig.sim.labels());
        for needle in needles {
            for lost in [false, true] {
                let (mut rig, run, hub) = fresh(arrange);
                if *needle == "pr view" || *needle == "check-runs" {
                    hub.fail(needle, 1);
                } else if lost {
                    rig.sim.lose(needle, 1);
                } else {
                    rig.sim.fail(needle, 1);
                }
                assert_eq!(
                    complete(&mut rig, &run, code, tail),
                    step,
                    "{needle} {lost}"
                );
                assert_eq!(calls(&rig), worker, "{needle} {lost}: worker calls");
                assert_eq!(rig.sim.comments(), comments, "{needle} {lost}: comments");
                assert_eq!(rig.sim.labels(), labels, "{needle} {lost}");
            }
        }
    }

    fn nothing(_: &mut Rig, _: &Hub) {}

    fn with_checks(rig: &mut Rig, hub: &Hub) {
        rig.config.required_checks = vec!["ci".into()];
        hub.set_checks(HEAD, &[("ci", "completed", Some("success"))]);
    }

    fn with_a_failed_check(rig: &mut Rig, hub: &Hub) {
        rig.config.required_checks = vec!["ci".into()];
        hub.set_checks(HEAD, &[("ci", "completed", Some("failure"))]);
    }

    fn no_retries(rig: &mut Rig, _: &Hub) {
        rig.config.limits.gate_retries = 0;
    }

    fn conflicting(_: &mut Rig, hub: &Hub) {
        hub.set_mergeable("CONFLICTING");
    }

    fn a_failed_check_and_no_retries(rig: &mut Rig, hub: &Hub) {
        with_a_failed_check(rig, hub);
        no_retries(rig, hub);
    }

    #[test]
    fn the_failed_check_with_no_retry_left_survives_a_cut_at_every_check() {
        same_after_a_cut_at_every_check(a_failed_check_and_no_retries, 0, PASS_TAIL);
        let stuck = |rig: &Rig, run: &RunId| {
            rig.events(run)
                .into_iter()
                .filter(|event| event.event == "stuck")
                .map(|event| event.data)
                .collect::<Vec<_>>()
        };
        let (mut rig, run, _hub) = fresh(a_failed_check_and_no_retries);
        complete(&mut rig, &run, 0, PASS_TAIL);
        let whole = stuck(&rig, &run);
        assert_eq!(whole.len(), 1);
        assert!(
            whole[0].to_string().contains("ci"),
            "the failed check is named: {whole:?}"
        );
        for checks in 1..=30 {
            let (mut rig, run, _hub) = fresh(a_failed_check_and_no_retries);
            rig.guard = Box::new(HeldFor::new(checks));
            complete(&mut rig, &run, 0, PASS_TAIL);
            assert_eq!(stuck(&rig, &run), whole, "{checks}");
        }
    }

    #[test]
    fn the_pass_path_survives_a_failure_of_each_call() {
        same_after_a_cut_at_every_check(nothing, 0, PASS_TAIL);
        same_after_a_failed_call(
            nothing,
            0,
            PASS_TAIL,
            &["pr ready", "pr comment", "issue edit", "issue comment"],
        );
    }

    #[test]
    fn a_pass_cut_short_at_each_write_and_repeated_writes_nothing_twice() {
        let (mut rig, run, _hub) = fresh(nothing);
        complete(&mut rig, &run, 0, PASS_TAIL);
        let comments = rig.sim.comments();
        assert_eq!(
            comments
                .iter()
                .filter(|c| c.contains("Factory gate: passed"))
                .count(),
            1
        );
        for checks in 1..=30 {
            let (mut rig, run, _hub) = fresh(nothing);
            rig.guard = Box::new(HeldFor::new(checks));
            complete(&mut rig, &run, 0, PASS_TAIL);
            assert_eq!(
                rig.sim
                    .comments()
                    .iter()
                    .filter(|c| c.contains("Factory gate: passed"))
                    .count(),
                1,
                "{checks}"
            );
            for (what, count) in [
                ("create", creates(&rig)),
                (
                    "end of sessions",
                    calls(&rig).iter().filter(|c| **c == end_of_build()).count(),
                ),
                (
                    "build archive",
                    calls(&rig)
                        .iter()
                        .filter(|c| **c == archive_of(workspace()))
                        .count(),
                ),
                (
                    "gate archive",
                    calls(&rig)
                        .iter()
                        .filter(|c| **c == archive_of(gate_ws(1)))
                        .count(),
                ),
            ] {
                assert_eq!(count, 1, "{checks}: {what}");
            }
        }
    }

    #[test]
    fn the_pass_path_with_required_checks_survives_a_failure_of_each_call() {
        same_after_a_cut_at_every_check(with_checks, 0, PASS_TAIL);
        same_after_a_failed_call(
            with_checks,
            0,
            PASS_TAIL,
            &["check-runs", "pr ready", "pr comment", "issue edit"],
        );
    }

    #[test]
    fn the_sent_back_path_survives_a_failure_of_each_call() {
        same_after_a_cut_at_every_check(nothing, 101, FAIL_TAIL);
        same_after_a_failed_call(nothing, 101, FAIL_TAIL, &["pr view"]);
    }

    #[test]
    fn the_failed_check_path_survives_a_failure_of_each_call() {
        same_after_a_cut_at_every_check(with_a_failed_check, 0, PASS_TAIL);
        same_after_a_failed_call(with_a_failed_check, 0, PASS_TAIL, &["check-runs"]);
    }

    #[test]
    fn the_exhausted_path_survives_a_failure_of_each_call() {
        same_after_a_cut_at_every_check(no_retries, 101, FAIL_TAIL);
        same_after_a_failed_call(no_retries, 101, FAIL_TAIL, &["issue comment", "issue edit"]);
    }

    #[test]
    fn a_call_cut_short_after_the_conflict_line_counts_the_attempt_once() {
        same_after_a_cut_at_every_check(conflicting, 0, PASS_TAIL);
        let (mut rig, run, _hub) = fresh(conflicting);
        rig.guard = Box::new(HeldFor::new(5));
        assert_eq!(
            complete(&mut rig, &run, 0, PASS_TAIL),
            GateStep::SentBack { attempt: 1 }
        );
        assert_eq!(event_count(&rig, &run, "gate_command"), 1);
        assert_eq!(event_count(&rig, &run, "gate_sent_back"), 1);
    }

    mod a_lease_lost_between_the_conflict_line_and_the_send_back {
        use super::*;

        #[test]
        fn counts_the_attempt_once_at_every_cut() {
            let mut between = 0;
            for checks in 0..=30 {
                let (mut rig, run, _hub) = fresh(conflicting);
                rig.guard = Box::new(HeldFor::new(checks));
                match try_go(&rig, &run) {
                    Ok(step) => assert_eq!(step, GateStep::SentBack { attempt: 1 }, "{checks}"),
                    Err(error) => {
                        assert!(
                            matches!(error, RunError::LeaseLost(_)),
                            "{checks}: {error:?}"
                        );
                        if event_count(&rig, &run, "gate_command") == 1
                            && !has_step(&rig, &run, "gate-failing")
                        {
                            between += 1;
                        }
                        assert_eq!(
                            complete(&mut rig, &run, 0, PASS_TAIL),
                            GateStep::SentBack { attempt: 1 },
                            "{checks}"
                        );
                    }
                }
                assert_eq!(event_count(&rig, &run, "gate_command"), 1, "{checks}");
                assert_eq!(event_count(&rig, &run, "gate_sent_back"), 1, "{checks}");
            }
            assert!(between > 0, "no cut fell after the conflict line");
        }
    }

    #[test]
    fn a_moved_head_survives_a_failure_of_each_call() {
        for checks in 1..=12 {
            let (mut rig, run, hub) = fresh(no_retries);
            rig.guard = Box::new(HeldFor::new(checks));
            assert_eq!(go_placing(&mut rig, &run), GateStep::Running, "{checks}");
            hub.set_head(MOVED);
            show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
            rig.worker.on_tail(Ok(PASS_TAIL.into()));
            let mut step = None;
            for _ in 0..6 {
                match try_go(&rig, &run) {
                    Err(_) => rig.guard = Box::new(AlwaysHeld(1)),
                    Ok(done) => {
                        step = Some(done);
                        break;
                    }
                }
            }
            let step = step.expect("a settled pass");
            assert_stuck(&rig, &run, &step, "head-kept-moving", HEAD_KEPT_MOVING);
            assert_eq!(step_count(&rig, &run, "gate-head-moved "), 1, "{checks}");
        }
    }

    fn go_placing(rig: &mut Rig, run: &RunId) -> GateStep {
        for _ in 0..6 {
            match try_go(rig, run) {
                Err(_) => rig.guard = Box::new(AlwaysHeld(1)),
                Ok(step) => return step,
            }
        }
        panic!("the gate was never placed");
    }
}

mod gate_ported_binding_and_the_head {
    use super::*;

    fn launched(
        branch: Option<&str>,
        resumed: Option<&str>,
        base: Option<&str>,
    ) -> (Rig, RunId, Arc<Hub>) {
        built_launch(Rig::new(), branch, resumed, base)
    }

    #[test]
    fn a_pr_on_the_launch_branch_of_the_sessions_worktree_is_gated() {
        let (mut rig, run, hub) = launched(Some("fac/8-9"), None, Some("main"));
        hub.edit(12, |pull| pull.head_ref = "fac/8-9".into());
        assert_eq!(
            gated(&mut rig, &run, 0, PASS_TAIL),
            GateStep::Passed { pr: 12 }
        );
    }

    #[test]
    fn binds_a_pull_request_on_the_branch_an_earlier_attempt_worked_on_at_gate_time_too() {
        let (mut rig, run, hub) = built();
        hub.edit(12, |pull| pull.head_ref = "t3code/old".into());
        rig.write(
            &run,
            Event::BranchBound {
                pr: 12,
                branch: "t3code/old".into(),
            },
        );
        assert_eq!(
            gated(&mut rig, &run, 0, PASS_TAIL),
            GateStep::Passed { pr: 12 }
        );
    }

    #[test]
    fn binds_a_pull_request_on_a_branch_the_session_made_at_gate_time_too() {
        let (mut rig, run, hub) = built();
        hub.edit(12, |pull| pull.head_ref = "t3/kpi-push-screen".into());
        rig.write(
            &run,
            Event::BranchBound {
                pr: 12,
                branch: "t3/kpi-push-screen".into(),
            },
        );
        assert_eq!(
            gated(&mut rig, &run, 0, PASS_TAIL),
            GateStep::Passed { pr: 12 }
        );
    }

    #[test]
    fn a_session_with_no_branch_at_gate_time_fails_closed() {
        let (rig, run, _hub) = launched(None, None, Some("main"));
        let step = go(&rig, &run);
        assert_stuck(
            &rig,
            &run,
            &step,
            "pr-not-bound",
            "the session reported PR #12 but the session has no branch",
        );
        assert_eq!(creates(&rig), 0);
    }

    #[test]
    fn is_accepted_from_the_branch_the_run_resumed_from() {
        let (mut rig, run, hub) = launched(Some(BRANCH), Some("t3code/old"), Some("main"));
        hub.edit(12, |pull| pull.head_ref = "t3code/old".into());
        assert_eq!(
            gated(&mut rig, &run, 0, PASS_TAIL),
            GateStep::Passed { pr: 12 }
        );
        assert_eq!(creates(&rig), 1, "the gate ran on the pull request");
    }

    #[test]
    fn a_checkout_that_reports_the_head_in_capitals_is_at_the_same_commit() {
        let (mut rig, run, hub) = built();
        hub.set_head(&HEAD.to_uppercase());
        assert_eq!(
            gated(&mut rig, &run, 0, PASS_TAIL),
            GateStep::Passed { pr: 12 }
        );
        assert!(has_step(&rig, &run, &format!("gate-requested 1 1 {HEAD}")));
    }
}

mod gate_ported_the_launch_base {
    use super::*;

    #[test]
    fn a_run_with_no_base_on_its_launch_line_keeps_the_projects_base() {
        let (rig, run, hub) = built_launch(Rig::new(), Some(BRANCH), None, None);
        assert_eq!(go(&rig, &run), GateStep::Running);
        assert!(
            hub.reads()
                .iter()
                .any(|read| read.contains("git/ref/heads/main"))
        );
    }

    #[test]
    fn gates_against_that_bases_tip_and_a_move_of_any_base_does_not_re_gate() {
        let (mut rig, run, hub) = built_launch(Rig::new(), Some(BRANCH), None, Some("release/2"));
        hub.edit(12, |pull| pull.base = "release/2".into());
        hub.set_tip("release/2", MOVED);
        place(&mut rig, &run, 1, 1);
        assert!(has_step(
            &rig,
            &run,
            &format!("gate-requested 1 1 {HEAD} {MOVED}")
        ));
        hub.set_tip("release/2", HEAD);
        hub.set_tip("main", HEAD);
        assert_eq!(
            ends(&mut rig, &run, 1, 1, 0, PASS_TAIL),
            GateStep::Passed { pr: 12 }
        );
        assert_eq!(creates(&rig), 1);
    }

    #[test]
    fn a_base_that_moved_while_the_commands_ran_does_not_rerun_the_gate() {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        hub.set_tip("main", MOVED);
        assert_eq!(
            ends(&mut rig, &run, 1, 1, 0, PASS_TAIL),
            GateStep::Passed { pr: 12 }
        );
        assert_eq!(creates(&rig), 1);
    }
}

mod gate_ported_the_decision_that_the_gate_passed_is_in_the_ledger {
    use super::*;

    fn passed_then_died() -> (Rig, RunId, Arc<Hub>) {
        let (mut rig, run, hub) = built();
        place(&mut rig, &run, 1, 1);
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
        rig.worker.on_tail(Ok(PASS_TAIL.into()));
        rig.worker
            .on_end_sessions(Err(WorkerError::Failed("the machine is busy".into())));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Worker(_))));
        (rig, run, hub)
    }

    #[test]
    fn a_recorded_pass_is_finished_without_the_commands_and_stops_the_session_once() {
        let (rig, run, hub) = passed_then_died();
        hub.set_draft(false);
        let before = calls(&rig).len();
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(
            calls(&rig).split_off(before),
            vec![end_of_build(), archive_of(workspace())]
        );
        assert_eq!(creates(&rig), 1);
        assert_eq!(rig.sim.labels(), ["factory:pr-open"]);
    }

    #[test]
    fn the_rebuilt_results_are_the_last_full_run_of_the_passed_attempt() {
        let (mut rig, run, _hub) = built();
        rig.config.gate = vec!["cargo fmt".into(), "cargo test".into()];
        let line = |command: &str, ms: u64| Event::GateCommand {
            attempt: 1,
            command: command.into(),
            exit_code: 0,
            duration_ms: ms,
        };
        rig.write(&run, line("cargo fmt", 999));
        rig.write(&run, line("cargo fmt", 1_234));
        rig.write(&run, line("cargo test", 5_678));
        rig.step(&run, &format!("gate-passed {HEAD} 2"));
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        let comment = rig
            .sim
            .comments()
            .into_iter()
            .find(|comment| comment.contains("Factory gate: passed"))
            .expect("the results");
        assert!(comment.contains("`cargo fmt` | 0 | 1.2 s"), "{comment}");
        assert!(comment.contains("`cargo test` | 0 | 5.7 s"), "{comment}");
        assert!(!comment.contains("1.0 s"), "{comment}");
    }

    #[test]
    fn a_step_that_is_not_exactly_gate_passed_and_a_commit_id_is_ignored() {
        for text in [
            "gate-passed",
            "gate-passed ",
            "gate-passed 4f1c2d3",
            "gate-passed zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
            "gate-passed 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
            "gate-passed 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 0",
            "gate-passed 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 02",
            "gate-passed 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 2 3",
            "gate-passed 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 two",
            "Gate-passed 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 2",
            "xgate-passed 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 2",
        ] {
            let (rig, run, hub) = built();
            rig.step(&run, text);
            hub.set_draft(false);
            assert_eq!(go(&rig, &run), GateStep::Running, "{text}");
            assert!(
                !rig.sim.writes().iter().any(|w| w.contains("pr ready 12")),
                "{text}"
            );
        }
    }

    #[test]
    fn advance_says_a_run_that_is_already_pr_open_passed_and_writes_nothing() {
        let (mut rig, run, hub) = built();
        gated(&mut rig, &run, 0, PASS_TAIL);
        let events = rig.events(&run).len();
        let reads = hub.reads().len();
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(rig.events(&run).len(), events);
        assert_eq!(hub.reads().len(), reads);
        assert_eq!(rig.events(&run).last().unwrap().event, "step_changed");
    }

    #[test]
    fn a_pr_merged_while_the_daemon_was_down_does_not_undo_a_recorded_pass() {
        let mut cut_after_the_pass = 0;
        for checks in 1..=12 {
            let (mut rig, run, hub) = built();
            place(&mut rig, &run, 1, 1);
            show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
            rig.worker.on_tail(Ok(PASS_TAIL.into()));
            rig.guard = Box::new(HeldFor::new(checks));
            if try_go(&rig, &run).is_ok() {
                continue;
            }
            rig.guard = Box::new(AlwaysHeld(1));
            if !has_step(&rig, &run, "gate-passed ") {
                continue;
            }
            cut_after_the_pass += 1;
            hub.set_state("MERGED");
            hub.set_draft(false);
            let comments = rig.sim.comments().len();
            assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 }, "{checks}");
            assert!(rig.sim.comments().len() <= comments + 1, "{checks}");
            assert!(
                rig.sim
                    .comments()
                    .iter()
                    .all(|comment| !comment.contains("could not finish")),
                "{checks}"
            );
            assert_eq!(rig.sim.labels(), ["factory:pr-open"], "{checks}");
        }
        assert!(cut_after_the_pass > 0);
    }

    #[test]
    fn a_pr_that_is_gone_while_the_daemon_was_down_does_not_undo_a_recorded_pass_either() {
        let (rig, run, hub) = passed_then_died();
        hub.remove_pull();
        assert_eq!(go(&rig, &run), GateStep::Passed { pr: 12 });
        assert_eq!(rig.sim.labels(), ["factory:pr-open"]);
    }
}

mod gate_ported_sent_back_cases {
    use super::*;

    fn sent_back_once() -> (Rig, RunId, Arc<Hub>) {
        let (mut rig, run, hub) = built();
        assert_eq!(
            gated(&mut rig, &run, 101, FAIL_TAIL),
            GateStep::SentBack { attempt: 1 }
        );
        (rig, run, hub)
    }

    #[test]
    fn a_send_that_reached_the_session_whose_next_run_asked_questions_is_never_gated() {
        let (mut rig, run, _hub) = built();
        place(&mut rig, &run, 1, 1);
        rig.worker.on_send(Err(SendRefused::Failed {
            reason: "the answer was lost".into(),
            prompts: Some(1),
        }));
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 101)]);
        rig.worker.on_tail(Ok(FAIL_TAIL.into()));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Send(_))));
        rig.worker.on_send(Err(SendRefused::CountRose { now: 2 }));
        show(&mut rig, &run, SessionState::Idle, 2, &[]);
        assert_eq!(go(&rig, &run), GateStep::SentBack { attempt: 1 });
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert_eq!(creates(&rig), 1);
    }

    #[test]
    fn advance_waits_after_a_sent_back_gate_even_for_a_run_that_has_no_ordinal_yet() {
        let (mut rig, run, _hub) = sent_back_once();
        show(&mut rig, &run, SessionState::Idle, 0, &[]);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert_eq!(creates(&rig), 1);
    }

    #[test]
    fn a_new_run_that_ends_without_a_done_line_after_a_sent_back_gate_is_read_like_any_other() {
        let (mut rig, run, _hub) = sent_back_once();
        show(&mut rig, &run, SessionState::Idle, 2, &[]);
        assert_eq!(go(&rig, &run), GateStep::NotReady);
        assert_eq!(creates(&rig), 1);
    }

    #[test]
    fn an_archive_that_fails_before_the_gate_gives_up_is_an_error_and_the_next_call_looks_again() {
        let (mut rig, run, _hub) = built();
        rig.config.limits.gate_retries = 0;
        place(&mut rig, &run, 1, 1);
        show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 101)]);
        rig.worker.on_tail(Ok(FAIL_TAIL.into()));
        rig.worker
            .on_end_sessions(Err(WorkerError::Failed("the machine is busy".into())));
        assert!(matches!(try_go(&rig, &run), Err(RunError::Worker(_))));
        assert!(!rig.finished(&run));
        assert_eq!(rig.sim.labels(), ["factory:building"]);
        let step = go(&rig, &run);
        assert!(matches!(step, GateStep::Stuck { .. }));
        assert!(rig.finished(&run));
    }
}

mod gate_ported_every_call_can_fail_variants {
    use super::*;

    fn complete_k(
        rig: &mut Rig,
        run: &RunId,
        turn: u64,
        k: u32,
        code: i32,
        tail: &str,
    ) -> GateStep {
        for _ in 0..80 {
            match try_go(rig, run) {
                Err(
                    RunError::LeaseLost(_)
                    | RunError::Tracker(_)
                    | RunError::Worker(_)
                    | RunError::Send(_),
                ) => rig.guard = Box::new(AlwaysHeld(1)),
                Err(error) => panic!("{error:?}"),
                Ok(GateStep::Running) => {
                    show(rig, run, SessionState::Idle, turn, &[exited(k, code)]);
                    for _ in 0..3 {
                        rig.worker.on_tail(Ok(tail.into()));
                    }
                }
                Ok(GateStep::NotReady) if k > 1 => {}
                Ok(step) => return step,
            }
        }
        panic!("the pass did not settle");
    }

    fn two_attempts(
        cut: Option<usize>,
        retries: u64,
        code: i32,
        tail: &str,
    ) -> (GateStep, Vec<Call>, Vec<String>, Vec<String>) {
        let (mut rig, run, hub) = built();
        rig.config.limits.gate_retries = retries;
        rig.worker.on_create(Ok(gate_ws(1)));
        rig.worker.on_create(Ok(gate_ws(2)));
        if let Some(checks) = cut {
            rig.guard = Box::new(HeldFor::new(checks));
        }
        assert_eq!(
            complete_k(&mut rig, &run, 1, 1, 101, FAIL_TAIL),
            GateStep::SentBack { attempt: 1 }
        );
        reported_again(&mut rig, &run, &hub, 2);
        let step = complete_k(&mut rig, &run, 2, 2, code, tail);
        (step, calls(&rig), rig.sim.comments(), rig.sim.labels())
    }

    fn same_for_every_cut(retries: u64, code: i32, tail: &str) {
        let baseline = two_attempts(None, retries, code, tail);
        for checks in 1..=40 {
            assert_eq!(
                two_attempts(Some(checks), retries, code, tail),
                baseline,
                "{checks}"
            );
        }
    }

    #[test]
    fn the_pass_path_with_provision_survives_a_failure_of_each_call() {
        let cut = |checks: Option<usize>| {
            let (mut rig, run, _hub) = built();
            rig.config.provision = vec!["npm ci".into()];
            for _ in 0..3 {
                rig.worker.on_create(Ok(gate_ws(1)));
            }
            if let Some(checks) = checks {
                rig.guard = Box::new(HeldFor::new(checks));
            }
            let step = {
                let mut out = GateStep::NotReady;
                for _ in 0..40 {
                    match try_go(&rig, &run) {
                        Err(_) => rig.guard = Box::new(AlwaysHeld(1)),
                        Ok(GateStep::Running) => {
                            show(&mut rig, &run, SessionState::Idle, 1, &[exited(1, 0)]);
                            for _ in 0..3 {
                                rig.worker
                                    .on_tail(Ok("$ npm ci\n$ cargo test\nok\n".into()));
                            }
                        }
                        Ok(step) => {
                            out = step;
                            break;
                        }
                    }
                }
                out
            };
            (step, calls(&rig), rig.sim.comments(), rig.sim.labels())
        };
        let baseline = cut(None);
        assert_eq!(baseline.0, GateStep::Passed { pr: 12 });
        for checks in 1..=30 {
            assert_eq!(cut(Some(checks)), baseline, "{checks}");
        }
    }

    #[test]
    fn the_failed_provision_path_survives_a_failure_of_each_call() {
        let cut = |checks: Option<usize>| {
            let (mut rig, run, _hub) = built();
            rig.config.provision = vec!["npm ci".into()];
            for _ in 0..3 {
                rig.worker.on_create(Ok(gate_ws(1)));
            }
            if let Some(checks) = checks {
                rig.guard = Box::new(HeldFor::new(checks));
            }
            complete_k(
                &mut rig,
                &run,
                1,
                1,
                1,
                "$ npm ci\nnpm ERR!\nsetup failed: npm ci exited 1\n",
            );
            (calls(&rig), rig.sim.comments(), rig.sim.labels())
        };
        let baseline = cut(None);
        assert_eq!(sends_of(&baseline.0), 1);
        for checks in 1..=30 {
            assert_eq!(cut(Some(checks)), baseline, "{checks}");
        }
    }

    fn sends_of(calls: &[Call]) -> usize {
        calls
            .iter()
            .filter(|call| matches!(call, Call::Send { .. }))
            .count()
    }

    #[test]
    fn a_pass_on_the_second_attempt_survives_a_failure_of_each_call() {
        same_for_every_cut(2, 0, PASS_TAIL);
    }

    #[test]
    fn the_exhausted_path_after_a_sent_back_attempt_survives_a_failure_of_each_call() {
        same_for_every_cut(1, 101, FAIL_TAIL);
    }
}

mod typed_step {
    use foundry_proto::factory::RunEvent;
    use serde_json::json;

    use super::super::{Log, step_text};
    use crate::factory::ledger::steps::gate_forms::{ACCEPTED, LENIENT, REJECTED};
    use crate::factory::ledger::testing::run;

    fn event_of(text: &str) -> RunEvent {
        let event = RunEvent {
            run: run(8),
            generation: 1,
            ts: String::new(),
            ms: 0,
            event: "step_changed".into(),
            data: json!({ "step": text }),
            cause: None,
        };
        assert_eq!(step_text(&event).as_deref(), Some(text));
        event
    }

    fn log_of(text: &str) -> Log {
        Log::read(&[event_of(text)])
    }

    const CI_WAIT: &str = "ci-waiting 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 0 main";

    fn clears_the_checks_wait(text: &str) -> bool {
        let log = Log::read(&[event_of(CI_WAIT), event_of(text)]);
        log.checks_wait.is_none()
    }

    fn read(variant: &str, log: &Log) -> bool {
        match variant {
            "GateRequested" => !log.gates.reqs.is_empty(),
            "GateCouldNotRun" => !log.gates.cnrs.is_empty(),
            "GateWaiting" => log.gates.waited == 1,
            "ChecksWaiting" => log.checks_wait.is_some(),
            "CiWaiting" => !log.ci.is_empty(),
            "GateHeadMoved" => !log.moved.is_empty(),
            "GateSessionRetried" => !log.gates.retried.is_empty(),
            "GateSessionStuck" => !log.session_stuck.is_empty(),
            "GateMovedWhilePending" => !log.free_moves.is_empty(),
            "GateFailing" => !log.failing.is_empty(),
            "GateReadyMarked" => !log.ready_marked.is_empty(),
            _ => unreachable!("{variant} is not read by the gate's log"),
        }
    }

    fn by_log(variant: &str) -> bool {
        matches!(
            variant,
            "GateRequested"
                | "GateCouldNotRun"
                | "GateWaiting"
                | "ChecksWaiting"
                | "CiWaiting"
                | "GateHeadMoved"
                | "GateSessionRetried"
                | "GateSessionStuck"
                | "GateMovedWhilePending"
                | "GateFailing"
                | "GateReadyMarked"
        )
    }

    #[test]
    fn the_log_reads_every_accepted_form() {
        let mut read_rows = 0;
        for (variant, text) in ACCEPTED.iter().chain(LENIENT) {
            if by_log(variant) {
                read_rows += 1;
                assert!(read(variant, &log_of(text)), "{variant}: {text:?}");
            }
        }
        assert!(read_rows > 0);
    }

    #[test]
    fn a_gate_passed_step_ends_the_wait_for_the_checks_when_it_is_one() {
        let sha = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";
        assert!(Log::read(&[event_of(CI_WAIT)]).checks_wait.is_some());
        assert!(clears_the_checks_wait(&format!("gate-passed {sha} 2")));
        assert!(!clears_the_checks_wait(&format!("gate-passed {sha} 0")));
        let accepted: Vec<_> = ACCEPTED
            .iter()
            .filter(|(variant, _)| *variant == "GatePassed")
            .collect();
        let rejected: Vec<_> = REJECTED
            .iter()
            .filter(|(variant, _)| *variant == "GatePassed")
            .collect();
        assert!(!accepted.is_empty() && !rejected.is_empty());
        for (_, text) in accepted {
            assert!(clears_the_checks_wait(text), "{text:?}");
        }
        for (_, text) in rejected {
            assert!(!clears_the_checks_wait(text), "{text:?}");
        }
    }

    #[test]
    fn the_log_passes_over_every_rejected_form() {
        let mut passed_rows = 0;
        for (variant, text) in REJECTED {
            if by_log(variant) {
                passed_rows += 1;
                assert!(!read(variant, &log_of(text)), "{variant}: {text:?}");
            }
        }
        assert!(passed_rows > 0);
    }
}

mod typed_end_step {
    use foundry_proto::factory::RunEvent;
    use serde_json::json;

    use super::super::{Log, step_text};
    use crate::factory::ledger::steps::end_forms::{ACCEPTED, KS, LENIENT, REJECTED};
    use crate::factory::ledger::testing::run;

    fn event_of(text: &str) -> RunEvent {
        let event = RunEvent {
            run: run(8),
            generation: 1,
            ts: String::new(),
            ms: 0,
            event: "step_changed".into(),
            data: json!({ "step": text }),
            cause: None,
        };
        assert_eq!(step_text(&event).as_deref(), Some(text));
        event
    }

    fn requested(k: u32) -> String {
        format!(
            "gate-requested 1 {k} 89abcdef0123456789abcdef0123456789abcdef aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa vims"
        )
    }

    fn log_of(text: &str) -> Log {
        let mut events: Vec<RunEvent> = KS.iter().map(|k| event_of(&requested(*k))).collect();
        events.push(event_of(text));
        Log::read(&events)
    }

    fn read(variant: &str, log: &Log) -> bool {
        match variant {
            "GateCreated" => log.gates.reqs.iter().any(|req| req.created.is_some()),
            "GateEnded" => log.gates.reqs.iter().any(|req| req.ended.is_some()),
            "GateSessionRequested" => log.gates.reqs.iter().any(|req| req.session),
            "GateSessionStarted" => log.gates.reqs.iter().any(|req| req.session_id.is_some()),
            "GateReceiptNeedsPerson" => log
                .gates
                .reqs
                .iter()
                .any(|req| !req.needs_person.is_empty()),
            "GateReceiptPassed" => log.gates.reqs.iter().any(|req| req.receipt == Some(true)),
            "GateReceiptFailed" => log.gates.reqs.iter().any(|req| req.receipt == Some(false)),
            "GateUnseen" => log.gates.reqs.iter().any(|req| req.unseen == 1),
            "GateArchiving" => log.gates.reqs.iter().any(|req| req.archiving),
            "GateArchived" => log.gates.reqs.iter().any(|req| req.archived),
            "GateArchiveWaiting" => log
                .gates
                .reqs
                .iter()
                .any(|req| req.archive_waiting.is_some()),
            "GateArchiveFailed" => log.gates.reqs.iter().any(|req| req.archive_failed == 1),
            "GateEndRefused" => log.gates.reqs.iter().any(|req| req.end_refused == 1),
            "ReviewDropped" => log.gates.reqs.iter().any(|req| req.dropped),
            "GateLeft" => log.gates.reqs.iter().any(|req| req.left.is_some()),
            "BuildSessionEnded" => log.session_ended,
            "BuildSessionWaiting" => log.session_waiting.is_some(),
            "BuildSessionLeft" => log.session_left,
            "BuildArchiving" => log.build_archiving,
            "BuildArchived" => log.build_archived,
            "BuildArchiveFailed" => log.build_failed == 1,
            "BuildArchiveWaiting" => log.build_waiting.is_some(),
            "BuildLeft" => log.build_left,
            _ => unreachable!("{variant} is not read by the gate's log"),
        }
    }

    fn by_log(variant: &str) -> bool {
        variant.starts_with("Gate") || variant.starts_with("Build") || variant == "ReviewDropped"
    }

    #[test]
    fn the_log_reads_nothing_from_a_reconcile_form() {
        let mut passed_rows = 0;
        for (variant, text) in ACCEPTED.iter().chain(LENIENT) {
            if by_log(variant) {
                continue;
            }
            passed_rows += 1;
            let log = log_of(text);
            for (read_by, _) in ACCEPTED.iter().filter(|(name, _)| by_log(name)) {
                assert!(!read(read_by, &log), "{read_by} read {text:?}");
            }
        }
        assert!(passed_rows > 0);
    }

    fn req_of(log: &Log, k: u32) -> &super::super::Req {
        log.gates.reqs.iter().find(|req| req.k == k).unwrap()
    }

    #[test]
    fn the_log_reads_every_accepted_and_lenient_form() {
        let mut read_rows = 0;
        for (variant, text) in ACCEPTED.iter().chain(LENIENT) {
            if by_log(variant) {
                read_rows += 1;
                assert!(read(variant, &log_of(text)), "{variant}: {text:?}");
            }
        }
        assert!(read_rows > 0);
    }

    #[test]
    fn the_log_passes_over_every_rejected_form() {
        let mut passed_rows = 0;
        for (variant, text) in REJECTED {
            if by_log(variant) {
                passed_rows += 1;
                assert!(!read(variant, &log_of(text)), "{variant}: {text:?}");
            }
        }
        assert!(passed_rows > 0);
    }

    #[test]
    fn a_gate_step_sets_the_values_it_carries() {
        let log = log_of("gate-created 2 a b");
        assert_eq!(req_of(&log, 2).created.as_deref(), Some("a b"));
        assert!(req_of(&log, 1).created.is_none());
        let log = log_of("gate-created 2 ");
        assert_eq!(req_of(&log, 2).created.as_deref(), Some(""));
        for (text, code) in [
            ("gate-ended 2 -1", -1),
            ("gate-ended 2 +1", 1),
            ("gate-ended 2 101", 101),
        ] {
            let log = log_of(text);
            assert_eq!(req_of(&log, 2).ended, Some((code, String::new())), "{text}");
            assert!(req_of(&log, 1).ended.is_none(), "{text}");
        }
        for (text, why) in [
            ("gate-left 2 - why with spaces", "why with spaces"),
            ("gate-left 2 ws ", ""),
            ("gate-left 2 ws", ""),
            ("gate-left 2", ""),
            ("gate-left 2  why", "why"),
        ] {
            let log = log_of(text);
            assert_eq!(req_of(&log, 2).left.as_deref(), Some(why), "{text}");
            assert!(req_of(&log, 1).left.is_none(), "{text}");
        }
        let log = log_of("gate-archive-waiting 2 3 40");
        assert_eq!(req_of(&log, 2).archive_waiting, Some((3, 40)));
        assert!(req_of(&log, 1).archive_waiting.is_none());
        let log = log_of("gate-unseen 0");
        assert_eq!(req_of(&log, 0).unseen, 1);
        assert_eq!(req_of(&log, 2).unseen, 0);
    }

    #[test]
    fn a_build_step_sets_the_values_it_carries() {
        assert_eq!(
            log_of("build-session-waiting 3 40").session_waiting,
            Some((3, 40))
        );
        assert_eq!(
            log_of("build-archive-waiting 5 60").build_waiting,
            Some((5, 60))
        );
        assert!(log_of("build-left ").build_left);
        assert!(log_of("build-session-left ").session_left);
        assert_eq!(log_of("build-archive-failed").build_failed, 1);
    }
}

mod the_gate_log_reads_a_checkout {
    use foundry_proto::factory::RunEvent;

    use super::super::Log;
    use crate::factory::ledger::events::Event;
    use crate::factory::ledger::testing::run;

    fn event_of(event: &Event) -> RunEvent {
        let (name, data) = event.parts();
        RunEvent {
            run: run(8),
            generation: 1,
            ts: String::new(),
            ms: 0,
            event: name.into(),
            data,
            cause: None,
        }
    }

    fn checkout(attempt: u32) -> RunEvent {
        event_of(&Event::GateCheckout {
            attempt,
            dir: "fac-8-1-g1".into(),
            sha: "89abcdef".into(),
            base_sha: "aaaaaaaa".into(),
        })
    }

    #[test]
    fn a_checkout_after_a_finished_attempt_is_the_newest_attempt() {
        let log = Log::read(&[
            event_of(&Event::GateCommand {
                attempt: 1,
                command: "cargo test".into(),
                exit_code: 1,
                duration_ms: 5,
            }),
            event_of(&Event::GateFinished {
                attempt: 1,
                total_ms: 9,
            }),
            checkout(2),
        ]);
        assert_eq!(log.max_attempt, 2);
        assert_eq!(log.lines, [(1, "cargo test".to_owned(), 1)]);
    }

    #[test]
    fn a_checkout_before_any_command_notes_its_attempt_with_no_lines() {
        let log = Log::read(&[checkout(3)]);
        assert_eq!(log.max_attempt, 3);
        assert!(log.lines.is_empty());
        assert!(log.finished.is_empty());
    }
}

mod criteria_that_need_a_person {
    use foundry_proto::factory::RunEvent;
    use serde_json::json;

    use super::super::{Log, step_text};
    use super::{HEAD, MOVED};
    use crate::factory::ledger::steps::Step;
    use crate::factory::ledger::testing::run;

    const TARGET: &str = "00000000-0000-0000-0000-000000000002";
    const BASE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const UNREAD_FIRST: &str = "gate-receipt-needs-person 1 []";

    fn event_of(text: &str) -> RunEvent {
        let event = RunEvent {
            run: run(8),
            generation: 1,
            ts: String::new(),
            ms: 0,
            event: "step_changed".into(),
            data: json!({ "step": text }),
            cause: None,
        };
        assert_eq!(step_text(&event).as_deref(), Some(text));
        event
    }

    fn known(text: String) -> String {
        assert!(
            !matches!(Step::parse(&text), Step::Unknown(_)),
            "{text:?} is not a step"
        );
        text
    }

    fn requested(attempt: u32, k: u32, head: &str) -> String {
        known(format!(
            "gate-session-requested {attempt} {k} {head} {BASE} {TARGET}"
        ))
    }

    fn passed(k: u32) -> String {
        known(format!("gate-receipt-passed {k}"))
    }

    fn lists_one(k: u32) -> String {
        known(format!(
            r#"gate-receipt-needs-person {k} [{{"criterion":"It works.","what":"a person opens the page"}}]"#
        ))
    }

    fn retried(k: u32) -> String {
        known(format!(
            "gate-session-retried 1 {k} 1 the gate session failed"
        ))
    }

    fn ruled(from: u32) -> String {
        known(format!("ruling-gate-requested 3 3 {HEAD} {TARGET} {from}"))
    }

    fn unread() -> String {
        assert!(matches!(Step::parse(UNREAD_FIRST), Step::Unknown(_)));
        UNREAD_FIRST.into()
    }

    fn count(attempt: u32, steps: &[String]) -> Option<u32> {
        let events: Vec<RunEvent> = steps.iter().map(|text| event_of(text)).collect();
        Log::read(&events).needing_a_person(attempt, HEAD)
    }

    #[test]
    fn a_passing_receipt_counts_what_it_lists() {
        let listed = [requested(1, 1, HEAD), lists_one(1), passed(1)];
        assert_eq!(count(1, &listed), Some(1));
        let none = [requested(1, 1, HEAD), passed(1)];
        assert_eq!(count(1, &none), Some(0));
    }

    #[test]
    fn an_earlier_attempts_receipt_is_never_used() {
        let steps = [
            requested(1, 1, HEAD),
            lists_one(1),
            passed(1),
            requested(2, 2, HEAD),
        ];
        assert_eq!(count(2, &steps), None);
        assert_eq!(count(1, &steps), Some(1));
    }

    #[test]
    fn a_receipt_for_another_head_is_never_used() {
        let steps = [requested(1, 1, MOVED), passed(1)];
        assert_eq!(count(1, &steps), None);
    }

    #[test]
    fn a_receipt_that_has_not_passed_is_never_used() {
        let waiting = [requested(1, 1, HEAD), lists_one(1)];
        assert_eq!(count(1, &waiting), None);
        let again = [
            requested(1, 1, HEAD),
            lists_one(1),
            passed(1),
            requested(1, 2, HEAD),
        ];
        assert_eq!(count(1, &again), Some(1));
    }

    #[test]
    fn the_newest_of_two_passing_receipts_in_one_attempt_is_counted() {
        let newest_lists = [
            requested(1, 1, HEAD),
            passed(1),
            requested(1, 2, HEAD),
            lists_one(2),
            passed(2),
        ];
        assert_eq!(count(1, &newest_lists), Some(1));
        let oldest_lists = [
            requested(1, 1, HEAD),
            lists_one(1),
            passed(1),
            requested(1, 2, HEAD),
            passed(2),
        ];
        assert_eq!(count(1, &oldest_lists), Some(0));
    }

    #[test]
    fn a_list_that_names_no_session_is_unread_on_the_newest_receipt() {
        for text in [
            "gate-receipt-needs-person",
            "gate-receipt-needs-person x []",
        ] {
            assert!(matches!(Step::parse(text), Step::Unknown(_)));
            let steps = [
                requested(1, 1, HEAD),
                passed(1),
                requested(2, 2, HEAD),
                text.to_owned(),
                passed(2),
            ];
            assert_eq!(count(2, &steps), None, "{text:?}");
            assert_eq!(count(1, &steps), Some(0), "{text:?}");
        }
    }

    #[test]
    fn a_list_that_cannot_be_read_is_unread_only_on_the_receipt_it_names() {
        let steps = [
            requested(1, 1, HEAD),
            passed(1),
            requested(2, 2, HEAD),
            passed(2),
            unread(),
        ];
        assert_eq!(count(1, &steps), None);
        assert_eq!(count(2, &steps), Some(0));
    }

    #[test]
    fn a_retried_session_is_judged_on_its_new_receipt() {
        let steps = [requested(1, 1, HEAD), unread(), retried(1), passed(1)];
        assert_eq!(count(1, &steps), Some(0));
        let steps = [requested(1, 1, HEAD), lists_one(1), retried(1), passed(1)];
        assert_eq!(count(1, &steps), Some(0));
    }

    #[test]
    fn a_ruling_carries_the_list_of_the_receipt_it_passes_on() {
        let listed = [requested(1, 1, HEAD), lists_one(1), passed(1), ruled(1)];
        assert_eq!(count(3, &listed), Some(1));
        let none = [requested(1, 1, HEAD), passed(1), ruled(1)];
        assert_eq!(count(3, &none), Some(0));
        let unread = [requested(1, 1, HEAD), unread(), passed(1), ruled(1)];
        assert_eq!(count(3, &unread), None);
    }

    #[test]
    fn a_ruling_on_a_receipt_that_is_not_there_counts_nothing() {
        let steps = [requested(1, 1, HEAD), passed(1), ruled(2)];
        assert_eq!(count(3, &steps), None);
    }
}

mod the_kinds_of_failure {
    use super::*;
    use crate::factory::runs::gating::failure::EVERY;

    #[test]
    fn every_kind_is_read_back_from_the_name_it_is_recorded_with() {
        for kind in EVERY {
            assert_eq!(Kind::of(kind.name()), Some(*kind));
        }
        assert_eq!(Kind::of("timeout"), None);
        let names: Vec<_> = EVERY.iter().map(|kind| kind.name()).collect();
        assert_eq!(
            names,
            ["command", "conflict", "checks", "review", "receipt"]
        );
    }
}
