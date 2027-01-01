use super::*;
use crate::ids::ProjectId;

const STORED: &str = include_str!("a_copy_with_a_tracker.json");

#[test]
fn it_parses_and_keeps_the_projects_other_settings() {
    let copy: SharedSettings = serde_json::from_str(STORED).unwrap();
    let project = ProjectId(uuid::Uuid::from_u128(7));
    let factory = &copy.project_factory[&project];
    assert!(factory.on);
    assert_eq!(factory.builder, "moonlight");
    assert_eq!(factory.model, "opus");
    assert_eq!(factory.effort, "high");
    assert_eq!(factory.director, "boss");

    let mut expected: serde_json::Value = serde_json::from_str(STORED).unwrap();
    expected.as_object_mut().unwrap().remove("tracker_stamps");
    expected["project_factory"][project.to_string()]
        .as_object_mut()
        .unwrap()
        .remove("tracker");
    assert_eq!(serde_json::to_value(&copy).unwrap(), expected);
}
