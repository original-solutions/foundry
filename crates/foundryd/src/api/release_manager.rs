use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use foundry_proto::ids::{SessionId, WorkspaceId};
use futures::future::BoxFuture;

use super::arbiter::names_head;
use super::session_job::{
    self, Kind, LiveHost, Running, plain_factory, remove_stale, write_new, write_result,
};
pub(crate) use super::session_job::{Look, Unprepared};
use crate::factory::messages::Message;
use crate::factory::release_manager::{self, Candidate};
use crate::factory::worker::{ReleaseManagerResult, ReleaseManagerStart};
use crate::secrets::redact;
use crate::sessions::factory::ArbiterStart;
use crate::sessions::{SessionError, Sessions};

pub(super) const RESULT_PATH: &str =
    crate::factory::worker::FactoryFile::ReleaseManagerResult.path();

const RESULT_WRITING: &str = ".factory/release-manager-result.txt.part";

const LOOK_EVERY: Duration = Duration::from_secs(10);

const KEY: &str = "release-manager";

const FILES_NOT_WRITTEN: &str = "its files could not be written";
const NOT_STARTED: &str = "its session did not start";
const TIMED_OUT: &str = "it ran past its time limit";
const NO_LAST_MESSAGE: &str = "it ended with no last message";

#[derive(Debug)]
pub(crate) struct Files {
    pub(super) head: String,
    pub(super) body: String,
}

pub(crate) trait ReleaseManagerHost: Send + Sync + 'static {
    fn prepare(
        &self,
        workspace: WorkspaceId,
        files: Files,
    ) -> BoxFuture<'static, Result<PathBuf, Unprepared>>;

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

#[derive(Default)]
pub(crate) struct ReleaseManager;

impl Kind for ReleaseManager {
    type Files = Files;

    const RESULT_PATH: &'static str = RESULT_PATH;
    const RESULT_WRITING: &'static str = RESULT_WRITING;
    const STOPPED: &'static str = "the release manager's job was stopped";
    const STOPPED_NOT_ENDED: &'static str = "a stopped release manager session did not end";
    const NOT_ENDED: &'static str = "a release manager session did not end";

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
            .start_release_manager_session(workspace, worktree, start, first)
            .await
    }
}

impl ReleaseManagerHost for LiveHost<ReleaseManager> {
    fn prepare(
        &self,
        workspace: WorkspaceId,
        files: Files,
    ) -> BoxFuture<'static, Result<PathBuf, Unprepared>> {
        self.prepare_files(workspace, files)
    }

    fn start(
        &self,
        workspace: WorkspaceId,
        start: ArbiterStart,
        first: Message,
        stopped: Arc<AtomicBool>,
    ) -> BoxFuture<'static, Result<SessionId, String>> {
        self.open_session(workspace, start, first, stopped)
    }

    fn look(&self, session: SessionId) -> BoxFuture<'static, Look> {
        self.look_session(session)
    }

    fn end(&self, workspace: WorkspaceId) -> BoxFuture<'static, ()> {
        self.end_sessions(workspace)
    }
}

pub(crate) async fn write_files(worktree: &Path, files: &Files) -> Result<(), String> {
    plain_factory(worktree).await?;
    if held(worktree, &files.head).await {
        return Ok(());
    }
    remove_stale(worktree, RESULT_PATH).await?;
    remove_stale(worktree, RESULT_WRITING).await?;
    write_new(worktree, release_manager::BODY_PATH, files.body.as_bytes()).await
}

async fn held(worktree: &Path, head: &str) -> bool {
    let path = worktree.join(RESULT_PATH);
    let plain = tokio::fs::symlink_metadata(&path)
        .await
        .is_ok_and(|found| found.file_type().is_file());
    plain
        && tokio::fs::read_to_string(&path)
            .await
            .is_ok_and(|text| read_result(&text, head).is_some())
}

pub(crate) fn read_result(text: &str, head: &str) -> Option<ReleaseManagerResult> {
    if !names_head(text, head) {
        return None;
    }
    let (_, json) = text.split_once('\n')?;
    serde_json::from_str(json).ok()
}

fn no_answer(why: &str) -> ReleaseManagerResult {
    ReleaseManagerResult::NoAnswer {
        why: why.to_owned(),
    }
}

fn hidden(candidates: &[Candidate]) -> Vec<Candidate> {
    candidates
        .iter()
        .map(|given| {
            let mut candidate = given.clone();
            candidate.title = redact(&given.title);
            candidate.kind = redact(&given.kind);
            candidate.issue_title = redact(&given.issue_title);
            for changed in &mut candidate.paths {
                changed.path = redact(&changed.path);
            }
            candidate
        })
        .collect()
}

fn key(head: &str) -> (String, String) {
    (KEY.to_owned(), head.to_owned())
}

#[derive(Clone)]
pub(crate) struct ReleaseManagers {
    host: Arc<dyn ReleaseManagerHost>,
    jobs: Running,
    look_every: Duration,
    limit: Duration,
}

impl ReleaseManagers {
    pub(crate) fn new(host: Arc<dyn ReleaseManagerHost>) -> Self {
        Self {
            host,
            jobs: Running::default(),
            look_every: LOOK_EVERY,
            limit: release_manager::TIME_LIMIT,
        }
    }

    pub(crate) fn has(&self, workspace: WorkspaceId, head: &str) -> bool {
        self.jobs.has(workspace, &key(head))
    }

    pub(crate) fn running(&self, workspace: WorkspaceId, head: &str) -> bool {
        self.jobs
            .with(workspace, |(_, held), done| {
                held.eq_ignore_ascii_case(head) && !done.load(Ordering::SeqCst)
            })
            .unwrap_or(false)
    }

    pub(crate) fn begin(&self, workspace: WorkspaceId, start: ReleaseManagerStart) {
        let key = key(&start.head);
        session_job::begin(&self.jobs, workspace, key, |stopped| {
            Job {
                workspace,
                start,
                host: self.host.clone(),
                look_every: self.look_every,
                limit: self.limit,
                stopped,
            }
            .run()
        });
    }

    pub(crate) fn stop(&self, workspace: WorkspaceId) -> bool {
        self.jobs.stop(workspace)
    }
}

struct Ending {
    host: Arc<dyn ReleaseManagerHost>,
    workspace: WorkspaceId,
    ended: bool,
}

impl Ending {
    fn skip(mut self) {
        self.ended = true;
    }

    async fn end(mut self) {
        self.ended = true;
        let _ = tokio::spawn(self.host.end(self.workspace)).await;
    }
}

impl Drop for Ending {
    fn drop(&mut self) {
        if !self.ended {
            tokio::spawn(self.host.end(self.workspace));
        }
    }
}

struct Job {
    workspace: WorkspaceId,
    start: ReleaseManagerStart,
    host: Arc<dyn ReleaseManagerHost>,
    look_every: Duration,
    limit: Duration,
    stopped: Arc<AtomicBool>,
}

impl Job {
    fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    async fn run(self) -> bool {
        let workspace = self.workspace;
        let worktree = match self.host.prepare(workspace, self.files()).await {
            Ok(worktree) => worktree,
            Err(unprepared) => {
                tracing::warn!(%workspace, why = %redact(&unprepared.why), "a release manager's files could not be written");
                let Some(worktree) = unprepared.worktree else {
                    return false;
                };
                if self.stopped() {
                    return false;
                }
                return self.record(&worktree, &no_answer(FILES_NOT_WRITTEN)).await;
            }
        };
        if held(&worktree, &self.start.head).await {
            return true;
        }
        let ended = self.ask(workspace).await;
        if self.stopped() {
            return false;
        }
        self.record(&worktree, &ended).await
    }

    async fn record(&self, worktree: &Path, result: &ReleaseManagerResult) -> bool {
        let workspace = self.workspace;
        let json = match serde_json::to_string(result) {
            Ok(json) => json,
            Err(error) => {
                tracing::warn!(%workspace, %error, "a release manager's result could not be written as JSON");
                return false;
            }
        };
        let text = format!("head {}\n{json}\n", self.start.head);
        match write_result::<ReleaseManager>(worktree, &text).await {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(%workspace, error = %redact(&error), "a release manager's result could not be written");
                false
            }
        }
    }

    fn files(&self) -> Files {
        Files {
            head: self.start.head.clone(),
            body: release_manager::body(&hidden(&self.start.waiting), &hidden(&self.start.testing)),
        }
    }

    async fn ask(&self, workspace: WorkspaceId) -> ReleaseManagerResult {
        let start = ArbiterStart {
            project: self.start.project,
            effort: self.start.effort.clone(),
        };
        let first = Message {
            line: release_manager::first_message(),
            body: None,
        };
        let ending = Ending {
            host: self.host.clone(),
            workspace,
            ended: false,
        };
        let session = match self
            .host
            .start(workspace, start, first, self.stopped.clone())
            .await
        {
            Ok(session) => session,
            Err(why) => {
                ending.skip();
                tracing::warn!(%workspace, why = %redact(&why), "a release manager session did not start");
                return no_answer(NOT_STARTED);
            }
        };
        let looked = tokio::time::timeout(self.limit, self.watch(session)).await;
        ending.end().await;
        let message = match looked {
            Err(_) => return no_answer(TIMED_OUT),
            Ok(Look::Ended(message)) if !message.trim().is_empty() => message,
            Ok(_) => return no_answer(NO_LAST_MESSAGE),
        };
        let waiting: Vec<u64> = self.start.waiting.iter().map(|c| c.number).collect();
        match release_manager::order(&redact(&message), &waiting) {
            Ok(order) => ReleaseManagerResult::Order { order },
            Err(why) => no_answer(why),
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
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use foundry_proto::ids::{ProjectId, SessionId, WorkspaceId};
    use futures::future::BoxFuture;
    use uuid::Uuid;

    use super::*;
    use crate::factory::release_manager::{BODY_PATH, ChangedPath, Placed, TIME_LIMIT};

    const SECRET: &str = "https://bot:pw0123secret@github.com/a/b";

    fn git(dir: &Path, args: &[&str]) {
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
    }

    struct Tree {
        _dir: tempfile::TempDir,
        path: PathBuf,
    }

    fn tree() -> Tree {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tree");
        std::fs::create_dir_all(path.join("src")).unwrap();
        git(&path, &["init", "-q", "-b", "main"]);
        std::fs::write(path.join("src/a.rs"), "fn a() {}\n").unwrap();
        git(&path, &["add", "."]);
        git(&path, &["commit", "-q", "-m", "base"]);
        Tree { _dir: dir, path }
    }

    #[derive(Clone)]
    enum Script {
        EndsWith(String),
        RunsOn,
        Gone,
        Refused,
    }

    type Started = (WorkspaceId, ArbiterStart, Message, bool);

    struct Host {
        worktree: PathBuf,
        script: Script,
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

    impl ReleaseManagerHost for Host {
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
            self.started
                .lock()
                .unwrap()
                .push((workspace, start, first, body));
            let refused = matches!(self.script, Script::Refused);
            Box::pin(async move {
                if refused {
                    Err("no session could start".to_owned())
                } else {
                    Ok(SessionId(Uuid::from_u128(0xd5)))
                }
            })
        }

        fn look(&self, _session: SessionId) -> BoxFuture<'static, Look> {
            let seen = self.looks.fetch_add(1, Ordering::SeqCst) + 1;
            let look = match &self.script {
                _ if seen < 2 => Look::Running,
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

    const WS: WorkspaceId = WorkspaceId(Uuid::from_u128(0xd1));
    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

    struct Rig {
        tree: Tree,
        host: Arc<Host>,
        managers: ReleaseManagers,
    }

    fn rig(script: Script) -> Rig {
        let tree = tree();
        let host = Host::new(&tree.path, script);
        let mut managers = ReleaseManagers::new(host.clone());
        managers.look_every = Duration::from_millis(5);
        Rig {
            tree,
            host,
            managers,
        }
    }

    fn candidate(number: u64, title: &str) -> Candidate {
        Candidate {
            number,
            title: format!("{title} {SECRET}"),
            kind: "feat".into(),
            issue_title: format!("the widget turns {SECRET}"),
            paths: vec![ChangedPath {
                path: format!("src/{number}.rs"),
                added: 4,
                removed: 1,
            }],
            blocks: vec![90 + number],
            waited_minutes: 12,
        }
    }

    fn start() -> ReleaseManagerStart {
        ReleaseManagerStart {
            project: ProjectId(Uuid::from_u128(5)),
            effort: "high".into(),
            head: HEAD.into(),
            waiting: vec![candidate(7, "feat: a"), candidate(8, "feat: b")],
            testing: vec![candidate(6, "feat: c")],
        }
    }

    fn passing() -> String {
        "8 unblocks more.\nORDER: 8 7\nWHY 8: it unblocks #98\nWHY 7: it can wait\n".into()
    }

    fn passed() -> ReleaseManagerResult {
        ReleaseManagerResult::Order {
            order: vec![
                Placed {
                    number: 8,
                    why: "it unblocks #98".into(),
                },
                Placed {
                    number: 7,
                    why: "it can wait".into(),
                },
            ],
        }
    }

    impl Rig {
        async fn run(&self, start: ReleaseManagerStart) -> String {
            let head = start.head.clone();
            self.managers.begin(WS, start);
            for _ in 0..2000 {
                if !self.managers.running(WS, &head) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert!(!self.managers.running(WS, &head), "the job never ended");
            self.file(RESULT_PATH)
        }

        fn file(&self, path: &str) -> String {
            std::fs::read_to_string(self.tree.path.join(path)).unwrap_or_default()
        }

        async fn result(&self, start: ReleaseManagerStart) -> ReleaseManagerResult {
            let text = self.run(start).await;
            read_result(&text, HEAD).unwrap_or_else(|| panic!("no result in {text:?}"))
        }

        async fn wait_for_start(&self, starts: usize) {
            for _ in 0..2000 {
                if self.host.starts() >= starts {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert_eq!(self.host.starts(), starts);
        }

        fn ended(&self) -> usize {
            self.host.ended.load(Ordering::SeqCst)
        }
    }

    mod release_manager {
        use super::*;

        #[tokio::test]
        async fn the_body_is_written_before_the_session_and_holds_no_secret() {
            let rig = rig(Script::EndsWith(passing()));

            rig.run(start()).await;

            let started = rig.host.started.lock().unwrap();
            assert!(started[0].3, "the body came after the session");
            let body = rig.file(BODY_PATH);
            for part in [
                "feat: a",
                "feat: b",
                "feat: c",
                "src/7.rs",
                "the widget turns",
            ] {
                assert!(body.contains(part), "{part} is not in {body}");
            }
            assert!(!body.contains("pw0123secret"), "{body}");
        }

        #[tokio::test]
        async fn the_session_starts_on_the_project_and_effort_with_its_first_message_and_is_ended()
        {
            let rig = rig(Script::EndsWith(passing()));

            rig.run(start()).await;

            let started = rig.host.started.lock().unwrap();
            let (workspace, begun, first, _) = &started[0];
            assert_eq!(*workspace, WS);
            assert_eq!(begun.project, ProjectId(Uuid::from_u128(5)));
            assert_eq!(begun.effort, "high");
            assert_eq!(
                *first,
                Message {
                    line: crate::factory::release_manager::first_message(),
                    body: None,
                }
            );
            assert_eq!(rig.host.looks.load(Ordering::SeqCst), 2);
            assert_eq!(rig.ended(), 1);
        }

        #[tokio::test]
        async fn a_checked_order_is_written_after_the_commit_it_was_asked_at() {
            let rig = rig(Script::EndsWith(passing()));

            let text = rig.run(start()).await;

            assert_eq!(
                text,
                format!(
                    "head {HEAD}\n{}\n",
                    serde_json::to_string(&passed()).unwrap()
                )
            );
            assert!(!rig.tree.path.join(RESULT_WRITING).exists());
        }

        #[tokio::test]
        async fn a_message_that_is_not_an_order_of_the_waiting_ones_is_no_answer() {
            for message in [
                "I cannot say.\n".to_owned(),
                "ORDER: 8\nWHY 8: first\n".to_owned(),
                "ORDER: 6 8 7\nWHY 6: a\nWHY 8: b\nWHY 7: c\n".to_owned(),
            ] {
                let rig = rig(Script::EndsWith(message.clone()));
                let result = rig.result(start()).await;
                assert!(
                    matches!(result, ReleaseManagerResult::NoAnswer { .. }),
                    "{message}: {result:?}"
                );
            }
        }

        #[tokio::test]
        async fn a_reasons_secret_is_hidden_before_it_is_written() {
            let rig = rig(Script::EndsWith(format!(
                "ORDER: 8 7\nWHY 8: see {SECRET}\nWHY 7: it can wait\n"
            )));

            let text = rig.run(start()).await;

            assert!(!text.contains("pw0123secret"), "{text}");
            assert!(matches!(
                read_result(&text, HEAD),
                Some(ReleaseManagerResult::Order { .. })
            ));
        }

        #[tokio::test]
        async fn a_session_that_says_nothing_or_crashes_is_no_answer_and_is_ended() {
            for script in [Script::EndsWith("  \n".into()), Script::Gone] {
                let rig = rig(script);
                assert_eq!(rig.result(start()).await, no_answer(NO_LAST_MESSAGE));
                assert_eq!(rig.ended(), 1);
            }
        }

        #[tokio::test]
        async fn a_session_at_the_time_limit_is_ended_and_is_no_answer() {
            let mut rig = rig(Script::RunsOn);
            rig.managers.limit = Duration::from_millis(60);
            assert_eq!(rig.result(start()).await, no_answer(TIMED_OUT));
            assert_eq!(rig.ended(), 1);
        }

        #[test]
        fn a_session_is_looked_at_every_ten_seconds_until_five_minutes() {
            let managers = ReleaseManagers::new(Host::new(Path::new("/"), Script::RunsOn));
            assert_eq!(managers.look_every, Duration::from_secs(10));
            assert_eq!(managers.limit, TIME_LIMIT);
            assert_eq!(TIME_LIMIT, Duration::from_secs(300));
        }

        #[tokio::test]
        async fn a_session_that_cannot_start_is_no_answer() {
            let rig = rig(Script::Refused);
            assert_eq!(rig.result(start()).await, no_answer(NOT_STARTED));
            assert_eq!(rig.ended(), 0);
        }

        #[tokio::test]
        async fn a_start_sent_twice_runs_one_session_and_a_stop_ends_it_with_no_result() {
            let rig = rig(Script::RunsOn);
            rig.managers.begin(WS, start());
            rig.managers.begin(WS, start());
            rig.wait_for_start(1).await;
            assert!(rig.managers.has(WS, HEAD));
            assert!(rig.managers.running(WS, HEAD));

            assert!(rig.managers.stop(WS));

            assert!(!rig.managers.running(WS, HEAD));
            for _ in 0..2000 {
                if rig.ended() > 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert_eq!(rig.ended(), 1);
            assert_eq!(rig.host.starts(), 1);
            assert_eq!(rig.file(RESULT_PATH), "");
            assert!(!rig.managers.stop(WS));
        }

        #[tokio::test]
        async fn a_start_repeated_after_its_result_starts_no_second_session() {
            let rig = rig(Script::EndsWith(passing()));
            let first = rig.run(start()).await;
            assert_eq!(rig.run(start()).await, first);
            assert_eq!(rig.host.starts(), 1);
        }

        #[tokio::test]
        async fn a_result_left_by_another_commit_is_replaced() {
            let rig = rig(Script::EndsWith(passing()));
            std::fs::create_dir_all(rig.tree.path.join(".factory")).unwrap();
            std::fs::write(
                rig.tree.path.join(RESULT_PATH),
                format!(
                    "head {}\n{}\n",
                    "f".repeat(40),
                    serde_json::to_string(&no_answer("old")).unwrap()
                ),
            )
            .unwrap();
            assert_eq!(rig.result(start()).await, passed());
            assert_eq!(rig.host.starts(), 1);
        }

        #[tokio::test]
        async fn files_that_cannot_be_written_are_no_answer_and_start_no_session() {
            let rig = rig(Script::EndsWith(passing()));
            std::fs::create_dir_all(rig.tree.path.join(BODY_PATH)).unwrap();
            assert_eq!(rig.result(start()).await, no_answer(FILES_NOT_WRITTEN));
            assert_eq!(rig.host.starts(), 0);
        }

        #[tokio::test]
        async fn a_factory_folder_linked_elsewhere_is_never_written_through() {
            let rig = rig(Script::EndsWith(passing()));
            let outside = tempfile::tempdir().unwrap();
            std::os::unix::fs::symlink(outside.path(), rig.tree.path.join(".factory")).unwrap();
            rig.run(start()).await;
            assert_eq!(rig.host.starts(), 0);
            assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
        }

        #[test]
        fn a_result_is_read_only_for_the_commit_it_names() {
            let json = serde_json::to_string(&passed()).unwrap();
            assert_eq!(
                read_result(&format!("head {HEAD}\n{json}\n"), HEAD),
                Some(passed())
            );
            for text in [
                format!("head {}\n{json}\n", "f".repeat(40)),
                format!("head {HEAD}\n"),
                format!("head {HEAD}\nnot json\n"),
                json.clone(),
                String::new(),
            ] {
                assert_eq!(read_result(&text, HEAD), None, "{text}");
            }
        }
    }
}
