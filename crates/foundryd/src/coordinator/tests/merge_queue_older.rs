use foundry_proto::factory::{MergeQueue, ProjectFactory, ProjectQueue};
use foundry_proto::messages::{
    ALLOWED_MACHINES_SINCE, DIRECTOR_SETTINGS_SINCE, QUEUE_RECORD_SINCE,
};

use super::director_login_older::{acting_peer, edit_of, factory, portal, sent_edits};
use super::*;

const BEFORE_QUEUE: u16 = QUEUE_RECORD_SINCE - 1;

fn queued(merge_queue: MergeQueue) -> ProjectFactory {
    ProjectFactory {
        merge_queue,
        release_manager: false,
        ..factory(&["builder"], "", "boss")
    }
}

fn chosen(factory: ProjectFactory) -> Edit {
    naming(
        &[ProjectFactory::MERGE_QUEUE, ProjectFactory::RELEASE_MANAGER],
        factory,
    )
}

fn naming(names: &[&str], factory: ProjectFactory) -> Edit {
    Edit::SetProjectFactory {
        project: portal().id,
        factory,
        fields: names.iter().map(|name| (*name).to_owned()).collect(),
        keeps: KeptFactory::default(),
    }
}

fn unqueued() -> ProjectFactory {
    factory(&["builder"], "", "boss")
}

fn paused(mut from: ProjectFactory) -> ProjectFactory {
    from.paused = true;
    from
}

fn off(mut from: ProjectFactory) -> ProjectFactory {
    from.on = false;
    from
}

fn queue_of(factory: &ProjectFactory) -> (MergeQueue, bool) {
    (factory.merge_queue, factory.release_manager)
}

fn at(settings: &SharedSettings) -> &ProjectFactory {
    &settings.project_factory[&portal().id]
}

fn stamp_of(settings: &SharedSettings) -> Stamp {
    settings.stamps[&StampKey::Setting(SettingKey::ProjectFactory(portal().id))]
}

fn in_queue() -> SharedSettings {
    numbered(&base(), &chosen(queued(MergeQueue::Press)), id(A))
}

fn queue_key() -> SettingKey {
    SettingKey::ProjectQueue(portal().id)
}

fn queue_stamp(settings: &SharedSettings) -> Stamp {
    let key = StampKey::Setting(queue_key());
    settings.stamps.get(&key).copied().unwrap_or(Stamp::NONE)
}

fn as_older(settings: &SharedSettings) -> SharedSettings {
    settings.for_protocol(BEFORE_QUEUE)
}

fn from_older(
    held: &SharedSettings,
    copy: SharedSettings,
) -> (SharedSettings, BTreeSet<SettingKey>) {
    let speaks = BTreeMap::from([(id(A), QUEUE_RECORD_SINCE), (id(B), BEFORE_QUEUE)]);
    with_copy_among(held, BEFORE_QUEUE, copy, &speaks)
}

#[tokio::test]
async fn a_factory_edit_from_a_peer_below_the_queue_keeps_the_held_queue_and_release_manager() {
    let sent = paused(unqueued());
    for (speaks, edit, expected) in [
        (
            Some(BEFORE_QUEUE),
            edit_of(sent.clone()),
            (MergeQueue::Press, false),
        ),
        (None, edit_of(sent.clone()), (MergeQueue::Press, false)),
        (
            Some(QUEUE_RECORD_SINCE),
            chosen(sent.clone()),
            (MergeQueue::Off, true),
        ),
        (None, chosen(sent), (MergeQueue::Off, true)),
    ] {
        let (_dir, coordinator) = alone_with(&[portal()]);
        coordinator
            .edit_from(
                None,
                Instant::now(),
                EditId::random(),
                chosen(queued(MergeQueue::Press)),
            )
            .await
            .unwrap();
        let peer = MachineId::random();
        if let Some(speaks) = speaks {
            lock(&coordinator.speaks).insert(peer, speaks);
        }
        coordinator
            .edit_from(Some(peer), Instant::now(), EditId::random(), edit)
            .await
            .unwrap();
        let stored = coordinator.held().await.unwrap();
        assert!(at(&stored).paused, "{speaks:?}");
        assert_eq!(queue_of(at(&stored)), expected, "{speaks:?}");
    }
}

#[tokio::test]
async fn a_save_that_changes_the_queue_or_the_release_manager_is_not_sent_to_an_older_acting_machine()
 {
    let unmanaged = ProjectFactory {
        release_manager: false,
        ..unqueued()
    };
    let on = ProjectFactory {
        merge_queue: MergeQueue::Auto,
        ..unqueued()
    };
    let on_with_another_director = ProjectFactory {
        director: "another-director".into(),
        ..on.clone()
    };
    for sent in [unmanaged, on, on_with_another_director] {
        let (_dir, coordinator, acting, mut there) = acting_peer(BEFORE_QUEUE).await;
        let made = coordinator
            .edit_from(None, Instant::now(), EditId::random(), chosen(sent))
            .await;
        let Err(CoordinatorError::Refused { reason, field }) = made else {
            panic!("{made:?}");
        };
        assert!(
            reason.ends_with(&format!(
                "cannot pass a project's merge queue settings on to {acting}, the acting \
                         coordinator, which speaks protocol {BEFORE_QUEUE}: the merge queue \
                         settings need protocol {QUEUE_RECORD_SINCE}"
            )),
            "{reason}"
        );
        assert_eq!(field, None);
        assert!(sent_edits(&mut there).is_empty());
    }
}

#[test]
fn a_save_that_leaves_the_queue_as_held_may_go_to_an_older_acting_machine() {
    let (_dir, coordinator) = alone();
    lock(&coordinator.speaks).insert(id(B), BEFORE_QUEUE);
    let held = in_queue();
    for (edit, uncarried) in [
        (chosen(paused(queued(MergeQueue::Press))), None),
        (edit_of(unqueued()), None),
        (chosen(unqueued()), Some(BEFORE_QUEUE)),
    ] {
        assert_eq!(
            coordinator.uncarried(id(B), &edit, Held::of(&held, &edit)),
            uncarried
        );
    }
    let new = chosen(unqueued());
    assert_eq!(
        coordinator.uncarried(id(B), &new, Held::of(&base(), &new)),
        None
    );
}

#[test]
fn a_copy_from_a_peer_below_the_allowed_machines_keeps_the_list_and_the_queue() {
    const BEFORE_ALLOWED: u16 = ALLOWED_MACHINES_SINCE - 1;
    let listed = ProjectFactory {
        machines: [id(A)].into(),
        ..queued(MergeQueue::Press)
    };
    let held = numbered(&base(), &chosen(listed.clone()), id(A));
    for (speak, machines) in [
        (BEFORE_ALLOWED, listed.machines.clone()),
        (ALLOWED_MACHINES_SINCE, BTreeSet::new()),
    ] {
        let mut sent = as_older(&held);
        for factory in sent.project_factory.values_mut() {
            factory.machines.clear();
        }
        let older = numbered(&sent, &edit_of(paused(unqueued())), id(B));
        let speaks = BTreeMap::from([(id(A), QUEUE_RECORD_SINCE), (id(B), speak)]);
        let (out, refused) = with_copy_among(&held, speak, older, &speaks);
        assert!(refused.is_empty(), "{speak}: {refused:?}");
        assert!(at(&out).paused, "{speak}");
        assert_eq!(at(&out).machines, machines, "{speak}");
        assert_eq!(queue_of(at(&out)), (MergeQueue::Press, false), "{speak}");
    }
}

#[test]
fn a_newer_save_an_older_peer_numbered_keeps_the_held_queue_and_release_manager() {
    let held = in_queue();
    let older = numbered(&as_older(&held), &edit_of(paused(unqueued())), id(B));
    let (out, refused) = from_older(&held, older.clone());
    assert!(refused.is_empty(), "{refused:?}");
    assert!(at(&out).paused);
    assert_eq!(queue_of(at(&out)), (MergeQueue::Press, false));
    assert_eq!(at(&out).director, "boss");
    assert_eq!(stamp_of(&out), stamp_of(&older));
}

#[test]
fn a_copy_from_a_peer_with_the_director_but_not_the_queue_sets_the_director_it_says() {
    let held = in_queue();
    let mut sent = unqueued();
    sent.director = "newboss".into();
    let (out, _) = from_older(&held, numbered(&as_older(&held), &edit_of(sent), id(B)));
    assert_eq!(at(&out).director, "newboss");
    assert_eq!(queue_of(at(&out)), (MergeQueue::Press, false));
}

#[test]
fn a_copy_from_a_peer_below_the_director_keeps_the_director_and_the_queue() {
    const BEFORE_DIRECTOR: u16 = DIRECTOR_SETTINGS_SINCE - 1;
    let held = in_queue();
    let mut sent = paused(unqueued());
    sent.director.clear();
    let older = numbered(&as_older(&held), &edit_of(sent), id(B));
    let speaks = BTreeMap::from([(id(B), BEFORE_DIRECTOR)]);
    let (out, _) = with_copy_among(&held, BEFORE_DIRECTOR, older, &speaks);
    assert!(at(&out).paused);
    assert_eq!(at(&out).director, "boss");
    assert_eq!(queue_of(at(&out)), (MergeQueue::Press, false));
}

#[test]
fn a_save_numbered_by_a_peer_at_the_queue_sets_the_queue_it_says() {
    let held = in_queue();
    let newer = numbered(&held, &chosen(unqueued()), id(B));
    let speaks = BTreeMap::from([(id(B), QUEUE_RECORD_SINCE)]);
    let (out, _) = with_copy_among(&held, QUEUE_RECORD_SINCE, newer, &speaks);
    assert_eq!(queue_of(at(&out)), (MergeQueue::Off, true));
}

#[test]
fn an_overwritten_factory_an_older_peer_recorded_leaves_the_held_queue() {
    let held = in_queue();
    let key = SettingKey::ProjectFactory(portal().id);
    let mut older = as_older(&held);
    older.seq = held.seq + 1;
    let by_older = Stamp {
        seq: older.seq,
        by: id(B),
    };
    older
        .stamps
        .insert(StampKey::Overwritten(key.clone()), by_older);
    older.overwritten.insert(
        key.clone(),
        Overwritten {
            kept: Some(SettingValue::ProjectFactory(paused(unqueued()))),
            lost: Some(SettingValue::ProjectFactory(off(unqueued()))),
            lost_stamp: by_older,
        },
    );
    older.seen.insert(id(B), older.seq);
    older.factory_seen.insert(id(B), older.seq);
    let (out, _) = from_older(&held, older);
    let item = &out.overwritten[&key];
    for side in [&item.kept, &item.lost] {
        let Some(SettingValue::ProjectFactory(side)) = side else {
            panic!("{item:?}");
        };
        assert_eq!(queue_of(side), (MergeQueue::Off, true));
    }
    assert_eq!(queue_of(at(&out)), (MergeQueue::Press, false));
    assert_eq!(queue_stamp(&out), queue_stamp(&held));
}

fn holding_an_item() -> SharedSettings {
    let mut held = in_queue();
    let by = id(A);
    held.stamps
        .insert(StampKey::Overwritten(queue_key()), Stamp { seq: 2, by });
    let sides = [queued(MergeQueue::Press), queued(MergeQueue::Auto)];
    let [kept, lost] = sides.map(|side| Some(SettingValue::ProjectQueue(side.queue())));
    let lost_stamp = Stamp { seq: 1, by };
    held.overwritten.insert(
        queue_key(),
        Overwritten {
            kept,
            lost,
            lost_stamp,
        },
    );
    held
}

#[test]
fn two_copies_that_have_seen_different_queue_choices_are_not_the_same() {
    let held = in_queue();
    let mut other_seen = held.clone();
    other_seen.queue_seen.insert(id(B), 3);
    assert!(!same_settings(&held, &other_seen));
    assert!(!same_settings(&other_seen, &held));
}

#[test]
fn an_overwritten_queue_held_here_stays_when_an_older_peer_sends_the_settings_back() {
    let held = holding_an_item();
    let (out, _) = from_older(&held, as_older(&held));
    assert_eq!(out, held);
}

#[test]
fn an_unseen_queue_change_behind_an_older_peer_is_taken_once_a_newer_one_sends_it() {
    let stale = in_queue();
    let changed = after(
        &stale,
        A,
        &[
            chosen(queued(MergeQueue::Auto)),
            edit_of(paused(unqueued())),
        ],
    );
    let (at_c, refused) = from_older(&stale, as_older(&changed));
    assert_eq!(refused, BTreeSet::new());
    assert_eq!(at(&at_c), &paused(queued(MergeQueue::Press)));
    assert_eq!(stamp_of(&at_c), stamp_of(&changed));
    assert_eq!(queue_stamp(&at_c), queue_stamp(&stale));
    for out in both_ways(&at_c, &changed) {
        assert_eq!(at(&out), &paused(queued(MergeQueue::Auto)));
        assert_eq!(out.overwritten, BTreeMap::new());
    }
}

fn item_queues(settings: &SharedSettings) -> [(MergeQueue, bool); 2] {
    let item = &settings.overwritten[&queue_key()];
    [&item.kept, &item.lost].map(|side| {
        let Some(SettingValue::ProjectQueue(side)) = side else {
            panic!("{item:?}");
        };
        (side.merge_queue, side.release_manager)
    })
}

fn once_updated(held: &SharedSettings, copy: SharedSettings) -> SharedSettings {
    let speaks = BTreeMap::from([(id(A), QUEUE_RECORD_SINCE), (id(B), QUEUE_RECORD_SINCE)]);
    let (out, refused) = with_copy_among(held, QUEUE_RECORD_SINCE, copy, &speaks);
    assert!(refused.is_empty(), "{refused:?}");
    out
}

#[test]
fn a_copy_an_updated_machine_stored_before_the_queue_keeps_the_queue_both_ways() {
    let only = |merge_queue, release_manager| ProjectFactory {
        merge_queue,
        release_manager,
        ..unqueued()
    };
    for set in [
        queued(MergeQueue::Press),
        only(MergeQueue::Auto, true),
        only(MergeQueue::Off, false),
    ] {
        let ours = numbered(&base(), &chosen(set.clone()), id(A));
        let stored = as_older(&ours);
        for out in [
            once_updated(&ours, stored.clone()),
            once_updated(&stored, ours.clone()),
        ] {
            assert_eq!(queue_of(at(&out)), queue_of(&set));
            assert_eq!(at(&out), at(&ours));
            assert_eq!(stamp_of(&out), stamp_of(&ours));
            assert_eq!(out.overwritten, BTreeMap::new());
        }
    }
}

#[test]
fn a_save_a_machine_numbered_before_it_was_updated_keeps_the_queue_both_ways() {
    let held = in_queue();
    let stored = numbered(&as_older(&held), &edit_of(paused(unqueued())), id(B));
    let (ours, _) = from_older(&held, stored.clone());
    for out in [
        once_updated(&ours, stored.clone()),
        once_updated(&stored, ours.clone()),
    ] {
        assert_eq!(queue_of(at(&out)), (MergeQueue::Press, false));
        assert_eq!(at(&out), &paused(at(&held).clone()));
        assert_eq!(stamp_of(&out), stamp_of(&stored));
        assert_eq!(out.overwritten, BTreeMap::new());
    }
}

#[test]
fn only_a_save_that_changes_the_queue_moves_its_stamp() {
    let save =
        |held: &SharedSettings, factory: ProjectFactory| numbered(held, &chosen(factory), id(A));
    let last = |settings: &SharedSettings| Stamp {
        seq: settings.seq,
        by: id(A),
    };
    let plain = save(&base(), unqueued());
    assert_eq!(queue_stamp(&plain), Stamp::NONE);
    let pressed = save(&plain, queued(MergeQueue::Press));
    let set = queue_stamp(&pressed);
    assert_eq!(set, last(&pressed));
    let toggled = save(&pressed, paused(queued(MergeQueue::Press)));
    assert_eq!(queue_stamp(&toggled), set);
    assert!(stamp_of(&toggled) > set);
    let managed = save(
        &toggled,
        ProjectFactory {
            release_manager: true,
            ..queued(MergeQueue::Press)
        },
    );
    assert_eq!(queue_stamp(&managed), last(&managed));
    let first = save(&base(), queued(MergeQueue::Auto));
    assert_eq!(queue_stamp(&first), last(&first));
}

#[test]
fn a_save_that_changes_only_the_queue_leaves_the_rest_of_the_project_unnumbered() {
    let held = numbered(&base(), &chosen(paused(unqueued())), id(B));
    let managed = ProjectFactory {
        release_manager: false,
        ..paused(unqueued())
    };
    for (names, sent) in [
        (
            vec![ProjectFactory::MERGE_QUEUE],
            paused(queued(MergeQueue::Auto)),
        ),
        (vec![ProjectFactory::RELEASE_MANAGER], managed),
    ] {
        let out = numbered(&held, &naming(&names, sent), id(A));
        assert_eq!(out.seq, held.seq + 1, "{names:?}");
        assert_eq!(stamp_of(&out), stamp_of(&held), "{names:?}");
        assert_eq!(out.factory_seen, held.factory_seen, "{names:?}");
        let made = Stamp {
            seq: out.seq,
            by: id(A),
        };
        assert_eq!(queue_stamp(&out), made, "{names:?}");
        assert_eq!(*out.queue_seen, BTreeMap::from([(id(A), out.seq)]));
        assert_eq!(out.seen.get(&id(A)), Some(&out.seq), "{names:?}");
    }
}

#[test]
fn a_save_that_changes_the_rest_or_nothing_numbers_the_rest_of_the_project() {
    let held = in_queue();
    let pressed = queued(MergeQueue::Press);
    for sent in [
        pressed.clone(),
        paused(pressed.clone()),
        other_logins(queued(MergeQueue::Auto)),
    ] {
        let out = numbered(&held, &chosen(sent.clone()), id(A));
        assert_eq!(at(&out), &sent);
        assert_eq!(stamp_of(&out).seq, out.seq, "{sent:?}");
        assert_eq!(out.factory_seen[&id(A)], out.seq, "{sent:?}");
    }
}

#[test]
fn a_later_queue_choice_keeps_what_another_machine_saved_in_a_split() {
    let start = numbered(&base(), &chosen(unqueued()), id(A));
    for rest in [
        paused(unqueued()),
        other_logins(unqueued()),
        off(unqueued()),
    ] {
        let at_b = after(&start, B, &[edit_of(rest.clone())]);
        let at_a = after(
            &start,
            A,
            &[
                set_factory(5),
                naming(&[ProjectFactory::MERGE_QUEUE], queued(MergeQueue::Auto)),
            ],
        );
        assert!(queue_stamp(&at_a) > stamp_of(&at_b));
        for out in both_ways(&at_a, &at_b) {
            let both = ProjectFactory {
                merge_queue: MergeQueue::Auto,
                ..rest.clone()
            };
            assert_eq!(at(&out), &both);
            assert_eq!(out.overwritten, BTreeMap::new());
        }
    }
}

#[test]
fn a_queue_a_peer_below_its_protocol_sends_is_not_taken() {
    let sent = numbered(&base(), &chosen(queued(MergeQueue::Auto)), id(B));
    let mut unstamped = sent.clone();
    unstamped.stamps.remove(&StampKey::Setting(queue_key()));
    unstamped.queue_seen.clear();
    for copy in [sent, unstamped] {
        let (out, refused) = from_older(&base(), copy.clone());
        assert_eq!(refused, BTreeSet::new());
        assert_eq!(at(&out), &unqueued());
        assert_eq!(queue_stamp(&out), Stamp::NONE);
        assert_eq!(*out.queue_seen, BTreeMap::new());

        let held = in_queue();
        let mut later = copy;
        later.seq = held.seq + 1;
        let (out, _) = from_older(&held, later);
        assert_eq!(queue_of(at(&out)), (MergeQueue::Press, false));
        assert_eq!(queue_stamp(&out), queue_stamp(&held));
        assert_eq!(out.queue_seen, held.queue_seen);
    }
}

#[test]
fn a_pause_saved_from_a_copy_without_the_latest_queue_chooses_no_queue() {
    let stale = in_queue();
    let held = numbered(&stale, &chosen(queued(MergeQueue::Auto)), id(A));
    let unstamped = as_older(&stale);
    let off = numbered(&held, &chosen(queued(MergeQueue::Off)), id(A));
    for sent in [at(&stale), at(&unstamped), at(&off)] {
        let out = numbered(&held, &edit_of(paused(sent.clone())), id(B));
        assert_eq!(at(&out), &paused(at(&held).clone()));
        assert!(stamp_of(&out) > stamp_of(&held));
        for met in [
            once_updated(&out, off.clone()),
            once_updated(&off, out.clone()),
        ] {
            assert_eq!(queue_of(at(&met)), (MergeQueue::Off, false));
        }
    }
}

#[test]
fn a_queue_setting_saved_from_a_stale_copy_sets_only_the_setting_it_names() {
    let stale = in_queue();
    let held = numbered(&stale, &chosen(queued(MergeQueue::Auto)), id(A));
    let sent = ProjectFactory {
        release_manager: true,
        ..at(&stale).clone()
    };
    for (names, queue) in [
        (
            vec![ProjectFactory::RELEASE_MANAGER],
            (MergeQueue::Auto, true),
        ),
        (
            vec![ProjectFactory::MERGE_QUEUE],
            (MergeQueue::Press, false),
        ),
        (vec!["paused", "not_heard_of"], (MergeQueue::Auto, false)),
    ] {
        let out = numbered(&held, &naming(&names, sent.clone()), id(B));
        assert_eq!(queue_of(at(&out)), queue, "{names:?}");
        let moved = queue_stamp(&out).seq == out.seq;
        assert_eq!(moved, queue != queue_of(at(&held)), "{names:?}");
    }
}

#[test]
fn a_save_numbered_before_an_update_that_first_meets_the_queue_after_it_keeps_the_queue() {
    let held = in_queue();
    let stored = numbered(&as_older(&held), &edit_of(paused(unqueued())), id(B));
    for out in [
        once_updated(&held, stored.clone()),
        once_updated(&stored, held.clone()),
    ] {
        assert!(at(&out).paused);
        assert_eq!(queue_of(at(&out)), (MergeQueue::Press, false));
        assert_eq!(stamp_of(&out), stamp_of(&stored));
        assert_eq!(out.overwritten, BTreeMap::new());
    }
}

#[test]
fn a_queue_changed_while_an_older_machine_saves_stays_changed_on_all_three_machines() {
    let set = |merge_queue, release_manager| ProjectFactory {
        merge_queue,
        release_manager,
        ..unqueued()
    };
    for (before, after) in [
        (set(MergeQueue::Auto, true), set(MergeQueue::Off, true)),
        (set(MergeQueue::Press, true), set(MergeQueue::Auto, true)),
        (set(MergeQueue::Off, false), set(MergeQueue::Off, true)),
        (set(MergeQueue::Off, true), set(MergeQueue::Press, false)),
    ] {
        let start = numbered(&base(), &chosen(before), id(A));
        let changed = numbered(&start, &chosen(after.clone()), id(A));
        let mut at_b = as_older(&start);
        for save in [unqueued(), paused(unqueued())] {
            at_b = numbered(&at_b, &edit_of(save), id(B));
        }
        assert!(stamp_of(&at_b) > stamp_of(&changed));
        let (at_a, _) = from_older(&changed, at_b.clone());
        let (at_c, _) = from_older(&start, at_b.clone());
        assert_eq!(stamp_of(&at_a), stamp_of(&at_c));
        for [first, second, third] in [
            [&at_a, &at_c, &at_b],
            [&at_a, &at_b, &at_c],
            [&at_b, &at_a, &at_c],
            [&at_b, &at_c, &at_a],
            [&at_c, &at_a, &at_b],
            [&at_c, &at_b, &at_a],
        ] {
            let out = once_updated(&once_updated(first, second.clone()), third.clone());
            assert!(at(&out).paused);
            assert_eq!(queue_of(at(&out)), queue_of(&after));
            assert_eq!(stamp_of(&out), stamp_of(&at_b));
        }
    }
}

#[test]
fn a_queue_set_on_each_side_of_a_split_keeps_the_later_and_shows_the_earlier() {
    let start = in_queue();
    let early = numbered(&start, &chosen(queued(MergeQueue::Auto)), id(A));
    let late = numbered(
        &numbered(&start, &edit_of(paused(queued(MergeQueue::Press))), id(B)),
        &chosen(queued(MergeQueue::Off)),
        id(B),
    );
    let mut resaved = early.clone();
    for _ in 0..2 {
        resaved = numbered(&resaved, &chosen(queued(MergeQueue::Auto)), id(A));
    }
    assert!(stamp_of(&resaved) > stamp_of(&late));
    for early in [early, resaved] {
        for out in [
            once_updated(&early, late.clone()),
            once_updated(&late, early.clone()),
        ] {
            assert_eq!(queue_of(at(&out)), (MergeQueue::Off, false));
            assert_eq!(
                item_queues(&out),
                [(MergeQueue::Off, false), (MergeQueue::Auto, false)]
            );
        }
    }
}

#[test]
fn a_queue_set_on_one_side_of_a_split_is_kept_and_overwrites_nothing() {
    let start = in_queue();
    for (chooser, pauser) in [(A, B), (B, A)] {
        let set = after(&start, chooser, &[chosen(queued(MergeQueue::Auto))]);
        let toggled = after(
            &start,
            pauser,
            &[edit_of(unqueued()), edit_of(paused(unqueued()))],
        );
        for out in both_ways(&set, &toggled) {
            assert_eq!(at(&out), &paused(queued(MergeQueue::Auto)));
            assert!(!out.overwritten.contains_key(&queue_key()), "{out:?}");
        }
    }
}

fn among(copies: [&SharedSettings; 3]) -> Vec<SharedSettings> {
    let mut merged = Vec::new();
    for [x, y, z] in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ]
    .map(|order| order.map(|at| copies[at]))
    {
        let meet = |a: &SharedSettings, b: &SharedSettings| once_updated(a, b.clone());
        merged.push(meet(&meet(x, y), z));
        merged.push(meet(z, &meet(x, y)));
        merged.push(meet(&meet(x, z), &meet(y, z)));
    }
    merged
}

#[test]
fn a_queue_choice_lost_to_a_machine_that_saw_a_later_save_shows_as_overwritten() {
    const C: u128 = 3;
    let start = numbered(&base(), &chosen(queued(MergeQueue::Auto)), id(A));
    let at_a = numbered(&start, &chosen(queued(MergeQueue::Off)), id(A));
    let mut at_b = start.clone();
    for save in [paused(queued(MergeQueue::Auto)), queued(MergeQueue::Auto)] {
        at_b = numbered(&at_b, &edit_of(save), id(B));
    }
    let first = once_updated(&at_a, at_b.clone());
    assert_eq!(queue_of(at(&first)), (MergeQueue::Off, false));
    assert_eq!(first.overwritten, BTreeMap::new());
    let at_c = numbered(
        &once_updated(&start, at_b.clone()),
        &chosen(queued(MergeQueue::Press)),
        id(C),
    );
    let shown = [(MergeQueue::Press, false), (MergeQueue::Off, false)];
    let mut outs = among([&at_a, &at_b, &at_c]);
    for (a, b) in [(&first, &at_c), (&at_c, &first)] {
        outs.push(once_updated(a, b.clone()));
    }
    for out in &outs {
        assert_eq!(queue_of(at(out)), shown[0]);
        assert_eq!(item_queues(out), shown);
        assert!(same_settings(out, &outs[0]), "{out:?}\n{:?}", outs[0]);
    }
}

#[test]
fn a_queue_split_three_ways_shows_the_replaced_choice_in_whatever_order_the_machines_meet() {
    const C: u128 = 3;
    let start = in_queue();
    let save = |factories: &[ProjectFactory], by| {
        factories.iter().fold(start.clone(), |held, factory| {
            numbered(&held, &chosen(factory.clone()), id(by))
        })
    };
    let press = queued(MergeQueue::Press);
    let at_a = save(&[queued(MergeQueue::Auto)], A);
    let at_b = save(&[paused(press.clone()), queued(MergeQueue::Off)], B);
    let at_c = save(
        &[paused(press.clone()), press.clone(), paused(press.clone())],
        C,
    );
    assert!(stamp_of(&at_a) < stamp_of(&at_b));
    assert!(stamp_of(&at_b) < stamp_of(&at_c));
    let outs = among([&at_a, &at_b, &at_c]);
    for out in &outs {
        assert!(at(out).paused);
        assert_eq!(queue_of(at(out)), (MergeQueue::Off, false));
        assert_eq!(
            item_queues(out),
            [(MergeQueue::Off, false), (MergeQueue::Auto, false)]
        );
        assert!(same_settings(out, &outs[0]), "{out:?}\n{:?}", outs[0]);
    }
}

#[test]
fn a_three_way_split_shows_the_latest_choice_replaced_and_no_queue_when_none_was() {
    const C: u128 = 3;
    let press = queued(MergeQueue::Press);
    let auto = queued(MergeQueue::Auto);
    let off = queued(MergeQueue::Off);
    let managed = ProjectFactory {
        release_manager: true,
        ..press.clone()
    };
    let pause = |held: &SharedSettings, by| {
        let mut next = at(held).clone();
        next.paused = !next.paused;
        numbered(held, &edit_of(next), by)
    };
    let save = |choices: &[Option<&ProjectFactory>], by| {
        choices.iter().fold(in_queue(), |held, choice| {
            let next = choice.map(|choice| ProjectFactory {
                paused: at(&held).paused,
                ..choice.clone()
            });
            match next {
                Some(next) => numbered(&held, &chosen(next), id(by)),
                None => pause(&held, id(by)),
            }
        })
    };
    let split = |a: &[_], b: &[_], c: &[_]| [save(a, A), save(b, B), save(c, C)];
    let cases = [
        (split(&[Some(&auto)], &[None], &[None, None]), &auto, None),
        (
            split(&[Some(&auto), None], &[None], &[None, None, None, None]),
            &auto,
            None,
        ),
        (
            split(&[Some(&auto)], &[Some(&auto), None], &[None, Some(&off)]),
            &off,
            Some(&auto),
        ),
        (
            split(&[Some(&press)], &[Some(&auto)], &[None, None, None]),
            &auto,
            None,
        ),
        (
            split(
                &[Some(&off)],
                &[None, Some(&auto)],
                &[None, None, Some(&managed)],
            ),
            &managed,
            Some(&auto),
        ),
    ];
    for (n, (copies, kept, lost)) in cases.into_iter().enumerate() {
        for out in among([&copies[0], &copies[1], &copies[2]]) {
            assert_eq!(queue_of(at(&out)), queue_of(kept), "case {n}");
            let shown = out
                .overwritten
                .contains_key(&queue_key())
                .then(|| item_queues(&out));
            let expected = lost.map(|lost| [kept, lost].map(queue_of));
            assert_eq!(shown, expected, "case {n}");
        }
    }
}

#[test]
fn a_replaced_choice_that_is_in_force_again_gives_way_to_one_that_is_not() {
    const C: u128 = 3;
    let choose = |held: &SharedSettings, queue, pauses: usize, by| {
        let held = (0..pauses).fold(held.clone(), |held, _| {
            let mut next = at(&held).clone();
            next.paused = !next.paused;
            numbered(&held, &edit_of(next), id(by))
        });
        numbered(&held, &chosen(queued(queue)), id(by))
    };
    let start = in_queue();
    let off = choose(&start, MergeQueue::Off, 0, A);
    let auto = choose(&start, MergeQueue::Auto, 1, B);
    let press = choose(
        &choose(&start, MergeQueue::Off, 1, C),
        MergeQueue::Press,
        1,
        C,
    );
    let again = choose(&press, MergeQueue::Auto, 0, C);
    let (now, was) = ((MergeQueue::Auto, false), (MergeQueue::Off, false));
    let one = once_updated(&auto, press.clone());
    assert_eq!(item_queues(&one), [(MergeQueue::Press, false), now]);
    let other = once_updated(&off, again);
    assert_eq!(item_queues(&other), [now, was]);
    for (a, b) in [(&one, &other), (&other, &one)] {
        assert_eq!(item_queues(&once_updated(a, b.clone())), [now, was]);
    }
}

#[test]
fn the_same_queue_set_on_each_side_of_a_split_overwrites_nothing() {
    let start = in_queue();
    let [one, other] = [A, B].map(|by| numbered(&start, &chosen(queued(MergeQueue::Auto)), id(by)));
    for out in [
        once_updated(&one, other.clone()),
        once_updated(&other, one.clone()),
    ] {
        assert_eq!(queue_of(at(&out)), (MergeQueue::Auto, false));
        assert_eq!(out.overwritten, BTreeMap::new());
    }
}

#[test]
fn a_copy_stored_before_the_director_and_the_queue_loses_only_the_director_and_says_so() {
    let ours = in_queue();
    let mut stored = as_older(&ours);
    for factory in stored.project_factory.values_mut() {
        factory.director.clear();
    }
    let key = SettingKey::ProjectFactory(portal().id);
    for out in [
        once_updated(&ours, stored.clone()),
        once_updated(&stored, ours.clone()),
    ] {
        assert_eq!(queue_of(at(&out)), (MergeQueue::Press, false));
        assert_eq!(out.overwritten.len(), 1);
        let item = &out.overwritten[&key];
        for (side, settings) in [(&item.kept, &out), (&item.lost, &ours)] {
            let whole = at(settings).clone();
            let shown = whole.with_queue(ProjectQueue::default());
            assert_eq!(side, &Some(SettingValue::ProjectFactory(shown)));
        }
    }
}

#[test]
fn an_overwritten_queue_stays_when_a_machine_that_stored_none_is_updated() {
    let ours = holding_an_item();
    for out in both_ways(&ours, &as_older(&ours)) {
        assert_eq!(out.overwritten, ours.overwritten);
        assert_eq!(at(&out), at(&ours));
    }
}

fn other_logins(mut from: ProjectFactory) -> ProjectFactory {
    from.logins = ["other".to_owned()].into();
    from
}

#[test]
fn a_lost_queue_and_lost_logins_show_apart_and_are_dismissed_apart() {
    let start = in_queue();
    let lost = other_logins(queued(MergeQueue::Auto));
    let at_a = after(&start, A, &[chosen(lost.clone())]);
    let at_b = after(
        &start,
        B,
        &[
            edit_of(unqueued()),
            edit_of(paused(unqueued())),
            chosen(paused(queued(MergeQueue::Off))),
        ],
    );
    let queues = [(MergeQueue::Off, false), (MergeQueue::Auto, false)];
    let factory_key = SettingKey::ProjectFactory(portal().id);
    for whole in both_ways(&at_a, &at_b) {
        assert_eq!(at(&whole), &paused(queued(MergeQueue::Off)));
        assert_eq!(lost_logins(&whole), Some(lost.logins.clone()));
        assert_eq!(item_queues(&whole), queues);
        assert_eq!(whole.overwritten.len(), 2);

        let logins_seen = numbered(&whole, &dismissing(), id(A));
        let queue_seen = numbered(
            &whole,
            &Edit::Dismiss {
                setting: queue_key(),
            },
            id(B),
        );
        for held in [&whole, &at_a, &at_b] {
            for out in both_ways(&logins_seen, held) {
                assert!(!out.overwritten.contains_key(&factory_key), "{out:?}");
                assert_eq!(lost_logins(&out), None);
                assert_eq!(item_queues(&out), queues);
            }
            for out in both_ways(&queue_seen, held) {
                assert!(!out.overwritten.contains_key(&queue_key()), "{out:?}");
                assert_eq!(lost_logins(&out), Some(lost.logins.clone()));
            }
        }
        for out in both_ways(&logins_seen, &queue_seen) {
            assert_eq!(out.overwritten, BTreeMap::new());
        }
    }
}

#[test]
fn a_change_an_older_peer_brings_from_an_unheard_author_leaves_the_held_queue() {
    let back = numbered(&in_queue(), &chosen(unqueued()), id(A));
    let plain = numbered(&base(), &edit_of(unqueued()), id(A));
    for held in [in_queue(), back, plain] {
        let sent = numbered(&held, &chosen(paused(queued(MergeQueue::Auto))), id(A));
        let (out, refused) =
            with_copy_among(&held, BEFORE_QUEUE, as_older(&sent), &BTreeMap::new());
        assert_eq!(refused, BTreeSet::new());
        assert_eq!(at(&out), &paused(at(&held).clone()));
        assert_eq!(stamp_of(&out), stamp_of(&sent));
        assert_eq!(queue_stamp(&out), queue_stamp(&held));
        for met in both_ways(&out, &sent) {
            assert_eq!(queue_of(at(&met)), (MergeQueue::Auto, false));
            assert_eq!(met.overwritten, BTreeMap::new());
        }
    }
}

#[test]
fn a_project_an_older_peer_has_not_met_keeps_its_queue_both_ways() {
    let held = in_queue();
    let speaks = BTreeMap::from([(id(A), QUEUE_RECORD_SINCE), (id(B), BEFORE_QUEUE)]);
    let (out, refused) = with_copy_among(&held, BEFORE_QUEUE, base(), &speaks);
    assert_eq!(refused, BTreeSet::new());
    assert_eq!(out, held);
    for out in both_ways(&held, &base()) {
        assert_eq!(out, held);
    }
}

fn after(start: &SharedSettings, by: u128, edits: &[Edit]) -> SharedSettings {
    edits
        .iter()
        .fold(start.clone(), |held, edit| numbered(&held, edit, id(by)))
}

fn both_ways(a: &SharedSettings, b: &SharedSettings) -> [SharedSettings; 2] {
    [once_updated(a, b.clone()), once_updated(b, a.clone())]
}

fn lost_logins(settings: &SharedSettings) -> Option<Vec<String>> {
    let item = settings
        .overwritten
        .get(&SettingKey::ProjectFactory(portal().id))?;
    let Some(SettingValue::ProjectFactory(lost)) = &item.lost else {
        panic!("{item:?}");
    };
    (lost.logins != at(settings).logins).then(|| lost.logins.clone())
}

fn dismissing() -> Edit {
    Edit::Dismiss {
        setting: SettingKey::ProjectFactory(portal().id),
    }
}

fn queue_choices(factory: &ProjectFactory, choices: &[MergeQueue]) -> Vec<Edit> {
    choices
        .iter()
        .map(|choice| {
            chosen(ProjectFactory {
                merge_queue: *choice,
                release_manager: false,
                ..factory.clone()
            })
        })
        .collect()
}

#[test]
fn a_queue_choice_an_older_relay_dropped_shows_as_overwritten_once_replaced() {
    const C: u128 = 3;
    let plain = numbered(&base(), &edit_of(unqueued()), id(A));
    let at_a = numbered(&plain, &chosen(queued(MergeQueue::Auto)), id(A));
    let (at_c, refused) = with_copy_among(&plain, BEFORE_QUEUE, as_older(&at_a), &BTreeMap::new());
    assert_eq!(refused, BTreeSet::new());
    let later = numbered(&at_c, &chosen(queued(MergeQueue::Press)), id(C));
    for out in both_ways(&later, &at_a) {
        assert_eq!(queue_of(at(&out)), (MergeQueue::Press, false));
        assert_eq!(out.overwritten.len(), 1);
        assert_eq!(
            item_queues(&out),
            [(MergeQueue::Press, false), (MergeQueue::Auto, false)]
        );
    }
}

#[test]
fn a_dismissed_loss_stays_dismissed_when_both_holders_meet_a_later_queue_choice() {
    const C: u128 = 3;
    let start = in_queue();
    let lost = other_logins(queued(MergeQueue::Off));
    let at_a = after(
        &start,
        A,
        &[chosen(queued(MergeQueue::Off)), edit_of(lost.clone())],
    );
    let at_b = after(
        &start,
        B,
        &[
            edit_of(unqueued()),
            edit_of(off(unqueued())),
            edit_of(paused(unqueued())),
        ],
    );
    let [met, other] = both_ways(&at_a, &at_b);
    assert_eq!(lost_logins(&met), Some(lost.logins.clone()));
    assert_eq!(lost_logins(&other), Some(lost.logins));
    let dismissed = numbered(&met, &dismissing(), id(A));
    let at_c = after(
        &once_updated(&start, at_b),
        C,
        &queue_choices(
            &paused(unqueued()),
            &[MergeQueue::Auto, MergeQueue::Press, MergeQueue::Auto],
        ),
    );
    for here in both_ways(&dismissed, &at_c) {
        for there in both_ways(&other, &at_c) {
            for out in both_ways(&here, &there) {
                assert_eq!(lost_logins(&out), None);
                assert_eq!(queue_of(at(&out)), (MergeQueue::Auto, false));
            }
        }
    }
}

#[test]
fn a_dismissed_loss_stays_dismissed_when_another_holder_met_a_later_lost_queue() {
    const C: u128 = 3;
    let start = in_queue();
    let lost = other_logins(queued(MergeQueue::Press));
    let at_b = after(&start, B, &[edit_of(unqueued()), edit_of(lost.clone())]);
    let at_a = after(
        &start,
        A,
        &[
            chosen(queued(MergeQueue::Off)),
            edit_of(off(unqueued())),
            edit_of(paused(unqueued())),
        ],
    );
    let met = once_updated(&at_a, at_b.clone());
    assert_eq!(lost_logins(&met), Some(lost.logins));
    let dismissed = numbered(&met, &dismissing(), id(A));
    for from in [&start, &at_b] {
        let mut pauses = vec![edit_of(paused(unqueued())); 3];
        pauses.extend(queue_choices(&paused(unqueued()), &[MergeQueue::Auto]));
        let at_c = after(from, C, &pauses);
        for joined in both_ways(&met, &at_c) {
            for out in both_ways(&joined, &dismissed) {
                assert_eq!(lost_logins(&out), None);
                assert_eq!(queue_of(at(&out)), (MergeQueue::Auto, false));
            }
        }
    }
}

#[test]
fn an_older_peer_that_knew_only_of_a_lost_queue_sends_back_no_dismissal_of_lost_logins() {
    const C: u128 = 3;
    let start = in_queue();
    let lost = other_logins(queued(MergeQueue::Press));
    let at_b = after(&start, B, &[edit_of(lost.clone())]);
    let at_a = after(
        &start,
        A,
        &[edit_of(unqueued()), chosen(queued(MergeQueue::Off))],
    );
    let at_c = after(
        &start,
        C,
        &[
            edit_of(unqueued()),
            edit_of(unqueued()),
            chosen(queued(MergeQueue::Auto)),
        ],
    );
    let speaks: BTreeMap<_, _> = [A, B, C].map(|by| (id(by), QUEUE_RECORD_SINCE)).into();
    for queues in both_ways(&at_a, &at_c) {
        for whole in both_ways(&queues, &at_b) {
            assert_eq!(lost_logins(&whole), Some(lost.logins.clone()));
            let (first, second) = (as_older(&queues), as_older(&whole));
            for met in both_ways(&first, &second) {
                let mut sent = as_older(&met);
                sent.seq += 1;
                let (out, _) = with_copy_among(&whole, BEFORE_QUEUE, sent, &speaks);
                assert_eq!(lost_logins(&out), Some(lost.logins.clone()));
                assert_eq!(queue_of(at(&out)), (MergeQueue::Auto, false));
            }
        }
    }
}

#[test]
fn a_later_save_from_an_updated_machine_that_turns_the_queue_off_turns_it_off() {
    let ours = in_queue();
    let later = numbered(&ours, &chosen(unqueued()), id(B));
    for out in [
        once_updated(&ours, later.clone()),
        once_updated(&later, ours.clone()),
    ] {
        assert_eq!(queue_of(at(&out)), (MergeQueue::Off, true));
        assert_eq!(out.overwritten, BTreeMap::new());
    }
}
