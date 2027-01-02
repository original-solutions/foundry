use std::sync::Mutex;

use axum::http::StatusCode;
use futures::future::BoxFuture;

use super::*;
use crate::sessions::{self, Sessions};
use crate::store::Store;
use crate::sync::{Conn, Peers};
use crate::terminals::Terminals;
use crate::workspaces::Workspaces;

const TOKEN: &str = "ghs_routeTokenValue0123456789abcdefXYZ";
const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

struct NoDial;

impl crate::sync::Dialer for NoDial {
    fn dial(
        &self,
        _: &foundry_proto::settings::Machine,
    ) -> BoxFuture<'static, std::io::Result<Conn>> {
        Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
    }
}

pub(in crate::api) fn api(dir: &std::path::Path) -> Api {
    let me = MachineId::random();
    let store = Arc::new(Mutex::new(
        Store::open(dir.join("foundry.db")).expect("a store opens"),
    ));
    let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
    let terminals = Arc::new(Terminals::new(
        me,
        store.clone(),
        dir,
        dir.join("no-holder"),
    ));
    let workspaces = Arc::new(Workspaces::new(me, store.clone(), dir, terminals.clone()));
    let sessions = Arc::new(Sessions::new(
        me,
        store.clone(),
        terminals.clone(),
        dir,
        sessions::Config {
            codex: vec!["codex".into()],
            agy: vec!["agy".into()],
            grok: vec!["grok".into()],
            foundryd: "foundryd".into(),
            claude: vec!["claude".into()],
            claude_json: dir.join(".claude.json"),
            hook_port: 9,
            gateway_url: None,
            sandbox: None,
        },
    ));
    Api::new(store, peers, terminals, workspaces, sessions, Vec::new())
}

fn start_body(head: &str, token: &str, model: &str) -> Bytes {
    Bytes::from(
        serde_json::json!({
            "project": uuid::Uuid::from_u128(5).to_string(),
            "model": model,
            "effort": "high",
            "review": {
                "repo": "rawphp/softfac", "pr": 12, "issue": 9, "attempt": 1, "k": 1,
                "base": "main", "head": head, "title": "t", "body": "b",
                "poster": "bot", "token": token,
            },
        })
        .to_string(),
    )
}

async fn answer(api: &Api, worker: Worker, body: Bytes) -> (StatusCode, String) {
    let response = here(api, worker, body).await;
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[tokio::test]
async fn a_malformed_body_is_refused_with_a_fixed_sentence_that_quotes_nothing_sent() {
    let dir = tempfile::tempdir().unwrap();
    let api = api(dir.path());
    let id = WorkspaceId::random();
    for body in [
        serde_json::json!({"project": 1, "model": TOKEN, "effort": "high", "review": {}}),
        serde_json::json!({TOKEN: "x"}),
        serde_json::json!({"project": uuid::Uuid::from_u128(5).to_string(), "model": "m", "effort": "e", "review": {"token": [TOKEN]}}),
    ] {
        let (status, said) = answer(&api, Worker::Review(id), Bytes::from(body.to_string())).await;
        assert!(status.is_client_error(), "{status}");
        assert!(!said.contains(TOKEN), "{said}");
        let (status, said) =
            answer(&api, Worker::ReviewState(id), Bytes::from(body.to_string())).await;
        assert!(status.is_client_error(), "{status}");
        assert!(!said.contains(TOKEN), "{said}");
    }
}

#[tokio::test]
async fn a_workspace_this_machine_does_not_own_is_404() {
    let dir = tempfile::tempdir().unwrap();
    let api = api(dir.path());
    let (status, said) = answer(
        &api,
        Worker::Review(WorkspaceId::random()),
        start_body(HEAD, TOKEN, "opus"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{said}");
    assert!(!said.contains(TOKEN), "{said}");
}

#[tokio::test]
async fn an_empty_token_a_bad_head_and_a_model_of_two_words_are_422() {
    let dir = tempfile::tempdir().unwrap();
    let api = api(dir.path());
    let id = WorkspaceId::random();
    for body in [
        start_body(HEAD, "", "opus"),
        start_body("abc123", TOKEN, "opus"),
        start_body(HEAD, TOKEN, "two words"),
        start_body(HEAD, TOKEN, "-opus"),
    ] {
        let (status, said) = answer(&api, Worker::Review(id), body).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{said}");
        assert!(!said.contains(TOKEN), "{said}");
    }
}

struct Held {
    prepares: std::sync::atomic::AtomicUsize,
    sessions: Arc<crate::sessions::Sessions>,
    ends_at_prepare: std::sync::Mutex<Vec<u64>>,
    not_ready: std::sync::atomic::AtomicBool,
    reviews: std::path::PathBuf,
}

impl crate::api::review_round::RoundHost for Held {
    fn prepare(
        &self,
        workspace: WorkspaceId,
        _: crate::workspaces::ReviewSetup,
    ) -> BoxFuture<'static, Result<std::path::PathBuf, crate::api::review_round::Unprepared>> {
        crate::lock::lock(&self.ends_at_prepare).push(self.sessions.factory_ends(workspace));
        self.prepares
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if self.not_ready.load(std::sync::atomic::Ordering::SeqCst) {
            return Box::pin(async {
                Err(crate::api::review_round::Unprepared::NotReady(
                    "the machine has no gateway key".to_owned(),
                ))
            });
        }
        Box::pin(futures::future::pending())
    }

    fn env(
        &self,
        _: String,
    ) -> BoxFuture<'static, Result<Vec<(String, String)>, crate::api::review_round::Unprepared>>
    {
        Box::pin(futures::future::pending())
    }

    fn personas(
        &self,
        _: crate::api::review_round::Panel,
        _: Arc<std::sync::atomic::AtomicBool>,
    ) -> BoxFuture<'static, Result<crate::review_gate::run::Reviewed, String>> {
        Box::pin(futures::future::pending())
    }

    fn program(&self) -> std::path::PathBuf {
        "foundryd".into()
    }

    fn reviews(&self) -> std::path::PathBuf {
        self.reviews.clone()
    }

    fn start(
        &self,
        _: WorkspaceId,
        _: crate::sessions::factory::GateStart,
        _: String,
        _: crate::factory::messages::Message,
        _: Arc<std::sync::atomic::AtomicBool>,
    ) -> BoxFuture<'static, Result<SessionId, String>> {
        Box::pin(futures::future::pending())
    }

    fn send(
        &self,
        _: SessionId,
        _: crate::factory::messages::Message,
    ) -> BoxFuture<'static, Result<u64, crate::sessions::factory::SendRefused>> {
        Box::pin(futures::future::pending())
    }

    fn end(&self, _: WorkspaceId) -> BoxFuture<'static, ()> {
        Box::pin(async {})
    }

    fn issue(
        &self,
        _: String,
    ) -> futures::future::BoxFuture<
        'static,
        Result<Option<crate::api::review_round::RoundKey>, String>,
    > {
        Box::pin(async { Ok(None) })
    }

    fn key_done(&self, _: crate::api::review_round::RoundKey) {}

    fn round_stopped(&self, _: String) {}
}

fn owned(dir: &std::path::Path) -> (Api, Arc<Held>, WorkspaceId) {
    let mut api = api(dir);
    let held = Arc::new(Held {
        prepares: std::sync::atomic::AtomicUsize::new(0),
        sessions: api.sessions.clone(),
        ends_at_prepare: std::sync::Mutex::default(),
        not_ready: std::sync::atomic::AtomicBool::new(false),
        reviews: dir.join("reviews"),
    });
    api.rounds = crate::api::review_round::Rounds::new(held.clone());
    let id = WorkspaceId::random();
    let me = api.peers.me();
    let record = foundry_proto::record::AnyRecord::Workspace(foundry_proto::record::Record {
        owner: me,
        version: 1,
        deleted: false,
        body: foundry_proto::record::Workspace {
            id,
            project: ProjectId(uuid::Uuid::from_u128(5)),
            name: "fac/9-1-g1".into(),
            branch: String::new(),
            base: "main".into(),
            setup: None,
        },
    });
    crate::lock::lock(&api.store).apply(&record, me).unwrap();
    (api, held, id)
}

fn prepares(held: &Held) -> usize {
    held.prepares.load(std::sync::atomic::Ordering::SeqCst)
}

async fn prepared(held: &Held, count: usize) {
    for _ in 0..200 {
        if prepares(held) >= count {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn a_start_on_an_owned_workspace_is_202_and_begins_one_round_per_head_and_k() {
    let dir = tempfile::tempdir().unwrap();
    let (api, held, id) = owned(dir.path());
    let (status, said) = answer(&api, Worker::Review(id), start_body(HEAD, TOKEN, "opus")).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{said}");
    assert!(api.rounds.has(id, HEAD, 1));
    let (status, _) = answer(&api, Worker::Review(id), start_body(HEAD, TOKEN, "opus")).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    tokio::task::yield_now().await;
    assert_eq!(prepares(&held), 1);
}

#[tokio::test]
async fn a_start_for_a_new_head_stops_the_old_round_and_begins_another() {
    let dir = tempfile::tempdir().unwrap();
    let (api, held, id) = owned(dir.path());
    answer(&api, Worker::Review(id), start_body(HEAD, TOKEN, "opus")).await;
    prepared(&held, 1).await;
    let other = "89abcdef0123456789abcdef0123456789abcdef";
    let (status, said) = answer(&api, Worker::Review(id), start_body(other, TOKEN, "opus")).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{said}");
    assert!(api.rounds.has(id, other, 1));
    assert!(!api.rounds.has(id, HEAD, 1));
    prepared(&held, 2).await;
    assert_eq!(prepares(&held), 2);
}

#[tokio::test]
async fn ending_a_workspaces_factory_sessions_stops_its_review_round() {
    let dir = tempfile::tempdir().unwrap();
    let (api, _held, id) = owned(dir.path());
    answer(&api, Worker::Review(id), start_body(HEAD, TOKEN, "opus")).await;
    assert!(api.rounds.has(id, HEAD, 1));
    let (status, said) = answer(&api, Worker::End(id), Bytes::new()).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{said}");
    assert!(!api.rounds.has(id, HEAD, 1));
    assert_eq!(
        api.rounds.state(id, HEAD),
        crate::factory::worker::ReviewState::Lost
    );
}

#[tokio::test]
async fn a_review_start_ends_the_workspaces_factory_sessions_before_prepare_runs() {
    let dir = tempfile::tempdir().unwrap();
    let (api, held, id) = owned(dir.path());
    assert_eq!(api.sessions.factory_ends(id), 0);
    let (status, said) = answer(&api, Worker::Review(id), start_body(HEAD, TOKEN, "opus")).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{said}");
    for _ in 0..100 {
        if prepares(&held) == 1 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(*crate::lock::lock(&held.ends_at_prepare), [1]);
}

#[tokio::test]
async fn archiving_a_workspace_stops_its_review_round() {
    let dir = tempfile::tempdir().unwrap();
    let (api, _held, id) = owned(dir.path());
    answer(&api, Worker::Review(id), start_body(HEAD, TOKEN, "opus")).await;
    assert!(api.rounds.has(id, HEAD, 1));
    let archived = crate::api::actions::archive_workspace(
        axum::extract::State(api.clone()),
        axum::extract::Path(id.to_string()),
        Bytes::from(serde_json::json!({"force": true}).to_string()),
    )
    .await;
    let status = match archived {
        Ok(reply) => reply.status(),
        Err(error) => axum::response::IntoResponse::into_response(error).status(),
    };
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(!api.rounds.has(id, HEAD, 1));
    assert_eq!(
        api.rounds.state(id, HEAD),
        crate::factory::worker::ReviewState::Lost
    );
}

#[tokio::test]
async fn a_round_no_longer_held_is_done_when_the_result_file_names_its_commit() {
    let dir = tempfile::tempdir().unwrap();
    let (api, _held, id) = owned(dir.path());
    let state = |commit: &str| {
        let api = api.clone();
        let body = Bytes::from(serde_json::json!({"commit": commit}).to_string());
        async move {
            let (status, said) = answer(&api, Worker::ReviewState(id), body).await;
            assert_eq!(status, StatusCode::OK, "{said}");
            serde_json::from_str::<Value>(&said).unwrap()["state"]
                .as_str()
                .unwrap()
                .to_owned()
        }
    };
    assert_eq!(state(HEAD).await, "lost");
    let worktree = api.workspaces.worktree(id).await.unwrap();
    let result = worktree.join(crate::workspaces::REVIEW_RESULT);
    std::fs::create_dir_all(result.parent().unwrap()).unwrap();
    std::fs::write(&result, format!("commit: {HEAD}\nexit: 0\n")).unwrap();
    assert_eq!(state(HEAD).await, "done");
    let other = "89abcdef0123456789abcdef0123456789abcdef";
    assert_eq!(state(other).await, "lost");
    std::fs::write(&result, "not a result file\n").unwrap();
    assert_eq!(state(HEAD).await, "lost");
    std::fs::remove_file(&result).unwrap();
    let outside = dir.path().join("outside.txt");
    std::fs::write(&outside, format!("commit: {HEAD}\nexit: 0\n")).unwrap();
    std::os::unix::fs::symlink(&outside, &result).unwrap();
    assert_eq!(state(HEAD).await, "lost");
    std::fs::remove_file(&result).unwrap();
    std::fs::write(&result, format!("commit: {HEAD}\nexit: 0\n")).unwrap();
    answer(&api, Worker::Review(id), start_body(HEAD, TOKEN, "opus")).await;
    assert!(api.rounds.has(id, HEAD, 1));
    assert_ne!(state(HEAD).await, "done");
}

mod review_session_reasons {
    use super::*;

    #[tokio::test]
    async fn a_lost_round_answers_its_state_with_the_workers_sentence() {
        let dir = tempfile::tempdir().unwrap();
        let (api, held, id) = owned(dir.path());
        held.not_ready
            .store(true, std::sync::atomic::Ordering::SeqCst);
        answer(&api, Worker::Review(id), start_body(HEAD, TOKEN, "opus")).await;
        let body = Bytes::from(serde_json::json!({"commit": HEAD}).to_string());
        let mut said = Value::Null;
        for _ in 0..1_000 {
            let (status, text) = answer(&api, Worker::ReviewState(id), body.clone()).await;
            assert_eq!(status, StatusCode::OK, "{text}");
            said = serde_json::from_str(&text).unwrap();
            if said["state"] == "lost" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert_eq!(
            said,
            serde_json::json!({"state": "lost", "why": "the machine has no gateway key"})
        );
    }

    #[tokio::test]
    async fn a_running_round_answers_its_state_with_no_why() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _held, id) = owned(dir.path());
        answer(&api, Worker::Review(id), start_body(HEAD, TOKEN, "opus")).await;
        let body = Bytes::from(serde_json::json!({"commit": HEAD}).to_string());
        let (status, text) = answer(&api, Worker::ReviewState(id), body).await;
        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            serde_json::json!({"state": "running"})
        );
    }
}

#[tokio::test]
async fn a_result_file_that_cannot_be_read_is_an_error_not_lost() {
    let dir = tempfile::tempdir().unwrap();
    let (api, _held, id) = owned(dir.path());
    let worktree = api.workspaces.worktree(id).await.unwrap();
    std::fs::create_dir_all(worktree.join(crate::workspaces::REVIEW_RESULT)).unwrap();
    let body = Bytes::from(serde_json::json!({"commit": HEAD}).to_string());
    let (status, said) = answer(&api, Worker::ReviewState(id), body).await;
    assert!(status.is_server_error(), "{status} {said}");
}

#[tokio::test]
async fn a_review_start_removes_stale_result_files_before_it_answers() {
    let dir = tempfile::tempdir().unwrap();
    let (api, _held, id) = owned(dir.path());
    let worktree = api.workspaces.worktree(id).await.unwrap();
    let files = [
        worktree.join(crate::workspaces::REVIEW_RESULT),
        worktree.join(crate::workspaces::REVIEW_REVIEWED),
    ];
    std::fs::create_dir_all(files[0].parent().unwrap()).unwrap();
    for file in &files {
        std::fs::write(file, format!("commit: {HEAD}\nexit: 0\n")).unwrap();
    }
    let (status, said) = answer(&api, Worker::Review(id), start_body(HEAD, TOKEN, "opus")).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{said}");
    for file in &files {
        assert!(!file.exists(), "{}", file.display());
    }
}

#[tokio::test]
async fn the_review_routes_take_a_commit_by_the_one_commit_id_rule() {
    let dir = tempfile::tempdir().unwrap();
    let (api, _held, id) = owned(dir.path());
    let upper = HEAD.to_ascii_uppercase();
    let long = "a".repeat(64);
    for (commit, ok) in [(upper.as_str(), false), (long.as_str(), true)] {
        assert_eq!(crate::workspaces::is_commit_id(commit), ok, "{commit}");
        let (status, said) =
            answer(&api, Worker::Review(id), start_body(commit, TOKEN, "opus")).await;
        let accepted = status == StatusCode::ACCEPTED;
        assert_eq!(accepted, ok, "{commit}: {status} {said}");
        let body = Bytes::from(serde_json::json!({"commit": commit}).to_string());
        let (status, said) = answer(&api, Worker::ReviewState(id), body).await;
        assert_eq!(status == StatusCode::OK, ok, "{commit}: {status} {said}");
    }
}

#[tokio::test]
async fn the_state_of_a_commit_with_no_round_is_lost_and_a_bad_commit_is_422() {
    let dir = tempfile::tempdir().unwrap();
    let api = api(dir.path());
    let id = WorkspaceId::random();
    let (status, said) = answer(
        &api,
        Worker::ReviewState(id),
        Bytes::from(serde_json::json!({"commit": HEAD}).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{said}");
    assert_eq!(
        serde_json::from_str::<Value>(&said).unwrap(),
        serde_json::json!({"state": "lost"})
    );
    let (status, _) = answer(
        &api,
        Worker::ReviewState(id),
        Bytes::from(serde_json::json!({"commit": "HEAD"}).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

mod built_in_review {
    use super::*;
    use crate::review_prompts::{Persona, Prompts};
    use crate::workspaces::BuiltInReview;

    fn start(prompts: Prompts) -> Bytes {
        let mut body: serde_json::Value =
            serde_json::from_slice(&start_body(HEAD, TOKEN, "opus")).unwrap();
        body["review"]["built_in"] = serde_json::to_value(BuiltInReview {
            prompts,
            pull_request: "a title".into(),
            issue: "an issue".into(),
            comments: Vec::new(),
        })
        .unwrap();
        Bytes::from(body.to_string())
    }

    fn with_a_later_persona(on: bool) -> Prompts {
        let mut prompts = Prompts::built_in();
        prompts.personas.push(Persona {
            id: "from-a-later-build".into(),
            name: "Later".into(),
            prompt: "Look.".into(),
            on,
        });
        prompts
    }

    #[tokio::test]
    async fn a_persona_this_machine_does_not_know_is_refused_only_while_it_is_on() {
        let dir = tempfile::tempdir().unwrap();
        let (api, held, id) = owned(dir.path());

        let (status, said) =
            answer(&api, Worker::Review(id), start(with_a_later_persona(true))).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{said}");
        assert!(said.contains("from-a-later-build"), "{said}");
        assert!(!said.contains(TOKEN), "{said}");
        assert!(!api.rounds.has(id, HEAD, 1));
        assert_eq!(prepares(&held), 0);

        let (status, said) =
            answer(&api, Worker::Review(id), start(with_a_later_persona(false))).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{said}");
        prepared(&held, 1).await;
    }

    #[tokio::test]
    async fn shared_rules_or_a_checker_this_machine_cannot_read_answers_to_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (api, held, id) = owned(dir.path());
        let shared = Prompts {
            shared: "Answer as you like.".into(),
            ..Prompts::built_in()
        };
        let checker = Prompts {
            checker: "Answer as you like.".into(),
            ..Prompts::built_in()
        };
        for (prompts, named) in [(shared, "the shared rules"), (checker, "the checker")] {
            let (status, said) = answer(&api, Worker::Review(id), start(prompts)).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{said}");
            assert!(said.contains(named), "{said}");
        }
        assert_eq!(prepares(&held), 0);
    }

    #[tokio::test]
    async fn a_start_removes_what_an_earlier_built_in_review_left() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _held, id) = owned(dir.path());
        let worktree = api.workspaces.worktree(id).await.unwrap();
        let files = [
            worktree.join(crate::workspaces::REVIEW_PAST),
            worktree.join(crate::workspaces::REVIEW_FOUND),
        ];
        std::fs::create_dir_all(files[0].parent().unwrap()).unwrap();
        for file in &files {
            std::fs::write(file, "{}").unwrap();
        }

        let (status, said) = answer(&api, Worker::Review(id), start(Prompts::built_in())).await;

        assert_eq!(status, StatusCode::ACCEPTED, "{said}");
        for file in &files {
            assert!(!file.exists(), "{}", file.display());
        }
    }
}
