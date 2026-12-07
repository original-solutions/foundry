use foundry_proto::ids::{SessionId, WorkspaceId};

use super::Relay;

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub uncommitted: Vec<String>,
    pub unpushed: Vec<String>,
    pub submodules: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    Unknown(String),
    Refused(String),
    Anyway { reason: String, found: Found },
}

impl Relay {
    pub fn stop(&self, _session: SessionId) -> Result<(), Refusal> {
        Err(Refusal::Refused("not built".to_owned()))
    }

    pub fn resume(&self, _session: SessionId) -> Result<(), Refusal> {
        Err(Refusal::Refused("not built".to_owned()))
    }

    pub fn archive(&self, _workspace: WorkspaceId, _force: bool) -> Result<(), Refusal> {
        Err(Refusal::Refused("not built".to_owned()))
    }
}
