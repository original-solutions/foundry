use super::*;
use crate::clock::FakeClock;
use crate::workspaces::tidy::{
    ArchiveRefusals, MERGED_QUIET_FOR, QuietArchive, Running, Tidy, UNSHIPPED_QUIET_FOR,
};
use foundry_proto::record::ArchiveRefused;

#[derive(Default)]
pub(super) struct Factory(Mutex<Vec<SessionId>>);

impl Running for Factory {
    fn factory_sessions(&self) -> Vec<SessionId> {
        self.0.lock().unwrap().clone()
    }

    fn at_rest(&self, _: SessionId) -> bool {
        true
    }

    fn expire_settled(&self) -> futures::future::BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

pub(super) struct Widening {
    pub(super) setup: Setup,
    pub(super) remote: Remote,
    pub(super) clock: Arc<FakeClock>,
    pub(super) factory: Arc<Factory>,
    refusals: ArchiveRefusals,
}

impl Widening {
    pub(super) fn new() -> Self {
        let setup = Setup::new();
        let remote = setup.project(&[
            ("README.md", "hello\n"),
            (
                ".gitignore",
                "target/\nplain/\nnode_modules/\n.venv/\n.env\n.DS_Store\n",
            ),
        ]);
        Widening {
            setup,
            remote,
            clock: Arc::new(FakeClock::new()),
            factory: Arc::default(),
            refusals: ArchiveRefusals::default(),
        }
    }

    pub(super) async fn unshipped(&self, name: &str) -> (WorkspaceId, PathBuf) {
        let id = self.setup.create(&self.remote, "main", name).await;
        let worktree = self.setup.workspaces.worktree(id).await.unwrap();
        self.exited(id, &worktree).await;
        (id, worktree)
    }

    pub(super) async fn pushed(&self, name: &str) -> (WorkspaceId, PathBuf, String) {
        let (id, worktree) = self.unshipped(name).await;
        Self::push(id, worktree)
    }

    async fn pushed_on(&self, branch: &str) -> (WorkspaceId, PathBuf, String) {
        let checkout = Checkout::NewBranch {
            base: "main".into(),
            branch: Some(branch.into()),
        };
        let id = self
            .setup
            .make(&self.remote, branch, checkout, Provision::Own, None)
            .await
            .unwrap();
        let worktree = self.setup.workspaces.worktree(id).await.unwrap();
        self.exited(id, &worktree).await;
        Self::push(id, worktree)
    }

    fn push(id: WorkspaceId, worktree: PathBuf) -> (WorkspaceId, PathBuf, String) {
        git(&worktree, &["commit", "-q", "--allow-empty", "-m", "done"]);
        git(&worktree, &["push", "-q", "origin", "HEAD"]);
        let head = git(&worktree, &["rev-parse", "HEAD"]).trim().to_owned();
        (id, worktree, head)
    }

    pub(super) async fn exited(&self, id: WorkspaceId, cwd: &Path) -> TerminalId {
        let argv = ["/bin/sh", "-c", "exit 0"].map(String::from);
        let terminal = self
            .setup
            .terminals
            .start(id, cwd, &argv, &[])
            .await
            .unwrap();
        let deadline = Instant::now() + WAIT;
        while !self
            .setup
            .terminals_of(id)
            .iter()
            .any(|r| r.body.id == terminal && r.body.state == TerminalState::Exited)
        {
            assert!(Instant::now() < deadline, "the terminal never exited");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        terminal
    }

    pub(super) fn tidy(&self, answer: &str) -> Tidy {
        let (workspaces, _) = with_gh(&self.setup, answer);
        Tidy::new(
            Arc::new(workspaces),
            self.factory.clone(),
            self.clock.clone(),
            self.refusals.clone(),
        )
    }

    pub(super) async fn quiet(&self, tidy: &mut Tidy, quiet_for: Duration) {
        tidy.pass().await;
        self.clock.advance(quiet_for);
        tidy.pass().await;
    }

    pub(super) fn session(
        &self,
        id: WorkspaceId,
        terminal: TerminalId,
        state: SessionState,
    ) -> SessionId {
        self.put_session(
            false,
            Session {
                workspace: id,
                terminal,
                model: "claude-opus-5-5".into(),
                state,
                ..Session::fixture()
            },
        )
    }

    fn put_session(&self, deleted: bool, body: Session) -> SessionId {
        let session = SessionId::random();
        let mut store = self.setup.store.lock().unwrap();
        let record = AnyRecord::Session(Record {
            owner: self.setup.me,
            version: store.own_next_version().unwrap(),
            deleted,
            body: Session {
                id: session,
                ..body
            },
        });
        store.apply(&record, self.setup.me).unwrap();
        session
    }

    pub(super) fn live(&self, id: WorkspaceId) -> bool {
        !self.setup.record(id).unwrap().deleted
    }

    fn refused(&self) -> Vec<WorkspaceId> {
        crate::machine::Refusals::latest(&self.refusals)
            .into_iter()
            .map(|r| r.workspace)
            .collect()
    }

    pub(super) fn sampled(&self) -> Vec<ArchiveRefused> {
        crate::machine::write_sample(
            &self.setup.store,
            self.setup.me,
            self.setup.data.path(),
            &self.refusals,
        )
        .unwrap()
        .body
        .archive_refused
    }

    fn branch_kept(&self, branch: &str) {
        let clone = self.setup.clone_of(self.remote.project);
        git(
            &clone,
            &["rev-parse", "--verify", &format!("refs/heads/{branch}")],
        );
    }

    async fn by_hand(&self, id: WorkspaceId) -> String {
        self.setup
            .workspaces
            .archive(id, false)
            .await
            .unwrap_err()
            .to_string()
    }
}

pub(super) fn pr(state: &str, head: &str) -> String {
    format!(
        r#"[{{"number":7,"title":"Ship it","url":"https://github.com/o/r/pull/7","state":"{state}","isDraft":false,"reviewDecision":"APPROVED","statusCheckRollup":[],"headRefOid":"{head}"}}]"#
    )
}

#[tokio::test]
async fn a_workspace_with_nothing_left_in_it_quiet_for_a_day_is_archived_keeping_its_branch() {
    let t = Widening::new();
    let (id, worktree) = t.unshipped("left behind").await;
    let mut tidy = t.tidy("[]");

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

    assert!(!t.live(id), "an empty workspace quiet for a day was kept");
    assert!(!worktree.exists());
    t.branch_kept("left-behind");
    assert!(t.refused().is_empty());
    assert!(t.sampled().is_empty());
}

#[tokio::test]
async fn a_workspace_with_nothing_left_in_it_is_kept_a_second_short_of_a_day() {
    let t = Widening::new();
    let (id, worktree) = t.unshipped("almost").await;
    let mut tidy = t.tidy("[]");

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR - Duration::from_secs(1))
        .await;

    assert!(t.live(id), "archived before a full quiet day");
    assert!(worktree.exists());
    assert!(t.refused().is_empty());
}

#[tokio::test]
async fn a_running_shell_keeps_its_workspace_without_a_refusal() {
    let t = Widening::new();
    let (id, worktree) = t.unshipped("shell").await;
    t.setup.sleeper(id, &worktree).await;
    let mut tidy = t.tidy("[]");

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR * 2).await;

    assert!(t.live(id), "archived under a running shell");
    assert!(t.refused().is_empty());
}

#[tokio::test]
async fn an_idle_or_finished_session_keeps_its_workspace_without_a_refusal() {
    for state in [SessionState::Idle, SessionState::Finished] {
        let t = Widening::new();
        let (id, worktree) = t.unshipped("talked").await;
        let terminal = t.exited(id, &worktree).await;
        t.session(id, terminal, state);
        let mut tidy = t.tidy("[]");

        t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR * 2).await;

        assert!(t.live(id), "{state:?}: archived with a session");
        assert!(worktree.exists());
        assert!(t.refused().is_empty(), "{state:?}: listed as refused");
    }
}

#[tokio::test]
async fn a_commit_never_pushed_is_refused_and_listed_in_the_next_sample() {
    let t = Widening::new();
    let (id, worktree) = t.unshipped("local").await;
    git(&worktree, &["commit", "-q", "--allow-empty", "-m", "mine"]);
    let hash = git(&worktree, &["rev-parse", "--short", "HEAD"]);
    let mut tidy = t.tidy("[]");

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

    assert!(t.live(id), "a commit only here went with its workspace");
    assert!(worktree.exists());
    let by_hand = t.by_hand(id).await;
    assert!(by_hand.contains("mine"), "{by_hand}");
    assert_eq!(
        t.sampled(),
        [ArchiveRefused {
            workspace: id,
            reason: by_hand.replace(&format!("{} mine", hash.trim()), hash.trim()),
        }]
    );
}

#[tokio::test]
async fn a_pushed_branch_with_a_commit_on_no_remote_is_refused() {
    let t = Widening::new();
    let (id, worktree, _) = t.pushed("ahead").await;
    git(&worktree, &["commit", "-q", "--allow-empty", "-m", "after"]);
    let mut tidy = t.tidy("[]");

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

    assert!(t.live(id));
    assert_eq!(t.refused(), [id]);
}

#[tokio::test]
async fn uncommitted_work_is_refused_and_kept() {
    let t = Widening::new();
    let (id, worktree) = t.unshipped("loose").await;
    std::fs::write(worktree.join("notes.txt"), "mine").unwrap();
    let mut tidy = t.tidy("[]");

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

    assert!(t.live(id));
    assert_eq!(
        std::fs::read_to_string(worktree.join("notes.txt")).unwrap(),
        "mine"
    );
    assert_eq!(t.refused(), [id]);
}

#[tokio::test]
async fn a_running_factory_session_refuses_the_widened_archive() {
    let t = Widening::new();
    let (id, worktree) = t.unshipped("factory").await;
    let terminal = t.setup.sleeper(id, &worktree).await;
    let session = t.session(id, terminal, SessionState::Working);
    let last_change = t.setup.workspaces.inner.last_change(id).await.unwrap();

    let refused = t
        .setup
        .workspaces
        .archive_quiet(id, QuietArchive::Unshipped { last_change }, move || {
            vec![session]
        })
        .await
        .unwrap_err();

    assert!(matches!(refused, WorkspaceError::Dirty(dirty) if dirty.factory_sessions == [session]));
    assert!(t.live(id));
    assert!(t.setup.terminals_of(id).iter().all(|r| !r.deleted));
}

#[tokio::test]
async fn an_ignored_file_no_tool_makes_again_is_refused_and_kept() {
    let t = Widening::new();
    let (id, worktree) = t.unshipped("secrets").await;
    std::fs::write(worktree.join(".env"), "TOKEN=mine").unwrap();
    let mut tidy = t.tidy("[]");

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

    assert!(t.live(id), ".env went with its workspace");
    assert_eq!(
        std::fs::read_to_string(worktree.join(".env")).unwrap(),
        "TOKEN=mine"
    );
    assert_eq!(t.refused(), [id]);
    assert!(t.sampled()[0].reason.contains(".env"));
}

#[tokio::test]
async fn a_pull_request_github_could_not_answer_for_is_refused() {
    let t = Widening::new();
    let (id, worktree, _) = t.pushed("unsure").await;
    let mut tidy = t.tidy("not json");

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

    assert!(t.live(id), "archived without knowing its pull request");
    assert!(worktree.exists());
    let sampled = t.sampled();
    assert_eq!(sampled.len(), 1);
    assert_eq!(sampled[0].workspace, id);
    assert!(
        sampled[0].reason.contains("unsure"),
        "{}",
        sampled[0].reason
    );
}

#[tokio::test]
async fn an_open_pull_request_keeps_its_workspace_without_a_refusal() {
    let t = Widening::new();
    let (id, worktree, head) = t.pushed("open").await;
    let mut tidy = t.tidy(&pr("OPEN", &head));

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR * 2).await;

    assert!(t.live(id), "an open pull request's workspace was archived");
    assert!(worktree.exists());
    assert!(t.refused().is_empty());
}

#[tokio::test]
async fn a_closed_pull_request_with_nothing_unpushed_is_archived_after_a_day() {
    let t = Widening::new();
    let (id, worktree, head) = t.pushed("closed").await;
    let mut tidy = t.tidy(&pr("CLOSED", &head));

    t.quiet(&mut tidy, MERGED_QUIET_FOR * 3).await;
    assert!(t.live(id), "a closed pull request went with the hour rule");

    t.clock.advance(UNSHIPPED_QUIET_FOR);
    tidy.pass().await;
    assert!(!t.live(id), "a closed, quiet workspace was kept");
    assert!(!worktree.exists());
    t.branch_kept("closed");
    assert!(t.refused().is_empty());
}

#[tokio::test]
async fn a_refusal_put_right_before_the_next_tidy_is_archived_and_leaves_the_sample() {
    let t = Widening::new();
    let (id, worktree) = t.unshipped("tidied").await;
    std::fs::write(worktree.join("notes.txt"), "mine").unwrap();
    let mut tidy = t.tidy("[]");
    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;
    assert_eq!(t.sampled().len(), 1);

    std::fs::remove_file(worktree.join("notes.txt")).unwrap();
    tidy.pass().await;

    assert!(!t.live(id), "kept with nothing left to lose");
    assert!(t.refused().is_empty());
    assert!(t.sampled().is_empty());
}

#[tokio::test]
async fn a_refused_workspace_archived_by_hand_leaves_the_sample_at_once() {
    let t = Widening::new();
    let (id, worktree) = t.unshipped("by hand").await;
    std::fs::write(worktree.join("notes.txt"), "mine").unwrap();
    let mut tidy = t.tidy("[]");
    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;
    assert_eq!(t.sampled().len(), 1);

    t.setup.workspaces.archive(id, true).await.unwrap();

    assert!(
        t.sampled().is_empty(),
        "an archived workspace is still listed"
    );
}

#[tokio::test]
async fn a_refused_workspace_that_stops_qualifying_leaves_the_sample() {
    let t = Widening::new();
    let (id, worktree) = t.unshipped("resumed").await;
    std::fs::write(worktree.join("notes.txt"), "mine").unwrap();
    let mut tidy = t.tidy("[]");
    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;
    assert_eq!(t.refused(), [id]);

    let terminal = t.exited(id, &worktree).await;
    t.session(id, terminal, SessionState::Idle);
    t.clock.advance(UNSHIPPED_QUIET_FOR);
    tidy.pass().await;

    assert!(t.live(id));
    assert!(t.refused().is_empty());
    assert!(t.sampled().is_empty());
}

#[tokio::test]
async fn a_merged_pull_request_quiet_for_an_hour_still_archives() {
    let t = Widening::new();
    let (id, worktree, head) = t.pushed("merged").await;
    let mut tidy = t.tidy(&pr("MERGED", &head));

    t.quiet(&mut tidy, MERGED_QUIET_FOR).await;

    assert!(!t.live(id));
    assert!(!worktree.exists());
    t.branch_kept("merged");
}

#[tokio::test]
async fn a_merged_workspace_the_hour_rule_refuses_is_not_listed() {
    let t = Widening::new();
    let (id, worktree, head) = t.pushed("merged kept").await;
    std::fs::write(worktree.join("notes.txt"), "mine").unwrap();
    let mut tidy = t.tidy(&pr("MERGED", &head));

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR * 2).await;

    assert!(t.live(id));
    assert!(t.refused().is_empty());
    assert!(t.sampled().is_empty());
}

#[tokio::test]
async fn a_worktree_off_its_branch_with_nothing_unpushed_is_refused_off_upstream() {
    for (name, step) in [
        ("detached", &["checkout", "-q", "--detach"][..]),
        ("elsewhere", &["checkout", "-q", "-b", "other"][..]),
    ] {
        let t = Widening::new();
        let (id, worktree, _) = t.pushed(name).await;
        git(&worktree, step);
        let last_change = t.setup.workspaces.inner.last_change(id).await.unwrap();

        let refused = t
            .setup
            .workspaces
            .archive_quiet(id, QuietArchive::Unshipped { last_change }, Vec::new)
            .await
            .unwrap_err();

        assert!(
            matches!(&refused, WorkspaceError::OffUpstream(branch) if branch == name),
            "{name}: {refused}"
        );
        assert!(t.live(id));
        assert!(worktree.exists());
    }
}

#[tokio::test]
async fn the_off_upstream_guard_refuses_a_worktree_on_its_branch_with_a_commit_on_no_remote() {
    let t = Widening::new();
    let (_, worktree, _) = t.pushed("ahead").await;
    let inner = &t.setup.workspaces.inner;
    inner.refuse_off_upstream(&worktree, "ahead").await.unwrap();

    git(&worktree, &["commit", "-q", "--allow-empty", "-m", "mine"]);
    let refused = inner
        .refuse_off_upstream(&worktree, "ahead")
        .await
        .unwrap_err();

    assert!(
        matches!(&refused, WorkspaceError::OffUpstream(branch) if branch == "ahead"),
        "{refused}"
    );
}

pub(super) async fn moved_on_elsewhere(t: &Widening, name: &str) -> (WorkspaceId, PathBuf, String) {
    moved_on(t.pushed(name).await)
}

fn moved_on((id, worktree, _): (WorkspaceId, PathBuf, String)) -> (WorkspaceId, PathBuf, String) {
    git(&worktree, &["commit", "-q", "--allow-empty", "-m", "later"]);
    git(&worktree, &["push", "-q", "origin", "HEAD"]);
    let later = git(&worktree, &["rev-parse", "HEAD"]).trim().to_owned();
    git(&worktree, &["reset", "-q", "--hard", "HEAD~1"]);
    (id, worktree, later)
}

#[tokio::test]
async fn an_open_pull_request_whose_head_moved_past_this_worktree_keeps_it() {
    let t = Widening::new();
    let (id, worktree, later) = moved_on_elsewhere(&t, "behind").await;
    let mut tidy = t.tidy(&pr("OPEN", &later));

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR * 2).await;

    assert!(t.live(id), "archived under an open pull request");
    assert!(worktree.exists());
    assert!(t.refused().is_empty());
}

#[tokio::test]
async fn an_open_pull_request_on_a_head_this_machine_has_not_fetched_keeps_it() {
    let t = Widening::new();
    let (id, worktree, _) = t.pushed("stale").await;
    let mut tidy = t.tidy(&pr("OPEN", &"f".repeat(40)));

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR * 2).await;

    assert!(t.live(id), "archived under an open pull request");
    assert!(worktree.exists());
    assert!(t.refused().is_empty());
}

#[tokio::test]
async fn a_branch_on_a_remote_github_could_not_answer_for_is_refused() {
    let t = Widening::new();
    let (id, worktree, _) = moved_on_elsewhere(&t, "unanswered").await;
    let mut tidy = t.tidy("not json");

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

    assert!(t.live(id), "archived without knowing its pull request");
    assert!(worktree.exists());
    assert_eq!(t.refused(), [id]);
}

#[tokio::test]
async fn an_open_pull_request_on_a_slashed_branch_whose_head_moved_past_this_worktree_keeps_it() {
    let t = Widening::new();
    let (id, worktree, later) = moved_on(t.pushed_on("feat/behind").await);
    let mut tidy = t.tidy(&pr("OPEN", &later));

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR * 2).await;

    assert!(t.live(id), "archived under an open pull request");
    assert!(worktree.exists());
    assert!(t.refused().is_empty());
}

fn github_fails_once(t: &Widening) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = t.setup.remotes.path().join("gh");
    let asked = dir.join("asked");
    let failed = dir.join("failed");
    std::fs::write(
            dir.join("gh"),
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nif [ ! -e '{}' ]; then : > '{}'; exit 1; fi\necho '[]'\n",
                asked.display(),
                failed.display(),
                failed.display()
            ),
        )
        .unwrap();
    std::fs::set_permissions(dir.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    asked
}

#[tokio::test]
async fn a_pull_request_read_github_could_not_answer_is_refused_though_it_answers_the_next_ask() {
    let t = Widening::new();
    let (id, worktree, _) = t.pushed("flaky").await;
    let mut tidy = t.tidy("[]");
    github_fails_once(&t);

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

    assert!(
        t.live(id),
        "archived on a second ask after the first went unanswered"
    );
    assert!(worktree.exists());
    assert_eq!(t.refused(), [id]);
}

#[tokio::test]
async fn a_quiet_day_asks_github_once_for_a_pushed_branch() {
    let t = Widening::new();
    let (id, _, _) = t.pushed("asked once").await;
    let mut tidy = t.tidy("[]");
    let asked = t.setup.remotes.path().join("gh").join("asked");
    let _ = std::fs::remove_file(&asked);

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

    assert!(!t.live(id));
    assert_eq!(std::fs::read_to_string(&asked).unwrap().lines().count(), 1);
}

#[tokio::test]
async fn a_workspace_whose_pull_request_cannot_be_read_is_refused() {
    let t = Widening::new();
    let (id, worktree) = t.unshipped("unreadable").await;
    let mut tidy = t.tidy("[]");
    tidy.pass().await;
    std::fs::write(worktree.join(".git"), "not a worktree").unwrap();

    t.clock.advance(UNSHIPPED_QUIET_FOR);
    tidy.pass().await;

    assert!(t.live(id), "archived without reading its branch");
    assert_eq!(t.refused(), [id]);
}

#[tokio::test]
async fn a_working_factory_session_keeps_its_workspace_without_a_refusal() {
    let t = Widening::new();
    let (id, worktree) = t.unshipped("building").await;
    let terminal = t.setup.sleeper(id, &worktree).await;
    let session = t.session(id, terminal, SessionState::Working);
    t.factory.0.lock().unwrap().push(session);
    let mut tidy = t.tidy("[]");

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR * 2).await;

    assert!(t.live(id), "archived under a factory session");
    assert!(t.setup.terminals_of(id).iter().all(|r| !r.deleted));
    assert!(t.refused().is_empty());
}

#[tokio::test]
async fn a_workspace_used_after_the_pass_found_it_quiet_for_a_day_is_not_archived() {
    let t = Widening::new();
    let (id, worktree) = t.unshipped("used").await;
    let inner = &t.setup.workspaces.inner;
    let quiet = inner.last_change(id).await.unwrap();

    t.exited(id, &worktree).await;
    let refused = t
        .setup
        .workspaces
        .archive_quiet(id, QuietArchive::Unshipped { last_change: quiet }, Vec::new)
        .await
        .unwrap_err();
    assert!(matches!(refused, WorkspaceError::Used(w) if w == id));
    assert!(t.live(id));
    assert!(worktree.exists());

    let quiet = inner.last_change(id).await.unwrap();
    t.setup
        .workspaces
        .archive_quiet(id, QuietArchive::Unshipped { last_change: quiet }, Vec::new)
        .await
        .unwrap();
    assert!(!t.live(id));
}

#[tokio::test]
async fn a_workspace_whose_session_ended_is_archived_after_a_quiet_day() {
    let t = Widening::new();
    let (id, worktree) = t.unshipped("ended").await;
    let terminal = t.exited(id, &worktree).await;
    let session = t.session(id, terminal, SessionState::Finished);
    {
        let mut store = t.setup.store.lock().unwrap();
        let ended = AnyRecord::Session(Record {
            owner: t.setup.me,
            version: store.own_next_version().unwrap(),
            deleted: true,
            body: Session {
                id: session,
                workspace: id,
                terminal,
                model: "claude-opus-5-5".into(),
                state: SessionState::Finished,
                ..Session::fixture()
            },
        });
        store.apply(&ended, t.setup.me).unwrap();
    }
    let mut tidy = t.tidy("[]");

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

    assert!(!t.live(id), "an ended session kept its workspace");
    assert!(t.refused().is_empty());
}

#[tokio::test]
async fn a_sampled_refusal_names_unpushed_commits_by_hash_without_their_subjects() {
    let t = Widening::new();
    let (id, worktree) = t.unshipped("leaky").await;
    git(
        &worktree,
        &[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "set API_KEY=sk-live-abc123",
        ],
    );
    let hash = git(&worktree, &["rev-parse", "--short", "HEAD"]);
    let mut tidy = t.tidy("[]");

    t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

    let sampled = t.sampled();
    assert_eq!(sampled.len(), 1);
    assert!(
        sampled[0].reason.contains(hash.trim()),
        "{}",
        sampled[0].reason
    );
    assert!(
        !sampled[0].reason.contains("sk-live"),
        "{}",
        sampled[0].reason
    );
    assert!(
        !sampled[0].reason.contains("API_KEY"),
        "{}",
        sampled[0].reason
    );
    assert!(t.live(id));
}

mod reviewed_without_a_branch {
    use foundry_proto::record::{GatePart, GateSession, ReviewOutcome, ReviewSession};

    use super::*;

    fn a_review(head: String) -> Session {
        Session {
            review: Some(ReviewSession {
                pull_request: Some(7),
                round: 1,
                persona: "security".into(),
                head,
                outcome: Some(ReviewOutcome::Finished),
            }),
            ..Session::fixture()
        }
    }

    fn a_gate(head: String) -> Session {
        Session {
            gate: Some(GateSession {
                run: "original-solutions__foundry__3001__1".parse().unwrap(),
                k: 1,
                part: GatePart::Criteria,
                head,
            }),
            ..Session::fixture()
        }
    }

    async fn restored(t: &Widening) -> (WorkspaceId, PathBuf) {
        restored_for(t, a_review).await
    }

    async fn restored_for(t: &Widening, read: fn(String) -> Session) -> (WorkspaceId, PathBuf) {
        let checkout = tempfile::tempdir().unwrap();
        let bare = t.remote.bare.to_string_lossy().into_owned();
        git(checkout.path(), &["clone", "-q", &bare, "."]);
        for (key, value) in [("user.name", "t"), ("user.email", "t@example.com")] {
            git(checkout.path(), &["config", key, value]);
        }
        git(
            checkout.path(),
            &["commit", "-q", "--allow-empty", "-m", "on no remote"],
        );
        let head = git(checkout.path(), &["rev-parse", "HEAD"])
            .trim()
            .to_owned();
        let id = t
            .setup
            .workspaces
            .create_held(t.remote.project, "try", &head, Vec::new(), checkout.path())
            .await
            .unwrap();
        let worktree = t
            .setup
            .workspaces
            .start_in(id, |folder| async move { Ok::<_, WorkspaceError>(folder) })
            .await
            .unwrap();
        let folder = Some(worktree.to_string_lossy().into_owned());
        t.setup.workspaces.archive(id, true).await.unwrap();
        let back = t.setup.workspaces.restore_at(id, folder, head.clone());
        assert_eq!(back.await.unwrap(), Restored::Ready);
        t.put_session(
            true,
            Session {
                workspace: id,
                ..read(head)
            },
        );
        t.put_session(
            true,
            Session {
                workspace: id,
                ..Session::fixture()
            },
        );
        (id, worktree)
    }

    #[tokio::test]
    async fn one_of_a_gate_made_again_for_a_resume_goes_after_a_quiet_day() {
        let t = Widening::new();
        let (id, worktree) = restored_for(&t, a_gate).await;
        let mut tidy = t.tidy("[]");

        t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

        assert!(!t.live(id), "{:?}", t.sampled());
        assert!(!worktree.exists());
    }

    #[tokio::test]
    async fn one_made_again_for_a_resume_goes_after_a_quiet_day() {
        let t = Widening::new();
        let (id, worktree) = restored(&t).await;
        let mut tidy = t.tidy("[]");

        t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

        assert!(!t.live(id), "{:?}", t.sampled());
        assert!(!worktree.exists());
    }

    #[tokio::test]
    async fn one_holding_a_persons_commit_or_file_is_kept() {
        for commit in [true, false] {
            let t = Widening::new();
            let (id, worktree) = restored(&t).await;
            if commit {
                git(&worktree, &["commit", "-q", "--allow-empty", "-m", "mine"]);
            } else {
                std::fs::write(worktree.join("mine.txt"), "mine").unwrap();
            }
            let mut tidy = t.tidy("[]");

            t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

            assert!(t.live(id), "a commit: {commit}");
            assert!(worktree.exists());
            assert_eq!(t.refused(), [id]);
        }
    }

    #[tokio::test]
    async fn one_moved_to_another_pushed_commit_is_kept() {
        let t = Widening::new();
        let (id, worktree) = restored(&t).await;
        git(&worktree, &["checkout", "-q", "--detach", "HEAD~1"]);
        let last_change = t.setup.workspaces.inner.last_change(id).await.unwrap();

        let refused = t
            .setup
            .workspaces
            .archive_quiet(id, QuietArchive::Unshipped { last_change }, Vec::new)
            .await
            .unwrap_err();

        assert!(matches!(refused, WorkspaceError::OffReview(_)), "{refused}");
        assert!(worktree.exists());
    }
}
