use std::collections::{HashMap, HashSet};
use std::panic::resume_unwind;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use foundry_proto::director_thread::{
    DirectorAct, DirectorAction, DirectorActionState, DirectorReply,
};
use foundry_proto::ids::{MachineId, SessionId, TerminalId};
use foundry_proto::settings::{SharedSettings, Stamp};
use serde::{Deserialize, Serialize};

use super::acts::{self, PAUSED, Results};
use super::conversation::Part;
use super::sessions::ThreadSessions;
use super::{DirectorThreadError, replies_in_order};
use crate::factory::ledger::{Hide, WallClock, format_ts, parse_ts};
use crate::lock::lock;
use crate::store::{Store, StoreError};

pub const MARK: &str = "From the Director, for a person's message";
pub const MESSAGE_LIMIT: usize = 4_000;
pub const DELIVER_WITHIN: Duration = Duration::from_secs(30 * 60);
pub const ANSWER_WITHIN: Duration = Duration::from_secs(24 * 60 * 60);

pub const SETUP_TERMINAL: &str =
    "That is a setup terminal. A message reaches only an agent session.";
pub const PLAIN_SHELL: &str = "That is a plain shell. A message reaches only an agent session.";
const NO_SESSION: &str = "Foundry knows no session with that id.";
const NEWER_ANSWER: &str = "The session's machine gave an answer this build does not know, so the message may have been sent.";
const DROPPED: &str = "The message was dropped before it was sent.";
const NO_ANSWER: &str = "The message was sent, but the session gave no answer in 24 hours.";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageAsk {
    pub key: String,
    pub session: SessionId,
    pub text: String,
    #[serde(default)]
    pub answer: bool,
    #[serde(default)]
    pub send: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum MessageRead {
    Waiting {
        reason: String,
    },
    Typed,
    Sent,
    Answered {
        text: String,
    },
    Refused {
        reason: String,
    },
    Unsure {
        reason: String,
    },
    Dropped,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Told {
    Read(MessageRead),
    NotSent(String),
    MaybeSent(String),
    Refused(String),
}

pub fn key(reply: &Stamp, index: u32) -> String {
    format!("{}-{}-{index}", reply.by, reply.seq)
}

fn place(action: &DirectorAction) -> (Stamp, u32) {
    (action.reply, action.index)
}

pub fn marked(text: &str) -> String {
    format!("{MARK}\n\n{text}")
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Wait {
    maybe: bool,
    sent: bool,
    reason: String,
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Wait,
    Done(Option<String>),
    Refused(String),
    Unknown(String),
}

impl Wait {
    fn fresh() -> Self {
        Self {
            maybe: false,
            sent: false,
            reason: String::new(),
        }
    }

    fn taken_over() -> Self {
        Self {
            maybe: true,
            ..Self::fresh()
        }
    }

    fn step(&mut self, told: Told, answer: bool, stopped: Option<&str>, waited: Duration) -> Step {
        match told {
            Told::Read(MessageRead::Waiting { reason }) => {
                (self.maybe, self.sent) = (false, false);
                if !reason.is_empty() {
                    self.reason = reason;
                }
            }
            Told::Read(MessageRead::Typed) => {
                self.maybe = true;
                return Step::Wait;
            }
            Told::Read(MessageRead::Sent) => {
                self.sent = true;
                if !answer {
                    return Step::Done(None);
                }
            }
            Told::Read(MessageRead::Answered { text }) => {
                self.sent = true;
                return Step::Done(Some(text));
            }
            Told::Read(MessageRead::Dropped) => return Step::Refused(DROPPED.to_owned()),
            Told::Read(MessageRead::Refused { reason }) | Told::Refused(reason) => {
                self.reason = reason;
                return if self.sent {
                    Step::Unknown(format!(
                        "The message was sent, but its answer was lost. {}",
                        self.reason
                    ))
                } else if self.maybe {
                    self.doubt()
                } else {
                    Step::Refused(self.reason.clone())
                };
            }
            Told::Read(MessageRead::Unsure { reason }) => {
                self.maybe = true;
                return Step::Unknown(reason);
            }
            Told::Read(MessageRead::Unknown) => {
                self.maybe = true;
                return Step::Unknown(NEWER_ANSWER.to_owned());
            }
            Told::NotSent(reason) => self.reason = reason,
            Told::MaybeSent(reason) => {
                self.maybe = true;
                self.reason = reason;
            }
        }
        if self.sent {
            return if waited >= ANSWER_WITHIN {
                Step::Unknown(NO_ANSWER.to_owned())
            } else {
                Step::Wait
            };
        }
        let Some(stopped) = stopped else {
            return Step::Wait;
        };
        if !self.maybe {
            Step::Refused(format!("{stopped} {}", self.reason).trim().to_owned())
        } else if answer && waited < ANSWER_WITHIN {
            Step::Wait
        } else {
            self.doubt()
        }
    }

    fn doubt(&self) -> Step {
        Step::Unknown(format!(
            "It is not known whether the message was sent. {}",
            self.reason
        ))
    }
}

struct Due {
    action: DirectorAction,
    answer: bool,
    stopped: Option<&'static str>,
    waited: Duration,
    machine: MachineId,
    ask: MessageAsk,
}

fn told_together(threads: &dyn ThreadSessions, due: &[Due]) -> Vec<Told> {
    let mut sessions: HashMap<SessionId, Vec<usize>> = HashMap::new();
    for (at, due) in due.iter().enumerate() {
        sessions.entry(due.ask.session).or_default().push(at);
    }
    let one_by_one = |places: Vec<usize>| {
        let mut unheard = None;
        let told = |at: usize| {
            let Due { machine, ask, .. } = &due[at];
            let told = unheard
                .clone()
                .map_or_else(|| threads.message(*machine, ask), Told::NotSent);
            if let Told::MaybeSent(reason) = &told {
                unheard = Some(reason.clone());
            }
            (at, told)
        };
        places.into_iter().map(told).collect::<Vec<_>>()
    };
    let mut heard: Vec<(usize, Told)> = std::thread::scope(|scope| {
        let asked: Vec<_> = sessions
            .into_values()
            .map(|places| scope.spawn(|| one_by_one(places)))
            .collect();
        asked
            .into_iter()
            .flat_map(|asked| asked.join().unwrap_or_else(|panic| resume_unwind(panic)))
            .collect()
    });
    heard.sort_by_key(|(at, _)| *at);
    heard.into_iter().map(|(_, told)| told).collect()
}

pub struct Telling {
    me: MachineId,
    store: Arc<Mutex<Store>>,
    hide: Hide,
    wall: WallClock,
    waits: HashMap<(Stamp, u32), Wait>,
    open: Vec<DirectorAction>,
    read: Option<(u64, i64)>,
}

impl Part for Telling {
    fn tick(&mut self, threads: &dyn ThreadSessions) {
        if let Err(error) = self.turn(threads) {
            tracing::warn!("the Director's messages wait: {error}");
        }
    }

    fn stop(&mut self, _: &dyn ThreadSessions) {
        self.read = None;
        self.open.clear();
        self.waits.clear();
    }
}

impl Telling {
    pub fn new(me: MachineId, store: Arc<Mutex<Store>>, hide: Hide, wall: WallClock) -> Self {
        Self {
            me,
            store,
            hide,
            wall,
            waits: HashMap::new(),
            open: Vec::new(),
            read: None,
        }
    }

    pub fn turn(&mut self, threads: &dyn ThreadSessions) -> Result<(), DirectorThreadError> {
        let revision = self.lock().thread_revision()?;
        if self.read.take() != Some(revision) {
            self.open = self.read_open()?;
            let open: HashSet<_> = self.open.iter().map(place).collect();
            self.waits.retain(|place, _| open.contains(place));
        }
        if self.open.is_empty() {
            self.read = Some(revision);
            return Ok(());
        }
        let paused = self.lock().settings()?.director.paused;
        let mut due = Vec::new();
        for action in std::mem::take(&mut self.open) {
            due.extend(self.due(action, paused)?);
        }
        let told = told_together(threads, &due);
        let mut failed = None;
        for (due, told) in due.into_iter().zip(told) {
            let place = place(&due.action);
            let wait = self.waits.entry(place).or_insert_with(Wait::taken_over);
            match wait.step(told, due.answer, due.stopped, due.waited) {
                Step::Wait => self.open.push(due.action),
                step => match self.end(due.action, step) {
                    Ok(_) => {
                        self.waits.remove(&place);
                    }
                    Err(error) => failed = failed.or(Some(error)),
                },
            }
        }
        if let Some(error) = failed {
            return Err(error);
        }
        self.read = Some(revision);
        Ok(())
    }

    fn read_open(&mut self) -> Result<Vec<DirectorAction>, DirectorThreadError> {
        let (thread, actions, settings) = {
            let store = self.lock();
            (
                store.director_thread()?,
                store.director_actions()?,
                store.settings()?,
            )
        };
        let replies = replies_in_order(thread);
        let mut results = Results::of(actions).among(&replies);
        let mut open = Vec::new();
        let mut earlier = false;
        for reply in &replies {
            for (index, act) in (0..).zip(&reply.actions) {
                if results.state(reply, index).ended() {
                    continue;
                }
                let DirectorAct::Message { session, .. } = act else {
                    earlier |= match act {
                        DirectorAct::QueueNote { .. } => results.held(reply, index).is_none(),
                        DirectorAct::Council { .. } => false,
                        _ => true,
                    };
                    continue;
                };
                let action = match results.held(reply, index).cloned() {
                    Some(begun) => begun,
                    None if earlier => continue,
                    None => {
                        let asked = self.begin(&settings, reply, index, act, *session, &results)?;
                        results.hold(asked.clone());
                        asked
                    }
                };
                if !action.state.ended() {
                    open.push(action);
                }
            }
        }
        Ok(open)
    }

    fn begin(
        &mut self,
        settings: &SharedSettings,
        reply: &DirectorReply,
        index: u32,
        act: &DirectorAct,
        session: SessionId,
        results: &Results,
    ) -> Result<DirectorAction, DirectorThreadError> {
        let action = DirectorAction {
            message: reply.message,
            reply: reply.place,
            index,
            at: format_ts((self.wall)()),
            act: act.clone(),
            before: None,
            releases: Vec::new(),
            result: None,
            state: DirectorActionState::Asked,
            council: None,
        };
        let refusal = match acts::refusal(settings, reply, act, results) {
            Some(reason) => Some(reason),
            None => self.owner(session)?.err(),
        };
        if let Some(reason) = refusal {
            return self.end(action, Step::Refused(reason.to_owned()));
        }
        acts::write(&self.store, self.me, action.clone())?;
        self.waits.insert(place(&action), Wait::fresh());
        Ok(action)
    }

    fn due(
        &self,
        action: DirectorAction,
        paused: bool,
    ) -> Result<Option<Due>, DirectorThreadError> {
        let DirectorAct::Message {
            session,
            text,
            answer,
        } = action.act.clone()
        else {
            return Ok(None);
        };
        let machine = match self.owner(session)? {
            Ok(machine) => machine,
            Err(reason) => {
                self.end(action, Step::Unknown(reason.to_owned()))?;
                return Ok(None);
            }
        };
        let now = (self.wall)();
        let waited = Duration::from_millis(now.saturating_sub(parse_ts(&action.at).unwrap_or(now)));
        let stopped = if waited >= DELIVER_WITHIN {
            Some("The message was dropped after it waited 30 minutes.")
        } else if paused {
            Some(PAUSED)
        } else {
            None
        };
        Ok(Some(Due {
            answer,
            stopped,
            waited,
            machine,
            ask: MessageAsk {
                key: key(&action.reply, action.index),
                session,
                text,
                answer,
                send: stopped.is_none(),
            },
            action,
        }))
    }

    fn end(
        &self,
        action: DirectorAction,
        step: Step,
    ) -> Result<DirectorAction, DirectorThreadError> {
        let (state, answer) = match step {
            Step::Done(answer) => (DirectorActionState::Done, answer),
            Step::Refused(reason) => (acts::refused(&(self.hide)(&reason)), None),
            Step::Unknown(reason) => (acts::unknown(&(self.hide)(&reason)), None),
            Step::Wait => (DirectorActionState::Asked, None),
        };
        let ended = DirectorAction {
            state,
            result: answer.map(|text| (self.hide)(&text)),
            ..action
        };
        acts::write(&self.store, self.me, ended.clone())?;
        Ok(ended)
    }

    fn owner(&self, session: SessionId) -> Result<Result<MachineId, &'static str>, StoreError> {
        let store = self.lock();
        if let Some(held) = store.session(session)? {
            return Ok(Ok(held.owner));
        }
        let Some(terminal) = store.terminal(TerminalId(session.0))? else {
            return Ok(Err(NO_SESSION));
        };
        let workspace = store.workspace(terminal.body.workspace)?;
        let setup = workspace.is_some_and(|held| held.body.setup == Some(terminal.body.id));
        Ok(Err(if setup { SETUP_TERMINAL } else { PLAIN_SHELL }))
    }

    fn lock(&self) -> MutexGuard<'_, Store> {
        lock(&self.store)
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
#[path = "message_tests.rs"]
mod tests;
