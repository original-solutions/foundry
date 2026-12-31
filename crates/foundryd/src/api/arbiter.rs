use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::factory::RunId;
use foundry_proto::ids::{SessionId, WorkspaceId};

pub(crate) use super::session_job::Look;
use super::session_job::{
    self, Kind, Running, SessionHost, first_lines, holds_result, names_head, plain_factory,
    read_text, remove_stale, write_new, write_result,
};
use crate::factory::arbiter::{self as ruling, Finding, Request, Ruling, Verdict};
use crate::factory::decision;
use crate::factory::job_failure::JobFailure;
use crate::factory::messages::Message;
use crate::factory::worker::{RulingStart, RulingStop};
use crate::lock::lock;
use crate::secrets::redact;
use crate::sessions::factory::ArbiterStart;
use crate::sessions::{SessionError, Sessions};

pub(super) const RESULT_PATH: &str = crate::factory::worker::FactoryFile::ArbiterResult.path();
const RESULT_WRITING: &str = ".factory/arbiter-result.txt.part";
const COMMENT_PATH: &str = ".factory/arbiter-comment.txt";
const LOOK_EVERY: Duration = Duration::from_secs(10);
const GIT_LIMIT: Duration = Duration::from_secs(120);
const GH_LIMIT: Duration = Duration::from_secs(60);
const HIDDEN: &str = "***";

#[derive(Debug)]
pub(crate) struct Files {
    base: String,
    head: String,
    run: String,
    body: String,
}

#[derive(Default)]
pub(crate) struct Arbiter;

impl Kind for Arbiter {
    type Files = Files;

    const RESULT_PATH: &'static str = RESULT_PATH;
    const RESULT_WRITING: &'static str = RESULT_WRITING;
    const STOPPED: &'static str = "the ruling was stopped";
    const STOPPED_NOT_ENDED: &'static str = "a stopped ruling's arbiter session did not end";
    const NOT_ENDED: &'static str = "an arbiter session did not end";

    async fn write_files(worktree: &Path, files: &Files) -> Result<(), String> {
        write_files(worktree, files).await
    }

    async fn start_session(
        &self,
        sessions: &Sessions,
        workspace: WorkspaceId,
        worktree: &Path,
        start: ArbiterStart,
        first: Message,
    ) -> Result<SessionId, SessionError> {
        sessions
            .start_arbiter_session(workspace, worktree, start, first)
            .await
    }
}

pub(crate) async fn write_files(worktree: &Path, files: &Files) -> Result<(), String> {
    plain_factory(worktree).await?;
    if held(worktree, &files.head, &files.run).await {
        return Ok(());
    }
    remove_stale(worktree, RESULT_PATH).await?;
    remove_stale(worktree, RESULT_WRITING).await?;
    let patch = diff(worktree, &files.base, &files.head).await?;
    write_new(worktree, ruling::PATCH_PATH, &patch).await?;
    write_new(worktree, ruling::BODY_PATH, files.body.as_bytes()).await
}

async fn diff(worktree: &Path, base: &str, head: &str) -> Result<Vec<u8>, String> {
    let mut command = crate::git_auth::isolated("git", worktree);
    command
        .arg("diff")
        .args(crate::git_auth::PLAIN_DIFF)
        .args(["--no-color", &format!("{base}...{head}")]);
    let mut command = tokio::process::Command::from(command);
    match crate::process::output_within(&mut command, GIT_LIMIT).await {
        None => Err("the patch's git diff did not finish in time".to_owned()),
        Some(Err(_)) => Err("the patch's git diff could not run".to_owned()),
        Some(Ok(out)) if out.status.success() => Ok(out.stdout),
        Some(Ok(_)) => Err("the patch's git diff failed".to_owned()),
    }
}

async fn held(worktree: &Path, head: &str, run: &str) -> bool {
    holds_result(worktree, RESULT_PATH, |text| {
        names_head(text, head)
            && text
                .lines()
                .nth(1)
                .is_none_or(|line| line == format!("run {run}") || !line.starts_with("run "))
    })
    .await
}

const TRANSCRIPT: &str = "transcript ";

pub(crate) fn without_transcript(result: &str) -> (String, Option<String>) {
    let mut path = None;
    let mut rest = String::with_capacity(result.len());
    for line in result.split_inclusive('\n') {
        match line.strip_prefix(TRANSCRIPT) {
            Some(named) => path = Some(named.trim_end_matches('\n').to_owned()),
            None => rest.push_str(line),
        }
    }
    (rest, path)
}

pub(crate) fn run_name(repo: &str, run: &str) -> Option<(RunId, u32)> {
    let mut parts = run.split('-');
    let issue: u64 = crate::factory::text::digits(parts.next()?)?;
    let attempt: u32 = crate::factory::text::digits(parts.next()?)?;
    let k: u32 = crate::factory::text::digits(parts.next()?.strip_prefix('a')?)?;
    if parts.next().is_some() || issue == 0 || attempt == 0 || k == 0 {
        return None;
    }
    Some((RunId::new(repo, issue, attempt).ok()?, k))
}

pub(crate) fn disputed_ids(findings: &[String]) -> Option<Vec<String>> {
    if findings.is_empty() {
        return None;
    }
    findings
        .iter()
        .map(|line| Finding::parse(line).map(|finding| finding.id))
        .collect()
}

#[derive(Clone)]
pub(crate) struct Rulings {
    host: Arc<dyn SessionHost<Arbiter>>,
    jobs: Running,
    phases: Arc<Mutex<HashMap<WorkspaceId, Arc<Mutex<Phase>>>>>,
    gh: PathBuf,
    look_every: Duration,
    limit: Duration,
}

impl Rulings {
    pub(crate) fn new(host: Arc<dyn SessionHost<Arbiter>>) -> Self {
        Self {
            host,
            jobs: Running::default(),
            phases: Arc::default(),
            gh: PathBuf::from("gh"),
            look_every: LOOK_EVERY,
            limit: ruling::TIME_LIMIT,
        }
    }

    pub(crate) fn has(&self, workspace: WorkspaceId, run: &str, head: &str) -> bool {
        self.jobs.has(workspace, &(run.to_owned(), head.to_owned()))
    }

    pub(crate) fn running(&self, workspace: WorkspaceId, head: &str) -> bool {
        session_job::at_work_on(&self.jobs, workspace, None, head)
    }

    pub(crate) fn busy(&self, workspace: WorkspaceId) -> bool {
        session_job::at_work(&self.jobs, workspace)
    }

    pub(crate) fn stop(&self, workspace: WorkspaceId) -> bool {
        let mut phases = lock(&self.phases);
        if phases
            .get(&workspace)
            .is_some_and(|phase| *lock(phase) != Phase::Stopped)
        {
            phases.remove(&workspace);
        }
        self.jobs.stop(workspace)
    }

    pub(crate) fn stop_ruling(&self, workspace: WorkspaceId) -> RulingStop {
        let mut phases = lock(&self.phases);
        let phase = phases
            .entry(workspace)
            .or_insert_with(|| Arc::new(Mutex::new(Phase::Stopped)))
            .clone();
        let mut phase = lock(&phase);
        match *phase {
            Phase::Posting => return RulingStop::Posting,
            Phase::Finished => return RulingStop::Finished,
            Phase::Ruling | Phase::Stopped => *phase = Phase::Stopped,
        }
        self.jobs.stop(workspace);
        RulingStop::BeforePost
    }

    pub(crate) fn begin(&self, workspace: WorkspaceId, start: RulingStart) -> bool {
        let mut phases = lock(&self.phases);
        if phases
            .get(&workspace)
            .is_some_and(|phase| *lock(phase) == Phase::Stopped)
        {
            return false;
        }
        let key = (start.run.clone(), start.head.clone());
        let held = self.phases.clone();
        session_job::begin(&self.jobs, workspace, key, |stopped| {
            let phase = Arc::new(Mutex::new(Phase::Ruling));
            phases.insert(workspace, phase.clone());
            let job = Job {
                workspace,
                start,
                host: self.host.clone(),
                gh: self.gh.clone(),
                look_every: self.look_every,
                limit: self.limit,
                stopped,
                phase: phase.clone(),
            };
            async move {
                let recorded = job.run().await;
                let mut phases = lock(&held);
                if *lock(&phase) == Phase::Stopped {
                    return recorded;
                }
                *lock(&phase) = Phase::Finished;
                if !recorded
                    && phases
                        .get(&workspace)
                        .is_some_and(|held| Arc::ptr_eq(held, &phase))
                {
                    phases.remove(&workspace);
                }
                recorded
            }
        });
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Ruling,
    Posting,
    Finished,
    Stopped,
}

struct Job {
    workspace: WorkspaceId,
    start: RulingStart,
    host: Arc<dyn SessionHost<Arbiter>>,
    gh: PathBuf,
    look_every: Duration,
    limit: Duration,
    stopped: Arc<AtomicBool>,
    phase: Arc<Mutex<Phase>>,
}

enum Posted {
    Url(String),
    Refused,
}

impl Job {
    fn hide(&self, text: &str) -> String {
        let token = &self.start.token;
        if token.is_empty() {
            redact(text)
        } else {
            redact(&text.replace(token.as_str(), HIDDEN))
        }
    }

    fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    fn begin_post(&self) -> bool {
        let mut phase = lock(&self.phase);
        if *phase == Phase::Stopped || self.stopped() {
            return false;
        }
        *phase = Phase::Posting;
        true
    }

    async fn run(self) -> bool {
        let workspace = self.workspace;
        let Some((run, k)) = run_name(&self.start.repo, &self.start.run) else {
            tracing::warn!(%workspace, "a ruling's run name is not a ruling's name");
            return false;
        };
        let Some(ids) = disputed_ids(&self.start.findings) else {
            tracing::warn!(%workspace, "a ruling came with no finding it can read");
            return false;
        };
        let worktree = match self.host.prepare(workspace, self.files(run.issue())).await {
            Ok(worktree) => worktree,
            Err(unprepared) => {
                tracing::warn!(%workspace, why = %self.hide(&unprepared.why), "a ruling's files could not be written");
                let Some(worktree) = unprepared.worktree else {
                    return false;
                };
                if self.stopped() {
                    return false;
                }
                let result = format!(
                    "{}failed {}\n",
                    first_lines(&self.start.head, &self.start.run),
                    JobFailure::FilesNotWritten.code()
                );
                return self.record(&worktree, &result).await;
            }
        };
        if held(&worktree, &self.start.head, &self.start.run).await {
            return true;
        }
        let mut result = first_lines(&self.start.head, &self.start.run);
        let ended = self
            .rule(workspace, &worktree, &run, k, &ids, &mut result)
            .await;
        if self.stopped() {
            return false;
        }
        if let Some(failure) = ended {
            result.push_str(&format!("failed {}\n", failure.code()));
        }
        self.record(&worktree, &result).await
    }

    async fn record(&self, worktree: &Path, result: &str) -> bool {
        match write_result::<Arbiter>(worktree, result).await {
            Ok(()) => true,
            Err(error) => {
                let workspace = self.workspace;
                tracing::warn!(%workspace, error = %self.hide(&error), "a ruling's result could not be written");
                false
            }
        }
    }

    fn files(&self, issue: u64) -> Files {
        let hidden = |text: &str| self.hide(text);
        let findings: Vec<String> = self.start.findings.iter().map(|f| hidden(f)).collect();
        let (issue_body, title, pull_request_body, message) = (
            hidden(&self.start.issue_body),
            hidden(&self.start.title),
            hidden(&self.start.pull_request_body),
            hidden(&self.start.message),
        );
        Files {
            base: self.start.base.clone(),
            head: self.start.head.clone(),
            run: self.start.run.clone(),
            body: ruling::body(&Request {
                issue,
                issue_body: &issue_body,
                title: &title,
                pull_request_body: &pull_request_body,
                findings: &findings,
                message: &message,
                unseen_commits: self.start.unseen_commits,
            }),
        }
    }

    async fn rule(
        &self,
        workspace: WorkspaceId,
        worktree: &Path,
        run: &RunId,
        k: u32,
        ids: &[String],
        result: &mut String,
    ) -> Option<JobFailure> {
        if self.start.token.is_empty() {
            return Some(JobFailure::TokenMissing);
        }
        if let Some((url, rulings)) = self.landed(worktree, run, k, ids).await {
            write_rulings(result, &rulings);
            result.push_str(&format!("comment {url}\n"));
            return None;
        }
        let start = ArbiterStart {
            project: self.start.project,
            effort: self.start.effort.clone(),
        };
        let first = Message {
            line: ruling::first_message(ids),
            body: None,
        };
        let session = match self
            .host
            .start(workspace, start, first, self.stopped.clone())
            .await
        {
            Ok(session) => session,
            Err(why) => {
                tracing::warn!(%workspace, why = %self.hide(&why), "an arbiter session did not start");
                return Some(JobFailure::SessionNotStarted);
            }
        };
        let looked = tokio::time::timeout(
            self.limit,
            session_job::watch(self.look_every, || self.host.look(session)),
        )
        .await;
        if let Some(path) = self.host.transcript(session)
            && path.lines().count() == 1
        {
            result.push_str(&format!("{TRANSCRIPT}{path}\n"));
        }
        self.host.end(workspace).await;
        let message = match looked {
            Err(_) => return Some(JobFailure::TimedOut),
            Ok(Look::Ended(message)) if !message.trim().is_empty() => message,
            Ok(_) => return Some(JobFailure::NoLastMessage),
        };
        let rulings = ruling::rulings(&self.hide(&message), ids);
        write_rulings(result, &rulings);
        write_questions(result, &self.hide(&message), &rulings);
        if rulings.iter().any(|r| r.verdict == Verdict::Unsure) || !self.begin_post() {
            return None;
        }
        match self.post(worktree, run, k, &rulings, ids).await {
            Posted::Url(url) => {
                result.push_str(&format!("comment {url}\n"));
                None
            }
            Posted::Refused => Some(JobFailure::CommentRefused),
        }
    }

    fn comments_path(&self) -> String {
        format!(
            "repos/{}/issues/{}/comments",
            self.start.repo, self.start.pull_request
        )
    }

    async fn gh(&self, worktree: &Path, args: &[&str]) -> Option<String> {
        let mut command = tokio::process::Command::new(&self.gh);
        command
            .args(args)
            .current_dir(worktree)
            .env_remove(crate::workspaces::REVIEW_TOKEN_VAR)
            .env_remove(crate::git_auth::TOKEN_VAR)
            .env(crate::git_auth::GH_TOKEN_VAR, &self.start.token)
            .env("NO_COLOR", "1")
            .stdin(Stdio::null());
        crate::git_auth::gh_without_prompts(command.as_std_mut());
        match crate::process::output_within(&mut command, GH_LIMIT).await {
            Some(Ok(out)) if out.status.success() => {
                Some(String::from_utf8_lossy(&out.stdout).into_owned())
            }
            Some(Ok(out)) => {
                tracing::warn!(workspace = %self.workspace, code = ?out.status.code(), "a ruling's gh call failed");
                None
            }
            Some(Err(_)) => {
                tracing::warn!(workspace = %self.workspace, "a ruling's gh call could not run");
                None
            }
            None => {
                tracing::warn!(workspace = %self.workspace, "a ruling's gh call did not finish in time");
                None
            }
        }
    }

    async fn post(
        &self,
        worktree: &Path,
        run: &RunId,
        k: u32,
        rulings: &[Ruling],
        ids: &[String],
    ) -> Posted {
        let comment = ruling::comment(run, k, &self.start.head, rulings);
        if self.start.login.is_empty()
            && let Err(why) = write_new(worktree, COMMENT_PATH, comment.as_bytes()).await
        {
            tracing::warn!(workspace = %self.workspace, why = %self.hide(&why), "a ruling's comment could not be kept, so it was not posted");
            return Posted::Refused;
        }
        let path = self.comments_path();
        let body = format!("body={comment}");
        let posted = self
            .gh(
                worktree,
                &[
                    "api",
                    &path,
                    "--method",
                    "POST",
                    "--raw-field",
                    &body,
                    "--jq",
                    ".html_url",
                ],
            )
            .await
            .map(|out| out.trim().to_owned())
            .filter(|url| !url.is_empty());
        if let Some(url) = posted {
            return Posted::Url(self.hide(&url));
        }
        if self.stopped() {
            return Posted::Refused;
        }
        self.landed(worktree, run, k, ids)
            .await
            .map_or(Posted::Refused, |(url, _)| Posted::Url(url))
    }

    async fn landed(
        &self,
        worktree: &Path,
        run: &RunId,
        k: u32,
        ids: &[String],
    ) -> Option<(String, Vec<Ruling>)> {
        let sent = match self.start.login.is_empty() {
            true => {
                let sent = read_text(worktree, COMMENT_PATH).await?;
                let rulings = ruling::read_comment(&sent, run, k, &self.start.head, ids)?;
                Some((sent, rulings))
            }
            false => None,
        };
        let path = self.comments_path();
        let listed = self
            .gh(
                worktree,
                &[
                    "api",
                    &path,
                    "--paginate",
                    "--jq",
                    ".[] | [.user.login, .html_url, .body] | @json",
                ],
            )
            .await?;
        listed
            .lines()
            .filter_map(|line| serde_json::from_str::<(String, String, String)>(line).ok())
            .find_map(|(login, url, body)| {
                let body = self.hide(&body);
                let rulings = match &sent {
                    Some((sent, rulings)) => same_text(&body, sent).then(|| rulings.clone()),
                    None if login.eq_ignore_ascii_case(&self.start.login) => {
                        ruling::read_comment(&body, run, k, &self.start.head, ids)
                    }
                    None => None,
                }?;
                Some((self.hide(&url), rulings))
            })
    }
}

fn same_text(one: &str, other: &str) -> bool {
    one.trim_end()
        .lines()
        .map(str::trim_end)
        .eq(other.trim_end().lines().map(str::trim_end))
}

fn write_rulings(result: &mut String, rulings: &[Ruling]) {
    for found in rulings {
        result.push_str(&format!(
            "ruling {} {}: {}\n",
            found.id,
            found.verdict.word(),
            found.reason
        ));
    }
}

fn write_questions(result: &mut String, message: &str, rulings: &[Ruling]) {
    if !decision::speaks(message) {
        return;
    }
    for question in decision::questions(message, rulings) {
        if let Ok(json) = serde_json::to_string(&question) {
            result.push_str(&format!("question {json}\n"));
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use foundry_proto::ids::{ProjectId, SessionId, WorkspaceId};
    use futures::future::BoxFuture;
    use uuid::Uuid;

    use super::super::session_job::Unprepared;
    use super::*;
    use crate::factory::arbiter::{BODY_PATH, PATCH_PATH, TIME_LIMIT};
    use crate::factory::messages::Message;
    use crate::factory::worker::RulingStart;
    use crate::sessions::factory::ArbiterStart;

    const TOKEN: &str = "ghs_arbiterToken0123456789abcdefABCDEF";
    const LOGIN: &str = "foundry-arbiter";
    const URL: &str = "https://github.com/rawphp/softfac/pull/12#issuecomment-77";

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

    struct Repo {
        _dir: tempfile::TempDir,
        path: PathBuf,
        base: String,
        head: String,
    }

    fn repo() -> Repo {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tree");
        std::fs::create_dir(&path).unwrap();
        git(&path, &["init", "-q", "-b", "main"]);
        std::fs::write(path.join("a.rs"), "fn a() {}\n").unwrap();
        git(&path, &["add", "."]);
        git(&path, &["commit", "-q", "-m", "base"]);
        let base = git(&path, &["rev-parse", "HEAD"]);
        std::fs::write(path.join("a.rs"), "fn a() { b() }\nfn b() {}\n").unwrap();
        git(&path, &["add", "."]);
        git(&path, &["commit", "-q", "-m", "head"]);
        let head = git(&path, &["rev-parse", "HEAD"]);
        git(&path, &["checkout", "-q", "--detach", &head]);
        Repo {
            _dir: dir,
            path,
            base,
            head,
        }
    }

    #[derive(Clone)]
    enum Script {
        EndsWith(String),
        RunsOn,
        Gone,
        Refused,
    }

    type Started = (WorkspaceId, ArbiterStart, Message, bool, bool);

    struct Host {
        worktree: PathBuf,
        script: Script,
        looks_before_end: usize,
        looks: AtomicUsize,
        ended: AtomicUsize,
        prepared: AtomicUsize,
        started: Mutex<Vec<Started>>,
        transcript: Mutex<Option<String>>,
    }

    impl Host {
        fn new(worktree: &Path, script: Script) -> Arc<Host> {
            Arc::new(Host {
                worktree: worktree.to_path_buf(),
                script,
                looks_before_end: 2,
                looks: AtomicUsize::new(0),
                ended: AtomicUsize::new(0),
                prepared: AtomicUsize::new(0),
                started: Mutex::default(),
                transcript: Mutex::default(),
            })
        }

        fn starts(&self) -> usize {
            self.started.lock().unwrap().len()
        }
    }

    impl SessionHost<Arbiter> for Host {
        fn prepare(
            &self,
            _workspace: WorkspaceId,
            files: Files,
        ) -> BoxFuture<'static, Result<PathBuf, Unprepared>> {
            self.prepared.fetch_add(1, Ordering::SeqCst);
            let worktree = self.worktree.clone();
            Box::pin(async move {
                match write_files(&worktree, &files).await {
                    Ok(()) => Ok(worktree),
                    Err(why) => Err(Unprepared {
                        worktree: Some(worktree),
                        why,
                    }),
                }
            })
        }

        fn start(
            &self,
            workspace: WorkspaceId,
            start: ArbiterStart,
            first: Message,
            _stopped: Arc<AtomicBool>,
        ) -> BoxFuture<'static, Result<SessionId, String>> {
            let body = self.worktree.join(BODY_PATH).exists();
            let patch = self.worktree.join(PATCH_PATH).exists();
            self.started
                .lock()
                .unwrap()
                .push((workspace, start, first, body, patch));
            let refused = matches!(self.script, Script::Refused);
            Box::pin(async move {
                if refused {
                    Err("no session could start".to_owned())
                } else {
                    Ok(SessionId(Uuid::from_u128(0x5e5)))
                }
            })
        }

        fn look(&self, _session: SessionId) -> BoxFuture<'static, Look> {
            let seen = self.looks.fetch_add(1, Ordering::SeqCst) + 1;
            let look = match &self.script {
                _ if seen < self.looks_before_end => Look::Running,
                Script::EndsWith(text) => Look::Ended(text.clone()),
                Script::RunsOn | Script::Refused => Look::Running,
                Script::Gone => Look::Gone,
            };
            Box::pin(async move { look })
        }

        fn transcript(&self, session: SessionId) -> Option<String> {
            let running = self.ended.load(Ordering::SeqCst) == 0;
            let path = self.transcript.lock().unwrap().clone();
            path.filter(|_| running && session == SessionId(Uuid::from_u128(0x5e5)))
        }

        fn end(&self, _workspace: WorkspaceId) -> BoxFuture<'static, ()> {
            self.ended.fetch_add(1, Ordering::SeqCst);
            Box::pin(async {})
        }
    }

    struct Rig {
        repo: Repo,
        host: Arc<Host>,
        rulings: Rulings,
        tools: tempfile::TempDir,
    }

    const WS: WorkspaceId = WorkspaceId(Uuid::from_u128(0xa1));

    fn rig(script: Script) -> Rig {
        let repo = repo();
        let host = Host::new(&repo.path, script);
        let tools = tempfile::tempdir().unwrap();
        let gh = tools.path().join("gh");
        std::fs::write(
            &gh,
            "#!/bin/sh\nhere=\"$(dirname \"$0\")\"\n\
             printf 'call GH_TOKEN=%s GITHUB_TOKEN=%s FOUNDRY_GIT_TOKEN=%s\\n' \"${GH_TOKEN-unset}\" \"${GITHUB_TOKEN-unset}\" \"${FOUNDRY_GIT_TOKEN-unset}\" >> \"$here/gh.log\"\n\
             for a in \"$@\"; do printf 'arg %s\\n' \"$a\" >> \"$here/gh.log\"; done\n\
             case \" $* \" in\n\
             *' --method POST '*)\n\
               if [ -e \"$here/slow\" ]; then : > \"$here/posting\"; while [ -e \"$here/slow\" ]; do sleep 0.01; done; fi\n\
               if [ -e \"$here/refuse\" ]; then if [ -e \"$here/lands\" ]; then cp \"$here/lands\" \"$here/comments\"; fi; echo \"HTTP 502: bad credentials $GH_TOKEN https://x:$GH_TOKEN@github.com\" >&2; exit 1; fi\n\
               echo 'https://github.com/rawphp/softfac/pull/12#issuecomment-1'; exit 0;;\n\
             *) cat \"$here/comments\" 2>/dev/null; exit 0;;\n\
             esac\n",
        )
        .unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let shared: Arc<dyn SessionHost<Arbiter>> = host.clone();
        let mut rulings = Rulings::new(shared);
        rulings.gh = gh;
        rulings.look_every = Duration::from_millis(5);
        Rig {
            repo,
            host,
            rulings,
            tools,
        }
    }

    impl Rig {
        fn start(&self) -> RulingStart {
            RulingStart {
                project: ProjectId(Uuid::from_u128(5)),
                effort: "high".into(),
                token: TOKEN.into(),
                login: LOGIN.into(),
                repo: "rawphp/softfac".into(),
                pull_request: 12,
                issue_body: "Make the widget turn.".into(),
                title: "feat: the widget turns".into(),
                pull_request_body: "Closes #9".into(),
                findings: vec![
                    "f1 | blocker | src/a.rs:3 | b is unused | remove b".into(),
                    "f6 | action | src/a.rs:1 | a has no test | add one".into(),
                ],
                message: format!("f1 is wrong and f6 is wrong too. ~~~~ {TOKEN}"),
                base: self.repo.base.clone(),
                head: self.repo.head.clone(),
                run: "9-1-a1".into(),
                unseen_commits: None,
            }
        }

        async fn run(&self, start: RulingStart) -> String {
            let head = start.head.clone();
            self.rulings.begin(WS, start);
            for _ in 0..2000 {
                if !self.rulings.running(WS, &head) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert!(!self.rulings.running(WS, &head), "the ruling never ended");
            self.file(RESULT_PATH)
        }

        fn file(&self, path: &str) -> String {
            std::fs::read_to_string(self.repo.path.join(path)).unwrap_or_default()
        }

        fn gh_log(&self) -> String {
            std::fs::read_to_string(self.tools.path().join("gh.log")).unwrap_or_default()
        }

        fn posts(&self) -> usize {
            self.gh_log().matches("arg POST").count()
        }

        fn comments(&self, lines: &[(&str, &str, &str)]) {
            let text: String = lines
                .iter()
                .map(|(login, url, body)| format!("{}\n", serde_json::json!([login, url, body])))
                .collect();
            std::fs::write(self.tools.path().join("comments"), text).unwrap();
        }

        fn lands(&self, lines: &[(&str, &str, &str)]) {
            self.comments(lines);
            std::fs::rename(
                self.tools.path().join("comments"),
                self.tools.path().join("lands"),
            )
            .unwrap();
        }

        fn refuse(&self) {
            std::fs::write(self.tools.path().join("refuse"), "").unwrap();
        }

        fn marked(&self, head: &str, run: &str) -> String {
            let (run, k) = run_name("rawphp/softfac", run).unwrap();
            crate::factory::arbiter::comment(
                &run,
                k,
                head,
                &crate::factory::arbiter::rulings(&wrong_both(), &ids()),
            )
        }
    }

    fn ids() -> Vec<String> {
        vec!["f1".into(), "f6".into()]
    }

    fn wrong_both() -> String {
        "I read it.\nFACTORY-RULING: f1 wrong: b is used by a\nFACTORY-RULING: f6 wrong: a is tested in t.rs\n".into()
    }

    fn one_stands() -> String {
        "FACTORY-RULING: f1 wrong: b is used by a\nFACTORY-RULING: f6 stands: a has no test\n"
            .into()
    }

    mod a_login_the_build_session_shares {
        use super::*;

        const SAVED: &str = ".factory/arbiter-comment.txt";

        fn unnamed(rig: &Rig) -> RulingStart {
            RulingStart {
                login: String::new(),
                ..rig.start()
            }
        }

        fn posted(rig: &Rig, head: &str, said: &str) -> String {
            let (run, k) = run_name("rawphp/softfac", "9-1-a1").unwrap();
            crate::factory::arbiter::comment(
                &run,
                k,
                head,
                &crate::factory::arbiter::rulings(said, &rig_ids(rig)),
            )
        }

        fn rig_ids(rig: &Rig) -> Vec<String> {
            disputed_ids(&rig.start().findings).unwrap()
        }

        #[tokio::test]
        async fn a_marked_comment_is_no_ruling_and_the_session_is_asked() {
            let rig = rig(Script::EndsWith(one_stands()));
            let forged = posted(&rig, &rig.repo.head, &wrong_both());
            rig.comments(&[(LOGIN, URL, &forged)]);

            let result = rig.run(unnamed(&rig)).await;

            assert_eq!(rig.host.starts(), 1);
            assert!(
                result.contains("ruling f6 stands: a has no test\n"),
                "{result}"
            );
            assert!(!result.contains(URL), "{result}");
            assert_eq!(rig.posts(), 1);
        }

        #[tokio::test]
        async fn a_refused_post_takes_only_the_comment_it_sent() {
            let rig = rig(Script::EndsWith(one_stands()));
            rig.refuse();
            let forged = posted(&rig, &rig.repo.head, &wrong_both());
            let sent = posted(&rig, &rig.repo.head, &one_stands());
            rig.lands(&[
                (LOGIN, "https://github.com/x#1", &forged),
                (LOGIN, URL, &format!("{}\r\n", sent.replace('\n', "\r\n"))),
            ]);

            let result = rig.run(unnamed(&rig)).await;

            assert!(result.ends_with(&format!("comment {URL}\n")), "{result}");
            assert!(result.contains("ruling f6 stands: "), "{result}");
        }

        #[tokio::test]
        async fn a_refused_post_with_only_a_forged_comment_there_is_refused() {
            let rig = rig(Script::EndsWith(one_stands()));
            rig.refuse();
            let forged = posted(&rig, &rig.repo.head, &wrong_both());
            rig.lands(&[(LOGIN, URL, &forged)]);

            let result = rig.run(unnamed(&rig)).await;

            assert!(!result.contains(URL), "{result}");
            assert!(result.contains("failed "), "{result}");
        }

        #[tokio::test]
        async fn a_ruling_started_again_after_its_post_records_the_comment_it_sent() {
            let mut rig = rig(Script::EndsWith(one_stands()));
            let first = rig.run(unnamed(&rig)).await;
            assert_eq!((rig.host.starts(), rig.posts()), (1, 1));
            let sent = posted(&rig, &rig.repo.head, &one_stands());
            assert_eq!(rig.file(SAVED), sent);
            std::fs::remove_file(rig.repo.path.join(RESULT_PATH)).unwrap();
            let forged = posted(&rig, &rig.repo.head, &wrong_both());
            rig.comments(&[
                (LOGIN, "https://github.com/x#1", &forged),
                (LOGIN, URL, &sent),
            ]);
            let mut restarted = Rulings::new(rig.host.clone());
            restarted.gh = rig.tools.path().join("gh");
            restarted.look_every = Duration::from_millis(5);
            rig.rulings = restarted;

            let again = rig.run(unnamed(&rig)).await;

            assert_eq!((rig.host.starts(), rig.posts()), (1, 1));
            assert_eq!(
                again,
                first.replace(
                    "https://github.com/rawphp/softfac/pull/12#issuecomment-1\n",
                    &format!("{URL}\n")
                )
            );
        }

        #[tokio::test]
        async fn a_kept_comment_for_another_head_is_no_ruling() {
            let rig = rig(Script::EndsWith(one_stands()));
            let other = posted(&rig, &"0".repeat(40), &wrong_both());
            std::fs::create_dir_all(rig.repo.path.join(".factory")).unwrap();
            std::fs::write(rig.repo.path.join(SAVED), &other).unwrap();
            rig.comments(&[(LOGIN, URL, &other)]);

            let result = rig.run(unnamed(&rig)).await;

            assert_eq!(rig.host.starts(), 1);
            assert!(!result.contains(URL), "{result}");
        }

        #[tokio::test]
        async fn a_comment_that_can_not_be_kept_is_not_posted() {
            let rig = rig(Script::EndsWith(one_stands()));
            std::fs::create_dir_all(rig.repo.path.join(SAVED).join("held")).unwrap();

            let result = rig.run(unnamed(&rig)).await;

            assert_eq!((rig.host.starts(), rig.posts()), (1, 0));
            assert!(result.contains("failed "), "{result}");
            assert!(!result.contains(URL), "{result}");
        }

        #[tokio::test]
        async fn a_named_login_keeps_no_copy() {
            let rig = rig(Script::EndsWith(one_stands()));

            rig.run(rig.start()).await;

            assert!(!rig.repo.path.join(SAVED).exists());
        }
    }

    mod transcript {
        use super::*;

        #[tokio::test]
        async fn a_result_names_the_newest_transcript_its_session_had_before_it_was_ended() {
            let rig = rig(Script::EndsWith(one_stands()));
            *rig.host.transcript.lock().unwrap() = Some("/t/newest.jsonl".into());

            let text = rig.run(rig.start()).await;

            let (plain, path) = without_transcript(&text);
            assert_eq!(path.as_deref(), Some("/t/newest.jsonl"), "{text}");
            assert!(!plain.contains("newest"), "{plain}");
            assert!(
                plain.contains("ruling f1 wrong: b is used by a\n"),
                "{plain}"
            );
            assert_eq!(rig.host.ended.load(Ordering::SeqCst), 1);
        }

        #[tokio::test]
        async fn a_ruling_whose_session_said_nothing_still_names_its_transcript() {
            let rig = rig(Script::Gone);
            *rig.host.transcript.lock().unwrap() = Some("/t/newest.jsonl".into());

            let text = rig.run(rig.start()).await;

            let (plain, path) = without_transcript(&text);
            assert_eq!(path.as_deref(), Some("/t/newest.jsonl"), "{text}");
            assert!(plain.ends_with("failed no-last-message\n"), "{plain}");
        }

        #[tokio::test]
        async fn a_ruling_whose_session_ran_out_of_time_still_names_its_transcript() {
            let mut rig = rig(Script::RunsOn);
            rig.rulings.limit = Duration::from_millis(60);
            *rig.host.transcript.lock().unwrap() = Some("/t/newest.jsonl".into());

            let text = rig.run(rig.start()).await;

            let (plain, path) = without_transcript(&text);
            assert_eq!(path.as_deref(), Some("/t/newest.jsonl"), "{text}");
            assert!(plain.ends_with("failed timed-out\n"), "{plain}");
        }

        #[tokio::test]
        async fn no_path_and_a_path_of_two_lines_write_no_transcript_line() {
            for path in [None, Some("/t/a\nruling f1 stands: no".to_owned())] {
                let rig = rig(Script::EndsWith(wrong_both()));
                *rig.host.transcript.lock().unwrap() = path;

                let text = rig.run(rig.start()).await;

                assert_eq!(without_transcript(&text), (text.clone(), None));
                assert!(!text.contains("stands"), "{text}");
                assert!(!text.contains("transcript"), "{text}");
            }
        }

        #[test]
        fn a_result_keeps_every_other_line_as_it_was_written() {
            assert_eq!(
                without_transcript("head a\ntranscript /t/x\nruling f1 wrong: transcript /t/y\n"),
                (
                    "head a\nruling f1 wrong: transcript /t/y\n".to_owned(),
                    Some("/t/x".to_owned())
                )
            );
        }
    }

    mod arbiter {
        use super::*;

        #[tokio::test]
        async fn the_body_and_the_patch_are_written_before_the_session_and_hold_no_token() {
            let rig = rig(Script::EndsWith(wrong_both()));

            rig.run(rig.start()).await;

            let started = rig.host.started.lock().unwrap();
            let (_, _, _, body_first, patch_first) = &started[0];
            assert!(
                *body_first && *patch_first,
                "the files came after the session"
            );
            let body = rig.file(BODY_PATH);
            assert!(body.contains("Make the widget turn."), "{body}");
            assert!(body.contains("feat: the widget turns"), "{body}");
            assert!(body.contains("Closes #9"), "{body}");
            assert!(body.contains("f1 | blocker | src/a.rs:3 | b is unused | remove b"));
            assert!(body.contains("f6 | action | src/a.rs:1 | a has no test | add one"));
            assert!(body.contains("~~~~~ unverified"), "{body}");
            assert!(body.contains(PATCH_PATH), "{body}");
            assert!(!body.contains(TOKEN), "{body}");
            let patch = rig.file(PATCH_PATH);
            assert!(patch.contains("+fn b() {}"), "{patch}");
            assert!(patch.contains("-fn a() {}"), "{patch}");
            assert!(!patch.contains(TOKEN));
        }

        #[tokio::test]
        async fn the_body_says_what_the_start_says_the_last_review_saw() {
            for (unseen_commits, said) in [
                (
                    Some(true),
                    "\nThe head has commits the last saved review round did not see.\n",
                ),
                (Some(false), "\nThe last saved review round saw this head: "),
                (
                    None,
                    "\nFoundry does not know whether the last saved review round saw this head.",
                ),
            ] {
                let rig = rig(Script::EndsWith(wrong_both()));
                rig.run(RulingStart {
                    unseen_commits,
                    ..rig.start()
                })
                .await;
                let body = rig.file(BODY_PATH);
                assert!(body.contains(said), "{unseen_commits:?}: {body}");
            }
        }

        #[tokio::test]
        async fn the_patch_is_the_diff_from_the_base_to_the_head_with_no_external_diff_or_textconv()
        {
            let rig = rig(Script::EndsWith(wrong_both()));
            git(&rig.repo.path, &["config", "diff.external", "/bin/false"]);
            git(&rig.repo.path, &["config", "color.diff", "always"]);
            std::fs::write(rig.repo.path.join(".gitattributes"), "*.rs diff=boom\n").unwrap();
            git(
                &rig.repo.path,
                &["config", "diff.boom.textconv", "/bin/false"],
            );

            rig.run(rig.start()).await;

            let patch = rig.file(PATCH_PATH);
            assert!(patch.starts_with("diff --git a/a.rs b/a.rs"), "{patch}");
            assert!(patch.contains("+fn b() {}"), "{patch}");
            assert!(!patch.contains('\u{1b}'), "{patch}");
        }

        #[tokio::test]
        async fn the_session_starts_on_the_project_and_effort_with_the_first_message_typed_as_it_is()
         {
            let rig = rig(Script::EndsWith(wrong_both()));

            rig.run(rig.start()).await;

            let started = rig.host.started.lock().unwrap();
            let (workspace, start, first, _, _) = &started[0];
            assert_eq!(*workspace, WS);
            assert_eq!(start.project, ProjectId(Uuid::from_u128(5)));
            assert_eq!(start.effort, "high");
            assert_eq!(
                *first,
                Message {
                    line: crate::factory::arbiter::first_message(&ids()),
                    body: None,
                }
            );
            assert!(!first.line.contains(TOKEN));
        }

        #[tokio::test]
        async fn the_session_is_looked_at_until_its_turn_ends_and_then_ended() {
            let rig = rig(Script::EndsWith(wrong_both()));

            rig.run(rig.start()).await;

            assert_eq!(rig.host.looks.load(Ordering::SeqCst), 2);
            assert_eq!(rig.host.ended.load(Ordering::SeqCst), 1);
        }

        #[tokio::test]
        async fn no_unsure_posts_one_comment_with_the_settles_the_stands_and_the_marker() {
            let rig = rig(Script::EndsWith(one_stands()));

            let result = rig.run(rig.start()).await;

            assert_eq!(rig.posts(), 1);
            let log = rig.gh_log();
            assert!(
                log.contains("arg repos/rawphp/softfac/issues/12/comments"),
                "{log}"
            );
            let (run, k) = run_name("rawphp/softfac", "9-1-a1").unwrap();
            let expected = crate::factory::arbiter::comment(
                &run,
                k,
                &rig.repo.head,
                &crate::factory::arbiter::rulings(&one_stands(), &ids()),
            );
            assert!(log.contains(&format!("arg body={expected}")), "{log}");
            assert!(expected.contains("settle f1: b is used by a"));
            assert!(expected.contains("Stands:\n- f6: a has no test"));
            assert!(expected.trim_end().ends_with(&format!(
                "<!-- foundry-arbiter 9-1-a1 {} -->",
                rig.repo.head
            )));
            assert_eq!(
                result,
                format!(
                    "head {}\nrun 9-1-a1\nruling f1 wrong: b is used by a\nruling f6 stands: a has no test\ncomment https://github.com/rawphp/softfac/pull/12#issuecomment-1\n",
                    rig.repo.head
                )
            );
        }

        #[tokio::test]
        async fn every_wrong_posts_only_settle_lines() {
            let rig = rig(Script::EndsWith(wrong_both()));

            let result = rig.run(rig.start()).await;

            assert_eq!(rig.posts(), 1);
            let log = rig.gh_log();
            assert!(log.contains("settle f1: b is used by a"), "{log}");
            assert!(log.contains("settle f6: a is tested in t.rs"), "{log}");
            assert!(!log.contains("Stands:"), "{log}");
            assert!(
                result.contains("ruling f6 wrong: a is tested in t.rs\n"),
                "{result}"
            );
        }

        #[tokio::test]
        async fn any_unsure_posts_nothing_and_writes_every_ruling() {
            let text = "FACTORY-RULING: f1 wrong: b is used by a\nFACTORY-RULING: f6 unsure: a product call\n";
            let rig = rig(Script::EndsWith(text.into()));

            let result = rig.run(rig.start()).await;

            assert_eq!(rig.posts(), 0);
            assert_eq!(
                result,
                format!(
                    "head {}\nrun 9-1-a1\nruling f1 wrong: b is used by a\nruling f6 unsure: a product call\n",
                    rig.repo.head
                )
            );
        }

        #[tokio::test]
        async fn a_question_the_director_asked_is_written_after_the_rulings_with_secrets_hidden() {
            let text = format!(
                "FACTORY-RULING: f1 wrong: b is used by a\nFACTORY-RULING: f6 unsure: a product call\nFACTORY-QUESTION: f6: Should {TOKEN} be kept?\nFACTORY-CHOICE: f6 settle: Keep it.\nFACTORY-CHOICE: f6 fix: Drop it.\n"
            );
            let rig = rig(Script::EndsWith(text));

            let result = rig.run(rig.start()).await;

            assert_eq!(rig.posts(), 0);
            let last = result.lines().last().unwrap();
            let question: crate::factory::decision::Question =
                serde_json::from_str(last.strip_prefix("question ").unwrap()).unwrap();
            assert_eq!(question.id, "f6");
            assert_eq!(question.choices.len(), 2);
            assert_eq!(question.choices[0].text, "Keep it.");
            assert!(!result.contains(TOKEN), "{result}");
        }

        #[tokio::test]
        async fn a_ruling_line_for_an_id_not_disputed_is_ignored_and_a_missing_id_is_unsure() {
            let text =
                "FACTORY-RULING: f1 wrong: b is used by a\nFACTORY-RULING: f9 wrong: not asked\n";
            let rig = rig(Script::EndsWith(text.into()));

            let result = rig.run(rig.start()).await;

            assert_eq!(rig.posts(), 0);
            assert!(
                !result
                    .lines()
                    .any(|line| !line.starts_with("head ") && line.contains("f9")),
                "{result}"
            );
            assert!(result.contains("ruling f6 unsure: "), "{result}");
        }

        #[tokio::test]
        async fn the_last_message_has_its_secrets_hidden_before_it_is_read() {
            let text = format!(
                "FACTORY-RULING: f1 wrong: the token {TOKEN} and https://bot:pw0123@github.com/x\nFACTORY-RULING: f6 wrong: fine\n"
            );
            let rig = rig(Script::EndsWith(text));

            let result = rig.run(rig.start()).await;

            assert!(!result.contains(TOKEN), "{result}");
            assert!(!result.contains("pw0123"), "{result}");
            assert!(!rig.gh_log().contains("pw0123"));
            assert!(
                rig.gh_log()
                    .lines()
                    .filter(|line| line.starts_with("arg"))
                    .all(|line| !line.contains(TOKEN)),
                "{}",
                rig.gh_log()
            );
        }

        #[tokio::test]
        async fn a_session_that_ends_with_no_last_message_writes_that_failure() {
            for script in [Script::EndsWith("  \n".into()), Script::Gone] {
                let rig = rig(script);

                let result = rig.run(rig.start()).await;

                assert_eq!(
                    result,
                    format!(
                        "head {}\nrun 9-1-a1\nfailed no-last-message\n",
                        rig.repo.head
                    )
                );
                assert_eq!(rig.posts(), 0);
                assert_eq!(rig.host.ended.load(Ordering::SeqCst), 1);
            }
        }

        #[tokio::test]
        async fn a_session_at_the_time_limit_is_ended_with_a_result_with_no_rulings() {
            let mut rig = rig(Script::RunsOn);
            rig.rulings.limit = Duration::from_millis(60);

            let result = rig.run(rig.start()).await;

            assert_eq!(
                result,
                format!("head {}\nrun 9-1-a1\nfailed timed-out\n", rig.repo.head)
            );
            assert_eq!(rig.host.ended.load(Ordering::SeqCst), 1);
            assert_eq!(rig.posts(), 0);
        }

        #[tokio::test]
        async fn a_missing_token_starts_no_session_and_writes_that_failure() {
            let rig = rig(Script::EndsWith(wrong_both()));

            let result = rig
                .run(RulingStart {
                    token: String::new(),
                    ..rig.start()
                })
                .await;

            assert_eq!(
                result,
                format!("head {}\nrun 9-1-a1\nfailed token-missing\n", rig.repo.head)
            );
            assert_eq!(rig.host.starts(), 0);
            assert_eq!(rig.gh_log(), "");
        }

        #[tokio::test]
        async fn a_session_that_cannot_start_writes_that_failure() {
            let rig = rig(Script::Refused);

            let result = rig.run(rig.start()).await;

            assert_eq!(
                result,
                format!(
                    "head {}\nrun 9-1-a1\nfailed session-not-started\n",
                    rig.repo.head
                )
            );
            assert_eq!(rig.posts(), 0);
        }

        #[tokio::test]
        async fn a_refused_post_with_no_marked_comment_writes_that_failure_and_no_url() {
            let rig = rig(Script::EndsWith(wrong_both()));
            rig.refuse();
            rig.comments(&[]);

            let result = rig.run(rig.start()).await;

            assert_eq!(
                result,
                format!(
                    "head {}\nrun 9-1-a1\nruling f1 wrong: b is used by a\nruling f6 wrong: a is tested in t.rs\nfailed comment-refused\n",
                    rig.repo.head
                )
            );
            assert!(!result.contains("comment "));
        }

        #[tokio::test]
        async fn a_refused_post_whose_comment_landed_is_recorded_as_posted_with_its_url() {
            let rig = rig(Script::EndsWith(wrong_both()));
            rig.refuse();
            let landed = rig.marked(&rig.repo.head, "9-1-a1");
            rig.lands(&[
                ("someone-else", "https://github.com/x#1", &landed),
                (
                    LOGIN,
                    "https://github.com/x#2",
                    &rig.marked(&"0".repeat(40), "9-1-a1"),
                ),
                (
                    LOGIN,
                    "https://github.com/x#3",
                    &rig.marked(&rig.repo.head, "9-1-a2"),
                ),
                ("Foundry-Arbiter", URL, &landed),
            ]);

            let result = rig.run(rig.start()).await;

            assert!(result.ends_with(&format!("comment {URL}\n")), "{result}");
            assert!(!result.contains("failed"), "{result}");
            let log = rig.gh_log();
            assert_eq!(log.matches("\ncall ").count() + 1, 3, "{log}");
            assert_eq!(rig.posts(), 1);
            assert!(log.contains("arg --paginate"), "{log}");
        }

        #[tokio::test]
        async fn the_token_reaches_only_the_comment_reads_and_the_post_and_nothing_written() {
            let logged = crate::test_log::Logged::everywhere();
            let rig = rig(Script::EndsWith(wrong_both()));
            rig.refuse();
            rig.comments(&[]);
            let start = rig.start();
            assert!(!format!("{start:?}").contains(TOKEN));

            let result = rig.run(start).await;

            let log = rig.gh_log();
            let calls: Vec<&str> = log.lines().filter(|l| l.starts_with("call ")).collect();
            assert_eq!(calls.len(), 3, "{log}");
            for call in calls {
                assert_eq!(
                    call,
                    format!("call GH_TOKEN={TOKEN} GITHUB_TOKEN=unset FOUNDRY_GIT_TOKEN=unset")
                );
            }
            assert!(
                log.lines()
                    .filter(|l| !l.starts_with("call "))
                    .all(|l| !l.contains(TOKEN)),
                "{log}"
            );
            for written in [result, rig.file(BODY_PATH), rig.file(PATCH_PATH)] {
                assert!(!written.contains(TOKEN), "{written}");
            }
            let started = rig.host.started.lock().unwrap();
            assert!(!format!("{:?}", started[0].2).contains(TOKEN));
            assert!(!logged.text().contains(TOKEN), "{}", logged.text());
        }

        #[tokio::test]
        async fn a_ruling_for_the_same_run_and_head_is_begun_once() {
            let rig = rig(Script::EndsWith(wrong_both()));

            rig.run(rig.start()).await;
            rig.rulings.begin(WS, rig.start());

            assert!(rig.rulings.has(WS, "9-1-a1", &rig.repo.head));
            assert!(!rig.rulings.has(WS, "9-1-a2", &rig.repo.head));
            assert_eq!(rig.host.starts(), 1);
            assert_eq!(rig.posts(), 1);
        }

        #[tokio::test]
        async fn a_stopped_ruling_is_no_longer_running_and_posts_nothing() {
            let rig = rig(Script::RunsOn);

            rig.rulings.begin(WS, rig.start());
            assert!(rig.rulings.running(WS, &rig.repo.head));
            assert!(!rig.rulings.running(WS, &"0".repeat(40)));
            rig.rulings.stop(WS);

            assert!(!rig.rulings.running(WS, &rig.repo.head));
            assert!(!rig.rulings.has(WS, "9-1-a1", &rig.repo.head));
            tokio::time::sleep(Duration::from_millis(30)).await;
            assert_eq!(rig.posts(), 0);
        }

        #[tokio::test]
        async fn a_factory_folder_the_head_links_elsewhere_is_never_written_through() {
            let rig = rig(Script::EndsWith(wrong_both()));
            let outside = tempfile::tempdir().unwrap();
            std::fs::write(outside.path().join("arbiter-result.txt"), "keep").unwrap();
            std::os::unix::fs::symlink(outside.path(), rig.repo.path.join(".factory")).unwrap();

            rig.run(rig.start()).await;

            let left: Vec<String> = std::fs::read_dir(outside.path())
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            assert_eq!(left, vec!["arbiter-result.txt".to_owned()]);
            assert_eq!(
                std::fs::read_to_string(outside.path().join("arbiter-result.txt")).unwrap(),
                "keep"
            );
            assert_eq!(rig.host.starts(), 0);
            assert_eq!(rig.gh_log(), "");
        }

        #[tokio::test]
        async fn files_the_head_links_out_of_the_worktree_are_replaced_and_their_targets_kept() {
            let rig = rig(Script::EndsWith(wrong_both()));
            let outside = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(rig.repo.path.join(".factory")).unwrap();
            for path in [PATCH_PATH, BODY_PATH, RESULT_PATH, RESULT_WRITING] {
                let target = outside.path().join(Path::new(path).file_name().unwrap());
                std::fs::write(&target, "keep").unwrap();
                std::os::unix::fs::symlink(&target, rig.repo.path.join(path)).unwrap();
            }

            let result = rig.run(rig.start()).await;

            for entry in std::fs::read_dir(outside.path()).unwrap() {
                let entry = entry.unwrap().path();
                assert_eq!(
                    std::fs::read_to_string(&entry).unwrap(),
                    "keep",
                    "{entry:?}"
                );
            }
            for path in [PATCH_PATH, BODY_PATH, RESULT_PATH] {
                let kind = std::fs::symlink_metadata(rig.repo.path.join(path))
                    .unwrap()
                    .file_type();
                assert!(kind.is_file(), "{path}");
            }
            assert!(rig.file(PATCH_PATH).contains("+fn b() {}"));
            assert!(
                result.starts_with(&format!("head {}\n", rig.repo.head)),
                "{result}"
            );
        }

        #[tokio::test]
        async fn files_that_cannot_be_written_leave_that_failure_for_the_head() {
            let rig = rig(Script::EndsWith(wrong_both()));

            let result = rig
                .run(RulingStart {
                    base: "0".repeat(40),
                    ..rig.start()
                })
                .await;

            assert_eq!(
                result,
                format!(
                    "head {}\nrun 9-1-a1\nfailed files-not-written\n",
                    rig.repo.head
                )
            );
            assert_eq!(rig.host.starts(), 0);
            assert_eq!(rig.gh_log(), "");
        }

        #[tokio::test]
        async fn a_ruling_that_leaves_no_result_is_forgotten_so_the_same_start_runs_again() {
            let rig = rig(Script::EndsWith(wrong_both()));
            std::fs::write(rig.repo.path.join(".factory"), "not a folder").unwrap();
            let start = rig.start();

            let result = rig.run(start.clone()).await;

            assert_eq!(result, "");
            assert!(!rig.rulings.has(WS, &start.run, &start.head));
            assert!(!rig.rulings.busy(WS));
            rig.run(start).await;
            assert_eq!(rig.host.prepared.load(Ordering::SeqCst), 2);
        }

        #[tokio::test]
        async fn a_ruling_that_leaves_its_result_is_kept_so_the_same_start_runs_once() {
            let rig = rig(Script::EndsWith(wrong_both()));
            let start = rig.start();

            rig.run(start.clone()).await;

            assert!(rig.rulings.has(WS, &start.run, &start.head));
            rig.run(start).await;
            assert_eq!(rig.host.prepared.load(Ordering::SeqCst), 1);
        }

        #[tokio::test]
        async fn an_earlier_result_naming_the_head_is_gone_once_the_patch_is_written() {
            let rig = rig(Script::RunsOn);
            std::fs::create_dir_all(rig.repo.path.join(".factory")).unwrap();
            let earlier = format!(
                "head {}\nrun 9-1-a1\nruling f1 wrong: b is used by a\ncomment {URL}\n",
                rig.repo.head
            );
            std::fs::write(rig.repo.path.join(RESULT_PATH), &earlier).unwrap();
            std::fs::write(rig.repo.path.join(RESULT_WRITING), &earlier).unwrap();

            rig.rulings.begin(
                WS,
                RulingStart {
                    run: "9-1-a2".into(),
                    ..rig.start()
                },
            );
            for _ in 0..2000 {
                if rig.host.starts() > 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }

            assert_eq!(rig.host.starts(), 1);
            assert!(rig.file(PATCH_PATH).contains("+fn b() {}"));
            assert!(!rig.repo.path.join(RESULT_PATH).exists());
            assert!(!rig.repo.path.join(RESULT_WRITING).exists());
            assert!(rig.rulings.running(WS, &rig.repo.head));
            rig.rulings.stop(WS);
        }

        #[tokio::test]
        async fn a_start_for_another_run_stops_the_running_ruling_so_only_the_new_one_posts() {
            let mut rig = rig(Script::RunsOn);
            rig.rulings.limit = Duration::from_millis(300);
            rig.rulings.begin(WS, rig.start());
            for _ in 0..2000 {
                if rig.host.starts() > 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert_eq!(rig.host.starts(), 1);

            rig.rulings.begin(
                WS,
                RulingStart {
                    run: "9-1-a2".into(),
                    ..rig.start()
                },
            );

            assert!(!rig.rulings.has(WS, "9-1-a1", &rig.repo.head));
            assert!(rig.rulings.has(WS, "9-1-a2", &rig.repo.head));
            for _ in 0..2000 {
                if !rig.file(RESULT_PATH).is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert_eq!(rig.posts(), 0);
            assert_eq!(
                rig.file(RESULT_PATH),
                format!("head {}\nrun 9-1-a2\nfailed timed-out\n", rig.repo.head)
            );
            assert_eq!(rig.host.ended.load(Ordering::SeqCst), 1);
        }

        #[tokio::test]
        async fn a_replaced_ruling_that_exits_leaves_the_new_ruling_in_place() {
            let rig = rig(Script::RunsOn);
            let held = Arc::strong_count(&rig.host);
            rig.rulings.begin(WS, rig.start());
            for _ in 0..2000 {
                if rig.host.starts() > 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert_eq!(rig.host.starts(), 1);
            assert_eq!(Arc::strong_count(&rig.host), held + 1);

            rig.rulings.begin(
                WS,
                RulingStart {
                    run: "9-1-a2".into(),
                    ..rig.start()
                },
            );
            for _ in 0..2000 {
                if rig.host.starts() > 1 && Arc::strong_count(&rig.host) == held + 1 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }

            assert_eq!(rig.host.starts(), 2);
            assert_eq!(Arc::strong_count(&rig.host), held + 1);
            assert!(rig.rulings.has(WS, "9-1-a2", &rig.repo.head));
            assert!(rig.rulings.busy(WS));
            assert!(rig.rulings.running(WS, &rig.repo.head));
        }

        #[tokio::test]
        async fn a_marked_comment_already_on_the_pull_request_is_recorded_and_nothing_is_posted_again()
         {
            let rig = rig(Script::EndsWith(one_stands()));
            rig.comments(&[
                (
                    LOGIN,
                    "https://github.com/x#3",
                    &rig.marked(&rig.repo.head, "9-1-a2"),
                ),
                (
                    "someone-else",
                    "https://github.com/x#1",
                    &rig.marked(&rig.repo.head, "9-1-a1"),
                ),
                (
                    "Foundry-Arbiter",
                    URL,
                    &rig.marked(&rig.repo.head, "9-1-a1"),
                ),
            ]);

            let result = rig.run(rig.start()).await;

            assert_eq!(
                result,
                format!(
                    "head {}\nrun 9-1-a1\nruling f1 wrong: b is used by a\nruling f6 wrong: a is tested in t.rs\ncomment {URL}\n",
                    rig.repo.head
                )
            );
            assert_eq!(rig.posts(), 0);
            assert_eq!(rig.host.starts(), 0);
            let log = rig.gh_log();
            assert!(log.contains("arg --paginate"), "{log}");
        }

        #[test]
        fn the_state_route_reads_the_result_where_the_ruling_writes_it() {
            assert_eq!(
                crate::factory::worker::FactoryFile::ArbiterResult.path(),
                RESULT_PATH
            );
        }

        #[test]
        fn a_result_names_a_head_only_on_its_first_line() {
            let head = "0123456789abcdef0123456789abcdef01234567";
            assert!(names_head(
                &format!("head {head}\nruling f1 wrong: x\n"),
                head
            ));
            assert!(names_head(&format!("head {}\n", head.to_uppercase()), head));
            assert!(!names_head(&format!("head {}\n", "1".repeat(40)), head));
            assert!(!names_head(
                &format!("ruling f1 wrong: head {head}\n"),
                head
            ));
            assert!(!names_head("", head));
        }

        #[test]
        fn a_run_name_is_the_issue_the_attempt_and_the_ruling() {
            let (run, k) = run_name("rawphp/softfac", "1304-2-a3").unwrap();
            assert_eq!((run.issue(), run.attempt(), k), (1304, 2, 3));
            for bad in [
                "1304-2",
                "1304-2-3",
                "x-2-a1",
                "1304-2-a",
                "1304-2-a0",
                "0-1-a1",
                "1-2-a1-x",
            ] {
                assert!(run_name("rawphp/softfac", bad).is_none(), "{bad}");
            }
            assert!(run_name("not a repo", "1-1-a1").is_none());
        }

        #[test]
        fn a_run_name_of_a_prefixed_key_is_its_run_and_its_ruling() {
            let (run, k) = run_name("rawphp/softfac", "ISS-123-2-a3").unwrap();
            assert_eq!(run.to_string(), "rawphp__softfac__ISS-123__2");
            assert_eq!(k, 3);
            assert_eq!(crate::factory::gate::worker_run(&run, k), "ISS-123-2-a3");
            for bad in [
                "ISS-123-a3",
                "iss-123-2-a3",
                "ISS-0123-2-a3",
                "ISS-0-2-a3",
                "ISS-123-0-a3",
                "ISS-123-2-a0",
                "ISS-123-2-d3",
                "ISS-123-2-a3-x",
                "1-123-2-a3",
            ] {
                assert!(run_name("rawphp/softfac", bad).is_none(), "{bad}");
            }
        }

        #[test]
        fn the_session_is_looked_at_every_ten_seconds_for_at_most_thirty_minutes() {
            let rulings = Rulings::new(Host::new(Path::new("/nowhere"), Script::RunsOn));
            assert_eq!(rulings.look_every, Duration::from_secs(10));
            assert_eq!(rulings.limit, TIME_LIMIT);
            assert_eq!(LOOK_EVERY, Duration::from_secs(10));
        }

        mod lost_start_answer {
            use super::*;

            #[tokio::test]
            async fn a_start_sent_again_while_the_ruling_runs_starts_no_second_session_and_posts_nothing()
             {
                let rig = rig(Script::RunsOn);
                rig.rulings.begin(WS, rig.start());
                for _ in 0..2000 {
                    if rig.host.starts() > 0 {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                assert_eq!(rig.host.starts(), 1);

                rig.rulings.begin(WS, rig.start());
                tokio::time::sleep(Duration::from_millis(50)).await;

                assert_eq!(rig.host.starts(), 1);
                assert_eq!(rig.host.ended.load(Ordering::SeqCst), 0);
                assert!(rig.rulings.running(WS, &rig.repo.head));
                assert!(rig.rulings.has(WS, "9-1-a1", &rig.repo.head));
                assert_eq!(rig.posts(), 0);
                rig.rulings.stop(WS);
            }

            #[tokio::test]
            async fn a_result_names_its_run_on_the_line_after_its_head() {
                let rig = rig(Script::EndsWith(wrong_both()));

                let result = rig.run(rig.start()).await;

                assert!(
                    result.starts_with(&format!("head {}\nrun 9-1-a1\nruling ", rig.repo.head)),
                    "{result}"
                );
            }

            #[tokio::test]
            async fn a_start_sent_again_after_a_worker_restart_keeps_the_result_and_starts_no_session()
             {
                let rig = rig(Script::EndsWith(wrong_both()));
                std::fs::create_dir_all(rig.repo.path.join(".factory")).unwrap();
                let finished = format!(
                    "head {}\nrun 9-1-a1\nruling f1 wrong: b is used by a\nruling f6 wrong: a is tested in t.rs\ncomment {URL}\n",
                    rig.repo.head
                );
                std::fs::write(rig.repo.path.join(RESULT_PATH), &finished).unwrap();

                let result = rig.run(rig.start()).await;

                assert_eq!(result, finished);
                assert_eq!(rig.host.starts(), 0);
                assert_eq!(rig.posts(), 0);
                assert_eq!(rig.gh_log(), "");
                assert!(rig.rulings.has(WS, "9-1-a1", &rig.repo.head));
            }

            #[tokio::test]
            async fn a_result_an_earlier_build_wrote_with_no_run_line_is_kept_and_not_ruled_again()
            {
                let rig = rig(Script::EndsWith(wrong_both()));
                std::fs::create_dir_all(rig.repo.path.join(".factory")).unwrap();
                let finished = format!(
                    "head {}\nruling f1 wrong: b is used by a\nruling f6 wrong: a is tested in t.rs\ncomment {URL}\n",
                    rig.repo.head
                );
                std::fs::write(rig.repo.path.join(RESULT_PATH), &finished).unwrap();

                let result = rig.run(rig.start()).await;

                assert_eq!(result, finished);
                assert_eq!(rig.host.starts(), 0);
                assert_eq!(rig.posts(), 0);
                assert_eq!(rig.gh_log(), "");
            }

            #[tokio::test]
            async fn a_failed_result_for_the_run_and_head_is_kept_and_not_ruled_again() {
                let rig = rig(Script::EndsWith(wrong_both()));
                std::fs::create_dir_all(rig.repo.path.join(".factory")).unwrap();
                let finished = format!("head {}\nrun 9-1-a1\nfailed timed-out\n", rig.repo.head);
                std::fs::write(rig.repo.path.join(RESULT_PATH), &finished).unwrap();

                let result = rig.run(rig.start()).await;

                assert_eq!(result, finished);
                assert_eq!(rig.host.starts(), 0);
                assert_eq!(rig.posts(), 0);
            }

            #[tokio::test]
            async fn a_result_for_the_head_that_links_out_of_the_worktree_is_not_kept() {
                let rig = rig(Script::EndsWith(wrong_both()));
                std::fs::create_dir_all(rig.repo.path.join(".factory")).unwrap();
                let outside = tempfile::tempdir().unwrap();
                let target = outside.path().join("arbiter-result.txt");
                std::fs::write(
                    &target,
                    format!("head {}\nrun 9-1-a1\nfailed timed-out\n", rig.repo.head),
                )
                .unwrap();
                std::os::unix::fs::symlink(&target, rig.repo.path.join(RESULT_PATH)).unwrap();

                let result = rig.run(rig.start()).await;

                assert_eq!(rig.host.starts(), 1);
                assert!(result.contains("\nruling f1 wrong: "), "{result}");
            }
        }
    }

    mod ruling_stop {
        use super::*;
        use crate::factory::worker::RulingStop;

        async fn until(rig: &Rig, what: impl Fn(&Rig) -> bool) {
            for _ in 0..2000 {
                if what(rig) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            panic!("it never happened");
        }

        #[tokio::test]
        async fn a_ruling_stopped_before_its_post_answers_before_post_and_never_posts() {
            let rig = rig(Script::RunsOn);
            rig.rulings.begin(WS, rig.start());
            assert!(rig.rulings.running(WS, &rig.repo.head));

            assert_eq!(rig.rulings.stop_ruling(WS), RulingStop::BeforePost);

            assert!(!rig.rulings.running(WS, &rig.repo.head));
            tokio::time::sleep(Duration::from_millis(30)).await;
            assert_eq!(rig.posts(), 0);
            assert_eq!(rig.file(RESULT_PATH), "");
            assert_eq!(rig.rulings.stop_ruling(WS), RulingStop::BeforePost);
        }

        #[tokio::test]
        async fn a_ruling_stopped_while_its_session_runs_on_to_a_verdict_never_posts() {
            let rig = rig(Script::EndsWith(wrong_both()));
            rig.rulings.begin(WS, rig.start());

            assert_eq!(rig.rulings.stop_ruling(WS), RulingStop::BeforePost);

            tokio::time::sleep(Duration::from_millis(60)).await;
            assert_eq!(rig.posts(), 0);
            assert_eq!(rig.file(RESULT_PATH), "");
        }

        #[tokio::test]
        async fn a_ruling_stopped_during_its_post_answers_posting_and_records_the_comment() {
            let rig = rig(Script::EndsWith(wrong_both()));
            std::fs::write(rig.tools.path().join("slow"), "").unwrap();
            rig.rulings.begin(WS, rig.start());
            until(&rig, |rig| rig.tools.path().join("posting").exists()).await;

            assert_eq!(rig.rulings.stop_ruling(WS), RulingStop::Posting);
            std::fs::remove_file(rig.tools.path().join("slow")).unwrap();
            until(&rig, |rig| !rig.rulings.running(WS, &rig.repo.head)).await;

            assert_eq!(rig.posts(), 1);
            let result = rig.file(RESULT_PATH);
            assert!(
                result.contains("comment https://github.com/rawphp/softfac/pull/12#issuecomment-1"),
                "{result}"
            );
            assert_eq!(rig.rulings.stop_ruling(WS), RulingStop::Finished);
        }

        #[tokio::test]
        async fn a_ruling_stopped_after_it_finished_answers_finished_and_keeps_its_result() {
            let rig = rig(Script::EndsWith(wrong_both()));
            let result = rig.run(rig.start()).await;

            assert_eq!(rig.rulings.stop_ruling(WS), RulingStop::Finished);

            assert_eq!(rig.file(RESULT_PATH), result);
            assert!(result.contains("comment "), "{result}");
            assert_eq!(rig.posts(), 1);
        }

        fn job(rig: &Rig, phase: Phase) -> (Job, Arc<Mutex<Phase>>) {
            let phase = Arc::new(Mutex::new(phase));
            let job = Job {
                workspace: WS,
                start: rig.start(),
                host: rig.host.clone(),
                gh: rig.rulings.gh.clone(),
                look_every: rig.rulings.look_every,
                limit: rig.rulings.limit,
                stopped: Arc::new(AtomicBool::new(false)),
                phase: phase.clone(),
            };
            (job, phase)
        }

        #[test]
        fn a_job_whose_phase_is_stopped_declines_its_post_before_its_stop_flag_is_set() {
            let rig = rig(Script::RunsOn);
            let (job, phase) = job(&rig, Phase::Stopped);

            assert!(!job.begin_post());

            assert_eq!(*lock(&phase), Phase::Stopped);
        }

        #[tokio::test]
        async fn a_verdict_reached_after_the_phase_is_stopped_never_posts() {
            let rig = rig(Script::EndsWith(wrong_both()));
            let (job, phase) = job(&rig, Phase::Stopped);

            job.run().await;

            assert_eq!(rig.host.ended.load(Ordering::SeqCst), 1);
            assert_eq!(rig.posts(), 0);
            assert_eq!(*lock(&phase), Phase::Stopped);
        }

        #[test]
        fn a_job_still_ruling_with_no_stop_begins_its_post() {
            let rig = rig(Script::RunsOn);
            let (job, phase) = job(&rig, Phase::Ruling);

            assert!(job.begin_post());

            assert_eq!(*lock(&phase), Phase::Posting);
        }

        #[tokio::test]
        async fn a_start_that_reaches_the_worker_after_a_before_post_stop_starts_no_ruling() {
            let rig = rig(Script::EndsWith(wrong_both()));
            assert_eq!(rig.rulings.stop_ruling(WS), RulingStop::BeforePost);

            assert!(!rig.rulings.begin(WS, rig.start()));

            assert!(!rig.rulings.running(WS, &rig.repo.head));
            tokio::time::sleep(Duration::from_millis(60)).await;
            assert_eq!(rig.posts(), 0);
            assert_eq!(rig.file(RESULT_PATH), "");
            assert_eq!(rig.rulings.stop_ruling(WS), RulingStop::BeforePost);
        }

        #[tokio::test]
        async fn a_start_sent_again_after_a_before_post_stop_starts_no_ruling() {
            let rig = rig(Script::EndsWith(wrong_both()));
            assert!(rig.rulings.begin(WS, rig.start()));
            assert_eq!(rig.rulings.stop_ruling(WS), RulingStop::BeforePost);

            rig.rulings.stop(WS);
            assert!(!rig.rulings.begin(WS, rig.start()));

            assert!(!rig.rulings.running(WS, &rig.repo.head));
            tokio::time::sleep(Duration::from_millis(60)).await;
            assert_eq!(rig.posts(), 0);
            assert_eq!(rig.file(RESULT_PATH), "");
        }

        #[tokio::test]
        async fn a_ruling_ended_during_its_post_leaves_no_phase_behind() {
            let rig = rig(Script::EndsWith(wrong_both()));
            std::fs::write(rig.tools.path().join("slow"), "").unwrap();
            rig.rulings.begin(WS, rig.start());
            until(&rig, |rig| rig.tools.path().join("posting").exists()).await;

            assert!(rig.rulings.stop(WS));

            assert!(!lock(&rig.rulings.phases).contains_key(&WS));
            assert_eq!(rig.rulings.stop_ruling(WS), RulingStop::BeforePost);
            std::fs::remove_file(rig.tools.path().join("slow")).unwrap();
        }

        #[tokio::test]
        async fn a_ruling_that_ends_with_nothing_recorded_leaves_no_phase_behind() {
            let rig = rig(Script::RunsOn);
            let mut start = rig.start();
            start.findings = Vec::new();

            assert!(rig.rulings.begin(WS, start));

            until(&rig, |rig| !rig.rulings.busy(WS)).await;
            until(&rig, |rig| !lock(&rig.rulings.phases).contains_key(&WS)).await;
        }

        #[tokio::test]
        async fn a_ruling_replaced_by_a_new_one_answers_for_the_new_one() {
            let rig = rig(Script::RunsOn);
            rig.rulings.begin(WS, rig.start());
            let mut again = rig.start();
            again.run = "9-1-a2".into();

            assert!(rig.rulings.begin(WS, again));

            assert_eq!(lock(&rig.rulings.phases).len(), 1);
            assert_eq!(rig.rulings.stop_ruling(WS), RulingStop::BeforePost);
        }

        #[tokio::test]
        async fn a_workspace_with_no_ruling_answers_before_post_so_the_factory_searches() {
            let rig = rig(Script::RunsOn);

            assert_eq!(rig.rulings.stop_ruling(WS), RulingStop::BeforePost);
        }
    }
}
