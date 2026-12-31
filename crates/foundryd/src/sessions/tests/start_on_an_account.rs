use foundry_proto::factory::{
    AccountKind, AccountRecord, AccountStatus, FactoryBody, IdentityKey, Plan, Provider,
};
use foundry_proto::ids::AccountId;

use super::*;

pub(super) const ORG: &str = "4c1f0e1a-0000-4000-8000-000000000004";
pub(super) const SCRIPT: &str = "
- hook: {event: SessionStart}
- print_env: CLAUDE_CONFIG_DIR
- print_env: ANTHROPIC_BASE_URL
- print_args
- print_env: DONE_PRINTING
- wait_input
";

pub(super) fn signed_in(email: &str) -> String {
    format!(
        r#"{{"loggedIn":true,"authMethod":"claude.ai","email":"{email}","orgId":"{ORG}","subscriptionType":"max"}}"#
    )
}

pub(super) struct Held {
    pub(super) asked: PathBuf,
    pub(super) default: PathBuf,
}

pub(super) fn held_login(f: &mut Fixture, gateway_url: Option<&str>) -> Held {
    let asked = f.data.path().join("auth-asked");
    let default = f.data.path().join("default-login");
    std::fs::create_dir_all(&default).unwrap();
    let claude = f.data.path().join("claude.sh");
    std::fs::write(
        &claude,
        format!(
            "#!/bin/sh\n\
                 case \"$*\" in *\"auth status --json\")\n\
                   at=\"${{CLAUDE_CONFIG_DIR:-{default}}}\"\n\
                   echo \"$at\" >> '{asked}'\n\
                   if [ -f \"$at/status.json\" ]; then cat \"$at/status.json\"; exit 0; fi\n\
                   printf '%s' '{{\"loggedIn\": false}}'; exit 1 ;;\n\
                 esac\n\
                 exec '{agent}' \"$@\"\n",
            default = default.display(),
            asked = asked.display(),
            agent = fake_agent().display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let config = Config {
        claude: vec![
            claude.to_string_lossy().into_owned(),
            "--script".into(),
            f.data
                .path()
                .join("script.yaml")
                .to_string_lossy()
                .into_owned(),
        ],
        gateway_url: gateway_url.map(str::to_owned),
        ..f.sessions.inner.config.clone()
    };
    f.sessions = Sessions::new(
        f.me,
        f.store.clone(),
        f.terminals.clone(),
        f.data.path(),
        config,
    )
    .with_secrets(f.secrets.clone())
    .with_folders(crate::workspaces::folder_in);
    f.sessions
        .login()
        .hold(f.me, f.store.clone(), Some(default.clone()));
    Held { asked, default }
}

pub(super) fn account(f: &Fixture, email: &str, status: AccountStatus) -> AccountRecord {
    let id = AccountId::random();
    let directory = f.data.path().join("accounts").join(id.to_string());
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("status.json"), signed_in(email)).unwrap();
    let record = AccountRecord {
        kind: AccountKind::Subscription,
        id,
        owner: f.me,
        provider: Provider::Claude,
        identity: IdentityKey::new(ORG, email),
        email: email.into(),
        plan: Plan::default(),
        directory: directory.display().to_string(),
        default_login: false,
        status,
        at_limit: None,
        removed: false,
    };
    f.store
        .lock()
        .unwrap()
        .write_own_factory(f.me, FactoryBody::Account(record.clone()))
        .unwrap();
    record
}

pub(super) fn key(f: &Fixture, kind: AccountKind, status: AccountStatus) -> AccountRecord {
    let record = account(f, "Team key", status);
    let key = AccountRecord {
        kind,
        identity: IdentityKey::new("key", &record.id.to_string()),
        ..record
    };
    f.store
        .lock()
        .unwrap()
        .write_own_factory(f.me, FactoryBody::Account(key.clone()))
        .unwrap();
    f.secrets
        .set(&format!("provider-key:{}", key.id), "a-stored-key")
        .unwrap();
    key
}

pub(super) async fn chosen(f: &Fixture, choice: StartChoice) -> Result<SessionId, SessionError> {
    f.sessions
        .start_chosen(
            WorkspaceId::random(),
            f.worktree.path(),
            MODEL,
            None,
            &choice,
        )
        .await
}

pub(super) async fn seen(f: &Fixture, id: SessionId) -> String {
    let terminal = f.record(id).unwrap().body.terminal;
    let (snapshot, mut output) = f.terminals.attach(terminal).await.unwrap();
    read_until(&snapshot.bytes, &mut output, |seen| {
        seen.contains("DONE_PRINTING")
    })
    .await
}

fn effort(seen: &str) -> Option<String> {
    let args: Vec<&str> = seen
        .lines()
        .filter_map(|l| l.trim_end().strip_prefix("ARG="))
        .collect();
    let at = args.iter().position(|a| *a == "--effort")?;
    args.get(at + 1).map(|a| (*a).to_owned())
}

fn trusted(json: &Path, worktree: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(json) else {
        return false;
    };
    let state: serde_json::Value = serde_json::from_str(&text).unwrap();
    state["projects"][worktree.to_string_lossy().as_ref()]["hasTrustDialogAccepted"]
        == serde_json::Value::Bool(true)
}

#[tokio::test]
async fn an_account_start_sets_its_directory_as_claude_config_dir_and_trusts_the_worktree_there() {
    let mut f = Fixture::new(SCRIPT).await;
    let held = held_login(&mut f, None);
    let record = account(&f, "a@example.com", AccountStatus::Ready);

    let id = chosen(&f, StartChoice::default()).await.unwrap();

    let seen = seen(&f, id).await;
    assert!(
        seen.contains(&format!("CLAUDE_CONFIG_DIR={}", record.directory)),
        "{seen}"
    );
    assert_eq!(
        std::fs::read_to_string(&held.asked).unwrap().trim(),
        record.directory
    );
    let worktree = std::fs::canonicalize(f.worktree.path()).unwrap();
    let there = Path::new(&record.directory).join(".claude.json");
    assert!(
        trusted(&there, &worktree) || trusted(&there, f.worktree.path()),
        "{}",
        std::fs::read_to_string(&there).unwrap_or_default()
    );
}

#[tokio::test]
async fn a_default_login_start_sets_no_claude_config_dir() {
    let mut f = Fixture::new(SCRIPT).await;
    let held = held_login(&mut f, None);
    std::fs::write(held.default.join("status.json"), signed_in("d@example.com")).unwrap();

    let id = chosen(&f, StartChoice::default()).await.unwrap();

    let seen = seen(&f, id).await;
    assert!(seen.contains("CLAUDE_CONFIG_DIR unset"), "{seen}");
    let worktree = std::fs::canonicalize(f.worktree.path()).unwrap();
    assert!(trusted(&f.claude_json(), &worktree) || trusted(&f.claude_json(), f.worktree.path()));
}

#[tokio::test]
async fn a_manual_start_with_an_effort_passes_it_as_effort() {
    let mut f = Fixture::new(SCRIPT).await;
    held_login(&mut f, None);
    account(&f, "a@example.com", AccountStatus::Ready);

    let id = chosen(
        &f,
        StartChoice {
            effort: Some("high".into()),
            ..StartChoice::default()
        },
    )
    .await
    .unwrap();

    let seen = seen(&f, id).await;
    assert!(effort(&seen) == Some("high".into()), "{seen}");
}

#[tokio::test]
async fn a_manual_start_without_an_effort_passes_none() {
    let mut f = Fixture::new(SCRIPT).await;
    held_login(&mut f, None);
    account(&f, "a@example.com", AccountStatus::Ready);

    let id = chosen(&f, StartChoice::default()).await.unwrap();

    let seen = seen(&f, id).await;
    assert_eq!(effort(&seen), None, "{seen}");
}

#[tokio::test]
async fn a_gateway_machine_is_unchanged_it_checks_no_account_and_sets_no_directory() {
    let mut f = Fixture::new(SCRIPT).await;
    let held = held_login(&mut f, Some("http://127.0.0.1:9/gateway"));
    account(&f, "a@example.com", AccountStatus::SignedOut);

    let id = chosen(
        &f,
        StartChoice {
            account: Some(IdentityKey::new(ORG, "a@example.com")),
            effort: Some("low".into()),
            ..StartChoice::default()
        },
    )
    .await
    .unwrap();

    let seen = seen(&f, id).await;
    assert!(seen.contains("CLAUDE_CONFIG_DIR unset"), "{seen}");
    assert!(
        seen.contains("ANTHROPIC_BASE_URL=http://127.0.0.1:9/gateway"),
        "{seen}"
    );
    assert!(effort(&seen) == Some("low".into()), "{seen}");
    assert!(!held.asked.exists(), "auth status was asked");
}

#[tokio::test]
async fn a_refused_start_says_why_moves_to_no_other_account_and_leaves_nothing() {
    let mut f = Fixture::new(SCRIPT).await;
    let held = held_login(&mut f, None);
    let first = account(&f, "a@example.com", AccountStatus::AtLimit);
    let second = account(&f, "b@example.com", AccountStatus::Ready);
    {
        let mut store = f.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings
            .accounts
            .providers
            .entry(Provider::Claude)
            .or_default()
            .order = vec![first.identity.clone(), second.identity.clone()];
        store.apply_settings(settings).unwrap();
    }

    let error = chosen(&f, StartChoice::default()).await.unwrap_err();

    let SessionError::Account { reason, said } = error else {
        panic!("{error:?}");
    };
    assert_eq!(reason, "account_at_limit");
    assert!(
        said.starts_with("a@example.com hit its usage limit on "),
        "{said}"
    );
    assert_eq!(session_records(&f.store, f.me), 0);
    assert!(
        !held.asked.exists()
            || !std::fs::read_to_string(&held.asked)
                .unwrap()
                .contains(&second.directory)
    );
    let left: usize = ["sessions", "terminals"]
        .iter()
        .map(|dir| {
            std::fs::read_dir(f.data.path().join(dir))
                .map(|dir| dir.flatten().count())
                .unwrap_or(0)
        })
        .sum();
    assert_eq!(left, 0);
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut owed = vec![dir.to_path_buf()];
    while let Some(dir) = owed.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => owed.push(path),
                Ok(kind) if kind.is_file() => found.push(path),
                _ => {}
            }
        }
    }
    found
}

#[tokio::test]
async fn the_accounts_token_reaches_no_session_file_record_or_log_line() {
    let logged = Logged::everywhere();
    let token = format!("sk-ant-oat01-fixture-{}", uuid::Uuid::new_v4());
    let mut f = Fixture::new(SCRIPT).await;
    held_login(&mut f, None);
    let record = account(&f, "a@example.com", AccountStatus::Ready);
    let credentials = Path::new(&record.directory).join(".credentials.json");
    std::fs::write(
        &credentials,
        format!(r#"{{"claudeAiOauth":{{"accessToken":"{token}"}}}}"#),
    )
    .unwrap();

    let id = chosen(&f, StartChoice::default()).await.unwrap();
    seen(&f, id).await;

    let accounts = f.data.path().join("accounts");
    for file in files_under(f.data.path()) {
        if file.starts_with(&accounts) {
            continue;
        }
        let bytes = std::fs::read(&file).unwrap_or_default();
        assert!(
            !String::from_utf8_lossy(&bytes).contains(&token),
            "{} holds the token",
            file.display()
        );
    }
    let records = f.store.lock().unwrap().accounts().unwrap();
    assert!(!format!("{records:?}").contains(&token));
    assert!(!format!("{:?}", f.record(id)).contains(&token));
    assert!(!logged.text().contains(&token));
}
