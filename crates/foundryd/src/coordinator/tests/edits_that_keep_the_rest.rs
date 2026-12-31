use foundry_proto::factory::{Priority, ProjectFactory};
use foundry_proto::messages::{DIRECTOR_SETTINGS_SINCE, QUEUE_RECORD_SINCE};

use super::director_login_older::{acting_peer, edit_of, factory, portal, sent_edits};
use super::*;

const KEEPS_THE_REST: KeptFactory = KeptFactory {
    machines: true,
    director: true,
    priority: true,
    logins: false,
    model: true,
    effort: true,
    builder: true,
    follows: Follows::ALL,
    council_gate: false,
};

const KEEPS_LOGINS: KeptFactory = KeptFactory {
    machines: false,
    director: false,
    priority: false,
    logins: true,
    model: false,
    effort: false,
    builder: false,
    follows: Follows {
        login: false,
        on: false,
        priority: false,
    },
    council_gate: false,
};

fn paused(factory: ProjectFactory) -> ProjectFactory {
    ProjectFactory {
        paused: true,
        ..factory
    }
}

fn rest(machine: u128, director: &str, priority: Priority) -> ProjectFactory {
    ProjectFactory {
        machines: BTreeSet::from([id(machine)]),
        director: director.into(),
        priority,
        ..factory(&["builder"], "", "boss")
    }
}

fn keeping(keeps: KeptFactory, factory: ProjectFactory) -> Edit {
    Edit::SetProjectFactory {
        project: portal().id,
        factory,
        fields: Vec::new(),
        keeps,
    }
}

#[tokio::test]
async fn a_save_takes_the_machines_the_director_and_the_priority_it_does_not_name_from_what_is_held()
 {
    let nothing = KeptFactory::default();
    for from in [None, Some(Some(QUEUE_RECORD_SINCE)), Some(None)] {
        for edit_id in [None, Some(EditId::random())] {
            for (keeps, stored) in [
                (nothing, rest(B, "other", Priority::Normal)),
                (
                    KeptFactory {
                        machines: true,
                        ..nothing
                    },
                    rest(A, "other", Priority::Normal),
                ),
                (
                    KeptFactory {
                        director: true,
                        ..nothing
                    },
                    rest(B, "chief", Priority::Normal),
                ),
                (
                    KeptFactory {
                        priority: true,
                        ..nothing
                    },
                    rest(B, "other", Priority::High),
                ),
                (KEEPS_THE_REST, rest(A, "chief", Priority::High)),
            ] {
                let (_dir, coordinator) = alone_with(&[portal()]);
                let now = edit_of(rest(A, "chief", Priority::High));
                coordinator
                    .edit_from(None, Instant::now(), EditId::random(), now)
                    .await
                    .unwrap();
                let peer = from.map(|speaks| {
                    let peer = MachineId::random();
                    if let Some(speaks) = speaks {
                        lock(&coordinator.speaks).insert(peer, speaks);
                    }
                    peer
                });
                let stale = paused(rest(B, "other", Priority::Normal));
                coordinator
                    .number_with(edit_id, peer, &keeping(keeps, stale), &mut None)
                    .await
                    .map_err(|_| "not numbered")
                    .unwrap();
                assert_eq!(
                    *portal_of(&coordinator.held().await.unwrap()),
                    paused(stored),
                    "{from:?} {edit_id:?} {keeps:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_save_that_keeps_the_rest_goes_on_to_the_acting_machine_with_what_is_held() {
    let (_dir, coordinator, _acting, mut there) = acting_peer(QUEUE_RECORD_SINCE).await;
    let held = coordinator.held().await.unwrap();
    let now = edit_of(rest(A, "chief", Priority::High));
    lock(&coordinator.store)
        .apply_settings(numbered(&held, &now, id(A)))
        .unwrap();
    let stale = paused(rest(B, "other", Priority::Normal));
    let edit = keeping(KEEPS_THE_REST, stale);
    let sent = sent_on(&coordinator, &mut there, None, edit).await;
    let filled = paused(rest(A, "chief", Priority::High));
    assert_eq!(sent, keeping(KEEPS_THE_REST, filled));
}

#[tokio::test]
async fn a_save_that_makes_the_director_it_keeps_a_factory_login_is_refused_on_the_director() {
    let with = |logins: &[&str], director: &str| ProjectFactory {
        logins: logins.iter().map(|login| (*login).to_owned()).collect(),
        ..rest(A, director, Priority::Normal)
    };
    let (_dir, coordinator) = alone_with(&[portal()]);
    let now = edit_of(with(&["builder"], "chief"));
    coordinator
        .edit_from(None, Instant::now(), EditId::random(), now)
        .await
        .unwrap();
    let edit = keeping(KEEPS_THE_REST, with(&["builder", "Chief"], ""));
    let refused = coordinator
        .edit_from(None, Instant::now(), EditId::random(), edit)
        .await;
    let Err(CoordinatorError::Conflict { reason, field, .. }) = refused else {
        panic!("{refused:?}");
    };
    assert_eq!(field.as_deref(), Some(field::DIRECTOR));
    assert!(
        reason.contains("keeps the project's Director login"),
        "{reason}"
    );
    assert!(!reason.contains("protocol"), "{reason}");
    let held = coordinator.held().await.unwrap();
    assert_eq!(*portal_of(&held), with(&["builder"], "chief"));

    let clash = edit_of(with(&["builder", "chief"], "chief"));
    lock(&coordinator.store)
        .apply_settings(numbered(&held, &clash, coordinator.me))
        .unwrap();
    let edit = keeping(KEEPS_THE_REST, paused(with(&["Chief", "builder"], "")));
    coordinator
        .edit_from(None, Instant::now(), EditId::random(), edit)
        .await
        .unwrap();
    let held = coordinator.held().await.unwrap();
    assert_eq!(
        *portal_of(&held),
        paused(with(&["Chief", "builder"], "chief"))
    );
}

fn acting_as(logins: &[&str], director: &str) -> ProjectFactory {
    ProjectFactory {
        logins: logins.iter().map(|login| (*login).to_owned()).collect(),
        ..rest(A, director, Priority::Normal)
    }
}

async fn holds(factory: &ProjectFactory) -> (tempfile::TempDir, Arc<Coordinator>) {
    let (dir, coordinator) = alone_with(&[portal()]);
    coordinator
        .edit_from(
            None,
            Instant::now(),
            EditId::random(),
            edit_of(factory.clone()),
        )
        .await
        .unwrap();
    (dir, coordinator)
}

#[tokio::test]
async fn a_save_that_names_one_login_keeps_the_logins_held_when_it_is_the_first_of_them() {
    for (held, sent, stored) in [
        (&["builder", "second"][..], &["Builder"][..], None),
        (&["builder", "second"], &["builder", "third"], None),
        (&["other", "second"], &["builder"], Some(&["builder"][..])),
        (
            &["other", "second"],
            &["builder", "third"],
            Some(&["builder"]),
        ),
        (&[], &["builder", "third"], Some(&["builder"])),
    ] {
        let now = acting_as(held, "");
        let (_dir, coordinator) = holds(&now).await;
        let edit = keeping(KEEPS_LOGINS, paused(acting_as(sent, "")));
        coordinator
            .edit_from(None, Instant::now(), EditId::random(), edit)
            .await
            .unwrap();
        assert_eq!(
            *portal_of(&coordinator.held().await.unwrap()),
            paused(acting_as(stored.unwrap_or(held), "")),
            "{held:?} {sent:?}"
        );
    }
}

#[tokio::test]
async fn a_save_that_names_a_director_who_is_one_of_the_logins_it_keeps_is_refused() {
    for (held, director, refused) in [
        ("", "Second", true),
        ("other", "second", true),
        ("Second", "second", false),
    ] {
        let now = acting_as(&["builder", "second"], "");
        let (_dir, coordinator) = holds(&now).await;
        let mut settings = coordinator.held().await.unwrap();
        settings.seq += 1;
        let factory = settings.project_factory.get_mut(&portal().id).unwrap();
        factory.director = held.into();
        let now = factory.clone();
        lock(&coordinator.store).apply_settings(settings).unwrap();
        let edit = keeping(KEEPS_LOGINS, paused(acting_as(&["builder"], director)));
        let made = coordinator
            .edit_from(None, Instant::now(), EditId::random(), edit)
            .await;
        let stored = coordinator.held().await.unwrap();
        if !refused {
            made.unwrap();
            let both = paused(acting_as(&["builder", "second"], director));
            assert_eq!(*portal_of(&stored), both);
            continue;
        }
        let Err(CoordinatorError::Conflict { reason, field, .. }) = made else {
            panic!("{held:?} {director:?}: {made:?}");
        };
        assert_eq!(field.as_deref(), Some(field::DIRECTOR));
        assert!(
            reason.contains("keeps the project's factory logins"),
            "{reason}"
        );
        assert_eq!(*portal_of(&stored), now);
    }
}

async fn passed_on(
    coordinator: &Arc<Coordinator>,
    peer: MachineId,
    edit: Edit,
) -> Result<(), CoordinatorError> {
    let queued = Queued::new(coordinator, peer, None).unwrap();
    coordinator.pass_on(&queued, Instant::now(), edit).await
}

#[tokio::test]
async fn an_edit_with_no_id_that_breaks_a_kept_setting_is_dropped_with_its_reason() {
    let now = acting_as(&["builder"], "chief");
    let clash = keeping(KEEPS_THE_REST, acting_as(&["builder", "Chief"], ""));
    let (_dir, alone) = holds(&now).await;
    let (_dir, not_acting, _acting, mut there) = acting_peer(QUEUE_RECORD_SINCE).await;
    let held = not_acting.held().await.unwrap();
    lock(&not_acting.store)
        .apply_settings(numbered(&held, &edit_of(now.clone()), id(A)))
        .unwrap();
    for coordinator in [&alone, &not_acting] {
        let made = passed_on(coordinator, MachineId::random(), clash.clone()).await;
        let Err(CoordinatorError::Conflict { reason, field, .. }) = made else {
            panic!("{made:?}");
        };
        assert_eq!(field.as_deref(), Some(field::DIRECTOR));
        assert!(
            reason.contains("keeps the project's Director login"),
            "{reason}"
        );
        assert_eq!(*portal_of(&coordinator.held().await.unwrap()), now);
    }
    assert_eq!(sent_edits(&mut there), []);
}

#[tokio::test]
async fn an_edit_with_no_id_from_an_older_peer_keeps_the_settings_that_peer_does_not_know() {
    let now = rest(A, "chief", Priority::High);
    let sent = paused(ProjectFactory {
        machines: BTreeSet::new(),
        director: String::new(),
        ..now.clone()
    });
    let (_dir, alone) = holds(&now).await;
    let older = MachineId::random();
    lock(&alone.speaks).insert(older, DIRECTOR_SETTINGS_SINCE - 1);
    passed_on(&alone, older, edit_of(sent.clone()))
        .await
        .unwrap();
    let held = alone.held().await.unwrap();
    assert_eq!(*portal_of(&held), paused(now.clone()));

    let (_dir, coordinator, _acting, mut there) = acting_peer(QUEUE_RECORD_SINCE).await;
    let held = coordinator.held().await.unwrap();
    lock(&coordinator.store)
        .apply_settings(numbered(&held, &edit_of(now.clone()), id(A)))
        .unwrap();
    lock(&coordinator.speaks).insert(older, DIRECTOR_SETTINGS_SINCE - 1);
    passed_on(&coordinator, older, edit_of(sent)).await.unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    let edits = loop {
        let edits = sent_edits(&mut there);
        if !edits.is_empty() {
            break edits;
        }
        assert!(Instant::now() < until, "the edit is never sent on");
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let both = KeptFactory {
        machines: true,
        director: true,
        model: true,
        effort: true,
        builder: true,
        follows: Follows::ALL,
        ..KeptFactory::default()
    };
    assert_eq!(edits, [keeping(both, paused(now.clone()))]);
}

async fn sent_on(
    coordinator: &Arc<Coordinator>,
    there: &mut Conn,
    from: Option<MachineId>,
    edit: Edit,
) -> Edit {
    let running = Arc::clone(coordinator);
    let task = tokio::spawn(async move {
        running
            .edit_from(from, Instant::now(), EditId::random(), edit)
            .await
    });
    let until = Instant::now() + Duration::from_secs(5);
    let edit = loop {
        if let Some(edit) = sent_edits(there).pop() {
            break edit;
        }
        assert!(!task.is_finished(), "the save ended unsent");
        assert!(Instant::now() < until, "the save was never sent on");
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    task.abort();
    edit
}

fn portal_of(settings: &SharedSettings) -> &ProjectFactory {
    &settings.project_factory[&portal().id]
}
