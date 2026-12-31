use super::*;
use serde_json::{Value, json};

const FIRST: Uuid = Uuid::from_u128(1);
const SECOND: Uuid = Uuid::from_u128(2);

pub(crate) fn copy(digest: &str, events: &[&str], settings: &Value) -> ScriptCopy {
    serde_json::from_value(json!({
        "digest": digest,
        "manifest": {
            "kind": "script", "contract": 1, "name": "ticket", "version": digest,
            "run": ["./run.sh"], "events": events, "settings": settings,
        }
    }))
    .unwrap()
}

pub(crate) fn script() -> FleetScript {
    apply(None, &on(50, &[ProjectId::random()]))
}

fn settings() -> Value {
    json!([
        { "id": "loud", "label": "Loud", "type": "switch", "default": false, "per_project": true },
        { "id": "times", "label": "Times", "type": "number", "default": 1, "min": 1, "max": 9 },
    ])
}

fn on(at: u64, projects: &[ProjectId]) -> ScriptChange {
    ScriptChange::TurnOn {
        id: FIRST,
        at,
        copy: copy("d1", &["pull_request_opened"], &settings()),
        projects: Some(projects.to_vec()),
    }
}

fn apply(held: Option<&FleetScript>, change: &ScriptChange) -> FleetScript {
    changed("ticket", held, change).unwrap()
}

fn why(held: Option<&FleetScript>, change: &ScriptChange) -> String {
    changed("ticket", held, change).unwrap_err().0
}

fn since(script: &FleetScript, project: ProjectId, event: &str) -> Option<u64> {
    script.projects[&project].since.get(event).copied()
}

#[test]
fn turning_on_lists_the_copy_and_counts_each_event_from_the_change() {
    let project = ProjectId::random();
    let script = apply(None, &on(50, &[project]));
    assert!(script.on);
    assert_eq!((script.digest.as_str(), script.added), ("d1", 50));
    assert_eq!(script.projects[&project].id, FIRST);
    assert_eq!(since(&script, project, "pull_request_opened"), Some(50));
}

#[test]
fn off_and_on_again_starts_every_project_afresh_and_keeps_the_version_and_values() {
    let project = ProjectId::random();
    let mut script = apply(None, &on(50, &[project]));
    script.values = [("times".to_owned(), json!(4))].into();
    let off = apply(Some(&script), &ScriptChange::TurnOff);
    assert!(!off.on);
    assert_eq!(off.projects, script.projects);
    let again = apply(
        Some(&off),
        &ScriptChange::TurnOn {
            id: SECOND,
            at: 90,
            copy: copy("d2", &["run_started"], &json!([])),
            projects: None,
        },
    );
    assert_eq!((again.digest.as_str(), again.added), ("d1", 50));
    assert_eq!(again.values, script.values);
    assert_eq!(again.projects[&project].id, SECOND);
    assert_eq!(since(&again, project, "pull_request_opened"), Some(90));
}

#[test]
fn a_project_added_or_chosen_later_starts_there_and_leaves_the_others_as_they_were() {
    let (one, two, three) = (
        ProjectId::random(),
        ProjectId::random(),
        ProjectId::random(),
    );
    let script = apply(None, &on(50, &[one]));
    let script = apply(
        Some(&script),
        &ScriptChange::AddProject {
            project: two,
            id: SECOND,
            at: 70,
        },
    );
    assert_eq!(since(&script, one, "pull_request_opened"), Some(50));
    assert_eq!(since(&script, two, "pull_request_opened"), Some(70));
    let same = apply(
        Some(&script),
        &ScriptChange::AddProject {
            project: two,
            id: FIRST,
            at: 99,
        },
    );
    assert_eq!(same, script);
    let chosen = apply(
        Some(&script),
        &ScriptChange::TurnOn {
            id: Uuid::from_u128(3),
            at: 80,
            copy: copy("d1", &[], &json!([])),
            projects: Some(vec![two, three]),
        },
    );
    assert_eq!(chosen.projects.len(), 2);
    assert_eq!(since(&chosen, two, "pull_request_opened"), Some(70));
    assert_eq!(since(&chosen, three, "pull_request_opened"), Some(80));
    let less = apply(Some(&chosen), &ScriptChange::RemoveProject { project: two });
    assert_eq!(less.projects.keys().collect::<Vec<_>>(), [&three]);
}

#[test]
fn a_new_version_keeps_the_time_of_an_event_the_old_one_asked_for() {
    let project = ProjectId::random();
    let script = apply(None, &on(50, &[project]));
    let newer = apply(
        Some(&script),
        &ScriptChange::UseVersion {
            id: SECOND,
            at: 90,
            copy: copy("d2", &["pull_request_opened", "merged"], &settings()),
        },
    );
    assert_eq!((newer.digest.as_str(), newer.added), ("d2", 50));
    assert!(newer.on);
    assert_eq!(newer.projects[&project].id, SECOND);
    assert_eq!(since(&newer, project, "pull_request_opened"), Some(50));
    assert_eq!(since(&newer, project, "merged"), Some(90));
}

#[test]
fn a_new_version_keeps_each_value_that_passes_and_says_which_fell_back() {
    let project = ProjectId::random();
    let mut script = apply(None, &on(50, &[project]));
    script.values = [
        ("loud".to_owned(), json!(true)),
        ("times".to_owned(), json!(8)),
    ]
    .into();
    script.project_values = [(project, [("loud".to_owned(), json!(false))].into())].into();
    let next = copy(
        "d2",
        &["pull_request_opened"],
        &json!([
            { "id": "loud", "label": "Loud", "type": "switch", "default": false },
            { "id": "times", "label": "Times", "type": "number", "default": 1, "min": 1, "max": 5 },
        ]),
    );
    let (values, own, fell_back) = carried(&script, &next.manifest);
    assert_eq!(values, [("loud".to_owned(), json!(true))].into());
    assert!(own.is_empty());
    assert_eq!(
        fell_back,
        [
            (None, "times".to_owned()),
            (Some(project), "loud".to_owned())
        ]
    );
    let newer = apply(
        Some(&script),
        &ScriptChange::UseVersion {
            id: SECOND,
            at: 90,
            copy: next,
        },
    );
    assert_eq!(newer.values, values);
    assert!(newer.project_values.is_empty());
}

#[test]
fn a_value_that_breaks_the_manifest_is_refused_and_the_setting_is_named() {
    let project = ProjectId::random();
    let script = apply(None, &on(50, &[project]));
    let set = |project, id: &str, value: Value| ScriptChange::SetValues {
        project,
        values: [(id.to_owned(), value)].into(),
    };
    assert_eq!(
        why(Some(&script), &set(None, "times", json!(10))),
        "cannot take that value for times: it must be a whole number from 1 to 9"
    );
    assert_eq!(
        why(Some(&script), &set(None, "louder", json!(true))),
        "has no setting louder in the script ticket"
    );
    assert_eq!(
        why(Some(&script), &set(Some(project), "times", json!(3))),
        "cannot take times for one project: it has one value for every project"
    );
    let saved = apply(Some(&script), &set(Some(project), "loud", json!(true)));
    assert_eq!(
        values_for(&saved, &project),
        [
            ("loud".to_owned(), json!(true)),
            ("times".to_owned(), json!(1))
        ]
        .into()
    );
    assert_eq!(
        values_for(&saved, &ProjectId::random())["loud"],
        json!(false)
    );
}

#[test]
fn only_turning_on_lists_a_script_and_only_under_its_own_name() {
    let project = ProjectId::random();
    for change in [
        ScriptChange::TurnOff,
        ScriptChange::RemoveProject { project },
        ScriptChange::SetValues {
            project: None,
            values: ScriptValues::new(),
        },
    ] {
        assert_eq!(why(None, &change), "holds no script called ticket");
    }
    assert_eq!(
        changed("other", None, &on(1, &[project])).unwrap_err().0,
        "was given the manifest of ticket for the script other"
    );
}
