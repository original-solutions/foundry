use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use foundry_proto::ids::{ProjectId, WorkspaceId};

use super::{
    FILES, Inner, Listed, READS, REMOVING, WorkspaceError, delete_in_background, fold, same_folder,
    worktrees_in,
};

impl Inner {
    pub(super) async fn sweep(&self, within: Duration) -> Result<(), WorkspaceError> {
        let deadline = tokio::time::Instant::now() + within;
        self.delete_left_reads().await;
        if tokio::time::timeout_at(deadline, self.delete_moved_aside())
            .await
            .is_err()
        {
            tracing::warn!(
                folder = %self.data.join(REMOVING).display(),
                "the sweep ran out of time settling removing/; what is left there waits for the \
                 next start"
            );
        }
        if tokio::time::timeout_at(deadline, self.sweep_files())
            .await
            .is_err()
        {
            tracing::warn!(
                folder = %self.data.join(FILES).display(),
                "the sweep ran out of time settling files/; what is left there waits for the next \
                 start"
            );
        }
        let read = self
            .with_store(|store| {
                let projects: Vec<ProjectId> = store
                    .settings()?
                    .projects
                    .into_iter()
                    .map(|p| p.id)
                    .collect();
                let live: Vec<_> = store
                    .live_workspaces()?
                    .into_iter()
                    .map(|r| (r.owner, r.body))
                    .collect();
                Ok((projects, live))
            })
            .await;
        let (projects, live) = match read {
            Ok(read) => read,
            Err(error) => {
                tracing::warn!(
                    %error,
                    "the store could not be read, so the sweep for worktrees no live workspace \
                     record names is skipped this start"
                );
                return Ok(());
            }
        };
        for (at, &project) in projects.iter().enumerate() {
            let clone = self.clone_path(project);
            match tokio::fs::try_exists(&clone).await {
                Ok(true) => {}
                Ok(false) => continue,
                Err(error) => {
                    tracing::warn!(
                        clone = %clone.display(),
                        %error,
                        "the clone could not be read to sweep its worktrees"
                    );
                    continue;
                }
            }
            let named = |mine: bool| -> Vec<(WorkspaceId, &str)> {
                live.iter()
                    .filter(|(owner, w)| w.project == project && (*owner == self.me) == mine)
                    .map(|(_, w)| (w.id, w.branch.as_str()))
                    .collect()
            };
            let swept = tokio::time::timeout_at(
                deadline,
                self.sweep_project(project, &named(true), &named(false)),
            )
            .await;
            match swept {
                Ok(Ok(())) => {}
                Ok(Err(error)) => tracing::warn!(
                    clone = %clone.display(),
                    %error,
                    "the clone's worktrees could not be listed to sweep them"
                ),
                Err(_) => {
                    tracing::warn!(
                        clone = %clone.display(),
                        projects_after = projects.len() - at - 1,
                        "the sweep ran out of time in this clone; it and the projects after it \
                         are swept at the next start"
                    );
                    break;
                }
            }
        }
        Ok(())
    }

    async fn sweep_files(&self) {
        let folder = self.data.join(FILES);
        let mut entries = match tokio::fs::read_dir(&folder).await {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return,
            Err(error) => {
                tracing::warn!(folder = %folder.display(), %error, "the files folder could not be read");
                return;
            }
        };
        loop {
            let entry = match entries.next_entry().await {
                Ok(Some(entry)) => entry,
                Ok(None) => return,
                Err(error) => {
                    tracing::warn!(folder = %folder.display(), %error, "the files folder could not be read");
                    return;
                }
            };
            let path = entry.path();
            let Some(id) = entry
                .file_name()
                .to_str()
                .and_then(|name| uuid::Uuid::parse_str(name).ok())
                .map(WorkspaceId)
            else {
                tracing::warn!(folder = %path.display(), "a folder in files/ names no workspace, so it is left");
                continue;
            };
            match self.with_store(move |store| store.workspace(id)).await {
                Ok(Some(record)) if !record.deleted => {}
                Ok(None) => tracing::warn!(
                    folder = %path.display(),
                    "a folder in files/ has no workspace record, so it is left"
                ),
                Ok(Some(_)) => delete_in_background(path),
                Err(error) => tracing::warn!(
                    folder = %path.display(), %error,
                    "its workspace could not be read, so a files folder is left"
                ),
            }
        }
    }

    async fn sweep_project(
        &self,
        project: ProjectId,
        mine: &[(WorkspaceId, &str)],
        others: &[(WorkspaceId, &str)],
    ) -> Result<(), WorkspaceError> {
        let lock = self.lock(project);
        let _held = lock.lock().await;
        let clone = self.clone_path(project);
        let list = self
            .git(&clone, "worktree", ["list", "--porcelain"])
            .await?;
        let project_folder = project.to_string();
        for Listed {
            path: listed,
            branch,
            ..
        } in worktrees_in(&list)
        {
            let parent = listed.parent();
            if parent.and_then(Path::file_name) != Some(OsStr::new(&project_folder))
                || parent.and_then(Path::parent).and_then(Path::file_name)
                    != Some(OsStr::new("worktrees"))
            {
                continue;
            }
            let Some(folder) = listed.file_name().and_then(OsStr::to_str) else {
                continue;
            };
            let worktree = listed.display();
            let branch = branch.as_deref();
            if self.named(project, &listed, folder, branch, mine).await {
                continue;
            }
            if self.named(project, &listed, folder, branch, others).await {
                tracing::warn!(
                    %worktree,
                    "a worktree only another owner's workspace record names, another machine's or \
                     this one's under an identity since made again, is left as it is"
                );
                continue;
            }
            let detached = false;
            let checked = match self
                .refuse_dirty(&clone, &listed, branch.unwrap_or(folder), detached)
                .await
            {
                Ok(()) => self.ignored(&listed).await,
                Err(error) => Err(error),
            };
            match checked {
                Ok(ignored) if ignored.is_empty() => {
                    match self.remove_worktree(&clone, &listed, false).await {
                        Ok(_) => tracing::info!(
                            %worktree,
                            "removed a worktree no live workspace record names; its branch is \
                             kept"
                        ),
                        Err(error) => tracing::warn!(
                            %worktree,
                            %error,
                            "a worktree no workspace names could not be removed and is left as it is"
                        ),
                    }
                }
                Ok(ignored) => tracing::warn!(
                    %worktree,
                    ?ignored,
                    "a worktree no workspace names holds files git ignores, which a failed \
                     create never leaves, and is left as it is"
                ),
                Err(WorkspaceError::Dirty(dirty)) => tracing::warn!(
                    %worktree,
                    uncommitted = ?dirty.uncommitted,
                    unpushed = ?dirty.unpushed,
                    submodules = ?dirty.submodules,
                    "a worktree no workspace names holds work and is left as it is"
                ),
                Err(error) => tracing::warn!(
                    %worktree,
                    %error,
                    "a worktree no workspace names could not be checked and is left as it is"
                ),
            }
        }
        Ok(())
    }

    pub(super) async fn ignored(&self, worktree: &Path) -> Result<Vec<String>, WorkspaceError> {
        if !tokio::fs::try_exists(worktree).await? {
            return Ok(Vec::new());
        }
        let out = self
            .git(
                worktree,
                "ls-files",
                [
                    "-z",
                    "--others",
                    "--ignored",
                    "--exclude-standard",
                    "--directory",
                ],
            )
            .await?;
        let mut paths: Vec<String> = out
            .split('\0')
            .filter(|path| !path.is_empty())
            .map(str::to_owned)
            .collect();
        paths.sort();
        Ok(paths)
    }

    async fn named(
        &self,
        project: ProjectId,
        listed: &Path,
        folder: &str,
        branch: Option<&str>,
        live: &[(WorkspaceId, &str)],
    ) -> bool {
        for (id, name) in live {
            if folder == id.to_string()
                || (!name.is_empty()
                    && (branch == Some(*name)
                        || fold(name) == fold(folder)
                        || same_folder(listed, &self.legacy_folder(project, name)).await))
            {
                return true;
            }
        }
        false
    }

    pub(super) async fn remove_worktree(
        &self,
        clone: &Path,
        worktree: &Path,
        force: bool,
    ) -> Result<String, WorkspaceError> {
        let mut args = vec![OsStr::new("remove")];
        if force {
            args.push(OsStr::new("--force"));
        }
        args.extend([OsStr::new("--"), worktree.as_os_str()]);
        self.git(clone, "worktree", args).await
    }

    pub(super) async fn remove_worktree_aside(
        &self,
        id: WorkspaceId,
        clone: &Path,
        worktree: &Path,
        force: bool,
    ) -> Result<(), WorkspaceError> {
        let Some((listed, _)) = self.registered(clone, worktree).await? else {
            return self.remove_worktree(clone, worktree, force).await.map(drop);
        };
        let Some(aside) = self.move_aside(id, worktree).await else {
            return self.remove_worktree(clone, worktree, force).await.map(drop);
        };
        if let Err(refused) = self.remove_worktree(clone, &listed, force).await {
            if let Err(error) = tokio::fs::rename(&aside, worktree).await {
                return Err(io::Error::other(format!(
                    "{refused}; and the worktree's folder could not be put back from {}: {error}",
                    aside.display()
                ))
                .into());
            }
            return Err(refused);
        }
        delete_in_background(aside);
        Ok(())
    }

    pub(super) async fn move_aside(&self, id: WorkspaceId, folder: &Path) -> Option<PathBuf> {
        let removing = self.data.join(REMOVING);
        let aside = removing.join(id.to_string());
        let moved = async {
            tokio::fs::create_dir_all(&removing).await?;
            tokio::fs::rename(folder, &aside).await
        }
        .await;
        match moved {
            Ok(()) => Some(aside),
            Err(error) => {
                tracing::debug!(
                    folder = %folder.display(),
                    %error,
                    "a worktree could not be moved aside, so it is removed where it is"
                );
                None
            }
        }
    }

    async fn delete_left_reads(&self) {
        let reads = self.data.join(READS);
        match tokio::fs::remove_dir_all(&reads).await {
            Err(error) if error.kind() != io::ErrorKind::NotFound => tracing::warn!(
                folder = %reads.display(),
                %error,
                "the index copies of reads a stopped daemon left could not be deleted"
            ),
            _ => {}
        }
    }

    async fn delete_moved_aside(&self) {
        let mut entries = match tokio::fs::read_dir(self.data.join(REMOVING)).await {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return,
            Err(error) => {
                tracing::warn!(%error, "the folder of archived worktrees could not be read");
                return;
            }
        };
        loop {
            match entries.next_entry().await {
                Ok(Some(entry)) => self.settle_moved_aside(entry.path()).await,
                Ok(None) => return,
                Err(error) => {
                    tracing::warn!(%error, "the folder of archived worktrees could not be read");
                    return;
                }
            }
        }
    }

    async fn settle_moved_aside(&self, aside: PathBuf) {
        let left = |why: &str| {
            tracing::warn!(folder = %aside.display(), "{why}, so it is left in removing/");
        };
        let Some(id) = aside
            .file_name()
            .and_then(OsStr::to_str)
            .and_then(|name| uuid::Uuid::parse_str(name).ok())
            .map(WorkspaceId)
        else {
            return left("a folder names no workspace");
        };
        let record = match self.with_store(move |store| store.workspace(id)).await {
            Ok(record) => record,
            Err(error) => return left(&format!("its workspace could not be read: {error}")),
        };
        let body = match record {
            Some(record) if !record.deleted => record.body,
            _ => return delete_in_background(aside),
        };
        let back = match self
            .registered_either(&self.clone_path(body.project), &body)
            .await
        {
            Ok(Some((listed, _))) => listed,
            Ok(None) => self.id_folder(body.project, body.id),
            Err(error) => {
                return left(&format!(
                    "the worktrees of a live workspace's project could not be read: {error}"
                ));
            }
        };
        if !matches!(tokio::fs::try_exists(&back).await, Ok(false)) {
            return left("a live workspace's folder is already where it belongs");
        }
        if let Err(error) = tokio::fs::rename(&aside, &back).await {
            return left(&format!(
                "a live workspace's folder could not be put back: {error}"
            ));
        }
        tracing::info!(workspace = %id, folder = %back.display(), "a live workspace's folder was put back");
    }
}
