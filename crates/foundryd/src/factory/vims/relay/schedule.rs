use std::time::Duration;

use foundry_proto::factory::{Keyboard, Power};
use foundry_proto::state::SessionState;

use crate::sessions::STUCK_AFTER;

pub const READ_EVERY: Duration = Duration::from_secs(2);
pub const FIRST_PROMPT_READS: Duration = Duration::from_secs(120);
pub const UNREADABLE_AFTER: Duration = Duration::from_secs(600);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Read,
    Wake,
    Capture,
    Nothing,
    Stuck,
    Failed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Gate {
    #[default]
    Building,
    Waiting,
    Paused,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Need {
    #[default]
    None,
    Exec,
    End {
        captured: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Facts {
    pub state: SessionState,
    pub power: Power,
    pub terminals: usize,
    pub background: bool,
    pub send: bool,
    pub first_prompt: bool,
    pub keyboard: Keyboard,
    pub gate: Gate,
    pub halted: bool,
    pub need: Need,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Heard { lines: bool, pane: Option<u64> },
    Unreadable,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Schedule {
    owed: bool,
    previous_power: Option<Power>,
    previous_handing_back: bool,
    first_prompt_start: Option<Duration>,
    attempts: u64,
    end_began_at: Option<u64>,
    unreadable: bool,
    quiet: Duration,
    quiet_last: Option<Duration>,
    unreadable_for: Duration,
    unreadable_last: Option<Duration>,
    last_pane: Option<Option<u64>>,
    failure_pending: bool,
}

fn count(total: &mut Duration, last: &mut Option<Duration>, counting: bool, now: Duration) {
    if counting {
        if let Some(before) = *last {
            *total += now.saturating_sub(before);
        }
        *last = Some(now);
    } else {
        *last = None;
    }
}

impl Schedule {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn owe(&mut self) {
        self.owed = true;
    }

    pub fn read(&mut self, now: Duration, read: Outcome) {
        self.attempts += 1;
        match read {
            Outcome::Heard { lines, pane } => {
                self.owed = false;
                self.unreadable = false;
                self.unreadable_for = Duration::ZERO;
                self.unreadable_last = None;
                if lines || self.last_pane != Some(pane) {
                    self.quiet = Duration::ZERO;
                    self.quiet_last = Some(now);
                }
                self.last_pane = Some(pane);
                self.failure_pending = pane.is_none();
            }
            Outcome::Unreadable => self.unreadable = true,
        }
    }

    pub fn unconfirmed(&self, now: Duration) -> bool {
        self.first_prompt_start
            .is_some_and(|start| now.saturating_sub(start) >= FIRST_PROMPT_READS)
    }

    pub fn next(&mut self, now: Duration, facts: &Facts) -> Action {
        self.bookkeep(now, facts);
        match facts.power {
            Power::Stopped | Power::Unknown => Action::Nothing,
            Power::Paused | Power::Asleep => self.sleeping(facts),
            Power::Running => self.running(now, facts),
        }
    }

    fn bookkeep(&mut self, now: Duration, facts: &Facts) {
        if self.previous_power.is_some_and(|p| p != Power::Running) && facts.power == Power::Running
        {
            self.owed = true;
        }
        self.previous_power = Some(facts.power);

        let handing_back = matches!(facts.keyboard, Keyboard::HandingBack { .. });
        if handing_back && !self.previous_handing_back && facts.terminals == 0 {
            self.owed = true;
        }
        self.previous_handing_back = handing_back;

        if facts.first_prompt {
            self.first_prompt_start.get_or_insert(now);
        } else {
            self.first_prompt_start = None;
        }

        if matches!(facts.need, Need::End { .. }) {
            self.end_began_at.get_or_insert(self.attempts);
        } else {
            self.end_began_at = None;
        }

        let running = facts.power == Power::Running;
        count(
            &mut self.quiet,
            &mut self.quiet_last,
            running && !self.unreadable,
            now,
        );
    }

    fn sleeping(&mut self, facts: &Facts) -> Action {
        self.unreadable_last = None;
        let idle = facts.state == SessionState::Idle;
        let at_rest = facts.gate == Gate::Paused
            || (facts.gate == Gate::Waiting && facts.power == Power::Asleep && idle);
        if at_rest || facts.halted {
            return Action::Nothing;
        }
        let working = matches!(facts.state, SessionState::Starting | SessionState::Working);
        let wanted = facts.need != Need::None
            || facts.terminals > 0
            || facts.send
            || (facts.power == Power::Asleep && working);
        if wanted {
            Action::Wake
        } else {
            Action::Nothing
        }
    }

    fn wants_read(&self, now: Duration, facts: &Facts) -> bool {
        let state = facts.state;
        if matches!(facts.need, Need::End { .. }) && self.end_began_at == Some(self.attempts) {
            return true;
        }
        let first_prompt = facts.first_prompt && !self.unconfirmed(now);
        let owed = self.owed && self.unreadable_for < UNREADABLE_AFTER;
        matches!(state, SessionState::Starting | SessionState::Working)
            || facts.terminals > 0
            || facts.background
            || facts.send
            || first_prompt
            || owed
    }

    fn running(&mut self, now: Duration, facts: &Facts) -> Action {
        let state = facts.state;
        let ending = matches!(facts.need, Need::End { .. });
        let end_read = ending && self.end_began_at == Some(self.attempts);
        let end_capture = ending && !end_read && facts.need == (Need::End { captured: false });
        let reading = self.wants_read(now, facts) && !end_capture;
        count(
            &mut self.unreadable_for,
            &mut self.unreadable_last,
            self.unreadable && reading,
            now,
        );
        if state == SessionState::Finished {
            self.failure_pending = false;
        }
        if state == SessionState::Failed {
            self.failure_pending = false;
        } else if self.failure_pending {
            return Action::Failed;
        }
        if self.unreadable_for >= UNREADABLE_AFTER
            && !matches!(
                state,
                SessionState::Stuck | SessionState::Failed | SessionState::Finished
            )
        {
            return Action::Stuck;
        }
        if state == SessionState::Working && self.quiet >= STUCK_AFTER {
            return Action::Stuck;
        }
        if end_read {
            return Action::Read;
        }
        if end_capture {
            return Action::Capture;
        }
        if self.wants_read(now, facts) {
            Action::Read
        } else {
            Action::Nothing
        }
    }
}

#[cfg(test)]
mod tests;
