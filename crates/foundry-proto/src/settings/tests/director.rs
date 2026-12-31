use super::*;
use crate::messages::{DIRECTOR_SETTINGS_SINCE, MIN_PROTOCOL, PROTOCOL};

#[test]
fn a_fleet_that_never_saved_the_director_reads_off_off_one_answer_and_not_paused() {
    let none = DirectorSettings::default();
    assert_eq!(none.needs_info, NeedsInfoMode::Off);
    assert_eq!(none.stuck_retry, StuckRetryMode::Off);
    assert_eq!(none.answers_per_issue.get(), 1);
    assert!(!none.paused);
    assert_eq!(none.disputed_finding, DisputedFindingMode::Off);
    assert!(none.is_default());
    assert!(!director_on().is_default());
    let old = r#"{"seq":4,"machines":[],"priority":[],"projects":[],"limits":{}}"#;
    let read: SharedSettings = serde_json::from_str(old).unwrap();
    assert_eq!(read.director, none);
    assert!(read.director_seen.is_empty());
}

#[test]
fn the_director_fields_are_the_fields_of_the_struct_the_web_is_told_about() {
    let decl = <DirectorSettings as ts_rs::TS>::decl(&ts_rs::Config::new());
    let body = decl
        .split_once('{')
        .and_then(|(_, rest)| rest.rsplit_once('}'))
        .map(|(body, _)| body)
        .unwrap();
    let declared: Vec<&str> = body
        .split(',')
        .filter_map(|field| field.split_once(':'))
        .map(|(name, _)| name.trim().trim_end_matches('?'))
        .collect();
    assert_eq!(declared, DirectorSettings::FIELDS, "{decl}");
}

#[test]
fn the_director_fields_are_the_keys_every_value_is_written_with() {
    for settings in [DirectorSettings::default(), director_on()] {
        let json = serde_json::to_value(&settings).unwrap();
        let mut keys: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        let mut fields = DirectorSettings::FIELDS.to_vec();
        keys.sort_unstable();
        fields.sort_unstable();
        assert_eq!(keys, fields);
    }
}

#[test]
fn settings_without_the_director_are_written_as_they_were_before_it() {
    let settings = settings_with_accounts();
    let json = serde_json::to_value(&settings).unwrap();
    for field in ["director", "director_seen"] {
        assert!(json.get(field).is_none(), "{field}: {json}");
    }
    let read: SharedSettings = serde_json::from_value(json).unwrap();
    assert_eq!(read, settings);
}

#[test]
fn shared_settings_hold_the_four_director_values_and_read_them_back() {
    let settings = settings_with_director();
    let json = serde_json::to_value(&settings).unwrap();
    assert_eq!(
        json["director"],
        serde_json::json!({
            "needs_info": "off",
            "stuck_retry": "off",
            "answers_per_issue": 3,
            "paused": true,
            "disputed_finding": "off",
            "compact_at": 150000,
            "days_kept": 7,
        }),
        "{json}"
    );
    assert_eq!(json["stamps"]["director"]["seq"], 66);
    assert_eq!(
        json["overwritten"]["director"]["kept"]["setting"],
        "director"
    );
    assert_eq!(
        json["overwritten"]["director"]["lost"]["value"],
        serde_json::json!({
            "needs_info": "draft",
            "stuck_retry": "send",
            "answers_per_issue": 5,
            "paused": false,
            "disputed_finding": "rule",
            "compact_at": 150000,
            "days_kept": 7,
        })
    );
    let mac = settings.machines[0].id;
    assert_eq!(json["director_seen"][mac.to_string()], 67, "{json}");
    let read: SharedSettings = serde_json::from_value(json).unwrap();
    assert_eq!(read, settings);
}

#[test]
fn a_director_value_left_out_reads_as_its_default() {
    let read: DirectorSettings =
        serde_json::from_value(serde_json::json!({"paused": true})).unwrap();
    assert_eq!(
        read,
        DirectorSettings {
            paused: true,
            ..DirectorSettings::default()
        }
    );
}

#[test]
fn a_mode_word_from_a_later_build_reads_as_off() {
    for words in [
        serde_json::json!({"needs_info": "send"}),
        serde_json::json!({"needs_info": "Off"}),
        serde_json::json!({"stuck_retry": "always"}),
        serde_json::json!({"stuck_retry": ""}),
        serde_json::json!({"disputed_finding": "draft"}),
        serde_json::json!({"disputed_finding": "Rule"}),
        serde_json::json!({"disputed_finding": true}),
    ] {
        let read: DirectorSettings = serde_json::from_value(words.clone()).unwrap();
        assert_eq!(read.needs_info, NeedsInfoMode::Off, "{words}");
        assert_eq!(read.stuck_retry, StuckRetryMode::Off, "{words}");
        assert_eq!(read.disputed_finding, DisputedFindingMode::Off, "{words}");
        assert!(read.has_unread(), "{words}");
        assert!(!read.is_default(), "{words}");
    }
}

#[test]
fn a_director_from_a_later_build_is_written_back_exactly_as_it_was_read() {
    let sent = serde_json::json!({
        "needs_info": "ask",
        "stuck_retry": "draft",
        "answers_per_issue": 9,
        "paused": true,
        "budget": 4,
    });
    let read: DirectorSettings = serde_json::from_value(sent.clone()).unwrap();
    assert!(read.has_unread());
    assert_eq!(read.needs_info, NeedsInfoMode::Off);
    assert_eq!(read.stuck_retry, StuckRetryMode::Draft);
    assert_eq!(read.answers_per_issue.get(), 5);
    assert!(read.paused);
    assert_eq!(serde_json::to_value(&read).unwrap(), sent);
    assert_eq!(read.clone(), read);

    let mut settings = settings_with_director();
    settings.director = serde_json::from_value(serde_json::json!({"needs_info": "ask"})).unwrap();
    let json = serde_json::to_value(&settings).unwrap();
    assert_eq!(json["director"], serde_json::json!({"needs_info": "ask"}));
    let again: SharedSettings = serde_json::from_value(json).unwrap();
    assert_eq!(again, settings);
}

#[test]
fn one_field_this_build_cannot_read_leaves_the_others_as_they_were_sent() {
    let read: DirectorSettings = serde_json::from_value(serde_json::json!({
        "paused": true,
        "needs_info": {"mode": "ask"},
        "answers_per_issue": 3,
        "stuck_retry": "send",
    }))
    .unwrap();
    assert!(read.paused);
    assert_eq!(read.needs_info, NeedsInfoMode::Off);
    assert_eq!(read.answers_per_issue.get(), 3);
    assert_eq!(read.stuck_retry, StuckRetryMode::Send);
    assert!(read.has_unread());
}

#[test]
fn a_paused_this_build_cannot_read_reads_as_paused() {
    for paused in [
        serde_json::json!("yes"),
        serde_json::json!(1),
        serde_json::Value::Null,
        serde_json::json!({"until": 4}),
    ] {
        let sent = serde_json::json!({"paused": paused});
        let read: DirectorSettings = serde_json::from_value(sent.clone()).unwrap();
        assert!(read.paused, "{sent}");
        assert_eq!(serde_json::to_value(&read).unwrap(), sent);
    }
    let read: DirectorSettings =
        serde_json::from_value(serde_json::json!({"paused": false})).unwrap();
    assert!(!read.paused);
}

#[test]
fn the_fields_an_edit_names_land_on_the_held_value_and_keep_what_this_build_cannot_read() {
    let held: DirectorSettings = serde_json::from_value(serde_json::json!({
        "needs_info": "ask",
        "stuck_retry": "draft",
        "answers_per_issue": 9,
        "paused": false,
        "budget": 4,
    }))
    .unwrap();
    let sent = DirectorSettings::new(
        NeedsInfoMode::Off,
        StuckRetryMode::Off,
        AnswersPerIssue::new(2).unwrap(),
        true,
        DisputedFindingMode::Off,
    );
    let paused = sent.onto(&held, &["paused".to_owned()]);
    assert!(paused.paused);
    assert!(paused.has_unread());
    assert_eq!(
        serde_json::to_value(&paused).unwrap(),
        serde_json::json!({
            "needs_info": "ask",
            "stuck_retry": "draft",
            "answers_per_issue": 9,
            "paused": true,
            "budget": 4,
        })
    );
    let both = sent.onto(
        &held,
        &["answers_per_issue".to_owned(), "needs_info".to_owned()],
    );
    assert_eq!(
        serde_json::to_value(&both).unwrap(),
        serde_json::json!({
            "needs_info": "off",
            "stuck_retry": "draft",
            "answers_per_issue": 2,
            "paused": false,
            "budget": 4,
        })
    );
    assert_eq!(sent.onto(&held, &[]), held);

    let later: DirectorSettings = serde_json::from_value(serde_json::json!({"budget": 7})).unwrap();
    let budget = later.onto(&held, &["budget".to_owned()]);
    assert_eq!(serde_json::to_value(&budget).unwrap()["budget"], 7);
    let gone = sent.onto(&held, &["budget".to_owned()]);
    assert!(serde_json::to_value(&gone).unwrap().get("budget").is_none());

    let plain = DirectorSettings::default();
    let onto_plain = sent.onto(&plain, &["paused".to_owned()]);
    assert_eq!(
        onto_plain,
        DirectorSettings {
            paused: true,
            ..DirectorSettings::default()
        }
    );
    assert!(!onto_plain.has_unread());
}

#[test]
fn a_field_changed_in_place_is_written_over_what_was_read_and_the_rest_kept() {
    let mut held: DirectorSettings = serde_json::from_value(serde_json::json!({
        "needs_info": "ask",
        "answers_per_issue": 9,
        "paused": false,
        "budget": 4,
    }))
    .unwrap();
    held.paused = true;
    held.stuck_retry = StuckRetryMode::Send;
    assert_eq!(
        serde_json::to_value(&held).unwrap(),
        serde_json::json!({
            "needs_info": "ask",
            "stuck_retry": "send",
            "answers_per_issue": 9,
            "paused": true,
            "budget": 4,
        })
    );
}

#[test]
fn a_director_this_build_reads_whole_is_not_from_a_later_build() {
    let all = serde_json::json!({
        "needs_info": "draft",
        "stuck_retry": "send",
        "answers_per_issue": 4,
        "paused": true,
        "disputed_finding": "rule",
        "compact_at": 150000,
        "days_kept": 7,
    });
    let read: DirectorSettings = serde_json::from_value(all.clone()).unwrap();
    assert!(!read.has_unread());
    assert_eq!(serde_json::to_value(&read).unwrap(), all);

    let some: DirectorSettings =
        serde_json::from_value(serde_json::json!({"paused": true})).unwrap();
    assert!(!some.has_unread());
    assert_eq!(
        serde_json::to_value(&some).unwrap(),
        serde_json::json!({
            "needs_info": "off",
            "stuck_retry": "off",
            "answers_per_issue": 1,
            "paused": true,
            "disputed_finding": "off",
            "compact_at": 150000,
            "days_kept": 7,
        })
    );
    assert!(!DirectorSettings::default().has_unread());
}

#[test]
fn an_answer_count_outside_one_to_five_is_brought_within_it_when_read() {
    for (sent, read) in [
        ("0", 1u8),
        ("6", 5),
        ("255", 5),
        ("1000", 5),
        ("18446744073709551615", 5),
        ("-1", 1),
        ("2.5", 1),
        (r#""3""#, 1),
        ("null", 1),
    ] {
        let got: AnswersPerIssue = serde_json::from_str(sent).unwrap();
        assert_eq!(got.get(), read, "{sent}");
    }
    for count in [0u8, 6, 255] {
        assert_eq!(AnswersPerIssue::new(count), None);
    }
    for count in 1u8..=5 {
        let read: AnswersPerIssue = serde_json::from_str(&count.to_string()).unwrap();
        assert_eq!(read.get(), count);
        assert_eq!(serde_json::to_string(&read).unwrap(), count.to_string());
    }
    assert_eq!(AnswersPerIssue::FIRST, 1);
    assert_eq!(AnswersPerIssue::LAST, 5);
}

#[test]
fn settings_from_a_later_build_with_a_new_mode_and_a_higher_count_still_load_whole() {
    let held = settings_with_director();
    let mut json = serde_json::to_value(&held).unwrap();
    json["director"] = serde_json::json!({
        "needs_info": "send",
        "stuck_retry": "always",
        "answers_per_issue": 9,
        "paused": true,
    });
    let read: SharedSettings = serde_json::from_value(json).unwrap();
    assert_eq!(read.director.needs_info, NeedsInfoMode::Off);
    assert_eq!(read.director.stuck_retry, StuckRetryMode::Off);
    assert_eq!(read.director.answers_per_issue.get(), 5);
    assert!(read.director.paused);
    assert!(read.director.has_unread());
    assert_eq!(read.machines, held.machines);
    assert_eq!(read.stamps, held.stamps);
}

#[test]
fn each_mode_names_its_wire_word() {
    for mode in [NeedsInfoMode::Off, NeedsInfoMode::Draft] {
        assert_eq!(
            serde_json::to_value(mode).unwrap(),
            serde_json::Value::from(mode.as_str())
        );
    }
    for mode in [
        StuckRetryMode::Off,
        StuckRetryMode::Draft,
        StuckRetryMode::Send,
    ] {
        assert_eq!(
            serde_json::to_value(mode).unwrap(),
            serde_json::Value::from(mode.as_str())
        );
    }
    for mode in [DisputedFindingMode::Off, DisputedFindingMode::Rule] {
        assert_eq!(
            serde_json::to_value(mode).unwrap(),
            serde_json::Value::from(mode.as_str())
        );
    }
    assert_eq!(DisputedFindingMode::Rule.as_str(), "rule");
    assert_eq!(NeedsInfoMode::Draft.as_str(), "draft");
    assert_eq!(StuckRetryMode::Send.as_str(), "send");
}

#[test]
fn the_director_key_is_written_as_text_and_belongs_to_the_director_family() {
    let key = SettingKey::Director;
    assert_eq!(key.to_string(), "director");
    assert_eq!("director".parse::<SettingKey>().unwrap(), key);
    assert_round_trip(&key);
    assert_eq!(key.family(), Some(Family::Director));
    assert!(key.is_director() && !key.is_plain() && !key.is_account());
    assert_eq!(key.since(), DIRECTOR_SETTINGS_SINCE);
    assert_eq!(Family::Director.since(), DIRECTOR_SETTINGS_SINCE);
    assert_eq!(Family::Director.name(), "director");
    assert_eq!(
        "overwritten:director".parse::<StampKey>().unwrap(),
        StampKey::Overwritten(key)
    );
    for bad in ["director:", "director:x", "directors", "Director"] {
        assert!(bad.parse::<SettingKey>().is_err(), "{bad}");
    }
    for other in [SettingKey::Factory, SettingKey::AccountDefaults] {
        assert!(!other.is_director(), "{other}");
    }
    const { assert!(DIRECTOR_SETTINGS_SINCE <= PROTOCOL) };
}

#[test]
fn a_director_edit_names_the_fields_it_changes_and_one_written_before_it_names_none() {
    let edit = Edit::SetDirector {
        settings: director_on(),
        fields: vec!["paused".to_owned()],
    };
    assert_round_trip(&edit);
    assert_eq!(
        serde_json::to_value(&edit).unwrap()["fields"],
        serde_json::json!(["paused"])
    );
    assert_eq!(
        edit.value(),
        EditValue::Sets(SettingValue::Director(director_on()))
    );
    let before: Edit = serde_json::from_value(serde_json::json!({
        "kind": "set_director",
        "settings": {"paused": true},
    }))
    .unwrap();
    match before {
        Edit::SetDirector { settings, fields } => {
            assert!(settings.paused);
            assert!(fields.is_empty());
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_director_edit_sets_the_whole_setting() {
    let edit = Edit::SetDirector {
        settings: director_on(),
        fields: Vec::new(),
    };
    assert_eq!(edit.key(), StampKey::Setting(SettingKey::Director));
    assert_eq!(
        edit.value(),
        EditValue::Sets(SettingValue::Director(director_on()))
    );
    assert_round_trip(&edit);
    assert_eq!(
        serde_json::to_value(&edit).unwrap(),
        serde_json::json!({
            "kind": "set_director",
            "settings": {
                "needs_info": "off",
                "stuck_retry": "off",
                "answers_per_issue": 3,
                "paused": true,
                "disputed_finding": "off",
                "compact_at": 150000,
                "days_kept": 7,
            },
        })
    );
}

#[test]
fn a_copy_for_director_settings_since_is_the_whole_copy() {
    let settings = settings_with_director();
    assert_eq!(settings.for_protocol(DIRECTOR_SETTINGS_SINCE), settings);
    assert_eq!(settings.for_protocol(PROTOCOL), settings);
}

#[test]
fn a_copy_below_director_settings_since_holds_nothing_of_the_director_and_the_rest_unharmed() {
    let settings = settings_with_director();
    let mut bare = settings.clone();
    bare.director = DirectorSettings::default();
    bare.director_seen.clear();
    bare.stamps.retain(|key, _| !key.setting().is_director());
    bare.overwritten.retain(|key, _| !key.is_director());
    assert_eq!(settings.for_protocol(DIRECTOR_SETTINGS_SINCE - 1), bare);
    for protocol in MIN_PROTOCOL..DIRECTOR_SETTINGS_SINCE {
        let copy = settings.for_protocol(protocol);
        let json = serde_json::to_value(&copy).unwrap();
        for field in ["director", "director_seen"] {
            assert!(json.get(field).is_none(), "protocol {protocol}, {field}");
        }
        assert!(
            copy.stamps.keys().all(|key| !key.setting().is_director()),
            "protocol {protocol}"
        );
        assert!(
            copy.overwritten.keys().all(|key| !key.is_director()),
            "protocol {protocol}"
        );
    }
}
mod director_thread {
    use super::*;

    fn known_without_them(settings: &DirectorSettings) -> DirectorWords {
        let mut known = settings.written();
        assert!(known.remove("compact_at").is_some());
        assert!(known.remove("days_kept").is_some());
        known
    }

    fn chosen() -> DirectorWords {
        let serde_json::Value::Object(words) = serde_json::json!({
            "needs_info": "draft",
            "stuck_retry": "off",
            "answers_per_issue": 2,
            "paused": false,
            "disputed_finding": "rule",
            "compact_at": 90001,
            "days_kept": 11,
        }) else {
            panic!("not an object");
        };
        words
    }

    #[test]
    fn a_director_that_never_named_them_reads_150000_tokens_and_7_days() {
        assert_eq!(CompactAt::default().get(), 150_000);
        assert_eq!(DaysKept::default().get(), 7);
        assert_eq!(DirectorSettings::default().compact_at.get(), 150_000);
        assert_eq!(DirectorSettings::default().days_kept.get(), 7);
        let read: DirectorSettings = serde_json::from_value(serde_json::json!({
            "needs_info": "draft",
            "stuck_retry": "send",
            "answers_per_issue": 2,
            "paused": false,
            "disputed_finding": "rule",
        }))
        .unwrap();
        assert_eq!(read.compact_at.get(), 150_000);
        assert_eq!(read.days_kept.get(), 7);
        assert!(!read.has_unread());
    }

    #[test]
    fn compact_at_takes_50000_to_500000_tokens() {
        assert_eq!(CompactAt::new(50_000).unwrap().get(), 50_000);
        assert_eq!(CompactAt::new(500_000).unwrap().get(), 500_000);
        assert_eq!(CompactAt::new(49_999), None);
        assert_eq!(CompactAt::new(500_001), None);
    }

    #[test]
    fn days_kept_takes_1_to_14_days() {
        assert_eq!(DaysKept::new(1).unwrap().get(), 1);
        assert_eq!(DaysKept::new(14).unwrap().get(), 14);
        assert_eq!(DaysKept::new(0), None);
        assert_eq!(DaysKept::new(15), None);
    }

    #[test]
    fn a_stored_number_outside_the_bounds_is_brought_within_them_and_any_other_value_is_the_default()
     {
        for (sent, tokens, days) in [
            ("-1", 50_000u32, 1u8),
            ("0", 50_000, 1),
            ("9", 50_000, 9),
            ("49999", 50_000, 14),
            ("50000", 50_000, 14),
            ("90001", 90_001, 14),
            ("500000", 500_000, 14),
            ("500001", 500_000, 14),
            ("4294967297", 500_000, 14),
            ("18446744073709551615", 500_000, 14),
            ("2.5", 150_000, 7),
            (r#""90000""#, 150_000, 7),
            ("null", 150_000, 7),
        ] {
            let json = format!(r#"{{"compact_at":{sent},"days_kept":{sent}}}"#);
            let read: DirectorSettings = serde_json::from_str(&json).unwrap();
            assert_eq!(read.compact_at.get(), tokens, "{sent}");
            assert_eq!(read.days_kept.get(), days, "{sent}");
        }
    }

    #[test]
    fn a_build_without_them_keeps_both_when_it_saves_the_fields_it_knows() {
        let sent = chosen();
        let read = known_without_them(&DirectorSettings::read(&sent));
        assert!(!read_whole(&sent, &read));
        let saved = known_without_them(&DirectorSettings {
            paused: true,
            ..DirectorSettings::read(&sent)
        });
        let written = write_over(sent.clone(), &read, saved);
        let mut expected = sent;
        expected.insert("paused".to_owned(), true.into());
        assert_eq!(written, expected);
        let back = DirectorSettings::from(written);
        assert!(back.paused);
        assert_eq!(back.compact_at.get(), 90_001);
        assert_eq!(back.days_kept.get(), 11);
        assert!(!back.has_unread());
    }

    #[test]
    fn an_edit_from_a_build_without_them_keeps_both() {
        let held: DirectorSettings =
            serde_json::from_value(serde_json::Value::Object(chosen())).unwrap();
        let older = serde_json::json!({
            "kind": "set_director",
            "settings": {
                "needs_info": "draft",
                "stuck_retry": "off",
                "answers_per_issue": 2,
                "paused": true,
                "disputed_finding": "rule",
            },
            "fields": ["paused"],
        });
        let Edit::SetDirector { settings, fields } = serde_json::from_value::<Edit>(older).unwrap()
        else {
            panic!("not a director edit");
        };
        let landed = settings.onto(&held, &fields);
        assert!(landed.paused);
        assert_eq!(landed.compact_at.get(), 90_001);
        assert_eq!(landed.days_kept.get(), 11);
    }

    #[test]
    fn an_edit_that_names_one_of_them_changes_that_one_alone() {
        let held: DirectorSettings =
            serde_json::from_value(serde_json::Value::Object(chosen())).unwrap();
        let sent = DirectorSettings {
            compact_at: CompactAt::new(200_000).unwrap(),
            days_kept: DaysKept::new(3).unwrap(),
            ..DirectorSettings::default()
        };
        for (field, tokens, days) in [("compact_at", 200_000, 11), ("days_kept", 90_001, 3)] {
            let landed = sent.onto(&held, &[field.to_owned()]);
            assert_eq!(landed.compact_at.get(), tokens, "{field}");
            assert_eq!(landed.days_kept.get(), days, "{field}");
            assert_eq!(landed.needs_info, NeedsInfoMode::Draft);
            assert_eq!(landed.disputed_finding, DisputedFindingMode::Rule);
        }
    }
}

mod disputed_finding {
    use super::*;

    #[test]
    fn a_director_that_never_named_the_mode_reads_it_as_off() {
        assert_eq!(DisputedFindingMode::default(), DisputedFindingMode::Off);
        let read: DirectorSettings = serde_json::from_value(serde_json::json!({
            "needs_info": "draft",
            "stuck_retry": "send",
            "answers_per_issue": 2,
            "paused": false,
        }))
        .unwrap();
        assert_eq!(read.disputed_finding, DisputedFindingMode::Off);
        assert!(!read.has_unread());
        let ruling = DirectorSettings::new(
            NeedsInfoMode::Off,
            StuckRetryMode::Off,
            AnswersPerIssue::default(),
            false,
            DisputedFindingMode::Rule,
        );
        assert!(!ruling.is_default());
        assert_eq!(
            serde_json::to_value(&ruling).unwrap()["disputed_finding"],
            "rule"
        );
    }

    #[test]
    fn a_director_with_the_mode_and_a_later_word_is_written_back_exactly_as_it_was_read() {
        let sent = r#"{"needs_info":"off","stuck_retry":"off","answers_per_issue":1,"paused":false,"disputed_finding":"rule","later":1}"#;
        let read: DirectorSettings = serde_json::from_str(sent).unwrap();
        assert_eq!(read.disputed_finding, DisputedFindingMode::Rule);
        assert!(read.has_unread());
        assert_eq!(
            serde_json::to_value(&read).unwrap(),
            serde_json::from_str::<serde_json::Value>(sent).unwrap()
        );
    }

    #[test]
    fn an_edit_from_a_build_without_the_mode_that_names_only_pause_keeps_rule() {
        let held = DirectorSettings::new(
            NeedsInfoMode::Draft,
            StuckRetryMode::Off,
            AnswersPerIssue::new(2).unwrap(),
            false,
            DisputedFindingMode::Rule,
        );
        let older = serde_json::json!({
            "kind": "set_director",
            "settings": {
                "needs_info": "draft",
                "stuck_retry": "off",
                "answers_per_issue": 2,
                "paused": true,
            },
            "fields": ["paused"],
        });
        let Edit::SetDirector { settings, fields } = serde_json::from_value::<Edit>(older).unwrap()
        else {
            panic!("not a director edit");
        };
        assert_eq!(fields, ["paused"]);
        let landed = settings.onto(&held, &fields);
        assert_eq!(landed.disputed_finding, DisputedFindingMode::Rule);
        assert!(landed.paused);
    }
}
