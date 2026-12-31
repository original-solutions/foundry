use foundry_proto::factory::HubSkill;
use foundry_proto::messages::BUILDER_SINCE;

use super::overflow::{VIMS, both_on, held, no_machine, targets};
use super::*;
use crate::factory::runs::progress::read_progress;

const SKILL: &str = "acme-build";

fn holding(skill: &str) -> MachineHeld {
    MachineHeld {
        hub: Some(vec![HubSkill {
            name: skill.into(),
            description: String::new(),
            alias: None,
        }]),
        ..builder_held()
    }
}

fn hubs(rig: &mut Rig, coordinator: &str, builder: &str) {
    rig.view = StoreView::builder()
        .online(me())
        .online(builder_machine())
        .speaks(builder_machine(), BUILDER_SINCE)
        .sample(sample(builder_machine(), 0))
        .held(me(), holding(coordinator))
        .held(builder_machine(), holding(builder))
        .build();
}

fn built_by(rig: &mut Rig, skill: &str) {
    rig.project_settings(|project| project.builder = skill.into());
}

fn why(rig: &mut Rig) -> String {
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert!(rig.claimed_issues().is_empty(), "{report:?}");
    waiting_reason(&report, 5).unwrap().to_string()
}

fn steps(rig: &Rig, run: &RunId) -> Vec<String> {
    rig.ledger
        .read(run)
        .unwrap()
        .iter()
        .filter_map(|event| event.data["step"].as_str())
        .filter(|step| step.starts_with("builder"))
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_projects_run_settings_carry_its_builder_on_the_fleet_and_on_a_host() {
    let mut rig = Rig::new();
    built_by(&mut rig, SKILL);
    for host in [None, Some(HostKind::Vims)] {
        rig.project.host = host;
        let settings = rig.with_world(|world, _| run_settings(world));
        assert_eq!(settings.project.builder, SKILL);
    }
}

#[test]
fn a_claim_records_the_builder_and_a_later_change_does_not_reach_the_run() {
    let mut rig = Rig::new();
    hubs(&mut rig, "factory-build", SKILL);
    built_by(&mut rig, SKILL);
    rig.hub.ready(5);
    rig.pass();
    let run = RunId::new(REPO, 5, 1).unwrap();
    assert_eq!(steps(&rig, &run), ["builder acme-build"]);
    built_by(&mut rig, "other-build");
    rig.pass();
    assert_eq!(steps(&rig, &run), ["builder acme-build"]);
    assert_eq!(
        read_progress(&rig.ledger.read(&run).unwrap()).builder,
        SKILL
    );
}

#[test]
fn a_claim_of_a_project_with_no_builder_records_none() {
    let mut rig = Rig::new();
    rig.hub.ready(5);
    rig.pass();
    assert_eq!(rig.claimed_issues(), [5]);
    assert!(steps(&rig, &RunId::new(REPO, 5, 1).unwrap()).is_empty());
}

#[test]
fn an_issue_waits_naming_the_skill_no_machine_holds() {
    let mut rig = Rig::new();
    hubs(&mut rig, "factory-build", "factory-build");
    built_by(&mut rig, SKILL);
    rig.hub.ready(5);
    let why = why(&mut rig);
    assert!(why.contains("no acme-build skill"), "{why}");
}

#[test]
fn a_claim_overflows_to_vims_only_from_a_machine_that_holds_the_skill() {
    let mut rig = both_on();
    hubs(&mut rig, "factory-build", SKILL);
    no_machine(&mut rig);
    built_by(&mut rig, SKILL);
    rig.hub.ready(5);
    let said = why(&mut rig);
    assert!(said.contains("no acme-build skill"), "{said}");
    assert!(targets(&rig).is_empty());
    hubs(&mut rig, SKILL, SKILL);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(targets(&rig), [VIMS]);
}

fn a_stronger_project_waits_with_the_skill(rig: &mut Rig) {
    let login = rig.shared.project_factory[&project_id()].logins.clone();
    rig.shared.project_factory.insert(
        other_project(),
        ProjectFactory {
            on: true,
            logins: login,
            priority: Priority::High,
            builder: SKILL.into(),
            ..Default::default()
        },
    );
    rig.book.seed(other_project(), held(0));
    let rival = rig.book.ticket(other_project());
    rig.book.wait(rival, 7, LOGIN, "Y");
}

#[test]
fn a_machine_without_the_skill_a_stronger_project_waits_for_builds_a_weaker_one() {
    let mut rig = Rig::new();
    a_stronger_project_waits_with_the_skill(&mut rig);
    hubs(&mut rig, SKILL, "factory-build");
    rig.hub.ready(5);
    let report = rig.pass();
    assert_eq!(report.failed, None, "{report:?}");
    assert_eq!(rig.claimed_issues(), [5], "{report:?}");
}

#[test]
fn a_machine_with_the_skill_a_stronger_project_waits_for_is_kept_for_it() {
    let mut rig = Rig::new();
    a_stronger_project_waits_with_the_skill(&mut rig);
    hubs(&mut rig, SKILL, SKILL);
    rig.hub.ready(5);
    let why = why(&mut rig);
    assert_eq!(why, "waiting behind Y");
}
