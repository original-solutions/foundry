use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::ids::{ProjectId, SessionId, WorkspaceId};
use foundry_proto::record::ReviewSession;
use futures::future::BoxFuture;
use tokio::process::Command;

use super::jobs::Jobs;
use super::live_review::{LiveReview, ended};
use super::session_job::{end_or_warn, remove_all, start_unless_stopped, write_new};
use crate::factory::messages::{Message, review_session_again, review_session_first};
use crate::factory::worker::{FactoryFile, ReviewRead, ReviewStart, ReviewState};
use crate::lock::lock;
use crate::plain_file::{Plain, WHOLE, plain_file, read_plain};
use crate::review_gate::finding::Earlier;
use crate::review_gate::material::Words;
use crate::review_gate::patch::Heads;
use crate::review_gate::run::{Asked, Reviewed, Times, review};
use crate::review_gate::state::Past;
use crate::review_prompts::Prompts;
use crate::secrets::redact;
use crate::session_keys::Refusal;
use crate::sessions::factory::{GateStart, SendRefused};
use crate::sessions::{Granted, RoundKeys, Sessions, off_the_runtime, refusal_sentence};
use crate::workspaces::review_result::ReviewExit;
use crate::workspaces::{
    BuiltInReview, REVIEW_FOUND, REVIEW_LIMIT, REVIEW_OUT, REVIEW_PAST, REVIEW_REQUEST,
    REVIEW_RESULT, REVIEW_REVIEWED, REVIEW_STATE, REVIEW_STATE_READ, REVIEW_TOKEN_VAR, ReviewSetup,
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

pub(crate) struct Panel {
    pub(crate) workspace: WorkspaceId,
    pub(crate) project: ProjectId,
    pub(crate) pr: u64,
    pub(crate) round: u32,
    pub(crate) worktree: PathBuf,
    pub(crate) copies: PathBuf,
    pub(crate) base: String,
    pub(crate) head: String,
    pub(crate) since: Option<String>,
    pub(crate) last_ran: Option<String>,
    pub(crate) words: Words,
    pub(crate) earlier: Vec<Earlier>,
    pub(crate) prompts: Prompts,
}

impl Panel {
    fn of(
        job: &Job,
        built_in: &BuiltInReview,
        past: &Past,
        worktree: &Path,
        copies: PathBuf,
    ) -> Self {
        let review = &job.review;
        Panel {
            workspace: job.workspace,
            project: job.project,
            pr: review.pr,
            round: past.round.saturating_add(1),
            worktree: worktree.to_path_buf(),
            copies,
            base: if review.base_sha.is_empty() {
                format!("origin/{}", review.base)
            } else {
                review.base_sha.clone()
            },
            head: review.head.clone(),
            since: (past.round > 0).then(|| past.head.clone()),
            last_ran: (past.round > 0).then(|| past.ran.clone()),
            words: Words {
                pull_request: redact(&built_in.pull_request),
                issue: redact(&built_in.issue),
                comments: built_in.comments.iter().map(|one| redact(one)).collect(),
            },
            earlier: past.earlier(),
            prompts: built_in.prompts.clone(),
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

    fn reviews(&self) -> PathBuf;

    fn start(
        &self,
        workspace: WorkspaceId,
        start: GateStart,
        repo: String,
        first: Message,
        stopped: Arc<AtomicBool>,
    ) -> BoxFuture<'static, Result<SessionId, String>>;

    fn send(
        &self,
        session: SessionId,
        message: Message,
    ) -> BoxFuture<'static, Result<u64, SendRefused>>;

    fn end(&self, workspace: WorkspaceId) -> BoxFuture<'static, ()>;

    fn personas(
        &self,
        panel: Panel,
        stopped: Arc<AtomicBool>,
    ) -> BoxFuture<'static, Result<Reviewed, String>>;

    fn issue(&self, round: String) -> BoxFuture<'static, Result<Option<RoundKey>, String>>;

    fn key_done(&self, key: RoundKey);

    fn round_stopped(&self, round: String);
}

pub(crate) enum RoundKey {
    Issued {
        round: String,
        base_url: String,
        key: String,
    },
    Static {
        round: String,
        base_url: String,
        key: String,
    },
}

impl RoundKey {
    pub(crate) fn round(&self) -> &str {
        match self {
            RoundKey::Issued { round, .. } | RoundKey::Static { round, .. } => round,
        }
    }

    pub(crate) fn value(&self) -> &str {
        match self {
            RoundKey::Issued { key, .. } | RoundKey::Static { key, .. } => key,
        }
    }

    pub(crate) fn base_url(&self) -> &str {
        match self {
            RoundKey::Issued { base_url, .. } | RoundKey::Static { base_url, .. } => base_url,
        }
    }
}

const ROUND_KEY_MIN_TTL: u64 = 3600;

fn issue_from(
    found: Option<RoundKeys>,
    round: String,
) -> BoxFuture<'static, Result<Option<RoundKey>, String>> {
    Box::pin(async move {
        let Some(found) = found else {
            return Ok(None);
        };
        tokio::task::spawn_blocking(move || issue_round(found, round))
            .await
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "a review round's key was not issued");
                Err(refusal_sentence(&Refusal::Failed { status: None }).to_owned())
            })
    })
}

fn let_go(found: Option<RoundKeys>, key: RoundKey) {
    let Some(found) = found else {
        return;
    };
    let keys = found.keys;
    off_the_runtime(move || match &key {
        RoundKey::Issued { .. } => keys.end(key.round()),
        RoundKey::Static { .. } => keys.static_key_ended(key.round()),
    });
}

fn stop_round(found: Option<RoundKeys>, round: String) {
    let Some(found) = found else {
        return;
    };
    let keys = found.keys;
    off_the_runtime(move || {
        keys.end(&round);
        keys.static_key_ended(&round);
    });
}

fn issue_round(found: RoundKeys, round: String) -> Result<Option<RoundKey>, String> {
    let granted = found.credential(&round, Some(ROUND_KEY_MIN_TTL))?;
    Ok(granted.map(|granted| match granted {
        Granted::Issued { base_url, key } => RoundKey::Issued {
            round,
            base_url,
            key: key.expose().to_owned(),
        },
        Granted::Static(gateway) => RoundKey::Static {
            round,
            base_url: gateway.base_url,
            key: gateway.key,
        },
    }))
}

struct HeldKey {
    host: Arc<dyn RoundHost>,
    pending: Option<String>,
    key: Option<RoundKey>,
}

impl HeldKey {
    fn value(&self) -> Option<&str> {
        self.key.as_ref().map(RoundKey::value)
    }

    fn base_url(&self) -> Option<&str> {
        self.key.as_ref().map(RoundKey::base_url)
    }
}

impl Drop for HeldKey {
    fn drop(&mut self) {
        if let Some(key) = self.key.take() {
            self.host.key_done(key);
        } else if let Some(round) = self.pending.take() {
            self.host.round_stopped(round);
        }
    }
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

impl RoundHost for LiveHost {
    fn prepare(
        &self,
        workspace: WorkspaceId,
        review: ReviewSetup,
    ) -> BoxFuture<'static, Result<PathBuf, Unprepared>> {
        let workspaces = self.workspaces.clone();
        Box::pin(async move {
            if !review.base_sha.is_empty()
                && let Err(why) = workspaces.fetch_base(workspace, &review.base_sha).await
            {
                tracing::warn!(%workspace, base = %redact(&review.base_sha), why = %why, "the review's base commit could not be fetched");
            }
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

    fn reviews(&self) -> PathBuf {
        self.workspaces.data_dir().join("reviews")
    }

    fn start(
        &self,
        workspace: WorkspaceId,
        start: GateStart,
        repo: String,
        first: Message,
        stopped: Arc<AtomicBool>,
    ) -> BoxFuture<'static, Result<SessionId, String>> {
        let workspaces = self.workspaces.clone();
        let sessions = self.sessions.clone();
        Box::pin(async move {
            start_unless_stopped(
                workspaces,
                sessions,
                workspace,
                stopped,
                "a stopped round's review session did not end",
                move |sessions, worktree| async move {
                    sessions
                        .start_review_session(workspace, &worktree, start, Some(repo), first)
                        .await
                },
            )
            .await
            .map_err(|failed| failed.said("the round was stopped"))
        })
    }

    fn send(
        &self,
        session: SessionId,
        message: Message,
    ) -> BoxFuture<'static, Result<u64, SendRefused>> {
        let sessions = self.sessions.clone();
        Box::pin(async move { sessions.send_factory(session, message, None).await })
    }

    fn end(&self, workspace: WorkspaceId) -> BoxFuture<'static, ()> {
        let sessions = self.sessions.clone();
        Box::pin(async move {
            end_or_warn(&sessions, workspace, "a review session did not end").await;
        })
    }

    fn personas(
        &self,
        panel: Panel,
        stopped: Arc<AtomicBool>,
    ) -> BoxFuture<'static, Result<Reviewed, String>> {
        let workspaces = self.workspaces.clone();
        let sessions = self.sessions.clone();
        Box::pin(async move {
            let round = sessions
                .next_round(panel.project, panel.pr)
                .await
                .map_err(|error| redact(&error.to_string()))?;
            let running = sessions.review_running(panel.workspace);
            let host = LiveReview {
                workspaces,
                sessions: sessions.clone(),
                project: panel.project,
                of: Some((panel.pr, panel.round)),
                review: ReviewSession {
                    pull_request: Some(panel.pr),
                    round,
                    persona: String::new(),
                    head: panel.head.clone(),
                    outcome: None,
                },
                started: Arc::default(),
            };
            let asked = Asked {
                workspace: panel.workspace,
                checkout: &panel.worktree,
                copies: &panel.copies,
                heads: Heads {
                    base: &panel.base,
                    head: &panel.head,
                    since: panel.since.as_deref(),
                },
                words: panel.words,
                earlier: panel.earlier,
                prompts: panel.prompts,
                last_ran: panel.last_ran,
                times: Times::default(),
            };
            let reviewed = review(host, asked, &stopped).await;
            let finished = reviewed.is_ok() && !stopped.load(Ordering::Relaxed);
            ended(sessions, running, finished).await;
            reviewed
        })
    }

    fn issue(&self, round: String) -> BoxFuture<'static, Result<Option<RoundKey>, String>> {
        issue_from(self.sessions.round_keys(), round)
    }

    fn key_done(&self, key: RoundKey) {
        let_go(self.sessions.round_keys(), key);
    }

    fn round_stopped(&self, round: String) {
        stop_round(self.sessions.round_keys(), round);
    }
}

const NUDGE_EVERY: Duration = Duration::from_secs(3 * 60);
const LOOK_EVERY: Duration = Duration::from_secs(10);
const SEEN_CAP: u64 = 1 << 20;
const ENDED_PHASES: [&str; 3] = ["done", "aborted", "incomplete"];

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
    unposted: bool,
}

impl Progress {
    fn read(&self) -> ReviewRead {
        ReviewRead {
            state: self.phase.state(),
            why: self.why.clone(),
            posted: self.unposted.then_some(false),
        }
    }
}

#[derive(Clone)]
pub(crate) struct Rounds {
    host: Arc<dyn RoundHost>,
    swept: Arc<tokio::sync::OnceCell<()>>,
    jobs: Jobs<(String, u32), Arc<Mutex<Progress>>>,
    limit: Duration,
    nudge_every: Duration,
    look_every: Duration,
}

impl Rounds {
    pub(crate) fn new(host: Arc<dyn RoundHost>) -> Self {
        Self {
            host,
            swept: Arc::default(),
            jobs: Jobs::default(),
            limit: REVIEW_LIMIT,
            nudge_every: NUDGE_EVERY,
            look_every: LOOK_EVERY,
        }
    }

    pub(crate) fn has(&self, workspace: WorkspaceId, head: &str, k: u32) -> bool {
        self.jobs.has(workspace, &(head.to_owned(), k))
    }

    pub(crate) fn stop(&self, workspace: WorkspaceId) -> bool {
        self.jobs.stop(workspace)
    }

    pub(crate) fn at_work(&self, workspace: WorkspaceId) -> bool {
        self.held(workspace, |_, progress| {
            progress.phase.state() == ReviewState::Running
        })
    }

    pub(crate) fn holds(&self, workspace: WorkspaceId, commit: &str) -> bool {
        self.held(workspace, |head, _| head == commit)
    }

    fn held(&self, workspace: WorkspaceId, asked: impl FnOnce(&str, &Progress) -> bool) -> bool {
        self.jobs
            .with(workspace, |(head, _), progress| {
                asked(head, &lock(progress))
            })
            .unwrap_or(false)
    }

    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub(crate) fn state(&self, workspace: WorkspaceId, commit: &str) -> ReviewState {
        self.read(workspace, commit).state
    }

    pub(crate) fn read(&self, workspace: WorkspaceId, commit: &str) -> ReviewRead {
        self.jobs
            .with(workspace, |(head, _), progress| {
                (head == commit).then(|| lock(progress).read())
            })
            .flatten()
            .unwrap_or_else(|| ReviewRead::from(ReviewState::Lost))
    }

    pub(crate) fn begin(&self, workspace: WorkspaceId, start: ReviewStart) {
        let ReviewStart {
            project,
            model,
            effort,
            review,
        } = start;
        let key = (review.head.clone(), review.k);
        let progress = Arc::new(Mutex::new(Progress {
            phase: Phase::Preparing,
            why: None,
            unposted: false,
        }));
        let held = progress.clone();
        self.jobs.begin(workspace, key, held, |stopped| {
            tokio::spawn(run(Job {
                workspace,
                project,
                model,
                effort,
                review,
                host: self.host.clone(),
                swept: self.swept.clone(),
                progress,
                stopped,
                limit: self.limit,
                nudge_every: self.nudge_every,
                look_every: self.look_every,
            }))
        });
    }
}

struct Job {
    workspace: WorkspaceId,
    project: ProjectId,
    model: String,
    effort: String,
    review: ReviewSetup,
    host: Arc<dyn RoundHost>,
    swept: Arc<tokio::sync::OnceCell<()>>,
    progress: Arc<Mutex<Progress>>,
    stopped: Arc<AtomicBool>,
    limit: Duration,
    nudge_every: Duration,
    look_every: Duration,
}

impl Job {
    fn set(&self, phase: Phase) {
        lock(&self.progress).phase = phase;
    }

    fn unposted(&self) {
        lock(&self.progress).unposted = true;
    }

    fn ends(&self, phase: Phase, why: &str) {
        let mut progress = lock(&self.progress);
        progress.phase = phase;
        progress.why = Some(why.to_owned());
    }
}

fn has_verdict(result: Option<&Plain>) -> bool {
    result
        .and_then(|plain| crate::factory::review::parse(&plain.head))
        .is_some_and(|file| file.last.is_some())
}

fn wrote_its_result(post: Option<i32>) -> bool {
    post.and_then(|code| u8::try_from(code).ok())
        .and_then(|code| ReviewExit::try_from(code).ok())
        .is_some_and(|exit| !matches!(exit, ReviewExit::NotStarted | ReviewExit::WriteFailed))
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
        ref review,
        ref host,
        ref swept,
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
    swept.get_or_init(|| sweep(host.reviews())).await;
    let folder = match Folder::make(&host.reviews(), workspace).await {
        Ok(folder) => folder,
        Err(error) => {
            tracing::warn!(%workspace, %error, "a review round's folder could not be made");
            return job.ends(Phase::Lost, "the review round's folder could not be made");
        }
    };
    let tree = folder.tree();
    let tree = Some(tree.as_path());
    let prepared = child(&program, "prepare", &worktree, tree, &env).await;
    let result = plain_file(&worktree, REVIEW_RESULT, SEEN_CAP).ok();
    let wrote = wrote_its_result(prepared);
    if prepared != Some(0) && !(wrote && has_verdict(result.as_ref())) {
        if result.is_some() && !wrote {
            job.unposted();
        }
        return job.ends(Phase::Done, &exited("prepare", prepared));
    }
    if result.is_some() {
        return job.set(Phase::Done);
    }
    let pinned = match Pinned::read(&worktree).await {
        Ok(pinned) => pinned,
        Err(error) => {
            tracing::warn!(%workspace, %error, "a review round's request or state cannot be read");
            return job.ends(Phase::Lost, "the round's request or state cannot be read");
        }
    };
    job.set(Phase::Reviewing);
    let why = match &review.built_in {
        Some(built_in) => {
            let receipt = match Pinned::one(&worktree, RECEIPT).await {
                Ok(receipt) => receipt,
                Err(error) => return lost(&job, &format!("{RECEIPT} cannot be read: {error}")),
            };
            if let Err(why) = put_away(&worktree).await {
                return lost(&job, &why);
            }
            let past = pinned.past.as_ref();
            let read = by_the_personas(&job, built_in, past, &worktree, folder.copies()).await;
            if read.is_ok() {
                if !Pinned::read(&worktree)
                    .await
                    .is_ok_and(|now| now == Pinned::default())
                {
                    tracing::warn!(%workspace, "{TOUCHED}");
                    return job.ends(Phase::Lost, TOUCHED);
                }
                if let Err(why) = pinned.put_back(&worktree).await {
                    return lost(&job, &why);
                }
                if let Some(receipt) = receipt
                    && let Err(why) = write_new(&worktree, RECEIPT, &receipt.head).await
                {
                    return lost(&job, &why);
                }
            }
            read
        }
        None => by_the_program(&job, &program, &worktree, tree, &env).await,
    };
    let why = match why {
        Ok(why) => why,
        Err(Ended) => return,
    };
    if !Pinned::read(&worktree).await.is_ok_and(|now| now == pinned) {
        tracing::warn!(%workspace, "{TOUCHED}");
        return job.ends(Phase::Lost, TOUCHED);
    }
    job.set(Phase::Posting);
    let post = child(&program, "post", &worktree, tree, &env).await;
    if !wrote_its_result(post) {
        job.unposted();
    }
    match why {
        Some(why) => job.ends(Phase::Done, &why),
        None => job.set(Phase::Done),
    }
}

const TOUCHED: &str = "the review session changed the round's request or state";

const RECEIPT: &str = FactoryFile::AcReceipt.path();

async fn put_away(worktree: &Path) -> Result<(), String> {
    let own = [
        REVIEW_REQUEST,
        REVIEW_STATE,
        REVIEW_STATE_READ,
        REVIEW_PAST,
        REVIEW_FOUND,
        REVIEW_REVIEWED,
        RECEIPT,
    ];
    remove_all(worktree, &own).await
}

fn lost(job: &Job, why: &str) {
    tracing::warn!(workspace = %job.workspace, why, "a review's own files cannot be moved");
    job.ends(Phase::Lost, "the review's own files cannot be moved");
}

struct Ended;

async fn by_the_program(
    job: &Job,
    program: &Path,
    worktree: &Path,
    tree: Option<&Path>,
    env: &[(String, String)],
) -> Result<Option<String>, Ended> {
    let Job {
        workspace,
        project,
        ref host,
        ..
    } = *job;
    let ends = |phase, why: &str| {
        job.ends(phase, why);
        Err(Ended)
    };
    let report = format!("{REVIEW_OUT}/report.md");
    let first = review_session_first(&report);
    let gate = GateStart {
        project,
        model: job.model.clone(),
        effort: job.effort.clone(),
        run: None,
    };
    let session = match host
        .start(
            workspace,
            gate,
            job.review.repo.clone(),
            first,
            job.stopped.clone(),
        )
        .await
    {
        Ok(session) => session,
        Err(why) => {
            tracing::warn!(%workspace, %why, "a review session did not start");
            return ends(Phase::Lost, "the review session did not start");
        }
    };
    let round = SessionId::random().to_string();
    let mut held = HeldKey {
        host: host.clone(),
        pending: Some(round.clone()),
        key: None,
    };
    let issued = host.issue(round).await;
    held.pending = None;
    match issued {
        Ok(key) => held.key = key,
        Err(said) => {
            host.end(workspace).await;
            return ends(Phase::Lost, &said);
        }
    }
    let model: Vec<(String, String)> = held
        .base_url()
        .zip(held.value())
        .into_iter()
        .flat_map(|(base_url, key)| crate::gateway::issued_env(base_url, key))
        .collect();
    let mut tokenless: Vec<(String, String)> = env
        .iter()
        .filter(|(key, _)| key != REVIEW_TOKEN_VAR)
        .filter(|(key, _)| !model.iter().any(|(name, _)| name == key))
        .cloned()
        .collect();
    tokenless.extend(model);
    let watcher = Watcher {
        host: host.as_ref(),
        session,
        worktree,
        report: &report,
        nudge_every: job.nudge_every,
        look_every: job.look_every,
    };
    let reviewed = tokio::time::timeout(job.limit, async {
        tokio::select! {
            code = child(program, "review", worktree, tree, &tokenless) => code,
            never = watcher.watch() => match never {},
        }
    })
    .await;
    host.end(workspace).await;
    drop(held);
    match reviewed {
        Err(_) => {
            job.set(Phase::TimedOut);
            return Err(Ended);
        }
        Ok(None) => return ends(Phase::Lost, &exited("review", None)),
        Ok(Some(_)) => {}
    }
    Ok(None)
}

async fn by_the_personas(
    job: &Job,
    built_in: &BuiltInReview,
    past: Option<&Plain>,
    worktree: &Path,
    copies: PathBuf,
) -> Result<Option<String>, Ended> {
    let workspace = job.workspace;
    let lost = |why: &str| {
        tracing::warn!(%workspace, "{why}");
        job.ends(Phase::Lost, why);
        Ended
    };
    let past: Past = past
        .and_then(|plain| serde_json::from_slice(&plain.head).ok())
        .ok_or_else(|| lost("the pull request's earlier rounds cannot be read"))?;
    let panel = Panel::of(job, built_in, &past, worktree, copies);
    let reviewing = job.host.personas(panel, job.stopped.clone());
    let Ok(reviewed) = tokio::time::timeout(job.limit, reviewing).await else {
        job.set(Phase::TimedOut);
        return Err(Ended);
    };
    let (exit, why) = match &reviewed {
        Ok(reviewed) if reviewed.score == TOP_SCORE => (ReviewExit::Done, None),
        Ok(_) => (ReviewExit::Open, None),
        Err(why) => (ReviewExit::Incomplete, Some(redact(why))),
    };
    if let Some(why) = &why {
        tracing::warn!(%workspace, %why, "a built-in review did not finish");
    }
    kept(worktree, &job.review.head, reviewed.ok(), exit)
        .await
        .map_err(|error| {
            tracing::warn!(%workspace, %error, "a built-in review was not written down");
            lost("what the review found could not be written down")
        })?;
    Ok(why)
}

async fn kept(
    worktree: &Path,
    head: &str,
    reviewed: Option<Reviewed>,
    exit: ReviewExit,
) -> Result<(), String> {
    if let Some(reviewed) = reviewed {
        let found = serde_json::to_vec(&reviewed).map_err(|error| error.to_string())?;
        write_new(worktree, REVIEW_FOUND, &found).await?;
    }
    let verdict = format!("commit: {head}\nexit: {}\n", u8::from(exit));
    write_new(worktree, REVIEW_REVIEWED, verdict.as_bytes()).await
}

async fn sweep(reviews: PathBuf) {
    if let Err(error) = crate::removal::gone(tokio::fs::remove_dir_all(&reviews).await) {
        tracing::warn!(
            path = %reviews.display(),
            %error,
            "review round folders left by an earlier run cannot be removed"
        );
    }
}

struct Folder(PathBuf);

impl Folder {
    async fn make(reviews: &Path, workspace: WorkspaceId) -> std::io::Result<Self> {
        let mine = reviews.join(workspace.to_string());
        crate::removal::gone(tokio::fs::remove_dir_all(&mine).await)?;
        tokio::fs::create_dir_all(&mine).await?;
        let folder = mine.join(uuid::Uuid::new_v4().to_string());
        tokio::fs::create_dir(&folder).await?;
        Ok(Folder(folder))
    }

    fn tree(&self) -> PathBuf {
        self.0.join("tree")
    }

    fn copies(&self) -> PathBuf {
        self.0.join("copies")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let folder = std::mem::take(&mut self.0);
        let remove = move || {
            if let Err(error) = crate::removal::gone(std::fs::remove_dir_all(&folder)) {
                tracing::warn!(folder = %folder.display(), %error, "a review round's folder was not removed");
            }
        };
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn_blocking(remove);
            }
            Err(_) => remove(),
        }
    }
}

#[derive(Default)]
struct Seen {
    phase: Option<String>,
    report: Option<Plain>,
}

impl Seen {
    async fn read(worktree: &Path, report: &str) -> Self {
        let worktree = worktree.to_path_buf();
        let status = format!("{REVIEW_OUT}/status.json");
        let report = report.to_owned();
        tokio::task::spawn_blocking(move || {
            let phase = plain_file(&worktree, &status, SEEN_CAP)
                .ok()
                .and_then(|plain| serde_json::from_slice::<serde_json::Value>(&plain.head).ok())
                .and_then(|status| status.get("phase")?.as_str().map(str::to_owned));
            Seen {
                phase,
                report: plain_file(&worktree, &report, SEEN_CAP).ok(),
            }
        })
        .await
        .unwrap_or_default()
    }

    fn ended(&self) -> bool {
        self.phase
            .as_deref()
            .is_some_and(|phase| ENDED_PHASES.contains(&phase))
    }
}

struct Watcher<'a> {
    host: &'a dyn RoundHost,
    session: SessionId,
    worktree: &'a Path,
    report: &'a str,
    nudge_every: Duration,
    look_every: Duration,
}

impl Watcher<'_> {
    async fn watch(&self) -> Infallible {
        let mut told = Seen::read(self.worktree, self.report).await;
        let mut since = tokio::time::Instant::now();
        loop {
            tokio::time::sleep(self.look_every).await;
            let seen = Seen::read(self.worktree, self.report).await;
            if seen.ended() {
                continue;
            }
            let moved = seen.phase.is_some() && seen.phase != told.phase;
            let changed = seen.report != told.report && since.elapsed() >= self.nudge_every;
            if !(moved || changed) {
                continue;
            }
            match self
                .host
                .send(self.session, review_session_again(self.report))
                .await
            {
                Err(SendRefused::NotIdle) => continue,
                Err(
                    refused @ (SendRefused::NoSuchSession
                    | SendRefused::BodyWithoutPath
                    | SendRefused::SecretsUnreadable),
                ) => {
                    tracing::debug!(session = %self.session, why = %refused, "a review session is no longer asked to read its report again");
                    return std::future::pending().await;
                }
                Err(refused) => {
                    tracing::debug!(session = %self.session, why = %redact(&refused.to_string()), "a review session's read-again message failed and is not tried again");
                }
                Ok(_) => {}
            }
            told = Seen {
                phase: seen.phase.or(told.phase),
                report: seen.report,
            };
            since = tokio::time::Instant::now();
        }
    }
}

#[derive(Default, PartialEq, Eq)]
struct Pinned {
    request: Option<Plain>,
    state: Option<Plain>,
    state_read: Option<Plain>,
    past: Option<Plain>,
}

impl Pinned {
    async fn read(worktree: &Path) -> std::io::Result<Self> {
        Ok(Pinned {
            request: Self::one(worktree, REVIEW_REQUEST).await?,
            state: Self::one(worktree, REVIEW_STATE).await?,
            state_read: Self::one(worktree, REVIEW_STATE_READ).await?,
            past: Self::one(worktree, REVIEW_PAST).await?,
        })
    }

    async fn put_back(&self, worktree: &Path) -> Result<(), String> {
        for (path, kept) in [
            (REVIEW_REQUEST, &self.request),
            (REVIEW_STATE, &self.state),
            (REVIEW_STATE_READ, &self.state_read),
            (REVIEW_PAST, &self.past),
        ] {
            if let Some(kept) = kept {
                write_new(worktree, path, &kept.head).await?;
            }
        }
        Ok(())
    }

    async fn one(worktree: &Path, path: &str) -> std::io::Result<Option<Plain>> {
        match read_plain(worktree, path, WHOLE).await {
            Ok(plain) => Ok(Some(plain)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}

const TOP_SCORE: u8 = 5;
const STDERR_KEPT: usize = 4096;
const MODEL_KEY_VAR: &str = "ANTHROPIC_AUTH_TOKEN";

async fn child(
    program: &Path,
    mode: &str,
    worktree: &Path,
    tree: Option<&Path>,
    env: &[(String, String)],
) -> Option<i32> {
    let (code, said) = run_program(program, mode, worktree, tree, env).await;
    if code != Some(0) {
        tracing::warn!(mode, ?code, stderr = %said, "a review round's program did not exit 0");
    }
    code
}

fn program_command(
    program: &Path,
    mode: &str,
    worktree: &Path,
    tree: Option<&Path>,
    env: &[(String, String)],
) -> Command {
    let mut command = Command::new(program);
    command.arg("review-round").arg(mode).arg(REVIEW_REQUEST);
    if let Some(tree) = tree {
        command.arg(tree);
    }
    command
        .current_dir(worktree)
        .env_remove(REVIEW_TOKEN_VAR)
        .env_remove(crate::git_auth::GH_TOKEN_VAR)
        .env_remove(crate::git_auth::TOKEN_VAR)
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
    tree: Option<&Path>,
    env: &[(String, String)],
) -> (Option<i32>, String) {
    let spawned = program_command(program, mode, worktree, tree, env).spawn();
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
        if (key == REVIEW_TOKEN_VAR || key == MODEL_KEY_VAR) && !value.is_empty() {
            text = text.replace(value.as_str(), "***");
        }
    }
    let text = redact(text.trim_end());
    crate::tail::tail_bytes(&text, STDERR_KEPT).to_owned()
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::time::Duration;

    use foundry_proto::factory::{KeysMode, RunId};
    use foundry_proto::ids::{ProjectId, SessionId, WorkspaceId};
    use futures::future::BoxFuture;

    use super::*;
    use crate::factory::messages::Message;
    use crate::factory::worker::{ReviewStart, ReviewState};
    use crate::sessions::factory::{GateStart, SendRefused};
    use crate::workspaces::ReviewSetup;
    use crate::workspaces::{REVIEW_RESULT, REVIEW_REVIEWED, REVIEW_STATE_READ};

    const TOKEN: &str = "ghs_roundTokenValue0123456789abcdefXYZ";
    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
    const OTHER: &str = "89abcdef0123456789abcdef0123456789abcdef";

    struct Host {
        worktree: PathBuf,
        program: PathBuf,
        reviews: PathBuf,
        prepares: AtomicUsize,
        ended: AtomicUsize,
        no_checkout: AtomicBool,
        prepare_fails: AtomicBool,
        env_fails: AtomicBool,
        env_broken: AtomicBool,
        start_fails: AtomicBool,
        started: Mutex<Vec<(String, String, String)>>,
        judged: Mutex<Vec<(String, Option<RunId>)>>,
        session: Mutex<Option<SessionId>>,
        refusals: AtomicUsize,
        typed_then_fails: AtomicUsize,
        unfinished: AtomicUsize,
        gone: AtomicBool,
        prompts: AtomicU64,
        tries: AtomicUsize,
        sent: Mutex<Vec<(SessionId, String)>>,
        sent_at: Mutex<Vec<std::time::Instant>>,
        stops: Mutex<Vec<Arc<AtomicBool>>>,
        keying: Mutex<issued_keys::Keying>,
        asked: Mutex<Vec<String>>,
        done: Mutex<Vec<(bool, String, String)>>,
        stopped: Mutex<Vec<String>>,
        panels: Mutex<Vec<Panel>>,
        answer: Mutex<Option<Result<Reviewed, String>>>,
        dropped: Arc<AtomicBool>,
        changes: Mutex<Option<PathBuf>>,
        seen: Mutex<Vec<(&'static str, String)>>,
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
            let issued = match &*self.keying.lock().unwrap() {
                issued_keys::Keying::Live(live) => live.review_env(),
                _ => Vec::new(),
            };
            Box::pin(async move {
                let mut env = vec![("GITHUB_TOKEN".to_owned(), token)];
                env.extend(issued);
                Ok(env)
            })
        }

        fn program(&self) -> PathBuf {
            self.program.clone()
        }

        fn reviews(&self) -> PathBuf {
            self.reviews.clone()
        }

        fn start(
            &self,
            _workspace: WorkspaceId,
            start: GateStart,
            repo: String,
            first: Message,
            stopped: Arc<AtomicBool>,
        ) -> BoxFuture<'static, Result<SessionId, String>> {
            self.stops.lock().unwrap().push(stopped);
            if self.start_fails.load(Ordering::SeqCst) {
                return Box::pin(async { Err("the session did not start".to_owned()) });
            }
            self.judged.lock().unwrap().push((repo, start.run));
            self.started
                .lock()
                .unwrap()
                .push((start.model, start.effort, first.line));
            let session = SessionId::random();
            *self.session.lock().unwrap() = Some(session);
            Box::pin(async move { Ok(session) })
        }

        fn send(
            &self,
            session: SessionId,
            message: Message,
        ) -> BoxFuture<'static, Result<u64, SendRefused>> {
            self.tries.fetch_add(1, Ordering::SeqCst);
            let refused = |left: &AtomicUsize| {
                left.try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                    left.checked_sub(1)
                })
                .is_ok()
            };
            let answer = if self.gone.load(Ordering::SeqCst) {
                Err(SendRefused::NoSuchSession)
            } else if refused(&self.refusals) {
                Err(SendRefused::NotIdle)
            } else {
                let prompts = self.prompts.fetch_add(1, Ordering::SeqCst);
                self.sent.lock().unwrap().push((session, message.line));
                self.sent_at.lock().unwrap().push(std::time::Instant::now());
                if refused(&self.typed_then_fails) {
                    Err(SendRefused::Failed {
                        reason: "the terminal did not answer".to_owned(),
                        prompts: Some(prompts),
                    })
                } else if refused(&self.unfinished) {
                    Err(SendRefused::Failed {
                        reason: "the send did not finish".to_owned(),
                        prompts: None,
                    })
                } else {
                    Ok(prompts)
                }
            };
            Box::pin(async move { answer })
        }

        fn end(&self, _workspace: WorkspaceId) -> BoxFuture<'static, ()> {
            self.ended.fetch_add(1, Ordering::SeqCst);
            Box::pin(async {})
        }

        fn personas(
            &self,
            panel: Panel,
            _stopped: Arc<AtomicBool>,
        ) -> BoxFuture<'static, Result<Reviewed, String>> {
            self.panels.lock().unwrap().push(panel);
            *self.seen.lock().unwrap() = built_in_review::own_files(&self.worktree);
            let answer = self.answer.lock().unwrap().take();
            if let Some(path) = self.changes.lock().unwrap().take() {
                std::fs::write(path, "{}").unwrap();
            }
            let dropped = built_in_review::Dropped(self.dropped.clone());
            Box::pin(async move {
                let _dropped = dropped;
                match answer {
                    Some(answer) => answer,
                    None => std::future::pending().await,
                }
            })
        }

        fn issue(&self, round: String) -> BoxFuture<'static, Result<Option<RoundKey>, String>> {
            self.asked.lock().unwrap().push(round.clone());
            let answer = match &*self.keying.lock().unwrap() {
                issued_keys::Keying::Static => Ok(None),
                issued_keys::Keying::Issued => Ok(Some(RoundKey::Issued {
                    round,
                    base_url: "https://gw.example".to_owned(),
                    key: issued_keys::ISSUED.to_owned(),
                })),
                issued_keys::Keying::StaticAllowed => Ok(Some(RoundKey::Static {
                    round,
                    base_url: "https://gw.example".to_owned(),
                    key: issued_keys::GATEWAY_SECRET.to_owned(),
                })),
                issued_keys::Keying::Refused(said) => Err(said.clone()),
                issued_keys::Keying::Live(live) => return issue_from(live.found(), round),
            };
            Box::pin(async move { answer })
        }

        fn key_done(&self, key: RoundKey) {
            let issued = matches!(key, RoundKey::Issued { .. });
            self.done.lock().unwrap().push((
                issued,
                key.round().to_owned(),
                key.value().to_owned(),
            ));
            if let issued_keys::Keying::Live(live) = &*self.keying.lock().unwrap() {
                let_go(live.found(), key);
            }
        }

        fn round_stopped(&self, round: String) {
            self.stopped.lock().unwrap().push(round.clone());
            if let issued_keys::Keying::Live(live) = &*self.keying.lock().unwrap() {
                stop_round(live.found(), round);
            }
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
                    "#!/bin/sh\n[ -n \"$4\" ] && mkdir -p \"$4\"\nprintf '%s|%s|%s\\n' \"$*\" \"$(pwd)\" \"${{GITHUB_TOKEN-unset}}\" >> {log}\nprintf '%s=%s\\n' \"$2\" \"${{ANTHROPIC_AUTH_TOKEN-unset}}\" >> {keys}\nprintf '%s=%s\\n' \"$2\" \"${{ANTHROPIC_BASE_URL-unset}}\" >> {urls}\nprintf '%s=%s\\n' \"$2\" \"${{ANTHROPIC_API_KEY-unset}}\" >> {api_keys}\n[ \"$2\" = prepare ] && exit {prepare_exit}\nif [ \"$2\" = review ]; then\n  while [ ! -e {release} ]; do sleep 0.02; done\n  : > {survived}\n  [ -e {kill} ] && kill -9 $$\n  exit 10\nfi\nexit 0\n",
                    log = log.display(),
                    keys = dir.path().join("keys.txt").display(),
                    urls = dir.path().join("urls.txt").display(),
                    api_keys = dir.path().join("api_keys.txt").display(),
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
                reviews: std::fs::canonicalize(dir.path()).unwrap().join("reviews"),
                prepares: AtomicUsize::new(0),
                ended: AtomicUsize::new(0),
                no_checkout: AtomicBool::new(false),
                prepare_fails: AtomicBool::new(false),
                env_fails: AtomicBool::new(false),
                env_broken: AtomicBool::new(false),
                start_fails: AtomicBool::new(false),
                started: Mutex::default(),
                judged: Mutex::default(),
                session: Mutex::default(),
                refusals: AtomicUsize::new(0),
                typed_then_fails: AtomicUsize::new(0),
                unfinished: AtomicUsize::new(0),
                gone: AtomicBool::new(false),
                prompts: AtomicU64::new(0),
                tries: AtomicUsize::new(0),
                sent: Mutex::default(),
                sent_at: Mutex::default(),
                stops: Mutex::default(),
                keying: Mutex::new(issued_keys::Keying::Static),
                asked: Mutex::default(),
                done: Mutex::default(),
                stopped: Mutex::default(),
                panels: Mutex::default(),
                answer: Mutex::default(),
                dropped: Arc::default(),
                changes: Mutex::default(),
                seen: Mutex::default(),
            });
            let mut rounds = Rounds::new(host.clone());
            rounds.limit = Duration::from_secs(60);
            rounds.look_every = Duration::from_millis(20);
            rounds.nudge_every = Duration::from_secs(3600);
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
                    issue: 9.into(),
                    attempt: 1,
                    k,
                    base: "main".into(),
                    base_sha: OTHER.into(),
                    head: head.into(),
                    title: "a title".into(),
                    body: "a body".into(),
                    poster: "bot".into(),
                    token: TOKEN.into(),
                    settles: Vec::new(),
                    built_in: None,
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
            let log = self.log();
            let tree = log
                .first()
                .and_then(|first| first.split('|').next())
                .and_then(|args| args.rsplit(' ').next())
                .unwrap_or_default();
            assert!(
                Path::new(tree).starts_with(self.host.reviews.join(self.workspace.to_string())),
                "{tree}"
            );
            format!(
                "review-round {mode} .factory/review-request.json {tree}|{}|{token}",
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
            let fresh = path.with_extension("fresh");
            std::fs::write(&fresh, text).unwrap();
            std::fs::rename(fresh, path).unwrap();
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
        let (code, said) = run_program(&program, "post", dir.path(), None, &env).await;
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
        let judged = rig.host.judged.lock().unwrap().clone();
        assert_eq!(judged, [("rawphp/softfac".to_owned(), None)]);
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
    async fn a_state_as_read_the_session_writes_is_lost_with_no_post() {
        let rig = Rig::new(0);
        rig.begin(HEAD, 1);
        rig.until_reviewing().await;
        rig.write(REVIEW_STATE_READ, "{\"round\":1}");
        rig.release();
        rig.until(HEAD, ReviewState::Lost).await;
        assert_eq!(rig.log().len(), 2);
    }

    mod a_link_in_place_of_the_rounds_files {
        use super::*;

        fn link(rig: &Rig, path: &str) {
            let inside = rig.host.worktree.join(path);
            let outside = rig.dir.path().join("outside.json");
            std::fs::copy(&inside, &outside).unwrap();
            std::fs::remove_file(&inside).unwrap();
            std::os::unix::fs::symlink(&outside, &inside).unwrap();
        }

        fn files(rig: &Rig) {
            rig.write(REVIEW_REQUEST, "{\"head\":\"a\"}");
            rig.write(REVIEW_STATE, "{\"round\":1}");
            rig.write(REVIEW_STATE_READ, "{\"round\":1}");
        }

        #[tokio::test]
        async fn put_there_by_the_session_with_the_same_bytes_is_lost_with_no_post() {
            for path in [REVIEW_REQUEST, REVIEW_STATE, REVIEW_STATE_READ] {
                let rig = Rig::new(0);
                files(&rig);
                rig.begin(HEAD, 1);
                rig.until_reviewing().await;
                link(&rig, path);
                rig.release();
                rig.until(HEAD, ReviewState::Lost).await;
                assert_eq!(rig.log().len(), 2, "{path}");
            }
        }

        #[tokio::test]
        async fn there_before_the_session_starts_is_lost_with_no_session() {
            for path in [REVIEW_REQUEST, REVIEW_STATE, REVIEW_STATE_READ] {
                let rig = Rig::new(0);
                files(&rig);
                link(&rig, path);
                rig.begin(HEAD, 1);
                rig.until(HEAD, ReviewState::Lost).await;
                assert!(rig.host.started.lock().unwrap().is_empty(), "{path}");
                assert_eq!(rig.log(), [rig.line("prepare", TOKEN)], "{path}");
            }
        }

        #[tokio::test]
        async fn files_the_session_leaves_alone_are_posted() {
            let rig = Rig::new(0);
            files(&rig);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            rig.release();
            rig.until(HEAD, ReviewState::Done).await;
            assert_eq!(rig.log().len(), 3);
        }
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
    async fn a_workspace_is_at_work_while_its_review_runs_and_not_before_or_after() {
        let rig = Rig::new(0);
        assert!(!rig.rounds.at_work(rig.workspace));
        rig.begin(HEAD, 1);
        rig.until_reviewing().await;
        assert!(rig.rounds.at_work(rig.workspace));
        assert!(!rig.rounds.at_work(WorkspaceId::random()));
        rig.release();
        rig.until(HEAD, ReviewState::Done).await;
        assert!(!rig.rounds.at_work(rig.workspace));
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
        let command = program_command(
            Path::new("foundryd"),
            "review",
            Path::new("/"),
            None,
            &tokenless,
        );
        let envs: Vec<_> = command.as_std().get_envs().collect();
        for name in ["GITHUB_TOKEN", "GH_TOKEN", crate::git_auth::TOKEN_VAR] {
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

    mod report_nudges {
        use super::*;

        const REPORT: &str = ".factory/review-out/report.md";

        fn phase(rig: &Rig, phase: &str) {
            rig.write(
                &format!("{REVIEW_OUT}/status.json"),
                &format!("{{\"phase\": \"{phase}\", \"status\": \"running\"}}"),
            );
        }

        fn report(rig: &Rig, text: &str) {
            rig.write(REPORT, text);
        }

        fn sent(rig: &Rig) -> Vec<(SessionId, String)> {
            rig.host.sent.lock().unwrap().clone()
        }

        async fn until_sent(rig: &Rig, count: usize) {
            for _ in 0..1_000 {
                if sent(rig).len() >= count {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("never {count} sent, now {:?}", sent(rig));
        }

        async fn settle() {
            tokio::time::sleep(Duration::from_millis(300)).await;
        }

        #[test]
        fn the_constants_are_three_minutes_between_messages_and_ten_seconds_between_looks() {
            let rig = Rig::new(0);
            let rounds = Rounds::new(rig.host.clone());
            assert_eq!(rounds.nudge_every, NUDGE_EVERY);
            assert_eq!(NUDGE_EVERY, Duration::from_secs(3 * 60));
            assert_eq!(rounds.look_every, Duration::from_secs(10));
        }

        #[tokio::test]
        async fn a_phase_change_asks_the_session_to_read_the_report_again() {
            let rig = Rig::new(0);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            settle().await;
            assert!(sent(&rig).is_empty(), "{:?}", sent(&rig));
            phase(&rig, "gate");
            report(&rig, "gate running");
            until_sent(&rig, 1).await;
            let session = rig.host.session.lock().unwrap().unwrap();
            let (to, line) = sent(&rig)[0].clone();
            assert_eq!(to, session);
            assert_eq!(line, review_session_again(REPORT).line);
            assert!(!line.contains(TOKEN), "{line}");
            phase(&rig, "personas");
            report(&rig, "personas running");
            until_sent(&rig, 2).await;
            settle().await;
            assert_eq!(sent(&rig).len(), 2, "{:?}", sent(&rig));
            rig.release();
        }

        #[tokio::test]
        async fn a_changed_report_in_the_same_phase_waits_for_the_interval() {
            let rig = Rig::new(0);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            phase(&rig, "personas");
            report(&rig, "one persona done");
            until_sent(&rig, 1).await;
            report(&rig, "two personas done");
            settle().await;
            assert_eq!(sent(&rig).len(), 1, "{:?}", sent(&rig));
            rig.release();
        }

        #[tokio::test]
        async fn a_changed_report_past_the_interval_asks_again_and_an_unchanged_one_does_not() {
            let mut rig = Rig::new(0);
            rig.rounds.nudge_every = Duration::ZERO;
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            phase(&rig, "personas");
            until_sent(&rig, 1).await;
            settle().await;
            assert_eq!(sent(&rig).len(), 1, "{:?}", sent(&rig));
            report(&rig, "two personas done");
            until_sent(&rig, 2).await;
            settle().await;
            assert_eq!(sent(&rig).len(), 2, "{:?}", sent(&rig));
            rig.release();
        }

        #[tokio::test]
        async fn a_status_that_cannot_be_read_is_not_a_phase_change() {
            let rig = Rig::new(0);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            phase(&rig, "gate");
            until_sent(&rig, 1).await;
            rig.write(&format!("{REVIEW_OUT}/status.json"), "{\"pha");
            settle().await;
            phase(&rig, "gate");
            settle().await;
            assert_eq!(sent(&rig).len(), 1, "{:?}", sent(&rig));
            rig.release();
        }

        #[tokio::test]
        async fn a_message_sent_while_the_status_cannot_be_read_keeps_the_last_phase() {
            let mut rig = Rig::new(0);
            rig.rounds.nudge_every = Duration::ZERO;
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            phase(&rig, "gate");
            until_sent(&rig, 1).await;
            rig.write(&format!("{REVIEW_OUT}/status.json"), "{\"pha");
            report(&rig, "gate half written");
            until_sent(&rig, 2).await;
            phase(&rig, "gate");
            settle().await;
            assert_eq!(sent(&rig).len(), 2, "{:?}", sent(&rig));
            rig.release();
        }

        #[tokio::test]
        async fn a_busy_session_is_asked_again_at_the_next_look() {
            let rig = Rig::new(0);
            rig.host.refusals.store(2, Ordering::SeqCst);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            phase(&rig, "gate");
            until_sent(&rig, 1).await;
            settle().await;
            assert_eq!(rig.host.tries.load(Ordering::SeqCst), 3);
            assert_eq!(sent(&rig).len(), 1, "{:?}", sent(&rig));
            rig.release();
        }

        #[tokio::test]
        async fn nothing_is_sent_after_the_review_exits() {
            let mut rig = Rig::new(0);
            rig.rounds.nudge_every = Duration::ZERO;
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            rig.release();
            rig.until(HEAD, ReviewState::Done).await;
            phase(&rig, "personas");
            report(&rig, "two personas done");
            settle().await;
            assert_eq!(rig.host.tries.load(Ordering::SeqCst), 0);
        }

        #[tokio::test]
        async fn a_changed_report_waits_for_the_interval_since_the_last_message() {
            let mut rig = Rig::new(0);
            rig.rounds.nudge_every = Duration::from_millis(600);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            tokio::time::sleep(Duration::from_millis(700)).await;
            phase(&rig, "personas");
            until_sent(&rig, 1).await;
            for n in 0..15 {
                report(&rig, &format!("{n} lines of findings"));
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            until_sent(&rig, 2).await;
            tokio::time::sleep(Duration::from_millis(400)).await;
            let at = rig.host.sent_at.lock().unwrap().clone();
            assert!(at.len() >= 2, "{at:?}");
            for pair in at.windows(2) {
                assert!(pair[1] - pair[0] >= Duration::from_millis(600), "{at:?}");
            }
            rig.release();
        }

        async fn a_failed_send_is_not_tried_again_until_the_next_change(
            fails: &AtomicUsize,
            rig: &Rig,
        ) {
            fails.store(1, Ordering::SeqCst);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            phase(rig, "gate");
            until_sent(rig, 1).await;
            settle().await;
            assert_eq!(rig.host.tries.load(Ordering::SeqCst), 1);
            assert_eq!(sent(rig).len(), 1, "{:?}", sent(rig));
            phase(rig, "personas");
            until_sent(rig, 2).await;
            settle().await;
            assert_eq!(rig.host.tries.load(Ordering::SeqCst), 2);
            assert_eq!(sent(rig).len(), 2, "{:?}", sent(rig));
            rig.release();
        }

        #[tokio::test]
        async fn a_send_that_typed_its_line_then_failed_is_not_tried_again() {
            let rig = Rig::new(0);
            a_failed_send_is_not_tried_again_until_the_next_change(
                &rig.host.typed_then_fails,
                &rig,
            )
            .await;
        }

        #[tokio::test]
        async fn a_send_that_did_not_finish_is_not_tried_again() {
            let rig = Rig::new(0);
            a_failed_send_is_not_tried_again_until_the_next_change(&rig.host.unfinished, &rig)
                .await;
        }

        #[tokio::test]
        async fn a_session_that_is_gone_is_asked_once_and_never_again() {
            let rig = Rig::new(0);
            rig.host.gone.store(true, Ordering::SeqCst);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            phase(&rig, "gate");
            settle().await;
            phase(&rig, "personas");
            settle().await;
            assert_eq!(rig.host.tries.load(Ordering::SeqCst), 1);
            rig.release();
            rig.until(HEAD, ReviewState::Done).await;
        }

        #[tokio::test]
        async fn a_round_that_has_ended_in_its_status_sends_nothing() {
            let rig = Rig::new(0);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            phase(&rig, "personas");
            until_sent(&rig, 1).await;
            for end in ["done", "aborted", "incomplete"] {
                phase(&rig, end);
                report(&rig, end);
                settle().await;
            }
            assert_eq!(rig.host.tries.load(Ordering::SeqCst), 1);
            rig.release();
        }

        fn linked(rig: &Rig, path: &str, target: &std::path::Path) {
            let path = rig.host.worktree.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(target, path).unwrap();
        }

        #[tokio::test]
        async fn a_report_or_status_behind_a_symlink_is_never_read() {
            let rig = Rig::new(0);
            let outside = rig.dir.path().join("outside");
            std::fs::create_dir_all(&outside).unwrap();
            std::fs::write(outside.join("status.json"), "{\"phase\": \"gate\"}").unwrap();
            std::fs::write(outside.join("report.md"), "first").unwrap();
            linked(
                &rig,
                &format!("{REVIEW_OUT}/status.json"),
                &outside.join("status.json"),
            );
            linked(&rig, REPORT, &outside.join("report.md"));
            let mut rig = rig;
            rig.rounds.nudge_every = Duration::ZERO;
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            std::fs::write(outside.join("status.json"), "{\"phase\": \"personas\"}").unwrap();
            std::fs::write(outside.join("report.md"), "second").unwrap();
            settle().await;
            assert_eq!(rig.host.tries.load(Ordering::SeqCst), 0);
            rig.release();
        }

        #[tokio::test]
        async fn a_review_out_folder_behind_a_symlink_is_never_read() {
            let rig = Rig::new(0);
            let outside = rig.dir.path().join("outside");
            std::fs::create_dir_all(&outside).unwrap();
            std::fs::create_dir_all(rig.host.worktree.join(".factory")).unwrap();
            std::os::unix::fs::symlink(&outside, rig.host.worktree.join(REVIEW_OUT)).unwrap();
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            std::fs::write(outside.join("status.json"), "{\"phase\": \"personas\"}").unwrap();
            settle().await;
            assert_eq!(rig.host.tries.load(Ordering::SeqCst), 0);
            rig.release();
        }

        #[test]
        fn a_report_longer_than_the_cap_is_read_only_to_the_cap() {
            let dir = tempfile::tempdir().unwrap();
            let out = dir.path().join(REVIEW_OUT);
            std::fs::create_dir_all(&out).unwrap();
            let long = vec![b'x'; usize::try_from(SEEN_CAP).unwrap() + 10];
            std::fs::write(out.join("report.md"), &long).unwrap();
            let seen = plain_file(dir.path(), REPORT, SEEN_CAP).unwrap();
            assert_eq!(seen.len, SEEN_CAP + 10);
            assert_eq!(seen.head.len(), usize::try_from(SEEN_CAP).unwrap());
        }

        #[test]
        fn a_report_or_status_that_is_not_a_regular_file_is_never_read() {
            let dir = tempfile::tempdir().unwrap();
            let out = dir.path().join(REVIEW_OUT);
            std::fs::create_dir_all(&out).unwrap();
            for name in ["report.md", "status.json"] {
                nix::unistd::mkfifo(&out.join(name), nix::sys::stat::Mode::S_IRWXU).unwrap();
            }
            assert!(plain_file(dir.path(), REPORT, SEEN_CAP).is_err());
            assert!(
                plain_file(dir.path(), &format!("{REVIEW_OUT}/status.json"), SEEN_CAP).is_err()
            );
        }
    }

    mod review_session_reasons {
        use super::*;
        use crate::factory::worker::ReviewRead;

        fn read(state: ReviewState, why: Option<&str>) -> ReviewRead {
            ReviewRead {
                why: why.map(str::to_owned),
                ..ReviewRead::from(state)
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

    mod posted {
        use super::*;
        use crate::factory::worker::ReviewRead;

        fn git(dir: &Path, args: &[&str]) -> String {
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

        fn committed(rig: &Rig) -> (String, String) {
            let tree = &rig.host.worktree;
            git(tree, &["init", "-q", "-b", "main"]);
            std::fs::write(tree.join("a.rs"), "one\n").unwrap();
            git(tree, &["add", "a.rs"]);
            git(tree, &["commit", "-q", "-m", "base"]);
            let base = git(tree, &["rev-parse", "HEAD"]);
            std::fs::write(tree.join("b.rs"), "two\n").unwrap();
            git(tree, &["add", "b.rs"]);
            git(tree, &["commit", "-q", "-m", "head"]);
            (base, git(tree, &["rev-parse", "HEAD"]))
        }

        fn verdict(status: &str, head: &str) -> String {
            let (exit, score) = if status == "done" { (0, 5) } else { (10, 3) };
            format!(
                "commit: {head}\nexit: {exit}\nlast: review-gate: {status} round 1 score {score}/5 head {head} open 0/0 comment https://github.com/o/r/pull/12#issuecomment-77\n"
            )
        }

        fn begin(rig: &Rig, base: &str, head: &str) {
            let mut start = Rig::start_of(head, 1);
            start.review.base_sha = base.to_owned();
            rig.rounds.begin(rig.workspace, start);
        }

        async fn ended(rig: &Rig, head: &str) -> ReviewRead {
            rig.until(head, ReviewState::Done).await;
            rig.rounds.read(rig.workspace, head)
        }

        async fn reviewed(rig: &Rig, base: &str, head: &str, result: Option<&str>) -> ReviewRead {
            begin(rig, base, head);
            rig.until_reviewing().await;
            assert_eq!(
                rig.rounds.read(rig.workspace, head),
                ReviewRead::from(ReviewState::Running)
            );
            if let Some(result) = result {
                rig.write(REVIEW_RESULT, result);
            }
            rig.release();
            ended(rig, head).await
        }

        #[tokio::test]
        async fn a_round_that_ends_with_a_verdict_answers_that_it_is_done_and_no_more() {
            for status in ["done", "open"] {
                let rig = Rig::new(0);
                let (base, head) = committed(&rig);
                assert_eq!(
                    reviewed(&rig, &base, &head, Some(&verdict(status, &head))).await,
                    ReviewRead::from(ReviewState::Done),
                    "{status}"
                );
            }
        }

        #[tokio::test]
        async fn a_done_round_says_so_only_when_post_wrote_nothing() {
            for (code, posted) in [
                (0, None),
                (10, None),
                (15, None),
                (1, Some(false)),
                (2, Some(false)),
                (9, Some(false)),
            ] {
                let rig = Rig::new(0);
                post_exits(&rig, code);
                let (base, head) = committed(&rig);
                begin(&rig, &base, &head);
                rig.until_reviewing().await;
                rig.write(REVIEW_RESULT, &verdict("open", &head));
                rig.release();
                let read = ended(&rig, &head).await;
                assert_eq!(read.state, ReviewState::Done, "post exited {code}");
                assert_eq!(read.posted, posted, "post exited {code}");
            }
        }

        #[tokio::test]
        async fn a_done_round_whose_post_was_killed_says_post_wrote_nothing() {
            let rig = Rig::new(0);
            post_ends(&rig, "kill -9 $$");
            let (base, head) = committed(&rig);
            begin(&rig, &base, &head);
            rig.until_reviewing().await;
            rig.write(REVIEW_RESULT, &verdict("open", &head));
            rig.release();
            let read = ended(&rig, &head).await;
            assert_eq!(read.state, ReviewState::Done);
            assert_eq!(read.posted, Some(false));
        }

        #[tokio::test]
        async fn a_round_that_prepare_found_posted_says_nothing_once_done() {
            let rig = Rig::new(0);
            let (base, head) = committed(&rig);
            rig.write(REVIEW_RESULT, &verdict("done", &head));
            begin(&rig, &base, &head);
            assert_eq!(ended(&rig, &head).await.posted, None);
        }

        #[tokio::test]
        async fn a_round_that_never_reached_post_says_nothing_about_it() {
            let rig = Rig::new(3);
            let (base, head) = committed(&rig);
            begin(&rig, &base, &head);
            let read = ended(&rig, &head).await;
            assert_eq!(read.state, ReviewState::Done);
            assert_eq!(read.posted, None);
        }

        fn post_exits(rig: &Rig, code: i32) {
            post_ends(rig, &format!("exit {code}"));
        }

        fn post_ends(rig: &Rig, last: &str) {
            let script = std::fs::read_to_string(&rig.host.program).unwrap();
            let steps = script.strip_suffix("exit 0\n").unwrap();
            std::fs::write(&rig.host.program, format!("{steps}{last}\n")).unwrap();
        }

        #[tokio::test]
        async fn a_verdict_the_session_writes_while_review_runs_leaves_the_round_running() {
            let rig = Rig::new(0);
            let (base, head) = committed(&rig);
            begin(&rig, &base, &head);
            rig.until_reviewing().await;
            rig.write(REVIEW_RESULT, &verdict("done", &head));
            assert_eq!(
                rig.rounds.read(rig.workspace, &head),
                ReviewRead::from(ReviewState::Running)
            );
            rig.release();
            ended(&rig, &head).await;
        }

        fn prepare_ends(rig: &Rig, last: &str) {
            let script = std::fs::read_to_string(&rig.host.program).unwrap();
            let prepare = "[ \"$2\" = prepare ] && exit 0\n";
            assert!(script.contains(prepare));
            let ends = format!("[ \"$2\" = prepare ] && {last}\n");
            std::fs::write(&rig.host.program, script.replace(prepare, &ends)).unwrap();
        }

        #[tokio::test]
        async fn a_result_left_from_before_a_prepare_that_wrote_none_is_not_read_as_posted() {
            for (last, why) in [
                ("exit 1", "review-round prepare exited 1"),
                ("exit 2", "review-round prepare exited 2"),
                ("exit 9", "review-round prepare exited 9"),
                ("kill -9 $$", &exited("prepare", None)),
            ] {
                let rig = Rig::new(0);
                prepare_ends(&rig, last);
                let (base, head) = committed(&rig);
                rig.write(REVIEW_RESULT, &verdict("open", &head));
                begin(&rig, &base, &head);
                let read = ended(&rig, &head).await;
                assert_eq!(
                    read,
                    ReviewRead {
                        why: Some(why.to_owned()),
                        posted: Some(false),
                        ..ReviewRead::from(ReviewState::Done)
                    },
                    "prepare ended with {last}"
                );
                assert!(rig.host.started.lock().unwrap().is_empty());
            }
        }

        #[tokio::test]
        async fn a_result_left_from_before_a_prepare_that_could_not_be_spawned_is_not_read_as_posted()
         {
            let rig = Rig::new(0);
            let (base, head) = committed(&rig);
            rig.write(REVIEW_RESULT, &verdict("open", &head));
            std::fs::remove_file(&rig.host.program).unwrap();
            begin(&rig, &base, &head);
            let read = ended(&rig, &head).await;
            assert_eq!(read.state, ReviewState::Done);
            assert_eq!(read.why, Some(exited("prepare", None)));
            assert_eq!(read.posted, Some(false));
        }

        #[tokio::test]
        async fn a_prepare_that_failed_and_wrote_its_own_result_says_nothing_about_posting() {
            let rig = Rig::new(0);
            prepare_ends(&rig, "exit 4");
            let (base, head) = committed(&rig);
            rig.write(REVIEW_RESULT, &format!("commit: {head}\nexit: 4\n"));
            begin(&rig, &base, &head);
            let read = ended(&rig, &head).await;
            assert_eq!(read.why, Some(exited("prepare", Some(4))));
            assert_eq!(read.posted, None);
        }

        #[tokio::test]
        async fn a_failing_round_that_prepare_replayed_says_nothing_about_posting() {
            let rig = Rig::new(0);
            prepare_ends(&rig, "exit 14");
            let (base, head) = committed(&rig);
            rig.write(REVIEW_RESULT, &verdict("open", &head));
            begin(&rig, &base, &head);
            let read = ended(&rig, &head).await;
            assert_eq!((read.why, read.posted), (None, None));
        }

        #[tokio::test]
        async fn a_round_with_no_verdict_answers_that_it_is_done_and_no_more() {
            for result in [None, Some(format!("commit: {HEAD}\nexit: 9\n"))] {
                let rig = Rig::new(0);
                let (base, head) = committed(&rig);
                assert_eq!(
                    reviewed(&rig, &base, &head, result.as_deref()).await,
                    ReviewRead::from(ReviewState::Done)
                );
            }
        }
    }

    mod clean_folder {
        use super::*;

        fn begin(rig: &Rig) {
            rig.rounds.begin(rig.workspace, Rig::start_of(HEAD, 1));
        }

        fn mine(rig: &Rig) -> PathBuf {
            rig.host.reviews.join(rig.workspace.to_string())
        }

        fn folders(rig: &Rig) -> Vec<PathBuf> {
            let mut found: Vec<PathBuf> = std::fs::read_dir(mine(rig))
                .map(|entries| entries.map(|entry| entry.unwrap().path()).collect())
                .unwrap_or_default();
            found.sort();
            found
        }

        fn line(rig: &Rig, mode: &str, tree: &Path, token: &str) -> String {
            format!(
                "review-round {mode} .factory/review-request.json {}|{}|{token}",
                tree.display(),
                rig.host.worktree.display()
            )
        }

        async fn until_gone(path: &Path) {
            for _ in 0..1_000 {
                if !path.exists() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("{} was never removed", path.display());
        }

        async fn until_prepared(rig: &Rig) -> PathBuf {
            for _ in 0..1_000 {
                if let Some(first) = rig.log().first() {
                    let args = first.split('|').next().unwrap();
                    let tree = Path::new(args.rsplit(' ').next().unwrap());
                    let folder = tree.parent().unwrap().to_path_buf();
                    assert_eq!(folder.parent(), Some(mine(rig).as_path()), "{first}");
                    return folder;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("prepare never ran");
        }

        #[tokio::test]
        async fn a_round_with_a_base_sha_gives_each_step_one_fresh_worktree_path_and_removes_its_folder_when_done()
         {
            let rig = Rig::new(0);
            begin(&rig);
            rig.until_reviewing().await;
            let found = folders(&rig);
            assert_eq!(found.len(), 1, "{found:?}");
            let folder = found[0].clone();
            let tree = folder.join("tree");
            assert!(tree.is_dir());
            assert_eq!(rig.log()[0], line(&rig, "prepare", &tree, TOKEN));
            assert_eq!(rig.log()[1], line(&rig, "review", &tree, "unset"));
            rig.release();
            rig.until(HEAD, ReviewState::Done).await;
            assert_eq!(rig.log()[2], line(&rig, "post", &tree, TOKEN));
            until_gone(&folder).await;
        }

        #[tokio::test]
        async fn a_second_round_gets_a_new_folder_and_never_the_first_one() {
            let rig = Rig::new(0);
            begin(&rig);
            rig.until_reviewing().await;
            let first = folders(&rig);
            rig.release();
            rig.until(HEAD, ReviewState::Done).await;
            std::fs::remove_file(rig.dir.path().join("release")).unwrap();
            rig.rounds.begin(rig.workspace, Rig::start_of(HEAD, 2));
            for _ in 0..1_000 {
                if rig.log().len() >= 5 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let second = folders(&rig);
            assert_eq!(second.len(), 1, "{second:?}");
            assert_ne!(first, second);
            rig.release();
        }

        fn stale_in_another_workspace(rig: &Rig) -> PathBuf {
            let stale = rig
                .host
                .reviews
                .join(WorkspaceId::random().to_string())
                .join("round");
            std::fs::create_dir_all(stale.join("tree")).unwrap();
            std::fs::write(stale.join("tree").join("kept"), "x").unwrap();
            stale
        }

        #[tokio::test]
        async fn the_first_round_after_a_start_sweeps_every_folder_a_crash_left_in_reviews() {
            let rig = Rig::new(0);
            let stale = stale_in_another_workspace(&rig);
            let rounds = Rounds::new(rig.host.clone());
            assert!(stale.exists());
            rounds.begin(rig.workspace, Rig::start_of(HEAD, 1));
            until_prepared(&rig).await;
            assert!(!stale.exists());
            rig.release();
        }

        #[tokio::test]
        async fn a_later_round_leaves_the_folders_of_other_rounds_in_place() {
            let rig = Rig::new(0);
            begin(&rig);
            rig.until_reviewing().await;
            let running = folders(&rig)[0].clone();
            let other = WorkspaceId::random();
            rig.rounds.begin(other, Rig::start_of(HEAD, 1));
            let other = other.to_string();
            for _ in 0..1_000 {
                if rig.log().iter().any(|line| line.contains(&other)) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(rig.log().iter().any(|line| line.contains(&other)));
            assert!(running.join("tree").is_dir());
            rig.release();
        }

        fn live_host_over(data: &Path, scratch: &Path) -> LiveHost {
            let me = foundry_proto::ids::MachineId::random();
            let store = Arc::new(Mutex::new(
                crate::store::Store::open(scratch.join("foundry.db")).unwrap(),
            ));
            let terminals = Arc::new(crate::terminals::Terminals::new(
                me,
                store.clone(),
                scratch,
                scratch.join("no-holder"),
            ));
            let workspaces = Arc::new(crate::workspaces::Workspaces::new(
                me,
                store.clone(),
                data,
                terminals.clone(),
            ));
            let sessions = Arc::new(crate::sessions::Sessions::new(
                me,
                store,
                terminals,
                scratch,
                crate::sessions::Config {
                    codex: vec!["codex".into()],
                    agy: vec!["agy".into()],
                    grok: vec!["grok".into()],
                    foundryd: "foundryd".into(),
                    claude: vec!["claude".into()],
                    claude_json: scratch.join(".claude.json"),
                    hook_port: 9,
                    gateway_url: None,
                    sandbox: None,
                },
            ));
            LiveHost::new(workspaces, sessions)
        }

        #[test]
        fn the_live_host_keeps_round_folders_in_reviews_under_the_data_folder() {
            let dir = tempfile::tempdir().unwrap();
            let data = std::fs::canonicalize(dir.path()).unwrap();
            std::fs::write(data.join("foundry.db-sibling"), "kept").unwrap();
            let host = Arc::new(live_host_over(&data, &data));
            assert_eq!(host.reviews(), data.join("reviews"));
            let _rounds = Rounds::new(host);
            assert!(data.join("foundry.db-sibling").exists());
        }

        #[test]
        fn a_relative_data_folder_still_gives_an_absolute_reviews_path() {
            let dir = tempfile::tempdir().unwrap();
            let relative = Path::new("a-relative-foundry-home-that-is-never-made");
            let host = live_host_over(relative, dir.path());
            let reviews = host.reviews();
            assert!(reviews.is_absolute(), "{}", reviews.display());
            assert_eq!(
                reviews,
                std::env::current_dir()
                    .unwrap()
                    .join(relative)
                    .join("reviews")
            );
            assert!(!relative.exists());
        }

        #[tokio::test]
        async fn a_leftover_folder_is_swept_before_the_round_starts() {
            let rig = Rig::new(0);
            rig.rounds.swept.get_or_init(|| async {}).await;
            let stale = mine(&rig).join("stale");
            std::fs::create_dir_all(stale.join("tree")).unwrap();
            std::fs::write(stale.join("tree").join("kept"), "x").unwrap();
            begin(&rig);
            let folder = until_prepared(&rig).await;
            assert_ne!(folder, stale);
            assert!(!stale.exists());
            rig.release();
        }

        #[tokio::test]
        async fn the_folder_is_removed_when_prepare_fails() {
            let rig = Rig::new(3);
            begin(&rig);
            let folder = until_prepared(&rig).await;
            rig.until(HEAD, ReviewState::Done).await;
            until_gone(&folder).await;
        }

        #[tokio::test]
        async fn the_folder_is_removed_when_the_review_is_lost() {
            let rig = Rig::new(0);
            begin(&rig);
            rig.until_reviewing().await;
            let folder = folders(&rig)[0].clone();
            rig.kill_review();
            rig.release();
            rig.until(HEAD, ReviewState::Lost).await;
            until_gone(&folder).await;
        }

        #[tokio::test]
        async fn the_folder_is_removed_when_the_session_does_not_start() {
            let rig = Rig::new(0);
            rig.host.start_fails.store(true, Ordering::SeqCst);
            begin(&rig);
            let folder = until_prepared(&rig).await;
            rig.until(HEAD, ReviewState::Lost).await;
            until_gone(&folder).await;
        }

        #[tokio::test]
        async fn the_folder_is_removed_when_the_round_times_out() {
            let mut rig = Rig::new(0);
            rig.rounds.limit = Duration::from_millis(300);
            begin(&rig);
            let folder = until_prepared(&rig).await;
            rig.until(HEAD, ReviewState::TimedOut).await;
            until_gone(&folder).await;
            rig.release();
        }

        #[tokio::test]
        async fn the_folder_is_removed_when_the_round_is_stopped() {
            let rig = Rig::new(0);
            begin(&rig);
            rig.until_reviewing().await;
            let folder = folders(&rig)[0].clone();
            assert!(rig.rounds.stop(rig.workspace));
            until_gone(&folder).await;
            rig.release();
        }

        #[tokio::test]
        async fn a_folder_that_cannot_be_made_is_lost_and_runs_nothing() {
            let rig = Rig::new(0);
            std::fs::write(&rig.host.reviews, "a file").unwrap();
            begin(&rig);
            rig.until(HEAD, ReviewState::Lost).await;
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert!(rig.log().is_empty());
            assert!(rig.host.started.lock().unwrap().is_empty());
        }

        #[tokio::test]
        async fn a_round_with_no_base_sha_still_gets_a_clean_worktree_path_for_review_round_to_refuse()
         {
            let rig = Rig::new(1);
            let mut start = Rig::start_of(HEAD, 1);
            start.review.base_sha = String::new();
            rig.rounds.begin(rig.workspace, start);
            let folder = until_prepared(&rig).await;
            rig.until(HEAD, ReviewState::Done).await;
            assert_eq!(
                rig.log(),
                [line(&rig, "prepare", &folder.join("tree"), TOKEN)]
            );
        }
    }

    mod issued_keys {
        use super::*;
        use crate::session_keys::Refusal;
        use crate::sessions::refused_choice;

        pub(super) const ISSUED: &str = "fsk_roundKeyIssuedForThisRoundOnly0123";
        pub(super) const GATEWAY_SECRET: &str = "gateway-secret-for-the-opt-in-4411";
        const SENTENCE: &str = "sessions cannot start: the gateway has revoked this machine";

        pub(in super::super) enum Keying {
            Static,
            Issued,
            StaticAllowed,
            Refused(String),
            Live(super::issued_keys_with_a_stub_issuer::Live),
        }

        fn keyed(keying: Keying) -> Rig {
            let rig = Rig::new(0);
            *rig.host.keying.lock().unwrap() = keying;
            rig
        }

        fn keys(rig: &Rig) -> Vec<String> {
            std::fs::read_to_string(rig.dir.path().join("keys.txt"))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }

        fn done(rig: &Rig) -> Vec<(bool, String, String)> {
            rig.host.done.lock().unwrap().clone()
        }

        fn asked(rig: &Rig) -> Vec<String> {
            rig.host.asked.lock().unwrap().clone()
        }

        async fn until_done(rig: &Rig, count: usize) {
            for _ in 0..1_000 {
                if done(rig).len() >= count {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("the round's key was never let go: {:?}", done(rig).len());
        }

        #[tokio::test]
        async fn an_issued_key_reaches_the_review_child_alone_and_is_revoked_once_when_it_exits() {
            let rig = keyed(Keying::Issued);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            assert!(done(&rig).is_empty());
            rig.release();
            rig.until(HEAD, ReviewState::Done).await;

            assert_eq!(
                keys(&rig),
                [
                    "prepare=unset".to_owned(),
                    format!("review={ISSUED}"),
                    "post=unset".to_owned(),
                ]
            );
            let asked = asked(&rig);
            assert_eq!(asked.len(), 1);
            assert!(uuid::Uuid::parse_str(&asked[0]).is_ok(), "{}", asked[0]);
            assert_ne!(
                Some(asked[0].clone()),
                rig.host.session.lock().unwrap().map(|id| id.to_string())
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert_eq!(done(&rig), [(true, asked[0].clone(), ISSUED.to_owned())]);
        }

        #[tokio::test]
        async fn each_round_asks_for_its_key_under_a_fresh_id() {
            let rig = keyed(Keying::Issued);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            rig.release();
            rig.until(HEAD, ReviewState::Done).await;
            rig.begin(HEAD, 2);
            for _ in 0..1_000 {
                if asked(&rig).len() >= 2 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            let asked = asked(&rig);
            assert_eq!(asked.len(), 2);
            assert_ne!(asked[0], asked[1]);
        }

        #[tokio::test]
        async fn a_refused_issue_starts_no_review_ends_the_session_and_cannot_run_with_its_sentence()
         {
            let rig = keyed(Keying::Refused(SENTENCE.to_owned()));
            rig.begin(HEAD, 1);
            rig.until(HEAD, ReviewState::Lost).await;
            tokio::time::sleep(Duration::from_millis(200)).await;

            assert_eq!(keys(&rig), ["prepare=unset".to_owned()]);
            assert_eq!(rig.host.started.lock().unwrap().len(), 1);
            assert_eq!(rig.host.ended.load(Ordering::SeqCst), 1);
            assert_eq!(
                rig.rounds.read(rig.workspace, HEAD).why.as_deref(),
                Some(SENTENCE)
            );
            assert!(done(&rig).is_empty());
        }

        #[tokio::test]
        async fn a_stopped_round_revokes_its_key_once() {
            let rig = keyed(Keying::Issued);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            assert!(rig.rounds.stop(rig.workspace));
            until_done(&rig, 1).await;
            rig.release();
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(done(&rig).len(), 1);
            assert!(done(&rig)[0].0);
        }

        #[tokio::test]
        async fn a_round_past_the_limit_revokes_its_key_once() {
            let mut rig = keyed(Keying::Issued);
            rig.rounds.limit = Duration::from_millis(300);
            rig.begin(HEAD, 1);
            rig.until(HEAD, ReviewState::TimedOut).await;
            until_done(&rig, 1).await;
            rig.release();
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert_eq!(done(&rig).len(), 1);
        }

        #[tokio::test]
        async fn a_round_on_the_static_key_under_the_opt_in_gives_it_to_the_review_child_and_lets_it_go()
         {
            let rig = keyed(Keying::StaticAllowed);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            rig.release();
            rig.until(HEAD, ReviewState::Done).await;

            assert_eq!(keys(&rig)[1], format!("review={GATEWAY_SECRET}"));
            assert_eq!(keys(&rig)[2], "post=unset");
            tokio::time::sleep(Duration::from_millis(100)).await;
            let done = done(&rig);
            assert_eq!(done.len(), 1);
            assert!(!done[0].0);
            assert_eq!(done[0].1, asked(&rig)[0]);
        }

        #[tokio::test]
        async fn a_round_in_static_mode_runs_as_before_with_no_key_to_let_go() {
            let rig = keyed(Keying::Static);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            rig.release();
            rig.until(HEAD, ReviewState::Done).await;

            assert_eq!(keys(&rig)[1], "review=unset");
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert!(done(&rig).is_empty());
        }

        #[test]
        fn a_rounds_choice_with_the_static_key_allowed_takes_the_gateway_secret() {
            let chosen =
                refused_choice(
                    &Refusal::NotEnrolled,
                    true,
                    || Ok(GATEWAY_SECRET.to_owned()),
                );
            assert_eq!(chosen.unwrap(), GATEWAY_SECRET);
        }

        #[test]
        fn a_rounds_choice_with_the_static_key_not_allowed_refuses_with_the_sentence() {
            let chosen = refused_choice::<String>(&Refusal::Revoked, false, || {
                panic!("the gateway secret was read for a refused round")
            });
            assert_eq!(chosen.unwrap_err(), SENTENCE);
        }

        #[test]
        fn a_review_childs_stderr_hides_its_model_key() {
            let env = vec![("ANTHROPIC_AUTH_TOKEN".to_owned(), GATEWAY_SECRET.to_owned())];
            let said = hidden_tail(format!("said {GATEWAY_SECRET}").as_bytes(), &env);
            assert!(!said.contains(GATEWAY_SECRET), "{said}");
        }
    }

    mod issued_keys_with_a_stub_issuer {
        use std::collections::VecDeque;

        use super::issued_keys::{GATEWAY_SECRET, Keying};
        use super::*;
        use crate::secrets::{GATEWAY, MemorySecrets, Secrets};
        use crate::session_keys::{Answer, SessionKeys, Transport, Unreached};

        const URL: &str = "http://127.0.0.1:9/gateway";
        const REVOKED_SENTENCE: &str =
            "sessions cannot start: the gateway has revoked this machine";
        const REVOKED: &str = r#"{"error":"revoked","message":"this machine is revoked"}"#;
        const UNAVAILABLE: &str = r#"{"error":"unavailable","message":"try again later"}"#;

        #[derive(Default)]
        struct Issuer {
            calls: Mutex<Vec<(String, serde_json::Value)>>,
            minted: Mutex<Vec<String>>,
            queued: Mutex<VecDeque<(u16, String)>>,
            hold: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
        }

        impl Issuer {
            fn queue(&self, status: u16, body: &str) {
                self.queued
                    .lock()
                    .unwrap()
                    .push_back((status, body.to_owned()));
            }

            fn calls(&self) -> Vec<(String, serde_json::Value)> {
                self.calls.lock().unwrap().clone()
            }

            fn issues(&self) -> Vec<serde_json::Value> {
                self.calls()
                    .into_iter()
                    .filter(|(url, _)| url.ends_with("/v0/foundry/session-keys"))
                    .map(|(_, body)| body)
                    .collect()
            }

            fn revokes(&self) -> Vec<serde_json::Value> {
                self.calls()
                    .into_iter()
                    .filter(|(url, _)| url.ends_with("/v0/foundry/session-keys/revoke"))
                    .map(|(_, body)| body)
                    .collect()
            }

            fn minted(&self) -> Vec<String> {
                self.minted.lock().unwrap().clone()
            }
        }

        impl Transport for Issuer {
            fn post(
                &self,
                url: &str,
                _: &[(&'static str, String)],
                body: &[u8],
            ) -> Result<Answer, Unreached> {
                let body = serde_json::from_slice(body).unwrap_or(serde_json::Value::Null);
                self.calls.lock().unwrap().push((url.to_owned(), body));
                let answer = |status: u16, body: String| {
                    Ok(Answer {
                        status,
                        retry_after: None,
                        body: body.into_bytes(),
                    })
                };
                if url.ends_with("/revoke") {
                    return answer(204, String::new());
                }
                let held = self.hold.lock().unwrap().take();
                if let Some(held) = held {
                    let _ = held.recv();
                }
                if let Some((status, body)) = self.queued.lock().unwrap().pop_front() {
                    return answer(status, body);
                }
                let key = format!(
                    "fsk_{}{}",
                    uuid::Uuid::new_v4().simple(),
                    uuid::Uuid::new_v4().simple()
                );
                self.minted.lock().unwrap().push(key.clone());
                answer(
                    200,
                    format!(
                        r#"{{"key":"{key}","expires_at":"2026-12-20T12:00:00Z","ttl_seconds":3600,"epoch":1}}"#
                    ),
                )
            }
        }

        pub(in super::super) struct Live {
            mode: KeysMode,
            url: Option<String>,
            env_url: Option<String>,
            env_without_url: bool,
            keys: Arc<SessionKeys>,
            secrets: Arc<MemorySecrets>,
            _data: tempfile::TempDir,
        }

        impl Live {
            pub(in super::super) fn found(&self) -> Option<RoundKeys> {
                (self.mode != KeysMode::Static).then(|| RoundKeys {
                    keys: self.keys.clone(),
                    install: self.url.clone(),
                    secrets: Some(self.secrets.clone() as Arc<dyn Secrets>),
                })
            }

            pub(in super::super) fn review_env(&self) -> Vec<(String, String)> {
                if self.mode == KeysMode::Static || self.url.is_none() || self.env_without_url {
                    return Vec::new();
                }
                let base_url = self.env_url.clone().or_else(|| self.url.clone());
                vec![
                    (
                        "ANTHROPIC_BASE_URL".to_owned(),
                        base_url.unwrap_or_default(),
                    ),
                    (MODEL_KEY_VAR.to_owned(), String::new()),
                    ("ANTHROPIC_API_KEY".to_owned(), String::new()),
                ]
            }
        }

        fn live(mode: KeysMode, url: Option<&str>) -> (Live, Arc<Issuer>) {
            let issuer = Arc::new(Issuer::default());
            let data = tempfile::tempdir().unwrap();
            let keys = Arc::new(
                SessionKeys::new(
                    Arc::new(crate::clock::FakeClock::new()),
                    issuer.clone(),
                    crate::join::Keys::open(Arc::new(MemorySecrets::default())).unwrap(),
                )
                .with_mode(mode, data.path()),
            );
            let secrets = Arc::new(MemorySecrets::default());
            secrets.set(GATEWAY, GATEWAY_SECRET).unwrap();
            let live = Live {
                mode,
                url: url.map(str::to_owned),
                env_url: None,
                env_without_url: false,
                keys,
                secrets,
                _data: data,
            };
            (live, issuer)
        }

        fn rigged(mode: KeysMode) -> (Rig, Arc<Issuer>, Arc<SessionKeys>) {
            let rig = Rig::new(0);
            let (live, issuer) = live(mode, Some(URL));
            let keys = live.keys.clone();
            *rig.host.keying.lock().unwrap() = Keying::Live(live);
            (rig, issuer, keys)
        }

        fn urls_seen(rig: &Rig) -> Vec<String> {
            std::fs::read_to_string(rig.dir.path().join("urls.txt"))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }

        fn keys_seen(rig: &Rig) -> Vec<String> {
            std::fs::read_to_string(rig.dir.path().join("keys.txt"))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }

        fn api_keys_seen(rig: &Rig) -> Vec<String> {
            std::fs::read_to_string(rig.dir.path().join("api_keys.txt"))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }

        fn round_of(rig: &Rig) -> String {
            let asked = rig.host.asked.lock().unwrap().clone();
            assert_eq!(asked.len(), 1, "{asked:?}");
            asked[0].clone()
        }

        async fn until_revoked(issuer: &Issuer, count: usize) {
            for _ in 0..1_000 {
                if issuer.revokes().len() >= count {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("the round's key was never revoked: {:?}", issuer.calls());
        }

        struct NoUrlReads(MemorySecrets);

        impl Secrets for NoUrlReads {
            fn get(&self, name: &str) -> Result<Option<String>, crate::secrets::SecretsError> {
                if name == crate::secrets::GATEWAY_URL {
                    return Err(crate::secrets::SecretsError::Unreadable {
                        path: std::path::PathBuf::from("/data/secrets.json"),
                    });
                }
                self.0.get(name)
            }
            fn set(&self, name: &str, value: &str) -> Result<(), crate::secrets::SecretsError> {
                self.0.set(name, value)
            }
            fn update(
                &self,
                name: &str,
                edit: crate::secrets::Edit<'_>,
            ) -> Result<(), crate::secrets::SecretsError> {
                self.0.update(name, edit)
            }
        }

        #[test]
        fn a_round_whose_gateway_url_cannot_be_read_gets_no_key_and_asks_no_issuer() {
            for mode in [KeysMode::Issued, KeysMode::IssuedOrStatic] {
                let (live, issuer) = live(mode, None);
                let secrets = NoUrlReads(MemorySecrets::default());
                secrets.set(GATEWAY, GATEWAY_SECRET).unwrap();
                let found = RoundKeys {
                    keys: live.keys.clone(),
                    install: None,
                    secrets: Some(Arc::new(secrets) as Arc<dyn Secrets>),
                };

                let Err(said) = issue_round(found, uuid::Uuid::new_v4().to_string()) else {
                    panic!("a round was given a key with no gateway URL in {mode:?}");
                };

                assert_eq!(
                    said,
                    refusal_sentence(&Refusal::Failed { status: None }),
                    "{mode:?}"
                );
                assert!(!said.contains(GATEWAY_SECRET), "{said}");
                assert!(issuer.calls().is_empty(), "{:?}", issuer.calls());
                assert!(!live.keys.static_key_in_use());
            }
        }

        #[tokio::test]
        async fn a_round_asks_the_issuer_for_a_key_with_min_ttl_3600_under_no_sessions_id_for_the_review_child_alone()
         {
            let (rig, issuer, _) = rigged(KeysMode::Issued);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;

            let round = round_of(&rig);
            assert!(uuid::Uuid::parse_str(&round).is_ok(), "{round}");
            assert_ne!(
                Some(round.clone()),
                rig.host.session.lock().unwrap().map(|id| id.to_string())
            );
            let issues = issuer.issues();
            assert_eq!(issues.len(), 1, "{:?}", issuer.calls());
            assert_eq!(issues[0]["session"], round.as_str());
            assert_eq!(issues[0]["min_ttl_seconds"], 3600);
            assert!(
                issuer.calls().iter().all(|(url, _)| url.starts_with(URL)),
                "{:?}",
                issuer.calls()
            );
            assert!(issuer.revokes().is_empty());

            rig.release();
            rig.until(HEAD, ReviewState::Done).await;
            let minted = issuer.minted();
            assert_eq!(minted.len(), 1);
            assert_eq!(
                keys_seen(&rig),
                [
                    "prepare=".to_owned(),
                    format!("review={}", minted[0]),
                    "post=".to_owned(),
                ]
            );
        }

        #[tokio::test]
        async fn a_rounds_review_child_is_sent_to_the_gateway_that_issued_its_key() {
            const EARLIER: &str = "http://127.0.0.1:9/earlier-gateway";
            let rig = Rig::new(0);
            let (mut live, issuer) = live(KeysMode::Issued, Some(URL));
            live.env_url = Some(EARLIER.to_owned());
            *rig.host.keying.lock().unwrap() = Keying::Live(live);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            rig.release();
            rig.until(HEAD, ReviewState::Done).await;

            assert!(
                issuer.calls().iter().all(|(url, _)| url.starts_with(URL)),
                "{:?}",
                issuer.calls()
            );
            assert_eq!(issuer.minted().len(), 1);
            assert_eq!(
                urls_seen(&rig),
                [
                    format!("prepare={EARLIER}"),
                    format!("review={URL}"),
                    format!("post={EARLIER}"),
                ]
            );
        }

        #[tokio::test]
        async fn a_rounds_review_child_gets_an_empty_api_key_when_its_env_was_built_with_no_gateway_url()
         {
            let rig = Rig::new(0);
            let (mut live, issuer) = live(KeysMode::Issued, Some(URL));
            live.env_without_url = true;
            *rig.host.keying.lock().unwrap() = Keying::Live(live);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            rig.release();
            rig.until(HEAD, ReviewState::Done).await;

            let minted = issuer.minted();
            assert_eq!(minted.len(), 1);
            assert!(keys_seen(&rig).contains(&format!("review={}", minted[0])));
            assert!(urls_seen(&rig).contains(&format!("review={URL}")));
            assert!(
                api_keys_seen(&rig).contains(&"review=".to_owned()),
                "{:?}",
                api_keys_seen(&rig)
            );
        }

        #[tokio::test]
        async fn a_rounds_issued_key_is_revoked_at_the_issuer_once_when_the_review_child_exits() {
            let (rig, issuer, _) = rigged(KeysMode::Issued);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            rig.release();
            rig.until(HEAD, ReviewState::Done).await;
            until_revoked(&issuer, 1).await;
            tokio::time::sleep(Duration::from_millis(200)).await;

            let revokes = issuer.revokes();
            assert_eq!(revokes.len(), 1, "{:?}", issuer.calls());
            assert_eq!(revokes[0]["session"], round_of(&rig).as_str());
            assert_eq!(issuer.issues().len(), 1);
        }

        #[tokio::test]
        async fn a_stopped_rounds_issued_key_is_revoked_at_the_issuer_once() {
            let (rig, issuer, _) = rigged(KeysMode::Issued);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            assert!(rig.rounds.stop(rig.workspace));
            until_revoked(&issuer, 1).await;
            rig.release();
            tokio::time::sleep(Duration::from_millis(300)).await;

            let revokes = issuer.revokes();
            assert_eq!(revokes.len(), 1, "{:?}", issuer.calls());
            assert_eq!(revokes[0]["session"], round_of(&rig).as_str());
        }

        mod a_key_the_issuer_may_hold {
            use super::*;

            async fn until_asked(issuer: &Issuer) {
                for _ in 0..1_000 {
                    if !issuer.issues().is_empty() {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                panic!("the issuer was never asked for a key");
            }

            #[tokio::test]
            async fn a_round_stopped_while_its_key_is_being_issued_revokes_that_key_once() {
                let (rig, issuer, keys) = rigged(KeysMode::Issued);
                let (release, held) = std::sync::mpsc::channel();
                *issuer.hold.lock().unwrap() = Some(held);
                rig.begin(HEAD, 1);
                until_asked(&issuer).await;
                assert!(rig.rounds.stop(rig.workspace));
                tokio::time::sleep(Duration::from_millis(100)).await;
                release.send(()).unwrap();
                until_revoked(&issuer, 1).await;
                rig.release();
                tokio::time::sleep(Duration::from_millis(300)).await;

                let revokes = issuer.revokes();
                assert_eq!(revokes.len(), 1, "{:?}", issuer.calls());
                assert_eq!(revokes[0]["session"], round_of(&rig).as_str());
                assert_eq!(issuer.minted().len(), 1);
                assert!(!keys.static_key_in_use());
                assert_eq!(*rig.host.stopped.lock().unwrap(), [round_of(&rig)]);
                assert!(rig.host.done.lock().unwrap().is_empty());
            }

            #[tokio::test]
            async fn a_round_whose_issue_got_no_usable_answer_revokes_the_key_the_gateway_may_have_made()
             {
                let (rig, issuer, _) = rigged(KeysMode::Issued);
                issuer.queue(500, "<html>");
                rig.begin(HEAD, 1);
                rig.until(HEAD, ReviewState::Lost).await;
                until_revoked(&issuer, 1).await;
                tokio::time::sleep(Duration::from_millis(200)).await;

                assert_eq!(keys_seen(&rig), ["prepare=".to_owned()]);
                let revokes = issuer.revokes();
                assert_eq!(revokes.len(), 1, "{:?}", issuer.calls());
                assert_eq!(revokes[0]["session"], round_of(&rig).as_str());
            }

            #[tokio::test]
            async fn a_round_that_takes_its_key_and_lets_it_go_revokes_it_once_with_no_stop() {
                let (rig, issuer, _) = rigged(KeysMode::Issued);
                rig.begin(HEAD, 1);
                rig.until_reviewing().await;
                rig.release();
                rig.until(HEAD, ReviewState::Done).await;
                until_revoked(&issuer, 1).await;
                tokio::time::sleep(Duration::from_millis(200)).await;

                assert_eq!(issuer.revokes().len(), 1, "{:?}", issuer.calls());
                assert!(rig.host.stopped.lock().unwrap().is_empty());
                assert_eq!(rig.host.done.lock().unwrap().len(), 1);
            }
        }

        #[tokio::test]
        async fn a_timed_out_rounds_issued_key_is_revoked_at_the_issuer_once() {
            let (mut rig, issuer, _) = rigged(KeysMode::Issued);
            rig.rounds.limit = Duration::from_millis(300);
            rig.begin(HEAD, 1);
            rig.until(HEAD, ReviewState::TimedOut).await;
            until_revoked(&issuer, 1).await;
            rig.release();
            tokio::time::sleep(Duration::from_millis(200)).await;

            let revokes = issuer.revokes();
            assert_eq!(revokes.len(), 1, "{:?}", issuer.calls());
            assert_eq!(revokes[0]["session"], round_of(&rig).as_str());
        }

        #[tokio::test]
        async fn a_refused_issue_ends_the_review_session_and_the_round_cannot_run_with_no_review_child()
         {
            let (rig, issuer, _) = rigged(KeysMode::Issued);
            issuer.queue(403, REVOKED);
            rig.begin(HEAD, 1);
            rig.until(HEAD, ReviewState::Lost).await;
            tokio::time::sleep(Duration::from_millis(200)).await;

            assert_eq!(keys_seen(&rig), ["prepare=".to_owned()]);
            assert_eq!(rig.host.started.lock().unwrap().len(), 1);
            assert_eq!(rig.host.ended.load(Ordering::SeqCst), 1);
            assert_eq!(
                rig.rounds.read(rig.workspace, HEAD).why.as_deref(),
                Some(REVOKED_SENTENCE)
            );
            assert_eq!(issuer.issues().len(), 1);
            assert!(issuer.revokes().is_empty());
            assert!(issuer.minted().is_empty());
        }

        #[tokio::test]
        async fn under_the_opt_in_a_503_runs_the_round_on_the_static_key_in_use_until_it_ends() {
            let (rig, issuer, keys) = rigged(KeysMode::IssuedOrStatic);
            issuer.queue(503, UNAVAILABLE);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            assert!(keys.static_key_in_use());
            rig.release();
            rig.until(HEAD, ReviewState::Done).await;
            for _ in 0..1_000 {
                if !keys.static_key_in_use() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }

            assert!(!keys.static_key_in_use());
            assert_eq!(
                keys_seen(&rig),
                [
                    "prepare=".to_owned(),
                    format!("review={GATEWAY_SECRET}"),
                    "post=".to_owned(),
                ]
            );
            assert!(issuer.minted().is_empty());
            assert!(issuer.revokes().is_empty());
        }

        #[tokio::test]
        async fn under_the_opt_in_a_revoked_machine_runs_no_round_and_uses_no_static_key() {
            let (rig, issuer, keys) = rigged(KeysMode::IssuedOrStatic);
            issuer.queue(403, REVOKED);
            rig.begin(HEAD, 1);
            rig.until(HEAD, ReviewState::Lost).await;
            tokio::time::sleep(Duration::from_millis(200)).await;

            assert_eq!(keys_seen(&rig), ["prepare=".to_owned()]);
            assert_eq!(
                rig.rounds.read(rig.workspace, HEAD).why.as_deref(),
                Some(REVOKED_SENTENCE)
            );
            assert!(!keys.static_key_in_use());
            assert!(issuer.revokes().is_empty());
        }

        #[tokio::test]
        async fn under_the_opt_in_a_refused_round_with_no_static_key_stored_does_not_run() {
            let rig = Rig::new(0);
            let (live, issuer) = live(KeysMode::IssuedOrStatic, Some(URL));
            live.secrets.set(GATEWAY, "").unwrap();
            let keys = live.keys.clone();
            *rig.host.keying.lock().unwrap() = Keying::Live(live);
            issuer.queue(503, UNAVAILABLE);
            rig.begin(HEAD, 1);
            rig.until(HEAD, ReviewState::Lost).await;

            assert_eq!(keys_seen(&rig), ["prepare=".to_owned()]);
            let why = rig.rounds.read(rig.workspace, HEAD).why.unwrap();
            assert!(why.contains("the secret gateway is not set"), "{why}");
            assert!(!keys.static_key_in_use());
        }

        #[test]
        fn a_round_let_go_or_stopped_ends_its_own_static_key_use_alone() {
            let (live, issuer) = live(KeysMode::IssuedOrStatic, Some(URL));
            for round in ["let-go", "stopped"] {
                live.keys.static_key_began(round);
            }

            let_go(
                live.found(),
                RoundKey::Static {
                    round: "let-go".to_owned(),
                    base_url: URL.to_owned(),
                    key: GATEWAY_SECRET.to_owned(),
                },
            );
            assert!(live.keys.static_key_in_use());

            stop_round(live.found(), "stopped".to_owned());
            assert!(!live.keys.static_key_in_use());
            assert!(issuer.calls().is_empty(), "{:?}", issuer.calls());
        }

        #[tokio::test]
        async fn in_static_key_mode_a_round_asks_the_issuer_nothing_and_runs_as_today() {
            let (rig, issuer, _) = rigged(KeysMode::Static);
            rig.begin(HEAD, 1);
            rig.until_reviewing().await;
            rig.release();
            rig.until(HEAD, ReviewState::Done).await;
            tokio::time::sleep(Duration::from_millis(200)).await;

            assert_eq!(
                keys_seen(&rig),
                [
                    "prepare=unset".to_owned(),
                    "review=unset".to_owned(),
                    "post=unset".to_owned(),
                ]
            );
            assert!(issuer.calls().is_empty(), "{:?}", issuer.calls());
        }

        #[tokio::test]
        async fn with_no_gateway_url_a_round_asks_the_issuer_nothing() {
            let (live, issuer) = live(KeysMode::Issued, None);
            let key = issue_from(live.found(), SessionId::random().to_string()).await;
            assert!(matches!(key, Ok(None)));
            assert!(issuer.calls().is_empty(), "{:?}", issuer.calls());
        }

        #[tokio::test]
        async fn an_issued_rounds_key_let_go_twice_is_revoked_at_the_issuer_once() {
            let (live, issuer) = live(KeysMode::Issued, Some(URL));
            let round = SessionId::random().to_string();
            let key = issue_from(live.found(), round.clone())
                .await
                .unwrap()
                .unwrap();
            assert!(matches!(key, RoundKey::Issued { .. }));
            assert_eq!(key.value(), issuer.minted()[0]);
            let again = RoundKey::Issued {
                round: round.clone(),
                base_url: key.base_url().to_owned(),
                key: key.value().to_owned(),
            };
            let_go(live.found(), key);
            until_revoked(&issuer, 1).await;
            let_go(live.found(), again);
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert_eq!(issuer.revokes().len(), 1, "{:?}", issuer.calls());
            assert_eq!(issuer.revokes()[0]["session"], round.as_str());
        }

        #[tokio::test]
        async fn a_review_childs_stderr_holding_its_issued_key_is_hidden_in_the_logged_tail() {
            let (live, issuer) = live(KeysMode::Issued, Some(URL));
            let key = issue_from(live.found(), SessionId::random().to_string())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(issuer.minted(), [key.value().to_owned()]);
            let dir = tempfile::tempdir().unwrap();
            let program = dir.path().join("foundryd.sh");
            std::fs::write(
                &program,
                "#!/bin/sh\necho \"review said $ANTHROPIC_AUTH_TOKEN\" >&2\nexit 3\n",
            )
            .unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            let env = vec![(MODEL_KEY_VAR.to_owned(), key.value().to_owned())];
            let (code, said) = run_program(&program, "review", dir.path(), None, &env).await;
            assert_eq!(code, Some(3));
            assert_eq!(said, "review said ***");
            assert!(!said.contains(key.value()), "{said}");
        }

        #[test]
        fn prepare_and_post_set_both_credentials_empty_over_the_daemons_own() {
            let (live, _) = live(KeysMode::Issued, Some(URL));
            let mut env = vec![("GITHUB_TOKEN".to_owned(), TOKEN.to_owned())];
            env.extend(live.review_env());
            for mode in ["prepare", "post"] {
                let command =
                    program_command(Path::new("foundryd"), mode, Path::new("/"), None, &env);
                let envs: Vec<_> = command.as_std().get_envs().collect();
                for name in [MODEL_KEY_VAR, "ANTHROPIC_API_KEY"] {
                    assert!(
                        envs.contains(&(
                            std::ffi::OsStr::new(name),
                            Some(std::ffi::OsStr::new(""))
                        )),
                        "{mode} {name}: {envs:?}"
                    );
                }
            }
        }

        mod the_live_host_with_a_stub_issuer {
            use super::*;

            fn issued_live_host(scratch: &Path, keys: Arc<SessionKeys>) -> LiveHost {
                let me = foundry_proto::ids::MachineId::random();
                let store = Arc::new(Mutex::new(
                    crate::store::Store::open(scratch.join("foundry.db")).unwrap(),
                ));
                let terminals = Arc::new(crate::terminals::Terminals::new(
                    me,
                    store.clone(),
                    scratch,
                    scratch.join("no-holder"),
                ));
                let workspaces = Arc::new(crate::workspaces::Workspaces::new(
                    me,
                    store.clone(),
                    scratch,
                    terminals.clone(),
                ));
                let sessions = Arc::new(
                    crate::sessions::Sessions::new(
                        me,
                        store,
                        terminals,
                        scratch,
                        crate::sessions::Config {
                            codex: vec!["codex".into()],
                            agy: vec!["agy".into()],
                            grok: vec!["grok".into()],
                            foundryd: "foundryd".into(),
                            claude: vec!["claude".into()],
                            claude_json: scratch.join(".claude.json"),
                            hook_port: 9,
                            gateway_url: Some(URL.to_owned()),
                            sandbox: None,
                        },
                    )
                    .with_session_keys(KeysMode::Issued, keys),
                );
                LiveHost::new(workspaces, sessions)
            }

            #[tokio::test]
            async fn the_live_host_issues_a_rounds_key_from_the_issuer_and_revokes_it_when_done() {
                let dir = tempfile::tempdir().unwrap();
                let (live, issuer) = live(KeysMode::Issued, Some(URL));
                let host = issued_live_host(dir.path(), live.keys.clone());
                let round = uuid::Uuid::new_v4().to_string();

                let key = host.issue(round.clone()).await.unwrap().unwrap();
                assert!(matches!(&key, RoundKey::Issued { .. }), "{:?}", key.round());
                assert_eq!(key.round(), round);
                assert_eq!(issuer.issues().len(), 1, "{:?}", issuer.calls());
                assert!(issuer.revokes().is_empty(), "{:?}", issuer.calls());

                host.key_done(key);
                until_revoked(&issuer, 1).await;
                assert_eq!(issuer.issues().len(), 1, "{:?}", issuer.calls());
                assert_eq!(issuer.revokes().len(), 1, "{:?}", issuer.calls());
            }
        }
    }

    mod how_a_built_in_review_ended {
        use foundry_proto::record::{AnyRecord, Record, ReviewOutcome, Session};
        use foundry_proto::state::SessionState;

        use super::*;
        use crate::api::council_review::review_base_fetch::{Gate, MISSING};

        #[tokio::test]
        async fn one_that_broke_off_takes_its_round_and_marks_its_sessions_incomplete() {
            let gate = Gate::new().await;
            let session = Session {
                workspace: gate.workspace,
                state: SessionState::Finished,
                review: Some(ReviewSession {
                    pull_request: Some(12),
                    round: 1,
                    persona: "security".into(),
                    head: HEAD.into(),
                    outcome: None,
                }),
                ..Session::fixture()
            };
            let id = session.id;
            gate.store
                .lock()
                .unwrap()
                .write_own(|version| {
                    AnyRecord::Session(Record {
                        owner: gate.me,
                        version,
                        deleted: false,
                        body: session,
                    })
                })
                .unwrap();
            let host = LiveHost::new(gate.workspaces.clone(), gate.sessions.clone());
            let panel = Panel {
                workspace: gate.workspace,
                project: gate.project,
                pr: 12,
                round: 1,
                worktree: gate.worktree.clone(),
                copies: gate.worktree.join("copies"),
                base: MISSING.into(),
                head: MISSING.into(),
                since: None,
                last_ran: None,
                words: Words::default(),
                earlier: Vec::new(),
                prompts: Prompts::built_in(),
            };

            assert!(host.personas(panel, Arc::default()).await.is_err());

            let held = gate.store.lock().unwrap().session(id).unwrap().unwrap();
            assert_eq!(
                held.body.review.and_then(|review| review.outcome),
                Some(ReviewOutcome::Incomplete)
            );
            assert_eq!(gate.sessions.next_round(gate.project, 12).await.unwrap(), 3);
        }
    }

    mod review_base_fetch {
        use super::*;
        use crate::api::council_review::review_base_fetch::{Gate, MISSING};

        fn review(base_sha: &str) -> ReviewSetup {
            ReviewSetup {
                repo: "acme/repo".into(),
                pr: 12,
                issue: 9.into(),
                attempt: 1,
                k: 1,
                base: "main".into(),
                base_sha: base_sha.into(),
                head: HEAD.into(),
                title: "a title".into(),
                body: "a body".into(),
                poster: "bot".into(),
                token: TOKEN.into(),
                settles: Vec::new(),
                built_in: None,
            }
        }

        #[tokio::test]
        async fn a_base_that_landed_after_the_workspace_was_made_is_fetched_before_prepare() {
            let gate = Gate::new().await;
            let base = gate.moved_main();
            assert!(!gate.holds(&base));
            let host = LiveHost::new(gate.workspaces.clone(), gate.sessions.clone());

            let prepared = host.prepare(gate.workspace, review(&base)).await;

            assert_eq!(prepared.unwrap(), gate.worktree);
            assert!(gate.holds(&base));
        }

        #[tokio::test]
        async fn an_empty_base_sha_fetches_nothing() {
            let gate = Gate::new().await;
            let base = gate.moved_main();
            let fetched = gate.workspaces.fetches_of(gate.project);
            let host = LiveHost::new(gate.workspaces.clone(), gate.sessions.clone());

            let prepared = host.prepare(gate.workspace, review("")).await;

            assert_eq!(prepared.unwrap(), gate.worktree);
            assert_eq!(gate.workspaces.fetches_of(gate.project), fetched);
            assert!(!gate.holds(&base));
        }

        #[tokio::test]
        async fn a_base_the_remote_does_not_hold_warns_without_the_token_and_prepare_carries_on() {
            let gate = Gate::new().await;
            let host = LiveHost::new(gate.workspaces.clone(), gate.sessions.clone());
            let logged = crate::test_log::Logged::default();
            let _capture = logged.capture();

            let prepared = host.prepare(gate.workspace, review(MISSING)).await;

            assert_eq!(prepared.unwrap(), gate.worktree);
            let warnings = logged.warnings();
            assert!(
                warnings
                    .iter()
                    .any(|w| w.contains("base") && w.contains(MISSING)),
                "{warnings:?}"
            );
            assert!(!logged.text().contains(TOKEN));
        }

        #[tokio::test]
        async fn a_base_fetch_git_refuses_warns_with_its_stderr_redacted_and_prepare_carries_on() {
            let gate = Gate::refusing_fetches().await;
            let base = gate.moved_main();
            let host = LiveHost::new(gate.workspaces.clone(), gate.sessions.clone());
            let logged = crate::test_log::Logged::default();
            let _capture = logged.capture();

            let prepared = host.prepare(gate.workspace, review(&base)).await;

            assert_eq!(prepared.unwrap(), gate.worktree);
            let warnings = logged.warnings();
            assert!(
                warnings.iter().any(|w| w
                    .contains("the review's base commit could not be fetched")
                    && w.contains("https://***@example.com")),
                "{warnings:?}"
            );
            assert!(!logged.text().contains("hunter2"), "{}", logged.text());
            assert!(!logged.text().contains(TOKEN));
            assert!(!gate.holds(&base));
        }
    }

    mod built_in_review {
        use super::*;
        use crate::review_gate::finding::{Finding, Severity, Site, State};
        use crate::review_gate::state::Kept;
        use crate::workspaces::{BuiltInReview, REVIEW_FOUND, REVIEW_PAST};

        pub(super) struct Dropped(pub(super) Arc<AtomicBool>);

        impl Drop for Dropped {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }

        pub(super) fn own_files(worktree: &Path) -> Vec<(&'static str, String)> {
            [
                REVIEW_REQUEST,
                REVIEW_STATE,
                REVIEW_STATE_READ,
                REVIEW_PAST,
                REVIEW_FOUND,
                REVIEW_REVIEWED,
                RECEIPT,
            ]
            .into_iter()
            .filter_map(|path| Some((path, std::fs::read_to_string(worktree.join(path)).ok()?)))
            .collect()
        }

        const SECRET: &str = "a-password-in-a-url";

        fn start() -> ReviewStart {
            let mut start = Rig::start_of(HEAD, 1);
            start.review.built_in = Some(BuiltInReview {
                prompts: Prompts::built_in(),
                pull_request: format!("the change, with https://bot:{SECRET}@git.test/x"),
                issue: format!("the issue, with https://bot:{SECRET}@git.test/x"),
                comments: vec![format!(
                    "an instruction, with https://bot:{SECRET}@git.test/x"
                )],
            });
            start
        }

        fn reviewed(score: u8) -> Reviewed {
            Reviewed {
                personas: Vec::new(),
                checked: true,
                did: Vec::new(),
                open: Vec::new(),
                fixed: Vec::new(),
                binary: Vec::new(),
                earlier: Vec::new(),
                whole: None,
                ran: String::new(),
                score,
            }
        }

        fn rig(past: &Past, answer: Option<Result<Reviewed, String>>) -> Rig {
            let rig = Rig::new(0);
            rig.write(REVIEW_PAST, &serde_json::to_string(past).unwrap());
            *rig.host.answer.lock().unwrap() = answer;
            rig
        }

        fn begin(rig: &Rig) {
            rig.rounds.begin(rig.workspace, start());
        }

        fn read(rig: &Rig, path: &str) -> Option<String> {
            std::fs::read_to_string(rig.host.worktree.join(path)).ok()
        }

        fn modes(rig: &Rig) -> Vec<(String, String)> {
            rig.log()
                .iter()
                .map(|line| {
                    (
                        line.split(' ').nth(1).unwrap().to_owned(),
                        line.rsplit('|').next().unwrap().to_owned(),
                    )
                })
                .collect()
        }

        fn around_the_sessions() -> Vec<(String, String)> {
            [("prepare", TOKEN), ("post", TOKEN)]
                .map(|(mode, token)| (mode.to_owned(), token.to_owned()))
                .to_vec()
        }

        #[tokio::test]
        async fn a_review_at_five_is_written_down_and_posted_with_no_program_session_or_key() {
            let rig = rig(&Past::default(), Some(Ok(reviewed(5))));
            begin(&rig);
            rig.until(HEAD, ReviewState::Done).await;
            assert_eq!(modes(&rig), around_the_sessions());
            assert_eq!(
                read(&rig, REVIEW_REVIEWED).unwrap(),
                format!("commit: {HEAD}\nexit: 0\n")
            );
            let found: Reviewed = serde_json::from_str(&read(&rig, REVIEW_FOUND).unwrap()).unwrap();
            assert_eq!(found, reviewed(5));
            assert!(rig.host.started.lock().unwrap().is_empty());
            assert!(rig.host.asked.lock().unwrap().is_empty());
            let done = rig.rounds.read(rig.workspace, HEAD);
            assert_eq!((done.why, done.posted), (None, None));
        }

        #[tokio::test]
        async fn a_review_below_five_is_written_down_as_open() {
            let rig = rig(&Past::default(), Some(Ok(reviewed(4))));
            begin(&rig);
            rig.until(HEAD, ReviewState::Done).await;
            assert_eq!(
                read(&rig, REVIEW_REVIEWED).unwrap(),
                format!("commit: {HEAD}\nexit: 10\n")
            );
        }

        #[tokio::test]
        async fn a_review_that_did_not_finish_is_incomplete_says_why_and_finds_nothing() {
            let why =
                format!("the Security persona gave no answer https://bot:{SECRET}@git.test/x");
            let rig = rig(&Past::default(), Some(Err(why)));
            begin(&rig);
            rig.until(HEAD, ReviewState::Done).await;
            assert_eq!(
                read(&rig, REVIEW_REVIEWED).unwrap(),
                format!("commit: {HEAD}\nexit: 11\n")
            );
            assert_eq!(read(&rig, REVIEW_FOUND), None);
            let why = rig.rounds.read(rig.workspace, HEAD).why.unwrap();
            assert!(
                why.starts_with("the Security persona gave no answer"),
                "{why}"
            );
            assert!(!why.contains(SECRET), "{why}");
        }

        #[tokio::test]
        async fn the_personas_get_the_texts_the_prompts_and_nothing_from_before_on_a_first_round() {
            let rig = rig(&Past::default(), Some(Ok(reviewed(5))));
            begin(&rig);
            rig.until(HEAD, ReviewState::Done).await;
            let panels = rig.host.panels.lock().unwrap();
            let [panel] = panels.as_slice() else {
                panic!("one panel")
            };
            assert_eq!((panel.pr, panel.round), (12, 1));
            assert_eq!((panel.base.as_str(), panel.head.as_str()), (OTHER, HEAD));
            assert_eq!(panel.since, None);
            assert_eq!(panel.last_ran, None);
            assert!(panel.earlier.is_empty());
            assert_eq!(panel.prompts, Prompts::built_in());
            assert_eq!(panel.worktree, rig.host.worktree);
            assert!(!panel.copies.starts_with(&rig.host.worktree));
            assert!(panel.copies.starts_with(&rig.host.reviews));
            let words = [
                &panel.words.pull_request,
                &panel.words.issue,
                &panel.words.comments[0],
            ];
            for (text, starts) in words
                .iter()
                .zip(["the change", "the issue", "an instruction"])
            {
                assert!(text.starts_with(starts), "{text}");
                assert!(!text.contains(SECRET), "{text}");
            }
        }

        #[tokio::test]
        async fn a_later_round_gets_the_earlier_findings_and_the_last_reviewed_head() {
            let earlier = Earlier {
                id: "B1".into(),
                state: State::Open,
                finding: Finding {
                    severity: Severity::Action,
                    title: "A lost write".into(),
                    scenario: "Two writers.".into(),
                    fix: String::new(),
                    sites: vec![Site {
                        path: "src/a.rs".into(),
                        first: 3,
                        last: 3,
                    }],
                    evidence: String::new(),
                    ruled_out: String::new(),
                    personas: Vec::new(),
                    joined: Vec::new(),
                },
                changed: Vec::new(),
            };
            let past = Past {
                round: 2,
                head: OTHER.into(),
                ran: "what ran".into(),
                findings: vec![Kept {
                    earlier: earlier.clone(),
                    class: "bug".into(),
                    domain: "api".into(),
                    others: Vec::new(),
                    reason: String::new(),
                }],
                ..Default::default()
            };
            let rig = rig(&past, Some(Ok(reviewed(5))));
            begin(&rig);
            rig.until(HEAD, ReviewState::Done).await;
            let panels = rig.host.panels.lock().unwrap();
            assert_eq!(panels[0].round, 3);
            assert_eq!(panels[0].since.as_deref(), Some(OTHER));
            assert_eq!(panels[0].last_ran.as_deref(), Some("what ran"));
            assert_eq!(panels[0].earlier, [earlier]);
        }

        #[tokio::test]
        async fn a_review_over_the_limit_is_timed_out_posts_nothing_and_drops_its_sessions() {
            let mut rig = rig(&Past::default(), None);
            rig.rounds.limit = Duration::from_millis(200);
            begin(&rig);
            rig.until(HEAD, ReviewState::TimedOut).await;
            assert!(rig.host.dropped.load(Ordering::SeqCst));
            assert_eq!(modes(&rig).len(), 1);
        }

        #[tokio::test]
        async fn a_stopped_review_drops_its_sessions_and_posts_nothing() {
            let rig = rig(&Past::default(), None);
            begin(&rig);
            for _ in 0..1_000 {
                if !rig.host.panels.lock().unwrap().is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(!rig.host.dropped.load(Ordering::SeqCst));
            rig.rounds.stop(rig.workspace);
            for _ in 0..1_000 {
                if rig.host.dropped.load(Ordering::SeqCst) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(rig.host.dropped.load(Ordering::SeqCst));
            assert_eq!(modes(&rig).len(), 1);
        }

        #[tokio::test]
        async fn a_review_with_no_readable_past_is_lost_before_a_persona_starts() {
            let rig = Rig::new(0);
            rig.write(REVIEW_PAST, "not json");
            begin(&rig);
            rig.until(HEAD, ReviewState::Lost).await;
            assert!(rig.host.panels.lock().unwrap().is_empty());
            assert_eq!(modes(&rig).len(), 1);
        }

        #[tokio::test]
        async fn the_token_is_in_no_file_of_the_worktree() {
            let rig = rig(&Past::default(), Some(Ok(reviewed(4))));
            begin(&rig);
            rig.until(HEAD, ReviewState::Done).await;
            let folder = rig.host.worktree.join(".factory");
            for file in std::fs::read_dir(folder).unwrap() {
                let text = std::fs::read_to_string(file.unwrap().path()).unwrap();
                assert!(!text.contains(TOKEN), "{text}");
            }
        }

        #[tokio::test]
        async fn the_reviews_own_files_are_out_of_the_worktree_while_the_personas_read_it() {
            let rig = rig(&Past::default(), Some(Ok(reviewed(5))));
            rig.write(REVIEW_STATE, "the state");
            rig.write(REVIEW_STATE_READ, "the state read");
            rig.write(REVIEW_FOUND, "what an earlier round found");
            rig.write(RECEIPT, "the issue's criteria");
            let before = own_files(&rig.host.worktree);
            begin(&rig);
            rig.until(HEAD, ReviewState::Done).await;
            assert_eq!(rig.host.seen.lock().unwrap()[..], []);
            let after = own_files(&rig.host.worktree);
            for (path, text) in before {
                if path != REVIEW_FOUND {
                    assert!(after.contains(&(path, text)), "{path} in {after:?}");
                }
            }
        }

        #[tokio::test]
        async fn a_past_changed_during_the_review_is_lost_and_nothing_is_posted() {
            let rig = rig(&Past::default(), None);
            let changes = rig.host.worktree.join(REVIEW_PAST);
            *rig.host.changes.lock().unwrap() = Some(changes);
            *rig.host.answer.lock().unwrap() = Some(Ok(reviewed(5)));
            begin(&rig);
            rig.until(HEAD, ReviewState::Lost).await;
            assert_eq!(modes(&rig).len(), 1);
        }
    }
}
