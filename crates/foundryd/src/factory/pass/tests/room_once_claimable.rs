use super::*;

const NO_ROOM: &str =
    "host:vims.vcpu_limit: 8 of 8 vCPU in use by running workspaces, and the template takes 4";

fn on_vims() -> Rig {
    let mut rig = Rig::new();
    super::overflow::overflowing(&mut rig);
    rig.worker.inner.on_room(Err(NO_ROOM.into()));
    rig
}

fn left_for_no_machine(report: &PassReport, issue: u64) -> bool {
    waiting_reason(report, issue).is_some_and(|r| r.starts_with(placing::MACHINES_PAUSED))
}

#[test]
fn a_vims_project_at_its_run_limit_asks_for_no_room_and_waits_for_the_slot() {
    let mut rig = on_vims();
    rig.fleet_settings(|f| f.max_runs = 0);
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.worker.inner.rooms().is_empty());
    assert_eq!(waiting_reason(&report, 5).as_deref(), Some(NO_SLOT));
    assert!(rig.claimed_issues().is_empty());
}

#[test]
fn a_ready_issue_whose_blockers_are_open_asks_for_no_room_and_waits_on_its_blocker() {
    let mut rig = on_vims();
    rig.hub.ready(5);
    rig.hub.issue(2, &[]);
    rig.hub.edit(5, |issue| issue.linked = vec![2]);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.worker.inner.rooms().is_empty());
    let reason = waiting_reason(&report, 5).expect("a reason");
    assert!(reason.contains("blocked by #2"), "{reason}");
    assert!(rig.claimed_issues().is_empty());
}

#[test]
fn a_claimable_issue_asks_for_room_and_with_none_waits_with_its_reason_and_takes_no_slot() {
    let mut rig = on_vims();
    rig.fleet_settings(|f| f.max_runs = 1);
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.worker.inner.rooms(), [false]);
    assert!(left_for_no_machine(&report, 5), "{report:?}");
    assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
    assert_eq!(rig.book.runs_free(1), 1);
}

fn dependency_reads(rig: &Rig, issue: u64) -> usize {
    let path = format!("issues/{issue}/dependencies");
    rig.hub
        .calls()
        .iter()
        .filter(|args| args.iter().any(|a| a.contains(&path)))
        .count()
}

#[test]
fn once_room_is_refused_the_later_issues_of_the_pass_ask_for_none_and_are_not_read() {
    let mut rig = on_vims();
    for n in [5, 6] {
        rig.hub.ready(n);
    }
    let report = rig.pass();
    for n in [5, 6] {
        assert!(left_for_no_machine(&report, n), "{report:?}");
    }
    assert_eq!(rig.worker.inner.rooms(), [false]);
    assert_eq!(dependency_reads(&rig, 5), 1, "{:?}", rig.hub.calls());
    assert_eq!(dependency_reads(&rig, 6), 0, "{:?}", rig.hub.calls());
    assert!(rig.book.waiting_pass(project_id()).is_some());
}

#[test]
fn a_later_issue_kept_as_blocked_is_left_with_no_read_once_neither_host_has_room() {
    let mut rig = on_vims();
    rig.hub.issue(5, &["factory:ready", "postponed"]);
    rig.hub.ready(6);
    rig.hub.issue(2, &[]);
    rig.hub.edit(6, |issue| issue.linked = vec![2]);
    rig.pass();
    assert!(rig.worker.inner.rooms().is_empty());
    rig.hub
        .edit(5, |issue| issue.labels = vec!["factory:ready".into()]);
    rig.clock.advance(SNAPSHOT_EVERY);
    let report = rig.pass();
    assert!(left_for_no_machine(&report, 5), "{report:?}");
    assert!(left_for_no_machine(&report, 6), "{report:?}");
    assert_eq!(rig.worker.inner.rooms(), [false]);
    assert_eq!(dependency_reads(&rig, 6), 1, "{:?}", rig.hub.calls());
}

#[test]
fn an_issue_read_clear_and_refused_room_asks_for_none_once_a_blocker_opens() {
    let mut rig = on_vims();
    rig.hub.ready(5);
    let report = rig.pass();
    assert!(left_for_no_machine(&report, 5), "{report:?}");
    rig.hub.issue(2, &[]);
    rig.hub.edit(5, |issue| issue.linked = vec![2]);
    rig.clock.advance(Duration::from_secs(29));
    let report = rig.pass();
    let reason = waiting_reason(&report, 5).expect("a reason");
    assert!(reason.contains("blocked by #2"), "{reason}");
    assert!(rig.claimed_issues().is_empty());
    assert_eq!(rig.worker.inner.rooms(), [false]);
}
