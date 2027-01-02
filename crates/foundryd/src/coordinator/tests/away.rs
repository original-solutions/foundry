use foundry_proto::ids::ScheduleId;
use foundry_proto::messages::AWAY_SINCE;
use foundry_proto::settings::{
    AwayKind, AwaySettings, Family, Hour, Minute, OnLimit, Schedule, When,
};

use super::*;

const BEFORE_AWAY: u16 = AWAY_SINCE - 1;
const C: u128 = 3;

type Limit = (Option<u32>, Option<OnLimit>);

const NONE: Limit = (None, None);
const HELD: Limit = (Some(45), Some(OnLimit::Notify));

fn sid(n: u128) -> ScheduleId {
    ScheduleId(uuid::Uuid::from_u128(n))
}

fn at(hour: u8) -> When {
    When::Day {
        hour: Hour::new(hour).unwrap(),
        minute: Minute::new(0).unwrap(),
    }
}

fn sched(n: u128, (limit_minutes, on_limit): Limit) -> Schedule {
    Schedule {
        id: sid(n),
        project: project(1, "").id,
        base: Some("main".into()),
        name: format!("daily {n}"),
        model: "opus".into(),
        prompt: "Triage the new issues.".into(),
        when: at(9),
        zone: "Australia/Brisbane".into(),
        paused: false,
        armed: EpochMs(100),
        fired: Some(EpochMs(200)),
        effort: None,
        limit_minutes,
        on_limit,
        limit_stamp: Stamp::NONE,
    }
}

fn limit_of(schedule: &Schedule) -> Limit {
    (schedule.limit_minutes, schedule.on_limit)
}

fn limit_in(value: &Option<SettingValue>) -> Limit {
    match value {
        Some(SettingValue::Schedule(schedule)) => limit_of(schedule),
        other => panic!("{other:?}"),
    }
}

fn create(n: u128, limit: Limit) -> Edit {
    Edit::CreateSchedule {
        schedule: sched(n, limit),
    }
}

fn change(n: u128, (limit_minutes, on_limit): Limit) -> Edit {
    Edit::ChangeSchedule {
        id: sid(n),
        model: "sonnet".into(),
        prompt: "Sweep the dependencies.".into(),
        when: at(9),
        effort: None,
        limit_minutes,
        on_limit,
    }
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

fn judged(held: &SharedSettings, edit: &Edit) -> Result<Schedule, String> {
    let (_dir, coordinator) = alone();
    let store = lock(&coordinator.store);
    let facts = Facts {
        me: id(A),
        protocols: [(id(A), AWAY_SINCE), (id(B), AWAY_SINCE)]
            .into_iter()
            .collect(),
        now: 1_000_000,
        vims: None,
        sender_speaks: None,
    };
    match breaks(&store, held, edit, &facts).unwrap() {
        Verdict::Holds(Edit::CreateSchedule { schedule }) => Ok(schedule),
        Verdict::Breaks(refusal) => Err(refusal.why),
        _ => panic!("neither a schedule nor a refusal for {edit:?}"),
    }
}

fn refusal_text(acting: MachineId, speaks: u16) -> String {
    format!(
        "cannot pass a schedule's time limit on to {acting}, the acting coordinator, \
                 which speaks protocol {speaks}: a schedule's time limit needs protocol \
                 {AWAY_SINCE}"
    )
}

#[test]
fn a_change_keeps_each_limit_field_it_does_not_carry() {
    let held = holding(&[sched(1, HELD)]);
    for (sent, kept) in [
        (NONE, HELD),
        ((Some(90), None), (Some(90), Some(OnLimit::Notify))),
        ((None, Some(OnLimit::Stop)), (Some(45), Some(OnLimit::Stop))),
        (
            (Some(90), Some(OnLimit::Stop)),
            (Some(90), Some(OnLimit::Stop)),
        ),
    ] {
        let out = judged(&held, &change(1, sent)).unwrap();
        assert_eq!(limit_of(&out), kept, "{sent:?}");
        assert_eq!(out.model, "sonnet");
    }
    let unset = holding(&[sched(1, NONE)]);
    let out = judged(&unset, &change(1, NONE)).unwrap();
    assert_eq!(limit_of(&out), NONE);
    assert_eq!(
        (out.limit_minutes(), out.on_limit()),
        (Schedule::DEFAULT_LIMIT_MINUTES, OnLimit::Stop)
    );
}

#[test]
fn a_limit_outside_1_to_1440_minutes_is_refused_and_the_ends_are_held() {
    let held = holding(&[sched(1, HELD)]);
    for minutes in [0, 1441, u32::MAX] {
        for edit in [
            create(2, (Some(minutes), None)),
            change(1, (Some(minutes), None)),
        ] {
            assert_eq!(
                judged(&held, &edit).unwrap_err(),
                "a schedule's limit is 1 to 1440 minutes",
                "{edit:?}"
            );
        }
    }
    for minutes in [1, 1440] {
        for edit in [
            create(2, (Some(minutes), None)),
            change(1, (Some(minutes), None)),
        ] {
            let out = judged(&held, &edit).unwrap();
            assert_eq!(out.limit_minutes, Some(minutes), "{edit:?}");
        }
    }
}

#[tokio::test]
async fn a_change_made_here_stores_the_limit_it_carries_and_keeps_it_after_a_plain_one() {
    let (_dir, coordinator) = alone_with(&[project(1, "portal")]);
    let stored = async || {
        let held = coordinator.held().await.unwrap();
        limit_of(&held.schedules[&sid(1)])
    };
    coordinator.edit(create(1, NONE)).await.unwrap();
    assert_eq!(stored().await, NONE);
    coordinator.edit(change(1, HELD)).await.unwrap();
    assert_eq!(stored().await, HELD);
    coordinator.edit(change(1, NONE)).await.unwrap();
    assert_eq!(stored().await, HELD);
}

#[test]
fn only_a_change_or_a_create_that_carries_a_limit_field_changes_the_limit() {
    for limit in [HELD, (Some(45), None), (None, Some(OnLimit::Stop))] {
        assert!(changes_schedule_limit(&change(1, limit)), "{limit:?}");
        assert!(changes_schedule_limit(&create(1, limit)), "{limit:?}");
    }
    assert!(!changes_schedule_limit(&change(1, NONE)));
    assert!(!changes_schedule_limit(&create(1, NONE)));
    assert!(!changes_schedule_limit(&Edit::PauseSchedule {
        id: sid(1),
        paused: true,
    }));
}

#[test]
fn only_a_machine_below_away_since_holds_back_an_edit_that_carries_a_limit() {
    let (_dir, coordinator) = alone();
    let held = holding(&[sched(1, NONE)]);
    for (edit, carries) in [
        (change(1, (Some(45), None)), true),
        (change(1, (None, Some(OnLimit::Notify))), true),
        (create(2, (Some(45), None)), true),
        (create(2, (None, Some(OnLimit::Notify))), true),
        (change(1, NONE), false),
        (create(2, NONE), false),
    ] {
        assert_eq!(
            held_back_for_schedule_limit(&edit, BEFORE_AWAY),
            carries,
            "{edit:?}"
        );
        assert!(!held_back_for_schedule_limit(&edit, AWAY_SINCE), "{edit:?}");
        lock(&coordinator.speaks).insert(id(B), BEFORE_AWAY);
        assert_eq!(
            coordinator.uncarried(id(B), &edit, Held::of(&held, &edit)),
            carries.then_some(BEFORE_AWAY),
            "{edit:?}"
        );
        lock(&coordinator.speaks).insert(id(B), AWAY_SINCE);
        assert_eq!(
            coordinator.uncarried(id(B), &edit, Held::of(&held, &edit)),
            None,
            "{edit:?}"
        );
    }
}

#[test]
fn an_edit_held_back_for_its_limit_is_refused_naming_away_since_forwarded_or_own() {
    let (_dir, coordinator) = alone();
    let held = holding(&[sched(1, NONE)]);
    for edit in [change(1, HELD), create(2, HELD)] {
        let at = Held::of(&held, &edit);
        for forwarded in [true, false] {
            let error = coordinator.held_back(&edit, id(B), BEFORE_AWAY, forwarded, at);
            let CoordinatorError::Refused { reason, field } = error else {
                panic!("{error:?}");
            };
            assert!(reason.starts_with(&coordinator.me.to_string()), "{reason}");
            assert!(
                reason.ends_with(&refusal_text(id(B), BEFORE_AWAY)),
                "{reason}"
            );
            assert_eq!(field, None);
        }
        assert_eq!(
            passed_on_refusal_of(&edit, id(B), BEFORE_AWAY, at),
            refusal_text(id(B), BEFORE_AWAY)
        );
    }
}

fn copy_changed(held: &SharedSettings, limit: Limit) -> SharedSettings {
    let mut copy = held.clone();
    let mut changed = sched(1, limit);
    changed.model = "sonnet".into();
    copy.schedules.insert(sid(1), changed);
    copy.seq = held.seq + 1;
    copy.stamps.insert(
        StampKey::Setting(SettingKey::Schedule(sid(1))),
        Stamp {
            seq: copy.seq,
            by: id(B),
        },
    );
    copy
}

fn with_item(mut settings: SharedSettings, by: u128, item: Overwritten) -> SharedSettings {
    settings
        .overwritten
        .insert(SettingKey::Schedule(sid(1)), item);
    settings.stamps.insert(
        StampKey::Overwritten(SettingKey::Schedule(sid(1))),
        Stamp {
            seq: settings.seq,
            by: id(by),
        },
    );
    settings
}

fn item(kept: Limit, lost: Limit) -> Overwritten {
    Overwritten {
        kept: Some(SettingValue::Schedule(sched(1, kept))),
        lost: Some(SettingValue::Schedule(sched(1, lost))),
        lost_stamp: Stamp { seq: 1, by: id(A) },
    }
}

#[test]
fn a_copy_from_below_away_since_keeps_the_held_limit_and_takes_the_rest() {
    let held = holding(&[sched(1, HELD)]);
    let mut copy = copy_changed(&held, NONE);
    copy.schedules.insert(sid(2), sched(2, NONE));
    copy.stamps.insert(
        StampKey::Setting(SettingKey::Schedule(sid(2))),
        Stamp {
            seq: copy.seq,
            by: id(B),
        },
    );
    let out = with_copy(&held, BEFORE_AWAY, copy);
    assert_eq!(out.schedules[&sid(1)].model, "sonnet");
    assert_eq!(limit_of(&out.schedules[&sid(1)]), HELD);
    assert_eq!(limit_of(&out.schedules[&sid(2)]), NONE);
}

#[test]
fn a_copy_from_away_since_sets_the_limit_it_holds() {
    let held = holding(&[sched(1, HELD)]);
    for limit in [NONE, (Some(90), Some(OnLimit::Stop))] {
        let out = with_copy(&held, AWAY_SINCE, copy_changed(&held, limit));
        assert_eq!(limit_of(&out.schedules[&sid(1)]), limit);
    }
}

#[test]
fn a_copy_from_below_away_since_keeps_the_held_limit_in_what_it_overwrote() {
    let held = holding(&[sched(1, HELD)]);
    let copy = with_item(copy_changed(&held, NONE), B, item(NONE, NONE));
    let out = with_copy(&held, BEFORE_AWAY, copy);
    let merged = &out.overwritten[&SettingKey::Schedule(sid(1))];
    assert_eq!(limit_in(&merged.kept), HELD);
    assert_eq!(limit_in(&merged.lost), HELD);
}

#[test]
fn a_copy_from_below_away_since_keeps_the_limits_of_the_overwritten_item_already_held() {
    let kept = (Some(60), None);
    let lost = (None, Some(OnLimit::Notify));
    let held = with_item(holding(&[sched(1, HELD)]), A, item(kept, lost));
    let copy = with_item(copy_changed(&held, NONE), B, item(NONE, NONE));
    let out = with_copy(&held, BEFORE_AWAY, copy);
    let merged = &out.overwritten[&SettingKey::Schedule(sid(1))];
    assert_eq!(limit_in(&merged.kept), kept);
    assert_eq!(limit_in(&merged.lost), lost);
    assert_eq!(limit_of(&out.schedules[&sid(1)]), HELD);
}

#[test]
fn a_copy_from_below_away_since_with_another_overwritten_item_takes_the_schedules_held_limit() {
    let already = item((Some(60), None), (None, Some(OnLimit::Notify)));
    let held = with_item(holding(&[sched(1, HELD)]), A, already);
    let another = Overwritten {
        lost_stamp: Stamp { seq: 1, by: id(B) },
        ..item(NONE, NONE)
    };
    let mut copy = with_item(copy_changed(&held, NONE), B, another.clone());
    copy.schedule_seen
        .extend([(id(A), held.seq), (id(B), copy.seq)]);
    let out = with_copy(&held, BEFORE_AWAY, copy);
    let merged = &out.overwritten[&SettingKey::Schedule(sid(1))];
    assert_eq!(merged.lost_stamp, another.lost_stamp);
    assert_eq!(limit_in(&merged.kept), HELD);
    assert_eq!(limit_in(&merged.lost), HELD);
}

#[test]
fn two_sides_that_differ_only_in_a_limit_field_raise_an_overwritten_item() {
    let start = holding(&[sched(1, NONE)]);
    for (one, other) in [
        ((Some(60), None), (Some(90), None)),
        ((None, Some(OnLimit::Notify)), (None, Some(OnLimit::Stop))),
    ] {
        let a = numbered(&start, &create(1, one), id(A));
        let b = numbered(&start, &create(1, other), id(B));
        let out = merged(&a, &b);
        let item = &out.overwritten[&SettingKey::Schedule(sid(1))];
        assert_eq!(
            [limit_in(&item.kept), limit_in(&item.lost)],
            [one, other],
            "{:?}",
            out.overwritten
        );
    }
}

fn limits_of(settings: &SharedSettings) -> (Limit, Stamp) {
    let schedule = &settings.schedules[&sid(1)];
    (limit_of(schedule), schedule.limit_stamp)
}

fn schedule_stamp(settings: &SharedSettings) -> Stamp {
    settings.stamps[&StampKey::Setting(SettingKey::Schedule(sid(1)))]
}

fn stored_by_an_older_build(settings: &SharedSettings) -> SharedSettings {
    let strip = |schedule: &mut Schedule| {
        schedule.limit_minutes = None;
        schedule.on_limit = None;
        schedule.limit_stamp = Stamp::NONE;
    };
    let mut out = settings.clone();
    out.schedules.values_mut().for_each(strip);
    for item in out.overwritten.values_mut() {
        for value in [&mut item.kept, &mut item.lost] {
            if let Some(SettingValue::Schedule(schedule)) = value {
                strip(schedule);
            }
        }
    }
    out
}

fn paused(settings: &SharedSettings) -> Edit {
    let mut schedule = settings.schedules[&sid(1)].clone();
    schedule.paused = !schedule.paused;
    Edit::CreateSchedule { schedule }
}

#[test]
fn only_an_edit_that_changes_the_limit_moves_its_stamp_whatever_stamp_it_carries() {
    let sent = Stamp { seq: 99, by: id(B) };
    let carrying = |limit| Edit::CreateSchedule {
        schedule: Schedule {
            limit_stamp: sent,
            ..sched(1, limit)
        },
    };
    let start = holding(&[]);
    let plain = numbered(&start, &carrying(NONE), id(A));
    assert_eq!(limits_of(&plain), (NONE, Stamp::NONE));
    let first = numbered(&start, &carrying(HELD), id(A));
    assert_eq!(limits_of(&first), (HELD, schedule_stamp(&first)));
    let same = numbered(&first, &carrying(HELD), id(B));
    assert_eq!(limits_of(&same), limits_of(&first));
    assert!(schedule_stamp(&same) > schedule_stamp(&first));
    let toggled = numbered(&first, &paused(&first), id(B));
    assert_eq!(limits_of(&toggled), limits_of(&first));
    for limit in [
        (Some(46), HELD.1),
        (HELD.0, Some(OnLimit::Stop)),
        (None, HELD.1),
        NONE,
    ] {
        let next = numbered(&first, &carrying(limit), id(B));
        assert_eq!(limits_of(&next), (limit, schedule_stamp(&next)));
    }
}

#[test]
fn a_machine_updated_past_away_since_takes_the_limits_it_stored_without() {
    let acting = numbered(&holding(&[]), &create(1, HELD), id(A));
    let updated = stored_by_an_older_build(&acting);
    assert_eq!(schedule_stamp(&updated), schedule_stamp(&acting));
    let out = merged(&acting, &updated);
    assert_eq!(limits_of(&out), limits_of(&acting));
    assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);

    let after = numbered(&updated, &paused(&updated), id(B));
    let out = merged(&acting, &after);
    assert_eq!(limits_of(&out), limits_of(&acting));
    assert!(out.schedules[&sid(1)].paused);
    assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
}

#[test]
fn a_limit_relayed_by_an_older_machine_before_its_own_copy_arrives_is_the_one_kept() {
    for held in [
        holding(&[]),
        numbered(&holding(&[]), &create(1, NONE), id(A)),
        numbered(&holding(&[]), &create(1, (Some(30), None)), id(A)),
    ] {
        let chosen = numbered(&held, &create(1, HELD), id(C));
        let relayed = with_copy(&held, BEFORE_AWAY, stored_by_an_older_build(&chosen));
        assert_eq!(schedule_stamp(&relayed), schedule_stamp(&chosen));
        let out = merged(&relayed, &chosen);
        assert_eq!(limits_of(&out), limits_of(&chosen));
        assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);

        let after = numbered(&relayed, &paused(&relayed), id(A));
        let out = merged(&after, &chosen);
        assert_eq!(limits_of(&out), limits_of(&chosen));
        assert!(out.schedules[&sid(1)].paused);
        assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
    }
}

#[test]
fn a_relayed_limit_is_not_what_an_edit_on_the_other_side_of_a_split_overwrote() {
    let held = numbered(&holding(&[]), &create(1, (Some(30), None)), id(A));
    let chosen = numbered(&held, &create(1, HELD), id(C));
    let relayed = with_copy(&held, BEFORE_AWAY, stored_by_an_older_build(&chosen));
    let same = |settings: &SharedSettings| Edit::CreateSchedule {
        schedule: settings.schedules[&sid(1)].clone(),
    };
    let here = numbered(&relayed, &same(&relayed), id(A));
    let there = numbered(&chosen, &same(&chosen), id(C));
    let out = merged(&here, &there);
    assert_eq!(limits_of(&out), limits_of(&chosen));
    assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);

    let there = numbered(&chosen, &paused(&chosen), id(C));
    let out = merged(&here, &there);
    let item = &out.overwritten[&SettingKey::Schedule(sid(1))];
    assert_eq!([limit_in(&item.kept), limit_in(&item.lost)], [HELD, HELD]);
}

#[test]
fn a_limit_chosen_on_each_side_of_a_split_leaves_the_earlier_one_in_the_overwritten_item() {
    let start = numbered(&holding(&[]), &create(1, NONE), id(A));
    let early = numbered(&start, &create(1, (Some(60), None)), id(A));
    let late = numbered(
        &numbered(&start, &set_project(9, "nine"), id(B)),
        &create(1, (Some(90), None)),
        id(B),
    );
    let mut resaved = early.clone();
    for _ in 0..2 {
        resaved = numbered(&resaved, &create(1, (Some(60), None)), id(A));
    }
    assert!(schedule_stamp(&resaved) > schedule_stamp(&late));
    for early in [early, resaved] {
        let out = merged(&early, &late);
        assert_eq!(limits_of(&out), limits_of(&late));
        let item = &out.overwritten[&SettingKey::Schedule(sid(1))];
        assert_eq!(
            [limit_in(&item.kept), limit_in(&item.lost)],
            [(Some(90), None), (Some(60), None)]
        );
    }
}

#[test]
fn a_limit_chosen_on_one_side_of_a_split_shows_on_both_sides_of_the_overwritten_item() {
    let start = numbered(&holding(&[]), &create(1, (Some(30), None)), id(A));
    for (chooser, pauser) in [(A, B), (B, A)] {
        let chosen = numbered(&start, &create(1, HELD), id(chooser));
        let toggled = numbered(&start, &paused(&start), id(pauser));
        let out = merged(&chosen, &toggled);
        assert_eq!(limits_of(&out), limits_of(&chosen));
        let item = &out.overwritten[&SettingKey::Schedule(sid(1))];
        assert_eq!([limit_in(&item.kept), limit_in(&item.lost)], [HELD, HELD]);
    }
}

#[test]
fn an_overwritten_item_never_takes_a_limit_from_a_different_item() {
    let held = holding(&[sched(1, HELD)]);
    let losing_b = |item| Overwritten {
        lost_stamp: Stamp { seq: 1, by: id(B) },
        ..item
    };
    let mut other = losing_b(item((Some(60), None), (Some(90), None)));
    for value in [&mut other.kept, &mut other.lost] {
        if let Some(SettingValue::Schedule(schedule)) = value {
            schedule.limit_stamp = Stamp { seq: 9, by: id(B) };
        }
    }
    for (by, wins) in [(A, losing_b(item(NONE, NONE))), (B, item(NONE, NONE))] {
        let out = merged(
            &with_item(held.clone(), B, other.clone()),
            &with_item(held.clone(), by, wins.clone()),
        );
        assert_eq!(out.overwritten[&SettingKey::Schedule(sid(1))], wins);
    }
}

#[test]
fn an_overwritten_item_stored_without_its_limits_takes_them_back() {
    let start = numbered(&holding(&[]), &create(1, NONE), id(A));
    let split = merged(
        &numbered(&start, &create(1, (Some(60), None)), id(A)),
        &numbered(&start, &create(1, (Some(90), None)), id(B)),
    );
    let key = SettingKey::Schedule(sid(1));
    assert!(split.overwritten.contains_key(&key));
    let updated = stored_by_an_older_build(&split);
    assert_ne!(updated.overwritten, split.overwritten);
    let out = merged(&split, &updated);
    assert_eq!(out.overwritten, split.overwritten);
    assert_eq!(limits_of(&out), limits_of(&split));

    let relayed = with_copy(&start, BEFORE_AWAY, updated);
    let out = merged(&relayed, &split);
    assert_eq!(out.overwritten, split.overwritten);
}

#[test]
fn a_relayed_item_guessed_from_the_held_limit_gives_way_to_the_real_one() {
    let start = numbered(&holding(&[]), &create(1, NONE), id(A));
    let split = merged(
        &numbered(&start, &create(1, (Some(60), None)), id(A)),
        &numbered(&start, &create(1, (Some(90), None)), id(B)),
    );
    let later = numbered(&split, &create(1, HELD), id(A));
    let mut held = later.clone();
    let key = SettingKey::Schedule(sid(1));
    held.overwritten.remove(&key);
    held.stamps.remove(&StampKey::Overwritten(key.clone()));
    let relayed = with_copy(&held, BEFORE_AWAY, stored_by_an_older_build(&later));
    assert_eq!(limit_in(&relayed.overwritten[&key].lost), HELD);
    let out = merged(&relayed, &later);
    assert_eq!(out.overwritten, later.overwritten);
}

fn away(digest_at: &str) -> AwaySettings {
    AwaySettings {
        digest_at: digest_at.into(),
        zone: "Australia/Brisbane".into(),
        notify: [AwayKind::SessionStuck].into(),
    }
}

fn set(settings: AwaySettings) -> Edit {
    Edit::SetAway { settings }
}

fn saved() -> SharedSettings {
    numbered(&base(), &set(away("07:30")), id(A))
}

#[test]
fn a_copy_from_before_away_leaves_the_away_settings_held_here_as_they_are() {
    let held = saved();
    assert_eq!(held.away, Some(away("07:30")));
    let mut copy = held.for_protocol(BEFORE_AWAY);
    assert_eq!(copy.away, None);
    keep_family(&held, &mut copy, Family::Away);
    assert_eq!(copy, held);

    let theirs = numbered(&held, &set_project(9, "nine"), id(B)).for_protocol(BEFORE_AWAY);
    let out = with_copy(&held, BEFORE_AWAY, theirs);
    assert_eq!(project_named(&out, 9).as_deref(), Some("nine"));
    assert_eq!(out.away, held.away);
    assert_eq!(out.away_seen, held.away_seen);
    let key = StampKey::Setting(SettingKey::Away);
    assert_eq!(out.stamps.get(&key), held.stamps.get(&key));
}

#[test]
fn put_carries_the_away_settings_and_none_puts_back_none() {
    let stamp = Stamp { seq: 1, by: id(A) };
    let key = StampKey::Setting(SettingKey::Away);
    let mut settings = base();
    crate::coordinator::put(
        &mut settings,
        &key,
        Some(Value::Setting(SettingValue::Away(away("07:30")))),
        stamp,
    );
    assert_eq!(settings.away, Some(away("07:30")));
    crate::coordinator::put(&mut settings, &key, None, stamp);
    assert_eq!(settings.away, None);
}

#[test]
fn away_settings_with_no_stamp_are_kept_by_a_merge_that_takes_a_new_seq() {
    for unseen_stamp in [false, true] {
        let mut other = base();
        other.seq = 7;
        if unseen_stamp {
            other.stamps.insert(
                StampKey::Setting(SettingKey::Director),
                Stamp { seq: 3, by: id(A) },
            );
        }
        let mut unstamped = other.clone();
        unstamped.away = Some(away("07:30"));
        let out = merged(&unstamped, &other);
        assert_eq!(out.away, Some(away("07:30")), "{unseen_stamp}");
        assert_eq!(out.seq, 8, "{unseen_stamp}");
        assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
    }
}

#[test]
fn copies_that_differ_only_in_away_or_its_seen_are_not_the_same_settings() {
    let held = base();
    let mut other_away = held.clone();
    other_away.away = Some(away("07:30"));
    assert!(!same_settings(&held, &other_away));
    assert!(!same_settings(&other_away, &held));
    let mut other_seen = held.clone();
    other_seen.away_seen.insert(id(A), 3);
    assert!(!same_settings(&held, &other_seen));
    assert!(!same_settings(&other_seen, &held));
}

#[test]
fn a_split_that_saves_away_on_both_sides_keeps_the_later_and_leaves_an_overwritten_item() {
    let start = base();
    let a = numbered(&start, &set(away("07:30")), id(A));
    let b = numbered(
        &numbered(&start, &set_project(1, "one"), id(B)),
        &set(away("18:00")),
        id(B),
    );
    let out = merged(&a, &b);
    assert_eq!(out.away, Some(away("18:00")));
    assert_eq!(
        out.overwritten[&SettingKey::Away],
        Overwritten {
            kept: Some(SettingValue::Away(away("18:00"))),
            lost: Some(SettingValue::Away(away("07:30"))),
            lost_stamp: Stamp { seq: 2, by: id(A) },
        }
    );
}

#[test]
fn the_family_names_away_and_the_constant_when_the_acting_machine_is_older() {
    assert_eq!(
        older(BEFORE_AWAY),
        format!(
            "which does not carry away, Codex account, merge queue, dismissed card, fleet limit, review gate or detailed sessions \
                    settings, so the edit was not sent; a notification setting can be edited once \
                    the acting coordinator speaks protocol {AWAY_SINCE}, a Codex account setting \
                    once it speaks protocol {}, a merge queue setting once it speaks protocol {}, \
                    a dismissed card once it speaks protocol {}, a fleet limit once it speaks \
                    protocol {}, a review gate setting once it speaks protocol {} and a detailed \
                    sessions setting once it speaks protocol {}",
            foundry_proto::messages::AGENT_PROVIDERS_SINCE,
            foundry_proto::messages::QUEUE_RECORD_SINCE,
            foundry_proto::messages::DISMISSED_SINCE,
            foundry_proto::messages::FLEET_LIMITS_SINCE,
            foundry_proto::messages::REVIEW_PERSONAS_SINCE,
            foundry_proto::messages::DETAILED_SESSIONS_SINCE
        )
    );
}

#[test]
fn a_forwarded_away_edit_is_refused_with_its_name_and_protocol() {
    let acting = id(B);
    assert_eq!(
        passed_on_refusal(&SettingKey::Away, acting, BEFORE_AWAY),
        format!(
            "cannot pass a away setting on to {acting}, the acting coordinator, which \
                     speaks protocol {BEFORE_AWAY}: away settings need protocol {AWAY_SINCE}"
        )
    );
}
