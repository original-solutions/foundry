use super::*;
use crate::factory::runs::testing::codex_choice;

#[test]
fn the_director_keeps_the_fleets_effort_while_builds_are_on_codex() {
    let mut rig = Rig::new();
    ready(&mut rig);
    rig.fleet_settings(|f| {
        f.effort = "low".into();
        f.codex = Some(codex_choice());
    });
    directed(&mut rig, DIRECTOR);
    let sent = sends(&rig);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].effort, "low");
}
