use super::*;
use crate::factory::ledger::events::Outcome;

fn finish(rig: &Rig, run: &RunId) {
    rig.ledger
        .write(
            run,
            &Event::Finished {
                outcome: Outcome::PrOpen,
                total_ms: 0,
                gate_attempts: 0,
                review_cycles: None,
                pr_url: None,
                pr_end: None,
            },
            &Cause::new(CauseStep::Start, "test"),
        )
        .unwrap();
}

pub(super) fn finished(rig: &Rig, issue: u64) -> RunId {
    let run = rig.run_in(issue, 1, State::Building);
    finish(rig, &run);
    run
}

pub(super) fn workspace_of(issue: u64) -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0xa00 + u128::from(issue)))
}

pub(super) fn fleet_with(issues: &[u64]) -> StoreView {
    let mut view = StoreView::builder().online(me()).online(builder_machine());
    for issue in issues {
        view = view.workspace(workspace_record(
            builder_machine(),
            workspace_of(*issue),
            &format!("fac/{issue}-1"),
        ));
    }
    view.build()
}

fn break_store_when_archived(rig: &Rig, issue: u64) {
    break_store_with(rig, issue, "ALTER TABLE factory_records RENAME TO gone");
}

pub(super) fn break_store_with(rig: &Rig, issue: u64, sql: &'static str) {
    let path = rig._dir.path().join("foundry.db");
    *rig.worker.after_archive.lock().unwrap() = Some(Box::new(move |archived| {
        if archived == workspace_of(issue) {
            rusqlite::Connection::open(&path)
                .unwrap()
                .execute_batch(sql)
                .unwrap();
        }
    }));
}

fn unreadable_notes(report: &PassReport) -> Vec<&RunId> {
    report
        .runs
        .iter()
        .filter(|(_, said)| said == UNREADABLE_SWEPT)
        .map(|(run, _)| run)
        .collect()
}

#[test]
fn a_reconcile_that_fails_in_the_store_ends_the_pass_and_notes_no_run() {
    let mut rig = Rig::new();
    let (first, second) = (finished(&rig, 3), finished(&rig, 4));
    assert_eq!(rig.pass().failed, None);
    rig.view = fleet_with(&[3]);
    rig.clock.advance(STUCK_READ_EVERY);
    break_store_when_archived(&rig, 3);
    let report = rig.pass();
    assert!(report.failed.is_some(), "{report:?}");
    assert!(
        report.archived.contains(&workspace_of(3)),
        "run {first}'s workspace was archived before the store failed: {report:?}"
    );
    assert_eq!(
        unreadable_notes(&report),
        Vec::<&RunId>::new(),
        "run {second} is readable: only the store failed: {report:?}"
    );
}

#[test]
fn a_failed_check_for_a_finished_run_ends_the_pass() {
    let mut rig = Rig::new();
    finished(&rig, 3);
    assert_eq!(rig.pass().failed, None);
    let second = finished(&rig, 4);
    rig.view = fleet_with(&[3]);
    rig.clock.advance(STUCK_READ_EVERY);
    break_store_with(&rig, 3, "ALTER TABLE factory_records DROP COLUMN record");
    let report = rig.pass();
    assert!(
        report.failed.is_some(),
        "the sweep could not ask whether {second} finished: {report:?}"
    );
    assert_eq!(
        unreadable_notes(&report),
        Vec::<&RunId>::new(),
        "{report:?}"
    );
}

#[test]
fn an_orphan_read_that_fails_in_the_store_ends_the_pass_and_notes_no_run() {
    let mut rig = Rig::new();
    let run = finished(&rig, 3);
    rig.view = fleet_with(&[3]);
    break_store_when_archived(&rig, 3);
    let report = rig.pass();
    assert!(report.failed.is_some(), "{report:?}");
    assert!(
        report.archived.contains(&workspace_of(3)),
        "the reconcile archived it before the store failed: {report:?}"
    );
    assert_eq!(
        unreadable_notes(&report),
        Vec::<&RunId>::new(),
        "run {run} is readable: only the store failed: {report:?}"
    );
}
