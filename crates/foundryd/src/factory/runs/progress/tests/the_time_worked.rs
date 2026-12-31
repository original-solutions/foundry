use super::*;

const URL: &str = "https://github.com/rawphp/softfac/pull/12";

fn opened(ms: u64) -> Line {
    line(ms, "pr_opened", json!({"pr": 12, "url": URL}))
}

fn sent_back(ms: u64) -> Line {
    line(
        ms,
        "gate_sent_back",
        json!({"attempt": 1, "run_ordinal": 1}),
    )
}

#[test]
fn keeps_the_periods_it_counted_since_the_pull_request_last_came_back_to_building() {
    let seen = seen_of(&[
        line(0, "claimed", json!({})),
        moved(0, "ready", "triage"),
        moved(MINUTE, "triage", "building"),
        opened(5 * MINUTE),
        moved(6 * MINUTE, "building", "pr-open"),
    ]);
    assert_eq!(seen.worked_periods, [(0, MINUTE), (MINUTE, 6 * MINUTE)]);
    let back = seen_of(&[
        line(0, "claimed", json!({})),
        moved(0, "ready", "triage"),
        moved(MINUTE, "triage", "building"),
        moved(6 * MINUTE, "building", "pr-open"),
        moved(9 * MINUTE, "pr-open", "building"),
    ]);
    assert!(back.worked_periods.is_empty(), "{:?}", back.worked_periods);
}

#[test]
fn counts_from_the_first_line_while_the_run_is_in_triage_or_building() {
    let seen = seen_of(&[
        line(1000, "claimed", json!({})),
        moved(1000, "ready", "triage"),
    ]);
    assert_eq!(seen.worked_ms, 0);
    assert_eq!(seen.working_since, Some(1000));
}

#[test]
fn is_zero_and_not_counting_for_a_ledger_with_no_lines() {
    let seen = seen_of(&[]);
    assert_eq!(seen.worked_ms, 0);
    assert_eq!(seen.working_since, None);
}

#[test]
fn adds_each_stint_when_the_state_changes_and_starts_the_next_in_triage_or_building() {
    let seen = seen_of(&[
        line(0, "claimed", json!({})),
        moved(0, "ready", "triage"),
        moved(MINUTE, "triage", "building"),
        moved(10 * MINUTE, "building", "needs-info"),
    ]);
    assert_eq!(seen.worked_ms, 10 * MINUTE);
    assert_eq!(seen.working_since, None);
}

#[test]
fn stops_counting_when_the_run_is_finished() {
    let seen = seen_of(&[
        line(0, "claimed", json!({})),
        moved(0, "ready", "triage"),
        line(5 * MINUTE, "finished", json!({})),
    ]);
    assert_eq!(seen.working_since, None);
}

#[test]
fn does_not_charge_the_build_again_when_a_pull_request_that_was_open_comes_back_to_building() {
    let seen = seen_of(&[
        line(0, "claimed", json!({})),
        moved(0, "ready", "triage"),
        moved(MINUTE, "triage", "building"),
        moved(30 * MINUTE, "building", "pr-open"),
        moved(500 * MINUTE, "pr-open", "building"),
    ]);
    assert_eq!(seen.worked_ms, 0);
    assert_eq!(seen.working_since, Some(500 * MINUTE));
}

#[test]
fn does_not_charge_the_factorys_gate_from_the_reported_pull_request_until_it_is_sent_back() {
    let to_pr = vec![
        line(0, "claimed", json!({})),
        moved(0, "ready", "triage"),
        moved(MINUTE, "triage", "building"),
        opened(20 * MINUTE),
    ];
    let held = seen_of(&to_pr);
    assert_eq!(held.worked_ms, MINUTE);
    assert_eq!(held.working_since, Some(MINUTE));
    let back = seen_of(&plus(&to_pr, vec![sent_back(90 * MINUTE)]));
    assert_eq!(back.worked_ms, 90 * MINUTE);
    assert_eq!(back.working_since, Some(90 * MINUTE));
}

#[test]
fn charges_only_the_sessions_stints_across_two_gates() {
    let seen = seen_of(&[
        line(0, "claimed", json!({})),
        moved(0, "triage", "building"),
        opened(10 * MINUTE),
        sent_back(50 * MINUTE),
        opened(60 * MINUTE),
        sent_back(100 * MINUTE),
    ]);
    assert_eq!(seen.worked_ms, 100 * MINUTE);
    assert_eq!(seen.working_since, Some(100 * MINUTE));
}

#[test]
fn keeps_counting_through_a_pr_opened_line_it_does_not_accept() {
    let seen = seen_of(&[
        line(0, "claimed", json!({})),
        moved(0, "triage", "building"),
        line(20 * MINUTE, "pr_opened", json!({"pr": "12"})),
    ]);
    assert_eq!(seen.working_since, Some(0));
}

#[test]
fn restarts_a_clock_already_running_at_a_gate_sent_back_keeping_the_time_before_it() {
    let seen = seen_of(&[
        line(0, "claimed", json!({})),
        moved(0, "triage", "building"),
        sent_back(10 * MINUTE),
    ]);
    assert_eq!(seen.worked_ms, 10 * MINUTE);
    assert_eq!(seen.working_since, Some(10 * MINUTE));
}

#[test]
fn never_counts_a_pull_request_reported_before_the_stint_began() {
    let seen = seen_of(&[
        line(0, "claimed", json!({})),
        moved(30 * MINUTE, "triage", "building"),
        opened(10 * MINUTE),
    ]);
    assert_eq!(seen.worked_ms, 30 * MINUTE);
}

#[test]
fn leaves_a_gate_sent_back_while_the_pull_request_is_open_to_the_next_state_change() {
    let seen = seen_of(&[
        line(0, "claimed", json!({})),
        moved(0, "triage", "building"),
        opened(10 * MINUTE),
        moved(30 * MINUTE, "building", "pr-open"),
        sent_back(50 * MINUTE),
    ]);
    assert_eq!(seen.working_since, None);
}

#[test]
fn never_counts_a_backwards_clock() {
    let seen = seen_of(&[
        line(10 * MINUTE, "claimed", json!({})),
        moved(5 * MINUTE, "ready", "triage"),
    ]);
    assert_eq!(seen.worked_ms, 0);
}

const HEAD: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";

fn checkout(ms: u64) -> Line {
    line(
        ms,
        "gate_checkout",
        json!({"attempt": 1, "dir": "/d", "sha": HEAD, "base_sha": ""}),
    )
}

fn building_to_pr() -> Vec<Line> {
    vec![
        line(0, "claimed", json!({})),
        moved(0, "ready", "triage"),
        moved(0, "triage", "building"),
        opened(10 * MINUTE),
    ]
}

#[test]
fn does_not_charge_the_time_a_gate_ran_or_the_required_checks_were_waited_for() {
    let seen = seen_of(&plus(
        &building_to_pr(),
        vec![
            checkout(12 * MINUTE),
            line(
                20 * MINUTE,
                "gate_command",
                json!({"attempt": 1, "command": "cargo test", "exit_code": 0, "duration_ms": 5}),
            ),
            step(25 * MINUTE, &format!("gate-passed {HEAD} 1")),
            sent_back(40 * MINUTE),
            moved(50 * MINUTE, "building", "needs-info"),
        ],
    ));
    assert_eq!(seen.worked_ms, 22 * MINUTE);
    assert_eq!(seen.working_since, None);
}

#[test]
fn does_not_charge_the_wait_of_an_attempt_gated_in_ci() {
    let seen = seen_of(&plus(
        &building_to_pr(),
        vec![step(12 * MINUTE, &format!("ci-waiting 1 {HEAD} 1 0 main"))],
    ));
    assert_eq!(seen.worked_ms, 12 * MINUTE);
    assert_eq!(seen.working_since, None);
}

fn in_a_gate_session(extra: Vec<Line>) -> Vec<Line> {
    let waiting = vec![
        step(12 * MINUTE, &format!("ci-waiting 1 {HEAD} 1 0 main")),
        step(
            13 * MINUTE,
            &format!("gate-session-requested 1 1 {HEAD} {HEAD} target"),
        ),
        step(14 * MINUTE, "gate-session-started 1 session"),
    ];
    plus(&plus(&building_to_pr(), waiting), extra)
}

mod gate_session_turn_only {
    use super::*;

    #[test]
    fn keeps_running_through_a_retried_turn() {
        let seen = seen_of(&in_a_gate_session(vec![
            step(
                20 * MINUTE,
                "gate-session-retried 1 1 1 the gate session failed",
            ),
            step(21 * MINUTE, "gate-session-started 1 session-2"),
        ]));
        assert_eq!(seen.worked_ms, 12 * MINUTE);
        assert_eq!(seen.working_since, Some(14 * MINUTE));
    }

    #[test]
    fn holds_from_the_stored_receipt_across_the_suite_wait() {
        let seen = seen_of(&in_a_gate_session(vec![
            step(20 * MINUTE, "gate-receipt-passed 1"),
            step(40 * MINUTE, "checks-waiting 1 40000"),
        ]));
        assert_eq!(seen.worked_ms, 18 * MINUTE);
        assert_eq!(seen.working_since, None);
    }
}

mod local_gate_session_minutes {
    use super::*;

    fn after_a_local_setup(extra: Vec<Line>) -> Vec<Line> {
        let setup = vec![
            checkout(12 * MINUTE),
            line(
                20 * MINUTE,
                "gate_command",
                json!({"attempt": 1, "command": "cargo test", "exit_code": 0, "duration_ms": 5}),
            ),
            step(25 * MINUTE, "gate-ended 1 0"),
            step(
                26 * MINUTE,
                &format!("gate-session-requested 1 2 {HEAD} {HEAD} target"),
            ),
            step(27 * MINUTE, "gate-session-started 2 session"),
        ];
        plus(&plus(&building_to_pr(), setup), extra)
    }

    #[test]
    fn leaves_out_the_setup_run_and_counts_the_receipt_turn() {
        let open = seen_of(&after_a_local_setup(vec![]));
        assert_eq!(open.worked_ms, 12 * MINUTE);
        assert_eq!(open.working_since, Some(27 * MINUTE));
        let decided = seen_of(&after_a_local_setup(vec![
            step(35 * MINUTE, "gate-receipt-passed 2"),
            step(36 * MINUTE, &format!("gate-passed {HEAD} 1")),
        ]));
        assert_eq!(decided.worked_ms, 20 * MINUTE);
        assert_eq!(decided.working_since, None);
    }
}

#[test]
fn counts_the_time_a_gate_session_is_open() {
    let seen = seen_of(&in_a_gate_session(vec![]));
    assert_eq!(seen.worked_ms, 12 * MINUTE);
    assert_eq!(seen.working_since, Some(14 * MINUTE));
    let decided = seen_of(&in_a_gate_session(vec![step(
        20 * MINUTE,
        "gate-receipt-passed 1",
    )]));
    assert_eq!(decided.worked_ms, 18 * MINUTE);
    assert_eq!(decided.working_since, None);
    let failed = seen_of(&in_a_gate_session(vec![step(
        21 * MINUTE,
        "gate-receipt-failed 1",
    )]));
    assert_eq!(failed.worked_ms, 19 * MINUTE);
    assert_eq!(failed.working_since, None);
}

#[test]
fn a_gate_that_is_not_a_gate_session_leaves_the_clock_running() {
    let requested = || {
        plus(
            &building_to_pr(),
            vec![step(
                12 * MINUTE,
                &format!("gate-requested 1 1 {HEAD} {HEAD} target"),
            )],
        )
    };
    let before = seen_of(&requested());
    assert!(before.working_since.is_some());
    for gate_step in [
        "gate-could-not-run 1 1 1 1 no machine can take the gate",
        "gate-archiving 1",
        "gate-left 1 - its machine is gone",
    ] {
        assert!(matches!(
            Step::parse(gate_step),
            Step::GateCouldNotRun { .. } | Step::GateArchiving { .. } | Step::GateLeft { .. }
        ));
        let seen = seen_of(&plus(&requested(), vec![step(13 * MINUTE, gate_step)]));
        assert_eq!(seen.worked_ms, before.worked_ms, "{gate_step}");
        assert_eq!(seen.working_since, before.working_since, "{gate_step}");
    }
}

#[test]
fn a_gate_session_that_could_not_run_holds_the_clock() {
    for gate_step in [
        "gate-could-not-run 1 1 1 1 the gate session failed",
        "gate-archiving 1",
        "gate-left 1 - its machine is gone",
    ] {
        let seen = seen_of(&in_a_gate_session(vec![step(20 * MINUTE, gate_step)]));
        assert_eq!(seen.worked_ms, 18 * MINUTE, "{gate_step}");
        assert_eq!(seen.working_since, None, "{gate_step}");
    }
}

#[test]
fn a_ci_wait_step_that_breaks_the_rules_holds_nothing() {
    for text in [
        format!("ci-waiting 1 {HEAD} 1 0"),
        "ci-waiting 1 not-a-commit 1 0 main".to_string(),
        format!("ci-waiting x {HEAD} 1 0 main"),
        format!("ci-waiting 1 {HEAD} 1 0 main extra"),
    ] {
        let seen = seen_of(&plus(&building_to_pr(), vec![step(12 * MINUTE, &text)]));
        assert_eq!(seen.working_since, Some(0), "{text}");
    }
}

#[test]
fn the_ci_wait_step_reads_as_its_attempt_commit_clock_and_base() {
    assert_eq!(
        ci_waiting_of(&Step::parse(&format!(
            "ci-waiting 3 {} 2 600000 main",
            HEAD.to_uppercase()
        ))),
        Some(CiWaiting {
            attempt: 3,
            sha: HEAD.into(),
            since: (2, 600_000),
            base: "main".into(),
        })
    );
    assert_eq!(
        ci_waiting_of(&Step::parse(&format!("gate-passed {HEAD} 1"))),
        None
    );
}

#[test]
fn does_not_charge_a_gate_that_is_still_running() {
    let seen = seen_of(&plus(&building_to_pr(), vec![checkout(12 * MINUTE)]));
    assert_eq!(seen.worked_ms, 12 * MINUTE);
    assert_eq!(seen.working_since, None);
}

#[test]
fn does_not_charge_the_wait_for_checks_that_ends_in_pr_open() {
    let seen = seen_of(&plus(
        &building_to_pr(),
        vec![
            checkout(12 * MINUTE),
            step(25 * MINUTE, &format!("gate-passed {HEAD} 1")),
            step(26 * MINUTE, "gate-results-posted"),
            moved(40 * MINUTE, "building", "pr-open"),
        ],
    ));
    assert_eq!(seen.worked_ms, 12 * MINUTE);
    assert_eq!(seen.working_since, None);
}

#[test]
fn counts_a_session_that_hangs_on_a_gate_failure_sent_back() {
    let seen = seen_of(&plus(&building_to_pr(), vec![sent_back(30 * MINUTE)]));
    assert_eq!(seen.worked_ms, 30 * MINUTE);
    assert_eq!(seen.working_since, Some(30 * MINUTE));
    let hung = seen_of(&plus(
        &building_to_pr(),
        vec![
            sent_back(30 * MINUTE),
            moved(630 * MINUTE, "building", "stuck"),
        ],
    ));
    assert_eq!(hung.worked_ms, 630 * MINUTE);
}

#[test]
fn counts_the_time_after_a_reported_pull_request_while_no_gate_runs() {
    let seen = seen_of(&plus(
        &building_to_pr(),
        vec![moved(60 * MINUTE, "building", "stuck")],
    ));
    assert_eq!(seen.worked_ms, 60 * MINUTE);
}

#[test]
fn a_wall_clock_that_steps_back_adds_no_worked_time() {
    let (_dir, store) = open_store();
    let ledger = ledger(
        &store,
        MachineId::random(),
        1,
        scripted(&[
            T0 + 10 * MINUTE,
            T0 + 5 * MINUTE,
            T0 + 3 * MINUTE,
            T0 + 3 * MINUTE,
        ]),
    );
    let id = run_of(8);
    let cause = test_cause();
    let writes = [
        Event::Claimed {
            machine: "mac-mini".into(),
            github_user: "rawphp".into(),
        },
        Event::StateChanged {
            from: State::Ready,
            to: State::Triage,
        },
        Event::StateChanged {
            from: State::Triage,
            to: State::Building,
        },
        Event::StateChanged {
            from: State::Building,
            to: State::NeedsInfo,
        },
    ];
    for event in &writes {
        ledger.write(&id, event, &cause).unwrap();
    }
    let read = ledger.read(&id).unwrap();
    let order: Vec<(&str, u64)> = read.iter().map(|e| (e.event.as_str(), e.ms)).collect();
    assert_eq!(
        order,
        [
            ("claimed", T0 + 10 * MINUTE),
            ("state_changed", T0 + 5 * MINUTE),
            ("state_changed", T0 + 3 * MINUTE),
            ("state_changed", T0 + 3 * MINUTE),
        ]
    );
    let seen = read_progress(&read);
    assert_eq!(seen.worked_ms, 0);
    assert_eq!(seen.working_since, None);
    assert_eq!(seen.state, Some(State::NeedsInfo));
}

#[test]
fn a_wall_clock_that_steps_back_changes_no_event_order() {
    let seen = seen_of(&[
        moved(20 * MINUTE, "ready", "triage"),
        moved(15 * MINUTE, "triage", "building"),
        moved(10 * MINUTE, "building", "needs-info"),
    ]);
    assert_eq!(seen.state, Some(State::NeedsInfo));
    let order = seen_of(&[
        line(9 * MINUTE, "pr_opened", json!({"pr": 14, "url": "u"})),
        line(MINUTE, "pr_opened", json!({"pr": 12, "url": "v"})),
    ]);
    assert_eq!(order.opened, [14, 12]);
    assert_eq!(
        order.last_pr,
        Some(PullRequest {
            pr: 12,
            url: "v".into()
        })
    );
}
