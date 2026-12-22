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

#[cfg(test)]
mod tests {
    use super::*;

    fn files() -> Vec<ThreadFile> {
        vec![ThreadFile {
            name: "note-1.txt".to_owned(),
            text: "the note".to_owned(),
        }]
    }

    fn start(kind: ThreadKind) -> ThreadStart {
        ThreadStart {
            kind,
            effort: "high".to_owned(),
            files: files(),
            line: "Read note-1.txt.".to_owned(),
        }
    }

    #[test]
    fn a_fake_with_nothing_scripted_answers_each_call_and_keeps_it() {
        let fake = FakeThreads::default();
        let threads: &dyn ThreadSessions = &fake;
        let machine = threads.place(ThreadKind::HandOff).unwrap();
        assert_eq!(threads.place(ThreadKind::Conversation), Ok(machine));
        let session = threads.start(machine, start(ThreadKind::HandOff)).unwrap();
        assert_eq!(session.kind, ThreadKind::HandOff);
        assert_eq!(session.machine, machine);
        assert_eq!(
            threads.send(&session, files(), "Read note-1.txt.".to_owned()),
            Ok(())
        );
        assert_eq!(
            threads.read(&session),
            Ok(ThreadRead {
                state: ThreadState::Working,
                path: None,
                transcript: None,
            })
        );
        assert_eq!(threads.end(&session), Ok(()));
        assert_eq!(
            fake.calls(),
            [
                ThreadCall::Place(ThreadKind::HandOff),
                ThreadCall::Place(ThreadKind::Conversation),
                ThreadCall::Start(machine, start(ThreadKind::HandOff)),
                ThreadCall::Send(session.clone(), files(), "Read note-1.txt.".to_owned()),
                ThreadCall::Read(session.clone()),
                ThreadCall::End(session),
            ]
        );
    }

    #[test]
    fn a_fakes_conversations_share_a_workspace_and_its_hand_offs_do_not() {
        let fake = FakeThreads::default();
        let machine = fake.place(ThreadKind::Conversation).unwrap();
        let begun = |kind| fake.start(machine, start(kind)).unwrap();
        let (one, two) = (
            begun(ThreadKind::Conversation),
            begun(ThreadKind::Conversation),
        );
        assert_eq!(one.workspace, two.workspace);
        assert_ne!(one.session, two.session);
        let (one, two) = (begun(ThreadKind::HandOff), begun(ThreadKind::HandOff));
        assert_ne!(one.workspace, two.workspace);
        assert_ne!(one.session, two.session);
    }

    #[test]
    fn a_fakes_scripted_answers_are_given_in_order_then_its_own() {
        let fake = FakeThreads::default();
        let paused = NotPlaced {
            reason: "mac is paused".to_owned(),
            paused: true,
        };
        let down = || WorkerError::Unreachable("mac is down".to_owned());
        let rest = ThreadRead {
            state: ThreadState::Rest {
                turn: 1,
                text: "done".to_owned(),
            },
            path: Some("/t.jsonl".to_owned()),
            transcript: Some(ThreadTranscript {
                tokens: 6543,
                compacted: false,
            }),
        };
        fake.on_place(Err(paused.clone()))
            .on_start(Err(down()))
            .on_send(Err(down()))
            .on_read(Ok(rest.clone()))
            .on_read(Err(down()))
            .on_end(Err(down()));

        assert_eq!(fake.place(ThreadKind::HandOff), Err(paused));
        let machine = fake.place(ThreadKind::HandOff).unwrap();
        assert_eq!(fake.start(machine, start(ThreadKind::HandOff)), Err(down()));
        let session = fake.start(machine, start(ThreadKind::HandOff)).unwrap();
        assert_eq!(fake.send(&session, files(), String::new()), Err(down()));
        assert_eq!(fake.send(&session, files(), String::new()), Ok(()));
        assert_eq!(fake.read(&session), Ok(rest));
        assert_eq!(fake.read(&session), Err(down()));
        assert_eq!(fake.read(&session).unwrap().state, ThreadState::Working);
        assert_eq!(fake.end(&session), Err(down()));
        assert_eq!(fake.end(&session), Ok(()));
        assert_eq!(fake.calls().len(), 11);
    }
}
