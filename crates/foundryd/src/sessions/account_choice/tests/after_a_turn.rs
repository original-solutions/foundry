use foundry_proto::factory::{AccountRecord, AccountStatus, AtLimit, IdentityKey, Plan};
use foundry_proto::ids::{AccountId, MachineId, SessionId};
use foundry_proto::record::SessionAccount;

use super::*;

const ORG: &str = "4c1f0e1a-0000-4000-8000-000000000004";

fn record(email: &str, status: AccountStatus) -> AccountRecord {
    AccountRecord {
        kind: foundry_proto::factory::AccountKind::Subscription,
        id: AccountId::random(),
        owner: MachineId::random(),
        provider: Provider::Claude,
        identity: IdentityKey::new(ORG, email),
        email: email.into(),
        plan: Plan::default(),
        directory: format!("/accounts/{email}"),
        default_login: false,
        status,
        at_limit: None,
        removed: false,
    }
}

fn at_limit(email: &str) -> AccountRecord {
    AccountRecord {
        status: AccountStatus::AtLimit,
        at_limit: Some(by()),
        ..record(email, AccountStatus::Ready)
    }
}

fn on(record: &AccountRecord) -> SessionAccount {
    SessionAccount {
        identity: record.identity.clone(),
        directory: record.directory.clone(),
        past_gateway: false,
    }
}

fn by() -> AtLimit {
    AtLimit {
        session: SessionId::random(),
        name: "fix-login-redirect".into(),
    }
}

#[test]
fn a_rate_limited_turn_marks_the_account_at_limit_naming_the_session() {
    let ready = record("a@example.com", AccountStatus::Ready);
    let by = by();

    assert_eq!(
        after_turn(&ready, &on(&ready), TurnEnd::RateLimited, &by),
        Some(AccountRecord {
            status: AccountStatus::AtLimit,
            at_limit: Some(by),
            ..ready
        })
    );
}

#[test]
fn a_rate_limit_on_an_account_already_at_limit_names_the_latest_session() {
    let held = at_limit("a@example.com");
    let second = by();

    let after = after_turn(&held, &on(&held), TurnEnd::RateLimited, &second);

    assert_eq!(after.and_then(|after| after.at_limit), Some(second));
}

#[test]
fn a_completed_turn_clears_at_limit() {
    let held = at_limit("a@example.com");

    assert_eq!(
        after_turn(&held, &on(&held), TurnEnd::Completed, &by()),
        Some(AccountRecord {
            status: AccountStatus::Ready,
            at_limit: None,
            ..held.clone()
        })
    );
}

#[test]
fn a_completed_turn_on_an_account_not_at_limit_writes_nothing() {
    for status in [
        AccountStatus::Ready,
        AccountStatus::SignedOut,
        AccountStatus::Failed,
    ] {
        let held = record("a@example.com", status);

        assert_eq!(
            after_turn(&held, &on(&held), TurnEnd::Completed, &by()),
            None,
            "{status:?}"
        );
    }
}

#[test]
fn a_session_on_another_account_neither_marks_nor_clears_this_one() {
    let ready = record("a@example.com", AccountStatus::Ready);
    let held = at_limit("a@example.com");
    let other = on(&record("b@example.com", AccountStatus::Ready));

    assert_eq!(
        after_turn(&ready, &other, TurnEnd::RateLimited, &by()),
        None
    );
    assert_eq!(after_turn(&held, &other, TurnEnd::Completed, &by()), None);
}
