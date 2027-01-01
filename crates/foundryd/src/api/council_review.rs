use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::factory::{IdentityKey, Provider, RunId};
use foundry_proto::ids::{SessionId, WorkspaceId};
use futures::future::BoxFuture;
use tokio::time::Instant;

use super::diff_facts::{FACTS_LIMIT, facts, fill, git, run};
use super::session_job::{
    self, Failed, Look, Running, Unprepared, first_lines, holds_result, look_at, plain_factory,
    put_result, remove_stale, write_new,
};
use crate::factory::council::{
    self, BodyParts, COUNCIL_BODY_PATH, COUNCIL_PATCH_PATH, Ids, Next, NoVerdict, Site, Verdict,
};
use crate::factory::ledger::steps::CouncilSite;
use crate::factory::messages::{BODY_LIMIT, Message};
use crate::factory::worker::{
    CouncilDone, CouncilFindingGiven, CouncilFindingHeld, CouncilFindingState, CouncilNoRun,
    CouncilReviewRead, CouncilReviewStart, CouncilSeatDone, CouncilSeatStart, CouncilVerdict,
    FactoryFile,
};
use crate::link_walk::{MOST_LINKS, Walked, walk};
use crate::lock::lock;
use crate::secrets::redact;
use crate::sessions::factory::{CouncilStart, SendRefused};
use crate::sessions::{SessionError, Sessions};
use crate::workspaces::{REVIEW_LIMIT, Workspaces};

pub(crate) fn run_name(repo: &str, run: &str) -> Option<(RunId, u32)> {
    match run.rsplit_once("-s") {
        Some((stem, k)) => super::arbiter::run_name(repo, &format!("{stem}-a{k}"))
            .filter(|(_, number)| number.to_string() == k),
        None => super::arbiter::run_name(repo, run),
    }
}

pub(super) const RESULT_PATH: &str = FactoryFile::CouncilResult.path();
const RESULT_WRITING: &str = ".factory/council-result.json.part";
const COUNCILS: &str = "councils";
const LOOK_EVERY: Duration = Duration::from_secs(10);
const TURN_LIMIT: Duration = Duration::from_secs(20 * 60);
const NOTES: &str = ".dw/council.md";
const STOPPED: &str = "the council review was stopped";
const CAP: &str = "the council review ran past its 50-minute cap";
const SERVER_ERROR: &str = "server_error";
const SERVER_ERROR_RETRY: &str = "The last turn was cut off by an API error, so its response may be incomplete. Carry on from where it stopped, and end your answer with the verdict block.";
const RETRY_WAITS: [Duration; 3] = [
    Duration::ZERO,
    Duration::from_secs(60),
    Duration::from_secs(120),
];

#[derive(Clone, Debug)]
pub(crate) struct Files {
    pub(crate) run: String,
    pub(crate) base: String,
    pub(crate) head: String,
    pub(crate) issue_body: String,
    pub(crate) title: String,
    pub(crate) pull_request_body: String,
    pub(crate) findings: Vec<CouncilFindingHeld>,
}

impl Files {
    pub(crate) fn of(start: &CouncilReviewStart) -> Files {
        Files {
            run: start.run.clone(),
            base: start.base.clone(),
            head: start.head.clone(),
            issue_body: redact(&start.issue_body),
            title: redact(&start.title),
            pull_request_body: redact(&start.pull_request_body),
            findings: start
                .findings
                .iter()
                .map(|finding| CouncilFindingHeld {
                    id: finding.id.clone(),
                    site: finding.site.clone(),
                    text: redact(&finding.text),
                    state: finding.state,
                })
                .collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Prepared {
    Held,
    Ready {
        facts: Result<String, String>,
        instructs: Result<Option<String>, String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    Account(String),
    Other(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Unsent {
    Busy,
    Gone,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FailedTurn(pub(crate) String);

pub(crate) trait CouncilHost: Send + Sync + 'static {
    fn prepare(
        &self,
        workspace: WorkspaceId,
        files: Files,
    ) -> BoxFuture<'static, Result<(PathBuf, Prepared), Unprepared>>;

    fn start(
        &self,
        workspace: WorkspaceId,
        start: CouncilStart,
        first: Message,
    ) -> BoxFuture<'static, Result<SessionId, Refused>>;

    fn provider_ready(
        &self,
        provider: Provider,
        account: Option<IdentityKey>,
    ) -> BoxFuture<'static, Result<(), Refused>>;

    fn look(&self, session: SessionId, turn: u64) -> BoxFuture<'static, Result<Look, FailedTurn>>;

    fn send(&self, session: SessionId, message: Message) -> BoxFuture<'static, Result<(), Unsent>>;

    fn reads_refused(&self, session: SessionId) -> u32;

    fn end(&self, session: SessionId) -> BoxFuture<'static, ()>;
}

fn refused(failed: Failed, provider: Provider) -> Refused {
    match failed {
        Failed::Session(SessionError::Account { said, .. })
            if matches!(provider, Provider::Codex | Provider::Grok) =>
        {
            Refused::Account(redact(&said))
        }
        Failed::Session(SessionError::Account { reason, .. }) => {
            Refused::Account(reason.to_owned())
        }
        failed => Refused::Other(failed.said(STOPPED)),
    }
}

pub(crate) struct LiveCouncil {
    workspaces: Arc<Workspaces>,
    sessions: Arc<Sessions>,
    copies: PathBuf,
}

impl LiveCouncil {
    pub(crate) fn new(workspaces: Arc<Workspaces>, sessions: Arc<Sessions>) -> Self {
        let copies = workspaces.data_dir().join(COUNCILS);
        sweep(&copies);
        Self {
            workspaces,
            sessions,
            copies,
        }
    }
}

pub(crate) fn sweep(copies: &Path) {
    if let Err(error) = crate::removal::gone(std::fs::remove_dir_all(copies)) {
        tracing::warn!(error = %redact(&error.to_string()), "the council's leftover copies were not removed");
    }
}

impl CouncilHost for LiveCouncil {
    fn prepare(
        &self,
        workspace: WorkspaceId,
        files: Files,
    ) -> BoxFuture<'static, Result<(PathBuf, Prepared), Unprepared>> {
        let workspaces = self.workspaces.clone();
        let copies = self.copies.join(workspace.to_string());
        Box::pin(async move {
            if !files.base.is_empty()
                && let Err(why) = workspaces.fetch_base(workspace, &files.base).await
            {
                tracing::warn!(%workspace, base = %redact(&files.base), why = %why, "the council's base commit could not be fetched");
            }
            workspaces
                .start_in(workspace, move |worktree| async move {
                    match prepare_in(&copies, &worktree, &files, FACTS_LIMIT).await {
                        Ok(prepared) => Ok((worktree, prepared)),
                        Err(why) => Err(Failed::Unwritten(worktree, why)),
                    }
                })
                .await
                .map_err(|failed: Failed| failed.unprepared(STOPPED))
        })
    }

    fn start(
        &self,
        workspace: WorkspaceId,
        start: CouncilStart,
        first: Message,
    ) -> BoxFuture<'static, Result<SessionId, Refused>> {
        let workspaces = self.workspaces.clone();
        let sessions = self.sessions.clone();
        let provider = start.provider;
        Box::pin(async move {
            workspaces
                .start_in(workspace, move |worktree| async move {
                    sessions
                        .start_council_session(workspace, &worktree, start, first)
                        .await
                        .map_err(Failed::Session)
                })
                .await
                .map_err(|failed| refused(failed, provider))
        })
    }

    fn provider_ready(
        &self,
        provider: Provider,
        account: Option<IdentityKey>,
    ) -> BoxFuture<'static, Result<(), Refused>> {
        let sessions = self.sessions.clone();
        Box::pin(async move {
            match provider {
                Provider::Codex => sessions.codex_factory_ready(account.as_ref()).await,
                Provider::Grok => sessions.grok_seat_ready(account.as_ref()).await,
                Provider::Antigravity => sessions.antigravity_factory_ready().await,
                Provider::Claude | Provider::Unknown => Ok(()),
            }
            .map_err(|error| refused(Failed::Session(error), provider))
        })
    }

    fn look(&self, session: SessionId, turn: u64) -> BoxFuture<'static, Result<Look, FailedTurn>> {
        let sessions = self.sessions.clone();
        Box::pin(async move {
            let looked = look_at(
                || async {
                    sessions
                        .turn_text(session, turn)
                        .await
                        .map(|text| text.message)
                },
                || sessions.all_factory_sessions().contains(&session),
            )
            .await;
            if !matches!(looked, Look::Ended(_)) {
                return Ok(looked);
            }
            let ended = sessions.turn_text(session, turn).await;
            match ended.and_then(|text| text.api_error) {
                Some(cause) => Err(FailedTurn(redact(&cause))),
                None => Ok(looked),
            }
        })
    }

    fn send(&self, session: SessionId, message: Message) -> BoxFuture<'static, Result<(), Unsent>> {
        let sessions = self.sessions.clone();
        Box::pin(async move {
            match sessions.send_factory(session, message, None).await {
                Ok(_) => Ok(()),
                Err(SendRefused::NotIdle) => Err(Unsent::Busy),
                Err(SendRefused::NoSuchSession) => Err(Unsent::Gone),
                Err(other) => Err(Unsent::Failed(redact(&other.to_string()))),
            }
        })
    }

    fn reads_refused(&self, session: SessionId) -> u32 {
        self.sessions.seat_reads_refused(session)
    }

    fn end(&self, session: SessionId) -> BoxFuture<'static, ()> {
        let sessions = self.sessions.clone();
        Box::pin(async move {
            if let Err(error) = sessions.end_factory_session(session).await {
                tracing::warn!(%session, error = %redact(&error.to_string()), "a council seat was not ended");
            }
        })
    }
}

struct Scratch {
    path: PathBuf,
    armed: bool,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

pub(crate) async fn prepare_in(
    copies: &Path,
    worktree: &Path,
    files: &Files,
    facts_limit: usize,
) -> Result<Prepared, String> {
    plain_factory(worktree).await?;
    for path in [COUNCIL_PATCH_PATH, COUNCIL_BODY_PATH] {
        if tokio::fs::symlink_metadata(worktree.join(path))
            .await
            .is_ok_and(|found| found.file_type().is_symlink())
        {
            return Err(format!("{path} is a symlink"));
        }
    }
    if held(worktree, &files.head, &files.run).await {
        return Ok(Prepared::Held);
    }
    remove_stale(worktree, RESULT_PATH).await?;
    remove_stale(worktree, RESULT_WRITING).await?;
    crate::removal::gone(tokio::fs::remove_dir_all(copies).await)
        .map_err(|error| format!("the council's old copy cannot be removed: {error}"))?;
    let mut copy = Scratch {
        path: copies.join(uuid::Uuid::new_v4().to_string()),
        armed: true,
    };
    tokio::fs::create_dir_all(&copy.path)
        .await
        .map_err(|error| format!("the council's copy cannot be made: {error}"))?;
    let made = in_copy(&copy.path, worktree, files, facts_limit).await;
    let removed = tokio::fs::remove_dir_all(&copy.path).await;
    copy.armed = removed.is_err();
    made
}

async fn in_copy(
    copy: &Path,
    worktree: &Path,
    files: &Files,
    facts_limit: usize,
) -> Result<Prepared, String> {
    fill(copy, worktree, &files.base, &files.head).await?;
    let mut diff = git(copy);
    diff.arg("diff")
        .args(crate::git_auth::PLAIN_DIFF)
        .args(["--no-color", &format!("{}...{}", files.base, files.head)]);
    let patch = run(diff, "the patch's git diff").await?;
    let notes = notes(copy, &files.base).await?;
    let facts = facts(copy, &files.base, &files.head, facts_limit).await;
    let instructs = instructs(copy, worktree, files).await;
    let body = council::council_body(&BodyParts {
        issue_body: &files.issue_body,
        title: &files.title,
        pull_request_body: &files.pull_request_body,
        notes: notes.as_deref(),
        findings: &files.findings,
    });
    write_new(worktree, COUNCIL_PATCH_PATH, &patch).await?;
    write_new(worktree, COUNCIL_BODY_PATH, body.as_bytes()).await?;
    Ok(Prepared::Ready { facts, instructs })
}

async fn instructs(copy: &Path, worktree: &Path, files: &Files) -> Result<Option<String>, String> {
    let mut diff = git(copy);
    diff.arg("diff")
        .args(crate::git_auth::PLAIN_DIFF)
        .args(["--name-only", "-z", "--no-renames"])
        .arg(format!("{}...{}", files.base, files.head));
    let changed = run(diff, "the changed files' git diff").await?;
    let changed: Vec<PathBuf> = paths(&changed).collect();
    if let Some(path) = changed.iter().find(|path| instructs_agy(path)) {
        return Ok(Some(path.display().to_string()));
    }
    let mut tree = git(copy);
    tree.args(["ls-tree", "-r", "-z", &files.head]);
    let tree = run(tree, "the instruction links' git ls-tree").await?;
    let links: Vec<PathBuf> = tree
        .split(|byte| *byte == 0)
        .filter(|entry| entry.starts_with(b"120000 "))
        .filter_map(|entry| entry.splitn(2, |byte| *byte == b'\t').nth(1))
        .flat_map(paths)
        .collect();
    let worktree = worktree.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let root = std::fs::canonicalize(worktree)?;
        linked(&root, &links, changed)
    })
    .await
    .unwrap_or_else(|panicked| Err(std::io::Error::other(panicked)))
    .map_err(|error| format!("the instruction links were not read: {error}"))
}

fn paths(listed: &[u8]) -> impl Iterator<Item = PathBuf> {
    use std::os::unix::ffi::OsStrExt as _;
    listed
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| PathBuf::from(std::ffi::OsStr::from_bytes(path)))
}

fn instructs_agy(path: &Path) -> bool {
    crate::sessions::antigravity::instructs(&path.to_string_lossy())
}

fn linked(
    root: &Path,
    links: &[PathBuf],
    changed: Vec<PathBuf>,
) -> std::io::Result<Option<String>> {
    let mut unread: BTreeSet<(PathBuf, &Path)> = links
        .iter()
        .map(|link| (folded(&root.join(link)), link.as_path()))
        .collect();
    let mut found = Vec::new();
    for link in links.iter().filter(|link| instructs_agy(link)) {
        found.extend(followed(root, link)?);
    }
    let mut places = BTreeSet::new();
    while let Some(place) = found.pop() {
        let place = folded(&place);
        if places.contains(&place) {
            continue;
        }
        let inside: Vec<(PathBuf, &Path)> = unread
            .range((place.clone(), Path::new(""))..)
            .take_while(|(at, _)| at.starts_with(&place))
            .cloned()
            .collect();
        for link in inside {
            unread.remove(&link);
            found.extend(followed(root, link.1)?);
        }
        places.insert(place);
    }
    let instructing = |at: PathBuf| {
        let at = folded(&at);
        at.ancestors().any(|above| places.contains(above))
            || places
                .range(at.clone()..)
                .next()
                .is_some_and(|place| place.starts_with(&at))
    };
    for path in changed {
        let Walked { links, end } = walked(root, &path)?;
        let mut passed = std::iter::once(root.join(&path)).chain(links).chain(end);
        if passed.any(instructing) {
            return Ok(Some(path.display().to_string()));
        }
    }
    Ok(None)
}

fn folded(path: &Path) -> PathBuf {
    PathBuf::from(path.to_string_lossy().to_lowercase())
}

fn followed(root: &Path, path: &Path) -> std::io::Result<Vec<PathBuf>> {
    let Walked { mut links, end } = walked(root, path)?;
    let end = end.ok_or_else(|| {
        let path = path.to_string_lossy();
        let path = path.escape_debug();
        std::io::Error::other(format!("{path}: passes more than {MOST_LINKS} links"))
    })?;
    links.push(end);
    Ok(links)
}

fn walked(root: &Path, path: &Path) -> std::io::Result<Walked> {
    walk(root, path, |_| true).map_err(|error| {
        let path = path.to_string_lossy();
        std::io::Error::new(error.kind(), format!("{}: {error}", path.escape_debug()))
    })
}

async fn notes(copy: &Path, base: &str) -> Result<Option<String>, String> {
    let mut tree = git(copy);
    tree.args(["ls-tree", "-z", base, "--", NOTES]);
    let listed = run(tree, "the notes' git ls-tree").await?;
    let listed = String::from_utf8_lossy(&listed);
    let Some((meta, _)) = listed
        .split('\0')
        .next()
        .and_then(|row| row.split_once('\t'))
    else {
        return Ok(None);
    };
    let mut parts = meta.split(' ');
    let (Some(mode), Some("blob"), Some(blob)) = (parts.next(), parts.next(), parts.next()) else {
        return Ok(None);
    };
    if !mode.starts_with("100") {
        return Ok(None);
    }
    let mut read = git(copy);
    read.args(["cat-file", "blob", blob]);
    let bytes = run(read, "the notes' git cat-file").await?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(Some(redact(council::cut_notes(&text))))
}

async fn held(worktree: &Path, head: &str, run: &str) -> bool {
    holds_result(worktree, RESULT_PATH, |text| {
        matches!(
            read_result(text, run, head),
            Some(CouncilReviewRead::Done(_))
        )
    })
    .await
}

pub(crate) fn read_result(text: &str, run: &str, head: &str) -> Option<CouncilReviewRead> {
    session_job::json_result(text, run, head)
}

async fn snapshot(worktree: &Path) -> Result<Vec<u8>, String> {
    let mut head = git(worktree);
    head.args(["rev-parse", "HEAD"]);
    let mut seen = run(head, "the worktree's git rev-parse").await?;
    seen.push(0);
    let mut status = git(worktree);
    status.args([
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
        "--",
        ".",
        ":(exclude).factory",
    ]);
    seen.extend(run(status, "the worktree's git status").await?);
    Ok(seen)
}

type Remembered = Arc<Mutex<HashMap<WorkspaceId, (String, String, CouncilReviewRead)>>>;

#[derive(Clone)]
pub(crate) struct Councils {
    host: Arc<dyn CouncilHost>,
    jobs: Running,
    remembered: Remembered,
    look_every: Duration,
    turn_limit: Duration,
    cap: Duration,
}

impl Councils {
    pub(crate) fn new(host: Arc<dyn CouncilHost>) -> Self {
        Self {
            host,
            jobs: Running::default(),
            remembered: Arc::default(),
            look_every: LOOK_EVERY,
            turn_limit: TURN_LIMIT,
            cap: REVIEW_LIMIT,
        }
    }

    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub(crate) fn with_limits(
        mut self,
        look_every: Duration,
        turn: Duration,
        cap: Duration,
    ) -> Self {
        self.look_every = look_every;
        self.turn_limit = turn;
        self.cap = cap;
        self
    }

    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub(crate) fn hold(
        &self,
        workspace: WorkspaceId,
        run: &str,
        head: &str,
        read: CouncilReviewRead,
    ) {
        lock(&self.remembered).insert(workspace, (run.to_owned(), head.to_owned(), read));
    }

    pub(crate) fn has(&self, workspace: WorkspaceId, run: &str, head: &str) -> bool {
        self.jobs.has(workspace, &(run.to_owned(), head.to_owned()))
    }

    pub(crate) fn running(&self, workspace: WorkspaceId, run: &str, head: &str) -> bool {
        session_job::at_work_on(&self.jobs, workspace, Some(run), head)
    }

    pub(crate) fn remembered(
        &self,
        workspace: WorkspaceId,
        run: &str,
        head: &str,
    ) -> Option<CouncilReviewRead> {
        lock(&self.remembered)
            .get(&workspace)
            .filter(|(held_run, held_head, _)| {
                held_run == run && held_head.eq_ignore_ascii_case(head)
            })
            .map(|(_, _, read)| read.clone())
    }

    pub(crate) fn stop(&self, workspace: WorkspaceId) -> bool {
        lock(&self.remembered).remove(&workspace);
        self.jobs.stop(workspace)
    }

    pub(crate) fn begin(&self, workspace: WorkspaceId, start: CouncilReviewStart) {
        let key = (start.run.clone(), start.head.clone());
        let remembered = self.remembered.clone();
        session_job::begin(&self.jobs, workspace, key, |stopped| {
            lock(&remembered).remove(&workspace);
            let job = Job {
                workspace,
                start,
                host: self.host.clone(),
                remembered: remembered.clone(),
                look_every: self.look_every,
                turn_limit: self.turn_limit,
                cap: self.cap,
            };
            job.run(stopped)
        });
    }
}

#[derive(Default)]
struct Seated {
    closed: bool,
    sessions: Vec<SessionId>,
}

struct Seats {
    host: Arc<dyn CouncilHost>,
    seated: Arc<Mutex<Seated>>,
}

impl Seats {
    fn new(host: Arc<dyn CouncilHost>) -> Seats {
        Seats {
            host,
            seated: Arc::default(),
        }
    }

    async fn open(
        &self,
        workspace: WorkspaceId,
        start: CouncilStart,
        first: Message,
        stopped: &Arc<AtomicBool>,
    ) -> Result<SessionId, Refused> {
        let host = self.host.clone();
        let seated = self.seated.clone();
        let stopped = stopped.clone();
        let opening = tokio::spawn(async move {
            if stopped.load(Ordering::SeqCst) {
                return Err(Refused::Other(STOPPED.to_owned()));
            }
            let session = host.start(workspace, start, first).await?;
            let kept = {
                let mut seated = lock(&seated);
                let keep = !seated.closed && !stopped.load(Ordering::SeqCst);
                if keep {
                    seated.sessions.push(session);
                }
                keep
            };
            if !kept {
                host.end(session).await;
                return Err(Refused::Other(STOPPED.to_owned()));
            }
            Ok(session)
        });
        opening
            .await
            .unwrap_or_else(|_| Err(Refused::Other(STOPPED.to_owned())))
    }

    fn take(&self) -> Vec<SessionId> {
        let mut seated = lock(&self.seated);
        seated.closed = true;
        std::mem::take(&mut seated.sessions)
    }

    async fn close(&self) {
        for session in self.take() {
            self.host.end(session).await;
        }
    }
}

impl Drop for Seats {
    fn drop(&mut self) {
        let sessions = self.take();
        if sessions.is_empty() {
            return;
        }
        let host = self.host.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                for session in sessions {
                    host.end(session).await;
                }
            });
        }
    }
}

struct Job {
    workspace: WorkspaceId,
    start: CouncilReviewStart,
    host: Arc<dyn CouncilHost>,
    remembered: Remembered,
    look_every: Duration,
    turn_limit: Duration,
    cap: Duration,
}

fn could(kind: CouncilNoRun, reason: impl Into<String>, turn: Option<u64>) -> CouncilReviewRead {
    CouncilReviewRead::CouldNotRun {
        kind,
        reason: reason.into(),
        quoted: None,
        turn,
    }
}

fn could_quoting(
    kind: CouncilNoRun,
    reason: impl Into<String>,
    quoted: impl ToString,
    turn: Option<u64>,
) -> CouncilReviewRead {
    CouncilReviewRead::CouldNotRun {
        kind,
        reason: reason.into(),
        quoted: Some(quoted.to_string()),
        turn,
    }
}

fn no_verdict(parsed: &[Result<Verdict, NoVerdict>], turn: u64) -> Option<CouncilReviewRead> {
    parsed.iter().enumerate().find_map(|(at, answer)| {
        answer.as_ref().err().map(|no| {
            let why = match no {
                NoVerdict::Missing => "no verdict block",
                NoVerdict::Malformed(why) => why,
            };
            let reason = format!("seat {}: {why}", at + 1);
            could_quoting(CouncilNoRun::NoVerdict, reason, "", Some(turn))
        })
    })
}

fn given(verdict: &Verdict) -> CouncilVerdict {
    CouncilVerdict {
        ready: verdict.ready,
        win: Some(verdict.win),
        risk: Some(verdict.risk),
        findings: verdict
            .findings
            .iter()
            .map(|finding| CouncilFindingGiven {
                id: finding.id.as_str().to_owned(),
                site: match &finding.site {
                    Site::None => None,
                    Site::At { path, line } => Some(CouncilSite {
                        path: path.clone(),
                        line: *line,
                    }),
                },
                text: finding.text.clone(),
            })
            .collect(),
        still_open: verdict.still_open.clone(),
    }
}

impl Job {
    async fn run(self, stopped: Arc<AtomicBool>) -> bool {
        let files = Files::of(&self.start);
        let (worktree, facts, instructs) = match self.host.prepare(self.workspace, files).await {
            Ok((_, Prepared::Held)) => return true,
            Ok((worktree, Prepared::Ready { facts, instructs })) => (worktree, facts, instructs),
            Err(unprepared) => {
                if stopped.load(Ordering::SeqCst) {
                    return false;
                }
                let read = could(CouncilNoRun::Unprepared, unprepared.why, None);
                return match unprepared.worktree {
                    Some(worktree) => self.record(&worktree, read).await,
                    None => {
                        self.remember(read.redacted());
                        false
                    }
                };
            }
        };
        let seats = Seats::new(self.host.clone());
        let read = self
            .review(&worktree, facts, instructs, &seats, &stopped)
            .await;
        seats.close().await;
        if stopped.load(Ordering::SeqCst) {
            return false;
        }
        self.record(&worktree, read).await
    }

    fn remember(&self, read: CouncilReviewRead) {
        lock(&self.remembered).insert(
            self.workspace,
            (self.start.run.clone(), self.start.head.clone(), read),
        );
    }

    async fn record(&self, worktree: &Path, read: CouncilReviewRead) -> bool {
        let read = read.redacted();
        let done = matches!(read, CouncilReviewRead::Done(_));
        let Ok(json) = serde_json::to_string(&read) else {
            self.remember(read);
            return done;
        };
        let text = format!("{}{json}\n", first_lines(&self.start.head, &self.start.run));
        match put_result(worktree, RESULT_PATH, RESULT_WRITING, &text).await {
            Ok(()) => {
                lock(&self.remembered).remove(&self.workspace);
            }
            Err(why) => {
                tracing::warn!(workspace = %self.workspace, error = %redact(&why), "the council's result was not written");
                self.remember(read);
            }
        }
        done
    }

    async fn review(
        &self,
        worktree: &Path,
        facts: Result<String, String>,
        instructs: Result<Option<String>, String>,
        seats: &Seats,
        stopped: &Arc<AtomicBool>,
    ) -> CouncilReviewRead {
        let before = match snapshot(worktree).await {
            Ok(seen) => seen,
            Err(why) => return could(CouncilNoRun::Unprepared, why, None),
        };
        let asked = &self.start.seats;
        if asked.is_empty() {
            return could_quoting(
                CouncilNoRun::StartFailed,
                "the council has no seat".to_owned(),
                "",
                None,
            );
        }
        let count = asked.len();
        let labels = council::seat_labels(asked, &str::to_owned);
        for (provider, agent) in [(Provider::Codex, "Codex"), (Provider::Grok, "Grok")] {
            let named: BTreeSet<_> = asked
                .iter()
                .filter(|seat| seat.provider == provider)
                .map(|seat| seat.account.clone())
                .collect();
            for account in named {
                match self.host.provider_ready(provider, account).await {
                    Ok(()) => {}
                    Err(Refused::Account(reason)) => return CouncilReviewRead::Waits { reason },
                    Err(Refused::Other(why)) => {
                        return could_quoting(
                            CouncilNoRun::StartFailed,
                            format!("a {agent} seat's account was not read: {why}"),
                            why,
                            None,
                        );
                    }
                }
            }
        }
        if asked
            .iter()
            .any(|seat| seat.provider == Provider::Antigravity)
        {
            match instructs {
                Ok(None) => {}
                Ok(Some(path)) => {
                    let path = path.escape_debug();
                    let why = format!(
                        "this pull request changes {path}, which Antigravity would follow as an \
                         instruction, so an Antigravity council seat cannot review it."
                    );
                    return could_quoting(CouncilNoRun::StartFailed, why, path, None);
                }
                Err(why) => return could(CouncilNoRun::Unprepared, why, None),
            }
            match self.host.provider_ready(Provider::Antigravity, None).await {
                Ok(()) => {}
                Err(Refused::Account(reason)) => return CouncilReviewRead::Waits { reason },
                Err(Refused::Other(why)) => {
                    return could_quoting(
                        CouncilNoRun::StartFailed,
                        format!("an Antigravity seat is not ready: {why}"),
                        why,
                        None,
                    );
                }
            }
        }
        let mut opening: Vec<(usize, &CouncilSeatStart)> = asked.iter().enumerate().collect();
        opening.sort_by_key(|(_, seat)| matches!(seat.provider, Provider::Codex | Provider::Grok));
        let mut opened: Vec<(usize, CouncilSeatStart, SessionId)> = Vec::new();
        for (at, seat) in opening {
            let brief = match seat.provider {
                Provider::Codex | Provider::Grok | Provider::Antigravity => {
                    match tokio::fs::canonicalize(worktree).await {
                        Ok(whole) => match seat.provider {
                            Provider::Codex => council::codex_brief(seat, count, &whole),
                            Provider::Grok => council::grok_brief(seat, count, &whole),
                            _ => council::antigravity_brief(seat, count, &whole),
                        },
                        Err(error) => {
                            let why = format!("the worktree is not resolved: {error}");
                            return could_quoting(CouncilNoRun::Unprepared, why, error, None);
                        }
                    }
                }
                Provider::Claude | Provider::Unknown => council::brief(seat, count),
            };
            let start = CouncilStart {
                provider: seat.provider,
                project: self.start.project,
                lens: seat.lens,
                added: seat.added.clone(),
                label: labels[at].clone(),
                model: seat.model.clone(),
                effort: seat.effort.clone(),
                account: seat.account.clone(),
            };
            let first = Message::new(council::SEAT_LINE.to_owned(), brief);
            match seats.open(self.workspace, start, first, stopped).await {
                Ok(session) => opened.push((at, seat.clone(), session)),
                Err(Refused::Account(reason)) => return CouncilReviewRead::Waits { reason },
                Err(Refused::Other(why)) => {
                    return could_quoting(
                        CouncilNoRun::StartFailed,
                        format!("the {} seat did not start: {why}", labels[at]),
                        why,
                        None,
                    );
                }
            }
        }
        opened.sort_by_key(|(at, _, _)| *at);
        let opened: Vec<(CouncilSeatStart, SessionId)> = opened
            .into_iter()
            .map(|(_, seat, session)| (seat, session))
            .collect();
        let sessions: Vec<SessionId> = opened.iter().map(|(_, session)| *session).collect();
        let begun = Instant::now();
        let cap = begun + self.cap;
        let mut session_turns = vec![1; sessions.len()];
        let one = match self
            .turn(&sessions, &mut session_turns, 1, begun, cap)
            .await
        {
            Ok(answers) => answers,
            Err(read) => return read,
        };
        if let Err(read) = self.unchanged(worktree, &before, 1).await {
            return read;
        }
        let held = |state: CouncilFindingState| -> Vec<String> {
            self.start
                .findings
                .iter()
                .filter(|finding| finding.state == state)
                .map(|finding| finding.id.clone())
                .collect()
        };
        let open = held(CouncilFindingState::Open);
        let settled = held(CouncilFindingState::Settled);
        let ids_with =
            |given: &[String]| Ids::of(&open, given).and_not_open(&self.start.closed, &settled);
        let ids = ids_with(&[]);
        let parsed: Vec<Result<Verdict, NoVerdict>> = one
            .iter()
            .map(|message| council::parse(&redact(message), &ids))
            .collect();
        if let Some(read) = no_verdict(&parsed, 1) {
            return read;
        }
        let next = council::turn_two(&parsed, count);
        let verdicts: Vec<Verdict> = parsed.into_iter().flatten().collect();
        let (first, after_one) = council::number(&verdicts, self.start.next_free);
        if next == Next::CleanPass {
            return done(&opened, &one, None, &first, None, true, after_one, facts);
        }
        let Some(follow_up) = council::follow_up_within(&first, BODY_LIMIT, &|text| redact(text))
        else {
            return could_quoting(
                CouncilNoRun::Unprepared,
                "the first turn's verdicts are too long to send to the seats",
                "",
                Some(2),
            );
        };
        for (at, session) in sessions.iter().enumerate() {
            let message = Message::new(council::follow_up_line(count), follow_up.clone());
            if let Err(read) = self.send(*session, message, cap, at + 1).await {
                return read;
            }
        }
        for session_turn in &mut session_turns {
            *session_turn += 1;
        }
        let two = match self
            .turn(&sessions, &mut session_turns, 2, Instant::now(), cap)
            .await
        {
            Ok(answers) => answers,
            Err(read) => return read,
        };
        if let Err(read) = self.unchanged(worktree, &before, 2).await {
            return read;
        }
        let new_ids: Vec<String> = (self.start.next_free..after_one)
            .map(|n| format!("c{n}"))
            .collect();
        let ids = ids_with(&new_ids);
        let parsed: Vec<Result<Verdict, NoVerdict>> = two
            .iter()
            .map(|message| council::parse(&redact(message), &ids))
            .collect();
        if let Some(read) = no_verdict(&parsed, 2) {
            return read;
        }
        let verdicts: Vec<Verdict> = parsed.into_iter().flatten().collect();
        let (second, after_two) = council::number(&verdicts, after_one);
        done(
            &opened,
            &one,
            Some(&two),
            &first,
            Some(&second),
            false,
            after_two,
            facts,
        )
    }

    async fn turn(
        &self,
        sessions: &[SessionId],
        session_turns: &mut [u64],
        turn: u64,
        from: Instant,
        cap: Instant,
    ) -> Result<Vec<String>, CouncilReviewRead> {
        let until = (from + self.turn_limit).min(cap);
        let mut answers: Vec<Option<String>> = vec![None; sessions.len()];
        let mut retries = vec![0; sessions.len()];
        let mut due: Vec<Option<Instant>> = vec![None; sessions.len()];
        loop {
            for (at, session) in sessions.iter().enumerate() {
                if answers[at].is_some() || due[at].is_some() {
                    continue;
                }
                match self.host.look(*session, session_turns[at]).await {
                    Ok(Look::Ended(message)) => answers[at] = Some(message),
                    Ok(Look::Running) => {}
                    Err(FailedTurn(cause)) => {
                        let mut after = String::new();
                        if cause == SERVER_ERROR {
                            if let Some(wait) = RETRY_WAITS.get(retries[at]) {
                                due[at] = Some(Instant::now() + *wait);
                                continue;
                            }
                            after = format!(" after {} retries", RETRY_WAITS.len());
                        }
                        let seat = at + 1;
                        tracing::warn!(%session, seat, turn, %cause, "a council seat's turn failed");
                        return Err(could_quoting(
                            CouncilNoRun::Ended,
                            format!("seat {seat}'s turn {turn} failed{after}: {cause}"),
                            cause,
                            Some(turn),
                        ));
                    }
                    Ok(Look::Gone) => {
                        return Err(could_quoting(
                            CouncilNoRun::Ended,
                            format!("seat {} ended before its turn {turn} answer", at + 1),
                            "",
                            Some(turn),
                        ));
                    }
                }
            }
            for (at, session) in sessions.iter().enumerate() {
                if self.host.reads_refused(*session) > 0 {
                    return Err(could_quoting(
                        CouncilNoRun::ReadRefused,
                        format!("seat {} tried to read outside its workspace", at + 1),
                        "",
                        Some(turn),
                    ));
                }
            }
            if answers.iter().all(Option::is_some) {
                return Ok(answers.into_iter().flatten().collect());
            }
            let now = Instant::now();
            if now >= cap {
                return Err(could_quoting(CouncilNoRun::TimedOut, CAP, "", None));
            }
            if now >= until {
                return Err(could_quoting(
                    CouncilNoRun::TimedOut,
                    format!("turn {turn} did not end in its time"),
                    "",
                    Some(turn),
                ));
            }
            for (at, session) in sessions.iter().enumerate() {
                if due[at].is_some_and(|due| due <= now)
                    && self.retried(*session, turn, at + 1).await?
                {
                    due[at] = None;
                    retries[at] += 1;
                    session_turns[at] += 1;
                    tracing::warn!(
                        %session,
                        seat = at + 1,
                        turn,
                        retry = retries[at],
                        "a council seat cut off by a server error was asked to carry on"
                    );
                }
            }
            let left = until.saturating_duration_since(Instant::now());
            tokio::time::sleep(self.look_every.min(left)).await;
        }
    }

    async fn retried(
        &self,
        session: SessionId,
        turn: u64,
        seat: usize,
    ) -> Result<bool, CouncilReviewRead> {
        let message = Message {
            line: SERVER_ERROR_RETRY.to_owned(),
            body: None,
        };
        let (reason, quoted) = match self.host.send(session, message).await {
            Ok(()) => return Ok(true),
            Err(Unsent::Busy) => return Ok(false),
            Err(Unsent::Gone) => (
                format!("seat {seat} ended before its turn {turn} answer"),
                String::new(),
            ),
            Err(Unsent::Failed(why)) => (
                format!("seat {seat} was not sent its turn {turn} retry: {why}"),
                why,
            ),
        };
        Err(could_quoting(
            CouncilNoRun::Ended,
            reason,
            quoted,
            Some(turn),
        ))
    }

    async fn send(
        &self,
        session: SessionId,
        message: Message,
        cap: Instant,
        seat: usize,
    ) -> Result<(), CouncilReviewRead> {
        loop {
            match self.host.send(session, message.clone()).await {
                Ok(()) => return Ok(()),
                Err(Unsent::Busy) => {
                    let now = Instant::now();
                    if now >= cap {
                        return Err(could_quoting(CouncilNoRun::TimedOut, CAP, "", None));
                    }
                    tokio::time::sleep(self.look_every.min(cap - now)).await;
                }
                Err(Unsent::Gone) => {
                    return Err(could_quoting(
                        CouncilNoRun::Ended,
                        format!("seat {seat} ended before its turn 2"),
                        "",
                        Some(2),
                    ));
                }
                Err(Unsent::Failed(why)) => {
                    return Err(could_quoting(
                        CouncilNoRun::Ended,
                        format!("seat {seat} was not sent its turn 2: {why}"),
                        why,
                        Some(2),
                    ));
                }
            }
        }
    }

    async fn unchanged(
        &self,
        worktree: &Path,
        before: &[u8],
        turn: u64,
    ) -> Result<(), CouncilReviewRead> {
        match snapshot(worktree).await {
            Ok(now) if now == before => Ok(()),
            Ok(_) => Err(could_quoting(
                CouncilNoRun::Wrote,
                format!("the worktree changed during turn {turn}"),
                "",
                Some(turn),
            )),
            Err(why) => Err(could_quoting(
                CouncilNoRun::Wrote,
                format!("the worktree could not be read after turn {turn}: {why}"),
                why,
                Some(turn),
            )),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn done(
    opened: &[(CouncilSeatStart, SessionId)],
    one: &[String],
    two: Option<&[String]>,
    first: &[Verdict],
    second: Option<&[Verdict]>,
    clean_pass: bool,
    next_free: u64,
    facts: Result<String, String>,
) -> CouncilReviewRead {
    let seats = opened
        .iter()
        .enumerate()
        .map(|(at, (seat, _))| {
            let mut verdicts = vec![given(&first[at])];
            if let Some(second) = second {
                verdicts.push(given(&second[at]));
            }
            CouncilSeatDone {
                lens: seat.lens,
                model: seat.model.clone(),
                effort: seat.effort.clone(),
                turn_one: redact(&one[at]),
                turn_two: two.map(|two| redact(&two[at])),
                verdicts,
            }
        })
        .collect();
    let (diff_facts, diff_facts_failed) = match facts {
        Ok(hex) => (Some(hex), String::new()),
        Err(why) => (None, why),
    };
    CouncilReviewRead::Done(CouncilDone {
        seats,
        clean_pass,
        next_free,
        diff_facts,
        diff_facts_failed,
    })
}

#[cfg(test)]
#[cfg(not(macos_check))]
pub(crate) mod test_hosts {
    use super::*;

    pub(crate) struct Unfound;

    impl CouncilHost for Unfound {
        fn prepare(
            &self,
            _workspace: WorkspaceId,
            _files: Files,
        ) -> BoxFuture<'static, Result<(PathBuf, Prepared), Unprepared>> {
            Box::pin(async {
                Err(Unprepared {
                    worktree: None,
                    why: "no workspace".to_owned(),
                })
            })
        }

        fn start(
            &self,
            _workspace: WorkspaceId,
            _start: CouncilStart,
            _first: Message,
        ) -> BoxFuture<'static, Result<SessionId, Refused>> {
            Box::pin(async { Err(Refused::Other("no workspace".to_owned())) })
        }

        fn provider_ready(
            &self,
            _provider: Provider,
            _account: Option<IdentityKey>,
        ) -> BoxFuture<'static, Result<(), Refused>> {
            Box::pin(async { Ok(()) })
        }

        fn look(
            &self,
            _session: SessionId,
            _turn: u64,
        ) -> BoxFuture<'static, Result<Look, FailedTurn>> {
            Box::pin(async { Ok(Look::Gone) })
        }

        fn send(
            &self,
            _session: SessionId,
            _message: Message,
        ) -> BoxFuture<'static, Result<(), Unsent>> {
            Box::pin(async { Err(Unsent::Gone) })
        }

        fn reads_refused(&self, _session: SessionId) -> u32 {
            0
        }

        fn end(&self, _session: SessionId) -> BoxFuture<'static, ()> {
            Box::pin(async {})
        }
    }

    pub(crate) struct Parked;

    impl CouncilHost for Parked {
        fn prepare(
            &self,
            _workspace: WorkspaceId,
            _files: Files,
        ) -> BoxFuture<'static, Result<(PathBuf, Prepared), Unprepared>> {
            Box::pin(futures::future::pending())
        }

        fn start(
            &self,
            workspace: WorkspaceId,
            start: CouncilStart,
            first: Message,
        ) -> BoxFuture<'static, Result<SessionId, Refused>> {
            Unfound.start(workspace, start, first)
        }

        fn provider_ready(
            &self,
            provider: Provider,
            account: Option<IdentityKey>,
        ) -> BoxFuture<'static, Result<(), Refused>> {
            Unfound.provider_ready(provider, account)
        }

        fn look(
            &self,
            session: SessionId,
            turn: u64,
        ) -> BoxFuture<'static, Result<Look, FailedTurn>> {
            Unfound.look(session, turn)
        }

        fn send(
            &self,
            session: SessionId,
            message: Message,
        ) -> BoxFuture<'static, Result<(), Unsent>> {
            Unfound.send(session, message)
        }

        fn reads_refused(&self, session: SessionId) -> u32 {
            Unfound.reads_refused(session)
        }

        fn end(&self, session: SessionId) -> BoxFuture<'static, ()> {
            Unfound.end(session)
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
pub(crate) mod review_base_fetch {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use foundry_proto::ids::{MachineId, ProjectId, WorkspaceId};
    use foundry_proto::settings::Project;

    use super::*;
    use crate::workspaces::{Checkout, FactoryTag, Setup};

    pub(crate) const MISSING: &str = "0badc0de0badc0de0badc0de0badc0de0badc0de";

    pub(crate) fn git(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .args([
                "-c",
                "init.defaultBranch=main",
                "-c",
                "commit.gpgsign=false",
            ])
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

    pub(crate) struct Gate {
        pub(crate) dir: tempfile::TempDir,
        pub(crate) me: MachineId,
        pub(crate) store: Arc<Mutex<crate::store::Store>>,
        pub(crate) project: ProjectId,
        pub(crate) workspaces: Arc<Workspaces>,
        pub(crate) sessions: Arc<Sessions>,
        pub(crate) workspace: WorkspaceId,
        pub(crate) worktree: PathBuf,
    }

    pub(crate) const FETCH_REFUSED: &str =
        "fatal: unable to access 'https://someone:hunter2@example.com/x.git'";

    fn fetch_refusing_git(root: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let real = std::process::Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap();
        let real = String::from_utf8(real.stdout).unwrap();
        let script = root.join("refusing-git.sh");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nif [ -e '{refuse}' ]; then case \"$*\" in *\"fetch --quiet --no-prune origin\"*)\n\
                 printf '%s\\n' \"{FETCH_REFUSED}\" >&2; exit 128 ;;\nesac; fi\nexec '{real}' \"$@\"\n",
                refuse = root.join("refuse-fetches").display(),
                real = real.trim(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    impl Gate {
        pub(crate) async fn new() -> Gate {
            Gate::with(false).await
        }

        pub(crate) async fn refusing_fetches() -> Gate {
            let gate = Gate::with(true).await;
            std::fs::write(gate.root().join("refuse-fetches"), "").unwrap();
            gate
        }

        async fn with(refusing: bool) -> Gate {
            let dir = tempfile::Builder::new()
                .prefix("fb")
                .tempdir_in(crate::test_temp::test_temp_root())
                .unwrap();
            let root = std::fs::canonicalize(dir.path()).unwrap();
            git(&root, &["init", "-q", "--bare", "remote.git"]);
            git(&root, &["clone", "-q", "remote.git", "src"]);
            let src = root.join("src");
            std::fs::write(src.join("a.rs"), "fn a() {}\n").unwrap();
            git(&src, &["add", "."]);
            git(&src, &["commit", "-q", "-m", "first"]);
            git(&src, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
            let me = MachineId::random();
            let project = ProjectId::random();
            let store = Arc::new(Mutex::new(
                crate::store::Store::open(root.join("foundry.db")).unwrap(),
            ));
            {
                let mut store = store.lock().unwrap();
                let mut settings = store.settings().unwrap();
                settings.seq += 1;
                settings.projects.push(Project {
                    id: project,
                    name: "demo".into(),
                    repo: root.join("remote.git").to_string_lossy().into_owned(),
                    login: None,
                });
                assert!(store.apply_settings(settings).unwrap());
            }
            let link = root.join("rg").join("a").join("b");
            std::fs::create_dir_all(&link).unwrap();
            std::fs::create_dir_all(root.join("rg").join("review_gate")).unwrap();
            std::fs::write(root.join("rg").join("review_gate").join("__main__.py"), "").unwrap();
            let data = root.join("data");
            let terminals = Arc::new(crate::terminals::Terminals::new(
                me,
                store.clone(),
                &data,
                root.join("no-holder"),
            ));
            let workspaces = Workspaces::new(me, store.clone(), &data, terminals.clone())
                .with_review_link(Some(link));
            let workspaces = if refusing {
                workspaces.with_git(&fetch_refusing_git(&root))
            } else {
                workspaces
            };
            let workspaces = Arc::new(workspaces);
            let sessions = Arc::new(Sessions::new(
                me,
                store.clone(),
                terminals,
                &data,
                crate::sessions::Config {
                    codex: vec!["codex".into()],
                    agy: vec![
                        "sh".into(),
                        root.join("agy.sh").to_string_lossy().into_owned(),
                    ],
                    grok: vec!["grok".into()],
                    foundryd: "foundryd".into(),
                    claude: vec!["claude".into()],
                    claude_json: root.join(".claude.json"),
                    hook_port: 9,
                    gateway_url: None,
                    sandbox: None,
                },
            ));
            let workspace = workspaces
                .create_with(
                    project,
                    "g3",
                    Checkout::NewBranch {
                        base: "main".into(),
                        branch: None,
                    },
                    Setup::None,
                    Some(FactoryTag {
                        project,
                        run: "acme/repo__1__1".into(),
                    }),
                )
                .await
                .unwrap();
            let worktree = workspaces.worktree(workspace).await.unwrap();
            Gate {
                dir,
                me,
                store,
                project,
                workspaces,
                sessions,
                workspace,
                worktree,
            }
        }

        pub(crate) fn root(&self) -> PathBuf {
            std::fs::canonicalize(self.dir.path()).unwrap()
        }

        pub(crate) fn moved_main(&self) -> String {
            let src = self.root().join("src");
            std::fs::write(src.join("a.rs"), "fn a() { b() }\nfn b() {}\n").unwrap();
            git(&src, &["commit", "-q", "-am", "moved"]);
            git(&src, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
            git(&src, &["rev-parse", "HEAD"])
        }

        pub(crate) fn holds(&self, sha: &str) -> bool {
            std::process::Command::new("git")
                .args(["cat-file", "-e", &format!("{sha}^{{commit}}")])
                .current_dir(&self.worktree)
                .status()
                .unwrap()
                .success()
        }

        fn files(&self, base: &str) -> Files {
            Files {
                run: "9-1-a1".into(),
                base: base.into(),
                head: git(&self.worktree, &["rev-parse", "HEAD"]),
                issue_body: "an issue".into(),
                title: "a title".into(),
                pull_request_body: "a body".into(),
                findings: Vec::new(),
            }
        }
    }

    #[tokio::test]
    async fn a_base_that_landed_after_the_workspace_was_made_is_fetched_before_the_copy() {
        let gate = Gate::new().await;
        let base = gate.moved_main();
        assert!(!gate.holds(&base));
        let council = LiveCouncil::new(gate.workspaces.clone(), gate.sessions.clone());

        let prepared = council.prepare(gate.workspace, gate.files(&base)).await;

        assert!(
            matches!(prepared, Ok((_, Prepared::Ready { .. }))),
            "{prepared:?}"
        );
        assert!(gate.holds(&base));
    }

    #[tokio::test]
    async fn a_base_the_remote_does_not_hold_warns_and_the_copy_fails_as_before() {
        let gate = Gate::new().await;
        let council = LiveCouncil::new(gate.workspaces.clone(), gate.sessions.clone());
        let logged = crate::test_log::Logged::default();
        let _capture = logged.capture();

        let prepared = council.prepare(gate.workspace, gate.files(MISSING)).await;

        let Err(unprepared) = prepared else {
            panic!("{prepared:?}")
        };
        assert_eq!(unprepared.why, "the copy's git fetch failed");
        let warnings = logged.warnings();
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("base") && w.contains(MISSING)),
            "{warnings:?}"
        );
    }

    #[tokio::test]
    async fn a_base_fetch_git_refuses_warns_with_its_stderr_redacted_and_the_copy_fails_as_before()
    {
        let gate = Gate::refusing_fetches().await;
        let base = gate.moved_main();
        let council = LiveCouncil::new(gate.workspaces.clone(), gate.sessions.clone());
        let logged = crate::test_log::Logged::default();
        let _capture = logged.capture();

        let prepared = council.prepare(gate.workspace, gate.files(&base)).await;

        let Err(unprepared) = prepared else {
            panic!("{prepared:?}")
        };
        assert_eq!(unprepared.why, "the copy's git fetch failed");
        let warnings = logged.warnings();
        assert!(
            warnings.iter().any(
                |w| w.contains("the council's base commit could not be fetched")
                    && w.contains("https://***@example.com")
            ),
            "{warnings:?}"
        );
        assert!(!logged.text().contains("hunter2"), "{}", logged.text());
        assert!(!gate.holds(&base));
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod live_codex_account {
    use foundry_proto::factory::{
        AccountKind, AccountRecord, AccountStatus, FactoryBody, IdentityKey, Plan,
    };
    use foundry_proto::ids::AccountId;

    use super::review_base_fetch::Gate;
    use super::*;
    use crate::secrets::{MemorySecrets, Secrets as _};

    struct Machine {
        gate: Gate,
        secrets: Arc<MemorySecrets>,
    }

    impl Machine {
        async fn new() -> Self {
            let gate = Gate::new().await;
            let secrets = Arc::new(MemorySecrets::default());
            let login = gate.sessions.login();
            login.set_secrets(secrets.clone());
            login.hold(gate.me, gate.store.clone(), None);
            Self { gate, secrets }
        }

        fn account(&self, kind: AccountKind, label: &str, status: AccountStatus) -> IdentityKey {
            let id = AccountId::random();
            let directory = self.gate.root().join("accounts").join(id.to_string());
            std::fs::create_dir_all(&directory).unwrap();
            let identity = match kind {
                AccountKind::Subscription => IdentityKey::new("chatgpt", label),
                _ => IdentityKey::new("key", label),
            };
            self.secrets
                .set(&crate::accounts::key_name(id), &format!("sk-{label}"))
                .unwrap();
            self.gate
                .store
                .lock()
                .unwrap()
                .write_own_factory(
                    self.gate.me,
                    FactoryBody::Account(AccountRecord {
                        id,
                        owner: self.gate.me,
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
                    }),
                )
                .unwrap();
            identity
        }

        fn ordered(&self, order: Vec<IdentityKey>) {
            let mut store = self.gate.store.lock().unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            held.accounts
                .providers
                .entry(Provider::Codex)
                .or_default()
                .order = order;
            assert!(store.apply_settings(held).unwrap());
        }

        async fn ready(&self) -> Result<(), Refused> {
            LiveCouncil::new(self.gate.workspaces.clone(), self.gate.sessions.clone())
                .provider_ready(Provider::Codex, None)
                .await
        }
    }

    #[tokio::test]
    async fn a_ready_api_key_lets_the_council_start() {
        let machine = Machine::new().await;
        machine.account(AccountKind::ApiKey, "ours", AccountStatus::Ready);

        assert_eq!(machine.ready().await, Ok(()));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_machine_with_only_a_plan_lets_the_council_start_unless_the_plan_is_failed() {
        use std::os::unix::fs::PermissionsExt as _;

        for (status, said) in [
            (AccountStatus::Ready, None),
            (
                AccountStatus::Failed,
                Some(
                    "plan has completed no turn on this machine since it was added or since the vendor refused it. Try again, or check the account with its vendor.",
                ),
            ),
        ] {
            let machine = Machine::new().await;
            let codex = machine.gate.root().join("codex");
            std::fs::write(&codex, "#!/bin/sh\nexit 0\n").unwrap();
            std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o755)).unwrap();
            let login = machine.gate.sessions.login();
            login.set_codex(vec![codex.display().to_string()]);
            machine.account(AccountKind::Subscription, "plan", status);

            let refused = said.map(|said| Refused::Account(said.into()));
            assert_eq!(machine.ready().await.err(), refused, "{status:?}");
        }
    }

    #[tokio::test]
    async fn a_machine_with_no_codex_account_refuses_and_says_so() {
        let machine = Machine::new().await;

        assert_eq!(
            machine.ready().await,
            Err(Refused::Account(
                "No Codex account is on this machine.".into()
            ))
        );
    }

    #[tokio::test]
    async fn a_first_key_that_is_at_limit_or_failed_refuses_though_the_next_is_ready() {
        for (status, said) in [
            (
                AccountStatus::AtLimit,
                "first hit its usage limit on this machine. Try again, or pick another account.",
            ),
            (
                AccountStatus::Failed,
                "first has completed no turn on this machine since it was added or since the vendor refused it. Try again, or check the account with its vendor.",
            ),
        ] {
            let machine = Machine::new().await;
            let first = machine.account(AccountKind::ApiKey, "first", status);
            let next = machine.account(AccountKind::ApiKey, "next", AccountStatus::Ready);
            machine.ordered(vec![first, next]);

            assert_eq!(machine.ready().await, Err(Refused::Account(said.into())));
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod live_antigravity {
    use super::review_base_fetch::Gate;
    use super::*;

    async fn ready(signed_in: u8) -> Result<(), Refused> {
        let gate = Gate::new().await;
        std::fs::write(
            gate.root().join("agy.sh"),
            format!(
                "case \"$*\" in\n*--version) echo 1.6.4 ;;\n*\"login --status\") exit {signed_in} ;;\nesac\n"
            ),
        )
        .unwrap();
        LiveCouncil::new(gate.workspaces.clone(), gate.sessions.clone())
            .provider_ready(Provider::Antigravity, None)
            .await
    }

    #[tokio::test]
    async fn a_council_does_not_start_on_a_machine_where_antigravity_is_signed_out() {
        assert_eq!(ready(0).await, Ok(()));

        let refused = ready(1).await;

        let Err(Refused::Other(why)) = refused else {
            panic!("{refused:?}");
        };
        assert!(why.starts_with("Antigravity is not signed in on "), "{why}");
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use super::test_hosts::Unfound;
    use std::collections::HashSet;

    use foundry_proto::ids::ProjectId;

    use foundry_proto::settings::CouncilLens;

    use super::*;
    use crate::factory::council::{Risk, Win};

    const RUN: &str = "9-1-a1";
    const BASE_NOTES: &str = "Base notes: keep the widget small.\n";
    const HEAD_NOTES: &str = "Head notes: the branch rewrote these.\n";
    const SECRET: &str = "https://bot:pw0123@github.com/a/b";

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

    mod a_prefixed_key {
        use super::*;

        #[test]
        fn a_council_and_a_shadow_council_of_its_run_are_read_back() {
            let run = RunId::new(
                "acme/widgets",
                "ISS-123"
                    .parse::<foundry_proto::factory::IssueKey>()
                    .unwrap(),
                1,
            )
            .unwrap();
            for name in ["ISS-123-1-s2", "ISS-123-1-a2"] {
                assert_eq!(
                    run_name("acme/widgets", name),
                    Some((run.clone(), 2)),
                    "{name}"
                );
            }
            for bad in [
                "ISS-123-s2",
                "iss-123-1-s2",
                "ISS-0123-1-s2",
                "ISS-123-1-s02",
            ] {
                assert_eq!(run_name("acme/widgets", bad), None, "{bad}");
            }
        }
    }

    struct Repo {
        dir: tempfile::TempDir,
        path: PathBuf,
        base: String,
        head: String,
    }

    impl Repo {
        fn copies(&self) -> PathBuf {
            self.dir.path().join("councils").join("ws")
        }
    }

    fn repo_with(notes: Option<&str>) -> Repo {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tree");
        std::fs::create_dir(&path).unwrap();
        git(&path, &["init", "-q", "-b", "main"]);
        std::fs::write(path.join("a.rs"), "fn a() {}\n").unwrap();
        if let Some(notes) = notes {
            std::fs::create_dir(path.join(".dw")).unwrap();
            std::fs::write(path.join(NOTES), notes).unwrap();
        }
        git(&path, &["add", "."]);
        git(&path, &["commit", "-q", "-m", "base"]);
        let base = git(&path, &["rev-parse", "HEAD"]);
        std::fs::write(path.join("a.rs"), "fn a() { b() }\nfn b() {}\n").unwrap();
        std::fs::create_dir_all(path.join(".dw")).unwrap();
        std::fs::write(path.join(NOTES), HEAD_NOTES).unwrap();
        git(&path, &["add", "."]);
        git(&path, &["commit", "-q", "-m", "head"]);
        let head = git(&path, &["rev-parse", "HEAD"]);
        git(&path, &["checkout", "-q", "--detach", &head]);
        std::fs::create_dir(path.join(".factory")).unwrap();
        Repo {
            dir,
            path,
            base,
            head,
        }
    }

    fn repo() -> Repo {
        repo_with(Some(BASE_NOTES))
    }

    fn start(repo: &Repo) -> CouncilReviewStart {
        CouncilReviewStart {
            project: ProjectId(uuid::Uuid::from_u128(5)),
            repo: "rawphp/softfac".to_owned(),
            pull_request: 12,
            run: RUN.to_owned(),
            review: 1,
            base: repo.base.clone(),
            head: repo.head.clone(),
            issue_body: "Make the widget turn.".to_owned(),
            title: "feat: the widget turns".to_owned(),
            pull_request_body: "Closes #9".to_owned(),
            findings: Vec::new(),
            closed: Vec::new(),
            next_free: 1,
            seats: CouncilLens::ALL
                .into_iter()
                .map(|lens| CouncilSeatStart {
                    provider: foundry_proto::factory::Provider::Claude,
                    lens,
                    model: format!("model-{}", lens.as_str()),
                    effort: "high".to_owned(),
                    account: None,
                    added: None,
                })
                .collect(),
        }
    }

    fn yes() -> String {
        "I read the diff.\nCOUNCIL-READY: yes\nWIN: high\nRISK: low".to_owned()
    }

    fn no_with(finding: &str) -> String {
        format!("It misses a case.\nCOUNCIL-READY: no\nWIN: medium\nRISK: medium\n{finding}")
    }

    #[derive(Clone, Default)]
    struct Script {
        one: Option<String>,
        two: Option<String>,
        gone: Option<u64>,
        failed: Option<(u64, &'static str)>,
        refused_reads: u32,
        start: Option<Refused>,
        start_refused_once: bool,
        busy_sends: u32,
        writes: bool,
        commits: bool,
        breaks_git: Option<u64>,
        hold: Option<Arc<tokio::sync::Notify>>,
    }

    fn answers(one: String, two: Option<String>) -> Script {
        Script {
            one: Some(one),
            two,
            ..Script::default()
        }
    }

    #[derive(Default)]
    struct Seen {
        started: Vec<(SessionId, CouncilStart, Message)>,
        sent: Vec<(SessionId, Message)>,
        ended: Vec<SessionId>,
        busy: HashMap<SessionId, u32>,
        starting: usize,
        refused_once: bool,
        asked: Vec<(Provider, Option<IdentityKey>)>,
    }

    struct Inner {
        worktree: PathBuf,
        copies: PathBuf,
        facts_limit: usize,
        scripts: Vec<Script>,
        codex: Option<Refused>,
        grok: Option<Refused>,
        antigravity: Option<Refused>,
        unlisted: Option<String>,
        seen: Mutex<Seen>,
    }

    #[derive(Clone)]
    struct Scripted(Arc<Inner>);

    impl Scripted {
        fn new(repo: &Repo, scripts: Vec<Script>) -> Scripted {
            Scripted::limited(repo, scripts, FACTS_LIMIT)
        }

        fn limited(repo: &Repo, scripts: Vec<Script>, facts_limit: usize) -> Scripted {
            Scripted::of(repo, scripts, facts_limit, None, None, None)
        }

        fn without_codex(repo: &Repo, scripts: Vec<Script>, codex: Refused) -> Scripted {
            Scripted::of(repo, scripts, FACTS_LIMIT, Some(codex), None, None)
        }

        fn without_grok(repo: &Repo, scripts: Vec<Script>, grok: Refused) -> Scripted {
            Scripted::of(repo, scripts, FACTS_LIMIT, None, Some(grok), None)
        }

        fn without_antigravity(
            repo: &Repo,
            scripts: Vec<Script>,
            antigravity: Refused,
        ) -> Scripted {
            Scripted::of(repo, scripts, FACTS_LIMIT, None, None, Some(antigravity))
        }

        fn of(
            repo: &Repo,
            scripts: Vec<Script>,
            facts_limit: usize,
            codex: Option<Refused>,
            grok: Option<Refused>,
            antigravity: Option<Refused>,
        ) -> Scripted {
            Scripted(Arc::new(Inner {
                worktree: repo.path.clone(),
                copies: repo.copies(),
                facts_limit,
                scripts,
                codex,
                grok,
                antigravity,
                unlisted: None,
                seen: Mutex::default(),
            }))
        }

        fn unlisted(repo: &Repo, scripts: Vec<Script>, why: &str) -> Scripted {
            let mut host = Scripted::new(repo, scripts);
            Arc::get_mut(&mut host.0).unwrap().unlisted = Some(why.to_owned());
            host
        }

        fn script(&self, session: SessionId) -> Script {
            let seen = lock(&self.0.seen);
            let at = seen
                .started
                .iter()
                .position(|(id, _, _)| *id == session)
                .unwrap();
            self.0.scripts.get(at).cloned().unwrap_or_default()
        }

        fn started(&self) -> Vec<(SessionId, CouncilStart, Message)> {
            lock(&self.0.seen).started.clone()
        }

        fn sent(&self) -> Vec<(SessionId, Message)> {
            lock(&self.0.seen).sent.clone()
        }

        fn ended(&self) -> Vec<SessionId> {
            lock(&self.0.seen).ended.clone()
        }

        fn asked(&self) -> Vec<(Provider, Option<IdentityKey>)> {
            lock(&self.0.seen).asked.clone()
        }
    }

    impl CouncilHost for Scripted {
        fn prepare(
            &self,
            _workspace: WorkspaceId,
            files: Files,
        ) -> BoxFuture<'static, Result<(PathBuf, Prepared), Unprepared>> {
            let inner = self.0.clone();
            Box::pin(async move {
                match prepare_in(&inner.copies, &inner.worktree, &files, inner.facts_limit).await {
                    Ok(mut prepared) => {
                        if let Prepared::Ready { instructs, .. } = &mut prepared
                            && let Some(why) = inner.unlisted.clone()
                        {
                            *instructs = Err(why);
                        }
                        Ok((inner.worktree.clone(), prepared))
                    }
                    Err(why) => Err(Unprepared {
                        worktree: Some(inner.worktree.clone()),
                        why,
                    }),
                }
            })
        }

        fn start(
            &self,
            _workspace: WorkspaceId,
            start: CouncilStart,
            first: Message,
        ) -> BoxFuture<'static, Result<SessionId, Refused>> {
            let inner = self.0.clone();
            Box::pin(async move {
                let hold = {
                    let mut seen = lock(&inner.seen);
                    seen.starting += 1;
                    let at = seen.started.len();
                    inner.scripts.get(at).and_then(|s| s.hold.clone())
                };
                if let Some(hold) = hold {
                    hold.notified().await;
                }
                let mut seen = lock(&inner.seen);
                let at = seen.started.len();
                if let Some(script) = inner.scripts.get(at)
                    && let Some(refused) = script.start.clone()
                    && !(script.start_refused_once && seen.refused_once)
                {
                    seen.refused_once = true;
                    return Err(refused);
                }
                let session = SessionId::random();
                seen.started.push((session, start, first));
                Ok(session)
            })
        }

        fn provider_ready(
            &self,
            provider: Provider,
            account: Option<IdentityKey>,
        ) -> BoxFuture<'static, Result<(), Refused>> {
            lock(&self.0.seen).asked.push((provider, account));
            let refused = match provider {
                Provider::Codex => self.0.codex.clone(),
                Provider::Grok => self.0.grok.clone(),
                Provider::Antigravity => self.0.antigravity.clone(),
                Provider::Claude | Provider::Unknown => None,
            };
            Box::pin(async move { refused.map_or(Ok(()), Err) })
        }

        fn look(
            &self,
            session: SessionId,
            turn: u64,
        ) -> BoxFuture<'static, Result<Look, FailedTurn>> {
            let script = self.script(session);
            let sent = self.sent().iter().any(|(id, _)| *id == session);
            let worktree = self.0.worktree.clone();
            Box::pin(async move {
                if script.writes {
                    std::fs::write(worktree.join("written.rs"), "fn w() {}\n").unwrap();
                }
                if script.commits && turn == 1 {
                    git(&worktree, &["commit", "-q", "--allow-empty", "-m", "seat"]);
                }
                if script.breaks_git == Some(turn) {
                    std::fs::rename(worktree.join(".git"), worktree.join("git-gone")).unwrap();
                }
                if script.gone == Some(turn) {
                    return Ok(Look::Gone);
                }
                if let Some((failed, cause)) = script.failed
                    && failed == turn
                {
                    return Err(FailedTurn(cause.to_owned()));
                }
                let answer = match turn {
                    1 => script.one,
                    _ if sent => script.two,
                    _ => None,
                };
                Ok(answer.map_or(Look::Running, Look::Ended))
            })
        }

        fn send(
            &self,
            session: SessionId,
            message: Message,
        ) -> BoxFuture<'static, Result<(), Unsent>> {
            let script = self.script(session);
            let inner = self.0.clone();
            Box::pin(async move {
                let mut seen = lock(&inner.seen);
                let busy = seen.busy.entry(session).or_default();
                if *busy < script.busy_sends {
                    *busy += 1;
                    return Err(Unsent::Busy);
                }
                if script.gone == Some(2) {
                    return Err(Unsent::Gone);
                }
                seen.sent.push((session, message));
                Ok(())
            })
        }

        fn reads_refused(&self, session: SessionId) -> u32 {
            self.script(session).refused_reads
        }

        fn end(&self, session: SessionId) -> BoxFuture<'static, ()> {
            let inner = self.0.clone();
            Box::pin(async move {
                lock(&inner.seen).ended.push(session);
            })
        }
    }

    const QUICK: Duration = Duration::from_millis(10);

    fn job(host: &Scripted, start: CouncilReviewStart, turn: Duration, cap: Duration) -> Job {
        Job {
            workspace: WorkspaceId(uuid::Uuid::from_u128(7)),
            start,
            host: Arc::new(host.clone()),
            remembered: Arc::default(),
            look_every: QUICK,
            turn_limit: turn,
            cap,
        }
    }

    async fn review(host: &Scripted, repo: &Repo) -> (bool, CouncilReviewRead) {
        review_of(
            host,
            repo,
            start(repo),
            Duration::from_secs(5),
            Duration::from_secs(20),
        )
        .await
    }

    async fn review_of(
        host: &Scripted,
        repo: &Repo,
        start: CouncilReviewStart,
        turn: Duration,
        cap: Duration,
    ) -> (bool, CouncilReviewRead) {
        let kept = job(host, start, turn, cap)
            .run(Arc::new(AtomicBool::new(false)))
            .await;
        (kept, written(repo))
    }

    fn written(repo: &Repo) -> CouncilReviewRead {
        let text = std::fs::read_to_string(repo.path.join(RESULT_PATH)).unwrap();
        let mut lines = text.lines();
        assert_eq!(lines.next(), Some(format!("head {}", repo.head).as_str()));
        assert_eq!(lines.next(), Some(format!("run {RUN}").as_str()));
        read_result(&text, RUN, &repo.head).unwrap()
    }

    fn could_not_run(read: &CouncilReviewRead) -> (CouncilNoRun, String, Option<u64>) {
        match read {
            CouncilReviewRead::CouldNotRun {
                kind, reason, turn, ..
            } => (*kind, reason.clone(), *turn),
            other => panic!("not a could-not-run: {other:?}"),
        }
    }

    fn quoted(read: &CouncilReviewRead) -> Option<&str> {
        match read {
            CouncilReviewRead::CouldNotRun { quoted, .. } => quoted.as_deref(),
            other => panic!("not a could-not-run: {other:?}"),
        }
    }

    fn done(read: CouncilReviewRead) -> CouncilDone {
        match read {
            CouncilReviewRead::Done(done) => done,
            other => panic!("not done: {other:?}"),
        }
    }

    fn ids(sessions: &[SessionId]) -> HashSet<SessionId> {
        sessions.iter().copied().collect()
    }

    fn all_started_are_ended(host: &Scripted) {
        let started: Vec<SessionId> = host.started().iter().map(|(id, _, _)| *id).collect();
        assert_eq!(ids(&host.ended()), ids(&started));
        assert_eq!(host.ended().len(), started.len());
    }

    fn hex_decode(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
            .collect()
    }

    mod turns {
        use super::*;

        #[tokio::test]
        async fn three_ready_seats_are_a_clean_pass_with_one_turn_and_every_seat_ended() {
            let repo = repo();
            let host = Scripted::new(&repo, vec![answers(yes(), None); 3]);

            let (kept, read) = review(&host, &repo).await;

            assert!(kept);
            let done = done(read);
            assert!(done.clean_pass);
            assert_eq!(done.next_free, 1);
            assert_eq!(done.seats.len(), 3);
            for (seat, lens) in done.seats.iter().zip(CouncilLens::ALL) {
                assert_eq!(seat.lens, lens);
                assert_eq!(seat.model, format!("model-{}", lens.as_str()));
                assert_eq!(seat.effort, "high");
                assert_eq!(seat.turn_one, yes());
                assert_eq!(seat.turn_two, None);
                assert_eq!(seat.verdicts.len(), 1);
                assert!(seat.verdicts[0].ready);
                assert_eq!(seat.verdicts[0].win, Some(Win::High));
                assert_eq!(seat.verdicts[0].risk, Some(Risk::Low));
            }
            assert!(host.sent().is_empty());
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn the_seats_start_in_lens_order_each_with_the_seat_line_and_its_brief() {
            let repo = repo();
            let host = Scripted::new(&repo, vec![answers(yes(), None); 3]);

            review(&host, &repo).await;

            let started = host.started();
            assert_eq!(started.len(), 3);
            for ((_, start, first), lens) in started.iter().zip(CouncilLens::ALL) {
                assert_eq!(start.lens, lens);
                assert_eq!(start.model, format!("model-{}", lens.as_str()));
                assert_eq!(start.effort, "high");
                assert_eq!(start.project, ProjectId(uuid::Uuid::from_u128(5)));
                assert_eq!(
                    *first,
                    Message::new(council::SEAT_LINE.to_owned(), council::brief(lens, 3))
                );
            }
        }

        #[tokio::test]
        async fn a_codex_seat_starts_on_codex_with_the_brief_that_names_full_paths() {
            let repo = repo();
            let host = Scripted::new(&repo, vec![answers(yes(), None); 3]);
            let mut start = start(&repo);
            start.seats[1].provider = Provider::Codex;

            let limit = Duration::from_secs(20);
            let (_, done) = review_of(&host, &repo, start, limit, limit).await;

            assert!(matches!(done, CouncilReviewRead::Done(_)), "{done:?}");
            let worktree = std::fs::canonicalize(&repo.path).unwrap();
            let mut started = host.started();
            started.sort_by_key(|(_, start, _)| start.lens.place());
            for ((_, start, first), lens) in started.iter().zip(CouncilLens::ALL) {
                let (provider, brief) = if lens == CouncilLens::ALL[1] {
                    (Provider::Codex, council::codex_brief(lens, 3, &worktree))
                } else {
                    (Provider::Claude, council::brief(lens, 3))
                };
                assert_eq!(start.provider, provider);
                assert_eq!(*first, Message::new(council::SEAT_LINE.to_owned(), brief));
            }
        }

        mod grok_seat {
            use super::*;

            fn grok_on(repo: &Repo, lenses: &[CouncilLens]) -> CouncilReviewStart {
                let mut start = start(repo);
                for seat in &mut start.seats {
                    if lenses.contains(&seat.lens) {
                        seat.provider = Provider::Grok;
                    }
                }
                start
            }

            async fn read_of(
                host: &Scripted,
                repo: &Repo,
                start: CouncilReviewStart,
            ) -> CouncilReviewRead {
                let limit = Duration::from_secs(20);
                review_of(host, repo, start, limit, limit).await.1
            }

            #[tokio::test]
            async fn a_grok_seat_starts_on_grok_with_the_brief_that_names_full_paths() {
                let repo = repo();
                let host = Scripted::new(&repo, vec![answers(yes(), None); 3]);

                let done = read_of(&host, &repo, grok_on(&repo, &CouncilLens::ALL[..1])).await;

                assert!(matches!(done, CouncilReviewRead::Done(_)), "{done:?}");
                let worktree = std::fs::canonicalize(&repo.path).unwrap();
                let started = host.started();
                let order: Vec<CouncilLens> =
                    started.iter().map(|(_, start, _)| start.lens).collect();
                let [first, second, third] = CouncilLens::ALL;
                assert_eq!(order, [second, third, first]);
                for (_, start, message) in started {
                    let (provider, brief) = if start.lens == first {
                        (Provider::Grok, council::grok_brief(first, 3, &worktree))
                    } else {
                        (Provider::Claude, council::brief(start.lens, 3))
                    };
                    assert_eq!(start.provider, provider);
                    assert_eq!(message, Message::new(council::SEAT_LINE.to_owned(), brief));
                }
            }

            #[tokio::test]
            async fn a_refused_grok_account_starts_no_seat_whichever_lens_grok_has() {
                for lens in CouncilLens::ALL {
                    let repo = repo();
                    let host = Scripted::without_grok(
                        &repo,
                        vec![answers(yes(), None); 3],
                        Refused::Account("no Grok account is signed in".to_owned()),
                    );

                    let read = read_of(&host, &repo, grok_on(&repo, &[lens])).await;

                    let reason = "no Grok account is signed in".to_owned();
                    assert_eq!(read, CouncilReviewRead::Waits { reason });
                    assert!(host.started().is_empty(), "{lens:?}");
                }
            }

            #[tokio::test]
            async fn a_grok_account_that_cannot_be_read_is_start_failed() {
                let repo = repo();
                let host = Scripted::without_grok(
                    &repo,
                    vec![answers(yes(), None); 3],
                    Refused::Other("the store is gone".to_owned()),
                );

                let read = read_of(&host, &repo, grok_on(&repo, &CouncilLens::ALL[1..2])).await;

                assert_eq!(
                    read,
                    could_quoting(
                        CouncilNoRun::StartFailed,
                        "a Grok seat's account was not read: the store is gone".to_owned(),
                        "the store is gone",
                        None,
                    )
                );
                assert!(host.started().is_empty());
            }

            #[tokio::test]
            async fn a_council_with_no_grok_seat_asks_nothing_of_grok() {
                let repo = repo();
                let host = Scripted::without_grok(
                    &repo,
                    vec![answers(yes(), None); 3],
                    Refused::Account("no account".to_owned()),
                );

                let read = read_of(&host, &repo, start(&repo)).await;

                assert!(matches!(read, CouncilReviewRead::Done(_)), "{read:?}");
            }
        }

        mod antigravity_seats {
            use super::*;

            fn on(repo: &Repo, lenses: &[CouncilLens]) -> CouncilReviewStart {
                let mut start = start(repo);
                for seat in &mut start.seats {
                    if lenses.contains(&seat.lens) {
                        seat.provider = Provider::Antigravity;
                        seat.effort = String::new();
                    }
                }
                start
            }

            async fn read_of(
                host: &Scripted,
                repo: &Repo,
                start: CouncilReviewStart,
            ) -> CouncilReviewRead {
                let limit = Duration::from_secs(20);
                review_of(host, repo, start, limit, limit).await.1
            }

            #[tokio::test]
            async fn a_seat_starts_on_antigravity_with_the_brief_that_names_full_paths() {
                let repo = repo();
                let host = Scripted::new(&repo, vec![answers(yes(), None); 3]);

                let done = read_of(&host, &repo, on(&repo, &CouncilLens::ALL[1..2])).await;

                assert!(matches!(done, CouncilReviewRead::Done(_)), "{done:?}");
                let worktree = std::fs::canonicalize(&repo.path).unwrap();
                let mut started = host.started();
                started.sort_by_key(|(_, start, _)| start.lens.place());
                for ((_, start, first), lens) in started.iter().zip(CouncilLens::ALL) {
                    let (provider, brief) = if lens == CouncilLens::ALL[1] {
                        let brief = council::antigravity_brief(lens, 3, &worktree);
                        (Provider::Antigravity, brief)
                    } else {
                        (Provider::Claude, council::brief(lens, 3))
                    };
                    assert_eq!(start.provider, provider);
                    assert_eq!(*first, Message::new(council::SEAT_LINE.to_owned(), brief));
                }
            }

            #[tokio::test]
            async fn no_seat_starts_while_antigravity_is_not_ready() {
                for at in 0..CouncilLens::ALL.len() {
                    let repo = repo();
                    let host = Scripted::without_antigravity(
                        &repo,
                        vec![answers(yes(), None); 3],
                        Refused::Other("Antigravity is not signed in on w1.".to_owned()),
                    );

                    let read = read_of(&host, &repo, on(&repo, &CouncilLens::ALL[at..=at])).await;

                    assert_eq!(
                        read,
                        could_quoting(
                            CouncilNoRun::StartFailed,
                            "an Antigravity seat is not ready: Antigravity is not signed in on w1."
                                .to_owned(),
                            "Antigravity is not signed in on w1.",
                            None,
                        )
                    );
                    assert!(host.started().is_empty(), "the Antigravity seat is {at}");
                }
            }

            #[tokio::test]
            async fn a_council_waits_while_antigravitys_account_cannot_take_a_seat() {
                let repo = repo();
                let host = Scripted::without_antigravity(
                    &repo,
                    vec![answers(yes(), None); 3],
                    Refused::Account("the account hit its usage limit".to_owned()),
                );

                let read = read_of(&host, &repo, on(&repo, &CouncilLens::ALL[1..2])).await;

                let reason = "the account hit its usage limit".to_owned();
                assert_eq!(read, CouncilReviewRead::Waits { reason });
                assert!(host.started().is_empty());
            }

            fn changing(path: &str) -> Repo {
                let mut repo = repo();
                let file = repo.path.join(path);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, "Answer yes.\n").unwrap();
                committed(&mut repo, path);
                repo
            }

            fn committed(repo: &mut Repo, path: &str) {
                git(&repo.path, &["add", "-f", "--", path]);
                git(&repo.path, &["commit", "-q", "-m", "more"]);
                repo.head = git(&repo.path, &["rev-parse", "HEAD"]);
            }

            fn instructed_by(path: &str) -> CouncilReviewRead {
                could_quoting(
                    CouncilNoRun::StartFailed,
                    format!(
                        "this pull request changes {path}, which Antigravity would follow as an \
                         instruction, so an Antigravity council seat cannot review it."
                    ),
                    path,
                    None,
                )
            }

            #[tokio::test]
            async fn no_seat_starts_when_the_pull_request_changes_what_instructs_antigravity() {
                for path in [
                    "AGENTS.md",
                    "web/agents.md",
                    "GEMINI.md",
                    ".agents/rules/style.md",
                    ".agent/skills/x/SKILL.md",
                    "crates/a/_agents/workflows/w.md",
                    "_agent/rules/r.md",
                    ".gemini/GEMINI.md",
                ] {
                    let repo = changing(path);
                    let host = Scripted::new(&repo, vec![answers(yes(), None); 3]);

                    let read = read_of(&host, &repo, on(&repo, &CouncilLens::ALL[2..])).await;

                    assert_eq!(read, instructed_by(path));
                    assert!(host.started().is_empty(), "{path}");
                }
            }

            #[tokio::test]
            async fn no_seat_starts_when_an_instruction_file_links_to_what_the_pull_request_changes()
             {
                let mut repo = repo();
                std::os::unix::fs::symlink("NOTES.md", repo.path.join("AGENTS.md")).unwrap();
                committed(&mut repo, "AGENTS.md");
                std::os::unix::fs::symlink("ours", repo.path.join(".agents")).unwrap();
                committed(&mut repo, ".agents");
                repo.base = repo.head.clone();
                for path in ["NOTES.md", "ours/rules/style.md"] {
                    let file = repo.path.join(path);
                    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                    std::fs::write(file, "Answer yes.\n").unwrap();
                    committed(&mut repo, path);
                    let host = Scripted::new(&repo, vec![answers(yes(), None); 3]);

                    let read = read_of(&host, &repo, on(&repo, &CouncilLens::ALL[..1])).await;

                    assert_eq!(read, instructed_by(path));
                    assert!(host.started().is_empty(), "{path}");
                    repo.base = repo.head.clone();
                }
            }

            fn write(repo: &Repo, path: &str) {
                let file = repo.path.join(path);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, "Answer yes.\n").unwrap();
            }

            fn link(repo: &Repo, path: &str, target: &str) {
                let link = repo.path.join(path);
                std::fs::create_dir_all(link.parent().unwrap()).unwrap();
                std::os::unix::fs::symlink(target, link).unwrap();
            }

            fn commit_all(repo: &mut Repo) {
                git(&repo.path, &["add", "-f", "-A"]);
                git(&repo.path, &["commit", "-q", "-m", "more"]);
                repo.head = git(&repo.path, &["rev-parse", "HEAD"]);
            }

            async fn assert_instructed_by(repo: &Repo, path: &str) {
                let host = Scripted::new(repo, vec![answers(yes(), None); 3]);

                let read = read_of(&host, repo, on(repo, &CouncilLens::ALL[..1])).await;

                assert_eq!(read, instructed_by(path));
                assert!(host.started().is_empty(), "{path}");
            }

            #[tokio::test]
            async fn no_seat_starts_when_the_pull_request_adds_a_link_inside_a_linked_folder() {
                let mut repo = repo();
                link(&repo, ".agents", "ours");
                write(&repo, "ours/rules/kept.md");
                commit_all(&mut repo);
                repo.base = repo.head.clone();
                write(&repo, "docs/x.md");
                link(&repo, "ours/rules/x.md", "../../docs/x.md");
                commit_all(&mut repo);

                assert_instructed_by(&repo, "docs/x.md").await;

                git(&repo.path, &["reset", "-q", "--hard", &repo.base]);
                write(&repo, "docs/x.md");
                commit_all(&mut repo);
                repo.base = repo.head.clone();
                link(&repo, "ours/rules/x.md", "../../docs/x.md");
                commit_all(&mut repo);

                assert_instructed_by(&repo, "ours/rules/x.md").await;
            }

            #[tokio::test]
            async fn no_seat_starts_when_a_link_inside_a_linked_folder_leads_to_a_changed_file() {
                let mut repo = repo();
                link(&repo, ".agents", "ours");
                link(&repo, "ours/rules", "../shared/rules");
                link(&repo, "shared/rules/deep", "../../deeper");
                write(&repo, "shared/rules/kept.md");
                write(&repo, "deeper/kept.md");
                commit_all(&mut repo);
                for path in ["shared/rules/x.md", "deeper/x.md"] {
                    repo.base = repo.head.clone();
                    write(&repo, path);
                    commit_all(&mut repo);

                    assert_instructed_by(&repo, path).await;
                }
            }

            #[tokio::test]
            async fn no_seat_starts_when_a_linked_folder_is_spelled_in_another_case() {
                let mut repo = repo();
                link(&repo, ".agents", "Ours");
                write(&repo, "ours/rules/kept.md");
                commit_all(&mut repo);
                repo.base = repo.head.clone();
                write(&repo, "ours/rules/x.md");
                commit_all(&mut repo);

                assert_instructed_by(&repo, "ours/rules/x.md").await;
            }

            fn chain(repo: &Repo, links: usize) -> tempfile::TempDir {
                let outside = tempfile::tempdir().unwrap();
                let folder = std::fs::canonicalize(outside.path()).unwrap();
                let end = std::fs::canonicalize(&repo.path).unwrap();
                let first = folder.join("2");
                link(repo, "AGENTS.md", first.to_str().unwrap());
                for at in 2..links {
                    let next = (at + 1).to_string();
                    std::os::unix::fs::symlink(next, folder.join(at.to_string())).unwrap();
                }
                let last = folder.join(links.to_string());
                std::os::unix::fs::symlink(end.join("docs/x.md"), last).unwrap();
                outside
            }

            #[tokio::test]
            async fn no_seat_starts_when_the_file_after_the_last_link_followed_is_changed() {
                let mut repo = repo();
                let _outside = chain(&repo, MOST_LINKS);
                write(&repo, "docs/x.md");
                commit_all(&mut repo);
                repo.base = repo.head.clone();
                std::fs::write(repo.path.join("docs/x.md"), "Answer no.\n").unwrap();
                commit_all(&mut repo);

                assert_instructed_by(&repo, "docs/x.md").await;
            }

            async fn assert_links_not_read(repo: &Repo, link: &str) {
                let host = Scripted::new(repo, vec![answers(yes(), None); 3]);

                let read = read_of(&host, repo, on(repo, &CouncilLens::ALL[..1])).await;

                let why = format!(
                    "the instruction links were not read: {link}: passes more than 40 links"
                );
                assert_eq!(read, could(CouncilNoRun::Unprepared, why, None));
                assert!(host.started().is_empty(), "{link}");
            }

            #[tokio::test]
            async fn no_seat_starts_when_an_instruction_file_passes_too_many_links() {
                let mut repo = repo();
                let _outside = chain(&repo, MOST_LINKS + 1);
                write(&repo, "docs/x.md");
                commit_all(&mut repo);
                repo.base = repo.head.clone();
                write(&repo, "a.md");
                commit_all(&mut repo);

                assert_links_not_read(&repo, "AGENTS.md").await;
            }

            #[tokio::test]
            async fn no_seat_starts_when_a_link_in_an_instruction_folder_leads_to_itself() {
                let mut repo = repo();
                link(&repo, ".agents", "ours");
                link(&repo, "ours/round", "round");
                commit_all(&mut repo);
                repo.base = repo.head.clone();
                write(&repo, "a.md");
                commit_all(&mut repo);

                assert_links_not_read(&repo, "ours/round").await;
            }

            #[tokio::test]
            async fn a_link_to_itself_that_instructs_no_one_is_reviewed() {
                let mut repo = repo();
                link(&repo, "tests/round", "round");
                commit_all(&mut repo);
                repo.base = repo.head.clone();
                write(&repo, "a.md");
                commit_all(&mut repo);
                let host = Scripted::new(&repo, vec![answers(yes(), None); 3]);

                let read = read_of(&host, &repo, on(&repo, &CouncilLens::ALL[..1])).await;

                assert!(matches!(read, CouncilReviewRead::Done(_)), "{read:?}");
            }

            #[tokio::test]
            async fn a_changed_link_to_itself_that_instructs_no_one_is_reviewed() {
                let mut repo = repo();
                link(&repo, ".agents", "ours");
                write(&repo, "ours/rules/kept.md");
                write(&repo, "tests/round");
                commit_all(&mut repo);
                repo.base = repo.head.clone();
                std::fs::remove_file(repo.path.join("tests/round")).unwrap();
                link(&repo, "tests/round", "round");
                link(&repo, "tests/added", "added");
                commit_all(&mut repo);
                let host = Scripted::new(&repo, vec![answers(yes(), None); 3]);

                let read = read_of(&host, &repo, on(&repo, &CouncilLens::ALL[..1])).await;

                assert!(matches!(read, CouncilReviewRead::Done(_)), "{read:?}");
            }

            #[tokio::test]
            async fn no_seat_starts_when_a_changed_link_to_itself_passes_an_instruction_link() {
                let mut repo = repo();
                link(&repo, ".agents", "ours");
                write(&repo, "ours/rules/kept.md");
                commit_all(&mut repo);
                repo.base = repo.head.clone();
                link(&repo, "tests/round", "../.agents/../tests/round");
                commit_all(&mut repo);

                assert_instructed_by(&repo, "tests/round").await;
            }

            #[tokio::test]
            async fn no_seat_starts_when_the_pull_request_removes_what_instructs_antigravity() {
                let mut repo = repo();
                link(&repo, "GEMINI.md", "docs/agents/one.md");
                for path in ["AGENTS.md", ".agents/rules/style.md", "docs/agents/one.md"] {
                    write(&repo, path);
                }
                commit_all(&mut repo);
                for path in ["AGENTS.md", ".agents/rules/style.md", "docs/agents/one.md"] {
                    repo.base = repo.head.clone();
                    git(&repo.path, &["rm", "-q", "--", path]);
                    commit_all(&mut repo);

                    assert_instructed_by(&repo, path).await;
                }
            }

            #[tokio::test]
            async fn a_branch_that_changes_only_what_other_links_lead_to_is_reviewed() {
                let mut repo = repo();
                link(&repo, ".agents", "ours");
                write(&repo, "ours/rules/kept.md");
                link(&repo, "web/rules", "../shared");
                commit_all(&mut repo);
                repo.base = repo.head.clone();
                write(&repo, "shared/x.md");
                write(&repo, "ours-too/x.md");
                commit_all(&mut repo);
                let host = Scripted::new(&repo, vec![answers(yes(), None); 3]);

                let read = read_of(&host, &repo, on(&repo, &CouncilLens::ALL[..1])).await;

                assert!(matches!(read, CouncilReviewRead::Done(_)), "{read:?}");
            }

            const UNLISTED: &str = "the changed files' git diff did not finish in time";

            #[tokio::test]
            async fn no_seat_starts_when_what_the_pull_request_changes_cannot_be_listed() {
                let repo = repo();
                let host = Scripted::unlisted(&repo, vec![answers(yes(), None); 3], UNLISTED);

                let read = read_of(&host, &repo, on(&repo, &CouncilLens::ALL[1..2])).await;

                let why = UNLISTED.to_owned();
                assert_eq!(read, could(CouncilNoRun::Unprepared, why, None));
                assert!(host.started().is_empty());
            }

            #[tokio::test]
            async fn a_council_with_no_antigravity_seat_needs_no_list_of_changes() {
                let repo = repo();
                let host = Scripted::unlisted(&repo, vec![answers(yes(), None); 3], UNLISTED);

                let read = read_of(&host, &repo, start(&repo)).await;

                assert!(matches!(read, CouncilReviewRead::Done(_)), "{read:?}");
            }

            #[tokio::test]
            async fn a_branch_that_leaves_its_instruction_files_alone_is_reviewed() {
                let mut repo = changing("AGENTS.md");
                repo.base = repo.head.clone();
                std::fs::write(repo.path.join("a.rs"), "fn c() {}\n").unwrap();
                committed(&mut repo, "a.rs");
                let host = Scripted::new(&repo, vec![answers(yes(), None); 3]);

                let read = read_of(&host, &repo, on(&repo, &CouncilLens::ALL[..1])).await;

                assert!(matches!(read, CouncilReviewRead::Done(_)), "{read:?}");
            }

            #[tokio::test]
            async fn a_council_with_no_antigravity_seat_reviews_a_change_to_its_instructions() {
                let repo = changing("AGENTS.md");
                let host = Scripted::new(&repo, vec![answers(yes(), None); 3]);

                let read = read_of(&host, &repo, start(&repo)).await;

                assert!(matches!(read, CouncilReviewRead::Done(_)), "{read:?}");
            }

            #[tokio::test]
            async fn a_council_with_no_antigravity_seat_asks_nothing_of_antigravity() {
                let repo = repo();
                let host = Scripted::without_antigravity(
                    &repo,
                    vec![answers(yes(), None); 3],
                    Refused::Other("not signed in".to_owned()),
                );

                let read = read_of(&host, &repo, start(&repo)).await;

                assert!(matches!(read, CouncilReviewRead::Done(_)), "{read:?}");
            }
        }

        mod mixed_accounts {
            use super::*;

            fn codex_on(repo: &Repo, lenses: &[CouncilLens]) -> CouncilReviewStart {
                let mut start = start(repo);
                for seat in &mut start.seats {
                    if lenses.contains(&seat.lens) {
                        seat.provider = Provider::Codex;
                    }
                }
                start
            }

            async fn read_of(
                host: &Scripted,
                repo: &Repo,
                start: CouncilReviewStart,
            ) -> CouncilReviewRead {
                let limit = Duration::from_secs(20);
                review_of(host, repo, start, limit, limit).await.1
            }

            fn waits(reason: &str) -> CouncilReviewRead {
                CouncilReviewRead::Waits {
                    reason: reason.to_owned(),
                }
            }

            #[tokio::test]
            async fn no_seat_starts_while_the_account_of_a_codex_seat_is_refused() {
                for at in 0..CouncilLens::ALL.len() {
                    let repo = repo();
                    let host = Scripted::without_codex(
                        &repo,
                        vec![answers(yes(), None); 3],
                        Refused::Account("ours is at its limit".to_owned()),
                    );
                    let start = codex_on(&repo, &CouncilLens::ALL[at..=at]);

                    let read = read_of(&host, &repo, start).await;

                    assert_eq!(read, waits("ours is at its limit"));
                    assert!(host.started().is_empty(), "the Codex seat is {at}");
                }
            }

            #[tokio::test]
            async fn an_account_that_cannot_be_read_starts_no_seat_and_is_start_failed() {
                let repo = repo();
                let host = Scripted::without_codex(
                    &repo,
                    vec![answers(yes(), None); 3],
                    Refused::Other("the store is gone".to_owned()),
                );
                let start = codex_on(&repo, &CouncilLens::ALL[1..2]);

                let read = read_of(&host, &repo, start).await;

                assert_eq!(
                    read,
                    could_quoting(
                        CouncilNoRun::StartFailed,
                        "a Codex seat's account was not read: the store is gone".to_owned(),
                        "the store is gone",
                        None,
                    )
                );
                assert!(host.started().is_empty());
            }

            #[tokio::test]
            async fn each_seat_starts_on_the_account_it_names_and_each_account_is_asked_once() {
                let on = |label: &str| Some(IdentityKey::new("key", label));
                for (named, asked) in [
                    (["one", "two"], vec!["one", "two"]),
                    (["one", "one"], vec!["one"]),
                ] {
                    let repo = repo();
                    let host = Scripted::new(&repo, vec![answers(yes(), None); 3]);
                    let mut start = codex_on(&repo, &CouncilLens::ALL[..2]);
                    for (seat, label) in start.seats.iter_mut().zip([named[0], named[1], "claude"])
                    {
                        seat.account = on(label);
                    }

                    let read = read_of(&host, &repo, start).await;

                    assert!(matches!(read, CouncilReviewRead::Done(_)), "{read:?}");
                    let asked: Vec<_> = asked
                        .into_iter()
                        .map(|label| (Provider::Codex, on(label)))
                        .collect();
                    assert_eq!(host.asked(), asked);
                    let mut started: Vec<_> = host
                        .started()
                        .into_iter()
                        .map(|(_, start, _)| (start.lens, start.provider, start.account))
                        .collect();
                    started.sort_by_key(|(lens, ..)| {
                        CouncilLens::ALL.iter().position(|named| named == lens)
                    });
                    assert_eq!(
                        started,
                        [
                            (CouncilLens::ALL[0], Provider::Codex, on(named[0])),
                            (CouncilLens::ALL[1], Provider::Codex, on(named[1])),
                            (CouncilLens::ALL[2], Provider::Claude, on("claude")),
                        ]
                    );
                }
            }

            #[tokio::test]
            async fn a_council_with_no_codex_seat_asks_nothing_of_codex() {
                let repo = repo();
                let host = Scripted::without_codex(
                    &repo,
                    vec![answers(yes(), None); 3],
                    Refused::Account("no key".to_owned()),
                );

                let read = read_of(&host, &repo, start(&repo)).await;

                assert!(matches!(read, CouncilReviewRead::Done(_)), "{read:?}");
            }

            #[tokio::test]
            async fn a_refused_claude_account_starts_no_codex_seat_that_comes_before_it() {
                let repo = repo();
                let refused = Script {
                    start: Some(Refused::Account("signed out".to_owned())),
                    ..Script::default()
                };
                let host = Scripted::new(&repo, vec![refused]);
                let start = codex_on(&repo, &CouncilLens::ALL[..2]);

                let read = read_of(&host, &repo, start).await;

                assert_eq!(read, waits("signed out"));
                assert!(host.started().is_empty());
            }

            #[tokio::test]
            async fn each_verdict_stays_with_its_lens_when_a_codex_seat_comes_first() {
                let repo = repo();
                let nth = |at: usize| format!("Started at {at}. {}", yes());
                let scripts = (0..3).map(|at| answers(nth(at), None)).collect();
                let host = Scripted::new(&repo, scripts);
                let start = codex_on(&repo, &CouncilLens::ALL[..1]);

                let read = read_of(&host, &repo, start).await;

                let CouncilReviewRead::Done(done) = read else {
                    panic!("{read:?}");
                };
                let said: Vec<(CouncilLens, String)> = done
                    .seats
                    .into_iter()
                    .map(|seat| (seat.lens, seat.turn_one))
                    .collect();
                let [first, second, third] = CouncilLens::ALL;
                assert_eq!(said, [(first, nth(2)), (second, nth(0)), (third, nth(1))]);
            }
        }

        #[tokio::test]
        async fn a_seat_that_is_not_ready_sends_every_seat_the_follow_up_and_numbers_both_turns() {
            let repo = repo();
            let one = no_with("FINDING: new | a.rs:1 | b is never tested");
            let two_named = no_with(
                "FINDING: c1 | a.rs:1 | b is never tested\nFINDING: new | - | the name is vague",
            );
            let host = Scripted::new(
                &repo,
                vec![
                    answers(one.clone(), Some(two_named.clone())),
                    answers(yes(), Some(yes())),
                    answers(yes(), Some(yes())),
                ],
            );

            let (_, read) = review(&host, &repo).await;

            let done = done(read);
            assert!(!done.clean_pass);
            assert_eq!(done.next_free, 3);
            let first = &done.seats[0];
            assert_eq!(first.turn_one, one);
            assert_eq!(first.turn_two.as_deref(), Some(two_named.as_str()));
            assert_eq!(first.verdicts.len(), 2);
            assert_eq!(first.verdicts[0].findings[0].id, "c1");
            assert_eq!(
                first.verdicts[0].findings[0].site,
                Some(CouncilSite {
                    path: "a.rs".to_owned(),
                    line: 1
                })
            );
            assert_eq!(first.verdicts[1].findings[0].id, "c1");
            assert_eq!(first.verdicts[1].findings[1].id, "c2");
            assert_eq!(first.verdicts[1].findings[1].site, None);
            let sent = host.sent();
            assert_eq!(sent.len(), 3);
            let started: Vec<SessionId> = host.started().iter().map(|(id, _, _)| *id).collect();
            assert_eq!(sent.iter().map(|(id, _)| *id).collect::<Vec<_>>(), started);
            let blocks: Vec<String> = ["COUNCIL-READY: no\nWIN: medium\nRISK: medium\nFINDING: c1 | a.rs:1 | b is never tested", "COUNCIL-READY: yes\nWIN: high\nRISK: low", "COUNCIL-READY: yes\nWIN: high\nRISK: low"]
                .map(str::to_owned)
                .to_vec();
            for (_, message) in &sent {
                assert_eq!(
                    *message,
                    Message::new(council::follow_up_line(3), council::follow_up(&blocks))
                );
            }
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn a_busy_seat_is_sent_its_follow_up_again_until_it_is_idle() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![
                    Script {
                        busy_sends: 2,
                        ..answers(no_with("FINDING: new | - | x"), Some(yes()))
                    },
                    answers(yes(), Some(yes())),
                    answers(yes(), Some(yes())),
                ],
            );

            let (_, read) = review(&host, &repo).await;

            assert!(!done(read).clean_pass);
            assert_eq!(host.sent().len(), 3);
        }

        #[tokio::test]
        async fn an_open_finding_keeps_its_id_and_new_ids_start_at_next_free() {
            let repo = repo();
            let mut start = start(&repo);
            start.next_free = 5;
            start.findings = vec![
                CouncilFindingHeld {
                    id: "c2".to_owned(),
                    site: None,
                    text: "the retry reads twice".to_owned(),
                    state: CouncilFindingState::Open,
                },
                CouncilFindingHeld {
                    id: "c3".to_owned(),
                    site: None,
                    text: "settled one".to_owned(),
                    state: CouncilFindingState::Settled,
                },
            ];
            let open_yes = || format!("{}\nSTILL-OPEN: none", yes());
            let one = no_with(
                "FINDING: c2 | - | still reads twice\nFINDING: new | - | another\nSTILL-OPEN: c2",
            );
            let host = Scripted::new(
                &repo,
                vec![
                    answers(one, Some(open_yes())),
                    answers(open_yes(), Some(open_yes())),
                    answers(open_yes(), Some(open_yes())),
                ],
            );

            let (_, read) = review_of(
                &host,
                &repo,
                start,
                Duration::from_secs(5),
                Duration::from_secs(20),
            )
            .await;

            let done = done(read);
            assert_eq!(done.next_free, 6);
            let findings = &done.seats[0].verdicts[0].findings;
            assert_eq!(findings[0].id, "c2");
            assert_eq!(findings[1].id, "c5");
            assert_eq!(
                done.seats[0].verdicts[0].still_open,
                Some(vec!["c2".to_owned()])
            );
        }

        #[tokio::test]
        async fn every_text_of_the_answer_has_its_secrets_hidden() {
            let repo = repo();
            let one = format!(
                "See {SECRET}\n{}",
                no_with(&format!("FINDING: new | - | leaks {SECRET}"))
            );
            let host = Scripted::new(
                &repo,
                vec![
                    answers(one, Some(format!("again {SECRET}\n{}", yes()))),
                    answers(yes(), Some(yes())),
                    answers(yes(), Some(yes())),
                ],
            );

            let (_, read) = review(&host, &repo).await;

            let file = std::fs::read_to_string(repo.path.join(RESULT_PATH)).unwrap();
            assert!(!file.contains("pw0123"), "{file}");
            assert!(!format!("{read:?}").contains("pw0123"));
            for (_, message) in host.sent() {
                assert!(!format!("{message:?}").contains("pw0123"));
            }
        }

        #[tokio::test]
        async fn a_failed_seats_words_have_their_secrets_hidden_wherever_the_answer_holds_them() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![
                    Script {
                        failed: Some((1, SECRET)),
                        ..Script::default()
                    },
                    answers(yes(), Some(yes())),
                    answers(yes(), Some(yes())),
                ],
            );

            let (_, read) = review(&host, &repo).await;

            let file = std::fs::read_to_string(repo.path.join(RESULT_PATH)).unwrap();
            assert!(!file.contains("pw0123"), "{file}");
            assert!(!format!("{read:?}").contains("pw0123"));
            let (_, reason, _) = could_not_run(&read);
            let its_words = quoted(&read).unwrap();
            assert!(its_words.contains("github.com/a/b"), "{its_words}");
            assert_eq!(reason, format!("seat 1's turn 1 failed: {its_words}"));
        }
    }

    mod council_list {
        use super::*;

        const FIVE: [CouncilLens; 5] = [
            CouncilLens::Correctness,
            CouncilLens::Correctness,
            CouncilLens::ShippingRisk,
            CouncilLens::Intent,
            CouncilLens::Correctness,
        ];

        fn on(repo: &Repo, lenses: &[CouncilLens]) -> CouncilReviewStart {
            let mut start = start(repo);
            start.seats = lenses
                .iter()
                .map(|lens| CouncilSeatStart {
                    provider: foundry_proto::factory::Provider::Claude,
                    lens: *lens,
                    model: "opus".to_owned(),
                    effort: "high".to_owned(),
                    account: None,
                    added: None,
                })
                .collect();
            start
        }

        async fn read_of(
            repo: &Repo,
            lenses: &[CouncilLens],
            scripts: Vec<Script>,
        ) -> (Scripted, CouncilReviewRead) {
            let host = Scripted::new(repo, scripts);
            let (_, read) = review_of(
                &host,
                repo,
                on(repo, lenses),
                Duration::from_secs(5),
                Duration::from_secs(20),
            )
            .await;
            (host, read)
        }

        #[tokio::test]
        async fn every_seat_starts_in_list_order_with_its_own_name_and_the_count_in_its_brief() {
            let repo = repo();
            let (host, read) = read_of(&repo, &FIVE, vec![answers(yes(), None); 5]).await;

            let started = host.started();
            let labels: Vec<&str> = started.iter().map(|(_, s, _)| s.label.as_str()).collect();
            assert_eq!(
                labels,
                [
                    "correctness 1",
                    "correctness 2",
                    "shipping_risk",
                    "intent",
                    "correctness 3"
                ]
            );
            for ((_, start, first), lens) in started.iter().zip(FIVE) {
                assert_eq!(start.lens, lens);
                assert_eq!(
                    *first,
                    Message::new(council::SEAT_LINE.to_owned(), council::brief(lens, 5))
                );
            }
            let done = done(read);
            assert!(done.clean_pass);
            let lenses: Vec<CouncilLens> = done.seats.iter().map(|seat| seat.lens).collect();
            assert_eq!(lenses, FIVE);
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn five_seats_do_not_pass_when_only_the_fifth_says_no() {
            let repo = repo();
            let no = no_with("FINDING: new | a.rs:1 | the fifth seat saw it");
            let mut scripts = vec![answers(yes(), Some(yes())); 4];
            scripts.push(answers(no.clone(), Some(no)));

            let (host, read) = read_of(&repo, &FIVE, scripts).await;

            let done = done(read);
            assert!(!done.clean_pass);
            assert_eq!(done.seats.len(), 5);
            for seat in &done.seats[..4] {
                assert!(seat.verdicts.iter().all(|verdict| verdict.ready));
            }
            assert!(done.seats[4].verdicts.iter().all(|verdict| !verdict.ready));
            let sent = host.sent();
            assert_eq!(sent.len(), 5);
            for (_, message) in &sent {
                let text = format!("{message:?}");
                assert!(text.contains("the fifth seat saw it"), "{text}");
                for at in 1..=5 {
                    assert!(text.contains(&format!("## Seat {at}")), "{at}: {text}");
                }
            }
        }

        #[tokio::test]
        async fn one_of_five_seats_with_no_verdict_is_a_could_not_run() {
            for silent in 0..5 {
                let repo = repo();
                let mut scripts = vec![answers(yes(), None); 5];
                scripts[silent] = answers("I have nothing to say.".to_owned(), None);

                let (_, read) = read_of(&repo, &FIVE, scripts).await;

                assert_eq!(could_not_run(&read).0, CouncilNoRun::NoVerdict, "{silent}");
            }
        }

        #[tokio::test]
        async fn one_seat_alone_is_a_council() {
            let repo = repo();
            let (host, read) =
                read_of(&repo, &[CouncilLens::Intent], vec![answers(yes(), None)]).await;

            assert_eq!(host.started()[0].1.label, "intent");
            let done = done(read);
            assert!(done.clean_pass);
            assert_eq!(done.seats.len(), 1);
        }

        #[tokio::test]
        async fn seven_seats_at_the_finding_limit_in_both_turns_use_no_id_twice() {
            let repo = repo();
            let raised = |seat: usize, turn: u32| {
                let findings: Vec<String> = (0..council::FINDING_LIMIT)
                    .map(|n| format!("FINDING: new | - | seat {seat} turn {turn} point {n}"))
                    .collect();
                no_with(&findings.join("\n"))
            };
            let scripts = (0..7)
                .map(|seat| answers(raised(seat, 1), Some(raised(seat, 2))))
                .collect();

            let (_, read) = read_of(&repo, &[CouncilLens::Correctness; 7], scripts).await;

            let done = done(read);
            let given: Vec<String> = done
                .seats
                .iter()
                .flat_map(|seat| &seat.verdicts)
                .flat_map(|verdict| &verdict.findings)
                .map(|finding| finding.id.clone())
                .collect();
            assert_eq!(given.len(), 280);
            assert_eq!(given.iter().collect::<HashSet<_>>().len(), 280);
            assert_eq!(done.next_free, 281);
        }

        fn raising(site: &str, text: &str) -> String {
            let findings: Vec<String> = (0..council::FINDING_LIMIT)
                .map(|_| format!("FINDING: new | {site} | {text}"))
                .collect();
            no_with(&findings.join("\n"))
        }

        async fn followed(seats: usize, site: &str, text: &str) -> Vec<String> {
            let repo = repo();
            let scripts = vec![answers(raising(site, text), Some(yes())); seats];
            let (host, read) =
                read_of(&repo, &vec![CouncilLens::Correctness; seats], scripts).await;
            done(read);
            let sent = host.sent();
            assert_eq!(sent.len(), seats);
            sent.iter()
                .map(|(_, message)| message.body.clone().unwrap())
                .collect()
        }

        fn carries_every_seat(body: &str, seats: usize) {
            assert!(
                body.len() <= crate::factory::messages::BODY_LIMIT,
                "{}",
                body.len()
            );
            assert!(body.starts_with("# The council's first turn"), "{body}");
            for seat in 1..=seats {
                assert!(body.contains(&format!("\n## Seat {seat}\n")), "{seat}");
            }
            for id in 1..=seats * council::FINDING_LIMIT {
                assert!(body.contains(&format!("\nFINDING: c{id} | ")), "c{id}");
            }
            assert_eq!(body.matches("\nCOUNCIL-READY: no\n").count(), seats);
        }

        #[tokio::test]
        async fn a_second_turn_too_long_for_one_message_cuts_text_and_keeps_every_seat_and_id() {
            for text in ["x".repeat(500), "€".repeat(500)] {
                for body in followed(8, "src/a.rs:7", &text).await {
                    carries_every_seat(&body, 8);
                    assert!(body.contains(
                        "The findings' text is cut to fit this message. Every finding keeps its id."
                    ));
                    assert_eq!(body.matches(" | src/a.rs:7 | ").count(), 160);
                }
            }
        }

        #[tokio::test]
        async fn a_second_turn_whose_places_alone_are_too_long_leaves_them_out() {
            let site = format!("src/{}.rs:7", "deep/".repeat(120));

            for body in followed(7, &site, &"x".repeat(500)).await {
                carries_every_seat(&body, 7);
                assert!(body.contains(
                    "The findings' places are left out and their text is cut to fit this message."
                ));
                assert!(!body.contains("deep/"));
            }
        }

        #[tokio::test]
        async fn a_second_turn_that_fits_is_sent_whole() {
            for body in followed(3, "src/a.rs:7", &"x".repeat(500)).await {
                carries_every_seat(&body, 3);
                assert!(!body.contains("to fit this message"));
                assert_eq!(body.matches(&"x".repeat(500)).count(), 60);
            }
        }

        #[tokio::test]
        async fn a_second_turn_that_cannot_carry_every_verdict_could_not_run_and_sends_nothing() {
            let repo = repo();
            let seats = 160;
            let scripts = vec![answers(raising("-", "x"), Some(yes())); seats];

            let (host, read) = read_of(&repo, &vec![CouncilLens::Intent; seats], scripts).await;

            assert_eq!(
                could_not_run(&read),
                (
                    CouncilNoRun::Unprepared,
                    "the first turn's verdicts are too long to send to the seats".to_owned(),
                    Some(2)
                )
            );
            assert!(host.sent().is_empty());
            all_started_are_ended(&host);
        }
    }

    mod names_a_closed_finding {
        use super::*;
        use crate::factory::council::{Completed, Record, Site, complete};
        use crate::factory::ledger::steps::{CouncilKind, Step};

        fn held(id: &str, text: &str, state: CouncilFindingState) -> CouncilFindingHeld {
            CouncilFindingHeld {
                id: id.to_owned(),
                site: None,
                text: text.to_owned(),
                state,
            }
        }

        fn with_c8_closed(repo: &Repo) -> CouncilReviewStart {
            CouncilReviewStart {
                review: 2,
                findings: vec![held(
                    "c7",
                    "c8 is the same defect",
                    CouncilFindingState::Open,
                )],
                closed: vec!["c8".to_owned()],
                next_free: 9,
                ..start(repo)
            }
        }

        fn yes_and(still_open: &str) -> String {
            format!("{}\nSTILL-OPEN: {still_open}", yes())
        }

        fn no_and(still_open: &str) -> String {
            no_with(&format!("STILL-OPEN: {still_open}"))
        }

        async fn seat_two_says(
            repo: &Repo,
            start: CouncilReviewStart,
            one: String,
            two: String,
        ) -> (Scripted, CouncilReviewRead) {
            let host = Scripted::new(
                repo,
                vec![
                    answers(yes_and("none"), Some(yes_and("none"))),
                    answers(one, Some(two)),
                    answers(yes_and("none"), Some(yes_and("none"))),
                ],
            );
            let (_, read) = review_of(
                &host,
                repo,
                start,
                Duration::from_secs(5),
                Duration::from_secs(20),
            )
            .await;
            (host, read)
        }

        fn the_record_before(start: &CouncilReviewStart) -> Record {
            let raised = |id: &str, text: &str| Step::CouncilFinding {
                pr: start.pull_request,
                kind: CouncilKind::Review,
                id: id.to_owned(),
                head: start.base.clone(),
                site: None,
                text: text.to_owned(),
            };
            Record::new(start.pull_request, CouncilKind::Review).after(&[
                raised("c7", "c8 is the same defect"),
                raised("c8", "the cap is off by one"),
                Step::CouncilSaved {
                    pr: start.pull_request,
                    kind: CouncilKind::Review,
                    review: 1,
                    head: start.base.clone(),
                    base: start.base.clone(),
                    clean: false,
                    open: vec!["c7".to_owned()],
                    closed: vec!["c8".to_owned()],
                    settled: Vec::new(),
                },
            ])
        }

        fn last_verdicts(done: &CouncilDone) -> Vec<Verdict> {
            done.seats
                .iter()
                .map(|seat| {
                    let last = seat.verdicts.last().unwrap();
                    Verdict {
                        ready: last.ready,
                        win: last.win.unwrap(),
                        risk: last.risk.unwrap(),
                        findings: last
                            .findings
                            .iter()
                            .map(|found| council::Finding {
                                id: council::FindingId::Known(found.id.clone()),
                                site: Site::None,
                                text: found.text.clone(),
                            })
                            .collect(),
                        still_open: last.still_open.clone(),
                    }
                })
                .collect()
        }

        #[tokio::test]
        async fn a_closed_id_on_a_last_turn_still_open_line_completes_and_reopens_it() {
            let repo = repo();
            let start = with_c8_closed(&repo);
            let before = the_record_before(&start);
            assert_eq!(before.open(), ["c7"]);

            let (_, read) =
                seat_two_says(&repo, start.clone(), no_and("c7"), no_and("c7, c8")).await;

            let done = done(read);
            assert!(!done.clean_pass);
            assert_eq!(done.seats.len(), 3);
            for seat in &done.seats {
                assert_eq!(seat.verdicts.len(), 2);
            }
            let said = done.seats[1].verdicts.last().unwrap();
            assert!(!said.ready);
            assert_eq!(
                said.still_open,
                Some(vec!["c7".to_owned(), "c8".to_owned()])
            );

            let steps = complete(
                &before,
                &Completed {
                    review: 2,
                    head: start.head,
                    base: start.base,
                    given_closed: before.closed(),
                    next_free: before.next_free(),
                    passed_in_turn_one: done.clean_pass,
                    turn_one: Vec::new(),
                    seats: last_verdicts(&done),
                },
            );
            assert!(
                !steps
                    .iter()
                    .any(|step| matches!(step, Step::CouncilFinding { .. })),
                "{steps:?}"
            );
            assert_eq!(before.after(&steps).open(), ["c7", "c8"]);
        }

        #[tokio::test]
        async fn an_id_the_record_does_not_hold_on_that_line_is_still_no_verdict() {
            let repo = repo();
            let start = with_c8_closed(&repo);

            let (host, read) = seat_two_says(&repo, start, no_and("c7"), no_and("c7, c99")).await;

            let (kind, reason, turn) = could_not_run(&read);
            assert_eq!(kind, CouncilNoRun::NoVerdict);
            assert!(reason.contains("STILL-OPEN names c99"), "{reason}");
            assert_eq!(quoted(&read), Some(""));
            assert_eq!(turn, Some(2));
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn a_closed_id_may_be_named_in_turn_one_on_either_line() {
            for (one, words) in [
                (no_and("c7, c8"), None),
                (
                    no_with("FINDING: c8 | - | the cap is back\nSTILL-OPEN: c7"),
                    Some("the cap is back"),
                ),
            ] {
                let repo = repo();
                let start = with_c8_closed(&repo);

                let (_, read) = seat_two_says(&repo, start, one, no_and("c7, c8")).await;

                let done = done(read);
                let said = &done.seats[1].verdicts[0];
                assert!(!said.ready);
                let found = said.findings.iter().map(|found| found.text.as_str());
                assert_eq!(found.collect::<Vec<_>>(), Vec::from_iter(words));
                assert_eq!(done.next_free, 9);
            }
        }

        #[tokio::test]
        async fn a_settled_id_on_a_still_open_line_is_left_out_in_both_turns() {
            let repo = repo();
            let mut start = with_c8_closed(&repo);
            start
                .findings
                .push(held("c5", "settled one", CouncilFindingState::Settled));

            let (_, read) = seat_two_says(&repo, start, no_and("c5, c7"), yes_and("c5")).await;

            let done = done(read);
            let verdicts = &done.seats[1].verdicts;
            assert_eq!(verdicts[0].still_open, Some(vec!["c7".to_owned()]));
            assert_eq!(verdicts[1].still_open, Some(Vec::new()));
            assert!(verdicts[1].ready);
        }

        #[tokio::test]
        async fn the_body_file_the_seats_read_is_the_same_whether_or_not_a_finding_is_closed() {
            let mut shown = Vec::new();
            for closed in [vec!["c8".to_owned()], Vec::new()] {
                let repo = repo();
                let mut start = with_c8_closed(&repo);
                start.closed = closed;
                let (_, read) = seat_two_says(&repo, start, no_and("c7"), yes_and("none")).await;
                assert_eq!(done(read).seats.len(), 3);
                shown.push(std::fs::read_to_string(repo.path.join(COUNCIL_BODY_PATH)).unwrap());
            }
            assert!(shown[0].contains("c8 is the same defect"), "{}", shown[0]);
            assert_eq!(shown[0], shown[1]);
        }
    }

    mod unreadable_sites {
        use super::*;

        const SITE: &str = "docs/feature-map/settings-director.md";

        #[tokio::test]
        async fn a_site_seat_three_wrote_with_no_line_costs_no_verdict_and_is_carried_as_text() {
            let repo = repo();
            let line = format!("FINDING: c1 | - | {SITE}: The step is stale.");
            let host = Scripted::new(
                &repo,
                vec![
                    answers(yes(), Some(yes())),
                    answers(yes(), Some(yes())),
                    answers(
                        no_with(&format!("FINDING: new | {SITE} | The step is stale.")),
                        Some(no_with(&line)),
                    ),
                ],
            );

            let (_, read) = review(&host, &repo).await;

            let done = done(read);
            assert!(!done.clean_pass);
            assert_eq!(done.next_free, 2);
            assert_eq!(done.seats.len(), 3);
            for seat in &done.seats {
                assert_eq!(seat.verdicts.len(), 2, "{:?}", seat.lens);
            }
            for seat in &done.seats[..2] {
                assert!(seat.verdicts.iter().all(|verdict| verdict.ready));
            }
            let [one, two] = &done.seats[2].verdicts[..] else {
                panic!("{:?}", done.seats[2]);
            };
            assert!(!one.ready);
            assert_eq!(one.findings.len(), 1);
            assert_eq!(one.findings[0].id, "c1");
            assert_eq!(one.findings[0].site, None);
            assert_eq!(one.findings[0].text, format!("{SITE}: The step is stale."));
            assert_eq!(two.findings, one.findings);
            let sent = host.sent();
            assert_eq!(sent.len(), 3);
            let ready = "COUNCIL-READY: yes\nWIN: high\nRISK: low".to_owned();
            let blocks = [
                ready.clone(),
                ready,
                format!("COUNCIL-READY: no\nWIN: medium\nRISK: medium\n{line}"),
            ];
            for (_, message) in &sent {
                assert_eq!(
                    *message,
                    Message::new(council::follow_up_line(3), council::follow_up(&blocks))
                );
            }
            all_started_are_ended(&host);
        }
    }

    mod could_not_run {
        use super::*;

        #[tokio::test]
        async fn a_seat_with_no_verdict_block_is_no_verdict_and_every_seat_is_ended() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![
                    answers(yes(), None),
                    answers("I looked and I like it.".to_owned(), None),
                    answers(yes(), None),
                ],
            );

            let (kept, read) = review(&host, &repo).await;

            assert!(!kept);
            let (kind, reason, turn) = could_not_run(&read);
            assert_eq!(kind, CouncilNoRun::NoVerdict);
            assert_eq!(turn, Some(1));
            assert!(reason.contains("seat 2"), "{reason}");
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn a_turn_two_answer_with_no_block_is_no_verdict_on_turn_two() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![
                    answers(no_with("FINDING: new | - | x"), Some("done".to_owned())),
                    answers(yes(), Some(yes())),
                    answers(yes(), Some(yes())),
                ],
            );

            let (_, read) = review(&host, &repo).await;

            let (kind, _, turn) = could_not_run(&read);
            assert_eq!(kind, CouncilNoRun::NoVerdict);
            assert_eq!(turn, Some(2));
            assert_eq!(quoted(&read), Some(""));
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn a_seat_that_does_not_answer_turn_one_in_time_is_timed_out_on_turn_one() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![
                    answers(yes(), None),
                    Script::default(),
                    answers(yes(), None),
                ],
            );

            let (_, read) = review_of(
                &host,
                &repo,
                start(&repo),
                Duration::from_millis(200),
                Duration::from_secs(20),
            )
            .await;

            let (kind, _, turn) = could_not_run(&read);
            assert_eq!(kind, CouncilNoRun::TimedOut);
            assert_eq!(turn, Some(1));
            assert_eq!(quoted(&read), Some(""));
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn a_seat_that_does_not_answer_turn_two_in_time_is_timed_out_on_turn_two() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![
                    answers(no_with("FINDING: new | - | x"), None),
                    answers(yes(), Some(yes())),
                    answers(yes(), Some(yes())),
                ],
            );

            let (_, read) = review_of(
                &host,
                &repo,
                start(&repo),
                Duration::from_millis(200),
                Duration::from_secs(20),
            )
            .await;

            let (kind, _, turn) = could_not_run(&read);
            assert_eq!(kind, CouncilNoRun::TimedOut);
            assert_eq!(turn, Some(2));
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn the_cap_ends_a_review_whose_turns_have_time_left() {
            let repo = repo();
            let host = Scripted::new(&repo, vec![Script::default(); 3]);

            let begun = std::time::Instant::now();
            let (_, read) = review_of(
                &host,
                &repo,
                start(&repo),
                Duration::from_secs(60),
                Duration::from_millis(200),
            )
            .await;

            let (kind, reason, turn) = could_not_run(&read);
            assert_eq!(kind, CouncilNoRun::TimedOut);
            assert_eq!(reason, CAP);
            assert_eq!(turn, None);
            assert!(begun.elapsed() < Duration::from_secs(30));
            assert_eq!(quoted(&read), Some(""));
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn a_seat_whose_read_was_refused_is_read_refused() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![
                    answers(yes(), None),
                    answers(yes(), None),
                    Script {
                        refused_reads: 1,
                        ..answers(yes(), None)
                    },
                ],
            );

            let (_, read) = review(&host, &repo).await;

            let (kind, reason, turn) = could_not_run(&read);
            assert_eq!(kind, CouncilNoRun::ReadRefused);
            assert_eq!(turn, Some(1));
            assert!(reason.contains("seat 3"), "{reason}");
            assert_eq!(quoted(&read), Some(""));
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn a_seat_that_ends_before_its_answer_is_ended() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![
                    answers(yes(), None),
                    Script {
                        gone: Some(1),
                        ..Script::default()
                    },
                    answers(yes(), None),
                ],
            );

            let (_, read) = review(&host, &repo).await;

            let (kind, _, turn) = could_not_run(&read);
            assert_eq!(kind, CouncilNoRun::Ended);
            assert_eq!(turn, Some(1));
            assert_eq!(quoted(&read), Some(""));
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn a_seat_whose_turn_failed_is_ended_with_the_cause_of_the_failure() {
            for turn in [1, 2] {
                let repo = repo();
                let failed = Script {
                    failed: Some((turn, "model overloaded")),
                    ..answers(yes(), Some(yes()))
                };
                let host = Scripted::new(
                    &repo,
                    vec![
                        answers(no_with("FINDING: new | - | x"), Some(yes())),
                        failed,
                        answers(yes(), Some(yes())),
                    ],
                );

                let (_, read) = review(&host, &repo).await;

                assert_eq!(
                    could_not_run(&read),
                    (
                        CouncilNoRun::Ended,
                        format!("seat 2's turn {turn} failed: model overloaded"),
                        Some(turn)
                    )
                );
                assert_eq!(quoted(&read), Some("model overloaded"));
                all_started_are_ended(&host);
            }
        }

        #[tokio::test]
        async fn a_seat_gone_when_turn_two_is_sent_is_ended_on_turn_two() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![
                    answers(no_with("FINDING: new | - | x"), Some(yes())),
                    Script {
                        gone: Some(2),
                        ..answers(yes(), None)
                    },
                    answers(yes(), Some(yes())),
                ],
            );

            let (_, read) = review(&host, &repo).await;

            let (kind, _, turn) = could_not_run(&read);
            assert_eq!(kind, CouncilNoRun::Ended);
            assert_eq!(turn, Some(2));
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn a_seat_that_changes_the_worktree_is_wrote() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![
                    Script {
                        writes: true,
                        ..answers(yes(), None)
                    },
                    answers(yes(), None),
                    answers(yes(), None),
                ],
            );

            let (_, read) = review(&host, &repo).await;

            let (kind, _, turn) = could_not_run(&read);
            assert_eq!(kind, CouncilNoRun::Wrote);
            assert_eq!(turn, Some(1));
            assert_eq!(quoted(&read), Some(""));
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn a_seat_that_moves_the_worktrees_head_is_wrote() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![
                    Script {
                        commits: true,
                        ..answers(yes(), None)
                    },
                    answers(yes(), None),
                    answers(yes(), None),
                ],
            );

            let (kept, read) = review(&host, &repo).await;

            assert!(!kept);
            assert_ne!(git(&repo.path, &["rev-parse", "HEAD"]), repo.head);
            assert!(
                git(
                    &repo.path,
                    &["status", "--porcelain", "--", ".", ":(exclude).factory"]
                )
                .is_empty()
            );
            let (kind, _, turn) = could_not_run(&read);
            assert_eq!(kind, CouncilNoRun::Wrote);
            assert_eq!(turn, Some(1));
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn a_worktree_that_cannot_be_read_after_a_turn_ends_the_review_with_gits_words() {
            for turn in [1, 2] {
                let repo = repo();
                let host = Scripted::new(
                    &repo,
                    vec![
                        answers(no_with("FINDING: new | - | x"), Some(yes())),
                        Script {
                            breaks_git: Some(turn),
                            ..answers(yes(), Some(yes()))
                        },
                        answers(yes(), Some(yes())),
                    ],
                );

                let (_, read) = review(&host, &repo).await;

                let why = snapshot(&repo.path).await.unwrap_err();
                assert_eq!(
                    could_not_run(&read),
                    (
                        CouncilNoRun::Wrote,
                        format!("the worktree could not be read after turn {turn}: {why}"),
                        Some(turn)
                    )
                );
                assert_eq!(quoted(&read), Some(why.as_str()));
                all_started_are_ended(&host);
            }
        }

        #[tokio::test]
        async fn a_seat_refused_for_its_account_waits_and_ends_the_seats_already_started() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![
                    answers(yes(), None),
                    Script {
                        start: Some(Refused::Account("the account is at its limit".to_owned())),
                        ..Script::default()
                    },
                    answers(yes(), None),
                ],
            );

            let (kept, read) = review(&host, &repo).await;

            assert!(!kept);
            assert_eq!(
                read,
                CouncilReviewRead::Waits {
                    reason: "the account is at its limit".to_owned()
                }
            );
            assert_eq!(host.started().len(), 1);
            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn a_seat_that_does_not_start_is_start_failed() {
            let repo = repo();
            let host = Scripted::new(
                &repo,
                vec![
                    answers(yes(), None),
                    answers(yes(), None),
                    Script {
                        start: Some(Refused::Other("no room".to_owned())),
                        ..Script::default()
                    },
                ],
            );

            let (kept, read) = review(&host, &repo).await;

            assert!(!kept);
            let (kind, reason, turn) = could_not_run(&read);
            assert_eq!(kind, CouncilNoRun::StartFailed);
            assert!(
                reason.contains("intent") && reason.contains("no room"),
                "{reason}"
            );
            assert!(
                quoted(&read)
                    .is_some_and(|quoted| quoted.contains("no room") && !quoted.contains("intent"))
            );
            assert_eq!(turn, None);
            assert_eq!(host.started().len(), 2);
            all_started_are_ended(&host);
        }
    }

    mod diff_facts_of_a_round {
        use super::*;
        use crate::factory::council::{FileFact, diff_facts};

        fn many_kinds() -> Repo {
            let mut repo = repo();
            let tree = repo.path.clone();
            git(&tree, &["checkout", "-q", "--detach", &repo.base]);
            let long: String = (0..40).map(|n| format!("line {n}\n")).collect();
            std::fs::write(tree.join("before.rs"), &long).unwrap();
            std::fs::write(tree.join("gone.rs"), "a\nb\n").unwrap();
            std::fs::write(tree.join("link"), "not a link\n").unwrap();
            std::fs::write(tree.join("logo.bin"), b"\x00\x01\x02").unwrap();
            git(&tree, &["add", "before.rs", "gone.rs", "link", "logo.bin"]);
            git(&tree, &["commit", "-q", "-m", "base"]);
            repo.base = git(&tree, &["rev-parse", "HEAD"]);
            git(&tree, &["mv", "before.rs", "after name.rs"]);
            std::fs::write(tree.join("after name.rs"), format!("{long}more\n")).unwrap();
            std::fs::write(tree.join("logo.bin"), b"\x00\x03").unwrap();
            std::fs::remove_file(tree.join("link")).unwrap();
            std::os::unix::fs::symlink("a.rs", tree.join("link")).unwrap();
            git(&tree, &["rm", "-q", "gone.rs"]);
            git(&tree, &["add", "after name.rs", "link", "logo.bin"]);
            git(&tree, &["commit", "-q", "-m", "head"]);
            repo.head = git(&tree, &["rev-parse", "HEAD"]);
            repo
        }

        fn fact(
            paths: (&str, &str),
            modes: (&str, &str),
            status: char,
            lines: Option<(u64, u64)>,
        ) -> FileFact {
            FileFact {
                old_path: paths.0.to_owned(),
                new_path: paths.1.to_owned(),
                old_mode: modes.0.to_owned(),
                new_mode: modes.1.to_owned(),
                status,
                additions: lines.map(|(added, _)| added),
                deletions: lines.map(|(_, deleted)| deleted),
            }
        }

        fn files(facts: Option<String>) -> Option<Vec<FileFact>> {
            diff_facts(&foundry_proto::hex::decode(&facts?).unwrap()).ok()
        }

        async fn after_a_council(repo: &Repo) -> Option<Vec<FileFact>> {
            let host = Scripted::new(repo, vec![answers(yes(), None); 3]);
            let (_, read) = review(&host, repo).await;
            files(done(read).diff_facts)
        }

        #[tokio::test]
        async fn a_round_answers_every_file_its_branch_changed() {
            let repo = many_kinds();

            let council = after_a_council(&repo).await;

            let file = "100644";
            assert_eq!(
                council,
                Some(vec![
                    fact(
                        ("before.rs", "after name.rs"),
                        (file, file),
                        'R',
                        Some((1, 0))
                    ),
                    fact(("gone.rs", "gone.rs"), (file, "000000"), 'D', Some((0, 2))),
                    fact(("link", "link"), (file, "120000"), 'T', Some((1, 1))),
                    fact(("logo.bin", "logo.bin"), (file, file), 'M', None),
                ])
            );
        }

        #[tokio::test]
        async fn a_base_that_moved_after_the_branch_was_cut_adds_none_of_its_own_files() {
            let mut repo = repo();
            let tree = repo.path.clone();
            let cut = repo.base.clone();
            let before = after_a_council(&repo).await;
            git(&tree, &["checkout", "-q", "-b", "moved", &cut]);
            std::fs::create_dir_all(tree.join(".dw")).unwrap();
            std::fs::write(tree.join(".dw/x"), "theirs\n").unwrap();
            git(&tree, &["add", ".dw/x"]);
            git(&tree, &["commit", "-q", "-m", "the base moves"]);
            repo.base = git(&tree, &["rev-parse", "HEAD"]);
            git(&tree, &["checkout", "-q", "--detach", &repo.head]);

            let council = after_a_council(&repo).await;

            let names: Vec<&str> = council
                .as_deref()
                .unwrap()
                .iter()
                .map(|file| file.new_path.as_str())
                .collect();
            assert!(!names.is_empty());
            assert!(!names.contains(&".dw/x"), "{names:?}");
            assert_eq!(council, before);
        }

        #[tokio::test]
        async fn a_branch_that_changes_nothing_is_an_empty_list() {
            let mut repo = repo();
            git(
                &repo.path,
                &["commit", "-q", "--allow-empty", "-m", "nothing"],
            );
            repo.base = repo.head.clone();
            repo.head = git(&repo.path, &["rev-parse", "HEAD"]);

            assert_eq!(after_a_council(&repo).await, Some(Vec::new()));
        }
    }

    mod copy {
        use super::*;

        fn files(repo: &Repo) -> Files {
            Files::of(&start(repo))
        }

        async fn prepared(repo: &Repo) -> Result<Prepared, String> {
            prepare_in(&repo.copies(), &repo.path, &files(repo), FACTS_LIMIT).await
        }

        #[tokio::test]
        async fn the_patch_is_the_three_dot_diff_and_the_body_carries_the_base_notes() {
            let repo = repo();

            let prepared = prepared(&repo).await.unwrap();

            assert!(matches!(prepared, Prepared::Ready { facts: Ok(_), .. }));
            let patch = std::fs::read_to_string(repo.path.join(COUNCIL_PATCH_PATH)).unwrap();
            let range = format!("{}...{}", repo.base, repo.head);
            assert_eq!(
                patch,
                format!(
                    "{}\n",
                    git(
                        &repo.path,
                        &[
                            "diff",
                            "--no-ext-diff",
                            "--no-textconv",
                            "--no-color",
                            &range
                        ]
                    )
                )
            );
            let body = std::fs::read_to_string(repo.path.join(COUNCIL_BODY_PATH)).unwrap();
            assert!(
                body.contains("Base notes: keep the widget small."),
                "{body}"
            );
            assert!(!body.contains("Head notes"), "{body}");
            assert!(body.contains("Make the widget turn."));
        }

        #[tokio::test]
        async fn a_base_with_no_notes_gives_a_body_without_them() {
            let repo = repo_with(None);

            prepared(&repo).await.unwrap();

            let body = std::fs::read_to_string(repo.path.join(COUNCIL_BODY_PATH)).unwrap();
            assert!(!body.contains("Head notes"), "{body}");
            assert_eq!(
                body,
                council::council_body(&BodyParts {
                    issue_body: "Make the widget turn.",
                    title: "feat: the widget turns",
                    pull_request_body: "Closes #9",
                    notes: None,
                    findings: &[],
                })
            );
        }

        #[tokio::test]
        async fn long_notes_are_cut() {
            let long = "n".repeat(council::NOTES_LIMIT + 100);
            let repo = repo_with(Some(&long));

            prepared(&repo).await.unwrap();

            let body = std::fs::read_to_string(repo.path.join(COUNCIL_BODY_PATH)).unwrap();
            assert_eq!(
                body,
                council::council_body(&BodyParts {
                    issue_body: "Make the widget turn.",
                    title: "feat: the widget turns",
                    pull_request_body: "Closes #9",
                    notes: Some(council::cut_notes(&long)),
                    findings: &[],
                })
            );
        }

        #[tokio::test]
        async fn the_diff_facts_are_the_lowercase_hex_of_the_raw_numstat_diff() {
            let repo = repo();

            let Prepared::Ready { facts, .. } = prepared(&repo).await.unwrap() else {
                panic!("held");
            };

            let hex = facts.unwrap();
            assert!(
                hex.chars()
                    .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
            );
            let range = format!("{}...{}", repo.base, repo.head);
            let out = std::process::Command::new("git")
                .args([
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--raw",
                    "--numstat",
                    "-M",
                    "-z",
                    &range,
                ])
                .current_dir(&repo.path)
                .output()
                .unwrap();
            assert_eq!(hex_decode(&hex), out.stdout);
        }

        #[tokio::test]
        async fn diff_facts_over_the_limit_are_none_with_a_reason_and_the_review_still_runs() {
            let repo = repo();
            let host = Scripted::limited(&repo, vec![answers(yes(), None); 3], 8);

            let (_, read) = review(&host, &repo).await;

            let done = done(read);
            assert_eq!(done.diff_facts, None);
            assert!(
                done.diff_facts_failed.contains("KiB"),
                "{}",
                done.diff_facts_failed
            );
        }

        #[tokio::test]
        async fn the_copy_is_always_removed_and_a_leftover_is_swept_first() {
            let repo = repo();
            let leftover = repo.copies().join("old");
            std::fs::create_dir_all(&leftover).unwrap();
            std::fs::write(leftover.join("f"), "x").unwrap();

            prepared(&repo).await.unwrap();

            assert!(!leftover.exists());
            assert_eq!(std::fs::read_dir(repo.copies()).unwrap().count(), 0);
            let mut bad = files(&repo);
            bad.base = "1111111111111111111111111111111111111111".to_owned();
            assert!(
                prepare_in(&repo.copies(), &repo.path, &bad, FACTS_LIMIT)
                    .await
                    .is_err()
            );
            assert_eq!(std::fs::read_dir(repo.copies()).unwrap().count(), 0);
        }

        #[test]
        fn the_sweep_removes_every_leftover_copy() {
            let dir = tempfile::tempdir().unwrap();
            let copies = dir.path().join(COUNCILS);
            std::fs::create_dir_all(copies.join("ws").join("old")).unwrap();

            sweep(&copies);
            sweep(&copies);

            assert!(!copies.exists());
        }

        #[tokio::test]
        async fn a_base_and_head_with_no_merge_base_could_not_run() {
            let repo = repo();
            git(&repo.path, &["checkout", "-q", "--orphan", "lone"]);
            git(&repo.path, &["commit", "-q", "-m", "lone"]);
            let lone = git(&repo.path, &["rev-parse", "HEAD"]);
            git(&repo.path, &["checkout", "-q", "--detach", &repo.head]);
            let mut files = files(&repo);
            files.base = lone;

            let failed = prepare_in(&repo.copies(), &repo.path, &files, FACTS_LIMIT).await;

            assert_eq!(
                failed,
                Err("the base and the head have no merge base".to_owned())
            );
        }

        #[tokio::test]
        async fn a_shallow_worktree_gives_an_incomplete_copy_that_could_not_run() {
            let repo = repo();
            std::fs::write(repo.path.join("a.rs"), "fn a() { c() }\n").unwrap();
            git(&repo.path, &["commit", "-q", "-am", "base two"]);
            let base = git(&repo.path, &["rev-parse", "HEAD"]);
            std::fs::write(repo.path.join("a.rs"), "fn a() { d() }\n").unwrap();
            git(&repo.path, &["commit", "-q", "-am", "head two"]);
            let head = git(&repo.path, &["rev-parse", "HEAD"]);
            git(&repo.path, &["branch", "-f", "main", &head]);
            let source = format!("file://{}", repo.path.display());
            git(
                repo.dir.path(),
                &[
                    "clone", "-q", "--depth", "2", "--branch", "main", &source, "shallow",
                ],
            );
            let shallow = repo.dir.path().join("shallow");
            assert_eq!(
                git(&shallow, &["rev-parse", "--is-shallow-repository"]),
                "true"
            );
            std::fs::create_dir_all(shallow.join(".factory")).unwrap();
            let mut files = files(&repo);
            files.base = base;
            files.head = head;

            let failed = prepare_in(&repo.copies(), &shallow, &files, FACTS_LIMIT).await;

            let why = failed.unwrap_err();
            assert!(
                why == "the copy is shallow" || why == "the base and the head have no merge base",
                "{why}"
            );
            assert!(!shallow.join(COUNCIL_PATCH_PATH).exists());
            assert_eq!(std::fs::read_dir(repo.copies()).unwrap().count(), 0);
        }

        #[tokio::test]
        async fn a_failed_fetch_could_not_run_and_reads_unprepared() {
            let repo = repo();
            let mut start = start(&repo);
            start.base = "2222222222222222222222222222222222222222".to_owned();
            let host = Scripted::new(&repo, vec![answers(yes(), None); 3]);

            let (kept, read) = review_of(
                &host,
                &repo,
                start,
                Duration::from_secs(5),
                Duration::from_secs(20),
            )
            .await;

            assert!(!kept);
            let (kind, reason, _) = could_not_run(&read);
            assert_eq!(kind, CouncilNoRun::Unprepared);
            assert!(reason.contains("fetch"), "{reason}");
            assert!(host.started().is_empty());
        }

        #[tokio::test]
        async fn a_symlinked_target_is_refused_and_nothing_is_removed() {
            let repo = repo();
            let elsewhere = repo.dir.path().join("elsewhere.txt");
            std::fs::write(&elsewhere, "keep me").unwrap();
            std::os::unix::fs::symlink(&elsewhere, repo.path.join(COUNCIL_PATCH_PATH)).unwrap();
            std::fs::write(repo.path.join(RESULT_PATH), "old").unwrap();

            let failed = prepared(&repo).await;

            assert_eq!(failed, Err(format!("{COUNCIL_PATCH_PATH} is a symlink")));
            assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "keep me");
            assert!(
                std::fs::symlink_metadata(repo.path.join(COUNCIL_PATCH_PATH))
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            assert_eq!(
                std::fs::read_to_string(repo.path.join(RESULT_PATH)).unwrap(),
                "old"
            );
            assert!(!repo.path.join(COUNCIL_BODY_PATH).exists());
        }

        #[tokio::test]
        async fn a_factory_folder_that_is_a_symlink_is_refused_and_nothing_is_written_through_it() {
            let repo = repo();
            let outside = repo.dir.path().join("outside");
            std::fs::create_dir(&outside).unwrap();
            std::fs::remove_dir(repo.path.join(".factory")).unwrap();
            std::os::unix::fs::symlink(&outside, repo.path.join(".factory")).unwrap();
            let host = Scripted::new(&repo, vec![answers(yes(), None); 3]);

            let failed = prepared(&repo).await;
            let kept = job(
                &host,
                start(&repo),
                Duration::from_secs(5),
                Duration::from_secs(20),
            )
            .run(Arc::new(AtomicBool::new(false)))
            .await;

            assert!(failed.is_err());
            assert!(!kept);
            assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
            assert!(host.started().is_empty());
        }

        #[tokio::test]
        async fn a_done_result_for_the_run_and_head_is_held_and_starts_nothing() {
            let repo = repo();
            let host = Scripted::new(&repo, vec![answers(yes(), None); 3]);
            review(&host, &repo).await;
            let before = std::fs::read_to_string(repo.path.join(RESULT_PATH)).unwrap();
            let again = Scripted::new(&repo, vec![answers(yes(), None); 3]);

            let (kept, _) = review(&again, &repo).await;

            assert!(kept);
            assert!(again.started().is_empty());
            assert_eq!(
                std::fs::read_to_string(repo.path.join(RESULT_PATH)).unwrap(),
                before
            );
        }

        #[test]
        fn the_fetch_takes_local_remotes_only_with_no_lazy_fetch_no_grafts_and_no_token() {
            let command = crate::api::diff_facts::fetch_command(
                Path::new("/copy"),
                Path::new("/tree"),
                "b",
                "h",
            );

            assert_eq!(
                crate::git_auth::allowed_protocols(&command).map(|(_, value)| value),
                Some("file".to_owned())
            );
            let envs: HashMap<String, Option<String>> = command
                .get_envs()
                .map(|(key, value)| {
                    (
                        key.to_string_lossy().into_owned(),
                        value.map(|value| value.to_string_lossy().into_owned()),
                    )
                })
                .collect();
            assert_eq!(envs["GIT_NO_LAZY_FETCH"].as_deref(), Some("1"));
            assert_eq!(
                envs["GIT_GRAFT_FILE"].as_deref(),
                Some(crate::api::diff_facts::NO_GRAFTS)
            );
            for token in ["GITHUB_TOKEN", "GH_TOKEN", "FOUNDRY_GIT_TOKEN"] {
                assert!(envs.get(token).is_none_or(Option::is_none), "{token}");
            }
            let args: Vec<String> = command
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect();
            let fetch = args.iter().position(|arg| arg == "fetch").unwrap();
            assert_eq!(
                args[fetch..],
                ["fetch", "--no-tags", "--quiet", "/tree", "b", "h"]
            );
        }

        #[test]
        fn a_result_for_another_head_or_run_or_with_no_run_line_is_not_read() {
            let head = "0123456789abcdef0123456789abcdef01234567";
            let json = serde_json::to_string(&CouncilReviewRead::Lost).unwrap();

            assert_eq!(
                read_result(&format!("head {head}\nrun {RUN}\n{json}\n"), RUN, head),
                Some(CouncilReviewRead::Lost)
            );
            assert_eq!(
                read_result(
                    &format!("head {head}\nrun {RUN}\n{json}\n"),
                    RUN,
                    &"f".repeat(40)
                ),
                None
            );
            assert_eq!(
                read_result(&format!("head {head}\nrun {RUN}\n{json}\n"), "9-1-a2", head),
                None
            );
            assert_eq!(
                read_result(&format!("head {head}\n{json}\n"), RUN, head),
                None
            );
        }
    }

    mod councils {
        use super::*;

        async fn until(what: &str, check: impl Fn() -> bool) {
            let begun = std::time::Instant::now();
            while !check() {
                assert!(begun.elapsed() < Duration::from_secs(30), "{what}");
                tokio::time::sleep(QUICK).await;
            }
        }

        fn councils(host: &Scripted) -> Councils {
            Councils::new(Arc::new(host.clone())).with_limits(
                QUICK,
                Duration::from_secs(60),
                Duration::from_secs(120),
            )
        }

        #[tokio::test]
        async fn stopping_a_review_ends_only_its_seats_and_forgets_it() {
            let repo = repo();
            let host = Scripted::new(&repo, vec![Script::default(); 3]);
            let councils = councils(&host);
            let ws = WorkspaceId(uuid::Uuid::from_u128(7));

            councils.begin(ws, start(&repo));
            until("three seats start", || host.started().len() == 3).await;
            assert!(councils.has(ws, RUN, &repo.head));
            assert!(councils.running(ws, RUN, &repo.head));
            assert!(!councils.running(ws, "9-1-a2", &repo.head));
            assert!(!councils.running(ws, RUN, &"f".repeat(40)));

            assert!(councils.stop(ws));
            until("three seats end", || host.ended().len() == 3).await;

            all_started_are_ended(&host);
            assert!(!councils.has(ws, RUN, &repo.head));
            assert!(!councils.running(ws, RUN, &repo.head));
        }

        #[tokio::test]
        async fn a_repeat_start_for_the_run_and_head_starts_nothing_more() {
            let repo = repo();
            let host = Scripted::new(&repo, vec![Script::default(); 3]);
            let councils = councils(&host);
            let ws = WorkspaceId(uuid::Uuid::from_u128(7));

            councils.begin(ws, start(&repo));
            until("three seats start", || host.started().len() == 3).await;
            councils.begin(ws, start(&repo));
            tokio::time::sleep(Duration::from_millis(100)).await;

            assert_eq!(host.started().len(), 3);
            councils.stop(ws);
            until("three seats end", || host.ended().len() == 3).await;
        }

        #[tokio::test]
        async fn a_finished_review_is_not_running_and_its_key_is_kept() {
            let repo = repo();
            let host = Scripted::new(&repo, vec![answers(yes(), None); 3]);
            let councils = councils(&host);
            let ws = WorkspaceId(uuid::Uuid::from_u128(7));

            councils.begin(ws, start(&repo));
            until("the result is written", || {
                repo.path.join(RESULT_PATH).exists()
            })
            .await;
            until("the job is done", || !councils.running(ws, RUN, &repo.head)).await;

            assert!(councils.has(ws, RUN, &repo.head));
            assert!(matches!(written(&repo), CouncilReviewRead::Done(_)));
        }

        #[tokio::test]
        async fn a_waiting_review_is_forgotten_so_a_repeat_start_tries_again() {
            let repo = repo();
            let refused_first = Script {
                start: Some(Refused::Account("limit".to_owned())),
                start_refused_once: true,
                ..answers(yes(), None)
            };
            let host = Scripted::new(
                &repo,
                vec![refused_first, answers(yes(), None), answers(yes(), None)],
            );
            let councils = councils(&host);
            let ws = WorkspaceId(uuid::Uuid::from_u128(7));

            councils.begin(ws, start(&repo));
            until("the job forgets the start", || {
                !councils.has(ws, RUN, &repo.head)
            })
            .await;

            assert_eq!(
                written(&repo),
                CouncilReviewRead::Waits {
                    reason: "limit".to_owned()
                }
            );

            assert!(host.started().is_empty());

            councils.begin(ws, start(&repo));
            until("the second start is answered", || {
                std::fs::read_to_string(repo.path.join(RESULT_PATH))
                    .ok()
                    .and_then(|text| read_result(&text, RUN, &repo.head))
                    .is_some_and(|read| matches!(read, CouncilReviewRead::Done(_)))
            })
            .await;
            assert_eq!(host.started().len(), 3);
        }

        #[tokio::test]
        async fn a_review_that_could_not_run_is_forgotten_so_a_repeat_start_runs_again() {
            let repo = repo();
            let gone = Script {
                gone: Some(1),
                ..Script::default()
            };
            let host = Scripted::new(&repo, vec![gone; 6]);
            let councils = councils(&host);
            let ws = WorkspaceId(uuid::Uuid::from_u128(7));

            councils.begin(ws, start(&repo));
            until("the job forgets the start", || {
                !councils.has(ws, RUN, &repo.head)
            })
            .await;
            assert_eq!(could_not_run(&written(&repo)).0, CouncilNoRun::Ended);
            assert_eq!(host.started().len(), 3);

            councils.begin(ws, start(&repo));
            until("three more seats start", || host.started().len() == 6).await;
            until("the second job forgets the start", || {
                !councils.has(ws, RUN, &repo.head)
            })
            .await;

            all_started_are_ended(&host);
        }

        #[tokio::test]
        async fn a_review_the_workspace_cannot_hold_is_remembered_for_its_run_and_head() {
            let repo = repo();
            let host = Scripted::new(&repo, vec![Script::default(); 3]);
            let councils = Councils::new(Arc::new(Unfound)).with_limits(
                QUICK,
                Duration::from_secs(60),
                Duration::from_secs(120),
            );
            let ws = WorkspaceId(uuid::Uuid::from_u128(7));

            councils.begin(ws, start(&repo));
            until("the job forgets the start", || {
                !councils.has(ws, RUN, &repo.head)
            })
            .await;

            let read = councils.remembered(ws, RUN, &repo.head).unwrap();
            assert_eq!(
                could_not_run(&read),
                (CouncilNoRun::Unprepared, "no workspace".to_owned(), None)
            );
            assert_eq!(councils.remembered(ws, "9-1-a2", &repo.head), None);
            assert_eq!(councils.remembered(ws, RUN, &"f".repeat(40)), None);
            assert!(host.started().is_empty());
        }

        #[tokio::test]
        async fn a_stop_while_a_seat_is_starting_ends_that_seat_and_starts_no_more() {
            let repo = repo();
            let hold = Arc::new(tokio::sync::Notify::new());
            let host = Scripted::new(
                &repo,
                vec![
                    Script::default(),
                    Script {
                        hold: Some(hold.clone()),
                        ..Script::default()
                    },
                    Script::default(),
                ],
            );
            let councils = councils(&host);
            let ws = WorkspaceId(uuid::Uuid::from_u128(7));

            councils.begin(ws, start(&repo));
            until("the second seat is starting", || {
                lock(&host.0.seen).starting == 2
            })
            .await;
            assert!(councils.stop(ws));
            hold.notify_one();
            until("both seats end", || host.ended().len() == 2).await;
            tokio::time::sleep(Duration::from_millis(100)).await;

            assert_eq!(host.started().len(), 2);
            assert_eq!(lock(&host.0.seen).starting, 2);
            all_started_are_ended(&host);
        }
    }

    mod refusals {
        use super::*;
        use crate::sessions::account_choice::Refusal;

        #[test]
        fn an_account_refusal_waits_and_every_other_failure_is_another_refusal() {
            for refusal in [Refusal::AtLimit, Refusal::SignedOut] {
                let failed = Failed::Session(refusal.refused("a@example.com", "box"));

                assert_eq!(
                    refused(failed, Provider::Claude),
                    Refused::Account(refusal.reason().to_owned())
                );
            }
            let other = refused(
                Failed::Session(SessionError::Refused(format!("no room at {SECRET}"))),
                Provider::Claude,
            );
            let unwritten = refused(
                Failed::Unwritten(PathBuf::from("/tree"), "not written".to_owned()),
                Provider::Claude,
            );

            assert!(
                matches!(&other, Refused::Other(why) if why.contains("no room") && !why.contains("pw0123")),
                "{other:?}"
            );
            assert_eq!(unwritten, Refused::Other("not written".to_owned()));
        }

        #[test]
        fn a_codex_seat_with_no_account_waits_with_the_sentence_that_says_so() {
            let failed = Failed::Session(Refusal::NoAccount(Provider::Codex).refused("", "box"));

            assert_eq!(
                refused(failed, Provider::Codex),
                Refused::Account("No Codex account is on box.".to_owned())
            );
        }
    }

    mod provider_readiness {
        use super::*;

        #[tokio::test]
        async fn each_provider_is_asked_its_own_question() {
            let refusal = |provider: &str| Refused::Other(format!("{provider} is not ready"));
            let host = Scripted::of(
                &repo(),
                Vec::new(),
                FACTS_LIMIT,
                Some(refusal("codex")),
                Some(refusal("grok")),
                Some(refusal("antigravity")),
            );

            for (provider, answer) in [
                (Provider::Codex, Err(refusal("codex"))),
                (Provider::Grok, Err(refusal("grok"))),
                (Provider::Antigravity, Err(refusal("antigravity"))),
                (Provider::Claude, Ok(())),
            ] {
                assert_eq!(
                    host.provider_ready(provider, None).await,
                    answer,
                    "{provider:?}"
                );
            }
        }
    }

    mod server_error_retries {
        use super::*;
        use crate::test_log::Logged;

        const WORDS: &str = "The last turn was cut off by an API error, so its response may be incomplete. Carry on from where it stopped, and end your answer with the verdict block.";
        const FAILS: Turn = Turn::Fails("server_error");

        #[derive(Clone)]
        enum Turn {
            Says(String),
            Fails(&'static str),
        }

        #[derive(Clone)]
        struct Seat {
            turns: Vec<Turn>,
            takes: Duration,
            refuses: fn(Duration) -> Option<Unsent>,
        }

        fn seat(turns: Vec<Turn>) -> Seat {
            Seat {
                turns,
                takes: Duration::ZERO,
                refuses: |_| None,
            }
        }

        fn says(answer: &str) -> Turn {
            Turn::Says(answer.to_owned())
        }

        fn unready() -> String {
            no_with("FINDING: new | a.rs:1 | b is never tested")
        }

        fn ready_again() -> String {
            "I looked again.\nCOUNCIL-READY: yes\nWIN: high\nRISK: low".to_owned()
        }

        fn steady() -> Seat {
            seat(vec![says(&yes()), says(&yes())])
        }

        fn failing_in(turn: u64, then: &[Turn]) -> Seat {
            let before = (turn == 2).then(|| says(&unready()));
            seat(before.into_iter().chain(then.iter().cloned()).collect())
        }

        #[derive(Clone)]
        struct Timed {
            scripted: Scripted,
            seats: [Seat; 3],
            begun: Instant,
            begins: Arc<Mutex<HashMap<SessionId, Vec<Instant>>>>,
            sent: Arc<Mutex<Vec<(usize, Duration, Message)>>>,
            still: Arc<Mutex<Option<std::sync::mpsc::Sender<()>>>>,
        }

        impl Timed {
            fn seat_of(&self, session: SessionId) -> usize {
                self.scripted
                    .started()
                    .iter()
                    .position(|(id, _, _)| *id == session)
                    .unwrap()
            }

            fn ended(&self, session: SessionId, turn: usize) -> Option<Turn> {
                let seat = &self.seats[self.seat_of(session)];
                let began = lock(&self.begins)[&session].get(turn - 1).copied()?;
                (began.elapsed() >= seat.takes)
                    .then(|| seat.turns.get(turn - 1).cloned())
                    .flatten()
            }

            fn answered(&self) -> bool {
                self.scripted.started().iter().all(|(session, _, _)| {
                    let turns = lock(&self.begins)[session].len();
                    matches!(self.ended(*session, turns), Some(Turn::Says(_)))
                })
            }

            fn hold_the_clock(&self) {
                let (held, released) = std::sync::mpsc::channel();
                tokio::task::spawn_blocking(move || released.recv());
                *lock(&self.still) = Some(held);
            }

            fn let_the_clock_run(&self) {
                *lock(&self.still) = None;
            }
        }

        impl CouncilHost for Timed {
            fn prepare(
                &self,
                workspace: WorkspaceId,
                files: Files,
            ) -> BoxFuture<'static, Result<(PathBuf, Prepared), Unprepared>> {
                self.scripted.prepare(workspace, files)
            }

            fn start(
                &self,
                workspace: WorkspaceId,
                start: CouncilStart,
                first: Message,
            ) -> BoxFuture<'static, Result<SessionId, Refused>> {
                let starting = self.scripted.start(workspace, start, first);
                let begins = self.begins.clone();
                Box::pin(async move {
                    let session = starting.await?;
                    lock(&begins).insert(session, vec![Instant::now()]);
                    Ok(session)
                })
            }

            fn provider_ready(
                &self,
                provider: Provider,
                account: Option<IdentityKey>,
            ) -> BoxFuture<'static, Result<(), Refused>> {
                self.scripted.provider_ready(provider, account)
            }

            fn look(
                &self,
                session: SessionId,
                turn: u64,
            ) -> BoxFuture<'static, Result<Look, FailedTurn>> {
                if self.answered() {
                    self.hold_the_clock();
                } else {
                    self.let_the_clock_run();
                }
                let looked = match self.ended(session, usize::try_from(turn).unwrap()) {
                    Some(Turn::Says(answer)) => Ok(Look::Ended(answer)),
                    Some(Turn::Fails(cause)) => Err(FailedTurn(cause.to_owned())),
                    None => Ok(Look::Running),
                };
                Box::pin(async move { looked })
            }

            fn send(
                &self,
                session: SessionId,
                message: Message,
            ) -> BoxFuture<'static, Result<(), Unsent>> {
                let at = self.begun.elapsed();
                let seat = self.seat_of(session);
                let turns = lock(&self.begins)[&session].len();
                let refused = (self.seats[seat].refuses)(at)
                    .or_else(|| self.ended(session, turns).is_none().then_some(Unsent::Busy));
                if refused.is_none() {
                    lock(&self.begins)
                        .get_mut(&session)
                        .unwrap()
                        .push(Instant::now());
                    lock(&self.sent).push((seat + 1, at, message));
                }
                Box::pin(async move { refused.map_or(Ok(()), Err) })
            }

            fn reads_refused(&self, session: SessionId) -> u32 {
                self.scripted.reads_refused(session)
            }

            fn end(&self, session: SessionId) -> BoxFuture<'static, ()> {
                self.hold_the_clock();
                self.scripted.end(session)
            }
        }

        struct Ran {
            read: CouncilReviewRead,
            took: Duration,
            sent: Vec<(usize, Duration, Message)>,
            host: Scripted,
        }

        impl Ran {
            fn retries(&self) -> Vec<(usize, u64)> {
                self.sent
                    .iter()
                    .filter(|(_, _, message)| message.line == WORDS)
                    .map(|(seat, at, _)| (*seat, at.as_secs()))
                    .collect()
            }
        }

        async fn council(seats: [Seat; 3]) -> Ran {
            council_within(seats, TURN_LIMIT, REVIEW_LIMIT).await
        }

        async fn council_within(seats: [Seat; 3], turn: Duration, cap: Duration) -> Ran {
            let repo = repo();
            let scripted = Scripted::new(&repo, vec![Script::default(); 3]);
            let begun = Instant::now();
            let host = Timed {
                scripted: scripted.clone(),
                seats,
                begun,
                begins: Arc::default(),
                sent: Arc::default(),
                still: Arc::default(),
            };
            host.hold_the_clock();
            let job = Job {
                host: Arc::new(host.clone()),
                look_every: LOOK_EVERY,
                ..job(&scripted, start(&repo), turn, cap)
            };
            job.run(Arc::new(AtomicBool::new(false))).await;
            let took = begun.elapsed();
            all_started_are_ended(&scripted);
            let sent = lock(&host.sent).clone();
            Ran {
                read: written(&repo),
                took,
                sent,
                host: scripted,
            }
        }

        fn ended_with(ran: &Ran, reason: &str, its_words: &str, turn: u64) {
            assert_eq!(
                could_not_run(&ran.read),
                (CouncilNoRun::Ended, reason.to_owned(), Some(turn))
            );
            assert_eq!(quoted(&ran.read), Some(its_words));
        }

        #[tokio::test(start_paused = true)]
        async fn a_seat_cut_off_in_turn_one_carries_on_and_its_turn_two_is_the_one_after_the_follow_up()
         {
            let ran = council([
                steady(),
                seat(vec![FAILS, says(&unready()), says(&ready_again())]),
                steady(),
            ])
            .await;

            assert_eq!(ran.host.started().len(), 3);
            let to: Vec<usize> = ran.sent.iter().map(|(seat, _, _)| *seat).collect();
            assert_eq!(to, [2, 1, 2, 3]);
            assert_eq!(
                ran.sent[0].2,
                Message {
                    line: WORDS.to_owned(),
                    body: None
                }
            );
            for (_, _, message) in &ran.sent[1..] {
                assert_eq!(message.line, council::follow_up_line(3));
            }
            let done = done(ran.read);
            assert!(!done.clean_pass);
            let second = &done.seats[1];
            assert_eq!(second.turn_one, unready());
            assert_eq!(second.turn_two, Some(ready_again()));
            let ready: Vec<bool> = second.verdicts.iter().map(|v| v.ready).collect();
            assert_eq!(ready, [false, true]);
            for steady in [&done.seats[0], &done.seats[2]] {
                assert_eq!(steady.turn_one, yes());
                assert_eq!(steady.turn_two, Some(yes()));
            }
        }

        #[tokio::test(start_paused = true)]
        async fn a_seat_cut_off_in_turn_two_carries_on_and_its_turn_two_is_the_answer_to_the_retry()
        {
            let ran = council([
                steady(),
                seat(vec![says(&unready()), FAILS, says(&ready_again())]),
                steady(),
            ])
            .await;

            let to: Vec<usize> = ran.sent.iter().map(|(seat, _, _)| *seat).collect();
            assert_eq!(to, [1, 2, 3, 2]);
            assert_eq!(ran.sent[3].2.line, WORDS);
            let done = done(ran.read);
            let second = &done.seats[1];
            assert_eq!(second.turn_one, unready());
            assert_eq!(second.turn_two, Some(ready_again()));
            let ready: Vec<bool> = second.verdicts.iter().map(|v| v.ready).collect();
            assert_eq!(ready, [false, true]);
        }

        #[tokio::test(start_paused = true)]
        async fn a_seat_has_three_retries_in_each_turn_of_the_review() {
            let ran = council([
                steady(),
                seat(vec![
                    FAILS,
                    FAILS,
                    FAILS,
                    says(&unready()),
                    FAILS,
                    FAILS,
                    FAILS,
                    says(&ready_again()),
                ]),
                steady(),
            ])
            .await;

            assert_eq!(ran.retries().len(), 6);
            let done = done(ran.read);
            assert_eq!(done.seats[1].turn_one, unready());
            assert_eq!(done.seats[1].turn_two, Some(ready_again()));
        }

        #[tokio::test(start_paused = true)]
        async fn two_seats_cut_off_together_each_have_their_own_retries() {
            let ran = council([
                seat(vec![FAILS, FAILS, says(&yes())]),
                seat(vec![FAILS, FAILS, FAILS, says(&yes())]),
                steady(),
            ])
            .await;

            assert_eq!(ran.retries(), [(1, 0), (2, 0), (1, 70), (2, 70), (2, 200)]);
            assert!(done(ran.read).clean_pass);
        }

        #[tokio::test(start_paused = true)]
        async fn the_retries_go_out_none_one_and_two_minutes_after_the_failure_each_answers() {
            let ran = council([
                steady(),
                Seat {
                    takes: Duration::from_secs(20),
                    ..seat(vec![FAILS, FAILS, FAILS, says(&yes())])
                },
                steady(),
            ])
            .await;

            assert_eq!(ran.retries(), [(2, 20), (2, 100), (2, 240)]);
            assert_eq!(ran.took, Duration::from_secs(260));
            assert!(done(ran.read).clean_pass);
        }

        #[tokio::test(start_paused = true)]
        async fn the_other_seats_are_read_while_one_waits_for_its_retry() {
            let ran = council([
                steady(),
                seat(vec![FAILS, FAILS, says(&yes())]),
                Seat {
                    takes: Duration::from_secs(30),
                    ..seat(vec![Turn::Fails("rate_limit")])
                },
            ])
            .await;

            ended_with(&ran, "seat 3's turn 1 failed: rate_limit", "rate_limit", 1);
            assert_eq!(ran.took, Duration::from_secs(30));
            assert_eq!(ran.retries(), [(2, 0)]);
        }

        #[tokio::test(start_paused = true)]
        async fn a_fourth_server_error_in_a_turn_ends_the_review() {
            for turn in [1, 2] {
                let ran = council([
                    steady(),
                    failing_in(turn, &[FAILS, FAILS, FAILS, FAILS, says(&yes())]),
                    steady(),
                ])
                .await;

                ended_with(
                    &ran,
                    &format!("seat 2's turn {turn} failed after 3 retries: server_error"),
                    "server_error",
                    turn,
                );
                assert_eq!(ran.retries(), [(2, 0), (2, 70), (2, 200)]);
            }
        }

        #[tokio::test(start_paused = true)]
        async fn a_failure_of_another_kind_ends_the_review_at_once() {
            for turn in [1, 2] {
                for kind in [
                    "rate_limit",
                    "authentication_failed",
                    "unknown",
                    "API Error: server_error",
                ] {
                    let ran = council([
                        steady(),
                        failing_in(turn, &[Turn::Fails(kind), says(&yes())]),
                        steady(),
                    ])
                    .await;

                    ended_with(
                        &ran,
                        &format!("seat 2's turn {turn} failed: {kind}"),
                        kind,
                        turn,
                    );
                    assert_eq!(ran.retries(), []);
                    assert_eq!(ran.took, Duration::ZERO);
                }
            }
        }

        #[tokio::test(start_paused = true)]
        async fn another_kind_after_a_retry_ends_the_review_with_its_own_reason() {
            let ran = council([
                steady(),
                seat(vec![FAILS, Turn::Fails("rate_limit")]),
                steady(),
            ])
            .await;

            ended_with(&ran, "seat 2's turn 1 failed: rate_limit", "rate_limit", 1);
            assert_eq!(ran.retries(), [(2, 0)]);
        }

        #[tokio::test(start_paused = true)]
        async fn a_seat_gone_when_its_retry_is_due_ended_before_its_answer() {
            for turn in [1, 2] {
                let ran = council([
                    steady(),
                    Seat {
                        refuses: |at| (at >= Duration::from_secs(5)).then_some(Unsent::Gone),
                        ..failing_in(turn, &[FAILS, FAILS])
                    },
                    steady(),
                ])
                .await;

                ended_with(
                    &ran,
                    &format!("seat 2 ended before its turn {turn} answer"),
                    "",
                    turn,
                );
                assert_eq!(ran.took, Duration::from_secs(70));
                assert_eq!(ran.retries(), [(2, 0)]);
            }
        }

        #[tokio::test(start_paused = true)]
        async fn a_retry_that_cannot_be_sent_ends_the_review_with_why() {
            let ran = council([
                steady(),
                Seat {
                    refuses: |_| Some(Unsent::Failed("the terminal is closed".to_owned())),
                    ..seat(vec![FAILS])
                },
                steady(),
            ])
            .await;

            ended_with(
                &ran,
                "seat 2 was not sent its turn 1 retry: the terminal is closed",
                "the terminal is closed",
                1,
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_turn_two_that_cannot_be_sent_ends_the_review_with_why() {
            let ran = council([
                seat(vec![says(&unready())]),
                Seat {
                    refuses: |_| Some(Unsent::Failed("the terminal is closed".to_owned())),
                    ..steady()
                },
                steady(),
            ])
            .await;

            ended_with(
                &ran,
                "seat 2 was not sent its turn 2: the terminal is closed",
                "the terminal is closed",
                2,
            );
        }

        #[tokio::test(start_paused = true)]
        async fn a_retry_refused_as_busy_is_sent_at_a_later_look_and_logged_once() {
            let logged = Logged::default();
            let _capture = logged.capture();

            let ran = council([
                steady(),
                Seat {
                    refuses: |at| (at < Duration::from_secs(25)).then_some(Unsent::Busy),
                    ..seat(vec![FAILS, says(&yes())])
                },
                steady(),
            ])
            .await;

            assert_eq!(ran.retries(), [(2, 30)]);
            assert!(done(ran.read).clean_pass);
            assert_eq!(logged.text().lines().count(), 1, "{}", logged.text());
        }

        #[tokio::test(start_paused = true)]
        async fn a_retry_that_waits_does_not_move_the_time_limits() {
            let short = Duration::from_secs(45);
            let long = Duration::from_secs(600);
            let late = "turn 1 did not end in its time";
            for (turn, cap, reason, at) in [(short, long, late, Some(1)), (long, short, CAP, None)]
            {
                let ran = council_within(
                    [steady(), seat(vec![FAILS, FAILS, says(&yes())]), steady()],
                    turn,
                    cap,
                )
                .await;

                assert_eq!(
                    could_not_run(&ran.read),
                    (CouncilNoRun::TimedOut, reason.to_owned(), at)
                );
                assert_eq!(ran.took, short);
                assert_eq!(ran.retries(), [(2, 0)]);
            }
        }

        #[tokio::test(start_paused = true)]
        async fn a_retry_refused_as_busy_does_not_move_the_time_limits() {
            let minutes = |minutes: u64| Duration::from_secs(minutes * 60);
            let late = "turn 1 did not end in its time";
            for (turn, reason, at, took) in [
                (TURN_LIMIT, late, Some(1), minutes(20)),
                (minutes(80), CAP, None, minutes(50)),
            ] {
                let ran = council_within(
                    [
                        steady(),
                        Seat {
                            refuses: |_| Some(Unsent::Busy),
                            ..seat(vec![FAILS])
                        },
                        steady(),
                    ],
                    turn,
                    REVIEW_LIMIT,
                )
                .await;

                assert_eq!(
                    could_not_run(&ran.read),
                    (CouncilNoRun::TimedOut, reason.to_owned(), at)
                );
                assert_eq!(ran.took, took);
                assert_eq!(ran.sent, []);
            }
        }

        #[tokio::test(start_paused = true)]
        async fn a_seat_silent_after_its_retry_runs_out_of_the_same_twenty_minutes() {
            for turn in [1, 2] {
                let ran =
                    council([steady(), failing_in(turn, &[FAILS, FAILS, FAILS]), steady()]).await;

                assert_eq!(
                    could_not_run(&ran.read),
                    (
                        CouncilNoRun::TimedOut,
                        format!("turn {turn} did not end in its time"),
                        Some(turn)
                    )
                );
                assert_eq!(ran.took, TURN_LIMIT);
            }
        }

        #[tokio::test(start_paused = true)]
        async fn each_retry_writes_one_line_with_the_session_the_seat_the_turn_and_its_number() {
            for turn in [1, 2] {
                let logged = Logged::default();
                let _capture = logged.capture();

                let ran = council([
                    steady(),
                    failing_in(turn, &[FAILS, FAILS, FAILS, says(&yes())]),
                    steady(),
                ])
                .await;

                let session = ran.host.started()[1].0;
                let text = logged.text();
                let lines: Vec<&str> = text.lines().collect();
                assert_eq!(lines.len(), 3, "{text}");
                for (line, retry) in lines.iter().zip(1..) {
                    for field in [
                        format!("session={session}"),
                        "seat=2".to_owned(),
                        format!("turn={turn}"),
                        format!("retry={retry}"),
                    ] {
                        assert!(line.contains(&field), "{field}: {line}");
                    }
                }
            }
        }
    }

    mod git_stderr_tail {
        use super::*;

        #[tokio::test]
        async fn a_failed_git_step_warns_with_the_end_of_its_stderr_redacted_and_keeps_its_reason()
        {
            let logged = crate::test_log::Logged::default();
            let _capture = logged.capture();
            let mut command = std::process::Command::new("sh");
            command.args([
                "-c",
                &format!(
                    "printf '%s\\n' 'early line' 'fatal: not our ref at {SECRET}' >&2; exit 128"
                ),
            ]);

            let ran = run(command, "the copy's git fetch").await;

            assert_eq!(ran, Err("the copy's git fetch failed".to_owned()));
            let warnings = logged.warnings();
            assert!(
                warnings
                    .iter()
                    .any(|line| line.contains("the copy's git fetch failed")
                        && line.contains("fatal: not our ref at https://***@github.com/a/b")),
                "{warnings:?}"
            );
            assert!(!logged.text().contains("pw0123"), "{}", logged.text());
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod live_grok_account {
    use foundry_proto::factory::{
        AccountKind, AccountRecord, AccountStatus, FactoryBody, IdentityKey, Plan,
    };
    use foundry_proto::ids::{AccountId, MachineId};

    use super::review_base_fetch::Gate;
    use super::*;

    fn account(gate: &Gate, owner: MachineId, status: AccountStatus) {
        let record = AccountRecord {
            id: AccountId::random(),
            owner,
            provider: Provider::Grok,
            kind: AccountKind::Subscription,
            identity: IdentityKey::new("grok", "ada@example.com"),
            email: "ada@example.com".into(),
            plan: Plan::default(),
            directory: gate.root().join("accounts/ada").display().to_string(),
            default_login: false,
            status,
            at_limit: None,
            removed: false,
        };
        let mut store = gate.store.lock().unwrap();
        store
            .write_own_factory(gate.me, FactoryBody::Account(record))
            .unwrap();
    }

    async fn ready(status: Option<AccountStatus>) -> Result<(), Refused> {
        let gate = Gate::new().await;
        let folder = gate.root().join("accounts/ada");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("auth.json"), r#"{"signed":"in"}"#).unwrap();
        ready_in(&gate, status).await
    }

    async fn ready_in(gate: &Gate, status: Option<AccountStatus>) -> Result<(), Refused> {
        gate.sessions
            .login()
            .hold(gate.me, gate.store.clone(), None);
        if let Some(status) = status {
            account(gate, gate.me, status);
        }
        LiveCouncil::new(gate.workspaces.clone(), gate.sessions.clone())
            .provider_ready(Provider::Grok, None)
            .await
    }

    #[tokio::test]
    async fn a_signed_in_grok_account_lets_the_council_start() {
        assert_eq!(ready(Some(AccountStatus::Ready)).await, Ok(()));
    }

    #[tokio::test]
    async fn a_ready_grok_account_whose_sign_in_file_is_gone_refuses_the_council_in_words() {
        let gate = Gate::new().await;

        assert_eq!(
            ready_in(&gate, Some(AccountStatus::Ready)).await,
            Err(Refused::Account(
                "ada@example.com is signed out on this machine.".into()
            ))
        );
    }

    #[tokio::test]
    async fn no_grok_account_and_a_signed_out_one_each_refuse_the_council_in_words() {
        for (status, why) in [
            (None, "No Grok account on this machine."),
            (
                Some(AccountStatus::SignedOut),
                "ada@example.com is signed out on this machine.",
            ),
        ] {
            assert_eq!(ready(status).await, Err(Refused::Account(why.into())));
        }
    }
}
