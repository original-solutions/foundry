use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use foundry_proto::ids::SessionId;
use tokio::time::Instant;

use super::council_review::CouncilHost;
use super::diff_facts::{git, run};
use super::session_job::Look;
use crate::factory::messages::Message;
use crate::factory::worker::CouncilNoRun;
use crate::seats::{FailedTurn, Unsent};

pub(super) const LOOK_EVERY: Duration = Duration::from_secs(10);
pub(super) const TURN_LIMIT: Duration = Duration::from_secs(20 * 60);
const SERVER_ERROR: &str = "server_error";
pub(super) const RETRY_WAITS: [Duration; 3] = [
    Duration::ZERO,
    Duration::from_secs(60),
    Duration::from_secs(120),
];

#[derive(Clone, Copy)]
pub(super) struct Words {
    pub(super) seat: &'static str,
    pub(super) cap: &'static str,
    pub(super) retry: &'static str,
}

#[derive(Debug)]
pub(super) struct NoRun {
    pub(super) kind: CouncilNoRun,
    pub(super) reason: String,
    pub(super) quoted: String,
    pub(super) turn: Option<u64>,
}

impl NoRun {
    fn quoting(
        kind: CouncilNoRun,
        reason: impl Into<String>,
        quoted: impl ToString,
        turn: Option<u64>,
    ) -> Self {
        Self {
            kind,
            reason: reason.into(),
            quoted: quoted.to_string(),
            turn,
        }
    }
}

pub(super) struct Turns {
    pub(super) host: Arc<dyn CouncilHost>,
    pub(super) look_every: Duration,
    pub(super) turn_limit: Duration,
    pub(super) words: Words,
}

impl Turns {
    pub(super) async fn turn(
        &self,
        sessions: &[SessionId],
        session_turns: &mut [u64],
        turn: u64,
        from: Instant,
        cap: Instant,
        answers: &mut Vec<Option<String>>,
    ) -> Result<Vec<String>, NoRun> {
        let one = self.words.seat;
        let until = (from + self.turn_limit).min(cap);
        *answers = vec![None; sessions.len()];
        let mut retries = vec![0; sessions.len()];
        let mut due: Vec<Option<Instant>> = vec![None; sessions.len()];
        loop {
            for (at, session) in sessions.iter().enumerate() {
                if answers[at].is_some() || due[at].is_some() {
                    continue;
                }
                match self.host.look(*session, session_turns[at]).await {
                    Ok(Look::Ended(message)) => answers[at] = Some(message),
                    Ok(Look::Running) => {}
                    Err(FailedTurn(cause)) => {
                        let mut after = String::new();
                        if cause == SERVER_ERROR {
                            if let Some(wait) = RETRY_WAITS.get(retries[at]) {
                                due[at] = Some(Instant::now() + *wait);
                                continue;
                            }
                            after = format!(" after {} retries", RETRY_WAITS.len());
                        }
                        let seat = at + 1;
                        tracing::warn!(%session, seat, turn, %cause, "a council seat's turn failed");
                        return Err(NoRun::quoting(
                            CouncilNoRun::Ended,
                            format!("{one} {seat}'s turn {turn} failed{after}: {cause}"),
                            cause,
                            Some(turn),
                        ));
                    }
                    Ok(Look::Gone) => {
                        return Err(NoRun::quoting(
                            CouncilNoRun::Ended,
                            format!("{one} {} ended before its turn {turn} answer", at + 1),
                            "",
                            Some(turn),
                        ));
                    }
                }
            }
            for (at, session) in sessions.iter().enumerate() {
                if self.host.reads_refused(*session) > 0 {
                    return Err(NoRun::quoting(
                        CouncilNoRun::ReadRefused,
                        format!("{one} {} tried to read outside its workspace", at + 1),
                        "",
                        Some(turn),
                    ));
                }
            }
            if answers.iter().all(Option::is_some) {
                return Ok(answers.iter().flatten().cloned().collect());
            }
            let now = Instant::now();
            if now >= cap {
                return Err(NoRun::quoting(
                    CouncilNoRun::TimedOut,
                    self.words.cap,
                    "",
                    None,
                ));
            }
            if now >= until {
                return Err(NoRun::quoting(
                    CouncilNoRun::TimedOut,
                    format!("turn {turn} did not end in its time"),
                    "",
                    Some(turn),
                ));
            }
            for (at, session) in sessions.iter().enumerate() {
                if due[at].is_some_and(|due| due <= now)
                    && self.retried(*session, turn, at + 1).await?
                {
                    due[at] = None;
                    retries[at] += 1;
                    session_turns[at] += 1;
                    tracing::warn!(
                        %session,
                        seat = at + 1,
                        turn,
                        retry = retries[at],
                        "a council seat cut off by a server error was asked to carry on"
                    );
                }
            }
            let left = until.saturating_duration_since(Instant::now());
            tokio::time::sleep(self.look_every.min(left)).await;
        }
    }

    async fn retried(&self, session: SessionId, turn: u64, seat: usize) -> Result<bool, NoRun> {
        let one = self.words.seat;
        let message = Message {
            line: self.words.retry.to_owned(),
            body: None,
        };
        let (reason, quoted) = match self.host.send(session, message).await {
            Ok(()) => return Ok(true),
            Err(Unsent::Busy) => return Ok(false),
            Err(Unsent::Gone) => (
                format!("{one} {seat} ended before its turn {turn} answer"),
                String::new(),
            ),
            Err(Unsent::Failed(why)) => (
                format!("{one} {seat} was not sent its turn {turn} retry: {why}"),
                why,
            ),
        };
        Err(NoRun::quoting(
            CouncilNoRun::Ended,
            reason,
            quoted,
            Some(turn),
        ))
    }

    pub(super) async fn send(
        &self,
        session: SessionId,
        message: Message,
        cap: Instant,
        seat: usize,
    ) -> Result<(), NoRun> {
        let one = self.words.seat;
        loop {
            match self.host.send(session, message.clone()).await {
                Ok(()) => return Ok(()),
                Err(Unsent::Busy) => {
                    let now = Instant::now();
                    if now >= cap {
                        return Err(NoRun::quoting(
                            CouncilNoRun::TimedOut,
                            self.words.cap,
                            "",
                            None,
                        ));
                    }
                    tokio::time::sleep(self.look_every.min(cap - now)).await;
                }
                Err(Unsent::Gone) => {
                    return Err(NoRun::quoting(
                        CouncilNoRun::Ended,
                        format!("{one} {seat} ended before its turn 2"),
                        "",
                        Some(2),
                    ));
                }
                Err(Unsent::Failed(why)) => {
                    return Err(NoRun::quoting(
                        CouncilNoRun::Ended,
                        format!("{one} {seat} was not sent its turn 2: {why}"),
                        why,
                        Some(2),
                    ));
                }
            }
        }
    }
}

pub(super) async fn unchanged(worktree: &Path, before: &[u8], turn: u64) -> Result<(), NoRun> {
    match snapshot(worktree).await {
        Ok(now) if now == before => Ok(()),
        Ok(_) => Err(NoRun::quoting(
            CouncilNoRun::Wrote,
            format!("the worktree changed during turn {turn}"),
            "",
            Some(turn),
        )),
        Err(why) => Err(NoRun::quoting(
            CouncilNoRun::Wrote,
            format!("the worktree could not be read after turn {turn}: {why}"),
            why,
            Some(turn),
        )),
    }
}

pub(super) async fn snapshot(worktree: &Path) -> Result<Vec<u8>, String> {
    let mut head = git(worktree);
    head.args(["rev-parse", "HEAD"]);
    let mut seen = run(head, "the worktree's git rev-parse").await?;
    seen.push(0);
    let mut status = git(worktree);
    status.args([
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
        "--",
        ".",
        ":(exclude).factory",
    ]);
    seen.extend(run(status, "the worktree's git status").await?);
    Ok(seen)
}
