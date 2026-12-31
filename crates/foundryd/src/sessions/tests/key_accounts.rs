use foundry_proto::factory::{
    AccountKind, AccountRecord, AccountStatus, FactoryBody, IdentityKey, Provider,
};

use super::at_limit_from_its_hooks::served;
use super::resume_on_its_account::{asked, bar, bound, refused, replacement, resumed, settled};
use super::start_on_an_account::{SCRIPT, account, chosen, held_login, seen};
use super::*;
use crate::accounts::{Hidden, Keys, NewKey};
use crate::secrets::hide_known;
use crate::test_log::Logged;

const MARKER: &str = "sk-marker-1c9e77d04ab25f38";
const KEYED: &str = "
- hook: {event: SessionStart}
- print_env: CLAUDE_CONFIG_DIR
- print_env: ANTHROPIC_API_KEY
- print_env: ANTHROPIC_AUTH_TOKEN
- print_env: ANTHROPIC_BASE_URL
- print_args
- print_env: DONE_PRINTING
- wait_input
";
const INHERITED: [(&str, &str); 3] = [
    ("ANTHROPIC_API_KEY", "daemon-api-key-value"),
    ("ANTHROPIC_AUTH_TOKEN", "daemon-auth-token-value"),
    ("ANTHROPIC_BASE_URL", "http://127.0.0.1:9/inherited"),
];

fn secret(record: &AccountRecord) -> String {
    format!("provider-key:{}", record.id)
}

fn keyed(f: &Fixture) -> AccountRecord {
    let subscription = account(f, "gone@example.com", AccountStatus::Failed);
    std::fs::remove_file(Path::new(&subscription.directory).join("status.json")).unwrap();
    let record = AccountRecord {
        kind: AccountKind::ApiKey,
        identity: IdentityKey::new("key", "0b6f1a52-7c1d-4b7e-9a3c-2f1f9f0f6a11"),
        email: "Work key".into(),
        ..subscription
    };
    f.store
        .lock()
        .unwrap()
        .write_own_factory(f.me, FactoryBody::Account(record.clone()))
        .unwrap();
    f.secrets.set(&secret(&record), MARKER).unwrap();
    record
}

async fn on_the_key(f: &Fixture, record: &AccountRecord) -> SessionId {
    let old = settled(f, bound(&record.identity, &record.directory));
    resumed(f, old).await.unwrap();
    replacement(f, old).unwrap().body.id
}

pub(super) fn command(f: &Fixture, id: SessionId) -> String {
    let terminal = f.record(id).unwrap().body.terminal.to_string();
    let out = std::process::Command::new("ps")
        .args(["-ax", "-ww", "-o", "args="])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find(|line| line.contains("foundry-holder") && line.contains(&terminal))
        .unwrap()
        .split_once(" -- ")
        .unwrap()
        .1
        .to_owned()
}

fn claude(f: &Fixture) -> String {
    f.data.path().join("claude.sh").display().to_string()
}

#[tokio::test]
async fn a_session_on_a_key_gets_its_key_and_folder_and_no_inherited_credential() {
    let mut f = Fixture::new(KEYED).await;
    let held = held_login(&mut f, None);
    f.sessions.set_inherited(&INHERITED);
    let record = keyed(&f);

    let id = on_the_key(&f, &record).await;

    let shown = seen(&f, id).await;
    for line in [
        format!("CLAUDE_CONFIG_DIR={}", record.directory),
        format!("ANTHROPIC_API_KEY={MARKER}"),
        "ANTHROPIC_AUTH_TOKEN unset".to_owned(),
        "ANTHROPIC_BASE_URL unset".to_owned(),
    ] {
        assert!(shown.contains(&line), "{line} {shown}");
    }
    assert_eq!(
        f.record(id).unwrap().body.account,
        bound(&record.identity, &record.directory)
    );
    assert_eq!(asked(&held), "");
}

#[tokio::test]
async fn a_new_session_put_on_a_key_gets_that_key_and_one_with_no_stored_key_does_not_start() {
    let mut f = Fixture::new(KEYED).await;
    held_login(&mut f, None);
    f.sessions.set_inherited(&INHERITED);
    let record = keyed(&f);
    let choice = || StartChoice {
        try_again: true,
        ..StartChoice::default()
    };

    let id = chosen(&f, choice()).await.unwrap();

    let shown = seen(&f, id).await;
    for line in [
        format!("CLAUDE_CONFIG_DIR={}", record.directory),
        format!("ANTHROPIC_API_KEY={MARKER}"),
        "ANTHROPIC_AUTH_TOKEN unset".to_owned(),
        "ANTHROPIC_BASE_URL unset".to_owned(),
    ] {
        assert!(shown.contains(&line), "{line} {shown}");
    }

    f.inner.remove(&secret(&record)).unwrap();
    let before = session_records(&f.store, f.me);
    let error = chosen(&f, choice()).await.unwrap_err();
    assert!(
        matches!(&error, SessionError::Account { reason, .. } if *reason == "account_removed"),
        "{error:?}"
    );
    assert_eq!(session_records(&f.store, f.me), before);
}

#[tokio::test]
async fn the_command_drops_both_rivals_and_never_holds_the_key() {
    let mut f = Fixture::new(KEYED).await;
    held_login(&mut f, None);
    let record = keyed(&f);

    let id = on_the_key(&f, &record).await;

    let run = command(&f, id);
    let start = format!(
        "/usr/bin/env -u ANTHROPIC_AUTH_TOKEN -u ANTHROPIC_BASE_URL {} ",
        claude(&f)
    );
    assert!(run.starts_with(&start), "{run}");
    assert!(!run.contains(MARKER), "{run}");
    let args: Vec<String> = seen(&f, id)
        .await
        .lines()
        .filter(|line| line.contains("ARG="))
        .map(str::to_owned)
        .collect();
    assert!(!args.is_empty());
    assert!(!args.iter().any(|arg| arg.contains(MARKER)), "{args:?}");
}

#[tokio::test]
async fn the_key_stays_hidden_from_its_given_file_after_it_is_deleted() {
    let mut f = Fixture::new(KEYED).await;
    held_login(&mut f, None);
    f.sessions.set_inherited(&INHERITED);
    let record = keyed(&f);
    let id = on_the_key(&f, &record).await;

    let given: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(f.given_file(id)).unwrap()).unwrap();
    assert!(given.to_string().contains(MARKER), "a key given");
    for (_, value) in INHERITED {
        assert!(!given.to_string().contains(value), "{value}");
    }
    f.inner.remove(&secret(&record)).unwrap();

    assert_eq!(
        hide_known(&format!("said {MARKER} here"), &*f.secrets),
        "said *** here"
    );
}

#[tokio::test]
async fn a_running_session_keeps_its_key_when_the_account_is_removed() {
    let mut f = Fixture::new(KEYED).await;
    held_login(&mut f, None);
    let record = keyed(&f);
    let id = on_the_key(&f, &record).await;

    bar(&f, &record.identity, true);
    f.sessions.login().removals().await;
    f.inner.remove(&secret(&record)).unwrap();

    let shown = seen(&f, id).await;
    assert!(
        shown.contains(&format!("ANTHROPIC_API_KEY={MARKER}")),
        "{shown}"
    );
}

#[tokio::test]
async fn a_key_that_is_gone_disabled_or_removed_starts_no_session() {
    for (what, reason) in [
        ("deleted", "account_removed"),
        ("disabled", "account_disabled"),
        ("removed", "account_removed"),
    ] {
        let mut f = Fixture::new(KEYED).await;
        held_login(&mut f, None);
        f.sessions.set_inherited(&INHERITED);
        let record = keyed(&f);
        let old = settled(&f, bound(&record.identity, &record.directory));
        match what {
            "deleted" => {
                f.inner.remove(&secret(&record)).unwrap();
            }
            _ => bar(&f, &record.identity, what == "removed"),
        }

        let (said_reason, said) = refused(&f, old).await;

        assert_eq!(said_reason, reason, "{what}");
        assert!(said.contains("Work key"), "{what} {said}");
        assert!(!said.contains(MARKER), "{what}");
    }
}

#[tokio::test]
async fn a_subscription_and_a_gateway_session_run_claude_with_no_prefix_and_no_key() {
    for gateway in [None, Some("http://127.0.0.1:9/gateway")] {
        let mut f = Fixture::new(SCRIPT).await;
        held_login(&mut f, gateway);
        let key = keyed(&f);
        account(&f, "a@example.com", AccountStatus::Ready);

        let id = chosen(&f, StartChoice::default()).await.unwrap();

        let run = command(&f, id);
        assert!(run.starts_with(&claude(&f)), "{gateway:?} {run}");
        assert!(!seen(&f, id).await.contains(MARKER), "{gateway:?}");
        let given = std::fs::read_to_string(f.given_file(id)).unwrap_or_default();
        assert!(!given.contains(MARKER), "{gateway:?}");
        assert_ne!(
            f.record(id).unwrap().body.account.map(|held| held.identity),
            Some(key.identity)
        );
    }
}

pub(super) const KEPT_OUT: &str = "kept-out-4f81c27b";

pub(super) fn repeating(marker: &str) -> String {
    let turn = |which: &str| {
        format!(
            "- wait_input
- hook: {{event: UserPromptSubmit, prompt: \"use {marker}\"}}
- hook: {{event: PreToolUse, tool_name: Bash, tool_input: {{command: \"curl {marker}\"}}}}
- hook: {{event: Stop, last_assistant_message: \"{which} {marker}\"}}
"
        )
    };
    format!(
        "- hook: {{event: SessionStart}}\n{}{}- wait_input\n",
        turn("first"),
        turn("second")
    )
}

pub(super) async fn turn_told(f: &Fixture, id: SessionId, which: &str) -> String {
    f.enter(id).await;
    until(&format!("the {which} turn to be told"), || {
        format!("{:?}", f.sessions.briefs().get(&id)).contains(which)
    })
    .await;
    let trail = f.sessions.trail(id).unwrap();
    for told in ["use •••", "curl •••"] {
        assert!(
            trail.iter().any(|mark| mark.text.contains(told)),
            "{which} {told} {trail:?}"
        );
    }
    format!("{:?} {trail:?}", f.sessions.briefs().get(&id))
}

#[tokio::test]
async fn a_key_stored_used_and_removed_is_in_no_log_line_record_answer_trail_or_argument() {
    let logged = Logged::everywhere();
    let mut f = Fixture::new(&repeating(KEPT_OUT)).await;
    held_login(&mut f, None);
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
            provider: Provider::Claude,
            identity: IdentityKey::new("key", "3d0c7b1e-52a4-4f0e-8a56-6f0b7c9d2e18"),
            label: "Work key".into(),
            key: Hidden::new(KEPT_OUT.to_owned()),
            url: None,
        })
        .await
        .unwrap();
    assert_eq!(
        f.inner.get(&secret(&record)).unwrap().as_deref(),
        Some(KEPT_OUT)
    );
    let id = on_the_key(&f, &record).await;
    f.until_state(id, SessionState::Idle).await;
    let mut told = vec![
        serde_json::to_string(&record).unwrap(),
        command(&f, id),
        turn_told(&f, id, "first").await,
    ];

    bar(&f, &record.identity, true);
    f.sessions.login().removals().await;
    assert_eq!(f.inner.get(&secret(&record)).unwrap(), None);
    told.push(turn_told(&f, id, "second").await);
    let old = settled(&f, bound(&record.identity, &record.directory));
    told.push(refused(&f, old).await.1);

    let store = f.store.lock().unwrap();
    let held = store.accounts().unwrap();
    assert!(held.iter().any(|a| a.id == record.id && a.removed));
    told.push(format!("{:?}", store.since(f.me, 0).unwrap()));
    told.push(format!("{held:?} {:?}", store.settings().unwrap()));
    told.push(logged.text());
    for text in told {
        assert!(!text.contains(KEPT_OUT), "{text}");
    }
}
