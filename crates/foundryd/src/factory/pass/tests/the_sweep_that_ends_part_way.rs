use super::the_sweep_when_the_store_fails::{break_store_with, finished, fleet_with, workspace_of};
use super::*;

#[test]
fn is_swept_again_by_the_next_pass() {
    let mut rig = Rig::new();
    finished(&rig, 3);
    finished(&rig, 4);
    assert_eq!(rig.pass().failed, None);
    let swept = rig.memo.swept;
    assert!(swept.is_some());
    rig.view = fleet_with(&[3]);
    rig.clock.advance(STUCK_READ_EVERY);
    break_store_with(&rig, 3, "ALTER TABLE factory_records RENAME TO gone");
    let report = rig.pass();
    assert!(report.failed.is_some(), "{report:?}");
    assert!(report.archived.contains(&workspace_of(3)), "{report:?}");
    assert_eq!(
        rig.memo.swept, swept,
        "a sweep that did not finish is not counted as done"
    );
}

fn finished_stuck(rig: &Rig, issue: u64) -> RunId {
    let run = rig.run_in(issue, 1, State::Stuck);
    rig.ledger
        .write(
            &run,
            &Event::Finished {
                outcome: crate::factory::ledger::events::Outcome::Stuck,
                total_ms: 0,
                gate_attempts: 0,
                review_cycles: None,
                pr_url: None,
                pr_end: None,
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
    run
}

#[test]
fn a_sweep_that_stops_at_its_last_run_is_done_at_the_next_pass() {
    let mut rig = Rig::new();
    finished_stuck(&rig, 3);
    assert_eq!(rig.pass().failed, None);
    rig.view = fleet_with(&[3]);
    rig.hub.fail("issue view 3", usize::MAX);
    rig.clock.advance(STUCK_READ_EVERY);
    let first = rig.pass();
    assert!(first.failed.is_some(), "the sweep is due: {first:?}");
    let next = rig.pass();
    assert_eq!(next.failed, None, "it sweeps on after run 3: {next:?}");
    let after = rig.pass();
    assert_eq!(after.failed, None, "{after:?}");
    assert_eq!(rig.status().idle, None, "{:?}", rig.status());
}

#[test]
fn a_sweep_that_fails_again_waits_for_the_next_stuck_read() {
    let mut rig = Rig::new();
    for issue in [3, 4, 5] {
        finished_stuck(&rig, issue);
    }
    assert_eq!(rig.pass().failed, None);
    rig.view = fleet_with(&[3, 4, 5]);
    for issue in [3, 4, 5] {
        rig.hub.fail(&format!("issue view {issue}"), usize::MAX);
    }
    rig.clock.advance(STUCK_READ_EVERY);
    let first = rig.pass();
    assert!(
        first.failed.is_some(),
        "the sweep stops at run 3: {first:?}"
    );
    let retry = rig.pass();
    assert!(
        retry.failed.is_some(),
        "the retry stops at run 4: {retry:?}"
    );
    let next = rig.pass();
    assert_eq!(
        next.failed, None,
        "the next sweep waits for STUCK_READ_EVERY: {next:?}"
    );
    assert_eq!(rig.status().idle, None, "{:?}", rig.status());
}

#[test]
fn a_run_whose_sweep_always_fails_does_not_keep_the_runs_after_it_from_being_swept() {
    let mut rig = Rig::new();
    finished_stuck(&rig, 3);
    finished_stuck(&rig, 4);
    rig.hub.issue(4, &[]);
    assert_eq!(rig.pass().failed, None);
    rig.view = fleet_with(&[3, 4]);
    rig.hub.fail("issue view 3", usize::MAX);
    rig.clock.advance(STUCK_READ_EVERY);
    let first = rig.pass();
    assert!(
        first.failed.is_some(),
        "the sweep stops at run 3: {first:?}"
    );
    assert!(!first.archived.contains(&workspace_of(4)), "{first:?}");
    let next = rig.pass();
    assert_eq!(next.failed, None, "{next:?}");
    assert!(
        next.archived.contains(&workspace_of(4)),
        "the sweep goes on from run 4: {next:?}"
    );
    rig.clock.advance(STUCK_READ_EVERY);
    let again = rig.pass();
    assert!(
        again.failed.is_some(),
        "the next sweep tries run 3 again: {again:?}"
    );
}
