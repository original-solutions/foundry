use std::sync::atomic::{AtomicUsize, Ordering};

use axum::http::StatusCode;

use super::arbiter::{HEAD, a_repo_in, answer, archive, git, held, owned};
use super::*;
use crate::api::director::{Director, Directors, Files};
use crate::api::session_job::{SessionHost, Unprepared};
use crate::factory::worker::{DirectorCitation, DirectorRead, DirectorResult, DirectorState};

const RESULT: &str = crate::factory::worker::FactoryFile::DirectorResult.path();
const TOKEN: &str = "ghs_directorRouteToken0123456789abcdefXYZ";

#[derive(Default)]
pub(super) struct Waits {
    prepared: AtomicUsize,
}

impl SessionHost<Director> for Arc<Waits> {
    fn prepare(
        &self,
        _: WorkspaceId,
        _: Files,
    ) -> futures::future::BoxFuture<'static, Result<std::path::PathBuf, Unprepared>> {
        self.prepared.fetch_add(1, Ordering::SeqCst);
        Box::pin(futures::future::pending())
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

    fn look(&self, _: SessionId) -> futures::future::BoxFuture<'static, crate::api::arbiter::Look> {
        Box::pin(futures::future::pending())
    }

    fn transcript(&self, _: SessionId) -> Option<String> {
        None
    }

    fn end(&self, _: WorkspaceId) -> futures::future::BoxFuture<'static, ()> {
        Box::pin(async {})
    }
}

pub(super) fn waiting(api: &mut Api) -> Arc<Waits> {
    let waits = Arc::new(Waits::default());
    api.directors = Directors::new(Arc::new(waits.clone()));
    waits
}

pub(super) fn start(change: impl FnOnce(&mut Value)) -> Bytes {
    let mut body = serde_json::json!({
        "run": "9-1-d1",
        "project": uuid::Uuid::from_u128(5).to_string(),
        "effort": "high",
        "head": HEAD,
        "request": {
            "issue": 9,
            "title": "feat: the widget turns",
            "issue_body": "Make the widget turn.",
            "instructor_comments": [{ "author": "tom", "body": "turn it left" }],
            "other_comments": [],
            "pull_request": null,
            "question": "Which way does it turn?",
            "learnings": [{ "number": 1, "text": "widgets turn left" }],
        },
    });
    change(&mut body);
    Bytes::from(body.to_string())
}

fn state(commit: &str) -> Bytes {
    state_of("9-1-d1", commit)
}

fn state_of(run: &str, commit: &str) -> Bytes {
    Bytes::from(serde_json::json!({ "run": run, "commit": commit }).to_string())
}

fn write_result(worktree: &std::path::Path, head: &str, value: Value) -> String {
    std::fs::create_dir_all(worktree.join(".factory")).unwrap();
    let text = format!("head {head}\nrun 9-1-d1\n{value}\n");
    std::fs::write(worktree.join(RESULT), &text).unwrap();
    text
}

#[tokio::test]
async fn a_start_on_an_owned_workspace_is_202_and_begins_one_job() {
    let dir = tempfile::tempdir().unwrap();
    let (mut api, id) = owned(dir.path());
    let waits = waiting(&mut api);

    let (status, said) = answer(&api, Worker::Director(id), start(|_| {})).await;

    assert_eq!(status, StatusCode::ACCEPTED, "{said}");
    assert!(api.directors.has(id, "9-1-d1", HEAD));
    tokio::task::yield_now().await;
    assert_eq!(waits.prepared.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_start_sent_twice_is_202_both_times_and_begins_one_job() {
    let dir = tempfile::tempdir().unwrap();
    let (mut api, id) = owned(dir.path());
    let waits = waiting(&mut api);

    let (first, _) = answer(&api, Worker::Director(id), start(|_| {})).await;
    tokio::task::yield_now().await;
    let (second, said) = answer(&api, Worker::Director(id), start(|_| {})).await;
    tokio::task::yield_now().await;

    assert_eq!(first, StatusCode::ACCEPTED);
    assert_eq!(second, StatusCode::ACCEPTED, "{said}");
    assert_eq!(waits.prepared.load(Ordering::SeqCst), 1);
    assert!(api.directors.has(id, "9-1-d1", HEAD));
}

#[tokio::test]
async fn a_start_with_another_run_stops_the_old_job() {
    let dir = tempfile::tempdir().unwrap();
    let (mut api, id) = owned(dir.path());
    waiting(&mut api);

    answer(&api, Worker::Director(id), start(|_| {})).await;
    let (status, said) = answer(
        &api,
        Worker::Director(id),
        start(|body| body["run"] = "9-2-d1".into()),
    )
    .await;

    assert_eq!(status, StatusCode::ACCEPTED, "{said}");
    assert!(!api.directors.has(id, "9-1-d1", HEAD));
    assert!(api.directors.has(id, "9-2-d1", HEAD));
}

#[tokio::test]
async fn a_start_neither_stops_nor_waits_on_a_ruling_in_the_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let (mut api, _held, id) = held(dir.path());
    waiting(&mut api);
    let (status, said) = answer(&api, Worker::Arbiter(id), super::arbiter::start(|_| {})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{said}");

    let (status, said) = answer(&api, Worker::Director(id), start(|_| {})).await;

    assert_eq!(status, StatusCode::ACCEPTED, "{said}");
    assert!(api.arbiters.has(id, "9-1-a1", HEAD));
    assert!(api.directors.has(id, "9-1-d1", HEAD));
}

#[tokio::test]
async fn ending_a_workspaces_factory_sessions_stops_its_director() {
    let dir = tempfile::tempdir().unwrap();
    let (mut api, id) = owned(dir.path());
    waiting(&mut api);
    answer(&api, Worker::Director(id), start(|_| {})).await;
    assert!(api.directors.has(id, "9-1-d1", HEAD));

    let (status, said) = answer(&api, Worker::End(id), Bytes::new()).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{said}");
    assert!(!api.directors.has(id, "9-1-d1", HEAD));
}

#[tokio::test(flavor = "multi_thread")]
async fn ending_factory_sessions_stops_the_director_before_it_ends_any_session() {
    let dir = tempfile::tempdir().unwrap();
    let (mut api, id) = owned(dir.path());
    waiting(&mut api);
    answer(&api, Worker::Director(id), start(|_| {})).await;
    assert!(api.directors.has(id, "9-1-d1", HEAD));

    let sessions = api.sessions.clone();
    let held = sessions.hold_factory_ends();
    let end = tokio::spawn({
        let api = api.clone();
        async move { answer(&api, Worker::End(id), Bytes::new()).await }
    });
    for _ in 0..2000 {
        if !api.directors.has(id, "9-1-d1", HEAD) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let at_work = api.directors.has(id, "9-1-d1", HEAD);
    let ended = end.is_finished();
    drop(held);
    let (status, said) = end.await.unwrap();

    assert!(!at_work, "the sessions were ended before the director");
    assert!(!ended, "the end did not wait for the sessions");
    assert_eq!(status, StatusCode::NO_CONTENT, "{said}");
    assert_eq!(api.sessions.factory_ends(id), 1);
}

#[tokio::test]
async fn archiving_a_workspace_stops_its_director() {
    let dir = tempfile::tempdir().unwrap();
    let (mut api, id) = owned(dir.path());
    waiting(&mut api);
    answer(&api, Worker::Director(id), start(|_| {})).await;
    assert!(api.directors.has(id, "9-1-d1", HEAD));

    assert_eq!(archive(&api, id, true).await, StatusCode::NO_CONTENT);

    assert!(!api.directors.has(id, "9-1-d1", HEAD));
}

#[tokio::test]
async fn a_refused_archive_leaves_the_director_at_work() {
    let dir = tempfile::tempdir().unwrap();
    let (mut api, id) = owned(dir.path());
    waiting(&mut api);
    let source = dir.path().join("source");
    std::fs::create_dir(&source).unwrap();
    git(&source, &["init", "-q", "-b", "main"]);
    git(&source, &["commit", "-q", "--allow-empty", "-m", "one"]);
    let clone = crate::workspaces::clone_path(dir.path(), ProjectId(uuid::Uuid::from_u128(5)));
    let worktree = api.workspaces.worktree(id).await.unwrap();
    git(
        &source,
        &["clone", "-q", "--bare", ".", clone.to_str().unwrap()],
    );
    git(
        &clone,
        &["worktree", "add", "-q", worktree.to_str().unwrap(), "main"],
    );
    std::fs::write(worktree.join("unsaved.rs"), "fn a() {}\n").unwrap();
    answer(&api, Worker::Director(id), start(|_| {})).await;
    assert!(api.directors.has(id, "9-1-d1", HEAD));

    assert_eq!(archive(&api, id, false).await, StatusCode::CONFLICT);

    assert!(api.directors.has(id, "9-1-d1", HEAD));
}

#[tokio::test]
async fn a_workspace_this_machine_does_not_own_is_404() {
    let dir = tempfile::tempdir().unwrap();
    let (mut api, _) = owned(dir.path());
    waiting(&mut api);
    let id = WorkspaceId::random();

    let (status, said) = answer(&api, Worker::Director(id), start(|_| {})).await;

    assert_eq!(status, StatusCode::NOT_FOUND, "{said}");
    assert!(!api.directors.has(id, "9-1-d1", HEAD));
}

#[tokio::test]
async fn a_token_or_login_field_is_refused_and_never_quoted() {
    let dir = tempfile::tempdir().unwrap();
    let (mut api, id) = owned(dir.path());
    waiting(&mut api);
    type Change = Box<dyn Fn(&mut Value)>;
    let sent: Vec<Change> = vec![
        Box::new(|body| body["token"] = TOKEN.into()),
        Box::new(|body| body["login"] = TOKEN.into()),
        Box::new(|body| body["request"]["token"] = TOKEN.into()),
        Box::new(|body| body["request"]["learnings"][0]["token"] = TOKEN.into()),
    ];
    for change in sent {
        let (status, said) = answer(&api, Worker::Director(id), start(change)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{said}");
        assert!(!said.contains(TOKEN), "{said}");
    }
    assert!(!api.directors.has(id, "9-1-d1", HEAD));
}

#[tokio::test]
async fn a_bad_head_run_or_effort_is_422() {
    let dir = tempfile::tempdir().unwrap();
    let (mut api, id) = owned(dir.path());
    let waits = waiting(&mut api);
    type Change = Box<dyn Fn(&mut Value)>;
    let bad: Vec<Change> = vec![
        Box::new(|body| body["head"] = "abc123".into()),
        Box::new(|body| body["run"] = "9-1".into()),
        Box::new(|body| body["run"] = "9-1-a1".into()),
        Box::new(|body| body["run"] = "9-1-d1/..".into()),
        Box::new(|body| body["effort"] = "two words".into()),
    ];
    for change in bad {
        let (status, said) = answer(&api, Worker::Director(id), start(change)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{said}");
    }
    tokio::task::yield_now().await;
    assert_eq!(waits.prepared.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn the_state_of_a_begun_job_is_running() {
    let dir = tempfile::tempdir().unwrap();
    let (mut api, id) = owned(dir.path());
    waiting(&mut api);
    let (_, head) = a_repo_in(&api, id).await;
    answer(
        &api,
        Worker::Director(id),
        start(|body| body["head"] = head.clone().into()),
    )
    .await;

    let (status, said) = answer(&api, Worker::DirectorState(id), state(&head)).await;

    assert_eq!(status, StatusCode::OK, "{said}");
    let read: DirectorRead = serde_json::from_str(&said).unwrap();
    assert_eq!(read.state, DirectorState::Running);
}

#[tokio::test]
async fn a_running_job_is_running_even_beside_a_result_that_names_its_head() {
    let dir = tempfile::tempdir().unwrap();
    let (mut api, id) = owned(dir.path());
    waiting(&mut api);
    let (worktree, head) = a_repo_in(&api, id).await;
    write_result(
        &worktree,
        &head,
        serde_json::json!({"kind": "failed", "code": "timed-out"}),
    );
    answer(
        &api,
        Worker::Director(id),
        start(|body| body["head"] = head.clone().into()),
    )
    .await;

    let (_, said) = answer(&api, Worker::DirectorState(id), state(&head)).await;

    let read: DirectorRead = serde_json::from_str(&said).unwrap();
    assert_eq!(read.state, DirectorState::Running, "{said}");
}

#[tokio::test]
async fn the_state_with_no_job_and_no_workspace_is_lost_and_a_bad_commit_is_422() {
    let dir = tempfile::tempdir().unwrap();
    let (api, _) = owned(dir.path());
    let id = WorkspaceId::random();

    let (status, said) = answer(&api, Worker::DirectorState(id), state(HEAD)).await;

    assert_eq!(status, StatusCode::OK, "{said}");
    let read: DirectorRead = serde_json::from_str(&said).unwrap();
    assert_eq!(read.state, DirectorState::Lost);
    let (status, _) = answer(&api, Worker::DirectorState(id), state("HEAD")).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn a_state_read_with_no_run_or_a_bad_run_is_422() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());
    for body in [
        Bytes::from(serde_json::json!({ "commit": HEAD }).to_string()),
        state_of("9-1", HEAD),
        state_of("9-1-d0", HEAD),
    ] {
        let (status, said) = answer(&api, Worker::DirectorState(id), body).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{said}");
    }
}

#[tokio::test]
async fn an_earlier_runs_result_on_the_same_head_is_lost_for_a_later_run() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());
    let (worktree, head) = a_repo_in(&api, id).await;
    write_result(
        &worktree,
        &head,
        serde_json::json!({"kind": "person", "reason": "x"}),
    );

    let (_, said) = answer(&api, Worker::DirectorState(id), state_of("9-1-d2", &head)).await;

    let read: DirectorRead = serde_json::from_str(&said).unwrap();
    assert_eq!(read.state, DirectorState::Lost, "{said}");
    let (_, said) = answer(&api, Worker::DirectorState(id), state(&head)).await;
    let read: DirectorRead = serde_json::from_str(&said).unwrap();
    assert!(matches!(read.state, DirectorState::Done { .. }), "{said}");
}

#[tokio::test]
async fn an_earlier_runs_job_on_the_same_head_is_not_running_for_a_later_run() {
    let dir = tempfile::tempdir().unwrap();
    let (mut api, id) = owned(dir.path());
    waiting(&mut api);
    let (_, head) = a_repo_in(&api, id).await;
    answer(
        &api,
        Worker::Director(id),
        start(|body| body["head"] = head.clone().into()),
    )
    .await;

    let (_, said) = answer(&api, Worker::DirectorState(id), state_of("9-1-d2", &head)).await;

    let read: DirectorRead = serde_json::from_str(&said).unwrap();
    assert_eq!(read.state, DirectorState::Lost, "{said}");
}

#[tokio::test]
async fn after_a_restart_a_result_that_names_the_head_is_done_with_its_result_head_and_status() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());
    let (worktree, head) = a_repo_in(&api, id).await;
    write_result(
        &worktree,
        &head,
        serde_json::json!({
            "kind": "answer",
            "text": "Turn it left.",
            "citations": [{ "learning": 1 }, { "read": "a.rs" }, "issue"],
        }),
    );
    std::fs::write(worktree.join("a.rs"), "fn a() { }\n").unwrap();

    let (status, said) = answer(&api, Worker::DirectorState(id), state(&head)).await;

    assert_eq!(status, StatusCode::OK, "{said}");
    let read: DirectorRead = serde_json::from_str(&said).unwrap();
    assert_eq!(
        read.state,
        DirectorState::Done {
            result: DirectorResult::Answer {
                text: "Turn it left.".into(),
                citations: vec![
                    DirectorCitation::Learning(1),
                    DirectorCitation::Read("a.rs".into()),
                    DirectorCitation::Issue,
                ],
                learnings: Vec::new(),
                transcript: None,
            },
        }
    );
    assert_eq!(read.head, head);
    assert_eq!(read.status, vec!["a.rs".to_owned()]);
}

#[tokio::test]
async fn a_person_or_failed_result_reads_back_as_done() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());
    let (worktree, head) = a_repo_in(&api, id).await;
    for result in [
        DirectorResult::Person { reason: "x".into() },
        DirectorResult::Failed {
            code: "timed-out".into(),
        },
        DirectorResult::Failed {
            code: "no-last-message".into(),
        },
    ] {
        write_result(&worktree, &head, serde_json::to_value(&result).unwrap());

        let (_, said) = answer(&api, Worker::DirectorState(id), state(&head)).await;

        let read: DirectorRead = serde_json::from_str(&said).unwrap();
        assert_eq!(read.state, DirectorState::Done { result }, "{said}");
    }
}

#[tokio::test]
async fn a_result_for_another_head_none_or_one_that_does_not_read_is_lost() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());
    let (worktree, head) = a_repo_in(&api, id).await;
    let lost = |said: &str| {
        let read: DirectorRead = serde_json::from_str(said).unwrap();
        assert_eq!(read.state, DirectorState::Lost, "{said}");
        read
    };

    let (_, said) = answer(&api, Worker::DirectorState(id), state(&head)).await;
    lost(&said);

    let other = "89abcdef0123456789abcdef0123456789abcdef";
    write_result(
        &worktree,
        other,
        serde_json::json!({"kind": "person", "reason": "x"}),
    );
    let (_, said) = answer(&api, Worker::DirectorState(id), state(&head)).await;
    assert_eq!(lost(&said).head, head);

    std::fs::write(
        worktree.join(RESULT),
        format!("head {head}\nrun 9-1-d1\nnot json\n"),
    )
    .unwrap();
    let (_, said) = answer(&api, Worker::DirectorState(id), state(&head)).await;
    lost(&said);
}

#[tokio::test]
async fn the_state_answer_hides_a_secret_in_the_result() {
    let dir = tempfile::tempdir().unwrap();
    let (api, id) = owned(dir.path());
    let (worktree, head) = a_repo_in(&api, id).await;
    write_result(
        &worktree,
        &head,
        serde_json::json!({
            "kind": "person",
            "reason": "see https://bot:pw0123@github.com/a",
        }),
    );

    let (status, said) = answer(&api, Worker::DirectorState(id), state(&head)).await;

    assert_eq!(status, StatusCode::OK, "{said}");
    assert!(!said.contains("pw0123"), "{said}");
}
