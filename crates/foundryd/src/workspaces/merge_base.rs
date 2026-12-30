use foundry_proto::ids::WorkspaceId;
use serde::{Deserialize, Serialize};

use super::Workspaces;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum BaseMerge {
    NotNeeded,
    LeftAlone,
    Merged {
        commit: String,
    },
    InProgress {
        #[serde(default)]
        paths: Vec<String>,
    },
    Closed {
        #[serde(default)]
        paths: Vec<String>,
    },
    #[serde(other)]
    Unknown,
}

pub(super) fn closed(_path: &str) -> bool {
    false
}

impl Workspaces {
    pub async fn merge_base(
        &self,
        _workspace: WorkspaceId,
        _base: &str,
    ) -> Result<BaseMerge, String> {
        Ok(BaseMerge::Unknown)
    }
}
