use super::*;
use crate::factory::runs::testing::codex_choice;

#[test]
fn the_arbiter_keeps_the_fleets_effort_while_builds_are_on_codex() {
    let mut flow = arbitrated();
    flow.rig.settings.fleet.codex = Some(codex_choice());
    assert_eq!(asked(&mut flow), GateStep::Running);
    let efforts: Vec<String> = flow
        .arbiter
        .arbiter_starts()
        .into_iter()
        .map(|start| start.effort)
        .collect();
    assert_eq!(efforts, [flow.rig.settings.fleet.effort.clone()]);
    assert_ne!(efforts[0], codex_choice().effort);
}
