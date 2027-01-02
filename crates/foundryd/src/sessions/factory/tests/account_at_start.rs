use foundry_proto::factory::{
    AccountRecord, AccountStatus, FactoryBody, IdentityKey, Plan, Provider,
};
use foundry_proto::ids::AccountId;
use foundry_proto::settings::ProviderAccounts;

use super::*;

const ORG: &str = "4c1f0e1a-0000-4000-8000-000000000005";
const SCRIPT: &str = "- print_env: CLAUDE_CONFIG_DIR\n- print_env: DONE_PRINTING\n- wait_input\n";

pub(super) async fn held(f: &mut Fx) -> PathBuf {
    let default = f.data.path().join("default-login");
    std::fs::create_dir_all(&default).unwrap();
    let asked = f.data.path().join("auth-asked");
    let check = format!(
        "case \"$*\" in *\"auth status --json\") at=\"${{CLAUDE_CONFIG_DIR:-{}}}\"; echo \"$at\" >> '{}'; if [ -f \"$at/status.json\" ]; then cat \"$at/status.json\"; exit 0; fi; printf '{{\"loggedIn\": false}}'; exit 1 ;; esac\nexec \"$@\"",
        default.display(),
        asked.display()
    );
    f.config.claude = ["sh".to_owned(), "-c".to_owned(), check, "sh".to_owned()]
        .into_iter()
        .chain(f.config.claude.clone())
        .collect();
    f.config.gateway_url = None;
    f.restart().await;
    f.sessions
        .login()
        .hold(f.me, f.store.clone(), Some(default));
    asked
}

fn signed_in(email: &str) -> String {
    format!(
        r#"{{"loggedIn":true,"authMethod":"claude.ai","email":"{email}","orgId":"{ORG}","subscriptionType":"max"}}"#
    )
}

pub(super) fn account(f: &Fx, email: &str, status: AccountStatus) -> AccountRecord {
    let id = AccountId::random();
    let directory = f.data.path().join("accounts").join(id.to_string());
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("status.json"), signed_in(email)).unwrap();
    let record = AccountRecord {
        kind: foundry_proto::factory::AccountKind::Subscription,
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

fn changed(f: &Fx, change: impl FnOnce(&mut ProviderAccounts)) {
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

fn ordered(f: &Fx, order: &[&AccountRecord]) {
    changed(f, |accounts| {
        accounts.order = order.iter().map(|r| r.identity.clone()).collect();
    });
}

fn gate(project: ProjectId) -> GateStart {
    GateStart {
        project,
        model: MODEL.into(),
        effort: EFFORT.into(),
        run: None,
    }
}

async fn refused_at_limit_first(gate_start: bool) {
    let mut f = Fx::new(SCRIPT).await;
    let asked = held(&mut f).await;
    let first = account(&f, "a@example.com", AccountStatus::AtLimit);
    let second = account(&f, "b@example.com", AccountStatus::Ready);
    ordered(&f, &[&first, &second]);
    let project = ProjectId::random();

    let error = if gate_start {
        f.sessions
            .start_gate_session(
                WorkspaceId::random(),
                f.worktree.path(),
                gate(project),
                f.line(),
            )
            .await
            .unwrap_err()
    } else {
        f.sessions
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                f.start_for(project),
                f.line(),
            )
            .await
            .unwrap_err()
    };

    let SessionError::Account { reason, said } = error else {
        panic!("{error:?}");
    };
    assert_eq!(reason, "account_at_limit");
    assert!(
        said.starts_with("a@example.com hit its usage limit on "),
        "{said}"
    );
    let checked = std::fs::read_to_string(&asked).unwrap_or_default();
    assert!(!checked.contains(&second.directory), "{checked}");
    f.assert_nothing_left(&f.sessions, project);
}

mod on_a_key {
    use foundry_proto::factory::AccountKind;

    use crate::secrets::GATEWAY_URL;

    use super::*;

    pub(super) fn key(f: &Fx, status: AccountStatus) -> AccountRecord {
        let record = account(f, "Team key", status);
        let record = AccountRecord {
            kind: AccountKind::ApiKey,
            identity: IdentityKey::new("key", &record.id.to_string()),
            ..record
        };
        f.store
            .lock()
            .unwrap()
            .write_own_factory(f.me, FactoryBody::Account(record.clone()))
            .unwrap();
        f.secrets
            .set(&format!("provider-key:{}", record.id), "a-stored-key")
            .unwrap();
        record
    }

    fn default_login(f: &Fx) -> PathBuf {
        f.data.path().join("default-login")
    }

    fn default_answers(f: &Fx, text: &str) {
        std::fs::write(default_login(f).join("status.json"), text).unwrap();
    }

    fn checks(asked: &Path) -> String {
        std::fs::read_to_string(asked).unwrap_or_default()
    }

    fn only_the_default_asked(f: &Fx, asked: &Path) {
        let checks = checks(asked);
        let default = default_login(f).display().to_string();
        assert!(!checks.is_empty());
        assert!(checks.lines().all(|dir| dir == default), "{checks}");
    }

    async fn starts_on(f: &Fx, account: Option<&AccountRecord>) {
        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;
        let seen = f.shown(id, |t| t.contains("DONE_PRINTING")).await;
        let there = account.map_or_else(
            || "CLAUDE_CONFIG_DIR unset".to_owned(),
            |record| format!("CLAUDE_CONFIG_DIR={}", record.directory),
        );
        assert!(seen.contains(&there), "{there} is not in {seen}");
    }

    async fn is_held(f: &Fx) -> (&'static str, String) {
        let project = ProjectId::random();
        let error = f
            .sessions
            .start_factory(
                WorkspaceId::random(),
                f.worktree.path(),
                f.start_for(project),
                f.line(),
            )
            .await
            .unwrap_err();
        f.assert_nothing_left(&f.sessions, project);
        match error {
            SessionError::Account { reason, said } => (reason, said),
            other => panic!("not an account refusal: {other}"),
        }
    }

    #[tokio::test]
    async fn a_factory_start_on_a_failed_key_is_held_and_leaves_nothing_behind() {
        let mut f = Fx::new(SCRIPT).await;
        let asked = held(&mut f).await;
        let key = key(&f, AccountStatus::Failed);

        let (reason, said) = is_held(&f).await;

        assert_eq!(reason, "account_turn_failed");
        assert!(
            said.starts_with("Team key has completed no turn on "),
            "{said}"
        );
        assert!(!checks(&asked).contains(&key.directory));
    }

    #[tokio::test]
    async fn a_factory_start_on_a_key_at_limit_is_held() {
        let mut f = Fx::new(SCRIPT).await;
        let asked = held(&mut f).await;
        let key = key(&f, AccountStatus::AtLimit);

        let (reason, said) = is_held(&f).await;

        assert_eq!(reason, "account_at_limit");
        assert!(
            said.starts_with("Team key hit its usage limit on "),
            "{said}"
        );
        assert!(!checks(&asked).contains(&key.directory));
    }

    #[tokio::test]
    async fn a_factory_start_asks_for_a_default_login_with_no_record_and_uses_it_not_the_key() {
        let mut f = Fx::new(SCRIPT).await;
        let asked = held(&mut f).await;
        key(&f, AccountStatus::Ready);
        default_answers(&f, &signed_in("d@example.com"));

        starts_on(&f, None).await;

        only_the_default_asked(&f, &asked);
        let found = f.store.lock().unwrap().accounts().unwrap();
        assert!(
            found
                .iter()
                .any(|record| record.default_login && record.email == "d@example.com"),
            "{found:?}"
        );
    }

    #[tokio::test]
    async fn a_factory_start_uses_the_key_when_nobody_is_signed_in_and_checks_no_key() {
        let mut f = Fx::new(SCRIPT).await;
        let asked = held(&mut f).await;
        let key = key(&f, AccountStatus::Ready);

        starts_on(&f, Some(&key)).await;

        only_the_default_asked(&f, &asked);
    }

    const ENVIRONMENT: &str = "
- print_env: ANTHROPIC_API_KEY
- print_env: ANTHROPIC_AUTH_TOKEN
- print_env: ANTHROPIC_BASE_URL
- print_env: SSH_AUTH_SOCK
- print_env: GPG_AGENT_INFO
- print_env: DONE_PRINTING
- wait_input
";

    #[test]
    fn a_daemon_that_holds_other_credentials_starts_a_keys_factory_session_without_them() {
        let probe = concat!(
            "sessions::factory::tests::account_at_start::on_a_key::",
            "a_factory_session_on_a_key_gets_that_key_and_neither_set_of_dropped_variables"
        );
        let out = Command::new(std::env::current_exe().unwrap())
            .args([probe, "--exact", "--test-threads=1"])
            .env("ANTHROPIC_API_KEY", "daemon-api-key-value")
            .env("ANTHROPIC_AUTH_TOKEN", "daemon-auth-token-value")
            .env("ANTHROPIC_BASE_URL", "http://127.0.0.1:9/inherited")
            .env("SSH_AUTH_SOCK", "/run/ssh")
            .env("GPG_AGENT_INFO", "/run/gpg")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "{stdout}{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[tokio::test]
    async fn a_factory_session_on_a_key_gets_that_key_and_neither_set_of_dropped_variables() {
        let mut f = Fx::new(ENVIRONMENT).await;
        held(&mut f).await;
        key(&f, AccountStatus::Ready);

        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        let seen = f.shown(id, |t| t.contains("DONE_PRINTING")).await;
        assert_eq!(
            value(&seen, "ANTHROPIC_API_KEY=").as_deref(),
            Some("a-stored-key"),
            "{seen}"
        );
        for name in [
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_BASE_URL",
            "SSH_AUTH_SOCK",
            "GPG_AGENT_INFO",
        ] {
            assert!(seen.contains(&format!("{name} unset")), "{name} {seen}");
        }
    }

    #[tokio::test]
    async fn a_factory_start_uses_the_key_when_the_login_it_finds_is_disabled_or_removed() {
        for removed in [false, true] {
            let mut f = Fx::new(SCRIPT).await;
            held(&mut f).await;
            let key = key(&f, AccountStatus::Ready);
            default_answers(&f, &signed_in("d@example.com"));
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
    async fn a_factory_start_runs_on_a_sign_in_with_no_identity_and_not_on_the_key() {
        let mut f = Fx::new(SCRIPT).await;
        held(&mut f).await;
        key(&f, AccountStatus::Ready);
        default_answers(&f, r#"{"loggedIn":true,"authMethod":"oauth_token"}"#);

        starts_on(&f, None).await;
    }

    #[tokio::test]
    async fn a_factory_start_whose_login_check_did_not_run_is_held_and_not_put_on_the_key() {
        let mut f = Fx::new(SCRIPT).await;
        held(&mut f).await;
        key(&f, AccountStatus::Ready);
        default_answers(&f, "not json");

        assert_eq!(is_held(&f).await.0, "no_account");
    }

    #[tokio::test]
    async fn a_factory_start_just_after_the_gateway_is_cleared_uses_the_login_not_the_key() {
        let mut f = Fx::new(SCRIPT).await;
        let asked = held(&mut f).await;
        key(&f, AccountStatus::Ready);
        default_answers(&f, &signed_in("d@example.com"));
        f.secrets
            .set(GATEWAY_URL, "http://stored.test/gateway")
            .unwrap();
        starts_on(&f, None).await;
        assert_eq!(checks(&asked), "");

        f.secrets.set(GATEWAY_URL, "").unwrap();
        starts_on(&f, None).await;

        only_the_default_asked(&f, &asked);
    }

    #[tokio::test]
    async fn a_factory_start_beside_the_machines_own_login_uses_the_key_once_the_order_does() {
        for key_first in [true, false] {
            let mut f = Fx::new(SCRIPT).await;
            held(&mut f).await;
            default_answers(&f, &signed_in("d@example.com"));
            let key = if key_first {
                let key = key(&f, AccountStatus::Ready);
                f.sessions.login().round().await;
                key
            } else {
                starts_on(&f, None).await;
                key(&f, AccountStatus::Ready)
            };

            starts_on(&f, None).await;

            ordered(&f, &[&key]);
            starts_on(&f, Some(&key)).await;
        }
    }

    #[tokio::test]
    async fn a_factory_start_passes_a_failed_key_for_the_sign_in_outside_the_order() {
        let mut f = Fx::new(SCRIPT).await;
        held(&mut f).await;
        key(&f, AccountStatus::Failed);
        let sign_in = account(&f, "z@example.com", AccountStatus::Ready);

        let id = f
            .start_factory(WorkspaceId::random(), ProjectId::random())
            .await;

        let seen = f.shown(id, |t| t.contains("DONE_PRINTING")).await;
        assert!(
            seen.contains(&format!("CLAUDE_CONFIG_DIR={}", sign_in.directory)),
            "{seen}"
        );
    }
}

#[tokio::test]
async fn a_factory_start_with_the_first_account_at_limit_is_refused_and_not_moved() {
    refused_at_limit_first(false).await;
}

#[tokio::test]
async fn a_gate_start_with_the_first_account_at_limit_is_refused_and_not_moved() {
    refused_at_limit_first(true).await;
}

#[tokio::test]
async fn a_factory_start_runs_on_the_first_ready_account_in_the_order() {
    let mut f = Fx::new(SCRIPT).await;
    held(&mut f).await;
    let first = account(&f, "a@example.com", AccountStatus::Ready);
    let second = account(&f, "b@example.com", AccountStatus::Ready);
    ordered(&f, &[&second, &first]);

    let id = f
        .start_factory(WorkspaceId::random(), ProjectId::random())
        .await;

    let seen = f.shown(id, |t| t.contains("DONE_PRINTING")).await;
    assert!(
        seen.contains(&format!("CLAUDE_CONFIG_DIR={}", second.directory)),
        "{seen}"
    );
}

#[tokio::test]
async fn a_gate_start_runs_on_the_first_ready_account_in_the_order() {
    let mut f = Fx::new(SCRIPT).await;
    held(&mut f).await;
    let first = account(&f, "a@example.com", AccountStatus::Ready);

    let id = f
        .sessions
        .start_gate_session(
            WorkspaceId::random(),
            f.worktree.path(),
            gate(ProjectId::random()),
            f.line(),
        )
        .await
        .unwrap();

    let seen = f.shown(id, |t| t.contains("DONE_PRINTING")).await;
    assert!(
        seen.contains(&format!("CLAUDE_CONFIG_DIR={}", first.directory)),
        "{seen}"
    );
}

#[tokio::test]
async fn a_factory_session_is_refused_the_logins_of_every_account_folder() {
    let mut f = Fx::new(SCRIPT).await;
    let _ = held(&mut f).await;
    let first = account(&f, "a@x.com", AccountStatus::Ready);
    let second = account(&f, "b@x.com", AccountStatus::Ready);
    let key = on_a_key::key(&f, AccountStatus::Ready);
    ordered(&f, &[&first, &second]);

    let id = f
        .sessions
        .start_factory(
            WorkspaceId::random(),
            f.worktree.path(),
            f.start_for(ProjectId::random()),
            f.line(),
        )
        .await
        .unwrap();

    let text = std::fs::read_to_string(f.settings_file(id)).unwrap();
    let settings: serde_json::Value = serde_json::from_str(&text).unwrap();
    let denied = settings["permissions"]["deny"].as_array().unwrap();
    let default = f.data.path().join("default-login").display().to_string();
    for directory in [
        &first.directory,
        &second.directory,
        &key.directory,
        &default,
    ] {
        for entry in [".credentials.json", ".claude.json", "projects/**/*.jsonl"] {
            let rule = format!("Read(/{directory}/{entry})");
            assert!(
                denied.contains(&serde_json::Value::from(rule.as_str())),
                "{rule} {denied:?}"
            );
        }
    }
}

mod picked_for_a_council_seat {
    use super::*;

    async fn seat(f: &Fx) -> Result<SessionId, SessionError> {
        let seat = CouncilStart {
            provider: Provider::Claude,
            project: ProjectId::random(),
            lens: Some(foundry_proto::settings::CouncilLens::Correctness),
            label: "correctness".into(),
            model: MODEL.into(),
            effort: EFFORT.into(),
            added: None,
        };
        f.sessions
            .start_council_session(WorkspaceId::random(), f.worktree.path(), seat, f.line())
            .await
    }

    #[tokio::test]
    async fn a_seat_starts_on_the_first_account_in_the_order_that_is_not_disabled() {
        let mut f = Fx::new(SCRIPT).await;
        held(&mut f).await;
        let usable = account(&f, "a@example.com", AccountStatus::Ready);
        let next = account(&f, "b@example.com", AccountStatus::Ready);
        let first = account(&f, "c@example.com", AccountStatus::Ready);
        ordered(&f, &[&first, &next, &usable]);
        changed(&f, |accounts| {
            accounts.disabled.insert(first.identity.clone());
        });

        let id = seat(&f).await.unwrap();

        let seen = f.shown(id, |t| t.contains("DONE_PRINTING")).await;
        assert!(
            seen.contains(&format!("CLAUDE_CONFIG_DIR={}", next.directory)),
            "{seen}"
        );
    }

    #[tokio::test]
    async fn a_seat_whose_first_account_is_signed_out_is_refused_and_not_moved_to_the_next() {
        let mut f = Fx::new(SCRIPT).await;
        let asked = held(&mut f).await;
        let next = account(&f, "b@example.com", AccountStatus::Ready);
        let first = account(&f, "c@example.com", AccountStatus::SignedOut);
        std::fs::remove_file(Path::new(&first.directory).join("status.json")).unwrap();
        ordered(&f, &[&first, &next]);

        let error = seat(&f).await.unwrap_err();

        let SessionError::Account { reason, .. } = error else {
            panic!("{error:?}");
        };
        assert_eq!(reason, "account_signed_out");
        let checked = std::fs::read_to_string(&asked).unwrap_or_default();
        assert!(!checked.contains(&next.directory), "{checked}");
    }

    #[tokio::test]
    async fn a_seat_on_a_machine_with_a_gateway_runs_on_the_gateway() {
        let mut f = Fx::new(SCRIPT).await;
        held(&mut f).await;
        f.config.gateway_url = Some("http://127.0.0.1:9/gateway".into());
        f.restart().await;
        let default = f.data.path().join("default-login");
        f.sessions
            .login()
            .hold(f.me, f.store.clone(), Some(default));
        let added = account(&f, "a@example.com", AccountStatus::Ready);

        let id = seat(&f).await.unwrap();

        let seen = f.shown(id, |t| t.contains("DONE_PRINTING")).await;
        assert!(!seen.contains(&added.directory), "{seen}");
        let kept = f
            .store
            .lock()
            .unwrap()
            .since(f.me, 0)
            .unwrap()
            .into_iter()
            .filter_map(|record| match record {
                AnyRecord::Session(record) if record.body.id == id => Some(record.body.account),
                _ => None,
            })
            .next_back()
            .unwrap();
        assert!(kept.is_none_or(|account| !account.past_gateway));
    }
}
