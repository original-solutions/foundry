use foundry_proto::factory::{
    AccountKind, AccountRecord, AccountStatus, FactoryBody, IdentityKey, Provider,
};
use foundry_proto::ids::AccountId;

use super::at_limit_from_its_hooks::{held, served};
use super::codex_hooks::STOP;
use super::codex_sessions::{SCRIPT, STATUS_FILE};
use super::key_accounts::{KEPT_OUT, command, repeating, turn_told};
use super::resume_on_its_account::{asked, bound, refused, replacement, resumed, settled};
use super::start_on_an_account::{Held, account, chosen, held_login, key, seen};
use super::*;
use crate::accounts::{Hidden, Keys, NewKey, key_name, url_name};
use crate::test_log::Logged;

const GATEWAY: &str = "http://127.0.0.1:9/gateway";
const URL: &str = "https://endpoint-marker-7d20.example/v1";
const KINDS: [AccountKind; 3] = [
    AccountKind::Subscription,
    AccountKind::ApiKey,
    AccountKind::Endpoint,
];

pub(super) fn held_codex(f: &mut Fixture, gateway: Option<&str>) -> Held {
    let held = held_login(f, gateway);
    let codex = f.data.path().join("codex.sh");
    std::fs::write(
        &codex,
        format!(
            "#!/bin/sh\n\
                 case \"$*\" in *\"login status\") echo \"$CODEX_HOME\" >> '{asked}' ;; esac\n\
                 exec '{agent}' codex --script '{script}' \"$@\"\n",
            asked = held.asked.display(),
            agent = fake_agent().display(),
            script = f.data.path().join("script.yaml").display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o755)).unwrap();
    f.sessions
        .login()
        .set_codex(vec![codex.to_string_lossy().into_owned()]);
    held
}

pub(super) fn codex(
    f: &Fixture,
    email: &str,
    kind: AccountKind,
    status: AccountStatus,
) -> AccountRecord {
    let record = if kind == AccountKind::Subscription {
        let record = account(f, email, status);
        let home = Path::new(&record.directory);
        std::fs::rename(home.join("status.json"), home.join(STATUS_FILE)).unwrap();
        record
    } else {
        key(f, kind, status)
    };
    let record = AccountRecord {
        provider: Provider::Codex,
        email: email.into(),
        ..record
    };
    if kind == AccountKind::Endpoint {
        f.secrets.set(&url_name(record.id), URL).unwrap();
    }
    f.store
        .lock()
        .unwrap()
        .write_own_factory(f.me, FactoryBody::Account(record.clone()))
        .unwrap();
    record
}

fn change(f: &Fixture, change: impl FnOnce(&mut foundry_proto::settings::ProviderAccounts)) {
    let mut store = f.store.lock().unwrap();
    let mut settings = store.settings().unwrap();
    settings.seq += 1;
    change(
        settings
            .accounts
            .providers
            .entry(Provider::Codex)
            .or_default(),
    );
    store.apply_settings(settings).unwrap();
}

pub(super) fn put_first(f: &Fixture, record: &AccountRecord) {
    change(f, |held| held.order = vec![record.identity.clone()]);
}

fn bar(f: &Fixture, record: &AccountRecord, removed: bool) {
    change(f, |held| {
        if removed {
            held.removed.insert(record.identity.clone());
        } else {
            held.disabled.insert(record.identity.clone());
        }
    });
}

pub(super) fn on_codex(pick: Option<&AccountRecord>) -> StartChoice {
    StartChoice {
        provider: Provider::Codex,
        account: pick.map(|record| record.identity.clone()),
        ..StartChoice::default()
    }
}

pub(super) async fn runs_on(f: &Fixture, choice: StartChoice, record: &AccountRecord) -> SessionId {
    let id = chosen(f, choice).await.unwrap();
    let body = f.record(id).unwrap().body;
    assert_eq!(body.provider, Provider::Codex);
    assert_eq!(body.account, bound(&record.identity, &record.directory));
    id
}

pub(super) async fn refusal(f: &Fixture, choice: StartChoice) -> (&'static str, String) {
    let before = session_records(&f.store, f.me);
    let error = chosen(f, choice).await.unwrap_err();
    let SessionError::Account { reason, said } = error else {
        panic!("{error:?}");
    };
    assert_eq!(session_records(&f.store, f.me), before);
    (reason, said)
}

fn sign_out(record: &AccountRecord) {
    std::fs::remove_file(Path::new(&record.directory).join(STATUS_FILE)).unwrap();
}

fn settled_on(f: &Fixture, record: &AccountRecord) -> SessionId {
    let id = settled(f, bound(&record.identity, &record.directory));
    let mut store = f.store.lock().unwrap();
    let mut body = store.session(id).unwrap().unwrap().body;
    body.provider = Provider::Codex;
    store
        .write_own(|version| {
            AnyRecord::Session(Record {
                owner: f.me,
                version,
                deleted: false,
                body,
            })
        })
        .unwrap();
    id
}

fn profile(f: &Fixture, id: SessionId) -> String {
    let directory = f.record(id).unwrap().body.account.unwrap().directory;
    std::fs::read_to_string(Path::new(&directory).join(format!("foundry-{id}.config.toml")))
        .unwrap()
}

#[tokio::test]
async fn a_gateway_serves_a_claude_start_and_never_a_codex_start_on_the_same_machine() {
    let either_agent = SCRIPT.replace("- first_prompt\n", "");
    let mut f = Fixture::new(&either_agent).await;
    held_codex(&mut f, Some(GATEWAY));
    account(&f, "a@example.com", AccountStatus::Ready);
    let record = codex(
        &f,
        "a@example.com",
        AccountKind::Subscription,
        AccountStatus::Ready,
    );

    let claude = chosen(&f, StartChoice::default()).await.unwrap();
    let id = runs_on(&f, on_codex(None), &record).await;

    assert_eq!(f.record(claude).unwrap().body.provider, Provider::Claude);
    assert_eq!(f.record(claude).unwrap().body.account, None);
    let on_gateway = seen(&f, claude).await;
    assert!(
        on_gateway.contains(&format!("ANTHROPIC_BASE_URL={GATEWAY}")),
        "{on_gateway}"
    );
    let on_account = seen(&f, id).await;
    assert!(
        on_account.contains("ANTHROPIC_BASE_URL unset"),
        "{on_account}"
    );
    assert!(
        on_account.contains(&format!("CODEX_HOME={}", record.directory)),
        "{on_account}"
    );
    let given = std::fs::read_to_string(f.given_file(id)).unwrap_or_default();
    assert!(!given.contains(&f.key), "{given}");
}

#[tokio::test]
async fn a_gateway_does_not_stand_in_for_a_missing_codex_account() {
    let mut f = Fixture::new(SCRIPT).await;
    held_codex(&mut f, Some(GATEWAY));

    let (reason, said) = refusal(&f, on_codex(None)).await;

    assert_eq!(reason, "no_account");
    assert_eq!(said, "No Codex account is on this machine.");
}

#[tokio::test]
async fn with_only_claude_accounts_a_codex_start_says_no_codex_account_is_on_the_machine() {
    let mut f = Fixture::new(SCRIPT).await;
    let held = held_codex(&mut f, None);
    std::fs::write(
        held.default.join("status.json"),
        super::start_on_an_account::signed_in("d@example.com"),
    )
    .unwrap();
    let claude = account(&f, "a@example.com", AccountStatus::Ready);

    for pick in [None, Some(&claude)] {
        let (reason, said) = refusal(&f, on_codex(pick)).await;

        assert_eq!(reason, "no_account");
        assert_eq!(said, "No Codex account is on this machine.");
    }
}

#[tokio::test]
async fn the_picked_account_wins_over_the_first_in_the_order_for_every_kind() {
    for kind in KINDS {
        let mut f = Fixture::new(SCRIPT).await;
        held_codex(&mut f, None);
        let first = codex(
            &f,
            "first@example.com",
            AccountKind::Subscription,
            AccountStatus::Ready,
        );
        let picked = codex(&f, "picked", kind, AccountStatus::Ready);
        put_first(&f, &first);

        runs_on(&f, on_codex(Some(&picked)), &picked).await;
    }
}

#[tokio::test]
async fn the_first_in_the_codex_order_wins_and_a_sign_in_wins_when_none_is_in_it() {
    let mut f = Fixture::new(SCRIPT).await;
    held_codex(&mut f, None);
    let by_key = codex(&f, "Key", AccountKind::ApiKey, AccountStatus::Ready);
    let signed = codex(
        &f,
        "s@example.com",
        AccountKind::Subscription,
        AccountStatus::Ready,
    );

    runs_on(&f, on_codex(None), &signed).await;
    put_first(&f, &by_key);
    runs_on(&f, on_codex(None), &by_key).await;
}

#[tokio::test]
async fn an_account_that_is_not_ready_refuses_the_start_and_the_next_is_not_used() {
    for (status, reason) in [
        (AccountStatus::Ready, "account_signed_out"),
        (AccountStatus::AtLimit, "account_at_limit"),
        (AccountStatus::Failed, "account_turn_failed"),
    ] {
        let mut f = Fixture::new(SCRIPT).await;
        held_codex(&mut f, None);
        let kind = if status == AccountStatus::Failed {
            AccountKind::ApiKey
        } else {
            AccountKind::Subscription
        };
        let first = codex(&f, "first@example.com", kind, status);
        let next = codex(
            &f,
            "next@example.com",
            AccountKind::Subscription,
            AccountStatus::Ready,
        );
        put_first(&f, &first);
        if status == AccountStatus::Ready {
            sign_out(&first);
        }

        for pick in [None, Some(&first)] {
            let (said_reason, said) = refusal(&f, on_codex(pick)).await;

            assert_eq!(said_reason, reason);
            assert!(said.contains("first@example.com"), "{said}");
            assert!(!said.contains(&next.email), "{said}");
        }
    }
}

#[tokio::test]
async fn try_again_starts_on_an_account_at_its_limit_or_failed() {
    for (kind, status) in [
        (AccountKind::Subscription, AccountStatus::AtLimit),
        (AccountKind::ApiKey, AccountStatus::AtLimit),
        (AccountKind::ApiKey, AccountStatus::Failed),
    ] {
        let mut f = Fixture::new(SCRIPT).await;
        held_codex(&mut f, None);
        let record = codex(&f, "a@example.com", kind, status);
        let choice = StartChoice {
            try_again: true,
            ..on_codex(None)
        };

        runs_on(&f, choice, &record).await;
    }
}

#[tokio::test]
async fn only_a_subscription_is_asked_for_its_sign_in() {
    for kind in KINDS {
        let mut f = Fixture::new(SCRIPT).await;
        let held = held_codex(&mut f, None);
        let record = codex(&f, "a@example.com", kind, AccountStatus::Ready);

        runs_on(&f, on_codex(None), &record).await;
        let old = settled_on(&f, &record);
        resumed(&f, old).await.unwrap();

        let times = asked(&held)
            .lines()
            .filter(|line| *line == record.directory)
            .count();
        let expected = if kind == AccountKind::Subscription {
            2
        } else {
            0
        };
        assert_eq!(times, expected, "{kind:?}");
    }
}

#[tokio::test]
async fn a_picked_endpoint_runs_on_its_key_and_url_and_its_url_is_in_no_record_or_answer() {
    let mut f = Fixture::new(SCRIPT).await;
    held_codex(&mut f, None);
    let record = codex(&f, "Own", AccountKind::Endpoint, AccountStatus::Ready);
    codex(
        &f,
        "s@example.com",
        AccountKind::Subscription,
        AccountStatus::Ready,
    );

    let id = runs_on(&f, on_codex(Some(&record)), &record).await;

    let seen = seen(&f, id).await;
    assert!(seen.contains("FOUNDRY_PROVIDER_KEY=a-stored-key"), "{seen}");
    let table: toml::Table = profile(&f, id).parse().unwrap();
    assert_eq!(
        table["model_providers"]["foundry"]["base_url"].as_str(),
        Some(URL)
    );
    let mut told = vec![serde_json::to_string(&f.record(id).unwrap()).unwrap()];
    for removed in [false, true] {
        bar(&f, &record, removed);
        let (reason, said) = refusal(&f, on_codex(Some(&record))).await;
        assert_eq!(reason, "no_account");
        told.push(said);
    }
    let store = f.store.lock().unwrap();
    told.push(format!("{:?}", store.since(f.me, 0).unwrap()));
    told.push(format!(
        "{:?} {:?}",
        store.accounts().unwrap(),
        store.settings().unwrap()
    ));
    for text in told {
        assert!(!text.contains(URL), "{text}");
    }
}

#[tokio::test]
async fn an_endpoint_whose_url_is_gone_is_refused_and_never_sent_elsewhere() {
    let mut f = Fixture::new(SCRIPT).await;
    held_codex(&mut f, None);
    let record = codex(&f, "Own", AccountKind::Endpoint, AccountStatus::Ready);
    let old = settled_on(&f, &record);
    f.inner.remove(&url_name(record.id)).unwrap();

    let (reason, said) = refusal(&f, on_codex(None)).await;

    assert_eq!(reason, "account_removed");
    assert!(said.contains("Own"), "{said}");
    assert_eq!(refused(&f, old).await.0, "account_removed");
}

#[tokio::test]
async fn a_resume_stays_on_its_account_beside_a_first_account_and_a_gateway() {
    for kind in KINDS {
        for gateway in [None, Some(GATEWAY)] {
            let mut f = Fixture::new(SCRIPT).await;
            held_codex(&mut f, gateway);
            let record = codex(&f, "a@example.com", kind, AccountStatus::Ready);
            let first = codex(
                &f,
                "first@example.com",
                AccountKind::Subscription,
                AccountStatus::Ready,
            );
            put_first(&f, &first);
            let old = settled_on(&f, &record);

            resumed(&f, old).await.unwrap();

            let new = replacement(&f, old).unwrap().body;
            assert_eq!(new.provider, Provider::Codex, "{kind:?}");
            assert_eq!(
                new.account,
                bound(&record.identity, &record.directory),
                "{kind:?}"
            );
            let seen = seen(&f, new.id).await;
            assert!(
                seen.contains(&format!("CODEX_HOME={}", record.directory)),
                "{seen}"
            );
            assert!(seen.contains("ANTHROPIC_BASE_URL unset"), "{seen}");
            assert!(seen.contains("ARG=resume"), "{seen}");
            assert!(seen.contains("ARG=conv-a"), "{seen}");
            let held = if kind == AccountKind::Subscription {
                "FOUNDRY_PROVIDER_KEY unset"
            } else {
                "FOUNDRY_PROVIDER_KEY=a-stored-key"
            };
            assert!(seen.contains(held), "{kind:?} {seen}");
            assert_eq!(
                profile(&f, new.id).contains(URL),
                kind == AccountKind::Endpoint
            );
        }
    }
}

#[tokio::test]
async fn a_resume_is_refused_when_its_account_is_disabled_removed_or_its_folder_is_gone() {
    for kind in KINDS {
        for reason in ["account_disabled", "account_removed", "account_gone"] {
            let mut f = Fixture::new(SCRIPT).await;
            held_codex(&mut f, Some(GATEWAY));
            let record = codex(&f, "a@example.com", kind, AccountStatus::Ready);
            codex(
                &f,
                "next@example.com",
                AccountKind::Subscription,
                AccountStatus::Ready,
            );
            let old = settled_on(&f, &record);
            match reason {
                "account_gone" => std::fs::remove_dir_all(&record.directory).unwrap(),
                _ => bar(&f, &record, reason == "account_removed"),
            }

            let (said_reason, said) = refused(&f, old).await;

            assert_eq!(said_reason, reason, "{kind:?}");
            assert!(said.contains("a@example.com"), "{kind:?} {said}");
        }
    }
}

#[tokio::test]
async fn a_resume_is_not_refused_when_its_account_is_failed() {
    for kind in KINDS {
        let mut f = Fixture::new(SCRIPT).await;
        held_codex(&mut f, None);
        let record = codex(&f, "a@example.com", kind, AccountStatus::Failed);
        let old = settled_on(&f, &record);

        let outcome = resumed(&f, old).await;

        assert!(outcome.is_ok(), "{kind:?} {outcome:?}");
        assert!(replacement(&f, old).is_some(), "{kind:?}");
    }
}

#[tokio::test]
async fn a_claude_bar_on_the_same_identity_does_not_bar_a_codex_session() {
    let mut f = Fixture::new(SCRIPT).await;
    held_codex(&mut f, None);
    let record = codex(
        &f,
        "a@example.com",
        AccountKind::Subscription,
        AccountStatus::Ready,
    );
    super::resume_on_its_account::bar(&f, &record.identity, false);
    let old = settled_on(&f, &record);

    runs_on(&f, on_codex(Some(&record)), &record).await;
    assert!(resumed(&f, old).await.is_ok());
}

#[tokio::test]
async fn a_completed_codex_turn_clears_its_key_and_no_claude_account_of_its_identity() {
    let mut f = Fixture::new(SCRIPT).await;
    held_codex(&mut f, None);
    served(&mut f).await;
    let key = codex(&f, "Work key", AccountKind::ApiKey, AccountStatus::Failed);
    let claude = AccountRecord {
        id: AccountId::random(),
        provider: Provider::Claude,
        status: AccountStatus::AtLimit,
        ..key.clone()
    };
    f.store
        .lock()
        .unwrap()
        .write_own_factory(f.me, FactoryBody::Account(claude.clone()))
        .unwrap();
    let choice = StartChoice {
        try_again: true,
        ..on_codex(Some(&key))
    };
    let id = runs_on(&f, choice, &key).await;
    f.until_state(id, SessionState::Idle).await;
    assert_eq!(held(&f, &key).status, AccountStatus::Failed);

    assert_eq!(post(f.url(id), Some(f.token(id)), STOP).await, 204);

    assert_eq!(held(&f, &key).status, AccountStatus::Ready);
    assert_eq!(held(&f, &claude), claude);
}

#[tokio::test]
async fn a_start_on_a_provider_this_build_does_not_know_runs_nothing() {
    let mut f = Fixture::new(SCRIPT).await;
    held_codex(&mut f, None);
    account(&f, "a@example.com", AccountStatus::Ready);
    let choice = StartChoice {
        provider: Provider::Unknown,
        ..StartChoice::default()
    };

    let error = chosen(&f, choice).await.unwrap_err();

    assert!(matches!(error, SessionError::Refused(_)), "{error:?}");
    assert_eq!(session_records(&f.store, f.me), 0);
}

#[tokio::test]
async fn a_codex_key_stored_used_and_removed_is_in_no_log_record_answer_trail_or_profile() {
    let logged = Logged::everywhere();
    let mut f = Fixture::new(&repeating(KEPT_OUT)).await;
    held_codex(&mut f, None);
    let keys = Arc::new(Keys::new(
        f.me,
        f.data.path(),
        f.store.clone(),
        f.secrets.clone(),
        crate::coordinator::codex_behind,
    ));
    f.sessions.login().set_keys(keys.clone());
    served(&mut f).await;
    let record = keys
        .add(NewKey {
            provider: Provider::Codex,
            identity: IdentityKey::new("key", "3d0c7b1e-52a4-4f0e-8a56-6f0b7c9d2e18"),
            label: "Work key".into(),
            key: Hidden::new(KEPT_OUT.to_owned()),
            url: Some(Hidden::new(URL.to_owned())),
        })
        .await
        .unwrap();
    assert_eq!(record.kind, AccountKind::Endpoint);
    assert_eq!(record.status, AccountStatus::Ready);

    let id = runs_on(&f, on_codex(Some(&record)), &record).await;
    f.until_state(id, SessionState::Idle).await;
    let run = profile(&f, id);
    assert!(run.contains(URL), "{run}");
    let mut told = vec![
        serde_json::to_string(&record).unwrap(),
        serde_json::to_string(&f.record(id).unwrap()).unwrap(),
        command(&f, id),
        turn_told(&f, id, "first").await,
    ];

    bar(&f, &record, true);
    f.sessions.login().removals().await;
    for name in [key_name(record.id), url_name(record.id)] {
        assert_eq!(f.inner.get(&name).unwrap(), None, "{name}");
    }
    told.push(turn_told(&f, id, "second").await);
    let old = settled_on(&f, &record);
    told.push(refused(&f, old).await.1);
    told.push(refusal(&f, on_codex(Some(&record))).await.1);
    {
        let store = f.store.lock().unwrap();
        told.push(format!("{:?}", store.since(f.me, 0).unwrap()));
        told.push(format!(
            "{:?} {:?}",
            store.accounts().unwrap(),
            store.settings().unwrap()
        ));
    }
    told.push(logged.text());
    for text in told {
        assert!(!text.contains(KEPT_OUT), "{text}");
        assert!(!text.contains(URL), "{text}");
    }
    assert!(!run.contains(KEPT_OUT), "{run}");
}
