use std::sync::Arc;

use foundry_proto::ids::ProjectId;
use futures::FutureExt;
use futures::future::{BoxFuture, Shared};

use super::{Inner, WorkspaceError, Workspaces};
use crate::lock::lock;

pub(super) type Downloading = Shared<BoxFuture<'static, Result<(), Arc<WorkspaceError>>>>;

struct Finished {
    inner: Arc<Inner>,
    project: ProjectId,
}

impl Drop for Finished {
    fn drop(&mut self) {
        lock(&self.inner.downloads).remove(&self.project);
    }
}

impl Workspaces {
    pub async fn download(&self, project: ProjectId) -> Result<(), Arc<WorkspaceError>> {
        let downloading = lock(&self.inner.downloads)
            .entry(project)
            .or_insert_with(|| begin(self.inner.clone(), project))
            .clone();
        downloading.await
    }
}

fn begin(inner: Arc<Inner>, project: ProjectId) -> Downloading {
    let running = tokio::spawn(async move {
        let finished = Finished { inner, project };
        finished.inner.download_project(project).await
    });
    async move {
        running
            .await
            .map_err(WorkspaceError::from)
            .flatten()
            .map_err(Arc::new)
    }
    .boxed()
    .shared()
}

impl Inner {
    async fn download_project(&self, project: ProjectId) -> Result<(), WorkspaceError> {
        let (repo, credential) = self.source_of(project, None).await?;
        let lock = self.lock(project);
        let _held = lock.lock().await;
        if self.downloaded(project, &repo).await? {
            return Ok(());
        }
        let clone = self.clone_for(project, &repo).await?;
        let access = self.access(credential).await?;
        let started = self.clock.now();
        let landed = self.fetch(project, &repo, &clone, access.as_ref()).await?;
        self.record_fetch(project, &repo, started, None, landed);
        Ok(())
    }

    async fn downloaded(&self, project: ProjectId, repo: &str) -> Result<bool, WorkspaceError> {
        let clone = self.clone_path(project);
        if !tokio::fs::try_exists(&clone).await? || self.origin_url(&clone).await? != repo {
            return Ok(false);
        }
        let tracked = self.tracked(&clone).await?;
        Ok(tracked
            .keys()
            .any(|name| name.starts_with("refs/remotes/origin/")))
    }
}
