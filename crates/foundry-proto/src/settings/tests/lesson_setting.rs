use super::*;
use crate::messages::LESSONS_SINCE;

#[test]
fn a_lesson_is_written_with_the_spec_fields() {
    let held = lesson(1);
    let json = serde_json::to_value(&held).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "id": "01".repeat(16),
            "skill": "weekly-deps",
            "text": "- run the audit before the bump",
            "session": "00000000-0000-0000-0000-000000000009",
            "project": "00000000-0000-0000-0000-000000000007",
            "at": 1_700_000_000_000_u64,
            "exported": false,
        })
    );
    assert_round_trip(&held);
    let none = Lesson {
        project: None,
        exported: true,
        ..lesson(2)
    };
    assert_round_trip(&none);
}

#[test]
fn the_lesson_rules_are_4096_bytes_and_50_a_skill() {
    assert_eq!(LESSON_MAX_BYTES, 4096);
    assert_eq!(LESSONS_PER_SKILL, 50);
}

#[test]
fn a_lesson_setting_key_is_written_as_text_and_read_back() {
    let id = LessonId([0xab; 16]);
    let key = SettingKey::Lesson(id);
    let text = format!("lesson:{id}");
    assert_eq!(text, format!("lesson:{}", "ab".repeat(16)));
    assert_eq!(key.to_string(), text);
    assert_eq!(text.parse::<SettingKey>().unwrap(), key);
    assert_round_trip(&key);
    assert!(key.is_lesson());
    assert!(
        !key.is_skill()
            && !key.is_host()
            && !key.is_factory()
            && !key.is_schedule()
            && !key.is_plain()
    );
    let stamp_key = StampKey::Setting(key.clone());
    assert_eq!(text.parse::<StampKey>().unwrap(), stamp_key);
    assert_round_trip(&stamp_key);
    let item = StampKey::Overwritten(key);
    assert_eq!(
        format!("overwritten:{text}").parse::<StampKey>().unwrap(),
        item
    );
    assert_round_trip(&item);
    let upper = format!("lesson:{}", "AB".repeat(16));
    let uuid = format!("lesson:{}", uuid::Uuid::new_v4());
    let short = format!("lesson:{}", "ab".repeat(15));
    for bad in [
        "lesson",
        "lesson:",
        "lesson:nope",
        "lessons:x",
        &upper,
        &uuid,
        &short,
    ] {
        assert!(bad.parse::<SettingKey>().is_err(), "{bad}");
    }
    for key in [
        SettingKey::Priority,
        SettingKey::Host(HostKind::Vims),
        SettingKey::Schedule(ScheduleId::random()),
        SettingKey::Skill(SkillId::random()),
    ] {
        assert!(!key.is_lesson(), "{key}");
    }
}

#[test]
fn a_lesson_key_needs_protocol_13() {
    assert_eq!(SettingKey::Lesson(LessonId([1; 16])).since(), LESSONS_SINCE);
    assert_eq!(LESSONS_SINCE, 13);
}

#[test]
fn each_lesson_edit_names_its_setting_and_the_value_it_leaves() {
    let held = lesson(1);
    let id = held.id;
    let key = StampKey::Setting(SettingKey::Lesson(id));
    let edits = [
        (
            Edit::AddLesson {
                lesson: held.clone(),
            },
            EditValue::Sets(SettingValue::Lesson(held.clone())),
        ),
        (Edit::ExportLesson { id }, EditValue::AdjustsHeld),
        (Edit::RemoveLesson { id }, EditValue::Removes),
    ];
    for (edit, value) in edits {
        assert_eq!(edit.key(), key, "{edit:?}");
        assert_eq!(edit.value(), value, "{edit:?}");
        assert_round_trip(&edit);
    }
    assert_eq!(
        serde_json::from_str::<Edit>(&format!(r#"{{"kind":"export_lesson","id":"{id}"}}"#))
            .unwrap(),
        Edit::ExportLesson { id }
    );
    assert_eq!(
        serde_json::from_str::<Edit>(&format!(r#"{{"kind":"remove_lesson","id":"{id}"}}"#))
            .unwrap(),
        Edit::RemoveLesson { id }
    );
    let add = serde_json::to_value(Edit::AddLesson { lesson: held }).unwrap();
    assert_eq!(add["kind"], "add_lesson");
    assert_eq!(add["lesson"]["skill"], "weekly-deps");
    assert_eq!(
        Edit::Dismiss {
            setting: SettingKey::Lesson(id)
        }
        .key(),
        StampKey::Overwritten(SettingKey::Lesson(id))
    );
}

#[test]
fn shared_settings_hold_the_lessons_by_id() {
    let settings = settings_with_lessons();
    let (id, _) = settings.lessons.iter().next().unwrap();
    let json = serde_json::to_value(&settings).unwrap();
    assert_eq!(json["lessons"][id.to_string()]["skill"], "weekly-deps");
    assert_eq!(json["stamps"][format!("lesson:{id}")]["seq"], 56);
    assert_eq!(
        json["overwritten"][format!("lesson:{id}")]["kept"]["setting"],
        "lesson"
    );
    let mac = settings.machines[0].id;
    assert_eq!(json["lesson_seen"][mac.to_string()], 57, "{json}");
    let read: SharedSettings = serde_json::from_value(json).unwrap();
    assert_eq!(read, settings);
}

#[test]
fn settings_without_lessons_are_written_as_they_were_before_them() {
    let settings = settings_with_skills();
    assert!(settings.lessons.is_empty() && settings.lesson_seen.is_empty());
    let json = serde_json::to_value(&settings).unwrap();
    for field in ["lessons", "lesson_seen"] {
        assert!(json.get(field).is_none(), "{field}: {json}");
    }
    let read: SharedSettings = serde_json::from_value(json).unwrap();
    assert_eq!(read, settings);
}

#[test]
fn a_lesson_at_every_cap_is_at_most_26_kilobytes_on_the_wire_and_a_full_skill_at_most_1300() {
    let largest = |n: u8| Lesson {
        id: LessonId([n; 16]),
        skill: "z".repeat(SKILL_NAME_MAX),
        text: "\u{1}".repeat(LESSON_MAX_BYTES),
        ..lesson(n)
    };
    let edit = serde_json::to_vec(&Edit::AddLesson { lesson: largest(1) }).unwrap();
    assert!(edit.len() > 24 * 1024, "{}", edit.len());
    assert!(edit.len() <= 26 * 1024, "{}", edit.len());
    let plain = serde_json::to_vec(&Edit::AddLesson {
        lesson: Lesson {
            text: "z".repeat(LESSON_MAX_BYTES),
            ..largest(1)
        },
    })
    .unwrap();
    assert!(plain.len() <= 5 * 1024, "{}", plain.len());
    let mut settings = settings_with_skills();
    let by = settings.machines[0].id;
    let before = serde_json::to_vec(&settings).unwrap().len();
    for n in 0..LESSONS_PER_SKILL as u8 {
        let held = largest(n);
        settings.stamps.insert(
            StampKey::Setting(SettingKey::Lesson(held.id)),
            Stamp { seq: u64::MAX, by },
        );
        settings.lessons.insert(held.id, held);
    }
    let after = serde_json::to_vec(&settings).unwrap().len();
    assert!(after - before <= 1300 * 1024, "{}", after - before);
}

#[test]
fn a_copy_with_lessons_at_the_floor_is_the_whole_copy() {
    let settings = settings_with_lessons();
    assert_eq!(
        settings.for_protocol(crate::messages::MIN_PROTOCOL),
        settings
    );
}
