use foundry_proto::factory::{HostSession, Keyboard, Power, SessionTask};
use foundry_proto::ids::SessionId;
use foundry_proto::state::SessionState;

use super::ending::Refusal;
use super::keys::SessionStep;
use super::owner::{Ctx, Owner, Ran, Standing};
use super::schedule::Gate;
use super::scripts::{self, EXIT_NOT_OWNER};
use super::{Relay, lock};

#[cfg(test)]
mod tests;

const NOT_SIGNED_IN: &str = "Vims is not signed in on this machine";
const NOT_HERE: &str = "the session is not running on this machine";
const SETTLING: &str = "the session is still settling; try again";
const NOT_STORED: &str = "the session could not be stored on this machine; try again";
const MANUAL: &str = "a manual session's keyboard is always the person's";
const AT_REST: &str = "the build is at rest for its gate, so the factory keeps its keyboard";
const ENDED: &str = "the session has ended";
const HANDING_BACK: &str = "the keyboard is being handed back";
const FACTORY_HOLDS: &str = "the factory holds the keyboard";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TakeOver {
    Taken,
    Waiting,
}

impl Relay {
    pub fn take_over(&self, session: SessionId) -> Result<TakeOver, Refusal> {
        self.keyboard_of(session, Owner::taking_over)
    }

    pub fn hand_back(&self, session: SessionId) -> Result<(), Refusal> {
        self.keyboard_of(session, Owner::handing_back)
    }

    fn keyboard_of<R>(
        &self,
        session: SessionId,
        act: impl FnOnce(&mut Owner, &Ctx) -> Result<R, Refusal>,
    ) -> Result<R, Refusal> {
        if lock(&self.owners).get(&session).is_none() {
            let record = lock(&self.store).newest_host_session(session);
            let record = record.map_err(|error| Refusal::Refused(error.to_string()))?;
            return Err(match record {
                Some(_) => Refusal::Refused(NOT_HERE.to_owned()),
                None => Refusal::Unknown("no such session".to_owned()),
            });
        }
        self.with(session, act)
            .ok_or_else(|| Refusal::Refused(NOT_SIGNED_IN.to_owned()))?
    }
}

impl Owner {
    fn keyboard_refusal(&self) -> Option<Refusal> {
        if !matches!(self.plan().task, SessionTask::Factory { .. }) {
            return Some(Refusal::Refused(MANUAL.to_owned()));
        }
        if self.standing() != Standing::Owned {
            return Some(Refusal::Refused(SETTLING.to_owned()));
        }
        None
    }

    fn write_keyboard_or_restore(&mut self, ctx: &Ctx, keyboard: Keyboard) -> Result<(), Refusal> {
        let kept: HostSession = self.session.clone();
        if self.write(ctx, |session| session.keyboard = keyboard) {
            return Ok(());
        }
        self.session = kept;
        Err(Refusal::Refused(NOT_STORED.to_owned()))
    }

    fn taking_over(&mut self, ctx: &Ctx) -> Result<TakeOver, Refusal> {
        if !matches!(self.plan().task, SessionTask::Factory { .. }) {
            return Err(Refusal::Refused(MANUAL.to_owned()));
        }
        match self.session.keyboard {
            Keyboard::Person => return Ok(TakeOver::Taken),
            Keyboard::HandingBack { .. } => {
                return Err(Refusal::Refused(HANDING_BACK.to_owned()));
            }
            Keyboard::Factory => {}
        }
        if self.gate() != Gate::Building || self.facts().halted {
            return Err(Refusal::Refused(AT_REST.to_owned()));
        }
        if matches!(
            self.session.state,
            SessionState::Finished | SessionState::Failed
        ) {
            return Err(Refusal::Refused(ENDED.to_owned()));
        }
        if self.standing() != Standing::Owned {
            return Err(Refusal::Refused(SETTLING.to_owned()));
        }
        if self.recheck || self.awaiting.is_some() || self.send_ready() {
            return Ok(TakeOver::Waiting);
        }
        self.write_keyboard_or_restore(ctx, Keyboard::Person)?;
        Ok(TakeOver::Taken)
    }

    fn handing_back(&mut self, ctx: &Ctx) -> Result<(), Refusal> {
        if let Some(refusal) = self.keyboard_refusal() {
            return Err(refusal);
        }
        match self.session.keyboard {
            Keyboard::Factory => return Err(Refusal::Refused(FACTORY_HOLDS.to_owned())),
            Keyboard::HandingBack { .. } => return Ok(()),
            Keyboard::Person => {}
        }
        let target = self.session.sent.unwrap_or(0);
        self.write_keyboard_or_restore(ctx, Keyboard::HandingBack { target })?;
        if self.session.power == Power::Running {
            self.detach_clients(ctx);
        }
        Ok(())
    }

    fn detach_clients(&mut self, ctx: &Ctx) {
        let step = SessionStep::Fence {
            generation: self.plan.generation,
            machine: ctx.me,
        };
        self.next_attempt(&step);
        match self.run_keyed(ctx, &step, &scripts::fence_exec(&self.caller(ctx))) {
            Ran::Exited { code: 0, .. } => {}
            Ran::Exited {
                code: EXIT_NOT_OWNER,
                ..
            } => self.overtaken(),
            Ran::Waiting => {}
            Ran::Exited { .. } => {
                tracing::warn!(
                    "relay: the clients of session {} could not be detached; its terminals reattach read-only on their next check",
                    self.plan.session
                );
            }
        }
    }
}
