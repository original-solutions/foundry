use std::os::unix::fs::PermissionsExt as _;

use foundry_proto::factory::{AccountKind, AccountStatus, Plan, Provider};
use foundry_proto::ids::AccountId;

use super::*;
use crate::sessions::account_choice::Login;

const NOT_LOGGED_IN: &str = "Claude Code's default login on this machine, the one `claude auth login` makes for the user foundryd runs as, is not logged in";
const UNCHECKED: &str = "Claude Code's default login on this machine, the one `claude auth login` makes for the user foundryd runs as, could not be checked; see the daemon log";

fn fleet(world: &World) -> Fleet {
    Fleet {
        me: world.me,
        accounts: Vec::new(),
        records: Vec::new(),
        settings: world.settings.clone(),
        online: BTreeSet::from([world.me]),
    }
}

async fn items_after(world: &World, answering: &str) -> Vec<Item> {
    login_after(answering).await.items(&fleet(world))
}

#[test]
fn the_kind_is_named_claude_logged_out_in_ids_and_on_the_wire() {
    let world = World::new();
    let item = fleet(&world).item(
        Kind::ClaudeLoggedOut,
        world.me,
        world.me,
        "what".into(),
        "todo".into(),
    );

    assert_eq!(Kind::ClaudeLoggedOut.to_string(), "claude_logged_out");
    assert_eq!(item.id, format!("claude_logged_out:{}", world.me));
    assert_eq!(
        serde_json::to_value(&item).unwrap()["kind"],
        "claude_logged_out"
    );
}

#[tokio::test]
async fn a_logged_out_machine_lists_one_item_about_itself_naming_its_default_login() {
    let world = World::new();

    let items = items_after(&world, "printf '{\"loggedIn\": false}'; exit 1").await;

    assert_eq!(items.len(), 1, "{items:?}");
    let item = &items[0];
    assert_eq!(item.kind, Kind::ClaudeLoggedOut);
    assert_eq!(item.id, format!("claude_logged_out:{}", world.me));
    assert_eq!(item.machine, world.me);
    assert_eq!(item.what, NOT_LOGGED_IN);
    assert!(
        item.todo
            .contains("Run `claude auth login` on this machine as the user foundryd runs as"),
        "{}",
        item.todo
    );
    assert!(!item.retryable);
    assert_eq!(item.terminal, None);
}

#[tokio::test]
async fn an_answer_that_cannot_be_read_lists_the_default_login_could_not_be_checked() {
    let world = World::new();

    let items = items_after(&world, "printf 'not json'").await;

    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].kind, Kind::ClaudeLoggedOut);
    assert_eq!(items[0].what, UNCHECKED);
    assert!(!items[0].retryable);
    let logged_out = items_after(&world, "printf '{\"loggedIn\": false}'").await;
    assert_ne!(items[0].todo, logged_out[0].todo);
}

#[tokio::test]
async fn neither_item_says_sessions_cannot_start_while_a_start_still_refuses_with_it() {
    let world = World::new();

    for answering in [
        "printf '{\"loggedIn\": false}'; exit 1",
        "printf 'not json'",
    ] {
        let items = items_after(&world, answering).await;
        assert_eq!(items.len(), 1, "{items:?}");
        assert!(
            !items[0].what.contains("sessions cannot start"),
            "{}",
            items[0].what
        );
        assert!(items[0].what.contains("default login"), "{}", items[0].what);
    }
    for out in [
        crate::claude_auth::LoggedOut::NotLoggedIn,
        crate::claude_auth::LoggedOut::Unchecked,
    ] {
        assert!(
            out.said().starts_with("sessions cannot start: "),
            "{}",
            out.said()
        );
    }
}

#[tokio::test]
async fn a_logged_in_machine_lists_none() {
    let items = items_after(&World::new(), "printf '{\"loggedIn\": true}'").await;
    assert_eq!(items, Vec::new());
}

fn account(me: MachineId, email: &str) -> AccountRecord {
    AccountRecord {
        kind: AccountKind::Subscription,
        id: AccountId::random(),
        owner: me,
        provider: Provider::Claude,
        identity: IdentityKey::new("org", email),
        email: email.into(),
        plan: Plan::default(),
        directory: format!("/accounts/{email}"),
        default_login: false,
        status: AccountStatus::Ready,
        at_limit: None,
        removed: false,
    }
}

const OUT: &str = "printf '{\"loggedIn\": false}'; exit 1";
const UNREAD: &str = "printf 'not json'";

async fn login_after(answering: &str) -> Login {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("claude");
    std::fs::write(&script, format!("#!/bin/sh\n{answering}\n")).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let login = Login::new(vec![script.to_string_lossy().into_owned()], None);
    let _ = login.check().await;
    login
}

async fn listed_with(
    answering: &str,
    change: impl FnOnce(MachineId, &mut Fleet, AccountRecord),
) -> bool {
    let world = World::new();
    let mut fleet = fleet(&world);
    change(world.me, &mut fleet, account(world.me, "me@example.com"));
    !login_after(answering).await.items(&fleet).is_empty()
}

#[tokio::test]
async fn a_machine_whose_starts_run_on_another_signed_in_account_lists_none() {
    for answering in [OUT, UNREAD] {
        for status in [AccountStatus::Ready, AccountStatus::AtLimit] {
            let listed = listed_with(answering, |_, fleet, account| {
                fleet.accounts = vec![AccountRecord { status, ..account }];
            });
            assert!(!listed.await, "{answering} {status:?}");
        }
    }
}

#[tokio::test]
async fn the_item_says_the_machine_has_no_account_only_when_none_but_the_default_is_listed() {
    type Change = fn(&mut Fleet, AccountRecord);
    let signed_out = |account| AccountRecord {
        status: AccountStatus::SignedOut,
        ..account
    };
    let world = World::new();
    let cases: [(&str, &str, Change, Option<bool>); 9] = [
        ("none", OUT, |_, _| {}, Some(true)),
        ("none, unchecked", UNREAD, |_, _| {}, None),
        (
            "the default login",
            OUT,
            |fleet, account| {
                let default_login = true;
                fleet.accounts = vec![AccountRecord {
                    default_login,
                    ..account
                }];
            },
            Some(true),
        ),
        (
            "another account",
            OUT,
            |fleet, account| fleet.accounts = vec![account],
            None,
        ),
        (
            "a disabled account",
            OUT,
            |fleet, account| {
                let held = fleet.settings.accounts.providers.entry(Provider::Claude);
                held.or_default().disabled.insert(account.identity.clone());
                fleet.accounts = vec![account];
            },
            None,
        ),
        (
            "the default login, disabled",
            OUT,
            |fleet, account| {
                let held = fleet.settings.accounts.providers.entry(Provider::Claude);
                held.or_default().disabled.insert(account.identity.clone());
                let default_login = true;
                fleet.accounts = vec![AccountRecord {
                    default_login,
                    ..account
                }];
            },
            None,
        ),
        (
            "a removed account",
            OUT,
            |fleet, account| {
                let held = fleet.settings.accounts.providers.entry(Provider::Claude);
                held.or_default().removed.insert(account.identity.clone());
                fleet.accounts = vec![account];
            },
            Some(true),
        ),
        (
            "another machine's",
            OUT,
            |fleet, account| {
                let owner = MachineId::random();
                fleet.accounts = vec![AccountRecord { owner, ..account }];
            },
            Some(true),
        ),
        (
            "a Codex account",
            OUT,
            |fleet, account| {
                let provider = Provider::Codex;
                fleet.accounts = vec![AccountRecord {
                    provider,
                    ..account
                }];
            },
            Some(true),
        ),
    ];
    for (name, answering, change, expected) in cases {
        let mut fleet = fleet(&world);
        change(&mut fleet, signed_out(account(world.me, "me@example.com")));
        let items = login_after(answering).await.items(&fleet);
        let item = serde_json::to_value(&items[0]).unwrap();
        let says = item.get("no_account").and_then(serde_json::Value::as_bool);
        assert_eq!(says, expected, "{name}");
    }
}

#[tokio::test]
async fn an_account_a_start_would_not_run_on_leaves_the_item() {
    type Change = fn(MachineId, &mut Fleet, AccountRecord);
    let cases: [(&str, Change); 8] = [
        ("failed", |_, fleet, account| {
            let status = AccountStatus::Failed;
            fleet.accounts = vec![AccountRecord { status, ..account }];
        }),
        (
            "in a status this build does not know",
            |_, fleet, account| {
                let status = AccountStatus::Unknown;
                fleet.accounts = vec![AccountRecord { status, ..account }];
            },
        ),
        ("signed out", |_, fleet, account| {
            let status = AccountStatus::SignedOut;
            fleet.accounts = vec![AccountRecord { status, ..account }];
        }),
        ("removed", |_, fleet, account| {
            let removed = true;
            fleet.accounts = vec![AccountRecord { removed, ..account }];
        }),
        ("another machine's", |_, fleet, account| {
            let owner = MachineId::random();
            fleet.accounts = vec![AccountRecord { owner, ..account }];
        }),
        ("another provider's", |_, fleet, account| {
            let provider = Provider::Codex;
            fleet.accounts = vec![AccountRecord {
                provider,
                ..account
            }];
        }),
        ("disabled", |_, fleet, account| {
            let held = fleet.settings.accounts.providers.entry(Provider::Claude);
            held.or_default().disabled.insert(account.identity.clone());
            fleet.accounts = vec![account];
        }),
        ("behind a signed-out first choice", |me, fleet, second| {
            let first = AccountRecord {
                status: AccountStatus::SignedOut,
                default_login: true,
                ..self::account(me, "first@example.com")
            };
            let held = fleet.settings.accounts.providers.entry(Provider::Claude);
            held.or_default().order = vec![first.identity.clone(), second.identity.clone()];
            fleet.accounts = vec![first, second];
        }),
    ];
    for (name, change) in cases {
        assert!(listed_with(OUT, change).await, "{name}");
    }
}

#[tokio::test]
async fn the_default_login_itself_does_not_hide_that_it_could_not_be_checked() {
    assert!(
        listed_with(UNREAD, |_, fleet, account| {
            let default_login = true;
            fleet.accounts = vec![AccountRecord {
                default_login,
                ..account
            }];
        })
        .await
    );
}

#[tokio::test]
async fn an_unordered_api_key_hides_a_logged_out_default_and_not_an_unchecked_one() {
    for (answering, stays) in [(OUT, false), (UNREAD, true)] {
        let listed = listed_with(answering, |_, fleet, account| {
            let kind = AccountKind::ApiKey;
            fleet.accounts = vec![AccountRecord { kind, ..account }];
        });
        assert_eq!(listed.await, stays, "{answering}");
    }
}

#[tokio::test]
async fn the_list_drops_the_item_once_an_account_is_written_to_the_store() {
    let served = Served::new(|_, _| {}).await;
    let source: Arc<dyn Source> = Arc::new(login_after(OUT).await);
    let coordinator = Arc::new(Coordinator::new(
        served.me,
        served.store.clone(),
        served.peers.clone(),
    ));
    let attention = Attention::new(
        served.me,
        served.store.clone(),
        served.peers.clone(),
        coordinator,
    )
    .with_source(source.clone());
    let kinds = async || {
        let items = attention.items().await.unwrap();
        items.iter().map(|item| item.kind).collect::<Vec<_>>()
    };
    assert!(kinds().await.contains(&Kind::ClaudeLoggedOut));

    served
        .store
        .lock()
        .unwrap()
        .write_own_factory(
            served.me,
            FactoryBody::Account(account(served.me, "me@example.com")),
        )
        .unwrap();

    assert!(!kinds().await.contains(&Kind::ClaudeLoggedOut));

    let mut held = lock(&attention.held);
    let revision = held.snap.as_ref().unwrap().revision;
    let joined = BTreeSet::from([served.me, MachineId::random()]);
    let hit = attention.cached(&mut held, revision, &joined).unwrap();
    assert_eq!(hit.fleet.online, joined);
    assert_eq!(source.items(&hit.fleet), Vec::new());
}

#[test]
fn nothing_is_listed_before_the_first_check() {
    let login = Login::new(vec!["false".into()], None);
    assert_eq!(login.items(&fleet(&World::new())), Vec::new());
}

#[tokio::test]
async fn the_default_login_is_pending_until_its_first_check_answers() {
    let login = Login::new(vec!["false".into()], None);
    assert!(login.pending());

    assert!(!login_after("printf '{\"loggedIn\": true}'").await.pending());
    assert!(!login_after("printf 'not json'").await.pending());
}

#[tokio::test]
async fn a_gateway_machine_has_no_login_check_pending() {
    let login = Login::new(vec!["false".into()], Some("http://gateway".into()));
    login.round().await;
    assert!(!login.pending());
}

#[tokio::test]
async fn the_list_says_a_first_login_check_is_pending_and_leaves_it_out_after() {
    let served = Served::new(|_, _| {}).await;
    let listed = async |login: Login| {
        let coordinator = Arc::new(Coordinator::new(
            served.me,
            served.store.clone(),
            served.peers.clone(),
        ));
        let attention = Attention::new(
            served.me,
            served.store.clone(),
            served.peers.clone(),
            coordinator,
        )
        .with_source(Arc::new(login));
        serde_json::to_value(attention.listed().await.unwrap()).unwrap()
    };

    let before = listed(Login::new(vec!["false".into()], None)).await;
    assert_eq!(before["login_pending"], true);

    let after = listed(login_after("printf '{\"loggedIn\": true}'").await).await;
    assert_eq!(after.get("login_pending"), None);
}
