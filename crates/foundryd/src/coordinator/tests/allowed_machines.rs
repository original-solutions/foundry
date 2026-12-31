use foundry_proto::factory::ProjectFactory;
use foundry_proto::messages::{ALLOWED_MACHINES_SINCE, DIRECTOR_SETTINGS_SINCE};

use super::director_login_older::{BEFORE_DIRECTOR, acting_peer, factory, portal};
use super::*;

const BEFORE_ALLOWED: u16 = ALLOWED_MACHINES_SINCE - 1;

fn limited(machines: &[u128]) -> ProjectFactory {
    ProjectFactory {
        machines: machines.iter().map(|machine| id(*machine)).collect(),
        ..factory(&["builder"], "", "boss")
    }
}

fn paused(machines: &[u128]) -> ProjectFactory {
    ProjectFactory {
        paused: true,
        ..limited(machines)
    }
}

fn edit_of(factory: ProjectFactory) -> Edit {
    Edit::SetProjectFactory {
        project: portal().id,
        factory,
        fields: Vec::new(),
        keeps: KeptFactory::default(),
    }
}

fn held() -> SharedSettings {
    numbered(&base(), &edit_of(limited(&[A])), id(A))
}

fn without_list(settings: &SharedSettings) -> SharedSettings {
    let mut copy = settings.for_protocol(BEFORE_ALLOWED);
    for factory in copy.project_factory.values_mut() {
        factory.machines.clear();
    }
    copy
}

fn machines_of(settings: &SharedSettings) -> BTreeSet<MachineId> {
    settings.project_factory[&portal().id].machines.clone()
}

fn refusal_text(acting: MachineId, speaks: u16) -> String {
    format!(
        "cannot pass a project's allowed machines on to {acting}, the acting \
                 coordinator, which speaks protocol {speaks}: the allowed machines need \
                 protocol {ALLOWED_MACHINES_SINCE}"
    )
}

#[test]
fn only_an_edit_that_changes_the_held_list_is_not_sent_to_an_acting_machine_too_old_for_it() {
    let (_dir, coordinator) = alone();
    lock(&coordinator.speaks).insert(id(B), BEFORE_ALLOWED);
    let held = held();
    let ask = |factory: ProjectFactory| {
        let edit = edit_of(factory);
        coordinator.uncarried(id(B), &edit, Held::of(&held, &edit))
    };
    assert_eq!(ask(paused(&[A])), None);
    assert_eq!(ask(limited(&[B])), Some(BEFORE_ALLOWED));
    assert_eq!(ask(limited(&[])), Some(BEFORE_ALLOWED));
    lock(&coordinator.speaks).insert(id(B), ALLOWED_MACHINES_SINCE);
    assert_eq!(ask(limited(&[B])), None);
}

#[tokio::test]
async fn a_save_of_the_list_while_an_older_machine_acts_is_refused_and_says_what_it_needs() {
    for forwarded in [false, true] {
        let (_dir, coordinator, acting, mut there) = acting_peer(BEFORE_ALLOWED).await;
        let from = forwarded.then(MachineId::random);
        if let Some(from) = from {
            lock(&coordinator.speaks).insert(from, ALLOWED_MACHINES_SINCE);
        }
        let made = coordinator
            .edit_from(
                from,
                Instant::now(),
                EditId::random(),
                edit_of(limited(&[A])),
            )
            .await;
        let Err(CoordinatorError::Refused { reason, field }) = made else {
            panic!("{forwarded}: {made:?}");
        };
        assert!(
            reason.ends_with(&refusal_text(acting, BEFORE_ALLOWED)),
            "{reason}"
        );
        assert_eq!(field, None);
        assert!(
            super::director_login_older::sent_edits(&mut there).is_empty(),
            "{forwarded}"
        );
    }
}

async fn taken_from(speaks: Option<u16>, sent: ProjectFactory) -> ProjectFactory {
    let (_dir, coordinator) = alone_with(&[portal()]);
    coordinator
        .edit_from(
            None,
            Instant::now(),
            EditId::random(),
            edit_of(limited(&[A])),
        )
        .await
        .unwrap();
    let peer = MachineId::random();
    if let Some(speaks) = speaks {
        lock(&coordinator.speaks).insert(peer, speaks);
    }
    coordinator
        .edit_from(Some(peer), Instant::now(), EditId::random(), edit_of(sent))
        .await
        .unwrap();
    coordinator.held().await.unwrap().project_factory[&portal().id].clone()
}

#[tokio::test]
async fn an_edit_from_an_older_machine_keeps_the_held_list_and_a_newer_ones_sets_it() {
    for speaks in [BEFORE_ALLOWED, BEFORE_DIRECTOR] {
        let stored = taken_from(Some(speaks), paused(&[])).await;
        assert_eq!(stored, paused(&[A]), "{speaks}");
    }
    for speaks in [Some(ALLOWED_MACHINES_SINCE), None] {
        let stored = taken_from(speaks, paused(&[])).await;
        assert_eq!(stored, paused(&[]), "{speaks:?}");
    }
}

#[tokio::test]
async fn an_edit_from_an_older_machine_goes_on_to_the_acting_one_with_the_held_list() {
    let (_dir, coordinator, _acting, mut there) = acting_peer(ALLOWED_MACHINES_SINCE).await;
    {
        let mut store = lock(&coordinator.store);
        let mut settings = store.settings().unwrap();
        settings.project_factory.insert(portal().id, limited(&[A]));
        settings.seq += 1;
        store.apply_settings(settings).unwrap();
    }
    let older = MachineId::random();
    lock(&coordinator.speaks).insert(older, BEFORE_ALLOWED);
    let running = Arc::clone(&coordinator);
    let task = tokio::spawn(async move {
        running
            .edit_from(
                Some(older),
                Instant::now(),
                EditId::random(),
                edit_of(paused(&[])),
            )
            .await
    });
    let until = Instant::now() + Duration::from_secs(5);
    let edit = loop {
        if let Some(edit) = super::director_login_older::sent_edits(&mut there).pop() {
            break edit;
        }
        assert!(Instant::now() < until, "the edit was never sent on");
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    task.abort();
    let kept = Edit::SetProjectFactory {
        project: portal().id,
        factory: paused(&[A]),
        fields: Vec::new(),
        keeps: KeptFactory {
            machines: true,
            model: true,
            effort: true,
            builder: true,
            follows: Follows::ALL,
            ..KeptFactory::default()
        },
    };
    assert_eq!(edit, kept);
}

#[test]
fn a_copy_an_older_machine_numbered_keeps_the_held_list_and_takes_the_rest() {
    let held = held();
    let older = numbered(&without_list(&held), &edit_of(paused(&[])), id(B));
    let speaks = BTreeMap::from([(id(A), ALLOWED_MACHINES_SINCE), (id(B), BEFORE_ALLOWED)]);
    let (out, refused) = with_copy_among(&held, BEFORE_ALLOWED, older.clone(), &speaks);
    assert_eq!(out.project_factory[&portal().id], paused(&[A]));
    assert_eq!(out.seq, older.seq);
    assert!(refused.is_empty(), "{refused:?}");
    let newer = numbered(&held, &edit_of(paused(&[])), id(B));
    let out = with_copy(&held, ALLOWED_MACHINES_SINCE, newer);
    assert_eq!(out.project_factory[&portal().id], paused(&[]));
}

#[test]
fn a_copy_from_a_machine_older_than_the_director_setting_too_keeps_both() {
    let held = held();
    let mut sent = without_list(&held);
    for factory in sent.project_factory.values_mut() {
        factory.director.clear();
    }
    let mut change = paused(&[]);
    change.director.clear();
    let older = numbered(&sent, &edit_of(change), id(B));
    let speaks = BTreeMap::from([(id(A), ALLOWED_MACHINES_SINCE), (id(B), BEFORE_DIRECTOR)]);
    let (out, _) = with_copy_among(&held, BEFORE_DIRECTOR, older, &speaks);
    assert_eq!(out.project_factory[&portal().id], paused(&[A]));
}

#[test]
fn a_director_a_machine_too_old_for_the_list_sets_is_taken() {
    let held = held();
    let mut change = limited(&[]);
    change.director = "newboss".into();
    let older = numbered(&without_list(&held), &edit_of(change), id(B));
    let speaks = BTreeMap::from([
        (id(A), ALLOWED_MACHINES_SINCE),
        (id(B), DIRECTOR_SETTINGS_SINCE),
    ]);
    let (out, _) = with_copy_among(&held, DIRECTOR_SETTINGS_SINCE, older, &speaks);
    assert_eq!(out.project_factory[&portal().id].director, "newboss");
    assert_eq!(machines_of(&out), [id(A)].into());
}

#[test]
fn a_list_a_newer_machine_numbered_is_not_lost_when_an_older_one_passes_the_copy_on() {
    let stale = held();
    let at_a = numbered(&stale, &edit_of(limited(&[B])), id(A));
    let (at_c, refused) = with_copy_among(
        &stale,
        BEFORE_ALLOWED,
        without_list(&at_a),
        &BTreeMap::new(),
    );
    assert_eq!(machines_of(&at_c), [id(A)].into());
    assert!(refused.contains(&SettingKey::ProjectFactory(portal().id)));
    for out in [
        with_copy(&at_c, ALLOWED_MACHINES_SINCE, at_a.clone()),
        with_copy(&at_a, ALLOWED_MACHINES_SINCE, at_c),
    ] {
        assert_eq!(machines_of(&out), [id(B)].into());
    }
}

#[test]
fn a_list_named_for_a_project_not_held_here_is_not_read_as_any_machine_from_an_older_copy() {
    let at_a = held();
    let (out, refused) = with_copy_among(
        &base(),
        BEFORE_ALLOWED,
        without_list(&at_a),
        &BTreeMap::from([(id(A), ALLOWED_MACHINES_SINCE)]),
    );
    assert!(!out.project_factory.contains_key(&portal().id));
    assert!(refused.contains(&SettingKey::ProjectFactory(portal().id)));
}

#[test]
fn a_list_lost_on_the_way_through_an_older_machine_comes_back_with_the_same_change() {
    let at_a = held();
    let (lost, refused) = with_copy_among(
        &base(),
        BEFORE_ALLOWED,
        without_list(&at_a),
        &BTreeMap::new(),
    );
    assert!(refused.is_empty(), "{refused:?}");
    assert_eq!(machines_of(&lost), BTreeSet::new());
    for out in [
        with_copy(&lost, ALLOWED_MACHINES_SINCE, at_a.clone()),
        with_copy(&at_a, ALLOWED_MACHINES_SINCE, lost.clone()),
    ] {
        assert_eq!(machines_of(&out), [id(A)].into());
    }
    let cleared = numbered(&at_a, &edit_of(limited(&[])), id(A));
    for out in [
        with_copy(&cleared, ALLOWED_MACHINES_SINCE, at_a.clone()),
        with_copy(&at_a, ALLOWED_MACHINES_SINCE, cleared.clone()),
    ] {
        assert_eq!(machines_of(&out), BTreeSet::new());
    }
}

#[test]
fn each_side_of_an_overwritten_item_from_an_older_machine_takes_the_held_list() {
    let held = held();
    let key = SettingKey::ProjectFactory(portal().id);
    let mut older = without_list(&held);
    older.seq = held.seq + 1;
    let stamp = Stamp {
        seq: older.seq,
        by: id(B),
    };
    older
        .stamps
        .insert(StampKey::Overwritten(key.clone()), stamp);
    older.overwritten.insert(
        key.clone(),
        Overwritten {
            kept: Some(SettingValue::ProjectFactory(paused(&[]))),
            lost: Some(SettingValue::ProjectFactory(limited(&[]))),
            lost_stamp: stamp,
        },
    );
    older.seen.insert(id(B), older.seq);
    older.factory_seen.insert(id(B), older.seq);
    let speaks = BTreeMap::from([(id(A), ALLOWED_MACHINES_SINCE), (id(B), BEFORE_ALLOWED)]);
    let (out, _) = with_copy_among(&held, BEFORE_ALLOWED, older, &speaks);
    let item = &out.overwritten[&key];
    assert_eq!(item.kept, Some(SettingValue::ProjectFactory(paused(&[A]))));
    assert_eq!(item.lost, Some(SettingValue::ProjectFactory(limited(&[A]))));
}

#[test]
fn removing_the_last_allowed_machine_leaves_it_in_the_list() {
    let out = numbered(&held(), &Edit::RemoveMachine { id: id(A) }, id(B));
    assert_eq!(machines_of(&out), [id(A)].into());
}
