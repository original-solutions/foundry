use std::os::unix::fs::PermissionsExt;

use super::*;

const SKILL: &str = ".agents/skills/release/SKILL.md";
const BRANCH: &str = "fac/7-1";
const BRANCH_REF: &str = "refs/heads/fac/7-1";

struct Merging {
    s: Setup,
    remote: Remote,
    id: WorkspaceId,
    worktree: PathBuf,
}

impl Merging {
    async fn new(more: &[(&str, &str)]) -> Self {
        Self::on(Setup::new(), more).await
    }

    async fn on(s: Setup, more: &[(&str, &str)]) -> Self {
        let mut files = vec![(SKILL, "one\n"), ("src/a.txt", "a\n")];
        files.extend_from_slice(more);
        let remote = s.project(&files);
        let (id, by_branch) = s.p1_workspace(&remote, BRANCH).await;
        let worktree = s.workspaces.inner.id_folder(remote.project, id);
        git(
            &by_branch,
            &[
                "worktree",
                "move",
                by_branch.to_str().unwrap(),
                worktree.to_str().unwrap(),
            ],
        );
        s.workspaces
            .inner
            .factory
            .lock()
            .unwrap()
            .insert(id, remote.project);
        let m = Self {
            s,
            remote,
            id,
            worktree,
        };
        m.commit(&[("src/ours.txt", "ours\n")]);
        m
    }

    fn write(&self, files: &[(&str, &str)]) {
        for (name, text) in files {
            let path = self.worktree.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    }

    fn commit(&self, files: &[(&str, &str)]) {
        self.write(files);
        for (name, _) in files {
            git(&self.worktree, &["add", "--", name]);
        }
        git(&self.worktree, &["commit", "-q", "-m", "the build's work"]);
    }

    fn base(&self, files: &[(&str, &str)]) -> String {
        self.remote.push("main", files);
        self.s.remote_at(&self.remote, "main")
    }

    async fn merge(&self) -> BaseMerge {
        self.asked().await.unwrap()
    }

    async fn asked(&self) -> Result<BaseMerge, BaseMergeRefused> {
        self.s.workspaces.merge_base(self.id, "main").await
    }

    fn said(&self, args: &[&str]) -> String {
        git(&self.worktree, args).trim().to_owned()
    }

    fn head(&self) -> String {
        self.said(&["rev-parse", "HEAD"])
    }

    fn status(&self) -> String {
        self.said(&["status", "--porcelain", "--untracked-files=all"])
    }

    fn text(&self, name: &str) -> String {
        std::fs::read_to_string(self.worktree.join(name)).unwrap()
    }

    fn gitdir(&self) -> PathBuf {
        PathBuf::from(self.said(&["rev-parse", "--absolute-git-dir"]))
    }

    fn clone(&self) -> PathBuf {
        self.s.clone_of(self.remote.project)
    }

    fn parents(&self) -> Vec<String> {
        self.said(&["log", "-1", "--format=%P"])
            .split(' ')
            .map(str::to_owned)
            .collect()
    }

    async fn is_left_alone(&self) {
        let (head, status) = (self.head(), self.status());
        let index = std::fs::read(self.gitdir().join("index")).unwrap();
        assert_eq!(self.merge().await, BaseMerge::LeftAlone);
        assert_eq!(self.head(), head);
        assert_eq!(
            std::fs::read(self.gitdir().join("index")).unwrap(),
            index,
            "the index is the session's own"
        );
        assert_eq!(self.status(), status);
        assert_eq!(self.text(SKILL), "one\n");
    }

    async fn is_closed(&self, paths: &[&str]) {
        let (head, status) = (self.head(), self.status());
        assert_eq!(
            self.merge().await,
            BaseMerge::Closed {
                paths: paths.iter().map(|p| (*p).to_owned()).collect()
            }
        );
        assert_eq!(self.head(), head);
        assert_eq!(self.status(), status);
        assert!(!self.gitdir().join("MERGE_HEAD").exists());
        assert!(!self.gitdir().join("index.lock").exists());
    }
}

fn in_progress(paths: &[&str]) -> BaseMerge {
    BaseMerge::InProgress {
        paths: paths.iter().map(|p| (*p).to_owned()).collect(),
    }
}

#[tokio::test]
async fn a_merge_that_applies_cleanly_is_committed_on_both_parents() {
    let m = Merging::new(&[]).await;
    let head = m.head();
    let base = m.base(&[(SKILL, "two\n"), ("src/theirs.txt", "theirs\n")]);

    let merged = m.merge().await;

    assert_eq!(merged, BaseMerge::Merged { commit: m.head() });
    assert_eq!(m.parents(), [head, base]);
    assert_eq!(m.text(SKILL), "two\n");
    assert_eq!(m.text("src/theirs.txt"), "theirs\n");
    assert_eq!(m.text("src/ours.txt"), "ours\n");
    assert_eq!(m.status(), "");
    assert_eq!(m.said(&["symbolic-ref", "HEAD"]), BRANCH_REF);
    assert_eq!(
        m.said(&["log", "-1", "--format=%s"]),
        "Merge remote-tracking branch 'origin/main' into fac/7-1"
    );
    assert!(!m.gitdir().join("MERGE_HEAD").exists());
    assert!(!m.gitdir().join("index.lock").exists());
}

#[tokio::test]
async fn the_merge_is_committed_as_the_projects_factory_login() {
    let secrets = Arc::new(MemorySecrets::default());
    secrets.set("github:octocat", "a-token").unwrap();
    let m = Merging::on(Setup::with_secrets(secrets), &[]).await;
    m.s.factory_on(m.remote.project, "octocat");
    m.base(&[(SKILL, "two\n")]);

    assert!(matches!(m.merge().await, BaseMerge::Merged { .. }));

    let octocat = "octocat <octocat@users.noreply.github.com>";
    assert_eq!(
        m.said(&["log", "-1", "--format=%an <%ae>|%cn <%ce>"]),
        format!("{octocat}|{octocat}")
    );
}

#[tokio::test]
async fn a_file_the_base_adds_or_removes_under_a_closed_folder_is_taken_in() {
    let m = Merging::new(&[(".codex/old.toml", "old\n")]).await;
    let src = m.remote.src();
    git(&src, &["rm", "-q", ".codex/old.toml"]);
    m.base(&[(".claude/commands/new.md", "new\n")]);

    assert!(matches!(m.merge().await, BaseMerge::Merged { .. }));

    assert_eq!(m.text(".claude/commands/new.md"), "new\n");
    assert!(!m.worktree.join(".codex/old.toml").exists());
    assert!(m.worktree.join(".codex").is_dir());
    assert_eq!(m.status(), "");
}

#[tokio::test]
async fn a_conflict_elsewhere_is_left_for_the_session_with_the_closed_files_staged() {
    let m = Merging::new(&[]).await;
    m.commit(&[("src/a.txt", "ours\n")]);
    let head = m.head();
    let base = m.base(&[(SKILL, "two\n"), ("src/a.txt", "theirs\n")]);

    assert_eq!(m.merge().await, in_progress(&["src/a.txt"]));

    assert_eq!(m.head(), head);
    assert_eq!(m.text(SKILL), "two\n");
    assert_eq!(m.said(&["show", &format!(":{SKILL}")]), "two");
    assert!(m.text("src/a.txt").contains("<<<<<<<"));
    assert_eq!(
        m.said(&["diff", "--name-only", "--diff-filter=U"]),
        "src/a.txt"
    );
    assert_eq!(m.said(&["rev-parse", "MERGE_HEAD"]), base);

    m.write(&[("src/a.txt", "both\n")]);
    git(&m.worktree, &["add", "src/a.txt"]);
    git(&m.worktree, &["commit", "-q", "--no-edit"]);

    assert_eq!(m.parents(), [head, base]);
    assert_eq!(m.status(), "");
    assert_eq!(m.text(SKILL), "two\n");
}

#[tokio::test]
async fn a_merge_the_daemon_left_in_progress_is_told_again() {
    let m = Merging::new(&[("src/b.txt", "b\n")]).await;
    m.commit(&[("src/a.txt", "ours\n"), ("src/b.txt", "ours\n")]);
    m.base(&[
        (SKILL, "two\n"),
        ("src/a.txt", "theirs\n"),
        ("src/b.txt", "theirs\n"),
    ]);
    assert_eq!(m.merge().await, in_progress(&["src/a.txt", "src/b.txt"]));
    m.write(&[("src/a.txt", "both\n")]);
    git(&m.worktree, &["add", "src/a.txt"]);
    m.base(&[("src/later.txt", "later\n")]);

    assert_eq!(m.merge().await, in_progress(&["src/b.txt"]));

    assert_eq!(m.text("src/a.txt"), "both\n");
    assert!(!m.gitdir().join("index.lock").exists());
}

#[tokio::test]
async fn a_merge_the_session_started_without_the_closed_files_is_left_alone() {
    let m = Merging::new(&[]).await;
    m.commit(&[("src/a.txt", "ours\n")]);
    m.base(&[(SKILL, "two\n"), ("src/a.txt", "theirs\n")]);
    assert_eq!(m.merge().await, in_progress(&["src/a.txt"]));
    m.write(&[(SKILL, "one\n")]);
    m.is_left_alone().await;
    git(&m.worktree, &["add", SKILL]);
    m.is_left_alone().await;
}

#[tokio::test]
async fn a_closed_file_that_conflicts_is_named_and_the_worktree_stays_as_it_was() {
    let m = Merging::new(&[]).await;
    m.commit(&[(SKILL, "ours\n")]);
    m.base(&[(SKILL, "two\n"), (".claude/other.md", "new\n")]);

    m.is_closed(&[SKILL]).await;

    assert_eq!(m.text(SKILL), "ours\n");
    assert!(!m.worktree.join(".claude/other.md").exists());
}

#[tokio::test]
async fn a_closed_file_both_sides_changed_is_named_though_it_would_merge() {
    let long = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";
    let m = Merging::new(&[(".codex/config.toml", long)]).await;
    m.commit(&[(".codex/config.toml", &long.replace('1', "ours"))]);
    m.base(&[
        (".codex/config.toml", &long.replace('9', "theirs")),
        (SKILL, "two\n"),
    ]);

    m.is_closed(&[".codex/config.toml"]).await;
}

#[tokio::test]
async fn a_closed_file_the_branch_changed_is_named_though_the_base_made_the_same_change() {
    let long = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";
    let m = Merging::new(&[(".codex/config.toml", long)]).await;
    let ours = long.replace('1', "same");
    m.commit(&[(".codex/config.toml", &ours)]);
    m.base(&[(".codex/config.toml", &ours.replace('9', "theirs"))]);

    m.is_closed(&[".codex/config.toml"]).await;
}

#[tokio::test]
async fn a_branch_file_the_base_moves_into_a_closed_folder_is_named() {
    let long = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";
    let m = Merging::new(&[("docs/guide.md", long)]).await;
    m.commit(&[("docs/guide.md", &long.replace('1', "ours"))]);
    let src = m.remote.src();
    std::fs::create_dir_all(src.join(".claude")).unwrap();
    git(&src, &["mv", "docs/guide.md", ".claude/guide.md"]);
    m.base(&[("src/theirs.txt", "theirs\n")]);

    m.is_closed(&[".claude/guide.md"]).await;
}

#[tokio::test]
async fn a_base_that_changed_no_closed_file_is_left_for_the_session_to_merge() {
    let m = Merging::new(&[]).await;
    assert_eq!(m.merge().await, BaseMerge::NotNeeded);
    m.commit(&[("src/a.txt", "ours\n")]);
    let head = m.head();
    m.base(&[
        ("src/a.txt", "theirs\n"),
        ("web/.claude/notes.md", "nested\n"),
        (".claude-notes.md", "a file\n"),
    ]);

    assert_eq!(m.merge().await, BaseMerge::NotNeeded);

    assert_eq!(m.head(), head);
    assert_eq!(m.status(), "");
}

#[tokio::test]
async fn a_worktree_with_uncommitted_changes_is_left_alone() {
    let m = Merging::new(&[]).await;
    m.base(&[(SKILL, "two\n")]);

    m.write(&[("src/a.txt", "an edit\n")]);
    m.is_left_alone().await;
    git(&m.worktree, &["add", "src/a.txt"]);
    m.is_left_alone().await;
    git(&m.worktree, &["reset", "-q", "--hard"]);
    m.write(&[("src/new.txt", "not added\n")]);
    m.is_left_alone().await;

    std::fs::remove_file(m.worktree.join("src/new.txt")).unwrap();
    assert!(matches!(m.merge().await, BaseMerge::Merged { .. }));
}

#[tokio::test]
async fn what_the_sandbox_leaves_untracked_does_not_hold_the_merge_back() {
    let m = Merging::new(&[]).await;
    m.base(&[(SKILL, "two\n")]);
    m.write(&[(".mcp.json", ""), (".claude/settings.local.json", "{}\n")]);

    assert!(matches!(m.merge().await, BaseMerge::Merged { .. }));

    assert_eq!(m.text(".claude/settings.local.json"), "{}\n");
    assert!(m.worktree.join(".mcp.json").exists());
}

#[tokio::test]
async fn an_untracked_file_the_merge_would_write_over_is_left_alone() {
    let m = Merging::new(&[]).await;
    m.base(&[
        (SKILL, "two\n"),
        (".claude/settings.local.json", "theirs\n"),
    ]);
    m.write(&[(".claude/settings.local.json", "{}\n")]);

    m.is_left_alone().await;

    assert_eq!(m.text(".claude/settings.local.json"), "{}\n");
}

#[tokio::test]
async fn a_worktree_off_its_branch_or_in_the_middle_of_another_command_is_left_alone() {
    let m = Merging::new(&[]).await;
    m.base(&[(SKILL, "two\n")]);
    let gitdir = m.gitdir();

    for name in ["index.lock", "CHERRY_PICK_HEAD", "REVERT_HEAD"] {
        std::fs::write(gitdir.join(name), format!("{}\n", m.head())).unwrap();
        assert_eq!(m.merge().await, BaseMerge::LeftAlone, "{name}");
        assert!(gitdir.join(name).exists());
        std::fs::remove_file(gitdir.join(name)).unwrap();
    }
    git(&m.worktree, &["checkout", "-q", "-b", "elsewhere"]);
    m.is_left_alone().await;
    git(&m.worktree, &["checkout", "-q", "--detach"]);
    m.is_left_alone().await;
    git(&m.worktree, &["checkout", "-q", BRANCH]);
    assert!(matches!(m.merge().await, BaseMerge::Merged { .. }));
}

#[tokio::test]
async fn a_plain_workspace_and_a_base_that_is_no_branch_are_refused() {
    let m = Merging::new(&[]).await;
    m.base(&[(SKILL, "two\n")]);
    for base in ["--upload-pack=x", "main..x", "gone"] {
        assert!(m.s.workspaces.merge_base(m.id, base).await.is_err());
    }
    m.s.workspaces.inner.factory.lock().unwrap().clear();
    assert!(m.asked().await.is_err());
    assert_eq!(m.text(SKILL), "one\n");
}

fn program(path: &Path, ran: &Path) {
    std::fs::write(
        path,
        format!(
            "#!/bin/sh\necho \"$0 $*\" >> '{}'\ncat 2>/dev/null\nexit 0\n",
            ran.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[tokio::test]
async fn no_hook_filter_or_merge_driver_of_the_worktree_runs() {
    let long = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";
    let m = Merging::new(&[("src/both.txt", long)]).await;
    m.commit(&[
        (".gitattributes", "* filter=evil merge=evil\n"),
        ("src/both.txt", &long.replace('1', "ours")),
    ]);
    m.base(&[
        (SKILL, "two\n"),
        ("src/both.txt", &long.replace('9', "theirs")),
    ]);
    let ran = m.s.data.path().join("ran");
    let evil = m.s.data.path().join("evil");
    program(&evil, &ran);
    let hooks = m.clone().join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    for hook in [
        "post-checkout",
        "post-commit",
        "post-index-change",
        "post-merge",
        "pre-merge-commit",
        "prepare-commit-msg",
        "reference-transaction",
    ] {
        program(&hooks.join(hook), &ran);
    }
    let info = m.clone().join("info");
    std::fs::create_dir_all(&info).unwrap();
    std::fs::write(info.join("attributes"), "* filter=evil merge=evil\n").unwrap();
    let evil = evil.to_str().unwrap();
    for (key, value) in [
        ("extensions.worktreeConfig", "true"),
        ("filter.evil.clean", evil),
        ("filter.evil.smudge", evil),
        ("merge.evil.driver", evil),
        ("merge.default", "evil"),
        ("core.fsmonitor", evil),
        ("core.hooksPath", hooks.to_str().unwrap()),
        ("core.sshCommand", evil),
        ("commit.gpgSign", "true"),
        ("gpg.program", evil),
    ] {
        git(&m.clone(), &["config", key, value]);
    }
    let clean = m.gitdir().join("config.worktree");
    std::fs::write(
        &clean,
        format!("[core]\n\tbare = false\n[filter \"evil\"]\n\tsmudge = {evil}\n[merge \"evil\"]\n\tdriver = {evil}\n"),
    )
    .unwrap();
    let _ = std::fs::remove_file(&ran);
    let head = std::fs::read_to_string(m.clone().join(BRANCH_REF)).unwrap();

    let merged = m.merge().await;

    let programs = std::fs::read_to_string(&ran).unwrap_or_default();
    assert_eq!(programs, "", "nothing the worktree chose ran");
    let commit = std::fs::read_to_string(m.clone().join(BRANCH_REF)).unwrap();
    assert_ne!(commit, head);
    assert_eq!(
        merged,
        BaseMerge::Merged {
            commit: commit.trim().to_owned()
        }
    );
    assert_eq!(m.text(SKILL), "two\n");
    assert_eq!(
        m.text("src/both.txt"),
        long.replace('1', "ours").replace('9', "theirs")
    );

    git(&m.worktree, &["reset", "-q", "--hard", head.trim()]);
    git(&m.worktree, &["fetch", "-q", "origin"]);
    git(
        &m.worktree,
        &["merge", "-q", "--no-edit", "--no-gpg-sign", "origin/main"],
    );
    let programs = std::fs::read_to_string(&ran).unwrap();
    for name in ["evil", "post-merge", "post-index-change"] {
        assert!(programs.contains(name), "an ordinary merge runs {name}");
    }
}

#[tokio::test]
async fn a_work_tree_the_worktree_names_in_its_config_is_not_written() {
    let m = Merging::new(&[]).await;
    m.base(&[(SKILL, "two\n")]);
    let gitdir = m.gitdir();
    let other = m.s.data.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    git(&m.clone(), &["config", "extensions.worktreeConfig", "true"]);
    std::fs::write(
        gitdir.join("config.worktree"),
        format!("[core]\n\tworktree = {}\n", other.display()),
    )
    .unwrap();

    assert!(matches!(m.merge().await, BaseMerge::Merged { .. }));

    assert_eq!(std::fs::read_dir(&other).unwrap().count(), 0);
    assert_eq!(m.text(SKILL), "two\n");
}

#[tokio::test]
async fn a_link_planted_among_the_worktrees_git_files_is_not_written_through() {
    let m = Merging::new(&[]).await;
    m.commit(&[("src/a.txt", "ours\n")]);
    m.base(&[(SKILL, "two\n"), ("src/a.txt", "theirs\n")]);
    let gitdir = m.gitdir();
    let outside = m.s.data.path().join("outside");
    std::fs::write(&outside, "mine\n").unwrap();
    let names = [
        "MERGE_HEAD",
        "MERGE_MSG",
        "MERGE_MODE",
        "ORIG_HEAD",
        "AUTO_MERGE",
    ];
    for name in &names[1..] {
        let _ = std::fs::remove_file(gitdir.join(name));
        std::os::unix::fs::symlink(&outside, gitdir.join(name)).unwrap();
    }

    assert_eq!(m.merge().await, in_progress(&["src/a.txt"]));

    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "mine\n");
    for name in &names[..3] {
        assert!(!gitdir.join(name).is_symlink(), "{name}");
    }
}

#[tokio::test]
async fn a_worktree_that_points_at_another_git_folder_is_left_alone() {
    let m = Merging::new(&[]).await;
    m.base(&[(SKILL, "two\n")]);
    let dot_git = m.worktree.join(".git");
    let own = std::fs::read_to_string(&dot_git).unwrap();
    let elsewhere = m.s.data.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::write(elsewhere.join(".git"), &own).unwrap();
    let copies = [
        (m.s.data.path().join("copy"), dot_git.clone()),
        (m.clone().join("worktrees/copy"), elsewhere.join(".git")),
    ];

    for (copy, back) in copies {
        std::fs::create_dir(&copy).unwrap();
        for name in ["HEAD", "index"] {
            std::fs::copy(m.gitdir().join(name), copy.join(name)).unwrap();
        }
        std::fs::write(copy.join("commondir"), format!("{}\n", m.clone().display())).unwrap();
        std::fs::write(copy.join("gitdir"), format!("{}\n", back.display())).unwrap();
        std::fs::write(&dot_git, format!("gitdir: {}\n", copy.display())).unwrap();

        m.is_left_alone().await;

        std::fs::write(&dot_git, &own).unwrap();
    }

    assert!(matches!(m.merge().await, BaseMerge::Merged { .. }));
}

#[test]
fn a_closed_folder_is_one_at_the_root_in_any_case() {
    for closed in [
        ".claude/a",
        ".codex/a/b",
        ".agents/a",
        ".Claude/a",
        ".claude",
    ] {
        assert!(super::super::merge_base::closed(closed), "{closed}");
    }
    for open in ["web/.claude/a", ".claude-notes", "claude/a", ".github/a"] {
        assert!(!super::super::merge_base::closed(open), "{open}");
    }
}

const HOOKS: &str = ".claude/settings.json";

impl Merging {
    async fn fails(&self) {
        let (head, status) = (self.head(), self.status());
        assert!(matches!(
            self.asked().await,
            Err(BaseMergeRefused::Failed(_))
        ));
        assert_eq!(self.head(), head);
        self.is_untouched(&status);
    }

    fn is_untouched(&self, status: &str) {
        assert_eq!(self.status(), status);
        assert_eq!(self.text(SKILL), "one\n");
        assert!(!self.worktree.join("src/theirs.txt").exists());
        assert!(!self.gitdir().join("MERGE_HEAD").exists());
        assert!(!self.gitdir().join("index.lock").exists());
    }

    fn commit_without_writing(&self, name: &str) {
        let from = self.s.data.path().join("not-written");
        std::fs::write(&from, "{}\n").unwrap();
        let blob = self.said(&["hash-object", "-w", from.to_str().unwrap()]);
        let entry = format!("100644,{blob},{name}");
        self.said(&["update-index", "--add", "--cacheinfo", &entry]);
        self.said(&["commit", "-q", "-m", "not on disk"]);
        self.said(&["update-index", "--skip-worktree", name]);
    }

    async fn asked_with(&self, cases: &str) -> Result<BaseMerge, BaseMergeRefused> {
        let (_folder, workspaces) = self.with_git_that(cases);
        let asked = workspaces
            .inner
            .merge_base(self.remote.project, self.id, "main");
        Ok(asked.await?)
    }

    fn with_git_that(&self, cases: &str) -> (tempfile::TempDir, Workspaces) {
        let folder = tempfile::tempdir_in(self.s.data.path()).unwrap();
        let script = folder.path().join("git");
        let real = Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap();
        let real = String::from_utf8(real.stdout).unwrap();
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nreal='{}'\nhere='{}'\ncase \"$*\" in\n{cases}\nesac\nexec \"$real\" \"$@\"\n",
                real.trim(),
                folder.path().display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let workspaces = self
            .s
            .workspaces_as(self.s.me, self.s.store.clone())
            .with_git(&script);
        (folder, workspaces)
    }

    fn scratch(&self) -> PathBuf {
        self.s
            .workspaces
            .inner
            .fetch_path(&format!("merge-{}", self.id))
    }

    fn holds_no_merge(&self, head: &str, status: &str) {
        assert_eq!(self.head(), head);
        assert_eq!(self.status(), status);
        for name in ["MERGE_HEAD", "MERGE_MSG", "MERGE_MODE"] {
            assert!(!self.gitdir().join(name).exists(), "{name}");
        }
    }

    async fn stop_the_daemon(&self, at: &str, ran: bool) {
        let first = if ran { "\"$real\" \"$@\"" } else { ":" };
        let (folder, stopped) = self.with_git_that(&format!(
            "*' {at} '*)\n{first}\ntouch \"$here/reached\"\nexec sleep 30;;"
        ));
        let reached = folder.path().join("reached");
        tokio::select! {
            done = stopped.inner.merge_base(self.remote.project, self.id, "main") => {
                panic!("the merge ended before the daemon was stopped: {done:?}")
            }
            () = until_there(&reached) => {}
        }
        assert!(self.gitdir().join("index.lock").exists());
    }
}

#[tokio::test]
async fn an_index_that_hides_a_file_from_git_is_left_alone() {
    let m = Merging::new(&[]).await;
    m.commit_without_writing(HOOKS);
    m.base(&[(SKILL, "two\n"), ("src/a.txt", "theirs\n")]);

    m.is_left_alone().await;
    m.said(&["update-index", "--assume-unchanged", "src/a.txt"]);
    m.write(&[("src/a.txt", "an edit\n")]);
    m.is_left_alone().await;

    assert!(!m.worktree.join(HOOKS).exists());
    assert_eq!(m.text("src/a.txt"), "an edit\n");

    let m = Merging::new(&[]).await;
    m.said(&["update-index", "--assume-unchanged", "src/a.txt"]);
    m.write(&[("src/a.txt", "an edit\n")]);
    m.base(&[(SKILL, "two\n"), ("src/a.txt", "theirs\n")]);

    m.is_left_alone().await;

    assert_eq!(m.text("src/a.txt"), "an edit\n");
}

#[tokio::test]
async fn a_closed_file_only_the_branch_changed_is_named() {
    let m = Merging::new(&[]).await;
    m.commit(&[(HOOKS, "{}\n")]);
    m.base(&[(SKILL, "two\n")]);

    m.is_closed(&[HOOKS]).await;
}

#[tokio::test]
async fn a_merge_that_cannot_be_handed_over_is_undone() {
    let m = Merging::new(&[]).await;
    m.commit(&[("src/a.txt", "ours\n")]);
    m.base(&[
        (SKILL, "two\n"),
        ("src/a.txt", "theirs\n"),
        ("src/theirs.txt", "theirs\n"),
    ]);
    let left = m.gitdir().join("MERGE_MSG.lock");
    std::fs::write(&left, "").unwrap();

    m.fails().await;

    assert_eq!(m.text("src/a.txt"), "ours\n");
    std::fs::remove_file(left).unwrap();
    assert_eq!(m.merge().await, in_progress(&["src/a.txt"]));
}

#[tokio::test]
async fn a_merge_whose_branch_cannot_be_moved_is_undone() {
    let m = Merging::new(&[(".codex/old.toml", "old\n")]).await;
    let src = m.remote.src();
    git(&src, &["rm", "-q", ".codex/old.toml"]);
    m.base(&[(SKILL, "two\n"), ("src/theirs.txt", "theirs\n")]);
    let left = m.clone().join(format!("{BRANCH_REF}.lock"));
    std::fs::write(&left, "").unwrap();

    m.fails().await;

    assert_eq!(m.text(".codex/old.toml"), "old\n");
    std::fs::remove_file(left).unwrap();
    assert!(matches!(m.merge().await, BaseMerge::Merged { .. }));
}

#[tokio::test]
async fn a_merge_that_is_not_pushed_is_told_again_until_it_is() {
    let m = Merging::new(&[]).await;
    m.base(&[(SKILL, "two\n")]);
    let merged = m.merge().await;
    assert_eq!(merged, BaseMerge::Merged { commit: m.head() });

    assert_eq!(m.merge().await, merged);
    m.commit(&[("src/more.txt", "more\n")]);
    assert_eq!(m.merge().await, merged);

    let pushed = format!("refs/remotes/origin/{BRANCH}");
    m.said(&["update-ref", &pushed, "HEAD"]);
    assert_eq!(m.merge().await, BaseMerge::NotNeeded);
}

#[tokio::test]
async fn a_newer_base_is_merged_as_well_until_the_first_merge_is_pushed() {
    let m = Merging::new(&[]).await;
    m.base(&[(SKILL, "two\n")]);
    assert!(matches!(m.merge().await, BaseMerge::Merged { .. }));
    let first = m.head();
    let newer = m.base(&[("src/later.txt", "later\n")]);

    let merged = m.merge().await;

    assert_eq!(merged, BaseMerge::Merged { commit: m.head() });
    assert_eq!(m.parents(), [first, newer]);
    assert_eq!(m.text("src/later.txt"), "later\n");
    assert_eq!(m.status(), "");
    assert_eq!(m.merge().await, merged);

    let pushed = format!("refs/remotes/origin/{BRANCH}");
    m.said(&["update-ref", &pushed, "HEAD"]);
    m.base(&[("src/later.txt", "last\n")]);
    assert_eq!(m.merge().await, BaseMerge::NotNeeded);
    assert_eq!(m.text("src/later.txt"), "later\n");
}

#[tokio::test]
async fn a_base_that_conflicts_after_an_unpushed_merge_is_left_for_the_session() {
    let m = Merging::new(&[]).await;
    m.base(&[(SKILL, "two\n")]);
    assert!(matches!(m.merge().await, BaseMerge::Merged { .. }));
    m.commit(&[("src/a.txt", "ours\n")]);
    m.base(&[("src/a.txt", "theirs\n")]);

    assert_eq!(m.merge().await, BaseMerge::NotNeeded);
}

#[tokio::test]
async fn a_merge_of_the_base_the_session_made_is_not_told_as_the_daemons() {
    let daemon = "Merge remote-tracking branch 'origin/main' into fac/7-1";
    for (name, email, subject, told) in [
        ("foundryd", "foundryd@localhost", daemon, true),
        ("foundryd", "foundryd@localhost", "Merge main", false),
        ("a session", "a@session", daemon, false),
    ] {
        let m = Merging::new(&[]).await;
        let base = m.base(&[("src/theirs.txt", "theirs\n")]);
        m.said(&["fetch", "-q", "origin", "main"]);
        m.said(&[
            "-c",
            &format!("user.name={name}"),
            "-c",
            &format!("user.email={email}"),
            "merge",
            "-q",
            "--no-ff",
            "-m",
            subject,
            &base,
        ]);

        let expected = if told {
            BaseMerge::Merged { commit: m.head() }
        } else {
            BaseMerge::NotNeeded
        };
        assert_eq!(m.merge().await, expected, "{name}: {subject}");
    }
}

#[tokio::test]
async fn a_merge_of_something_else_under_way_is_left_alone() {
    let m = Merging::new(&[]).await;
    m.said(&["checkout", "-q", "-b", "side"]);
    m.commit(&[("src/side.txt", "side\n"), (".claude/side.md", "side\n")]);
    m.said(&["checkout", "-q", BRANCH]);
    m.said(&["merge", "-q", "--no-ff", "--no-commit", "side"]);
    let merging = std::fs::read(m.gitdir().join("MERGE_HEAD")).unwrap();
    m.base(&[(SKILL, "two\n")]);

    m.is_left_alone().await;

    assert_eq!(
        std::fs::read(m.gitdir().join("MERGE_HEAD")).unwrap(),
        merging
    );
}

mod a_daemon_stopped_in_the_middle_of_a_merge {
    use super::*;

    async fn stopped(at: &str, ran: bool) -> (Merging, String, String) {
        let m = Merging::new(&[]).await;
        let head = m.head();
        let base = m.base(&[(SKILL, "two\n"), ("src/theirs.txt", "theirs\n")]);
        m.stop_the_daemon(at, ran).await;
        (m, head, base)
    }

    #[tokio::test]
    async fn merges_afresh_on_the_next_ask() {
        for (at, ran) in [
            ("merge-tree", false),
            ("merge", false),
            ("merge", true),
            ("update-ref --no-deref", true),
        ] {
            let (m, head, base) = stopped(at, ran).await;

            let merged = m.merge().await;

            assert_eq!(merged, BaseMerge::Merged { commit: m.head() }, "{at}");
            assert_eq!(m.parents(), [head, base], "{at}");
            assert_eq!(m.status(), "", "{at}");
            assert_eq!(m.text(SKILL), "two\n", "{at}");
            assert!(!m.gitdir().join("index.lock").exists(), "{at}");
        }
    }

    #[tokio::test]
    async fn hands_a_conflict_over_on_the_next_ask() {
        let m = Merging::new(&[]).await;
        m.commit(&[("src/a.txt", "ours\n")]);
        let base = m.base(&[(SKILL, "two\n"), ("src/a.txt", "theirs\n")]);
        m.stop_the_daemon("merge", true).await;
        let gitdir = m.gitdir();
        std::fs::write(gitdir.join("MERGE_MSG"), "half\n").unwrap();
        std::fs::write(gitdir.join("MERGE_MODE.lock"), "").unwrap();
        std::fs::write(gitdir.join("MERGE_HEAD"), format!("{base}\n")).unwrap();

        assert_eq!(m.merge().await, in_progress(&["src/a.txt"]));

        assert_eq!(m.text(SKILL), "two\n");
        assert!(!gitdir.join("index.lock").exists());
        assert!(!gitdir.join("MERGE_MODE.lock").exists());
        m.write(&[("src/a.txt", "both\n")]);
        m.said(&["add", "src/a.txt"]);
        m.said(&["commit", "-q", "--no-edit"]);
        assert_eq!(m.status(), "");
        assert_eq!(m.parents()[1], base);
    }

    #[tokio::test]
    async fn leaves_a_lock_that_is_not_its_own() {
        for (at, ran) in [("merge-tree", false), ("merge", true)] {
            let (m, head, base) = stopped(at, ran).await;
            let locked = m.gitdir().join("index.lock");
            let theirs = m.gitdir().join("theirs");
            std::fs::write(&theirs, "theirs\n").unwrap();
            std::fs::rename(&theirs, &locked).unwrap();
            let written = m.text(SKILL);

            let done = m.asked().await;

            assert_eq!(std::fs::read_to_string(&locked).unwrap(), "theirs\n");
            assert_eq!(m.text(SKILL), written, "{at}");
            if ran {
                assert!(matches!(done, Err(BaseMergeRefused::Again(_))), "{done:?}");
                std::fs::remove_file(&locked).unwrap();
                assert_eq!(m.merge().await, BaseMerge::Merged { commit: m.head() });
                assert_eq!(m.parents(), [head, base]);
                assert_eq!(m.status(), "");
            } else {
                assert_eq!(done, Ok(BaseMerge::LeftAlone));
            }
        }
    }

    #[tokio::test]
    async fn is_taken_back_when_its_lock_was_removed_since() {
        for at in ["merge", "update-ref --no-deref"] {
            let (m, head, base) = stopped(at, true).await;
            std::fs::remove_file(m.gitdir().join("index.lock")).unwrap();

            assert_eq!(
                m.merge().await,
                BaseMerge::Merged { commit: m.head() },
                "{at}"
            );

            assert_eq!(m.parents(), [head, base], "{at}");
            assert_eq!(m.status(), "", "{at}");
        }
    }

    #[tokio::test]
    async fn is_not_taken_back_once_it_was_finished() {
        let (m, _, _) = stopped("merge", true).await;
        let marker = m.scratch().join("foundry-merge.json");
        let text = std::fs::read(&marker).unwrap();
        let merged = m.merge().await;
        std::fs::create_dir(m.scratch()).unwrap();
        std::fs::write(&marker, text).unwrap();
        std::fs::write(m.scratch().join("foundry-installing"), "").unwrap();
        m.write(&[("src/theirs.txt", "an edit\n")]);

        assert_eq!(m.merge().await, merged);

        assert_eq!(m.text("src/theirs.txt"), "an edit\n");
    }

    #[tokio::test]
    async fn leaves_a_worktree_that_is_off_its_branch_since() {
        let (m, _, _) = stopped("merge", true).await;
        m.said(&["symbolic-ref", "HEAD", "refs/heads/elsewhere"]);
        m.write(&[("src/theirs.txt", "an edit\n")]);

        assert_eq!(m.merge().await, BaseMerge::LeftAlone);

        assert!(!m.gitdir().join("index.lock").exists());
        assert_eq!(m.text(SKILL), "two\n");
        assert_eq!(m.text("src/theirs.txt"), "an edit\n");
    }

    #[tokio::test]
    async fn keeps_an_edit_made_since_and_takes_its_own_files_back() {
        let (m, head, _) = stopped("merge", true).await;
        assert_eq!(m.text(SKILL), "two\n");
        m.write(&[("src/ours.txt", "an edit\n")]);

        assert_eq!(m.merge().await, BaseMerge::LeftAlone);

        assert_eq!(m.head(), head);
        assert_eq!(m.text("src/ours.txt"), "an edit\n");
        m.is_untouched("M src/ours.txt");
    }

    #[tokio::test]
    async fn leaves_a_branch_that_moved_since() {
        for (at, ran) in [("merge-tree", false), ("merge", true)] {
            let (m, head, _) = stopped(at, ran).await;
            let tree = m.said(&["rev-parse", "HEAD^{tree}"]);
            let moved = m.said(&["commit-tree", &tree, "-p", &head, "-m", "moved"]);
            m.said(&["update-ref", BRANCH_REF, &moved]);

            let done = m.merge().await;

            assert!(!m.gitdir().join("index.lock").exists());
            if ran {
                assert_eq!(done, BaseMerge::LeftAlone);
                assert_eq!(m.head(), moved);
                assert_eq!(m.text(SKILL), "two\n");
            } else {
                assert!(matches!(done, BaseMerge::Merged { .. }));
                assert_eq!(m.parents()[0], moved);
            }
        }
    }
}

mod a_merge_that_could_not_be_finished {
    use super::*;

    const LOSES_THE_LOCK_ONCE_THE_BRANCH_MOVED: &str = "*' update-ref --no-deref '*)
if mkdir \"$here/moved\" 2>/dev/null; then
\"$real\" \"$@\" || exit 1
rm GITDIR/index.lock
exit 0
fi;;";
    const LOSES_THE_LOCK_ONCE_THE_CONFLICT_IS_CHECKED: &str = "*' diff-files '*)
\"$real\" \"$@\" || exit 1
rm GITDIR/index.lock
exit 0;;";
    const CANNOT_MOVE_THE_BRANCH_BACK: &str = "*' update-ref --no-deref '*)
mkdir \"$here/moved\" 2>/dev/null || exit 1
\"$real\" \"$@\" || exit 1
rm SCRATCH/index
exit 0;;";
    const CANNOT_RESTORE: &str = "*' commit-tree '* | *' restore '*)
exit 1;;";
    const LOSES_THE_LOCK_AND_CANNOT_MOVE_THE_BRANCH_BACK: &str = "*' update-ref --no-deref '*)
mkdir \"$here/moved\" 2>/dev/null || exit 1
\"$real\" \"$@\" || exit 1
rm GITDIR/index.lock
exit 0;;";
    const LOSES_THE_LOCK_AND_CANNOT_RESTORE: &str = "*' commit-tree '*)
rm GITDIR/index.lock
exit 1;;
*' restore '*)
exit 1;;";
    const LOSES_THE_LOCK_TO_ANOTHER: &str = "*' update-ref --no-deref '*)
if mkdir \"$here/moved\" 2>/dev/null; then
\"$real\" \"$@\" || exit 1
rm GITDIR/index.lock
echo theirs > GITDIR/index.lock
exit 0
fi;;";
    const NAMES_OUR_SIDE_OTHERWISE: &str = "*' merge-tree '*' HEAD '*)
for arg do
shift
[ \"$arg\" = HEAD ] && arg=refs/heads/held
set -- \"$@\" \"$arg\"
done;;";

    fn cases(m: &Merging, cases: &str) -> String {
        cases
            .replace("GITDIR", &format!("'{}'", m.gitdir().display()))
            .replace("SCRATCH", &format!("'{}'", m.scratch().display()))
    }

    async fn conflicting() -> (Merging, String) {
        let m = Merging::new(&[]).await;
        m.commit(&[("src/a.txt", "ours\n")]);
        let base = m.base(&[
            (SKILL, "two\n"),
            ("src/a.txt", "theirs\n"),
            ("src/theirs.txt", "theirs\n"),
        ]);
        (m, base)
    }

    fn is_kept(m: &Merging) {
        assert!(m.gitdir().join("index.lock").exists());
        assert!(m.scratch().join("foundry-merge.json").exists());
    }

    fn is_over(m: &Merging) {
        assert!(!m.gitdir().join("index.lock").exists());
        assert!(!m.scratch().exists());
    }

    #[tokio::test]
    async fn moves_the_branch_back_when_the_index_cannot_be_put_in_place() {
        let m = Merging::new(&[]).await;
        let head = m.head();
        let base = m.base(&[(SKILL, "two\n"), ("src/theirs.txt", "theirs\n")]);

        let failed = m
            .asked_with(&cases(&m, LOSES_THE_LOCK_ONCE_THE_BRANCH_MOVED))
            .await;

        assert!(
            matches!(failed, Err(BaseMergeRefused::Failed(_))),
            "{failed:?}"
        );
        m.holds_no_merge(&head, "");
        m.is_untouched("");
        is_over(&m);
        assert_eq!(m.merge().await, BaseMerge::Merged { commit: m.head() });
        assert_eq!(m.parents(), [head, base]);
    }

    #[tokio::test]
    async fn hands_no_conflict_over_when_the_index_cannot_be_put_in_place() {
        let (m, _) = conflicting().await;
        let head = m.head();

        let failed = m
            .asked_with(&cases(&m, LOSES_THE_LOCK_ONCE_THE_CONFLICT_IS_CHECKED))
            .await;

        assert!(
            matches!(failed, Err(BaseMergeRefused::Failed(_))),
            "{failed:?}"
        );
        m.holds_no_merge(&head, "");
        m.is_untouched("");
        assert_eq!(m.text("src/a.txt"), "ours\n");
        is_over(&m);
        assert_eq!(m.merge().await, in_progress(&["src/a.txt"]));
    }

    #[tokio::test]
    async fn is_taken_back_on_a_later_ask_when_its_files_could_not_be() {
        let m = Merging::new(&[]).await;
        let head = m.head();
        let base = m.base(&[(SKILL, "two\n"), ("src/theirs.txt", "theirs\n")]);

        for _ in 0..2 {
            let failed = m.asked_with(CANNOT_RESTORE).await;

            assert!(
                matches!(failed, Err(BaseMergeRefused::Again(_))),
                "{failed:?}"
            );
            assert_eq!(m.text(SKILL), "two\n");
            assert_eq!(m.head(), head);
            is_kept(&m);
        }

        assert_eq!(m.merge().await, BaseMerge::Merged { commit: m.head() });
        assert_eq!(m.parents(), [head, base]);
        assert_eq!(m.status(), "");
        is_over(&m);
    }

    #[tokio::test]
    async fn is_taken_back_on_a_later_ask_when_the_branch_could_not_be_moved_back() {
        let m = Merging::new(&[]).await;
        let head = m.head();
        let base = m.base(&[(SKILL, "two\n"), ("src/theirs.txt", "theirs\n")]);

        let failed = m.asked_with(&cases(&m, CANNOT_MOVE_THE_BRANCH_BACK)).await;

        assert!(
            matches!(failed, Err(BaseMergeRefused::Again(_))),
            "{failed:?}"
        );
        assert_ne!(m.head(), head);
        is_kept(&m);

        assert_eq!(m.merge().await, BaseMerge::Merged { commit: m.head() });
        assert_eq!(m.parents(), [head, base]);
        assert_eq!(m.status(), "");
        is_over(&m);
    }

    #[tokio::test]
    async fn is_taken_back_on_a_later_ask_when_its_merge_files_could_not_be() {
        let (m, _) = conflicting().await;
        let blocked = m.gitdir().join("MERGE_MODE");
        std::fs::create_dir(&blocked).unwrap();

        for _ in 0..2 {
            let failed = m.asked().await;

            assert!(
                matches!(failed, Err(BaseMergeRefused::Again(_))),
                "{failed:?}"
            );
            is_kept(&m);
        }

        std::fs::remove_dir(&blocked).unwrap();
        assert_eq!(m.merge().await, in_progress(&["src/a.txt"]));
        is_over(&m);
    }

    #[tokio::test]
    async fn is_taken_back_on_a_later_ask_when_its_lock_was_lost_as_well() {
        for lost in [
            LOSES_THE_LOCK_AND_CANNOT_MOVE_THE_BRANCH_BACK,
            LOSES_THE_LOCK_AND_CANNOT_RESTORE,
        ] {
            let m = Merging::new(&[]).await;
            let head = m.head();
            let base = m.base(&[(SKILL, "two\n"), ("src/theirs.txt", "theirs\n")]);

            let failed = m.asked_with(&cases(&m, lost)).await;

            assert!(
                matches!(failed, Err(BaseMergeRefused::Again(_))),
                "{failed:?}"
            );
            assert!(!m.gitdir().join("index.lock").exists());
            let failed = m.asked_with(CANNOT_RESTORE).await;
            assert!(
                matches!(failed, Err(BaseMergeRefused::Again(_))),
                "{failed:?}"
            );
            is_kept(&m);

            assert_eq!(m.merge().await, BaseMerge::Merged { commit: m.head() });
            assert_eq!(m.parents(), [head, base]);
            assert_eq!(m.status(), "");
            is_over(&m);
        }
    }

    #[tokio::test]
    async fn never_puts_the_lock_of_another_in_the_indexs_place() {
        let m = Merging::new(&[]).await;
        let head = m.head();
        m.base(&[(SKILL, "two\n"), ("src/theirs.txt", "theirs\n")]);

        let failed = m.asked_with(&cases(&m, LOSES_THE_LOCK_TO_ANOTHER)).await;

        assert!(
            matches!(failed, Err(BaseMergeRefused::Failed(_))),
            "{failed:?}"
        );
        let locked = m.gitdir().join("index.lock");
        assert_eq!(std::fs::read_to_string(&locked).unwrap(), "theirs\n");
        std::fs::remove_file(locked).unwrap();
        m.holds_no_merge(&head, "");
        m.is_untouched("");
    }

    #[tokio::test]
    async fn is_reported_half_done_after_ten_minutes_and_still_taken_back_later() {
        let (m, _) = conflicting().await;
        let blocked = m.gitdir().join("MERGE_MODE");
        std::fs::create_dir(&blocked).unwrap();
        for wait in [0, 599] {
            m.s.clock.advance(Duration::from_secs(wait));
            let failed = m.asked().await;
            assert!(
                matches!(failed, Err(BaseMergeRefused::Again(_))),
                "{failed:?}"
            );
        }

        m.s.clock.advance(Duration::from_secs(1));
        let half = m.merge().await;

        let BaseMerge::HalfMerged { worktree, reason } = half else {
            panic!("{half:?}")
        };
        assert_eq!(worktree, m.worktree.display().to_string());
        assert!(!reason.is_empty());
        is_kept(&m);

        std::fs::remove_dir(&blocked).unwrap();
        assert_eq!(m.merge().await, in_progress(&["src/a.txt"]));
        is_over(&m);
        assert!(m.s.workspaces.inner.half_merged.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn leaves_nothing_behind_once_its_workspace_is_archived() {
        let (m, _) = conflicting().await;
        std::fs::create_dir(m.gitdir().join("MERGE_MODE")).unwrap();
        assert!(m.asked().await.is_err());
        is_kept(&m);

        m.s.workspaces.archive(m.id, true).await.unwrap();

        assert!(!m.scratch().exists());
        assert!(m.s.workspaces.inner.half_merged.lock().unwrap().is_empty());
    }

    async fn a_folder_over_an_edited_file() -> Merging {
        let m = Merging::new(&[("src/x", "one\n")]).await;
        m.commit(&[("src/x", "ours\n")]);
        let src = m.remote.src();
        git(&src, &["rm", "-q", "src/x"]);
        m.base(&[(SKILL, "two\n"), ("src/x/mod.rs", "theirs\n")]);
        m
    }

    #[tokio::test]
    async fn a_file_the_base_made_a_folder_is_handed_over() {
        let m = a_folder_over_an_edited_file().await;

        assert_eq!(m.merge().await, in_progress(&["src/x~HEAD"]));

        assert_eq!(m.text(SKILL), "two\n");
        assert_eq!(m.text("src/x~HEAD"), "ours\n");
        assert_eq!(m.text("src/x/mod.rs"), "theirs\n");
    }

    #[tokio::test]
    async fn leaves_no_file_behind_that_was_moved_out_of_a_folders_way() {
        let m = a_folder_over_an_edited_file().await;
        let head = m.head();
        let left = m.gitdir().join("MERGE_MSG.lock");
        std::fs::write(&left, "").unwrap();

        m.fails().await;

        m.holds_no_merge(&head, "");
        assert_eq!(m.text("src/x"), "ours\n");
        assert!(!m.worktree.join("src/x~HEAD").exists());
    }

    #[tokio::test]
    async fn leaves_no_file_behind_that_the_plan_did_not_name() {
        let m = a_folder_over_an_edited_file().await;
        let head = m.head();

        let failed = m.asked_with(NAMES_OUR_SIDE_OTHERWISE).await;

        assert!(
            matches!(failed, Err(BaseMergeRefused::Failed(_))),
            "{failed:?}"
        );
        m.holds_no_merge(&head, "");
        assert_eq!(m.text("src/x"), "ours\n");
        assert_eq!(m.text(SKILL), "one\n");
        assert!(!m.worktree.join("src/x~HEAD").exists());
        assert_eq!(m.merge().await, in_progress(&["src/x~HEAD"]));
    }

    #[tokio::test]
    async fn a_newer_base_that_changes_no_file_is_undone_too() {
        let m = Merging::new(&[("src/same.txt", "one\n")]).await;
        m.base(&[(SKILL, "two\n")]);
        assert!(matches!(m.merge().await, BaseMerge::Merged { .. }));
        m.commit(&[("src/same.txt", "same\n")]);
        let head = m.head();
        let newer = m.base(&[("src/same.txt", "same\n")]);

        let failed = m
            .asked_with(&cases(&m, LOSES_THE_LOCK_ONCE_THE_BRANCH_MOVED))
            .await;

        assert!(
            matches!(failed, Err(BaseMergeRefused::Failed(_))),
            "{failed:?}"
        );
        m.holds_no_merge(&head, "");
        assert_eq!(m.merge().await, BaseMerge::Merged { commit: m.head() });
        assert_eq!(m.parents(), [head, newer]);
    }
}

mod a_file_git_ignores {
    use super::*;

    #[tokio::test]
    async fn is_kept_when_the_base_makes_a_folder_of_it() {
        for link in [false, true] {
            let m = Merging::new(&[(".gitignore", "config/local\n")]).await;
            m.write(&[("config/local", "mine\n")]);
            if link {
                let local = m.worktree.join("config/local");
                std::fs::rename(&local, m.worktree.join("config/kept")).unwrap();
                m.said(&["add", "config/kept"]);
                m.said(&["commit", "-qm", "kept"]);
                std::os::unix::fs::symlink("kept", local).unwrap();
            }
            let head = m.head();
            m.base(&[(SKILL, "two\n")]);
            let src = m.remote.src();
            std::fs::create_dir_all(src.join("config/local")).unwrap();
            std::fs::write(src.join("config/local/defaults.toml"), "theirs\n").unwrap();
            git(&src, &["add", "-f", "config/local/defaults.toml"]);
            git(&src, &["commit", "-qm", "defaults"]);
            git(&src, &["push", "-q", "origin", "main"]);

            assert_eq!(m.merge().await, BaseMerge::LeftAlone, "{link}");

            m.holds_no_merge(&head, "");
            assert_eq!(m.text("config/local"), "mine\n", "{link}");
            assert_eq!(m.text(SKILL), "one\n", "{link}");
        }
    }

    #[tokio::test]
    async fn is_kept_when_the_base_makes_a_file_of_its_folder() {
        let m = Merging::new(&[(".gitignore", "*.cache\n")]).await;
        m.write(&[("config/local/x.cache", "mine\n")]);
        let head = m.head();
        m.base(&[(SKILL, "two\n"), ("config/local", "theirs\n")]);

        assert_eq!(m.merge().await, BaseMerge::LeftAlone);

        m.holds_no_merge(&head, "");
        assert_eq!(m.text("config/local/x.cache"), "mine\n");
    }
}

mod project_login {
    use super::super::project_login::{LOGIN, REFUSED, named, refuse_tokens};
    use super::*;

    #[tokio::test]
    async fn the_base_is_fetched_with_the_projects_login_and_the_merge_is_not_committed_as_it() {
        let m = Merging::on(Setup::with_git_log(Some(secrets_with_token())), &[]).await;
        {
            let mut store = m.s.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings
                .projects
                .iter_mut()
                .find(|p| p.id == m.remote.project)
                .unwrap()
                .login = Some("rawphp".into());
            assert!(store.apply_settings(settings).unwrap());
        }
        m.base(&[(SKILL, "two\n")]);
        let mark = m.s.git_calls().len();

        assert!(matches!(m.merge().await, BaseMerge::Merged { .. }));

        let fetched: Vec<_> =
            m.s.git_calls()
                .into_iter()
                .skip(mark)
                .filter(|(_, _, args, ..)| args.contains("+refs/heads/main:"))
                .collect();
        assert_eq!(fetched.len(), 1, "{fetched:#?}");
        assert!(fetched[0].0, "{fetched:#?}");
        assert!(
            !m.said(&["log", "-1", "--format=%an %cn"])
                .contains("rawphp")
        );
    }

    #[tokio::test]
    async fn a_login_github_refuses_is_named_in_the_error_and_asked_once() {
        let m = Merging::on(Setup::with_git_log(Some(secrets_with_token())), &[]).await;
        named(&m.s, m.remote.project, LOGIN);
        m.base(&[(SKILL, "two\n")]);
        let mark = m.s.git_calls().len();
        refuse_tokens(
            &m.s,
            "fatal: Authentication failed for 'https://github.com/a/b/'",
        );

        let Err(BaseMergeRefused::Failed(error)) = m.asked().await else {
            panic!("GitHub refused the login and the merge went on");
        };

        assert!(error.ends_with(REFUSED), "{error}");
        assert!(!error.contains(TOKEN), "{error}");
        let fetched: Vec<_> =
            m.s.git_calls()
                .into_iter()
                .skip(mark)
                .filter(|(_, _, args, ..)| args.contains("+refs/heads/main:"))
                .collect();
        assert_eq!(fetched.len(), 1, "{fetched:#?}");
    }
}

mod host_tokens {
    use super::super::host_tokens::{ALICE, PRIVATE, asked, only_names, serve};
    use super::*;

    #[tokio::test]
    async fn the_base_branch_is_fetched_with_the_token_stored_for_the_projects_host() {
        let secrets = Arc::new(MemorySecrets::default());
        secrets.set("gitlab:alice", ALICE).unwrap();
        let m = Merging::on(Setup::with_git_log(Some(secrets)), &[]).await;
        m.base(&[(SKILL, "theirs\n")]);
        let repo = "https://alice@gitlab.com/acme/private";
        serve(&m.s, &m.remote, repo, "gitlab.com", "oauth2");

        let merged = m.asked().await;
        assert!(matches!(merged, Ok(BaseMerge::Merged { .. })), "{merged:?}");

        let asked = asked(&m.s);
        assert!(!asked.is_empty());
        for call in &asked {
            assert_eq!((call.user.as_str(), call.token.as_str()), ("oauth2", ALICE));
        }
        let calls: Vec<String> = asked.into_iter().map(|call| call.args).collect();
        only_names(PRIVATE, &calls);
        assert_eq!(m.text(SKILL), "theirs\n");
        let people = m.said(&["log", "-1", "--format=%an %ae %cn %ce"]);
        assert!(!people.contains("gitlab:alice"), "{people}");
    }
}
