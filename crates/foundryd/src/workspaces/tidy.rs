use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use foundry_proto::ids::{SessionId, WorkspaceId};
use foundry_proto::record::{Record, Terminal};
use foundry_proto::state::{SessionState, TerminalState};

use super::{Inner, PrState, WorkspaceError, Workspaces, delete_in_background};
use crate::clock::Clock;
use crate::sessions::Sessions;
use crate::store::{Store, StoreError};

pub const TIDY_EVERY: Duration = Duration::from_secs(10 * 60);
pub const MERGED_QUIET_FOR: Duration = Duration::from_secs(60 * 60);
pub const BUILD_QUIET_FOR: Duration = Duration::from_secs(12 * 60 * 60);

const CACHE_SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

const MADE_AGAIN: [&str; 9] = [
    "node_modules/",
    "vendor/",
    "target/",
    "dist/",
    "build/",
    ".next/",
    "test-results/",
    "playwright-report/",
    ".DS_Store",
];

pub trait Running: Send + Sync {
    fn factory_sessions(&self) -> Vec<SessionId>;
    fn at_rest(&self, session: SessionId) -> bool;
}

impl Running for Sessions {
    fn factory_sessions(&self) -> Vec<SessionId> {
        self.all_factory_sessions()
    }

    fn at_rest(&self, session: SessionId) -> bool {
        Sessions::at_rest(self, session)
    }
}

pub(super) struct MergedQuiet {
    pub(super) last_change: u64,
    pub(super) head: String,
}

struct Quiet {
    since: Duration,
    last_change: u64,
    caches_cleared: bool,
}

pub struct Tidy {
    workspaces: Arc<Workspaces>,
    running: Arc<dyn Running>,
    clock: Arc<dyn Clock>,
    quiet: HashMap<WorkspaceId, Quiet>,
}

impl Tidy {
    pub fn new(
        workspaces: Arc<Workspaces>,
        running: Arc<dyn Running>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            workspaces,
            running,
            clock,
            quiet: HashMap::new(),
        }
    }

    pub async fn run(mut self) {
        loop {
            tokio::time::sleep(TIDY_EVERY).await;
            self.pass().await;
        }
    }

    pub async fn pass(&mut self) {
        let found = match self.quiet_workspaces().await {
            Ok(found) => found,
            Err(error) => {
                tracing::warn!(%error, "the store could not be read, so this tidy is skipped");
                return;
            }
        };
        let now = self.clock.now();
        self.quiet
            .retain(|id, quiet| found.get(id) == Some(&quiet.last_change));
        for (id, last_change) in found {
            let quiet = self.quiet.entry(id).or_insert(Quiet {
                since: now,
                last_change,
                caches_cleared: false,
            });
            let quiet_for = now.saturating_sub(quiet.since);
            let clear = quiet_for >= BUILD_QUIET_FOR && !quiet.caches_cleared;
            if quiet_for >= MERGED_QUIET_FOR && self.archive_if_merged(id, last_change).await {
                self.quiet.remove(&id);
                continue;
            }
            if clear
                && self.cleared(id, last_change).await
                && let Some(quiet) = self.quiet.get_mut(&id)
            {
                quiet.caches_cleared = true;
            }
        }
    }

    async fn quiet_workspaces(&self) -> Result<HashMap<WorkspaceId, u64>, WorkspaceError> {
        let me = self.workspaces.inner.me;
        let factory: HashSet<WorkspaceId> = super::lock(&self.workspaces.inner.factory)
            .keys()
            .copied()
            .collect();
        let running = self.running.clone();
        let factory_sessions = running.factory_sessions();
        self.workspaces
            .inner
            .with_store(move |store| {
                let mut quiet = HashMap::new();
                let mut terminals = store.terminals_by_workspace(me)?;
                for workspace in store.live_workspaces()? {
                    let id = workspace.body.id;
                    if workspace.owner != me || factory.contains(&id) {
                        continue;
                    }
                    let mut busy = false;
                    let terminals = terminals.remove(&id).unwrap_or_default();
                    for terminal in &terminals {
                        if terminal.deleted || terminal.body.state != TerminalState::Running {
                            continue;
                        }
                        let idle = store.session_on(terminal.body.id)?.is_some_and(|s| {
                            s.owner == me
                                && !s.deleted
                                && s.body.state == SessionState::Idle
                                && !factory_sessions.contains(&s.body.id)
                                && running.at_rest(s.body.id)
                        });
                        if !idle {
                            busy = true;
                            break;
                        }
                    }
                    if !busy {
                        quiet.insert(id, last_change(store, id, &terminals)?);
                    }
                }
                Ok(quiet)
            })
            .await
    }

    async fn archive_if_merged(&self, id: WorkspaceId, last_change: u64) -> bool {
        let shipping = match self.workspaces.shipping(id).await {
            Ok(shipping) => shipping,
            Err(error) => {
                tracing::debug!(workspace = %id, %error, "a quiet workspace's pull request could not be read");
                return false;
            }
        };
        let Some(pr) = shipping.pr.filter(|pr| pr.state == PrState::Merged) else {
            return false;
        };
        if !shipping.pushed || shipping.unpushed > 0 {
            return false;
        }
        let quiet = MergedQuiet {
            last_change,
            head: pr.head,
        };
        let running = self.running.clone();
        match self
            .workspaces
            .archive_quiet(id, quiet, move || running.factory_sessions())
            .await
        {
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

    async fn cleared(&self, id: WorkspaceId, last_change: u64) -> bool {
        match self.workspaces.clear_caches(id, last_change).await {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(
                    workspace = %id,
                    %error,
                    "the build caches of a quiet workspace are kept until the next tidy"
                );
                false
            }
        }
    }
}

impl Workspaces {
    pub(super) async fn archive_quiet(
        &self,
        id: WorkspaceId,
        quiet: MergedQuiet,
        running: impl FnOnce() -> Vec<SessionId> + Send + 'static,
    ) -> Result<(), WorkspaceError> {
        let inner = self.inner.clone();
        self.locked(id, async move {
            inner.archive(id, false, running, Some(quiet)).await
        })
        .await
    }

    pub(super) async fn clear_caches(
        &self,
        id: WorkspaceId,
        last_change: u64,
    ) -> Result<(), WorkspaceError> {
        let inner = self.inner.clone();
        self.locked(id, async move {
            let body = inner.live(id).await?;
            let worktree = inner.folder(&body).await;
            let mut kept = Vec::new();
            for ignored in inner.ignored(&worktree).await? {
                let Some(name) = ignored.strip_suffix('/') else {
                    continue;
                };
                let folder = worktree.join(name);
                if name.is_empty() || name.contains('/') || !is_cache(&folder).await {
                    continue;
                }
                inner.refuse_used(id, last_change).await?;
                match inner.move_aside(WorkspaceId::random(), &folder).await {
                    Ok(aside) => {
                        tracing::info!(
                            workspace = %id,
                            folder = %folder.display(),
                            "deleting a build cache of a workspace quiet for 12 hours"
                        );
                        delete_in_background(aside);
                    }
                    Err(error) => kept.push(format!("{ignored} ({error})")),
                }
            }
            if kept.is_empty() {
                Ok(())
            } else {
                Err(WorkspaceError::CachesKept(kept))
            }
        })
        .await
    }
}

impl Inner {
    pub(super) async fn last_change(&self, id: WorkspaceId) -> Result<u64, WorkspaceError> {
        let me = self.me;
        self.with_store(move |store| last_change(store, id, &store.terminals_in(me, id)?))
            .await
    }

    pub(super) async fn refuse_used(
        &self,
        id: WorkspaceId,
        last_change: u64,
    ) -> Result<(), WorkspaceError> {
        if self.last_change(id).await? == last_change {
            Ok(())
        } else {
            Err(WorkspaceError::Used(id))
        }
    }

    pub(super) async fn refuse_moved_on(
        &self,
        worktree: &Path,
        branch: &str,
        head: &str,
    ) -> Result<(), WorkspaceError> {
        let at = self.git(worktree, "rev-parse", ["HEAD"]).await?;
        let on = self
            .git(worktree, "rev-parse", ["--symbolic-full-name", "HEAD"])
            .await?;
        if at.trim() == head && on.trim() == format!("refs/heads/{branch}") {
            Ok(())
        } else {
            Err(WorkspaceError::MovedOn {
                branch: branch.to_owned(),
                head: head.to_owned(),
            })
        }
    }

    pub(super) async fn refuse_ignored(&self, worktree: &Path) -> Result<(), WorkspaceError> {
        let mut kept = Vec::new();
        for ignored in self.ignored(worktree).await? {
            let made_again = MADE_AGAIN
                .iter()
                .any(|name| ignored == *name || ignored.ends_with(&format!("/{name}")));
            if !made_again && !is_cache(&worktree.join(&ignored)).await {
                kept.push(ignored);
            }
        }
        if kept.is_empty() {
            Ok(())
        } else {
            Err(WorkspaceError::Ignored(kept))
        }
    }
}

fn last_change(
    store: &Store,
    id: WorkspaceId,
    terminals: &[Record<Terminal>],
) -> Result<u64, StoreError> {
    let terminal = terminals.last().map(|r| r.version);
    let session = store.session_in(id)?.map(|r| r.version);
    Ok(terminal.max(session).unwrap_or_default())
}

async fn is_cache(folder: &Path) -> bool {
    match tokio::fs::symlink_metadata(folder).await {
        Ok(meta) if meta.is_dir() => {}
        _ => return false,
    }
    if !matches!(
        tokio::fs::try_exists(folder.join("pyvenv.cfg")).await,
        Ok(false)
    ) {
        return false;
    }
    match tokio::fs::read(folder.join("CACHEDIR.TAG")).await {
        Ok(tag) => tag.starts_with(CACHE_SIGNATURE),
        Err(_) => false,
    }
}
