use std::collections::HashSet;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use foundry_proto::ids::WorkspaceId;
use tokio::time::Instant;

use super::cleanups::{Cause, no_record};
use super::writable::{make_deletable, why};
use super::{Inner, REMOVING, WorkspaceError, Workspaces, lock, remove_any};
use crate::store::cleanups::Cleaned;

pub(super) struct Deleting {
    names: Arc<Mutex<HashSet<WorkspaceId>>>,
    name: WorkspaceId,
}

impl Deleting {
    pub(super) fn name(&self) -> WorkspaceId {
        self.name
    }
}

impl Drop for Deleting {
    fn drop(&mut self) {
        lock(&self.names).remove(&self.name);
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Settled {
    Clear,
    Left(String),
}

impl Workspaces {
    pub(super) async fn settle_removing(&self, deadline: Option<Instant>) -> bool {
        let removing = self.inner.data.join(REMOVING);
        let mut entries = match tokio::fs::read_dir(&removing).await {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return true,
            Err(error) => return unread(&error),
        };
        loop {
            let entry = match entries.next_entry().await {
                Ok(Some(entry)) => entry,
                Ok(None) => return true,
                Err(error) => return unread(&error),
            };
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return false;
            }
            let name = entry.file_name();
            let id = name
                .to_str()
                .and_then(|name| uuid::Uuid::parse_str(name).ok())
                .map(WorkspaceId)
                .filter(|id| name == *id.to_string());
            let Some(id) = id else {
                tracing::warn!(
                    folder = %entry.path().display(),
                    "a folder names no workspace, so it is left in removing/"
                );
                continue;
            };
            let inner = Arc::clone(&self.inner);
            let settled: Result<_, WorkspaceError> = self
                .locked(id, async move { Ok(inner.settle(id, Cause::Left).await) })
                .await;
            if let Err(error) = settled {
                tracing::warn!(
                    folder = %entry.path().display(),
                    %error,
                    "a folder in removing/ could not be settled; the next tidy tries again"
                );
            }
        }
    }
}

impl Inner {
    pub(super) fn aside(&self, id: WorkspaceId) -> PathBuf {
        self.data.join(REMOVING).join(id.to_string())
    }

    fn deleting(&self, name: WorkspaceId) -> Option<Deleting> {
        lock(&self.deleting).insert(name).then(|| Deleting {
            names: Arc::clone(&self.deleting),
            name,
        })
    }

    pub(super) fn deleting_anew(&self) -> Deleting {
        loop {
            if let Some(deleting) = self.deleting(WorkspaceId::random()) {
                return deleting;
            }
        }
    }

    pub(super) async fn settle(&self, id: WorkspaceId, cause: Cause) -> Settled {
        let aside = self.aside(id);
        let left = |why: String| {
            tracing::warn!(folder = %aside.display(), "{why}, so it is left in removing/");
            Settled::Left(why)
        };
        if lock(&self.deleting).contains(&id) {
            return Settled::Left("a folder is being deleted under its name".into());
        }
        match tokio::fs::symlink_metadata(&aside).await {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Settled::Clear,
            Err(error) => return left(format!("a folder could not be read: {error}")),
        }
        let record = match self.with_store(move |store| store.workspace(id)).await {
            Ok(record) => record,
            Err(error) => return left(format!("its workspace could not be read: {error}")),
        };
        let Some(record) = record else {
            return match self.deleting(id) {
                Some(deleting) => {
                    self.delete_aside(deleting, no_record()).await;
                    Settled::Clear
                }
                None => Settled::Left("a folder is being deleted under its name".into()),
            };
        };
        if record.deleted {
            let deleting = self.deleting_anew();
            let renamed = self.aside(deleting.name());
            return match tokio::fs::rename(&aside, &renamed).await {
                Ok(()) => {
                    self.delete_aside(deleting, cause.cleans(&record.body))
                        .await;
                    Settled::Clear
                }
                Err(error) => left(format!(
                    "an archived workspace's folder could not be renamed to delete it: {error}"
                )),
            };
        }
        let body = record.body;
        let back = match self
            .registered_either(&self.clone_path(body.project), &body)
            .await
        {
            Ok(Some((listed, _))) => listed,
            Ok(None) => self.id_folder(body.project, body.id),
            Err(error) => {
                return left(format!(
                    "the worktrees of a live workspace's project could not be read: {error}"
                ));
            }
        };
        match tokio::fs::try_exists(&back).await {
            Ok(false) => {}
            Ok(true) => {
                return left("a live workspace's folder is already where it belongs".into());
            }
            Err(error) => {
                return left(format!(
                    "the place a live workspace's folder belongs could not be checked: {error}"
                ));
            }
        }
        if let Err(error) = tokio::fs::rename(&aside, &back).await {
            return left(format!(
                "a live workspace's folder could not be put back: {error}"
            ));
        }
        tracing::info!(workspace = %id, folder = %back.display(), "a live workspace's folder was put back");
        Settled::Clear
    }

    pub(super) async fn delete_aside(&self, deleting: Deleting, cleaned: Cleaned) {
        let folder = self.aside(deleting.name());
        let mounts = Arc::clone(&self.mounts);
        let log = self.cleanup_log();
        let row = log.start(deleting.name(), cleaned).await;
        tokio::spawn(async move {
            let _deleting = deleting;
            let tree = folder.clone();
            let made = tokio::task::spawn_blocking(move || make_deletable(&tree, &mounts))
                .await
                .unwrap_or_else(|error| Err(io::Error::other(error)));
            let deleted = match made {
                Ok(bytes) => {
                    log.measured(row, bytes).await;
                    remove_any(&folder).await
                }
                Err(error) => Err(error),
            };
            if let Err(error) = &deleted {
                tracing::warn!(
                    folder = %folder.display(),
                    %error,
                    "a folder moved aside could not be deleted; the next tidy tries again"
                );
            }
            log.ended(row, deleted.err().map(|error| why(&error))).await;
        });
    }
}

fn unread(error: &io::Error) -> bool {
    tracing::warn!(%error, "the folder of archived worktrees could not be read");
    true
}
