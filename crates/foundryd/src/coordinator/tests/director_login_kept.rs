use foundry_proto::factory::{PoolMode, ProjectFactory};
use foundry_proto::messages::DIRECTOR_SETTINGS_SINCE;

use super::director_login_older::{
    BEFORE_DIRECTOR, acting_peer, edit_of, factory, portal, sent_edits,
};
use super::*;

fn directed() -> SharedSettings {
    numbered(&base(), &edit_of(factory(&["builder"], "", "boss")), id(A))
}

fn without_director(value: &mut ProjectFactory) {
    value.director.clear();
}

fn as_older(settings: &SharedSettings) -> SharedSettings {
    let mut copy = settings.for_protocol(BEFORE_DIRECTOR);
    copy.project_factory.values_mut().for_each(without_director);
    for item in copy.overwritten.values_mut() {
        for value in [&mut item.kept, &mut item.lost].into_iter().flatten() {
            if let SettingValue::ProjectFactory(value) = value {
                without_director(value);
            }
        }
    }
    copy
}

fn from_older(held: &SharedSettings, copy: SharedSettings) -> SharedSettings {
    let speaks = BTreeMap::from([(id(A), DIRECTOR_SETTINGS_SINCE), (id(B), BEFORE_DIRECTOR)]);
    with_copy_among(held, BEFORE_DIRECTOR, copy, &speaks).0
}

fn director_of(settings: &SharedSettings) -> &str {
    &settings.project_factory[&portal().id].director
}

fn paused(director: &str) -> ProjectFactory {
    let mut paused = factory(&["builder"], "", director);
    paused.paused = true;
    paused
}

fn off(director: &str) -> ProjectFactory {
    let mut off = factory(&["builder"], "", director);
    off.on = false;
    off
}

#[test]
fn a_newer_factory_edit_numbered_by_a_peer_below_director_settings_since_keeps_the_held_director() {
    let held = directed();
    let older = numbered(&as_older(&held), &edit_of(paused("")), id(B));
    assert_eq!(director_of(&older), "");
    let out = from_older(&held, older.clone());
    assert!(out.project_factory[&portal().id].paused);
    assert_eq!(director_of(&out), "boss");
    assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
    assert_eq!(out.seq, older.seq);
}

#[test]
fn a_factory_edit_numbered_by_a_peer_at_director_settings_since_sets_the_director_it_says() {
    let held = directed();
    for director in ["", "newboss"] {
        let newer = numbered(&held, &edit_of(paused(director)), id(B));
        let out = with_copy(&held, DIRECTOR_SETTINGS_SINCE, newer);
        assert_eq!(director_of(&out), director);
    }
}

#[test]
fn a_project_factory_a_copy_below_director_settings_since_removes_stays_removed() {
    let held = directed();
    let key = StampKey::Setting(SettingKey::ProjectFactory(portal().id));
    let mut older = as_older(&held);
    older.seq = held.seq + 1;
    older.project_factory.remove(&portal().id);
    older.stamps.insert(
        key,
        Stamp {
            seq: older.seq,
            by: id(B),
        },
    );
    older.seen.insert(id(B), older.seq);
    older.factory_seen.insert(id(B), older.seq);
    let out = with_copy(&held, BEFORE_DIRECTOR, older);
    assert!(!out.project_factory.contains_key(&portal().id));
}

#[test]
fn a_copy_from_a_peer_below_director_settings_since_that_differs_only_by_directors_merges_to_the_held_copy()
 {
    let mut held = directed();
    let by = id(A);
    held.stamps.insert(
        StampKey::Overwritten(SettingKey::ProjectFactory(portal().id)),
        Stamp { seq: 2, by },
    );
    held.overwritten.insert(
        SettingKey::ProjectFactory(portal().id),
        Overwritten {
            kept: Some(SettingValue::ProjectFactory(factory(
                &["builder"],
                "",
                "boss",
            ))),
            lost: Some(SettingValue::ProjectFactory(paused("oldboss"))),
            lost_stamp: Stamp { seq: 1, by },
        },
    );
    let copy = as_older(&held);
    assert_ne!(copy, held);
    let out = with_copy(&held, BEFORE_DIRECTOR, copy);
    assert_eq!(out, held);
}

#[test]
fn each_side_of_a_project_factory_item_a_peer_below_director_settings_since_recorded_takes_the_held_director()
 {
    let held = directed();
    let key = SettingKey::ProjectFactory(portal().id);
    let mut older = as_older(&held);
    older.seq = held.seq + 1;
    older.stamps.insert(
        StampKey::Overwritten(key.clone()),
        Stamp {
            seq: older.seq,
            by: id(B),
        },
    );
    older.overwritten.insert(
        key.clone(),
        Overwritten {
            kept: Some(SettingValue::ProjectFactory(paused(""))),
            lost: Some(SettingValue::ProjectFactory(off(""))),
            lost_stamp: Stamp {
                seq: older.seq,
                by: id(B),
            },
        },
    );
    older.seen.insert(id(B), older.seq);
    older.factory_seen.insert(id(B), older.seq);
    let out = from_older(&held, older);
    let item = &out.overwritten[&key];
    for side in [&item.kept, &item.lost] {
        let Some(SettingValue::ProjectFactory(side)) = side else {
            panic!("{item:?}");
        };
        assert_eq!(side.director, "boss");
    }
}

#[test]
fn a_kept_director_reaches_a_newer_machine_through_another_newer_one_that_took_the_older_copy() {
    let held = directed();
    let older = numbered(&as_older(&held), &edit_of(off("")), id(B));
    let at_c = from_older(&held, older);
    let at_a = with_copy(&held, DIRECTOR_SETTINGS_SINCE, at_c.clone());
    for out in [at_a, at_c] {
        assert!(!out.project_factory[&portal().id].on);
        assert_eq!(director_of(&out), "boss");
    }
}

#[test]
fn a_director_a_newer_machine_numbered_that_reaches_a_lagging_machine_through_an_older_peer_is_not_replaced_by_its_staler_one()
 {
    let stale = directed();
    let at_a = numbered(&stale, &edit_of(factory(&["builder"], "", "amy")), id(A));
    let at_c = with_copy(&stale, BEFORE_DIRECTOR, as_older(&at_a));
    assert_eq!(director_of(&at_c), "boss");
    assert_eq!(factory_stamp(&at_c), factory_stamp(&stale));
    let c_takes_a = with_copy(&at_c, DIRECTOR_SETTINGS_SINCE, at_a.clone());
    let a_takes_c = with_copy(&at_a, DIRECTOR_SETTINGS_SINCE, at_c);
    for out in [c_takes_a, a_takes_c] {
        assert_eq!(director_of(&out), "amy");
    }
}

#[test]
fn an_item_whose_lost_side_a_newer_machine_numbered_unseen_here_is_refused_with_the_copys_factory_settings()
 {
    let held = directed();
    let key = SettingKey::ProjectFactory(portal().id);
    let lost_stamp = Stamp {
        seq: held.seq + 1,
        by: id(A),
    };
    let mut older = as_older(&held);
    older.seq = held.seq + 2;
    older.stamps.insert(
        StampKey::Overwritten(key.clone()),
        Stamp {
            seq: older.seq,
            by: id(B),
        },
    );
    older.overwritten.insert(
        key.clone(),
        Overwritten {
            kept: Some(SettingValue::ProjectFactory(paused(""))),
            lost: Some(SettingValue::ProjectFactory(off(""))),
            lost_stamp,
        },
    );
    for seen in [&mut older.seen, &mut older.factory_seen] {
        seen.insert(id(B), older.seq);
    }
    for listed in [false, true] {
        if listed {
            older.seen.insert(id(A), lost_stamp.seq);
            older.factory_seen.insert(id(A), lost_stamp.seq);
        }
        let out = from_older(&held, older.clone());
        assert!(!out.overwritten.contains_key(&key), "{:?}", out.overwritten);
        assert_eq!(out.project_factory, held.project_factory);
    }
    older.overwritten.get_mut(&key).unwrap().lost_stamp = Stamp {
        seq: held.seq,
        by: id(A),
    };
    older.seen.insert(id(A), held.seq);
    older.factory_seen.insert(id(A), held.seq);
    let out = from_older(&held, older);
    let item = &out.overwritten[&key];
    for side in [&item.kept, &item.lost] {
        let Some(SettingValue::ProjectFactory(side)) = side else {
            panic!("{item:?}");
        };
        assert_eq!(side.director, "boss");
    }
}

fn factory_stamp(settings: &SharedSettings) -> Stamp {
    settings.stamps[&StampKey::Setting(SettingKey::ProjectFactory(portal().id))]
}

#[test]
fn a_lagging_machine_refuses_an_older_peers_factory_settings_that_carry_a_newer_machines_unseen_director_change()
 {
    let stale = directed();
    let at_a = numbered(&stale, &edit_of(factory(&["builder"], "", "amy")), id(A));
    let at_b = numbered(&as_older(&at_a), &edit_of(paused("")), id(B));
    let at_c = from_older(&stale, at_b.clone());
    assert_eq!(director_of(&at_c), "boss");
    assert!(!at_c.project_factory[&portal().id].paused);
    assert_eq!(factory_stamp(&at_c), factory_stamp(&stale));
    let at_d = from_older(&at_a, at_b.clone());
    assert_eq!(director_of(&at_d), "amy");
    assert_eq!(factory_stamp(&at_d), factory_stamp(&at_b));
    let c_takes_d = with_copy(&at_c, DIRECTOR_SETTINGS_SINCE, at_d.clone());
    let d_takes_c = with_copy(&at_d, DIRECTOR_SETTINGS_SINCE, at_c);
    for out in [c_takes_d, d_takes_c] {
        assert!(out.project_factory[&portal().id].paused);
        assert_eq!(director_of(&out), "amy");
        assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
    }
}

#[test]
fn a_same_stamp_tie_between_director_logins_is_broken_as_every_build_breaks_it() {
    let set = directed();
    let mut empty = set.clone();
    empty
        .project_factory
        .get_mut(&portal().id)
        .unwrap()
        .director
        .clear();
    let text = |settings: &SharedSettings| {
        serde_json::to_string(&Some(SettingValue::ProjectFactory(
            settings.project_factory[&portal().id].clone(),
        )))
        .unwrap()
    };
    let winner = if text(&empty) > text(&set) {
        ""
    } else {
        "boss"
    };
    for out in [merge(&set, &empty), merge(&empty, &set)] {
        assert_eq!(director_of(&out), winner);
    }
}

#[tokio::test]
async fn the_coordinator_keeps_the_held_director_when_an_older_peer_sends_a_newer_save_it_numbered()
{
    let (_dir, coordinator) = alone();
    let held = directed();
    lock(&coordinator.store)
        .apply_settings(held.clone())
        .unwrap();
    let copy = numbered(&as_older(&held), &edit_of(paused("")), id(B));
    coordinator
        .take_settings(id(B), BEFORE_DIRECTOR, copy.clone())
        .await
        .unwrap();
    let out = coordinator.held().await.unwrap();
    assert!(out.project_factory[&portal().id].paused);
    assert_eq!(director_of(&out), "boss");
    assert_eq!(factory_stamp(&out), factory_stamp(&copy));
}

#[tokio::test]
async fn an_older_peers_copy_of_a_save_numbered_by_a_machine_of_unknown_protocol_is_refused_until_it_is_known()
 {
    const C: u128 = 3;
    let (_dir, coordinator) = alone();
    let held = directed();
    lock(&coordinator.store)
        .apply_settings(held.clone())
        .unwrap();
    let copy = numbered(&as_older(&held), &edit_of(paused("")), id(B));
    coordinator
        .take_settings(id(C), BEFORE_DIRECTOR, copy.clone())
        .await
        .unwrap();
    let out = coordinator.held().await.unwrap();
    assert_eq!(out.project_factory, held.project_factory);
    assert_eq!(factory_stamp(&out), factory_stamp(&held));
    coordinator
        .take_settings(id(B), BEFORE_DIRECTOR, copy.clone())
        .await
        .unwrap();
    let out = coordinator.held().await.unwrap();
    assert!(out.project_factory[&portal().id].paused);
    assert_eq!(director_of(&out), "boss");
    assert_eq!(factory_stamp(&out), factory_stamp(&copy));
}

fn other() -> ProjectId {
    project(8, "other").id
}

fn refused_from_older(
    held: &SharedSettings,
    copy: SharedSettings,
) -> (SharedSettings, BTreeSet<SettingKey>) {
    let speaks = BTreeMap::from([(id(A), DIRECTOR_SETTINGS_SINCE), (id(B), BEFORE_DIRECTOR)]);
    with_copy_among(held, BEFORE_DIRECTOR, copy, &speaks)
}

#[test]
fn an_older_peers_copy_carrying_an_unseen_newer_change_is_refused_only_for_the_projects_it_may_have_touched_and_its_overall_factory_settings_are_taken()
 {
    let stale = directed();
    let (_, refused) = refused_from_older(
        &stale,
        numbered(&as_older(&stale), &edit_of(paused("")), id(B)),
    );
    assert!(refused.is_empty(), "{refused:?}");
    let at_a = numbered(
        &stale,
        &Edit::SetProjectFactory {
            project: other(),
            factory: factory(&["builder"], "", "amy"),
            fields: Vec::new(),
            keeps: KeptFactory::default(),
        },
        id(A),
    );
    let at_b = numbered(
        &as_older(&at_a),
        &Edit::SetFactory {
            settings: factory_settings(7),
        },
        id(B),
    );
    let at_b = numbered(&at_b, &edit_of(paused("")), id(B));
    let (at_c, refused) = refused_from_older(&stale, at_b.clone());
    assert_eq!(
        refused,
        BTreeSet::from([
            SettingKey::ProjectFactory(portal().id),
            SettingKey::ProjectFactory(other()),
        ])
    );
    assert_eq!(at_c.factory, at_b.factory);
    assert_eq!(at_c.project_factory, stale.project_factory);
    assert_eq!(factory_stamp(&at_c), factory_stamp(&stale));
    let (again, refused_again) = refused_from_older(&at_c, at_b);
    assert_eq!(refused_again, refused);
    assert_eq!(again.project_factory, stale.project_factory);
    assert_eq!(again.factory, at_c.factory);
}

#[test]
fn overall_factory_settings_a_newer_machine_changed_unseen_here_are_refused_with_the_projects_an_older_peer_saved_after()
 {
    let stale = directed();
    let at_a = numbered(
        &stale,
        &Edit::SetFactory {
            settings: factory_settings(7),
        },
        id(A),
    );
    let at_b = numbered(&as_older(&at_a), &edit_of(paused("")), id(B));
    let (at_c, refused) = refused_from_older(&stale, at_b);
    assert_eq!(
        refused,
        BTreeSet::from([SettingKey::Factory, SettingKey::ProjectFactory(portal().id)])
    );
    assert_eq!(at_c.factory, stale.factory);
    assert_eq!(at_c.project_factory, stale.project_factory);
}

fn director_side(side: &Option<SettingValue>) -> &ProjectFactory {
    let Some(SettingValue::ProjectFactory(side)) = side else {
        panic!("{side:?}");
    };
    side
}

#[test]
fn a_kept_director_login_an_upgraded_older_machine_clears_is_reported_as_overwritten_on_every_machine()
 {
    let held = directed();
    let older = numbered(&as_older(&held), &edit_of(paused("")), id(B));
    let at_c = from_older(&held, older.clone());
    assert_eq!(director_of(&at_c), "boss");
    let c_takes_b = with_copy(&at_c, DIRECTOR_SETTINGS_SINCE, older.clone());
    let b_takes_c = with_copy(&older, DIRECTOR_SETTINGS_SINCE, at_c);
    for out in [c_takes_b, b_takes_c] {
        assert!(out.project_factory[&portal().id].paused);
        assert_eq!(director_of(&out), "");
        let item = &out.overwritten[&SettingKey::ProjectFactory(portal().id)];
        assert_eq!(director_side(&item.kept).director, "");
        assert_eq!(director_side(&item.lost).director, "boss");
        assert!(director_side(&item.lost).paused);
        assert_eq!(item.lost_stamp, factory_stamp(&older));
    }
}

#[test]
fn a_kept_director_login_saved_again_here_is_still_cleared_and_reported_once_an_older_machine_that_took_the_save_is_upgraded()
 {
    let held = directed();
    let older = numbered(&as_older(&held), &edit_of(paused("")), id(B));
    let at_c = from_older(&held, older.clone());
    let mut renamed = paused("boss");
    renamed.logins = vec!["builder".to_owned(), "ops".to_owned()];
    let at_c = numbered(&at_c, &edit_of(renamed), id(A));
    assert_eq!(director_of(&at_c), "boss");
    let at_b = as_older(&merge(&older, &as_older(&at_c)));
    assert_eq!(factory_stamp(&at_b), factory_stamp(&at_c));
    let c_takes_b = with_copy(&at_c, DIRECTOR_SETTINGS_SINCE, at_b.clone());
    let b_takes_c = with_copy(&at_b, DIRECTOR_SETTINGS_SINCE, at_c.clone());
    for out in [c_takes_b, b_takes_c] {
        assert_eq!(director_of(&out), "");
        let item = &out.overwritten[&SettingKey::ProjectFactory(portal().id)];
        assert_eq!(director_side(&item.lost).director, "boss");
        assert_eq!(item.lost_stamp, factory_stamp(&at_c));
    }
}

#[test]
fn a_same_stamp_tie_that_keeps_a_set_director_login_or_keeps_the_same_one_records_nothing() {
    let held = directed();
    let mut named = held.clone();
    named
        .project_factory
        .get_mut(&portal().id)
        .unwrap()
        .director = "zzz".to_owned();
    for (a, b) in [(&held, &held), (&held, &named), (&named, &held)] {
        assert!(merge(a, b).overwritten.is_empty());
    }
}

#[test]
fn a_later_save_that_clears_the_director_login_records_nothing() {
    let held = directed();
    let cleared = numbered(&held, &edit_of(factory(&["builder"], "", "")), id(A));
    for (a, b) in [(&held, &cleared), (&cleared, &held)] {
        let out = merge(a, b);
        assert_eq!(director_of(&out), "");
        assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
    }
}

#[test]
fn a_refused_older_save_is_not_claimed_as_seen_so_a_later_save_here_that_overwrites_it_is_reported()
{
    const C: u128 = 3;
    let stale = directed();
    let at_a = numbered(
        &stale,
        &Edit::SetProjectFactory {
            project: other(),
            factory: factory(&["builder"], "", "amy"),
            fields: Vec::new(),
            keeps: KeptFactory::default(),
        },
        id(A),
    );
    let at_b = numbered(&as_older(&at_a), &edit_of(off("")), id(B));
    let refused_off = factory_stamp(&at_b);
    let at_b = numbered(
        &at_b,
        &Edit::SetFactory {
            settings: factory_settings(7),
        },
        id(B),
    );
    let (at_c, refused) = refused_from_older(&stale, at_b.clone());
    assert!(
        refused.contains(&SettingKey::ProjectFactory(portal().id)),
        "{refused:?}"
    );
    assert_eq!(at_c.project_factory, stale.project_factory);
    assert!(
        family_seen(&at_c, Family::Factory)
            .get(&id(B))
            .is_none_or(|seq| *seq < refused_off.seq),
        "{:?}",
        family_seen(&at_c, Family::Factory)
    );
    let at_c = numbered(&at_c, &edit_of(paused("boss")), id(C));
    let at_d = from_older(&at_a, at_b);
    assert!(!at_d.project_factory[&portal().id].on);
    let c_takes_d = with_copy(&at_c, DIRECTOR_SETTINGS_SINCE, at_d.clone());
    let d_takes_c = with_copy(&at_d, DIRECTOR_SETTINGS_SINCE, at_c);
    for out in [c_takes_d, d_takes_c] {
        assert!(out.project_factory[&portal().id].paused);
        let item = &out.overwritten[&SettingKey::ProjectFactory(portal().id)];
        assert!(!director_side(&item.lost).on, "{item:?}");
        assert_eq!(item.lost_stamp, refused_off);
    }
}

#[test]
fn a_refused_overall_factory_change_keeps_the_held_pool_and_its_stamp() {
    let pooled = |pool: PoolMode| Edit::SetFactory {
        settings: foundry_proto::factory::FactorySettings {
            pool,
            ..factory_settings(3)
        },
    };
    let stale = numbered(&directed(), &pooled(PoolMode::Ignore), id(A));
    let at_a = numbered(&stale, &pooled(PoolMode::DeferBulk), id(A));
    assert_ne!(at_a.pool_stamp, stale.pool_stamp);
    let at_b = numbered(&as_older(&at_a), &edit_of(paused("")), id(B));
    assert_eq!(at_b.pool_stamp, at_a.pool_stamp);
    let (at_c, refused) = refused_from_older(&stale, at_b);
    assert!(refused.contains(&SettingKey::Factory), "{refused:?}");
    assert_eq!(at_c.pool_stamp, stale.pool_stamp);
    assert_eq!(at_c.factory, stale.factory);
    assert_eq!(
        at_c.factory.as_ref().map(|factory| factory.pool),
        Some(PoolMode::Ignore)
    );
}

#[test]
fn keeping_the_factory_family_keeps_the_held_factory_its_pool_stamp_and_every_project_as_held() {
    let pooled = |pool: PoolMode| Edit::SetFactory {
        settings: foundry_proto::factory::FactorySettings {
            pool,
            ..factory_settings(3)
        },
    };
    let held = numbered(&directed(), &pooled(PoolMode::Ignore), id(A));
    let mut copy = numbered(&held, &pooled(PoolMode::DeferBulk), id(A));
    copy = numbered(
        &copy,
        &Edit::SetProjectFactory {
            project: other(),
            factory: factory(&["builder"], "", "amy"),
            fields: Vec::new(),
            keeps: KeptFactory::default(),
        },
        id(B),
    );
    copy.project_factory.remove(&portal().id);
    assert_ne!(copy.pool_stamp, held.pool_stamp);
    keep_family(&held, &mut copy, Family::Factory);
    assert_eq!(copy.factory, held.factory);
    assert_eq!(copy.pool_stamp, held.pool_stamp);
    assert_eq!(copy.project_factory, held.project_factory);
}

#[test]
fn only_an_edit_that_changes_the_held_director_is_not_sent_to_an_acting_machine_below_director_settings_since()
 {
    let (_dir, coordinator) = alone();
    lock(&coordinator.speaks).insert(id(B), BEFORE_DIRECTOR);
    let held = directed();
    let ask = |factory: ProjectFactory| {
        let edit = edit_of(factory);
        coordinator.uncarried(id(B), &edit, Held::of(&held, &edit))
    };
    assert_eq!(ask(paused("boss")), None);
    assert_eq!(ask(off("boss")), None);
    assert_eq!(ask(paused("newboss")), Some(BEFORE_DIRECTOR));
    assert_eq!(ask(paused("")), Some(BEFORE_DIRECTOR));
    lock(&coordinator.speaks).insert(id(B), DIRECTOR_SETTINGS_SINCE);
    assert_eq!(ask(paused("newboss")), None);
}

#[test]
fn the_held_director_of_another_project_does_not_count_as_kept() {
    let (_dir, coordinator) = alone();
    lock(&coordinator.speaks).insert(id(B), BEFORE_DIRECTOR);
    let held = directed();
    let edit = Edit::SetProjectFactory {
        project: project(8, "other").id,
        factory: paused("boss"),
        fields: Vec::new(),
        keeps: KeptFactory::default(),
    };
    assert_eq!(
        coordinator.uncarried(id(B), &edit, Held::of(&held, &edit)),
        Some(BEFORE_DIRECTOR)
    );
}

#[test]
fn a_save_that_keeps_the_held_director_held_back_by_an_older_acting_machine_is_the_plain_older_refusal()
 {
    let (_dir, coordinator) = alone();
    let held = directed();
    let edit = edit_of(paused("boss"));
    let plain = coordinator.held_back(&edit, id(B), MIN_PROTOCOL, false, Held::of(&held, &edit));
    assert!(
        matches!(plain, CoordinatorError::Older { acting, speaks } if acting == id(B) && speaks == MIN_PROTOCOL),
        "{plain:?}"
    );
    assert_eq!(
        passed_on_refusal_of(&edit, id(B), BEFORE_DIRECTOR, Held::of(&held, &edit)),
        passed_on_refusal(
            &SettingKey::ProjectFactory(portal().id),
            id(B),
            BEFORE_DIRECTOR
        )
    );
}

#[tokio::test]
async fn a_save_that_keeps_the_director_while_a_machine_below_director_settings_since_acts_is_sent_on()
 {
    for (forwarded, sent) in [(false, paused("boss")), (true, off("boss"))] {
        let (_dir, coordinator, _acting, mut there) = acting_peer(BEFORE_DIRECTOR).await;
        let from = forwarded.then(MachineId::random);
        if let Some(from) = from {
            lock(&coordinator.speaks).insert(from, DIRECTOR_SETTINGS_SINCE);
        }
        let running = Arc::clone(&coordinator);
        let edit = edit_of(sent.clone());
        let task = tokio::spawn(async move {
            running
                .edit_from(from, Instant::now(), EditId::random(), edit)
                .await
        });
        let until = Instant::now() + Duration::from_secs(5);
        let edit = loop {
            if let Some(edit) = sent_edits(&mut there).pop() {
                break edit;
            }
            assert!(
                !task.is_finished(),
                "{forwarded}: the save ended unsent: {:?}",
                task.await
            );
            assert!(Instant::now() < until, "{forwarded}: never sent on");
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        task.abort();
        let kept = Edit::SetProjectFactory {
            project: portal().id,
            factory: sent,
            fields: Vec::new(),
            keeps: KeptFactory {
                machines: forwarded,
                model: forwarded,
                effort: forwarded,
                builder: forwarded,
                follows: if forwarded {
                    Follows::ALL
                } else {
                    Follows::default()
                },
                ..KeptFactory::default()
            },
        };
        assert_eq!(edit, kept, "{forwarded}");
    }
}
