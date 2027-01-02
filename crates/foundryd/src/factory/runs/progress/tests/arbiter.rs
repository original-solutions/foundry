use foundry_proto::ids::WorkspaceId;

use super::*;
use crate::factory::runs::testing::{Rig, run_id, workspace_record};
use crate::factory::worker::StoreView;

const HEAD: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";
const BASE: &str = "1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d";
const VPS: &str = "00000000-0000-0000-0000-000000000002";
const CHECK_URL: &str = "https://github.com/o/r/actions/runs/1";

fn building() -> Vec<Line> {
    vec![
        line(0, "claimed", json!({})),
        moved(0, "ready", "triage"),
        moved(0, "triage", "building"),
    ]
}

fn requested(ms: u64, k: u32) -> Line {
    step(ms, &format!("ruling-requested {k} {HEAD} {VPS} f1,f2"))
}

fn saved(ms: u64, k: u32) -> Line {
    step(
        ms,
        &format!(
            r#"ruling-saved {k} - [{{"id":"f1","ruling":"wrong","reason":"r"}},{{"id":"f2","ruling":"wrong","reason":"r"}}]"#
        ),
    )
}

fn passed(ms: u64, attempt: u32) -> Line {
    with_cause(
        step(ms, &format!("gate-passed {HEAD} 1")),
        json!({"step": "gate", "reason": "gate-passed", "attempt": attempt}),
    )
}

fn checkout(ms: u64, attempt: u32, base: &str) -> Line {
    line(
        ms,
        "gate_checkout",
        json!({"attempt": attempt, "dir": "/d", "sha": HEAD, "base_sha": base}),
    )
}

fn command(ms: u64, attempt: u32, command: &str) -> Line {
    line(
        ms,
        "gate_command",
        json!({"attempt": attempt, "command": command, "exit_code": 0, "duration_ms": 5}),
    )
}

fn sent_back(ms: u64, attempt: u32) -> Line {
    line(
        ms,
        "gate_sent_back",
        json!({"attempt": attempt, "run_ordinal": 1}),
    )
}

fn green(ms: u64, attempt: u32) -> Line {
    with_cause(
        line(
            ms,
            "checks_read",
            json!({"sha": HEAD, "checks": [{"name": "gate", "state": "passed",
                        "conclusion": "success", "url": CHECK_URL}]}),
        ),
        json!({"step": "gate", "reason": "required-checks-read", "attempt": attempt}),
    )
}

fn reopened(ms: u64) -> Vec<Line> {
    vec![
        requested(ms, 1),
        saved(ms + 1, 1),
        step(ms + 2, &format!("ruling-gate-requested 2 2 {HEAD} {VPS} 1")),
        passed(ms + 3, 2),
    ]
}

mod the_council_votes {
    use super::*;

    #[test]
    fn the_clock_is_held_until_the_councils_ruling_is_saved() {
        let unsure = step(
            20 * MINUTE,
            r#"ruling-saved 1 - [{"id":"f1","ruling":"unsure","reason":"r"}]"#,
        );
        let waiting = vec![requested(10 * MINUTE, 1), unsure];
        let seen = seen_of(&plus(&building(), waiting.clone()));
        assert_eq!(seen.worked_ms, 10 * MINUTE);
        assert_eq!(seen.working_since, None);
        let seen = seen_of(&plus(
            &building(),
            plus(&waiting, vec![saved(70 * MINUTE, 1)]),
        ));
        assert_eq!(seen.worked_ms, 10 * MINUTE);
        assert_eq!(seen.working_since, Some(70 * MINUTE));
    }
}

mod secret_wait {
    use super::*;

    #[test]
    fn the_clock_is_held_from_the_wait_and_the_later_ask_adds_none_of_it() {
        let waiting = seen_of(&plus(
            &building(),
            vec![step(10 * MINUTE, "ruling-secret-waiting 1")],
        ));
        assert_eq!(waiting.worked_ms, 10 * MINUTE);
        assert_eq!(waiting.working_since, None);
        let seen = seen_of(&plus(
            &building(),
            vec![
                step(10 * MINUTE, "ruling-secret-waiting 1"),
                requested(40 * MINUTE, 1),
                saved(55 * MINUTE, 1),
            ],
        ));
        assert_eq!(seen.worked_ms, 10 * MINUTE);
        assert_eq!(seen.working_since, Some(55 * MINUTE));
        assert_eq!(seen.worked_periods, [(0, 10 * MINUTE)]);
    }

    #[test]
    fn the_clock_runs_again_once_the_token_is_found_until_the_ruling_is_asked() {
        let seen = seen_of(&plus(
            &building(),
            vec![
                step(10 * MINUTE, "ruling-secret-waiting 1"),
                step(30 * MINUTE, "ruling-secret-held 1"),
            ],
        ));
        assert_eq!(seen.worked_ms, 10 * MINUTE);
        assert_eq!(seen.working_since, Some(30 * MINUTE));
        let seen = seen_of(&plus(
            &building(),
            vec![
                step(10 * MINUTE, "ruling-secret-waiting 1"),
                step(30 * MINUTE, "ruling-secret-held 1"),
                requested(60 * MINUTE, 1),
                saved(75 * MINUTE, 1),
            ],
        ));
        assert_eq!(seen.worked_ms, 40 * MINUTE);
        assert_eq!(seen.working_since, Some(75 * MINUTE));
        assert_eq!(
            seen.worked_periods,
            [(0, 10 * MINUTE), (30 * MINUTE, 60 * MINUTE)]
        );
    }

    #[test]
    fn a_token_found_for_a_ruling_already_asked_keeps_the_clock_held() {
        let seen = seen_of(&plus(
            &building(),
            vec![
                requested(10 * MINUTE, 1),
                step(20 * MINUTE, "ruling-secret-waiting 1"),
                step(30 * MINUTE, "ruling-secret-held 1"),
            ],
        ));
        assert_eq!(seen.worked_ms, 10 * MINUTE);
        assert_eq!(seen.working_since, None);
        let seen = seen_of(&plus(
            &building(),
            vec![
                requested(10 * MINUTE, 1),
                step(20 * MINUTE, "ruling-secret-waiting 1"),
                step(30 * MINUTE, "ruling-secret-held 1"),
                saved(50 * MINUTE, 1),
            ],
        ));
        assert_eq!(seen.worked_ms, 10 * MINUTE);
        assert_eq!(seen.working_since, Some(50 * MINUTE));
    }
}

#[test]
fn the_clock_is_held_from_ruling_requested_to_ruling_saved() {
    let seen = seen_of(&plus(
        &building(),
        vec![requested(10 * MINUTE, 1), saved(25 * MINUTE, 1)],
    ));
    assert_eq!(seen.worked_ms, 10 * MINUTE);
    assert_eq!(seen.working_since, Some(25 * MINUTE));
    assert_eq!(seen.worked_periods, [(0, 10 * MINUTE)]);
    let ruling = seen_of(&plus(&building(), vec![requested(10 * MINUTE, 1)]));
    assert_eq!(ruling.worked_ms, 10 * MINUTE);
    assert_eq!(ruling.working_since, None);
}

#[test]
fn a_ruling_unseen_keeps_the_clock_held_until_ruling_saved() {
    let seen = seen_of(&plus(
        &building(),
        vec![
            requested(10 * MINUTE, 1),
            step(12 * MINUTE, "ruling-unseen 1"),
            step(14 * MINUTE, "ruling-unseen 1"),
        ],
    ));
    assert_eq!(seen.worked_ms, 10 * MINUTE);
    assert_eq!(seen.working_since, None);
    let seen = seen_of(&plus(
        &building(),
        vec![
            requested(10 * MINUTE, 1),
            step(12 * MINUTE, "ruling-unseen 1"),
            saved(25 * MINUTE, 1),
        ],
    ));
    assert_eq!(seen.worked_ms, 10 * MINUTE);
    assert_eq!(seen.working_since, Some(25 * MINUTE));
}

#[test]
fn a_ruling_saved_with_no_ruling_requested_starts_no_clock() {
    let seen = seen_of(&plus(
        &building(),
        vec![checkout(10 * MINUTE, 1, BASE), saved(25 * MINUTE, 1)],
    ));
    assert_eq!(seen.worked_ms, 10 * MINUTE);
    assert_eq!(seen.working_since, None);
}

#[test]
fn a_ruling_saved_while_not_building_starts_no_clock() {
    let seen = seen_of(&plus(
        &building(),
        vec![
            requested(10 * MINUTE, 1),
            moved(12 * MINUTE, "building", "needs-info"),
            saved(25 * MINUTE, 1),
        ],
    ));
    assert_eq!(seen.worked_ms, 10 * MINUTE);
    assert_eq!(seen.working_since, None);
}

#[test]
fn a_pass_ruling_gate_requested_opened_takes_its_lines_and_base_from_attempt_from() {
    let seen = seen_of(&plus(
        &building(),
        [
            vec![
                checkout(MINUTE, 1, BASE),
                command(2 * MINUTE, 1, "cargo test"),
                command(3 * MINUTE, 1, "cargo clippy"),
                passed(4 * MINUTE, 1),
                step(5 * MINUTE, "gate-results-posted"),
                sent_back(6 * MINUTE, 1),
            ],
            reopened(7 * MINUTE),
        ]
        .concat(),
    ));
    let line = |command: &str| CommandLine {
        attempt: 1,
        command: command.into(),
        exit_code: 0,
        duration_ms: 5,
    };
    assert_eq!(
        seen.pass,
        Some(PassRecord {
            attempt: 2,
            sha: HEAD.into(),
            base_sha: BASE.into(),
            at_ms: 7 * MINUTE + 3,
            lines: vec![line("cargo test"), line("cargo clippy")],
            count: 1,
        })
    );
    assert!(seen.passed_attempts.contains(&2));
    assert!(!seen.results_posted);
}

#[test]
fn a_later_checkout_of_another_attempt_does_not_take_attempt_froms_lines() {
    let seen = seen_of(&plus(
        &building(),
        [
            vec![
                checkout(MINUTE, 1, BASE),
                command(2 * MINUTE, 1, "cargo test"),
                passed(4 * MINUTE, 1),
                sent_back(6 * MINUTE, 1),
                checkout(7 * MINUTE, 3, ""),
                command(8 * MINUTE, 3, "other"),
            ],
            reopened(9 * MINUTE),
        ]
        .concat(),
    ));
    let pass = seen.pass.expect("a pass");
    assert_eq!(pass.base_sha, BASE);
    assert_eq!(
        pass.lines
            .iter()
            .map(|line| line.command.as_str())
            .collect::<Vec<_>>(),
        ["cargo test"]
    );
}

#[test]
fn a_pass_from_an_attempt_gated_in_ci_takes_its_green_read() {
    let seen = seen_of(&plus(
        &building(),
        [
            vec![
                step(MINUTE, &format!("ci-waiting 1 {HEAD} 1 0 main")),
                passed(2 * MINUTE, 1),
                green(2 * MINUTE + 1, 1),
                sent_back(6 * MINUTE, 1),
            ],
            reopened(7 * MINUTE),
        ]
        .concat(),
    ));
    assert_eq!(seen.checks_passed.as_deref(), Some(HEAD));
    assert_eq!(
        seen.checks_passed_read,
        [CheckStatus {
            name: "gate".into(),
            state: CheckState::Passed,
            conclusion: "success".into(),
            url: Some(CHECK_URL.into()),
        }]
    );
    assert_eq!(seen.pass.map(|pass| pass.attempt), Some(2));
}

fn reopened_again(ms: u64) -> Vec<Line> {
    vec![
        sent_back(ms, 2),
        requested(ms + 1, 2),
        saved(ms + 2, 2),
        step(ms + 3, &format!("ruling-gate-requested 3 3 {HEAD} {VPS} 2")),
        passed(ms + 4, 3),
    ]
}

#[test]
fn a_second_ruling_takes_the_lines_and_base_of_the_attempt_that_was_gated() {
    let seen = seen_of(&plus(
        &building(),
        [
            vec![
                checkout(MINUTE, 1, BASE),
                command(2 * MINUTE, 1, "cargo test"),
                passed(4 * MINUTE, 1),
                green(5 * MINUTE, 1),
                sent_back(6 * MINUTE, 1),
            ],
            reopened(7 * MINUTE),
            reopened_again(9 * MINUTE),
        ]
        .concat(),
    ));
    assert_eq!(
        seen.pass,
        Some(PassRecord {
            attempt: 3,
            sha: HEAD.into(),
            base_sha: BASE.into(),
            at_ms: 9 * MINUTE + 4,
            lines: vec![CommandLine {
                attempt: 1,
                command: "cargo test".into(),
                exit_code: 0,
                duration_ms: 5,
            }],
            count: 1,
        })
    );
    assert_eq!(seen.checks_passed, None);
    assert!(seen.checks_passed_read.is_empty());
    assert!(seen.passed_attempts.contains(&3));
}

#[test]
fn a_second_ruling_takes_the_green_read_of_the_attempt_gated_in_ci() {
    let seen = seen_of(&plus(
        &building(),
        [
            vec![
                step(MINUTE, &format!("ci-waiting 1 {HEAD} 1 0 main")),
                passed(2 * MINUTE, 1),
                green(2 * MINUTE + 1, 1),
                sent_back(6 * MINUTE, 1),
            ],
            reopened(7 * MINUTE),
            reopened_again(9 * MINUTE),
        ]
        .concat(),
    ));
    let pass = seen.pass.expect("a pass");
    assert_eq!(pass.attempt, 3);
    assert!(pass.lines.is_empty());
    assert_eq!(pass.base_sha, "");
    assert_eq!(seen.checks_passed.as_deref(), Some(HEAD));
    assert_eq!(
        seen.checks_passed_read,
        [CheckStatus {
            name: "gate".into(),
            state: CheckState::Passed,
            conclusion: "success".into(),
            url: Some(CHECK_URL.into()),
        }]
    );
}

#[test]
fn a_chained_ruling_takes_the_green_read_from_the_intermediate_ci_attempt() {
    let seen = seen_of(&plus(
        &building(),
        [
            vec![
                step(MINUTE, &format!("ci-waiting 1 {HEAD} 1 0 main")),
                sent_back(2 * MINUTE, 1),
                requested(3 * MINUTE, 1),
                saved(3 * MINUTE + 1, 1),
                step(
                    3 * MINUTE + 2,
                    &format!("ruling-gate-requested 2 2 {HEAD} {VPS} 1"),
                ),
                step(3 * MINUTE + 3, &format!("ci-waiting 2 {HEAD} 1 0 main")),
                passed(4 * MINUTE, 2),
                green(4 * MINUTE + 1, 2),
            ],
            reopened_again(6 * MINUTE),
        ]
        .concat(),
    ));
    let pass = seen.pass.expect("a pass");
    assert_eq!(pass.attempt, 3);
    assert_eq!(seen.checks_passed.as_deref(), Some(HEAD));
    assert_eq!(
        seen.checks_passed_read,
        [CheckStatus {
            name: "gate".into(),
            state: CheckState::Passed,
            conclusion: "success".into(),
            url: Some(CHECK_URL.into()),
        }]
    );
}

#[test]
fn a_pass_from_an_attempt_gated_locally_takes_no_read() {
    let seen = seen_of(&plus(
        &building(),
        [
            vec![
                checkout(MINUTE, 1, BASE),
                command(2 * MINUTE, 1, "cargo test"),
                passed(4 * MINUTE, 1),
                green(5 * MINUTE, 1),
                sent_back(6 * MINUTE, 1),
            ],
            reopened(7 * MINUTE),
        ]
        .concat(),
    ));
    assert_eq!(seen.checks_passed, None);
    assert!(seen.checks_passed_read.is_empty());
}

#[test]
fn a_plain_pass_still_reads_its_own_attempt() {
    let seen = seen_of(&plus(
        &building(),
        vec![
            checkout(MINUTE, 1, BASE),
            command(2 * MINUTE, 1, "cargo test"),
            passed(4 * MINUTE, 1),
            sent_back(6 * MINUTE, 1),
            checkout(7 * MINUTE, 2, ""),
            command(8 * MINUTE, 2, "cargo build"),
            passed(9 * MINUTE, 2),
        ],
    ));
    let pass = seen.pass.expect("a pass");
    assert_eq!(pass.base_sha, "");
    assert_eq!(pass.lines.len(), 1);
    assert_eq!(pass.lines[0].command, "cargo build");
}

fn arbiter_ws() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0xa1))
}

fn gate_ws() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0x93))
}

fn rig_holding(name: &str, id: WorkspaceId) -> Rig {
    let mut rig = Rig::new();
    rig.view = StoreView::builder()
        .online(rig.machine)
        .workspace(workspace_record(rig.machine, id, name))
        .build();
    rig
}

#[test]
fn live_workspaces_holds_the_arbiter_workspace_counted_from_ruling_requested() {
    let run = run_id(1);
    let rig = rig_holding("fac/8-1-a1", arbiter_ws());
    assert!(live_workspaces(&rig.ctx(), &run, &rig.events(&run)).is_empty());
    rig.step(&run, &format!("ruling-requested 1 {HEAD} {VPS} f1"));
    let live = live_workspaces(&rig.ctx(), &run, &rig.events(&run));
    assert_eq!(live.len(), 1, "{live:?}");
    assert_eq!(live[0].id, arbiter_ws());
    assert!(live[0].gate);
}

#[test]
fn live_workspaces_holds_every_arbiter_workspace_up_to_the_highest_k() {
    let run = run_id(1);
    let id = |n: u128| WorkspaceId(uuid::Uuid::from_u128(0xa0 + n));
    let mut rig = Rig::new();
    rig.view = StoreView::builder()
        .online(rig.machine)
        .workspace(workspace_record(rig.machine, id(1), "fac/8-1-a1"))
        .workspace(workspace_record(rig.machine, id(2), "fac/8-1-a2"))
        .workspace(workspace_record(rig.machine, id(3), "fac/8-1-a3"))
        .build();
    rig.step(&run, &format!("ruling-requested 2 {HEAD} {VPS} f1"));
    let live = live_workspaces(&rig.ctx(), &run, &rig.events(&run));
    let mut held: Vec<(WorkspaceId, bool)> = live.iter().map(|live| (live.id, live.gate)).collect();
    held.sort();
    assert_eq!(held, [(id(1), true), (id(2), true)], "{live:?}");
}

#[test]
fn live_workspaces_holds_the_gate_workspace_ruling_gate_requested_names() {
    let run = run_id(1);
    let rig = rig_holding("fac/8-1-g3", gate_ws());
    assert!(live_workspaces(&rig.ctx(), &run, &rig.events(&run)).is_empty());
    rig.step(&run, &format!("ruling-gate-requested 2 3 {HEAD} {VPS} 1"));
    let live = live_workspaces(&rig.ctx(), &run, &rig.events(&run));
    assert_eq!(live.len(), 1, "{live:?}");
    assert_eq!(live[0].id, gate_ws());
    assert!(live[0].gate);
}
