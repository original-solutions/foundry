use std::sync::atomic::{AtomicUsize, Ordering};

use axum::http::StatusCode;

use super::arbiter::{HEAD, a_repo_in, answer, archive, owned};
use super::*;
use crate::api::release_manager::{Files, ReleaseManager, ReleaseManagers};
use crate::api::session_job::{SessionHost, Unprepared};
use crate::factory::release_manager::Placed;
use crate::factory::worker::ReleaseManagerResult;

const RESULT: &str = FactoryFile::ReleaseManagerResult.path();
const TOKEN: &str = "ghs_releaseManagerRouteToken0123456789abcd";

#[derive(Default)]
struct Waits {
    prepared: AtomicUsize,
}

impl SessionHost<ReleaseManager> for Arc<Waits> {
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

fn waiting(api: &mut Api) -> Arc<Waits> {
    let waits = Arc::new(Waits::default());
    api.release_managers = ReleaseManagers::new(Arc::new(waits.clone()));
    waits
}

fn start(change: impl FnOnce(&mut Value)) -> Bytes {
    let mut body = serde_json::json!({
        "project": uuid::Uuid::from_u128(5).to_string(),
        "effort": "high",
        "head": HEAD,
        "waiting": [{
            "number": 7,
            "title": "feat: a",
            "kind": "feat",
            "issue_title": "a",
            "paths": [{ "path": "src/a.rs", "added": 1, "removed": 0 }],
            "blocks": [],
            "waited_minutes": 3,
        }],
    });
    change(&mut body);
    Bytes::from(body.to_string())
}

fn state(commit: &str) -> Bytes {
    Bytes::from(serde_json::json!({ "commit": commit }).to_string())
}

fn read(said: &str) -> ReleaseManagerRead {
    serde_json::from_str(said).unwrap_or_else(|e| panic!("{e}: {said}"))
}

#[tokio::test]
async fn a_start_sent_twice_is_202_both_times_and_begins_one_job() {
    let dir = tempfile::tempdir().unwrap();
    let (mut api, id) = owned(dir.path());
    let waits = waiting(&mut api);
    for _ in 0..2 {
        let (status, said) = answer(&api, Worker::ReleaseManager(id), start(|_| {})).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{said}");
        tokio::task::yield_now().await;
    }
    assert!(api.release_managers.has(id, HEAD));
    assert_eq!(waits.prepared.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_start_with_a_note_and_nothing_that_waits_is_taken() {
    let dir = tempfile::tempdir().unwrap();
    let (mut api, id) = owned(dir.path());
    waiting(&mut api);
    let noted = start(|body| {
        body["waiting"] = serde_json::json!([]);
        body["note"] = "#9 first".into();
    });
    let (status, said) = answer(&api, Worker::ReleaseManager(id), noted).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{said}");
    assert!(api.release_managers.has(id, HEAD));
}

#[tokio::test]
async fn ending_a_workspaces_factory_sessions_stops_its_release_manager() {
    let dir = tempfile::tempdir().unwrap();
    let (mut api, id) = owned(dir.path());
    waiting(&mut api);
    answer(&api, Worker::ReleaseManager(id), start(|_| {})).await;
    assert!(api.release_managers.has(id, HEAD));

    let (status, said) = answer(&api, Worker::End(id), Bytes::new()).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{said}");
    assert!(!api.release_managers.has(id, HEAD));
}

#[tokio::test]
async fn archiving_a_workspace_stops_its_release_manager() {
    let dir = tempfile::tempdir().unwrap();
    let (mut api, id) = owned(dir.path());
    waiting(&mut api);
    answer(&api, Worker::ReleaseManager(id), start(|_| {})).await;
    assert!(api.release_managers.has(id, HEAD));

    assert_eq!(archive(&api, id, true).await, StatusCode::NO_CONTENT);

    assert!(!api.release_managers.has(id, HEAD));
}

#[tokio::test]
async fn a_start_or_a_stop_for_a_workspace_this_machine_does_not_own_is_404() {
    let dir = tempfile::tempdir().unwrap();
    let (mut api, _) = owned(dir.path());
    waiting(&mut api);
    let id = WorkspaceId::random();
    let (status, said) = answer(&api, Worker::ReleaseManager(id), start(|_| {})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{said}");
    assert!(!api.release_managers.has(id, HEAD));
    let (status, said) = answer(&api, Worker::ReleaseManagerStop(id), Bytes::new()).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{said}");
}

#[tokio::test]
async fn a_bad_start_is_422_begins_nothing_and_never_quotes_a_token() {
    let dir = tempfile::tempdir().unwrap();
    let (mut api, id) = owned(dir.path());
    waiting(&mut api);
    type Change = Box<dyn Fn(&mut Value)>;
    let bad: Vec<Change> = vec![
        Box::new(|body| body["head"] = "abc123".into()),
        Box::new(|body| body["effort"] = "two words".into()),
        Box::new(|body| body["waiting"] = serde_json::json!([])),
        Box::new(|body| body["token"] = TOKEN.into()),
    ];
    for (i, change) in bad.into_iter().enumerate() {
        let (status, said) = answer(&api, Worker::ReleaseManager(id), start(change)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{i}: {said}");
        assert!(!said.contains(TOKEN), "{said}");
    }
    assert!(!api.release_managers.has(id, HEAD));
}

#[tokio::test]
async fn a_begun_job_is_running_until_it_is_stopped_and_then_it_is_lost() {
    let dir = tempfile::tempdir().unwrap();
    let (mut api, id) = owned(dir.path());
    waiting(&mut api);
    let (_, head) = a_repo_in(&api, id).await;
    answer(
        &api,
        Worker::ReleaseManager(id),
        start(|body| body["head"] = head.clone().into()),
    )
    .await;
    let (status, said) = answer(&api, Worker::ReleaseManagerState(id), state(&head)).await;
    assert_eq!(status, StatusCode::OK, "{said}");
    assert_eq!(read(&said).state, ReleaseManagerState::Running);
    assert_eq!(read(&said).head, head);

    let (status, said) = answer(&api, Worker::ReleaseManagerStop(id), Bytes::new()).await;

    assert_eq!(status, StatusCode::NO_CONTENT, "{said}");
    let (_, said) = answer(&api, Worker::ReleaseManagerState(id), state(&head)).await;
    assert_eq!(read(&said).state, ReleaseManagerState::Lost);
}

#[tokio::test]
async fn a_result_in_the_worktree_is_read_with_the_worktrees_head_and_a_bad_commit_is_422() {
    let dir = tempfile::tempdir().unwrap();
    let (mut api, id) = owned(dir.path());
    waiting(&mut api);
    let (worktree, head) = a_repo_in(&api, id).await;
    let result = ReleaseManagerResult::Order {
        order: vec![Placed {
            number: 7,
            why: "it is alone".into(),
        }],
    };
    std::fs::create_dir_all(worktree.join(".factory")).unwrap();
    std::fs::write(
        worktree.join(RESULT),
        format!("head {head}\n{}\n", serde_json::to_string(&result).unwrap()),
    )
    .unwrap();
    let (status, said) = answer(&api, Worker::ReleaseManagerState(id), state(&head)).await;
    assert_eq!(status, StatusCode::OK, "{said}");
    assert_eq!(read(&said).state, ReleaseManagerState::Done { result });
    assert_eq!(read(&said).head, head);

    let (status, said) = answer(&api, Worker::ReleaseManagerState(id), state("abc")).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{said}");
}
