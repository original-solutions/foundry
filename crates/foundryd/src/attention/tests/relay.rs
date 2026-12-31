use foundry_proto::factory::{
    HostSession, Keyboard, ManualWorkspace, Power, SessionSteps, SessionTask,
};

use super::*;

fn relay_session(owner: MachineId, state: SessionState, power: Power) -> HostSession {
    HostSession {
        session: SessionId::random(),
        generation: 1,
        owner,
        workspace: WorkspaceId::random(),
        project: ProjectId::random(),
        task: SessionTask::Manual,
        state,
        since: None,
        offset: 0,
        prompts: 1,
        steps: SessionSteps::default(),
        sent: None,
        acted: None,
        keyboard: Keyboard::Person,
        open: None,
        power,
        pane: None,
        stop_pending: false,
        prompt_unconfirmed: false,
        fresh_resume: false,
        failure: None,
        attempts: Default::default(),
    }
}

fn manual(owner: MachineId, workspace: WorkspaceId) -> ManualWorkspace {
    ManualWorkspace {
        workspace,
        owner,
        vims_id: Some("wsp_01JRELAY".into()),
        name: "foundry-manual-ab12".into(),
        project: ProjectId::random(),
        branch: "tom/relay".into(),
        source: "tpl_foundry@sha256:aa".into(),
        vcpu: Some(4),
        power: Power::Asleep,
        created: None,
        setup_failed: false,
        removal_asked: false,
        removed: false,
    }
}

fn fleet_of(world: &World) -> Fleet {
    Fleet {
        me: world.me,
        accounts: Vec::new(),
        records: world.records.clone(),
        settings: world.settings.clone(),
        online: world.online.clone(),
    }
}

#[test]
fn a_session_waiting_for_you_whose_workspace_is_asleep_raises_its_item_on_every_machine() {
    let world = World::new();
    let peer = world.peer;
    let waiting = relay_session(peer, SessionState::WaitingForYou, Power::Asleep);
    let workspace = manual(peer, waiting.workspace);
    let items = relay_items(
        &fleet_of(&world),
        std::slice::from_ref(&waiting),
        std::slice::from_ref(&workspace),
    );
    assert_eq!(items.len(), 1, "{items:?}");
    let item = &items[0];
    assert_eq!(item.kind, Kind::SessionWaiting);
    assert_eq!(item.id, format!("session_waiting:{}", waiting.session));
    assert_eq!(item.machine, peer);
    assert_eq!(item.machine_name, "trilogy-mac");
    assert!(item.what.contains("foundry-manual-ab12"), "{}", item.what);
    assert!(item.what.contains("waiting for you"), "{}", item.what);

    let mut on_the_owner = World::new();
    on_the_owner.me = peer;
    on_the_owner.online = [peer].into();
    let items = relay_items(
        &fleet_of(&on_the_owner),
        std::slice::from_ref(&waiting),
        std::slice::from_ref(&workspace),
    );
    assert_eq!(
        items.iter().map(|i| i.kind).collect::<Vec<_>>(),
        [Kind::SessionWaiting]
    );
}

#[test]
fn an_item_is_raised_when_its_session_entered_the_state_it_needs_you_for() {
    let world = World::new();
    for state in [
        SessionState::WaitingForYou,
        SessionState::Stuck,
        SessionState::Failed,
    ] {
        for since in [Some(9), None] {
            let session = HostSession {
                since,
                ..relay_session(world.peer, state, Power::Asleep)
            };
            let items = relay_items(&fleet_of(&world), &[session], &[]);
            let raised: Vec<_> = items.iter().map(|i| i.raised_at).collect();
            assert_eq!(raised, [since.map(EpochMs)], "{state:?}");
        }
    }
}

#[tokio::test]
async fn a_dismissed_wait_on_vims_stays_gone_and_the_session_s_next_wait_shows() {
    let served = Served::new(|_, _| {}).await;
    let asks = relay_session(served.me, SessionState::WaitingForYou, Power::Asleep);
    let id = format!("session_waiting:{}", asks.session);
    let waits = |version, since| {
        let body = FactoryBody::HostSession(HostSession {
            since: Some(since),
            ..asks.clone()
        });
        let owner = served.me;
        let record = FactoryRecord {
            owner,
            version,
            body,
        };
        lock(&served.store).apply_factory(&record, owner).unwrap();
    };
    let shown = async || {
        let (_, body) = served.call("GET", "/api/attention").await;
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        let cards = json["items"].as_array().unwrap().iter();
        cards
            .filter(|item| item["id"] == id)
            .map(|item| item["card"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    waits(1, 5);
    assert_eq!(shown().await, [format!("{id}@5")]);
    let path = format!("/api/attention/{id}@5/dismiss");
    let (status, body) = served.call("POST", &path).await;
    assert_eq!(status, 204, "{body}");
    waits(2, 5);
    assert!(shown().await.is_empty());
    waits(3, 6);
    assert_eq!(shown().await, [format!("{id}@6")]);
}

#[test]
fn a_stuck_or_failed_session_raises_its_item_whatever_its_power_and_a_working_one_none() {
    let world = World::new();
    for power in [Power::Running, Power::Asleep, Power::Paused, Power::Unknown] {
        let raised = |state| {
            relay_items(
                &fleet_of(&world),
                &[relay_session(world.peer, state, power)],
                &[],
            )
            .into_iter()
            .map(|i| i.kind)
            .collect::<Vec<_>>()
        };
        assert_eq!(
            raised(SessionState::Stuck),
            [Kind::SessionStuck],
            "{power:?}"
        );
        assert_eq!(
            raised(SessionState::Failed),
            [Kind::SessionFailed],
            "{power:?}"
        );
        for state in [
            SessionState::Starting,
            SessionState::Working,
            SessionState::Idle,
            SessionState::Finished,
        ] {
            assert_eq!(raised(state), [], "{state:?} {power:?}");
        }
    }
}

#[test]
fn setup_failed_is_raised_from_a_marked_record_and_cleared_once_its_removal_is_asked() {
    let world = World::new();
    let id = WorkspaceId::random();
    let mut workspace = manual(world.peer, id);
    assert_eq!(
        relay_items(&fleet_of(&world), &[], std::slice::from_ref(&workspace)),
        []
    );
    workspace.setup_failed = true;
    let items = relay_items(&fleet_of(&world), &[], std::slice::from_ref(&workspace));
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].kind, Kind::SetupFailed);
    assert_eq!(items[0].id, format!("setup_failed:{id}"));
    assert_eq!(items[0].machine, world.peer);
    assert!(
        items[0].what.contains("foundry-manual-ab12"),
        "{}",
        items[0].what
    );
    for gone in [
        ManualWorkspace {
            removal_asked: true,
            ..workspace.clone()
        },
        ManualWorkspace {
            removed: true,
            ..workspace.clone()
        },
    ] {
        assert_eq!(relay_items(&fleet_of(&world), &[], &[gone]), []);
    }
}

#[test]
fn a_session_in_a_workspace_being_removed_raises_nothing() {
    let world = World::new();
    let waiting = relay_session(world.peer, SessionState::WaitingForYou, Power::Running);
    let workspace = ManualWorkspace {
        removal_asked: true,
        ..manual(world.peer, waiting.workspace)
    };
    assert_eq!(relay_items(&fleet_of(&world), &[waiting], &[workspace]), []);
}

#[test]
fn an_offline_owners_sessions_and_workspaces_raise_nothing_but_its_machine_offline_item() {
    let mut world = World::new();
    world.online.remove(&world.peer);
    let waiting = relay_session(world.peer, SessionState::WaitingForYou, Power::Asleep);
    let workspace = ManualWorkspace {
        setup_failed: true,
        ..manual(world.peer, waiting.workspace)
    };
    assert_eq!(relay_items(&fleet_of(&world), &[waiting], &[workspace]), []);
    let offline: Vec<_> = world
        .items()
        .into_iter()
        .map(|i| (i.kind, i.machine))
        .collect();
    assert_eq!(offline, [(Kind::MachineOffline, world.peer)]);
}

#[test]
fn a_factory_relay_session_leaves_its_items_to_its_run_only_while_the_factory_is_on() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let session = HostSession {
        project,
        task: SessionTask::Factory { run: run(31) },
        keyboard: Keyboard::Factory,
        ..relay_session(world.peer, SessionState::Stuck, Power::Running)
    };
    assert_eq!(
        relay_items(&fleet_of(&world), std::slice::from_ref(&session), &[]),
        []
    );
    world.turn(project, false);
    assert_eq!(
        relay_items(&fleet_of(&world), &[session], &[])
            .into_iter()
            .map(|i| i.kind)
            .collect::<Vec<_>>(),
        [Kind::SessionStuck]
    );
}

mod keyboard {
    use super::*;

    fn held(world: &World, keyboard: Keyboard, state: SessionState) -> HostSession {
        HostSession {
            task: SessionTask::Factory { run: run(31) },
            keyboard,
            ..relay_session(world.peer, state, Power::Running)
        }
    }

    fn kinds(world: &World, session: HostSession) -> Vec<Kind> {
        relay_items(&fleet_of(world), &[session], &[])
            .into_iter()
            .map(|i| i.kind)
            .collect()
    }

    #[test]
    fn a_factory_session_the_person_holds_raises_you_hold_the_keyboard_of_its_issue() {
        let world = World::new();
        let session = held(&world, Keyboard::Person, SessionState::Idle);
        let items = relay_items(&fleet_of(&world), std::slice::from_ref(&session), &[]);
        assert_eq!(items.len(), 1, "{items:?}");
        let item = &items[0];
        assert_eq!(item.kind, Kind::KeyboardHeld);
        assert_eq!(item.id, format!("keyboard_held:{}", session.session));
        assert_eq!(item.machine, world.peer);
        assert_eq!(item.what, "You hold the keyboard of #31");
        assert!(item.todo.contains("Hand it back"), "{item:?}");
        assert_eq!(Kind::KeyboardHeld.to_string(), "keyboard_held");
    }

    #[test]
    fn a_hand_back_that_has_not_finished_still_raises_it() {
        let world = World::new();
        let session = held(
            &world,
            Keyboard::HandingBack { target: 3 },
            SessionState::Working,
        );
        let items = relay_items(&fleet_of(&world), std::slice::from_ref(&session), &[]);
        assert_eq!(kinds(&world, session), [Kind::KeyboardHeld]);
        assert!(!items[0].todo.contains("Hand it back"), "{items:?}");
        assert!(items[0].todo.contains("idle"), "{items:?}");
    }

    #[test]
    fn a_session_the_factory_holds_raises_none() {
        let world = World::new();
        let session = held(&world, Keyboard::Factory, SessionState::Idle);
        assert_eq!(kinds(&world, session), []);
    }

    #[test]
    fn a_manual_session_raises_none_though_its_keyboard_is_the_persons() {
        let world = World::new();
        let session = relay_session(world.peer, SessionState::Idle, Power::Running);
        assert_eq!(session.keyboard, Keyboard::Person);
        assert_eq!(kinds(&world, session), []);
    }

    #[test]
    fn a_session_that_has_ended_raises_none_whoever_holds_its_keyboard() {
        let world = World::new();
        for state in [SessionState::Finished, SessionState::Failed] {
            for keyboard in [Keyboard::Person, Keyboard::HandingBack { target: 3 }] {
                let session = held(&world, keyboard, state);
                assert!(
                    !kinds(&world, session).contains(&Kind::KeyboardHeld),
                    "{state:?} {keyboard:?}"
                );
            }
        }
    }

    #[test]
    fn an_offline_owner_raises_none() {
        let mut world = World::new();
        world.online.remove(&world.peer);
        let session = held(&world, Keyboard::Person, SessionState::Idle);
        assert_eq!(relay_items(&fleet_of(&world), &[session], &[]), []);
    }

    #[test]
    fn it_is_raised_while_the_projects_factory_is_on_and_its_other_items_stay_left_to_the_run() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let session = HostSession {
            project,
            ..held(&world, Keyboard::Person, SessionState::Stuck)
        };
        assert_eq!(kinds(&world, session.clone()), [Kind::KeyboardHeld]);
        world.turn(project, false);
        assert_eq!(
            kinds(&world, session),
            [Kind::KeyboardHeld, Kind::SessionStuck]
        );
    }
}

fn vims_host(on: bool) -> foundry_proto::factory::ProjectHost {
    foundry_proto::factory::ProjectHost {
        on,
        paused: false,
        login: "octocat".into(),
        options: foundry_proto::factory::HostOptions::Vims(
            foundry_proto::factory::VimsOptions::default(),
        ),
    }
}

#[test]
fn a_factory_relay_session_of_a_project_built_on_vims_raises_no_item_as_its_run_covers_it() {
    let mut world = World::new();
    let project = world.factory_project(false);
    world.settings.project_host.insert(project, vims_host(true));
    let session = HostSession {
        project,
        task: SessionTask::Factory { run: run(32) },
        keyboard: Keyboard::Factory,
        ..relay_session(world.peer, SessionState::WaitingForYou, Power::Asleep)
    };
    assert_eq!(
        relay_items(&fleet_of(&world), &[session], &[])
            .into_iter()
            .map(|i| i.kind)
            .collect::<Vec<_>>(),
        []
    );
}

#[test]
fn a_failed_factory_relay_session_is_not_offered_a_resume_or_an_archive() {
    let world = World::new();
    let factory = HostSession {
        task: SessionTask::Factory { run: run(34) },
        keyboard: Keyboard::Factory,
        ..relay_session(world.peer, SessionState::Failed, Power::Running)
    };
    let items = relay_items(&fleet_of(&world), &[factory], &[]);
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].kind, Kind::SessionFailed);
    for offer in ["resume", "archive", "launches it again"] {
        assert!(!items[0].todo.contains(offer), "{}", items[0].todo);
    }
    assert_eq!(
        items[0].todo,
        "Read its card for why, then check whether its run launched it again"
    );
    let manual = relay_session(world.peer, SessionState::Failed, Power::Running);
    let items = relay_items(&fleet_of(&world), &[manual], &[]);
    assert!(items[0].todo.contains("resume"), "{}", items[0].todo);
}

#[test]
fn another_projects_factory_being_on_leaves_a_factory_relay_session_its_items() {
    let mut world = World::new();
    let project = world.factory_project(false);
    world.factory_project(true);
    let other = world.factory_project(false);
    world.settings.project_host.insert(other, vims_host(true));
    let session = HostSession {
        project,
        task: SessionTask::Factory { run: run(33) },
        keyboard: Keyboard::Factory,
        ..relay_session(world.peer, SessionState::Stuck, Power::Running)
    };
    assert_eq!(
        relay_items(&fleet_of(&world), &[session], &[])
            .into_iter()
            .map(|i| i.kind)
            .collect::<Vec<_>>(),
        [Kind::SessionStuck]
    );
}

#[test]
fn a_manual_relay_session_in_a_project_whose_factory_is_on_raises_its_items() {
    let mut world = World::new();
    let project = world.factory_project(true);
    let session = HostSession {
        project,
        ..relay_session(world.peer, SessionState::Stuck, Power::Running)
    };
    assert_eq!(
        relay_items(&fleet_of(&world), &[session], &[])
            .into_iter()
            .map(|i| i.kind)
            .collect::<Vec<_>>(),
        [Kind::SessionStuck]
    );
}

#[test]
fn a_relay_session_says_what_a_p1_session_in_the_same_state_says() {
    let mut world = World::new();
    for state in [SessionState::Stuck, SessionState::WaitingForYou] {
        world.session(world.peer, state);
        let p1 = world.of(if state == SessionState::Stuck {
            Kind::SessionStuck
        } else {
            Kind::SessionWaiting
        });
        let relay = relay_items(
            &fleet_of(&world),
            &[relay_session(world.peer, state, Power::Running)],
            &[],
        );
        assert_eq!(relay.len(), 1, "{state:?}");
        assert_eq!(relay[0].todo, p1[0].todo, "{state:?}");
        let tail = |what: &str| {
            what.split_once(" on ")
                .unwrap()
                .1
                .split_once(' ')
                .unwrap()
                .1
                .to_owned()
        };
        assert_eq!(tail(&relay[0].what), tail(&p1[0].what), "{state:?}");
    }
}

#[tokio::test]
async fn a_relay_row_this_build_cannot_read_leaves_out_only_the_relay_items() {
    let served = Served::new(|_, _| {}).await;
    let mut world = World::new();
    world.session(served.me, SessionState::WaitingForYou);
    served.hold(&world);
    let relay = relay_session(served.me, SessionState::Stuck, Power::Running);
    let record = FactoryRecord {
        owner: served.me,
        version: 1,
        body: FactoryBody::HostSession(relay),
    };
    served
        .store
        .lock()
        .unwrap()
        .apply_factory(&record, served.me)
        .unwrap();
    let conn = rusqlite::Connection::open(served._data.path().join("foundry.db")).unwrap();
    conn.execute(
        "UPDATE factory_records SET record = '{}' WHERE kind = 'host_session'",
        [],
    )
    .unwrap();
    let kinds = served.kinds().await;
    let me = served.me.to_string();
    assert!(
        kinds.contains(&("session_waiting".to_owned(), me.clone())),
        "{kinds:?}"
    );
    assert!(
        !kinds.contains(&("session_stuck".to_owned(), me)),
        "{kinds:?}"
    );
}

#[tokio::test]
async fn a_manual_workspace_row_this_build_cannot_read_leaves_out_only_the_relay_items() {
    let served = Served::new(|_, _| {}).await;
    let mut world = World::new();
    world.session(served.me, SessionState::WaitingForYou);
    served.hold(&world);
    let workspace = ManualWorkspace {
        setup_failed: true,
        ..manual(served.me, WorkspaceId::random())
    };
    let record = FactoryRecord {
        owner: served.me,
        version: 1,
        body: FactoryBody::ManualWorkspace(workspace),
    };
    served
        .store
        .lock()
        .unwrap()
        .apply_factory(&record, served.me)
        .unwrap();
    let conn = rusqlite::Connection::open(served._data.path().join("foundry.db")).unwrap();
    conn.execute(
        "UPDATE factory_records SET record = '{}' WHERE kind = 'host_workspace'",
        [],
    )
    .unwrap();
    let kinds = served.kinds().await;
    let me = served.me.to_string();
    assert!(
        kinds.contains(&("session_waiting".to_owned(), me.clone())),
        "{kinds:?}"
    );
    assert!(
        !kinds.contains(&("setup_failed".to_owned(), me)),
        "{kinds:?}"
    );
}

mod relay_read_caller {
    use super::*;

    #[tokio::test]
    async fn a_relay_row_this_build_cannot_read_is_warned_of_as_the_attention_lists() {
        let logged = crate::test_log::Logged::everywhere();
        let served = Served::new(|_, _| {}).await;
        let record = FactoryRecord {
            owner: served.me,
            version: 1,
            body: FactoryBody::ManualWorkspace(manual(served.me, WorkspaceId::random())),
        };
        served
            .store
            .lock()
            .unwrap()
            .apply_factory(&record, served.me)
            .unwrap();
        let conn = rusqlite::Connection::open(served._data.path().join("foundry.db")).unwrap();
        conn.execute(
            "UPDATE factory_records SET record = '{}' WHERE kind = 'host_workspace'",
            [],
        )
        .unwrap();
        served.kinds().await;
        let warnings = logged.warnings();
        assert!(
            warnings.iter().any(|warning| warning
                .contains("attention: a relay record this build cannot read is left out")),
            "{warnings:?}"
        );
    }
}

#[tokio::test]
async fn the_list_raises_the_items_of_the_relay_records_the_store_holds() {
    let served = Served::new(|_, _| {}).await;
    let waiting = relay_session(served.me, SessionState::WaitingForYou, Power::Asleep);
    let workspace = ManualWorkspace {
        setup_failed: true,
        ..manual(served.me, waiting.workspace)
    };
    {
        let mut store = served.store.lock().unwrap();
        for (version, body) in [
            (1, FactoryBody::HostSession(waiting)),
            (2, FactoryBody::ManualWorkspace(workspace)),
        ] {
            let record = FactoryRecord {
                owner: served.me,
                version,
                body,
            };
            store.apply_factory(&record, served.me).unwrap();
        }
    }
    let me = served.me.to_string();
    let kinds = served.kinds().await;
    for kind in ["session_waiting", "setup_failed"] {
        assert!(
            kinds.contains(&(kind.to_owned(), me.clone())),
            "{kind}: {kinds:?}"
        );
    }
}
