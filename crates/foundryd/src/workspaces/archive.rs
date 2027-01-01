use std::path::{Path, PathBuf};

use foundry_proto::ids::{SessionId, WorkspaceId};
use foundry_proto::record::Workspace;

use super::cleanups::Cause;
use super::settle::Settled;
use super::sweep::{Went, not_moved};
use super::tidy::QuietArchive;
use super::{Dirty, Inner, Removing, WorkspaceError, legacy_able, remove_any};
use crate::terminals::TerminalError;
use crate::usage::unix_now;

impl Inner {
    pub(super) async fn archive(
        &self,
        id: WorkspaceId,
        force: bool,
        running: impl FnOnce() -> Vec<SessionId>,
        quiet: Option<QuietArchive>,
    ) -> Result<(), WorkspaceError> {
        let cause = self.archive_cause(id, quiet.as_ref());
        let project = self.live(id).await?.project;
        let lock = self.lock(project);
        let _held = lock.lock().await;
        let body = self.live(id).await?;
        let clone = self.clone_path(project);
        let settled = self.settle(id, Cause::Left).await;
        let worktree = self.folder(&body).await;
        if let Settled::Left(why) = settled
            && !force
            && !tokio::fs::try_exists(&worktree).await?
        {
            return Err(WorkspaceError::Stranded { workspace: id, why });
        }
        let detached = self.detached(&clone, &body, &worktree).await?;
        let reviewed = self.reviewed_head(&body).await?;
        let reviewed = reviewed.as_deref();
        if !force {
            let factory_sessions = self.factory_sessions_in(id, running()).await?;
            match self
                .refuse_dirty(&clone, &worktree, &body.branch, detached, reviewed)
                .await
            {
                Err(WorkspaceError::Dirty(dirty)) => {
                    return Err(WorkspaceError::Dirty(Dirty {
                        factory_sessions,
                        ..dirty
                    }));
                }
                Ok(()) if !factory_sessions.is_empty() => {
                    return Err(WorkspaceError::Dirty(Dirty {
                        factory_sessions,
                        ..Dirty::default()
                    }));
                }
                other => other?,
            }
        }
        if let Some(quiet) = quiet {
            let last_change = match quiet {
                QuietArchive::Merged { last_change, head } => {
                    self.refuse_moved_on(&worktree, &body.branch, &head).await?;
                    last_change
                }
                QuietArchive::Unshipped { last_change } => {
                    match reviewed {
                        Some(head) => self.refuse_off_review(&worktree, head).await?,
                        None => self.refuse_off_upstream(&worktree, &body.branch).await?,
                    }
                    last_change
                }
            };
            self.refuse_ignored(&worktree).await?;
            self.refuse_used(id, last_change).await?;
        }
        for terminal in self.terminals_of(id).await? {
            let closed = match self.terminal_closer.get() {
                Some(close) => close(terminal).await,
                None => self.terminals.close(terminal).await,
            };
            match closed {
                Ok(()) | Err(TerminalError::Unknown(_)) => {}
                Err(e) => return Err(e.into()),
            }
        }
        let there = tokio::fs::try_exists(&worktree).await?;
        if there && !force {
            self.refuse_dirty(&clone, &worktree, &body.branch, detached, reviewed)
                .await?;
        }
        let _removing = Removing::mark(self, id);
        let at = unix_now();
        let went = if there && detached {
            tracing::warn!(
                workspace = %id,
                folder = %worktree.display(),
                "archive anyway deletes a folder git no longer lists as a worktree, unread"
            );
            match self.move_aside(id, &worktree).await {
                Ok(_) => Went::Aside,
                Err(error) => {
                    not_moved(&worktree, &error);
                    remove_any(&worktree).await?;
                    Went::InPlace
                }
            }
        } else if there {
            self.remove_worktree_aside(id, &clone, &worktree, force)
                .await?
        } else {
            if let Some((listed, _)) = self.registered_either(&clone, &body).await? {
                self.remove_worktree(&clone, &listed, force).await?;
            }
            Went::Nowhere
        };
        let (project, id) = (body.project, body.id);
        let cleaned = cause.cleans(&body);
        self.write(body, true).await?;
        if went == Went::InPlace {
            self.cleanup_log().in_place(at, cleaned).await;
        }
        self.settle(id, cause).await;
        self.drop_marker(
            project,
            id,
            "an archived workspace's factory marker could not be removed",
        )
        .await;
        self.drop_base_merge(id).await;
        let files = self.files(id);
        if let Err(e) = crate::removal::gone(tokio::fs::remove_dir_all(&files).await) {
            tracing::warn!(
                workspace = %id,
                folder = %files.display(),
                error = %e,
                "an archived workspace's files folder could not be removed"
            );
        }
        Ok(())
    }

    async fn factory_sessions_in(
        &self,
        id: WorkspaceId,
        running: Vec<SessionId>,
    ) -> Result<Vec<SessionId>, WorkspaceError> {
        if running.is_empty() {
            return Ok(Vec::new());
        }
        let me = self.me;
        let mut here = self
            .with_store(move |store| {
                let mut here = Vec::new();
                for session in running {
                    if let Some(record) = store.session(session)?
                        && record.runs_in(me, id)
                    {
                        here.push(session);
                    }
                }
                Ok(here)
            })
            .await?;
        here.sort();
        Ok(here)
    }

    pub(super) async fn detached(
        &self,
        clone: &Path,
        body: &Workspace,
        worktree: &Path,
    ) -> Result<bool, WorkspaceError> {
        Ok(tokio::fs::try_exists(worktree).await?
            && self.registered_either(clone, body).await?.is_none())
    }

    pub(super) async fn registered_either(
        &self,
        clone: &Path,
        body: &Workspace,
    ) -> Result<Option<(PathBuf, String)>, WorkspaceError> {
        if let Some(found) = self
            .registered(clone, &self.id_folder(body.project, body.id))
            .await?
        {
            return Ok(Some(found));
        }
        if legacy_able(&body.branch) {
            return self
                .registered(clone, &self.legacy_folder(body.project, &body.branch))
                .await;
        }
        Ok(None)
    }

    async fn reviewed_head(&self, body: &Workspace) -> Result<Option<String>, WorkspaceError> {
        if !body.branch.is_empty() {
            return Ok(None);
        }
        let id = body.id;
        self.with_store(move |store| store.reviewed_head_in(id))
            .await
    }

    pub(super) async fn refuse_dirty(
        &self,
        clone: &Path,
        worktree: &Path,
        branch: &str,
        detached: bool,
        reviewed: Option<&str>,
    ) -> Result<(), WorkspaceError> {
        let reference = format!("refs/heads/{branch}");
        let mut heads = Vec::new();
        if !branch.is_empty() && self.has_ref(clone, &reference).await? {
            heads.push(reference);
        }
        let present = !detached && tokio::fs::try_exists(worktree).await?;
        if present {
            let head = self
                .git(worktree, "rev-parse", ["--verify", "HEAD"])
                .await?;
            heads.push(head.trim().to_owned());
        } else if !detached && let Some((_, head)) = self.registered(clone, worktree).await? {
            heads.push(head);
        }
        let (uncommitted, submodules) = if present {
            let submodules = self
                .git(
                    worktree,
                    "submodule",
                    [
                        "foreach",
                        "--quiet",
                        "--recursive",
                        r#"printf '%s\n' "$displaypath""#,
                    ],
                )
                .await?
                .lines()
                .map(str::to_owned)
                .collect();
            (self.uncommitted(worktree, None).await?, submodules)
        } else {
            (Vec::new(), Vec::new())
        };
        let unpushed = self
            .git(
                clone,
                "log",
                ["--format=%h %s".to_owned()]
                    .into_iter()
                    .chain(heads)
                    .chain(["--not", "--remotes"].map(String::from))
                    .chain(reviewed.filter(|_| present).map(str::to_owned))
                    .chain(["--".to_owned()]),
            )
            .await?
            .lines()
            .map(str::to_owned)
            .collect();
        let dirty = Dirty {
            uncommitted,
            unpushed,
            submodules,
            detached,
            factory_sessions: Vec::new(),
        };
        if dirty.is_empty() {
            Ok(())
        } else {
            Err(WorkspaceError::Dirty(dirty))
        }
    }

    pub(super) async fn uncommitted(
        &self,
        worktree: &Path,
        index: Option<&Path>,
    ) -> Result<Vec<String>, WorkspaceError> {
        let out = self
            .git_on(
                worktree,
                index,
                "status",
                ["--porcelain=v1", "-z", "--untracked-files=all"],
            )
            .await?;
        let mut paths = Vec::new();
        let mut entries = out.split('\0');
        while let Some(entry) = entries.next() {
            let Some(path) = entry.get(3..) else {
                continue;
            };
            if entry.starts_with(['R', 'C']) {
                entries.next();
            }
            paths.push(path.to_owned());
        }
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}
