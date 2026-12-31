use std::time::Duration;

use super::following_a_building_run::building_with_report;
use super::*;
use crate::factory::runs::progress::{Seen, UNREACHABLE_FOR};

fn gate_workspace() -> WorkspaceId {
    WorkspaceId(uuid::Uuid::from_u128(0x6a7))
}

pub(super) fn gated(rig: &mut Rig) -> RunId {
    let run = building_with_report(rig);
    rig.finishes_with_pull_12();
    rig.worker.inner.on_create(Ok(gate_workspace()));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(seen(rig, &run).pr_reported, "{report:?}");
    assert!(
        gating::gate_running(&rig.ledger.read(&run).unwrap()),
        "{report:?}"
    );
    run
}

fn away(rig: &mut Rig, span: Duration, prompts: u64) {
    let workspace = WorkspaceId(uuid::Uuid::from_u128(0x55));
    let session = SessionId(uuid::Uuid::from_u128(0x56));
    rig.view = StoreView::builder()
        .online(me())
        .workspace(workspace_record(builder_machine(), workspace, "fac/5-1"))
        .workspace(workspace_record(
            builder_machine(),
            gate_workspace(),
            "fac/5-1-g1",
        ))
        .session(
            session_record(
                builder_machine(),
                session,
                workspace,
                SessionState::Unreachable,
            )
            .at(3),
        )
        .turn(SessionTurn {
            session,
            workspace,
            project: project_id(),
            turn: 1,
            prompts,
            question: false,
        })
        .unreachable(builder_machine(), span)
        .build();
}

fn seen(rig: &Rig, run: &RunId) -> Seen {
    read_progress(&rig.ledger.read(run).unwrap())
}

fn interruptions(rig: &Rig, run: &RunId) -> usize {
    rig.ledger
        .read(run)
        .unwrap()
        .iter()
        .filter(|event| event.event == "session_interrupted")
        .count()
}

fn said_of(report: &PassReport, run: &RunId) -> Vec<String> {
    report
        .runs
        .iter()
        .filter(|(r, _)| r == run)
        .map(|(_, s)| s.clone())
        .collect()
}

#[test]
fn is_interrupted_at_15_minutes_with_its_gate_in_flight_marked_could_not_run() {
    let mut rig = Rig::new();
    let run = gated(&mut rig);
    away(&mut rig, UNREACHABLE_FOR, 2);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = said_of(&report, &run);
    assert!(
        said.iter().any(|s| s.starts_with("resume: Archiving")),
        "{said:?}"
    );
    assert_eq!(interruptions(&rig, &run), 1);
    let events = rig.ledger.read(&run).unwrap();
    assert!(!gating::gate_running(&events));
    assert!(
        events.iter().any(|event| {
            event.data["step"]
                .as_str()
                .is_some_and(|step| step.starts_with("gate-could-not-run "))
        }),
        "the gate in flight could not run"
    );
    rig.view = fleet();
    rig.worker
        .inner
        .on_create(Ok(WorkspaceId(uuid::Uuid::from_u128(0x5e8))));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = said_of(&report, &run);
    assert!(
        said.iter()
            .any(|s| s.starts_with("resume: ") && !s.contains("Archiving")),
        "{said:?}"
    );
    assert!(
        rig.creates().iter().any(|c| c.name == "fac/5-1-r1"),
        "the resume workspace is asked for: {:?}",
        rig.creates()
    );
}

#[test]
fn a_resume_placed_on_the_builder_holds_it_against_another_project_s_claims() {
    let mut rig = Rig::new();
    rig.shared.limits.insert(builder_machine(), limits(1));
    rig.shared.project_factory.insert(
        other_project(),
        ProjectFactory {
            on: true,
            logins: vec![LOGIN.into()],
            ..Default::default()
        },
    );
    gated(&mut rig);
    away(&mut rig, UNREACHABLE_FOR, 2);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    rig.view = fleet();
    rig.worker
        .inner
        .on_create(Ok(WorkspaceId(uuid::Uuid::from_u128(0x5e8))));
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(
        rig.creates().iter().any(|c| c.name == "fac/5-1-r1"),
        "the resume workspace is asked for: {:?}",
        rig.creates()
    );
    let mut other = Rig::new();
    other.project.id = other_project();
    other.shared = rig.shared.clone();
    other.book = rig.book.clone();
    other.hub.ready(7);
    let theirs = other.pass();
    assert!(other.claimed_issues().is_empty(), "{theirs:?}");
    let reason = waiting_reason(&theirs, 7).unwrap_or_default();
    assert!(
        reason.starts_with("no machine can take it now")
            && reason.contains("builder: sessions 1 at limit 1"),
        "{reason}"
    );
}

#[test]
fn records_nothing_and_stays_building_short_of_15_minutes() {
    let mut rig = Rig::new();
    let run = gated(&mut rig);
    away(&mut rig, UNREACHABLE_FOR - Duration::from_secs(1), 2);
    let before = rig.ledger.read(&run).unwrap().len();
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let said = said_of(&report, &run);
    assert_eq!(said, vec!["gate: NotReady".to_string()], "{report:?}");
    assert_eq!(interruptions(&rig, &run), 0);
    assert_eq!(seen(&rig, &run).state, Some(State::Building));
    assert!(gating::gate_running(&rig.ledger.read(&run).unwrap()));
    assert_eq!(rig.ledger.read(&run).unwrap().len(), before, "{report:?}");
}

#[test]
fn a_session_at_rest_when_last_seen_keeps_going_to_the_gate() {
    let mut rig = Rig::new();
    let run = gated(&mut rig);
    away(&mut rig, UNREACHABLE_FOR, 1);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(interruptions(&rig, &run), 0);
    let said = said_of(&report, &run);
    assert!(said.iter().any(|s| s.starts_with("gate: ")), "{said:?}");
    assert!(!said.iter().any(|s| s.starts_with("resume: ")), "{said:?}");
}
