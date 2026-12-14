use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::factory::RunId;
use foundry_proto::ids::{SessionId, WorkspaceId};
use futures::future::BoxFuture;
use tokio::task::JoinHandle;

use crate::factory::arbiter::{self as ruling, Finding, Request, Ruling, Verdict};
use crate::factory::messages::Message;
use crate::factory::worker::RulingStart;
use crate::secrets::redact;
use crate::sessions::factory::ArbiterStart;
use crate::sessions::{SessionError, Sessions};
use crate::sync::lock;
use crate::workspaces::{WorkspaceError, Workspaces};

pub(crate) const RESULT_PATH: &str = ".factory/arbiter-result.txt";
const RESULT_WRITING: &str = ".factory/arbiter-result.txt.part";
const LOOK_EVERY: Duration = Duration::from_secs(10);
const GIT_LIMIT: Duration = Duration::from_secs(120);
const GH_LIMIT: Duration = Duration::from_secs(60);
const HIDDEN: &str = "***";

#[derive(Debug)]
pub(crate) struct Files {
    base: String,
    head: String,
    body: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Look {
    Ended(String),
    Running,
    Gone,
}

pub(crate) trait ArbiterHost: Send + Sync + 'static {
    fn prepare(
        &self,
        workspace: WorkspaceId,
        files: Files,
    ) -> BoxFuture<'static, Result<PathBuf, String>>;

    fn start(
        &self,
        workspace: WorkspaceId,
        start: ArbiterStart,
        first: Message,
        stopped: Arc<AtomicBool>,
    ) -> BoxFuture<'static, Result<SessionId, String>>;

    fn look(&self, session: SessionId) -> BoxFuture<'static, Look>;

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
    Files(String),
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
            Failed::Files(why) => why.clone(),
            Failed::Stopped => "the ruling was stopped".to_owned(),
        }
    }
}

impl ArbiterHost for LiveHost {
    fn prepare(
        &self,
        workspace: WorkspaceId,
        files: Files,
    ) -> BoxFuture<'static, Result<PathBuf, String>> {
        let workspaces = self.workspaces.clone();
        Box::pin(async move {
            workspaces
                .start_in(workspace, move |worktree| async move {
                    write_files(&worktree, &files)
                        .await
                        .map_err(Failed::Files)
                        .map(|()| worktree)
                })
                .await
                .map_err(|failed: Failed| failed.said())
        })
    }

    fn start(
        &self,
        workspace: WorkspaceId,
        start: ArbiterStart,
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
                        .start_arbiter_session(workspace, &worktree, start, first)
                        .await
                        .map_err(Failed::Session)?;
                    if stopped.load(Ordering::SeqCst) {
                        if let Err(error) = sessions.end_factory(workspace).await {
                            tracing::warn!(%workspace, error = %redact(&error.to_string()), "a stopped ruling's arbiter session did not end");
                        }
                        return Err(Failed::Stopped);
                    }
                    Ok(session)
                })
                .await
                .map_err(|failed: Failed| failed.said())
        })
    }

    fn look(&self, session: SessionId) -> BoxFuture<'static, Look> {
        let sessions = self.sessions.clone();
        Box::pin(async move {
            if let Some(turn) = sessions.turn_text(session, 1).await {
                return Look::Ended(turn.message);
            }
            if sessions.all_factory_sessions().contains(&session) {
                return Look::Running;
            }
            match sessions.turn_text(session, 1).await {
                Some(turn) => Look::Ended(turn.message),
                None => Look::Gone,
            }
        })
    }

    fn end(&self, workspace: WorkspaceId) -> BoxFuture<'static, ()> {
        let sessions = self.sessions.clone();
        Box::pin(async move {
            if let Err(error) = sessions.end_factory(workspace).await {
                tracing::warn!(%workspace, error = %redact(&error.to_string()), "an arbiter session did not end");
            }
        })
    }
}

async fn remove_stale(worktree: &Path, path: &str) -> Result<(), String> {
    match tokio::fs::remove_file(worktree.join(path)).await {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("{path} cannot be removed: {error}"))
        }
        _ => Ok(()),
    }
}

pub(crate) async fn write_files(worktree: &Path, files: &Files) -> Result<(), String> {
    remove_stale(worktree, RESULT_PATH).await?;
    remove_stale(worktree, RESULT_WRITING).await?;
    let factory = worktree.join(".factory");
    tokio::fs::create_dir_all(&factory)
        .await
        .map_err(|error| format!(".factory cannot be made: {error}"))?;
    let patch = diff(worktree, &files.base, &files.head).await?;
    tokio::fs::write(worktree.join(ruling::PATCH_PATH), patch)
        .await
        .map_err(|error| format!("{} cannot be written: {error}", ruling::PATCH_PATH))?;
    tokio::fs::write(worktree.join(ruling::BODY_PATH), &files.body)
        .await
        .map_err(|error| format!("{} cannot be written: {error}", ruling::BODY_PATH))
}

async fn diff(worktree: &Path, base: &str, head: &str) -> Result<Vec<u8>, String> {
    let mut command = std::process::Command::new("git");
    command.env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    crate::git_auth::harden(&mut command);
    command
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args([
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            &format!("{base}...{head}"),
        ])
        .current_dir(worktree)
        .stdin(Stdio::null());
    let mut command = tokio::process::Command::from(command);
    match crate::process::output_within(&mut command, GIT_LIMIT).await {
        None => Err("the patch's git diff did not finish in time".to_owned()),
        Some(Err(_)) => Err("the patch's git diff could not run".to_owned()),
        Some(Ok(out)) if out.status.success() => Ok(out.stdout),
        Some(Ok(_)) => Err("the patch's git diff failed".to_owned()),
    }
}

pub(crate) fn names_head(result: &str, head: &str) -> bool {
    result
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("head "))
        .is_some_and(|named| !head.is_empty() && named.trim_end().eq_ignore_ascii_case(head))
}

fn number<T: std::str::FromStr>(text: &str) -> Option<T> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

pub(crate) fn run_name(repo: &str, run: &str) -> Option<(RunId, u32)> {
    let mut parts = run.split('-');
    let issue: u64 = number(parts.next()?)?;
    let attempt: u32 = number(parts.next()?)?;
    let k: u32 = number(parts.next()?.strip_prefix('a')?)?;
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

struct Entry {
    run: String,
    head: String,
    stopped: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
    task: JoinHandle<()>,
}

impl Entry {
    fn stop(self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.task.abort();
    }
}

#[derive(Clone)]
pub(crate) struct Rulings {
    host: Arc<dyn ArbiterHost>,
    entries: Arc<Mutex<HashMap<WorkspaceId, Entry>>>,
    gh: PathBuf,
    look_every: Duration,
    limit: Duration,
}

impl Rulings {
    pub(crate) fn new(host: Arc<dyn ArbiterHost>) -> Self {
        Self {
            host,
            entries: Arc::default(),
            gh: PathBuf::from("gh"),
            look_every: LOOK_EVERY,
            limit: ruling::TIME_LIMIT,
        }
    }

    pub(crate) fn has(&self, workspace: WorkspaceId, run: &str, head: &str) -> bool {
        lock(&self.entries)
            .get(&workspace)
            .is_some_and(|entry| entry.run == run && entry.head == head)
    }

    pub(crate) fn running(&self, workspace: WorkspaceId, head: &str) -> bool {
        lock(&self.entries).get(&workspace).is_some_and(|entry| {
            entry.head.eq_ignore_ascii_case(head) && !entry.done.load(Ordering::SeqCst)
        })
    }

    pub(crate) fn stop(&self, workspace: WorkspaceId) -> bool {
        match lock(&self.entries).remove(&workspace) {
            Some(entry) => {
                entry.stop();
                true
            }
            None => false,
        }
    }

    pub(crate) fn begin(&self, workspace: WorkspaceId, start: RulingStart) {
        let mut entries = lock(&self.entries);
        if entries
            .get(&workspace)
            .is_some_and(|entry| entry.run == start.run && entry.head == start.head)
        {
            return;
        }
        if let Some(old) = entries.remove(&workspace) {
            old.stop();
        }
        let stopped = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let (run, head) = (start.run.clone(), start.head.clone());
        let job = Job {
            workspace,
            start,
            host: self.host.clone(),
            gh: self.gh.clone(),
            look_every: self.look_every,
            limit: self.limit,
            stopped: stopped.clone(),
        };
        let finished = done.clone();
        let task = tokio::spawn(async move {
            job.run().await;
            finished.store(true, Ordering::SeqCst);
        });
        entries.insert(
            workspace,
            Entry {
                run,
                head,
                stopped,
                done,
                task,
            },
        );
    }
}

struct Job {
    workspace: WorkspaceId,
    start: RulingStart,
    host: Arc<dyn ArbiterHost>,
    gh: PathBuf,
    look_every: Duration,
    limit: Duration,
    stopped: Arc<AtomicBool>,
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

    async fn run(self) {
        let workspace = self.workspace;
        let Some((run, k)) = run_name(&self.start.repo, &self.start.run) else {
            tracing::warn!(%workspace, "a ruling's run name is not a ruling's name");
            return;
        };
        let Some(ids) = disputed_ids(&self.start.findings) else {
            tracing::warn!(%workspace, "a ruling came with no finding it can read");
            return;
        };
        let worktree = match self.host.prepare(workspace, self.files(run.issue())).await {
            Ok(worktree) => worktree,
            Err(why) => {
                tracing::warn!(%workspace, why = %self.hide(&why), "a ruling's files could not be written");
                return;
            }
        };
        let mut result = format!("head {}\n", self.start.head);
        let ended = self
            .rule(workspace, &worktree, &run, k, &ids, &mut result)
            .await;
        if self.stopped() {
            return;
        }
        if let Some(failure) = ended {
            result.push_str(&format!("failed {failure}\n"));
        }
        if let Err(error) = write_result(&worktree, &result).await {
            tracing::warn!(%workspace, %error, "a ruling's result could not be written");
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
            body: ruling::body(&Request {
                issue,
                issue_body: &issue_body,
                title: &title,
                pull_request_body: &pull_request_body,
                findings: &findings,
                message: &message,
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
    ) -> Option<&'static str> {
        if self.start.token.is_empty() {
            return Some("token-missing");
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
                return Some("session-not-started");
            }
        };
        let looked = tokio::time::timeout(self.limit, self.watch(session)).await;
        self.host.end(workspace).await;
        let message = match looked {
            Err(_) => return Some("timed-out"),
            Ok(Look::Ended(message)) if !message.trim().is_empty() => message,
            Ok(_) => return Some("no-last-message"),
        };
        let rulings = ruling::rulings(&self.hide(&message), ids);
        for found in &rulings {
            result.push_str(&format!(
                "ruling {} {}: {}\n",
                found.id,
                found.verdict.word(),
                found.reason
            ));
        }
        if self.stopped() || rulings.iter().any(|r| r.verdict == Verdict::Unsure) {
            return None;
        }
        match self.post(worktree, run, k, &rulings, ids).await {
            Posted::Url(url) => {
                result.push_str(&format!("comment {url}\n"));
                None
            }
            Posted::Refused => Some("comment-refused"),
        }
    }

    async fn watch(&self, session: SessionId) -> Look {
        loop {
            tokio::time::sleep(self.look_every).await;
            match self.host.look(session).await {
                Look::Running => {}
                ended => return ended,
            }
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
        let Some(listed) = self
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
            .await
        else {
            return Posted::Refused;
        };
        listed
            .lines()
            .filter_map(|line| serde_json::from_str::<(String, String, String)>(line).ok())
            .find(|(login, _, body)| {
                login.eq_ignore_ascii_case(&self.start.login)
                    && ruling::read_comment(body, run, k, &self.start.head, ids).is_some()
            })
            .map_or(Posted::Refused, |(_, url, _)| Posted::Url(self.hide(&url)))
    }
}

async fn write_result(worktree: &Path, result: &str) -> std::io::Result<()> {
    let writing = worktree.join(RESULT_WRITING);
    tokio::fs::write(&writing, result).await?;
    tokio::fs::rename(&writing, worktree.join(RESULT_PATH)).await
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use foundry_proto::ids::{ProjectId, SessionId, WorkspaceId};
    use futures::future::BoxFuture;
    use uuid::Uuid;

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
            })
        }

        fn starts(&self) -> usize {
            self.started.lock().unwrap().len()
        }
    }

    impl ArbiterHost for Host {
        fn prepare(
            &self,
            _workspace: WorkspaceId,
            files: Files,
        ) -> BoxFuture<'static, Result<PathBuf, String>> {
            self.prepared.fetch_add(1, Ordering::SeqCst);
            let worktree = self.worktree.clone();
            Box::pin(async move {
                write_files(&worktree, &files).await?;
                Ok(worktree)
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
               if [ -e \"$here/refuse\" ]; then echo \"HTTP 502: bad credentials $GH_TOKEN https://x:$GH_TOKEN@github.com\" >&2; exit 1; fi\n\
               echo 'https://github.com/rawphp/softfac/pull/12#issuecomment-1'; exit 0;;\n\
             *) cat \"$here/comments\" 2>/dev/null; exit 0;;\n\
             esac\n",
        )
        .unwrap();
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut rulings = Rulings::new(host.clone());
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
                    "head {}\nruling f1 wrong: b is used by a\nruling f6 stands: a has no test\ncomment https://github.com/rawphp/softfac/pull/12#issuecomment-1\n",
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

            assert_eq!(rig.gh_log(), "");
            assert_eq!(
                result,
                format!(
                    "head {}\nruling f1 wrong: b is used by a\nruling f6 unsure: a product call\n",
                    rig.repo.head
                )
            );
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
                    format!("head {}\nfailed no-last-message\n", rig.repo.head)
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
                format!("head {}\nfailed timed-out\n", rig.repo.head)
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
                format!("head {}\nfailed token-missing\n", rig.repo.head)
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
                format!("head {}\nfailed session-not-started\n", rig.repo.head)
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
                    "head {}\nruling f1 wrong: b is used by a\nruling f6 wrong: a is tested in t.rs\nfailed comment-refused\n",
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
            rig.comments(&[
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
            assert_eq!(log.matches("\ncall ").count() + 1, 2, "{log}");
            assert!(log.contains("arg --paginate"), "{log}");
        }

        #[tokio::test]
        async fn the_token_reaches_only_the_post_and_the_comment_read_and_nothing_written() {
            let logged = crate::test_log::Logged::everywhere();
            let rig = rig(Script::EndsWith(wrong_both()));
            rig.refuse();
            rig.comments(&[]);
            let start = rig.start();
            assert!(!format!("{start:?}").contains(TOKEN));

            let result = rig.run(start).await;

            let log = rig.gh_log();
            let calls: Vec<&str> = log.lines().filter(|l| l.starts_with("call ")).collect();
            assert_eq!(calls.len(), 2, "{log}");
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
        fn the_session_is_looked_at_every_ten_seconds_for_at_most_thirty_minutes() {
            let rulings = Rulings::new(Host::new(Path::new("/nowhere"), Script::RunsOn));
            assert_eq!(rulings.look_every, Duration::from_secs(10));
            assert_eq!(rulings.limit, TIME_LIMIT);
            assert_eq!(LOOK_EVERY, Duration::from_secs(10));
        }
    }
}
