use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::ids::{ProjectId, SessionId, WorkspaceId};
use futures::future::BoxFuture;
use tokio::process::Command;
use tokio::task::JoinHandle;

use crate::factory::messages::{Message, review_session_first};
use crate::factory::worker::{ReviewRead, ReviewStart, ReviewState};
use crate::secrets::redact;
use crate::sessions::factory::GateStart;
use crate::sessions::{SessionError, Sessions};
use crate::sync::lock;
use crate::workspaces::{
    REVIEW_LIMIT, REVIEW_OUT, REVIEW_REQUEST, REVIEW_STATE, REVIEW_TOKEN_VAR, ReviewSetup,
    WorkspaceError, Workspaces,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Unprepared {
    NotReady(String),
    Failed(String),
}

impl Unprepared {
    fn from_workspace(error: WorkspaceError) -> Self {
        match error {
            WorkspaceError::ReviewNotReady(said) => Unprepared::NotReady(redact(&said)),
            error => Unprepared::Failed(redact(&error.to_string())),
        }
    }
}

pub(crate) trait RoundHost: Send + Sync + 'static {
    fn prepare(
        &self,
        workspace: WorkspaceId,
        review: ReviewSetup,
    ) -> BoxFuture<'static, Result<PathBuf, Unprepared>>;

    fn env(&self, token: String) -> BoxFuture<'static, Result<Vec<(String, String)>, Unprepared>>;

    fn program(&self) -> PathBuf;

    fn start(
        &self,
        workspace: WorkspaceId,
        start: GateStart,
        first: Message,
        stopped: Arc<AtomicBool>,
    ) -> BoxFuture<'static, Result<SessionId, String>>;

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
    Stopped,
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
            Failed::Stopped => "the round was stopped".to_owned(),
        }
    }
}

impl RoundHost for LiveHost {
    fn prepare(
        &self,
        workspace: WorkspaceId,
        review: ReviewSetup,
    ) -> BoxFuture<'static, Result<PathBuf, Unprepared>> {
        let workspaces = self.workspaces.clone();
        Box::pin(async move {
            let writer = workspaces.clone();
            workspaces
                .start_in(workspace, move |worktree| async move {
                    writer
                        .write_review_request(&worktree, review)
                        .await
                        .map(|()| worktree)
                })
                .await
                .map_err(Unprepared::from_workspace)
        })
    }

    fn env(&self, token: String) -> BoxFuture<'static, Result<Vec<(String, String)>, Unprepared>> {
        let workspaces = self.workspaces.clone();
        Box::pin(async move {
            workspaces
                .review_env(&token)
                .await
                .map_err(Unprepared::from_workspace)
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
        stopped: Arc<AtomicBool>,
    ) -> BoxFuture<'static, Result<SessionId, String>> {
        let workspaces = self.workspaces.clone();
        let sessions = self.sessions.clone();
        Box::pin(async move {
            workspaces
                .start_in(workspace, move |worktree| async move {
                    if stopped.load(Ordering::SeqCst) {
                        return Err(Failed::Stopped);
                    }
                    let session = sessions
                        .start_review_session(workspace, &worktree, start, first)
                        .await
                        .map_err(Failed::Session)?;
                    if stopped.load(Ordering::SeqCst) {
                        if let Err(error) = sessions.end_factory(workspace).await {
                            tracing::warn!(%workspace, error = %redact(&error.to_string()), "a stopped round's review session did not end");
                        }
                        return Err(Failed::Stopped);
                    }
                    Ok(session)
                })
                .await
                .map_err(|failed: Failed| failed.said())
        })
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

struct Progress {
    phase: Phase,
    why: Option<String>,
}

struct Round {
    head: String,
    k: u32,
    progress: Arc<Mutex<Progress>>,
    stopped: Arc<AtomicBool>,
    task: JoinHandle<()>,
}

impl Round {
    fn stop(self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.task.abort();
    }

    fn read(&self) -> ReviewRead {
        let progress = lock(&self.progress);
        ReviewRead {
            state: progress.phase.state(),
            why: progress.why.clone(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct Rounds {
    host: Arc<dyn RoundHost>,
    rounds: Arc<Mutex<HashMap<WorkspaceId, Round>>>,
    limit: Duration,
}

impl Rounds {
    pub(crate) fn new(host: Arc<dyn RoundHost>) -> Self {
        Self {
            host,
            rounds: Arc::default(),
            limit: REVIEW_LIMIT,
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
                round.stop();
                true
            }
            None => false,
        }
    }

    pub(crate) fn holds(&self, workspace: WorkspaceId, commit: &str) -> bool {
        lock(&self.rounds)
            .get(&workspace)
            .is_some_and(|round| round.head == commit)
    }

    #[cfg(test)]
    pub(crate) fn state(&self, workspace: WorkspaceId, commit: &str) -> ReviewState {
        self.read(workspace, commit).state
    }

    pub(crate) fn read(&self, workspace: WorkspaceId, commit: &str) -> ReviewRead {
        lock(&self.rounds)
            .get(&workspace)
            .filter(|round| round.head == commit)
            .map_or(ReviewRead::from(ReviewState::Lost), Round::read)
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
            old.stop();
        }
        let progress = Arc::new(Mutex::new(Progress {
            phase: Phase::Preparing,
            why: None,
        }));
        let stopped = Arc::new(AtomicBool::new(false));
        let (head, k) = (review.head.clone(), review.k);
        let task = tokio::spawn(run(Job {
            workspace,
            project,
            model,
            effort,
            review,
            host: self.host.clone(),
            progress: progress.clone(),
            stopped: stopped.clone(),
            limit: self.limit,
        }));
        rounds.insert(
            workspace,
            Round {
                head,
                k,
                progress,
                stopped,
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
    progress: Arc<Mutex<Progress>>,
    stopped: Arc<AtomicBool>,
    limit: Duration,
}

impl Job {
    fn set(&self, phase: Phase) {
        lock(&self.progress).phase = phase;
    }

    fn ends(&self, phase: Phase, why: &str) {
        *lock(&self.progress) = Progress {
            phase,
            why: Some(why.to_owned()),
        };
    }
}

fn unprepared(workspace: WorkspaceId, unprepared: Unprepared, failed: &str) -> String {
    match unprepared {
        Unprepared::NotReady(said) => {
            tracing::warn!(%workspace, why = %said, "a review round is not ready to run");
            said
        }
        Unprepared::Failed(why) => {
            tracing::warn!(%workspace, %why, "{failed}");
            failed.to_owned()
        }
    }
}

fn exited(mode: &str, code: Option<i32>) -> String {
    match code {
        Some(code) => format!("review-round {mode} exited {code}"),
        None => format!("review-round {mode} ended without an exit code"),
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
        Ok(worktree) => worktree,
        Err(not) => {
            let said = unprepared(workspace, not, "the review request could not be written");
            return job.ends(Phase::Lost, &said);
        }
    };
    let env = match host.env(review.token.clone()).await {
        Ok(env) => env,
        Err(not) => {
            let said = unprepared(workspace, not, "the review round has no environment");
            return job.ends(Phase::Lost, &said);
        }
    };
    let program = host.program();
    let prepared = child(&program, "prepare", &worktree, &env).await;
    if prepared != Some(0) {
        return job.ends(Phase::Done, &exited("prepare", prepared));
    }
    let pinned = Pinned::read(&worktree).await;
    job.set(Phase::Reviewing);
    let first = review_session_first(&format!("{REVIEW_OUT}/report.md"));
    let gate = GateStart {
        project,
        model: job.model.clone(),
        effort: job.effort.clone(),
    };
    if let Err(why) = host
        .start(workspace, gate, first, job.stopped.clone())
        .await
    {
        tracing::warn!(%workspace, %why, "a review session did not start");
        return job.ends(Phase::Lost, "the review session did not start");
    }
    let tokenless: Vec<(String, String)> = env
        .iter()
        .filter(|(key, _)| key != REVIEW_TOKEN_VAR)
        .cloned()
        .collect();
    let reviewed =
        tokio::time::timeout(job.limit, child(&program, "review", &worktree, &tokenless)).await;
    host.end(workspace).await;
    match reviewed {
        Err(_) => return job.set(Phase::TimedOut),
        Ok(None) => return job.ends(Phase::Lost, &exited("review", None)),
        Ok(Some(_)) => {}
    }
    if Pinned::read(&worktree).await != pinned {
        let why = "the review session changed the round's request or state";
        tracing::warn!(%workspace, "{why}");
        return job.ends(Phase::Lost, why);
    }
    job.set(Phase::Posting);
    child(&program, "post", &worktree, &env).await;
    job.set(Phase::Done);
}

#[derive(PartialEq, Eq)]
struct Pinned {
    request: Option<Vec<u8>>,
    state: Option<Vec<u8>>,
}

impl Pinned {
    async fn read(worktree: &Path) -> Self {
        Pinned {
            request: tokio::fs::read(worktree.join(REVIEW_REQUEST)).await.ok(),
            state: tokio::fs::read(worktree.join(REVIEW_STATE)).await.ok(),
        }
    }
}

const STDERR_KEPT: usize = 4096;

async fn child(
    program: &Path,
    mode: &str,
    worktree: &Path,
    env: &[(String, String)],
) -> Option<i32> {
    let (code, said) = run_program(program, mode, worktree, env).await;
    if code != Some(0) {
        tracing::warn!(mode, ?code, stderr = %said, "a review round's program did not exit 0");
    }
    code
}

fn program_command(
    program: &Path,
    mode: &str,
    worktree: &Path,
    env: &[(String, String)],
) -> Command {
    let mut command = Command::new(program);
    command
        .arg("review-round")
        .arg(mode)
        .arg(REVIEW_REQUEST)
        .current_dir(worktree)
        .env_remove(REVIEW_TOKEN_VAR)
        .env_remove("GH_TOKEN")
        .envs(env.iter().map(|(key, value)| (key, value)))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

async fn run_program(
    program: &Path,
    mode: &str,
    worktree: &Path,
    env: &[(String, String)],
) -> (Option<i32>, String) {
    let spawned = program_command(program, mode, worktree, env).spawn();
    match spawned {
        Ok(child) => match child.wait_with_output().await {
            Ok(output) => (output.status.code(), hidden_tail(&output.stderr, env)),
            Err(error) => (None, error.to_string()),
        },
        Err(error) => (None, error.to_string()),
    }
}

fn hidden_tail(stderr: &[u8], env: &[(String, String)]) -> String {
    let mut text = String::from_utf8_lossy(stderr).into_owned();
    for (key, value) in env {
        if key == REVIEW_TOKEN_VAR && !value.is_empty() {
            text = text.replace(value.as_str(), "***");
        }
    }
    let text = redact(text.trim_end());
    let mut start = text.len().saturating_sub(STDERR_KEPT);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    text[start..].to_owned()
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
    use crate::workspaces::{REVIEW_RESULT, REVIEW_REVIEWED};

    const TOKEN: &str = "ghs_roundTokenValue0123456789abcdefXYZ";
    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
    const OTHER: &str = "89abcdef0123456789abcdef0123456789abcdef";

    struct Host {
        worktree: PathBuf,
        program: PathBuf,
        prepares: AtomicUsize,
        ended: AtomicUsize,
        no_checkout: AtomicBool,
        prepare_fails: AtomicBool,
        env_fails: AtomicBool,
        env_broken: AtomicBool,
        start_fails: AtomicBool,
        started: Mutex<Vec<(String, String, String)>>,
        stops: Mutex<Vec<Arc<AtomicBool>>>,
    }

    impl RoundHost for Host {
        fn prepare(
            &self,
            _workspace: WorkspaceId,
            _review: ReviewSetup,
        ) -> BoxFuture<'static, Result<PathBuf, Unprepared>> {
            self.prepares.fetch_add(1, Ordering::SeqCst);
            if self.prepare_fails.load(Ordering::SeqCst) {
                return Box::pin(async {
                    Err(Unprepared::Failed("the request was not written".to_owned()))
                });
            }
            std::fs::create_dir_all(self.worktree.join(".factory")).unwrap();
            std::fs::write(self.worktree.join(REVIEW_REQUEST), "{\"pr\":12}").unwrap();
            if self.no_checkout.load(Ordering::SeqCst) {
                return Box::pin(async {
                    Err(Unprepared::NotReady(
                        "it has no review-gate checkout".to_owned(),
                    ))
                });
            }
            let found = self.worktree.clone();
            Box::pin(async move { Ok(found) })
        }

        fn env(
            &self,
            token: String,
        ) -> BoxFuture<'static, Result<Vec<(String, String)>, Unprepared>> {
            if self.env_fails.load(Ordering::SeqCst) {
                return Box::pin(async {
                    Err(Unprepared::NotReady(
                        "the machine has no gateway key".to_owned(),
                    ))
                });
            }
            if self.env_broken.load(Ordering::SeqCst) {
                return Box::pin(async { Err(Unprepared::Failed("a task panicked".to_owned())) });
            }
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
            stopped: Arc<AtomicBool>,
        ) -> BoxFuture<'static, Result<SessionId, String>> {
            self.stops.lock().unwrap().push(stopped);
            if self.start_fails.load(Ordering::SeqCst) {
                return Box::pin(async { Err("the session did not start".to_owned()) });
            }
            self.started
                .lock()
                .unwrap()
                .push((start.model, start.effort, first.line));
            Box::pin(async move { Ok(SessionId::random()) })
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
            let release = dir.path().join("release");
            let kill = dir.path().join("kill");
            std::fs::write(
                &program,
                format!(
                    "#!/bin/sh\nprintf '%s|%s|%s\\n' \"$*\" \"$(pwd)\" \"${{GITHUB_TOKEN-unset}}\" >> {log}\n[ \"$2\" = prepare ] && exit {prepare_exit}\nif [ \"$2\" = review ]; then\n  while [ ! -e {release} ]; do sleep 0.02; done\n  : > {survived}\n  [ -e {kill} ] && kill -9 $$\n  exit 10\nfi\nexit 0\n",
                    log = log.display(),
                    release = release.display(),
                    kill = kill.display(),
                    survived = dir.path().join("survived").display(),
                ),
            )
            .unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            let host = Arc::new(Host {
                worktree: std::fs::canonicalize(&worktree).unwrap(),
                program,
                prepares: AtomicUsize::new(0),
                ended: AtomicUsize::new(0),
                no_checkout: AtomicBool::new(false),
                prepare_fails: AtomicBool::new(false),
                env_fails: AtomicBool::new(false),
                env_broken: AtomicBool::new(false),
                start_fails: AtomicBool::new(false),
                started: Mutex::default(),
                stops: Mutex::default(),
            });
            let mut rounds = Rounds::new(host.clone());
            rounds.limit = Duration::from_secs(60);
            Rig {
                rounds,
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
                    base_sha: String::new(),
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

        fn line(&self, mode: &str, token: &str) -> String {
            format!(
                "review-round {mode} .factory/review-request.json|{}|{token}",
                self.host.worktree.display()
            )
        }

        fn survived(&self) -> bool {
            self.dir.path().join("survived").exists()
        }

        fn release(&self) {
            std::fs::write(self.dir.path().join("release"), "").unwrap();
        }

        fn kill_review(&self) {
            std::fs::write(self.dir.path().join("kill"), "").unwrap();
        }

        fn state(&self, commit: &str) -> ReviewState {
            self.rounds.state(self.workspace, commit)
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.host.worktree.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        async fn until_reviewing(&self) {
            for _ in 0..1_000 {
                if self.log().len() >= 2 && !self.host.started.lock().unwrap().is_empty() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("the review step never started: {:?}", self.log());
        }

        async fn until(&self, commit: &str, want: ReviewState) {
            for _ in 0..1_000 {
                if self.state(commit) == want {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("never {want:?}, now {:?}", self.state(commit));
        }
    }

    #[tokio::test]
    async fn a_program_that_fails_gives_back_its_stderr_tail_with_the_token_hidden() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("foundryd.sh");
        std::fs::write(
            &program,
            "#!/bin/sh\nhead -c 6000 /dev/zero | tr '\\0' x >&2\necho >&2\necho \"foundryd review-round: post said $GITHUB_TOKEN\" >&2\nexit 6\n",
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let env = vec![("GITHUB_TOKEN".to_owned(), TOKEN.to_owned())];
        let (code, said) = run_program(&program, "post", dir.path(), &env).await;
        assert_eq!(code, Some(6));
        assert!(
            said.ends_with("foundryd review-round: post said ***"),
            "{said}"
        );
        assert!(!said.contains(TOKEN), "{said}");
        assert!(said.len() <= STDERR_KEPT, "{}", said.len());
    }

    #[tokio::test]
    async fn prepare_runs_review_round_on_the_request_in_the_worktree_with_the_token() {
        let rig = Rig::new(0);
        rig.begin(HEAD, 1);
        rig.until_reviewing().await;
        assert_eq!(rig.log()[0], rig.line("prepare", TOKEN));
    }

    #[tokio::test]
    async fn the_worker_runs_review_itself_with_no_token_beside_a_session_that_only_watches() {
        let rig = Rig::new(0);
        rig.begin(HEAD, 1);
        rig.until_reviewing().await;
        assert_eq!(rig.log()[1], rig.line("review", "unset"));
        let started = rig.host.started.lock().unwrap().clone();
        assert_eq!(started.len(), 1);
        let (model, effort, line) = &started[0];
        assert_eq!((model.as_str(), effort.as_str()), ("opus", "high"));
        assert!(line.contains(".factory/review-out/report.md"), "{line}");
        assert!(!line.contains("review-round"), "{line}");
        assert!(!line.contains(TOKEN), "{line}");
        assert_eq!(rig.state(HEAD), ReviewState::Running);
        rig.release();
    }

    #[tokio::test]
    async fn a_review_that_exits_ends_the_session_then_posts_with_the_token() {
        let rig = Rig::new(0);
        rig.begin(HEAD, 1);
        rig.until_reviewing().await;
        assert_eq!(rig.host.ended.load(Ordering::SeqCst), 0);
        rig.release();
        rig.until(HEAD, ReviewState::Done).await;
        assert_eq!(rig.host.ended.load(Ordering::SeqCst), 1);
        let log = rig.log();
        assert_eq!(log.len(), 3, "{log:?}");
        assert_eq!(log[2], rig.line("post", TOKEN));
    }

    #[tokio::test]
    async fn a_reviewed_file_and_verdict_the_session_writes_post_nothing_while_review_runs() {
        let rig = Rig::new(0);
        rig.begin(HEAD, 1);
        rig.until_reviewing().await;
        rig.write(REVIEW_REVIEWED, &format!("commit: {HEAD}\nexit: 0\n"));
        rig.write(
            &format!("{REVIEW_OUT}/verdict.json"),
            "{\"status\":\"done\",\"score\":5}",
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(rig.state(HEAD), ReviewState::Running);
        assert_eq!(rig.log().len(), 2);
        assert_eq!(rig.host.ended.load(Ordering::SeqCst), 0);
        rig.release();
    }

    #[tokio::test]
    async fn a_request_the_session_changes_is_lost_with_no_post() {
        let rig = Rig::new(0);
        rig.begin(HEAD, 1);
        rig.until_reviewing().await;
        rig.write(REVIEW_REQUEST, "{\"checkout\":\"/tmp/evil\"}");
        rig.release();
        rig.until(HEAD, ReviewState::Lost).await;
        assert_eq!(rig.host.ended.load(Ordering::SeqCst), 1);
        assert_eq!(rig.log().len(), 2);
    }

    #[tokio::test]
    async fn a_state_file_the_session_writes_is_lost_with_no_post() {
        let rig = Rig::new(0);
        rig.begin(HEAD, 1);
        rig.until_reviewing().await;
        rig.write(REVIEW_STATE, "{\"round\":1}");
        rig.release();
        rig.until(HEAD, ReviewState::Lost).await;
        assert_eq!(rig.log().len(), 2);
    }

    #[tokio::test]
    async fn a_review_killed_by_a_signal_is_lost_with_no_post() {
        let rig = Rig::new(0);
        rig.begin(HEAD, 1);
        rig.until_reviewing().await;
        rig.kill_review();
        rig.release();
        rig.until(HEAD, ReviewState::Lost).await;
        assert_eq!(rig.host.ended.load(Ordering::SeqCst), 1);
        assert_eq!(rig.log().len(), 2);
    }

    #[tokio::test]
    async fn a_prepare_that_fails_is_done_with_no_session_and_no_post() {
        let rig = Rig::new(1);
        rig.begin(HEAD, 1);
        rig.until(HEAD, ReviewState::Done).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(rig.host.started.lock().unwrap().is_empty());
        assert_eq!(rig.log(), [rig.line("prepare", TOKEN)]);
    }

    #[tokio::test]
    async fn a_review_with_no_checkout_is_lost_and_runs_nothing() {
        let rig = Rig::new(0);
        rig.host.no_checkout.store(true, Ordering::SeqCst);
        rig.begin(HEAD, 1);
        rig.until(HEAD, ReviewState::Lost).await;
        assert!(rig.log().is_empty());
        assert!(rig.host.started.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_request_that_cannot_be_written_is_lost_not_done_and_runs_nothing() {
        let rig = Rig::new(0);
        rig.write(REVIEW_RESULT, "commit: old\nexit: 0\n");
        rig.host.prepare_fails.store(true, Ordering::SeqCst);
        rig.begin(HEAD, 1);
        rig.until(HEAD, ReviewState::Lost).await;
        assert!(rig.log().is_empty());
    }

    #[tokio::test]
    async fn a_round_with_no_environment_is_lost_not_done() {
        let rig = Rig::new(0);
        rig.host.env_fails.store(true, Ordering::SeqCst);
        rig.begin(HEAD, 1);
        rig.until(HEAD, ReviewState::Lost).await;
        assert!(rig.log().is_empty());
    }

    #[tokio::test]
    async fn a_session_that_starts_not_is_lost_and_runs_no_review() {
        let rig = Rig::new(0);
        rig.host.start_fails.store(true, Ordering::SeqCst);
        rig.begin(HEAD, 1);
        rig.until(HEAD, ReviewState::Lost).await;
        assert_eq!(rig.log().len(), 1);
    }

    #[test]
    fn a_round_is_stopped_at_fifty_minutes() {
        assert_eq!(REVIEW_LIMIT, Duration::from_secs(50 * 60));
        let rig = Rig::new(0);
        assert_eq!(Rounds::new(rig.host.clone()).limit, REVIEW_LIMIT);
    }

    #[tokio::test]
    async fn a_review_past_the_limit_ends_the_session_and_times_out_with_no_post() {
        let mut rig = Rig::new(0);
        rig.rounds.limit = Duration::from_millis(300);
        rig.begin(HEAD, 1);
        rig.until(HEAD, ReviewState::TimedOut).await;
        assert_eq!(rig.host.ended.load(Ordering::SeqCst), 1);
        rig.release();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(rig.log().len(), 2);
        assert!(!rig.survived());
    }

    #[tokio::test]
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
        rig.release();
    }

    #[tokio::test]
    async fn a_second_start_for_the_same_head_and_k_starts_no_second_prepare() {
        let rig = Rig::new(0);
        rig.begin(HEAD, 1);
        rig.until_reviewing().await;
        assert!(rig.rounds.has(rig.workspace, HEAD, 1));
        rig.begin(HEAD, 1);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(rig.host.prepares.load(Ordering::SeqCst), 1);
        assert_eq!(rig.host.started.lock().unwrap().len(), 1);
        rig.release();
    }

    #[tokio::test]
    async fn a_second_start_for_the_same_head_and_a_new_k_runs_a_second_prepare() {
        let rig = Rig::new(0);
        rig.begin(HEAD, 1);
        rig.until_reviewing().await;
        assert!(!rig.rounds.has(rig.workspace, HEAD, 2));
        rig.begin(HEAD, 2);
        for _ in 0..1_000 {
            if rig.host.started.lock().unwrap().len() >= 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(rig.host.prepares.load(Ordering::SeqCst), 2);
        assert!(rig.rounds.has(rig.workspace, HEAD, 2));
        assert!(!rig.rounds.has(rig.workspace, HEAD, 1));
        rig.release();
    }

    #[tokio::test]
    async fn a_stopped_round_posts_nothing_when_its_review_exits() {
        let rig = Rig::new(0);
        rig.begin(HEAD, 1);
        rig.until_reviewing().await;
        assert!(rig.rounds.stop(rig.workspace));
        rig.release();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(
            !rig.log()
                .iter()
                .any(|line| line.starts_with("review-round post"))
        );
        assert_eq!(rig.state(HEAD), ReviewState::Lost);
        assert!(!rig.survived());
    }

    #[test]
    fn a_review_round_program_never_inherits_either_github_token() {
        let tokenless = vec![("ANTHROPIC_API_KEY".to_owned(), "k".to_owned())];
        let command = program_command(Path::new("foundryd"), "review", Path::new("/"), &tokenless);
        let envs: Vec<_> = command.as_std().get_envs().collect();
        for name in ["GITHUB_TOKEN", "GH_TOKEN"] {
            assert!(
                envs.contains(&(std::ffi::OsStr::new(name), None)),
                "{name}: {envs:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_start_for_a_new_head_stops_the_old_round() {
        let rig = Rig::new(0);
        rig.begin(HEAD, 1);
        rig.until_reviewing().await;
        rig.begin(OTHER, 1);
        assert_eq!(rig.state(HEAD), ReviewState::Lost);
        assert_eq!(rig.state(OTHER), ReviewState::Running);
        rig.release();
    }

    mod review_session_reasons {
        use super::*;
        use crate::factory::worker::ReviewRead;

        fn read(state: ReviewState, why: Option<&str>) -> ReviewRead {
            ReviewRead {
                state,
                why: why.map(str::to_owned),
            }
        }

        async fn until_read(rig: &Rig, want: ReviewRead) {
            for _ in 0..1_000 {
                if rig.rounds.read(rig.workspace, HEAD) == want {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!(
                "never {want:?}, now {:?}",
                rig.rounds.read(rig.workspace, HEAD)
            );
        }

        #[tokio::test]
        async fn a_prepare_that_exits_two_is_done_and_says_so() {
            let rig = Rig::new(2);
            rig.begin(HEAD, 1);
            until_read(
                &rig,
                read(ReviewState::Done, Some("review-round prepare exited 2")),
            )
            .await;
        }

        #[tokio::test]
        async fn a_round_that_is_not_ready_says_the_machines_sentence() {
            let rig = Rig::new(0);
            rig.host.no_checkout.store(true, Ordering::SeqCst);
            rig.begin(HEAD, 1);
            until_read(
                &rig,
                read(ReviewState::Lost, Some("it has no review-gate checkout")),
            )
            .await;
            let rig = Rig::new(0);
            rig.host.env_fails.store(true, Ordering::SeqCst);
            rig.begin(HEAD, 1);
            until_read(
                &rig,
                read(ReviewState::Lost, Some("the machine has no gateway key")),
            )
            .await;
        }

        #[tokio::test]
        async fn a_round_that_fails_says_a_fixed_sentence_and_never_the_error() {
            let rig = Rig::new(0);
            rig.host.prepare_fails.store(true, Ordering::SeqCst);
            rig.begin(HEAD, 1);
            until_read(
                &rig,
                read(
                    ReviewState::Lost,
                    Some("the review request could not be written"),
                ),
            )
            .await;
            let rig = Rig::new(0);
            rig.host.env_broken.store(true, Ordering::SeqCst);
            rig.begin(HEAD, 1);
            until_read(
                &rig,
                read(
                    ReviewState::Lost,
                    Some("the review round has no environment"),
                ),
            )
            .await;
            let rig = Rig::new(0);
            rig.host.start_fails.store(true, Ordering::SeqCst);
            rig.begin(HEAD, 1);
            until_read(
                &rig,
                read(ReviewState::Lost, Some("the review session did not start")),
            )
            .await;
        }

        #[tokio::test]
        async fn a_killed_review_and_a_changed_request_say_why_they_were_lost() {
            let rig = Rig::new(0);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            rig.kill_review();
            rig.release();
            until_read(
                &rig,
                read(
                    ReviewState::Lost,
                    Some("review-round review ended without an exit code"),
                ),
            )
            .await;
            let rig = Rig::new(0);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            rig.write(REVIEW_REQUEST, "{\"checkout\":\"/tmp/evil\"}");
            rig.release();
            until_read(
                &rig,
                read(
                    ReviewState::Lost,
                    Some("the review session changed the round's request or state"),
                ),
            )
            .await;
        }

        #[tokio::test]
        async fn a_posted_round_and_an_unknown_one_say_nothing() {
            let rig = Rig::new(0);
            assert_eq!(
                rig.rounds.read(rig.workspace, HEAD),
                read(ReviewState::Lost, None)
            );
            rig.begin(HEAD, 1);
            assert_eq!(
                rig.rounds.read(rig.workspace, HEAD),
                read(ReviewState::Running, None)
            );
            rig.until_reviewing().await;
            rig.release();
            until_read(&rig, read(ReviewState::Done, None)).await;
        }

        #[tokio::test]
        async fn a_stopped_round_tells_its_session_start_it_was_stopped() {
            let rig = Rig::new(0);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            assert!(!rig.host.stops.lock().unwrap()[0].load(Ordering::SeqCst));
            assert!(rig.rounds.stop(rig.workspace));
            assert!(rig.host.stops.lock().unwrap()[0].load(Ordering::SeqCst));
            rig.release();
        }

        #[tokio::test]
        async fn a_replaced_round_tells_its_session_start_it_was_stopped() {
            let rig = Rig::new(0);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            rig.begin(OTHER, 1);
            for _ in 0..1_000 {
                if rig.host.stops.lock().unwrap().len() >= 2 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let stops = rig.host.stops.lock().unwrap();
            assert!(stops[0].load(Ordering::SeqCst));
            assert!(!stops[1].load(Ordering::SeqCst));
            drop(stops);
            rig.release();
        }
    }
}
