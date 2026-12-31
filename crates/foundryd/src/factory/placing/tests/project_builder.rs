use foundry_proto::factory::HubSkill;

use super::*;

fn holding(skills: &[&str], factory_build: bool) -> MachineHeld {
    MachineHeld {
        hub: Some(
            skills
                .iter()
                .map(|name| HubSkill {
                    name: (*name).to_owned(),
                    description: String::new(),
                    alias: None,
                })
                .collect(),
        ),
        ..holds(&[LOGIN], factory_build)
    }
}

fn placed(
    machine: MachineId,
    speaks: u16,
    held: MachineHeld,
    builder: &str,
    need: Need,
) -> Result<MachineId, Vec<String>> {
    let settings = SharedSettings::default();
    let view = StoreView::builder()
        .online(machine)
        .speaks(machine, speaks)
        .sample(sample(machine, 0, 0.0))
        .held(machine, held)
        .build();
    let who = For::project(LOGIN, &settings, ProjectId::random()).built_by(builder);
    place_check(&view, &settings, who, need, &|_| 0, &ForGates::default())
        .map_err(|refused| refused.reasons)
}

#[test]
fn a_build_goes_to_a_machine_whose_hub_holds_the_projects_skill() {
    let mac = MachineId::random();
    let held = holding(&["acme-build"], false);
    assert_eq!(
        placed(mac, BUILDER_SINCE, held, "acme-build", Need::Run),
        Ok(mac)
    );
}

#[test]
fn a_build_waits_naming_the_skill_no_machine_holds() {
    let mac = MachineId::random();
    for held in [
        holding(&["factory-build"], true),
        MachineHeld {
            hub: None,
            ..holds(&[LOGIN], true)
        },
    ] {
        let why = placed(mac, BUILDER_SINCE, held, "acme-build", Need::Run).unwrap_err();
        assert_eq!(why.len(), 1, "{why:?}");
        assert!(why[0].ends_with(": no acme-build skill"), "{why:?}");
    }
}

#[test]
fn a_machine_older_than_the_builder_takes_no_build_of_the_project() {
    let mac = MachineId::random();
    let held = holding(&["acme-build"], true);
    let why = placed(mac, BUILDER_SINCE - 1, held, "acme-build", Need::Run).unwrap_err();
    assert!(why[0].contains("BUILDER_SINCE"), "{why:?}");
    let held = holding(&["acme-build"], true);
    assert_eq!(placed(mac, BUILDER_SINCE - 1, held, "", Need::Run), Ok(mac));
}

#[test]
fn a_gate_of_such_a_project_is_placed_as_before() {
    let mac = MachineId::random();
    let held = || holding(&[], true);
    assert_eq!(
        placed(mac, BUILDER_SINCE - 1, held(), "acme-build", Need::Gate),
        Ok(mac)
    );
    let without = holding(&["acme-build"], false);
    let why = placed(mac, BUILDER_SINCE, without, "acme-build", Need::Gate).unwrap_err();
    assert!(why[0].contains("no factory-build skill"), "{why:?}");
}
