use foundry_proto::factory::ProjectFactory;

use super::director_login_older::portal;
use super::*;

const STORED: &str =
    include_str!("../../../../foundry-proto/src/settings/tests/a_copy_with_a_tracker.json");

fn stored() -> SharedSettings {
    serde_json::from_str(STORED).unwrap()
}

fn of(settings: &SharedSettings) -> &ProjectFactory {
    &settings.project_factory[&portal().id]
}

fn assert_kept(settings: &SharedSettings) {
    let factory = of(settings);
    assert!(factory.on);
    assert_eq!(factory.builder, "moonlight");
    assert_eq!(factory.model, "opus");
    assert_eq!(factory.effort, "high");
    assert_eq!(factory.director, "boss");
    let written = serde_json::to_string(settings).unwrap();
    assert!(!written.contains("tracker"), "{written}");
}

fn paused(settings: &SharedSettings) -> Edit {
    Edit::SetProjectFactory {
        project: portal().id,
        factory: ProjectFactory {
            paused: true,
            ..of(settings).clone()
        },
        fields: Vec::new(),
        keeps: KeptFactory::default(),
    }
}

#[test]
fn saving_another_setting_keeps_the_projects_settings() {
    let held = stored();
    let saved = numbered(&held, &paused(&held), id(A));
    assert!(of(&saved).paused);
    assert_kept(&saved);
}

#[test]
fn merging_it_with_an_older_machines_copy_keeps_the_projects_settings() {
    let held = stored();
    let older = held.for_protocol(foundry_proto::messages::BUILDER_SINCE - 1);
    assert_kept(&merge(&held, &older));
    assert_kept(&merge(&older, &held));

    let saved = numbered(&held, &paused(&held), id(A));
    let merged = merge(&older, &saved);
    assert!(of(&merged).paused);
    assert_kept(&merged);
}

#[tokio::test]
async fn a_machine_that_stored_it_saves_another_setting_of_the_project() {
    let (_dir, coordinator) = alone();
    let held = SharedSettings {
        machines: Vec::new(),
        priority: Vec::new(),
        projects: vec![portal()],
        ..stored()
    };
    lock(&coordinator.store)
        .apply_settings(held.clone())
        .unwrap();
    coordinator
        .edit_from(None, Instant::now(), EditId::random(), paused(&held))
        .await
        .unwrap();
    let now = coordinator.held().await.unwrap();
    assert!(of(&now).paused);
    assert_kept(&now);
}
