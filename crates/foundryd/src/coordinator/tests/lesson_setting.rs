use foundry_proto::ids::{LessonId, SessionId, SkillId};
use foundry_proto::messages::LESSONS_SINCE;
use foundry_proto::settings::{Lesson, Skill};

use super::*;

const BEFORE_LESSONS: u16 = LESSONS_SINCE - 1;
const SKILL: &str = "weekly-deps";
const SECRET: &str = "sk-ant-secret0123";

fn lid(n: u8) -> LessonId {
    LessonId([n; 16])
}

fn lesson(n: u8) -> Lesson {
    Lesson {
        id: lid(n),
        skill: SKILL.into(),
        text: format!("- lesson {n}"),
        session: SessionId(uuid::Uuid::from_u128(1)),
        project: None,
        at: 5,
        exported: false,
    }
}

fn written(n: u8) -> Lesson {
    Lesson {
        exported: true,
        ..lesson(n)
    }
}

fn of_skill(n: u8, name: &str) -> Lesson {
    Lesson {
        skill: name.into(),
        ..lesson(n)
    }
}

fn skill(n: u128, name: &str) -> Skill {
    Skill {
        id: SkillId(uuid::Uuid::from_u128(n)),
        name: name.into(),
        description: format!("what {name} does"),
        digest: "a".repeat(64),
        size: 1000,
        files: 3,
    }
}

fn add(lesson: Lesson) -> Edit {
    Edit::AddLesson { lesson }
}

fn export(n: u8) -> Edit {
    Edit::ExportLesson { id: lid(n) }
}

fn remove(n: u8) -> Edit {
    Edit::RemoveLesson { id: lid(n) }
}

fn key(n: u8) -> SettingKey {
    SettingKey::Lesson(lid(n))
}

fn stamp_key(n: u8) -> StampKey {
    StampKey::Setting(key(n))
}

fn with_skills(names: &[(u128, &str)]) -> SharedSettings {
    let mut held = base();
    for (n, name) in names {
        let skill = skill(*n, name);
        held.stamps.insert(
            StampKey::Setting(SettingKey::Skill(skill.id)),
            Stamp { seq: 1, by: id(A) },
        );
        held.skills.insert(skill.id, skill);
        held.skill_seen.insert(id(A), 1);
    }
    held
}

fn holding(lessons: &[Lesson]) -> SharedSettings {
    let mut held = with_skills(&[(100, SKILL), (101, "other")]);
    for lesson in lessons {
        held.lessons.insert(lesson.id, lesson.clone());
        held.stamps.insert(
            StampKey::Setting(SettingKey::Lesson(lesson.id)),
            Stamp { seq: 1, by: id(A) },
        );
    }
    held
}

fn facts(protocols: &[(u128, u16)]) -> Facts {
    Facts {
        me: id(A),
        protocols: protocols.iter().map(|(n, p)| (id(*n), *p)).collect(),
        now: 0,
        vims: None,
        sender_speaks: None,
    }
}

fn all_on_13() -> Facts {
    facts(&[(A, LESSONS_SINCE), (B, LESSONS_SINCE)])
}

fn judged(held: &SharedSettings, edit: &Edit, facts: &Facts) -> Result<Edit, Refusal> {
    let (_dir, coordinator) = alone();
    let store = lock(&coordinator.store);
    match breaks(&store, held, edit, facts).unwrap() {
        Verdict::Holds(edit) => Ok(edit),
        Verdict::Breaks(refusal) => Err(refusal),
        Verdict::Ask(_) => panic!("asked Vims about a lesson"),
        Verdict::Removes { .. } => panic!("took an account out of disabled for a lesson"),
    }
}

fn made(held: &SharedSettings, edit: &Edit) -> Lesson {
    match judged(held, edit, &all_on_13()) {
        Ok(Edit::AddLesson { lesson }) => lesson,
        other => panic!("not an add: {other:?}"),
    }
}

fn refused(held: &SharedSettings, edit: &Edit) -> Refusal {
    let refusal = judged(held, edit, &all_on_13()).unwrap_err();
    assert_eq!(refusal.field, Some("lesson"), "{refusal:?}");
    refusal
}

fn fifty(skill: &str, from: u8) -> Vec<Lesson> {
    (from..from + 50).map(|n| of_skill(n, skill)).collect()
}

#[test]
fn an_add_of_a_new_lesson_holds_with_exported_false_whatever_was_sent() {
    let held = holding(&[]);
    assert_eq!(made(&held, &add(lesson(1))), lesson(1));
    assert_eq!(made(&held, &add(written(1))), lesson(1));
    let padded = Lesson {
        text: "  \n- spaced out\n\n ".into(),
        ..written(2)
    };
    assert_eq!(
        made(&held, &add(padded)),
        Lesson {
            text: "- spaced out".into(),
            ..lesson(2)
        }
    );
}

#[test]
fn an_add_is_refused_when_this_copy_holds_a_stamp_for_the_id_live_or_removed() {
    let mut held = holding(&[lesson(1)]);
    let again = add(Lesson {
        text: SECRET.into(),
        ..lesson(1)
    });
    let refusal = refused(&held, &again);
    assert!(!refusal.why.contains(SECRET), "{refusal:?}");
    held.lessons.clear();
    assert!(held.stamps.contains_key(&stamp_key(1)));
    let refusal = refused(&held, &again);
    assert!(!refusal.why.contains(SECRET), "{refusal:?}");
    assert!(judged(&held, &add(lesson(2)), &all_on_13()).is_ok());
}

#[test]
fn a_live_lesson_id_with_no_stamp_refuses_an_add_under_that_id() {
    let mut held = holding(&[]);
    held.lessons.insert(lid(1), lesson(1));
    assert!(!held.stamps.contains_key(&stamp_key(1)));
    refused(&held, &add(lesson(1)));
}

#[test]
fn an_add_for_a_skill_whose_name_does_not_fit_is_refused() {
    let held = holding(&[]);
    refused(&held, &add(of_skill(1, "Weekly-Deps")));
    refused(&held, &add(of_skill(1, "")));
    refused(&held, &add(of_skill(1, "Bad_Name")));
    assert!(judged(&held, &add(of_skill(1, "other")), &all_on_13()).is_ok());
}

mod lessons_for_any_skill {
    use super::*;

    #[test]
    fn an_add_for_a_skill_no_setting_holds_is_accepted_when_the_name_fits() {
        let held = holding(&[]);
        assert!(judged(&held, &add(of_skill(1, "absent")), &all_on_13()).is_ok());
        assert!(judged(&with_skills(&[]), &add(lesson(1)), &all_on_13()).is_ok());
        let mut removed = holding(&[]);
        removed.skills.clear();
        assert!(judged(&removed, &add(lesson(1)), &all_on_13()).is_ok());
    }

    #[test]
    fn an_add_with_a_bad_name_is_refused_with_the_name_text() {
        let refusal = refused(&holding(&[]), &add(of_skill(1, "Bad_Name")));
        assert_eq!(
            refusal.why,
            "the skill name is not 1 to 64 lowercase letters, digits and hyphens"
        );
    }

    #[test]
    fn the_cap_of_50_applies_to_a_skill_no_setting_holds() {
        let held = holding(&fifty("absent", 1));
        refused(&held, &add(of_skill(200, "absent")));
    }
}

#[test]
fn an_add_of_empty_or_over_long_text_is_refused_and_the_text_is_counted_trimmed_in_bytes() {
    let held = holding(&[]);
    let with = |text: String| add(Lesson { text, ..lesson(1) });
    for text in [
        String::new(),
        " ".into(),
        "\n\t \u{a0}\n".into(),
        "x".repeat(4097),
        format!("{SECRET}{}", "x".repeat(4096)),
        "\u{e9}".repeat(2049),
        format!("  {}  ", "y".repeat(4097)),
    ] {
        let refusal = refused(&held, &with(text.clone()));
        assert!(!refusal.why.contains(SECRET), "{refusal:?}");
    }
    for text in [
        "x".into(),
        "x".repeat(4096),
        "\u{e9}".repeat(2048),
        format!("\n  {}  \n", "z".repeat(4096)),
    ] {
        let out = made(&held, &with(text.clone()));
        assert_eq!(out.text, text.trim());
    }
}

#[test]
fn the_51st_lesson_of_a_skill_is_refused_new_and_written_alike() {
    let mut lessons = fifty(SKILL, 1);
    for lesson in lessons.iter_mut().step_by(2) {
        lesson.exported = true;
    }
    let held = holding(&lessons);
    assert_eq!(held.lessons.len(), 50);
    let refusal = refused(&held, &add(lesson(200)));
    assert!(!refusal.why.contains("- lesson"), "{refusal:?}");
    refused(&held, &add(written(201)));
    assert!(judged(&held, &add(of_skill(202, "other")), &all_on_13()).is_ok());

    let mut forty_nine = lessons.clone();
    forty_nine.pop();
    assert!(judged(&holding(&forty_nine), &add(lesson(200)), &all_on_13()).is_ok());

    let mut removed = held.clone();
    removed.lessons.remove(&lid(3));
    assert!(judged(&removed, &add(lesson(200)), &all_on_13()).is_ok());

    let others = holding(&fifty("other", 1));
    assert!(judged(&others, &add(lesson(200)), &all_on_13()).is_ok());
    refused(&others, &add(of_skill(200, "other")));
}

mod lessons_switch {
    use super::*;

    const WRITTEN_BY_THE_SWITCH: &str =
        "lessons are written by the machine with the lessons switch on";

    #[test]
    fn an_export_is_refused_whether_or_not_the_lesson_is_held() {
        for held in [
            holding(&[]),
            holding(&[lesson(1)]),
            holding(&[written(1)]),
            holding(&fifty(SKILL, 1)),
        ] {
            assert_eq!(refused(&held, &export(1)).why, WRITTEN_BY_THE_SWITCH);
        }
    }

    #[test]
    fn an_export_is_refused_whatever_protocol_the_peers_speak() {
        let held = holding(&[lesson(1)]);
        for protocols in [
            facts(&[(A, LESSONS_SINCE), (B, BEFORE_LESSONS)]),
            facts(&[(A, LESSONS_SINCE)]),
            facts(&[]),
        ] {
            let refusal = judged(&held, &export(1), &protocols).unwrap_err();
            assert_eq!(refusal.why, WRITTEN_BY_THE_SWITCH);
        }
    }

    #[tokio::test]
    async fn an_export_sent_to_the_coordinator_is_refused_and_the_lesson_stays_held() {
        let (_dir, coordinator) = alone();
        coordinator.edit(add(lesson(1))).await.unwrap();
        let why = lesson_refusal(coordinator.edit(export(1)).await).unwrap();
        assert!(why.contains(WRITTEN_BY_THE_SWITCH), "{why}");
        let held = coordinator.held().await.unwrap();
        assert_eq!(held.lessons[&lid(1)], lesson(1));
    }
}

#[test]
fn a_lesson_whose_skill_is_no_longer_held_can_still_be_removed() {
    let mut held = holding(&[lesson(1)]);
    held.skills.clear();
    assert_eq!(judged(&held, &remove(1), &all_on_13()), Ok(remove(1)));
}

#[test]
fn a_remove_holds_only_for_a_held_lesson() {
    let held = holding(&[lesson(1)]);
    assert_eq!(judged(&held, &remove(1), &all_on_13()), Ok(remove(1)));
    refused(&held, &remove(2));
    let mut gone = held.clone();
    gone.lessons.clear();
    refused(&gone, &remove(1));
}

#[test]
fn an_add_is_refused_unless_every_listed_machine_speaks_protocol_13() {
    let held = holding(&[]);
    let edit = add(lesson(1));
    assert!(judged(&held, &edit, &facts(&[(B, LESSONS_SINCE)])).is_ok());
    let refusal = judged(
        &held,
        &edit,
        &facts(&[(A, LESSONS_SINCE), (B, BEFORE_LESSONS)]),
    )
    .unwrap_err();
    assert!(refusal.why.contains(&id(B).to_string()), "{refusal:?}");
    assert!(refusal.why.contains("protocol 12"), "{refusal:?}");
    assert!(refusal.why.starts_with(LESSON_ROLLOUT), "{refusal:?}");
    assert_eq!(refusal.field, Some("lesson"));
    let refusal = judged(&held, &edit, &facts(&[(A, LESSONS_SINCE)])).unwrap_err();
    assert!(refusal.why.contains(&id(B).to_string()), "{refusal:?}");
    assert!(refusal.why.contains("not known"), "{refusal:?}");
    assert!(refusal.why.starts_with(LESSON_ROLLOUT), "{refusal:?}");
    assert_eq!(refusal.field, Some("lesson"));
    assert!(judged(&held, &edit, &facts(&[])).is_err());
}

#[test]
fn a_remove_passes_with_a_listed_peer_behind_or_unknown() {
    let held = holding(&[lesson(1)]);
    for protocols in [
        facts(&[(A, LESSONS_SINCE), (B, BEFORE_LESSONS)]),
        facts(&[(A, LESSONS_SINCE)]),
        facts(&[]),
    ] {
        assert_eq!(judged(&held, &remove(1), &protocols), Ok(remove(1)));
    }
}

#[test]
fn a_lesson_edit_is_numbered_and_raises_only_the_lesson_seen() {
    let held = numbered(&holding(&[]), &add(lesson(1)), id(A));
    assert_eq!(held.lessons[&lid(1)], lesson(1));
    assert_eq!(held.stamps[&stamp_key(1)], Stamp { seq: 2, by: id(A) });
    assert_eq!(*held.lesson_seen, [(id(A), 2)].into());
    assert!(held.host_seen.is_empty() && held.schedule_seen.is_empty());
    assert_eq!(*held.skill_seen, [(id(A), 1)].into());
    let held = numbered(&held, &set_host(5), id(B));
    let held = numbered(&held, &remove(1), id(B));
    assert!(held.lessons.is_empty());
    assert_eq!(held.stamps[&stamp_key(1)], Stamp { seq: 4, by: id(B) });
    assert_eq!(*held.lesson_seen, [(id(A), 2), (id(B), 4)].into());
    assert_eq!(*held.host_seen, [(id(B), 3)].into());
}

#[test]
fn an_export_numbered_as_its_rewrite_restamps_the_lesson_and_holds_it_written() {
    let held = numbered(&holding(&[]), &add(lesson(1)), id(A));
    let out = numbered(&held, &add(written(1)), id(B));
    assert_eq!(out.lessons[&lid(1)], written(1));
    assert_eq!(out.stamps[&stamp_key(1)], Stamp { seq: 3, by: id(B) });
}

#[test]
fn a_raw_export_handed_to_numbered_leaves_the_held_value_and_never_removes_it() {
    let held = numbered(&holding(&[]), &add(lesson(1)), id(A));
    let out = numbered(&held, &export(1), id(B));
    assert_eq!(out.lessons[&lid(1)], lesson(1));
    assert_eq!(out.lessons.len(), 1);
    let missing = numbered(&held, &export(9), id(B));
    assert_eq!(missing, held);
    assert!(missing.lessons.contains_key(&lid(1)));
    let removed = numbered(&held, &remove(1), id(A));
    assert_eq!(numbered(&removed, &export(1), id(B)), removed);
}

#[test]
fn a_lesson_never_raises_an_overwritten_item_whatever_two_sides_did() {
    let start = holding(&[]);
    let a = numbered(&start, &add(lesson(1)), id(A));
    let b = numbered(
        &numbered(&start, &set_host(1), id(B)),
        &add(Lesson {
            text: "- the other side".into(),
            ..lesson(1)
        }),
        id(B),
    );
    let out = merged(&a, &b);
    assert_eq!(out.lessons[&lid(1)].text, "- the other side");
    assert_eq!(out.stamps[&stamp_key(1)], Stamp { seq: 3, by: id(B) });
    assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);

    let removed = numbered(&a, &remove(1), id(A));
    let edited = numbered(&b, &set_host(1), id(B));
    assert!(merged(&removed, &edited).overwritten.is_empty());
}

#[test]
fn two_sides_that_each_add_a_lesson_to_one_skill_keep_both() {
    let start = holding(&[]);
    let a = numbered(&start, &add(lesson(1)), id(A));
    let b = numbered(&start, &add(lesson(2)), id(B));
    let out = merged(&a, &b);
    assert_eq!(out.lessons.len(), 2);
    assert_eq!(out.lessons[&lid(1)], lesson(1));
    assert_eq!(out.lessons[&lid(2)], lesson(2));
    assert_eq!(*out.lesson_seen, [(id(A), 2), (id(B), 2)].into());
    assert!(out.overwritten.is_empty());
    assert_eq!(out.skills, start.skills);
}

#[test]
fn exported_is_the_or_of_the_two_whichever_side_holds_the_higher_stamp() {
    let start = numbered(&holding(&[]), &add(lesson(1)), id(A));
    let exported = numbered(&start, &add(written(1)), id(A));
    let later = numbered(
        &numbered(&start, &set_host(1), id(B)),
        &add(Lesson {
            text: "- later text".into(),
            ..lesson(1)
        }),
        id(B),
    );
    assert!(later.stamps[&stamp_key(1)] > exported.stamps[&stamp_key(1)]);
    let out = merged(&exported, &later);
    assert_eq!(out.lessons[&lid(1)].text, "- later text");
    assert!(out.lessons[&lid(1)].exported);
    assert_eq!(out.stamps[&stamp_key(1)], later.stamps[&stamp_key(1)]);

    let earlier = numbered(&start, &add(lesson(1)), id(A));
    let later_written = numbered(
        &numbered(&start, &set_host(1), id(B)),
        &add(Lesson {
            text: "- later text".into(),
            ..written(1)
        }),
        id(B),
    );
    let out = merged(&earlier, &later_written);
    assert!(out.lessons[&lid(1)].exported);
    assert_eq!(out.lessons[&lid(1)].text, "- later text");

    let neither = merged(&start, &earlier);
    assert!(!neither.lessons[&lid(1)].exported);
}

#[test]
fn the_other_fields_follow_the_higher_stamp() {
    let start = numbered(&holding(&[]), &add(lesson(1)), id(A));
    let high = Lesson {
        text: "- high".into(),
        at: 99,
        project: Some(ProjectId(uuid::Uuid::from_u128(3))),
        session: SessionId(uuid::Uuid::from_u128(77)),
        ..written(1)
    };
    let a = numbered(&start, &add(written(1)), id(A));
    let b = numbered(
        &numbered(&start, &set_host(1), id(B)),
        &add(high.clone()),
        id(B),
    );
    assert_eq!(merged(&a, &b).lessons[&lid(1)], high);
}

#[test]
fn a_removed_lesson_stays_removed_whatever_the_stamps() {
    let start = numbered(&holding(&[]), &add(lesson(1)), id(A));
    let removed = numbered(&start, &remove(1), id(A));
    let far = numbered(&start, &add(written(1)), id(B));
    let far = numbered(&far, &add(written(1)), id(B));
    assert!(far.stamps[&stamp_key(1)] > removed.stamps[&stamp_key(1)]);
    let out = merged(&removed, &far);
    assert!(out.lessons.is_empty(), "{out:?}");
    assert_eq!(out.stamps[&stamp_key(1)], removed.stamps[&stamp_key(1)]);
    assert!(out.overwritten.is_empty());
}

#[test]
fn two_removals_keep_the_higher_stamp() {
    let start = numbered(&holding(&[]), &add(lesson(1)), id(A));
    let a = numbered(&start, &remove(1), id(A));
    let b = numbered(&numbered(&start, &set_host(1), id(B)), &remove(1), id(B));
    let out = merged(&a, &b);
    assert!(out.lessons.is_empty());
    assert_eq!(out.stamps[&stamp_key(1)], Stamp { seq: 4, by: id(B) });
}

#[test]
fn a_lesson_absent_with_no_removed_stamp_is_not_a_removal() {
    let a = numbered(&holding(&[]), &add(lesson(1)), id(A));
    let out = merged(&a, &holding(&[]));
    assert_eq!(out.lessons[&lid(1)], lesson(1));
}

#[test]
fn a_merge_may_leave_a_skill_over_50_lessons_and_only_new_adds_are_refused() {
    let left = holding(&fifty(SKILL, 1)[..30]);
    let right = holding(&fifty(SKILL, 31)[..30]);
    let out = merged(&left, &right);
    assert_eq!(out.lessons.len(), 60);
    refused(&out, &add(lesson(200)));
    assert_eq!(judged(&out, &remove(5), &all_on_13()), Ok(remove(5)));
    let after = numbered(&out, &add(written(5)), id(A));
    assert_eq!(after.lessons.len(), 60);
}

#[test]
fn a_copy_whose_lesson_seen_falls_short_of_its_stamps_keeps_its_number_on_a_merge() {
    let mut held = numbered(&holding(&[]), &add(lesson(1)), id(A));
    held.lesson_seen.clear();
    let out = merge(&held, &holding(&[]));
    assert_eq!(out.seq, held.seq, "{out:?}");
    assert_eq!(*out.lesson_seen, [(id(A), 2)].into());
}

#[tokio::test]
async fn taking_a_copy_from_a_peer_at_the_floor_raises_the_lesson_seen() {
    let (_dir, coordinator) = alone();
    let held = numbered(&holding(&[]), &add(lesson(1)), id(A));
    lock(&coordinator.store)
        .apply_settings(held.clone())
        .unwrap();
    let mut theirs = numbered(&held, &set_project(9, "nine"), id(B));
    theirs.lesson_seen.insert(id(9), 40);

    coordinator
        .take_settings(id(B), MIN_PROTOCOL, theirs)
        .await
        .unwrap();
    let after = lock(&coordinator.store).settings().unwrap();
    assert_eq!(*after.lesson_seen, [(id(A), 2), (id(9), 40)].into());
}

#[test]
fn a_lesson_edit_is_sent_to_an_acting_machine_at_the_floor() {
    let (_dir, coordinator) = alone();
    let dismiss = Edit::Dismiss { setting: key(1) };
    lock(&coordinator.speaks).insert(id(B), MIN_PROTOCOL);
    for edit in [add(lesson(1)), export(1), remove(1), dismiss] {
        assert_eq!(
            coordinator.uncarried(id(B), &edit, Default::default()),
            None,
            "{edit:?}"
        );
    }
}

fn lesson_refusal(made: Result<Stamp, CoordinatorError>) -> Option<String> {
    match made {
        Err(CoordinatorError::Conflict { reason, field, .. }) => {
            assert_eq!(field.as_deref(), Some("lesson"), "{reason}");
            Some(reason)
        }
        other => panic!("not a rule refusal: {other:?}"),
    }
}

#[tokio::test]
async fn a_lesson_is_added_and_removed_through_the_coordinator() {
    let (_dir, coordinator) = alone();
    coordinator.edit(add(written(1))).await.unwrap();
    let held = coordinator.held().await.unwrap();
    assert_eq!(held.lessons[&lid(1)], lesson(1));
    lesson_refusal(coordinator.edit(add(lesson(1))).await);

    coordinator.edit(add(lesson(2))).await.unwrap();
    coordinator.edit(remove(1)).await.unwrap();
    let held = coordinator.held().await.unwrap();
    assert_eq!(held.lessons.keys().collect::<Vec<_>>(), [&lid(2)]);
    assert!(held.stamps.contains_key(&stamp_key(1)));
    for edit in [
        add(lesson(1)),
        remove(1),
        export(1),
        add(of_skill(3, "Bad_Name")),
    ] {
        let why = lesson_refusal(coordinator.edit(edit).await).unwrap();
        assert!(!why.contains("- lesson"), "{why}");
    }
}

#[tokio::test]
async fn the_51st_lesson_is_refused_through_the_coordinator() {
    let (_dir, coordinator) = alone();
    for n in 1..=50 {
        coordinator.edit(add(lesson(n))).await.unwrap();
    }
    lesson_refusal(coordinator.edit(add(lesson(51))).await);
    let held = coordinator.held().await.unwrap();
    assert_eq!(held.lessons.len(), 50);
}

#[test]
fn put_drops_a_lesson_whose_id_is_not_its_keys() {
    let stamp = Stamp { seq: 1, by: id(A) };
    let wrong = stamp_key(1);
    let value = || Some(Value::Setting(SettingValue::Lesson(lesson(2))));
    let mut settings = base();
    crate::coordinator::put(&mut settings, &wrong, value(), stamp);
    assert!(settings.lessons.is_empty());
    let mut settings = holding(&[lesson(1)]);
    crate::coordinator::put(&mut settings, &wrong, value(), stamp);
    assert!(settings.lessons.is_empty());
    let right = Some(Value::Setting(SettingValue::Lesson(lesson(1))));
    crate::coordinator::put(&mut settings, &wrong, right, stamp);
    assert_eq!(settings.lessons[&lid(1)], lesson(1));
}

mod protocol_across_restart {
    use super::*;

    fn reopened(dir: &tempfile::TempDir) -> (Arc<Mutex<Store>>, Arc<Coordinator>) {
        let me = id(A);
        let store = Arc::new(Mutex::new(
            Store::open(dir.path().join("foundry.db")).unwrap(),
        ));
        let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
        (store.clone(), Arc::new(Coordinator::new(me, store, peers)))
    }

    fn seeded(kept: &[(u128, u16)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path().join("foundry.db")).unwrap();
        store.apply_settings(holding(&[])).unwrap();
        for (n, protocol) in kept {
            store.note_factory_link(id(*n), *protocol).unwrap();
        }
        dir
    }

    async fn refusal(coordinator: &Coordinator) -> String {
        match coordinator
            .number(Some(EditId::random()), &add(lesson(1)))
            .await
        {
            Err(Unnumbered::Breaks(Refusal { why, .. })) => why,
            Err(Unnumbered::Store { .. }) => panic!("a store error"),
            Ok(_) => panic!("numbered an add that breaks a rule"),
        }
    }

    async fn numbers(coordinator: &Coordinator) {
        match coordinator
            .number(Some(EditId::random()), &add(lesson(1)))
            .await
        {
            Ok(_) => {}
            Err(Unnumbered::Breaks(Refusal { why, .. })) => panic!("refused: {why}"),
            Err(Unnumbered::Store { .. }) => panic!("a store error"),
        }
    }

    #[tokio::test]
    async fn a_kept_protocol_numbers_an_add_with_the_machine_not_linked() {
        let dir = seeded(&[(B, LESSONS_SINCE)]);
        let (_store, coordinator) = reopened(&dir);
        numbers(&coordinator).await;
    }

    #[tokio::test]
    async fn nothing_kept_refuses_an_add_as_not_known() {
        let dir = seeded(&[]);
        let (_store, coordinator) = reopened(&dir);
        let why = refusal(&coordinator).await;
        assert!(why.contains("is not known"), "{why}");
    }

    #[tokio::test(start_paused = true)]
    async fn an_add_refused_for_the_rollout_reaches_the_lessons_queue_as_one_to_wait_out() {
        for kept in [&[][..], &[(B, BEFORE_LESSONS)][..]] {
            let dir = seeded(kept);
            let (_store, coordinator) = reopened(&dir);
            match Edits::edit(&*coordinator, add(lesson(1))).await {
                Err(NotAdded::Again(text)) => {
                    assert!(text.contains("cannot add a lesson while"), "{text}");
                }
                other => panic!("{other:?}"),
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_add_every_listed_machine_can_hold_passes_the_lessons_port() {
        let dir = seeded(&[(B, LESSONS_SINCE)]);
        let (_store, coordinator) = reopened(&dir);
        Edits::edit(&*coordinator, add(lesson(1))).await.unwrap();
    }

    #[tokio::test]
    async fn a_copy_taken_before_a_restart_is_loaded_after_it() {
        let dir = seeded(&[]);
        let (_store, first) = reopened(&dir);
        first
            .take_settings(id(B), LESSONS_SINCE, holding(&[]))
            .await
            .unwrap();
        drop(first);
        let (_store, second) = reopened(&dir);
        assert_eq!(lock(&second.speaks)[&id(B)], LESSONS_SINCE);
        numbers(&second).await;
    }

    #[tokio::test]
    async fn a_lower_protocol_after_a_restart_replaces_the_kept_one() {
        let dir = seeded(&[(B, LESSONS_SINCE)]);
        let (store, coordinator) = reopened(&dir);
        coordinator
            .take_settings(id(B), BEFORE_LESSONS, holding(&[]))
            .await
            .unwrap();
        assert_eq!(
            lock(&store).factory_catch_up(id(B)).unwrap().spoke,
            Some(BEFORE_LESSONS)
        );
        let why = refusal(&coordinator).await;
        assert!(!why.contains("is not known"), "{why}");
        assert!(why.contains(&BEFORE_LESSONS.to_string()), "{why}");
        drop(coordinator);
        let (_store, next) = reopened(&dir);
        let why = refusal(&next).await;
        assert!(!why.contains("is not known"), "{why}");
        assert!(why.contains(&BEFORE_LESSONS.to_string()), "{why}");
    }

    #[tokio::test]
    async fn a_copy_on_the_protocol_already_noted_is_still_merged() {
        let dir = seeded(&[(B, LESSONS_SINCE)]);
        let (store, coordinator) = reopened(&dir);
        let mut theirs = holding(&[lesson(1)]);
        theirs.seq = 1;
        coordinator
            .take_settings(id(B), LESSONS_SINCE, theirs)
            .await
            .unwrap();
        let store = lock(&store);
        assert_eq!(
            store.factory_catch_up(id(B)).unwrap().spoke,
            Some(LESSONS_SINCE)
        );
        assert!(store.settings().unwrap().lessons.contains_key(&lid(1)));
    }

    fn without_the_link_note(dir: &tempfile::TempDir) {
        rusqlite::Connection::open(dir.path().join("foundry.db"))
            .unwrap()
            .execute_batch("DROP TABLE factory_catch_up")
            .unwrap();
    }

    #[tokio::test]
    async fn a_copy_is_taken_when_the_link_note_cannot_be_written() {
        let dir = seeded(&[(B, LESSONS_SINCE)]);
        let (store, coordinator) = reopened(&dir);
        without_the_link_note(&dir);
        let mut theirs = holding(&[lesson(1)]);
        theirs.seq = 1;
        coordinator
            .take_settings(id(B), LESSONS_SINCE, theirs)
            .await
            .unwrap();
        assert!(
            lock(&store)
                .settings()
                .unwrap()
                .lessons
                .contains_key(&lid(1))
        );
        assert_eq!(lock(&coordinator.speaks)[&id(B)], LESSONS_SINCE);
        assert!(lock(&coordinator.taken).contains_key(&id(B)));
    }

    #[tokio::test]
    async fn nothing_is_loaded_when_the_link_notes_cannot_be_read() {
        let dir = seeded(&[(B, LESSONS_SINCE)]);
        without_the_link_note(&dir);
        let (_store, coordinator) = reopened(&dir);
        assert!(lock(&coordinator.speaks).is_empty());
        let why = refusal(&coordinator).await;
        assert!(why.contains("is not known"), "{why}");
    }

    #[tokio::test]
    async fn a_copy_on_another_protocol_leaves_the_catch_up_mark() {
        let dir = seeded(&[(B, LESSONS_SINCE)]);
        Store::open(dir.path().join("foundry.db"))
            .unwrap()
            .factory_caught_up(id(B), LESSONS_SINCE)
            .unwrap();
        let (store, coordinator) = reopened(&dir);
        coordinator
            .take_settings(id(B), BEFORE_LESSONS, holding(&[]))
            .await
            .unwrap();
        assert_eq!(
            lock(&store).factory_catch_up(id(B)).unwrap(),
            crate::store::factory::CatchUp {
                spoke: Some(BEFORE_LESSONS),
                done: Some(LESSONS_SINCE)
            }
        );
    }

    #[tokio::test]
    async fn a_copy_on_a_higher_protocol_notes_the_link_and_no_catch_up() {
        let dir = seeded(&[(B, BEFORE_LESSONS)]);
        let (store, coordinator) = reopened(&dir);
        coordinator
            .take_settings(id(B), LESSONS_SINCE, holding(&[]))
            .await
            .unwrap();
        assert_eq!(
            lock(&store).factory_catch_up(id(B)).unwrap(),
            crate::store::factory::CatchUp {
                spoke: Some(LESSONS_SINCE),
                done: None
            }
        );
    }

    #[tokio::test]
    async fn a_copy_on_a_higher_protocol_leaves_a_lower_catch_up_mark() {
        let dir = seeded(&[(B, BEFORE_LESSONS)]);
        Store::open(dir.path().join("foundry.db"))
            .unwrap()
            .factory_caught_up(id(B), BEFORE_LESSONS)
            .unwrap();
        let (store, coordinator) = reopened(&dir);
        coordinator
            .take_settings(id(B), LESSONS_SINCE, holding(&[]))
            .await
            .unwrap();
        assert_eq!(
            lock(&store).factory_catch_up(id(B)).unwrap(),
            crate::store::factory::CatchUp {
                spoke: Some(LESSONS_SINCE),
                done: Some(BEFORE_LESSONS)
            }
        );
    }

    #[tokio::test]
    async fn a_loaded_lower_protocol_leaves_an_add_uncarried() {
        let dir = seeded(&[(B, BEFORE_LESSONS)]);
        let (_store, coordinator) = reopened(&dir);
        assert_eq!(
            coordinator.uncarried(id(B), &add(lesson(1)), Default::default()),
            Some(BEFORE_LESSONS)
        );
    }

    #[tokio::test]
    async fn a_machine_no_longer_listed_is_not_loaded() {
        let dir = seeded(&[(B, LESSONS_SINCE), (9, LESSONS_SINCE)]);
        let (_store, coordinator) = reopened(&dir);
        let speaks = lock(&coordinator.speaks);
        assert_eq!(speaks.get(&id(B)), Some(&LESSONS_SINCE));
        assert!(!speaks.contains_key(&id(9)));
    }
}
