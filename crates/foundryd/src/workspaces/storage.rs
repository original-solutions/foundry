use std::path::PathBuf;

use foundry_proto::ids::WorkspaceId;

use super::{WorkspaceError, Workspaces};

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
        todo!()
    }
}
