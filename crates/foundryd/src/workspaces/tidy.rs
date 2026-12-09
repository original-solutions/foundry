use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use foundry_proto::ids::WorkspaceId;
use foundry_proto::state::{SessionState, TerminalState};

use super::{PrState, WorkspaceError, Workspaces};
use crate::clock::Clock;

pub const TIDY_EVERY: Duration = Duration::from_secs(10 * 60);
pub const MERGED_QUIET_FOR: Duration = Duration::from_secs(60 * 60);
pub const BUILD_QUIET_FOR: Duration = Duration::from_secs(12 * 60 * 60);

const CACHE_SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

pub struct Tidy {
    workspaces: Arc<Workspaces>,
    clock: Arc<dyn Clock>,
    quiet_since: HashMap<WorkspaceId, Duration>,
    caches_cleared: HashSet<WorkspaceId>,
}

impl Tidy {
    pub fn new(workspaces: Arc<Workspaces>, clock: Arc<dyn Clock>) -> Self {
        Self {
            workspaces,
            clock,
            quiet_since: HashMap::new(),
            caches_cleared: HashSet::new(),
        }
    }

    pub async fn run(mut self) {
        loop {
            tokio::time::sleep(TIDY_EVERY).await;
            self.pass().await;
        }
    }

    pub async fn pass(&mut self) {
        let quiet = match self.quiet_workspaces().await {
            Ok(quiet) => quiet,
            Err(error) => {
                tracing::warn!(%error, "the store could not be read, so this tidy is skipped");
                return;
            }
        };
        let now = self.clock.now();
        self.quiet_since.retain(|id, _| quiet.contains(id));
        self.caches_cleared.retain(|id| quiet.contains(id));
        for id in quiet {
            let since = *self.quiet_since.entry(id).or_insert(now);
            let quiet_for = now.saturating_sub(since);
            if quiet_for >= MERGED_QUIET_FOR && self.archive_if_merged(id).await {
                self.quiet_since.remove(&id);
                self.caches_cleared.remove(&id);
                continue;
            }
            if quiet_for >= BUILD_QUIET_FOR && self.caches_cleared.insert(id) {
                self.clear_caches(id).await;
            }
        }
    }

    async fn quiet_workspaces(&self) -> Result<Vec<WorkspaceId>, WorkspaceError> {
        let me = self.workspaces.inner.me;
        let factory: HashSet<WorkspaceId> = super::lock(&self.workspaces.inner.factory)
            .keys()
            .copied()
            .collect();
        self.workspaces
            .inner
            .with_store(move |store| {
                let mut quiet = Vec::new();
                for workspace in store.live_workspaces()? {
                    let id = workspace.body.id;
                    if workspace.owner != me || factory.contains(&id) {
                        continue;
                    }
                    let mut busy = false;
                    for terminal in store.terminals_in(me, id)? {
                        if terminal.deleted || terminal.body.state != TerminalState::Running {
                            continue;
                        }
                        let idle = store.session_on(terminal.body.id)?.is_some_and(|s| {
                            s.owner == me && !s.deleted && s.body.state == SessionState::Idle
                        });
                        if !idle {
                            busy = true;
                            break;
                        }
                    }
                    if !busy {
                        quiet.push(id);
                    }
                }
                Ok(quiet)
            })
            .await
    }

    async fn archive_if_merged(&self, id: WorkspaceId) -> bool {
        let shipping = match self.workspaces.shipping(id).await {
            Ok(shipping) => shipping,
            Err(error) => {
                tracing::debug!(workspace = %id, %error, "a quiet workspace's pull request could not be read");
                return false;
            }
        };
        let merged = shipping
            .pr
            .as_ref()
            .is_some_and(|pr| pr.state == PrState::Merged);
        if !merged || !shipping.pushed || shipping.unpushed > 0 {
            return false;
        }
        match self.workspaces.archive(id, false).await {
            Ok(()) => {
                tracing::info!(
                    workspace = %id,
                    branch = %shipping.branch,
                    "archived a quiet workspace whose pull request is merged; its branch is kept"
                );
                true
            }
            Err(error) => {
                tracing::info!(
                    workspace = %id,
                    %error,
                    "a quiet workspace whose pull request is merged is kept"
                );
                false
            }
        }
    }

    async fn clear_caches(&self, id: WorkspaceId) {
        let inner = self.workspaces.inner.clone();
        let cleared = self
            .workspaces
            .locked(id, async move {
                let body = inner.live(id).await?;
                let worktree = inner.folder(&body).await;
                let mut cleared = Vec::new();
                for ignored in inner.ignored(&worktree).await? {
                    let Some(name) = ignored.strip_suffix('/') else {
                        continue;
                    };
                    if name.is_empty() || name.contains('/') {
                        continue;
                    }
                    let folder = worktree.join(name);
                    if !is_cache(&folder).await {
                        continue;
                    }
                    tokio::fs::remove_dir_all(&folder).await?;
                    cleared.push(folder);
                }
                Ok::<_, WorkspaceError>(cleared)
            })
            .await;
        match cleared {
            Ok(cleared) if cleared.is_empty() => {}
            Ok(cleared) => tracing::info!(
                workspace = %id,
                ?cleared,
                "deleted the build caches of a workspace quiet for 12 hours"
            ),
            Err(error) => tracing::warn!(
                workspace = %id,
                %error,
                "the build caches of a quiet workspace could not be deleted"
            ),
        }
    }
}

async fn is_cache(folder: &Path) -> bool {
    match tokio::fs::symlink_metadata(folder).await {
        Ok(meta) if meta.is_dir() => {}
        _ => return false,
    }
    match tokio::fs::read(folder.join("CACHEDIR.TAG")).await {
        Ok(tag) => tag.starts_with(CACHE_SIGNATURE),
        Err(_) => false,
    }
}
