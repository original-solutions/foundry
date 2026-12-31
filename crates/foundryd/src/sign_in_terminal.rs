use std::path::PathBuf;
use std::time::Duration;

use foundry_proto::ids::TerminalId;
use futures::StreamExt as _;
use futures::future::BoxFuture;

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
