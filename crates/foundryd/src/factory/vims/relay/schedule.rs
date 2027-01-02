use std::time::Duration;

use foundry_proto::factory::{Keyboard, Power};
use foundry_proto::state::SessionState;

use crate::factory::vims::cli::LIMIT;
use crate::sessions::STUCK_AFTER;

pub const READ_EVERY: Duration = Duration::from_secs(2);
pub const FIRST_PROMPT_READS: Duration = Duration::from_secs(120);
pub const UNREADABLE_AFTER: Duration = Duration::from_secs(600);
pub const UNWATCHED_AFTER: Duration = Duration::from_secs(2 * LIMIT.as_secs());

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
    owed: Option<Duration>,
    previous_power: Option<Power>,
    previous_handing_back: bool,
    first_prompt_start: Option<Duration>,
    attempts: u64,
    end_began_at: Option<u64>,
    unreadable: bool,
    quiet: Stopwatch,
    unreadable_for: Stopwatch,
    last_pane: Option<Option<u64>>,
    failure_pending: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Stopwatch {
    total: Duration,
    last: Option<Duration>,
}

impl Stopwatch {
    fn tick(&mut self, counting: bool, now: Duration) {
        if !counting {
            self.last = None;
            return;
        }
        if let Some(before) = self.last {
            let step = now.saturating_sub(before);
            if step <= UNWATCHED_AFTER {
                self.total += step;
            }
        }
        self.last = Some(now);
    }

    fn restart(&mut self, now: Duration) {
        self.total = Duration::ZERO;
        self.last = Some(now);
    }
}

impl Schedule {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn owe(&mut self) {
        self.owed = Some(self.unreadable_for.total);
    }

    pub fn read(&mut self, now: Duration, read: Outcome) {
        self.attempts += 1;
        match read {
            Outcome::Heard { lines, pane } => {
                self.owed = None;
                self.unreadable = false;
                self.unreadable_for.restart(now);
                if lines || self.last_pane != Some(pane) {
                    self.quiet.restart(now);
                }
                self.last_pane = Some(pane);
                self.failure_pending = pane.is_none();
            }
            Outcome::Unreadable => self.unreadable = true,
        }
    }

    pub fn heard(&self) -> bool {
        self.attempts > 0 && !self.unreadable && self.owed.is_none()
    }

    pub fn unconfirmed(&self, now: Duration) -> bool {
        self.first_prompt_start
            .is_some_and(|start| now.saturating_sub(start) >= FIRST_PROMPT_READS)
    }

    pub fn next(&mut self, now: Duration, facts: &Facts) -> Action {
        self.bookkeep(now, facts);
        if facts.power != Power::Running {
            self.quiet.tick(false, now);
            self.unreadable_for.tick(false, now);
        }
        match facts.power {
            Power::Stopped | Power::Unknown => Action::Nothing,
            Power::Paused | Power::Asleep => Self::sleeping(facts),
            Power::Running => self.running(now, facts),
        }
    }

    fn bookkeep(&mut self, now: Duration, facts: &Facts) {
        if self.previous_power.is_some_and(|p| p != Power::Running) && facts.power == Power::Running
        {
            self.owe();
        }
        self.previous_power = Some(facts.power);

        let handing_back = matches!(facts.keyboard, Keyboard::HandingBack { .. });
        if handing_back && !self.previous_handing_back && facts.terminals == 0 {
            self.owe();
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
    }

    fn sleeping(facts: &Facts) -> Action {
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
        let first_prompt = facts.first_prompt && !self.unconfirmed(now);
        let owed = self
            .owed
            .is_some_and(|start| self.unreadable_for.total < start + UNREADABLE_AFTER);
        matches!(facts.state, SessionState::Starting | SessionState::Working)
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
        let reading = !end_capture && (end_read || self.wants_read(now, facts));
        self.quiet
            .tick(!self.unreadable && state == SessionState::Working, now);
        self.unreadable_for.tick(self.unreadable && reading, now);
        if state.is_ended() {
            self.failure_pending = false;
        } else if self.failure_pending {
            return Action::Failed;
        }
        if self.unreadable_for.total >= UNREADABLE_AFTER
            && !matches!(
                state,
                SessionState::Stuck | SessionState::Failed | SessionState::Finished
            )
        {
            return Action::Stuck;
        }
        if state == SessionState::Working && self.quiet.total >= STUCK_AFTER {
            return Action::Stuck;
        }
        if end_capture {
            Action::Capture
        } else if reading {
            Action::Read
        } else {
            Action::Nothing
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;
