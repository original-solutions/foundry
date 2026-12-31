use std::collections::BTreeSet;

use super::*;
use crate::messages::{ACCOUNTS_SINCE, PROTOCOL};

fn keys() -> [(SettingKey, &'static str); 4] {
    [
        (
            SettingKey::AccountOrder(Provider::Claude),
            "account_order:claude",
        ),
        (
            SettingKey::AccountDisabled(Provider::Claude),
            "account_disabled:claude",
        ),
        (
            SettingKey::AccountRemoved(Provider::Claude),
            "account_removed:claude",
        ),
        (SettingKey::AccountDefaults, "account_defaults"),
    ]
}

#[test]
fn an_account_setting_key_is_written_as_text_and_read_back() {
    for (key, text) in keys() {
        assert_eq!(key.to_string(), text);
        assert_eq!(text.parse::<SettingKey>().unwrap(), key);
        assert_round_trip(&key);
        assert!(key.is_account(), "{key}");
        assert_eq!(key.family(), Some(Family::Account), "{key}");
        assert!(
            !key.is_plain()
                && !key.is_lesson()
                && !key.is_skill()
                && !key.is_host()
                && !key.is_factory()
                && !key.is_schedule(),
            "{key}"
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
    }
    for bad in [
        "account_order",
        "account_order:",
        "account_order:unknown",
        "account_order:gemini",
        "account_order:Claude",
        "account_disabled:",
        "account_removed:openai",
        "account_defaults:claude",
        "account:claude",
        "accounts_order:claude",
        "account_default",
    ] {
        assert!(bad.parse::<SettingKey>().is_err(), "{bad}");
    }
    for key in [
        SettingKey::Priority,
        SettingKey::Factory,
        SettingKey::Host(HostKind::Vims),
        SettingKey::Lesson(LessonId([1; 16])),
    ] {
        assert!(!key.is_account(), "{key}");
    }
}

fn read_before_agent_providers(key: &str) -> Result<(), String> {
    let key = key.strip_prefix("overwritten:").unwrap_or(key);
    match key.split_once(':') {
        Some(("account_order" | "account_disabled" | "account_removed", "claude")) => Ok(()),
        Some(("account_order" | "account_disabled" | "account_removed", _)) => {
            Err(format!("`{key}` names no setting"))
        }
        _ => Ok(()),
    }
}

pub(super) fn hold_codex(settings: &mut SharedSettings) {
    let claude = settings.accounts.providers[&Provider::Claude].clone();
    settings.accounts.providers.insert(Provider::Codex, claude);
    let by = settings.machines[0].id;
    for key in CODEX_KEYS {
        for stamped in [
            StampKey::Setting(key.clone()),
            StampKey::Overwritten(key.clone()),
        ] {
            settings.stamps.insert(stamped, Stamp { seq: 90, by });
        }
        settings.overwritten.insert(
            key,
            Overwritten {
                kept: None,
                lost: None,
                lost_stamp: Stamp { seq: 1, by },
            },
        );
    }
    *settings.codex_seen = [(by, 90)].into();
}

fn holding_codex() -> SharedSettings {
    let mut settings = settings_with_accounts();
    hold_codex(&mut settings);
    settings
}

#[test]
fn a_copy_below_agent_providers_holds_no_key_an_older_peer_cannot_read() {
    let settings = holding_codex();
    let read = |copy: &SharedSettings| -> Result<(), String> {
        copy.stamps
            .keys()
            .map(ToString::to_string)
            .chain(copy.overwritten.keys().map(ToString::to_string))
            .try_for_each(|key| read_before_agent_providers(&key))
    };
    assert!(read(&settings).is_err());
    for protocol in ACCOUNTS_SINCE..crate::messages::AGENT_PROVIDERS_SINCE {
        let copy = settings.for_protocol(protocol);
        assert_eq!(read(&copy), Ok(()), "protocol {protocol}");
        assert!(!copy.accounts.providers.contains_key(&Provider::Codex));
        assert!(copy.codex_seen.is_empty(), "protocol {protocol}");
        assert!(!copy.account_seen.is_empty(), "protocol {protocol}");
        assert_eq!(copy.account_seen, settings.account_seen);
        assert!(copy.accounts.providers.contains_key(&Provider::Claude));
        assert!(
            copy.stamps
                .contains_key(&StampKey::Setting(SettingKey::AccountOrder(
                    Provider::Claude
                )))
        );
    }
    assert_eq!(
        settings.for_protocol(crate::messages::AGENT_PROVIDERS_SINCE),
        settings
    );
}

#[test]
fn codex_seen_is_written_by_that_name_and_only_when_it_holds_a_mark() {
    let settings = holding_codex();
    let by = settings.machines[0].id;
    let json = serde_json::to_value(&settings).unwrap();
    assert_eq!(json["codex_seen"][by.to_string()], 90, "{json}");
    assert_round_trip(&settings);
    let bare = serde_json::to_value(settings_with_accounts()).unwrap();
    assert!(bare.get("codex_seen").is_none(), "{bare}");
}

#[test]
fn an_account_key_needs_accounts_since_and_its_family_is_named_account() {
    for (key, _) in keys() {
        assert_eq!(key.since(), ACCOUNTS_SINCE, "{key}");
    }
    assert_eq!(Family::Account.since(), ACCOUNTS_SINCE);
    assert_eq!(Family::Account.name(), "account");
    const { assert!(ACCOUNTS_SINCE <= PROTOCOL) };
}

#[test]
fn each_account_edit_names_its_setting_and_the_value_it_leaves() {
    let claude = Provider::Claude;
    let order = vec![identity(2), identity(1)];
    let set: BTreeSet<IdentityKey> = [identity(1)].into();
    let defaults = SessionDefaults {
        provider: claude.as_str().into(),
        model: "sonnet".into(),
        effort: "low".into(),
    };
    let edits = [
        (
            Edit::SetAccountOrder {
                provider: claude,
                order: order.clone(),
            },
            SettingKey::AccountOrder(claude),
            EditValue::Sets(SettingValue::AccountOrder(order.clone())),
            "set_account_order",
        ),
        (
            Edit::AppendAccount {
                provider: claude,
                identity: identity(3),
            },
            SettingKey::AccountOrder(claude),
            EditValue::AdjustsHeld,
            "append_account",
        ),
        (
            Edit::SetDisabledAccounts {
                provider: claude,
                disabled: set.clone(),
            },
            SettingKey::AccountDisabled(claude),
            EditValue::Sets(SettingValue::AccountDisabled(set.clone())),
            "set_disabled_accounts",
        ),
        (
            Edit::DisableAccount {
                provider: claude,
                identity: identity(1),
                disabled: false,
            },
            SettingKey::AccountDisabled(claude),
            EditValue::AdjustsHeld,
            "disable_account",
        ),
        (
            Edit::SetRemovedAccounts {
                provider: claude,
                removed: set.clone(),
            },
            SettingKey::AccountRemoved(claude),
            EditValue::Sets(SettingValue::AccountRemoved(set.clone())),
            "set_removed_accounts",
        ),
        (
            Edit::RemoveAccount {
                provider: claude,
                identity: identity(1),
                removed: true,
                re_add: None,
            },
            SettingKey::AccountRemoved(claude),
            EditValue::AdjustsHeld,
            "remove_account",
        ),
        (
            Edit::SetAccountDefaults {
                defaults: defaults.clone(),
            },
            SettingKey::AccountDefaults,
            EditValue::Sets(SettingValue::AccountDefaults(defaults.clone())),
            "set_account_defaults",
        ),
    ];
    for (edit, key, value, kind) in edits {
        assert_eq!(edit.key(), StampKey::Setting(key.clone()), "{edit:?}");
        assert_eq!(edit.value(), value, "{edit:?}");
        assert_round_trip(&edit);
        let json = serde_json::to_value(&edit).unwrap();
        assert_eq!(json["kind"], kind, "{json}");
        assert_eq!(
            Edit::Dismiss {
                setting: key.clone()
            }
            .key(),
            StampKey::Overwritten(key)
        );
    }
    let append: Edit = serde_json::from_str(&format!(
        r#"{{"kind":"append_account","provider":"claude","identity":"{}"}}"#,
        identity(3)
    ))
    .unwrap();
    assert_eq!(
        append,
        Edit::AppendAccount {
            provider: claude,
            identity: identity(3)
        }
    );
    let json = serde_json::to_value(Edit::SetAccountDefaults { defaults }).unwrap();
    assert_eq!(
        json["defaults"],
        serde_json::json!({"provider": "claude", "model": "sonnet", "effort": "low"})
    );
}

#[test]
fn shared_settings_hold_the_accounts_per_provider_and_the_defaults() {
    let settings = settings_with_accounts();
    let json = serde_json::to_value(&settings).unwrap();
    let claude = &json["accounts"]["providers"]["claude"];
    assert_eq!(
        claude["order"],
        serde_json::json!([identity(1), identity(2)]),
        "{json}"
    );
    assert_eq!(claude["disabled"], serde_json::json!([identity(2)]));
    assert_eq!(claude["removed"], serde_json::json!([identity(3)]));
    assert_eq!(
        json["accounts"]["defaults"],
        serde_json::json!({"provider": "claude", "model": "sonnet", "effort": "max"})
    );
    assert_eq!(json["stamps"]["account_order:claude"]["seq"], 58);
    assert_eq!(json["stamps"]["account_defaults"]["seq"], 61);
    assert_eq!(
        json["overwritten"]["account_order:claude"]["kept"]["setting"],
        "account_order"
    );
    assert_eq!(
        json["overwritten"]["account_defaults"]["lost"]["value"]["model"],
        "opus"
    );
    let mac = settings.machines[0].id;
    assert_eq!(json["account_seen"][mac.to_string()], 65, "{json}");
    let read: SharedSettings = serde_json::from_value(json).unwrap();
    assert_eq!(read, settings);
}

#[test]
fn an_empty_list_is_left_out_of_what_is_written() {
    let mut settings = settings_with_lessons();
    settings
        .accounts
        .providers
        .entry(Provider::Claude)
        .or_default()
        .disabled = [identity(1)].into();
    let json = serde_json::to_value(&settings).unwrap();
    assert_eq!(
        json["accounts"],
        serde_json::json!({"providers": {"claude": {"disabled": [identity(1)]}}}),
    );
    let read: SharedSettings = serde_json::from_value(json).unwrap();
    assert_eq!(read, settings);
}

#[test]
fn settings_without_accounts_are_written_as_they_were_before_them() {
    let settings = settings_with_lessons();
    assert!(settings.accounts.is_empty() && settings.account_seen.is_empty());
    let json = serde_json::to_value(&settings).unwrap();
    for field in ["accounts", "account_seen"] {
        assert!(json.get(field).is_none(), "{field}: {json}");
    }
    let read: SharedSettings = serde_json::from_value(json).unwrap();
    assert_eq!(read, settings);
}

#[test]
fn a_copy_written_before_accounts_still_parses_with_none_held() {
    let old = r#"{"seq":4,"machines":[],"priority":[],"projects":[],"limits":{},"lesson_seen":{}}"#;
    let read: SharedSettings = serde_json::from_str(old).unwrap();
    assert!(read.accounts.is_empty());
    assert!(read.account_seen.is_empty());
    assert_eq!(read.seq, 4);
}

#[test]
fn with_no_defaults_set_the_defaults_read_as_claude_opus_high() {
    let none = AccountSettings::default();
    assert_eq!(
        none.session_defaults(),
        SessionDefaults {
            provider: Provider::Claude.as_str().into(),
            model: "opus".into(),
            effort: "high".into(),
        }
    );
    let settings = settings_with_accounts();
    assert_eq!(
        settings.accounts.session_defaults(),
        SessionDefaults {
            provider: Provider::Claude.as_str().into(),
            model: "sonnet".into(),
            effort: "max".into(),
        }
    );
}

#[test]
fn a_provider_this_build_does_not_know_is_left_out_when_read() {
    let json = serde_json::json!({
        "providers": {
            "claude": {"order": [identity(1)]},
            "mistral": {"order": [identity(2)]},
            "gemini": {"removed": [identity(3)]},
        },
    });
    let read: AccountSettings = serde_json::from_value(json).unwrap();
    assert_eq!(read.providers.len(), 1, "{read:?}");
    assert_eq!(read.providers[&Provider::Claude].order, vec![identity(1)]);
    let empty = serde_json::json!({"providers": {"claude": {}}});
    let read: AccountSettings = serde_json::from_value(empty).unwrap();
    assert!(read.is_empty() && read.providers.is_empty(), "{read:?}");
}

#[test]
fn defaults_naming_a_provider_this_build_does_not_know_are_written_as_they_were_read() {
    let defaults = serde_json::json!({"provider": "gemini", "model": "gpt", "effort": "low"});
    let json = serde_json::json!({"defaults": defaults});
    let read: AccountSettings = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(serde_json::to_value(&read).unwrap(), json);
    let value = serde_json::json!({"setting": "account_defaults", "value": defaults});
    let carried: SettingValue = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(&carried).unwrap(), value);
    let edit = serde_json::json!({"kind": "set_account_defaults", "defaults": defaults});
    let sent: Edit = serde_json::from_value(edit.clone()).unwrap();
    assert_eq!(serde_json::to_value(&sent).unwrap(), edit);
}

#[test]
fn defaults_naming_a_provider_this_build_does_not_know_read_as_claude_opus_high() {
    for provider in ["gemini", "unknown", "Claude", ""] {
        let json = serde_json::json!({
            "defaults": {"provider": provider, "model": "gpt", "effort": "low"},
        });
        let read: AccountSettings = serde_json::from_value(json).unwrap();
        assert_eq!(
            read.session_defaults(),
            AccountSettings::default().session_defaults(),
            "{provider}"
        );
    }
}

#[test]
fn a_provider_in_a_setting_key_is_read_by_its_wire_name() {
    let provider = Provider::Claude;
    let wire = serde_json::to_value(provider).unwrap();
    assert_eq!(wire, provider.as_str());
    assert_eq!(known_provider(provider.as_str()), Some(provider));
    for text in ["unknown", "gemini", "Claude", ""] {
        assert_eq!(known_provider(text), None, "{text}");
    }
}

#[test]
fn a_copy_for_accounts_since_is_the_whole_copy() {
    let settings = settings_with_accounts();
    assert_eq!(settings.for_protocol(ACCOUNTS_SINCE), settings);
    assert_eq!(settings.for_protocol(ACCOUNTS_SINCE + 1), settings);
}

#[test]
fn a_copy_before_accounts_since_drops_the_accounts_their_stamps_their_items_and_their_seen() {
    let settings = settings_with_accounts();
    for protocol in crate::messages::MIN_PROTOCOL..ACCOUNTS_SINCE {
        let copy = settings.for_protocol(protocol);
        assert!(copy.accounts.is_empty(), "protocol {protocol}");
        assert!(copy.account_seen.is_empty(), "protocol {protocol}");
        assert!(
            copy.stamps.keys().all(|key| !key.setting().is_account()),
            "protocol {protocol}"
        );
        assert!(
            copy.overwritten.keys().all(|key| !key.is_account()),
            "protocol {protocol}"
        );
    }
    let mut bare = settings.clone();
    bare.accounts = AccountSettings::default();
    bare.account_seen.clear();
    bare.stamps.retain(|key, _| !key.setting().is_account());
    bare.overwritten.retain(|key, _| !key.is_account());
    assert_eq!(settings.for_protocol(ACCOUNTS_SINCE - 1), bare);
    assert_eq!(
        settings.for_protocol(ACCOUNTS_SINCE - 1).lessons,
        settings.lessons
    );
}

#[test]
fn each_account_value_is_written_with_its_setting_name() {
    let values = [
        (
            SettingValue::AccountOrder(vec![identity(1)]),
            "account_order",
        ),
        (
            SettingValue::AccountDisabled([identity(1)].into()),
            "account_disabled",
        ),
        (
            SettingValue::AccountRemoved([identity(1)].into()),
            "account_removed",
        ),
        (
            SettingValue::AccountDefaults(AccountSettings::default().session_defaults()),
            "account_defaults",
        ),
    ];
    for (value, name) in values {
        let json = serde_json::to_value(&value).unwrap();
        assert_eq!(json["setting"], name, "{json}");
        assert_round_trip(&value);
    }
}

mod re_adds {
    use super::*;
    use crate::messages::RE_ADDS_SINCE;

    fn re_added() -> SharedSettings {
        let mut settings = settings_with_accounts();
        let stamp = Stamp {
            seq: 66,
            by: settings.machines[0].id,
        };
        let held = settings
            .accounts
            .providers
            .entry(Provider::Claude)
            .or_default();
        held.returned.insert(
            identity(1),
            Returned {
                re_add: Some(ReAddId::random()),
                stamp,
                vouched: Stamp {
                    seq: 67,
                    by: stamp.by,
                },
            },
        );
        settings
    }

    #[test]
    fn a_remove_account_without_a_re_add_reads_as_none_and_is_written_without_one() {
        let json = format!(
            r#"{{"kind":"remove_account","provider":"claude","identity":"{}","removed":true}}"#,
            identity(1)
        );
        let edit: Edit = serde_json::from_str(&json).unwrap();
        assert_eq!(
            edit,
            Edit::RemoveAccount {
                provider: Provider::Claude,
                identity: identity(1),
                removed: true,
                re_add: None,
            }
        );
        let written = serde_json::to_value(&edit).unwrap();
        assert!(written.get("re_add").is_none(), "{written}");
    }

    #[test]
    fn a_remove_account_with_a_re_add_is_written_and_read_back() {
        let mark = ReAddId::random();
        let edit = Edit::RemoveAccount {
            provider: Provider::Claude,
            identity: identity(1),
            removed: true,
            re_add: Some(mark),
        };
        assert_round_trip(&edit);
        let json = serde_json::to_value(&edit).unwrap();
        assert_eq!(json["re_add"], mark.to_string(), "{json}");
        assert_eq!(mark.to_string().parse::<ReAddId>().unwrap(), mark);
    }

    #[test]
    fn the_re_adds_are_held_with_the_provider_and_read_back() {
        let settings = re_added();
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(
            json["accounts"]["providers"]["claude"]["returned"][identity(1).to_string()]["stamp"]["seq"],
            66,
            "{json}"
        );
        assert_eq!(
            json["accounts"]["providers"]["claude"]["returned"][identity(1).to_string()]["vouched"]
                ["seq"],
            67,
            "{json}"
        );
        let read: SharedSettings = serde_json::from_value(json).unwrap();
        assert_eq!(read, settings);
    }

    #[test]
    fn a_copy_for_a_protocol_below_re_adds_holds_none() {
        let settings = re_added();
        let copy = settings.for_protocol(RE_ADDS_SINCE - 1);
        assert!(
            copy.accounts
                .providers
                .values()
                .all(|held| held.returned.is_empty())
        );
        let json = serde_json::to_value(&copy).unwrap();
        assert!(!json.to_string().contains("returned"), "{json}");
        assert!(!json.to_string().contains("vouched"), "{json}");
        assert_eq!(settings.for_protocol(RE_ADDS_SINCE), settings);
    }

    #[test]
    fn a_provider_holding_only_re_adds_is_dropped_for_a_protocol_below_re_adds() {
        let mut settings = SharedSettings::default();
        settings.accounts.providers.insert(
            Provider::Claude,
            ProviderAccounts {
                returned: [(
                    identity(1),
                    Returned {
                        re_add: None,
                        stamp: Stamp::NONE,
                        vouched: Stamp::NONE,
                    },
                )]
                .into(),
                ..ProviderAccounts::default()
            },
        );
        assert!(!settings.accounts.providers[&Provider::Claude].is_empty());
        let copy = settings.for_protocol(RE_ADDS_SINCE - 1);
        assert!(copy.accounts.providers.is_empty());
    }
}
