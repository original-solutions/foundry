use foundry_proto::factory::{HostSession, Keyboard, Power, SessionTask};
use foundry_proto::ids::SessionId;
use foundry_proto::state::SessionState;

use super::owner::{Ctx, Detach, Owner, Standing};
use super::schedule::Gate;
use super::scripts::EXIT_NOT_OWNER;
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
const NOT_DETACHED: &str = "the session's terminals could not be detached, so the keyboard stays yours; try Hand back again";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    Unknown(String),
    Refused(String),
}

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

    fn write_or_restore(
        &mut self,
        ctx: &Ctx,
        change: impl FnOnce(&mut HostSession),
    ) -> Result<(), Refusal> {
        let kept: HostSession = self.session.clone();
        if self.write(ctx, change) {
            return Ok(());
        }
        self.session = kept;
        Err(Refusal::Refused(NOT_STORED.to_owned()))
    }

    fn taking_over(&mut self, ctx: &Ctx) -> Result<TakeOver, Refusal> {
        if let Some(refusal) = self.keyboard_refusal() {
            return Err(refusal);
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
        if self.recheck || self.awaiting.is_some() || self.send_ready() {
            return Ok(TakeOver::Waiting);
        }
        self.write_or_restore(ctx, |session| session.keyboard = Keyboard::Person)?;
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
        let running = self.session.power == Power::Running;
        if let Some(reason) = self.detach_refused(ctx.now).filter(|_| running) {
            return Err(not_detached(&reason));
        }
        let target = self.session.sent.unwrap_or(0);
        let (name, attempt) = self.detach_entry(ctx);
        self.write_or_restore(ctx, |session| {
            session.keyboard = Keyboard::HandingBack { target };
            if running {
                session.attempts.insert(name, attempt);
            }
        })?;
        if !running {
            return Ok(());
        }
        match self.detach(ctx) {
            Detach::Running | Detach::Exited(0) => Ok(()),
            Detach::Exited(EXIT_NOT_OWNER) => {
                self.overtaken();
                Ok(())
            }
            Detach::Exited(code) => {
                let reason = format!("the detach exited {code}");
                self.give_back(ctx, &reason);
                Err(not_detached(&reason))
            }
            Detach::Failed(reason) => {
                self.give_back(ctx, &reason);
                Err(not_detached(&reason))
            }
        }
    }

    pub(super) fn follow_detach(&mut self, ctx: &Ctx) {
        let reason = match self.read_detach(ctx) {
            None | Some(Detach::Running | Detach::Exited(0)) => return,
            Some(Detach::Exited(EXIT_NOT_OWNER)) => {
                self.overtaken();
                return;
            }
            Some(Detach::Exited(code)) => format!("the detach exited {code}"),
            Some(Detach::Failed(reason)) => reason,
        };
        self.give_back(ctx, &reason);
    }

    fn give_back(&mut self, ctx: &Ctx, reason: &str) {
        tracing::warn!(
            "relay: the terminals of session {} could not be detached, so the keyboard is the person's again: {reason}",
            self.plan.session
        );
        self.write(ctx, |session| session.keyboard = Keyboard::Person);
    }
}

fn not_detached(reason: &str) -> Refusal {
    Refusal::Refused(format!("{NOT_DETACHED} ({reason})"))
}
