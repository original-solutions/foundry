use foundry_proto::ids::ScheduleId;
use foundry_proto::messages::{SCHEDULE_CHANGES_SINCE, SCHEDULE_EFFORT_SINCE};
use foundry_proto::settings::{Hour, Minute, Schedule, When};

use super::director_login_older::{acting_peer, factory, portal, sent_edits};
use super::*;

const BEFORE_EFFORT: u16 = SCHEDULE_EFFORT_SINCE - 1;

fn sid(n: u128) -> ScheduleId {
    ScheduleId(uuid::Uuid::from_u128(n))
}

fn at(hour: u8) -> When {
    When::Day {
        hour: Hour::new(hour).unwrap(),
        minute: Minute::new(0).unwrap(),
    }
}

fn sched(n: u128, effort: Option<&str>) -> Schedule {
    Schedule {
        id: sid(n),
        project: project(1, "").id,
        base: Some("main".into()),
        name: "daily".into(),
        model: "opus".into(),
        prompt: "Triage the new issues.".into(),
        when: at(9),
        zone: "Australia/Brisbane".into(),
        paused: false,
        armed: EpochMs(100),
        fired: Some(EpochMs(200)),
        effort: effort.map(str::to_owned),
        limit_minutes: None,
        on_limit: None,
        limit_stamp: Stamp::NONE,
    }
}

fn change(n: u128, effort: Option<&str>) -> Edit {
    Edit::ChangeSchedule {
        id: sid(n),
        model: "sonnet".into(),
        prompt: "Sweep the dependencies.".into(),
        when: at(9),
        effort: effort.map(str::to_owned),
        limit_minutes: None,
        on_limit: None,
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

fn judged_from(held: &SharedSettings, edit: &Edit, sender: Option<u16>) -> Schedule {
    let (_dir, coordinator) = alone();
    let store = lock(&coordinator.store);
    let facts = Facts {
        me: id(A),
        protocols: [(id(A), SCHEDULE_EFFORT_SINCE)].into_iter().collect(),
        now: 1_000_000,
        vims: None,
        sender_speaks: sender,
    };
    match breaks(&store, held, edit, &facts).unwrap() {
        Verdict::Holds(Edit::CreateSchedule { schedule }) => schedule,
        Verdict::Holds(other) => panic!("not rewritten to a create: {other:?}"),
        Verdict::Breaks(refusal) => panic!("{}", refusal.why),
        Verdict::Ask(_) => panic!("asked Vims about a schedule change"),
        Verdict::Removes { .. } => panic!("removed an account for a schedule change"),
    }
}

fn refusal_text(acting: MachineId, speaks: u16) -> String {
    format!(
        "cannot pass a schedule's effort on to {acting}, the acting coordinator, which \
                 speaks protocol {speaks}: a schedule's effort needs protocol \
                 {SCHEDULE_EFFORT_SINCE}"
    )
}

#[test]
fn only_an_edit_that_sets_an_effort_other_than_the_held_one_changes_it() {
    let held = holding(&[sched(1, Some("high"))]);
    let same = change(1, Some("high"));
    let other = change(1, Some("max"));
    let cleared = change(1, Some(""));
    let kept = change(1, None);
    assert!(!changes_schedule_effort(&same, Held::of(&held, &same)));
    assert!(changes_schedule_effort(&other, Held::of(&held, &other)));
    assert!(changes_schedule_effort(&cleared, Held::of(&held, &cleared)));
    assert!(!changes_schedule_effort(&kept, Held::of(&held, &kept)));
    let none = holding(&[sched(1, None)]);
    assert!(!changes_schedule_effort(
        &cleared,
        Held::of(&none, &cleared)
    ));
    let create = Edit::CreateSchedule {
        schedule: sched(2, Some("low")),
    };
    let plain = Edit::CreateSchedule {
        schedule: sched(2, None),
    };
    assert!(changes_schedule_effort(&create, Held::of(&held, &create)));
    assert!(!changes_schedule_effort(&plain, Held::of(&held, &plain)));
    let pause = Edit::PauseSchedule {
        id: sid(1),
        paused: true,
    };
    assert!(!changes_schedule_effort(&pause, Held::of(&held, &pause)));
}

#[test]
fn only_a_machine_below_schedule_effort_since_holds_an_effort_change_back() {
    let held = holding(&[sched(1, None)]);
    let edit = change(1, Some("high"));
    let at = Held::of(&held, &edit);
    assert!(held_back_for_schedule_effort(&edit, BEFORE_EFFORT, at));
    assert!(!held_back_for_schedule_effort(
        &edit,
        SCHEDULE_EFFORT_SINCE,
        at
    ));
    let plain = change(1, None);
    assert!(!held_back_for_schedule_effort(
        &plain,
        BEFORE_EFFORT,
        Held::of(&held, &plain)
    ));
}

#[test]
fn an_effort_change_is_not_sent_to_an_acting_machine_below_schedule_effort_since() {
    let (_dir, coordinator) = alone();
    let held = holding(&[sched(1, None)]);
    let edit = change(1, Some("high"));
    let plain = change(1, None);
    let create = Edit::CreateSchedule {
        schedule: sched(2, Some("max")),
    };
    lock(&coordinator.speaks).insert(id(B), BEFORE_EFFORT);
    assert_eq!(
        coordinator.uncarried(id(B), &edit, Held::of(&held, &edit)),
        Some(BEFORE_EFFORT)
    );
    assert_eq!(
        coordinator.uncarried(id(B), &create, Held::of(&held, &create)),
        Some(BEFORE_EFFORT)
    );
    assert_eq!(
        coordinator.uncarried(id(B), &plain, Held::of(&held, &plain)),
        None
    );
    lock(&coordinator.speaks).insert(id(B), SCHEDULE_EFFORT_SINCE);
    assert_eq!(
        coordinator.uncarried(id(B), &edit, Held::of(&held, &edit)),
        None
    );
}

#[test]
fn an_effort_change_held_back_is_refused_naming_schedule_effort_since_forwarded_or_own() {
    let (_dir, coordinator) = alone();
    let held = holding(&[sched(1, None)]);
    let edit = change(1, Some("high"));
    for forwarded in [true, false] {
        let error = coordinator.held_back(
            &edit,
            id(B),
            BEFORE_EFFORT,
            forwarded,
            Held::of(&held, &edit),
        );
        let CoordinatorError::Refused { reason, field } = error else {
            panic!("{error:?}");
        };
        assert!(reason.starts_with(&coordinator.me.to_string()), "{reason}");
        assert!(
            reason.ends_with(&refusal_text(id(B), BEFORE_EFFORT)),
            "{reason}"
        );
        assert!(!reason.contains("Sweep"), "{reason}");
        assert_eq!(field, None);
    }
    assert_eq!(
        passed_on_refusal_of(&edit, id(B), BEFORE_EFFORT, Held::of(&held, &edit)),
        refusal_text(id(B), BEFORE_EFFORT)
    );
    let changes = coordinator.held_back(
        &edit,
        id(B),
        SCHEDULE_CHANGES_SINCE - 1,
        false,
        Held::of(&held, &edit),
    );
    let CoordinatorError::Refused { reason, .. } = changes else {
        panic!("{changes:?}");
    };
    assert!(
        reason.contains("a schedule change needs protocol"),
        "{reason}"
    );
}

#[test]
fn an_older_senders_change_keeps_the_stored_effort() {
    let held = holding(&[sched(1, Some("max"))]);
    for effort in [None, Some(""), Some("low")] {
        let out = judged_from(&held, &change(1, effort), Some(BEFORE_EFFORT));
        assert_eq!(out.effort.as_deref(), Some("max"), "{effort:?}");
        assert_eq!(out.model, "sonnet");
        assert_eq!(out.prompt, "Sweep the dependencies.");
    }
}

#[test]
fn a_sender_that_speaks_schedule_effort_since_clears_or_sets_the_effort() {
    let held = holding(&[sched(1, Some("max"))]);
    for sender in [Some(SCHEDULE_EFFORT_SINCE), None] {
        let cleared = judged_from(&held, &change(1, Some("")), sender);
        assert_eq!(cleared.effort, None, "{sender:?}");
        let set = judged_from(&held, &change(1, Some("low")), sender);
        assert_eq!(set.effort.as_deref(), Some("low"), "{sender:?}");
    }
}

#[test]
fn a_change_with_no_effort_keeps_the_effort_the_acting_coordinator_holds() {
    for held in [None, Some("max")] {
        let holds = holding(&[sched(1, held)]);
        for sender in [Some(SCHEDULE_EFFORT_SINCE), None] {
            let out = judged_from(&holds, &change(1, None), sender);
            assert_eq!(out.effort.as_deref(), held, "{sender:?}");
            assert_eq!(out.model, "sonnet");
        }
    }
}

#[tokio::test]
async fn a_change_with_no_effort_made_after_a_newer_effort_keeps_the_newer_effort() {
    let (_dir, coordinator) = alone_with(&[project(1, "portal")]);
    coordinator
        .edit(Edit::CreateSchedule {
            schedule: sched(1, None),
        })
        .await
        .unwrap();
    coordinator.edit(change(1, Some("max"))).await.unwrap();
    coordinator.edit(change(1, None)).await.unwrap();
    let stored = coordinator.held().await.unwrap().schedules[&sid(1)].clone();
    assert_eq!(stored.effort.as_deref(), Some("max"));
    assert_eq!(stored.model, "sonnet");
    coordinator.edit(change(1, Some(""))).await.unwrap();
    let stored = coordinator.held().await.unwrap().schedules[&sid(1)].clone();
    assert_eq!(stored.effort, None);
}

#[tokio::test]
async fn a_change_taken_from_a_peer_below_schedule_effort_since_keeps_the_stored_effort() {
    let (_dir, coordinator) = alone_with(&[project(1, "portal")]);
    coordinator
        .edit(Edit::CreateSchedule {
            schedule: sched(1, Some("max")),
        })
        .await
        .unwrap();
    let older = MachineId::random();
    lock(&coordinator.speaks).insert(older, BEFORE_EFFORT);
    coordinator
        .edit_from(
            Some(older),
            Instant::now(),
            EditId::random(),
            change(1, Some("low")),
        )
        .await
        .unwrap();
    let stored = coordinator.held().await.unwrap().schedules[&sid(1)].clone();
    assert_eq!(stored.effort.as_deref(), Some("max"));
    assert_eq!(stored.model, "sonnet");
    let newer = MachineId::random();
    lock(&coordinator.speaks).insert(newer, SCHEDULE_EFFORT_SINCE);
    coordinator
        .edit_from(
            Some(newer),
            Instant::now(),
            EditId::random(),
            change(1, Some("")),
        )
        .await
        .unwrap();
    let stored = coordinator.held().await.unwrap().schedules[&sid(1)].clone();
    assert_eq!(stored.effort, None);
}

#[tokio::test]
async fn a_change_from_a_peer_below_schedule_effort_since_goes_on_with_the_effort_kept() {
    let (_dir, coordinator, acting, mut there) = acting_peer(SCHEDULE_EFFORT_SINCE).await;
    lock(&coordinator.store)
        .apply_settings(SharedSettings {
            seq: 2,
            projects: vec![portal(), project(1, "")],
            priority: vec![acting, coordinator.me],
            project_factory: BTreeMap::from([(portal().id, factory(&["builder"], "", "boss"))]),
            schedules: BTreeMap::from([(sid(1), sched(1, Some("max")))]),
            ..SharedSettings::default()
        })
        .unwrap();
    let older = MachineId::random();
    lock(&coordinator.speaks).insert(older, BEFORE_EFFORT);
    let running = Arc::clone(&coordinator);
    let task = tokio::spawn(async move {
        running
            .edit_from(
                Some(older),
                Instant::now(),
                EditId::random(),
                change(1, Some("low")),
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
    let Edit::ChangeSchedule { effort, model, .. } = edit else {
        panic!("{edit:?}");
    };
    assert_eq!(effort, None);
    assert_eq!(model, "sonnet");
}

fn copy_changed(held: &SharedSettings, effort: Option<&str>) -> SharedSettings {
    let mut copy = held.clone();
    let mut changed = sched(1, effort);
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

#[test]
fn a_copy_from_a_peer_below_schedule_effort_since_keeps_the_held_effort() {
    let held = holding(&[sched(1, Some("max"))]);
    let out = with_copy(&held, BEFORE_EFFORT, copy_changed(&held, None));
    let merged = &out.schedules[&sid(1)];
    assert_eq!(merged.model, "sonnet");
    assert_eq!(merged.effort.as_deref(), Some("max"));
}

#[test]
fn a_copy_from_a_peer_below_schedule_effort_since_keeps_the_held_effort_in_what_it_overwrote() {
    let held = holding(&[sched(1, Some("max"))]);
    let mut copy = copy_changed(&held, None);
    copy.overwritten.insert(
        SettingKey::Schedule(sid(1)),
        Overwritten {
            kept: Some(SettingValue::Schedule(sched(1, None))),
            lost: Some(SettingValue::Schedule(sched(1, None))),
            lost_stamp: Stamp { seq: 1, by: id(A) },
        },
    );
    copy.stamps.insert(
        StampKey::Overwritten(SettingKey::Schedule(sid(1))),
        Stamp {
            seq: copy.seq,
            by: id(B),
        },
    );
    let out = with_copy(&held, BEFORE_EFFORT, copy);
    let kept = &out.overwritten[&SettingKey::Schedule(sid(1))];
    for value in [&kept.kept, &kept.lost] {
        let Some(SettingValue::Schedule(schedule)) = value else {
            panic!("{value:?}");
        };
        assert_eq!(schedule.effort.as_deref(), Some("max"));
    }
}

#[test]
fn a_copy_from_a_peer_below_schedule_effort_since_keeps_the_efforts_of_the_overwritten_item_already_held()
 {
    let lost_stamp = Stamp { seq: 1, by: id(A) };
    let item = |kept: Option<&str>, lost: Option<&str>| Overwritten {
        kept: Some(SettingValue::Schedule(sched(1, kept))),
        lost: Some(SettingValue::Schedule(sched(1, lost))),
        lost_stamp,
    };
    let mut held = holding(&[sched(1, Some("max"))]);
    held.overwritten.insert(
        SettingKey::Schedule(sid(1)),
        item(Some("high"), Some("low")),
    );
    held.stamps.insert(
        StampKey::Overwritten(SettingKey::Schedule(sid(1))),
        Stamp { seq: 1, by: id(A) },
    );
    let mut copy = copy_changed(&held, None);
    copy.overwritten
        .insert(SettingKey::Schedule(sid(1)), item(None, None));
    copy.stamps.insert(
        StampKey::Overwritten(SettingKey::Schedule(sid(1))),
        Stamp {
            seq: copy.seq,
            by: id(B),
        },
    );
    let out = with_copy(&held, BEFORE_EFFORT, copy);
    let merged = &out.overwritten[&SettingKey::Schedule(sid(1))];
    let efforts: Vec<_> = [&merged.kept, &merged.lost]
        .into_iter()
        .map(|value| match value {
            Some(SettingValue::Schedule(schedule)) => schedule.effort.clone(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(efforts, [Some("high".to_owned()), Some("low".to_owned())]);
    assert_eq!(out.schedules[&sid(1)].effort.as_deref(), Some("max"));
}

#[test]
fn a_copy_from_a_peer_that_speaks_schedule_effort_since_sets_the_effort_it_holds() {
    let held = holding(&[sched(1, Some("max"))]);
    let out = with_copy(&held, SCHEDULE_EFFORT_SINCE, copy_changed(&held, None));
    assert_eq!(out.schedules[&sid(1)].effort, None);
    let out = with_copy(
        &held,
        SCHEDULE_EFFORT_SINCE,
        copy_changed(&held, Some("low")),
    );
    assert_eq!(out.schedules[&sid(1)].effort.as_deref(), Some("low"));
}

#[test]
fn two_sides_that_differ_only_in_effort_raise_an_overwritten_item() {
    let start = holding(&[sched(1, None)]);
    let a = numbered(
        &start,
        &Edit::CreateSchedule {
            schedule: sched(1, Some("high")),
        },
        id(A),
    );
    let b = numbered(
        &start,
        &Edit::CreateSchedule {
            schedule: sched(1, Some("low")),
        },
        id(B),
    );
    let out = merged(&a, &b);
    let item = &out.overwritten[&SettingKey::Schedule(sid(1))];
    let efforts: Vec<_> = [&item.kept, &item.lost]
        .into_iter()
        .map(|value| match value {
            Some(SettingValue::Schedule(schedule)) => schedule.effort.clone(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        efforts,
        [Some("high".to_owned()), Some("low".to_owned())],
        "{:?}",
        out.overwritten
    );
}
