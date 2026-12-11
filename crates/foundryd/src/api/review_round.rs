use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::ids::{ProjectId, SessionId, WorkspaceId};
use futures::future::BoxFuture;
use tokio::process::Command;
use tokio::task::JoinHandle;

use crate::factory::messages::{Message, review_session_first};
use crate::factory::worker::{ReviewStart, ReviewState};
use crate::secrets::redact;
use crate::sessions::factory::GateStart;
use crate::sessions::{SessionError, Sessions};
use crate::sync::lock;
use crate::workspaces::{ReviewSetup, WorkspaceError, Workspaces};

pub(crate) const ROUND_POLL: Duration = Duration::from_secs(2);
pub(crate) const REVIEW_SESSION_LIMIT: Duration = Duration::from_secs(50 * 60);

const REQUEST: &str = ".factory/review-request.json";
const REVIEWED: &str = ".factory/review-reviewed.txt";
const RESULT: &str = ".factory/review-result.txt";

pub(crate) trait RoundHost: Send + Sync + 'static {
    fn prepare(
        &self,
        workspace: WorkspaceId,
        review: ReviewSetup,
    ) -> BoxFuture<'static, Result<Option<PathBuf>, String>>;

    fn env(&self, token: String) -> BoxFuture<'static, Result<Vec<(String, String)>, String>>;

    fn program(&self) -> PathBuf;

    fn start(
        &self,
        workspace: WorkspaceId,
        start: GateStart,
        first: Message,
    ) -> BoxFuture<'static, Result<SessionId, String>>;

    fn live(&self, project: ProjectId, session: SessionId) -> bool;

    fn end(&self, workspace: WorkspaceId) -> BoxFuture<'static, ()>;
}

pub(crate) struct LiveHost {
    workspaces: Arc<Workspaces>,
    sessions: Arc<Sessions>,
}

impl LiveHost {
    pub(crate) fn new(workspaces: Arc<Workspaces>, sessions: Arc<Sessions>) -> Self {
        Self {
            workspaces,
            sessions,
        }
    }
}

enum Failed {
    Workspace(WorkspaceError),
    Session(SessionError),
}

impl From<WorkspaceError> for Failed {
    fn from(error: WorkspaceError) -> Self {
        Failed::Workspace(error)
    }
}

impl Failed {
    fn said(&self) -> String {
        match self {
            Failed::Workspace(error) => redact(&error.to_string()),
            Failed::Session(error) => redact(&error.to_string()),
        }
    }
}

impl RoundHost for LiveHost {
    fn prepare(
        &self,
        workspace: WorkspaceId,
        review: ReviewSetup,
    ) -> BoxFuture<'static, Result<Option<PathBuf>, String>> {
        let workspaces = self.workspaces.clone();
        Box::pin(async move {
            let writer = workspaces.clone();
            workspaces
                .start_in(workspace, move |worktree| async move {
                    match writer.write_review_request(&worktree, review).await {
                        Ok(()) => Ok(Some(worktree)),
                        Err(WorkspaceError::ReviewNotReady(_)) => Ok(None),
                        Err(error) => Err(Failed::Workspace(error)),
                    }
                })
                .await
                .map_err(|failed: Failed| failed.said())
        })
    }

    fn env(&self, token: String) -> BoxFuture<'static, Result<Vec<(String, String)>, String>> {
        let workspaces = self.workspaces.clone();
        Box::pin(async move {
            workspaces
                .review_env(&token)
                .await
                .map_err(|error| redact(&error.to_string()))
        })
    }

    fn program(&self) -> PathBuf {
        self.workspaces.review_program()
    }

    fn start(
        &self,
        workspace: WorkspaceId,
        start: GateStart,
        first: Message,
    ) -> BoxFuture<'static, Result<SessionId, String>> {
        let workspaces = self.workspaces.clone();
        let sessions = self.sessions.clone();
        Box::pin(async move {
            workspaces
                .start_in(workspace, move |worktree| async move {
                    sessions
                        .start_gate_session(workspace, &worktree, start, first)
                        .await
                        .map_err(Failed::Session)
                })
                .await
                .map_err(|failed: Failed| failed.said())
        })
    }

    fn live(&self, project: ProjectId, session: SessionId) -> bool {
        self.sessions.factory_sessions(project).contains(&session)
    }

    fn end(&self, workspace: WorkspaceId) -> BoxFuture<'static, ()> {
        let sessions = self.sessions.clone();
        Box::pin(async move {
            if let Err(error) = sessions.end_factory(workspace).await {
                tracing::warn!(%workspace, error = %redact(&error.to_string()), "a review session did not end");
            }
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Preparing,
    Reviewing,
    Posting,
    Done,
    Lost,
    TimedOut,
}

impl Phase {
    fn state(self) -> ReviewState {
        match self {
            Phase::Preparing | Phase::Reviewing | Phase::Posting => ReviewState::Running,
            Phase::Done => ReviewState::Done,
            Phase::Lost => ReviewState::Lost,
            Phase::TimedOut => ReviewState::TimedOut,
        }
    }
}

struct Round {
    head: String,
    k: u32,
    phase: Arc<Mutex<Phase>>,
    task: JoinHandle<()>,
}

#[derive(Clone)]
pub(crate) struct Rounds {
    host: Arc<dyn RoundHost>,
    rounds: Arc<Mutex<HashMap<WorkspaceId, Round>>>,
    poll: Duration,
    limit: Duration,
}

impl Rounds {
    pub(crate) fn new(host: Arc<dyn RoundHost>) -> Self {
        Self {
            host,
            rounds: Arc::default(),
            poll: ROUND_POLL,
            limit: REVIEW_SESSION_LIMIT,
        }
    }

    pub(crate) fn has(&self, workspace: WorkspaceId, head: &str, k: u32) -> bool {
        lock(&self.rounds)
            .get(&workspace)
            .is_some_and(|round| round.head == head && round.k == k)
    }

    pub(crate) fn stop(&self, workspace: WorkspaceId) -> bool {
        match lock(&self.rounds).remove(&workspace) {
            Some(round) => {
                round.task.abort();
                true
            }
            None => false,
        }
    }

    pub(crate) fn state(&self, workspace: WorkspaceId, commit: &str) -> ReviewState {
        lock(&self.rounds)
            .get(&workspace)
            .filter(|round| round.head == commit)
            .map_or(ReviewState::Lost, |round| lock(&round.phase).state())
    }

    pub(crate) fn begin(&self, workspace: WorkspaceId, start: ReviewStart) {
        let ReviewStart {
            project,
            model,
            effort,
            review,
        } = start;
        let mut rounds = lock(&self.rounds);
        if rounds
            .get(&workspace)
            .is_some_and(|round| round.head == review.head && round.k == review.k)
        {
            return;
        }
        if let Some(old) = rounds.remove(&workspace) {
            old.task.abort();
        }
        let phase = Arc::new(Mutex::new(Phase::Preparing));
        let (head, k) = (review.head.clone(), review.k);
        let task = tokio::spawn(run(Job {
            workspace,
            project,
            model,
            effort,
            review,
            host: self.host.clone(),
            phase: phase.clone(),
            poll: self.poll,
            limit: self.limit,
        }));
        rounds.insert(
            workspace,
            Round {
                head,
                k,
                phase,
                task,
            },
        );
    }
}

struct Job {
    workspace: WorkspaceId,
    project: ProjectId,
    model: String,
    effort: String,
    review: ReviewSetup,
    host: Arc<dyn RoundHost>,
    phase: Arc<Mutex<Phase>>,
    poll: Duration,
    limit: Duration,
}

impl Job {
    fn set(&self, phase: Phase) {
        *lock(&self.phase) = phase;
    }
}

async fn run(job: Job) {
    let Job {
        workspace,
        project,
        ref review,
        ref host,
        ..
    } = job;
    let worktree = match host.prepare(workspace, review.clone()).await {
        Ok(Some(worktree)) => worktree,
        Ok(None) => return job.set(Phase::Done),
        Err(why) => {
            tracing::warn!(%workspace, %why, "a review round could not write its request");
            return job.set(Phase::Done);
        }
    };
    for stale in [REVIEWED, RESULT] {
        let _ = tokio::fs::remove_file(worktree.join(stale)).await;
    }
    let env = match host.env(review.token.clone()).await {
        Ok(env) => env,
        Err(why) => {
            tracing::warn!(%workspace, %why, "a review round has no environment");
            return job.set(Phase::Done);
        }
    };
    let program = host.program();
    if !child(&program, "prepare", &worktree, &env).await {
        return job.set(Phase::Done);
    }
    job.set(Phase::Reviewing);
    let first = review_session_first(&program.to_string_lossy());
    let gate = GateStart {
        project,
        model: job.model.clone(),
        effort: job.effort.clone(),
    };
    let session = match host.start(workspace, gate, first).await {
        Ok(session) => session,
        Err(why) => {
            tracing::warn!(%workspace, %why, "a review session did not start");
            return job.set(Phase::Lost);
        }
    };
    let began = tokio::time::Instant::now();
    loop {
        if reviewed(&worktree, &review.head).await {
            break;
        }
        if !host.live(project, session) {
            return job.set(Phase::Lost);
        }
        if began.elapsed() >= job.limit {
            host.end(workspace).await;
            return job.set(Phase::TimedOut);
        }
        tokio::time::sleep(job.poll).await;
    }
    host.end(workspace).await;
    job.set(Phase::Posting);
    child(&program, "post", &worktree, &env).await;
    job.set(Phase::Done);
}

async fn reviewed(worktree: &Path, head: &str) -> bool {
    tokio::fs::read_to_string(worktree.join(REVIEWED))
        .await
        .is_ok_and(|text| text.starts_with(&format!("commit: {head}")))
}

async fn child(program: &Path, mode: &str, worktree: &Path, env: &[(String, String)]) -> bool {
    let spawned = Command::new(program)
        .arg("review-round")
        .arg(mode)
        .arg(REQUEST)
        .current_dir(worktree)
        .envs(env.iter().map(|(key, value)| (key, value)))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn();
    match spawned {
        Ok(mut child) => child.wait().await.is_ok_and(|status| status.success()),
        Err(error) => {
            tracing::warn!(mode, error = %error, "a review round could not run its program");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    use foundry_proto::ids::{ProjectId, SessionId, WorkspaceId};
    use futures::future::BoxFuture;

    use super::*;
    use crate::factory::messages::Message;
    use crate::factory::worker::{ReviewStart, ReviewState};
    use crate::sessions::factory::GateStart;
    use crate::workspaces::ReviewSetup;

    const TOKEN: &str = "ghs_roundTokenValue0123456789abcdefXYZ";
    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
    const OTHER: &str = "89abcdef0123456789abcdef0123456789abcdef";

    struct Host {
        worktree: PathBuf,
        program: PathBuf,
        prepares: AtomicUsize,
        ended: AtomicUsize,
        live: AtomicBool,
        no_checkout: AtomicBool,
        start_fails: AtomicBool,
        started: Mutex<Vec<(String, String, String)>>,
        sessions: Mutex<Vec<SessionId>>,
        polled: Mutex<Vec<SessionId>>,
    }

    impl RoundHost for Host {
        fn prepare(
            &self,
            _workspace: WorkspaceId,
            _review: ReviewSetup,
        ) -> BoxFuture<'static, Result<Option<PathBuf>, String>> {
            self.prepares.fetch_add(1, Ordering::SeqCst);
            std::fs::create_dir_all(self.worktree.join(".factory")).unwrap();
            let found = (!self.no_checkout.load(Ordering::SeqCst)).then(|| self.worktree.clone());
            Box::pin(async move { Ok(found) })
        }

        fn env(&self, token: String) -> BoxFuture<'static, Result<Vec<(String, String)>, String>> {
            Box::pin(async move { Ok(vec![("GITHUB_TOKEN".to_owned(), token)]) })
        }

        fn program(&self) -> PathBuf {
            self.program.clone()
        }

        fn start(
            &self,
            _workspace: WorkspaceId,
            start: GateStart,
            first: Message,
        ) -> BoxFuture<'static, Result<SessionId, String>> {
            if self.start_fails.load(Ordering::SeqCst) {
                return Box::pin(async { Err("the session did not start".to_owned()) });
            }
            let session = SessionId::random();
            self.sessions.lock().unwrap().push(session);
            self.started
                .lock()
                .unwrap()
                .push((start.model, start.effort, first.line));
            Box::pin(async move { Ok(session) })
        }

        fn live(&self, _project: ProjectId, session: SessionId) -> bool {
            self.polled.lock().unwrap().push(session);
            self.live.load(Ordering::SeqCst)
        }

        fn end(&self, _workspace: WorkspaceId) -> BoxFuture<'static, ()> {
            self.ended.fetch_add(1, Ordering::SeqCst);
            Box::pin(async {})
        }
    }

    struct Rig {
        rounds: Rounds,
        host: Arc<Host>,
        dir: tempfile::TempDir,
        workspace: WorkspaceId,
    }

    impl Rig {
        fn new(prepare_exit: i32) -> Rig {
            let dir = tempfile::tempdir().unwrap();
            let worktree = dir.path().join("worktree");
            std::fs::create_dir_all(&worktree).unwrap();
            let program = dir.path().join("foundryd.sh");
            let log = dir.path().join("log.txt");
            std::fs::write(
                &program,
                format!(
                    "#!/bin/sh\nprintf '%s|%s|%s\\n' \"$*\" \"$(pwd)\" \"${{GITHUB_TOKEN-unset}}\" >> {}\n[ \"$2\" = prepare ] && exit {prepare_exit}\nexit 0\n",
                    log.display()
                ),
            )
            .unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            let host = Arc::new(Host {
                worktree: std::fs::canonicalize(&worktree).unwrap(),
                program,
                prepares: AtomicUsize::new(0),
                ended: AtomicUsize::new(0),
                live: AtomicBool::new(true),
                no_checkout: AtomicBool::new(false),
                start_fails: AtomicBool::new(false),
                started: Mutex::default(),
                sessions: Mutex::default(),
                polled: Mutex::default(),
            });
            Rig {
                rounds: Rounds::new(host.clone()),
                host,
                dir,
                workspace: WorkspaceId::random(),
            }
        }

        fn start_of(head: &str, k: u32) -> ReviewStart {
            ReviewStart {
                project: ProjectId::random(),
                model: "opus".into(),
                effort: "high".into(),
                review: ReviewSetup {
                    repo: "rawphp/softfac".into(),
                    pr: 12,
                    issue: 9,
                    attempt: 1,
                    k,
                    base: "main".into(),
                    head: head.into(),
                    title: "a title".into(),
                    body: "a body".into(),
                    poster: "bot".into(),
                    token: TOKEN.into(),
                },
            }
        }

        fn begin(&self, head: &str, k: u32) {
            self.rounds.begin(self.workspace, Rig::start_of(head, k));
        }

        fn log(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.path().join("log.txt"))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }

        fn state(&self, commit: &str) -> ReviewState {
            self.rounds.state(self.workspace, commit)
        }

        fn reviewed(&self, text: &str) {
            std::fs::write(
                self.host.worktree.join(".factory/review-reviewed.txt"),
                text,
            )
            .unwrap();
        }

        async fn until_started(&self, count: usize) {
            for _ in 0..200_000 {
                if self.host.started.lock().unwrap().len() >= count {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            panic!("no session started");
        }

        async fn until(&self, commit: &str, want: ReviewState) {
            for _ in 0..200_000 {
                if self.state(commit) == want {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            panic!("never {want:?}, now {:?}", self.state(commit));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn prepare_runs_review_round_on_the_request_in_the_worktree_with_the_token() {
        let rig = Rig::new(0);
        rig.begin(HEAD, 1);
        rig.until_started(1).await;
        let worktree = rig.host.worktree.display().to_string();
        assert_eq!(
            rig.log(),
            [format!(
                "review-round prepare .factory/review-request.json|{worktree}|{TOKEN}"
            )]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_prepare_that_exits_0_starts_one_session_with_the_review_command_and_no_token() {
        let rig = Rig::new(0);
        rig.begin(HEAD, 1);
        rig.until_started(1).await;
        tokio::time::sleep(Duration::from_secs(30)).await;
        let started = rig.host.started.lock().unwrap().clone();
        assert_eq!(started.len(), 1);
        let (model, effort, line) = &started[0];
        assert_eq!((model.as_str(), effort.as_str()), ("opus", "high"));
        let program = rig.host.program.display();
        assert!(
            line.contains(&format!(
                "{program} review-round review .factory/review-request.json"
            )),
            "{line}"
        );
        assert!(!line.contains(TOKEN), "{line}");
        assert_eq!(rig.state(HEAD), ReviewState::Running);
    }

    #[tokio::test(start_paused = true)]
    async fn a_prepare_that_fails_is_done_with_no_session_and_no_post() {
        let rig = Rig::new(1);
        rig.begin(HEAD, 1);
        rig.until(HEAD, ReviewState::Done).await;
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert!(rig.host.started.lock().unwrap().is_empty());
        let log = rig.log();
        assert_eq!(log.len(), 1, "{log:?}");
        assert!(log[0].starts_with("review-round prepare "), "{log:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_review_with_no_checkout_is_done_and_runs_nothing() {
        let rig = Rig::new(0);
        rig.host.no_checkout.store(true, Ordering::SeqCst);
        rig.begin(HEAD, 1);
        rig.until(HEAD, ReviewState::Done).await;
        assert!(rig.log().is_empty());
        assert!(rig.host.started.lock().unwrap().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_reviewed_file_naming_the_head_ends_the_session_and_posts_with_the_token() {
        let rig = Rig::new(0);
        rig.begin(HEAD, 1);
        rig.until_started(1).await;
        rig.reviewed(&format!("commit: {HEAD}\nexit: 0\n"));
        rig.until(HEAD, ReviewState::Done).await;
        assert!(rig.host.ended.load(Ordering::SeqCst) >= 1);
        let log = rig.log();
        assert_eq!(log.len(), 2, "{log:?}");
        let worktree = rig.host.worktree.display().to_string();
        assert_eq!(
            log[1],
            format!("review-round post .factory/review-request.json|{worktree}|{TOKEN}")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_reviewed_file_naming_another_commit_leaves_the_round_running_with_no_post() {
        let rig = Rig::new(0);
        rig.begin(HEAD, 1);
        rig.until_started(1).await;
        rig.reviewed(&format!("commit: {OTHER}\nexit: 0\n"));
        tokio::time::sleep(Duration::from_secs(120)).await;
        assert_eq!(rig.state(HEAD), ReviewState::Running);
        assert_eq!(rig.log().len(), 1);
        assert_eq!(rig.host.ended.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_session_that_ends_with_no_reviewed_file_is_lost_with_no_post() {
        let rig = Rig::new(0);
        rig.begin(HEAD, 1);
        rig.until_started(1).await;
        rig.host.live.store(false, Ordering::SeqCst);
        rig.until(HEAD, ReviewState::Lost).await;
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(rig.state(HEAD), ReviewState::Lost);
        assert_eq!(rig.log().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_reviewed_file_written_as_the_session_ends_is_read_before_liveness() {
        let rig = Rig::new(0);
        rig.begin(HEAD, 1);
        rig.until_started(1).await;
        rig.host.live.store(false, Ordering::SeqCst);
        rig.reviewed(&format!("commit: {HEAD}\nexit: 0\n"));
        rig.until(HEAD, ReviewState::Done).await;
        assert_eq!(rig.log().len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_session_that_starts_not_is_lost() {
        let rig = Rig::new(0);
        rig.host.start_fails.store(true, Ordering::SeqCst);
        rig.begin(HEAD, 1);
        rig.until(HEAD, ReviewState::Lost).await;
        assert_eq!(rig.log().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn fifty_minutes_with_no_reviewed_file_end_the_sessions_and_time_out_with_no_post() {
        let rig = Rig::new(0);
        rig.begin(HEAD, 1);
        rig.until_started(1).await;
        tokio::time::sleep(Duration::from_secs(49 * 60)).await;
        assert_eq!(rig.state(HEAD), ReviewState::Running);
        rig.until(HEAD, ReviewState::TimedOut).await;
        assert!(rig.host.ended.load(Ordering::SeqCst) >= 1);
        assert_eq!(rig.log().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn the_state_of_an_unknown_workspace_or_another_head_is_lost() {
        let rig = Rig::new(0);
        assert_eq!(
            rig.rounds.state(WorkspaceId::random(), HEAD),
            ReviewState::Lost
        );
        assert_eq!(rig.state(HEAD), ReviewState::Lost);
        rig.begin(HEAD, 1);
        assert_eq!(rig.state(HEAD), ReviewState::Running);
        assert_eq!(rig.state(OTHER), ReviewState::Lost);
        assert_eq!(
            rig.rounds.state(WorkspaceId::random(), HEAD),
            ReviewState::Lost
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_second_start_for_the_same_head_and_k_starts_no_second_prepare() {
        let rig = Rig::new(0);
        rig.begin(HEAD, 1);
        rig.until_started(1).await;
        assert!(rig.rounds.has(rig.workspace, HEAD, 1));
        rig.begin(HEAD, 1);
        tokio::time::sleep(Duration::from_secs(30)).await;
        assert_eq!(rig.host.prepares.load(Ordering::SeqCst), 1);
        assert_eq!(rig.host.started.lock().unwrap().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_second_start_for_the_same_head_and_a_new_k_runs_a_second_prepare() {
        let rig = Rig::new(0);
        rig.begin(HEAD, 1);
        rig.until_started(1).await;
        assert!(!rig.rounds.has(rig.workspace, HEAD, 2));
        rig.begin(HEAD, 2);
        rig.until_started(2).await;
        assert_eq!(rig.host.prepares.load(Ordering::SeqCst), 2);
        assert!(rig.rounds.has(rig.workspace, HEAD, 2));
        assert!(!rig.rounds.has(rig.workspace, HEAD, 1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_start_for_a_new_head_stops_the_old_round() {
        let rig = Rig::new(0);
        rig.begin(HEAD, 1);
        rig.until_started(1).await;
        let old = rig.host.sessions.lock().unwrap()[0];
        rig.begin(OTHER, 1);
        rig.until_started(2).await;
        assert_eq!(rig.state(HEAD), ReviewState::Lost);
        assert_eq!(rig.state(OTHER), ReviewState::Running);
        rig.host.polled.lock().unwrap().clear();
        tokio::time::sleep(Duration::from_secs(30)).await;
        assert!(!rig.host.polled.lock().unwrap().contains(&old));
    }

    #[tokio::test(start_paused = true)]
    async fn a_stale_reviewed_or_result_file_is_removed_when_a_round_starts() {
        let rig = Rig::new(0);
        std::fs::create_dir_all(rig.host.worktree.join(".factory")).unwrap();
        rig.reviewed(&format!("commit: {HEAD}\nexit: 0\n"));
        std::fs::write(rig.host.worktree.join(".factory/review-result.txt"), "old").unwrap();
        rig.begin(HEAD, 2);
        rig.until_started(1).await;
        tokio::time::sleep(Duration::from_secs(60)).await;
        assert_eq!(rig.state(HEAD), ReviewState::Running);
        assert!(
            !rig.host
                .worktree
                .join(".factory/review-result.txt")
                .exists()
        );
        assert_eq!(rig.log().len(), 1);
    }
}
