use foundry_proto::factory::{AccountRecord, AccountStatus, IdentityKey, Plan, Provider};
use foundry_proto::ids::{AccountId, MachineId};
use foundry_proto::settings::{Machine, SharedSettings};

use super::*;

const ORG: &str = "4c1f0e1a-0000-4000-8000-000000000003";
const STATUSES: [AccountStatus; 5] = [
    AccountStatus::Ready,
    AccountStatus::SignedOut,
    AccountStatus::AtLimit,
    AccountStatus::Failed,
    AccountStatus::Unknown,
];

fn identity(email: &str) -> IdentityKey {
    IdentityKey::new(ORG, email)
}

fn record(owner: MachineId, email: &str, status: AccountStatus) -> AccountRecord {
    AccountRecord {
        kind: foundry_proto::factory::AccountKind::Subscription,
        id: AccountId::random(),
        owner,
        provider: Provider::Claude,
        identity: identity(email),
        email: email.into(),
        plan: Plan::default(),
        directory: format!("/accounts/{email}"),
        default_login: false,
        status,
        at_limit: None,
        removed: false,
    }
}

fn settings(me: MachineId, order: &[&str]) -> SharedSettings {
    let mut settings = SharedSettings::default();
    settings.machines.push(Machine {
        id: me,
        name: "studio".into(),
        address: String::new(),
        key: Default::default(),
    });
    settings
        .accounts
        .providers
        .entry(Provider::Claude)
        .or_default()
        .order = order.iter().map(|email| identity(email)).collect();
    settings
}

fn held(settings: &mut SharedSettings) -> &mut foundry_proto::settings::ProviderAccounts {
    settings
        .accounts
        .providers
        .entry(Provider::Claude)
        .or_default()
}

mod factory_candidate {
    use foundry_proto::factory::AccountKind;

    use super::*;

    fn key(owner: MachineId, label: &str) -> AccountRecord {
        AccountRecord {
            kind: AccountKind::ApiKey,
            provider: Provider::Codex,
            ..record(owner, label, AccountStatus::Ready)
        }
    }

    fn ordered(me: MachineId, order: &[&str]) -> SharedSettings {
        let mut settings = settings(me, &[]);
        settings.accounts.providers.insert(
            Provider::Codex,
            foundry_proto::settings::ProviderAccounts {
                order: order.iter().map(|label| identity(label)).collect(),
                ..Default::default()
            },
        );
        settings
    }

    fn codex<'a>(
        records: &'a [AccountRecord],
        settings: &SharedSettings,
        me: MachineId,
    ) -> Option<&'a str> {
        super::super::factory_candidate(records, settings, me, Provider::Codex)
            .map(|record| record.email.as_str())
    }

    #[test]
    fn codex_work_takes_the_first_account_in_the_order_whatever_its_kind() {
        let me = MachineId::random();
        let plan = AccountRecord {
            kind: AccountKind::Subscription,
            ..key(me, "plan")
        };
        let unknown = AccountRecord {
            kind: AccountKind::Unknown,
            ..key(me, "unknown")
        };
        let endpoint = AccountRecord {
            kind: AccountKind::Endpoint,
            ..key(me, "endpoint")
        };
        let other = key(MachineId::random(), "other");
        let records = [other, key(me, "b"), key(me, "a"), endpoint, unknown, plan];
        for (order, first) in [
            (&["unknown", "other", "plan", "a"][..], "plan"),
            (&["plan", "endpoint", "a"], "plan"),
            (&["endpoint", "plan", "a"], "endpoint"),
            (&["b", "endpoint"], "b"),
            (&[], "plan"),
        ] {
            let settings = ordered(me, order);
            assert_eq!(codex(&records, &settings, me), Some(first), "{order:?}");
        }
        assert_eq!(codex(&records[4..], &ordered(me, &[]), me), Some("plan"));
        assert_eq!(codex(&records[4..5], &ordered(me, &[]), me), None);
    }

    #[test]
    fn a_disabled_or_removed_key_is_passed_over_and_a_failed_one_is_not() {
        let me = MachineId::random();
        let mut settings = ordered(me, &["disabled", "removed", "failed", "ready"]);
        let held = settings
            .accounts
            .providers
            .get_mut(&Provider::Codex)
            .unwrap();
        held.disabled.insert(identity("disabled"));
        held.removed.insert(identity("removed"));
        let failed = AccountRecord {
            status: AccountStatus::Failed,
            ..key(me, "failed")
        };
        let records = [
            key(me, "ready"),
            failed,
            key(me, "removed"),
            key(me, "disabled"),
        ];
        assert_eq!(codex(&records, &settings, me), Some("failed"));
    }

    #[test]
    fn claude_work_takes_the_account_a_start_would() {
        let me = MachineId::random();
        let records = [
            record(me, "a@example.com", AccountStatus::Failed),
            record(me, "b@example.com", AccountStatus::Ready),
        ];
        let settings = settings(me, &["b@example.com"]);
        let candidate = super::super::factory_candidate(&records, &settings, me, Provider::Claude);
        assert_eq!(
            candidate,
            chosen(&records, &settings, me, Provider::Claude, None)
        );
        assert_eq!(candidate, Some(&records[1]));
    }
}

const JUDGED: [(AccountStatus, bool, Result<(), Refusal>); 10] = [
    (AccountStatus::Ready, false, Ok(())),
    (AccountStatus::Ready, true, Ok(())),
    (AccountStatus::AtLimit, false, Err(Refusal::AtLimit)),
    (AccountStatus::AtLimit, true, Ok(())),
    (AccountStatus::SignedOut, false, Err(Refusal::SignedOut)),
    (AccountStatus::SignedOut, true, Err(Refusal::SignedOut)),
    (AccountStatus::Failed, false, Err(Refusal::Failed)),
    (AccountStatus::Failed, true, Err(Refusal::Failed)),
    (AccountStatus::Unknown, false, Err(Refusal::Failed)),
    (AccountStatus::Unknown, true, Err(Refusal::Failed)),
];

const NO_CLAUDE: Refusal = Refusal::NoAccount(Provider::Claude);

fn judged_as(status: AccountStatus, try_again: bool) -> Result<(), Refusal> {
    JUDGED
        .iter()
        .find(|(listed, again, _)| *listed == status && *again == try_again)
        .map(|(_, _, judged)| *judged)
        .unwrap_or_else(|| panic!("{status:?} try {try_again} is not in the table"))
}

#[derive(Clone, Copy, Debug)]
enum First {
    Held,
    Disabled,
    Removed,
    RecordRemoved,
    Absent,
    OnAnotherMachine,
    AnotherProvider(Provider),
}

#[test]
fn the_rule_over_every_pick_state_status_and_try_again() {
    let me = MachineId::random();
    let cases = [
        First::Held,
        First::Disabled,
        First::Removed,
        First::RecordRemoved,
        First::Absent,
        First::OnAnotherMachine,
        First::AnotherProvider(Provider::Codex),
        First::AnotherProvider(Provider::Unknown),
    ];
    for first in cases {
        for status in STATUSES {
            for picked in [false, true] {
                for try_again in [false, true] {
                    let mut settings = settings(me, &["a@example.com", "b@example.com"]);
                    let mut a = record(me, "a@example.com", status);
                    let b = record(me, "b@example.com", AccountStatus::Ready);
                    match first {
                        First::Held | First::Absent => {}
                        First::Disabled => {
                            held(&mut settings)
                                .disabled
                                .insert(identity("a@example.com"));
                        }
                        First::Removed => {
                            held(&mut settings)
                                .removed
                                .insert(identity("a@example.com"));
                        }
                        First::RecordRemoved => a.removed = true,
                        First::OnAnotherMachine => a.owner = MachineId::random(),
                        First::AnotherProvider(provider) => a.provider = provider,
                    }
                    let records = match first {
                        First::Absent => vec![b.clone()],
                        _ => vec![a.clone(), b.clone()],
                    };
                    let pick = picked.then(|| identity("a@example.com"));

                    let got = rule(
                        &records,
                        &settings,
                        me,
                        Provider::Claude,
                        pick.as_ref(),
                        try_again,
                    )
                    .map(|record| record.id);

                    let case = format!("{first:?} {status:?} picked {picked} try {try_again}");
                    match (first, picked) {
                        (First::Held, _) => match judged_as(status, try_again) {
                            Ok(()) => assert_eq!(got, Ok(a.id), "{case}"),
                            Err(refusal) => {
                                assert_eq!(got, Err((refusal, a.email.clone())), "{case}")
                            }
                        },
                        (_, false) => assert_eq!(got, Ok(b.id), "{case}"),
                        (_, true) => {
                            assert_eq!(got, Err((NO_CLAUDE, String::new())), "{case}")
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn each_provider_goes_by_its_own_order_bars_and_accounts() {
    let me = MachineId::random();
    let (a, b) = (identity("a@example.com"), identity("b@example.com"));
    let codex = |email: &str| AccountRecord {
        provider: Provider::Codex,
        ..record(me, email, AccountStatus::Ready)
    };
    let records = [
        record(me, "a@example.com", AccountStatus::Ready),
        record(me, "b@example.com", AccountStatus::Ready),
        codex("a@example.com"),
        codex("b@example.com"),
    ];
    let mut settings = settings(me, &["a@example.com", "b@example.com"]);
    let of_codex = settings
        .accounts
        .providers
        .entry(Provider::Codex)
        .or_default();
    of_codex.order = vec![b.clone(), a.clone()];
    let first = |settings: &SharedSettings, provider, pick| {
        rule(&records, settings, me, provider, pick, false).map(|record| record.id)
    };

    assert_eq!(first(&settings, Provider::Claude, None), Ok(records[0].id));
    assert_eq!(first(&settings, Provider::Codex, None), Ok(records[3].id));
    assert_eq!(
        first(&settings, Provider::Codex, Some(&a)),
        Ok(records[2].id)
    );

    let of_codex = settings.accounts.providers.get_mut(&Provider::Codex);
    of_codex.unwrap().disabled.insert(b.clone());
    assert_eq!(first(&settings, Provider::Codex, None), Ok(records[2].id));
    assert_eq!(
        first(&settings, Provider::Claude, Some(&b)),
        Ok(records[1].id)
    );
    assert_eq!(
        first(&settings, Provider::Codex, Some(&b)),
        Err((Refusal::NoAccount(Provider::Codex), String::new()))
    );
    assert_eq!(
        first(&settings, Provider::Unknown, None),
        Err((Refusal::NoAccount(Provider::Unknown), String::new()))
    );
}

#[test]
fn the_first_identity_at_limit_and_the_second_ready_is_refused_not_moved() {
    let me = MachineId::random();
    let settings = settings(me, &["a@example.com", "b@example.com"]);
    let records = [
        record(me, "a@example.com", AccountStatus::AtLimit),
        record(me, "b@example.com", AccountStatus::Ready),
    ];

    assert_eq!(
        rule(&records, &settings, me, Provider::Claude, None, false).map(|record| record.id),
        Err((Refusal::AtLimit, "a@example.com".to_owned()))
    );
    assert_eq!(
        rule(&records, &settings, me, Provider::Claude, None, true).map(|record| record.id),
        Ok(records[0].id)
    );
}

#[test]
fn a_signed_out_or_failed_first_identity_is_never_skipped() {
    let me = MachineId::random();
    let settings = settings(me, &["a@example.com", "b@example.com"]);
    for (status, refusal) in [
        (AccountStatus::SignedOut, Refusal::SignedOut),
        (AccountStatus::Failed, Refusal::Failed),
    ] {
        let records = [
            record(me, "a@example.com", status),
            record(me, "b@example.com", AccountStatus::Ready),
        ];
        for try_again in [false, true] {
            assert_eq!(
                rule(&records, &settings, me, Provider::Claude, None, try_again)
                    .map(|record| record.id),
                Err((refusal, "a@example.com".to_owned())),
                "{status:?}"
            );
        }
    }
}

#[test]
fn the_shared_order_decides_and_the_order_of_the_records_does_not() {
    let me = MachineId::random();
    let records = [
        record(me, "a@example.com", AccountStatus::Ready),
        record(me, "b@example.com", AccountStatus::Ready),
    ];

    let got = rule(
        &records,
        &settings(me, &["b@example.com", "a@example.com"]),
        me,
        Provider::Claude,
        None,
        false,
    );

    assert_eq!(got.map(|record| record.id), Ok(records[1].id));
}

#[test]
fn identities_held_here_but_not_yet_in_the_order_come_after_it_by_their_key() {
    let me = MachineId::random();
    let records = [
        record(me, "c@example.com", AccountStatus::Ready),
        record(me, "b@example.com", AccountStatus::SignedOut),
        record(me, "a@example.com", AccountStatus::Ready),
    ];

    let ordered = rule(
        &records,
        &settings(me, &["c@example.com"]),
        me,
        Provider::Claude,
        None,
        false,
    );
    let unordered = rule(
        &records,
        &settings(me, &[]),
        me,
        Provider::Claude,
        None,
        false,
    );

    assert_eq!(ordered.map(|record| record.id), Ok(records[0].id));
    assert_eq!(unordered.map(|record| record.id), Ok(records[2].id));
}

#[test]
fn a_machine_holding_no_usable_identity_has_no_account() {
    let me = MachineId::random();
    let mut removed = record(me, "a@example.com", AccountStatus::Ready);
    removed.removed = true;
    for records in [
        vec![],
        vec![removed],
        vec![record(
            MachineId::random(),
            "b@example.com",
            AccountStatus::Ready,
        )],
    ] {
        assert_eq!(
            rule(
                &records,
                &settings(me, &["a@example.com", "b@example.com"]),
                me,
                Provider::Claude,
                None,
                false
            )
            .map(|record| record.id),
            Err((NO_CLAUDE, String::new()))
        );
    }
}

#[test]
fn each_refusal_has_its_reason_and_its_sentence() {
    let cases = [
        (
            Refusal::SignedOut,
            "account_signed_out",
            "a@example.com is signed out on studio. Sign in again from Settings › AI accounts, or pick another account.",
        ),
        (
            Refusal::AtLimit,
            "account_at_limit",
            "a@example.com hit its usage limit on studio. Try again, or pick another account.",
        ),
        (
            Refusal::Failed,
            "account_failed",
            "a@example.com could not be checked on studio; see the daemon log.",
        ),
        (
            Refusal::TurnFailed,
            "account_turn_failed",
            "a@example.com has completed no turn on studio since it was added or since the vendor refused it. Try again, or check the account with its vendor.",
        ),
        (
            Refusal::NoAccount(Provider::Claude),
            "no_account",
            "No Claude account is signed in on studio.",
        ),
        (
            Refusal::NoAccount(Provider::Codex),
            "no_account",
            "No Codex account is on studio.",
        ),
    ];
    for (refusal, reason, sentence) in cases {
        let SessionError::Account { reason: got, said } =
            refusal.refused("a@example.com", "studio")
        else {
            panic!("{refusal:?}");
        };
        assert_eq!((got, said.as_str()), (reason, sentence));
    }
}

#[test]
fn the_machine_is_named_as_the_settings_name_it() {
    let me = MachineId::random();

    assert_eq!(machine_name(&settings(me, &[]), me), "studio");
    assert_eq!(machine_name(&SharedSettings::default(), me), "this machine");
}

#[test]
fn a_machine_listed_with_a_name_is_named_and_one_unlisted_or_blank_is_not() {
    let me = MachineId::random();
    let mut blank = settings(me, &[]);
    blank.machines[0].name.clear();

    assert_eq!(
        listed_name(&settings(me, &[]), me).as_deref(),
        Some("studio")
    );
    assert_eq!(listed_name(&settings(me, &[]), MachineId::random()), None);
    assert_eq!(listed_name(&blank, me), None);
    assert_eq!(machine_name(&blank, me), "this machine");
}
