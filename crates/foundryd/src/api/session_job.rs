use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use foundry_proto::ids::{SessionId, WorkspaceId};
use futures::future::BoxFuture;
use serde::de::DeserializeOwned;

use super::jobs::Jobs;
use crate::factory::messages::Message;
use crate::plain_file::{WHOLE, read_plain};
pub(crate) use crate::seats::Look;
use crate::secrets::redact;
use crate::sessions::factory::ArbiterStart;
use crate::sessions::{SessionError, Sessions};
use crate::workspaces::{WorkspaceError, Workspaces};

pub(super) type Running = Jobs<(String, String), Arc<AtomicBool>>;

#[derive(Debug)]
pub(crate) struct Unprepared {
    pub(super) worktree: Option<PathBuf>,
    pub(super) why: String,
}

pub(crate) trait Kind: Send + Sync + 'static {
    type Files: Send + 'static;

    const RESULT_PATH: &'static str;
    const RESULT_WRITING: &'static str;
    const STOPPED: &'static str;
    const STOPPED_NOT_ENDED: &'static str;
    const NOT_ENDED: &'static str;

    fn write_files(
        worktree: &Path,
        files: &Self::Files,
    ) -> impl Future<Output = Result<(), String>> + Send;

    fn start_session(
        &self,
        sessions: &Sessions,
        workspace: WorkspaceId,
        worktree: &Path,
        start: ArbiterStart,
        first: Message,
    ) -> impl Future<Output = Result<SessionId, SessionError>> + Send;
}

pub(crate) trait SessionHost<K: Kind>: Send + Sync + 'static {
    fn prepare(
        &self,
        workspace: WorkspaceId,
        files: K::Files,
    ) -> BoxFuture<'static, Result<PathBuf, Unprepared>>;

    fn start(
        &self,
        workspace: WorkspaceId,
        start: ArbiterStart,
        first: Message,
        stopped: Arc<AtomicBool>,
    ) -> BoxFuture<'static, Result<SessionId, String>>;

    fn look(&self, session: SessionId) -> BoxFuture<'static, Look>;

    fn transcript(&self, session: SessionId) -> Option<String>;

    fn end(&self, workspace: WorkspaceId) -> BoxFuture<'static, ()>;
}

pub(crate) struct LiveHost<K> {
    kind: Arc<K>,
    workspaces: Arc<Workspaces>,
    sessions: Arc<Sessions>,
}

pub(super) enum Failed {
    Workspace(WorkspaceError),
    Session(SessionError),
    Unwritten(PathBuf, String),
    Stopped,
}

impl From<WorkspaceError> for Failed {
    fn from(error: WorkspaceError) -> Self {
        Failed::Workspace(error)
    }
}

impl Failed {
    pub(super) fn said(&self, stopped: &str) -> String {
        match self {
            Failed::Workspace(error) => redact(&error.to_string()),
            Failed::Session(error) => redact(&error.to_string()),
            Failed::Unwritten(_, why) => why.clone(),
            Failed::Stopped => stopped.to_owned(),
        }
    }

    pub(super) fn unprepared(self, stopped: &str) -> Unprepared {
        let why = self.said(stopped);
        let worktree = match self {
            Failed::Unwritten(worktree, _) => Some(worktree),
            Failed::Workspace(_) | Failed::Session(_) | Failed::Stopped => None,
        };
        Unprepared { worktree, why }
    }
}

pub(super) async fn start_unless_stopped<Fut>(
    workspaces: Arc<Workspaces>,
    sessions: Arc<Sessions>,
    workspace: WorkspaceId,
    stopped: Arc<AtomicBool>,
    not_ended: &'static str,
    start: impl FnOnce(Arc<Sessions>, PathBuf) -> Fut + Send + 'static,
) -> Result<SessionId, Failed>
where
    Fut: Future<Output = Result<SessionId, SessionError>> + Send + 'static,
{
    workspaces
        .start_in(workspace, move |worktree| async move {
            if stopped.load(Ordering::SeqCst) {
                return Err(Failed::Stopped);
            }
            let session = start(sessions.clone(), worktree)
                .await
                .map_err(Failed::Session)?;
            if stopped.load(Ordering::SeqCst) {
                end_or_warn(&sessions, workspace, not_ended).await;
                return Err(Failed::Stopped);
            }
            Ok(session)
        })
        .await
}

pub(super) async fn end_or_warn(
    sessions: &Sessions,
    workspace: WorkspaceId,
    not_ended: &'static str,
) {
    if let Err(error) = sessions.end_factory(workspace).await {
        tracing::warn!(%workspace, error = %redact(&error.to_string()), "{not_ended}");
    }
}

impl<K: Kind + Default> LiveHost<K> {
    pub(crate) fn new(workspaces: Arc<Workspaces>, sessions: Arc<Sessions>) -> Self {
        Self {
            kind: Arc::new(K::default()),
            workspaces,
            sessions,
        }
    }
}

impl<K: Kind> SessionHost<K> for LiveHost<K> {
    fn prepare(
        &self,
        workspace: WorkspaceId,
        files: K::Files,
    ) -> BoxFuture<'static, Result<PathBuf, Unprepared>> {
        let workspaces = self.workspaces.clone();
        Box::pin(async move {
            workspaces
                .start_in(workspace, move |worktree| async move {
                    match K::write_files(&worktree, &files).await {
                        Ok(()) => Ok(worktree),
                        Err(why) => Err(Failed::Unwritten(worktree, why)),
                    }
                })
                .await
                .map_err(|failed: Failed| failed.unprepared(K::STOPPED))
        })
    }

    fn start(
        &self,
        workspace: WorkspaceId,
        start: ArbiterStart,
        first: Message,
        stopped: Arc<AtomicBool>,
    ) -> BoxFuture<'static, Result<SessionId, String>> {
        let kind = self.kind.clone();
        let workspaces = self.workspaces.clone();
        let sessions = self.sessions.clone();
        Box::pin(async move {
            start_unless_stopped(
                workspaces,
                sessions,
                workspace,
                stopped,
                K::STOPPED_NOT_ENDED,
                move |sessions, worktree| async move {
                    kind.start_session(&sessions, workspace, &worktree, start, first)
                        .await
                },
            )
            .await
            .map_err(|failed| failed.said(K::STOPPED))
        })
    }

    fn look(&self, session: SessionId) -> BoxFuture<'static, Look> {
        let sessions = self.sessions.clone();
        Box::pin(async move {
            look_at(
                || async {
                    sessions
                        .turn_text(session, 1)
                        .await
                        .map(|turn| turn.message)
                },
                || sessions.all_factory_sessions().contains(&session),
            )
            .await
        })
    }

    fn transcript(&self, session: SessionId) -> Option<String> {
        self.sessions.transcript(session)
    }

    fn end(&self, workspace: WorkspaceId) -> BoxFuture<'static, ()> {
        let sessions = self.sessions.clone();
        Box::pin(async move { end_or_warn(&sessions, workspace, K::NOT_ENDED).await })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Heard {
    NotStarted(String),
    TimedOut,
    NoLastMessage,
    Said {
        message: String,
        transcript: Option<String>,
    },
}

pub(super) struct Reader<K: Kind> {
    pub(super) host: Arc<dyn SessionHost<K>>,
    pub(super) workspace: WorkspaceId,
    pub(super) look_every: Duration,
    pub(super) limit: Duration,
    pub(super) stopped: Arc<AtomicBool>,
}

impl<K: Kind> Reader<K> {
    pub(super) fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    pub(super) async fn hear(&self, start: ArbiterStart, first: Message) -> Heard {
        let ending = Ending {
            host: self.host.clone(),
            workspace: self.workspace,
            ended: false,
        };
        let session = match self
            .host
            .start(self.workspace, start, first, self.stopped.clone())
            .await
        {
            Ok(session) => session,
            Err(why) => {
                ending.skip();
                return Heard::NotStarted(why);
            }
        };
        let looked = tokio::time::timeout(
            self.limit,
            watch(self.look_every, || self.host.look(session)),
        )
        .await;
        let transcript = self.host.transcript(session);
        ending.end().await;
        match looked {
            Err(_) => Heard::TimedOut,
            Ok(Look::Ended(message)) if !message.trim().is_empty() => Heard::Said {
                message,
                transcript,
            },
            Ok(_) => Heard::NoLastMessage,
        }
    }
}

struct Ending<K: Kind> {
    host: Arc<dyn SessionHost<K>>,
    workspace: WorkspaceId,
    ended: bool,
}

impl<K: Kind> Ending<K> {
    fn skip(mut self) {
        self.ended = true;
    }

    async fn end(mut self) {
        self.ended = true;
        let _ = tokio::spawn(self.host.end(self.workspace)).await;
    }
}

impl<K: Kind> Drop for Ending<K> {
    fn drop(&mut self) {
        if !self.ended {
            tokio::spawn(self.host.end(self.workspace));
        }
    }
}

pub(super) async fn look_at<T>(turn_text: impl Fn() -> T, running: impl FnOnce() -> bool) -> Look
where
    T: Future<Output = Option<String>>,
{
    if let Some(message) = turn_text().await {
        return Look::Ended(message);
    }
    if running() {
        return Look::Running;
    }
    match turn_text().await {
        Some(message) => Look::Ended(message),
        None => Look::Gone,
    }
}

pub(super) async fn watch<T>(every: Duration, look: impl Fn() -> T) -> Look
where
    T: Future<Output = Look>,
{
    loop {
        tokio::time::sleep(every).await;
        match look().await {
            Look::Running => {}
            ended => return ended,
        }
    }
}

pub(super) fn begin<Fut>(
    jobs: &Running,
    workspace: WorkspaceId,
    key: (String, String),
    job: impl FnOnce(Arc<AtomicBool>) -> Fut,
) where
    Fut: Future<Output = bool> + Send + 'static,
{
    let done = Arc::new(AtomicBool::new(false));
    let finished = done.clone();
    let held = jobs.clone();
    jobs.begin(workspace, key, done, |stopped| {
        let run = job(stopped.clone());
        tokio::spawn(async move {
            let mut forget = Forget {
                jobs: held,
                workspace,
                mine: stopped,
                armed: true,
            };
            let recorded = run.await;
            finished.store(true, Ordering::SeqCst);
            forget.armed = !recorded;
        })
    });
}

pub(super) fn at_work(jobs: &Running, workspace: WorkspaceId) -> bool {
    working(jobs, workspace, |_, _| true)
}

pub(super) fn at_work_on(
    jobs: &Running,
    workspace: WorkspaceId,
    run: Option<&str>,
    head: &str,
) -> bool {
    working(jobs, workspace, |held_run, held_head| {
        run.is_none_or(|run| held_run == run) && held_head.eq_ignore_ascii_case(head)
    })
}

fn working(
    jobs: &Running,
    workspace: WorkspaceId,
    wanted: impl FnOnce(&str, &str) -> bool,
) -> bool {
    jobs.with(workspace, |(run, head), done| {
        wanted(run, head) && !done.load(Ordering::SeqCst)
    })
    .unwrap_or(false)
}

struct Forget {
    jobs: Running,
    workspace: WorkspaceId,
    mine: Arc<AtomicBool>,
    armed: bool,
}

impl Drop for Forget {
    fn drop(&mut self) {
        if self.armed {
            self.jobs.forget(self.workspace, &self.mine);
        }
    }
}

pub(super) async fn plain_factory(worktree: &Path) -> Result<(), String> {
    let factory = worktree.join(".factory");
    match tokio::fs::symlink_metadata(&factory).await {
        Ok(found) if found.file_type().is_dir() => Ok(()),
        Ok(_) => Err(".factory is not a folder".to_owned()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            tokio::fs::create_dir(&factory)
                .await
                .map_err(|error| format!(".factory cannot be made: {error}"))
        }
        Err(error) => Err(format!(".factory cannot be read: {error}")),
    }
}

pub(super) async fn clear_result(worktree: &Path, path: &str, writing: &str) -> Result<(), String> {
    remove_all(worktree, &[path, writing]).await
}

pub(super) async fn remove_all(worktree: &Path, paths: &[&str]) -> Result<(), String> {
    for path in paths {
        remove_stale(worktree, path).await?;
    }
    Ok(())
}

pub(super) async fn cleared_unless_held<K: Kind>(
    worktree: &Path,
    held: impl Future<Output = bool>,
) -> Result<bool, String> {
    plain_factory(worktree).await?;
    if held.await {
        return Ok(false);
    }
    clear_result(worktree, K::RESULT_PATH, K::RESULT_WRITING).await?;
    Ok(true)
}

pub(super) async fn clear_left_over(worktree: &Path, path: &str) -> Result<(), String> {
    let file = worktree.join(path);
    match tokio::fs::symlink_metadata(file.parent().unwrap_or(worktree)).await {
        Ok(folder) if folder.is_dir() => remove_stale(worktree, path).await,
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("{path} cannot be removed: {error}")),
    }
}

async fn remove_stale(worktree: &Path, path: &str) -> Result<(), String> {
    crate::removal::gone(tokio::fs::remove_file(worktree.join(path)).await)
        .map_err(|error| format!("{path} cannot be removed: {error}"))
}

pub(super) async fn write_new(worktree: &Path, path: &str, bytes: &[u8]) -> Result<(), String> {
    use tokio::io::AsyncWriteExt as _;
    remove_stale(worktree, path).await?;
    let written = async {
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(worktree.join(path))
            .await?;
        file.write_all(bytes).await?;
        file.flush().await
    };
    written
        .await
        .map_err(|error| format!("{path} cannot be written: {error}"))
}

pub(super) async fn write_result<K: Kind>(worktree: &Path, result: &str) -> Result<(), String> {
    put_result(worktree, K::RESULT_PATH, K::RESULT_WRITING, result).await
}

pub(super) async fn put_result(
    worktree: &Path,
    path: &str,
    writing: &str,
    result: &str,
) -> Result<(), String> {
    plain_factory(worktree).await?;
    write_new(worktree, writing, result.as_bytes()).await?;
    tokio::fs::rename(worktree.join(writing), worktree.join(path))
        .await
        .map_err(|error| format!("{path} cannot be written: {error}"))
}

pub(super) async fn holds_result(
    worktree: &Path,
    path: &str,
    ours: impl FnOnce(&str) -> bool,
) -> bool {
    read_text(worktree, path)
        .await
        .is_some_and(|text| ours(&text))
}

pub(super) async fn read_text(worktree: &Path, path: &str) -> Option<String> {
    let plain = read_plain(worktree, path, WHOLE).await.ok()?;
    String::from_utf8(plain.head).ok()
}

pub(super) fn head_line(head: &str) -> String {
    format!("head {head}\n")
}

pub(super) fn first_lines(head: &str, run: &str) -> String {
    format!("{}run {run}\n", head_line(head))
}

pub(super) fn names_head(result: &str, head: &str) -> bool {
    result
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("head "))
        .is_some_and(|named| !head.is_empty() && named.trim_end().eq_ignore_ascii_case(head))
}

pub(super) fn json_result<T: DeserializeOwned>(text: &str, run: &str, head: &str) -> Option<T> {
    if !names_head(text, head) {
        return None;
    }
    let mut lines = text.splitn(3, '\n');
    lines.next()?;
    if lines.next()?.strip_prefix("run ")? != run {
        return None;
    }
    serde_json::from_str(lines.next()?).ok()
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod at_work_tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    use foundry_proto::ids::WorkspaceId;

    use super::{Running, at_work, at_work_on};

    #[tokio::test]
    async fn a_job_is_at_work_on_its_own_run_and_head_until_it_is_done() {
        for finished in [false, true] {
            let (jobs, workspace) = (Running::default(), WorkspaceId::random());
            let key = ("7-1-d1".to_owned(), "ab12".to_owned());
            jobs.begin(workspace, key, Arc::new(AtomicBool::new(finished)), |_| {
                tokio::spawn(std::future::pending())
            });
            let on = |run, head| at_work_on(&jobs, workspace, run, head);

            assert_eq!(at_work(&jobs, workspace), !finished);
            assert_eq!(on(None, "AB12"), !finished);
            assert_eq!(on(Some("7-1-d1"), "ab12"), !finished);
            assert!(!on(Some("7-1-d2"), "ab12"));
            assert!(!on(None, "cd34"));
            assert!(!at_work(&jobs, WorkspaceId::random()));
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod shared_host_and_result {
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use foundry_proto::ids::{MachineId, ProjectId, SessionId, WorkspaceId};

    use super::{Kind, LiveHost, Look, SessionHost as _, look_at, write_result};
    use crate::factory::messages::Message;
    use crate::sessions::factory::ArbiterStart;
    use crate::sessions::{SessionError, Sessions};

    const RESULT: &str = ".factory/kind-result.txt";
    const WRITING: &str = ".factory/kind-result.txt.part";
    const STOPPED: &str = "the kind's job was stopped";

    #[derive(Default)]
    struct Opens {
        stops: Mutex<Option<Arc<AtomicBool>>>,
        opened: Mutex<Option<SessionId>>,
    }

    impl Kind for Opens {
        type Files = ();

        const RESULT_PATH: &'static str = RESULT;
        const RESULT_WRITING: &'static str = WRITING;
        const STOPPED: &'static str = STOPPED;
        const STOPPED_NOT_ENDED: &'static str = "a stopped kind's session did not end";
        const NOT_ENDED: &'static str = "a kind's session did not end";

        async fn write_files(_: &Path, _: &()) -> Result<(), String> {
            Ok(())
        }

        async fn start_session(
            &self,
            _: &Sessions,
            _: WorkspaceId,
            _: &Path,
            _: ArbiterStart,
            _: Message,
        ) -> Result<SessionId, SessionError> {
            let session = SessionId::random();
            *self.opened.lock().unwrap() = Some(session);
            if let Some(stop) = self.stops.lock().unwrap().as_ref() {
                stop.store(true, Ordering::SeqCst);
            }
            Ok(session)
        }
    }

    #[derive(Default)]
    struct Refuses;

    impl Kind for Refuses {
        type Files = ();

        const RESULT_PATH: &'static str = RESULT;
        const RESULT_WRITING: &'static str = WRITING;
        const STOPPED: &'static str = STOPPED;
        const STOPPED_NOT_ENDED: &'static str = "a stopped kind's session did not end";
        const NOT_ENDED: &'static str = "a kind's session did not end";

        async fn write_files(_: &Path, _: &()) -> Result<(), String> {
            Err("the kind's files could not be written".into())
        }

        async fn start_session(
            &self,
            _: &Sessions,
            _: WorkspaceId,
            _: &Path,
            _: ArbiterStart,
            _: Message,
        ) -> Result<SessionId, SessionError> {
            Ok(SessionId::random())
        }
    }

    fn live<K: Kind>(dir: &Path, kind: Arc<K>) -> (LiveHost<K>, WorkspaceId) {
        let me = MachineId::random();
        let store = Arc::new(Mutex::new(
            crate::store::Store::open(dir.join("foundry.db")).expect("a store opens"),
        ));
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
        let sessions = Arc::new(Sessions::new(
            me,
            store.clone(),
            terminals,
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
        crate::lock::lock(&store).apply(&record, me).unwrap();
        let host = LiveHost {
            kind,
            workspaces,
            sessions,
        };
        (host, id)
    }

    fn first() -> (ArbiterStart, Message) {
        (
            ArbiterStart {
                project: ProjectId(uuid::Uuid::from_u128(5)),
                effort: "high".into(),
            },
            Message {
                line: "rule".into(),
                body: None,
            },
        )
    }

    #[tokio::test]
    async fn files_that_cannot_be_written_keep_the_worktree_they_were_written_in() {
        let dir = tempfile::tempdir().unwrap();
        let (host, id) = live(dir.path(), Arc::new(Refuses));
        let worktree = host.workspaces.worktree(id).await.unwrap();

        let prepared = host.prepare(id, ()).await;

        let unprepared = prepared.expect_err("files that cannot be written leave it unprepared");
        assert_eq!(unprepared.worktree, Some(worktree));
        assert_eq!(unprepared.why, "the kind's files could not be written");
    }

    #[tokio::test]
    async fn a_start_stopped_while_it_opens_ends_the_session_it_opened_and_says_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let kind = Arc::new(Opens::default());
        let stopped = Arc::new(AtomicBool::new(false));
        *kind.stops.lock().unwrap() = Some(stopped.clone());
        let (host, id) = live(dir.path(), kind.clone());
        let (start, message) = first();

        let started = host.start(id, start, message, stopped).await;

        assert_eq!(started, Err(STOPPED.to_owned()));
        assert!(kind.opened.lock().unwrap().is_some());
        assert_eq!(host.sessions.factory_ends(id), 1);
    }

    #[tokio::test]
    async fn a_start_already_stopped_opens_nothing_and_ends_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let kind = Arc::new(Opens::default());
        let (host, id) = live(dir.path(), kind.clone());
        let (start, message) = first();

        let started = host
            .start(id, start, message, Arc::new(AtomicBool::new(true)))
            .await;

        assert_eq!(started, Err(STOPPED.to_owned()));
        assert!(kind.opened.lock().unwrap().is_none());
        assert_eq!(host.sessions.factory_ends(id), 0);
    }

    #[tokio::test]
    async fn a_start_left_running_answers_the_session_it_opened() {
        let dir = tempfile::tempdir().unwrap();
        let kind = Arc::new(Opens::default());
        let (host, id) = live(dir.path(), kind.clone());
        let (start, message) = first();

        let started = host
            .start(id, start, message, Arc::new(AtomicBool::new(false)))
            .await;

        assert_eq!(started.ok(), *kind.opened.lock().unwrap());
        assert_eq!(host.sessions.factory_ends(id), 0);
    }

    #[tokio::test]
    async fn a_finished_first_turn_is_read_as_ended_without_asking_whether_it_runs() {
        let looked = look_at(
            || async { Some("the last message".to_owned()) },
            || panic!("a finished turn needs no running check"),
        )
        .await;

        assert_eq!(looked, Look::Ended("the last message".into()));
    }

    #[tokio::test]
    async fn a_turn_that_finishes_as_its_session_leaves_is_read_as_ended() {
        let asked = AtomicBool::new(false);

        let looked = look_at(
            || async {
                asked
                    .swap(true, Ordering::SeqCst)
                    .then(|| "late".to_owned())
            },
            || false,
        )
        .await;

        assert_eq!(looked, Look::Ended("late".into()));
    }

    #[tokio::test]
    async fn a_session_with_no_turn_that_still_runs_is_read_as_running() {
        let looked = look_at(|| async { None }, || true).await;

        assert_eq!(looked, Look::Running);
    }

    #[tokio::test]
    async fn an_unknown_session_is_read_as_gone() {
        let dir = tempfile::tempdir().unwrap();
        let (host, _) = live(dir.path(), Arc::new(Opens::default()));

        assert_eq!(host.look(SessionId::random()).await, Look::Gone);
    }

    #[tokio::test]
    async fn a_session_taken_up_again_has_the_transcript_it_kept() {
        let dir = tempfile::tempdir().unwrap();
        let session = SessionId::random();
        let kept = dir.path().join("sessions").join(session.to_string());
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::write(kept.join("factory"), "director\nconversation\n").unwrap();
        std::fs::write(kept.join("transcript"), "/t/kept.jsonl").unwrap();
        let (host, _) = live(dir.path(), Arc::new(Opens::default()));

        host.sessions.adopt().await;

        assert_eq!(host.transcript(session).as_deref(), Some("/t/kept.jsonl"));
        assert_eq!(host.transcript(SessionId::random()), None);
    }

    #[tokio::test]
    async fn an_end_ends_the_sessions_of_its_own_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let (host, id) = live(dir.path(), Arc::new(Opens::default()));

        host.end(id).await;

        assert_eq!(host.sessions.factory_ends(id), 1);
        assert_eq!(host.sessions.factory_ends(WorkspaceId::random()), 0);
    }

    #[tokio::test]
    async fn a_result_is_written_through_its_part_file_and_renamed_over_the_last() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".factory")).unwrap();
        std::fs::write(dir.path().join(RESULT), "head old\n").unwrap();
        std::fs::write(dir.path().join(WRITING), "half a stale write").unwrap();

        write_result::<Opens>(dir.path(), "head new\n")
            .await
            .unwrap();

        assert_eq!(
            std::fs::read_to_string(dir.path().join(RESULT)).unwrap(),
            "head new\n"
        );
        assert!(!dir.path().join(WRITING).exists());
    }

    #[tokio::test]
    async fn a_result_whose_part_file_cannot_be_written_leaves_the_last_result_alone() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(WRITING).join("held")).unwrap();
        std::fs::write(dir.path().join(RESULT), "head old\n").unwrap();

        let written = write_result::<Opens>(dir.path(), "head new\n").await;

        let said = written.unwrap_err();
        assert!(said.starts_with(WRITING), "{said}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join(RESULT)).unwrap(),
            "head old\n"
        );
    }

    #[tokio::test]
    async fn a_result_makes_the_factory_folder_it_is_written_in() {
        let dir = tempfile::tempdir().unwrap();

        write_result::<Opens>(dir.path(), "head new\n")
            .await
            .unwrap();

        assert_eq!(
            std::fs::read_to_string(dir.path().join(RESULT)).unwrap(),
            "head new\n"
        );
    }
}
