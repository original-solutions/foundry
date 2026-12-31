use std::sync::atomic::{AtomicU64, Ordering};

use foundry_proto::ids::ScheduleId;
use foundry_proto::settings::{Hour, Minute, Schedule, When};

use super::*;

const NOW: u64 = 1_000_000;

struct FakeClock(AtomicU64);

impl FakeClock {
    fn at(now: u64) -> Arc<Self> {
        Arc::new(Self(AtomicU64::new(now)))
    }

    fn set(&self, now: u64) {
        self.0.store(now, Ordering::SeqCst);
    }
}

impl WallClock for FakeClock {
    fn now(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

fn sid(n: u128) -> ScheduleId {
    ScheduleId(uuid::Uuid::from_u128(n))
}

fn sched(n: u128, p: u128, name: &str) -> Schedule {
    Schedule {
        id: sid(n),
        project: project(p, "").id,
        base: Some("main".into()),
        name: name.into(),
        model: "opus".into(),
        prompt: "Triage the new issues.".into(),
        when: When::Day {
            hour: Hour::new(9).unwrap(),
            minute: Minute::new(0).unwrap(),
        },
        zone: "Australia/Brisbane".into(),
        paused: false,
        armed: EpochMs(100),
        fired: Some(EpochMs(200)),
        effort: None,
        limit_minutes: None,
        on_limit: None,
        limit_stamp: Stamp::NONE,
    }
}

fn create(schedule: Schedule) -> Edit {
    Edit::CreateSchedule { schedule }
}

fn pause(n: u128, paused: bool) -> Edit {
    Edit::PauseSchedule { id: sid(n), paused }
}

fn fired(n: u128, slot: u64) -> Edit {
    Edit::ScheduleFired {
        id: sid(n),
        slot: EpochMs(slot),
    }
}

fn remove(n: u128) -> Edit {
    Edit::RemoveSchedule { id: sid(n) }
}

fn key(n: u128) -> SettingKey {
    SettingKey::Schedule(sid(n))
}

fn holding(schedules: &[Schedule]) -> SharedSettings {
    let mut held = base();
    held.projects = vec![project(1, "portal")];
    for schedule in schedules {
        held.schedules.insert(schedule.id, schedule.clone());
        held.stamps.insert(
            StampKey::Setting(SettingKey::Schedule(schedule.id)),
            Stamp { seq: 1, by: id(A) },
        );
    }
    held
}

fn facts(protocols: &[(u128, u16)]) -> Facts {
    Facts {
        me: id(A),
        protocols: protocols.iter().map(|(n, p)| (id(*n), *p)).collect(),
        now: NOW,
        vims: None,
        sender_speaks: None,
    }
}

fn all_at_the_floor() -> Facts {
    facts(&[(A, MIN_PROTOCOL), (B, MIN_PROTOCOL)])
}

fn judged(held: &SharedSettings, edit: &Edit, facts: &Facts) -> Result<Edit, String> {
    let (_dir, coordinator) = alone();
    let store = lock(&coordinator.store);
    match breaks(&store, held, edit, facts).unwrap() {
        Verdict::Holds(edit) => Ok(edit),
        Verdict::Breaks(refusal) => Err(refusal.why),
        Verdict::Ask(_) => panic!("asked Vims about a schedule"),
        Verdict::Removes { .. } => panic!("took an account out of disabled for a schedule"),
    }
}

fn made(held: &SharedSettings, edit: &Edit) -> Schedule {
    match judged(held, edit, &all_at_the_floor()) {
        Ok(Edit::CreateSchedule { schedule }) => schedule,
        other => panic!("not rewritten to a create: {other:?}"),
    }
}

#[test]
fn a_schedule_for_a_project_this_copy_does_not_hold_is_refused() {
    let held = holding(&[]);
    let why = judged(&held, &create(sched(1, 9, "daily")), &all_at_the_floor()).unwrap_err();
    assert!(why.contains("project"), "{why}");
}

#[test]
fn a_create_is_refused_when_this_copy_holds_a_stamp_for_the_id_live_or_removed() {
    let mut held = holding(&[sched(1, 1, "daily")]);
    let again = create(sched(1, 1, "other"));
    assert!(judged(&held, &again, &all_at_the_floor()).is_err(), "live");
    held.schedules.clear();
    assert!(held.stamps.contains_key(&StampKey::Setting(key(1))));
    let why = judged(&held, &again, &all_at_the_floor()).unwrap_err();
    assert!(why.contains("schedule"), "{why}");
}

#[test]
fn a_create_is_refused_when_another_schedule_of_the_project_has_a_name_equal_under_fold() {
    let held = holding(&[sched(1, 1, "Fix")]);
    for name in ["fix", "FIX", "Fix"] {
        let why = judged(&held, &create(sched(2, 1, name)), &all_at_the_floor()).unwrap_err();
        assert!(why.contains("name"), "{name}: {why}");
    }
    let held = holding(&[sched(1, 1, "weiss")]);
    assert!(
        judged(
            &held,
            &create(sched(2, 1, "wei\u{df}")),
            &all_at_the_floor()
        )
        .is_err()
    );
}

#[test]
fn the_same_name_in_another_project_or_another_name_in_one_is_accepted() {
    let mut held = holding(&[sched(1, 1, "daily")]);
    held.projects.push(project(2, "other"));
    assert!(judged(&held, &create(sched(2, 2, "daily")), &all_at_the_floor()).is_ok());
    assert!(judged(&held, &create(sched(3, 1, "weekly")), &all_at_the_floor()).is_ok());
}

#[test]
fn fold_is_the_workspaces_fold() {
    assert_eq!(fold("Fix"), fold("fix"));
    assert_eq!(fold("wei\u{df}"), fold("WEISS"));
    assert_eq!(fold("\u{3c2}"), fold("\u{3c3}"));
    assert_ne!(fold("fix"), fold("fixx"));
}

#[test]
fn an_accepted_create_sets_armed_fired_and_paused_whatever_the_request_carried() {
    let held = holding(&[]);
    let mut asked = sched(1, 1, "daily");
    asked.armed = EpochMs(5);
    asked.fired = Some(EpochMs(3));
    asked.paused = true;
    let made = made(&held, &create(asked.clone()));
    assert_eq!(made.armed, EpochMs(NOW));
    assert_eq!(made.fired, None);
    assert!(!made.paused);
    assert_eq!(
        made,
        Schedule {
            armed: EpochMs(NOW),
            fired: None,
            paused: false,
            ..asked
        }
    );
}

#[test]
fn a_create_holds_with_a_listed_peer_at_the_floor_or_unknown() {
    let held = holding(&[]);
    let edit = create(sched(1, 1, "daily"));
    for protocols in [all_at_the_floor(), facts(&[(A, MIN_PROTOCOL)]), facts(&[])] {
        assert!(judged(&held, &edit, &protocols).is_ok());
    }
}

#[test]
fn a_pause_of_a_schedule_this_copy_does_not_hold_is_refused() {
    let held = holding(&[]);
    assert!(judged(&held, &pause(1, true), &all_at_the_floor()).is_err());
}

#[test]
fn a_pause_keeps_every_held_field_but_paused_and_a_resume_also_re_arms() {
    let held = holding(&[sched(1, 1, "daily")]);
    let paused = made(&held, &pause(1, true));
    assert_eq!(
        paused,
        Schedule {
            paused: true,
            ..sched(1, 1, "daily")
        }
    );
    let held = holding(&[paused]);
    assert_eq!(made(&held, &pause(1, true)).armed, EpochMs(100));
    let resumed = made(&held, &pause(1, false));
    assert_eq!(
        resumed,
        Schedule {
            armed: EpochMs(NOW),
            paused: false,
            ..sched(1, 1, "daily")
        }
    );
    let held = holding(&[resumed]);
    assert_eq!(made(&held, &pause(1, false)).armed, EpochMs(NOW));
    let mut running = sched(1, 1, "daily");
    running.armed = EpochMs(7);
    assert_eq!(
        made(&holding(&[running]), &pause(1, false)).armed,
        EpochMs(7)
    );
}

#[test]
fn an_orphan_whose_project_was_removed_can_still_be_paused() {
    let mut held = holding(&[sched(1, 1, "daily")]);
    held.projects.clear();
    assert!(made(&held, &pause(1, true)).paused);
    let mut orphan = sched(1, 1, "daily");
    orphan.paused = true;
    let mut held = holding(&[orphan]);
    held.projects.clear();
    assert!(!made(&held, &pause(1, false)).paused);
}

fn refused(held: &SharedSettings, edit: Edit) -> String {
    judged(held, &edit, &all_at_the_floor()).unwrap_err()
}

#[test]
fn a_fired_edit_of_an_unknown_schedule_is_refused() {
    let held = holding(&[sched(1, 1, "daily")]);
    let why = refused(&held, fired(2, 300));
    assert!(why.contains("holds no schedule with that id"), "{why}");
}

#[test]
fn a_fired_edit_of_a_paused_schedule_is_refused() {
    let mut paused = sched(1, 1, "daily");
    paused.paused = true;
    let why = refused(&holding(&[paused]), fired(1, 300));
    assert!(why.contains("holds that schedule paused"), "{why}");
}

#[test]
fn a_fired_edit_of_a_schedule_whose_project_is_not_held_is_refused() {
    let mut orphaned = holding(&[sched(1, 1, "daily")]);
    orphaned.projects.clear();
    let why = refused(&orphaned, fired(1, 300));
    assert!(why.contains("holds no project for that schedule"), "{why}");
}

#[test]
fn a_fired_edit_at_or_before_fired_is_refused() {
    let held = holding(&[sched(1, 1, "daily")]);
    for slot in [200, 150] {
        let why = refused(&held, fired(1, slot));
        assert!(
            why.contains("holds that slot, or a later one, as fired"),
            "{slot}: {why}"
        );
    }
}

#[test]
fn a_fired_edit_at_or_before_armed_is_refused() {
    let mut fresh = sched(1, 1, "daily");
    fresh.fired = None;
    fresh.armed = EpochMs(100);
    let held = holding(&[fresh]);
    for slot in [100, 50] {
        let why = refused(&held, fired(1, slot));
        assert!(
            why.contains("that slot is not after the schedule was armed"),
            "{slot}: {why}"
        );
    }
}

#[test]
fn an_accepted_fired_edit_sets_fired_and_nothing_else() {
    let held = holding(&[sched(1, 1, "daily")]);
    assert_eq!(
        made(&held, &fired(1, 201)),
        Schedule {
            fired: Some(EpochMs(201)),
            ..sched(1, 1, "daily")
        }
    );
    let mut fresh = sched(1, 1, "daily");
    fresh.fired = None;
    assert_eq!(
        made(&holding(&[fresh.clone()]), &fired(1, 101)).fired,
        Some(EpochMs(101))
    );
}

#[test]
fn a_fired_edit_a_pause_and_a_remove_hold_with_a_listed_peer_at_the_floor_or_unknown() {
    let held = holding(&[sched(1, 1, "daily")]);
    for protocols in [facts(&[]), facts(&[(B, MIN_PROTOCOL)])] {
        assert!(judged(&held, &fired(1, 300), &protocols).is_ok());
        assert!(judged(&held, &pause(1, true), &protocols).is_ok());
        assert!(judged(&held, &remove(1), &protocols).is_ok());
    }
}

#[test]
fn a_remove_of_a_schedule_this_copy_does_not_hold_is_refused() {
    let held = holding(&[sched(1, 1, "daily")]);
    assert!(judged(&held, &remove(2), &all_at_the_floor()).is_err());
    assert_eq!(
        judged(&held, &remove(1), &all_at_the_floor()),
        Ok(remove(1))
    );
    let mut gone = held.clone();
    gone.schedules.clear();
    assert!(judged(&gone, &remove(1), &all_at_the_floor()).is_err());
}

fn clocked(clock: &Arc<FakeClock>) -> (tempfile::TempDir, Arc<Coordinator>) {
    let dir = tempfile::tempdir().unwrap();
    let me = MachineId::random();
    let store = Arc::new(Mutex::new(
        Store::open(dir.path().join("foundry.db")).unwrap(),
    ));
    let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
    let coordinator =
        Arc::new(Coordinator::new(me, store, peers).with_wall_clock(Arc::clone(clock) as _));
    lock(&coordinator.store)
        .apply_settings(SharedSettings {
            seq: 1,
            projects: vec![project(1, "portal")],
            ..SharedSettings::default()
        })
        .unwrap();
    (dir, coordinator)
}

#[tokio::test]
async fn every_refusal_reaches_the_caller_as_a_conflict() {
    let clock = FakeClock::at(NOW);
    let (_dir, coordinator) = clocked(&clock);
    for edit in [
        create(sched(1, 9, "daily")),
        pause(1, true),
        fired(1, 300),
        remove(1),
    ] {
        let why = conflict(coordinator.edit(edit).await);
        assert!(!why.is_empty());
    }
    assert!(coordinator.held().await.unwrap().schedules.is_empty());
}

#[tokio::test]
async fn the_coordinator_stamps_a_schedule_with_the_clock_it_was_given() {
    let clock = FakeClock::at(NOW);
    let (_dir, coordinator) = clocked(&clock);
    let mut asked = sched(1, 1, "daily");
    asked.armed = EpochMs(5);
    let stamp = coordinator.edit(create(asked)).await.unwrap();
    let held = coordinator.held().await.unwrap();
    assert_eq!(held.stamps[&StampKey::Setting(key(1))], stamp);
    assert_eq!(held.schedules[&sid(1)].armed, EpochMs(NOW));
    assert_eq!(held.schedules[&sid(1)].fired, None);
    assert_eq!(held.schedule_seen.get(&coordinator.me), Some(&stamp.seq));

    coordinator.edit(pause(1, true)).await.unwrap();
    clock.set(NOW + 50);
    coordinator.edit(pause(1, false)).await.unwrap();
    let held = coordinator.held().await.unwrap();
    assert_eq!(held.schedules[&sid(1)].armed, EpochMs(NOW + 50));
    assert!(!held.schedules[&sid(1)].paused);

    coordinator.edit(fired(1, NOW + 60)).await.unwrap();
    let held = coordinator.held().await.unwrap();
    assert_eq!(held.schedules[&sid(1)].fired, Some(EpochMs(NOW + 60)));
    assert_eq!(held.schedules[&sid(1)].armed, EpochMs(NOW + 50));
    conflict(coordinator.edit(fired(1, NOW + 60)).await);

    coordinator.edit(remove(1)).await.unwrap();
    let held = coordinator.held().await.unwrap();
    assert!(held.schedules.is_empty());
    assert!(held.stamps.contains_key(&StampKey::Setting(key(1))));
    conflict(coordinator.edit(create(sched(1, 1, "again"))).await);
}

#[tokio::test]
async fn a_fired_edit_is_numbered_while_a_listed_peers_protocol_is_unknown() {
    let clock = FakeClock::at(NOW);
    let (_dir, coordinator) = clocked(&clock);
    let mut held = holding(&[sched(1, 1, "daily")]);
    held.seq = 2;
    held.machines = vec![machine(5)];
    lock(&coordinator.store).apply_settings(held).unwrap();
    coordinator.edit(fired(1, 300)).await.unwrap();
    let held = coordinator.held().await.unwrap();
    assert_eq!(held.schedules[&sid(1)].fired, Some(EpochMs(300)));
}

#[test]
fn a_schedule_edit_is_numbered_and_raises_only_the_schedule_seen() {
    let held = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
    assert_eq!(held.schedules[&sid(1)], sched(1, 1, "daily"));
    assert_eq!(
        held.stamps[&StampKey::Setting(key(1))],
        Stamp { seq: 2, by: id(A) }
    );
    assert_eq!(*held.schedule_seen, [(id(A), 2)].into());
    assert!(held.host_seen.is_empty() && held.factory_seen.is_empty());
    let held = numbered(&held, &set_host(5), id(B));
    let held = numbered(&held, &remove(1), id(B));
    assert!(held.schedules.is_empty());
    assert_eq!(
        held.stamps[&StampKey::Setting(key(1))],
        Stamp { seq: 4, by: id(B) }
    );
    assert_eq!(*held.schedule_seen, [(id(A), 2), (id(B), 4)].into());
    assert_eq!(*held.host_seen, [(id(B), 3)].into());
}

#[test]
fn a_raw_pause_or_fired_edit_leaves_the_held_schedule_in_place_and_never_removes_it() {
    let held = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
    for edit in [pause(1, true), fired(1, 300)] {
        let after = numbered(&held, &edit, id(B));
        assert_eq!(after.schedules, held.schedules, "{edit:?}");
        assert_eq!(after.seq, held.seq + 1);
        assert_eq!(
            after.stamps[&StampKey::Setting(key(1))],
            Stamp { seq: 3, by: id(B) }
        );
    }
    for edit in [pause(2, true), fired(2, 300)] {
        let after = numbered(&held, &edit, id(B));
        assert_eq!(after.schedules, held.schedules);
        assert!(
            !after.stamps.contains_key(&StampKey::Setting(key(2))),
            "{edit:?} stamped a schedule not held: {:?}",
            after.stamps
        );
    }
}

fn split(held: &SharedSettings, a: &Edit, b: &Edit) -> (SharedSettings, SharedSettings) {
    (numbered(held, a, id(A)), numbered(held, b, id(B)))
}

#[test]
fn when_both_copies_hold_a_schedule_the_merged_fired_is_the_later_of_the_two() {
    let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
    let mut fire = sched(1, 1, "daily");
    fire.fired = Some(EpochMs(500));
    let mut stale_pause = sched(1, 1, "daily");
    stale_pause.paused = true;
    stale_pause.fired = Some(EpochMs(200));
    let (a, b) = split(&start, &create(stale_pause.clone()), &create(fire.clone()));
    let out = merged(&a, &b);
    assert_eq!(
        out.schedules[&sid(1)],
        Schedule {
            paused: true,
            fired: Some(EpochMs(500)),
            ..sched(1, 1, "daily")
        }
    );
    let mut early = sched(1, 1, "daily");
    early.fired = Some(EpochMs(250));
    let a = numbered(&start, &create(early), id(A));
    let b = numbered(&start, &create(stale_pause), id(B));
    let out = merged(&a, &b);
    assert_eq!(out.schedules[&sid(1)].fired, Some(EpochMs(250)));
    assert!(!out.schedules[&sid(1)].paused);
    let later = numbered(&a, &create(fire), id(A));
    assert_eq!(
        merged(&later, &b).schedules[&sid(1)].fired,
        Some(EpochMs(500))
    );
}

#[test]
fn a_side_that_never_fired_takes_the_fired_of_the_other_in_either_order() {
    let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
    let mut never = sched(1, 1, "daily");
    never.paused = true;
    never.fired = None;
    let mut fire = sched(1, 1, "daily");
    fire.fired = Some(EpochMs(500));
    let (a, b) = split(&start, &create(never.clone()), &create(fire.clone()));
    let out = merged(&a, &b);
    assert_eq!(out.schedules[&sid(1)].fired, Some(EpochMs(500)));
    assert!(out.schedules[&sid(1)].paused);
    let (a, b) = split(&start, &create(fire), &create(never));
    let out = merged(&a, &b);
    assert_eq!(out.schedules[&sid(1)].fired, Some(EpochMs(500)));
}

fn item_paused(settings: &SharedSettings) -> (bool, bool) {
    let item = &settings.overwritten[&key(1)];
    match (&item.kept, &item.lost) {
        (Some(SettingValue::Schedule(kept)), Some(SettingValue::Schedule(lost))) => {
            (kept.paused, lost.paused)
        }
        other => panic!("not two schedules: {other:?}"),
    }
}

#[test]
fn two_sides_that_differ_only_in_fired_raise_no_overwritten_item_in_either_order() {
    let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
    let mut d1 = sched(1, 1, "daily");
    d1.fired = Some(EpochMs(300));
    let mut d2 = sched(1, 1, "daily");
    d2.fired = Some(EpochMs(400));
    let a = numbered(
        &numbered(&start, &create(d1.clone()), id(A)),
        &create(d2.clone()),
        id(A),
    );
    let b = numbered(&start, &create(d1.clone()), id(B));
    let out = merged(&a, &b);
    assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
    assert_eq!(out.schedules[&sid(1)].fired, Some(EpochMs(400)));
    let a = numbered(&start, &create(d2), id(A));
    let b = numbered(
        &numbered(&start, &create(d1.clone()), id(B)),
        &create(d1),
        id(B),
    );
    let out = merged(&a, &b);
    assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
    assert_eq!(out.schedules[&sid(1)].fired, Some(EpochMs(400)));
}

const C: u128 = 3;

fn every_order(copies: [&SharedSettings; 3]) -> Vec<(String, SharedSettings)> {
    let mut results = Vec::new();
    for [x, y, z] in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let (cx, cy, cz) = (copies[x], copies[y], copies[z]);
        results.push((format!("({x} {y}) {z}"), merge(&merge(cx, cy), cz)));
        results.push((
            format!("({x} {z}) ({y} {z})"),
            merge(&merge(cx, cz), &merge(cy, cz)),
        ));
    }
    results
}

fn check_one_pause_two_fires(copies: [&SharedSettings; 3]) {
    let results = every_order(copies);
    let (_, first) = &results[0];
    let item_stamp = |settings: &SharedSettings| settings.stamps[&StampKey::Overwritten(key(1))];
    let highest = results.iter().map(|(_, r)| item_stamp(r)).max().unwrap();
    for (order, result) in &results {
        assert_eq!(
            result.schedules[&sid(1)],
            first.schedules[&sid(1)],
            "{order}"
        );
        assert_eq!(
            result.stamps[&StampKey::Setting(key(1))],
            first.stamps[&StampKey::Setting(key(1))],
            "{order}"
        );
        let (kept, lost) = item_paused(result);
        assert_ne!(kept, lost, "{order}: {:?}", result.overwritten);
    }
    for (o1, r1) in &results {
        for (o2, r2) in &results {
            let ab = merge(r1, r2);
            let ba = merge(r2, r1);
            assert!(
                same_settings(&ab, &ba),
                "{o1} then {o2}: {:?} against {:?}",
                ab.overwritten,
                ba.overwritten
            );
            let (kept, lost) = item_paused(&ab);
            assert_ne!(kept, lost, "{o1} then {o2}");
            let (s1, s2) = (item_stamp(r1), item_stamp(r2));
            if s1 < s2 {
                assert!(same_settings(&ab, r2), "{o1} then {o2}");
            }
            if s1 < highest && s2 < highest {
                assert!(item_stamp(&ab) < highest, "{o1} then {o2}");
            }
        }
    }
}

#[test]
fn three_sides_pause_fire_fire_reach_one_schedule_and_keep_the_pause_item_in_any_order() {
    let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
    let mut pause = sched(1, 1, "daily");
    pause.paused = true;
    let mut f300 = sched(1, 1, "daily");
    f300.fired = Some(EpochMs(300));
    let mut f400 = sched(1, 1, "daily");
    f400.fired = Some(EpochMs(400));
    let c = numbered(&start, &create(pause.clone()), id(C));
    let a = numbered(
        &numbered(&start, &create(f300.clone()), id(A)),
        &create(f300.clone()),
        id(A),
    );
    let b = numbered(&start, &create(f400.clone()), id(B));
    let b = numbered(
        &numbered(&b, &create(f400.clone()), id(B)),
        &create(f400.clone()),
        id(B),
    );
    check_one_pause_two_fires([&a, &b, &c]);
}

#[test]
fn three_sides_fire_fire_pause_reach_one_schedule_and_keep_the_pause_item_in_any_order() {
    let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
    let mut pause = sched(1, 1, "daily");
    pause.paused = true;
    pause.fired = Some(EpochMs(400));
    let mut f300 = sched(1, 1, "daily");
    f300.fired = Some(EpochMs(300));
    let mut f400 = sched(1, 1, "daily");
    f400.fired = Some(EpochMs(400));
    let a = numbered(&start, &create(f300), id(A));
    let b = numbered(
        &numbered(&start, &create(f400.clone()), id(B)),
        &create(f400.clone()),
        id(B),
    );
    let mut c = numbered(&start, &create(pause.clone()), id(C));
    c = numbered(
        &numbered(&c, &create(pause.clone()), id(C)),
        &create(pause.clone()),
        id(C),
    );
    check_one_pause_two_fires([&a, &b, &c]);
}

#[test]
fn three_sides_fire_once_fire_twice_and_a_stale_pause_reach_one_schedule_and_keep_the_pause_item_in_any_order()
 {
    let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
    let mut f400 = sched(1, 1, "daily");
    f400.fired = Some(EpochMs(400));
    let mut f300 = sched(1, 1, "daily");
    f300.fired = Some(EpochMs(300));
    let mut pause = sched(1, 1, "daily");
    pause.paused = true;
    let f = numbered(&start, &create(f400), id(B));
    let g = numbered(
        &numbered(&start, &create(f300.clone()), id(C)),
        &create(f300),
        id(C),
    );
    let x = numbered(
        &numbered(
            &numbered(&start, &create(pause.clone()), id(A)),
            &create(pause.clone()),
            id(A),
        ),
        &create(pause),
        id(A),
    );
    check_one_pause_two_fires([&f, &g, &x]);
    for (order, result) in every_order([&f, &g, &x]) {
        let schedule = &result.schedules[&sid(1)];
        assert_eq!(schedule.fired, Some(EpochMs(400)), "{order}");
        assert!(schedule.paused, "{order}");
    }
}

#[test]
fn two_resumes_that_differ_only_in_armed_raise_no_item_in_either_order() {
    let mut paused = sched(1, 1, "daily");
    paused.paused = true;
    let start = numbered(&holding(&[]), &create(paused), id(A));
    let mut r1 = sched(1, 1, "daily");
    r1.armed = EpochMs(1000);
    let mut r2 = sched(1, 1, "daily");
    r2.armed = EpochMs(2000);
    let (a, b) = split(&start, &create(r1), &create(r2));
    for out in [merged(&a, &b), merged(&b, &a)] {
        assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
    }
    let mut resume = sched(1, 1, "daily");
    resume.armed = EpochMs(1000);
    let mut fire = sched(1, 1, "daily");
    fire.fired = Some(EpochMs(500));
    for (resume_edits, fire_edits) in [(2, 1), (1, 2)] {
        let mut a = start.clone();
        for _ in 0..resume_edits {
            a = numbered(&a, &create(resume.clone()), id(A));
        }
        let mut b = start.clone();
        for _ in 0..fire_edits {
            b = numbered(&b, &create(fire.clone()), id(B));
        }
        for out in [merge(&a, &b), merge(&b, &a)] {
            assert!(
                out.overwritten.is_empty(),
                "{resume_edits} and {fire_edits}: {:?}",
                out.overwritten
            );
            assert_eq!(out.schedules[&sid(1)].fired, Some(EpochMs(500)));
        }
    }
    let mut pause = sched(1, 1, "daily");
    pause.paused = true;
    let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
    let (a, b) = split(&start, &create(pause), &create(fire));
    let out = merged(&a, &b);
    assert_eq!(out.overwritten.len(), 1, "{:?}", out.overwritten);
    let (kept, lost) = item_paused(&out);
    assert_ne!(kept, lost);
}

#[test]
fn three_sides_that_only_fire_reach_one_value_stamp_and_no_item_in_any_order() {
    let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
    let fire = |slot: u64| {
        let mut schedule = sched(1, 1, "daily");
        schedule.fired = Some(EpochMs(slot));
        create(schedule)
    };
    let a = numbered(&start, &fire(500), id(A));
    let mut b = start.clone();
    for _ in 0..3 {
        b = numbered(&b, &fire(300), id(B));
    }
    let mut c = start.clone();
    for _ in 0..2 {
        c = numbered(&c, &fire(400), id(C));
    }
    let results = every_order([&a, &b, &c]);
    let (_, first) = &results[0];
    for (order, result) in &results {
        assert_eq!(
            result.schedules[&sid(1)],
            first.schedules[&sid(1)],
            "{order}"
        );
        assert_eq!(
            result.stamps[&StampKey::Setting(key(1))],
            first.stamps[&StampKey::Setting(key(1))],
            "{order}"
        );
        assert_eq!(
            result.schedules[&sid(1)].fired,
            Some(EpochMs(500)),
            "{order}"
        );
        assert!(
            result.overwritten.is_empty(),
            "{order}: {:?}",
            result.overwritten
        );
    }
}

#[test]
fn a_pause_lost_to_a_fire_keeps_its_item_and_stamp_through_a_later_fire_only_split() {
    let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
    let mut pause = sched(1, 1, "daily");
    pause.paused = true;
    let mut f300 = sched(1, 1, "daily");
    f300.fired = Some(EpochMs(300));
    let paused = numbered(&start, &create(pause), id(C));
    let fired = numbered(
        &numbered(&start, &create(f300.clone()), id(A)),
        &create(f300),
        id(A),
    );
    let x = merged(&fired, &paused);
    assert_eq!(x.overwritten.len(), 1, "{:?}", x.overwritten);
    let (kept, lost) = item_paused(&x);
    assert_ne!(kept, lost);
    let fire = |slot: u64| {
        let mut schedule = sched(1, 1, "daily");
        schedule.fired = Some(EpochMs(slot));
        create(schedule)
    };
    let one = numbered(&x, &fire(400), id(A));
    let two = numbered(&x, &fire(500), id(B));
    for out in [merge(&one, &two), merge(&two, &one)] {
        assert_eq!(out.schedules[&sid(1)].fired, Some(EpochMs(500)));
        assert_eq!(out.overwritten[&key(1)], x.overwritten[&key(1)]);
        assert_eq!(
            out.stamps[&StampKey::Overwritten(key(1))],
            x.stamps[&StampKey::Overwritten(key(1))]
        );
    }
}

#[test]
fn a_dismissal_and_a_later_fire_reach_one_result_in_any_order() {
    let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
    let mut pause = sched(1, 1, "daily");
    pause.paused = true;
    let mut f300 = sched(1, 1, "daily");
    f300.fired = Some(EpochMs(300));
    let mut late = sched(1, 1, "daily");
    late.fired = Some(EpochMs(600));
    let paused = numbered(&start, &create(pause), id(C));
    let fired = numbered(
        &numbered(&start, &create(f300.clone()), id(A)),
        &create(f300),
        id(A),
    );
    let x1 = merged(&fired, &paused);
    assert_eq!(x1.overwritten.len(), 1);
    let x2 = numbered(&x1, &Edit::Dismiss { setting: key(1) }, id(A));
    assert!(x2.overwritten.is_empty());
    let mut b = numbered(&start, &create(late.clone()), id(B));
    for _ in 0..4 {
        b = numbered(&b, &create(late.clone()), id(B));
    }
    assert!(b.stamps[&StampKey::Setting(key(1))] > x2.stamps[&StampKey::Overwritten(key(1))]);
    let results = every_order([&x1, &x2, &b]);
    let (_, first) = &results[0];
    for (order, result) in &results {
        assert!(
            same_settings(result, first),
            "{order} gives {:?}, not {:?}",
            result.overwritten,
            first.overwritten
        );
        assert!(
            result.overwritten.is_empty(),
            "{order}: {:?}",
            result.overwritten
        );
        assert!(
            result.stamps.contains_key(&StampKey::Overwritten(key(1))),
            "{order}: the dismissal is gone"
        );
    }
}

#[test]
fn a_dismissal_and_a_later_resume_that_saw_the_pause_reach_one_result_in_any_order() {
    let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
    let mut pause = sched(1, 1, "daily");
    pause.paused = true;
    let mut f300 = sched(1, 1, "daily");
    f300.fired = Some(EpochMs(300));
    let mut resume = sched(1, 1, "daily");
    resume.fired = Some(EpochMs(500));
    let paused = numbered(&start, &create(pause), id(C));
    let fired = numbered(
        &numbered(&start, &create(f300.clone()), id(A)),
        &create(f300),
        id(A),
    );
    let x1 = merged(&fired, &paused);
    let x2 = numbered(&x1, &Edit::Dismiss { setting: key(1) }, id(A));
    let mut b = merged(&start, &paused);
    for _ in 0..5 {
        b = numbered(&b, &create(resume.clone()), id(B));
    }
    let results = every_order([&x1, &x2, &b]);
    let (_, first) = &results[0];
    for (order, result) in &results {
        assert!(
            same_settings(result, first),
            "{order} gives {:?}, not {:?}",
            result.overwritten,
            first.overwritten
        );
        assert!(
            result.overwritten.is_empty(),
            "{order}: {:?}",
            result.overwritten
        );
        assert!(
            result.stamps.contains_key(&StampKey::Overwritten(key(1))),
            "{order}: the dismissal is gone"
        );
    }
}

#[test]
fn a_dismissed_pause_lost_item_stays_dismissed_against_a_later_fire_or_resume_in_any_order() {
    let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
    let mut pause = sched(1, 1, "daily");
    pause.paused = true;
    let mut f300 = sched(1, 1, "daily");
    f300.fired = Some(EpochMs(300));
    let paused = numbered(&start, &create(pause), id(C));
    let fired = numbered(
        &numbered(&start, &create(f300.clone()), id(A)),
        &create(f300.clone()),
        id(A),
    );
    let x1 = merged(&fired, &paused);
    assert_eq!(x1.overwritten.len(), 1);
    let x2 = numbered(&x1, &Edit::Dismiss { setting: key(1) }, id(A));
    let dismissal = x2.stamps[&StampKey::Overwritten(key(1))];
    let mut fire = f300.clone();
    fire.fired = Some(EpochMs(600));
    let mut resume = f300.clone();
    resume.armed = EpochMs(900);
    let mut third = sched(1, 1, "daily");
    third.fired = Some(EpochMs(700));
    let t = numbered(&start, &create(third), id(4));
    for (what, later) in [("fire", fire), ("resume", resume)] {
        let y = numbered(
            &numbered(&x1, &create(later.clone()), id(B)),
            &create(later),
            id(B),
        );
        for out in [merge(&x2, &y), merge(&y, &x2)] {
            assert!(out.overwritten.is_empty(), "{what}: {:?}", out.overwritten);
            assert_eq!(
                out.stamps[&StampKey::Overwritten(key(1))],
                dismissal,
                "{what}"
            );
        }
        for (order, out) in every_order([&x2, &y, &t]) {
            assert!(
                out.overwritten.is_empty(),
                "{what} {order}: {:?}",
                out.overwritten
            );
            assert_eq!(
                out.stamps[&StampKey::Overwritten(key(1))],
                dismissal,
                "{what} {order}"
            );
        }
    }
}

#[test]
fn a_removal_against_a_concurrent_live_edit_of_a_schedule_raises_an_item() {
    let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
    let mut fire = sched(1, 1, "daily");
    fire.fired = Some(EpochMs(500));
    let mut pause = sched(1, 1, "daily");
    pause.paused = true;
    for live in [fire, pause] {
        let removed = numbered(&start, &remove(1), id(A));
        let edited = numbered(&start, &create(live.clone()), id(B));
        for out in [merge(&removed, &edited), merge(&edited, &removed)] {
            assert!(out.schedules.is_empty(), "{out:?}");
            assert_eq!(out.overwritten.len(), 1, "{:?}", out.overwritten);
            let item = &out.overwritten[&key(1)];
            assert_eq!(item.kept, None);
            assert!(
                matches!(&item.lost, Some(SettingValue::Schedule(lost)) if lost.paused == live.paused && lost.fired == live.fired),
                "{:?}",
                item.lost
            );
        }
    }
}

#[test]
fn a_merge_that_takes_the_later_fired_from_the_losing_side_takes_a_new_number() {
    let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
    let mut fire = sched(1, 1, "daily");
    fire.fired = Some(EpochMs(500));
    let mut pause = sched(1, 1, "daily");
    pause.paused = true;
    let (a, b) = split(&start, &create(pause), &create(fire));
    let out = merge(&a, &b);
    assert!(out.seq > a.seq.max(b.seq), "{}", out.seq);
    let item = &out.overwritten[&key(1)];
    assert!(matches!(&item.kept, Some(SettingValue::Schedule(s)) if s.paused));
    assert!(matches!(&item.lost, Some(SettingValue::Schedule(s)) if !s.paused));
}

#[test]
fn a_removed_schedule_stays_removed_whatever_the_stamps() {
    let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
    let removed = numbered(&start, &remove(1), id(A));
    let mut fire = sched(1, 1, "daily");
    fire.fired = Some(EpochMs(500));
    let far = numbered(&start, &create(fire.clone()), id(B));
    let far = numbered(&far, &create(fire), id(B));
    assert!(far.stamps[&StampKey::Setting(key(1))] > removed.stamps[&StampKey::Setting(key(1))]);
    let out = merged(&removed, &far);
    assert!(out.schedules.is_empty(), "{out:?}");
    assert_eq!(
        out.stamps[&StampKey::Setting(key(1))],
        removed.stamps[&StampKey::Setting(key(1))]
    );
    let far = numbered(&start, &fired(1, 500), id(B));
    assert!(merged(&removed, &far).schedules.is_empty());
}

#[test]
fn two_removals_keep_the_higher_stamp() {
    let start = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
    let a = numbered(&start, &remove(1), id(A));
    let b = numbered(&numbered(&start, &set_host(1), id(B)), &remove(1), id(B));
    let out = merged(&a, &b);
    assert!(out.schedules.is_empty());
    assert_eq!(
        out.stamps[&StampKey::Setting(key(1))],
        Stamp { seq: 4, by: id(B) }
    );
}

#[test]
fn a_schedule_key_is_judged_by_the_schedule_seen_and_not_by_the_other_seen_maps() {
    let side = |by: u128, name: &str| {
        let mut side = numbered(&holding(&[]), &create(sched(1, 1, name)), id(by));
        side.seen = [(id(A), 2), (id(B), 2)].into();
        *side.factory_seen = [(id(A), 2), (id(B), 2)].into();
        *side.host_seen = [(id(A), 2), (id(B), 2)].into();
        side
    };
    let (a, b) = (side(A, "one"), side(B, "two"));
    let out = merged(&a, &b);
    assert_eq!(
        out.overwritten,
        [(
            key(1),
            Overwritten {
                kept: Some(SettingValue::Schedule(sched(1, 1, "one"))),
                lost: Some(SettingValue::Schedule(sched(1, 1, "two"))),
                lost_stamp: Stamp { seq: 2, by: id(B) },
            }
        )]
        .into()
    );
    let mut covered = b.clone();
    covered.schedule_seen.insert(id(A), 2);
    assert!(merged(&a, &covered).overwritten.is_empty());
}

#[test]
fn a_copy_whose_schedule_seen_falls_short_of_its_stamps_keeps_its_number_on_a_merge() {
    let mut held = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
    held.schedule_seen.clear();
    let out = merge(&held, &holding(&[]));
    assert_eq!(out.seq, held.seq, "{out:?}");
    assert_eq!(*out.schedule_seen, [(id(A), 2)].into());
    let theirs = numbered(&holding(&[]), &set_project(9, "nine"), id(B));
    assert_eq!(merge(&held, &theirs).seq, held.seq + 1);
}

#[tokio::test]
async fn taking_a_copy_from_a_peer_at_the_floor_raises_the_schedule_seen() {
    let (_dir, coordinator) = alone();
    let held = numbered(&holding(&[]), &create(sched(1, 1, "daily")), id(A));
    lock(&coordinator.store)
        .apply_settings(held.clone())
        .unwrap();
    let mut theirs = numbered(&held, &set_project(9, "nine"), id(B));
    theirs.schedule_seen.insert(id(9), 40);

    coordinator
        .take_settings(id(B), MIN_PROTOCOL, theirs)
        .await
        .unwrap();
    let after = lock(&coordinator.store).settings().unwrap();
    assert_eq!(project_named(&after, 9).as_deref(), Some("nine"));
    assert_eq!(*after.schedule_seen, [(id(A), 2), (id(9), 40)].into());
}

#[test]
fn a_schedule_edit_is_sent_to_an_acting_machine_at_the_floor() {
    let (_dir, coordinator) = alone();
    let dismiss = Edit::Dismiss { setting: key(1) };
    lock(&coordinator.speaks).insert(id(B), MIN_PROTOCOL);
    for edit in [
        create(sched(1, 1, "daily")),
        pause(1, true),
        fired(1, 300),
        remove(1),
        dismiss,
    ] {
        assert_eq!(
            coordinator.uncarried(id(B), &edit, Default::default()),
            None,
            "{edit:?}"
        );
    }
}

#[test]
fn the_default_wall_clock_reads_the_system_time_in_milliseconds() {
    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let (_dir, coordinator) = alone();
    let now = coordinator.wall.now();
    assert!(now >= before && now < before + 60_000, "{now} vs {before}");
}
