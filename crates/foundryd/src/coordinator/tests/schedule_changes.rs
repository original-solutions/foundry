use foundry_proto::ids::ScheduleId;
use foundry_proto::messages::SCHEDULE_CHANGES_SINCE;
use foundry_proto::settings::{Hour, Minute, Schedule, When};

use super::*;

const NOW: u64 = 1_000_000;
const BEFORE_CHANGES: u16 = SCHEDULE_CHANGES_SINCE - 1;

struct StillClock(u64);

impl WallClock for StillClock {
    fn now(&self) -> u64 {
        self.0
    }
}

fn sid(n: u128) -> ScheduleId {
    ScheduleId(uuid::Uuid::from_u128(n))
}

fn at(hour: u8) -> When {
    When::Day {
        hour: Hour::new(hour).unwrap(),
        minute: Minute::new(0).unwrap(),
    }
}

fn sched(n: u128) -> Schedule {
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
        effort: None,
        limit_minutes: None,
        on_limit: None,
        limit_stamp: Stamp::NONE,
    }
}

fn change(n: u128, model: &str, prompt: &str, when: When) -> Edit {
    Edit::ChangeSchedule {
        id: sid(n),
        model: model.into(),
        prompt: prompt.into(),
        when,
        effort: None,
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

fn facts(protocols: &[(u128, u16)]) -> Facts {
    Facts {
        me: id(A),
        protocols: protocols.iter().map(|(n, p)| (id(*n), *p)).collect(),
        now: NOW,
        vims: None,
        sender_speaks: None,
    }
}

fn all_on_changes() -> Facts {
    facts(&[(A, SCHEDULE_CHANGES_SINCE), (B, SCHEDULE_CHANGES_SINCE)])
}

fn judged(held: &SharedSettings, edit: &Edit, facts: &Facts) -> Result<Edit, String> {
    let (_dir, coordinator) = alone();
    let store = lock(&coordinator.store);
    match breaks(&store, held, edit, facts).unwrap() {
        Verdict::Holds(edit) => Ok(edit),
        Verdict::Breaks(refusal) => Err(refusal.why),
        Verdict::Ask(_) => panic!("asked Vims about a schedule change"),
        Verdict::Removes { .. } => panic!("removed an account for a schedule change"),
    }
}

fn made(held: &SharedSettings, edit: &Edit) -> Schedule {
    match judged(held, edit, &all_on_changes()) {
        Ok(Edit::CreateSchedule { schedule }) => schedule,
        other => panic!("not rewritten to a create: {other:?}"),
    }
}

fn refusal_text(acting: MachineId, speaks: u16) -> String {
    format!(
        "cannot pass a schedule change on to {acting}, the acting coordinator, which \
                 speaks protocol {speaks}: a schedule change needs protocol \
                 {SCHEDULE_CHANGES_SINCE}"
    )
}

mod skills_hub {
    use super::*;

    #[test]
    fn the_rewrite_of_a_plugin_prompt_is_accepted_with_only_its_prompt_changed() {
        let mut held = sched(1);
        held.prompt = "/foundry:weekly-deps now".into();
        let edit = change(1, "opus", "/weekly-deps now", at(9));
        let out = made(&holding(std::slice::from_ref(&held)), &edit);
        assert_eq!(
            out,
            Schedule {
                prompt: "/weekly-deps now".into(),
                ..held
            }
        );
    }
}

#[test]
fn a_change_of_a_schedule_this_copy_does_not_hold_is_refused() {
    let edit = change(1, "sonnet", "Triage.", at(15));
    let why = judged(&holding(&[]), &edit, &all_on_changes()).unwrap_err();
    assert_eq!(why, "holds no schedule with that id");
    let mut removed = holding(&[sched(1)]);
    removed.schedules.clear();
    let why = judged(&removed, &edit, &all_on_changes()).unwrap_err();
    assert_eq!(why, "holds no schedule with that id");
}

#[test]
fn a_change_of_a_paused_schedule_or_one_whose_project_is_gone_is_accepted() {
    let mut paused = sched(1);
    paused.paused = true;
    let edit = change(1, "sonnet", "Triage.", at(15));
    let out = made(&holding(&[paused]), &edit);
    assert!(out.paused);
    let mut gone = holding(&[sched(1)]);
    gone.projects.clear();
    assert!(judged(&gone, &edit, &all_on_changes()).is_ok());
}

#[test]
fn an_accepted_change_holds_the_whole_schedule_with_the_three_fields_it_names() {
    let mut held = sched(1);
    held.paused = true;
    let edit = change(1, "sonnet", "Sweep the dependencies.", at(15));
    let out = made(&holding(&[held.clone()]), &edit);
    assert_eq!(
        out,
        Schedule {
            model: "sonnet".into(),
            prompt: "Sweep the dependencies.".into(),
            when: at(15),
            armed: EpochMs(NOW),
            ..held
        }
    );
}

#[test]
fn a_time_change_rearms_the_schedule_at_now_and_keeps_fired_and_paused() {
    let held = sched(1);
    let out = made(
        &holding(std::slice::from_ref(&held)),
        &change(1, "opus", "Triage the new issues.", at(15)),
    );
    assert_eq!(out.armed, EpochMs(NOW));
    assert_eq!(out.fired, held.fired);
    assert_eq!(out.paused, held.paused);
}

#[test]
fn a_prompt_only_change_does_not_rearm() {
    let held = sched(1);
    let out = made(
        &holding(std::slice::from_ref(&held)),
        &change(1, "opus", "Sweep the dependencies.", at(9)),
    );
    assert_eq!(out.prompt, "Sweep the dependencies.");
    assert_eq!(out.armed, held.armed);
    assert_eq!(out.fired, held.fired);
}

#[test]
fn a_model_only_change_does_not_rearm() {
    let held = sched(1);
    let out = made(
        &holding(std::slice::from_ref(&held)),
        &change(1, "sonnet", "Triage the new issues.", at(9)),
    );
    assert_eq!(out.model, "sonnet");
    assert_eq!(out.armed, held.armed);
    assert_eq!(out.fired, held.fired);
}

#[test]
fn only_the_acting_machine_has_to_speak_schedule_changes() {
    let held = holding(&[sched(1)]);
    let edit = change(1, "sonnet", "Triage.", at(15));
    let older_peer = facts(&[(A, SCHEDULE_CHANGES_SINCE), (B, MIN_PROTOCOL)]);
    assert!(judged(&held, &edit, &older_peer).is_ok());
    let unknown_peer = facts(&[(A, SCHEDULE_CHANGES_SINCE)]);
    assert!(judged(&held, &edit, &unknown_peer).is_ok());
}

#[test]
fn a_change_is_not_sent_to_an_acting_machine_below_schedule_changes_since() {
    let (_dir, coordinator) = alone();
    let edit = change(1, "sonnet", "Triage.", at(15));
    let pause = Edit::PauseSchedule {
        id: sid(1),
        paused: true,
    };
    lock(&coordinator.speaks).insert(id(B), BEFORE_CHANGES);
    assert_eq!(
        coordinator.uncarried(id(B), &edit, Held::default()),
        Some(BEFORE_CHANGES)
    );
    assert_eq!(coordinator.uncarried(id(B), &pause, Held::default()), None);
    lock(&coordinator.speaks).insert(id(B), SCHEDULE_CHANGES_SINCE);
    assert_eq!(coordinator.uncarried(id(B), &edit, Held::default()), None);
}

#[test]
fn a_change_held_back_is_refused_naming_schedule_changes_since_forwarded_or_own() {
    let (_dir, coordinator) = alone();
    let edit = change(1, "sonnet", "Triage the secret marmalade.", at(15));
    for forwarded in [true, false] {
        let error = coordinator.held_back(&edit, id(B), BEFORE_CHANGES, forwarded, Held::default());
        let CoordinatorError::Refused { reason, field } = error else {
            panic!("{error:?}");
        };
        assert!(reason.starts_with(&coordinator.me.to_string()), "{reason}");
        assert!(
            reason.ends_with(&refusal_text(id(B), BEFORE_CHANGES)),
            "{reason}"
        );
        assert!(!reason.contains("marmalade"), "{reason}");
        assert_eq!(field, None);
    }
    assert_eq!(
        passed_on_refusal_of(&edit, id(B), BEFORE_CHANGES, Held::default()),
        refusal_text(id(B), BEFORE_CHANGES)
    );
}

#[test]
fn only_a_machine_below_schedule_changes_since_holds_a_change_back() {
    let edit = change(1, "sonnet", "Triage.", at(15));
    assert!(held_back_for_schedule_change(&edit, BEFORE_CHANGES));
    assert!(!held_back_for_schedule_change(
        &edit,
        SCHEDULE_CHANGES_SINCE
    ));
    let pause = Edit::PauseSchedule {
        id: sid(1),
        paused: true,
    };
    assert!(!held_back_for_schedule_change(&pause, BEFORE_CHANGES));
}

#[test]
fn a_raw_change_numbered_leaves_the_held_schedule_in_place_and_never_removes_it() {
    let held = holding(&[sched(1)]);
    let after = numbered(&held, &change(1, "sonnet", "Triage.", at(15)), id(B));
    assert_eq!(after.schedules, held.schedules);
    assert_eq!(after.seq, held.seq + 1);
    assert_eq!(
        after.stamps[&StampKey::Setting(SettingKey::Schedule(sid(1)))],
        Stamp {
            seq: after.seq,
            by: id(B)
        }
    );
    let after = numbered(&held, &change(2, "sonnet", "Triage.", at(15)), id(B));
    assert_eq!(after.schedules, held.schedules);
    assert!(
        !after
            .stamps
            .contains_key(&StampKey::Setting(SettingKey::Schedule(sid(2)))),
        "{:?}",
        after.stamps
    );
}

#[tokio::test]
async fn a_numbered_change_reaches_a_second_machine_as_the_whole_schedule() {
    let (_dir, acting) = alone_with(&[project(1, "portal")]);
    let acting = Arc::new(
        Arc::try_unwrap(acting)
            .ok()
            .unwrap()
            .with_wall_clock(Arc::new(StillClock(NOW))),
    );
    acting
        .edit(Edit::CreateSchedule { schedule: sched(1) })
        .await
        .unwrap();
    let edit = change(1, "sonnet", "Sweep the dependencies.", at(15));
    let stamp = acting.edit(edit).await.unwrap();
    let held = acting.held().await.unwrap();
    let changed = held.schedules[&sid(1)].clone();
    assert_eq!(changed.model, "sonnet");
    assert_eq!(changed.prompt, "Sweep the dependencies.");
    assert_eq!(changed.when, at(15));
    assert_eq!(changed.name, "daily");
    assert_eq!(
        held.stamps[&StampKey::Setting(SettingKey::Schedule(sid(1)))],
        stamp
    );

    let copy = held.for_protocol(BEFORE_CHANGES);
    assert_eq!(copy.schedules[&sid(1)], changed);
    assert!(
        !serde_json::to_string(&copy)
            .unwrap()
            .contains("change_schedule")
    );

    let (_other_dir, second) = alone_with(&[project(1, "portal")]);
    second
        .take_settings(acting.me, SCHEDULE_CHANGES_SINCE, held.clone())
        .await
        .unwrap();
    assert_eq!(second.held().await.unwrap().schedules[&sid(1)], changed);

    let older = with_copy(&holding(&[]), BEFORE_CHANGES, copy);
    assert_eq!(older.schedules[&sid(1)], changed);
}
