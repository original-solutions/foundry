use foundry_proto::factory::{AccountKind, AccountRecord, AccountStatus, IdentityKey, Provider};
use foundry_proto::settings::ProviderAccounts;

use crate::secrets::GATEWAY_URL;

use super::start_on_an_account::{Held, ORG, SCRIPT, chosen, held_login, key, seen, signed_in};
use super::*;

const KINDS: [AccountKind; 2] = [AccountKind::ApiKey, AccountKind::Endpoint];

fn default_answers(held: &Held, text: &str) {
    std::fs::write(held.default.join("status.json"), text).unwrap();
}

fn checks(held: &Held) -> String {
    std::fs::read_to_string(&held.asked).unwrap_or_default()
}

fn only_the_default_asked(held: &Held) {
    let checks = checks(held);
    let default = held.default.display().to_string();
    assert!(!checks.is_empty());
    assert!(checks.lines().all(|dir| dir == default), "{checks}");
}

fn changed(f: &Fixture, change: impl FnOnce(&mut ProviderAccounts)) {
    let mut store = f.store.lock().unwrap();
    let mut settings = store.settings().unwrap();
    settings.seq += 1;
    change(
        settings
            .accounts
            .providers
            .entry(Provider::Claude)
            .or_default(),
    );
    store.apply_settings(settings).unwrap();
}

async fn starts_on(f: &Fixture, account: Option<&AccountRecord>) {
    let id = chosen(f, StartChoice::default()).await.unwrap();
    let seen = seen(f, id).await;
    let there = account.map_or_else(
        || "CLAUDE_CONFIG_DIR unset".to_owned(),
        |record| format!("CLAUDE_CONFIG_DIR={}", record.directory),
    );
    assert!(seen.contains(&there), "{there} is not in {seen}");
}

async fn refused(f: &Fixture) -> (&'static str, String) {
    let before = session_records(&f.store, f.me);
    let error = chosen(f, StartChoice::default()).await.unwrap_err();
    assert_eq!(session_records(&f.store, f.me), before);
    match error {
        SessionError::Account { reason, said } => (reason, said),
        other => panic!("not an account refusal: {other}"),
    }
}

#[tokio::test]
async fn an_unpicked_start_asks_for_a_default_login_with_no_record_and_uses_it_not_the_key() {
    let mut f = Fixture::new(SCRIPT).await;
    let held = held_login(&mut f, None);
    key(&f, AccountKind::ApiKey, AccountStatus::Ready);
    default_answers(&held, &signed_in("d@example.com"));

    starts_on(&f, None).await;

    only_the_default_asked(&held);
    let found = f.store.lock().unwrap().accounts().unwrap();
    assert!(
        found
            .iter()
            .any(|record| record.default_login && record.email == "d@example.com"),
        "{found:?}"
    );
}

#[tokio::test]
async fn an_unpicked_start_uses_the_key_when_nobody_is_signed_in_and_checks_no_key() {
    for kind in KINDS {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, None);
        let key = key(&f, kind, AccountStatus::Ready);

        starts_on(&f, Some(&key)).await;

        only_the_default_asked(&held);
    }
}

#[tokio::test]
async fn an_unpicked_start_uses_the_key_when_the_login_it_finds_is_disabled_or_removed() {
    for removed in [false, true] {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, None);
        let key = key(&f, AccountKind::ApiKey, AccountStatus::Ready);
        default_answers(&held, &signed_in("d@example.com"));
        let login = IdentityKey::new(ORG, "d@example.com");
        changed(&f, |accounts| {
            if removed {
                accounts.removed.insert(login);
            } else {
                accounts.disabled.insert(login);
            }
        });

        starts_on(&f, Some(&key)).await;
    }
}

#[tokio::test]
async fn an_unpicked_start_runs_on_a_sign_in_with_no_identity_and_not_on_the_key() {
    let mut f = Fixture::new(SCRIPT).await;
    let held = held_login(&mut f, None);
    key(&f, AccountKind::ApiKey, AccountStatus::Ready);
    default_answers(&held, r#"{"loggedIn":true,"authMethod":"oauth_token"}"#);

    starts_on(&f, None).await;
}

#[tokio::test]
async fn an_unpicked_start_whose_login_check_did_not_run_is_refused_and_not_put_on_the_key() {
    let mut f = Fixture::new(SCRIPT).await;
    let held = held_login(&mut f, None);
    key(&f, AccountKind::ApiKey, AccountStatus::Ready);
    default_answers(&held, "not json");

    assert_eq!(
        refused(&f).await,
        (
            "no_account",
            "No Claude account is signed in on this machine.".to_owned()
        )
    );
    only_the_default_asked(&held);
}

#[tokio::test]
async fn an_unpicked_start_just_after_the_gateway_is_cleared_uses_the_login_not_the_key() {
    let mut f = Fixture::new(SCRIPT).await;
    let held = held_login(&mut f, None);
    key(&f, AccountKind::ApiKey, AccountStatus::Ready);
    default_answers(&held, &signed_in("d@example.com"));
    f.secrets
        .set(GATEWAY_URL, "http://stored.test/gateway")
        .unwrap();
    starts_on(&f, None).await;
    assert_eq!(checks(&held), "");

    f.secrets.set(GATEWAY_URL, "").unwrap();
    starts_on(&f, None).await;

    only_the_default_asked(&held);
}

#[tokio::test]
async fn an_unpicked_start_beside_the_machines_own_login_uses_the_key_once_the_order_does() {
    for key_first in [true, false] {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, None);
        default_answers(&held, &signed_in("d@example.com"));
        let key = if key_first {
            let key = key(&f, AccountKind::ApiKey, AccountStatus::Ready);
            f.sessions.login().round().await;
            key
        } else {
            starts_on(&f, None).await;
            key(&f, AccountKind::ApiKey, AccountStatus::Ready)
        };

        starts_on(&f, None).await;

        changed(&f, |accounts| accounts.order = vec![key.identity.clone()]);
        starts_on(&f, Some(&key)).await;
        assert!(!checks(&held).contains(&key.directory));
    }
}

#[tokio::test]
async fn an_unpicked_start_on_a_failed_key_is_refused_in_the_specs_words() {
    for kind in KINDS {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_login(&mut f, None);
        key(&f, kind, AccountStatus::Failed);

        assert_eq!(
                refused(&f).await,
                (
                    "account_turn_failed",
                    "Team key has completed no turn on this machine since it was added or since the vendor refused it. Try again, or check the account with its vendor.".to_owned()
                )
            );
        only_the_default_asked(&held);
    }
}
