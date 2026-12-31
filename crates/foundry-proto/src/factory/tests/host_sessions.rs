use super::*;
use crate::messages::HOST_SESSIONS_SINCE;
use crate::state::SessionState;

pub(crate) fn host_session(owner: MachineId) -> HostSession {
    HostSession {
        session: SessionId::random(),
        generation: 3,
        owner,
        workspace: WorkspaceId::random(),
        project: ProjectId::random(),
        task: SessionTask::Factory {
            run: new_run("original-solutions/foundry", 784, 1),
        },
        state: SessionState::Working,
        since: Some(1_796_000_000_123),
        offset: 4096,
        prompts: 6,
        steps: SessionSteps {
            launch: 2,
            capture: 1,
            kill: 0,
            wake: 4,
        },
        sent: Some(5),
        acted: Some(4),
        keyboard: Keyboard::HandingBack { target: 5 },
        open: Some(OpenMessage { n: 5, ended: false }),
        power: Power::Running,
        pane: Some(1_796_000_000),
        stop_pending: true,
        prompt_unconfirmed: true,
        fresh_resume: true,
        failure: Some("tmux: no server running on /tmp/tmux-0/default".into()),
        attempts: BTreeMap::from([("launch:1".into(), 3), ("wake:2".into(), 2)]),
    }
}

pub(crate) fn manual_workspace(owner: MachineId) -> ManualWorkspace {
    ManualWorkspace {
        workspace: WorkspaceId::random(),
        owner,
        vims_id: Some("wsp_01JEXAMPLE".into()),
        name: "foundry-manual-ab12".into(),
        project: ProjectId::random(),
        branch: "tom/relay-check".into(),
        source: "tpl_foundry@sha256:aa".into(),
        vcpu: Some(4),
        power: Power::Asleep,
        created: Some("2026-12-04T05:00:00.000Z".into()),
        setup_failed: true,
        removal_asked: true,
        removed: true,
    }
}

pub(crate) fn bare_session(owner: MachineId) -> HostSession {
    HostSession {
        task: SessionTask::Manual,
        since: None,
        state: SessionState::Starting,
        offset: 0,
        prompts: 0,
        steps: SessionSteps::default(),
        sent: None,
        acted: None,
        keyboard: Keyboard::Factory,
        open: None,
        power: Power::Unknown,
        pane: None,
        stop_pending: false,
        prompt_unconfirmed: false,
        fresh_resume: false,
        failure: None,
        attempts: BTreeMap::new(),
        ..host_session(owner)
    }
}

pub(crate) fn bare_workspace(owner: MachineId) -> ManualWorkspace {
    ManualWorkspace {
        vims_id: None,
        vcpu: None,
        power: Power::Unknown,
        created: None,
        setup_failed: false,
        removal_asked: false,
        removed: false,
        ..manual_workspace(owner)
    }
}

fn record(owner: MachineId, version: u64, body: FactoryBody) -> FactoryRecord {
    FactoryRecord {
        owner,
        version,
        body,
    }
}

#[test]
fn a_host_session_round_trips_with_every_field_and_with_none_of_its_optional_ones() {
    let owner = MachineId::random();
    assert_round_trip(&host_session(owner));
    assert_round_trip(&bare_session(owner));
    assert_round_trip(&record(
        owner,
        1,
        FactoryBody::HostSession(host_session(owner)),
    ));
}

#[test]
fn a_host_session_is_written_with_the_names_the_spec_gives_its_fields() {
    let owner = MachineId::random();
    let session = host_session(owner);
    let json = serde_json::to_value(&session).unwrap();
    assert_eq!(json["session"], session.session.to_string(), "{json}");
    assert_eq!(json["generation"], 3);
    assert_eq!(json["owner"], owner.to_string());
    assert_eq!(json["workspace"], session.workspace.to_string());
    assert_eq!(json["project"], session.project.to_string());
    assert_eq!(
        json["task"],
        serde_json::json!({"kind": "factory", "run": "original-solutions__foundry__784__1"})
    );
    assert_eq!(json["state"], "working");
    assert_eq!(json["since"], 1_796_000_000_123u64);
    assert_eq!(json["offset"], 4096);
    assert_eq!(json["prompts"], 6);
    assert_eq!(
        json["steps"],
        serde_json::json!({"launch": 2, "capture": 1, "kill": 0, "wake": 4})
    );
    assert_eq!(json["sent"], 5);
    assert_eq!(json["acted"], 4);
    assert_eq!(
        json["keyboard"],
        serde_json::json!({"holder": "handing_back", "target": 5})
    );
    assert_eq!(json["open"], serde_json::json!({"n": 5, "ended": false}));
    assert_eq!(json["power"], "running");
    assert_eq!(json["pane"], 1_796_000_000u64);
    assert_eq!(json["stop_pending"], true);
    assert_eq!(json["prompt_unconfirmed"], true);
    assert_eq!(json["fresh_resume"], true);
    assert_eq!(
        json["failure"],
        "tmux: no server running on /tmp/tmux-0/default"
    );
    assert_eq!(
        json["attempts"],
        serde_json::json!({"launch:1": 3, "wake:2": 2})
    );
    let manual = serde_json::to_value(SessionTask::Manual).unwrap();
    assert_eq!(manual, serde_json::json!({"kind": "manual"}));
}

#[test]
fn a_host_session_leaves_out_what_is_empty_and_reads_it_back_as_empty() {
    let owner = MachineId::random();
    let bare = bare_session(owner);
    let json = serde_json::to_value(&bare).unwrap();
    let written = json.as_object().unwrap();
    for key in [
        "since",
        "sent",
        "acted",
        "open",
        "pane",
        "stop_pending",
        "prompt_unconfirmed",
        "fresh_resume",
        "failure",
        "attempts",
    ] {
        assert!(!written.contains_key(key), "{key} in {json}");
    }
    let mut sparse = json.clone();
    for key in ["steps", "keyboard", "power"] {
        sparse.as_object_mut().unwrap().remove(key);
    }
    let read: HostSession = serde_json::from_value(sparse).unwrap();
    assert_eq!(read, bare);
}

#[test]
fn a_keyboard_is_written_by_its_holder_and_defaults_to_the_factory() {
    for (keyboard, json) in [
        (Keyboard::Factory, serde_json::json!({"holder": "factory"})),
        (Keyboard::Person, serde_json::json!({"holder": "person"})),
        (
            Keyboard::HandingBack { target: 9 },
            serde_json::json!({"holder": "handing_back", "target": 9}),
        ),
    ] {
        assert_eq!(serde_json::to_value(keyboard).unwrap(), json);
        assert_eq!(serde_json::from_value::<Keyboard>(json).unwrap(), keyboard);
        assert_round_trip(&keyboard);
    }
    assert_eq!(Keyboard::default(), Keyboard::Factory);
}

#[test]
fn a_manual_workspace_round_trips_and_is_written_with_its_fields() {
    let owner = MachineId::random();
    let workspace = manual_workspace(owner);
    assert_round_trip(&workspace);
    assert_round_trip(&bare_workspace(owner));
    assert_round_trip(&record(
        owner,
        1,
        FactoryBody::ManualWorkspace(workspace.clone()),
    ));
    let json = serde_json::to_value(&workspace).unwrap();
    assert_eq!(json["workspace"], workspace.workspace.to_string(), "{json}");
    assert_eq!(json["owner"], owner.to_string());
    assert_eq!(json["vims_id"], "wsp_01JEXAMPLE");
    assert_eq!(json["name"], "foundry-manual-ab12");
    assert_eq!(json["project"], workspace.project.to_string());
    assert_eq!(json["branch"], "tom/relay-check");
    assert_eq!(json["source"], "tpl_foundry@sha256:aa");
    assert_eq!(json["vcpu"], 4);
    assert_eq!(json["power"], "asleep");
    assert_eq!(json["created"], "2026-12-04T05:00:00.000Z");
    assert_eq!(json["setup_failed"], true);
    assert_eq!(json["removal_asked"], true);
    assert_eq!(json["removed"], true);
}

#[test]
fn a_manual_workspace_leaves_out_what_is_empty_and_reads_it_back_as_empty() {
    let owner = MachineId::random();
    let bare = bare_workspace(owner);
    let json = serde_json::to_value(&bare).unwrap();
    let written = json.as_object().unwrap();
    for key in [
        "vims_id",
        "vcpu",
        "created",
        "setup_failed",
        "removal_asked",
        "removed",
    ] {
        assert!(!written.contains_key(key), "{key} in {json}");
    }
    let mut sparse = json.clone();
    sparse.as_object_mut().unwrap().remove("power");
    let read: ManualWorkspace = serde_json::from_value(sparse).unwrap();
    assert_eq!(read, bare);
}

#[test]
fn both_kinds_are_written_under_their_names_and_need_host_sessions_since() {
    let owner = MachineId::random();
    let session = record(owner, 1, FactoryBody::HostSession(host_session(owner)));
    let workspace = record(
        owner,
        2,
        FactoryBody::ManualWorkspace(manual_workspace(owner)),
    );
    assert_eq!(session.body.kind(), "host_session");
    assert_eq!(workspace.body.kind(), "host_workspace");
    assert_eq!(
        serde_json::to_value(&session).unwrap()["kind"],
        "host_session"
    );
    assert_eq!(
        serde_json::to_value(&workspace).unwrap()["kind"],
        "host_workspace"
    );
    assert_eq!(session.body.since(), HOST_SESSIONS_SINCE);
    assert_eq!(workspace.body.since(), HOST_SESSIONS_SINCE);
}

#[test]
fn a_host_session_is_keyed_by_its_session_its_generation_and_its_owner() {
    let owner = MachineId::random();
    let other = MachineId::random();
    let session = host_session(owner);
    let mine = record(owner, 1, FactoryBody::HostSession(session.clone()));
    let again = record(
        owner,
        9,
        FactoryBody::HostSession(HostSession {
            state: SessionState::Idle,
            offset: 8192,
            ..session.clone()
        }),
    );
    let next_generation = record(
        owner,
        1,
        FactoryBody::HostSession(HostSession {
            generation: 4,
            ..session.clone()
        }),
    );
    let same_generation_elsewhere = record(
        other,
        1,
        FactoryBody::HostSession(HostSession {
            owner: other,
            ..session.clone()
        }),
    );
    let next_session = record(
        owner,
        1,
        FactoryBody::HostSession(HostSession {
            session: SessionId::random(),
            ..session.clone()
        }),
    );
    assert_eq!(mine.key(), again.key());
    assert_ne!(mine.key(), next_generation.key());
    assert_ne!(mine.key(), same_generation_elsewhere.key());
    assert_ne!(mine.key(), next_session.key());
    assert_eq!(mine.key().kind, "host_session");
    assert_eq!(
        mine.key().id,
        format!("{}/{}/{owner}", session.session, session.generation)
    );
}

#[test]
fn a_host_session_written_by_one_machine_naming_another_is_keyed_by_its_writer() {
    let (writer, named) = (MachineId::random(), MachineId::random());
    let session = host_session(named);
    let written = record(writer, 1, FactoryBody::HostSession(session.clone()));
    let owned = record(named, 1, FactoryBody::HostSession(session.clone()));
    assert_ne!(written.key(), owned.key());
    assert_eq!(
        written.key().id,
        format!("{}/{}/{writer}", session.session, session.generation)
    );
}

#[test]
fn a_manual_workspace_is_keyed_by_its_workspace_and_its_owner() {
    let owner = MachineId::random();
    let other = MachineId::random();
    let workspace = manual_workspace(owner);
    let mine = record(owner, 1, FactoryBody::ManualWorkspace(workspace.clone()));
    let again = record(
        owner,
        5,
        FactoryBody::ManualWorkspace(ManualWorkspace {
            removal_asked: false,
            power: Power::Running,
            ..workspace.clone()
        }),
    );
    let theirs = record(
        other,
        1,
        FactoryBody::ManualWorkspace(ManualWorkspace {
            owner: other,
            ..workspace.clone()
        }),
    );
    let next = record(
        owner,
        1,
        FactoryBody::ManualWorkspace(ManualWorkspace {
            workspace: WorkspaceId::random(),
            ..workspace.clone()
        }),
    );
    assert_eq!(mine.key(), again.key());
    assert_ne!(mine.key(), theirs.key());
    assert_ne!(mine.key(), next.key());
    assert_eq!(mine.key().kind, "host_workspace");
    assert_eq!(mine.key().id, format!("{}/{owner}", workspace.workspace));
}

#[test]
fn a_manual_workspace_written_by_one_machine_naming_another_is_keyed_by_its_writer() {
    let (writer, named) = (MachineId::random(), MachineId::random());
    let workspace = manual_workspace(named);
    let written = record(writer, 1, FactoryBody::ManualWorkspace(workspace.clone()));
    let owned = record(named, 1, FactoryBody::ManualWorkspace(workspace.clone()));
    assert_ne!(written.key(), owned.key());
    assert_eq!(
        written.key().id,
        format!("{}/{writer}", workspace.workspace)
    );
}

#[test]
fn a_step_count_left_out_reads_as_zero() {
    let steps: SessionSteps = serde_json::from_value(serde_json::json!({"launch": 1})).unwrap();
    assert_eq!(
        steps,
        SessionSteps {
            launch: 1,
            ..SessionSteps::default()
        }
    );
}
