use foundry_proto::messages::SCRIPTS_SINCE;
use foundry_proto::script::{ScriptChange, ScriptValues};
use serde_json::json;
use uuid::Uuid;

use super::*;
use crate::scripts::listed::tests::copy;

fn change(change: ScriptChange) -> Edit {
    Edit::ChangeScript {
        name: "ticket".into(),
        change,
    }
}

fn on(projects: &[ProjectId]) -> Edit {
    let settings = json!([
        { "id": "times", "label": "Times", "type": "number", "default": 1, "min": 1, "max": 9 },
    ]);
    change(ScriptChange::TurnOn {
        id: Uuid::from_u128(1),
        at: 50,
        copy: copy("d1", &["pull_request_opened"], &settings),
        projects: Some(projects.to_vec()),
    })
}

fn times(value: i64) -> Edit {
    let values = ScriptValues::from([("times".to_owned(), json!(value))]);
    change(ScriptChange::SetValues {
        project: None,
        values,
    })
}

fn held() -> SharedSettings {
    numbered(&base(), &on(&[]), id(A))
}

fn judged(held: &SharedSettings, edit: &Edit) -> Result<Edit, Refusal> {
    let (_dir, coordinator) = alone();
    let store = lock(&coordinator.store);
    let facts = Facts {
        me: id(A),
        protocols: [(id(A), SCRIPTS_SINCE)].into(),
        now: 0,
        vims: None,
        sender_speaks: None,
    };
    match breaks(&store, held, edit, &facts).unwrap() {
        Verdict::Holds(edit) => Ok(edit),
        Verdict::Breaks(refusal) => Err(refusal),
        Verdict::Ask(_) | Verdict::Removes { .. } => panic!("neither held nor refused"),
    }
}

fn stamp(settings: &SharedSettings) -> Option<&Stamp> {
    settings
        .stamps
        .get(&StampKey::Setting(SettingKey::Script("ticket".into())))
}

#[test]
fn a_copy_from_a_machine_below_scripts_since_keeps_the_held_scripts_and_the_safe_mode() {
    let held = numbered(&held(), &Edit::SetScriptsStopped { stopped: true }, id(A));
    let mut copy = held.for_protocol(SCRIPTS_SINCE - 1);
    assert!(copy.scripts.is_empty() && !copy.scripts_stopped);
    copy.seq = held.seq + 5;
    let out = with_copy(&held, SCRIPTS_SINCE - 1, copy);
    assert_eq!(out.scripts, held.scripts);
    assert!(out.scripts_stopped);
    assert_eq!(out.script_seen, held.script_seen);
    assert!(stamp(&held).is_some());
    assert_eq!(stamp(&out), stamp(&held));
}

#[test]
fn a_copy_at_scripts_since_is_taken_as_sent() {
    let held = held();
    let gone = Edit::RemoveScript {
        name: "ticket".into(),
    };
    let out = with_copy(&held, SCRIPTS_SINCE, numbered(&held, &gone, id(B)));
    assert!(out.scripts.is_empty());
}

#[test]
fn a_script_taken_off_and_turned_on_again_is_listed_on_a_machine_that_saw_the_removal() {
    let gone = numbered(
        &held(),
        &Edit::RemoveScript {
            name: "ticket".into(),
        },
        id(A),
    );
    let again = numbered(&gone, &on(&[]), id(A));
    for out in [merge(&gone, &again), merge(&again, &gone)] {
        assert_eq!(out.scripts, again.scripts);
        assert_eq!(out.scripts.len(), 1);
    }
}

#[test]
fn changes_of_two_scripts_on_two_sides_of_a_split_are_both_held() {
    let start = held();
    let a = numbered(&start, &times(4), id(A));
    let b = numbered(&start, &Edit::SetScriptsStopped { stopped: true }, id(B));
    for out in [merge(&a, &b), merge(&b, &a)] {
        assert_eq!(out.scripts["ticket"].values["times"], json!(4));
        assert!(out.scripts_stopped);
        assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
    }
}

#[test]
fn a_value_that_breaks_the_manifest_is_refused_with_its_setting_and_changes_nothing() {
    let held = held();
    let refusal = judged(&held, &times(10)).unwrap_err();
    assert_eq!(
        refusal.why,
        "cannot take that value for times: it must be a whole number from 1 to 9"
    );
    assert_eq!(numbered(&held, &times(10), id(A)), held);
    assert!(judged(&held, &times(9)).is_ok());
}

#[test]
fn a_project_the_fleet_does_not_have_is_refused() {
    let seven = project(7, "seven");
    let held = SharedSettings {
        projects: vec![seven.clone()],
        ..base()
    };
    assert!(judged(&held, &on(&[seven.id])).is_ok());
    let refusal = judged(&held, &on(&[seven.id, ProjectId::random()])).unwrap_err();
    assert_eq!(refusal.why, "has no project with that id");
    assert_eq!(refusal.field, Some("project"));
}

#[test]
fn a_script_that_is_not_listed_takes_no_change() {
    let refusal = judged(&base(), &change(ScriptChange::TurnOff)).unwrap_err();
    assert_eq!(refusal.why, "holds no script called ticket");
}
