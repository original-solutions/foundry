use super::*;

#[test]
fn leaves_out_a_wait_of_a_stint_that_has_closed_and_none_outside_the_counted_periods() {
    let seen = Seen {
        worked_periods: vec![(1_000, 4_000), (5_000, 8_000)],
        worked_ms: 6_000,
        working_since: Some(10_000),
        ..Seen::default()
    };
    assert_eq!(excused_in(&seen, &[(2_000, 3_000)], 12_000), 1_000);
    assert_eq!(excused_in(&seen, &[(3_000, 6_000)], 12_000), 2_000);
    assert_eq!(excused_in(&seen, &[(11_000, 20_000)], 12_000), 1_000);
    assert_eq!(excused_in(&seen, &[(4_000, 5_000), (0, 900)], 12_000), 0);
    assert_eq!(
        excused_in(&seen, &[(1_000, 3_000), (2_000, 4_000)], 12_000),
        3_000
    );
}

#[test]
fn leaves_out_only_the_waits_that_overlap_the_open_stint() {
    let cases: [(&[(u64, u64)], bool); 5] = [
        (&[(T0 + 1_000, T0 + 6_000)], true),
        (&[(T0 - 9_000, T0 - 1_000)], false),
        (&[(T0 - 9_000, T0 + 5_000)], true),
        (&[(T0 + 1_000, T0 + 4_000)], false),
        (&[(T0 + 1_000, T0 + 4_000), (T0 + 2_000, T0 + 5_000)], false),
    ];
    for (spans, within) in cases {
        let (rig, run, cell) = timed_built();
        clock_to(&cell, LIMIT_MS + 5_000);
        let step = time_limit_at(&rig.ctx(), &run, cell.load(Ordering::SeqCst), spans).unwrap();
        let want = if within {
            LimitStep::Within
        } else {
            stopped(TIME_LIMIT)
        };
        assert_eq!(step, want, "{spans:?}");
    }
}

#[test]
fn is_within_the_limit_up_to_and_including_the_last_millisecond_of_it() {
    let (rig, run, cell) = timed_built();
    let before = rig.events(&run).len();
    clock_to(&cell, 1);
    assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
    clock_to(&cell, LIMIT_MS);
    assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
    no_writes(&rig);
    assert_eq!(calls(&rig), vec![]);
    assert_eq!(rig.events(&run).len(), before);
    clock_to(&cell, LIMIT_MS + 1);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
}

#[test]
fn a_session_a_host_reads_as_working_is_waited_on_until_the_limit_with_no_interruption() {
    let (mut rig, run, cell) = timed_built();
    show_with(&mut rig, SessionState::Working, 0, 1, false);
    for minutes in [1, 30, 89] {
        clock_to(&cell, minutes * MINUTE);
        assert_eq!(pass(&rig, &run), BuildStep::Running);
        assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
    }
    assert_eq!(calls(&rig), vec![]);
    clock_to(&cell, LIMIT_MS + 1);
    assert_eq!(
        limit(&rig, &run, &cell),
        stopped("the run passed its time limit (90 min worked; the session was still working)")
    );
    assert!(
        rig.events(&run)
            .iter()
            .all(|event| event.event != "session_interrupted")
    );
}

#[test]
fn stops_a_run_past_its_limit_and_names_the_branch_without_a_count_of_commits() {
    let (rig, run, cell) = timed_built();
    clock_to(&cell, LIMIT_MS + 1);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
    let comments = rig.sim.comments();
    let comment = comments
        .iter()
        .find(|comment| comment.contains("could not finish"))
        .unwrap();
    assert!(
        comment.starts_with(&messages::stuck(
            TIME_LIMIT,
            None,
            Some(&WorkLeft {
                branch: BRANCH.into(),
                commits_ahead: None,
                base: "main".into()
            }),
            stuck_machine(&rig, &run).as_deref()
        )),
        "{comment}"
    );
    assert!(comment.contains("The work so far is on branch `fac/8-1`."));
    let events = rig.events(&run);
    let stuck = events.iter().find(|e| e.event == "stuck").unwrap();
    assert_eq!(stuck.data["reason"], TIME_LIMIT);
    assert_eq!(stuck.data["branch"], BRANCH);
    assert!(stuck.data.get("commits_ahead").is_none());
    assert_eq!(rig.sim.labels(), ["factory:stuck"]);
    assert!(rig.sim.assignees().is_empty());
    assert_eq!(calls(&rig), vec![ended_workspace()]);
    let last = events.last().unwrap();
    assert_eq!(last.data["outcome"], "stuck");
    let cause = last.cause.as_ref().unwrap();
    assert_eq!(
        (cause["step"].as_str(), cause["reason"].as_str()),
        (Some("pass"), Some("time-limit"))
    );
}

#[test]
fn stops_a_run_with_no_session_thread_with_the_plain_reason() {
    let (rig, cell) = timed();
    let run = run_id(1);
    rig.step(&run, &format!("approved {LABELED_AT}"));
    rig.write(
        &run,
        Event::Claimed {
            machine: machine().to_string(),
            github_user: LOGIN.into(),
        },
    );
    rig.moved(&run, State::Ready, State::Triage);
    rig.sim.set_labels(&["factory:triage"]);
    rig.sim.set_assignees(&[LOGIN]);
    stamp(&cell, 0);
    clock_to(&cell, LIMIT_MS + 1);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
    let events = rig.events(&run);
    let stuck = events.iter().find(|e| e.event == "stuck").unwrap();
    assert_eq!(stuck.data["reason"], TIME_LIMIT);
    assert!(stuck.data.get("branch").is_none());
    assert_eq!(calls(&rig), vec![]);
}

mod a_stop_says_what_its_session_was_doing {
    use foundry_proto::factory::HostKind;
    use foundry_proto::ids::{ProjectId, TerminalId};
    use foundry_proto::record::{Record, Workspace};
    use foundry_proto::state::TerminalState;

    use super::*;
    use crate::factory::worker::{HostSource, HostedView};

    const STOP: u64 = 300 * MINUTE;
    const STILL_WORKING: &str =
        "the run passed its time limit (300 min worked; the session was still working)";

    fn seen_as(rig: &mut Rig, state: SessionState, since: Option<u64>) {
        rig.view = StoreView::builder()
            .online(rig.machine)
            .session(
                session_record(machine(), session(), workspace(), state)
                    .with(|body| body.since = since),
            )
            .build();
    }

    fn minutes_before_the_stop(minutes: u64) -> Option<u64> {
        Some(T0 + STOP - minutes * MINUTE)
    }

    fn says(rig: &Rig, run: &RunId, cell: &AtomicU64, reason: &str) {
        clock_to(cell, STOP);
        assert_eq!(limit(rig, run, cell), stopped(reason));
        let events = rig.events(run);
        let stuck = events.iter().find(|e| e.event == "stuck").unwrap();
        assert_eq!(stuck.data["reason"], reason);
        let cause = events.last().unwrap().cause.as_ref().unwrap();
        assert_eq!(cause["reason"], "time-limit");
        assert_eq!(rig.sim.labels(), ["factory:stuck"]);
        let comments = rig.sim.comments();
        let comment = comments
            .iter()
            .find(|comment| comment.contains("could not finish"))
            .unwrap();
        let branch = stuck.data.get("branch").map(|branch| WorkLeft {
            branch: branch.as_str().unwrap().into(),
            commits_ahead: None,
            base: "main".into(),
        });
        assert!(
            comment.starts_with(&messages::stuck(
                reason,
                None,
                branch.as_ref(),
                stuck_machine(rig, run).as_deref()
            )),
            "{comment}"
        );
        assert!(comment.contains(reason), "{comment}");
    }

    fn says_of(state: SessionState, since: Option<u64>, reason: &str) {
        let (mut rig, run, cell) = timed_built();
        seen_as(&mut rig, state, since);
        says(&rig, &run, &cell, reason);
    }

    #[test]
    fn a_working_session_was_still_working() {
        says_of(
            SessionState::Working,
            minutes_before_the_stop(120),
            STILL_WORKING,
        );
    }

    #[test]
    fn a_working_session_with_no_start_of_its_work_was_still_working() {
        says_of(SessionState::Working, None, STILL_WORKING);
    }

    #[test]
    fn a_stuck_session_was_quiet_for_the_time_it_took_to_read_as_stuck_too() {
        says_of(
            SessionState::Stuck,
            minutes_before_the_stop(120),
            "the run passed its time limit (300 min worked; last session activity 130 min before the stop: the session looked idle)",
        );
    }

    #[test]
    fn an_idle_session_was_quiet_since_its_turn_ended() {
        says_of(
            SessionState::Idle,
            minutes_before_the_stop(120),
            "the run passed its time limit (300 min worked; last session activity 120 min before the stop: the session looked idle)",
        );
    }

    #[test]
    fn a_session_waiting_for_a_person_was_quiet_since_it_asked() {
        says_of(
            SessionState::WaitingForYou,
            minutes_before_the_stop(12),
            "the run passed its time limit (300 min worked; last session activity 12 min before the stop)",
        );
    }

    #[test]
    fn a_time_later_than_the_stop_is_no_quiet_time() {
        let later = Some(T0 + STOP + 7 * MINUTE);
        for (state, minutes) in [
            (SessionState::Idle, 0),
            (SessionState::WaitingForYou, 0),
            (SessionState::Stuck, 10),
        ] {
            says_of(
                state,
                later,
                &format!(
                    "the run passed its time limit (300 min worked; last session activity {minutes} min before the stop)"
                ),
            );
        }
        says_of(
            SessionState::Stuck,
            Some(u64::MAX),
            "the run passed its time limit (300 min worked; last session activity 10 min before the stop)",
        );
    }

    #[test]
    fn a_run_with_no_session_has_the_plain_reason() {
        let (mut rig, cell) = timed();
        let run = run_id(1);
        rig.step(&run, &format!("approved {LABELED_AT}"));
        rig.write(
            &run,
            Event::Claimed {
                machine: machine().to_string(),
                github_user: LOGIN.into(),
            },
        );
        rig.moved(&run, State::Ready, State::Triage);
        rig.sim.set_labels(&["factory:triage"]);
        rig.sim.set_assignees(&[LOGIN]);
        seen_as(
            &mut rig,
            SessionState::Working,
            minutes_before_the_stop(120),
        );
        says(&rig, &run, &cell, TIME_LIMIT);
    }

    #[test]
    fn a_session_the_view_does_not_hold_has_the_plain_reason() {
        let (mut rig, run, cell) = timed_built();
        rig.view = StoreView::builder()
            .online(rig.machine)
            .session(
                session_record(
                    machine(),
                    SessionId(uuid::Uuid::from_u128(0x5e7)),
                    workspace(),
                    SessionState::Idle,
                )
                .with(|body| body.since = minutes_before_the_stop(120)),
            )
            .build();
        says(&rig, &run, &cell, TIME_LIMIT);
    }

    #[test]
    fn a_quiet_session_with_no_time_has_the_plain_reason() {
        for state in [
            SessionState::Stuck,
            SessionState::Idle,
            SessionState::WaitingForYou,
        ] {
            says_of(state, None, TIME_LIMIT);
        }
    }

    #[test]
    fn a_session_in_any_other_state_has_the_plain_reason() {
        for state in [
            SessionState::Starting,
            SessionState::Finished,
            SessionState::Failed,
            SessionState::Unreachable,
        ] {
            says_of(state, minutes_before_the_stop(120), TIME_LIMIT);
        }
    }

    #[test]
    fn a_session_whose_machine_is_offline_has_the_plain_reason() {
        let (mut rig, run, cell) = timed_built();
        rig.view = StoreView::builder()
            .session(
                session_record(machine(), session(), workspace(), SessionState::Working)
                    .with(|body| body.since = minutes_before_the_stop(120)),
            )
            .build();
        says(&rig, &run, &cell, TIME_LIMIT);
    }

    struct OnAHost {
        state: SessionState,
        since: Option<u64>,
        unread: bool,
    }

    impl HostSource for OnAHost {
        fn workspaces_named(&self, _: ProjectId, _: &str) -> Vec<&Record<Workspace>> {
            Vec::new()
        }
        fn terminal(&self, _: TerminalId) -> Option<(TerminalState, Option<i32>)> {
            None
        }
        fn online(&self) -> bool {
            true
        }
        fn unreachable_for(&self) -> Duration {
            Duration::ZERO
        }
        fn session_state(&self, asked: SessionId) -> Option<SessionState> {
            (asked == session()).then_some(self.state)
        }
        fn session_since(&self, asked: SessionId) -> Option<u64> {
            self.since.filter(|_| asked == session())
        }
        fn session_unread(&self, asked: SessionId) -> bool {
            self.unread && asked == session()
        }
    }

    fn a_hosted_stop_says(host: &OnAHost, reason: &str) {
        let (rig, run, cell) = timed_built();
        clock_to(&cell, STOP);
        let view = HostedView {
            fleet: &rig.view,
            host: Some((HostKind::Vims, host)),
        };
        let ctx = RunContext {
            view: &view,
            ..rig.ctx()
        };
        assert_eq!(
            time_limit_at(&ctx, &run, T0 + STOP, &[]).unwrap(),
            stopped(reason)
        );
        let events = rig.events(&run);
        let stuck = events.iter().find(|e| e.event == "stuck").unwrap();
        assert_eq!(stuck.data["reason"], reason);
        assert!(
            rig.sim
                .comments()
                .iter()
                .any(|comment| comment.contains(reason))
        );
    }

    #[test]
    fn a_hosted_session_was_still_working_only_when_its_host_could_read_it() {
        for (unread, reason) in [(false, STILL_WORKING), (true, TIME_LIMIT)] {
            let host = OnAHost {
                state: SessionState::Working,
                since: None,
                unread,
            };
            a_hosted_stop_says(&host, reason);
        }
    }

    #[test]
    fn a_hosted_session_stuck_since_a_time_its_host_does_not_know_gets_the_plain_reason() {
        let host = OnAHost {
            state: SessionState::Stuck,
            since: None,
            unread: false,
        };
        a_hosted_stop_says(&host, TIME_LIMIT);
    }

    #[test]
    fn a_hosted_session_was_quiet_since_its_host_says() {
        let quiet = "the run passed its time limit (300 min worked; last session activity 120 min before the stop: the session looked idle)";
        for (since, reason) in [(minutes_before_the_stop(120), quiet), (None, TIME_LIMIT)] {
            let host = OnAHost {
                state: SessionState::Idle,
                since,
                unread: false,
            };
            a_hosted_stop_says(&host, reason);
        }
    }
}

#[test]
fn stops_a_run_that_never_launched_anything_with_the_plain_reason() {
    let (rig, cell) = timed();
    let run = run_id(1);
    rig.write(
        &run,
        Event::Claimed {
            machine: machine().to_string(),
            github_user: LOGIN.into(),
        },
    );
    rig.moved(&run, State::Ready, State::Triage);
    rig.sim.set_labels(&["factory:triage"]);
    rig.sim.set_assignees(&[LOGIN]);
    clock_to(&cell, LIMIT_MS + 1);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
    assert_eq!(calls(&rig), vec![]);
}

#[test]
fn is_an_error_with_nothing_written_when_the_archive_fails_and_the_next_call_decides_again() {
    let (rig, run, cell) = timed_built();
    clock_to(&cell, LIMIT_MS + 1);
    rig.worker
        .on_end_sessions(Err(WorkerError::Failed("the machine said no".into())));
    let before = rig.events(&run).len();
    assert!(matches!(
        try_limit(&rig, &run, &cell).unwrap_err(),
        RunError::Worker(_)
    ));
    assert_eq!(rig.events(&run).len(), before);
    no_writes(&rig);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
}

#[test]
fn skips_a_finished_run_and_a_run_that_is_waiting_stuck_or_in_the_middle_of_either() {
    let stuck = Event::Stuck {
        reason: "gave up".into(),
        branch: None,
        commits_ahead: None,
    };
    let questions = Event::QuestionsPosted {
        questions: "1. Which?".into(),
    };
    let cases: Vec<(&str, Vec<Event>)> = vec![
        ("finished", vec![]),
        (
            "needs-info",
            vec![
                questions.clone(),
                Event::StateChanged {
                    from: State::Building,
                    to: State::NeedsInfo,
                },
            ],
        ),
        (
            "stuck",
            vec![
                stuck.clone(),
                Event::StateChanged {
                    from: State::Building,
                    to: State::Stuck,
                },
            ],
        ),
        (
            "pr-open",
            vec![Event::StateChanged {
                from: State::Building,
                to: State::PrOpen,
            }],
        ),
        ("half stuck", vec![stuck]),
        ("half needs-info", vec![questions]),
    ];
    for (name, more) in cases {
        let (rig, run, cell) = timed_built();
        for event in more {
            rig.write(&run, event);
        }
        if name == "finished" {
            rig.ledger
                .finish(
                    &run,
                    crate::factory::ledger::events::Outcome::Stuck,
                    None,
                    None,
                    &crate::factory::ledger::events::Cause::new(
                        crate::factory::ledger::events::CauseStep::Start,
                        "test",
                    ),
                    None,
                )
                .unwrap();
        }
        clock_to(&cell, 10 * LIMIT_MS);
        let events = rig.events(&run).len();
        assert!(
            matches!(limit(&rig, &run, &cell), LimitStep::Skipped { .. }),
            "{name}"
        );
        no_writes(&rig);
        assert_eq!(calls(&rig), vec![], "{name}");
        assert_eq!(rig.events(&run).len(), events, "{name}");
    }
}

#[test]
fn does_not_charge_the_wait_for_the_gate_once_the_session_reported_its_pull_request() {
    let (rig, run, cell) = timed_built();
    stamp(&cell, 20 * MINUTE);
    rig.write(
        &run,
        Event::PrOpened {
            pr: 12,
            url: URL12.into(),
        },
    );
    clock_to(&cell, 10 * LIMIT_MS);
    assert_eq!(
        limit(&rig, &run, &cell),
        stopped(TIME_LIMIT),
        "Foundry charges the wait for the gate; the runner's name says it does not"
    );
}

#[test]
fn charges_a_gate_asked_for_at_a_host_until_its_checkout() {
    let (rig, run, cell) = timed_built();
    stamp(&cell, 20 * MINUTE);
    rig.write(
        &run,
        Event::PrOpened {
            pr: 12,
            url: URL12.into(),
        },
    );
    let requested = "gate-requested ";
    rig.step(&run, &format!("{requested}1 1 {SHA} {SHA} vims"));
    clock_to(&cell, LIMIT_MS);
    assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
    clock_to(&cell, LIMIT_MS + 1);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
}

#[test]
fn does_not_charge_the_factorys_gate_to_a_run_it_sent_back() {
    let (rig, run, cell) = timed_built();
    stamp(&cell, 20 * MINUTE);
    rig.write(
        &run,
        Event::PrOpened {
            pr: 12,
            url: URL12.into(),
        },
    );
    rig.write(
        &run,
        Event::GateCheckout {
            attempt: 1,
            dir: "/d".into(),
            sha: SHA.into(),
            base_sha: String::new(),
        },
    );
    stamp(&cell, 90 * MINUTE);
    rig.write(
        &run,
        Event::GateSentBack {
            attempt: 1,
            run_ordinal: 1,
        },
    );
    let before = rig.events(&run).len();
    clock_to(&cell, 100 * MINUTE);
    assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
    no_writes(&rig);
    assert_eq!(calls(&rig), vec![]);
    assert_eq!(rig.events(&run).len(), before);
    clock_to(&cell, 160 * MINUTE);
    assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
    clock_to(&cell, 161 * MINUTE);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
}

#[test]
fn limits_a_run_again_once_it_comes_back_to_building_from_pr_open() {
    let (rig, run, cell) = timed_built();
    rig.moved(&run, State::Building, State::PrOpen);
    stamp(&cell, 2 * MINUTE);
    rig.moved(&run, State::PrOpen, State::Building);
    clock_to(&cell, 2 * MINUTE + LIMIT_MS + 1);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
}

#[test]
fn names_a_hostile_branch_in_the_comment_and_the_ledger_only_as_prepared_text() {
    let (rig, cell) = timed();
    let run = run_id(1);
    stamp(&cell, 0);
    building_with(
        &rig,
        &run,
        launch(Some("x@octocat<!-- softfac -->"), None, Some("main")),
    );
    start_the_session(&rig);
    clock_to(&cell, LIMIT_MS + 1);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
    let prepared = "x@\u{200b}octocat<\u{200b}!-- softfac -->";
    let events = rig.events(&run);
    let stuck = events.iter().find(|e| e.event == "stuck").unwrap();
    assert_eq!(stuck.data["branch"], prepared);
    let comments = rig.sim.comments();
    let comment = comments
        .iter()
        .find(|comment| comment.contains("could not finish"))
        .unwrap();
    let expected = messages::stuck(
        TIME_LIMIT,
        None,
        Some(&WorkLeft {
            branch: prepared.into(),
            commits_ahead: None,
            base: "main".into(),
        }),
        stuck_machine(&rig, &run).as_deref(),
    );
    assert!(comment.starts_with(&expected), "{comment}\n{expected}");
    assert!(!comment.contains("x@octocat"), "{comment}");
    assert!(!comment.contains("@octocat"), "{comment}");
    assert!(!comment.contains("octocat<!--"), "{comment}");
}

#[test]
fn reads_the_wall_clock_on_the_ledgers_base_not_the_sleep_counting_clock() {
    use crate::clock::Clock;
    let (rig, run, cell) = timed_built();
    assert!(rig.clock.now() < std::time::Duration::from_secs(1));
    clock_to(&cell, LIMIT_MS);
    assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
    clock_to(&cell, LIMIT_MS + 1);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
}

#[test]
fn takes_its_now_from_the_system_wall_clock_the_ledger_stamps_with() {
    let now = crate::wall::system_ms();
    for (ago, stops) in [(LIMIT_MS + 10 * MINUTE, true), (10 * MINUTE, false)] {
        let (rig, cell) = timed();
        cell.store(now - ago, Ordering::SeqCst);
        let run = run_id(1);
        building(&rig, &run);
        start_the_session(&rig);
        let step = time_limit(&rig.ctx(), &run, &[]).unwrap();
        if stops {
            assert_eq!(step, stopped(TIME_LIMIT));
        } else {
            assert_eq!(step, LimitStep::Within);
        }
    }
}

#[test]
fn does_not_take_over_a_stuck_path_or_a_questions_post_the_advance_step_began() {
    let (mut rig, run, cell) = timed_built();
    let message = "Done.\nFACTORY-DONE: https://github.com/rawphp/softfac/pull/13";
    end_turn(&mut rig, 1, message);
    rig.sim.fail("issue comment", 1);
    assert!(advance(&rig.ctx(), &run).is_err());
    assert!(rig.ctx().seen(&run).unwrap().stuck_stop.is_some());
    let events = rig.events(&run).len();
    let writes = rig.sim.writes();
    clock_to(&cell, 10 * LIMIT_MS);
    assert!(matches!(
        limit(&rig, &run, &cell),
        LimitStep::Skipped { .. }
    ));
    assert_eq!(rig.events(&run).len(), events);
    assert_eq!(rig.sim.writes(), writes);
    say(&rig, message);
    assert_eq!(
        pass(&rig, &run),
        BuildStep::Stuck {
            reason: joined("the session reported PR #13 but it does not exist", message)
        }
    );
    assert_eq!(
        last_event(&rig, &run).cause.unwrap()["reason"],
        "pr-not-bound"
    );

    let (mut rig, run, cell) = timed_built();
    let message = "Which one?\nFACTORY-STOP: needs-info";
    end_turn(&mut rig, 1, message);
    rig.sim.fail("issue comment", 1);
    assert!(advance(&rig.ctx(), &run).is_err());
    assert!(rig.ctx().seen(&run).unwrap().questions_commenting.is_some());
    let events = rig.events(&run).len();
    let writes = rig.sim.writes();
    clock_to(&cell, 10 * LIMIT_MS);
    assert!(matches!(
        limit(&rig, &run, &cell),
        LimitStep::Skipped { .. }
    ));
    assert_eq!(rig.events(&run).len(), events);
    assert_eq!(rig.sim.writes(), writes);
    say(&rig, message);
    assert_eq!(pass(&rig, &run), BuildStep::NeedsInfo);
    assert_eq!(questions_comments(&rig), 1);
}

#[test]
fn takes_a_run_whose_begun_questions_post_advance_can_no_longer_finish() {
    fn begun() -> (Rig, RunId, Arc<AtomicU64>) {
        let (mut rig, run, cell) = timed_built();
        end_turn(&mut rig, 1, "Which one?\nFACTORY-STOP: needs-info");
        rig.sim.fail("issue comment", 1);
        assert!(advance(&rig.ctx(), &run).is_err());
        assert!(rig.ctx().seen(&run).unwrap().questions_commenting.is_some());
        (rig, run, cell)
    }
    let (rig, run, cell) = begun();
    clock_to(&cell, 10 * LIMIT_MS);
    assert!(matches!(
        limit(&rig, &run, &cell),
        LimitStep::Skipped { .. }
    ));
    let (mut rig, run, cell) = begun();
    show(&mut rig, SessionState::Finished, 1, 1);
    clock_to(&cell, 10 * LIMIT_MS);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
    let (mut rig, run, cell) = begun();
    rig.step(&run, "turn-read 2");
    show(&mut rig, SessionState::Idle, 2, 2);
    clock_to(&cell, 10 * LIMIT_MS);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
    let (mut rig, run, cell) = begun();
    rig.write(&run, launch(Some(BRANCH), None, Some("main")));
    show(&mut rig, SessionState::Idle, 1, 1);
    clock_to(&cell, 10 * LIMIT_MS);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
    let (mut rig, run, cell) = begun();
    show_with(&mut rig, SessionState::Idle, 1, 1, true);
    clock_to(&cell, 10 * LIMIT_MS);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
}

#[test]
fn leaves_a_run_that_resume_has_decided_to_relaunch_to_it() {
    let (rig, run, cell) = timed_built();
    rig.write(
        &run,
        Event::SessionInterrupted {
            resumes: 1,
            relaunch: true,
            run_ordinal: Some(1),
            branch: Some(BRANCH.into()),
            t3_error: None,
            ended_in_pass: 1,
        },
    );
    clock_to(&cell, 10 * LIMIT_MS);
    let events = rig.events(&run).len();
    assert!(matches!(
        limit(&rig, &run, &cell),
        LimitStep::Skipped { .. }
    ));
    assert_eq!(rig.events(&run).len(), events);
    no_writes(&rig);
}

#[test]
fn ends_a_session_that_hangs_on_a_check_failure_sent_back() {
    let (rig, run, cell) = timed_built();
    stamp(&cell, 10 * MINUTE);
    rig.write(
        &run,
        Event::PrOpened {
            pr: 12,
            url: URL12.into(),
        },
    );
    stamp(&cell, 12 * MINUTE);
    rig.write(
        &run,
        Event::GateCheckout {
            attempt: 1,
            dir: "/d".into(),
            sha: SHA.into(),
            base_sha: String::new(),
        },
    );
    stamp(&cell, 20 * MINUTE);
    rig.write(
        &run,
        Event::GateCommand {
            attempt: 1,
            command: "cargo test".into(),
            exit_code: 0,
            duration_ms: 5,
        },
    );
    stamp(&cell, 25 * MINUTE);
    rig.step(&run, &format!("gate-passed {SHA} 1"));
    stamp(&cell, 40 * MINUTE);
    rig.write(
        &run,
        Event::GateSentBack {
            attempt: 1,
            run_ordinal: 1,
        },
    );
    let seen = rig.ctx().seen(&run).unwrap();
    assert_eq!(seen.worked_ms, 12 * MINUTE);
    assert_eq!(seen.working_since, Some(T0 + 40 * MINUTE));
    clock_to(&cell, 40 * MINUTE + 78 * MINUTE);
    assert_eq!(limit(&rig, &run, &cell), LimitStep::Within);
    clock_to(&cell, 40 * MINUTE + 78 * MINUTE + 1);
    assert_eq!(limit(&rig, &run, &cell), stopped(TIME_LIMIT));
}
