use super::a_claim_placed_away_from_its_archived_workspace::{
    archived, claimed_with_its_workspace_archived_on_the_builder, steps_of,
};
use super::*;
use crate::factory::worker::FleetViewBuilder;

fn second() -> MachineId {
    MachineId(uuid::Uuid::from_u128(0x3))
}

fn on(machine: MachineId, secs: u64) -> FleetViewBuilder {
    StoreView::builder()
        .online(me())
        .online(machine)
        .sample(sample(machine, 0).with(|b| {
            b.compiles_waiting = 2;
            b.longest_wait_secs = secs;
        }))
        .held(machine, builder_held())
}

fn created_on(rig: &Rig) -> Vec<Target> {
    rig.worker
        .inner
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            Call::Create { target, .. } => Some(target),
            _ => None,
        })
        .collect()
}

#[test]
fn a_ready_issue_waits_for_the_compiles_and_is_claimed_once_they_run() {
    let mut rig = Rig::new();
    rig.view = on(builder_machine(), 60).build();
    rig.hub.ready(7);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(report.claimed.is_empty(), "{report:?}");
    let reason = waiting_reason(&report, 7).unwrap_or_default();
    assert!(
        reason.contains("builder: 2 compiles wait for memory"),
        "{report:?}"
    );
    rig.view = on(builder_machine(), 59).build();
    let report = rig.pass();
    assert_eq!(
        report.claimed,
        vec![RunId::new(REPO, 7, 1).unwrap()],
        "{report:?}"
    );
}

#[test]
fn a_resume_is_placed_while_compiles_wait() {
    let mut rig = Rig::new();
    super::a_host_project_s_resume::interrupted_with_its_resume_owed(&mut rig);
    rig.view = on(builder_machine(), 600).build();
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(
        created_on(&rig),
        vec![Target::Machine(builder_machine())],
        "{report:?}"
    );
}

#[test]
fn a_claim_moves_to_a_machine_where_compiles_wait() {
    let mut rig = Rig::new();
    rig.shared.machines.push(Machine {
        id: second(),
        name: "second".into(),
        address: String::new(),
        key: Hex::default(),
    });
    let run = claimed_with_its_workspace_archived_on_the_builder(&mut rig);
    rig.view = on(second(), 600)
        .online(builder_machine())
        .sample(sample(builder_machine(), 0))
        .held(builder_machine(), builder_held())
        .workspace(workspace_record(builder_machine(), archived(), "fac/5-1").gone())
        .build();
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let steps = steps_of(&rig, &run);
    assert!(
        steps.contains(&format!("claim-moved {}", second())),
        "{report:?}: {steps:?}"
    );
    assert_eq!(created_on(&rig), vec![Target::Machine(second())]);
}
