use super::*;

fn gated(checks: &str, merge_state: &str) -> (Rig, RunId) {
    let mut rig = Rig::new();
    let run = reviewed_pr_open(&mut rig, 8);
    {
        let mut hub = rig.hub.lock();
        hub.undrafted.insert(12);
        hub.mergeable.insert(12, "MERGEABLE".into());
        hub.merge_state.insert(12, merge_state.into());
        hub.rollup.insert(12, serde_json::from_str(checks).unwrap());
    }
    (rig, run)
}

fn live(rig: &Rig, run: &RunId) -> foundry_proto::factory::LiveRun {
    let status = rig.status();
    let found = status.runs.iter().find(|r| r.run == *run).cloned();
    found.unwrap_or_else(|| panic!("the run is live: {status:?}"))
}

const RUNNING: &str = r#"[{"__typename":"CheckRun","name":"Frontend Tests (unit + e2e)","status":"IN_PROGRESS","conclusion":""}]"#;
const ONE_FAILED_ONE_RUNNING: &str = r#"[{"__typename":"CheckRun","name":"required","status":"IN_PROGRESS","conclusion":""},{"__typename":"CheckRun","name":"optional","status":"COMPLETED","conclusion":"FAILURE"}]"#;
const ONE_FAILED: &str = r#"[{"__typename":"CheckRun","name":"required","status":"COMPLETED","conclusion":"SUCCESS"},{"__typename":"CheckRun","name":"optional","status":"COMPLETED","conclusion":"FAILURE"}]"#;

#[test]
fn a_mergeable_pull_request_blocked_by_a_running_check_says_so_in_the_status() {
    let (mut rig, run) = gated(RUNNING, "BLOCKED");
    rig.pass();
    let live = live(&rig, &run);
    assert_eq!(live.step, "pr-open");
    assert_eq!(live.merge_blocked.as_deref(), Some("Checks still running"));
    assert!(!live.conflict, "{live:?}");
    let json = serde_json::to_value(&live).unwrap();
    assert_eq!(json["merge_blocked"], "Checks still running");
    assert!(json.get("conflict").is_none(), "{json}");
}

#[test]
fn a_required_check_still_running_is_named_when_an_optional_one_has_failed() {
    let (mut rig, run) = gated(ONE_FAILED_ONE_RUNNING, "BLOCKED");
    rig.pass();
    assert_eq!(
        live(&rig, &run).merge_blocked.as_deref(),
        Some("Checks still running")
    );
    rig.hub.lock().merge_state.insert(12, "UNSTABLE".into());
    rig.clock.advance(Duration::from_secs(60));
    rig.pass();
    assert_eq!(live(&rig, &run).merge_blocked, None);
}

#[test]
fn a_failing_check_that_is_not_required_leaves_the_merge_open() {
    let (mut rig, run) = gated(ONE_FAILED, "UNSTABLE");
    rig.pass();
    let live = live(&rig, &run);
    assert_eq!(live.step, "pr-open");
    assert_eq!(live.merge_blocked, None);
    assert_eq!(pr_views(&rig), 1, "no second read");
}

#[test]
fn a_run_waiting_for_checks_is_open_to_merge_on_the_first_pass_after_a_minute() {
    let (mut rig, run) = gated(RUNNING, "BLOCKED");
    rig.pass();
    rig.hub.lock().merge_state.insert(12, "CLEAN".into());
    rig.clock.advance(Duration::from_secs(59));
    rig.pass();
    assert_eq!(
        live(&rig, &run).merge_blocked.as_deref(),
        Some("Checks still running")
    );
    rig.clock.advance(Duration::from_secs(1));
    rig.pass();
    assert_eq!(live(&rig, &run).merge_blocked, None);
}

#[test]
fn a_conflicting_run_has_no_other_reason() {
    let (mut rig, run) = gated(RUNNING, "DIRTY");
    rig.fleet_settings(|f| f.max_runs = 0);
    rig.hub.lock().mergeable.insert(12, "CONFLICTING".into());
    rig.pass();
    let live = live(&rig, &run);
    assert!(live.conflict, "{live:?}");
    assert_eq!(live.merge_blocked, None);
}

#[test]
fn a_run_just_moved_to_pr_open_says_its_pull_request_is_being_read() {
    let mut rig = Rig::new();
    let run = gate_results_posted(&mut rig, 8);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let live = live(&rig, &run);
    assert_eq!(live.step, "pr-open");
    assert_eq!(
        live.merge_blocked.as_deref(),
        Some("Reading the pull request…")
    );
}

#[test]
fn a_run_that_is_building_never_has_a_reason() {
    let (mut rig, run) = gated(RUNNING, "BLOCKED");
    let report = pass_reviewed(&mut rig);
    assert!(
        said(&report, &run)
            .iter()
            .any(|l| l.starts_with("feedback: Decided")),
        "the round starts: {report:?}"
    );
    let live = live(&rig, &run);
    assert_ne!(live.step, "pr-open");
    assert_eq!(live.merge_blocked, None);
}
