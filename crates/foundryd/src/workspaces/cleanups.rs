use std::io;

use foundry_proto::ids::WorkspaceId;
use foundry_proto::record::Workspace;

use super::tidy::QuietArchive;
use super::{Inner, Workspaces, lock};
use crate::store::cleanups::Cleaned;
use crate::store::{SharedStore, Store, StoreError};
use crate::usage::unix_now;

#[derive(Clone, Copy)]
pub(super) enum Cause {
    Factory,
    ByHand,
    Merged,
    Unshipped,
    Cache,
    Left,
}

impl Cause {
    fn kind(self) -> &'static str {
        match self {
            Self::Cache => "build_files",
            _ => "worktree",
        }
    }

    fn reason(self) -> &'static str {
        match self {
            Self::Factory => "factory workspace archived",
            Self::ByHand => "archived by hand",
            Self::Merged => "merged, quiet for 1 hour",
            Self::Unshipped => "nothing to ship, quiet for 24 hours",
            Self::Cache => "quiet for 12 hours",
            Self::Left => "left by an earlier run",
        }
    }

    pub(super) fn cleans(self, workspace: &Workspace) -> Cleaned {
        Cleaned {
            project: Some(workspace.project),
            workspace: Some(workspace.id),
            name: Some(workspace.name.clone()),
            kind: self.kind(),
            reason: self.reason(),
        }
    }
}

pub(super) fn no_record() -> Cleaned {
    Cleaned {
        project: None,
        workspace: None,
        name: None,
        kind: "unknown",
        reason: Cause::Left.reason(),
    }
}

const NOT_LOGGED: &str = "a cleanup could not be logged";

#[derive(Clone)]
pub(super) struct CleanupLog(SharedStore);

impl CleanupLog {
    async fn write(
        &self,
        work: impl FnOnce(&mut Store) -> Result<(), StoreError> + Send + 'static,
    ) {
        self.run(NOT_LOGGED, work).await;
    }

    async fn run<T: Send + 'static>(
        &self,
        failed: &'static str,
        work: impl FnOnce(&mut Store) -> Result<T, StoreError> + Send + 'static,
    ) -> Option<T> {
        self.0
            .run(work)
            .await
            .inspect_err(|error| {
                tracing::warn!(%error, "{failed}");
            })
            .ok()
    }

    pub(super) async fn in_place(&self, at: i64, cleaned: Cleaned) {
        self.write(move |store| store.record_cleanup_in_place(at, unix_now(), &cleaned))
            .await;
    }

    pub(super) async fn start(&self, folder: WorkspaceId, cleaned: Cleaned) -> Option<i64> {
        self.run(NOT_LOGGED, move |store| {
            store.start_cleanup(folder, unix_now(), &cleaned)
        })
        .await
    }

    pub(super) async fn measured(&self, row: Option<i64>, bytes: Option<u64>) {
        if let (Some(row), Some(bytes)) = (row, bytes) {
            self.write(move |store| store.measure_cleanup(row, bytes))
                .await;
        }
    }

    pub(super) async fn ended(&self, row: Option<i64>, error: Option<String>) {
        let Some(row) = row else { return };
        self.write(move |store| match error {
            Some(error) => store.fail_cleanup(row, &error),
            None => store.finish_cleanup(row, unix_now()),
        })
        .await;
    }
}

impl Inner {
    pub(super) fn cleanup_log(&self) -> CleanupLog {
        CleanupLog(SharedStore::from(self.store.clone()))
    }

    pub(super) fn archive_cause(&self, id: WorkspaceId, quiet: Option<&QuietArchive>) -> Cause {
        if lock(&self.factory).contains_key(&id) {
            return Cause::Factory;
        }
        match quiet {
            Some(QuietArchive::Merged { .. }) => Cause::Merged,
            Some(QuietArchive::Unshipped { .. }) => Cause::Unshipped,
            None => Cause::ByHand,
        }
    }
}

impl Workspaces {
    pub(super) async fn settle_cleanups(&self) {
        let log = self.inner.cleanup_log();
        let open = log
            .run("the cleanup log could not be read", |store| {
                store.open_cleanups()
            })
            .await;
        for row in open.into_iter().flatten() {
            let Some(folder) = row.folder else { continue };
            if lock(&self.inner.deleting).contains(&folder) {
                continue;
            }
            let found = tokio::fs::symlink_metadata(self.inner.aside(folder)).await;
            if found.is_err_and(|error| error.kind() == io::ErrorKind::NotFound) {
                log.write(move |store| store.lose_cleanup(row.id, unix_now()))
                    .await;
            }
        }
        log.run("old cleanups could not be deleted", |store| {
            store.forget_cleanups(unix_now())
        })
        .await;
    }
}
