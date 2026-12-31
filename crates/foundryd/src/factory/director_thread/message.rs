use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use foundry_proto::director_thread::{
    DirectorAct, DirectorAction, DirectorActionState, DirectorReply,
};
use foundry_proto::ids::{MachineId, SessionId, TerminalId};
use foundry_proto::settings::{SharedSettings, Stamp};
use serde::{Deserialize, Serialize};

use super::acts::{self, PAUSED, Results};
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
                self.reason = reason;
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
            Told::Read(MessageRead::Answered { text }) => return Step::Done(Some(text)),
            Told::Read(MessageRead::Refused { reason }) | Told::Refused(reason) => {
                return Step::Refused(reason);
            }
            Told::Read(MessageRead::Unsure { reason }) => return Step::Unknown(reason),
            Told::Read(MessageRead::Unknown) => return Step::Unknown(NEWER_ANSWER.to_owned()),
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
        if self.maybe {
            Step::Unknown(format!(
                "It is not known whether the message was sent. {}",
                self.reason
            ))
        } else {
            Step::Refused(format!("{stopped} {}", self.reason).trim().to_owned())
        }
    }
}

pub(super) struct Telling {
    me: MachineId,
    store: Arc<Mutex<Store>>,
    hide: Hide,
    wall: WallClock,
    waits: HashMap<(Stamp, u32), Wait>,
    quiet: Option<(u64, i64)>,
}

impl Telling {
    pub(super) fn new(
        me: MachineId,
        store: Arc<Mutex<Store>>,
        hide: Hide,
        wall: WallClock,
    ) -> Self {
        Self {
            me,
            store,
            hide,
            wall,
            waits: HashMap::new(),
            quiet: None,
        }
    }

    pub(super) fn stop(&mut self) {
        self.quiet = None;
        self.waits.clear();
    }

    pub(super) fn turn(&mut self, threads: &dyn ThreadSessions) -> Result<(), DirectorThreadError> {
        let revision = self.lock().thread_revision()?;
        if self.quiet == Some(revision) {
            return Ok(());
        }
        let (thread, actions, settings) = {
            let store = self.lock();
            (
                store.director_thread()?,
                store.director_actions()?,
                store.settings()?,
            )
        };
        let mut results = Results::of(actions);
        let mut earlier = false;
        let mut waits = false;
        for reply in &replies_in_order(thread) {
            for (index, act) in (0..).zip(&reply.actions) {
                if results.state(reply, index).ended() {
                    continue;
                }
                let begun = results.held(reply, index).cloned();
                if !matches!(act, DirectorAct::Message { .. }) {
                    earlier = true;
                    continue;
                }
                if earlier && begun.is_none() {
                    waits = true;
                    continue;
                }
                let action = self.tell(threads, &settings, reply, index, act, begun, &results)?;
                waits |= !action.state.ended();
                results.hold(action);
            }
        }
        if !waits && !earlier {
            self.quiet = Some(revision);
        }
        Ok(())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "one action with everything that decides it"
    )]
    fn tell(
        &mut self,
        threads: &dyn ThreadSessions,
        settings: &SharedSettings,
        reply: &DirectorReply,
        index: u32,
        act: &DirectorAct,
        begun: Option<DirectorAction>,
        results: &Results,
    ) -> Result<DirectorAction, DirectorThreadError> {
        let DirectorAct::Message {
            session,
            text,
            answer,
        } = act
        else {
            unreachable!("only a message is told");
        };
        let place = (reply.place, index);
        let now = (self.wall)();
        let fresh = begun.is_none();
        let action = match begun {
            Some(begun) => begun,
            None => {
                let action = DirectorAction {
                    message: reply.message,
                    reply: reply.place,
                    index,
                    at: format_ts(now),
                    act: act.clone(),
                    before: None,
                    answer: None,
                    state: DirectorActionState::Asked,
                };
                let refusal = acts::refusal(settings, reply, results).map(str::to_owned);
                if let Some(reason) = refusal {
                    return self.end(action, Step::Refused(reason));
                }
                action
            }
        };
        let machine = match self.owner(*session)? {
            Ok(machine) => machine,
            Err(reason) if fresh => return self.end(action, Step::Refused(reason.to_owned())),
            Err(reason) => return self.end(action, Step::Unknown(reason.to_owned())),
        };
        if fresh {
            acts::write(&self.store, self.me, action.clone())?;
            self.waits.insert(place, Wait::fresh());
        }
        let waited = Duration::from_millis(now.saturating_sub(parse_ts(&action.at).unwrap_or(now)));
        let stopped = if waited >= DELIVER_WITHIN {
            Some("The message was dropped after it waited 30 minutes.")
        } else if settings.director.paused {
            Some(PAUSED)
        } else {
            None
        };
        let told = threads.message(
            machine,
            &MessageAsk {
                key: key(&reply.place, index),
                session: *session,
                text: text.clone(),
                answer: *answer,
                send: stopped.is_none(),
            },
        );
        let wait = self.waits.entry(place).or_insert_with(Wait::taken_over);
        match wait.step(told, *answer, stopped, waited) {
            Step::Wait => Ok(action),
            step => {
                let ended = self.end(action, step)?;
                self.waits.remove(&place);
                Ok(ended)
            }
        }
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
            answer: answer.map(|text| (self.hide)(&text)),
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
