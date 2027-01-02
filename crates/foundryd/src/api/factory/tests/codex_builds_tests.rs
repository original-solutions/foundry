use super::*;
use crate::accounts::key_name;
use foundry_proto::factory::{
    AccountKind, AccountRecord, AccountStatus, FactoryBody, IdentityKey, Plan, Provider,
};
use foundry_proto::ids::{AccountId, TerminalId};
use foundry_proto::record::{AnyRecord, Record, Session};
use foundry_proto::state::SessionState;

const NO_ACCOUNT: &str = "No Codex account is on this machine.";
const RUN: &str = "octocat__spoon-knife__9__1";

fn body(provider: &str) -> Bytes {
    Bytes::from(
        serde_json::json!({
            "project": uuid::Uuid::from_u128(5).to_string(),
            "model": "gpt-5.5",
            "effort": "high",
            "message": { "line": "Read the brief" },
            "login": "octocat",
            "run": RUN,
            "provider": provider,
        })
        .to_string(),
    )
}

fn now() -> u64 {
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    u64::try_from(since.as_millis()).unwrap()
}

struct Machine {
    dir: tempfile::TempDir,
    api: Api,
    id: WorkspaceId,
    secrets: Arc<crate::secrets::MemorySecrets>,
}

impl Machine {
    async fn new() -> Self {
        let dir = tempfile::tempdir_in(crate::test_temp::test_temp_root()).unwrap();
        let (api, _held, id) = held(dir.path());
        a_repo_in(&api, id).await;
        let secrets = Arc::new(crate::secrets::MemorySecrets::default());
        let login = api.sessions.login();
        login.set_secrets(secrets.clone());
        login.hold(api.peers.me(), api.store.clone(), None);
        Self {
            dir,
            api,
            id,
            secrets,
        }
    }

    fn disable(&self, label: &str) {
        let mut store = crate::lock::lock(&self.api.store);
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings
            .accounts
            .providers
            .entry(Provider::Codex)
            .or_default()
            .disabled
            .insert(IdentityKey::new("key", label));
        assert!(store.apply_settings(settings).unwrap());
    }

    fn account(&self, kind: AccountKind, label: &str, status: AccountStatus) {
        let id = AccountId::random();
        let directory = self.dir.path().join("accounts").join(id.to_string());
        std::fs::create_dir_all(&directory).unwrap();
        self.secrets
            .set(&key_name(id), &format!("sk-{label}"))
            .unwrap();
        let owner = self.api.peers.me();
        let identity = match kind {
            AccountKind::Subscription => IdentityKey::new("chatgpt", label),
            _ => IdentityKey::new("key", label),
        };
        let record = AccountRecord {
            id,
            owner,
            provider: Provider::Codex,
            kind,
            identity: identity.clone(),
            email: label.into(),
            plan: Plan::default(),
            directory: directory.display().to_string(),
            default_login: false,
            status,
            at_limit: None,
            removed: false,
        };
        let mut store = crate::lock::lock(&self.api.store);
        store
            .write_own_factory(owner, FactoryBody::Account(record))
            .unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings
            .accounts
            .providers
            .entry(Provider::Codex)
            .or_default()
            .order
            .push(identity);
        assert!(store.apply_settings(settings).unwrap());
    }

    #[cfg(unix)]
    fn every_plan_is_signed_in(&self) {
        use std::os::unix::fs::PermissionsExt as _;

        let codex = self.dir.path().join("codex");
        std::fs::write(&codex, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o755)).unwrap();
        self.api
            .sessions
            .login()
            .set_codex(vec![codex.display().to_string()]);
    }

    fn interrupted(&self, provider: Provider) -> SessionId {
        let id = SessionId::random();
        let me = self.api.peers.me();
        let mut store = crate::lock::lock(&self.api.store);
        let version = store.own_next_version().unwrap();
        let record = AnyRecord::Session(Record {
            owner: me,
            version,
            deleted: false,
            body: Session {
                provider,
                id,
                workspace: self.id,
                terminal: TerminalId::random(),
                model: "gpt-5.5".into(),
                state: SessionState::Finished,
                since: Some(now()),
                conversation: Some("conv-a".into()),
                run: Some(RUN.parse().unwrap()),
                ..Session::fixture()
            },
        });
        store.apply(&record, me).unwrap();
        id
    }

    async fn started(&self, provider: &str) -> (StatusCode, String) {
        said(crate::api::factory::worker::start(&self.api, self.id, &body(provider)).await).await
    }

    async fn resumed(&self, provider: &str) -> (StatusCode, String) {
        let stored = serde_json::from_value(serde_json::json!(provider)).unwrap();
        let id = self.interrupted(stored);
        said(crate::api::factory::worker::resume(&self.api, id, &body(provider)).await).await
    }

    fn sessions(&self) -> usize {
        self.api
            .sessions
            .factory_sessions_but_seats(ProjectId(uuid::Uuid::from_u128(5)))
            .len()
    }
}

async fn said(answered: Result<Response, ApiError>) -> (StatusCode, String) {
    let response = answered.unwrap_or_else(IntoResponse::into_response);
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(unix)]
#[tokio::test]
async fn a_start_or_resume_with_no_ready_candidate_is_refused_and_starts_nothing() {
    for (accounts, refusal) in [
        (vec![], NO_ACCOUNT),
        (
            vec![(AccountKind::Subscription, "plan", AccountStatus::Failed)],
            "plan has completed no turn on this machine",
        ),
        (
            vec![
                (AccountKind::ApiKey, "first", AccountStatus::Failed),
                (AccountKind::ApiKey, "second", AccountStatus::Ready),
            ],
            "first has completed no turn on this machine",
        ),
        (
            vec![(AccountKind::ApiKey, "off", AccountStatus::Ready)],
            NO_ACCOUNT,
        ),
    ] {
        let machine = Machine::new().await;
        machine.every_plan_is_signed_in();
        for (kind, label, status) in &accounts {
            machine.account(*kind, label, *status);
        }
        machine.disable("off");
        for (status, said) in [
            machine.started("codex").await,
            machine.resumed("codex").await,
        ] {
            assert_eq!(
                status,
                StatusCode::SERVICE_UNAVAILABLE,
                "{accounts:?} {said}"
            );
            assert!(said.contains(refusal), "{accounts:?} {said}");
            assert!(!said.contains(UNANSWERED), "{said}");
        }
        assert_eq!(machine.sessions(), 0);
    }
}

#[tokio::test]
async fn a_ready_key_passes_the_check_and_claude_is_never_asked_for_one() {
    let machine = Machine::new().await;
    for (_, said) in [
        machine.started("claude").await,
        machine.resumed("claude").await,
    ] {
        assert!(!said.contains(NO_ACCOUNT), "{said}");
    }
    machine.account(AccountKind::ApiKey, "ours", AccountStatus::Ready);
    for (_, said) in [
        machine.started("codex").await,
        machine.resumed("codex").await,
    ] {
        assert!(!said.contains(NO_ACCOUNT), "{said}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_ready_chatgpt_plan_passes_the_check_of_a_start_and_a_resume() {
    let machine = Machine::new().await;
    machine.every_plan_is_signed_in();
    let (_, said) = machine.started("codex").await;
    assert!(said.contains(NO_ACCOUNT), "{said}");

    machine.account(AccountKind::Subscription, "plan", AccountStatus::Ready);
    for (_, said) in [
        machine.started("codex").await,
        machine.resumed("codex").await,
    ] {
        assert!(!said.contains("account"), "{said}");
        assert!(!said.contains("plan"), "{said}");
    }
}

#[tokio::test]
async fn a_resume_is_judged_by_the_agent_its_session_ran_on_not_the_one_the_request_names() {
    let unnamed = {
        let mut asked: serde_json::Value = serde_json::from_slice(&body("claude")).unwrap();
        asked.as_object_mut().unwrap().remove("provider");
        Bytes::from(asked.to_string())
    };
    for sent in [unnamed, body("claude")] {
        let machine = Machine::new().await;
        let session = machine.interrupted(Provider::Codex);
        let (status, said) =
            self::said(crate::api::factory::worker::resume(&machine.api, session, &sent).await)
                .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{said}");
        assert!(said.contains(NO_ACCOUNT), "{said}");
        assert_eq!(machine.sessions(), 0);
    }
}

mod the_coordinators_own_request {
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::factory::{fleet, messages};
    use crate::sessions::factory::{BODY_PATH, FactoryStart};

    fn built(name: &str) -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        let path = exe.parent().and_then(Path::parent).unwrap().join(name);
        assert!(path.exists(), "{} is not built", path.display());
        path
    }

    fn with_a_codex(machine: &mut Machine) {
        let dir = machine.dir.path();
        let script = dir.join("codex.yaml");
        std::fs::write(&script, "steps:\n- first_prompt\n- wait_input\n").unwrap();
        let hub = dir.join("home");
        let skill = hub.join(".claude/skills/factory-build");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: factory-build\ndescription: d\n---\n",
        )
        .unwrap();
        let api = &mut machine.api;
        let (me, store) = (api.peers.me(), api.store.clone());
        let terminals = Arc::new(crate::terminals::Terminals::new(
            me,
            store.clone(),
            dir,
            built("foundry-holder"),
        ));
        let sessions = crate::sessions::Sessions::new(
            me,
            store.clone(),
            terminals.clone(),
            dir,
            crate::sessions::Config {
                codex: vec![
                    built("foundry-fake-agent").display().to_string(),
                    "codex".into(),
                    "--script".into(),
                    script.display().to_string(),
                ],
                agy: vec!["agy".into()],
                grok: vec!["grok".into()],
                foundryd: "foundryd".into(),
                claude: vec!["claude".into()],
                claude_json: dir.join(".claude.json"),
                hook_port: 9,
                gateway_url: None,
                sandbox: None,
            },
        )
        .with_git_home(hub)
        .with_secrets(machine.secrets.clone());
        sessions.login().hold(me, store, None);
        api.terminals = terminals;
        api.sessions = Arc::new(sessions);
    }

    #[tokio::test]
    async fn starts_a_codex_build_on_the_worker() {
        let mut machine = Machine::new().await;
        machine.account(AccountKind::ApiKey, "ours", AccountStatus::Ready);
        machine
            .secrets
            .set("github:octocat", "gho_made_up")
            .unwrap();
        with_a_codex(&mut machine);
        let start = FactoryStart {
            builder: String::new(),
            project: ProjectId(uuid::Uuid::from_u128(5)),
            login: "octocat".into(),
            model: "gpt-5.5".into(),
            effort: "high".into(),
            run: Some(RUN.parse().unwrap()),
            suite_elsewhere: true,
            provider: Provider::Codex,
        };
        let first = messages::launch("octocat/spoon-knife", 9.into(), "octocat", None, BODY_PATH);
        let sent = Bytes::from(fleet::start_body(&start, &first).to_string());

        let (status, said) =
            said(crate::api::factory::worker::start(&machine.api, machine.id, &sent).await).await;

        assert_eq!(status, StatusCode::CREATED, "{said}");
        let answer: Value = serde_json::from_str(&said).unwrap();
        let id: SessionId = serde_json::from_value(answer["id"].clone()).unwrap();
        let record = crate::lock::lock(&machine.api.store)
            .session(id)
            .unwrap()
            .unwrap()
            .body;
        assert_eq!(record.provider, Provider::Codex);
        assert_eq!(record.model, "gpt-5.5");
        assert_eq!(record.run, start.run);
        assert_eq!(
            record.account.map(|account| account.identity),
            Some(IdentityKey::new("key", "ours"))
        );
        let messages = machine
            .dir
            .path()
            .join("sessions")
            .join(id.to_string())
            .join("messages");
        let written: Vec<String> = std::fs::read_dir(messages)
            .unwrap()
            .map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect();
        assert!(written.contains(&first.body.unwrap()), "{written:?}");
        let asked = "/SKILL.md and follow it with these arguments: octocat/spoon-knife#9 ";
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            let (snapshot, _) = machine.api.terminals.attach(record.terminal).await.unwrap();
            let shown = String::from_utf8_lossy(&snapshot.bytes).into_owned();
            if shown.contains(asked) {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "{shown}");
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        machine.api.sessions.end_factory(machine.id).await.unwrap();
    }
}
