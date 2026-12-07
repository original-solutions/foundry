use foundry_proto::state::SessionState;

use super::keys::SessionStep;
use super::owner::{Ctx, Owner, Ran};
use super::scripts::{self, EXIT_NOT_OWNER, EXIT_NOT_READY, EXIT_SENT_ALREADY};
use foundry_proto::factory::Keyboard;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Queued {
    pub n: u32,
    pub line: String,
    pub body: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnRead {
    Written {
        message: String,
        error: Option<String>,
    },
    Pending,
    Never,
}

impl Owner {
    pub fn send(&mut self, n: u32, line: String, body: Option<String>) {
        if self.session.sent.is_some_and(|sent| sent >= u64::from(n)) {
            return;
        }
        if self.queued.as_ref().is_some_and(|queued| queued.n == n) {
            return;
        }
        self.queued = Some(Queued { n, line, body });
        self.rest_dropped();
    }

    pub fn sent(&self) -> Option<u64> {
        self.session.sent
    }

    pub fn send_waiting(&self) -> bool {
        self.queued.is_some()
    }

    pub fn queued(&self) -> Option<&Queued> {
        self.queued.as_ref()
    }

    pub fn last_turn_settled(&self, ctx: &Ctx) -> bool {
        u32::try_from(self.sent().unwrap_or(0))
            .ok()
            .filter(|n| *n >= 1)
            .is_none_or(|n| !matches!(self.turn(ctx, n), TurnRead::Pending))
    }

    pub fn turn(&self, ctx: &Ctx, n: u32) -> TurnRead {
        let dir = ctx.turns_dir(self.plan.session);
        if let Ok(message) = std::fs::read_to_string(dir.join(format!("{n}.txt"))) {
            let error = std::fs::read_to_string(dir.join(format!("{n}.error"))).ok();
            return TurnRead::Written { message, error };
        }
        let past = match self.session.open {
            Some(open) => open.n > u64::from(n) || (open.n == u64::from(n) && open.ended),
            None => false,
        };
        if past {
            TurnRead::Never
        } else {
            TurnRead::Pending
        }
    }

    pub(super) fn send_ready(&self) -> bool {
        self.queued.is_some()
            && !self.recheck
            && self.session.state == SessionState::Idle
            && self.keyboard_allows_send()
    }

    fn keyboard_allows_send(&self) -> bool {
        match (self.session.keyboard, &self.queued) {
            (Keyboard::Factory, _) => true,
            (Keyboard::HandingBack { target }, Some(queued)) => u64::from(queued.n) == target + 1,
            _ => false,
        }
    }

    pub(super) fn sending(&mut self, ctx: &Ctx) {
        if self
            .queued
            .as_ref()
            .zip(self.session.sent)
            .is_some_and(|(queued, sent)| u64::from(queued.n) <= sent)
        {
            self.queued = None;
        }
        if !self.send_ready() {
            return;
        }
        let Some(queued) = self.queued.clone() else {
            return;
        };
        let step = SessionStep::Send(queued.n);
        let exec = scripts::send_exec(
            &self.caller(ctx),
            queued.n,
            self.session.prompts,
            &queued.line,
            queued.body.as_deref(),
        );
        match self.run_keyed(ctx, &step, &exec) {
            Ran::Exited { code: 0, .. } => self.sent_now(ctx, queued.n),
            Ran::Exited {
                code: EXIT_SENT_ALREADY,
                ..
            } => {
                self.sent_now(ctx, queued.n);
                self.recheck = true;
                self.schedule.owe();
            }
            Ran::Exited {
                code: EXIT_NOT_READY,
                ..
            } => {
                self.next_attempt(&step);
                self.recheck = true;
                self.schedule.owe();
            }
            Ran::Exited {
                code: EXIT_NOT_OWNER,
                ..
            } => self.overtaken(),
            Ran::Exited { output, .. } => self.refused(ctx, &step, &output),
            Ran::Waiting => {}
        }
    }

    fn sent_now(&mut self, ctx: &Ctx, n: u32) {
        self.queued = None;
        self.awaiting = Some(self.session.prompts);
        self.write(ctx, |session| session.sent = Some(u64::from(n)));
    }
}
