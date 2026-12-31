use std::path::PathBuf;

use foundry_proto::factory::{FactoryBody, FactoryRecord, HubSkill, MachineHeld};

use super::build::{builds_and_opens, gone};
use super::{Harness, Options, WAIT, isolated, lock};
use crate::until;

const BUILDER: &str = "night-build";

fn put_in_the_hub(skill: &str) {
    let folder = PathBuf::from(std::env::var_os("HOME").unwrap())
        .join(".claude/skills")
        .join(skill);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("SKILL.md"),
        format!("---\nname: {skill}\ndescription: builds at night\n---\n"),
    )
    .unwrap();
}

fn reports_the_skill(h: &Harness, machine: usize, skill: &str) {
    let daemon = &h.fleet.daemons[machine];
    let mut store = lock(&daemon.store);
    let held = store.held(daemon.id).unwrap().unwrap();
    let version = store.own_next_factory_version().unwrap();
    let record = FactoryRecord {
        owner: daemon.id,
        version,
        body: FactoryBody::Held(MachineHeld {
            hub: Some(vec![HubSkill {
                name: skill.into(),
                description: "builds at night".into(),
                alias: None,
            }]),
            ..held
        }),
    };
    store.apply_factory(&record, daemon.id).unwrap();
}

async fn built_by(h: &Harness, builder: &str) {
    h.edit_settings(|settings| {
        for factory in settings.project_factory.values_mut() {
            factory.builder = builder.into();
        }
    })
    .await;
}

async fn goes_through_the_gate_on(builder: &str, line: &str) {
    let h = Harness::start(Options::default()).await;
    if !builder.is_empty() {
        put_in_the_hub(builder);
        reports_the_skill(&h, 2, builder);
        built_by(&h, builder).await;
    }
    h.github.pull(101, "fac/12-1", 12);
    h.script(12, &builds_and_opens(101));
    h.ready(12, "Make the widgets faster");

    h.reaches(12, "factory:pr-open").await;

    assert!(!h.github.is_draft(101), "the pull request is marked ready");
    gone(&h, "fac/12-1").await;
    assert!(
        !h.workspaces_named("fac/12-1-g1").is_empty(),
        "the pull request went through the gate"
    );
    let first = &h.sent()[0];
    assert!(first.line.starts_with(line), "{first:?}");
    if !builder.is_empty() {
        assert_eq!(
            h.owner_of("fac/12-1"),
            Some(h.fleet.daemons[2].id),
            "the build is on the one machine that holds the skill"
        );
    }
    h.no_unknown_calls();
}

#[test]
fn a_project_with_a_builder_is_launched_with_it_and_its_pull_request_goes_through_the_gate() {
    isolated(
        module_path!(),
        "a_project_with_a_builder_is_launched_with_it_and_its_pull_request_goes_through_the_gate",
        || goes_through_the_gate_on(BUILDER, "/night-build acme/widgets#12 "),
    );
}

#[test]
fn a_project_without_a_builder_is_launched_with_factory_build() {
    isolated(
        module_path!(),
        "a_project_without_a_builder_is_launched_with_factory_build",
        || goes_through_the_gate_on("", "/factory-build acme/widgets#12 "),
    );
}

async fn waits_for_the_skill() {
    let h = Harness::start(Options::default()).await;
    built_by(&h, BUILDER).await;
    h.ready(12, "Make the widgets faster");

    until(
        WAIT,
        "the issue waits and its reason names the skill",
        || {
            h.waiting_in_fleet(12)
                .is_some_and(|reason| reason.contains("no night-build skill"))
        },
    )
    .await;

    assert!(h.sent().is_empty(), "no session is started");
    assert!(h.workspaces_named("fac/12-1").is_empty());
}

#[test]
fn an_issue_whose_builder_no_machine_holds_waits_and_names_the_skill() {
    isolated(
        module_path!(),
        "an_issue_whose_builder_no_machine_holds_waits_and_names_the_skill",
        waits_for_the_skill,
    );
}
