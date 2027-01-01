use std::sync::Arc;

use foundry_proto::ids::ProjectId;

use super::{WorkspaceError, Workspaces};

impl Workspaces {
    pub async fn download(&self, _project: ProjectId) -> Result<(), Arc<WorkspaceError>> {
        Ok(())
    }
}
