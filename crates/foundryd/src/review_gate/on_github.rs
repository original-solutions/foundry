use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use super::posted::{Failure, PullRequest, direct};
use super::round::as_program_prints;
use super::run::Reviewed;
use super::state::Past;
use crate::clock::Clock;
use crate::factory::github::gh::Budgets;
use crate::factory::github::{Gh, GhCli, Hider, Poster, TrackerError};
use crate::home;
use crate::secrets;
use crate::workspaces::built_in::{Ask, Before, BuiltInSteps, NotDone, Refused};

const GH: &str = "gh";

struct Within<'a> {
    gh: &'a GhCli,
    clock: Arc<dyn Clock>,
    within: Duration,
    until: Duration,
}

impl Gh for Within<'_> {
    fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
        if self.clock.now() >= self.until {
            return Err(TrackerError::Timeout {
                command: GH.to_owned(),
                seconds: self.within.as_secs(),
            });
        }
        self.gh.gh(args)
    }
}

pub struct OnGitHub {
    gh: PathBuf,
    hider: Hider,
}

impl OnGitHub {
    pub fn new(gh: PathBuf, hider: Hider) -> Self {
        OnGitHub { gh, hider }
    }

    pub fn of_this_machine() -> Self {
        let hider = secrets::hiding_once_open(|| {
            let home = home::for_command("review-round")?;
            secrets::for_this_machine(&home).ok()
        });
        OnGitHub::new(PathBuf::from(GH), hider)
    }

    fn with<T>(
        &self,
        ask: &Ask<'_>,
        call: impl FnOnce(&PullRequest<'_, Within<'_>>) -> Result<T, Failure>,
    ) -> Result<T, NotDone> {
        let poster = Poster {
            login: ask.login.to_string(),
            token: ask.token.to_string(),
        };
        let budget = Budgets::default().of(&poster.login);
        let gh = GhCli::new(&poster.login, &poster.token, Arc::clone(&ask.clock), budget)
            .with_program(&self.gh);
        let gh = Within {
            gh: &gh,
            clock: Arc::clone(&ask.clock),
            within: ask.within,
            until: ask.until,
        };
        let pull = PullRequest {
            gh: &gh,
            repo: ask.repo,
            number: ask.pr,
            poster: &poster,
            hider: Arc::clone(&self.hider),
        };
        call(&pull).map_err(|failure| NotDone {
            why: failure.to_string(),
            refused: match failure {
                Failure::HandedOff | Failure::DoesNotFit => Refused::HandedOff,
                Failure::Moved | Failure::Superseded => Refused::Stale,
                Failure::GitHub { .. } if ask.clock.now() >= ask.until => Refused::TimedOut,
                Failure::Corrupt(_) | Failure::Secrets | Failure::GitHub { .. } => Refused::Failed,
            },
        })
    }
}

impl BuiltInSteps for OnGitHub {
    fn before(&self, ask: &Ask<'_>) -> Result<Before, NotDone> {
        let mut seen = self.with(ask, |pull| pull.seen())?;
        let read = as_program_prints(&seen.past, seen.url.as_deref());
        direct(&mut seen.past, ask.settles);
        let past = serde_json::to_vec(&seen.past).map_err(|error| NotDone {
            refused: Refused::Failed,
            why: error.to_string(),
        })?;
        Ok(Before { read, past })
    }

    fn verdict(&self, ask: &Ask<'_>, past: &[u8], found: &[u8]) -> Result<Vec<u8>, NotDone> {
        let (past, reviewed) = kept(past, found)?;
        self.with(ask, |pull| {
            pull.after(ask.head, &reviewed, ask.prompts, &past)
        })
        .map(|now| as_program_prints(&now, None))
    }

    fn post(&self, ask: &Ask<'_>, past: &[u8], found: &[u8]) -> Result<(String, bool), NotDone> {
        let (past, reviewed) = kept(past, found)?;
        self.with(ask, |pull| {
            pull.post(ask.head, &reviewed, ask.prompts, &past)
        })
        .map(|posted| (posted.url, posted.moved))
    }
}

fn kept(past: &[u8], found: &[u8]) -> Result<(Past, Reviewed), NotDone> {
    serde_json::from_slice(past)
        .and_then(|past| Ok((past, serde_json::from_slice(found)?)))
        .map_err(|error| NotDone {
            refused: Refused::Unreadable,
            why: format!("what the review found does not parse: {error}"),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::FakeClock;

    #[test]
    fn a_call_past_the_limit_names_the_time_it_had_and_not_the_clock() {
        let clock = Arc::new(FakeClock::new());
        clock.advance(Duration::from_secs(90_000));
        let budget = Budgets::default().of("somebody");
        let gh = GhCli::new("somebody", "a token", clock.clone(), budget);
        let within = Within {
            gh: &gh,
            clock: clock.clone(),
            within: Duration::from_secs(60),
            until: clock.now().saturating_add(Duration::from_secs(60)),
        };
        clock.advance(Duration::from_secs(60));
        let refused = within.gh(&["api".to_owned()]).unwrap_err();
        assert_eq!(refused.to_string(), "`gh` timed out after 60 s");
    }
}
