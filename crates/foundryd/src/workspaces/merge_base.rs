use std::collections::BTreeSet;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use foundry_proto::ids::{ProjectId, WorkspaceId};
use serde::{Deserialize, Serialize};

use super::git::read_worktree_gitdir;
use super::{Inner, WorkspaceError, Workspaces, branch_refused, carried_logins, is_commit_id};
use super::{remove_any, stderr_tail};
use crate::git_auth::GitAuth;
use crate::process;

const CLOSED: [&str; 3] = [".claude", ".codex", ".agents"];
const UNDERWAY: [&str; 4] = [
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "rebase-merge",
    "rebase-apply",
];
const MERGE_FILES: [&str; 3] = ["MERGE_MSG", "MERGE_MODE", "MERGE_HEAD"];
const HELD: &str = "refs/heads/held";
const FETCHED: &str = "refs/heads/fetched";
const NO_LOGIN: (&str, &str) = ("foundryd", "foundryd@localhost");

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum BaseMerge {
    NotNeeded,
    LeftAlone,
    Merged {
        commit: String,
    },
    InProgress {
        #[serde(default)]
        paths: Vec<String>,
    },
    Closed {
        #[serde(default)]
        paths: Vec<String>,
    },
    #[serde(other)]
    Unknown,
}

pub(super) fn closed(path: &str) -> bool {
    let first = path.split('/').next().unwrap_or_default();
    CLOSED
        .iter()
        .any(|folder| first.eq_ignore_ascii_case(folder))
}

enum Halt {
    Left(&'static str),
    Failed(WorkspaceError),
}

impl<E: Into<WorkspaceError>> From<E> for Halt {
    fn from(error: E) -> Self {
        Self::Failed(error.into())
    }
}

struct Merge<'a> {
    inner: &'a Inner,
    scratch: &'a Path,
    clone: PathBuf,
    worktree: PathBuf,
    branch: String,
    identity: (String, String),
}

struct Plan {
    tree: String,
    conflicts: BTreeSet<String>,
    written: BTreeSet<String>,
}

enum Planned {
    Nothing,
    Refused(Vec<String>),
    Merge(Plan),
}

struct Said {
    code: i32,
    out: String,
}

impl Said {
    fn paths(&self) -> impl Iterator<Item = &str> {
        self.out.split('\0').filter(|path| !path.is_empty())
    }
}

impl Workspaces {
    pub async fn merge_base(
        &self,
        workspace: WorkspaceId,
        base: &str,
    ) -> Result<BaseMerge, String> {
        let Some(project) = self.factory_project(workspace) else {
            return Err("the workspace is not the factory's".to_owned());
        };
        let inner = self.inner.clone();
        let base = base.to_owned();
        self.locked(workspace, async move {
            inner.merge_base(project, workspace, &base).await
        })
        .await
        .map_err(|error: WorkspaceError| crate::secrets::redact(&error.to_string()))
    }
}

impl Inner {
    async fn merge_base(
        &self,
        project: ProjectId,
        workspace: WorkspaceId,
        base: &str,
    ) -> Result<BaseMerge, WorkspaceError> {
        if branch_refused(base) {
            return Err(WorkspaceError::BranchRefused(base.to_owned()));
        }
        let body = self.live(workspace).await?;
        let worktree = self.folder(&body).await;
        let scratch = self.merge_scratch(workspace).await?;
        let done = async {
            let (tip, identity) = self.base_tip(project, base, &body.branch, &scratch).await?;
            let merge = Merge {
                inner: self,
                scratch: &scratch,
                clone: self.clone_path(project),
                worktree,
                branch: body.branch,
                identity,
            };
            merge.run(base, &tip).await
        }
        .await;
        if let Err(error) = remove_any(&scratch).await {
            tracing::warn!(
                path = %scratch.display(),
                %error,
                "a merge's scratch repository could not be removed; the next merge removes it first"
            );
        }
        match done {
            Ok(done) => Ok(done),
            Err(Halt::Left(why)) => {
                tracing::info!(%workspace, why, "the base branch was not merged for a build");
                Ok(BaseMerge::LeftAlone)
            }
            Err(Halt::Failed(error)) => Err(error),
        }
    }

    async fn merge_scratch(&self, workspace: WorkspaceId) -> Result<PathBuf, WorkspaceError> {
        let parent = self.data.join("fetches");
        let scratch = parent.join(format!("merge-{workspace}.git"));
        tokio::fs::create_dir_all(&parent).await?;
        remove_any(&scratch).await?;
        let mut init = crate::git_auth::isolated(&self.git, &parent);
        init.args(["init", "--quiet", "--bare", "--template=", "--"])
            .arg(&scratch);
        self.said("init", init).await?;
        Ok(scratch)
    }

    async fn base_tip(
        &self,
        project: ProjectId,
        base: &str,
        branch: &str,
        scratch: &Path,
    ) -> Result<(String, (String, String)), WorkspaceError> {
        let clone = &self.clone_path(project);
        self.hold(scratch, clone, branch).await?;
        let (repo, logins) = self
            .with_store(move |store| {
                let settings = store.settings_shared()?;
                let logins = carried_logins(&settings, project, None);
                Ok(settings.project(project).map(|p| (p.repo.clone(), logins)))
            })
            .await?
            .ok_or(WorkspaceError::UnknownProject(project))?;
        let auth = match logins? {
            Some(logins) => Some(self.auth(logins).await?),
            None => None,
        };
        let mut fetch = self.beside(scratch, clone, auth.as_ref());
        crate::git_auth::allow_local_remote(&mut fetch, &repo);
        fetch
            .args(["-c", "gc.auto=0", "-c", "maintenance.auto=false"])
            .args(["fetch", "--quiet", "--no-tags", "--no-write-fetch-head"])
            .args(["--no-recurse-submodules", "--", &repo])
            .arg(format!("+refs/heads/{base}:{FETCHED}"));
        self.said("fetch", fetch).await?;
        let mut read = self.beside(scratch, clone, None);
        read.args(["rev-parse", "--verify", "--quiet", FETCHED]);
        let tip = self.said("rev-parse", read).await?.out.trim().to_owned();
        if !is_commit_id(&tip) {
            return Err(WorkspaceError::Git {
                command: "fetch",
                stderr: format!("the project's remote gave no commit for the branch {base}"),
            });
        }
        let identity = auth.as_ref().map_or_else(
            || (NO_LOGIN.0.to_owned(), NO_LOGIN.1.to_owned()),
            |auth| {
                let login = auth.login();
                (
                    login.to_owned(),
                    format!("{login}@users.noreply.github.com"),
                )
            },
        );
        Ok((tip, identity))
    }

    async fn hold(&self, scratch: &Path, clone: &Path, branch: &str) -> Result<(), WorkspaceError> {
        let mut read = crate::git_auth::isolated(&self.git, clone);
        crate::git_auth::in_repo(&mut read, clone);
        read.args(["rev-parse", "--verify", "--quiet"])
            .arg(format!("refs/heads/{branch}^{{commit}}"));
        let head = self.said("rev-parse", read).await?.out;
        if !head.is_empty() {
            let mut held = self.beside(scratch, clone, None);
            held.args(["update-ref", HELD, head.trim()]);
            self.said("update-ref", held).await?;
        }
        Ok(())
    }

    fn beside(
        &self,
        scratch: &Path,
        clone: &Path,
        auth: Option<&GitAuth>,
    ) -> std::process::Command {
        let mut run = std::process::Command::new(&self.git);
        match auth {
            Some(auth) => auth.apply(&mut run),
            None => crate::git_auth::harden(&mut run),
        }
        run.current_dir(scratch).stdin(std::process::Stdio::null());
        crate::git_auth::in_repo(&mut run, scratch);
        run.env("GIT_OBJECT_DIRECTORY", clone.join("objects"));
        run
    }

    async fn said(
        &self,
        command: &'static str,
        run: std::process::Command,
    ) -> Result<Said, WorkspaceError> {
        let failed = |stderr: String| WorkspaceError::Git { command, stderr };
        let mut run = tokio::process::Command::from(run);
        let out = process::output_within(&mut run, self.git_within)
            .await
            .ok_or_else(|| failed("did not finish in time and was stopped".to_owned()))?
            .map_err(|error| failed(format!("git could not be run: {error}")))?;
        match out.status.code() {
            Some(code @ (0 | 1)) => Ok(Said {
                code,
                out: String::from_utf8_lossy(&out.stdout).into_owned(),
            }),
            _ => Err(failed(stderr_tail(&String::from_utf8_lossy(&out.stderr)))),
        }
    }
}

impl Merge<'_> {
    async fn run(&self, base: &str, tip: &str) -> Result<BaseMerge, Halt> {
        let gitdir = own_gitdir(&self.worktree, &self.clone)
            .ok_or(Halt::Left("the worktree's git folder is not its own"))?;
        if !on_branch(&gitdir, &self.branch) {
            return Err(Halt::Left("the worktree is not on its branch"));
        }
        if UNDERWAY.iter().any(|name| there(&gitdir.join(name))) {
            return Err(Halt::Left("another git command is under way"));
        }
        let held = HeldIndex::take(&gitdir)?.ok_or(Halt::Left("the index is locked"))?;
        let head = self
            .inner
            .rev(
                &self.clone,
                &format!("refs/heads/{}^{{commit}}", self.branch),
            )
            .await?
            .ok_or(Halt::Left("the branch has no commit"))?;
        std::fs::write(self.scratch.join("HEAD"), format!("{head}\n"))?;
        copy_index(&gitdir.join("index"), &self.scratch.join("index"))?;

        if there(&gitdir.join("MERGE_HEAD")) {
            return self.under_way(&gitdir, &head, tip).await;
        }
        if self.is_ancestor(tip, &head).await? {
            return Ok(BaseMerge::NotNeeded);
        }
        let plan = match self.plan(&head, tip).await? {
            Planned::Nothing => return Ok(BaseMerge::NotNeeded),
            Planned::Refused(paths) => {
                return if self.dirty().await? {
                    Err(Halt::Left("the worktree has uncommitted changes"))
                } else {
                    Ok(BaseMerge::Closed { paths })
                };
            }
            Planned::Merge(plan) => plan,
        };
        if self.dirty().await? {
            return Err(Halt::Left("the worktree has uncommitted changes"));
        }
        if self.in_the_way(&head, &plan).await? {
            return Err(Halt::Left("an untracked file is in the merge's way"));
        }
        let done = self.merge(base, &head, tip, &plan, &gitdir, held).await;
        if done.is_err() {
            self.undo(&plan).await;
        }
        done
    }

    async fn merge(
        &self,
        base: &str,
        head: &str,
        tip: &str,
        plan: &Plan,
        gitdir: &Path,
        held: HeldIndex,
    ) -> Result<BaseMerge, Halt> {
        let subject = format!(
            "Merge remote-tracking branch 'origin/{base}' into {}",
            self.branch
        );
        self.git(
            "merge",
            &["--no-ff", "--no-commit", "--no-stat", "-m", &subject, tip],
        )
        .await?;
        if !there(&self.scratch.join("MERGE_HEAD"))
            || self.unmerged().await? != plan.conflicts
            || !self.closed_files_are_in(&plan.tree).await?
        {
            return Err(unlike_the_plan());
        }
        let index = self.scratch.join("index");
        if !plan.conflicts.is_empty() {
            let placed = place(self.scratch, gitdir).and_then(|()| held.install(&index));
            if let Err(error) = placed {
                for name in MERGE_FILES {
                    let _ = std::fs::remove_file(gitdir.join(name));
                }
                return Err(error.into());
            }
            return Ok(BaseMerge::InProgress {
                paths: plan.conflicts.iter().cloned().collect(),
            });
        }
        let staged = self
            .git("diff-index", &["--cached", "--quiet", &plan.tree, "--"])
            .await?;
        if staged.code != 0 {
            return Err(unlike_the_plan());
        }
        let commit = self
            .git(
                "commit-tree",
                &[&plan.tree, "-p", head, "-p", tip, "-m", &subject],
            )
            .await?
            .out
            .trim()
            .to_owned();
        self.move_branch(&commit, head).await?;
        if let Err(error) = held.install(&index) {
            self.move_branch(head, &commit).await?;
            return Err(error.into());
        }
        Ok(BaseMerge::Merged { commit })
    }

    async fn under_way(&self, gitdir: &Path, head: &str, tip: &str) -> Result<BaseMerge, Halt> {
        const OTHER: Halt = Halt::Left("a merge the daemon did not start is under way");
        let merging = read_plain(&gitdir.join("MERGE_HEAD"))?;
        let merging = merging.trim();
        if !is_commit_id(merging) || !self.is_ancestor(merging, tip).await? {
            return Err(OTHER);
        }
        let Planned::Merge(plan) = self.plan(head, merging).await? else {
            return Err(OTHER);
        };
        if !self.closed_files_are_in(&plan.tree).await? {
            return Err(OTHER);
        }
        Ok(BaseMerge::InProgress {
            paths: self.unmerged().await?.into_iter().collect(),
        })
    }

    async fn plan(&self, head: &str, tip: &str) -> Result<Planned, WorkspaceError> {
        let merged = self
            .git(
                "merge-tree",
                &[
                    "--write-tree",
                    "-z",
                    "--name-only",
                    "--no-messages",
                    head,
                    tip,
                ],
            )
            .await?;
        let mut said = merged.paths();
        let tree = said.next().unwrap_or_default().to_owned();
        if !is_commit_id(&tree) {
            return Err(WorkspaceError::Git {
                command: "merge-tree",
                stderr: "named no tree".to_owned(),
            });
        }
        let conflicts: BTreeSet<String> = said.map(str::to_owned).collect();
        let written = self.differing(head, &tree).await?;
        let mut refused: BTreeSet<String> = conflicts
            .iter()
            .filter(|path| closed(path))
            .cloned()
            .collect();
        let writes: Vec<&String> = written.iter().filter(|path| closed(path)).collect();
        if writes.is_empty() && refused.is_empty() {
            return Ok(Planned::Nothing);
        }
        let fork = self.git("merge-base", &[head, tip]).await?;
        let ours = self.differing(fork.out.trim(), head).await?;
        let not_theirs = self.differing(tip, &tree).await?;
        refused.extend(
            writes
                .into_iter()
                .filter(|path| ours.contains(*path) || not_theirs.contains(*path))
                .cloned(),
        );
        if !refused.is_empty() {
            return Ok(Planned::Refused(refused.into_iter().collect()));
        }
        Ok(Planned::Merge(Plan {
            tree,
            conflicts,
            written,
        }))
    }

    async fn differing(&self, from: &str, to: &str) -> Result<BTreeSet<String>, WorkspaceError> {
        let said = self
            .git(
                "diff-tree",
                &["-r", "-z", "--no-renames", "--name-only", from, to],
            )
            .await?;
        Ok(said.paths().map(str::to_owned).collect())
    }

    async fn is_ancestor(&self, commit: &str, of: &str) -> Result<bool, WorkspaceError> {
        let said = self
            .git("merge-base", &["--is-ancestor", commit, of])
            .await?;
        Ok(said.code == 0)
    }

    async fn unmerged(&self) -> Result<BTreeSet<String>, WorkspaceError> {
        let said = self.git("ls-files", &["--unmerged", "-z"]).await?;
        Ok(said
            .paths()
            .filter_map(|entry| entry.split_once('\t'))
            .map(|(_, path)| path.to_owned())
            .collect())
    }

    async fn closed_files_are_in(&self, tree: &str) -> Result<bool, WorkspaceError> {
        let staged = self
            .git(
                "diff-index",
                &["--cached", "-z", "--no-renames", "--name-only", tree],
            )
            .await?;
        let on_disk = self
            .git(
                "diff-files",
                &["-z", "--name-only", "--ignore-submodules=all"],
            )
            .await?;
        Ok(!staged.paths().chain(on_disk.paths()).any(closed))
    }

    async fn dirty(&self) -> Result<bool, WorkspaceError> {
        let said = self
            .git(
                "status",
                &[
                    "--porcelain=v1",
                    "-z",
                    "--untracked-files=all",
                    "--ignore-submodules=all",
                ],
            )
            .await?;
        let mut entries = said.paths();
        Ok(entries.any(|entry| match entry.strip_prefix("?? ") {
            Some(path) => !closed(path) && !is_empty_file(&self.worktree.join(path)),
            None => true,
        }))
    }

    async fn in_the_way(&self, head: &str, plan: &Plan) -> Result<bool, WorkspaceError> {
        let said = self
            .git(
                "diff-tree",
                &[
                    "-r",
                    "-z",
                    "--no-renames",
                    "--name-only",
                    "--diff-filter=A",
                    head,
                    &plan.tree,
                ],
            )
            .await?;
        Ok(said
            .paths()
            .filter(|path| plan.written.contains(*path))
            .any(|path| there(&self.worktree.join(path))))
    }

    async fn undo(&self, plan: &Plan) {
        let _ = std::fs::remove_file(self.scratch.join("index.lock"));
        let undone = async {
            self.git("read-tree", &[&plan.tree]).await?;
            self.git("reset", &["--hard", "--quiet", "HEAD"]).await
        }
        .await;
        if let Err(error) = undone {
            tracing::warn!(
                worktree = %self.worktree.display(),
                error = %crate::secrets::redact(&error.to_string()),
                "a merge of the base branch that failed could not be undone"
            );
        }
    }

    async fn move_branch(&self, to: &str, from: &str) -> Result<(), WorkspaceError> {
        let mut run = crate::git_auth::isolated(&self.inner.git, &self.clone);
        crate::git_auth::in_repo(&mut run, &self.clone);
        run.args(["update-ref", "--no-deref"])
            .arg(format!("refs/heads/{}", self.branch))
            .args([to, from]);
        match self.inner.said("update-ref", run).await?.code {
            0 => Ok(()),
            _ => Err(WorkspaceError::Git {
                command: "update-ref",
                stderr: "the branch moved while the base was merged".to_owned(),
            }),
        }
    }

    async fn git(&self, command: &'static str, args: &[&str]) -> Result<Said, WorkspaceError> {
        let mut run = crate::git_auth::isolated(&self.inner.git, &self.worktree);
        crate::git_auth::in_repo(&mut run, self.scratch);
        crate::git_auth::only_local_remotes(&mut run);
        let (name, email) = &self.identity;
        run.env("GIT_WORK_TREE", &self.worktree)
            .env("GIT_OBJECT_DIRECTORY", self.clone.join("objects"))
            .env("GIT_AUTHOR_NAME", name)
            .env("GIT_AUTHOR_EMAIL", email)
            .env("GIT_COMMITTER_NAME", name)
            .env("GIT_COMMITTER_EMAIL", email)
            .arg(command)
            .args(args);
        self.inner.said(command, run).await
    }
}

struct HeldIndex {
    gitdir: PathBuf,
    file: std::fs::File,
    installed: bool,
}

impl HeldIndex {
    fn take(gitdir: &Path) -> io::Result<Option<Self>> {
        match std::fs::File::create_new(gitdir.join("index.lock")) {
            Ok(file) => Ok(Some(Self {
                gitdir: gitdir.to_owned(),
                file,
                installed: false,
            })),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn install(mut self, from: &Path) -> io::Result<()> {
        self.file.write_all(&std::fs::read(from)?)?;
        self.file
            .set_modified(std::fs::metadata(from)?.modified()?)?;
        std::fs::rename(self.gitdir.join("index.lock"), self.gitdir.join("index"))?;
        self.installed = true;
        Ok(())
    }
}

impl Drop for HeldIndex {
    fn drop(&mut self) {
        if !self.installed {
            let _ = std::fs::remove_file(self.gitdir.join("index.lock"));
        }
    }
}

fn unlike_the_plan() -> Halt {
    Halt::Failed(WorkspaceError::Git {
        command: "merge",
        stderr: "the merge did not come out as planned".to_owned(),
    })
}

fn there(path: &Path) -> bool {
    !matches!(path.symlink_metadata(), Err(error) if error.kind() == io::ErrorKind::NotFound)
}

fn is_empty_file(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|meta| !meta.is_dir() && !meta.is_symlink() && meta.len() == 0)
}

fn plain(path: &Path) -> io::Result<()> {
    if path.symlink_metadata()?.is_file() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "{} is not a plain file",
            path.display()
        )))
    }
}

fn read_plain(path: &Path) -> io::Result<String> {
    plain(path)?;
    std::fs::read_to_string(path)
}

fn copy_index(from: &Path, to: &Path) -> io::Result<()> {
    plain(from)?;
    let mut file = std::fs::File::create_new(to)?;
    file.write_all(&std::fs::read(from)?)?;
    file.set_modified(std::fs::metadata(from)?.modified()?)
}

fn place(from: &Path, gitdir: &Path) -> io::Result<()> {
    for name in MERGE_FILES {
        let partial = gitdir.join(format!("{name}.lock"));
        let mut file = std::fs::File::create_new(&partial)?;
        let placed = std::fs::read(from.join(name))
            .and_then(|text| file.write_all(&text))
            .and_then(|()| std::fs::rename(&partial, gitdir.join(name)));
        if let Err(error) = placed {
            let _ = std::fs::remove_file(&partial);
            return Err(error);
        }
    }
    Ok(())
}

fn own_gitdir(worktree: &Path, clone: &Path) -> Option<PathBuf> {
    let dot_git = worktree.join(".git");
    plain(&dot_git).ok()?;
    let gitdir = read_worktree_gitdir(worktree)?.canonicalize().ok()?;
    let registered = clone.join("worktrees").canonicalize().ok()?;
    let back = read_plain(&gitdir.join("gitdir")).ok()?;
    let back = gitdir.join(back.trim()).canonicalize().ok()?;
    (gitdir.parent()? == registered && back == dot_git.canonicalize().ok()?).then_some(gitdir)
}

fn on_branch(gitdir: &Path, branch: &str) -> bool {
    read_plain(&gitdir.join("HEAD"))
        .is_ok_and(|head| head.trim() == format!("ref: refs/heads/{branch}"))
}
