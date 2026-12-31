use std::collections::HashMap;
use std::hash::Hash;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use foundry_proto::ids::TerminalId;
use futures::StreamExt as _;
use futures::future::BoxFuture;

use crate::lock::lock;
use crate::terminals::{Output, TerminalError, Terminals};

pub(crate) const DEADLINE: Duration = Duration::from_secs(15 * 60);

pub(crate) const KEPT: Duration = Duration::from_secs(60 * 60);

pub const TOO_LATE: &str =
    "The sign-in was not finished within 15 minutes, so it was ended. Start it again.";

pub(crate) const SAY_FIRST: &str = "printf '%s\\n' \"$0\"; exec \"$@\"";

pub(crate) const GITHUB_SIGN_INS: &str = "github-sign-ins";

const REATTACH_AFTER: Duration = Duration::from_millis(200);

const REATTACH_MOST: Duration = Duration::from_secs(5);

pub(crate) trait Watched: Send + Sync {
    fn attach(&self, terminal: TerminalId) -> BoxFuture<'_, Result<Output, TerminalError>>;
    fn close(&self, terminal: TerminalId) -> BoxFuture<'_, Result<(), TerminalError>>;
    fn exit_code(&self, _terminal: TerminalId) -> Option<i32> {
        None
    }
}

impl Watched for Terminals {
    fn attach(&self, terminal: TerminalId) -> BoxFuture<'_, Result<Output, TerminalError>> {
        Box::pin(async move {
            Terminals::attach(self, terminal)
                .await
                .map(|(_, output)| output)
        })
    }

    fn close(&self, terminal: TerminalId) -> BoxFuture<'_, Result<(), TerminalError>> {
        Box::pin(Terminals::close(self, terminal))
    }

    fn exit_code(&self, terminal: TerminalId) -> Option<i32> {
        Terminals::exit_code(self, terminal)
    }
}

pub(crate) trait Holds: Watched {
    fn hold<'a>(
        &'a self,
        argv: &'a [String],
        env: &'a [(String, String)],
    ) -> BoxFuture<'a, Result<TerminalId, TerminalError>>;
}

impl Holds for Terminals {
    fn hold<'a>(
        &'a self,
        argv: &'a [String],
        env: &'a [(String, String)],
    ) -> BoxFuture<'a, Result<TerminalId, TerminalError>> {
        Box::pin(Terminals::hold(self, argv, env))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Watch {
    Ended,
    Late,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cancelled {
    Unknown,
    Ended,
    StillOpen,
    TooLate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reached {
    Pending,
    Over,
    Kept,
}

pub(crate) trait Reaches: Clone {
    fn reached(&self) -> Reached;
}

struct Entry<O, S> {
    terminal: TerminalId,
    outcome: O,
    cancelled: bool,
    keeping: bool,
    standing: S,
    code: Option<i32>,
}

impl<O, S> Entry<O, S> {
    fn last_code(&mut self, terminals: &dyn Watched) -> Option<i32> {
        if !self.cancelled && self.code.is_none() {
            self.code = terminals.exit_code(self.terminal);
        }
        self.code
    }
}

pub(crate) struct Open<S> {
    pub(crate) terminal: TerminalId,
    pub(crate) standing: S,
    pub(crate) code: Option<i32>,
}

pub(crate) struct SignInsHeld<I, O, S = ()> {
    entries: Mutex<HashMap<I, Entry<O, S>>>,
}

impl<I, O, S> Default for SignInsHeld<I, O, S> {
    fn default() -> Self {
        Self {
            entries: Mutex::default(),
        }
    }
}

impl<I: Copy + Eq + Hash, O: Reaches, S: Clone> SignInsHeld<I, O, S> {
    pub(crate) fn opened(&self, id: I, terminal: TerminalId, pending: O, standing: S) {
        let entry = Entry {
            terminal,
            outcome: pending,
            cancelled: false,
            keeping: false,
            standing,
            code: None,
        };
        lock(&self.entries).insert(id, entry);
    }

    pub(crate) fn outcome(&self, id: I) -> Option<O> {
        lock(&self.entries)
            .get(&id)
            .map(|entry| entry.outcome.clone())
    }

    pub(crate) fn last_code(&self, id: I, terminals: &dyn Watched) -> Option<i32> {
        lock(&self.entries)
            .get_mut(&id)
            .and_then(|entry| entry.last_code(terminals))
    }

    pub(crate) fn cancel(&self, id: I, terminals: &dyn Watched) -> Result<Open<S>, Cancelled> {
        let mut entries = lock(&self.entries);
        let entry = entries.get_mut(&id).ok_or(Cancelled::Unknown)?;
        match entry.outcome.reached() {
            Reached::Over => return Err(Cancelled::Ended),
            Reached::Pending if !entry.keeping => {}
            Reached::Pending | Reached::Kept => return Err(Cancelled::TooLate),
        }
        let code = entry.last_code(terminals);
        entry.cancelled = true;
        Ok(Open {
            terminal: entry.terminal,
            standing: entry.standing.clone(),
            code,
        })
    }

    pub(crate) fn cancelled(&self, id: I) -> bool {
        lock(&self.entries)
            .get(&id)
            .is_none_or(|entry| entry.cancelled)
    }

    pub(crate) fn begins_keeping(&self, id: I) -> bool {
        match lock(&self.entries).get_mut(&id) {
            Some(entry) if !entry.cancelled => {
                entry.keeping = true;
                true
            }
            _ => false,
        }
    }

    pub(crate) async fn settled(&self, id: I, outcome: O, kept: Duration) {
        if let Some(entry) = lock(&self.entries).get_mut(&id) {
            entry.outcome = outcome;
        }
        tokio::time::sleep(kept).await;
        lock(&self.entries).remove(&id);
    }
}

pub(crate) async fn watch(
    terminals: &dyn Watched,
    terminal: TerminalId,
    deadline: Duration,
) -> Watch {
    let watched = match tokio::time::timeout(deadline, follow(terminals, terminal)).await {
        Ok(()) => Watch::Ended,
        Err(_) => Watch::Late,
    };
    close(terminals, terminal).await;
    watched
}

pub(crate) async fn close(terminals: &dyn Watched, terminal: TerminalId) -> Cancelled {
    match terminals.close(terminal).await {
        Ok(()) | Err(TerminalError::Unknown(_)) => Cancelled::Ended,
        Err(error) => {
            tracing::warn!(%terminal, %error, "the sign-in terminal could not be closed");
            Cancelled::StillOpen
        }
    }
}

pub(crate) async fn follow(terminals: &dyn Watched, terminal: TerminalId) {
    let mut wait = REATTACH_AFTER;
    loop {
        match terminals.attach(terminal).await {
            Ok(mut output) => {
                wait = REATTACH_AFTER;
                let mut cut = None;
                while let Some(read) = output.next().await {
                    if let Err(error) = read {
                        cut = Some(error);
                        break;
                    }
                }
                drop(output);
                let Some(error) = cut else {
                    return;
                };
                tracing::debug!(%terminal, %error, "the sign-in terminal's output was cut; following it again");
            }
            Err(TerminalError::Unknown(_) | TerminalError::Gone(_)) => return,
            Err(error) => {
                tracing::debug!(%terminal, %error, "the sign-in terminal could not be followed; trying again");
            }
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(REATTACH_MOST);
    }
}

pub(crate) async fn remove_folder(dir: PathBuf) {
    let gone = tokio::task::spawn_blocking(move || {
        crate::removal::gone(std::fs::remove_dir_all(&dir)).map_err(|error| (dir, error))
    })
    .await;
    if let Ok(Err((dir, error))) = gone {
        tracing::warn!(folder = %dir.display(), %error, "a sign-in folder was not deleted");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq)]
    struct Said(Reached);

    impl Reaches for Said {
        fn reached(&self) -> Reached {
            self.0
        }
    }

    struct Codes(Mutex<Option<i32>>);

    impl Watched for Codes {
        fn attach(&self, id: TerminalId) -> BoxFuture<'_, Result<Output, TerminalError>> {
            Box::pin(async move { Err(TerminalError::Unknown(id)) })
        }

        fn close(&self, _: TerminalId) -> BoxFuture<'_, Result<(), TerminalError>> {
            Box::pin(async { Ok(()) })
        }

        fn exit_code(&self, _: TerminalId) -> Option<i32> {
            *lock(&self.0)
        }
    }

    fn pending(id: u8) -> SignInsHeld<u8, Said> {
        let held = SignInsHeld::default();
        held.opened(id, TerminalId::random(), Said(Reached::Pending), ());
        held
    }

    fn cancel(held: &SignInsHeld<u8, Said>, id: u8) -> Option<Cancelled> {
        held.cancel(id, &Codes(Mutex::default())).err()
    }

    #[test]
    fn a_sign_in_that_was_cancelled_begins_keeping_nothing() {
        let held = pending(1);
        assert!(!held.cancelled(1));
        assert_eq!(cancel(&held, 1), None);
        assert!(held.cancelled(1));
        assert!(!held.begins_keeping(1));
        assert_eq!(cancel(&held, 1), None);
    }

    #[test]
    fn a_sign_in_that_began_keeping_is_too_late_to_cancel() {
        let held = pending(1);
        assert!(held.begins_keeping(1));
        assert_eq!(cancel(&held, 1), Some(Cancelled::TooLate));
        assert!(!held.cancelled(1));
        assert!(held.begins_keeping(1));
    }

    #[test]
    fn a_sign_in_nobody_started_is_unknown_and_counts_as_cancelled() {
        let held = pending(1);
        assert_eq!(cancel(&held, 2), Some(Cancelled::Unknown));
        assert!(held.cancelled(2));
        assert!(!held.begins_keeping(2));
        assert_eq!(held.outcome(2), None);
    }

    #[tokio::test(start_paused = true)]
    async fn an_outcome_is_read_until_its_time_is_up_and_says_what_a_cancel_answers() {
        for (reached, answer) in [
            (Reached::Over, Cancelled::Ended),
            (Reached::Kept, Cancelled::TooLate),
        ] {
            let held = pending(1);
            {
                let settling = held.settled(1, Said(reached), KEPT);
                tokio::pin!(settling);
                assert!(tokio::time::timeout(KEPT / 2, &mut settling).await.is_err());
                assert_eq!(held.outcome(1), Some(Said(reached)));
                assert_eq!(cancel(&held, 1), Some(answer));
                settling.await;
            }
            assert_eq!(held.outcome(1), None);
        }
    }

    #[test]
    fn an_exit_code_is_read_once_and_never_after_a_cancel() {
        let codes = Codes(Mutex::new(Some(3)));
        let held = pending(1);
        assert_eq!(held.last_code(1, &codes), Some(3));
        *lock(&codes.0) = Some(4);
        assert_eq!(held.last_code(1, &codes), Some(3));

        let held = pending(1);
        *lock(&codes.0) = None;
        assert_eq!(held.cancel(1, &codes).ok().unwrap().code, None);
        *lock(&codes.0) = Some(0);
        assert_eq!(held.last_code(1, &codes), None);
    }
}
