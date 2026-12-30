use super::*;
use foundry_proto::factory::AgentModel;

fn fleet_on(rig: &mut Rig) {
    rig.fleet_settings(|fleet| {
        fleet.model = "opus".into();
        fleet.effort = "high".into();
        fleet.codex = Some(AgentModel {
            model: "gpt-5.5-codex".into(),
            effort: "medium".into(),
        });
    });
}

fn own(rig: &mut Rig, model: &str, effort: &str) {
    rig.project_settings(|project| {
        project.model = model.into();
        project.effort = effort.into();
    });
}

fn chosen(rig: &mut Rig) -> (String, String) {
    let settings = rig.with_world(|world, _| run_settings(world));
    (settings.fleet.model, settings.fleet.effort)
}

fn pair(model: &str, effort: &str) -> (String, String) {
    (model.to_owned(), effort.to_owned())
}

#[test]
fn a_projects_run_settings_carry_its_own_model_and_effort_in_place_of_the_fleets() {
    let mut rig = Rig::new();
    fleet_on(&mut rig);
    own(&mut rig, "sonnet", "low");
    let settings = rig.with_world(|world, _| run_settings(world));
    assert_eq!(settings.fleet.model, "sonnet");
    assert_eq!(settings.fleet.effort, "low");
    assert_eq!(
        settings.fleet.codex,
        Some(AgentModel {
            model: "gpt-5.5-codex".into(),
            effort: "medium".into(),
        })
    );
    assert_eq!(settings.fleet.max_runs, FactorySettings::default().max_runs);
}

#[test]
fn a_projects_model_and_effort_each_stand_alone() {
    let mut rig = Rig::new();
    fleet_on(&mut rig);
    own(&mut rig, "", "max");
    assert_eq!(chosen(&mut rig), pair("opus", "max"));
    own(&mut rig, "sonnet", "");
    assert_eq!(chosen(&mut rig), pair("sonnet", "high"));
}

#[test]
fn a_project_without_its_own_model_runs_on_the_fleets() {
    let mut rig = Rig::new();
    fleet_on(&mut rig);
    rig.shared.project_factory.insert(
        other_project(),
        ProjectFactory {
            model: "sonnet".into(),
            effort: "low".into(),
            ..Default::default()
        },
    );
    assert_eq!(chosen(&mut rig), pair("opus", "high"));
}

#[test]
fn a_host_projects_run_settings_carry_its_own_model_and_effort() {
    let mut rig = Rig::new();
    fleet_on(&mut rig);
    own(&mut rig, "sonnet", "low");
    rig.project.host = Some(HostKind::Vims);
    assert_eq!(chosen(&mut rig), pair("sonnet", "low"));
}

#[test]
fn a_build_of_a_project_with_its_own_model_is_launched_on_that_model() {
    let mut rig = Rig::new();
    own(&mut rig, "sonnet", "low");
    let run = rig.run_in(5, 1, State::Triage);
    rig.hub.issue(5, &[State::Triage.label()]);
    rig.hub
        .edit(5, |issue| issue.assignees = vec![LOGIN.into()]);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    let launched: Vec<String> = rig
        .ledger
        .read(&run)
        .unwrap()
        .iter()
        .filter_map(|event| event.data["step"].as_str())
        .filter(|step| step.starts_with("launch-model"))
        .map(str::to_owned)
        .collect();
    assert_eq!(launched, vec!["launch-model sonnet".to_owned()]);
}

#[test]
fn the_release_manager_of_a_project_with_its_own_effort_starts_at_it() {
    let mut rig = Rig::new();
    fleet_on(&mut rig);
    own(&mut rig, "", "low");
    let asked = Mutex::new(None);
    let effort = rig.with_world(|world, _| {
        let settings = run_settings(world);
        let ticket = world.book.ticket(world.project.id);
        with_release_manager(world, &asked, &settings, ticket, 1, |asker| {
            asker.effort.clone()
        })
    });
    assert_eq!(effort, "low");
}
