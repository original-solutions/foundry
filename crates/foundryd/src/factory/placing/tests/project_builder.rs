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

fn claim_beside_a_waiting_project(waits_with: &str, speaks: u16, held: MachineHeld) -> bool {
    claim_with("", waits_with, speaks, held)
}

fn claim_with(builder: &str, waits_with: &str, speaks: u16, held: MachineHeld) -> bool {
    let mac = MachineId::random();
    let settings = SharedSettings::default();
    let view = StoreView::builder()
        .online(mac)
        .speaks(mac, speaks)
        .sample(sample(mac, 0, 0.0))
        .held(mac, held)
        .build();
    let keep = [Kept {
        builder: waits_with.to_owned(),
        ..kept(LOGIN, "alpha")
    }];
    let mut reserved = Reserved::default();
    let who = For::project(LOGIN, &settings, ProjectId::random()).built_by(builder);
    match place_claim(
        &view,
        &settings,
        who,
        &mut reserved,
        &keep,
        &[],
        Work::Fresh,
    ) {
        Ok(target) => {
            assert_eq!(target, Target::Machine(mac));
            true
        }
        Err(refused) => {
            assert!(
                refused.reasons[0].ends_with(": kept for alpha"),
                "{:?}",
                refused.reasons
            );
            false
        }
    }
}

#[test]
fn a_machine_is_kept_for_a_waiting_project_only_when_it_can_build_with_its_skill() {
    let with = || holding(&["acme-build"], true);
    let without = || holding(&["factory-build"], true);
    assert!(claim_beside_a_waiting_project(
        "acme-build",
        BUILDER_SINCE,
        without()
    ));
    assert!(claim_beside_a_waiting_project(
        "acme-build",
        BUILDER_SINCE - 1,
        with()
    ));
    assert!(!claim_beside_a_waiting_project(
        "acme-build",
        BUILDER_SINCE,
        with()
    ));
    assert!(!claim_beside_a_waiting_project(
        "",
        BUILDER_SINCE - 1,
        without()
    ));
}

#[test]
fn a_machine_without_factory_build_is_not_kept_for_a_waiting_project_that_needs_it() {
    let claims = |factory_build| {
        claim_with(
            "acme-build",
            "",
            BUILDER_SINCE,
            holding(&["acme-build"], factory_build),
        )
    };
    assert!(claims(false));
    assert!(!claims(true));
}
