use std::ffi::OsStr;
use std::fmt;
use std::path::PathBuf;

use foundry_proto::ids::WorkspaceId;
use foundry_proto::record::Workspace;

use super::cleanups::Cause;
use super::{
    Inner, ONE_WORKER_PER_CORE, WorkspaceError, as_worktree, fold, holds_project, legacy_able,
    same_folder, settle::Settled,
};

#[derive(Debug, PartialEq, Eq)]
pub enum Restored {
    Ready,
    Refused(Refusal),
}

impl Restored {
    pub fn ready(self) -> Result<(), String> {
        match self {
            Self::Ready => Ok(()),
            Self::Refused(refusal) => Err(refusal.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    NoBranch,
    BranchGone(String),
    BranchCheckedOut(String),
    FolderTaken,
    ProjectRemoved,
    FolderElsewhere,
    HeadGone(String),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::NoBranch => f.write_str("The workspace was detached and has no branch"),
            Refusal::BranchGone(branch) => {
                write!(f, "The workspace's branch {branch} is gone")
            }
            Refusal::BranchCheckedOut(branch) => write!(
                f,
                "The workspace's branch {branch} is checked out in another worktree"
            ),
            Refusal::FolderTaken => f.write_str("The workspace's folder is taken"),
            Refusal::ProjectRemoved => {
                f.write_str("The workspace's project was removed from settings")
            }
            Refusal::FolderElsewhere => f.write_str(
                "The session's folder is neither the workspace's folder nor its old \
                 branch-named folder",
            ),
            Refusal::HeadGone(head) => {
                write!(f, "The commit its sessions read, {head}, is gone")
            }
        }
    }
}

impl Inner {
    pub(super) async fn restore(
        &self,
        id: WorkspaceId,
        folder: Option<String>,
        at: Option<&str>,
        name: Option<String>,
    ) -> Result<Restored, WorkspaceError> {
        let me = self.me;
        let record = self.with_store(move |store| store.workspace(id)).await?;
        let Some(record) = record.filter(|r| r.owner == me) else {
            return Err(WorkspaceError::Unknown(id));
        };
        if !record.deleted {
            return Ok(Restored::Ready);
        }
        let body = record.body;
        let project = body.project;
        let branch = body.branch.clone();
        if branch.is_empty() && at.is_none() {
            return Ok(Restored::Refused(Refusal::NoBranch));
        }
        let Some(folder) = folder.map(PathBuf::from) else {
            return Ok(Restored::Refused(Refusal::FolderElsewhere));
        };
        let by_id = self.id_folder(project, id);
        let by_branch = legacy_able(&branch).then(|| self.legacy_folder(project, &branch));
        if folder != by_id && by_branch.as_ref() != Some(&folder) {
            return Ok(Restored::Refused(Refusal::FolderElsewhere));
        }
        if let Some(head) = at {
            match self.fetch_unless_held(project, head).await {
                Ok(()) => {}
                Err(WorkspaceError::UnknownProject(_)) => {
                    return Ok(Restored::Refused(Refusal::ProjectRemoved));
                }
                Err(WorkspaceError::UnknownCommitId(head)) => {
                    return Ok(Restored::Refused(Refusal::HeadGone(head)));
                }
                Err(error) => return Err(error),
            }
        }
        let project_lock = self.lock(project);
        let _held = project_lock.lock().await;
        let listed = self
            .with_store(move |store| holds_project(store, project))
            .await?;
        if !listed {
            return Ok(Restored::Refused(Refusal::ProjectRemoved));
        }
        let clone = self.clone_path(project);
        let reference = format!("refs/heads/{branch}");
        let tip = if !branch.is_empty() && tokio::fs::try_exists(&clone).await? {
            self.rev(&clone, &reference).await?
        } else {
            None
        };
        let detached = at.filter(|head| tip.as_deref() != Some(*head));
        if tip.is_none() && detached.is_none() {
            return Ok(Restored::Refused(Refusal::BranchGone(branch)));
        }
        let listed = self.worktrees(&clone).await?;
        let wanted = fold(&branch);
        if self
            .live_branches(project)
            .await?
            .iter()
            .any(|live| fold(live) == wanted)
        {
            return Ok(Restored::Refused(Refusal::BranchCheckedOut(branch)));
        }
        let mut added = false;
        let mut half_done = false;
        for entry in &listed {
            let as_wanted = match detached {
                Some(_) => entry.branch.is_none(),
                None => entry.branch.as_deref() == Some(branch.as_str()),
            };
            if as_wanted && same_folder(&entry.path, &folder).await {
                half_done = true;
            }
        }
        if !half_done {
            let checked_out = listed
                .iter()
                .filter_map(|entry| entry.branch.as_deref())
                .any(|b| fold(b) == fold(&branch));
            if checked_out && detached.is_none() {
                return Ok(Restored::Refused(Refusal::BranchCheckedOut(branch)));
            }
            if tokio::fs::symlink_metadata(&folder).await.is_ok()
                || self.registered(&clone, &folder).await?.is_some()
            {
                return Ok(Restored::Refused(Refusal::FolderTaken));
            }
        }
        if let Settled::Left(why) = self.settle(id, Cause::Left).await {
            return Err(WorkspaceError::Unsettled { workspace: id, why });
        }
        if !half_done {
            self.git(
                &clone,
                "-c",
                [ONE_WORKER_PER_CORE, "worktree", "add", "--quiet"]
                    .into_iter()
                    .chain(detached.map(|_| "--detach"))
                    .chain(["--"])
                    .map(OsStr::new)
                    .chain([
                        folder.as_os_str(),
                        OsStr::new(detached.unwrap_or(branch.as_str())),
                    ]),
            )
            .await
            .map_err(as_worktree)?;
            added = true;
        }
        let written = self
            .write_new(Workspace {
                setup: None,
                name: name.unwrap_or(body.name),
                ..body
            })
            .await;
        match written {
            Ok(()) => Ok(Restored::Ready),
            Err(error) => {
                if added && let Err(undo) = self.remove_worktree(&clone, &folder, true).await {
                    tracing::warn!(
                        workspace = %id,
                        error = %undo,
                        "a restore that could not write its record left its worktree in place"
                    );
                }
                match error {
                    WorkspaceError::UnknownProject(_) => {
                        Ok(Restored::Refused(Refusal::ProjectRemoved))
                    }
                    error => Err(error),
                }
            }
        }
    }
}
