use std::os::unix::fs::PermissionsExt as _;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::super::review_round::{RoundHost, Rounds, Unprepared};
use super::*;
use crate::factory::worker::{ReviewRead, ReviewStart, ReviewState};
use crate::sessions::factory::{GateStart, SendRefused};
use crate::workspaces::{REVIEW_RESULT, ReviewSetup};

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

struct Saved {
    dir: TempDir,
    started: AtomicUsize,
    ended: AtomicUsize,
}

impl Saved {
    fn new(prepare_writes: Option<&str>, prepare_exits: u8) -> Arc<Saved> {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("worktree")).unwrap();
        let result = prepare_writes.map_or(String::new(), |text| {
            format!("  mkdir -p .factory\n  printf '%s' '{text}' > {REVIEW_RESULT}\n")
        });
        let program = dir.path().join("foundryd.sh");
        std::fs::write(
                &program,
                format!(
                    "#!/bin/sh\necho \"$2\" >> {log}\nif [ \"$2\" = prepare ]; then\n  :\n{result}  exit {prepare_exits}\nfi\nexit 0\n",
                    log = dir.path().join("log.txt").display(),
                ),
            )
            .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        Arc::new(Saved {
            dir,
            started: AtomicUsize::new(0),
            ended: AtomicUsize::new(0),
        })
    }

    fn modes(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("log.txt"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn result(&self) -> Option<String> {
        std::fs::read_to_string(self.dir.path().join("worktree").join(REVIEW_RESULT)).ok()
    }
}

impl RoundHost for Saved {
    fn prepare(
        &self,
        _workspace: WorkspaceId,
        _review: ReviewSetup,
    ) -> BoxFuture<'static, Result<PathBuf, Unprepared>> {
        let worktree = self.dir.path().join("worktree");
        Box::pin(async move { Ok(worktree) })
    }

    fn env(&self, _token: String) -> BoxFuture<'static, Result<Vec<(String, String)>, Unprepared>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn program(&self) -> PathBuf {
        self.dir.path().join("foundryd.sh")
    }

    fn reviews(&self) -> PathBuf {
        self.dir.path().join("reviews")
    }

    fn start(
        &self,
        _workspace: WorkspaceId,
        _start: GateStart,
        _repo: String,
        _first: crate::factory::messages::Message,
        _stopped: Arc<std::sync::atomic::AtomicBool>,
    ) -> BoxFuture<'static, Result<SessionId, String>> {
        self.started.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(SessionId::random()) })
    }

    fn send(
        &self,
        _session: SessionId,
        _message: crate::factory::messages::Message,
    ) -> BoxFuture<'static, Result<u64, SendRefused>> {
        Box::pin(async { Ok(0) })
    }

    fn end(&self, _workspace: WorkspaceId) -> BoxFuture<'static, ()> {
        self.ended.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {})
    }

    fn personas(
        &self,
        _: crate::api::review_round::Panel,
        _: Arc<std::sync::atomic::AtomicBool>,
    ) -> BoxFuture<'static, Result<crate::review_gate::run::Reviewed, String>> {
        Box::pin(async { Err("no persona runs here".to_owned()) })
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

async fn round(host: Arc<Saved>) -> ReviewRead {
    let rounds = Rounds::new(host);
    let workspace = WorkspaceId::random();
    rounds.begin(
        workspace,
        ReviewStart {
            project: ProjectId::random(),
            model: MODEL.into(),
            effort: "high".into(),
            review: ReviewSetup {
                head: HEAD.into(),
                token: TOKEN.into(),
                k: 2,
                ..Default::default()
            },
        },
    );
    let mut read = rounds.read(workspace, HEAD);
    for _ in 0..500 {
        if read.state == ReviewState::Done {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
        read = rounds.read(workspace, HEAD);
    }
    read
}

#[tokio::test]
async fn a_prepare_that_ended_with_a_result_is_done_with_that_result_and_starts_no_session() {
    let text =
        format!("commit: {HEAD}\nexit: 0\nreview-gate-state: round 1 head {HEAD} settled 0\n");
    let host = Saved::new(Some(&text), 0);
    let read = round(host.clone()).await;
    assert_eq!(read, ReviewRead::from(ReviewState::Done));
    assert_eq!(host.modes(), ["prepare"]);
    assert_eq!(host.started.load(Ordering::SeqCst), 0);
    assert_eq!(host.ended.load(Ordering::SeqCst), 0);
    assert_eq!(host.result().as_deref(), Some(text.as_str()));
}

#[tokio::test]
async fn a_prepare_that_replayed_a_failing_round_is_done_with_no_failure_reason() {
    let text = format!(
        "commit: {HEAD}\nexit: 7\nreview-gate-state: round 1 head {HEAD} settled 0\nlast: review-gate: done round 1 score 4/5 head {HEAD} open 0/0 settled 0 comment https://github.com/o/r/pull/1#issuecomment-1\n"
    );
    let host = Saved::new(Some(&text), 7);
    let read = round(host.clone()).await;
    assert_eq!(read, ReviewRead::from(ReviewState::Done));
    assert_eq!(host.modes(), ["prepare"]);
    assert_eq!(host.started.load(Ordering::SeqCst), 0);
    assert_eq!(host.result().as_deref(), Some(text.as_str()));
}

#[tokio::test]
async fn a_prepare_that_failed_with_a_result_and_no_saved_round_says_it_exited() {
    let text = format!("commit: {HEAD}\nexit: 4\n");
    let host = Saved::new(Some(&text), 4);
    let read = round(host.clone()).await;
    assert_eq!(read.state, ReviewState::Done);
    assert_eq!(read.why.as_deref(), Some("review-round prepare exited 4"));
    assert_eq!(host.modes(), ["prepare"]);
    assert_eq!(host.started.load(Ordering::SeqCst), 0);
    assert_eq!(host.result().as_deref(), Some(text.as_str()));
}

#[tokio::test]
async fn a_prepare_that_failed_and_left_no_result_says_it_exited() {
    let host = Saved::new(None, 2);
    let read = round(host.clone()).await;
    assert_eq!(read.state, ReviewState::Done);
    assert_eq!(read.why.as_deref(), Some("review-round prepare exited 2"));
    assert_eq!(host.modes(), ["prepare"]);
    assert_eq!(host.started.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_prepare_that_left_no_result_starts_the_session_and_reviews() {
    let host = Saved::new(None, 0);
    let read = round(host.clone()).await;
    assert_eq!(read, ReviewRead::from(ReviewState::Done));
    assert_eq!(host.modes(), ["prepare", "review", "post"]);
    assert_eq!(host.started.load(Ordering::SeqCst), 1);
    assert_eq!(host.ended.load(Ordering::SeqCst), 1);
    assert_eq!(host.result(), None);
}
