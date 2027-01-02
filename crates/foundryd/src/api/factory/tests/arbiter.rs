use std::sync::Mutex;

use axum::http::StatusCode;

use super::*;
use crate::api::arbiter::RESULT_PATH;
use crate::store::Store;
use crate::sync::Peers;

const TOKEN: &str = "ghs_arbiterRouteToken0123456789abcdefXYZ";
pub(super) const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
const BASE: &str = "89abcdef0123456789abcdef0123456789abcdef";

struct NoDial;

impl crate::sync::Dialer for NoDial {
    fn dial(
        &self,
        _: &foundry_proto::settings::Machine,
    ) -> futures::future::BoxFuture<'static, std::io::Result<crate::sync::Conn>> {
        Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
    }
}

pub(super) fn owned(dir: &std::path::Path) -> (Api, WorkspaceId) {
    let me = MachineId::random();
    let store = Arc::new(Mutex::new(
        Store::open(dir.join("foundry.db")).expect("a store opens"),
    ));
    let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
    let terminals = Arc::new(crate::terminals::Terminals::new(
        me,
        store.clone(),
        dir,
        dir.join("no-holder"),
    ));
    let workspaces = Arc::new(crate::workspaces::Workspaces::new(
        me,
        store.clone(),
        dir,
        terminals.clone(),
    ));
    let sessions = Arc::new(crate::sessions::Sessions::new(
        me,
        store.clone(),
        terminals.clone(),
        dir,
        crate::sessions::Config {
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
    let mut api = Api::new(store, peers, terminals, workspaces, sessions, Vec::new());
    api.secrets = Some(Arc::new(crate::secrets::MemorySecrets::default()));
    let id = WorkspaceId::random();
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
    (api, id)
}

pub(super) fn start(change: impl FnOnce(&mut Value)) -> Bytes {
    let mut body = serde_json::json!({
        "project": uuid::Uuid::from_u128(5).to_string(),
        "effort": "high",
        "token": TOKEN,
        "login": "foundry-arbiter",
        "repo": "rawphp/softfac",
        "pull_request": 12,
        "issue_body": "Make the widget turn.",
        "title": "feat: the widget turns",
        "pull_request_body": "Closes #9",
        "findings": ["f1 | blocker | src/a.rs:3 | b is unused | remove b"],
        "message": "f1 is wrong",
        "base": BASE,
        "head": HEAD,
        "run": "9-1-a1",
    });
    change(&mut body);
    Bytes::from(body.to_string())
}

pub(super) fn state(commit: &str) -> Bytes {
    Bytes::from(serde_json::json!({ "commit": commit }).to_string())
}

pub(super) async fn answer(api: &Api, worker: Worker, body: Bytes) -> (StatusCode, String) {
    let response = here(api, worker, body).await;
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

pub(super) async fn archive(api: &Api, id: WorkspaceId, force: bool) -> StatusCode {
    crate::api::actions::archive_workspace(
        axum::extract::State(api.clone()),
        axum::extract::Path(id.to_string()),
        Bytes::from(serde_json::json!({ "force": force }).to_string()),
    )
    .await
    .unwrap_or_else(IntoResponse::into_response)
    .status()
}

pub(super) fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

pub(super) async fn a_repo_in(api: &Api, id: WorkspaceId) -> (std::path::PathBuf, String) {
    let worktree = api.workspaces.worktree(id).await.unwrap();
    std::fs::create_dir_all(&worktree).unwrap();
    git(&worktree, &["init", "-q", "-b", "main"]);
    std::fs::write(worktree.join(".gitignore"), ".factory/\n").unwrap();
    std::fs::write(worktree.join("a.rs"), "fn a() {}\n").unwrap();
    git(&worktree, &["add", "."]);
    git(&worktree, &["commit", "-q", "-m", "one"]);
    let head = git(&worktree, &["rev-parse", "HEAD"]);
    (worktree, head)
}

#[tokio::test]
async fn a_start_on_an_owned_workspace_is_202_and_begins_one_ruling_per_run_and_head() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());

    let (status, said) = answer(&api, Worker::Arbiter(id), start(|_| {})).await;

    assert_eq!(status, StatusCode::ACCEPTED, "{said}");
    assert!(api.arbiters.has(id, "9-1-a1", HEAD));
    assert!(!said.contains(TOKEN));
}

#[tokio::test]
async fn a_start_with_no_token_is_taken_so_the_ruling_can_name_the_missing_token() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());

    let (status, said) = answer(
        &api,
        Worker::Arbiter(id),
        start(|body| body["token"] = "".into()),
    )
    .await;

    assert_eq!(status, StatusCode::ACCEPTED, "{said}");
}

#[tokio::test]
async fn a_workspace_this_machine_does_not_own_is_404() {
    let dir = tempfile::tempdir().unwrap();
    let (api, _) = owned(dir.path());

    let (status, said) = answer(&api, Worker::Arbiter(WorkspaceId::random()), start(|_| {})).await;

    assert_eq!(status, StatusCode::NOT_FOUND, "{said}");
    assert!(!said.contains(TOKEN), "{said}");
}

#[tokio::test]
async fn a_bad_head_base_run_repo_effort_or_finding_is_422() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());
    type Change = Box<dyn Fn(&mut Value)>;
    let bad: Vec<Change> = vec![
        Box::new(|body| body["head"] = "abc123".into()),
        Box::new(|body| body["base"] = "main".into()),
        Box::new(|body| body["run"] = "9-1".into()),
        Box::new(|body| body["run"] = "9-1-g1".into()),
        Box::new(|body| body["repo"] = "not a repo".into()),
        Box::new(|body| body["effort"] = "two words".into()),
        Box::new(|body| body["findings"] = serde_json::json!([])),
        Box::new(|body| body["findings"] = serde_json::json!(["f1 has no fields"])),
    ];
    for change in bad {
        let (status, said) = answer(&api, Worker::Arbiter(id), start(change)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{said}");
        assert!(!said.contains(TOKEN), "{said}");
    }
    assert!(!api.arbiters.has(id, "9-1-a1", HEAD));
}

#[tokio::test]
async fn a_malformed_body_is_refused_with_a_fixed_sentence_that_quotes_nothing_sent() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());
    for body in [
        start(|body| body[TOKEN] = "x".into()),
        start(|body| body["pull_request"] = TOKEN.into()),
        Bytes::from(serde_json::json!({ "commit": [TOKEN] }).to_string()),
    ] {
        for worker in [Worker::Arbiter(id), Worker::ArbiterState(id)] {
            let (status, said) = answer(&api, worker, body.clone()).await;
            assert!(status.is_client_error(), "{status}");
            assert!(!said.contains(TOKEN), "{said}");
        }
    }
}

#[tokio::test]
async fn the_state_with_no_ruling_and_no_workspace_is_lost_and_a_bad_commit_is_422() {
    let dir = tempfile::tempdir().unwrap();
    let (api, _) = owned(dir.path());
    let id = WorkspaceId::random();

    let (status, said) = answer(&api, Worker::ArbiterState(id), state(HEAD)).await;

    assert_eq!(status, StatusCode::OK, "{said}");
    assert_eq!(
        serde_json::from_str::<Value>(&said).unwrap()["state"],
        "lost"
    );
    let (status, _) = answer(&api, Worker::ArbiterState(id), state("HEAD")).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn after_a_restart_a_result_that_names_the_head_is_done_with_its_text_head_and_status() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());
    let (worktree, head) = a_repo_in(&api, id).await;
    std::fs::create_dir_all(worktree.join(".factory")).unwrap();
    let result = format!("head {head}\nruling f1 wrong: b is used\ncomment https://x/1\n");
    std::fs::write(worktree.join(RESULT_PATH), &result).unwrap();
    std::fs::write(worktree.join("a.rs"), "fn a() { }\n").unwrap();

    let (status, said) = answer(&api, Worker::ArbiterState(id), state(&head)).await;

    assert_eq!(status, StatusCode::OK, "{said}");
    let read: crate::factory::worker::RulingRead = serde_json::from_str(&said).unwrap();
    assert_eq!(read.state, crate::factory::worker::RulingState::Done);
    assert_eq!(read.result.as_deref(), Some(result.as_str()));
    assert_eq!(read.head, head);
    assert_eq!(read.status, vec!["a.rs".to_owned()]);
}

#[tokio::test]
async fn a_results_transcript_is_answered_beside_a_result_that_does_not_hold_it() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());
    let (worktree, head) = a_repo_in(&api, id).await;
    std::fs::create_dir_all(worktree.join(".factory")).unwrap();
    std::fs::write(
        worktree.join(RESULT_PATH),
        format!("head {head}\nrun 9-1-a1\ntranscript /t/r.jsonl\nruling f1 wrong: no\n"),
    )
    .unwrap();

    let (status, said) = answer(&api, Worker::ArbiterState(id), state(&head)).await;

    assert_eq!(status, StatusCode::OK, "{said}");
    let read: crate::factory::worker::RulingRead = serde_json::from_str(&said).unwrap();
    assert_eq!(read.transcript.as_deref(), Some("/t/r.jsonl"));
    assert_eq!(
        read.result,
        Some(format!("head {head}\nrun 9-1-a1\nruling f1 wrong: no\n"))
    );
}

#[tokio::test]
async fn after_a_restart_a_result_for_another_head_or_none_is_lost() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());
    let (worktree, head) = a_repo_in(&api, id).await;

    let (_, said) = answer(&api, Worker::ArbiterState(id), state(&head)).await;
    let read: crate::factory::worker::RulingRead = serde_json::from_str(&said).unwrap();
    assert_eq!(
        read.state,
        crate::factory::worker::RulingState::Lost,
        "{said}"
    );
    assert_eq!(read.result, None);

    std::fs::create_dir_all(worktree.join(".factory")).unwrap();
    std::fs::write(worktree.join(RESULT_PATH), format!("head {BASE}\n")).unwrap();
    let (_, said) = answer(&api, Worker::ArbiterState(id), state(&head)).await;
    let read: crate::factory::worker::RulingRead = serde_json::from_str(&said).unwrap();
    assert_eq!(
        read.state,
        crate::factory::worker::RulingState::Lost,
        "{said}"
    );
    assert_eq!(read.result, None);
    assert_eq!(read.head, head);
}

#[tokio::test]
async fn the_state_answer_hides_a_secret_in_the_result() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());
    let (worktree, head) = a_repo_in(&api, id).await;
    std::fs::create_dir_all(worktree.join(".factory")).unwrap();
    std::fs::write(
        worktree.join(RESULT_PATH),
        format!("head {head}\nruling f1 wrong: see https://bot:pw0123@github.com/a\n"),
    )
    .unwrap();

    let (status, said) = answer(&api, Worker::ArbiterState(id), state(&head)).await;

    assert_eq!(status, StatusCode::OK, "{said}");
    assert!(!said.contains("pw0123"), "{said}");
}

#[tokio::test]
async fn ending_the_workspace_stops_its_ruling() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());
    answer(&api, Worker::Arbiter(id), start(|_| {})).await;
    assert!(api.arbiters.has(id, "9-1-a1", HEAD));

    let (status, said) = answer(&api, Worker::End(id), Bytes::new()).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{said}");
    assert!(!api.arbiters.has(id, "9-1-a1", HEAD));
}

#[tokio::test]
async fn archiving_a_workspace_stops_its_ruling() {
    let dir = tempfile::tempdir().unwrap();
    let (api, _held, id) = held(dir.path());
    answer(&api, Worker::Arbiter(id), start(|_| {})).await;
    assert!(api.arbiters.has(id, "9-1-a1", HEAD));

    assert_eq!(archive(&api, id, true).await, StatusCode::NO_CONTENT);

    assert!(!api.arbiters.has(id, "9-1-a1", HEAD));
}

pub(super) struct Held {
    go: tokio::sync::Notify,
    elsewhere: std::path::PathBuf,
}

impl crate::api::session_job::SessionHost<crate::api::arbiter::Arbiter> for Arc<Held> {
    fn prepare(
        &self,
        _: WorkspaceId,
        _: crate::api::arbiter::Files,
    ) -> futures::future::BoxFuture<
        'static,
        Result<std::path::PathBuf, crate::api::session_job::Unprepared>,
    > {
        let held = self.clone();
        Box::pin(async move {
            held.go.notified().await;
            Ok(held.elsewhere.clone())
        })
    }

    fn start(
        &self,
        _: WorkspaceId,
        _: crate::sessions::factory::ArbiterStart,
        _: crate::factory::messages::Message,
        _: Arc<std::sync::atomic::AtomicBool>,
    ) -> futures::future::BoxFuture<'static, Result<SessionId, String>> {
        Box::pin(futures::future::pending())
    }

    fn look(
        &self,
        _: SessionId,
    ) -> futures::future::BoxFuture<'static, crate::api::session_job::Look> {
        Box::pin(futures::future::pending())
    }

    fn transcript(&self, _: SessionId) -> Option<String> {
        None
    }

    fn end(&self, _: WorkspaceId) -> futures::future::BoxFuture<'static, ()> {
        Box::pin(async {})
    }
}

struct Waits;

impl crate::api::review_round::RoundHost for Waits {
    fn prepare(
        &self,
        _: WorkspaceId,
        _: ReviewSetup,
    ) -> futures::future::BoxFuture<
        'static,
        Result<std::path::PathBuf, crate::api::review_round::Unprepared>,
    > {
        Box::pin(futures::future::pending())
    }

    fn env(
        &self,
        _: String,
    ) -> futures::future::BoxFuture<
        'static,
        Result<Vec<(String, String)>, crate::api::review_round::Unprepared>,
    > {
        Box::pin(futures::future::pending())
    }

    fn personas(
        &self,
        _: crate::api::review_round::Panel,
        _: Arc<std::sync::atomic::AtomicBool>,
    ) -> futures::future::BoxFuture<'static, Result<crate::review_gate::run::Reviewed, String>>
    {
        Box::pin(futures::future::pending())
    }

    fn program(&self) -> std::path::PathBuf {
        "foundryd".into()
    }

    fn reviews(&self) -> std::path::PathBuf {
        "reviews".into()
    }

    fn start(
        &self,
        _: WorkspaceId,
        _: GateStart,
        _repo: String,
        _: crate::factory::messages::Message,
        _: Arc<std::sync::atomic::AtomicBool>,
    ) -> futures::future::BoxFuture<'static, Result<SessionId, String>> {
        Box::pin(futures::future::pending())
    }

    fn send(
        &self,
        _: SessionId,
        _: crate::factory::messages::Message,
    ) -> futures::future::BoxFuture<'static, Result<u64, SendRefused>> {
        Box::pin(futures::future::pending())
    }

    fn end(&self, _: WorkspaceId) -> futures::future::BoxFuture<'static, ()> {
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

pub(super) fn held(dir: &std::path::Path) -> (Api, Arc<Held>, WorkspaceId) {
    let (mut api, id) = owned(dir);
    let elsewhere = dir.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let held = Arc::new(Held {
        go: tokio::sync::Notify::new(),
        elsewhere,
    });
    api.arbiters = crate::api::arbiter::Rulings::new(Arc::new(held.clone()));
    api.rounds = crate::api::review_round::Rounds::new(Arc::new(Waits));
    (api, held, id)
}

pub(super) fn review_body() -> Bytes {
    Bytes::from(
        serde_json::json!({
            "project": uuid::Uuid::from_u128(5).to_string(),
            "model": "opus",
            "effort": "high",
            "review": {
                "repo": "rawphp/softfac", "pr": 12, "issue": 9, "attempt": 1, "k": 1,
                "base": "main", "head": HEAD, "title": "t", "body": "b",
                "poster": "bot", "token": TOKEN,
            },
        })
        .to_string(),
    )
}

async fn read_state(api: &Api, id: WorkspaceId, head: &str) -> (StatusCode, String) {
    answer(api, Worker::ArbiterState(id), state(head)).await
}

mod codex_builds_tests;

mod ruling_stop {
    use super::*;

    fn stop_said(said: &str) -> String {
        let read: Value = serde_json::from_str(said).unwrap();
        read["stop"].as_str().unwrap_or_default().to_owned()
    }

    #[tokio::test]
    async fn stopping_a_running_ruling_answers_before_post_and_ends_it() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _held, id) = held(dir.path());
        answer(&api, Worker::Arbiter(id), start(|_| {})).await;
        assert!(api.arbiters.running(id, HEAD));
        let ended = api.sessions.factory_ends(id);

        let (status, said) = answer(&api, Worker::ArbiterStop(id), Bytes::new()).await;

        assert_eq!(status, StatusCode::OK, "{said}");
        assert_eq!(stop_said(&said), "before_post", "{said}");
        assert!(!api.arbiters.running(id, HEAD));
        assert_eq!(api.sessions.factory_ends(id), ended + 1);
        assert!(!said.contains(TOKEN), "{said}");
    }

    #[tokio::test]
    async fn stopping_a_workspace_with_no_ruling_answers_before_post() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());

        let (status, said) = answer(&api, Worker::ArbiterStop(id), Bytes::new()).await;

        assert_eq!(status, StatusCode::OK, "{said}");
        assert_eq!(stop_said(&said), "before_post", "{said}");
    }

    #[tokio::test]
    async fn a_start_after_a_stop_before_the_post_is_refused_as_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _held, id) = held(dir.path());
        answer(&api, Worker::Arbiter(id), start(|_| {})).await;
        answer(&api, Worker::ArbiterStop(id), Bytes::new()).await;

        let (status, said) = answer(&api, Worker::Arbiter(id), start(|_| {})).await;

        assert_eq!(status, StatusCode::CONFLICT, "{said}");
        let read: Value = serde_json::from_str(&said).unwrap();
        assert_eq!(
            read["error"],
            crate::factory::arbiter::RULING_STOPPED,
            "{said}"
        );
        assert!(!said.contains(TOKEN), "{said}");
        assert!(!api.arbiters.running(id, HEAD));
    }

    #[tokio::test]
    async fn stopping_a_workspace_this_machine_does_not_own_is_404() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _) = owned(dir.path());

        let (status, said) = answer(
            &api,
            Worker::ArbiterStop(WorkspaceId::random()),
            Bytes::new(),
        )
        .await;

        assert_eq!(status, StatusCode::NOT_FOUND, "{said}");
    }
}

mod one_job_per_workspace {
    use super::*;

    #[tokio::test]
    async fn a_ruling_on_the_head_is_running_even_beside_a_result_that_names_the_head() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _held, id) = held(dir.path());
        let (worktree, head) = a_repo_in(&api, id).await;
        std::fs::create_dir_all(worktree.join(".factory")).unwrap();
        std::fs::write(
            worktree.join(RESULT_PATH),
            format!("head {head}\nfailed timed-out\n"),
        )
        .unwrap();
        let (status, said) = answer(
            &api,
            Worker::Arbiter(id),
            start(|body| body["head"] = head.clone().into()),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{said}");

        let (status, said) = read_state(&api, id, &head).await;

        assert_eq!(status, StatusCode::OK, "{said}");
        let read: crate::factory::worker::RulingRead = serde_json::from_str(&said).unwrap();
        assert_eq!(read.state, crate::factory::worker::RulingState::Running);
        assert_eq!(read.result, None);
    }

    #[tokio::test]
    async fn a_git_read_that_fails_is_503() {
        let dir = tempfile::tempdir().unwrap();
        let (api, id) = owned(dir.path());
        let (worktree, head) = a_repo_in(&api, id).await;
        std::fs::remove_dir_all(worktree.join(".git")).unwrap();
        std::fs::write(worktree.join(".git"), "gitdir: /nowhere/at/all\n").unwrap();

        let (status, said) = read_state(&api, id, &head).await;

        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{said}");
    }

    #[tokio::test]
    async fn a_ruling_that_ends_while_the_file_is_read_answers_running_not_lost() {
        let dir = tempfile::tempdir().unwrap();
        let (api, held, id) = held(dir.path());
        let (_, head) = a_repo_in(&api, id).await;
        answer(
            &api,
            Worker::Arbiter(id),
            start(|body| {
                body["head"] = head.clone().into();
                body["token"] = "".into();
            }),
        )
        .await;
        assert!(api.arbiters.running(id, &head));
        let (unlock, locked) = tokio::sync::oneshot::channel::<()>();
        let (taken, take) = tokio::sync::oneshot::channel::<()>();
        let workspaces = api.workspaces.clone();
        let lock = tokio::spawn(async move {
            workspaces
                .start_in(id, move |_| async move {
                    taken.send(()).unwrap();
                    locked.await.ok();
                    Ok::<_, ApiError>(())
                })
                .await
        });
        take.await.unwrap();
        let asking = {
            let (api, head) = (api.clone(), head.clone());
            tokio::spawn(async move { read_state(&api, id, &head).await })
        };
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        held.go.notify_one();
        for _ in 0..200 {
            if !api.arbiters.running(id, &head) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert!(!api.arbiters.running(id, &head));
        unlock.send(()).unwrap();
        assert!(lock.await.unwrap().is_ok());

        let (status, said) = asking.await.unwrap();

        assert_eq!(status, StatusCode::OK, "{said}");
        let read: crate::factory::worker::RulingRead = serde_json::from_str(&said).unwrap();
        assert_eq!(read.state, crate::factory::worker::RulingState::Running);
    }

    #[tokio::test]
    async fn a_start_for_another_run_replaces_the_running_ruling() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _held, id) = held(dir.path());
        answer(&api, Worker::Arbiter(id), start(|_| {})).await;

        let (status, said) = answer(
            &api,
            Worker::Arbiter(id),
            start(|body| body["run"] = "9-1-a2".into()),
        )
        .await;

        assert_eq!(status, StatusCode::ACCEPTED, "{said}");
        assert!(api.arbiters.has(id, "9-1-a2", HEAD));
        assert!(!api.arbiters.has(id, "9-1-a1", HEAD));
    }

    #[tokio::test]
    async fn a_review_start_stops_a_ruling_in_the_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _held, id) = held(dir.path());
        answer(&api, Worker::Arbiter(id), start(|_| {})).await;
        assert!(api.arbiters.has(id, "9-1-a1", HEAD));

        let (status, said) = answer(&api, Worker::Review(id), review_body()).await;

        assert_eq!(status, StatusCode::ACCEPTED, "{said}");
        assert!(api.rounds.has(id, HEAD, 1));
        assert!(!api.arbiters.has(id, "9-1-a1", HEAD));
    }

    #[tokio::test]
    async fn a_ruling_start_stops_a_review_round_in_the_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _held, id) = held(dir.path());
        answer(&api, Worker::Review(id), review_body()).await;
        assert!(api.rounds.has(id, HEAD, 1));

        let (status, said) = answer(&api, Worker::Arbiter(id), start(|_| {})).await;

        assert_eq!(status, StatusCode::ACCEPTED, "{said}");
        assert!(api.arbiters.has(id, "9-1-a1", HEAD));
        assert!(!api.rounds.has(id, HEAD, 1));
    }

    #[tokio::test]
    async fn a_factory_start_or_resume_on_an_unknown_provider_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _held, id) = held(dir.path());
        let body = |provider: &str| {
            Bytes::from(
                serde_json::json!({
                    "project": uuid::Uuid::from_u128(5).to_string(),
                    "model": "gpt-5.5",
                    "effort": "high",
                    "message": { "line": "Read the brief" },
                    "login": "octocat",
                    "run": "octocat__spoon-knife__9__1",
                    "provider": provider,
                })
                .to_string(),
            )
        };
        let gemini = body("gemini");
        for refused in [
            super::super::start(&api, id, &gemini).await,
            super::super::resume(&api, SessionId::random(), &gemini).await,
        ] {
            let refused = refused.unwrap_or_else(IntoResponse::into_response);
            assert_eq!(refused.status(), StatusCode::UNPROCESSABLE_ENTITY);
            let said = axum::body::to_bytes(refused.into_body(), usize::MAX)
                .await
                .unwrap();
            let said = String::from_utf8_lossy(&said);
            assert!(
                said.contains("no provider this build knows is named"),
                "{said}"
            );
        }
        assert!(read_start(&body("codex")).is_ok());
    }

    #[tokio::test]
    async fn a_session_start_while_a_ruling_runs_is_409_and_the_ruling_keeps_running() {
        let dir = tempfile::tempdir().unwrap();
        let (api, _held, id) = held(dir.path());
        answer(&api, Worker::Arbiter(id), start(|_| {})).await;
        let body = Bytes::from(
            serde_json::json!({
                "project": uuid::Uuid::from_u128(5).to_string(),
                "model": "opus",
                "effort": "high",
                "message": { "line": "Read the gate brief" },
            })
            .to_string(),
        );

        let (status, said) = answer(&api, Worker::Start(id), body).await;

        assert_eq!(status, StatusCode::CONFLICT, "{said}");
        assert!(api.arbiters.running(id, HEAD));
    }
}
