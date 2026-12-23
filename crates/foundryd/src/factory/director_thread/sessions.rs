use foundry_proto::ids::{MachineId, SessionId, WorkspaceId};
use serde::{Deserialize, Serialize};

use crate::factory::worker::WorkerError;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThreadKind {
    Conversation,
    HandOff,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadFile {
    pub name: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadStart {
    pub kind: ThreadKind,
    pub effort: String,
    pub files: Vec<ThreadFile>,
    pub line: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadSession {
    pub kind: ThreadKind,
    pub machine: MachineId,
    pub workspace: WorkspaceId,
    pub session: SessionId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ThreadState {
    Working,
    Rest {
        turn: u64,
        text: String,
    },
    Ended {
        reason: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadTranscript {
    pub tokens: u64,
    pub compacted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadRead {
    pub state: ThreadState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<ThreadTranscript>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotPlaced {
    pub reason: String,
    pub paused: bool,
}

pub trait ThreadSessions: Send + Sync {
    fn place(&self, kind: ThreadKind) -> Result<MachineId, NotPlaced>;

    fn start(&self, machine: MachineId, start: ThreadStart) -> Result<ThreadSession, WorkerError>;

    fn send(
        &self,
        session: &ThreadSession,
        files: Vec<ThreadFile>,
        line: String,
    ) -> Result<(), WorkerError>;

    fn read(&self, session: &ThreadSession) -> Result<ThreadRead, WorkerError>;

    fn end(&self, session: &ThreadSession) -> Result<(), WorkerError>;
}
