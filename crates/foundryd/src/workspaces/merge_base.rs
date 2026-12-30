mod held;

use std::collections::BTreeSet;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use foundry_proto::ids::{ProjectId, WorkspaceId};
use serde::{Deserialize, Serialize};

use self::held::{Held, Left, Started, copy_index, on_disk, plain};
use super::git::read_worktree_gitdir;
use super::{Inner, WorkspaceError, Workspaces, branch_refused, carried_logins, is_commit_id};
use crate::git_auth::GitAuth;
use crate::lock::lock;

pub(crate) const CLOSED_FOLDERS: [&str; 3] = [".claude", ".codex", ".agents"];
const UNDERWAY: [&str; 4] = [
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "rebase-merge",
    "rebase-apply",
];
const HELD: &str = "refs/heads/held";
const STRAYS_AT_ONCE: usize = 100;
const FETCHED: &str = "refs/heads/fetched";
const HALF_MERGED_FOR: Duration = Duration::from_secs(10 * 60);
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
    HalfMerged {
        #[serde(default)]
        worktree: String,
        #[serde(default)]
        reason: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BaseMergeRefused {
    Again(String),
    Failed(String),
}

impl From<WorkspaceError> for BaseMergeRefused {
    fn from(error: WorkspaceError) -> Self {
        let said = crate::secrets::redact(&error.to_string());
        match error {
            WorkspaceError::HalfMerged(_) => Self::Again(said),
            _ => Self::Failed(said),
        }
    }
}

fn half_merged(error: impl Into<WorkspaceError>) -> WorkspaceError {
    WorkspaceError::HalfMerged(Box::new(error.into()))
}

fn merge_stem(workspace: WorkspaceId) -> String {
    format!("merge-{workspace}")
}

pub(super) fn closed(path: &str) -> bool {
    let first = path.split('/').next().unwrap_or_default();
    CLOSED_FOLDERS.contains(&first.to_ascii_lowercase().as_str())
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
    scratch: PathBuf,
    clone: PathBuf,
    worktree: PathBuf,
    branch: String,
    identity: (String, String),
}

struct Plan {
    tree: String,
    conflicts: BTreeSet<String>,
}

enum Planned {
    Nothing(Plan),
    Refused(Vec<String>),
    Merge(Plan),
}

struct Said {
    yes: bool,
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
    ) -> Result<BaseMerge, BaseMergeRefused> {
        let Some(project) = self.factory_project(workspace) else {
            return Err(BaseMergeRefused::Failed(
                "the workspace is not the factory's".to_owned(),
            ));
        };
        let inner = self.inner.clone();
        let base = base.to_owned();
        self.locked(workspace, async move {
            Ok(inner.merge_base(project, workspace, &base).await?)
        })
        .await
    }
}

impl Inner {
    pub(super) async fn merge_base(
        &self,
        project: ProjectId,
        workspace: WorkspaceId,
        base: &str,
    ) -> Result<BaseMerge, WorkspaceError> {
        let done = self.try_merge_base(project, workspace, base).await;
        let Err(WorkspaceError::HalfMerged(error)) = &done else {
            lock(&self.half_merged).remove(&workspace);
            return done;
        };
        let now = self.clock.now();
        let since = *lock(&self.half_merged).entry(workspace).or_insert(now);
        if now.saturating_sub(since) < HALF_MERGED_FOR {
            return done;
        }
        let body = self.live(workspace).await?;
        Ok(BaseMerge::HalfMerged {
            worktree: self.folder(&body).await.display().to_string(),
            reason: crate::secrets::redact(&error.to_string()),
        })
    }

    pub(super) async fn drop_base_merge(&self, workspace: WorkspaceId) {
        lock(&self.half_merged).remove(&workspace);
        self.drop_fetch_repo(&self.fetch_path(&merge_stem(workspace)))
            .await;
    }

    async fn try_merge_base(
        &self,
        project: ProjectId,
        workspace: WorkspaceId,
        base: &str,
    ) -> Result<BaseMerge, WorkspaceError> {
        if branch_refused(base) {
            return Err(WorkspaceError::BranchRefused(base.to_owned()));
        }
        let body = self.live(workspace).await?;
        let stem = merge_stem(workspace);
        let mut merge = Merge {
            inner: self,
            scratch: self.fetch_path(&stem),
            clone: self.clone_path(project),
            worktree: self.folder(&body).await,
            branch: body.branch,
            identity: (NO_LOGIN.0.to_owned(), NO_LOGIN.1.to_owned()),
        };
        merge.recover().await.map_err(half_merged)?;
        let scratch = self.fetch_repo(&stem).await?;
        let done = async {
            let (tip, login) = self
                .base_tip(project, base, &merge.branch, &scratch)
                .await?;
            if let Some(login) = login {
                let email = format!("{login}@users.noreply.github.com");
                merge.identity = (login, email);
            }
            merge.run(base, &tip).await
        }
        .await;
        if !matches!(done, Err(Halt::Failed(WorkspaceError::HalfMerged(_)))) {
            self.drop_fetch_repo(&scratch).await;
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

    async fn base_tip(
        &self,
        project: ProjectId,
        base: &str,
        branch: &str,
        scratch: &Path,
    ) -> Result<(String, Option<String>), WorkspaceError> {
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
        self.git_output("fetch", fetch, &[0]).await?;
        let mut read = self.beside(scratch, clone, None);
        read.args(["rev-parse", "--verify", "--quiet", FETCHED]);
        let (_, tip) = self.git_output("rev-parse", read, &[0, 1]).await?;
        let tip = tip.trim().to_owned();
        if !is_commit_id(&tip) {
            return Err(WorkspaceError::Git {
                command: "fetch",
                stderr: format!("the project's remote gave no commit for the branch {base}"),
            });
        }
        Ok((tip, auth.map(|auth| auth.login().to_owned())))
    }

    async fn hold(&self, scratch: &Path, clone: &Path, branch: &str) -> Result<(), WorkspaceError> {
        let head = self
            .rev(clone, &format!("refs/heads/{branch}^{{commit}}"))
            .await?;
        if let Some(head) = head {
            let mut held = self.beside(scratch, clone, None);
            held.args(["update-ref", HELD, &head]);
            self.git_output("update-ref", held, &[0]).await?;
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
}

impl Merge<'_> {
    async fn recover(&self) -> Result<(), WorkspaceError> {
        let Some(left) = Left::find(self.gitdir().await?, &self.scratch).await? else {
            return Ok(());
        };
        if let Some(started) = &left.merge {
            self.take_back(&left, started).await?;
        }
        left.release().await?;
        tracing::info!(
            worktree = %self.worktree.display(),
            "a merge of the base branch that was cut short was taken back"
        );
        Ok(())
    }

    async fn take_back(&self, left: &Left, started: &Started) -> Result<(), WorkspaceError> {
        let Started { head, tip, tree } = started;
        if !self.on_branch(&left.gitdir).await? {
            return Ok(());
        }
        let Some(at) = self.at().await? else {
            return Ok(());
        };
        if at != *head {
            let made = self.git("log", &["-1", "--format=%T %P", &at]).await?;
            if made.out.trim() != format!("{tree} {head} {tip}") {
                return Ok(());
            }
            self.move_branch(head, &at).await?;
        }
        left.take_merge_files_back().await?;
        self.stand_on(head).await?;
        self.undo(tree).await?;
        self.keep_closed_folders().await;
        Ok(())
    }

    async fn run(&self, base: &str, tip: &str) -> Result<BaseMerge, Halt> {
        let gitdir = self
            .gitdir()
            .await?
            .ok_or(Halt::Left("the worktree's git folder is not its own"))?;
        if !self.on_branch(&gitdir).await? {
            return Err(Halt::Left("the worktree is not on its branch"));
        }
        if any_there(UNDERWAY.map(|name| gitdir.join(name)).into()).await? {
            return Err(Halt::Left("another git command is under way"));
        }
        let held = Held::take(&gitdir, &self.scratch)
            .await?
            .ok_or(Halt::Left("the index is locked"))?;
        let done = self.run_locked(base, tip, &gitdir, &held).await;
        if !matches!(done, Err(Halt::Failed(WorkspaceError::HalfMerged(_)))) {
            held.release().await.map_err(half_merged)?;
        }
        done
    }

    async fn run_locked(
        &self,
        base: &str,
        tip: &str,
        gitdir: &Path,
        held: &Held,
    ) -> Result<BaseMerge, Halt> {
        let head = self
            .at()
            .await?
            .ok_or(Halt::Left("the branch has no commit"))?;
        self.stand_on(&head).await?;
        copy_index(gitdir, &self.scratch).await?;
        if self.hides_files().await? {
            return Err(Halt::Left("the index hides files from git"));
        }
        if any_there(vec![gitdir.join("MERGE_HEAD")]).await? {
            return self.under_way(gitdir, tip).await;
        }
        let subject = format!(
            "Merge remote-tracking branch 'origin/{base}' into {}",
            self.branch
        );
        if self.is_ancestor(tip, &head).await? {
            return Ok(self.earlier(&subject, tip).await?);
        }
        let plan = match self.plan(tip).await? {
            Planned::Nothing(plan) => {
                if !plan.conflicts.is_empty()
                    || self.earlier(&subject, tip).await? == BaseMerge::NotNeeded
                {
                    return Ok(BaseMerge::NotNeeded);
                }
                plan
            }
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
        if self.in_the_way(&head, &plan.tree).await? {
            return Err(Halt::Left("an untracked file is in the merge's way"));
        }
        held.starts(Started {
            head: head.clone(),
            tip: tip.to_owned(),
            tree: plan.tree.clone(),
        })
        .await?;
        let mut done = self.merge(&subject, &head, tip, &plan, held).await;
        if done.is_err()
            && let Err(error) = self.undo(&plan.tree).await
        {
            done = Err(half_merged(error).into());
        }
        self.keep_closed_folders().await;
        done
    }

    async fn merge(
        &self,
        subject: &str,
        head: &str,
        tip: &str,
        plan: &Plan,
        held: &Held,
    ) -> Result<BaseMerge, Halt> {
        self.git(
            "merge",
            &["--no-ff", "--no-commit", "--no-stat", "-m", subject, tip],
        )
        .await?;
        if !any_there(vec![self.scratch.join("MERGE_HEAD")]).await?
            || self.unmerged().await? != plan.conflicts
            || !self.closed_files_are_in(&plan.tree).await?
        {
            return Err(unlike_the_plan());
        }
        if !plan.conflicts.is_empty() {
            if let Err(error) = held.install_unfinished().await {
                held.take_merge_files_back().await.map_err(half_merged)?;
                return Err(error.into());
            }
            return Ok(BaseMerge::InProgress {
                paths: plan.conflicts.iter().cloned().collect(),
            });
        }
        let staged = self
            .git("diff-index", &["--cached", "--quiet", &plan.tree, "--"])
            .await?;
        if !staged.yes {
            return Err(unlike_the_plan());
        }
        let commit = self
            .git(
                "commit-tree",
                &[&plan.tree, "-p", head, "-p", tip, "-m", subject],
            )
            .await?
            .out
            .trim()
            .to_owned();
        self.move_branch(&commit, head).await?;
        if let Err(error) = held.install().await {
            self.move_branch(head, &commit).await.map_err(half_merged)?;
            return Err(error.into());
        }
        Ok(BaseMerge::Merged { commit })
    }

    async fn earlier(&self, subject: &str, tip: &str) -> Result<BaseMerge, WorkspaceError> {
        let pushed = self
            .inner
            .rev(
                &self.clone,
                &format!("refs/remotes/origin/{}^{{commit}}", self.branch),
            )
            .await?;
        let reached: Vec<String> = pushed
            .iter()
            .map(String::as_str)
            .chain([tip])
            .map(|commit| format!("^{commit}"))
            .collect();
        let mut args = vec![
            "--first-parent",
            "--merges",
            "--format=%H%x00%P%x00%cn <%ce>%x00%s",
            "HEAD",
        ];
        args.extend(reached.iter().map(String::as_str));
        let made = self.git("log", &args).await?;
        let (name, email) = &self.identity;
        let daemon = format!("{name} <{email}>");
        for line in made.out.lines() {
            let [commit, parents, by, said] = line.split('\0').collect::<Vec<_>>()[..] else {
                continue;
            };
            let merged = parents.split(' ').nth(1).unwrap_or_default();
            if by == daemon && said == subject && self.is_ancestor(merged, tip).await? {
                return Ok(BaseMerge::Merged {
                    commit: commit.to_owned(),
                });
            }
        }
        Ok(BaseMerge::NotNeeded)
    }

    async fn under_way(&self, gitdir: &Path, tip: &str) -> Result<BaseMerge, Halt> {
        const OTHER: Halt = Halt::Left("a merge the daemon did not start is under way");
        let from = gitdir.join("MERGE_HEAD");
        let merging = on_disk(move || read_plain(&from)).await?;
        let merging = merging.trim();
        if !is_commit_id(merging) || !self.is_ancestor(merging, tip).await? {
            return Err(OTHER);
        }
        let Planned::Merge(plan) = self.plan(merging).await? else {
            return Err(OTHER);
        };
        if !self.closed_files_are_in(&plan.tree).await? {
            return Err(OTHER);
        }
        Ok(BaseMerge::InProgress {
            paths: self.unmerged().await?.into_iter().collect(),
        })
    }

    async fn plan(&self, tip: &str) -> Result<Planned, WorkspaceError> {
        let merged = self
            .git(
                "merge-tree",
                &[
                    "--write-tree",
                    "-z",
                    "--name-only",
                    "--no-messages",
                    "HEAD",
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
        let writes: BTreeSet<String> = self.closed_differing("HEAD", &tree).await?;
        let mut refused: BTreeSet<String> = conflicts
            .iter()
            .filter(|path| closed(path))
            .cloned()
            .collect();
        if writes.is_empty() && refused.is_empty() {
            return Ok(Planned::Nothing(Plan { tree, conflicts }));
        }
        let fork = self.git("merge-base", &["HEAD", tip]).await?;
        let ours = self.closed_differing(fork.out.trim(), "HEAD").await?;
        refused.extend(writes.intersection(&ours).cloned());
        refused.extend(self.closed_differing(tip, &tree).await?);
        if !refused.is_empty() {
            return Ok(Planned::Refused(refused.into_iter().collect()));
        }
        Ok(Planned::Merge(Plan { tree, conflicts }))
    }

    async fn closed_differing(
        &self,
        from: &str,
        to: &str,
    ) -> Result<BTreeSet<String>, WorkspaceError> {
        let said = self
            .git(
                "diff-tree",
                &["-r", "-z", "--no-renames", "--name-only", from, to],
            )
            .await?;
        Ok(said
            .paths()
            .filter(|path| closed(path))
            .map(str::to_owned)
            .collect())
    }

    async fn is_ancestor(&self, commit: &str, of: &str) -> Result<bool, WorkspaceError> {
        let said = self
            .git("merge-base", &["--is-ancestor", commit, of])
            .await?;
        Ok(said.yes)
    }

    async fn unmerged(&self) -> Result<BTreeSet<String>, WorkspaceError> {
        let said = self.git("ls-files", &["--unmerged", "-z"]).await?;
        Ok(said
            .paths()
            .filter_map(|entry| entry.split_once('\t'))
            .map(|(_, path)| path.to_owned())
            .collect())
    }

    async fn hides_files(&self) -> Result<bool, WorkspaceError> {
        let said = self.git("ls-files", &["-v", "-z"]).await?;
        Ok(said
            .paths()
            .any(|entry| entry.starts_with(|tag: char| tag == 'S' || tag.is_ascii_lowercase())))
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
        let mut untracked = Vec::new();
        for entry in said.paths() {
            match entry.strip_prefix("?? ") {
                Some(path) if closed(path) => {}
                Some(path) => untracked.push(self.worktree.join(path)),
                None => return Ok(true),
            }
        }
        Ok(on_disk(move || Ok(!untracked.iter().all(|path| is_empty_file(path)))).await?)
    }

    async fn in_the_way(&self, head: &str, tree: &str) -> Result<bool, WorkspaceError> {
        let said = self
            .git(
                "diff-tree",
                &["-r", "-z", "--no-renames", "--name-status", head, tree],
            )
            .await?;
        let (mut added, mut deleted) = (Vec::new(), BTreeSet::new());
        let mut fields = said.paths().map(str::to_owned);
        while let (Some(status), Some(path)) = (fields.next(), fields.next()) {
            match status.as_str() {
                "A" => added.push(path),
                "D" => {
                    deleted.insert(path);
                }
                _ => {}
            }
        }
        let worktree = self.worktree.clone();
        Ok(on_disk(move || {
            Ok(added
                .iter()
                .any(|path| no_room_for(&worktree, path, &deleted)))
        })
        .await?)
    }

    async fn undo(&self, tree: &str) -> Result<(), WorkspaceError> {
        let [lock, added, kept] =
            ["index.lock", "added", "kept"].map(|name| self.scratch.join(name));
        on_disk(move || crate::removal::gone(std::fs::remove_file(lock))).await?;
        for (filter, to) in [("A", &added), ("a", &kept)] {
            let filter = format!("--diff-filter={filter}");
            let output = format!("--output={}", to.display());
            self.git(
                "diff-tree",
                &[
                    "-r",
                    "-z",
                    "--no-renames",
                    "--name-only",
                    &filter,
                    &output,
                    "HEAD",
                    tree,
                ],
            )
            .await?;
        }
        let strays = self.strays(&added, &kept).await?;
        self.git("read-tree", &[tree]).await?;
        for some in strays.chunks(STRAYS_AT_ONCE) {
            let mut args = vec!["--add".to_owned(), "--replace".to_owned()];
            for path in some {
                args.extend(["--cacheinfo".to_owned(), format!("100644,{tree},{path}")]);
            }
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            self.git("update-index", &args).await?;
        }
        for paths in [added, kept] {
            if is_empty_file(&paths) {
                continue;
            }
            self.git(
                "restore",
                &[
                    "--source=HEAD",
                    "--staged",
                    "--worktree",
                    &format!("--pathspec-from-file={}", paths.display()),
                    "--pathspec-file-nul",
                ],
            )
            .await?;
        }
        Ok(())
    }

    async fn strays(&self, added: &Path, kept: &Path) -> Result<Vec<String>, WorkspaceError> {
        if !any_there(vec![self.scratch.join("index")]).await? {
            return Ok(Vec::new());
        }
        let staged = self
            .git(
                "diff-index",
                &["--cached", "-z", "--no-renames", "--name-only", "HEAD"],
            )
            .await?;
        let mut strays: BTreeSet<String> = staged.paths().map(str::to_owned).collect();
        for planned in [added, kept] {
            let planned = tokio::fs::read(planned).await?;
            for path in String::from_utf8_lossy(&planned).split('\0') {
                strays.remove(path);
            }
        }
        let strays: Vec<String> = strays.into_iter().collect();
        let more: String = strays.iter().map(|path| format!("{path}\0")).collect();
        let added = added.to_owned();
        on_disk(move || {
            std::fs::OpenOptions::new()
                .append(true)
                .open(added)?
                .write_all(more.as_bytes())
        })
        .await?;
        Ok(strays)
    }

    async fn keep_closed_folders(&self) {
        let folders = CLOSED_FOLDERS.map(|name| self.worktree.join(name));
        let kept = on_disk(move || {
            for folder in folders.iter().filter(|folder| !there(folder)) {
                crate::private_folder::make(folder)?;
            }
            Ok(())
        })
        .await;
        if let Err(error) = kept {
            tracing::warn!(
                worktree = %self.worktree.display(),
                %error,
                "a folder closed to the session could not be put back after a merge"
            );
        }
    }

    async fn gitdir(&self) -> io::Result<Option<PathBuf>> {
        let (worktree, clone) = (self.worktree.clone(), self.clone.clone());
        on_disk(move || Ok(own_gitdir(&worktree, &clone))).await
    }

    async fn on_branch(&self, gitdir: &Path) -> io::Result<bool> {
        let (head, on) = (
            gitdir.join("HEAD"),
            format!("ref: refs/heads/{}", self.branch),
        );
        on_disk(move || Ok(read_plain(&head).is_ok_and(|head| head.trim() == on))).await
    }

    async fn at(&self) -> Result<Option<String>, WorkspaceError> {
        let branch = format!("refs/heads/{}^{{commit}}", self.branch);
        self.inner.rev(&self.clone, &branch).await
    }

    async fn stand_on(&self, head: &str) -> io::Result<()> {
        tokio::fs::write(self.scratch.join("HEAD"), format!("{head}\n")).await
    }

    async fn move_branch(&self, to: &str, from: &str) -> Result<(), WorkspaceError> {
        let mut run = crate::git_auth::isolated(&self.inner.git, &self.clone);
        crate::git_auth::in_repo(&mut run, &self.clone);
        run.args(["update-ref", "--no-deref"])
            .arg(format!("refs/heads/{}", self.branch))
            .args([to, from]);
        self.inner.git_output("update-ref", run, &[0]).await?;
        Ok(())
    }

    async fn git(&self, command: &'static str, args: &[&str]) -> Result<Said, WorkspaceError> {
        let mut run = crate::git_auth::isolated(&self.inner.git, &self.worktree);
        crate::git_auth::in_repo(&mut run, &self.scratch);
        crate::git_auth::only_local_remotes(&mut run);
        let (name, email) = &self.identity;
        run.env("GIT_WORK_TREE", &self.worktree)
            .env("GIT_OBJECT_DIRECTORY", self.clone.join("objects"))
            .env("GIT_LITERAL_PATHSPECS", "1")
            .env("GIT_AUTHOR_NAME", name)
            .env("GIT_AUTHOR_EMAIL", email)
            .env("GIT_COMMITTER_NAME", name)
            .env("GIT_COMMITTER_EMAIL", email)
            .arg(command)
            .args(args);
        let answers: &[i32] = match command {
            "merge" | "merge-tree" | "merge-base" | "diff-index" => &[0, 1],
            _ => &[0],
        };
        let (code, out) = self.inner.git_output(command, run, answers).await?;
        Ok(Said {
            yes: code == 0,
            out,
        })
    }
}

fn unlike_the_plan() -> Halt {
    Halt::Failed(WorkspaceError::Git {
        command: "merge",
        stderr: "the merge did not come out as planned".to_owned(),
    })
}

fn there(path: &Path) -> bool {
    !matches!(
        path.symlink_metadata(),
        Err(error) if matches!(
            error.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
        )
    )
}

fn no_room_for(worktree: &Path, path: &str, deleted: &BTreeSet<String>) -> bool {
    for (end, _) in path.match_indices('/') {
        let folder = &path[..end];
        match worktree.join(folder).symlink_metadata() {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return !deleted.contains(folder),
            Err(error) => return error.kind() != io::ErrorKind::NotFound,
        }
    }
    there(&worktree.join(path))
}

async fn any_there(paths: Vec<PathBuf>) -> io::Result<bool> {
    on_disk(move || Ok(paths.iter().any(|path| there(path)))).await
}

fn is_empty_file(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|meta| !meta.is_dir() && !meta.is_symlink() && meta.len() == 0)
}

fn read_plain(path: &Path) -> io::Result<String> {
    plain(path)?;
    std::fs::read_to_string(path)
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
