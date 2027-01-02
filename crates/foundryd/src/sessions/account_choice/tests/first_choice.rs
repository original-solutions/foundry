use foundry_proto::factory::{AccountKind, AccountRecord, AccountStatus, IdentityKey, Provider};
use foundry_proto::ids::{AccountId, MachineId};
use foundry_proto::settings::{ProviderAccounts, SharedSettings};
use serde::Deserialize;

use super::rule;

#[derive(Deserialize)]
struct Cases {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    provider: Provider,
    order: Vec<IdentityKey>,
    #[serde(default)]
    disabled: Vec<IdentityKey>,
    #[serde(default)]
    removed: Vec<IdentityKey>,
    accounts: Vec<Account>,
    chosen: Option<String>,
    starts: bool,
}

#[derive(Deserialize)]
struct Account {
    identity: IdentityKey,
    machine: String,
    status: AccountStatus,
    #[serde(default)]
    kind: AccountKind,
    provider: Option<Provider>,
}

#[test]
fn a_start_takes_the_account_the_page_calls_the_first_choice() {
    let Cases { cases } = serde_json::from_str(include_str!(
        "../../../../../../web/src/first_choice_cases.json"
    ))
    .unwrap();
    assert!(!cases.is_empty());
    let (here, other) = (MachineId::random(), MachineId::random());
    for case in cases {
        let mut settings = SharedSettings::default();
        settings.accounts.providers.insert(
            case.provider,
            ProviderAccounts {
                order: case.order,
                disabled: case.disabled.into_iter().collect(),
                removed: case.removed.into_iter().collect(),
                ..Default::default()
            },
        );
        let records: Vec<AccountRecord> = case
            .accounts
            .into_iter()
            .map(|account| AccountRecord {
                kind: account.kind,
                id: AccountId::random(),
                owner: if account.machine == "here" {
                    here
                } else {
                    other
                },
                provider: account.provider.unwrap_or(case.provider),
                email: serde_json::to_value(&account.identity)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .into(),
                identity: account.identity,
                plan: Default::default(),
                directory: "/accounts/one".into(),
                default_login: false,
                status: account.status,
                at_limit: None,
                removed: false,
            })
            .collect();
        let (chosen, starts) = match rule(&records, &settings, here, case.provider, None, false) {
            Ok(record) => (Some(record.email.clone()), true),
            Err((_, email)) => ((!email.is_empty()).then_some(email), false),
        };
        assert_eq!(
            (chosen, starts),
            (case.chosen, case.starts),
            "{}",
            case.name
        );
    }
}
