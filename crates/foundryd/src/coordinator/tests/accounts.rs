use foundry_proto::factory::{IdentityKey, Provider};
use foundry_proto::messages::ACCOUNTS_SINCE;
use foundry_proto::settings::SessionDefaults;

use super::*;

const BEFORE_ACCOUNTS: u16 = ACCOUNTS_SINCE - 1;
const CLAUDE: Provider = Provider::Claude;

fn who(n: u8) -> IdentityKey {
    IdentityKey::new("acme", &format!("dev{n}@acme.dev"))
}

fn order_key() -> SettingKey {
    SettingKey::AccountOrder(CLAUDE)
}

fn set_order(order: &[u8]) -> Edit {
    Edit::SetAccountOrder {
        provider: CLAUDE,
        order: order.iter().map(|n| who(*n)).collect(),
    }
}

fn append(n: u8) -> Edit {
    Edit::AppendAccount {
        provider: CLAUDE,
        identity: who(n),
    }
}

fn disable(n: u8, disabled: bool) -> Edit {
    Edit::DisableAccount {
        provider: CLAUDE,
        identity: who(n),
        disabled,
    }
}

fn remove(n: u8, removed: bool) -> Edit {
    Edit::RemoveAccount {
        provider: CLAUDE,
        identity: who(n),
        removed,
        re_add: None,
    }
}

fn defaults(model: &str, effort: &str) -> SessionDefaults {
    SessionDefaults {
        provider: CLAUDE.as_str().into(),
        model: model.into(),
        effort: effort.into(),
    }
}

fn order_of(settings: &SharedSettings) -> Vec<IdentityKey> {
    settings
        .accounts
        .providers
        .get(&CLAUDE)
        .map(|held| held.order.clone())
        .unwrap_or_default()
}

fn ids(ns: &[u8]) -> Vec<IdentityKey> {
    ns.iter().map(|n| who(*n)).collect()
}

fn set_of(ns: &[u8]) -> BTreeSet<IdentityKey> {
    ns.iter().map(|n| who(*n)).collect()
}

fn facts() -> Facts {
    Facts {
        me: id(A),
        protocols: [(id(A), ACCOUNTS_SINCE), (id(B), ACCOUNTS_SINCE)].into(),
        now: 0,
        vims: None,
        sender_speaks: None,
    }
}

fn judged(held: &SharedSettings, edit: &Edit) -> Result<Edit, Refusal> {
    let (_dir, coordinator) = alone();
    let store = lock(&coordinator.store);
    match breaks(&store, held, edit, &facts()).unwrap() {
        Verdict::Holds(edit) => Ok(edit),
        Verdict::Breaks(refusal) => Err(refusal),
        Verdict::Ask(_) => panic!("asked Vims about an account setting"),
        Verdict::Removes {
            provider,
            removed,
            disabled: None,
            ..
        } => Ok(Edit::SetRemovedAccounts { provider, removed }),
        Verdict::Removes { .. } => {
            panic!("took an account out of disabled for an account setting")
        }
    }
}

fn refused(held: &SharedSettings, edit: &Edit) -> Refusal {
    let refusal = judged(held, edit).unwrap_err();
    assert_eq!(refusal.field, Some("account"), "{refusal:?}");
    refusal
}

fn holding(order: &[u8]) -> SharedSettings {
    numbered(&base(), &set_order(order), id(A))
}

#[test]
fn an_account_edit_is_numbered_and_raises_only_the_account_seen() {
    let held = numbered(&base(), &set_order(&[1, 2]), id(A));
    assert_eq!(order_of(&held), ids(&[1, 2]));
    assert_eq!(
        held.stamps[&StampKey::Setting(order_key())],
        Stamp { seq: 2, by: id(A) }
    );
    assert_eq!(*held.account_seen, [(id(A), 2)].into());
    assert!(held.lesson_seen.is_empty() && held.host_seen.is_empty());
    let held = numbered(&held, &set_host(5), id(B));
    let edit = Edit::SetAccountDefaults {
        defaults: defaults("sonnet", "max"),
    };
    let held = numbered(&held, &edit, id(B));
    assert_eq!(held.accounts.session_defaults(), defaults("sonnet", "max"));
    assert_eq!(*held.account_seen, [(id(A), 2), (id(B), 4)].into());
    assert_eq!(*held.host_seen, [(id(B), 3)].into());
    let held = numbered(
        &held,
        &Edit::SetDisabledAccounts {
            provider: CLAUDE,
            disabled: set_of(&[2]),
        },
        id(A),
    );
    let held = numbered(
        &held,
        &Edit::SetRemovedAccounts {
            provider: CLAUDE,
            removed: set_of(&[3]),
        },
        id(A),
    );
    let claude = &held.accounts.providers[&CLAUDE];
    assert_eq!(claude.disabled, set_of(&[2]));
    assert_eq!(claude.removed, set_of(&[3]));
    assert_eq!(claude.order, ids(&[1, 2]));
}

#[test]
fn with_nothing_set_the_defaults_read_as_claude_opus_high() {
    assert_eq!(base().accounts.session_defaults(), defaults("opus", "high"));
}

#[test]
fn an_append_holds_as_the_order_with_the_identity_at_its_end() {
    assert_eq!(judged(&base(), &append(1)), Ok(set_order(&[1])));
    let held = holding(&[1, 2]);
    assert_eq!(judged(&held, &append(3)), Ok(set_order(&[1, 2, 3])));
}

#[test]
fn an_append_of_an_identity_already_in_the_order_leaves_the_order_as_it_is() {
    let held = holding(&[1, 2]);
    assert_eq!(judged(&held, &append(1)), Ok(set_order(&[1, 2])));
    assert_eq!(judged(&held, &append(2)), Ok(set_order(&[1, 2])));
}

#[test]
fn an_append_applied_twice_leaves_one_entry() {
    let mut held = base();
    for _ in 0..2 {
        let edit = judged(&held, &append(1)).unwrap();
        held = numbered(&held, &edit, id(A));
    }
    assert_eq!(order_of(&held), ids(&[1]));
}

#[test]
fn a_raw_append_handed_to_numbered_leaves_the_held_order() {
    let held = holding(&[1]);
    assert_eq!(order_of(&numbered(&held, &append(2), id(B))), ids(&[1]));
    assert_eq!(numbered(&base(), &append(2), id(B)), base());
}

#[test]
fn disable_and_remove_hold_as_the_held_set_with_the_identity_in_or_out() {
    let held = holding(&[1, 2]);
    assert_eq!(
        judged(&held, &disable(2, true)),
        Ok(Edit::SetDisabledAccounts {
            provider: CLAUDE,
            disabled: set_of(&[2]),
        })
    );
    let held = numbered(&held, &judged(&held, &disable(2, true)).unwrap(), id(A));
    assert_eq!(
        judged(&held, &disable(1, true)),
        Ok(Edit::SetDisabledAccounts {
            provider: CLAUDE,
            disabled: set_of(&[1, 2]),
        })
    );
    assert_eq!(
        judged(&held, &disable(2, false)),
        Ok(Edit::SetDisabledAccounts {
            provider: CLAUDE,
            disabled: set_of(&[]),
        })
    );
    assert_eq!(
        judged(&held, &remove(3, true)),
        Ok(Edit::SetRemovedAccounts {
            provider: CLAUDE,
            removed: set_of(&[3]),
        })
    );
    let held = numbered(&held, &judged(&held, &remove(3, true)).unwrap(), id(A));
    assert_eq!(
        judged(&held, &remove(3, true)),
        Ok(Edit::SetRemovedAccounts {
            provider: CLAUDE,
            removed: set_of(&[3]),
        })
    );
    assert_eq!(
        judged(&held, &remove(3, false)),
        Ok(Edit::SetRemovedAccounts {
            provider: CLAUDE,
            removed: set_of(&[]),
        })
    );
}

#[test]
fn an_empty_set_numbered_leaves_no_provider_entry_behind() {
    let held = numbered(&base(), &judged(&base(), &disable(1, true)).unwrap(), id(A));
    let held = numbered(&held, &judged(&held, &disable(1, false)).unwrap(), id(A));
    assert!(held.accounts.is_empty(), "{:?}", held.accounts);
}

#[test]
fn an_order_that_lists_an_identity_twice_is_refused() {
    let refusal = refused(&base(), &set_order(&[1, 2, 1]));
    assert!(!refusal.why.contains("acme"), "{refusal:?}");
    assert!(judged(&base(), &set_order(&[1, 2])).is_ok());
    assert!(judged(&base(), &set_order(&[])).is_ok());
}

#[test]
fn an_edit_for_a_provider_this_build_does_not_know_is_refused() {
    let unknown = Provider::Unknown;
    for edit in [
        Edit::SetAccountOrder {
            provider: unknown,
            order: ids(&[1]),
        },
        Edit::AppendAccount {
            provider: unknown,
            identity: who(1),
        },
        Edit::SetDisabledAccounts {
            provider: unknown,
            disabled: set_of(&[1]),
        },
        Edit::DisableAccount {
            provider: unknown,
            identity: who(1),
            disabled: true,
        },
        Edit::SetRemovedAccounts {
            provider: unknown,
            removed: set_of(&[1]),
        },
        Edit::RemoveAccount {
            provider: unknown,
            identity: who(1),
            removed: true,
            re_add: None,
        },
        Edit::SetAccountDefaults {
            defaults: SessionDefaults {
                provider: unknown.as_str().into(),
                ..defaults("opus", "high")
            },
        },
    ] {
        refused(&base(), &edit);
    }
}

#[test]
fn defaults_with_an_empty_model_or_effort_are_refused() {
    for (model, effort) in [("", "high"), ("opus", ""), ("  ", "high"), ("opus", "\n")] {
        refused(
            &base(),
            &Edit::SetAccountDefaults {
                defaults: defaults(model, effort),
            },
        );
    }
    let edit = Edit::SetAccountDefaults {
        defaults: defaults("claude-opus-5-5", "low"),
    };
    assert_eq!(judged(&base(), &edit), Ok(edit));
}

#[test]
fn a_split_that_edits_the_order_on_both_sides_leaves_an_overwritten_item() {
    let start = holding(&[1, 2]);
    let a = numbered(&start, &set_order(&[2, 1]), id(A));
    let b = numbered(
        &numbered(&start, &set_host(1), id(B)),
        &set_order(&[1, 2, 3]),
        id(B),
    );
    let out = merged(&a, &b);
    assert_eq!(order_of(&out), ids(&[1, 2, 3]));
    assert_eq!(
        out.overwritten[&order_key()],
        Overwritten {
            kept: Some(SettingValue::AccountOrder(ids(&[1, 2, 3]))),
            lost: Some(SettingValue::AccountOrder(ids(&[2, 1]))),
            lost_stamp: Stamp { seq: 3, by: id(A) },
        }
    );
    assert_eq!(*out.account_seen, [(id(A), 3), (id(B), 4)].into());
    let dismissed = numbered(
        &out,
        &Edit::Dismiss {
            setting: order_key(),
        },
        id(A),
    );
    assert!(dismissed.overwritten.is_empty());
}

#[test]
fn defaults_naming_a_later_builds_provider_are_sent_back_as_they_came() {
    let edit = Edit::SetAccountDefaults {
        defaults: defaults("gpt", "low"),
    };
    let mut sent = serde_json::to_value(numbered(&base(), &edit, id(B))).unwrap();
    sent["accounts"]["defaults"]["provider"] = "gemini".into();
    let theirs: SharedSettings = serde_json::from_value(sent.clone()).unwrap();
    let held = merged(&base(), &theirs);
    let back = serde_json::to_value(&held).unwrap();
    assert_eq!(back["accounts"]["defaults"], sent["accounts"]["defaults"]);
    assert_eq!(back["stamps"], sent["stamps"]);
    let met = merged(&theirs, &serde_json::from_value(back).unwrap());
    assert!(met.overwritten.is_empty(), "{met:?}");
    assert_eq!(
        serde_json::to_value(&met).unwrap()["accounts"]["defaults"],
        sent["accounts"]["defaults"]
    );
    assert_eq!(held.accounts.session_defaults(), defaults("opus", "high"));
}

#[test]
fn a_split_that_edits_different_account_settings_keeps_both_with_no_item() {
    let start = holding(&[1, 2]);
    let a = numbered(&start, &set_order(&[2, 1]), id(A));
    let edit = Edit::SetDisabledAccounts {
        provider: CLAUDE,
        disabled: set_of(&[1]),
    };
    let b = numbered(&start, &edit, id(B));
    let out = merged(&a, &b);
    assert_eq!(order_of(&out), ids(&[2, 1]));
    assert_eq!(out.accounts.providers[&CLAUDE].disabled, set_of(&[1]));
    assert!(out.overwritten.is_empty(), "{:?}", out.overwritten);
}

fn rich() -> SharedSettings {
    let held = holding(&[1, 2]);
    let held = numbered(
        &held,
        &Edit::SetDisabledAccounts {
            provider: CLAUDE,
            disabled: set_of(&[2]),
        },
        id(A),
    );
    let held = numbered(
        &held,
        &Edit::SetAccountDefaults {
            defaults: defaults("sonnet", "max"),
        },
        id(A),
    );
    numbered(&held, &set_host(5), id(A))
}

#[test]
fn a_copy_from_before_accounts_leaves_the_accounts_held_here_as_they_are() {
    let held = rich();
    let mut copy = held.for_protocol(BEFORE_ACCOUNTS);
    assert_ne!(copy, held);
    assert!(copy.accounts.is_empty());
    assert_eq!(copy.host, held.host);
    keep_family(&held, &mut copy, Family::Account);
    assert_eq!(copy, held);
    assert_eq!(
        with_copy(&held, BEFORE_ACCOUNTS, held.for_protocol(BEFORE_ACCOUNTS)),
        held
    );

    let theirs = numbered(&held, &set_project(9, "nine"), id(B)).for_protocol(BEFORE_ACCOUNTS);
    let out = with_copy(&held, BEFORE_ACCOUNTS, theirs);
    assert_eq!(project_named(&out, 9).as_deref(), Some("nine"));
    assert_eq!(out.accounts, held.accounts);
    assert_eq!(out.account_seen, held.account_seen);
    assert_eq!(out.overwritten, held.overwritten);
    for (key, stamp) in held.stamps.iter().filter(|(k, _)| k.setting().is_account()) {
        assert_eq!(out.stamps.get(key), Some(stamp), "{key}");
    }
}

#[test]
fn copies_passed_between_a_machine_before_accounts_and_one_after_keep_their_number() {
    let held = rich();
    let mut older = held.for_protocol(BEFORE_ACCOUNTS);
    let mut newer = held.clone();
    for exchange in 0..20 {
        older = merge(&older, &newer.for_protocol(BEFORE_ACCOUNTS)).for_protocol(BEFORE_ACCOUNTS);
        newer = with_copy(&newer, BEFORE_ACCOUNTS, older.clone());
        assert_eq!(newer, held, "exchange {exchange}");
        assert_eq!(older.seq, held.seq, "exchange {exchange}");
    }
}

#[tokio::test]
async fn taking_a_copy_from_before_accounts_keeps_the_accounts_held_here() {
    let (_dir, coordinator) = alone();
    let held = rich();
    lock(&coordinator.store)
        .apply_settings(held.clone())
        .unwrap();
    let theirs = numbered(&held, &set_order(&[3]), id(B));
    let mut theirs = numbered(&theirs, &set_project(9, "nine"), id(B));
    theirs.account_seen.insert(id(9), 40);

    coordinator
        .take_settings(id(B), BEFORE_ACCOUNTS, theirs.clone())
        .await
        .unwrap();
    let after = lock(&coordinator.store).settings().unwrap();
    assert_eq!(after.accounts, held.accounts);
    assert_eq!(after.account_seen, held.account_seen);
    assert_eq!(project_named(&after, 9).as_deref(), Some("nine"));

    coordinator
        .take_settings(id(B), ACCOUNTS_SINCE, theirs)
        .await
        .unwrap();
    let after = lock(&coordinator.store).settings().unwrap();
    assert_eq!(order_of(&after), ids(&[3]));
    assert_eq!(after.account_seen.get(&id(9)), Some(&40));
}

#[test]
fn an_account_edit_is_not_sent_to_an_acting_machine_before_accounts() {
    let (_dir, coordinator) = alone();
    let dismiss = Edit::Dismiss {
        setting: order_key(),
    };
    for (speaks, expected) in [
        (MIN_PROTOCOL, Some(MIN_PROTOCOL)),
        (BEFORE_ACCOUNTS, Some(BEFORE_ACCOUNTS)),
        (ACCOUNTS_SINCE, None),
    ] {
        lock(&coordinator.speaks).insert(id(B), speaks);
        for edit in [
            set_order(&[1]),
            append(1),
            disable(1, true),
            remove(1, true),
            Edit::SetAccountDefaults {
                defaults: defaults("opus", "high"),
            },
            dismiss.clone(),
        ] {
            assert_eq!(
                coordinator.uncarried(id(B), &edit, Default::default()),
                expected,
                "{speaks}: {edit:?}"
            );
        }
    }
}

#[test]
fn an_acting_machine_too_old_for_accounts_says_so_and_names_accounts_since() {
    let acting = id(B);
    for speaks in [MIN_PROTOCOL, BEFORE_ACCOUNTS] {
        let text = CoordinatorError::Older { acting, speaks }.to_string();
        assert!(text.contains(&format!("protocol {speaks}")), "{text}");
        assert!(text.contains("account"), "{speaks}: {text}");
        assert!(
            text.contains(&format!("protocol {ACCOUNTS_SINCE}")),
            "{speaks}: {text}"
        );
    }
}

#[test]
fn a_forwarded_account_edit_is_refused_naming_the_protocol_it_needs() {
    let acting = id(B);
    for setting in [
        order_key(),
        SettingKey::AccountDisabled(CLAUDE),
        SettingKey::AccountRemoved(CLAUDE),
        SettingKey::AccountDefaults,
    ] {
        let text = passed_on_refusal(&setting, acting, BEFORE_ACCOUNTS);
        assert_eq!(
            text,
            format!(
                "cannot pass an account setting on to {acting}, the acting coordinator, \
                         which speaks protocol {BEFORE_ACCOUNTS}: account settings need protocol \
                         {ACCOUNTS_SINCE}"
            )
        );
    }
}

#[tokio::test]
async fn a_forwarded_append_is_numbered_by_the_acting_machine_once_however_often_it_comes() {
    let (_dir, coordinator) = alone();
    let from = Some(MachineId::random());
    for _ in 0..2 {
        coordinator
            .edit_from(from, Instant::now(), EditId::random(), append(1))
            .await
            .unwrap();
    }
    coordinator.edit(append(2)).await.unwrap();
    coordinator.edit(append(1)).await.unwrap();
    let held = coordinator.held().await.unwrap();
    assert_eq!(order_of(&held), ids(&[1, 2]));
    assert_eq!(held.account_seen.len(), 1);
}

#[tokio::test]
async fn a_refused_account_edit_ends_naming_the_account_field_and_no_identity() {
    let (_dir, coordinator) = alone();
    match coordinator
        .edit_from(
            Some(MachineId::random()),
            Instant::now(),
            EditId::random(),
            set_order(&[1, 1]),
        )
        .await
    {
        Err(CoordinatorError::Conflict { reason, field, .. }) => {
            assert_eq!(field.as_deref(), Some("account"), "{reason}");
            assert!(!reason.contains("acme"), "{reason}");
        }
        other => panic!("not a rule refusal: {other:?}"),
    }
    assert!(coordinator.held().await.unwrap().accounts.is_empty());
}

#[test]
fn put_and_get_carry_each_account_setting() {
    let stamp = Stamp { seq: 1, by: id(A) };
    let mut settings = base();
    let values = [
        (order_key(), SettingValue::AccountOrder(ids(&[1, 2]))),
        (
            SettingKey::AccountDisabled(CLAUDE),
            SettingValue::AccountDisabled(set_of(&[2])),
        ),
        (
            SettingKey::AccountRemoved(CLAUDE),
            SettingValue::AccountRemoved(set_of(&[3])),
        ),
        (
            SettingKey::AccountDefaults,
            SettingValue::AccountDefaults(defaults("sonnet", "max")),
        ),
    ];
    for (key, value) in &values {
        crate::coordinator::put(
            &mut settings,
            &StampKey::Setting(key.clone()),
            Some(Value::Setting(value.clone())),
            stamp,
        );
    }
    let claude = &settings.accounts.providers[&CLAUDE];
    assert_eq!(claude.order, ids(&[1, 2]));
    assert_eq!(claude.disabled, set_of(&[2]));
    assert_eq!(claude.removed, set_of(&[3]));
    assert_eq!(settings.accounts.defaults, Some(defaults("sonnet", "max")));
    for (key, _) in &values {
        crate::coordinator::put(&mut settings, &StampKey::Setting(key.clone()), None, stamp);
    }
    assert!(settings.accounts.is_empty(), "{:?}", settings.accounts);
}

mod remove_takes_out_of_disabled {
    use foundry_proto::settings::ProviderAccounts;

    use super::*;

    fn removed_key() -> StampKey {
        StampKey::Setting(SettingKey::AccountRemoved(CLAUDE))
    }

    fn disabled_key() -> StampKey {
        StampKey::Setting(SettingKey::AccountDisabled(CLAUDE))
    }

    async fn holding_sets(
        removed: &[u8],
        disabled: &[u8],
    ) -> (tempfile::TempDir, Arc<Coordinator>) {
        let (dir, coordinator) = alone();
        let me = coordinator.me;
        let mut held = coordinator.held().await.unwrap();
        for edit in [
            Edit::SetDisabledAccounts {
                provider: CLAUDE,
                disabled: set_of(disabled),
            },
            Edit::SetRemovedAccounts {
                provider: CLAUDE,
                removed: set_of(removed),
            },
        ] {
            held = numbered(&held, &edit, me);
        }
        lock(&coordinator.store).apply_settings(held).unwrap();
        (dir, coordinator)
    }

    fn claude(held: &SharedSettings) -> ProviderAccounts {
        held.accounts
            .providers
            .get(&CLAUDE)
            .cloned()
            .unwrap_or_default()
    }

    #[tokio::test]
    async fn removing_a_disabled_identity_numbers_removed_and_disabled_under_one_stamp() {
        let (_dir, coordinator) = holding_sets(&[], &[1, 2]).await;
        let before = coordinator.held().await.unwrap();

        let stamp = coordinator.edit(remove(1, true)).await.unwrap();

        let after = coordinator.held().await.unwrap();
        assert_eq!(claude(&after).removed, set_of(&[1]));
        assert_eq!(claude(&after).disabled, set_of(&[2]));
        assert_eq!(after.seq, before.seq + 1);
        assert_eq!(
            stamp,
            Stamp {
                seq: after.seq,
                by: coordinator.me
            }
        );
        assert_eq!(after.stamps[&removed_key()], stamp);
        assert_eq!(after.stamps[&disabled_key()], stamp);
        assert_eq!(after.account_seen[&coordinator.me], stamp.seq);
    }

    #[tokio::test]
    async fn putting_back_a_removed_and_disabled_identity_takes_it_out_of_both_under_one_stamp() {
        let (_dir, coordinator) = holding_sets(&[1, 3], &[1, 2]).await;
        let before = coordinator.held().await.unwrap();

        let stamp = coordinator.edit(remove(1, false)).await.unwrap();

        let after = coordinator.held().await.unwrap();
        assert_eq!(claude(&after).removed, set_of(&[3]));
        assert_eq!(claude(&after).disabled, set_of(&[2]));
        assert_eq!(after.seq, before.seq + 1);
        assert_eq!(after.stamps[&removed_key()], stamp);
        assert_eq!(after.stamps[&disabled_key()], stamp);
    }

    #[tokio::test]
    async fn removing_an_identity_that_is_not_disabled_leaves_the_disabled_key_and_its_stamp() {
        let (_dir, coordinator) = holding_sets(&[], &[2]).await;
        let before = coordinator.held().await.unwrap();

        let stamp = coordinator.edit(remove(1, true)).await.unwrap();

        let after = coordinator.held().await.unwrap();
        assert_eq!(claude(&after).removed, set_of(&[1]));
        assert_eq!(claude(&after).disabled, set_of(&[2]));
        assert_eq!(after.stamps[&removed_key()], stamp);
        assert_eq!(
            after.stamps.get(&disabled_key()),
            before.stamps.get(&disabled_key())
        );
    }

    #[tokio::test]
    async fn putting_back_a_disabled_identity_that_is_not_removed_leaves_it_disabled() {
        let (_dir, coordinator) = holding_sets(&[], &[1]).await;
        let before = coordinator.held().await.unwrap();

        coordinator.edit(remove(1, false)).await.unwrap();

        let after = coordinator.held().await.unwrap();
        assert!(claude(&after).removed.is_empty());
        assert_eq!(claude(&after).disabled, set_of(&[1]));
        assert_eq!(
            after.stamps.get(&disabled_key()),
            before.stamps.get(&disabled_key())
        );
    }

    #[tokio::test]
    async fn the_same_remove_sent_again_answers_its_stamp_and_changes_nothing() {
        let (_dir, coordinator) = holding_sets(&[], &[]).await;
        let id = EditId::random();
        let stamp = coordinator
            .edit_from(None, Instant::now(), id, remove(1, true))
            .await
            .unwrap();
        coordinator.edit(disable(1, true)).await.unwrap();
        let before = coordinator.held().await.unwrap();

        let again = coordinator
            .edit_from(None, Instant::now(), id, remove(1, true))
            .await
            .unwrap();

        assert_eq!(again, stamp);
        let after = coordinator.held().await.unwrap();
        assert_eq!(after, before);
        assert_eq!(claude(&after).disabled, set_of(&[1]));
        assert_eq!(claude(&after).removed, set_of(&[1]));
    }

    #[tokio::test]
    async fn a_new_remove_of_an_identity_already_removed_and_disabled_takes_it_out_of_disabled() {
        let (_dir, coordinator) = holding_sets(&[1], &[1]).await;

        let stamp = coordinator.edit(remove(1, true)).await.unwrap();

        let after = coordinator.held().await.unwrap();
        assert_eq!(claude(&after).removed, set_of(&[1]));
        assert!(claude(&after).disabled.is_empty());
        assert_eq!(after.stamps[&disabled_key()], stamp);
    }

    #[tokio::test]
    async fn an_older_routes_enable_after_the_remove_leaves_both_sets_as_the_remove_left_them() {
        let (_dir, coordinator) = holding_sets(&[], &[1, 2]).await;

        coordinator.edit(remove(1, true)).await.unwrap();
        let left = claude(&coordinator.held().await.unwrap());
        coordinator.edit(disable(1, false)).await.unwrap();

        let after = claude(&coordinator.held().await.unwrap());
        assert_eq!(after, left);
        assert_eq!(after.removed, set_of(&[1]));
        assert_eq!(after.disabled, set_of(&[2]));
    }
}

mod re_added_since {
    use foundry_proto::messages::RE_ADDS_SINCE;

    use super::*;

    fn un_remove(n: u8, re_add: ReAddId) -> Edit {
        Edit::RemoveAccount {
            provider: CLAUDE,
            identity: who(n),
            removed: false,
            re_add: Some(re_add),
        }
    }

    fn re_remove(n: u8, re_add: ReAddId) -> Edit {
        Edit::RemoveAccount {
            provider: CLAUDE,
            identity: who(n),
            removed: true,
            re_add: Some(re_add),
        }
    }

    fn removed_of(held: &SharedSettings) -> BTreeSet<IdentityKey> {
        held.accounts
            .providers
            .get(&CLAUDE)
            .map(|held| held.removed.clone())
            .unwrap_or_default()
    }

    #[tokio::test]
    async fn an_owed_re_removal_leaves_an_identity_another_machine_re_added_since() {
        let (_dir, coordinator) = alone();
        let (b, c) = (ReAddId::random(), ReAddId::random());
        coordinator.edit(remove(1, true)).await.unwrap();
        coordinator.edit(un_remove(1, b)).await.unwrap();
        coordinator.edit(un_remove(1, c)).await.unwrap();

        coordinator.edit(re_remove(1, b)).await.unwrap();

        assert!(removed_of(&coordinator.held().await.unwrap()).is_empty());
    }

    #[tokio::test]
    async fn an_owed_re_removal_removes_an_identity_nobody_re_added_since() {
        let (_dir, coordinator) = alone();
        let b = ReAddId::random();
        coordinator.edit(remove(1, true)).await.unwrap();
        coordinator.edit(un_remove(1, b)).await.unwrap();

        coordinator.edit(re_remove(1, b)).await.unwrap();

        assert_eq!(removed_of(&coordinator.held().await.unwrap()), set_of(&[1]));
    }

    #[test]
    fn an_un_remove_s_verdict_names_the_re_add_it_records_and_a_held_re_removal_none() {
        let (_dir, coordinator) = alone();
        let (b, c) = (ReAddId::random(), ReAddId::random());
        let mut held = numbered(&base(), &judged(&base(), &remove(1, true)).unwrap(), id(A));
        assert_eq!(removed_of(&held), set_of(&[1]));
        let store = lock(&coordinator.store);
        match breaks(&store, &held, &un_remove(1, b), &facts()).unwrap() {
            Verdict::Removes {
                removed,
                disabled: None,
                returned,
                ..
            } => {
                assert!(removed.is_empty());
                assert_eq!(returned, Some((who(1), Some(b))));
            }
            _ => panic!("an un-remove names no re-add to record"),
        }
        let stamp = Stamp {
            seq: held.seq,
            by: id(A),
        };
        held.accounts
            .providers
            .get_mut(&CLAUDE)
            .unwrap()
            .returned
            .insert(
                who(1),
                Returned {
                    re_add: Some(c),
                    stamp,
                    vouched: stamp,
                },
            );
        assert!(matches!(
            breaks(&store, &held, &re_remove(1, b), &facts()).unwrap(),
            Verdict::Holds(_)
        ));
    }

    fn returned_of(held: &SharedSettings, n: u8) -> Option<Option<ReAddId>> {
        held.accounts
            .providers
            .get(&CLAUDE)
            .and_then(|held| held.returned.get(&who(n)))
            .map(|returned| returned.re_add)
    }

    async fn take_an_un_remove_an_older_coordinator_numbered(coordinator: &Coordinator, n: u8) {
        take_an_un_remove_an_older_coordinator_numbered_through(coordinator, n, RE_ADDS_SINCE - 1)
            .await;
    }

    async fn take_an_un_remove_an_older_coordinator_numbered_through(
        coordinator: &Coordinator,
        n: u8,
        speak: u16,
    ) {
        let held = coordinator.held().await.unwrap();
        let mut removed = removed_of(&held);
        removed.remove(&who(n));
        let copy = numbered(
            &held,
            &Edit::SetRemovedAccounts {
                provider: CLAUDE,
                removed,
            },
            id(B),
        )
        .for_protocol(RE_ADDS_SINCE - 1);
        coordinator.take_settings(id(B), speak, copy).await.unwrap();
    }

    #[tokio::test]
    async fn an_un_remove_without_an_id_leaves_the_owed_re_removal_unconditional() {
        let (_dir, coordinator) = alone();
        let b = ReAddId::random();
        coordinator.edit(remove(1, true)).await.unwrap();
        coordinator.edit(un_remove(1, b)).await.unwrap();
        coordinator.edit(remove(1, false)).await.unwrap();

        coordinator.edit(re_remove(1, b)).await.unwrap();

        assert_eq!(removed_of(&coordinator.held().await.unwrap()), set_of(&[1]));
    }

    #[tokio::test]
    async fn an_owed_re_removal_removes_an_identity_no_machine_has_re_added() {
        let (_dir, coordinator) = alone();
        coordinator.edit(remove(1, true)).await.unwrap();

        coordinator
            .edit(re_remove(1, ReAddId::random()))
            .await
            .unwrap();

        assert_eq!(removed_of(&coordinator.held().await.unwrap()), set_of(&[1]));
    }

    #[tokio::test]
    async fn an_owed_re_removal_is_not_held_by_a_re_add_of_another_identity() {
        let (_dir, coordinator) = alone();
        coordinator.edit(remove(1, true)).await.unwrap();
        coordinator.edit(remove(2, true)).await.unwrap();
        coordinator
            .edit(un_remove(2, ReAddId::random()))
            .await
            .unwrap();

        coordinator
            .edit(re_remove(1, ReAddId::random()))
            .await
            .unwrap();

        assert_eq!(removed_of(&coordinator.held().await.unwrap()), set_of(&[1]));
    }

    #[tokio::test]
    async fn an_owed_re_removal_removes_after_an_un_remove_an_older_coordinator_numbered() {
        let (_dir, coordinator) = alone();
        coordinator.edit(remove(1, true)).await.unwrap();
        coordinator
            .edit(un_remove(1, ReAddId::random()))
            .await
            .unwrap();
        coordinator.edit(remove(1, true)).await.unwrap();
        take_an_un_remove_an_older_coordinator_numbered(&coordinator, 1).await;
        assert!(removed_of(&coordinator.held().await.unwrap()).is_empty());

        coordinator
            .edit(re_remove(1, ReAddId::random()))
            .await
            .unwrap();

        assert_eq!(removed_of(&coordinator.held().await.unwrap()), set_of(&[1]));
    }

    async fn a_known_re_add_then_an_un_remove_an_older_coordinator_numbered(
        speak: u16,
    ) -> (tempfile::TempDir, Arc<Coordinator>) {
        let (dir, coordinator) = alone();
        coordinator.edit(remove(1, true)).await.unwrap();
        coordinator
            .edit(un_remove(1, ReAddId::random()))
            .await
            .unwrap();
        coordinator.edit(remove(1, true)).await.unwrap();
        take_an_un_remove_an_older_coordinator_numbered_through(&coordinator, 1, speak).await;
        assert!(removed_of(&coordinator.held().await.unwrap()).is_empty());
        (dir, coordinator)
    }

    #[tokio::test]
    async fn an_owed_re_removal_removes_after_an_un_remove_an_older_coordinator_numbered_reached_it_through_a_newer_peer()
     {
        let (_dir, coordinator) =
            a_known_re_add_then_an_un_remove_an_older_coordinator_numbered(RE_ADDS_SINCE).await;

        coordinator
            .edit(re_remove(1, ReAddId::random()))
            .await
            .unwrap();

        assert_eq!(removed_of(&coordinator.held().await.unwrap()), set_of(&[1]));
    }

    #[tokio::test]
    async fn an_owed_re_removal_removes_after_an_un_remove_an_older_coordinator_numbered_and_another_removal_since()
     {
        for speak in [RE_ADDS_SINCE - 1, RE_ADDS_SINCE] {
            let (_dir, coordinator) =
                a_known_re_add_then_an_un_remove_an_older_coordinator_numbered(speak).await;
            coordinator.edit(remove(2, true)).await.unwrap();

            coordinator
                .edit(re_remove(1, ReAddId::random()))
                .await
                .unwrap();

            assert_eq!(
                removed_of(&coordinator.held().await.unwrap()),
                set_of(&[1, 2]),
                "speak {speak}"
            );
        }
    }

    #[tokio::test]
    async fn an_owed_re_removal_leaves_an_identity_re_added_before_another_removal_this_machine_numbered()
     {
        let (_dir, coordinator) = alone();
        let (b, c) = (ReAddId::random(), ReAddId::random());
        coordinator.edit(remove(1, true)).await.unwrap();
        coordinator.edit(un_remove(1, b)).await.unwrap();
        coordinator.edit(un_remove(1, c)).await.unwrap();
        coordinator.edit(remove(2, true)).await.unwrap();

        coordinator.edit(re_remove(1, b)).await.unwrap();

        assert_eq!(removed_of(&coordinator.held().await.unwrap()), set_of(&[2]));
    }

    async fn take_from(coordinator: &Coordinator, peer: &Coordinator) {
        coordinator
            .take_settings(peer.me, RE_ADDS_SINCE, peer.held().await.unwrap())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn an_owed_re_removal_removes_after_a_peer_that_never_held_the_re_add_numbers_a_removal_over_an_older_coordinator_s_un_remove()
     {
        let (_dir, coordinator) = alone();
        coordinator.edit(remove(1, true)).await.unwrap();
        coordinator
            .edit(un_remove(1, ReAddId::random()))
            .await
            .unwrap();
        coordinator.edit(remove(1, true)).await.unwrap();
        let held = coordinator.held().await.unwrap();
        let mut removed = removed_of(&held);
        removed.remove(&who(1));
        let older = numbered(
            &held,
            &Edit::SetRemovedAccounts {
                provider: CLAUDE,
                removed,
            },
            id(B),
        )
        .for_protocol(RE_ADDS_SINCE - 1);
        let (_peer_dir, peer) = alone();
        peer.take_settings(id(B), RE_ADDS_SINCE - 1, older)
            .await
            .unwrap();
        peer.edit(remove(2, true)).await.unwrap();

        take_from(&coordinator, &peer).await;
        assert_eq!(removed_of(&coordinator.held().await.unwrap()), set_of(&[2]));
        coordinator
            .edit(re_remove(1, ReAddId::random()))
            .await
            .unwrap();

        assert_eq!(
            removed_of(&coordinator.held().await.unwrap()),
            set_of(&[1, 2])
        );
    }

    #[tokio::test]
    async fn an_owed_re_removal_leaves_an_identity_a_peer_re_added_since() {
        let (_dir, coordinator) = alone();
        let (b, c) = (ReAddId::random(), ReAddId::random());
        coordinator.edit(remove(1, true)).await.unwrap();
        coordinator.edit(un_remove(1, b)).await.unwrap();
        let (_peer_dir, peer) = alone();
        take_from(&peer, &coordinator).await;
        peer.edit(un_remove(1, c)).await.unwrap();

        take_from(&coordinator, &peer).await;
        coordinator.edit(re_remove(1, b)).await.unwrap();

        assert!(removed_of(&coordinator.held().await.unwrap()).is_empty());
    }

    #[tokio::test]
    async fn an_owed_re_removal_leaves_an_identity_re_added_before_a_removal_a_peer_numbered() {
        let (_dir, coordinator) = alone();
        let (b, c) = (ReAddId::random(), ReAddId::random());
        coordinator.edit(remove(1, true)).await.unwrap();
        coordinator.edit(un_remove(1, b)).await.unwrap();
        coordinator.edit(un_remove(1, c)).await.unwrap();
        let (_peer_dir, peer) = alone();
        take_from(&peer, &coordinator).await;
        peer.edit(remove(2, true)).await.unwrap();

        take_from(&coordinator, &peer).await;
        coordinator.edit(re_remove(1, b)).await.unwrap();

        assert_eq!(removed_of(&coordinator.held().await.unwrap()), set_of(&[2]));
    }

    #[tokio::test]
    async fn a_removed_set_an_older_coordinator_numbered_makes_the_re_adds_held_unknown() {
        let (_dir, coordinator) = alone();
        let b = ReAddId::random();
        coordinator.edit(remove(1, true)).await.unwrap();
        coordinator.edit(remove(2, true)).await.unwrap();
        coordinator.edit(un_remove(1, b)).await.unwrap();
        assert_eq!(
            returned_of(&coordinator.held().await.unwrap(), 1),
            Some(Some(b))
        );

        take_an_un_remove_an_older_coordinator_numbered(&coordinator, 2).await;
        coordinator
            .edit(re_remove(1, ReAddId::random()))
            .await
            .unwrap();

        assert_eq!(removed_of(&coordinator.held().await.unwrap()), set_of(&[1]));
    }

    #[tokio::test]
    async fn a_merge_keeps_the_later_vouch_of_the_same_re_add() {
        let (_dir, coordinator) = alone();
        let c = ReAddId::random();
        coordinator.edit(remove(1, true)).await.unwrap();
        coordinator.edit(un_remove(1, c)).await.unwrap();
        let earlier = coordinator.held().await.unwrap();
        coordinator.edit(remove(2, true)).await.unwrap();
        let later = coordinator.held().await.unwrap();
        let vouched = later.accounts.providers[&CLAUDE].returned[&who(1)];
        assert!(vouched.vouched > earlier.accounts.providers[&CLAUDE].returned[&who(1)].vouched);

        for out in [merge(&earlier, &later), merge(&later, &earlier)] {
            assert_eq!(out.accounts.providers[&CLAUDE].returned[&who(1)], vouched);
            assert!(known(
                &out,
                CLAUDE,
                &out.accounts.providers[&CLAUDE].returned[&who(1)]
            ));
        }
    }

    #[tokio::test]
    async fn a_remove_made_after_the_re_add_stands_and_the_owed_re_removal_changes_nothing() {
        let (_dir, coordinator) = alone();
        let (b, c) = (ReAddId::random(), ReAddId::random());
        coordinator.edit(remove(1, true)).await.unwrap();
        coordinator.edit(un_remove(1, b)).await.unwrap();
        coordinator.edit(un_remove(1, c)).await.unwrap();

        coordinator.edit(remove(1, true)).await.unwrap();
        assert_eq!(removed_of(&coordinator.held().await.unwrap()), set_of(&[1]));

        coordinator.edit(re_remove(1, b)).await.unwrap();
        assert_eq!(removed_of(&coordinator.held().await.unwrap()), set_of(&[1]));
    }

    #[tokio::test]
    async fn a_re_removal_with_an_id_needs_an_acting_machine_that_speaks_re_adds() {
        let (_dir, coordinator) = alone();
        let b = ReAddId::random();
        lock(&coordinator.speaks).insert(id(B), RE_ADDS_SINCE - 1);
        assert_eq!(
            coordinator.uncarried(id(B), &re_remove(1, b), Default::default()),
            Some(RE_ADDS_SINCE - 1)
        );
        assert_eq!(
            coordinator.uncarried(id(B), &un_remove(1, b), Default::default()),
            None
        );
        assert_eq!(
            coordinator.uncarried(id(B), &remove(1, true), Default::default()),
            None
        );
        lock(&coordinator.speaks).insert(id(B), RE_ADDS_SINCE);
        assert_eq!(
            coordinator.uncarried(id(B), &re_remove(1, b), Default::default()),
            None
        );
    }

    #[tokio::test]
    async fn a_copy_from_a_machine_below_re_adds_keeps_the_re_adds_this_machine_holds() {
        let (_dir, coordinator) = alone();
        coordinator.edit(remove(1, true)).await.unwrap();
        coordinator
            .edit(un_remove(1, ReAddId::random()))
            .await
            .unwrap();
        let held = coordinator.held().await.unwrap();
        assert!(!held.accounts.providers[&CLAUDE].returned.is_empty());

        let copy = held.for_protocol(RE_ADDS_SINCE - 1);
        assert!(
            copy.accounts
                .providers
                .get(&CLAUDE)
                .is_none_or(|held| held.returned.is_empty())
        );
        assert_eq!(with_copy(&held, RE_ADDS_SINCE - 1, copy), held);
    }

    #[tokio::test]
    async fn a_merge_keeps_the_later_re_add_of_an_identity() {
        let (_dir, coordinator) = alone();
        let (b, c) = (ReAddId::random(), ReAddId::random());
        coordinator.edit(remove(1, true)).await.unwrap();
        coordinator.edit(un_remove(1, b)).await.unwrap();
        let earlier = coordinator.held().await.unwrap();
        coordinator.edit(un_remove(1, c)).await.unwrap();
        let later = coordinator.held().await.unwrap();
        let kept = later.accounts.providers[&CLAUDE].returned[&who(1)];

        for out in [merge(&earlier, &later), merge(&later, &earlier)] {
            let returned = out.accounts.providers[&CLAUDE].returned[&who(1)];
            assert_eq!(returned.re_add, Some(c));
            assert_eq!(returned.vouched, kept.vouched);
        }
    }
}
