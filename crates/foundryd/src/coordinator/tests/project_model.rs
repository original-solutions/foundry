use foundry_proto::factory::ProjectFactory;
use foundry_proto::messages::{ALLOWED_MACHINES_SINCE, PROJECT_MODEL_SINCE};

use super::director_login_older::{acting_peer, factory, portal, sent_edits};
use super::*;

const BEFORE_MODEL: u16 = PROJECT_MODEL_SINCE - 1;

fn on(model: &str, effort: &str) -> ProjectFactory {
    ProjectFactory {
        model: model.into(),
        effort: effort.into(),
        ..factory(&["builder"], "", "boss")
    }
}

fn paused(model: &str, effort: &str) -> ProjectFactory {
    ProjectFactory {
        paused: true,
        ..on(model, effort)
    }
}

fn edit_of(factory: ProjectFactory) -> Edit {
    keeping(KeptFactory::default(), factory)
}

fn keeping(keeps: KeptFactory, factory: ProjectFactory) -> Edit {
    Edit::SetProjectFactory {
        project: portal().id,
        factory,
        fields: Vec::new(),
        keeps,
    }
}

fn held() -> SharedSettings {
    numbered(&base(), &edit_of(on("sonnet", "low")), id(A))
}

fn without_model(settings: &SharedSettings) -> SharedSettings {
    let mut copy = settings.for_protocol(BEFORE_MODEL);
    for factory in copy.project_factory.values_mut() {
        factory.model.clear();
        factory.effort.clear();
    }
    copy
}

fn model_of(settings: &SharedSettings) -> (String, String) {
    let factory = &settings.project_factory[&portal().id];
    (factory.model.clone(), factory.effort.clone())
}

fn pair(model: &str, effort: &str) -> (String, String) {
    (model.to_owned(), effort.to_owned())
}

fn refusal_text(acting: MachineId, speaks: u16) -> String {
    format!(
        "cannot pass a project's model and effort on to {acting}, the acting \
                 coordinator, which speaks protocol {speaks}: a project's model and effort need \
                 protocol {PROJECT_MODEL_SINCE}"
    )
}

#[test]
fn only_an_edit_that_changes_the_held_model_or_effort_is_not_sent_to_an_acting_machine_too_old_for_it()
 {
    let (_dir, coordinator) = alone();
    lock(&coordinator.speaks).insert(id(B), BEFORE_MODEL);
    let held = held();
    let ask = |factory: ProjectFactory| {
        let edit = edit_of(factory);
        coordinator.uncarried(id(B), &edit, Held::of(&held, &edit))
    };
    assert_eq!(ask(paused("sonnet", "low")), None);
    assert_eq!(ask(on("opus", "low")), Some(BEFORE_MODEL));
    assert_eq!(ask(on("sonnet", "max")), Some(BEFORE_MODEL));
    assert_eq!(ask(on("", "")), Some(BEFORE_MODEL));
    lock(&coordinator.speaks).insert(id(B), PROJECT_MODEL_SINCE);
    assert_eq!(ask(on("opus", "max")), None);
}

#[tokio::test]
async fn a_save_of_a_model_or_effort_while_an_older_machine_acts_is_refused_and_says_what_it_needs()
{
    for (forwarded, sent) in [(false, on("sonnet", "")), (true, on("", "low"))] {
        let (_dir, coordinator, acting, mut there) = acting_peer(BEFORE_MODEL).await;
        let from = forwarded.then(MachineId::random);
        if let Some(from) = from {
            lock(&coordinator.speaks).insert(from, PROJECT_MODEL_SINCE);
        }
        let made = coordinator
            .edit_from(from, Instant::now(), EditId::random(), edit_of(sent))
            .await;
        let Err(CoordinatorError::Refused { reason, field }) = made else {
            panic!("{forwarded}: {made:?}");
        };
        assert!(
            reason.ends_with(&refusal_text(acting, BEFORE_MODEL)),
            "{reason}"
        );
        assert_eq!(field, None);
        assert!(sent_edits(&mut there).is_empty(), "{forwarded}");
    }
}

async fn taken_from(speaks: Option<u16>, sent: Edit) -> ProjectFactory {
    let (_dir, coordinator) = alone_with(&[portal()]);
    coordinator
        .edit_from(
            None,
            Instant::now(),
            EditId::random(),
            edit_of(on("sonnet", "low")),
        )
        .await
        .unwrap();
    let peer = MachineId::random();
    if let Some(speaks) = speaks {
        lock(&coordinator.speaks).insert(peer, speaks);
    }
    coordinator
        .edit_from(Some(peer), Instant::now(), EditId::random(), sent)
        .await
        .unwrap();
    coordinator.held().await.unwrap().project_factory[&portal().id].clone()
}

#[tokio::test]
async fn an_edit_from_an_older_machine_keeps_the_held_model_and_effort_and_a_newer_ones_sets_them()
{
    for speaks in [BEFORE_MODEL, ALLOWED_MACHINES_SINCE] {
        let stored = taken_from(Some(speaks), edit_of(paused("", ""))).await;
        assert_eq!(stored, paused("sonnet", "low"), "{speaks}");
    }
    for speaks in [Some(PROJECT_MODEL_SINCE), None] {
        let stored = taken_from(speaks, edit_of(paused("", ""))).await;
        assert_eq!(stored, paused("", ""), "{speaks:?}");
    }
}

#[tokio::test]
async fn an_edit_that_leaves_out_the_model_or_the_effort_keeps_the_held_one_on_its_own() {
    let nothing = KeptFactory::default();
    for (keeps, stored) in [
        (
            KeptFactory {
                model: true,
                ..nothing
            },
            paused("sonnet", "max"),
        ),
        (
            KeptFactory {
                effort: true,
                ..nothing
            },
            paused("opus", "low"),
        ),
        (
            KeptFactory {
                model: true,
                effort: true,
                ..nothing
            },
            paused("sonnet", "low"),
        ),
    ] {
        let sent = keeping(keeps, paused("opus", "max"));
        let stored_now = taken_from(Some(PROJECT_MODEL_SINCE), sent).await;
        assert_eq!(stored_now, stored, "{keeps:?}");
    }
}

#[tokio::test]
async fn an_edit_from_an_older_machine_goes_on_to_the_acting_one_with_the_held_model_and_effort() {
    let (_dir, coordinator, _acting, mut there) = acting_peer(PROJECT_MODEL_SINCE).await;
    {
        let mut store = lock(&coordinator.store);
        let mut settings = store.settings().unwrap();
        settings
            .project_factory
            .insert(portal().id, on("sonnet", "low"));
        settings.seq += 1;
        store.apply_settings(settings).unwrap();
    }
    let older = MachineId::random();
    lock(&coordinator.speaks).insert(older, BEFORE_MODEL);
    let running = Arc::clone(&coordinator);
    let task = tokio::spawn(async move {
        running
            .edit_from(
                Some(older),
                Instant::now(),
                EditId::random(),
                edit_of(paused("", "")),
            )
            .await
    });
    let until = Instant::now() + Duration::from_secs(5);
    let edit = loop {
        if let Some(edit) = sent_edits(&mut there).pop() {
            break edit;
        }
        assert!(Instant::now() < until, "the edit was never sent on");
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    task.abort();
    let kept = keeping(
        KeptFactory {
            model: true,
            effort: true,
            builder: true,
            follows: Follows::ALL,
            ..KeptFactory::default()
        },
        paused("sonnet", "low"),
    );
    assert_eq!(edit, kept);
}

#[test]
fn a_copy_an_older_machine_numbered_keeps_the_held_model_and_effort_and_takes_the_rest() {
    let held = held();
    let older = numbered(&without_model(&held), &edit_of(paused("", "")), id(B));
    let speaks = BTreeMap::from([(id(A), PROJECT_MODEL_SINCE), (id(B), BEFORE_MODEL)]);
    let (out, refused) = with_copy_among(&held, BEFORE_MODEL, older.clone(), &speaks);
    assert_eq!(out.project_factory[&portal().id], paused("sonnet", "low"));
    assert_eq!(out.seq, older.seq);
    assert!(refused.is_empty(), "{refused:?}");
    let newer = numbered(&held, &edit_of(paused("", "")), id(B));
    let out = with_copy(&held, PROJECT_MODEL_SINCE, newer);
    assert_eq!(out.project_factory[&portal().id], paused("", ""));
}

#[test]
fn a_model_a_newer_machine_numbered_is_not_lost_when_an_older_one_passes_the_copy_on() {
    let stale = held();
    let at_a = numbered(&stale, &edit_of(on("opus", "max")), id(A));
    let (at_c, refused) =
        with_copy_among(&stale, BEFORE_MODEL, without_model(&at_a), &BTreeMap::new());
    assert_eq!(model_of(&at_c), pair("sonnet", "low"));
    assert!(refused.contains(&SettingKey::ProjectFactory(portal().id)));
    for out in [
        with_copy(&at_c, PROJECT_MODEL_SINCE, at_a.clone()),
        with_copy(&at_a, PROJECT_MODEL_SINCE, at_c),
    ] {
        assert_eq!(model_of(&out), pair("opus", "max"));
    }
}

#[test]
fn a_model_lost_on_the_way_through_an_older_machine_comes_back_with_the_same_change() {
    let at_a = held();
    let (lost, refused) = with_copy_among(
        &base(),
        BEFORE_MODEL,
        without_model(&at_a),
        &BTreeMap::new(),
    );
    assert!(refused.is_empty(), "{refused:?}");
    assert_eq!(model_of(&lost), pair("", ""));
    for out in [
        with_copy(&lost, PROJECT_DEFAULTS_SINCE, at_a.clone()),
        with_copy(&at_a, PROJECT_DEFAULTS_SINCE, lost.clone()),
    ] {
        assert_eq!(model_of(&out), pair("sonnet", "low"));
    }
    let cleared = numbered(&at_a, &edit_of(on("", "")), id(A));
    for out in [
        with_copy(&cleared, PROJECT_DEFAULTS_SINCE, at_a.clone()),
        with_copy(&at_a, PROJECT_DEFAULTS_SINCE, cleared.clone()),
    ] {
        assert_eq!(model_of(&out), pair("", ""));
    }
}

#[test]
fn each_side_of_an_overwritten_item_from_an_older_machine_takes_the_held_model_and_effort() {
    let held = held();
    let key = SettingKey::ProjectFactory(portal().id);
    let mut older = without_model(&held);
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
            kept: Some(SettingValue::ProjectFactory(paused("", ""))),
            lost: Some(SettingValue::ProjectFactory(on("", ""))),
            lost_stamp: stamp,
        },
    );
    older.seen.insert(id(B), older.seq);
    older.factory_seen.insert(id(B), older.seq);
    let speaks = BTreeMap::from([(id(A), PROJECT_MODEL_SINCE), (id(B), BEFORE_MODEL)]);
    let (out, _) = with_copy_among(&held, BEFORE_MODEL, older, &speaks);
    let item = &out.overwritten[&key];
    assert_eq!(
        item.kept,
        Some(SettingValue::ProjectFactory(paused("sonnet", "low")))
    );
    assert_eq!(
        item.lost,
        Some(SettingValue::ProjectFactory(on("sonnet", "low")))
    );
}
