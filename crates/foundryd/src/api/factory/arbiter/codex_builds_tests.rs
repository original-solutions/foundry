use super::*;
use crate::accounts::key_name;
use foundry_proto::factory::{
    AccountKind, AccountRecord, AccountStatus, FactoryBody, IdentityKey, Plan, Provider,
};
use foundry_proto::ids::{AccountId, TerminalId};
use foundry_proto::record::{AnyRecord, Record, Session};
use foundry_proto::state::SessionState;

const NO_KEY: &str = "Codex factory work needs an OpenAI API key or an endpoint on this machine.";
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
        let dir = tempfile::tempdir().unwrap();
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
        let identity = IdentityKey::new("key", label);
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

    fn interrupted(&self) -> SessionId {
        let id = SessionId::random();
        let me = self.api.peers.me();
        let mut store = crate::lock::lock(&self.api.store);
        let version = store.own_next_version().unwrap();
        let record = AnyRecord::Session(Record {
            owner: me,
            version,
            deleted: false,
            body: Session {
                provider: Provider::Codex,
                id,
                workspace: self.id,
                terminal: TerminalId::random(),
                model: "gpt-5.5".into(),
                ran_model: None,
                state: SessionState::Finished,
                name: None,
                since: Some(now()),
                folder: None,
                conversation: Some("conv-a".into()),
                transcript: None,
                resumed_from: None,
                account: None,
                run: Some(RUN.parse().unwrap()),
                origin: None,
                director_thread: false,
                cut_off: false,
            },
        });
        store.apply(&record, me).unwrap();
        id
    }

    async fn started(&self, provider: &str) -> (StatusCode, String) {
        said(crate::api::factory::start(&self.api, self.id, &body(provider), true).await).await
    }

    async fn resumed(&self, provider: &str) -> (StatusCode, String) {
        let id = self.interrupted();
        said(crate::api::factory::resume(&self.api, id, &body(provider), true).await).await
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

#[tokio::test]
async fn a_start_or_resume_with_no_ready_candidate_is_refused_and_starts_nothing() {
    for (accounts, refusal) in [
        (vec![], NO_KEY),
        (
            vec![(AccountKind::Subscription, "plan", AccountStatus::Ready)],
            NO_KEY,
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
            NO_KEY,
        ),
    ] {
        let machine = Machine::new().await;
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
        assert!(!said.contains(NO_KEY), "{said}");
    }
    machine.account(AccountKind::ApiKey, "ours", AccountStatus::Ready);
    for (_, said) in [
        machine.started("codex").await,
        machine.resumed("codex").await,
    ] {
        assert!(!said.contains(NO_KEY), "{said}");
    }
}

#[tokio::test]
async fn the_switch_refuses_codex_before_any_account_is_looked_at() {
    let machine = Machine::new().await;
    machine.account(AccountKind::ApiKey, "ours", AccountStatus::Ready);
    let session = machine.interrupted();
    for worker in [Worker::Start(machine.id), Worker::Resume(session)] {
        let (status, said) = answer(&machine.api, worker, body("codex")).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{said}");
        assert!(said.contains("This build cannot run Codex yet."), "{said}");
    }
}
