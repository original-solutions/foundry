use foundry_proto::factory::{FactorySettings, PoolMode};
use foundry_proto::messages::POOL_SINCE;

use super::*;

fn with_pool(pool: PoolMode, max_runs: u32) -> Edit {
    Edit::SetFactory {
        settings: FactorySettings {
            pool,
            max_runs,
            ..FactorySettings::default()
        },
    }
}

fn deferring() -> SharedSettings {
    numbered(&base(), &with_pool(PoolMode::DeferBulk, 3), id(A))
}

fn pool_of(settings: &SharedSettings) -> PoolMode {
    settings.factory.as_ref().unwrap().pool
}

fn refusal_text(acting: MachineId, speaks: u16) -> String {
    format!(
        "cannot pass the pool setting on to {acting}, the acting coordinator, which \
                 speaks protocol {speaks}: the pool setting needs protocol {POOL_SINCE}"
    )
}

#[test]
fn a_defer_bulk_edit_over_ignore_is_not_sent_to_an_acting_machine_below_pool_since() {
    let (_dir, coordinator) = alone();
    lock(&coordinator.speaks).insert(id(B), POOL_SINCE - 1);
    let held = PoolMode::Ignore;
    assert_eq!(
        coordinator.uncarried(id(B), &with_pool(PoolMode::DeferBulk, 3), held.into()),
        Some(POOL_SINCE - 1)
    );
    assert_eq!(
        coordinator.uncarried(id(B), &with_pool(PoolMode::Ignore, 3), held.into()),
        None
    );
    assert_eq!(
        coordinator.uncarried(id(B), &set_factory(5), held.into()),
        None
    );
    lock(&coordinator.speaks).insert(id(B), POOL_SINCE);
    assert_eq!(
        coordinator.uncarried(id(B), &with_pool(PoolMode::DeferBulk, 3), held.into()),
        None
    );
}

#[test]
fn turning_the_pool_off_is_not_sent_to_an_acting_machine_below_pool_since_but_keeping_it_is() {
    let (_dir, coordinator) = alone();
    lock(&coordinator.speaks).insert(id(B), POOL_SINCE - 1);
    let held = PoolMode::DeferBulk;
    assert_eq!(
        coordinator.uncarried(id(B), &with_pool(PoolMode::Ignore, 3), held.into()),
        Some(POOL_SINCE - 1)
    );
    assert_eq!(
        coordinator.uncarried(id(B), &with_pool(PoolMode::DeferBulk, 9), held.into()),
        None
    );
    lock(&coordinator.speaks).insert(id(B), POOL_SINCE);
    assert_eq!(
        coordinator.uncarried(id(B), &with_pool(PoolMode::Ignore, 3), held.into()),
        None
    );
}

#[test]
fn an_edit_that_changes_the_pool_held_back_is_refused_with_the_older_peer_text_forwarded_or_own() {
    let (_dir, coordinator) = alone();
    for (edit, held) in [
        (with_pool(PoolMode::DeferBulk, 3), PoolMode::Ignore),
        (with_pool(PoolMode::Ignore, 3), PoolMode::DeferBulk),
    ] {
        for forwarded in [true, false] {
            let error = coordinator.held_back(&edit, id(B), POOL_SINCE - 1, forwarded, held.into());
            let CoordinatorError::Refused { reason, field } = error else {
                panic!("{error:?}");
            };
            assert!(reason.starts_with(&coordinator.me.to_string()), "{reason}");
            assert!(
                reason.ends_with(&refusal_text(id(B), POOL_SINCE - 1)),
                "{reason}"
            );
            assert_eq!(field, None);
        }
    }
}

#[test]
fn an_edit_that_leaves_the_pool_as_it_is_is_held_back_by_nothing_the_pool_adds() {
    let (_dir, coordinator) = alone();
    for (edit, held) in [
        (with_pool(PoolMode::Ignore, 3), PoolMode::Ignore),
        (with_pool(PoolMode::DeferBulk, 9), PoolMode::DeferBulk),
    ] {
        let plain = coordinator.held_back(&edit, id(B), MIN_PROTOCOL, false, held.into());
        assert!(
            matches!(plain, CoordinatorError::Older { acting, speaks } if acting == id(B) && speaks == MIN_PROTOCOL),
            "{plain:?}"
        );
        assert_eq!(
            passed_on_refusal_of(&edit, id(B), MIN_PROTOCOL, held.into()),
            passed_on_refusal(&SettingKey::Factory, id(B), MIN_PROTOCOL)
        );
    }
}

#[test]
fn a_copy_from_a_peer_below_pool_since_that_differs_only_by_the_pool_merges_to_the_held_copy() {
    let mut held = deferring();
    let by = id(A);
    held.stamps.insert(
        StampKey::Overwritten(SettingKey::Factory),
        Stamp { seq: 2, by },
    );
    held.overwritten.insert(
        SettingKey::Factory,
        Overwritten {
            kept: Some(SettingValue::Factory(FactorySettings {
                pool: PoolMode::DeferBulk,
                ..FactorySettings::default()
            })),
            lost: Some(SettingValue::Factory(FactorySettings {
                pool: PoolMode::DeferBulk,
                max_runs: 9,
                ..FactorySettings::default()
            })),
            lost_stamp: Stamp { seq: 1, by },
        },
    );
    let copy = held.for_protocol(POOL_SINCE - 1);
    assert_eq!(pool_of(&copy), PoolMode::Ignore);
    assert_ne!(copy, held);
    let out = with_copy(&held, POOL_SINCE - 1, copy);
    assert_eq!(pool_of(&out), PoolMode::DeferBulk);
    assert_eq!(out, held);
}

#[test]
fn a_newer_factory_edit_numbered_by_a_peer_below_pool_since_keeps_the_held_pool() {
    let held = deferring();
    let older = numbered(&held.for_protocol(POOL_SINCE - 1), &set_factory(8), id(B));
    let out = with_copy(&held, POOL_SINCE - 1, older.clone());
    assert_eq!(out.factory.as_ref().unwrap().max_runs, 8);
    assert_eq!(pool_of(&out), PoolMode::DeferBulk);
    assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
    assert_eq!(out.seq, older.seq);
}

#[test]
fn a_copy_from_a_peer_at_pool_since_may_turn_the_pool_back_to_ignore() {
    let held = deferring();
    let back = numbered(&held, &with_pool(PoolMode::Ignore, 3), id(B));
    let out = with_copy(&held, POOL_SINCE, back);
    assert_eq!(pool_of(&out), PoolMode::Ignore);
}

fn relayed_through_an_older_machine(from: PoolMode, to: PoolMode) -> [PoolMode; 2] {
    let common = numbered(&base(), &with_pool(from, 3), id(A));
    let at_a = numbered(&common, &with_pool(to, 3), id(A));
    let at_b = at_a.for_protocol(POOL_SINCE - 1);
    let at_c = with_copy(&common, POOL_SINCE - 1, at_b);
    let at_c = with_copy(&at_c, POOL_SINCE, at_a.clone());
    let at_a = with_copy(&at_a, POOL_SINCE, at_c.clone());
    [pool_of(&at_a), pool_of(&at_c)]
}

#[test]
fn a_pool_turned_on_reaches_a_machine_that_took_it_through_an_older_peer_first() {
    assert_eq!(
        relayed_through_an_older_machine(PoolMode::Ignore, PoolMode::DeferBulk),
        [PoolMode::DeferBulk; 2]
    );
}

#[test]
fn a_pool_turned_off_reaches_a_machine_that_took_it_through_an_older_peer_first() {
    assert_eq!(
        relayed_through_an_older_machine(PoolMode::DeferBulk, PoolMode::Ignore),
        [PoolMode::Ignore; 2]
    );
}

#[test]
fn a_max_runs_edit_numbered_by_an_older_acting_peer_leaves_both_machines_on_the_newer_pool() {
    let stale = numbered(&base(), &with_pool(PoolMode::Ignore, 3), id(A));
    let current = numbered(&stale, &with_pool(PoolMode::DeferBulk, 3), id(A));
    let at_b = numbered(
        &current.for_protocol(POOL_SINCE - 1),
        &set_factory(8),
        id(B),
    );
    let at_c = with_copy(&stale, POOL_SINCE - 1, at_b.clone());
    let at_a = with_copy(&current, POOL_SINCE - 1, at_b);
    let a_takes_c = with_copy(&at_a, POOL_SINCE, at_c.clone());
    let c_takes_a = with_copy(&at_c, POOL_SINCE, at_a);
    for out in [a_takes_c, c_takes_a] {
        assert_eq!(pool_of(&out), PoolMode::DeferBulk);
        assert_eq!(out.factory.as_ref().unwrap().max_runs, 8);
    }
}

const C: u128 = 3;

fn at_pool_since(held: &SharedSettings, copy: &SharedSettings) -> SharedSettings {
    with_copy(held, POOL_SINCE, copy.clone())
}

#[test]
fn a_pool_turned_off_by_a_machine_whose_held_pool_is_stale_outranks_an_older_pool_stamp() {
    let common = numbered(&base(), &with_pool(PoolMode::Ignore, 3), id(A));
    let at_a = numbered(&common, &with_pool(PoolMode::DeferBulk, 3), id(A));
    let at_d = at_pool_since(&common, &at_a);
    let stale_c = numbered(&common, &set_project(7, "p"), id(C));
    let off = numbered(&stale_c, &with_pool(PoolMode::Ignore, 3), id(C));
    assert!(off.seq > at_a.seq);
    let c_takes_d = at_pool_since(&off, &at_d);
    let d_takes_c = at_pool_since(&at_d, &off);
    assert_eq!(pool_of(&c_takes_d), PoolMode::Ignore);
    assert_eq!(pool_of(&d_takes_c), PoolMode::Ignore);
}

fn overwritten_pools(out: &SharedSettings) -> (PoolMode, PoolMode) {
    let item = &out.overwritten[&SettingKey::Factory];
    let pool = |value: &Option<SettingValue>| match value {
        Some(SettingValue::Factory(factory)) => factory.pool,
        other => panic!("{other:?}"),
    };
    (pool(&item.kept), pool(&item.lost))
}

#[test]
fn concurrent_factory_saves_at_one_seq_merge_to_one_whole_value_pool_included() {
    let common = numbered(&base(), &with_pool(PoolMode::DeferBulk, 3), id(A));
    for (off_by, on_by) in [(C, A), (A, C)] {
        let off = numbered(&common, &with_pool(PoolMode::Ignore, 3), id(off_by));
        let on = numbered(&common, &with_pool(PoolMode::DeferBulk, 5), id(on_by));
        assert_eq!(off.seq, on.seq);
        let (winner, loser) = if on.pool_stamp > off.pool_stamp {
            (&on, &off)
        } else {
            (&off, &on)
        };
        for out in [at_pool_since(&on, &off), at_pool_since(&off, &on)] {
            assert_eq!(out.factory, winner.factory);
            assert_eq!(overwritten_pools(&out), (pool_of(winner), pool_of(loser)));
        }
    }
}

#[test]
fn a_lost_concurrent_pool_change_shows_as_overwritten_with_the_pool_its_person_chose() {
    let common = numbered(&base(), &with_pool(PoolMode::Ignore, 3), id(A));
    let on = numbered(&common, &with_pool(PoolMode::DeferBulk, 5), id(C));
    let off = numbered(&common, &with_pool(PoolMode::Ignore, 5), id(A));
    assert_eq!(on.seq, off.seq);
    let (winner, loser) = if on.pool_stamp > off.pool_stamp {
        (&on, &off)
    } else {
        (&off, &on)
    };
    assert_ne!(pool_of(winner), pool_of(loser));
    for out in [at_pool_since(&on, &off), at_pool_since(&off, &on)] {
        assert_eq!(pool_of(&out), pool_of(winner));
        assert_eq!(out.pool_stamp, winner.pool_stamp);
        assert_eq!(overwritten_pools(&out), (pool_of(winner), pool_of(loser)));
    }
}

fn older_numbered_and_pool_set(max_runs: u32) -> (SharedSettings, SharedSettings) {
    let common = numbered(&base(), &with_pool(PoolMode::Ignore, 3), id(C));
    let at_older = numbered(&common.for_protocol(POOL_SINCE - 1), &set_factory(8), id(A));
    let at_b = with_copy(&common, POOL_SINCE - 1, at_older);
    let at_c = numbered(&common, &with_pool(PoolMode::DeferBulk, max_runs), id(C));
    assert!(
        at_b.stamps[&StampKey::Setting(SettingKey::Factory)]
            > at_c.stamps[&StampKey::Setting(SettingKey::Factory)]
    );
    assert!(at_c.pool_stamp > at_b.pool_stamp);
    (at_b, at_c)
}

#[test]
fn an_overwritten_factory_keeps_the_pool_the_merge_holds_when_an_older_peer_numbered_the_value() {
    let (at_b, at_c) = older_numbered_and_pool_set(3);
    for out in [at_pool_since(&at_b, &at_c), at_pool_since(&at_c, &at_b)] {
        assert_eq!(pool_of(&out), PoolMode::DeferBulk);
        assert_eq!(out.factory.as_ref().unwrap().max_runs, 8);
        let item = &out.overwritten[&SettingKey::Factory];
        assert_eq!(item.kept, out.factory.clone().map(SettingValue::Factory));
        assert_eq!(
            overwritten_pools(&out),
            (PoolMode::DeferBulk, PoolMode::DeferBulk)
        );
    }
}

#[test]
fn a_value_lost_only_by_a_pool_the_merge_keeps_records_no_overwritten_factory() {
    let (at_b, at_c) = older_numbered_and_pool_set(8);
    for out in [at_pool_since(&at_b, &at_c), at_pool_since(&at_c, &at_b)] {
        assert_eq!(out.factory, at_c.factory);
        assert!(
            !out.overwritten.contains_key(&SettingKey::Factory),
            "{:?}",
            out.overwritten
        );
    }
}

#[test]
fn an_equal_stamp_merge_differing_only_by_a_guessed_pool_records_no_overwritten_factory() {
    let common = numbered(&base(), &with_pool(PoolMode::Ignore, 3), id(A));
    let at_a = numbered(&common, &with_pool(PoolMode::DeferBulk, 3), id(A));
    let at_b = at_a.for_protocol(POOL_SINCE - 1);
    let at_c = with_copy(&common, POOL_SINCE - 1, at_b);
    assert_ne!(at_c.factory, at_a.factory);
    for out in [at_pool_since(&at_c, &at_a), at_pool_since(&at_a, &at_c)] {
        assert!(
            !out.overwritten.contains_key(&SettingKey::Factory),
            "{:?}",
            out.overwritten
        );
        assert_eq!(pool_of(&out), PoolMode::DeferBulk);
    }
}

fn older_numbered_and_later_pool_set(max_runs: u32) -> (SharedSettings, SharedSettings) {
    let common = numbered(&base(), &with_pool(PoolMode::Ignore, 3), id(C));
    let at_older = numbered(&common.for_protocol(POOL_SINCE - 1), &set_factory(8), id(A));
    let at_b = with_copy(&common, POOL_SINCE - 1, at_older);
    let later = numbered(&common, &set_project(7, "p"), id(C));
    let at_c = numbered(&later, &with_pool(PoolMode::DeferBulk, max_runs), id(C));
    assert!(
        at_c.stamps[&StampKey::Setting(SettingKey::Factory)]
            > at_b.stamps[&StampKey::Setting(SettingKey::Factory)]
    );
    assert_eq!(pool_of(&at_b), PoolMode::Ignore);
    (at_b, at_c)
}

#[test]
fn an_older_numbered_value_that_loses_only_by_its_guessed_pool_records_no_overwritten_factory() {
    let (at_b, at_c) = older_numbered_and_later_pool_set(8);
    for out in [at_pool_since(&at_b, &at_c), at_pool_since(&at_c, &at_b)] {
        assert_eq!(out.factory, at_c.factory);
        assert!(
            !out.overwritten.contains_key(&SettingKey::Factory),
            "{:?}",
            out.overwritten
        );
    }
}

#[test]
fn an_older_numbered_value_that_loses_names_the_merges_pool_and_not_its_guessed_one() {
    let (at_b, at_c) = older_numbered_and_later_pool_set(5);
    for out in [at_pool_since(&at_b, &at_c), at_pool_since(&at_c, &at_b)] {
        assert_eq!(out.factory, at_c.factory);
        let item = &out.overwritten[&SettingKey::Factory];
        assert_eq!(
            item.lost_stamp,
            at_b.stamps[&StampKey::Setting(SettingKey::Factory)]
        );
        assert_eq!(
            overwritten_pools(&out),
            (PoolMode::DeferBulk, PoolMode::DeferBulk)
        );
    }
}

fn factory_item(kept_runs: u32, lost_runs: u32, lost_seq: u64) -> Overwritten {
    let factory = |max_runs| {
        Some(SettingValue::Factory(FactorySettings {
            max_runs,
            ..FactorySettings::default()
        }))
    };
    Overwritten {
        kept: factory(kept_runs),
        lost: factory(lost_runs),
        lost_stamp: Stamp {
            seq: lost_seq,
            by: id(B),
        },
    }
}

fn with_older_item(held: &SharedSettings, item: Overwritten) -> SharedSettings {
    let mut older = held.for_protocol(POOL_SINCE - 1);
    older.seq += 1;
    older.stamps.insert(
        StampKey::Overwritten(SettingKey::Factory),
        Stamp {
            seq: older.seq,
            by: id(B),
        },
    );
    older.overwritten.insert(SettingKey::Factory, item);
    older
}

#[test]
fn an_overwritten_factory_an_older_peer_recorded_names_the_held_pool_on_both_sides() {
    let held = deferring();
    let older = with_older_item(&held, factory_item(3, 9, 1));
    let out = with_copy(&held, POOL_SINCE - 1, older);
    assert_eq!(
        overwritten_pools(&out),
        (PoolMode::DeferBulk, PoolMode::DeferBulk)
    );
}

#[test]
fn an_older_peer_echoing_the_held_overwritten_factory_keeps_the_pool_its_person_lost() {
    let mut held = numbered(&base(), &with_pool(PoolMode::Ignore, 3), id(A));
    held.stamps.insert(
        StampKey::Overwritten(SettingKey::Factory),
        Stamp { seq: 1, by: id(A) },
    );
    let mut item = factory_item(3, 9, 1);
    if let Some(SettingValue::Factory(lost)) = &mut item.lost {
        lost.pool = PoolMode::DeferBulk;
    }
    held.overwritten.insert(SettingKey::Factory, item);
    let out = with_copy(&held, POOL_SINCE - 1, held.for_protocol(POOL_SINCE - 1));
    assert_eq!(
        overwritten_pools(&out),
        (PoolMode::Ignore, PoolMode::DeferBulk)
    );
    assert_eq!(out, held);
}

#[test]
fn an_older_peers_overwritten_factory_takes_no_pool_from_another_conflict_the_machine_holds() {
    let mut held = deferring();
    held.stamps.insert(
        StampKey::Overwritten(SettingKey::Factory),
        Stamp { seq: 1, by: id(A) },
    );
    let mut other = factory_item(3, 4, 1);
    for side in [&mut other.kept, &mut other.lost] {
        if let Some(SettingValue::Factory(factory)) = side {
            factory.pool = PoolMode::Ignore;
        }
    }
    held.overwritten.insert(SettingKey::Factory, other);
    let older = with_older_item(&held, factory_item(3, 9, 2));
    let out = with_copy(&held, POOL_SINCE - 1, older);
    assert_eq!(out.overwritten[&SettingKey::Factory].lost_stamp.seq, 2);
    assert_eq!(
        overwritten_pools(&out),
        (PoolMode::DeferBulk, PoolMode::DeferBulk)
    );
}

#[test]
fn a_numbered_set_factory_stamps_the_pool_whether_or_not_it_changes_it() {
    let held = deferring();
    for edit in [
        with_pool(PoolMode::DeferBulk, 9),
        with_pool(PoolMode::Ignore, 3),
    ] {
        let out = numbered(&held, &edit, id(C));
        assert_eq!(
            out.pool_stamp,
            Stamp {
                seq: out.seq,
                by: id(C)
            }
        );
    }
}

#[test]
fn a_numbered_edit_of_another_key_leaves_the_pool_stamp_as_it_was() {
    let held = deferring();
    let out = numbered(&held, &set_project(7, "p"), id(C));
    assert_ne!(out.seq, held.seq);
    assert_eq!(out.pool_stamp, held.pool_stamp);
}

#[test]
fn a_merge_takes_the_larger_pool_stamp_and_the_pool_of_the_copy_that_held_it() {
    let common = numbered(&base(), &with_pool(PoolMode::Ignore, 3), id(A));
    let older = numbered(&common, &with_pool(PoolMode::DeferBulk, 3), id(A));
    let newer = numbered(&older, &with_pool(PoolMode::Ignore, 3), id(B));
    assert!(newer.pool_stamp > older.pool_stamp);
    assert_ne!(pool_of(&older), pool_of(&newer));
    for out in [merge(&older, &newer), merge(&newer, &older)] {
        assert_eq!(out.pool_stamp, newer.pool_stamp);
        assert_eq!(pool_of(&out), pool_of(&newer));
    }
}

#[test]
fn a_newer_factory_stamp_from_a_peer_below_pool_since_leaves_the_held_pool_stamp() {
    let held = deferring();
    let older = numbered(&held.for_protocol(POOL_SINCE - 1), &set_factory(8), id(B));
    assert!(older.seq > held.seq);
    let out = with_copy(&held, POOL_SINCE - 1, older);
    assert_eq!(out.pool_stamp, held.pool_stamp);
    assert_eq!(pool_of(&out), PoolMode::DeferBulk);
}

#[test]
fn a_third_machine_that_held_the_old_pool_and_meets_only_the_relaying_one_takes_the_new_pool_and_its_stamp()
 {
    let common = numbered(&base(), &with_pool(PoolMode::Ignore, 3), id(A));
    let at_a = numbered(&common, &with_pool(PoolMode::DeferBulk, 3), id(A));
    let at_b = at_a.for_protocol(POOL_SINCE - 1);
    let at_c = with_copy(&common, POOL_SINCE - 1, at_b);
    let at_c = at_pool_since(&at_c, &at_a);
    let at_d = at_pool_since(&common, &at_c);
    let c_takes_d = at_pool_since(&at_c, &at_d);
    for out in [at_d, c_takes_d] {
        assert_eq!(pool_of(&out), PoolMode::DeferBulk);
        assert_eq!(out.pool_stamp, at_a.pool_stamp);
    }
}

async fn taken_from(speaks: u16, edit: Edit) -> SharedSettings {
    let (_dir, coordinator) = alone();
    let peer = MachineId::random();
    lock(&coordinator.speaks).insert(peer, speaks);
    let mut held = coordinator.held().await.unwrap();
    held.seq = 5;
    held.factory = Some(FactorySettings {
        pool: PoolMode::DeferBulk,
        ..FactorySettings::default()
    });
    lock(&coordinator.store).apply_settings(held).unwrap();
    coordinator
        .edit_from(Some(peer), Instant::now(), EditId::random(), edit)
        .await
        .unwrap();
    coordinator.held().await.unwrap()
}

#[tokio::test]
async fn a_factory_edit_taken_from_a_peer_below_pool_since_keeps_the_held_pool() {
    let out = taken_from(POOL_SINCE - 1, with_pool(PoolMode::Ignore, 7)).await;
    let factory = out.factory.unwrap();
    assert_eq!(factory.max_runs, 7);
    assert_eq!(factory.pool, PoolMode::DeferBulk);
}

#[tokio::test]
async fn a_factory_edit_taken_from_a_peer_at_pool_since_sets_what_it_says() {
    let out = taken_from(POOL_SINCE, with_pool(PoolMode::Ignore, 7)).await;
    let factory = out.factory.unwrap();
    assert_eq!(factory.max_runs, 7);
    assert_eq!(factory.pool, PoolMode::Ignore);
}
