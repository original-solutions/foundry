use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use foundry_proto::ids::{ProjectId, WorkspaceId};

use super::tidy::{is_cache, made_again};
use super::{Inner, WorkspaceError, Workspaces, worktrees_in};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OnDisk {
    pub workspaces: Vec<LiveWorktree>,
    pub unclaimed: Vec<Unclaimed>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveWorktree {
    pub id: WorkspaceId,
    pub folder: PathBuf,
    pub build_files: Vec<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unclaimed {
    pub name: String,
    pub path: PathBuf,
}

impl Workspaces {
    pub async fn on_disk(&self) -> Result<OnDisk, WorkspaceError> {
        self.inner.on_disk().await
    }
}

impl Inner {
    async fn on_disk(&self) -> Result<OnDisk, WorkspaceError> {
        let root = self.data.join("worktrees");
        let mut found = OnDisk::default();
        for name in names_in(&root).await {
            match named_project(&name) {
                Some(project) => self.project_on_disk(project, &mut found).await?,
                None => found.unclaimed.push(Unclaimed {
                    path: root.join(&name),
                    name: name.to_string_lossy().into_owned(),
                }),
            }
        }
        for workspace in &mut found.workspaces {
            workspace.build_files = self.build_folders(&workspace.folder).await;
        }
        Ok(found)
    }

    async fn project_on_disk(
        &self,
        project: ProjectId,
        found: &mut OnDisk,
    ) -> Result<(), WorkspaceError> {
        let lock = self.lock(project);
        let _held = lock.lock().await;
        let mut live = self
            .with_store(|store| store.live_workspaces())
            .await?
            .into_iter()
            .filter(|record| record.body.project == project)
            .collect::<Vec<_>>();
        live.sort_by_key(|record| record.owner != self.me);
        for record in &live {
            let folder = self.folder(&record.body).await;
            let there = tokio::fs::symlink_metadata(&folder)
                .await
                .is_ok_and(|meta| meta.is_dir());
            if there && found.workspaces.iter().all(|w| w.folder != folder) {
                found.workspaces.push(LiveWorktree {
                    id: record.body.id,
                    folder,
                    build_files: Vec::new(),
                });
            }
        }
        let named: Vec<(WorkspaceId, &str)> = live
            .iter()
            .map(|record| (record.body.id, record.body.branch.as_str()))
            .collect();
        let branches = self.branches(project).await;
        let parent = self.project_folder(project);
        for name in names_in(&parent).await {
            let path = parent.join(&name);
            let name = name.to_string_lossy();
            if name.ends_with(".factory") {
                continue;
            }
            let branch = branches.get(name.as_ref()).map(String::as_str);
            if !self.named(project, &path, &name, branch, &named).await {
                found.unclaimed.push(Unclaimed {
                    name: format!("{project}/{name}"),
                    path,
                });
            }
        }
        Ok(())
    }

    async fn branches(&self, project: ProjectId) -> HashMap<String, String> {
        let clone = self.clone_path(project);
        let list = match self.git(&clone, "worktree", ["list", "--porcelain"]).await {
            Ok(list) => list,
            Err(error) => {
                tracing::debug!(%project, %error, "git could not list a project's worktrees");
                return HashMap::new();
            }
        };
        worktrees_in(&list)
            .into_iter()
            .filter_map(|listed| {
                let folder = listed.folder_of(project)?.to_owned();
                Some((folder, listed.branch?))
            })
            .collect()
    }

    async fn build_folders(&self, worktree: &Path) -> Vec<PathBuf> {
        let ignored = match self.ignored(worktree).await {
            Ok(ignored) => ignored,
            Err(error) => {
                tracing::debug!(
                    worktree = %worktree.display(), %error,
                    "git could not list what a worktree ignores, so its build files count as \
                     the worktree"
                );
                return Vec::new();
            }
        };
        let mut folders = Vec::new();
        for path in ignored.iter().filter(|path| path.ends_with('/')) {
            let folder = worktree.join(path);
            if made_again(path) || is_cache(&folder).await {
                folders.push(folder);
            }
        }
        folders
    }
}

fn named_project(name: &OsStr) -> Option<ProjectId> {
    let name = name.to_str()?;
    let id = uuid::Uuid::parse_str(name).ok()?;
    (id.to_string() == name).then_some(ProjectId(id))
}

async fn names_in(folder: &Path) -> Vec<std::ffi::OsString> {
    let mut names = Vec::new();
    if let Ok(mut entries) = tokio::fs::read_dir(folder).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            names.push(entry.file_name());
        }
    }
    names.sort();
    names
}
