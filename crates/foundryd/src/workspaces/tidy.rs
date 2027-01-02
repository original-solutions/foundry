use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::ids::{MachineId, ProjectId, SessionId, WorkspaceId};
use foundry_proto::record::{ArchiveRefused, Record, Terminal};
use foundry_proto::state::{SessionState, TerminalState};

use super::cleanups::Cause;
use super::{Inner, PrState, WorkspaceError, Workspaces};
use crate::clock::Clock;
use crate::secrets::redact;
use crate::store::{Store, StoreError};

pub const TIDY_EVERY: Duration = Duration::from_secs(10 * 60);
pub const MERGED_QUIET_FOR: Duration = Duration::from_secs(60 * 60);
pub const BUILD_QUIET_FOR: Duration = Duration::from_secs(12 * 60 * 60);
pub const UNSHIPPED_QUIET_FOR: Duration = Duration::from_secs(24 * 60 * 60);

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

const FACTORY_KEEPS_IT: &str = "Factory workspace: the factory archives it";
const IN_USE: &str = "In use";
const QUIET: &str = "Quiet";
const PR_UNREAD: &str = "its pull request could not be read";
const PR_OPEN: &str = "pull request open";
const NOT_ALL_PUSHED: &str = "merged, but not all of it is pushed";
const NONE_MERGED: &str = "no merged pull request";

pub trait Running: Send + Sync {
    fn factory_sessions(&self) -> Vec<SessionId>;
    fn at_rest(&self, session: SessionId) -> bool;
    fn expire_settled(&self) -> futures::future::BoxFuture<'_, ()>;
}

pub(super) enum QuietArchive {
    Merged { last_change: u64, head: String },
    Unshipped { last_change: u64 },
}

#[derive(Clone, Default)]
pub struct ArchiveRefusals(Arc<Mutex<Vec<ArchiveRefused>>>);

impl crate::machine::Refusals for ArchiveRefusals {
    fn latest(&self) -> Vec<ArchiveRefused> {
        super::lock(&self.0).clone()
    }
}

impl ArchiveRefusals {
    fn replace(&self, refused: Vec<ArchiveRefused>) {
        *super::lock(&self.0) = refused;
    }
}

struct Found {
    last_change: u64,
    unattended: bool,
}

enum Settled {
    Archived,
    Kept(String),
    Refused { sampled: String, kept: String },
}

impl Settled {
    fn kept(reason: &str) -> Self {
        Settled::Kept(reason.to_owned())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Here {
    pub id: WorkspaceId,
    pub project: ProjectId,
    pub name: String,
    pub reason: String,
    pub in_use: bool,
}

struct Quiet {
    since: Duration,
    last_change: u64,
    caches_cleared: bool,
}

pub struct Tidy {
    pub(super) workspaces: Arc<Workspaces>,
    running: Arc<dyn Running>,
    clock: Arc<dyn Clock>,
    quiet: HashMap<WorkspaceId, Quiet>,
    refusals: ArchiveRefusals,
}

impl Tidy {
    pub fn new(
        workspaces: Arc<Workspaces>,
        running: Arc<dyn Running>,
        clock: Arc<dyn Clock>,
        refusals: ArchiveRefusals,
    ) -> Self {
        Self {
            workspaces,
            running,
            clock,
            quiet: HashMap::new(),
            refusals,
        }
    }

    pub async fn run(mut self) {
        loop {
            tokio::time::sleep(TIDY_EVERY).await;
            self.pass().await;
        }
    }

    pub async fn pass(&mut self) {
        self.running.expire_settled().await;
        self.workspaces.settle_removing(None).await;
        self.workspaces.settle_cleanups().await;
        let found = match self.quiet_workspaces().await {
            Ok(found) => found,
            Err(error) => {
                tracing::warn!(%error, "the store could not be read, so this tidy is skipped");
                return;
            }
        };
        let now = self.clock.now();
        self.quiet.retain(|id, quiet| {
            found
                .get(id)
                .is_some_and(|f| f.last_change == quiet.last_change)
        });
        let mut refused = Vec::new();
        let mut left = HashMap::new();
        for (
            id,
            Found {
                last_change,
                unattended,
            },
        ) in found
        {
            let quiet = self.quiet.entry(id).or_insert(Quiet {
                since: now,
                last_change,
                caches_cleared: false,
            });
            let quiet_for = now.saturating_sub(quiet.since);
            let clear = quiet_for >= BUILD_QUIET_FOR && !quiet.caches_cleared;
            if quiet_for >= MERGED_QUIET_FOR {
                let unattended = unattended && quiet_for >= UNSHIPPED_QUIET_FOR;
                match self.archive_if_done(id, last_change, unattended).await {
                    Settled::Archived => {
                        self.quiet.remove(&id);
                        continue;
                    }
                    Settled::Refused { sampled, kept } => {
                        refused.push(ArchiveRefused {
                            workspace: id,
                            reason: sampled,
                        });
                        left.insert(id, kept);
                    }
                    Settled::Kept(reason) => {
                        left.insert(id, reason);
                    }
                }
            }
            if clear
                && self.cleared(id, last_change).await
                && let Some(quiet) = self.quiet.get_mut(&id)
            {
                quiet.caches_cleared = true;
            }
        }
        refused.sort_by_key(|r| r.workspace);
        self.refusals.replace(refused);
        *super::lock(&self.workspaces.inner.left) = left;
    }

    async fn quiet_workspaces(&self) -> Result<HashMap<WorkspaceId, Found>, WorkspaceError> {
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
                let with_sessions: HashSet<WorkspaceId> = store
                    .sessions_of(me)?
                    .into_iter()
                    .map(|s| s.body.workspace)
                    .collect();
                for workspace in store.live_workspaces()? {
                    let id = workspace.body.id;
                    if workspace.owner != me || factory.contains(&id) {
                        continue;
                    }
                    let unattended = !with_sessions.contains(&id);
                    let terminals = terminals.remove(&id).unwrap_or_default();
                    let busy = in_use(store, me, &terminals, &factory_sessions, &*running)?;
                    if !busy {
                        let last_change = last_change(store, id, &terminals)?;
                        quiet.insert(
                            id,
                            Found {
                                last_change,
                                unattended,
                            },
                        );
                    }
                }
                Ok(quiet)
            })
            .await
    }

    async fn archive_if_done(
        &self,
        id: WorkspaceId,
        last_change: u64,
        unattended: bool,
    ) -> Settled {
        let (mut shipping, open_by_name) = match self.workspaces.read_shipping(id, true).await {
            Ok(read) => read,
            Err(error) if unattended => return self.unread(id, &error),
            Err(error) => {
                tracing::debug!(workspace = %id, %error, "a quiet workspace's pull request could not be read");
                return Settled::kept(PR_UNREAD);
            }
        };
        match shipping.pr.take() {
            Some(pr) if pr.state == PrState::Merged => {
                return self
                    .archive_if_merged(id, last_change, shipping, open_by_name, pr.head)
                    .await;
            }
            Some(pr) if pr.state == PrState::Open => return Settled::kept(PR_OPEN),
            _ => {}
        }
        if open_by_name {
            return Settled::kept(PR_OPEN);
        }
        if shipping.unreachable {
            return if unattended {
                self.unread(id, &WorkspaceError::PullRequestUnknown(shipping.branch))
            } else {
                Settled::kept(PR_UNREAD)
            };
        }
        if !unattended {
            return Settled::kept(NONE_MERGED);
        }
        let running = self.running.clone();
        match self
            .workspaces
            .archive_quiet(id, QuietArchive::Unshipped { last_change }, move || {
                running.factory_sessions()
            })
            .await
        {
            Ok(()) => {
                tracing::info!(
                    workspace = %id,
                    branch = %shipping.branch,
                    "archived a workspace with nothing left in it after a quiet day; its branch is kept"
                );
                Settled::Archived
            }
            Err(error) => self.refused(id, &error),
        }
    }

    fn refused(&self, id: WorkspaceId, error: &WorkspaceError) -> Settled {
        let sampled = self.refusal(id, error);
        Settled::Refused {
            kept: sampled.clone(),
            sampled,
        }
    }

    fn unread(&self, id: WorkspaceId, error: &WorkspaceError) -> Settled {
        Settled::Refused {
            sampled: self.refusal(id, error),
            kept: PR_UNREAD.to_owned(),
        }
    }

    fn refusal(&self, id: WorkspaceId, error: &WorkspaceError) -> String {
        tracing::info!(
            workspace = %id,
            reason = %redact(&error.to_string()),
            "a workspace with nothing left in it is kept after a quiet day"
        );
        shown(error)
    }

    async fn archive_if_merged(
        &self,
        id: WorkspaceId,
        last_change: u64,
        shipping: super::Shipping,
        open_by_name: bool,
        head: String,
    ) -> Settled {
        if !shipping.pushed || shipping.unpushed > 0 {
            return Settled::kept(if open_by_name {
                PR_OPEN
            } else {
                NOT_ALL_PUSHED
            });
        }
        let quiet = QuietArchive::Merged { last_change, head };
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
                Settled::Archived
            }
            Err(error) => {
                tracing::info!(
                    workspace = %id,
                    %error,
                    "a quiet workspace whose pull request is merged is kept"
                );
                Settled::Kept(shown(&error))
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

fn shown(error: &WorkspaceError) -> String {
    let reason = match error {
        WorkspaceError::Dirty(dirty) => {
            let mut dirty = dirty.clone();
            for commit in &mut dirty.unpushed {
                commit.truncate(commit.find(' ').unwrap_or(commit.len()));
            }
            WorkspaceError::Dirty(dirty).to_string()
        }
        error => error.to_string(),
    };
    crate::machine::cut(redact(&reason))
}

fn in_use(
    store: &Store,
    me: MachineId,
    terminals: &[Record<Terminal>],
    factory_sessions: &[SessionId],
    running: &dyn Running,
) -> Result<bool, StoreError> {
    for terminal in terminals {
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
            return Ok(true);
        }
    }
    Ok(false)
}

impl Workspaces {
    pub async fn why_here(&self, running: Arc<dyn Running>) -> Result<Vec<Here>, WorkspaceError> {
        let me = self.inner.me;
        let factory: HashSet<WorkspaceId> =
            super::lock(&self.inner.factory).keys().copied().collect();
        let left = super::lock(&self.inner.left).clone();
        let factory_sessions = running.factory_sessions();
        self.inner
            .with_store(move |store| {
                let mut terminals = store.terminals_by_workspace(me)?;
                let mut here = Vec::new();
                for workspace in store.live_workspaces()? {
                    if workspace.owner != me {
                        continue;
                    }
                    let id = workspace.body.id;
                    let terminals = terminals.remove(&id).unwrap_or_default();
                    let in_use = in_use(store, me, &terminals, &factory_sessions, &*running)?;
                    let reason = if factory.contains(&id) {
                        FACTORY_KEEPS_IT.to_owned()
                    } else if in_use {
                        IN_USE.to_owned()
                    } else if let Some(reason) = left.get(&id) {
                        format!("Kept: {reason}")
                    } else {
                        QUIET.to_owned()
                    };
                    here.push(Here {
                        id,
                        project: workspace.body.project,
                        name: workspace.body.name,
                        reason,
                        in_use,
                    });
                }
                Ok(here)
            })
            .await
    }

    pub(super) async fn archive_quiet(
        &self,
        id: WorkspaceId,
        quiet: QuietArchive,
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
                let deleting = inner.deleting_anew();
                match inner.move_aside(deleting.name(), &folder).await {
                    Ok(_) => {
                        tracing::info!(
                            workspace = %id,
                            folder = %folder.display(),
                            "deleting a build cache of a workspace quiet for 12 hours"
                        );
                        inner
                            .delete_aside(deleting, Cause::Cache.cleans(&body))
                            .await;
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
        if self.at_head(worktree, branch, head).await? {
            Ok(())
        } else {
            Err(WorkspaceError::MovedOn {
                branch: branch.to_owned(),
                head: head.to_owned(),
            })
        }
    }

    pub(super) async fn refuse_off_upstream(
        &self,
        worktree: &Path,
        branch: &str,
    ) -> Result<(), WorkspaceError> {
        if self.on_branch(worktree, branch).await? && self.unpushed(worktree).await? == Some(0) {
            Ok(())
        } else {
            Err(WorkspaceError::OffUpstream(branch.to_owned()))
        }
    }

    pub(super) async fn refuse_off_review(
        &self,
        worktree: &Path,
        head: &str,
    ) -> Result<(), WorkspaceError> {
        let at = self.git(worktree, "rev-parse", ["HEAD"]).await?;
        if at.trim() == head {
            Ok(())
        } else {
            Err(WorkspaceError::OffReview(head.to_owned()))
        }
    }

    pub(super) async fn refuse_ignored(&self, worktree: &Path) -> Result<(), WorkspaceError> {
        let mut kept = Vec::new();
        for ignored in self.ignored(worktree).await? {
            if !made_again(&ignored) && !is_cache(&worktree.join(&ignored)).await {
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

pub(super) fn made_again(ignored: &str) -> bool {
    MADE_AGAIN
        .iter()
        .any(|name| ignored == *name || ignored.ends_with(&format!("/{name}")))
}

pub(super) async fn is_cache(folder: &Path) -> bool {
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
