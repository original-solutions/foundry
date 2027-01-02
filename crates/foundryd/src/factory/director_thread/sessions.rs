use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Duration;

use foundry_proto::director_thread::CouncilAbsent;
use foundry_proto::ids::{MachineId, ProjectId, SessionId, WorkspaceId};
use foundry_proto::settings::CouncilSeat;
use serde::{Deserialize, Serialize};

use super::message::{MessageAsk, MessageRead, Told};
use super::question::{QuestionAsk, QuestionRead, QuestionStart};
use crate::factory::worker::WorkerError;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThreadKind {
    Conversation,
    HandOff,
}

const THREAD: &str = "director";
const CONVERSATION: &str = "conversation";

pub fn thread_folder(data: &Path) -> PathBuf {
    data.join(THREAD)
}

pub fn conversation_folder(data: &Path) -> PathBuf {
    thread_folder(data).join(CONVERSATION)
}

pub fn names_conversation(folder: &str) -> bool {
    folder.ends_with(&format!("-{THREAD}-{CONVERSATION}"))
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

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastMessages {
    pub messages: BTreeMap<SessionId, String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotPlaced {
    pub reason: String,
    pub paused: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuestionPlace {
    On(MachineId),
    Partly {
        machine: MachineId,
        members: Vec<CouncilSeat>,
        missing: Vec<CouncilAbsent>,
    },
    Waits(String),
    Never(String),
}

pub trait ThreadSessions: Send + Sync {
    fn place(&self, kind: ThreadKind) -> Result<MachineId, NotPlaced>;

    fn takes_sight(&self, machine: MachineId) -> bool;

    fn start(&self, machine: MachineId, start: ThreadStart) -> Result<ThreadSession, WorkerError>;

    fn send(
        &self,
        session: &ThreadSession,
        files: Vec<ThreadFile>,
        line: String,
    ) -> Result<(), WorkerError>;

    fn read(&self, session: &ThreadSession) -> Result<ThreadRead, WorkerError>;

    fn end(&self, session: &ThreadSession) -> Result<(), WorkerError>;

    fn last_messages(
        &self,
        machine: MachineId,
        sessions: &[SessionId],
    ) -> Result<LastMessages, WorkerError>;

    fn message(&self, machine: MachineId, ask: &MessageAsk) -> Told;

    fn place_question(&self, project: ProjectId) -> QuestionPlace;

    fn hold_question(&self, machine: Option<MachineId>);

    fn ask_council(
        &self,
        machine: MachineId,
        start: &QuestionStart,
    ) -> Result<QuestionRead, WorkerError>;

    fn council_read(
        &self,
        machine: MachineId,
        ask: &QuestionAsk,
    ) -> Result<QuestionRead, WorkerError>;

    fn council_stop(
        &self,
        machine: MachineId,
        ask: &QuestionAsk,
    ) -> Result<QuestionRead, WorkerError>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThreadCall {
    Place(ThreadKind),
    Start(MachineId, ThreadStart),
    Send(ThreadSession, Vec<ThreadFile>, String),
    Read(ThreadSession),
    End(ThreadSession),
}

#[derive(Debug)]
pub struct FakeThreads {
    machine: MachineId,
    conversation: WorkspaceId,
    state: Mutex<FakeState>,
    met: Condvar,
}

#[derive(Debug, Default)]
struct FakeState {
    told: VecDeque<Told>,
    told_by: BTreeMap<SessionId, VecDeque<Told>>,
    meeting: usize,
    told_to: Vec<(MachineId, MessageAsk)>,
    calls: Vec<ThreadCall>,
    place: VecDeque<Result<MachineId, NotPlaced>>,
    start: VecDeque<Result<ThreadSession, WorkerError>>,
    send: VecDeque<Result<(), WorkerError>>,
    read: VecDeque<Result<ThreadRead, WorkerError>>,
    end: VecDeque<Result<(), WorkerError>>,
    older: BTreeSet<MachineId>,
    asked: Vec<(MachineId, Vec<SessionId>)>,
    said: BTreeMap<MachineId, Result<LastMessages, WorkerError>>,
    question_place: VecDeque<QuestionPlace>,
    council_reads: VecDeque<Result<QuestionRead, WorkerError>>,
    questions: Vec<(MachineId, QuestionStart)>,
    stopped: Vec<QuestionAsk>,
    question_hold: Option<MachineId>,
}

impl Default for FakeThreads {
    fn default() -> Self {
        Self {
            machine: MachineId::random(),
            conversation: WorkspaceId::random(),
            state: Mutex::default(),
            met: Condvar::new(),
        }
    }
}

impl FakeThreads {
    fn lock(&self) -> MutexGuard<'_, FakeState> {
        crate::lock::lock(&self.state)
    }

    fn called(&self, call: ThreadCall) -> MutexGuard<'_, FakeState> {
        let mut state = self.lock();
        state.calls.push(call);
        state
    }

    pub fn calls(&self) -> Vec<ThreadCall> {
        self.lock().calls.clone()
    }

    pub fn on_question_place(&self, place: QuestionPlace) -> &Self {
        self.lock().question_place.push_back(place);
        self
    }

    pub fn on_council(&self, read: Result<QuestionRead, WorkerError>) -> &Self {
        self.lock().council_reads.push_back(read);
        self
    }

    pub fn questions(&self) -> Vec<(MachineId, QuestionStart)> {
        self.lock().questions.clone()
    }

    pub fn stopped(&self) -> Vec<QuestionAsk> {
        self.lock().stopped.clone()
    }

    pub fn question_hold(&self) -> Option<MachineId> {
        self.lock().question_hold
    }

    pub fn on_place(&self, answer: Result<MachineId, NotPlaced>) -> &Self {
        self.lock().place.push_back(answer);
        self
    }

    pub fn on_start(&self, answer: Result<ThreadSession, WorkerError>) -> &Self {
        self.lock().start.push_back(answer);
        self
    }

    pub fn on_send(&self, answer: Result<(), WorkerError>) -> &Self {
        self.lock().send.push_back(answer);
        self
    }

    pub fn on_read(&self, answer: Result<ThreadRead, WorkerError>) -> &Self {
        self.lock().read.push_back(answer);
        self
    }

    pub fn on_end(&self, answer: Result<(), WorkerError>) -> &Self {
        self.lock().end.push_back(answer);
        self
    }

    pub fn says(&self, machine: MachineId, answer: Result<LastMessages, WorkerError>) -> &Self {
        self.lock().said.insert(machine, answer);
        self
    }

    pub fn older(&self, machines: &[MachineId]) -> &Self {
        self.lock().older = machines.iter().copied().collect();
        self
    }

    pub fn on_message(&self, answer: Told) -> &Self {
        self.lock().told.push_back(answer);
        self
    }

    pub fn on_message_to(&self, session: SessionId, answer: Told) -> &Self {
        self.lock()
            .told_by
            .entry(session)
            .or_default()
            .push_back(answer);
        self
    }

    pub fn answers_only_when_asked_together(&self, count: usize) -> &Self {
        self.lock().meeting = count;
        self
    }

    pub fn told_to(&self) -> Vec<(MachineId, MessageAsk)> {
        self.lock().told_to.clone()
    }

    pub fn asked_for_messages(&self) -> Vec<(MachineId, Vec<SessionId>)> {
        self.lock().asked.clone()
    }
}

impl ThreadSessions for FakeThreads {
    fn place(&self, kind: ThreadKind) -> Result<MachineId, NotPlaced> {
        let scripted = self.called(ThreadCall::Place(kind)).place.pop_front();
        scripted.unwrap_or(Ok(self.machine))
    }

    fn takes_sight(&self, machine: MachineId) -> bool {
        !self.lock().older.contains(&machine)
    }

    fn start(&self, machine: MachineId, start: ThreadStart) -> Result<ThreadSession, WorkerError> {
        let kind = start.kind;
        let scripted = self
            .called(ThreadCall::Start(machine, start))
            .start
            .pop_front();
        scripted.unwrap_or_else(|| {
            Ok(ThreadSession {
                kind,
                machine,
                workspace: match kind {
                    ThreadKind::Conversation => self.conversation,
                    ThreadKind::HandOff => WorkspaceId::random(),
                },
                session: SessionId::random(),
            })
        })
    }

    fn send(
        &self,
        session: &ThreadSession,
        files: Vec<ThreadFile>,
        line: String,
    ) -> Result<(), WorkerError> {
        let call = ThreadCall::Send(session.clone(), files, line);
        let scripted = self.called(call).send.pop_front();
        scripted.unwrap_or(Ok(()))
    }

    fn read(&self, session: &ThreadSession) -> Result<ThreadRead, WorkerError> {
        let scripted = self
            .called(ThreadCall::Read(session.clone()))
            .read
            .pop_front();
        scripted.unwrap_or(Ok(ThreadRead {
            state: ThreadState::Working,
            path: None,
            transcript: None,
        }))
    }

    fn end(&self, session: &ThreadSession) -> Result<(), WorkerError> {
        let scripted = self
            .called(ThreadCall::End(session.clone()))
            .end
            .pop_front();
        scripted.unwrap_or(Ok(()))
    }

    fn last_messages(
        &self,
        machine: MachineId,
        sessions: &[SessionId],
    ) -> Result<LastMessages, WorkerError> {
        let mut state = self.lock();
        state.asked.push((machine, sessions.to_vec()));
        state
            .said
            .get(&machine)
            .cloned()
            .unwrap_or(Ok(LastMessages::default()))
    }

    fn message(&self, machine: MachineId, ask: &MessageAsk) -> Told {
        let mut state = self.lock();
        state.told_to.push((machine, ask.clone()));
        if state.meeting > 0 {
            state.meeting -= 1;
            self.met.notify_all();
            let (held, waited) = self
                .met
                .wait_timeout_while(state, Duration::from_secs(10), |state| state.meeting > 0)
                .unwrap();
            if waited.timed_out() {
                return Told::MaybeSent("No other call was made meanwhile.".to_owned());
            }
            state = held;
        }
        let own = state
            .told_by
            .get_mut(&ask.session)
            .and_then(VecDeque::pop_front);
        own.or_else(|| state.told.pop_front()).unwrap_or_else(|| {
            Told::Read(MessageRead::Waiting {
                reason: "The session is working.".to_owned(),
            })
        })
    }

    fn place_question(&self, _: ProjectId) -> QuestionPlace {
        let mut state = self.lock();
        let place = state
            .question_place
            .pop_front()
            .unwrap_or(QuestionPlace::On(self.machine));
        if let QuestionPlace::On(machine) | QuestionPlace::Partly { machine, .. } = place {
            state.question_hold = Some(machine);
        }
        place
    }

    fn hold_question(&self, machine: Option<MachineId>) {
        self.lock().question_hold = machine;
    }

    fn ask_council(
        &self,
        machine: MachineId,
        start: &QuestionStart,
    ) -> Result<QuestionRead, WorkerError> {
        let mut state = self.lock();
        state.questions.push((machine, start.clone()));
        state
            .council_reads
            .pop_front()
            .unwrap_or(Ok(QuestionRead::Running))
    }

    fn council_read(&self, _: MachineId, _: &QuestionAsk) -> Result<QuestionRead, WorkerError> {
        self.lock()
            .council_reads
            .pop_front()
            .unwrap_or(Ok(QuestionRead::Running))
    }

    fn council_stop(&self, _: MachineId, ask: &QuestionAsk) -> Result<QuestionRead, WorkerError> {
        self.lock().stopped.push(ask.clone());
        Ok(QuestionRead::Unknown)
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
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
    fn the_name_claude_code_gives_the_conversations_folder_is_known_for_what_it_is() {
        let named = |folder: &Path| folder.to_str().unwrap().replace(['/', '.'], "-");
        let data = Path::new("/home/x/.local/share/foundry");
        assert_eq!(
            conversation_folder(data),
            data.join("director/conversation")
        );
        assert!(names_conversation(&named(&conversation_folder(data))));
        for other in [
            thread_folder(data).join("hand-off/1"),
            data.join("conversation"),
        ] {
            assert!(!names_conversation(&named(&other)), "{other:?}");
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
