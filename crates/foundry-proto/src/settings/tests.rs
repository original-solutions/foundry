use super::*;
use crate::factory::{
    HostKind, HostOptions, HostSettings, IdentityKey, MergeQueue, ProjectHost, ProjectQueue,
    Provider, VimsOptions, VimsSettings,
};
use crate::{assert_round_trip, parse_error};

mod known_efforts {
    use super::*;

    #[test]
    fn the_efforts_are_the_five_claude_code_takes_in_order() {
        assert_eq!(EFFORTS, ["low", "medium", "high", "xhigh", "max"]);
    }

    #[test]
    fn the_known_models_are_the_four_aliases_then_two_versions_of_each_family() {
        assert_eq!(
            KNOWN_MODELS.to_vec(),
            [
                "opus",
                "sonnet",
                "haiku",
                "fable",
                "claude-opus-5-6",
                "claude-opus-5-5",
                "claude-sonnet-5-6",
                "claude-sonnet-5-5",
                "claude-haiku-5-5",
                "claude-haiku-4-5-20251001",
                "claude-fable-5-2",
                "claude-fable-5-1",
            ]
        );
    }

    #[test]
    fn is_effort_takes_each_listed_effort_exactly() {
        for effort in EFFORTS {
            assert!(is_effort(effort), "{effort}");
        }
        for effort in ["", "High", " high", "high ", "hihg", "ultra", "auto"] {
            assert!(!is_effort(effort), "{effort:?}");
        }
    }
}

mod schedule_effort {
    use super::*;

    #[test]
    fn a_schedule_with_an_effort_writes_it_and_reads_it_back() {
        let mut held = schedule(ProjectId::random());
        held.effort = Some("high".into());
        let written = serde_json::to_value(&held).unwrap();
        assert_eq!(written["effort"], "high", "{written}");
        let read: Schedule = serde_json::from_value(written).unwrap();
        assert_eq!(read, held);
    }

    #[test]
    fn a_schedule_with_no_effort_writes_no_effort_key() {
        let held = schedule(ProjectId::random());
        assert_eq!(held.effort, None);
        let written = serde_json::to_value(&held).unwrap();
        assert!(written.get("effort").is_none(), "{written}");
    }

    #[test]
    fn a_schedule_written_before_the_effort_reads_with_none() {
        let held = schedule(ProjectId::random());
        let mut written = serde_json::to_value(&held).unwrap();
        written.as_object_mut().unwrap().remove("effort");
        let read: Schedule = serde_json::from_value(written).unwrap();
        assert_eq!(read.effort, None);
        assert_eq!(read, held);
    }

    #[test]
    fn a_schedule_change_carries_its_effort_and_one_without_reads_with_none() {
        let change = Edit::ChangeSchedule {
            id: ScheduleId::random(),
            model: "sonnet".into(),
            prompt: "Triage the old issues.".into(),
            when: When::Day {
                hour: Hour::new(15).unwrap(),
                minute: Minute::new(0).unwrap(),
            },
            effort: Some("max".into()),
            limit_minutes: None,
            on_limit: None,
        };
        let written = serde_json::to_value(&change).unwrap();
        assert_eq!(written["effort"], "max", "{written}");
        assert_eq!(
            serde_json::from_value::<Edit>(written.clone()).unwrap(),
            change
        );
        let mut older = written;
        older.as_object_mut().unwrap().remove("effort");
        let Edit::ChangeSchedule { effort, .. } = serde_json::from_value(older).unwrap() else {
            panic!("not a schedule change");
        };
        assert_eq!(effort, None);
        let Edit::ChangeSchedule {
            id,
            model,
            prompt,
            when,
            ..
        } = change
        else {
            unreachable!()
        };
        let none = Edit::ChangeSchedule {
            id,
            model,
            prompt,
            when,
            effort: None,
            limit_minutes: None,
            on_limit: None,
        };
        let written = serde_json::to_value(&none).unwrap();
        assert!(written.get("effort").is_none(), "{written}");
    }
}

mod removed_machines {
    use super::*;

    fn id(n: u128) -> MachineId {
        MachineId(uuid::Uuid::from_u128(n))
    }

    fn stamped(listed: &[u128], stamped: &[u128]) -> SharedSettings {
        SharedSettings {
            machines: listed
                .iter()
                .map(|n| Machine {
                    id: id(*n),
                    name: format!("m{n}"),
                    address: format!("100.64.0.{n}"),
                    key: Hex::default(),
                })
                .collect(),
            stamps: stamped
                .iter()
                .map(|n| {
                    (
                        StampKey::Setting(SettingKey::Machine(id(*n))),
                        Stamp { seq: 1, by: id(1) },
                    )
                })
                .chain([(
                    StampKey::Setting(SettingKey::Limits(id(5))),
                    Stamp { seq: 2, by: id(1) },
                )])
                .collect(),
            ..SharedSettings::default()
        }
    }

    #[test]
    fn a_machine_stamped_and_not_listed_is_removed_and_no_other_is() {
        let held = stamped(&[1, 2], &[1, 2, 3, 4]);
        assert_eq!(held.removed().collect::<Vec<_>>(), [id(3), id(4)]);
        assert!(held.is_removed(id(3)) && held.is_removed(id(4)));
        assert!(!held.is_removed(id(1)) && !held.is_removed(id(2)));
        assert!(!held.is_removed(id(5)));
        assert!(!held.is_removed(id(6)));
    }
}

mod machine_name {
    use super::*;

    #[test]
    fn a_machine_is_named_by_the_settings_else_by_its_id() {
        let settings = settings();
        let listed = settings.machines[1].id;
        assert_eq!(settings.machine_name(listed), "vps");
        let unknown = MachineId(uuid::Uuid::from_u128(0x5));
        assert_eq!(settings.machine_name(unknown), unknown.to_string());
    }
}

mod behind {
    use super::*;
    use crate::messages::{HOST_SESSIONS_SINCE, RELAY_TURNS_SINCE};

    fn id(n: u128) -> MachineId {
        MachineId(uuid::Uuid::from_u128(n))
    }

    fn listing(ids: &[u128]) -> SharedSettings {
        SharedSettings {
            machines: ids
                .iter()
                .map(|n| Machine {
                    id: id(*n),
                    name: format!("m{n}"),
                    address: format!("100.64.0.{n}"),
                    key: Hex::default(),
                })
                .collect(),
            ..SharedSettings::default()
        }
    }

    fn speaking(protocols: &[(u128, u16)]) -> BTreeMap<MachineId, u16> {
        protocols.iter().map(|(n, p)| (id(*n), *p)).collect()
    }

    #[test]
    fn names_behind_lists_every_listed_peer_below_the_protocol_or_not_known() {
        let held = listing(&[1, 5, 6, 7]);
        let me = id(1);
        let below = HOST_SESSIONS_SINCE - 1;
        let some = speaking(&[(1, below), (5, below), (6, HOST_SESSIONS_SINCE), (9, below)]);
        assert_eq!(
            held.names_behind(me, &some, HOST_SESSIONS_SINCE),
            ["m5", "m7"]
        );
        let all = speaking(&[
            (5, HOST_SESSIONS_SINCE),
            (6, RELAY_TURNS_SINCE),
            (7, HOST_SESSIONS_SINCE),
        ]);
        assert!(held.names_behind(me, &all, HOST_SESSIONS_SINCE).is_empty());
    }

    #[test]
    fn behind_names_the_first_listed_peer_below_the_protocol_or_not_known() {
        let held = listing(&[1, 5, 6]);
        let me = id(1);
        let below = HOST_SESSIONS_SINCE - 1;
        assert_eq!(
            held.behind(
                me,
                &speaking(&[(5, HOST_SESSIONS_SINCE), (6, RELAY_TURNS_SINCE)]),
                HOST_SESSIONS_SINCE
            ),
            None
        );
        assert_eq!(
            held.behind(
                me,
                &speaking(&[(5, below), (6, HOST_SESSIONS_SINCE)]),
                HOST_SESSIONS_SINCE
            ),
            Some((id(5), Some(below)))
        );
        assert_eq!(
            held.behind(
                me,
                &speaking(&[(5, HOST_SESSIONS_SINCE)]),
                HOST_SESSIONS_SINCE
            ),
            Some((id(6), None))
        );
        assert_eq!(
            held.behind(
                me,
                &speaking(&[(5, HOST_SESSIONS_SINCE), (6, HOST_SESSIONS_SINCE)]),
                HOST_SESSIONS_SINCE
            ),
            None
        );
        assert_eq!(
            held.behind(
                me,
                &speaking(&[
                    (1, below),
                    (5, HOST_SESSIONS_SINCE),
                    (6, HOST_SESSIONS_SINCE)
                ]),
                HOST_SESSIONS_SINCE
            ),
            None
        );
    }
}

#[test]
fn only_a_key_that_is_not_factory_host_or_schedule_is_plain() {
    let plain = [
        SettingKey::Machine(MachineId::random()),
        SettingKey::Priority,
        SettingKey::Project(ProjectId::random()),
        SettingKey::Limits(MachineId::random()),
    ];
    let not_plain = [
        SettingKey::Factory,
        SettingKey::ProjectFactory(ProjectId::random()),
        SettingKey::Host(HostKind::Vims),
        SettingKey::ProjectHost(ProjectId::random()),
        SettingKey::Schedule(ScheduleId::random()),
        SettingKey::Skill(SkillId::random()),
        SettingKey::Lesson(LessonId([1; 16])),
        SettingKey::AccountOrder(Provider::Claude),
        SettingKey::AccountDisabled(Provider::Claude),
        SettingKey::AccountRemoved(Provider::Claude),
        SettingKey::AccountDefaults,
        SettingKey::Director,
        SettingKey::Learning(ProjectId::random(), 1),
        SettingKey::Paused(MachineId::random()),
        SettingKey::Council,
        SettingKey::Away,
        SettingKey::ProjectQueue(ProjectId::random()),
        SettingKey::Dismissed("factory_idle:one".into()),
    ];
    assert!(plain.iter().all(SettingKey::is_plain));
    assert!(not_plain.iter().all(|key| !key.is_plain()));
}

mod settings_family;

#[test]
fn a_host_kind_name_is_never_read_as_a_project_id() {
    for kind in HostKind::ALL {
        assert!(
            kind.as_str().parse::<uuid::Uuid>().is_err(),
            "{kind} parses as an id"
        );
        let key = format!("host:{kind}").parse::<SettingKey>().unwrap();
        assert_eq!(key, SettingKey::Host(*kind));
        assert_eq!(key.to_string(), format!("host:{kind}"));
    }
    let project = ProjectId::random();
    let key = format!("host:{project}").parse::<SettingKey>().unwrap();
    assert_eq!(key, SettingKey::ProjectHost(project));
}

#[test]
fn an_hour_is_zero_to_23_and_written_as_a_bare_number() {
    for hour in [0u8, 9, 23] {
        let read: Hour = serde_json::from_str(&hour.to_string()).unwrap();
        assert_eq!(read.get(), hour);
        assert_eq!(Hour::new(hour), Some(read));
        assert_eq!(serde_json::to_string(&read).unwrap(), hour.to_string());
    }
    for hour in [24u8, 25, 255] {
        assert_eq!(Hour::new(hour), None);
        let error = parse_error::<Hour>(&hour.to_string());
        assert!(error.contains(&hour.to_string()), "{error}");
        assert!(error.contains("0 to 23"), "{error}");
    }
    assert!(serde_json::from_str::<Hour>("-1").is_err());
    assert!(serde_json::from_str::<Hour>("256").is_err());
    assert!(serde_json::from_str::<Hour>("\"9\"").is_err());
}

#[test]
fn a_minute_is_zero_to_59_and_written_as_a_bare_number() {
    for minute in [0u8, 30, 59] {
        let read: Minute = serde_json::from_str(&minute.to_string()).unwrap();
        assert_eq!(read.get(), minute);
        assert_eq!(Minute::new(minute), Some(read));
        assert_eq!(serde_json::to_string(&read).unwrap(), minute.to_string());
    }
    for minute in [60u8, 61, 255] {
        assert_eq!(Minute::new(minute), None);
        let error = parse_error::<Minute>(&minute.to_string());
        assert!(error.contains(&minute.to_string()), "{error}");
        assert!(error.contains("0 to 59"), "{error}");
    }
    assert!(serde_json::from_str::<Minute>("-1").is_err());
}

#[test]
fn a_schedule_time_out_of_range_is_refused_on_read_and_written_as_before() {
    let day = When::Day {
        hour: Hour::new(23).unwrap(),
        minute: Minute::new(59).unwrap(),
    };
    let json = serde_json::json!({ "every": "day", "hour": 23, "minute": 59 });
    assert_eq!(serde_json::to_value(day).unwrap(), json);
    assert_eq!(serde_json::from_value::<When>(json).unwrap(), day);
    for refused in [
        serde_json::json!({ "every": "day", "hour": 24, "minute": 0 }),
        serde_json::json!({ "every": "weekday", "hour": 9, "minute": 60 }),
        serde_json::json!({ "every": "week", "day": "mon", "hour": 200, "minute": 0 }),
    ] {
        assert!(
            serde_json::from_value::<When>(refused.clone()).is_err(),
            "{refused}"
        );
    }
}

pub(crate) fn settings() -> SharedSettings {
    let mac = MachineId::random();
    let vps = MachineId::random();
    SharedSettings {
        seq: 42,
        machines: vec![
            Machine {
                id: mac,
                name: "trilogy-mac".into(),
                address: "100.64.0.1".into(),
                key: Hex::default(),
            },
            Machine {
                id: vps,
                name: "vps".into(),
                address: "100.64.0.2".into(),
                key: Hex::default(),
            },
        ],
        priority: vec![vps, mac],
        projects: vec![Project {
            id: ProjectId::random(),
            name: "foundry".into(),
            repo: "https://github.com/original-solutions/foundry.git".into(),
        }],
        limits: [(
            mac,
            Limits {
                max_sessions: 6,
                max_load_per_core: 1.0,
                min_free_disk: Bytes(20 * 1024 * 1024 * 1024),
            },
        )]
        .into(),
        stamps: [
            (
                StampKey::Setting(SettingKey::Machine(mac)),
                Stamp { seq: 40, by: vps },
            ),
            (
                StampKey::Setting(SettingKey::Priority),
                Stamp { seq: 42, by: mac },
            ),
            (
                StampKey::Overwritten(SettingKey::Limits(vps)),
                Stamp { seq: 41, by: vps },
            ),
        ]
        .into(),
        seen: [(mac, 42), (vps, 41)].into(),
        overwritten: [(
            SettingKey::Limits(vps),
            Overwritten {
                kept: None,
                lost: Some(SettingValue::Limits(Limits {
                    max_sessions: 2,
                    max_load_per_core: 0.5,
                    min_free_disk: Bytes(1),
                })),
                lost_stamp: Stamp { seq: 40, by: vps },
            },
        )]
        .into(),
        numbered: [(EditId::random(), Stamp { seq: 42, by: mac })].into(),
        factory: None,
        pool_stamp: Stamp::NONE,
        defaults_stamp: Stamp::NONE,
        defaults_origin: Stamp::NONE,
        project_factory: BTreeMap::new(),
        own_stamps: BTreeMap::new(),
        tracker_stamps: BTreeMap::new(),
        factory_seen: Box::default(),
        host: BTreeMap::new(),
        project_host: BTreeMap::new(),
        host_seen: Box::default(),
        schedules: BTreeMap::new(),
        schedule_seen: Box::default(),
        skills: BTreeMap::new(),
        skill_seen: Box::default(),
        lessons: BTreeMap::new(),
        lesson_seen: Box::default(),
        accounts: AccountSettings::default(),
        account_seen: Box::default(),
        director: DirectorSettings::default(),
        director_seen: Box::default(),
        learnings: BTreeMap::new(),
        learning_seen: Box::default(),
        paused: BTreeSet::new(),
        pause_seen: Box::default(),
        council: CouncilSettings::default(),
        council_seen: Box::default(),
        away: None,
        away_seen: Box::default(),
        codex_seen: Box::default(),
        queue_seen: Box::default(),
        dismissed: BTreeSet::new(),
        dismissed_seen: Box::default(),
        fleet_limits: None,
        fleet_limits_seen: Box::default(),
        scripts: BTreeMap::new(),
        scripts_stopped: false,
        script_seen: Box::default(),
    }
}

#[test]
fn a_project_is_found_by_its_id_and_an_unknown_id_finds_none() {
    let settings = settings();
    let held = &settings.projects[0];
    assert_eq!(settings.project(held.id), Some(held));
    assert_eq!(settings.project(ProjectId::random()), None);
}

#[test]
fn a_project_is_found_by_its_name_trimmed_and_in_any_case() {
    let mut settings = settings();
    settings.projects[0].name = " Foundry ".into();
    let id = settings.projects[0].id;
    for name in ["foundry", "  FOUNDRY", "fOuNdRy\t"] {
        assert_eq!(
            settings.project_named(name).map(|p| p.id),
            Some(id),
            "{name:?}"
        );
    }
    for name in ["found", "foundry2", "", "foun dry"] {
        assert_eq!(settings.project_named(name), None, "{name:?}");
    }
}

#[test]
fn a_projects_priority_is_its_factory_settings_or_normal_without_one() {
    let mut settings = settings();
    let id = settings.projects[0].id;
    assert_eq!(settings.priority_of(id), Priority::Normal);
    settings.project_factory.insert(
        id,
        ProjectFactory {
            priority: Priority::High,
            ..Default::default()
        },
    );
    assert_eq!(settings.priority_of(id), Priority::High);
    settings.project_factory.get_mut(&id).unwrap().priority = Priority::Low;
    assert_eq!(settings.priority_of(id), Priority::Low);
}

#[test]
fn settings_round_trip() {
    assert_round_trip(&settings());
    assert_round_trip(&SharedSettings::default());
}

#[test]
fn limits_are_keyed_by_machine_id() {
    let settings = settings();
    let json = serde_json::to_value(&settings).unwrap();
    let mac = settings.machines[0].id.to_string();
    assert_eq!(json["limits"][&mac]["max_sessions"], 6);
}

#[test]
fn an_unknown_field_is_ignored() {
    let settings = settings();
    let mut json = serde_json::to_value(&settings).unwrap();
    json["added_later"] = serde_json::json!([]);
    json["machines"][0]["added_later"] = serde_json::json!({});
    json["projects"][0]["added_later"] = serde_json::json!(0);
    let mac = settings.machines[0].id.to_string();
    json["limits"][&mac]["added_later"] = serde_json::json!(null);
    let back: SharedSettings = serde_json::from_value(json).unwrap();
    assert_eq!(back, settings);
}

#[test]
fn settings_read_from_their_wire_form() {
    let mac = "67e55044-10b1-426f-9247-bb680e5fe0c8";
    let project = "11111111-1111-4111-8111-111111111111";
    let json = format!(
        r#"{{"seq":3,"machines":[{{"id":"{mac}","name":"m","address":"100.64.0.1"}}],"priority":["{mac}"],"projects":[{{"id":"{project}","name":"p","repo":"r"}}],"limits":{{"{mac}":{{"max_sessions":2,"max_load_per_core":1.5,"min_free_disk":10}}}}}}"#
    );
    let mac = MachineId(mac.parse().unwrap());
    let expected = SharedSettings {
        seq: 3,
        machines: vec![Machine {
            id: mac,
            name: "m".into(),
            address: "100.64.0.1".into(),
            key: Hex::default(),
        }],
        priority: vec![mac],
        projects: vec![Project {
            id: ProjectId(project.parse().unwrap()),
            name: "p".into(),
            repo: "r".into(),
        }],
        limits: [(
            mac,
            Limits {
                max_sessions: 2,
                max_load_per_core: 1.5,
                min_free_disk: Bytes(10),
            },
        )]
        .into(),
        ..SharedSettings::default()
    };
    assert_eq!(
        serde_json::from_str::<SharedSettings>(&json).unwrap(),
        expected
    );
}

#[test]
fn a_machine_carries_its_public_key_through_the_json_round_trip() {
    let machine = Machine {
        id: MachineId::random(),
        name: "personal-mac".into(),
        address: "100.91.54.18".into(),
        key: Hex::of(&[0xab; 32]),
    };
    assert_round_trip(&machine);
    let json = serde_json::to_value(&machine).unwrap();
    assert_eq!(json["key"], "ab".repeat(32));
}

#[test]
fn a_machine_from_an_older_machine_reads_with_an_empty_key() {
    let mac = "67e55044-10b1-426f-9247-bb680e5fe0c8";
    let json = format!(r#"{{"id":"{mac}","name":"m","address":"100.64.0.1"}}"#);
    let read: Machine = serde_json::from_str(&json).unwrap();
    assert_eq!(
        read,
        Machine {
            id: MachineId(mac.parse().unwrap()),
            name: "m".into(),
            address: "100.64.0.1".into(),
            key: Hex::default(),
        }
    );
}

#[test]
fn the_older_form_without_stamps_still_reads() {
    let json = r#"{"seq":7,"machines":[],"priority":[],"projects":[],"limits":{}}"#;
    let read: SharedSettings = serde_json::from_str(json).unwrap();
    assert_eq!(
        read,
        SharedSettings {
            seq: 7,
            ..SharedSettings::default()
        }
    );
    assert!(read.stamps.is_empty() && read.seen.is_empty() && read.overwritten.is_empty());
    assert!(read.numbered.is_empty());
}

#[test]
fn stamped_settings_read_from_their_wire_form() {
    let mac = "67e55044-10b1-426f-9247-bb680e5fe0c8";
    let edit = "22222222-2222-4222-8222-222222222222";
    let json = format!(
        r#"{{"seq":5,"machines":[],"priority":[],"projects":[],"limits":{{}},
                "stamps":{{"priority":{{"seq":5,"by":"{mac}"}},"overwritten:limits:{mac}":{{"seq":4,"by":"{mac}"}}}},
                "seen":{{"{mac}":5}},
                "numbered":{{"{edit}":{{"seq":5,"by":"{mac}"}}}},
                "overwritten":{{"limits:{mac}":{{"kept":{{"setting":"priority","value":["{mac}"]}},"lost":null,"lost_stamp":{{"seq":3,"by":"{mac}"}}}}}}}}"#
    );
    let id = MachineId(mac.parse().unwrap());
    let read: SharedSettings = serde_json::from_str(&json).unwrap();
    assert_eq!(
        read.stamps[&StampKey::Setting(SettingKey::Priority)],
        Stamp { seq: 5, by: id }
    );
    assert_eq!(
        read.stamps[&StampKey::Overwritten(SettingKey::Limits(id))],
        Stamp { seq: 4, by: id }
    );
    assert_eq!(read.seen, [(id, 5)].into());
    assert_eq!(
        read.numbered,
        [(EditId(edit.parse().unwrap()), Stamp { seq: 5, by: id })].into()
    );
    assert_eq!(
        read.overwritten[&SettingKey::Limits(id)],
        Overwritten {
            kept: Some(SettingValue::Priority(vec![id])),
            lost: None,
            lost_stamp: Stamp { seq: 3, by: id },
        }
    );
}

#[test]
fn a_setting_key_is_written_as_text_and_read_back() {
    let id = MachineId::random();
    let project = ProjectId::random();
    let keys = [
        (SettingKey::Machine(id), format!("machine:{id}")),
        (SettingKey::Priority, "priority".to_owned()),
        (SettingKey::Project(project), format!("project:{project}")),
        (SettingKey::Limits(id), format!("limits:{id}")),
    ];
    for (key, text) in keys {
        assert_eq!(key.to_string(), text);
        assert_eq!(text.parse::<SettingKey>().unwrap(), key);
        assert_round_trip(&key);
        let stamp_key = StampKey::Setting(key.clone());
        assert_eq!(stamp_key.to_string(), text);
        assert_eq!(text.parse::<StampKey>().unwrap(), stamp_key);
        assert_round_trip(&stamp_key);
        let item = StampKey::Overwritten(key);
        let text = format!("overwritten:{text}");
        assert_eq!(item.to_string(), text);
        assert_eq!(text.parse::<StampKey>().unwrap(), item);
        assert_round_trip(&item);
    }
}

#[test]
fn a_setting_key_that_names_nothing_is_refused() {
    let id = MachineId::random();
    for text in [
        "".to_owned(),
        "gossip".to_owned(),
        "machine:not-a-uuid".to_owned(),
        "priority:x".to_owned(),
        format!("overwritten:overwritten:machine:{id}"),
        "overwritten:".to_owned(),
    ] {
        assert!(text.parse::<SettingKey>().is_err(), "{text}");
        parse_error::<SettingKey>(&format!("\"{text}\""));
        assert!(text.parse::<StampKey>().is_err(), "{text}");
        parse_error::<StampKey>(&format!("\"{text}\""));
    }
    let item = format!("overwritten:machine:{id}");
    assert!(item.parse::<SettingKey>().is_err(), "{item}");
    parse_error::<Edit>(&format!(r#"{{"kind":"dismiss","setting":"{item}"}}"#));
}

#[test]
fn a_higher_seq_beats_and_an_equal_seq_goes_to_the_lower_machine() {
    let low = MachineId(uuid::Uuid::from_u128(1));
    let high = MachineId(uuid::Uuid::from_u128(2));
    assert!(Stamp { seq: 3, by: high } > Stamp { seq: 2, by: low });
    assert!(Stamp { seq: 2, by: low } > Stamp { seq: 2, by: high });
    assert!(Stamp { seq: 1, by: high } > Stamp::NONE);
    assert_eq!(Stamp::default(), Stamp::NONE);
}

#[test]
fn each_edit_names_its_setting_and_the_value_it_leaves() {
    let settings = settings();
    let machine = settings.machines[0].clone();
    let project = settings.projects[0].clone();
    let limits = settings.limits[&machine.id].clone();
    let edits = [
        (
            Edit::SetMachine {
                machine: machine.clone(),
                protocol: None,
            },
            StampKey::Setting(SettingKey::Machine(machine.id)),
            EditValue::Sets(SettingValue::Machine(machine.clone())),
        ),
        (
            Edit::RemoveMachine { id: machine.id },
            StampKey::Setting(SettingKey::Machine(machine.id)),
            EditValue::Removes,
        ),
        (
            Edit::Priority {
                order: settings.priority.clone(),
            },
            StampKey::Setting(SettingKey::Priority),
            EditValue::Sets(SettingValue::Priority(settings.priority.clone())),
        ),
        (
            Edit::SetProject {
                project: project.clone(),
            },
            StampKey::Setting(SettingKey::Project(project.id)),
            EditValue::Sets(SettingValue::Project(project.clone())),
        ),
        (
            Edit::RemoveProject { id: project.id },
            StampKey::Setting(SettingKey::Project(project.id)),
            EditValue::Removes,
        ),
        (
            Edit::SetLimits {
                machine: machine.id,
                limits: limits.clone(),
            },
            StampKey::Setting(SettingKey::Limits(machine.id)),
            EditValue::Sets(SettingValue::Limits(limits)),
        ),
        (
            Edit::RemoveLimits {
                machine: machine.id,
            },
            StampKey::Setting(SettingKey::Limits(machine.id)),
            EditValue::Removes,
        ),
        (
            Edit::Dismiss {
                setting: SettingKey::Priority,
            },
            StampKey::Overwritten(SettingKey::Priority),
            EditValue::Removes,
        ),
    ];
    for (edit, key, value) in edits {
        assert_eq!(edit.key(), key, "{edit:?}");
        assert_eq!(edit.value(), value, "{edit:?}");
        assert_round_trip(&edit);
    }
}

#[test]
fn an_edit_reads_from_its_wire_form() {
    let mac = "67e55044-10b1-426f-9247-bb680e5fe0c8";
    let id = MachineId(mac.parse().unwrap());
    let cases = [
        (
            format!(r#"{{"kind":"remove_machine","id":"{mac}"}}"#),
            Edit::RemoveMachine { id },
        ),
        (
            format!(r#"{{"kind":"priority","order":["{mac}"]}}"#),
            Edit::Priority { order: vec![id] },
        ),
        (
            format!(r#"{{"kind":"dismiss","setting":"limits:{mac}"}}"#),
            Edit::Dismiss {
                setting: SettingKey::Limits(id),
            },
        ),
    ];
    for (json, expected) in cases {
        assert_eq!(serde_json::from_str::<Edit>(&json).expect(&json), expected);
    }
}

#[test]
fn an_edit_id_and_each_outcome_round_trip_and_read_from_their_wire_form() {
    let edit = EditId::random();
    assert_round_trip(&edit);
    assert_eq!(serde_json::to_value(edit).unwrap(), edit.to_string());
    assert_ne!(EditId::random(), edit);

    let mac = "67e55044-10b1-426f-9247-bb680e5fe0c8";
    let by = MachineId(mac.parse().unwrap());
    let cases = [
        (
            format!(r#"{{"kind":"numbered","stamp":{{"seq":9,"by":"{mac}"}}}}"#),
            Outcome::Numbered {
                stamp: Stamp { seq: 9, by },
            },
        ),
        (
            r#"{"kind":"refused","reason":"it could not be stored"}"#.to_owned(),
            Outcome::Refused {
                reason: "it could not be stored".into(),
                conflict: false,
                field: None,
                runs: Vec::new(),
            },
        ),
        (
            r#"{"kind":"refused","reason":"another has that name","conflict":true}"#.to_owned(),
            Outcome::Refused {
                reason: "another has that name".into(),
                conflict: true,
                field: None,
                runs: Vec::new(),
            },
        ),
        (
            r#"{"kind":"refused","reason":"no","conflict":true,"field":"template"}"#.to_owned(),
            Outcome::Refused {
                reason: "no".into(),
                conflict: true,
                field: Some("template".into()),
                runs: Vec::new(),
            },
        ),
    ];
    for (json, expected) in cases {
        assert_round_trip(&expected);
        assert_eq!(
            serde_json::from_str::<Outcome>(&json).expect(&json),
            expected
        );
        assert_eq!(serde_json::to_string(&expected).unwrap(), json);
    }
}

#[test]
fn a_refusal_lists_its_runs_only_on_a_link_at_refused_runs_since_or_later() {
    let runs = vec![crate::factory::UnendedRun {
        run: crate::factory::RunId::new("Trilogy-Care/portal", 5, 1).unwrap(),
        step: "stuck".into(),
    }];
    let refused = Outcome::Refused {
        reason: "no".into(),
        conflict: true,
        field: Some("on".into()),
        runs,
    };
    assert_eq!(
        refused
            .clone()
            .for_protocol(crate::messages::REFUSED_RUNS_SINCE),
        refused
    );
    let json = serde_json::to_string(&refused).unwrap();
    assert_eq!(
        json,
        r#"{"kind":"refused","reason":"no","conflict":true,"field":"on","runs":[{"run":"trilogy-care__portal__5__1","step":"stuck"}]}"#
    );
    assert_eq!(serde_json::from_str::<Outcome>(&json).unwrap(), refused);
    assert_eq!(
        refused
            .clone()
            .for_protocol(crate::messages::REFUSED_RUNS_SINCE - 1),
        Outcome::Refused {
            reason: "no".into(),
            conflict: true,
            field: Some("on".into()),
            runs: Vec::new(),
        }
    );
}

#[test]
fn a_refusal_in_full_is_a_plain_refusal_on_a_link_below_agent_providers() {
    for conflict in [false, true] {
        let refused = Outcome::RefusedInFull {
            sentence: "Update it.".into(),
            conflict,
        };
        let json = serde_json::to_string(&refused).unwrap();
        assert_eq!(serde_json::from_str::<Outcome>(&json).unwrap(), refused);
        assert_eq!(
            refused
                .clone()
                .for_protocol(crate::messages::AGENT_PROVIDERS_SINCE),
            refused
        );
        for protocol in [
            crate::messages::MIN_PROTOCOL,
            crate::messages::AGENT_PROVIDERS_SINCE - 1,
        ] {
            assert_eq!(
                refused.clone().for_protocol(protocol),
                Outcome::Refused {
                    reason: "Update it.".into(),
                    conflict,
                    field: None,
                    runs: Vec::new(),
                }
            );
        }
    }
}

#[test]
fn a_refusal_names_its_field_on_a_link_at_the_floor_or_later() {
    let refused = Outcome::Refused {
        reason: "no".into(),
        conflict: false,
        field: Some("owners".into()),
        runs: Vec::new(),
    };
    assert_eq!(
        refused.clone().for_protocol(crate::messages::MIN_PROTOCOL),
        refused
    );
    assert_eq!(refused.clone().for_protocol(u16::MAX), refused);
    let unnamed = Outcome::Refused {
        reason: "no".into(),
        conflict: false,
        field: None,
        runs: Vec::new(),
    };
    assert_eq!(
        serde_json::to_string(&unnamed).unwrap(),
        r#"{"kind":"refused","reason":"no"}"#
    );
    assert_eq!(
        serde_json::from_str::<Outcome>(r#"{"kind":"refused","reason":"no"}"#).unwrap(),
        unnamed
    );
    let numbered = Outcome::Numbered {
        stamp: Stamp {
            seq: 1,
            by: MachineId::random(),
        },
    };
    assert_eq!(
        numbered.clone().for_protocol(crate::messages::MIN_PROTOCOL),
        numbered
    );
}

#[test]
fn a_non_finite_load_limit_cannot_be_written() {
    let mut settings = settings();
    let mac = settings.machines[0].id;
    for load in [f64::NAN, f64::INFINITY] {
        settings.limits.get_mut(&mac).unwrap().max_load_per_core = load;
        assert!(serde_json::to_string(&settings).is_err(), "{load}");
    }
}

pub(crate) fn factory_settings() -> FactorySettings {
    FactorySettings {
        project_defaults: None,
        codex: None,
        paused: true,
        poll_seconds: 15,
        feedback_seconds: 300,
        max_runs: 4,
        max_gates: 1,
        model: "sonnet".into(),
        effort: "medium".into(),
        pool: crate::factory::PoolMode::Ignore,
    }
}

pub(crate) fn project_factory() -> ProjectFactory {
    ProjectFactory {
        on: true,
        logins: vec!["rawphp".into()],
        paused: false,
        ..Default::default()
    }
}

pub(crate) fn settings_with_factory() -> SharedSettings {
    let mut settings = settings();
    let project = settings.projects[0].id;
    let mac = settings.machines[0].id;
    settings.factory = Some(factory_settings());
    settings.project_factory.insert(project, project_factory());
    settings.stamps.insert(
        StampKey::Setting(SettingKey::Factory),
        Stamp { seq: 43, by: mac },
    );
    settings.stamps.insert(
        StampKey::Setting(SettingKey::ProjectFactory(project)),
        Stamp { seq: 44, by: mac },
    );
    settings.stamps.insert(
        StampKey::Overwritten(SettingKey::Factory),
        Stamp { seq: 45, by: mac },
    );
    settings.stamps.insert(
        StampKey::Overwritten(SettingKey::ProjectFactory(project)),
        Stamp { seq: 46, by: mac },
    );
    settings.overwritten.insert(
        SettingKey::Factory,
        Overwritten {
            kept: Some(SettingValue::Factory(factory_settings())),
            lost: Some(SettingValue::Factory(FactorySettings::default())),
            lost_stamp: Stamp { seq: 42, by: mac },
        },
    );
    settings.overwritten.insert(
        SettingKey::ProjectFactory(project),
        Overwritten {
            kept: None,
            lost: Some(SettingValue::ProjectFactory(project_factory())),
            lost_stamp: Stamp { seq: 41, by: mac },
        },
    );
    settings.seq = 46;
    settings
}

#[test]
fn factory_settings_have_the_spec_defaults() {
    let defaults = FactorySettings::default();
    assert_eq!(
        defaults,
        FactorySettings {
            project_defaults: None,
            codex: None,
            paused: false,
            poll_seconds: 30,
            feedback_seconds: 600,
            max_runs: 3,
            max_gates: 2,
            model: "opus".into(),
            effort: "high".into(),
            pool: crate::factory::PoolMode::Ignore,
        }
    );
    assert_eq!(
        serde_json::from_str::<FactorySettings>("{}").unwrap(),
        defaults
    );
    assert_eq!(
        serde_json::from_str::<FactorySettings>(r#"{"max_runs":5}"#).unwrap(),
        FactorySettings {
            max_runs: 5,
            ..defaults
        }
    );
    assert_eq!(
        ProjectFactory::default(),
        ProjectFactory {
            on: false,
            logins: vec![],
            paused: false,
            ..Default::default()
        }
    );
    assert_eq!(
        serde_json::from_str::<ProjectFactory>("{}").unwrap(),
        ProjectFactory::default()
    );
}

#[test]
fn factory_settings_round_trip() {
    assert_round_trip(&factory_settings());
    assert_round_trip(&FactorySettings::default());
    assert_round_trip(&project_factory());
    assert_round_trip(&settings_with_factory());
    let json = serde_json::to_value(factory_settings()).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "paused": true,
            "poll_seconds": 15,
            "feedback_seconds": 300,
            "max_runs": 4,
            "max_gates": 1,
            "model": "sonnet",
            "effort": "medium",
        })
    );
}

#[test]
fn poll_seconds_outside_10_to_60_does_not_parse() {
    for seconds in [0, 1, 9, 61, 600, u64::from(u32::MAX) + 1] {
        let error = parse_error::<FactorySettings>(&format!(r#"{{"poll_seconds":{seconds}}}"#));
        assert!(error.contains("poll_seconds"), "{seconds}: {error}");
        let mut json = serde_json::to_value(settings_with_factory()).unwrap();
        json["factory"]["poll_seconds"] = serde_json::json!(seconds);
        assert!(
            serde_json::from_value::<SharedSettings>(json).is_err(),
            "{seconds}"
        );
    }
    parse_error::<FactorySettings>(r#"{"poll_seconds":-10}"#);
    for seconds in [10, 11, 30, 59, 60] {
        let read: FactorySettings =
            serde_json::from_str(&format!(r#"{{"poll_seconds":{seconds}}}"#)).unwrap();
        assert_eq!(read.poll_seconds, seconds);
    }
}

#[test]
fn poll_seconds_outside_10_to_60_cannot_be_written() {
    for seconds in [0, 9, 61, u32::MAX] {
        let factory = FactorySettings {
            poll_seconds: seconds,
            ..FactorySettings::default()
        };
        let error = serde_json::to_string(&factory).expect_err("written");
        assert!(error.to_string().contains("poll_seconds"), "{error}");
        let mut settings = settings_with_factory();
        settings.factory = Some(factory.clone());
        assert!(serde_json::to_string(&settings).is_err(), "{seconds}");
        assert!(
            serde_json::to_string(&Edit::SetFactory { settings: factory }).is_err(),
            "{seconds}"
        );
    }
    for seconds in [10, 60] {
        assert_round_trip(&FactorySettings {
            poll_seconds: seconds,
            ..FactorySettings::default()
        });
    }
}

#[test]
fn shared_settings_hold_the_factory_keys_by_name() {
    let settings = settings_with_factory();
    let project = settings.projects[0].id;
    let json = serde_json::to_value(&settings).unwrap();
    assert_eq!(json["factory"]["max_runs"], 4, "{json}");
    assert_eq!(
        json["project_factory"][project.to_string()]["logins"],
        serde_json::json!(["rawphp"])
    );
    assert_eq!(json["stamps"]["factory"]["seq"], 43);
    assert_eq!(json["stamps"][format!("factory:{project}")]["seq"], 44);
    assert_eq!(json["stamps"]["overwritten:factory"]["seq"], 45);
    assert_eq!(json["overwritten"]["factory"]["kept"]["setting"], "factory");
    assert_eq!(
        json["overwritten"][format!("factory:{project}")]["lost"]["setting"],
        "project_factory"
    );
}

#[test]
fn settings_written_before_the_factory_still_parse_and_are_written_as_before() {
    let mac = "67e55044-10b1-426f-9247-bb680e5fe0c8";
    let json = format!(
        r#"{{"seq":5,"machines":[],"priority":["{mac}"],"projects":[],"limits":{{}},
                "stamps":{{"priority":{{"seq":5,"by":"{mac}"}}}},
                "seen":{{"{mac}":5}},
                "overwritten":{{"priority":{{"kept":null,"lost":{{"setting":"priority","value":[]}},"lost_stamp":{{"seq":3,"by":"{mac}"}}}}}}}}"#
    );
    let read: SharedSettings = serde_json::from_str(&json).unwrap();
    assert_eq!(read.factory, None);
    assert!(read.project_factory.is_empty());
    assert_eq!(read.seq, 5);
    let written = serde_json::to_value(&read).unwrap();
    assert!(written.get("factory").is_none(), "{written}");
    assert!(written.get("project_factory").is_none(), "{written}");
    let old = serde_json::to_value(SharedSettings::default()).unwrap();
    assert!(old.get("factory").is_none() && old.get("project_factory").is_none());
}

#[test]
fn a_factory_setting_key_is_written_as_text_and_read_back() {
    let project = ProjectId::random();
    let keys = [
        (SettingKey::Factory, "factory".to_owned()),
        (
            SettingKey::ProjectFactory(project),
            format!("factory:{project}"),
        ),
    ];
    for (key, text) in keys {
        assert_eq!(key.to_string(), text);
        assert_eq!(text.parse::<SettingKey>().unwrap(), key);
        assert_round_trip(&key);
        assert!(key.is_factory(), "{key}");
        let stamp_key = StampKey::Setting(key.clone());
        assert_eq!(text.parse::<StampKey>().unwrap(), stamp_key);
        assert_round_trip(&stamp_key);
        let item = StampKey::Overwritten(key);
        assert_eq!(
            format!("overwritten:{text}").parse::<StampKey>().unwrap(),
            item
        );
        assert_round_trip(&item);
    }
    for key in [
        SettingKey::Machine(MachineId::random()),
        SettingKey::Priority,
        SettingKey::Project(project),
        SettingKey::Limits(MachineId::random()),
    ] {
        assert!(!key.is_factory(), "{key}");
    }
    for text in ["factory:", "factory:not-a-uuid", "factory:x:y", "factories"] {
        assert!(text.parse::<SettingKey>().is_err(), "{text}");
        parse_error::<SettingKey>(&format!("\"{text}\""));
    }
}

#[test]
fn a_host_setting_key_that_names_neither_a_kind_nor_a_project_is_refused() {
    for text in [
        "host:",
        "host:not-a-kind-or-id",
        "host:x:y",
        "host:Vims",
        "host:vims:x",
        "host",
        "hosts",
    ] {
        assert!(text.parse::<SettingKey>().is_err(), "{text}");
        parse_error::<SettingKey>(&format!("\"{text}\""));
    }
}

#[test]
fn each_factory_edit_names_its_setting_and_the_value_it_leaves() {
    let project = ProjectId::random();
    let edits = [
        (
            Edit::SetFactory {
                settings: factory_settings(),
            },
            StampKey::Setting(SettingKey::Factory),
            EditValue::Sets(SettingValue::Factory(factory_settings())),
        ),
        (
            Edit::SetProjectFactory {
                project,
                factory: project_factory(),
                fields: Vec::new(),
                keeps: KeptFactory::default(),
            },
            StampKey::Setting(SettingKey::ProjectFactory(project)),
            EditValue::Sets(SettingValue::ProjectFactory(project_factory())),
        ),
    ];
    for (edit, key, value) in edits {
        assert_eq!(edit.key(), key, "{edit:?}");
        assert_eq!(edit.value(), value, "{edit:?}");
        assert_round_trip(&edit);
    }
    let json = format!(
        r#"{{"kind":"set_project_factory","project":"{project}","factory":{{"on":true,"login":"rawphp","paused":false}}}}"#
    );
    assert_eq!(
        serde_json::from_str::<Edit>(&json).unwrap(),
        Edit::SetProjectFactory {
            project,
            factory: project_factory(),
            fields: Vec::new(),
            keeps: KeptFactory::default()
        }
    );
    parse_error::<Edit>(r#"{"kind":"set_factory","settings":{"poll_seconds":5}}"#);
}

mod project_queue {
    use super::*;
    use crate::messages::QUEUE_RECORD_SINCE;

    pub(super) fn hold_queue(settings: &mut SharedSettings) {
        let by = settings.machines[0].id;
        let project = *settings.project_factory.keys().next().unwrap();
        let factory = settings.project_factory.get_mut(&project).unwrap();
        factory.merge_queue = MergeQueue::Press;
        factory.release_manager = false;
        let key = SettingKey::ProjectQueue(project);
        for stamped in [
            StampKey::Setting(key.clone()),
            StampKey::Overwritten(key.clone()),
        ] {
            settings.stamps.insert(stamped, Stamp { seq: 91, by });
        }
        settings.overwritten.insert(
            key,
            Overwritten {
                kept: Some(SettingValue::ProjectQueue(factory.queue())),
                lost: Some(SettingValue::ProjectQueue(ProjectQueue::default())),
                lost_stamp: Stamp { seq: 1, by },
            },
        );
        *settings.queue_seen = [(by, 91)].into();
    }

    #[test]
    fn a_copy_for_an_older_peer_holds_nothing_of_the_queue_and_a_current_one_all_of_it() {
        let bare = settings_with_factory();
        let mut settings = bare.clone();
        hold_queue(&mut settings);
        assert_ne!(settings, bare);
        assert_round_trip(&settings);
        assert_eq!(settings.for_protocol(QUEUE_RECORD_SINCE), settings);
        assert_eq!(
            settings.for_protocol(QUEUE_RECORD_SINCE - 1),
            bare.for_protocol(QUEUE_RECORD_SINCE - 1)
        );
    }

    #[test]
    fn a_queue_key_is_named_merge_queue_and_its_project() {
        let project = ProjectId::random();
        let key = SettingKey::ProjectQueue(project);
        assert_eq!(key.to_string(), format!("merge_queue:{project}"));
        assert_eq!(key.to_string().parse(), Ok(key.clone()));
        for bad in ["merge_queue".to_owned(), "merge_queue:nope".to_owned()] {
            assert!(bad.parse::<SettingKey>().is_err(), "{bad}");
        }
        assert_eq!(key.since(), QUEUE_RECORD_SINCE);
        assert_eq!(
            serde_json::to_value(SettingValue::ProjectQueue(ProjectQueue::default())).unwrap(),
            serde_json::json!({
                "setting": "project_queue",
                "value": {"merge_queue": "off", "release_manager": true},
            })
        );
    }

    #[test]
    fn queue_seen_is_written_by_that_name_and_only_when_it_holds_a_mark() {
        let mut settings = settings_with_factory();
        let bare = serde_json::to_value(&settings).unwrap();
        assert!(bare.get("queue_seen").is_none(), "{bare}");
        hold_queue(&mut settings);
        let by = settings.machines[0].id;
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(json["queue_seen"][by.to_string()], 91, "{json}");
    }
}

#[test]
fn a_project_factory_edit_names_the_queue_settings_it_chooses_and_an_older_one_names_none() {
    let project = ProjectId::random();
    let sent = ProjectFactory {
        merge_queue: MergeQueue::Auto,
        release_manager: false,
        ..project_factory()
    };
    let edit = |names: &[&str]| Edit::SetProjectFactory {
        project,
        factory: sent.clone(),
        fields: names.iter().map(|name| (*name).to_owned()).collect(),
        keeps: KeptFactory::default(),
    };
    let named = edit(&["merge_queue"]);
    assert_round_trip(&named);
    let json = serde_json::to_value(&named).unwrap();
    assert_eq!(json["fields"], serde_json::json!(["merge_queue"]));
    assert!(
        serde_json::to_value(edit(&[]))
            .unwrap()
            .get("fields")
            .is_none()
    );
    let held = project_factory();
    for (names, queue) in [
        (&[][..], (MergeQueue::Off, true)),
        (&["merge_queue"][..], (MergeQueue::Auto, true)),
        (&["release_manager"][..], (MergeQueue::Off, false)),
        (
            &["merge_queue", "release_manager"][..],
            (MergeQueue::Auto, false),
        ),
        (&["paused", "not_heard_of"][..], (MergeQueue::Off, true)),
    ] {
        let Edit::SetProjectFactory { fields, .. } = edit(names) else {
            panic!("{names:?}");
        };
        let chosen = held.queue_with(&sent, &fields);
        assert_eq!(
            (chosen.merge_queue, chosen.release_manager),
            queue,
            "{names:?}"
        );
    }
}

#[test]
fn a_copy_at_the_floor_or_later_is_the_whole_copy() {
    let settings = settings_with_factory();
    assert!(!settings.project_factory.is_empty());
    assert_eq!(
        settings.for_protocol(crate::messages::MIN_PROTOCOL),
        settings
    );
    assert_eq!(settings.for_protocol(crate::messages::PROTOCOL), settings);
}

fn settings_with_factory_seen() -> SharedSettings {
    let mut settings = settings_with_factory();
    let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
    *settings.factory_seen = [(mac, 46), (vps, 12)].into();
    settings
}

#[test]
fn the_factory_seen_round_trips_and_is_written_by_name() {
    let settings = settings_with_factory_seen();
    assert_round_trip(&settings);
    let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
    let json = serde_json::to_value(&settings).unwrap();
    assert_eq!(json["factory_seen"][mac.to_string()], 46, "{json}");
    assert_eq!(json["factory_seen"][vps.to_string()], 12, "{json}");
    assert_eq!(json["seen"][vps.to_string()], 41, "{json}");
}

#[test]
fn a_copy_without_the_factory_seen_parses_with_it_empty_and_is_written_without_it() {
    let mac = "67e55044-10b1-426f-9247-bb680e5fe0c8";
    let json = format!(
        r#"{{"seq":5,"machines":[],"priority":[],"projects":[],"limits":{{}},
                "stamps":{{"factory":{{"seq":5,"by":"{mac}"}}}},
                "seen":{{"{mac}":5}},
                "factory":{{"max_runs":4}}}}"#
    );
    let read: SharedSettings = serde_json::from_str(&json).unwrap();
    assert!(read.factory_seen.is_empty(), "{:?}", read.factory_seen);
    assert_eq!(read.seen, [(MachineId(mac.parse().unwrap()), 5)].into());
    let written = serde_json::to_value(&read).unwrap();
    assert!(written.get("factory_seen").is_none(), "{written}");
    let plain = serde_json::to_value(SharedSettings::default()).unwrap();
    assert!(plain.get("factory_seen").is_none(), "{plain}");
}

#[test]
fn a_copy_at_the_floor_keeps_the_factory_seen() {
    let settings = settings_with_factory_seen();
    assert!(!settings.factory_seen.is_empty());
    let copy = settings.for_protocol(crate::messages::MIN_PROTOCOL);
    assert_eq!(copy.factory_seen, settings.factory_seen);
    assert_eq!(copy, settings);
}

pub(crate) fn vims_settings() -> HostSettings {
    HostSettings::Vims(VimsSettings {
        login: "rawphp".into(),
        vcpu_limit: 12,
        relay: false,
    })
}

pub(crate) fn project_host() -> ProjectHost {
    ProjectHost {
        on: true,
        paused: false,
        login: "tomkaczocha".into(),
        options: HostOptions::Vims(VimsOptions {
            template: "tc-supplier-portal-v2".into(),
            gate_template: "tc-supplier-portal-v2-gate".into(),
        }),
    }
}

pub(crate) fn settings_with_hosts() -> SharedSettings {
    let mut settings = settings_with_factory();
    let project = settings.projects[0].id;
    let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
    settings.host.insert(HostKind::Vims, vims_settings());
    settings.project_host.insert(project, project_host());
    for (key, seq) in [
        (StampKey::Setting(SettingKey::Host(HostKind::Vims)), 47),
        (StampKey::Setting(SettingKey::ProjectHost(project)), 48),
        (StampKey::Overwritten(SettingKey::Host(HostKind::Vims)), 49),
        (StampKey::Overwritten(SettingKey::ProjectHost(project)), 50),
    ] {
        settings.stamps.insert(key, Stamp { seq, by: mac });
    }
    settings.overwritten.insert(
        SettingKey::Host(HostKind::Vims),
        Overwritten {
            kept: Some(SettingValue::Host(vims_settings())),
            lost: Some(SettingValue::Host(HostSettings::Vims(
                VimsSettings::default(),
            ))),
            lost_stamp: Stamp { seq: 40, by: vps },
        },
    );
    settings.overwritten.insert(
        SettingKey::ProjectHost(project),
        Overwritten {
            kept: None,
            lost: Some(SettingValue::ProjectHost(project_host())),
            lost_stamp: Stamp { seq: 39, by: vps },
        },
    );
    *settings.host_seen = [(mac, 50), (vps, 40)].into();
    settings.seq = 50;
    settings
}

#[test]
fn host_settings_have_the_spec_defaults() {
    let defaults = VimsSettings::default();
    assert_eq!(
        defaults,
        VimsSettings {
            login: String::new(),
            vcpu_limit: 8,
            relay: false,
        }
    );
    assert_eq!(
        serde_json::from_str::<HostSettings>(r#"{"kind":"vims"}"#).unwrap(),
        HostSettings::Vims(defaults.clone())
    );
    assert_eq!(
        serde_json::from_str::<HostSettings>(r#"{"kind":"vims","vcpu_limit":4}"#).unwrap(),
        HostSettings::Vims(VimsSettings {
            vcpu_limit: 4,
            ..defaults
        })
    );
    assert_eq!(
        serde_json::from_str::<ProjectHost>(r#"{"kind":"vims"}"#).unwrap(),
        ProjectHost {
            on: false,
            paused: false,
            login: String::new(),
            options: HostOptions::Vims(VimsOptions::default()),
        }
    );
    parse_error::<ProjectHost>(r#"{"on":true}"#);
    parse_error::<HostSettings>(r#"{"owners":[]}"#);
    parse_error::<ProjectHost>(r#"{"kind":"kubernetes"}"#);
    parse_error::<HostSettings>(r#"{"kind":"kubernetes"}"#);
}

#[test]
fn host_settings_name_their_kind_and_are_written_flat() {
    assert_eq!(vims_settings().kind(), HostKind::Vims);
    assert_eq!(project_host().kind(), HostKind::Vims);
    assert_round_trip(&vims_settings());
    assert_round_trip(&project_host());
    assert_eq!(
        serde_json::to_value(vims_settings()).unwrap(),
        serde_json::json!({
            "kind": "vims",
            "login": "rawphp",
            "vcpu_limit": 12,
        })
    );
    assert_eq!(
        serde_json::to_value(project_host()).unwrap(),
        serde_json::json!({
            "kind": "vims",
            "on": true,
            "paused": false,
            "login": "tomkaczocha",
            "template": "tc-supplier-portal-v2",
            "gate_template": "tc-supplier-portal-v2-gate",
        })
    );
}

#[test]
fn a_blank_vims_template_means_none() {
    let named = VimsOptions {
        template: "portal".into(),
        gate_template: "portal-gate".into(),
    };
    assert_eq!(named.template(), Some("portal"));
    assert_eq!(named.gate_template(), Some("portal-gate"));
    for blank in ["", "  ", "\t"] {
        let options = VimsOptions {
            template: blank.into(),
            gate_template: blank.into(),
        };
        assert_eq!(options.template(), None, "{blank:?}");
        assert_eq!(options.gate_template(), None, "{blank:?}");
    }
}

#[test]
fn a_host_setting_key_is_written_as_text_and_read_back() {
    let project = ProjectId::random();
    let keys = [
        (SettingKey::Host(HostKind::Vims), "host:vims".to_owned()),
        (SettingKey::ProjectHost(project), format!("host:{project}")),
    ];
    for (key, text) in keys {
        assert_eq!(key.to_string(), text);
        assert_eq!(text.parse::<SettingKey>().unwrap(), key);
        assert_round_trip(&key);
        assert!(key.is_host(), "{key}");
        assert!(!key.is_factory(), "{key}");
        let stamp_key = StampKey::Setting(key.clone());
        assert_eq!(text.parse::<StampKey>().unwrap(), stamp_key);
        assert_round_trip(&stamp_key);
        let item = StampKey::Overwritten(key);
        assert_eq!(
            format!("overwritten:{text}").parse::<StampKey>().unwrap(),
            item
        );
        assert_round_trip(&item);
    }
    for key in [
        SettingKey::Machine(MachineId::random()),
        SettingKey::Priority,
        SettingKey::Project(project),
        SettingKey::Limits(MachineId::random()),
        SettingKey::Factory,
        SettingKey::ProjectFactory(project),
    ] {
        assert!(!key.is_host(), "{key}");
    }
}

#[test]
fn each_key_needs_the_protocol_that_first_carries_it() {
    use crate::messages::MIN_PROTOCOL;
    let project = ProjectId::random();
    let machine = MachineId::random();
    for key in [
        SettingKey::Machine(machine),
        SettingKey::Priority,
        SettingKey::Project(project),
        SettingKey::Limits(machine),
    ] {
        assert_eq!(key.since(), MIN_PROTOCOL, "{key}");
    }
    for key in [SettingKey::Factory, SettingKey::ProjectFactory(project)] {
        assert_eq!(key.since(), MIN_PROTOCOL, "{key}");
    }
    for key in [
        SettingKey::Host(HostKind::Vims),
        SettingKey::ProjectHost(project),
    ] {
        assert_eq!(key.since(), MIN_PROTOCOL, "{key}");
    }
}

#[test]
fn each_host_edit_names_its_setting_and_the_value_it_leaves() {
    let project = ProjectId::random();
    let edits = [
        (
            Edit::SetHost {
                settings: vims_settings(),
            },
            StampKey::Setting(SettingKey::Host(HostKind::Vims)),
            EditValue::Sets(SettingValue::Host(vims_settings())),
        ),
        (
            Edit::SetProjectHost {
                project,
                host: project_host(),
            },
            StampKey::Setting(SettingKey::ProjectHost(project)),
            EditValue::Sets(SettingValue::ProjectHost(project_host())),
        ),
        (
            Edit::Dismiss {
                setting: SettingKey::ProjectHost(project),
            },
            StampKey::Overwritten(SettingKey::ProjectHost(project)),
            EditValue::Removes,
        ),
    ];
    for (edit, key, value) in edits {
        assert_eq!(edit.key(), key, "{edit:?}");
        assert_eq!(edit.value(), value, "{edit:?}");
        assert_round_trip(&edit);
    }
    let json = format!(
        r#"{{"kind":"set_project_host","project":"{project}","host":{{"kind":"vims","on":true,"login":"tomkaczocha","template":"tc-supplier-portal-v2","gate_template":"tc-supplier-portal-v2-gate"}}}}"#
    );
    assert_eq!(
        serde_json::from_str::<Edit>(&json).unwrap(),
        Edit::SetProjectHost {
            project,
            host: project_host(),
        }
    );
    assert_eq!(
        serde_json::from_str::<Edit>(r#"{"kind":"set_host","settings":{"kind":"vims"}}"#).unwrap(),
        Edit::SetHost {
            settings: HostSettings::Vims(VimsSettings::default()),
        }
    );
}

#[test]
fn shared_settings_hold_the_host_keys_by_name() {
    let settings = settings_with_hosts();
    assert_round_trip(&settings);
    let project = settings.projects[0].id;
    let mac = settings.machines[0].id;
    let json = serde_json::to_value(&settings).unwrap();
    assert_eq!(json["host"]["vims"]["vcpu_limit"], 12, "{json}");
    assert_eq!(
        json["project_host"][project.to_string()]["template"],
        "tc-supplier-portal-v2"
    );
    assert_eq!(json["stamps"]["host:vims"]["seq"], 47);
    assert_eq!(json["stamps"][format!("host:{project}")]["seq"], 48);
    assert_eq!(json["overwritten"]["host:vims"]["kept"]["setting"], "host");
    assert_eq!(
        json["overwritten"][format!("host:{project}")]["lost"]["setting"],
        "project_host"
    );
    assert_eq!(json["host_seen"][mac.to_string()], 50, "{json}");
    assert!(json.get("factory_seen").is_none(), "{json}");
}

#[test]
fn settings_without_hosts_parse_with_none_and_are_written_without_them() {
    let settings = settings_with_factory();
    let json = serde_json::to_value(&settings).unwrap();
    for field in ["host", "project_host", "host_seen"] {
        assert!(json.get(field).is_none(), "{field}: {json}");
    }
    let read: SharedSettings = serde_json::from_value(json).unwrap();
    assert!(read.host.is_empty() && read.project_host.is_empty());
    assert!(read.host_seen.is_empty());
    assert_eq!(read, settings);
}

#[test]
fn a_copy_with_hosts_at_the_floor_is_the_whole_copy() {
    let settings = settings_with_hosts();
    assert_eq!(
        settings.for_protocol(crate::messages::MIN_PROTOCOL),
        settings
    );
}

pub(crate) fn schedule(project: ProjectId) -> Schedule {
    Schedule {
        id: ScheduleId::random(),
        project,
        base: Some("main".into()),
        name: "morning-triage".into(),
        model: "opus".into(),
        prompt: "Triage the new issues.".into(),
        when: When::Weekday {
            hour: Hour::new(9).unwrap(),
            minute: Minute::new(0).unwrap(),
        },
        zone: "Australia/Brisbane".into(),
        paused: false,
        armed: EpochMs(1_700_000_000_000),
        fired: Some(EpochMs(1_700_086_400_000)),
        effort: None,
        limit_minutes: None,
        on_limit: None,
        limit_stamp: Stamp::NONE,
    }
}

pub(crate) fn settings_with_schedules() -> SharedSettings {
    let mut settings = settings_with_hosts();
    let project = settings.projects[0].id;
    let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
    let held = schedule(project);
    let key = SettingKey::Schedule(held.id);
    settings.schedules.insert(held.id, held.clone());
    settings
        .stamps
        .insert(StampKey::Setting(key.clone()), Stamp { seq: 52, by: mac });
    settings.stamps.insert(
        StampKey::Overwritten(key.clone()),
        Stamp { seq: 53, by: mac },
    );
    settings.overwritten.insert(
        key,
        Overwritten {
            kept: Some(SettingValue::Schedule(held.clone())),
            lost: Some(SettingValue::Schedule(Schedule {
                paused: true,
                ..held
            })),
            lost_stamp: Stamp { seq: 51, by: vps },
        },
    );
    *settings.schedule_seen = [(mac, 53), (vps, 51)].into();
    settings.seq = 53;
    settings
}

#[test]
fn a_when_has_exactly_three_json_shapes() {
    let cases = [
        (
            When::Day {
                hour: Hour::new(9).unwrap(),
                minute: Minute::new(0).unwrap(),
            },
            r#"{"every":"day","hour":9,"minute":0}"#,
        ),
        (
            When::Weekday {
                hour: Hour::new(9).unwrap(),
                minute: Minute::new(30).unwrap(),
            },
            r#"{"every":"weekday","hour":9,"minute":30}"#,
        ),
        (
            When::Week {
                day: Day::Mon,
                hour: Hour::new(23).unwrap(),
                minute: Minute::new(59).unwrap(),
            },
            r#"{"every":"week","day":"mon","hour":23,"minute":59}"#,
        ),
    ];
    for (when, json) in cases {
        assert_eq!(serde_json::to_string(&when).unwrap(), json);
        assert_eq!(serde_json::from_str::<When>(json).unwrap(), when);
        assert_round_trip(&when);
    }
}

#[test]
fn a_week_day_takes_only_mon_to_sun() {
    for (text, day) in [
        ("mon", Day::Mon),
        ("tue", Day::Tue),
        ("wed", Day::Wed),
        ("thu", Day::Thu),
        ("fri", Day::Fri),
        ("sat", Day::Sat),
        ("sun", Day::Sun),
    ] {
        let json = format!(r#"{{"every":"week","day":"{text}","hour":1,"minute":2}}"#);
        assert_eq!(
            serde_json::from_str::<When>(&json).unwrap(),
            When::Week {
                day,
                hour: Hour::new(1).unwrap(),
                minute: Minute::new(2).unwrap()
            }
        );
    }
    for bad in ["Mon", "monday", "mo", "", "7", "weekday"] {
        parse_error::<When>(&format!(
            r#"{{"every":"week","day":"{bad}","hour":1,"minute":2}}"#
        ));
    }
    parse_error::<When>(r#"{"every":"week","hour":1,"minute":2}"#);
    parse_error::<When>(r#"{"every":"month","hour":1,"minute":2}"#);
    parse_error::<When>(r#"{"every":"day","hour":-1,"minute":2}"#);
    parse_error::<When>(r#"{"every":"day","hour":1}"#);
}

#[test]
fn a_schedule_with_no_base_is_written_as_an_empty_string_and_read_back_as_none() {
    let project = ProjectId::random();
    let none = Schedule {
        base: None,
        ..schedule(project)
    };
    assert_round_trip(&none);
    let json = serde_json::to_value(&none).unwrap();
    assert_eq!(json["base"], "");
    let some = Schedule {
        base: Some("develop".into()),
        ..schedule(project)
    };
    assert_round_trip(&some);
    assert_eq!(serde_json::to_value(&some).unwrap()["base"], "develop");
    let mut old = serde_json::to_value(&some).unwrap();
    old["base"] = serde_json::json!("");
    let read: Schedule = serde_json::from_value(old).unwrap();
    assert_eq!(read.base, None);
    let mut old = serde_json::to_value(&some).unwrap();
    old["base"] = serde_json::json!(7);
    assert!(serde_json::from_value::<Schedule>(old).is_err());
}

#[test]
fn a_schedule_is_written_with_the_spec_fields() {
    let project = ProjectId::random();
    let held = schedule(project);
    assert_round_trip(&held);
    let json = serde_json::to_value(&held).unwrap();
    assert_eq!(json["id"], held.id.to_string());
    assert_eq!(json["project"], project.to_string());
    assert_eq!(json["base"], "main");
    assert_eq!(json["name"], "morning-triage");
    assert_eq!(json["model"], "opus");
    assert_eq!(json["prompt"], "Triage the new issues.");
    assert_eq!(json["when"]["every"], "weekday");
    assert_eq!(json["zone"], "Australia/Brisbane");
    assert_eq!(json["paused"], false);
    assert_eq!(json["armed"], 1_700_000_000_000u64);
    assert_eq!(json["fired"], 1_700_086_400_000u64);
    assert_eq!(held.armed, EpochMs(1_700_000_000_000));
    assert_eq!(held.fired, Some(EpochMs(1_700_086_400_000)));
    let unfired = Schedule {
        fired: None,
        ..held
    };
    assert_round_trip(&unfired);
    assert!(serde_json::to_value(&unfired).unwrap()["fired"].is_null());
}

#[test]
fn a_schedule_setting_key_is_written_as_text_and_read_back() {
    let id = ScheduleId::random();
    let key = SettingKey::Schedule(id);
    let text = format!("schedule:{id}");
    assert_eq!(key.to_string(), text);
    assert_eq!(text.parse::<SettingKey>().unwrap(), key);
    assert_round_trip(&key);
    assert!(key.is_schedule());
    assert!(!key.is_host() && !key.is_factory());
    let stamp_key = StampKey::Setting(key.clone());
    assert_eq!(text.parse::<StampKey>().unwrap(), stamp_key);
    assert_round_trip(&stamp_key);
    let item = StampKey::Overwritten(key);
    assert_eq!(
        format!("overwritten:{text}").parse::<StampKey>().unwrap(),
        item
    );
    assert_round_trip(&item);
    for bad in ["schedule", "schedule:", "schedule:nope", "schedules:x"] {
        assert!(bad.parse::<SettingKey>().is_err(), "{bad}");
    }
    for key in [
        SettingKey::Priority,
        SettingKey::Project(ProjectId::random()),
        SettingKey::Host(HostKind::Vims),
        SettingKey::ProjectHost(ProjectId::random()),
    ] {
        assert!(!key.is_schedule(), "{key}");
    }
}

#[test]
fn a_schedule_key_needs_only_the_floor() {
    assert_eq!(
        SettingKey::Schedule(ScheduleId::random()).since(),
        crate::messages::MIN_PROTOCOL
    );
}

#[test]
fn a_pause_and_a_fired_slot_adjust_the_schedule_held_and_are_not_removals() {
    let id = ScheduleId::random();
    let pause = Edit::PauseSchedule { id, paused: true }.value();
    let fired = Edit::ScheduleFired {
        id,
        slot: EpochMs(1),
    }
    .value();
    let removed = Edit::RemoveSchedule { id }.value();
    let changed = Edit::ChangeSchedule {
        id,
        model: "sonnet".into(),
        prompt: "Triage the old issues.".into(),
        when: When::Day {
            hour: Hour::new(15).unwrap(),
            minute: Minute::new(0).unwrap(),
        },
        effort: None,
        limit_minutes: None,
        on_limit: None,
    }
    .value();
    assert_eq!(pause, EditValue::AdjustsHeld);
    assert_eq!(fired, EditValue::AdjustsHeld);
    assert_eq!(changed, EditValue::AdjustsHeld);
    assert_eq!(removed, EditValue::Removes);
    assert_ne!(pause, removed);
    assert_ne!(fired, removed);
    assert_ne!(changed, removed);
}

#[test]
fn each_schedule_edit_names_its_setting_and_the_value_it_leaves() {
    let project = ProjectId::random();
    let held = schedule(project);
    let id = held.id;
    let key = StampKey::Setting(SettingKey::Schedule(id));
    let edits = [
        (
            Edit::CreateSchedule {
                schedule: held.clone(),
            },
            EditValue::Sets(SettingValue::Schedule(held.clone())),
        ),
        (
            Edit::PauseSchedule { id, paused: true },
            EditValue::AdjustsHeld,
        ),
        (
            Edit::ScheduleFired {
                id,
                slot: EpochMs(1_700_172_800_000),
            },
            EditValue::AdjustsHeld,
        ),
        (Edit::RemoveSchedule { id }, EditValue::Removes),
        (
            Edit::ChangeSchedule {
                id,
                model: "sonnet".into(),
                prompt: "Triage the old issues.".into(),
                when: When::Day {
                    hour: Hour::new(15).unwrap(),
                    minute: Minute::new(0).unwrap(),
                },
                effort: None,
                limit_minutes: None,
                on_limit: None,
            },
            EditValue::AdjustsHeld,
        ),
    ];
    for (edit, value) in edits {
        assert_eq!(edit.key(), key, "{edit:?}");
        assert_eq!(edit.value(), value, "{edit:?}");
        assert_round_trip(&edit);
    }
    assert_eq!(
        serde_json::from_str::<Edit>(&format!(
            r#"{{"kind":"pause_schedule","id":"{id}","paused":true}}"#
        ))
        .unwrap(),
        Edit::PauseSchedule { id, paused: true }
    );
    assert_eq!(
        serde_json::from_str::<Edit>(&format!(
            r#"{{"kind":"schedule_fired","id":"{id}","slot":5}}"#
        ))
        .unwrap(),
        Edit::ScheduleFired {
            id,
            slot: EpochMs(5)
        }
    );
    assert_eq!(
        serde_json::from_str::<Edit>(&format!(r#"{{"kind":"remove_schedule","id":"{id}"}}"#))
            .unwrap(),
        Edit::RemoveSchedule { id }
    );
    assert_eq!(
            serde_json::from_str::<Edit>(&format!(
                r#"{{"kind":"change_schedule","id":"{id}","model":"sonnet","prompt":"Triage the old issues.","when":{{"every":"day","hour":15,"minute":0}}}}"#
            ))
            .unwrap(),
            Edit::ChangeSchedule {
                id,
                model: "sonnet".into(),
                prompt: "Triage the old issues.".into(),
                when: When::Day {
                    hour: Hour::new(15).unwrap(),
                    minute: Minute::new(0).unwrap(),
                },
                effort: None,
                limit_minutes: None,
                on_limit: None,
            }
        );
    assert_eq!(
        Edit::Dismiss {
            setting: SettingKey::Schedule(id)
        }
        .key(),
        StampKey::Overwritten(SettingKey::Schedule(id))
    );
}

#[test]
fn shared_settings_hold_the_schedules_by_id() {
    let settings = settings_with_schedules();
    let (id, held) = settings.schedules.iter().next().unwrap();
    let json = serde_json::to_value(&settings).unwrap();
    assert_eq!(json["schedules"][id.to_string()]["name"], "morning-triage");
    assert_eq!(json["stamps"][format!("schedule:{id}")]["seq"], 52);
    assert_eq!(
        json["overwritten"][format!("schedule:{id}")]["kept"]["setting"],
        "schedule"
    );
    assert_eq!(
        held.when,
        When::Weekday {
            hour: Hour::new(9).unwrap(),
            minute: Minute::new(0).unwrap()
        }
    );
    let mac = settings.machines[0].id;
    assert_eq!(json["schedule_seen"][mac.to_string()], 53, "{json}");
    let read: SharedSettings = serde_json::from_value(json).unwrap();
    assert_eq!(read, settings);
}

#[test]
fn settings_without_schedules_are_written_as_they_were_before_them() {
    let settings = settings_with_hosts();
    assert!(settings.schedules.is_empty() && settings.schedule_seen.is_empty());
    let json = serde_json::to_value(&settings).unwrap();
    for field in ["schedules", "schedule_seen"] {
        assert!(json.get(field).is_none(), "{field}: {json}");
    }
    let read: SharedSettings = serde_json::from_value(json).unwrap();
    assert_eq!(read, settings);
}

#[test]
fn a_copy_with_schedules_at_the_floor_is_the_whole_copy() {
    let settings = settings_with_schedules();
    assert_eq!(
        settings.for_protocol(crate::messages::MIN_PROTOCOL),
        settings
    );
}

mod no_limit_values {
    use super::*;

    #[test]
    fn each_limit_has_a_no_limit_value_at_the_end_of_its_range() {
        assert_eq!(Limits::NO_MAX_SESSIONS, u32::MAX);
        assert_eq!(Limits::NO_MAX_LOAD_PER_CORE.to_bits(), f64::MAX.to_bits());
        assert_eq!(Limits::NO_MIN_FREE_DISK, Bytes(0));
    }

    #[test]
    fn limits_at_their_no_limit_values_round_trip() {
        let today = Limits {
            max_sessions: Limits::NO_MAX_SESSIONS,
            max_load_per_core: Limits::NO_MAX_LOAD_PER_CORE,
            min_free_disk: Limits::NO_MIN_FREE_DISK,
        };
        let read: Limits = serde_json::from_str(&serde_json::to_string(&today).unwrap()).unwrap();
        assert_eq!(read, today);
    }
}

pub(crate) fn skill(n: u128) -> Skill {
    Skill {
        id: SkillId(uuid::Uuid::from_u128(n)),
        name: "weekly-deps".into(),
        description: "Update the dependencies each week.".into(),
        digest: "0123456789abcdef".repeat(4),
        size: 4096,
        files: 3,
    }
}

pub(crate) fn settings_with_skills() -> SharedSettings {
    let mut settings = settings_with_schedules();
    let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
    let held = skill(1);
    let key = SettingKey::Skill(held.id);
    settings.skills.insert(held.id, held.clone());
    settings
        .stamps
        .insert(StampKey::Setting(key.clone()), Stamp { seq: 54, by: mac });
    settings.stamps.insert(
        StampKey::Overwritten(key.clone()),
        Stamp { seq: 55, by: mac },
    );
    settings.overwritten.insert(
        key,
        Overwritten {
            kept: Some(SettingValue::Skill(held.clone())),
            lost: Some(SettingValue::Skill(Skill {
                digest: "f".repeat(64),
                ..held
            })),
            lost_stamp: Stamp { seq: 53, by: vps },
        },
    );
    *settings.skill_seen = [(mac, 55), (vps, 53)].into();
    settings.seq = 55;
    settings
}

#[test]
fn a_skill_is_written_with_the_spec_fields() {
    let held = skill(1);
    let json = serde_json::to_value(&held).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "id": "00000000-0000-0000-0000-000000000001",
            "name": "weekly-deps",
            "description": "Update the dependencies each week.",
            "digest": "0123456789abcdef".repeat(4),
            "size": 4096,
            "files": 3,
        })
    );
    assert_round_trip(&held);
}

#[test]
fn a_skill_setting_key_is_written_as_text_and_read_back() {
    let id = SkillId::random();
    let key = SettingKey::Skill(id);
    let text = format!("skill:{id}");
    assert_eq!(key.to_string(), text);
    assert_eq!(text.parse::<SettingKey>().unwrap(), key);
    assert_round_trip(&key);
    assert!(key.is_skill());
    assert!(!key.is_host() && !key.is_factory() && !key.is_schedule() && !key.is_plain());
    let stamp_key = StampKey::Setting(key.clone());
    assert_eq!(text.parse::<StampKey>().unwrap(), stamp_key);
    assert_round_trip(&stamp_key);
    let item = StampKey::Overwritten(key);
    assert_eq!(
        format!("overwritten:{text}").parse::<StampKey>().unwrap(),
        item
    );
    assert_round_trip(&item);
    for bad in ["skill", "skill:", "skill:nope", "skills:x"] {
        assert!(bad.parse::<SettingKey>().is_err(), "{bad}");
    }
    for key in [
        SettingKey::Priority,
        SettingKey::Host(HostKind::Vims),
        SettingKey::Schedule(ScheduleId::random()),
    ] {
        assert!(!key.is_skill(), "{key}");
    }
}

#[test]
fn a_skill_key_needs_only_the_floor() {
    assert_eq!(
        SettingKey::Skill(SkillId::random()).since(),
        crate::messages::MIN_PROTOCOL
    );
}

#[test]
fn each_skill_edit_names_its_setting_and_the_value_it_leaves() {
    let held = skill(1);
    let id = held.id;
    let key = StampKey::Setting(SettingKey::Skill(id));
    let edits = [
        (
            Edit::PutSkill {
                skill: held.clone(),
            },
            EditValue::Sets(SettingValue::Skill(held.clone())),
        ),
        (Edit::RemoveSkill { id }, EditValue::Removes),
    ];
    for (edit, value) in edits {
        assert_eq!(edit.key(), key, "{edit:?}");
        assert_eq!(edit.value(), value, "{edit:?}");
        assert_round_trip(&edit);
    }
    assert_eq!(
        serde_json::from_str::<Edit>(&format!(r#"{{"kind":"remove_skill","id":"{id}"}}"#)).unwrap(),
        Edit::RemoveSkill { id }
    );
    let put = serde_json::to_value(Edit::PutSkill { skill: held }).unwrap();
    assert_eq!(put["kind"], "put_skill");
    assert_eq!(put["skill"]["name"], "weekly-deps");
    assert_eq!(
        Edit::Dismiss {
            setting: SettingKey::Skill(id)
        }
        .key(),
        StampKey::Overwritten(SettingKey::Skill(id))
    );
}

#[test]
fn shared_settings_hold_the_skills_by_id() {
    let settings = settings_with_skills();
    let (id, _) = settings.skills.iter().next().unwrap();
    let json = serde_json::to_value(&settings).unwrap();
    assert_eq!(json["skills"][id.to_string()]["name"], "weekly-deps");
    assert_eq!(json["stamps"][format!("skill:{id}")]["seq"], 54);
    assert_eq!(
        json["overwritten"][format!("skill:{id}")]["kept"]["setting"],
        "skill"
    );
    let mac = settings.machines[0].id;
    assert_eq!(json["skill_seen"][mac.to_string()], 55, "{json}");
    let read: SharedSettings = serde_json::from_value(json).unwrap();
    assert_eq!(read, settings);
}

#[test]
fn settings_without_skills_are_written_as_they_were_before_them() {
    let settings = settings_with_schedules();
    assert!(settings.skills.is_empty() && settings.skill_seen.is_empty());
    let json = serde_json::to_value(&settings).unwrap();
    for field in ["skills", "skill_seen"] {
        assert!(json.get(field).is_none(), "{field}: {json}");
    }
    let read: SharedSettings = serde_json::from_value(json).unwrap();
    assert_eq!(read, settings);
}

#[test]
fn a_skill_at_every_cap_is_a_few_kilobytes_on_the_wire_and_holds_no_file_content() {
    let largest = Skill {
        id: SkillId::random(),
        name: "z".repeat(SKILL_NAME_MAX),
        description: "\u{1}".repeat(SKILL_DESCRIPTION_MAX),
        digest: "f".repeat(64),
        size: SKILL_MAX_BYTES,
        files: SKILL_MAX_FILES,
    };
    assert_eq!(largest.refusal(), None);
    let edit = serde_json::to_vec(&Edit::PutSkill {
        skill: largest.clone(),
    })
    .unwrap();
    assert!(edit.len() <= 8 * 1024, "{}", edit.len());
    let mut settings = settings_with_skills();
    let before = serde_json::to_vec(&settings).unwrap().len();
    settings.skills.insert(largest.id, largest);
    let after = serde_json::to_vec(&settings).unwrap().len();
    assert!(after - before <= 8 * 1024, "{}", after - before);
    let json = serde_json::to_value(skill(1)).unwrap();
    let mut fields: Vec<&str> = json
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    fields.sort_unstable();
    assert_eq!(
        fields,
        ["description", "digest", "files", "id", "name", "size"]
    );
}

#[test]
fn a_copy_naming_a_setting_kind_this_build_does_not_know_is_refused_whole() {
    let stamp = serde_json::json!({ "seq": 56, "by": MachineId::random() });
    let with = |kind: &str| {
        let mut json = serde_json::to_value(settings_with_skills()).unwrap();
        json["stamps"][format!("{kind}:{}", SkillId::random())] = stamp.clone();
        serde_json::from_value::<SharedSettings>(json)
    };
    assert!(with("skill").is_ok());
    assert!(with("widget").is_err());
}

#[test]
fn a_copy_with_skills_at_the_floor_is_the_whole_copy() {
    let settings = settings_with_skills();
    assert_eq!(
        settings.for_protocol(crate::messages::MIN_PROTOCOL),
        settings
    );
}

fn machine_json(key: &str) -> String {
    format!(
        r#"{{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","name":"m","address":"a","key":"{key}"}}"#
    )
}

#[test]
fn a_machine_key_that_is_not_hex_is_refused() {
    for key in ["zz", "abc"] {
        assert!(
            parse_error::<Machine>(&machine_json(key)).contains("not hex"),
            "{key}"
        );
    }
    for key in ["", "00ff", "ABCD"] {
        serde_json::from_str::<Machine>(&machine_json(key)).expect(key);
    }
}

fn rules_skill() -> Skill {
    skill(1)
}

#[test]
fn a_skill_within_every_rule_has_no_refusal() {
    assert_eq!(rules_skill().refusal(), None);
    let edge = Skill {
        name: format!("a{}", "-".repeat(63)),
        description: "d".repeat(SKILL_DESCRIPTION_MAX),
        digest: "f".repeat(64),
        size: SKILL_MAX_BYTES,
        files: SKILL_MAX_FILES,
        ..rules_skill()
    };
    assert_eq!(edge.refusal(), None);
    let least = Skill {
        name: "0".into(),
        description: "d".into(),
        size: 0,
        files: 1,
        ..rules_skill()
    };
    assert_eq!(least.refusal(), None);
}

#[test]
fn each_skill_field_rule_refuses_with_its_own_phrase() {
    let named = |name: &str| Skill {
        name: name.into(),
        ..rules_skill()
    };
    for name in ["", "-a", "A", "a_b", "a b", "\u{e9}", &"a".repeat(65)] {
        assert_eq!(
            named(name).refusal(),
            Some("the skill name is not 1 to 64 lowercase letters, digits and hyphens"),
            "{name:?}"
        );
    }
    for description in [String::new(), "d".repeat(SKILL_DESCRIPTION_MAX + 1)] {
        let skill = Skill {
            description,
            ..rules_skill()
        };
        assert_eq!(
            skill.refusal(),
            Some("the skill description is not 1 to 1024 characters")
        );
    }
    let wide = Skill {
        description: "\u{e9}".repeat(SKILL_DESCRIPTION_MAX),
        ..rules_skill()
    };
    assert_eq!(wide.refusal(), None);
    for digest in [
        "",
        "a",
        &"a".repeat(63),
        &"a".repeat(65),
        &"A".repeat(64),
        &"g".repeat(64),
    ] {
        let skill = Skill {
            digest: digest.into(),
            ..rules_skill()
        };
        assert_eq!(
            skill.refusal(),
            Some("the skill digest is not 64 lowercase hex characters"),
            "{digest:?}"
        );
    }
    let big = Skill {
        size: SKILL_MAX_BYTES + 1,
        ..rules_skill()
    };
    assert_eq!(big.refusal(), Some("the skill is larger than 10 MiB"));
    for files in [0, SKILL_MAX_FILES + 1] {
        let skill = Skill {
            files,
            ..rules_skill()
        };
        assert_eq!(
            skill.refusal(),
            Some("the skill does not hold 1 to 2000 files")
        );
    }
}

#[test]
fn skill_name_ok_accepts_only_a_lowercase_slug_of_up_to_64() {
    assert!(skill_name_ok("a"));
    assert!(skill_name_ok("9-lives"));
    assert!(skill_name_ok(&"a".repeat(64)));
    assert!(!skill_name_ok(""));
    assert!(!skill_name_ok("-x"));
    assert!(!skill_name_ok("X"));
    assert!(!skill_name_ok(&"a".repeat(65)));
}

#[test]
fn skill_named_picks_the_live_skill_with_the_higher_stamp() {
    let low = MachineId(uuid::Uuid::from_u128(1));
    let high = MachineId(uuid::Uuid::from_u128(2));
    let (one, two) = (skill(1), skill(2));
    let other = Skill {
        name: "other".into(),
        ..skill(3)
    };
    let mut settings = SharedSettings::default();
    assert!(settings.skill_named("weekly-deps").is_none());
    for held in [&one, &two, &other] {
        settings.skills.insert(held.id, held.clone());
    }
    let mut stamped = |a: (u64, MachineId), b: (u64, MachineId)| {
        for (held, (seq, by)) in [(&one, a), (&two, b)] {
            settings.stamps.insert(
                StampKey::Setting(SettingKey::Skill(held.id)),
                Stamp { seq, by },
            );
        }
        settings.clone()
    };
    let named = |s: &SharedSettings| s.skill_named("weekly-deps").cloned();
    assert_eq!(named(&stamped((3, low), (4, low))), Some(two.clone()));
    assert_eq!(named(&stamped((5, low), (4, high))), Some(one.clone()));
    assert_eq!(named(&stamped((4, high), (4, low))), Some(two.clone()));
    assert_eq!(named(&stamped((4, low), (4, high))), Some(one.clone()));
    let both = stamped((1, low), (1, low));
    assert_eq!(both.skill_named("other"), Some(&other));
    assert_eq!(both.skill_named("absent"), None);
    let mut settings = both;
    settings.skills.remove(&two.id);
    assert_eq!(named(&settings), Some(one.clone()));
    settings.skills.remove(&one.id);
    assert_eq!(named(&settings), None);
}

const LATER_KEY: &str = "later:00000000-0000-0000-0000-000000000001";

fn settings_a_later_build_wrote() -> (String, SharedSettings) {
    let by = MachineId(uuid::Uuid::from_u128(5));
    let project = Project {
        id: ProjectId(uuid::Uuid::from_u128(6)),
        name: "web".into(),
        repo: "acme/web".into(),
    };
    let key = SettingKey::Project(project.id);
    let stamp = Stamp { seq: 3, by };
    let json = serde_json::json!({
        "seq": 3,
        "machines": [],
        "priority": [],
        "projects": [project],
        "limits": {},
        "stamps": {
            key.to_string(): stamp,
            LATER_KEY: { "seq": 2, "by": by },
        },
        "overwritten": {
            LATER_KEY: { "kept": null, "lost": null, "lost_stamp": { "seq": 1, "by": by } },
            key.to_string(): {
                "kept": { "setting": "later", "value": {} },
                "lost": null,
                "lost_stamp": { "seq": 1, "by": by },
            },
        },
        "host": { "later": { "kind": "later" } },
    });
    let readable = SharedSettings {
        seq: 3,
        projects: vec![project],
        stamps: [(StampKey::Setting(key), stamp)].into(),
        ..SharedSettings::default()
    };
    (json.to_string(), readable)
}

#[test]
fn a_lenient_read_leaves_out_and_counts_what_this_build_cannot_name() {
    let (json, readable) = settings_a_later_build_wrote();
    assert!(serde_json::from_str::<SharedSettings>(&json).is_err());
    let (read, dropped) = SharedSettings::from_json_lenient(&json).unwrap();
    assert_eq!(read, readable);
    assert_eq!(dropped, 4);
}

#[test]
fn a_lenient_read_of_settings_this_build_reads_strictly_drops_nothing() {
    let mut held = settings_with_accounts();
    held.host
        .insert(HostKind::Vims, HostSettings::Vims(VimsSettings::default()));
    for settings in [held, SharedSettings::default()] {
        let json = serde_json::to_string(&settings).unwrap();
        let strict = serde_json::from_str::<SharedSettings>(&json).unwrap();
        let (read, dropped) = SharedSettings::from_json_lenient(&json).unwrap();
        assert_eq!(read, strict);
        assert_eq!(read, settings);
        assert_eq!(dropped, 0);
    }
}

#[test]
fn a_lenient_read_of_what_is_not_settings_is_an_error() {
    for json in [
        "{",
        r#"{"machines":[],"priority":[],"projects":[],"limits":{}}"#,
        "[]",
        "3",
    ] {
        assert!(SharedSettings::from_json_lenient(json).is_err(), "{json}");
    }
}

pub(crate) fn lesson(n: u8) -> Lesson {
    Lesson {
        id: LessonId([n; 16]),
        skill: "weekly-deps".into(),
        text: "- run the audit before the bump".into(),
        session: crate::ids::SessionId(uuid::Uuid::from_u128(9)),
        project: Some(ProjectId(uuid::Uuid::from_u128(7))),
        at: 1_700_000_000_000,
        exported: false,
    }
}

pub(crate) fn settings_with_lessons() -> SharedSettings {
    let mut settings = settings_with_skills();
    let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
    let held = lesson(1);
    let key = SettingKey::Lesson(held.id);
    settings.lessons.insert(held.id, held.clone());
    settings
        .stamps
        .insert(StampKey::Setting(key.clone()), Stamp { seq: 56, by: mac });
    settings.stamps.insert(
        StampKey::Overwritten(key.clone()),
        Stamp { seq: 57, by: mac },
    );
    settings.overwritten.insert(
        key,
        Overwritten {
            kept: Some(SettingValue::Lesson(held.clone())),
            lost: Some(SettingValue::Lesson(Lesson {
                exported: true,
                ..held
            })),
            lost_stamp: Stamp { seq: 55, by: vps },
        },
    );
    *settings.lesson_seen = [(mac, 57), (vps, 55)].into();
    settings.seq = 57;
    settings
}

pub(crate) fn identity(n: u8) -> IdentityKey {
    IdentityKey::new("acme", &format!("dev{n}@acme.dev"))
}

pub(crate) fn settings_with_accounts() -> SharedSettings {
    let mut settings = settings_with_lessons();
    let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
    let claude = settings
        .accounts
        .providers
        .entry(Provider::Claude)
        .or_default();
    claude.order = vec![identity(1), identity(2)];
    claude.disabled = [identity(2)].into();
    claude.removed = [identity(3)].into();
    let defaults = SessionDefaults {
        provider: Provider::Claude.as_str().into(),
        model: "sonnet".into(),
        effort: "max".into(),
    };
    settings.accounts.defaults = Some(defaults.clone());
    let items = [
        (
            SettingKey::AccountOrder(Provider::Claude),
            SettingValue::AccountOrder(vec![identity(1), identity(2)]),
            SettingValue::AccountOrder(vec![identity(2), identity(1)]),
        ),
        (
            SettingKey::AccountDisabled(Provider::Claude),
            SettingValue::AccountDisabled([identity(2)].into()),
            SettingValue::AccountDisabled([identity(1)].into()),
        ),
        (
            SettingKey::AccountRemoved(Provider::Claude),
            SettingValue::AccountRemoved([identity(3)].into()),
            SettingValue::AccountRemoved(Default::default()),
        ),
        (
            SettingKey::AccountDefaults,
            SettingValue::AccountDefaults(defaults.clone()),
            SettingValue::AccountDefaults(SessionDefaults {
                model: "opus".into(),
                ..defaults
            }),
        ),
    ];
    for (seq, (key, kept, lost)) in (58..).zip(items) {
        settings
            .stamps
            .insert(StampKey::Setting(key.clone()), Stamp { seq, by: mac });
        settings.stamps.insert(
            StampKey::Overwritten(key.clone()),
            Stamp {
                seq: seq + 4,
                by: mac,
            },
        );
        settings.overwritten.insert(
            key,
            Overwritten {
                kept: Some(kept),
                lost: Some(lost),
                lost_stamp: Stamp {
                    seq: seq - 1,
                    by: vps,
                },
            },
        );
    }
    *settings.account_seen = [(mac, 65), (vps, 60)].into();
    settings.seq = 65;
    settings
}

mod account_setting;

pub(crate) fn director_on() -> DirectorSettings {
    DirectorSettings::new(
        NeedsInfoMode::Off,
        StuckRetryMode::Off,
        AnswersPerIssue::new(3).unwrap(),
        true,
        DisputedFindingMode::Off,
    )
}

pub(crate) fn settings_with_director() -> SharedSettings {
    let mut settings = settings_with_accounts();
    let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
    settings.director = director_on();
    settings.stamps.insert(
        StampKey::Setting(SettingKey::Director),
        Stamp { seq: 66, by: mac },
    );
    settings.stamps.insert(
        StampKey::Overwritten(SettingKey::Director),
        Stamp { seq: 67, by: mac },
    );
    settings.overwritten.insert(
        SettingKey::Director,
        Overwritten {
            kept: Some(SettingValue::Director(director_on())),
            lost: Some(SettingValue::Director(DirectorSettings::new(
                NeedsInfoMode::Draft,
                StuckRetryMode::Send,
                AnswersPerIssue::new(5).unwrap(),
                false,
                DisputedFindingMode::Rule,
            ))),
            lost_stamp: Stamp { seq: 65, by: vps },
        },
    );
    *settings.director_seen = [(mac, 67), (vps, 66)].into();
    settings.seq = 67;
    settings
}

mod director;

pub(crate) mod director_learnings {
    use super::*;
    use crate::messages::{LEARNINGS_SINCE, SCHEDULE_CHANGES_SINCE};

    pub(crate) fn learning(n: u64) -> Learning {
        Learning {
            text: format!("Check the changelog before you answer {n}."),
        }
    }

    pub(crate) fn settings_with_learnings() -> SharedSettings {
        let mut settings = settings_with_director();
        let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
        let project = settings.projects[0].id;
        let key = SettingKey::Learning(project, 1);
        settings
            .learnings
            .entry(project)
            .or_default()
            .insert(1, learning(1));
        settings
            .stamps
            .insert(StampKey::Setting(key.clone()), Stamp { seq: 68, by: mac });
        settings.stamps.insert(
            StampKey::Overwritten(key.clone()),
            Stamp { seq: 69, by: mac },
        );
        settings.overwritten.insert(
            key,
            Overwritten {
                kept: Some(SettingValue::Learning(learning(1))),
                lost: Some(SettingValue::Learning(Learning {
                    text: "the other side".into(),
                })),
                lost_stamp: Stamp { seq: 67, by: vps },
            },
        );
        *settings.learning_seen = [(mac, 69), (vps, 67)].into();
        settings.seq = 69;
        settings
    }

    #[test]
    fn a_learning_key_is_written_as_text_and_read_back() {
        let project = ProjectId(uuid::Uuid::from_u128(7));
        let key = SettingKey::Learning(project, 12);
        let text = format!("learning:{project}:12");
        assert_eq!(key.to_string(), text);
        assert_eq!(text.parse::<SettingKey>().unwrap(), key);
        assert_round_trip(&key);
        assert_eq!(key.family(), Some(Family::Learning));
        assert_eq!(key.since(), LEARNINGS_SINCE);
        assert!(!key.is_plain());
        let stamp_key = StampKey::Setting(key.clone());
        assert_eq!(text.parse::<StampKey>().unwrap(), stamp_key);
        assert_round_trip(&stamp_key);
        let item = StampKey::Overwritten(key);
        assert_eq!(
            format!("overwritten:{text}").parse::<StampKey>().unwrap(),
            item
        );
        for bad in [
            "learning".to_owned(),
            "learning:".to_owned(),
            format!("learning:{project}"),
            format!("learning:{project}:"),
            format!("learning:{project}:x"),
            format!("learning:{project}:-1"),
            format!("learning:{project}:1:2"),
            "learning:nope:1".to_owned(),
            format!("learnings:{project}:1"),
        ] {
            assert!(bad.parse::<SettingKey>().is_err(), "{bad}");
        }
    }

    #[test]
    fn learnings_are_a_family_of_their_own_named_learning_after_the_director() {
        assert_eq!(Family::ALL[7], Family::Learning);
        assert_eq!(Family::ALL[6], Family::Director);
        assert_eq!(Family::Learning.name(), "learning");
        assert_eq!(Family::Learning.since(), LEARNINGS_SINCE);
        assert_eq!(LEARNINGS_SINCE, SCHEDULE_CHANGES_SINCE + 1);
        assert!(Family::Director.since() < Family::Learning.since());
    }

    #[test]
    fn a_learning_is_text_alone_and_the_limit_is_500_characters() {
        assert_eq!(LEARNING_MAX_CHARS, 500);
        assert_eq!(
            serde_json::to_value(learning(1)).unwrap(),
            serde_json::json!({ "text": "Check the changelog before you answer 1." })
        );
        assert_round_trip(&learning(2));
    }

    #[test]
    fn a_learning_text_is_trimmed_and_1_to_500_characters_with_one_rule_to_say_so() {
        assert_eq!(
            learning_text("  Read the thread.\n"),
            Ok("Read the thread.")
        );
        let longest = "é".repeat(LEARNING_MAX_CHARS);
        assert_eq!(learning_text(&format!(" {longest} ")), Ok(longest.as_str()));
        let too_long = "x".repeat(LEARNING_MAX_CHARS + 1);
        for bad in ["", "   ", "\n\t ", too_long.as_str()] {
            assert_eq!(learning_text(bad), Err(LEARNING_TEXT_RULE), "{bad:?}");
        }
        assert_eq!(LEARNING_TEXT_RULE, "a learning is 1 to 500 characters");
    }

    #[test]
    fn each_learning_edit_names_its_setting_and_the_value_it_leaves() {
        let project = ProjectId(uuid::Uuid::from_u128(7));
        let text = "Ask for the log.".to_owned();
        let edits = [
            (
                Edit::AddLearning {
                    project,
                    text: text.clone(),
                },
                StampKey::Setting(SettingKey::Learning(project, 0)),
                EditValue::AdjustsHeld,
            ),
            (
                Edit::SetLearning {
                    project,
                    number: 3,
                    text: text.clone(),
                },
                StampKey::Setting(SettingKey::Learning(project, 3)),
                EditValue::Sets(SettingValue::Learning(Learning { text })),
            ),
            (
                Edit::RemoveLearning { project, number: 3 },
                StampKey::Setting(SettingKey::Learning(project, 3)),
                EditValue::Removes,
            ),
        ];
        for (edit, key, value) in edits {
            assert_eq!(edit.key(), key, "{edit:?}");
            assert_eq!(edit.value(), value, "{edit:?}");
            assert_round_trip(&edit);
        }
        let add = serde_json::to_value(Edit::AddLearning {
            project,
            text: "x".into(),
        })
        .unwrap();
        assert_eq!(add["kind"], "add_learning");
        assert_eq!(
            Edit::Dismiss {
                setting: SettingKey::Learning(project, 2)
            }
            .key(),
            StampKey::Overwritten(SettingKey::Learning(project, 2))
        );
    }

    #[test]
    fn shared_settings_hold_the_learnings_by_project_and_number_and_read_them_back() {
        let settings = settings_with_learnings();
        let project = settings.projects[0].id;
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(
            json["learnings"][project.to_string()]["1"]["text"],
            "Check the changelog before you answer 1."
        );
        assert_eq!(json["stamps"][format!("learning:{project}:1")]["seq"], 68);
        assert_eq!(
            json["overwritten"][format!("learning:{project}:1")]["kept"]["setting"],
            "learning"
        );
        let mac = settings.machines[0].id;
        assert_eq!(json["learning_seen"][mac.to_string()], 69, "{json}");
        let read: SharedSettings = serde_json::from_value(json).unwrap();
        assert_eq!(read, settings);
    }

    #[test]
    fn settings_without_learnings_are_written_as_they_were_before_them() {
        let settings = settings_with_director();
        assert!(settings.learnings.is_empty() && settings.learning_seen.is_empty());
        let json = serde_json::to_value(&settings).unwrap();
        for field in ["learnings", "learning_seen"] {
            assert!(json.get(field).is_none(), "{field}: {json}");
        }
        let read: SharedSettings = serde_json::from_value(json).unwrap();
        assert_eq!(read, settings);
    }

    #[test]
    fn a_copy_for_a_peer_below_learnings_since_carries_no_learning_key_value_or_stamp() {
        let settings = settings_with_learnings();
        let copy = settings.for_protocol(SCHEDULE_CHANGES_SINCE);
        assert!(copy.learnings.is_empty());
        assert!(copy.learning_seen.is_empty());
        assert!(
            copy.stamps
                .keys()
                .all(|key| key.setting().family() != Some(Family::Learning))
        );
        assert!(
            copy.overwritten
                .keys()
                .all(|key| key.family() != Some(Family::Learning))
        );
        let json = serde_json::to_string(&copy).unwrap();
        assert!(!json.contains("learning"), "{json}");
        assert_eq!(copy.director, settings.director);
        assert_eq!(settings.for_protocol(LEARNINGS_SINCE), settings);
    }
}

pub(crate) mod machine_pause {
    use super::*;
    use crate::messages::{LEARNINGS_SINCE, MACHINE_PAUSE_SINCE};

    pub(crate) fn settings_with_pause() -> SharedSettings {
        let mut settings = super::director_learnings::settings_with_learnings();
        let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
        let key = SettingKey::Paused(vps);
        settings.paused.insert(vps);
        settings
            .stamps
            .insert(StampKey::Setting(key.clone()), Stamp { seq: 70, by: mac });
        settings.stamps.insert(
            StampKey::Overwritten(key.clone()),
            Stamp { seq: 71, by: mac },
        );
        settings.overwritten.insert(
            key,
            Overwritten {
                kept: Some(SettingValue::Paused),
                lost: None,
                lost_stamp: Stamp { seq: 69, by: vps },
            },
        );
        *settings.pause_seen = [(mac, 71), (vps, 69)].into();
        settings.seq = 71;
        settings
    }

    #[test]
    fn a_paused_key_is_written_as_text_and_read_back() {
        let machine = MachineId(uuid::Uuid::from_u128(9));
        let key = SettingKey::Paused(machine);
        let text = format!("paused:{machine}");
        assert_eq!(key.to_string(), text);
        assert_eq!(text.parse::<SettingKey>().unwrap(), key);
        assert_round_trip(&key);
        assert_eq!(key.family(), Some(Family::Pause));
        assert_eq!(key.since(), MACHINE_PAUSE_SINCE);
        assert!(!key.is_plain());
        assert!(key.is_pause());
        assert!(!SettingKey::Limits(machine).is_pause());
        let stamp_key = StampKey::Setting(key.clone());
        assert_eq!(text.parse::<StampKey>().unwrap(), stamp_key);
        assert_round_trip(&stamp_key);
        assert_eq!(
            format!("overwritten:{text}").parse::<StampKey>().unwrap(),
            StampKey::Overwritten(key)
        );
        for bad in [
            "paused".to_owned(),
            "paused:".to_owned(),
            "paused:nope".to_owned(),
            format!("paused:{machine}:1"),
            format!("pause:{machine}"),
        ] {
            assert!(bad.parse::<SettingKey>().is_err(), "{bad}");
        }
    }

    #[test]
    fn a_machine_pause_is_a_family_of_its_own_named_machine_pause_and_before_the_council() {
        assert_eq!(Family::ALL[8], Family::Pause);
        assert_eq!(Family::ALL.len(), 16);
        assert_eq!(Family::Pause.name(), "machine pause");
        assert_eq!(Family::Pause.since(), MACHINE_PAUSE_SINCE);
        assert!(Family::Learning.since() < Family::Pause.since());
    }

    #[test]
    fn a_pause_value_is_written_as_its_tag_alone_and_read_back() {
        let json = serde_json::to_value(SettingValue::Paused).unwrap();
        assert_eq!(json, serde_json::json!({ "setting": "paused" }));
        assert_eq!(
            serde_json::from_value::<SettingValue>(json).unwrap(),
            SettingValue::Paused
        );
        assert_round_trip(&SettingValue::Paused);
    }

    #[test]
    fn pausing_sets_the_machine_s_pause_and_unpausing_removes_it() {
        let machine = MachineId(uuid::Uuid::from_u128(9));
        let key = StampKey::Setting(SettingKey::Paused(machine));
        let pause = Edit::SetPaused {
            machine,
            paused: true,
        };
        assert_eq!(pause.key(), key);
        assert_eq!(pause.value(), EditValue::Sets(SettingValue::Paused));
        assert_round_trip(&pause);
        let unpause = Edit::SetPaused {
            machine,
            paused: false,
        };
        assert_eq!(unpause.key(), key);
        assert_eq!(unpause.value(), EditValue::Removes);
        assert_round_trip(&unpause);
        let json = serde_json::to_value(&pause).unwrap();
        assert_eq!(json["kind"], "set_paused", "{json}");
        assert_eq!(json["machine"], machine.to_string(), "{json}");
        assert_eq!(json["paused"], true, "{json}");
        assert_eq!(
            Edit::Dismiss {
                setting: SettingKey::Paused(machine)
            }
            .key(),
            StampKey::Overwritten(SettingKey::Paused(machine))
        );
    }

    #[test]
    fn shared_settings_hold_the_paused_machines_and_read_them_back() {
        let settings = settings_with_pause();
        let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(
            json["paused"],
            serde_json::json!([vps.to_string()]),
            "{json}"
        );
        assert_eq!(json["stamps"][format!("paused:{vps}")]["seq"], 70);
        assert_eq!(
            json["overwritten"][format!("paused:{vps}")]["kept"]["setting"],
            "paused"
        );
        assert_eq!(json["pause_seen"][mac.to_string()], 71, "{json}");
        let read: SharedSettings = serde_json::from_value(json).unwrap();
        assert_eq!(read, settings);
    }

    #[test]
    fn settings_with_no_pause_are_written_as_they_were_before_it_and_an_old_copy_parses() {
        let settings = super::director_learnings::settings_with_learnings();
        assert!(settings.paused.is_empty() && settings.pause_seen.is_empty());
        let json = serde_json::to_value(&settings).unwrap();
        for field in ["paused", "pause_seen"] {
            assert!(json.get(field).is_none(), "{field}: {json}");
        }
        let read: SharedSettings = serde_json::from_value(json).unwrap();
        assert_eq!(read, settings);
        assert!(read.paused.is_empty());
    }

    #[test]
    fn a_copy_for_a_peer_below_machine_pause_since_carries_no_pause_key_value_or_stamp() {
        let settings = settings_with_pause();
        let copy = settings.for_protocol(LEARNINGS_SINCE);
        assert!(copy.paused.is_empty());
        assert!(copy.pause_seen.is_empty());
        assert!(
            copy.stamps
                .keys()
                .all(|key| key.setting().family() != Some(Family::Pause))
        );
        assert!(
            copy.overwritten
                .keys()
                .all(|key| key.family() != Some(Family::Pause))
        );
        let json = serde_json::to_string(&copy).unwrap();
        let fields = serde_json::to_value(&copy).unwrap();
        assert!(fields.get("paused").is_none(), "{json}");
        assert!(fields.get("pause_seen").is_none(), "{json}");
        assert!(!json.contains("\"paused:"), "{json}");
        assert!(!json.contains("overwritten:paused:"), "{json}");
        assert!(!json.contains(r#""setting":"paused""#), "{json}");
        assert_eq!(copy.limits, settings.limits);
        assert_eq!(copy.learnings, settings.learnings);
        assert_eq!(settings.for_protocol(MACHINE_PAUSE_SINCE), settings);
    }
}

pub(crate) mod fleet_limits {
    use super::*;
    use crate::messages::FLEET_LIMITS_SINCE;

    fn limits(max_sessions: u32, max_load_per_core: f64, disk: u64) -> Limits {
        Limits {
            max_sessions,
            max_load_per_core,
            min_free_disk: Bytes(disk),
        }
    }

    pub(super) fn hold(settings: &mut SharedSettings) {
        let by = settings.machines[0].id;
        let key = SettingKey::FleetLimits;
        settings.fleet_limits = Some(limits(2, 2.0, 50));
        for stamped in [
            StampKey::Setting(key.clone()),
            StampKey::Overwritten(key.clone()),
        ] {
            settings.stamps.insert(stamped, Stamp { seq: 93, by });
        }
        settings.overwritten.insert(
            key,
            Overwritten {
                kept: Some(SettingValue::Limits(limits(2, 2.0, 50))),
                lost: None,
                lost_stamp: Stamp { seq: 1, by },
            },
        );
        *settings.fleet_limits_seen = [(by, 93)].into();
    }

    #[test]
    fn a_machine_takes_the_fleet_s_limit_wherever_its_own_is_unset() {
        let mut settings = settings();
        let (own, plain) = (settings.machines[0].id, settings.machines[1].id);
        settings.fleet_limits = Some(limits(2, 2.0, 50));
        settings.limits = [(
            own,
            Limits {
                max_sessions: 0,
                ..Limits::NONE
            },
        )]
        .into();
        assert_eq!(
            settings.limits_in_effect(),
            [(own, limits(0, 2.0, 50)), (plain, limits(2, 2.0, 50))].into()
        );
    }

    #[test]
    fn without_a_fleet_limit_each_machine_keeps_exactly_its_own() {
        let settings = settings();
        assert_eq!(settings.limits_in_effect(), settings.limits);
    }

    #[test]
    fn the_key_and_the_edit_read_back_and_name_the_constant() {
        let key = SettingKey::FleetLimits;
        assert_eq!(key.to_string(), "fleet_limits");
        assert_eq!(key.to_string().parse(), Ok(key.clone()));
        assert_eq!(key.since(), FLEET_LIMITS_SINCE);
        for limits in [Some(limits(3, 1.5, 10)), None] {
            let edit = Edit::SetFleetLimits { limits };
            assert_eq!(edit.key(), StampKey::Setting(key.clone()));
            assert_round_trip(&edit);
        }
    }

    #[test]
    fn a_copy_written_before_the_change_still_parses_with_no_fleet_limit() {
        let json = serde_json::to_value(settings()).unwrap();
        assert!(json.get("fleet_limits").is_none());
        assert!(json.get("fleet_limits_seen").is_none());
        let back: SharedSettings = serde_json::from_value(json).unwrap();
        assert_eq!(back.fleet_limits, None);
    }
}

pub(crate) mod scripts {
    use super::*;
    use crate::messages::SCRIPTS_SINCE;
    use crate::script::{FleetScript, ScriptChange, ScriptCopy, ScriptProject};
    use serde_json::json;
    use uuid::Uuid;

    fn copy() -> ScriptCopy {
        serde_json::from_value(json!({
            "digest": "d1",
            "manifest": {
                "kind": "script", "contract": 1, "name": "ticket", "version": "1.0.0",
                "run": ["./run.sh"], "events": ["pull_request_opened"],
                "settings": [
                    { "id": "loud", "label": "Loud", "type": "switch", "default": false }
                ]
            }
        }))
        .unwrap()
    }

    fn listed(project: ProjectId) -> FleetScript {
        let ScriptCopy { digest, manifest } = copy();
        FleetScript {
            digest,
            manifest,
            on: true,
            added: 5,
            values: [("loud".to_owned(), json!(true))].into(),
            project_values: [(project, [("loud".to_owned(), json!(false))].into())].into(),
            projects: [(
                project,
                ScriptProject {
                    id: Uuid::from_u128(7),
                    since: [("pull_request_opened".to_owned(), 9)].into(),
                },
            )]
            .into(),
        }
    }

    pub(super) fn hold(settings: &mut SharedSettings) {
        let by = settings.machines[0].id;
        let script = listed(settings.projects[0].id);
        settings.scripts = [("ticket".to_owned(), script.clone())].into();
        settings.scripts_stopped = true;
        for (key, kept) in [
            (
                SettingKey::Script("ticket".to_owned()),
                SettingValue::Script(script),
            ),
            (SettingKey::ScriptsStopped, SettingValue::ScriptsStopped),
        ] {
            for stamped in [
                StampKey::Setting(key.clone()),
                StampKey::Overwritten(key.clone()),
            ] {
                settings.stamps.insert(stamped, Stamp { seq: 94, by });
            }
            settings.overwritten.insert(
                key,
                Overwritten {
                    kept: Some(kept),
                    lost: None,
                    lost_stamp: Stamp { seq: 1, by },
                },
            );
        }
        *settings.script_seen = [(by, 94)].into();
    }

    #[test]
    fn the_keys_and_the_edits_read_back_and_name_the_constant() {
        let script = SettingKey::Script("ticket".to_owned());
        assert_eq!(script.to_string(), "script:ticket");
        assert!("script:".parse::<SettingKey>().is_err());
        let project = ProjectId::random();
        let id = Uuid::from_u128(3);
        for change in [
            ScriptChange::TurnOn {
                id,
                at: 4,
                copy: copy(),
                projects: Some(vec![project]),
            },
            ScriptChange::TurnOff,
            ScriptChange::AddProject { project, id, at: 4 },
            ScriptChange::RemoveProject { project },
            ScriptChange::SetValues {
                project: None,
                values: [("loud".to_owned(), json!(true))].into(),
            },
            ScriptChange::UseVersion {
                id,
                at: 4,
                copy: copy(),
            },
        ] {
            let edit = Edit::ChangeScript {
                name: "ticket".to_owned(),
                change,
            };
            assert_eq!(edit.key(), StampKey::Setting(script.clone()));
            assert_eq!(edit.value(), EditValue::AdjustsHeld);
            assert_round_trip(&edit);
        }
        let remove = Edit::RemoveScript {
            name: "ticket".to_owned(),
        };
        assert_eq!(remove.key(), StampKey::Setting(script.clone()));
        assert_eq!(remove.value(), EditValue::Removes);
        for (stopped, value) in [
            (true, EditValue::Sets(SettingValue::ScriptsStopped)),
            (false, EditValue::Removes),
        ] {
            let edit = Edit::SetScriptsStopped { stopped };
            assert_eq!(edit.key(), StampKey::Setting(SettingKey::ScriptsStopped));
            assert_eq!(edit.value(), value);
            assert_round_trip(&edit);
        }
        for key in [script, SettingKey::ScriptsStopped] {
            assert_eq!(key.to_string().parse(), Ok(key.clone()));
            assert_eq!(key.since(), SCRIPTS_SINCE);
            assert!(key.is_script());
        }
    }

    #[test]
    fn a_copy_written_before_the_change_still_parses_with_no_script() {
        let json = serde_json::to_value(settings()).unwrap();
        for field in ["scripts", "scripts_stopped", "script_seen"] {
            assert!(json.get(field).is_none(), "{field}");
        }
        let back: SharedSettings = serde_json::from_value(json).unwrap();
        assert!(back.scripts.is_empty() && !back.scripts_stopped);
    }

    #[test]
    fn a_machine_below_scripts_since_is_sent_no_script() {
        let mut held = settings();
        hold(&mut held);
        let sent = held.for_protocol(SCRIPTS_SINCE - 1);
        assert!(sent.scripts.is_empty() && !sent.scripts_stopped);
        assert!(!sent.stamps.keys().any(|key| key.setting().is_script()));
        assert_eq!(held.for_protocol(SCRIPTS_SINCE).scripts, held.scripts);
    }
}

pub(crate) mod dismissed {
    use super::*;
    use crate::messages::DISMISSED_SINCE;

    const IDLE: &str = "factory_idle:one";

    pub(super) fn hold_dismissed(settings: &mut SharedSettings) {
        let by = settings.machines[0].id;
        let key = SettingKey::Dismissed(IDLE.into());
        settings.dismissed.insert(IDLE.into());
        for stamped in [
            StampKey::Setting(key.clone()),
            StampKey::Overwritten(key.clone()),
        ] {
            settings.stamps.insert(stamped, Stamp { seq: 92, by });
        }
        settings.overwritten.insert(
            key,
            Overwritten {
                kept: Some(SettingValue::Dismissed),
                lost: None,
                lost_stamp: Stamp { seq: 1, by },
            },
        );
        *settings.dismissed_seen = [(by, 92)].into();
    }

    #[test]
    fn a_dismissed_key_is_the_card_s_own_key_after_its_name_and_reads_back() {
        for card in [
            IDLE,
            "run_stuck:run:unreadable",
            "setting_overwritten:a:b@4.c",
        ] {
            let key = SettingKey::Dismissed(card.into());
            assert_eq!(key.to_string(), format!("dismissed:{card}"));
            assert_round_trip(&key);
            assert_eq!(key.to_string().parse(), Ok(key.clone()));
            for stamped in [
                StampKey::Setting(key.clone()),
                StampKey::Overwritten(key.clone()),
            ] {
                assert_eq!(stamped.to_string().parse(), Ok(stamped));
            }
            assert_eq!(key.since(), DISMISSED_SINCE);
        }
        for bad in ["dismissed", "dismissed:"] {
            assert!(bad.parse::<SettingKey>().is_err(), "{bad}");
        }
    }

    #[test]
    fn dismissing_sets_the_card_s_key_and_restoring_removes_it() {
        let edit = |dismissed| Edit::SetDismissed {
            card: IDLE.into(),
            dismissed,
        };
        let key = StampKey::Setting(SettingKey::Dismissed(IDLE.into()));
        assert_eq!((edit(true).key(), edit(false).key()), (key.clone(), key));
        assert_eq!(edit(true).value(), EditValue::Sets(SettingValue::Dismissed));
        assert_eq!(edit(false).value(), EditValue::Removes);
        assert_round_trip(&edit(true));
        assert_round_trip(&edit(false));
        assert_eq!(
            serde_json::to_value(edit(true)).unwrap(),
            serde_json::json!({"kind": "set_dismissed", "card": IDLE, "dismissed": true})
        );
    }

    #[test]
    fn settings_carry_the_dismissed_cards_to_a_current_peer_and_nothing_of_them_to_an_older_one() {
        let bare = settings_with_factory();
        let mut settings = bare.clone();
        hold_dismissed(&mut settings);
        assert_round_trip(&settings);
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(json["dismissed"], serde_json::json!([IDLE]));
        assert_eq!(settings.for_protocol(DISMISSED_SINCE), settings);
        assert_eq!(
            settings.for_protocol(DISMISSED_SINCE - 1),
            bare.for_protocol(DISMISSED_SINCE - 1)
        );
    }

    #[test]
    fn settings_with_nothing_dismissed_are_written_as_they_were_and_an_old_copy_parses() {
        let settings = settings_with_factory();
        let json = serde_json::to_value(&settings).unwrap();
        for field in ["dismissed", "dismissed_seen"] {
            assert!(json.get(field).is_none(), "{field}: {json}");
        }
        assert_eq!(
            serde_json::from_value::<SharedSettings>(json).unwrap(),
            settings
        );
    }
}

mod council_members;

pub(crate) mod council {
    use super::*;
    use crate::messages::{COUNCIL_SETTINGS_SINCE, MACHINE_PAUSE_SINCE, PROTOCOL};

    fn factory(model: &str, effort: &str) -> FactorySettings {
        FactorySettings {
            model: model.into(),
            effort: effort.into(),
            ..FactorySettings::default()
        }
    }

    pub(crate) fn council_set() -> CouncilSettings {
        CouncilSettings::default()
            .with(
                CouncilLens::Correctness,
                CouncilSeat {
                    model: Some("opus".into()),
                    ..CouncilSeat::default()
                },
            )
            .with(
                CouncilLens::ShippingRisk,
                CouncilSeat {
                    effort: Some("high".into()),
                    ..CouncilSeat::default()
                },
            )
    }

    pub(crate) fn settings_with_council() -> SharedSettings {
        let mut settings = super::machine_pause::settings_with_pause();
        let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
        settings.council = council_set();
        settings.stamps.insert(
            StampKey::Setting(SettingKey::Council),
            Stamp { seq: 72, by: mac },
        );
        settings.stamps.insert(
            StampKey::Overwritten(SettingKey::Council),
            Stamp { seq: 73, by: mac },
        );
        settings.overwritten.insert(
            SettingKey::Council,
            Overwritten {
                kept: Some(SettingValue::Council(council_set())),
                lost: Some(SettingValue::Council(CouncilSettings::default())),
                lost_stamp: Stamp { seq: 71, by: vps },
            },
        );
        *settings.council_seen = [(mac, 73), (vps, 71)].into();
        settings.seq = 73;
        settings
    }

    #[test]
    fn a_fleet_that_never_saved_the_council_reads_three_unset_seats() {
        let read: SharedSettings = serde_json::from_value(serde_json::json!({
            "seq": 1,
            "machines": [],
            "priority": [],
            "projects": [],
            "limits": {},
        }))
        .unwrap();
        assert_eq!(read.council, CouncilSettings::default());
        assert!(read.council.is_default());
        assert!(read.council_seen.is_empty());
        assert_eq!(
            read.council.seats(),
            CouncilLens::ALL.map(|lens| LensSeat {
                lens,
                seat: CouncilSeat::default()
            })
        );
    }

    #[test]
    fn settings_without_the_council_are_written_with_no_council_or_council_seen_key() {
        let settings = super::machine_pause::settings_with_pause();
        let json = serde_json::to_value(&settings).unwrap();
        for field in ["council", "council_seen"] {
            assert!(json.get(field).is_none(), "{field}: {json}");
        }
        let read: SharedSettings = serde_json::from_value(json).unwrap();
        assert_eq!(read, settings);
    }

    #[test]
    fn shared_settings_hold_the_council_and_read_it_back() {
        let settings = settings_with_council();
        let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(
            json["council"],
            serde_json::json!({
                "correctness": { "model": "opus" },
                "shipping_risk": { "effort": "high" },
            }),
            "{json}"
        );
        assert_eq!(json["stamps"]["council"]["seq"], 72);
        assert_eq!(json["council_seen"][mac.to_string()], 73, "{json}");
        assert_eq!(json["council_seen"][vps.to_string()], 71, "{json}");
        let read: SharedSettings = serde_json::from_value(json).unwrap();
        assert_eq!(read, settings);
    }

    #[test]
    fn a_value_with_one_seat_s_model_only_reads_back_as_sent() {
        let sent = serde_json::json!({ "intent": { "model": "sonnet" } });
        let read: CouncilSettings = serde_json::from_value(sent.clone()).unwrap();
        assert_eq!(
            read.seats()[2].seat,
            CouncilSeat {
                model: Some("sonnet".into()),
                ..CouncilSeat::default()
            }
        );
        assert_eq!(read.seats()[0].seat, CouncilSeat::default());
        assert_eq!(read.seats()[1].seat, CouncilSeat::default());
        assert!(!read.is_default());
        assert_eq!(serde_json::to_value(&read).unwrap(), sent);
    }

    #[test]
    fn a_seat_with_only_codex_is_written_and_one_without_it_writes_no_codex() {
        let codex = AgentModel {
            model: "gpt-5.5-codex".into(),
            effort: "high".into(),
        };
        let settings = council_set().with(
            CouncilLens::Intent,
            CouncilSeat {
                codex: Some(codex),
                ..CouncilSeat::default()
            },
        );
        assert_round_trip(&settings);
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(
            json["intent"],
            serde_json::json!({ "codex": { "model": "gpt-5.5-codex", "effort": "high" } })
        );
        assert!(json["correctness"].get("codex").is_none(), "{json}");
    }

    #[test]
    fn an_unknown_key_in_the_value_or_in_a_seat_is_ignored() {
        let read: CouncilSettings = serde_json::from_value(serde_json::json!({
            "correctness": { "model": "opus", "temperature": 3 },
            "fourth": { "model": "x" },
        }))
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(read.seats()[0].seat.model.as_deref(), Some("opus"));
        assert_eq!(read.seats()[0].seat.effort, None);
        assert_eq!(read.seats()[1].seat, CouncilSeat::default());
        assert_eq!(
            serde_json::to_value(&read).unwrap(),
            serde_json::json!({ "correctness": { "model": "opus" } })
        );
    }

    #[test]
    fn the_lenses_are_listed_in_order_and_named_the_same_in_serde() {
        assert_eq!(
            CouncilLens::ALL,
            [
                CouncilLens::Correctness,
                CouncilLens::ShippingRisk,
                CouncilLens::Intent
            ]
        );
        assert_eq!(
            CouncilLens::ALL.map(CouncilLens::as_str),
            ["correctness", "shipping_risk", "intent"]
        );
        for lens in CouncilLens::ALL {
            assert_eq!(
                serde_json::to_value(lens).unwrap(),
                serde_json::json!(lens.as_str())
            );
            assert_round_trip(&lens);
        }
    }

    #[test]
    fn the_council_key_is_written_as_text_and_belongs_to_the_council_family() {
        let key = SettingKey::Council;
        assert_eq!(key.to_string(), "council");
        assert_eq!("council".parse::<SettingKey>().unwrap(), key);
        assert_round_trip(&key);
        assert_eq!(key.family(), Some(Family::Council));
        assert!(key.is_council() && !key.is_plain() && !key.is_director());
        assert_eq!(key.since(), COUNCIL_SETTINGS_SINCE);
        assert_eq!(Family::Council.since(), COUNCIL_SETTINGS_SINCE);
        assert_eq!(Family::Council.name(), "council");
        assert_eq!(Family::ALL[9], Family::Council);
        assert_eq!(
            "overwritten:council".parse::<StampKey>().unwrap(),
            StampKey::Overwritten(key)
        );
        for bad in ["council:", "council:x", "councils", "Council"] {
            assert!(bad.parse::<SettingKey>().is_err(), "{bad}");
        }
        assert!(!SettingKey::Factory.is_council());
    }

    #[test]
    fn the_council_edit_sets_the_whole_value() {
        let edit = Edit::SetCouncil {
            settings: council_set(),
            keeps: KeptCouncil::default(),
        };
        assert_eq!(edit.key(), StampKey::Setting(SettingKey::Council));
        assert_eq!(
            edit.value(),
            EditValue::Sets(SettingValue::Council(council_set()))
        );
        assert_round_trip(&edit);
        assert_eq!(
            serde_json::to_value(&edit).unwrap(),
            serde_json::json!({
                "kind": "set_council",
                "settings": {
                    "correctness": { "model": "opus" },
                    "shipping_risk": { "effort": "high" },
                },
            })
        );
        let value = SettingValue::Council(council_set());
        assert_eq!(serde_json::to_value(&value).unwrap()["setting"], "council");
        assert_round_trip(&value);
    }

    #[test]
    fn a_copy_below_the_constant_holds_nothing_of_the_council_and_leaves_the_rest_whole() {
        let settings = settings_with_council();
        let mut bare = settings.clone();
        bare.council = CouncilSettings::default();
        bare.council_seen.clear();
        bare.stamps.retain(|key, _| !key.setting().is_council());
        bare.overwritten.retain(|key, _| !key.is_council());
        assert_eq!(settings.for_protocol(COUNCIL_SETTINGS_SINCE - 1), bare);
        let json = serde_json::to_value(settings.for_protocol(MACHINE_PAUSE_SINCE)).unwrap();
        for field in ["council", "council_seen"] {
            assert!(json.get(field).is_none(), "{field}: {json}");
        }
        assert!(json["stamps"].get("council").is_none(), "{json}");
        assert!(json["overwritten"].get("council").is_none(), "{json}");
        assert_eq!(settings.for_protocol(COUNCIL_SETTINGS_SINCE), settings);
        assert_eq!(settings.for_protocol(PROTOCOL), settings);
    }

    #[test]
    fn a_seat_reads_its_own_model_and_effort_and_each_falls_back_on_its_own() {
        let base = factory("sonnet", "medium");
        let of = |council: &CouncilSettings| {
            council
                .seats()
                .iter()
                .map(|entry| entry.seat.model_and_effort(&base))
                .collect::<Vec<_>>()
        };
        let pair = |model: &str, effort: &str| (model.to_owned(), effort.to_owned());
        assert_eq!(
            of(&CouncilSettings::default()),
            vec![pair("sonnet", "medium"); 3]
        );
        assert_eq!(
            of(&council_set()),
            [
                pair("opus", "medium"),
                pair("sonnet", "high"),
                pair("sonnet", "medium"),
            ]
        );
        let both = CouncilSettings::default().with(
            CouncilLens::Intent,
            CouncilSeat {
                model: Some("haiku".into()),
                effort: Some("low".into()),
                ..CouncilSeat::default()
            },
        );
        assert_eq!(of(&both)[2], pair("haiku", "low"));
    }
}

mod council_list {
    use super::council::settings_with_council;
    use super::*;

    fn on(lens: CouncilLens, model: &str) -> LensSeat {
        LensSeat {
            lens,
            seat: CouncilSeat {
                model: Some(model.into()),
                ..CouncilSeat::default()
            },
        }
    }

    #[test]
    fn a_list_of_five_with_two_lenses_shared_is_written_as_seats_and_reads_back_in_order() {
        let sent = serde_json::json!({ "seats": [
                { "lens": "correctness", "model": "opus" },
                { "lens": "intent" },
                { "lens": "correctness", "codex": { "model": "gpt-5.5-codex", "effort": "high" } },
                { "lens": "shipping_risk", "effort": "low" },
                { "lens": "correctness", "agent": { "provider": "grok", "model": "grok-4.5" } },
            ] });
        let read: CouncilSettings = serde_json::from_value(sent.clone()).unwrap();
        assert_eq!(
            read.seats()
                .iter()
                .map(|seat| seat.lens)
                .collect::<Vec<_>>(),
            [
                CouncilLens::Correctness,
                CouncilLens::Intent,
                CouncilLens::Correctness,
                CouncilLens::ShippingRisk,
                CouncilLens::Correctness,
            ]
        );
        assert!(!read.is_default() && !read.one_per_lens());
        assert_eq!(serde_json::to_value(&read).unwrap(), sent);
    }

    #[test]
    fn a_council_stored_before_the_list_keeps_every_seat_through_the_next_save() {
        let stored = r#"{"correctness":{"model":"opus","effort":"high"},"shipping_risk":{"model":"sonnet","codex":{"model":"gpt-5.5-codex","effort":"xhigh"}},"intent":{"agent":{"provider":"grok","model":"grok-4.5","effort":"low"}}}"#;
        let read: CouncilSettings = serde_json::from_str(stored).unwrap();
        assert_eq!(
            read.seats(),
            [
                LensSeat {
                    lens: CouncilLens::Correctness,
                    seat: CouncilSeat {
                        model: Some("opus".into()),
                        effort: Some("high".into()),
                        ..CouncilSeat::default()
                    },
                },
                LensSeat {
                    lens: CouncilLens::ShippingRisk,
                    seat: CouncilSeat {
                        model: Some("sonnet".into()),
                        codex: Some(AgentModel {
                            model: "gpt-5.5-codex".into(),
                            effort: "xhigh".into(),
                        }),
                        ..CouncilSeat::default()
                    },
                },
                LensSeat {
                    lens: CouncilLens::Intent,
                    seat: CouncilSeat {
                        agent: Some(SeatAgent {
                            provider: Provider::Grok,
                            model: "grok-4.5".into(),
                            effort: Some("low".into()),
                        }),
                        ..CouncilSeat::default()
                    },
                },
            ]
        );
        assert_eq!(serde_json::to_string(&read).unwrap(), stored);
        let mut more = read.seats().to_vec();
        more.push(on(CouncilLens::Intent, "haiku"));
        let more = CouncilSettings::of(more);
        let json = serde_json::to_value(&more).unwrap();
        assert_eq!(json["seats"].as_array().unwrap().len(), 4, "{json}");
        let again: CouncilSettings = serde_json::from_value(json).unwrap();
        assert_eq!(again.seats()[..3], *read.seats());
    }

    #[test]
    fn one_seat_per_lens_in_any_order_is_written_in_the_shape_an_older_build_reads() {
        let council = CouncilSettings::of(vec![
            on(CouncilLens::Intent, "haiku"),
            on(CouncilLens::Correctness, "opus"),
            on(CouncilLens::ShippingRisk, "sonnet"),
        ]);
        assert!(council.one_per_lens());
        let json = serde_json::to_value(&council).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "correctness": { "model": "opus" },
                "shipping_risk": { "model": "sonnet" },
                "intent": { "model": "haiku" },
            })
        );
        assert_eq!(
            serde_json::from_value::<CouncilSettings>(json).unwrap(),
            council
        );
    }

    #[test]
    fn a_list_that_leaves_a_lens_out_or_repeats_one_is_not_one_per_lens() {
        for lenses in [
            vec![CouncilLens::Correctness],
            vec![CouncilLens::Correctness, CouncilLens::Intent],
            vec![
                CouncilLens::Correctness,
                CouncilLens::Correctness,
                CouncilLens::Intent,
            ],
        ] {
            let council =
                CouncilSettings::of(lenses.iter().map(|lens| on(*lens, "opus")).collect());
            assert!(!council.one_per_lens(), "{lenses:?}");
            assert_eq!(council.seats().len(), lenses.len());
            assert_round_trip(&council);
        }
    }

    #[test]
    fn a_lens_from_a_later_build_reads_as_unknown_and_keeps_the_rest_of_the_copy() {
        let held = settings_with_council();
        let mut sent = serde_json::to_value(&held).unwrap();
        sent["council"] = serde_json::json!({ "seats": [
                { "lens": "correctness", "model": "opus" },
                { "lens": "performance", "model": "sonnet" },
                { "lens": "intent" },
            ] });
        let read: SharedSettings = serde_json::from_value(sent).unwrap();
        assert_eq!(read.machines, held.machines);
        assert_eq!(
            read.council.seats(),
            [
                on(CouncilLens::Correctness, "opus"),
                on(CouncilLens::Unknown, "sonnet"),
                LensSeat {
                    lens: CouncilLens::Intent,
                    seat: CouncilSeat::default(),
                },
            ]
        );
        assert!(!read.council.one_per_lens());
        assert_eq!(read.council.labels(), ["correctness", "unknown", "intent"]);
        assert_round_trip(&read.council);
    }

    #[test]
    fn a_list_has_no_largest_size_and_an_empty_one_reads_as_no_list() {
        let many = CouncilSettings::of(vec![on(CouncilLens::Intent, "opus"); 500]);
        assert_eq!(many.seats().len(), 500);
        assert_round_trip(&many);
        let empty: CouncilSettings =
            serde_json::from_value(serde_json::json!({ "seats": [] })).unwrap();
        assert_eq!(empty, CouncilSettings::default());
    }

    #[test]
    fn a_seat_is_named_by_its_lens_and_numbered_only_when_the_lens_has_more() {
        use CouncilLens::{Correctness, Intent, ShippingRisk};
        assert_eq!(
            CouncilLens::labels(&CouncilLens::ALL),
            ["correctness", "shipping_risk", "intent"]
        );
        assert_eq!(
            CouncilLens::labels(&[Correctness, Intent, Correctness, ShippingRisk, Intent]),
            [
                "correctness 1",
                "intent 1",
                "correctness 2",
                "shipping_risk",
                "intent 2",
            ]
        );
    }
}

mod seat_agent {
    use super::*;

    fn seat(provider: Provider, model: &str, effort: Option<&str>) -> CouncilSeat {
        CouncilSeat {
            agent: Some(SeatAgent {
                provider,
                model: model.into(),
                effort: effort.map(Into::into),
            }),
            ..CouncilSeat::default()
        }
    }

    fn codex(model: &str, effort: &str) -> CouncilSeat {
        CouncilSeat {
            codex: Some(AgentModel {
                model: model.into(),
                effort: effort.into(),
            }),
            ..CouncilSeat::default()
        }
    }

    #[test]
    fn a_seat_with_an_agent_is_written_and_reads_back_as_sent() {
        for (held, sent) in [
            (
                seat(Provider::Grok, "grok-4.5", Some("high")),
                serde_json::json!({ "agent": {
                        "provider": "grok", "model": "grok-4.5", "effort": "high",
                    } }),
            ),
            (
                seat(Provider::Antigravity, "gemini-3.6-flash-high", None),
                serde_json::json!({ "agent": {
                        "provider": "antigravity", "model": "gemini-3.6-flash-high",
                    } }),
            ),
        ] {
            let council = CouncilSettings::default().with(CouncilLens::Intent, held);
            assert!(!council.is_default());
            let json = serde_json::to_value(&council).unwrap();
            assert_eq!(json, serde_json::json!({ "intent": sent }));
            assert_eq!(
                serde_json::from_value::<CouncilSettings>(json).unwrap(),
                council
            );
        }
    }

    #[test]
    fn a_seat_saved_before_agents_reads_with_no_agent_and_is_written_as_it_was() {
        let sent = serde_json::json!({
            "model": "opus",
            "codex": { "model": "gpt-5.5-codex", "effort": "high" },
        });
        let read: CouncilSeat = serde_json::from_value(sent.clone()).unwrap();
        assert_eq!(read.agent, None);
        assert_eq!(
            read.resolved_agent(),
            Some((Provider::Codex, "gpt-5.5-codex", Some("high")))
        );
        assert_eq!(serde_json::to_value(&read).unwrap(), sent);
    }

    #[test]
    fn an_agent_this_build_does_not_know_reads_as_unknown() {
        let read: CouncilSeat = serde_json::from_value(serde_json::json!({
            "agent": { "provider": "later", "model": "later-1" },
        }))
        .unwrap();
        assert_eq!(
            read.resolved_agent(),
            Some((Provider::Unknown, "later-1", None))
        );
    }

    #[test]
    fn a_seat_resolves_its_agent_first_then_its_codex_then_neither() {
        assert_eq!(CouncilSeat::default().resolved_agent(), None);
        let claude = CouncilSeat {
            model: Some("opus".into()),
            effort: Some("high".into()),
            ..CouncilSeat::default()
        };
        assert_eq!(claude.resolved_agent(), None);
        assert_eq!(
            codex("gpt-5.5-codex", "low").resolved_agent(),
            Some((Provider::Codex, "gpt-5.5-codex", Some("low")))
        );
        let both = CouncilSeat {
            codex: codex("gpt-5.5-codex", "low").codex,
            ..seat(Provider::Grok, "grok-4.5", Some("high"))
        };
        assert_eq!(
            both.resolved_agent(),
            Some((Provider::Grok, "grok-4.5", Some("high")))
        );
        assert_eq!(
            seat(Provider::Antigravity, "gemini-3.6-flash-high", None).resolved_agent(),
            Some((Provider::Antigravity, "gemini-3.6-flash-high", None))
        );
    }
}

pub(crate) mod away {
    use super::*;
    use crate::messages::{AWAY_SINCE, PROTOCOL};

    pub(crate) fn away_set() -> AwaySettings {
        AwaySettings {
            digest_at: "07:30".into(),
            zone: "Australia/Brisbane".into(),
            notify: [AwayKind::RunStuck, AwayKind::SessionWaiting].into(),
        }
    }

    pub(crate) fn settings_with_away() -> SharedSettings {
        let mut settings = super::council::settings_with_council();
        let (mac, vps) = (settings.machines[0].id, settings.machines[1].id);
        settings.away = Some(away_set());
        settings.stamps.insert(
            StampKey::Setting(SettingKey::Away),
            Stamp { seq: 74, by: mac },
        );
        settings.stamps.insert(
            StampKey::Overwritten(SettingKey::Away),
            Stamp { seq: 75, by: mac },
        );
        settings.overwritten.insert(
            SettingKey::Away,
            Overwritten {
                kept: Some(SettingValue::Away(away_set())),
                lost: None,
                lost_stamp: Stamp { seq: 73, by: vps },
            },
        );
        *settings.away_seen = [(mac, 75), (vps, 73)].into();
        settings.seq = 75;
        settings
    }

    fn change(limit_minutes: Option<u32>, on_limit: Option<OnLimit>) -> Edit {
        Edit::ChangeSchedule {
            id: ScheduleId::random(),
            model: "sonnet".into(),
            prompt: "Triage the old issues.".into(),
            when: When::Day {
                hour: Hour::new(15).unwrap(),
                minute: Minute::new(0).unwrap(),
            },
            effort: None,
            limit_minutes,
            on_limit,
        }
    }

    #[test]
    fn a_schedule_without_the_limit_fields_reads_120_minutes_and_stop_and_writes_neither_key() {
        let held = schedule(ProjectId::random());
        assert_eq!((held.limit_minutes, held.on_limit), (None, None));
        let written = serde_json::to_value(&held).unwrap();
        for field in ["limit_minutes", "on_limit", "limit_stamp"] {
            assert!(written.get(field).is_none(), "{field}: {written}");
        }
        let read: Schedule = serde_json::from_value(written).unwrap();
        assert_eq!(read, held);
        assert_eq!(read.limit_minutes(), 120);
        assert_eq!(read.on_limit(), OnLimit::Stop);
    }

    #[test]
    fn a_schedule_with_a_limit_writes_both_fields_and_their_stamp_and_reads_them_back() {
        let held = Schedule {
            limit_minutes: Some(45),
            on_limit: Some(OnLimit::Notify),
            limit_stamp: Stamp {
                seq: 10,
                by: MachineId::random(),
            },
            ..schedule(ProjectId::random())
        };
        let written = serde_json::to_value(&held).unwrap();
        assert_eq!(written["limit_stamp"]["seq"], 10, "{written}");
        assert_eq!(written["limit_minutes"], 45, "{written}");
        assert_eq!(written["on_limit"], "notify", "{written}");
        assert_eq!(serde_json::to_value(OnLimit::Stop).unwrap(), "stop");
        assert_round_trip(&held);
        assert_eq!(held.limit_minutes(), 45);
        assert_eq!(held.on_limit(), OnLimit::Notify);
    }

    #[test]
    fn an_unknown_on_limit_reads_stop() {
        for (text, reads) in [
            ("stop", OnLimit::Stop),
            ("notify", OnLimit::Notify),
            ("suspend", OnLimit::Stop),
            ("Notify", OnLimit::Stop),
            ("", OnLimit::Stop),
        ] {
            let mut written = serde_json::to_value(schedule(ProjectId::random())).unwrap();
            written["on_limit"] = text.into();
            let read: Schedule = serde_json::from_value(written).unwrap();
            assert_eq!(read.on_limit, Some(reads), "{text}");
        }
    }

    #[test]
    fn a_schedule_change_carries_its_limit_and_one_without_writes_neither_key() {
        let carries = change(Some(1440), Some(OnLimit::Stop));
        let written = serde_json::to_value(&carries).unwrap();
        assert_eq!(written["limit_minutes"], 1440, "{written}");
        assert_eq!(written["on_limit"], "stop", "{written}");
        assert_round_trip(&carries);
        let plain = change(None, None);
        let written = serde_json::to_value(&plain).unwrap();
        for field in ["limit_minutes", "on_limit"] {
            assert!(written.get(field).is_none(), "{field}: {written}");
        }
        assert_eq!(serde_json::from_value::<Edit>(written).unwrap(), plain);
    }

    #[test]
    fn the_kinds_are_listed_in_order_and_named_in_snake_case() {
        assert_eq!(
            serde_json::to_value(AwayKind::ALL).unwrap(),
            serde_json::json!([
                "session_waiting",
                "session_stuck",
                "session_failed",
                "run_stuck",
                "run_needs_info",
                "scheduled_over_limit",
            ])
        );
        for kind in AwayKind::ALL {
            assert_round_trip(&kind);
        }
    }

    #[test]
    fn a_fleet_that_never_saved_away_reads_none_and_writes_no_away_or_away_seen_key() {
        let settings = super::council::settings_with_council();
        assert_eq!(settings.away, None);
        let json = serde_json::to_value(&settings).unwrap();
        for field in ["away", "away_seen"] {
            assert!(json.get(field).is_none(), "{field}: {json}");
        }
        let read: SharedSettings = serde_json::from_value(json).unwrap();
        assert_eq!(read, settings);
        assert_eq!(read.away, None);
        assert!(read.away_seen.is_empty());
    }

    #[test]
    fn shared_settings_hold_the_away_value_and_read_it_back() {
        let settings = settings_with_away();
        let mac = settings.machines[0].id;
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(
            json["away"],
            serde_json::json!({
                "digest_at": "07:30",
                "zone": "Australia/Brisbane",
                "notify": ["session_waiting", "run_stuck"],
            }),
            "{json}"
        );
        assert_eq!(json["stamps"]["away"]["seq"], 74);
        assert_eq!(json["away_seen"][mac.to_string()], 75, "{json}");
        let read: SharedSettings = serde_json::from_value(json).unwrap();
        assert_eq!(read, settings);
    }

    #[test]
    fn an_unknown_kind_in_a_stored_notify_is_skipped_and_not_written_back() {
        let mut json = serde_json::to_value(settings_with_away()).unwrap();
        json["away"]["notify"] =
            serde_json::json!(["pull_request_open", "session_failed", { "later": 1 }]);
        let read: SharedSettings = serde_json::from_value(json).unwrap();
        let away = read.away.unwrap();
        assert_eq!(away.notify, [AwayKind::SessionFailed].into());
        assert_eq!(
            (away.digest_at.as_str(), away.zone.as_str()),
            ("07:30", "Australia/Brisbane")
        );
        assert_eq!(
            serde_json::to_value(&away).unwrap()["notify"],
            serde_json::json!(["session_failed"])
        );
    }

    #[test]
    fn the_away_key_is_written_as_text_and_belongs_to_the_away_family() {
        let key = SettingKey::Away;
        assert_eq!(key.to_string(), "away");
        assert_eq!("away".parse::<SettingKey>().unwrap(), key);
        assert_round_trip(&key);
        assert_eq!(key.family(), Some(Family::Away));
        assert_eq!(key.since(), AWAY_SINCE);
        assert_eq!(Family::Away.since(), AWAY_SINCE);
        assert_eq!(Family::Away.name(), "away");
        assert_eq!(Family::ALL[10], Family::Away);
        assert_eq!(
            "overwritten:away".parse::<StampKey>().unwrap(),
            StampKey::Overwritten(key)
        );
        for bad in ["away:", "away:x", "aways", "Away"] {
            assert!(bad.parse::<SettingKey>().is_err(), "{bad}");
        }
    }

    #[test]
    fn the_away_edit_sets_the_whole_value() {
        let edit = Edit::SetAway {
            settings: away_set(),
        };
        assert_eq!(edit.key(), StampKey::Setting(SettingKey::Away));
        assert_eq!(
            edit.value(),
            EditValue::Sets(SettingValue::Away(away_set()))
        );
        assert_round_trip(&edit);
        assert_eq!(
            serde_json::to_value(&edit).unwrap(),
            serde_json::json!({
                "kind": "set_away",
                "settings": {
                    "digest_at": "07:30",
                    "zone": "Australia/Brisbane",
                    "notify": ["session_waiting", "run_stuck"],
                },
            })
        );
        let value = SettingValue::Away(away_set());
        assert_eq!(serde_json::to_value(&value).unwrap()["setting"], "away");
        assert_round_trip(&value);
    }

    #[test]
    fn a_copy_below_the_constant_holds_nothing_of_away_and_leaves_the_rest_whole() {
        let settings = settings_with_away();
        let mut bare = settings.clone();
        bare.away = None;
        bare.away_seen.clear();
        bare.stamps
            .retain(|key, _| *key.setting() != SettingKey::Away);
        bare.overwritten.remove(&SettingKey::Away);
        let copy = settings.for_protocol(AWAY_SINCE - 1);
        assert_eq!(copy, bare);
        let json = serde_json::to_value(copy).unwrap();
        for field in ["away", "away_seen"] {
            assert!(json.get(field).is_none(), "{field}: {json}");
        }
        assert!(json["stamps"].get("away").is_none(), "{json}");
        assert!(json["overwritten"].get("away").is_none(), "{json}");
        assert_eq!(settings.for_protocol(PROTOCOL), settings);
    }
}

mod pool_setting {
    use super::*;
    use crate::factory::PoolMode;
    use crate::messages::POOL_SINCE;

    fn deferring() -> SharedSettings {
        let mut settings = settings_with_factory();
        let held = settings.factory.as_mut().unwrap();
        held.pool = PoolMode::DeferBulk;
        settings.pool_stamp = Stamp {
            seq: 43,
            by: settings.machines[0].id,
        };
        for entry in settings.overwritten.values_mut() {
            for value in [&mut entry.kept, &mut entry.lost].into_iter().flatten() {
                if let SettingValue::Factory(factory) = value {
                    factory.pool = PoolMode::DeferBulk;
                }
            }
        }
        settings
    }

    #[test]
    fn a_copy_for_a_peer_below_pool_since_carries_ignore_and_one_from_pool_since_carries_defer_bulk()
     {
        let settings = deferring();
        assert_eq!(
            settings.for_protocol(POOL_SINCE).factory.unwrap().pool,
            PoolMode::DeferBulk
        );
        assert_eq!(settings.for_protocol(POOL_SINCE), settings);
        assert_eq!(
            settings.for_protocol(POOL_SINCE).pool_stamp,
            settings.pool_stamp
        );
        let copy = settings.for_protocol(POOL_SINCE - 1);
        assert_eq!(copy.factory.as_ref().unwrap().pool, PoolMode::Ignore);
        assert_eq!(copy.pool_stamp, Stamp::NONE);
        let entry = &copy.overwritten[&SettingKey::Factory];
        for value in [&entry.kept, &entry.lost].into_iter().flatten() {
            match value {
                SettingValue::Factory(factory) => assert_eq!(factory.pool, PoolMode::Ignore),
                other => panic!("{other:?}"),
            }
        }
        let json = serde_json::to_string(&copy).unwrap();
        assert!(!json.contains("defer_bulk"), "{json}");
    }

    #[test]
    fn a_copy_without_a_pool_stamp_parses_with_none_and_one_with_none_writes_none() {
        let settings = deferring();
        let mut json = serde_json::to_value(&settings).unwrap();
        assert!(json.get("pool_stamp").is_some());
        json.as_object_mut().unwrap().remove("pool_stamp");
        let parsed: SharedSettings = serde_json::from_value(json).unwrap();
        assert_eq!(parsed.pool_stamp, Stamp::NONE);
        let written = serde_json::to_value(&parsed).unwrap();
        assert!(written.get("pool_stamp").is_none(), "{written}");
    }
}

mod project_defaults_stamps {
    use super::*;

    #[test]
    fn the_stamps_of_the_defaults_and_of_a_projects_own_settings_cross_the_wire() {
        let mut settings = settings();
        let (project, by) = (settings.projects[0].id, settings.machines[0].id);
        settings.defaults_stamp = Stamp { seq: 50, by };
        settings.defaults_origin = Stamp { seq: 49, by };
        settings.own_stamps.insert(project, Stamp { seq: 48, by });
        settings
            .tracker_stamps
            .insert(project, Stamp { seq: 47, by });
        let json = serde_json::to_value(&settings).unwrap();
        let at = |seq: u64| serde_json::to_value(Stamp { seq, by }).unwrap();
        assert_eq!(json["defaults_stamp"], at(50));
        assert_eq!(json["defaults_origin"], at(49));
        assert_eq!(
            json["own_stamps"],
            serde_json::json!({ project.to_string(): at(48) })
        );
        assert_eq!(
            json["tracker_stamps"],
            serde_json::json!({ project.to_string(): at(47) })
        );
        assert_eq!(
            serde_json::from_value::<SharedSettings>(json).unwrap(),
            settings
        );
    }

    #[test]
    fn settings_without_them_read_as_none_and_write_no_key() {
        let settings = settings();
        let json = serde_json::to_value(&settings).unwrap();
        for key in [
            "defaults_stamp",
            "defaults_origin",
            "own_stamps",
            "tracker_stamps",
        ] {
            assert!(json.get(key).is_none(), "{key}: {json}");
        }
        assert_eq!(
            serde_json::from_value::<SharedSettings>(json).unwrap(),
            settings
        );
    }
}

mod set_machine_protocol {
    use super::*;
    use crate::messages::{HOST_SESSIONS_SINCE, PROTOCOL, PeerMessage, RELAY_TURNS_SINCE};

    fn joining() -> Machine {
        settings().machines[0].clone()
    }

    #[test]
    fn a_set_machine_from_an_older_build_parses_naming_no_protocol() {
        let machine = joining();
        let older = serde_json::json!({
            "kind": "set_machine",
            "machine": serde_json::to_value(&machine).unwrap(),
        });
        assert_eq!(
            serde_json::from_value::<Edit>(older.clone()).unwrap(),
            Edit::SetMachine {
                machine: machine.clone(),
                protocol: None,
            }
        );
        let written = serde_json::to_value(Edit::SetMachine {
            machine,
            protocol: None,
        })
        .unwrap();
        assert_eq!(written, older);
    }

    #[test]
    fn a_set_machine_carries_the_joining_machines_protocol() {
        let edit = Edit::SetMachine {
            machine: joining(),
            protocol: Some(HOST_SESSIONS_SINCE),
        };
        let json = serde_json::to_value(&edit).unwrap();
        assert_eq!(json["protocol"], serde_json::json!(HOST_SESSIONS_SINCE));
        assert_eq!(serde_json::from_value::<Edit>(json).unwrap(), edit);
    }

    #[test]
    fn a_set_machine_from_a_later_build_parses_past_a_field_it_cannot_name() {
        let machine = joining();
        let mut later = serde_json::to_value(Edit::SetMachine {
            machine: machine.clone(),
            protocol: Some(RELAY_TURNS_SINCE + 1),
        })
        .unwrap();
        later["joined_by"] = serde_json::json!("a field from a later build");
        assert_eq!(
            serde_json::from_value::<Edit>(later.clone()).unwrap(),
            Edit::SetMachine {
                machine,
                protocol: Some(RELAY_TURNS_SINCE + 1),
            }
        );
        let message = serde_json::json!({
            "type": "edit",
            "protocol": PROTOCOL,
            "id": EditId::random(),
            "edit": later,
        });
        let read: PeerMessage = serde_json::from_value(message).unwrap();
        assert!(
            matches!(
                read,
                PeerMessage::Edit {
                    edit: Edit::SetMachine {
                        protocol: Some(_),
                        ..
                    },
                    ..
                }
            ),
            "{read:?}"
        );
    }

    #[test]
    fn the_protocol_is_no_part_of_the_setting_a_set_machine_leaves() {
        let machine = joining();
        let edit = Edit::SetMachine {
            machine: machine.clone(),
            protocol: Some(RELAY_TURNS_SINCE),
        };
        assert_eq!(
            edit.value(),
            EditValue::Sets(SettingValue::Machine(machine.clone()))
        );
        assert_eq!(
            edit.key(),
            StampKey::Setting(SettingKey::Machine(machine.id))
        );
    }
}

mod the_arbiter_login {
    use super::*;

    #[test]
    fn a_settings_copy_from_before_the_arbiter_reads_each_project_with_none() {
        let settings = settings_with_factory();
        let mut json = serde_json::to_value(&settings).unwrap();
        for factory in json["project_factory"]
            .as_object_mut()
            .unwrap()
            .values_mut()
        {
            factory.as_object_mut().unwrap().remove("arbiter");
        }
        let read: SharedSettings = serde_json::from_value(json).unwrap();
        assert!(read.project_factory.values().all(|f| f.arbiter.is_empty()));
        assert_eq!(read, settings);
    }
}

mod lesson_setting;

#[test]
fn a_save_says_which_settings_it_keeps_and_one_that_says_nothing_keeps_none() {
    let saves = |keeps| Edit::SetProjectFactory {
        project: ProjectId::random(),
        factory: project_factory(),
        fields: Vec::new(),
        keeps,
    };
    let plain = saves(KeptFactory::default());
    let written = serde_json::to_value(&plain).unwrap();
    assert!(written.get("keeps").is_none(), "{written}");
    assert_eq!(serde_json::from_value::<Edit>(written).unwrap(), plain);
    for (keeps, said) in [
        (
            KeptFactory {
                model: true,
                ..KeptFactory::default()
            },
            serde_json::json!({"model": true}),
        ),
        (
            KeptFactory {
                effort: true,
                ..KeptFactory::default()
            },
            serde_json::json!({"effort": true}),
        ),
        (
            KeptFactory {
                machines: true,
                ..KeptFactory::default()
            },
            serde_json::json!({"machines": true}),
        ),
        (
            KeptFactory {
                director: true,
                ..KeptFactory::default()
            },
            serde_json::json!({"director": true}),
        ),
        (
            KeptFactory {
                priority: true,
                ..KeptFactory::default()
            },
            serde_json::json!({"priority": true}),
        ),
        (
            KeptFactory {
                logins: true,
                ..KeptFactory::default()
            },
            serde_json::json!({"logins": true}),
        ),
        (
            KeptFactory {
                follows: Follows {
                    login: true,
                    on: false,
                    priority: true,
                },
                ..KeptFactory::default()
            },
            serde_json::json!({"follows": {"login": true, "on": false, "priority": true}}),
        ),
    ] {
        let edit = saves(keeps);
        let written = serde_json::to_value(&edit).unwrap();
        assert_eq!(written["keeps"], said);
        assert_eq!(serde_json::from_value::<Edit>(written).unwrap(), edit);
    }
}

mod seat_accounts {
    use super::*;
    use crate::factory::IdentityKey;

    fn seat(lens: CouncilLens, model: &str, account: Option<&str>) -> LensSeat {
        LensSeat {
            lens,
            seat: CouncilSeat {
                model: Some(model.into()),
                account: account.map(|name| IdentityKey::new("acme", name)),
                ..CouncilSeat::default()
            },
        }
    }

    #[test]
    fn a_seat_gets_back_its_account_only_when_nothing_else_on_it_changed() {
        use CouncilLens::{Correctness, Intent};
        let held = CouncilSettings::of(vec![
            seat(Correctness, "opus", Some("one")),
            seat(Correctness, "opus", Some("two")),
            seat(Intent, "opus", Some("three")),
            seat(Intent, "haiku", None),
        ]);
        for (sent, kept) in [
            (
                vec![
                    seat(Correctness, "opus", None),
                    seat(Correctness, "opus", None),
                    seat(Correctness, "opus", None),
                ],
                vec![
                    seat(Correctness, "opus", Some("one")),
                    seat(Correctness, "opus", Some("two")),
                    seat(Correctness, "opus", None),
                ],
            ),
            (
                vec![seat(Intent, "sonnet", None), seat(Intent, "haiku", None)],
                vec![seat(Intent, "sonnet", None), seat(Intent, "haiku", None)],
            ),
            (
                vec![seat(Intent, "opus", Some("mine"))],
                vec![seat(Intent, "opus", Some("mine"))],
            ),
        ] {
            let mut council = CouncilSettings::of(sent);
            council.keep_accounts(&held);
            assert_eq!(council, CouncilSettings::of(kept));
        }
    }
}
