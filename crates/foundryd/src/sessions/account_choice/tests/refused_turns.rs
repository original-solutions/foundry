use foundry_proto::factory::{
    AccountKind, AccountRecord, AccountStatus, AtLimit, IdentityKey, Plan,
};
use foundry_proto::ids::{AccountId, MachineId, SessionId};

use super::*;

const CLAUDE_SIGN_IN: (Provider, AccountKind) = (Provider::Claude, AccountKind::Subscription);
const CLAUDE_KEYS: [(Provider, AccountKind); 2] = [
    (Provider::Claude, AccountKind::ApiKey),
    (Provider::Claude, AccountKind::Endpoint),
];
const CODEX: [(Provider, AccountKind); 3] = [
    (Provider::Codex, AccountKind::Subscription),
    (Provider::Codex, AccountKind::ApiKey),
    (Provider::Codex, AccountKind::Endpoint),
];

fn record((provider, kind): (Provider, AccountKind), status: AccountStatus) -> AccountRecord {
    AccountRecord {
        kind,
        id: AccountId::random(),
        owner: MachineId::random(),
        provider,
        identity: IdentityKey::new("key", "one"),
        email: "Team key".into(),
        plan: Plan::default(),
        directory: "/accounts/one".into(),
        default_login: false,
        status,
        at_limit: (status == AccountStatus::AtLimit).then(by),
        removed: false,
    }
}

fn by() -> AtLimit {
    AtLimit {
        session: SessionId::random(),
        name: "fix-login-redirect".into(),
    }
}

fn after(record: &AccountRecord, end: TurnEnd) -> Option<AccountStatus> {
    let on = SessionAccount {
        identity: record.identity.clone(),
        directory: record.directory.clone(),
        past_gateway: false,
    };
    let after = after_turn(record, &on, end, &by())?;
    assert_eq!(
        after.at_limit.is_some(),
        after.status == AccountStatus::AtLimit
    );
    Some(after.status)
}

#[test]
fn a_refused_turn_fails_every_kind_but_a_claude_sign_in() {
    for of in CLAUDE_KEYS.into_iter().chain(CODEX) {
        for status in [AccountStatus::Ready, AccountStatus::AtLimit] {
            assert_eq!(
                after(&record(of, status), TurnEnd::Refused),
                Some(AccountStatus::Failed),
                "{of:?} {status:?}"
            );
        }
        assert_eq!(
            after(&record(of, AccountStatus::Failed), TurnEnd::Refused),
            None
        );
    }
    for status in [
        AccountStatus::Ready,
        AccountStatus::AtLimit,
        AccountStatus::SignedOut,
        AccountStatus::Failed,
    ] {
        assert_eq!(
            after(&record(CLAUDE_SIGN_IN, status), TurnEnd::Refused),
            None,
            "{status:?}"
        );
    }
}

#[test]
fn a_completed_turn_clears_failed_where_a_refused_turn_sets_it() {
    for of in CLAUDE_KEYS.into_iter().chain(CODEX) {
        assert_eq!(
            after(&record(of, AccountStatus::Failed), TurnEnd::Completed),
            Some(AccountStatus::Ready),
            "{of:?}"
        );
        assert_eq!(
            after(&record(of, AccountStatus::Ready), TurnEnd::Completed),
            None
        );
    }
    assert_eq!(
        after(
            &record(CLAUDE_SIGN_IN, AccountStatus::Failed),
            TurnEnd::Completed
        ),
        None
    );
}

#[test]
fn a_rate_limit_marks_a_claude_account_at_limit_leaves_a_failed_key_failed_and_codex_alone() {
    for of in CLAUDE_KEYS.into_iter().chain([CLAUDE_SIGN_IN]) {
        assert_eq!(
            after(&record(of, AccountStatus::Ready), TurnEnd::RateLimited),
            Some(AccountStatus::AtLimit),
            "{of:?}"
        );
    }
    for of in CLAUDE_KEYS {
        assert_eq!(
            after(&record(of, AccountStatus::Failed), TurnEnd::RateLimited),
            None,
            "{of:?}"
        );
    }
    for of in CODEX {
        for status in [AccountStatus::Ready, AccountStatus::Failed] {
            assert_eq!(
                after(&record(of, status), TurnEnd::RateLimited),
                None,
                "{of:?} {status:?}"
            );
        }
    }
}

#[test]
fn a_status_check_leaves_failed_alone_except_on_a_claude_sign_in() {
    let answer: Answer = Ok(Ok(SignIn {
        identity: IdentityKey::new("key", "one"),
        email: "Team key".into(),
        plan: Plan::default(),
    }));
    let out: Answer = Err(LoggedOut::NotLoggedIn);
    for of in CLAUDE_KEYS.into_iter().chain(CODEX) {
        let failed = record(of, AccountStatus::Failed);
        assert_eq!(status_after(&failed, &answer), None, "{of:?}");
        assert_eq!(status_after(&failed, &out), None, "{of:?}");
    }
    let failed = record(CLAUDE_SIGN_IN, AccountStatus::Failed);
    assert_eq!(status_after(&failed, &answer), Some(AccountStatus::Ready));
    assert_eq!(status_after(&failed, &out), Some(AccountStatus::SignedOut));
}

#[test]
fn failed_is_judged_by_kind_and_provider() {
    for of in CLAUDE_KEYS.into_iter().chain(CODEX) {
        let failed = record(of, AccountStatus::Failed);
        assert_eq!(
            judged(&failed, false).map_err(Refusal::reason),
            Err("account_turn_failed"),
            "{of:?}"
        );
        assert_eq!(judged(&failed, true), Ok(()), "{of:?}");
    }
    for try_again in [false, true] {
        assert_eq!(
            judged(&record(CLAUDE_SIGN_IN, AccountStatus::Failed), try_again),
            Err(Refusal::Failed)
        );
    }
}

#[test]
fn outside_the_order_a_sign_in_comes_first_then_keys_by_identity_and_the_order_wins() {
    let me = MachineId::random();
    let held = |org: &str, name: &str, kind| AccountRecord {
        owner: me,
        identity: IdentityKey::new(org, name),
        ..record((Provider::Claude, kind), AccountStatus::Ready)
    };
    let one = held("key", "1", AccountKind::Endpoint);
    let two = held("key", "2", AccountKind::ApiKey);
    let sign_in = held("zeta", "z@example.com", AccountKind::Subscription);
    let mut settings = SharedSettings::default();
    let first = |records: &[&AccountRecord], settings: &SharedSettings| {
        let records: Vec<AccountRecord> = records.iter().map(|r| (*r).clone()).collect();
        chosen(&records, settings, me, Provider::Claude, None).map(|record| record.id)
    };

    assert_eq!(first(&[&two, &one, &sign_in], &settings), Some(sign_in.id));
    assert_eq!(first(&[&sign_in, &one, &two], &settings), Some(sign_in.id));
    assert_eq!(first(&[&two, &one], &settings), Some(one.id));

    settings
        .accounts
        .providers
        .entry(Provider::Claude)
        .or_default()
        .order = vec![two.identity.clone(), sign_in.identity.clone()];
    assert_eq!(first(&[&sign_in, &one, &two], &settings), Some(two.id));
}
