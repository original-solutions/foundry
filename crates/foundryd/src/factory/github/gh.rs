//! The tracker through `gh`, each call ended within 30 seconds.
//!
//! [`GhCli`] runs `gh` with the project's credential's token (a login's or the App's) in `GH_TOKEN`, in the child's environment only: the
//! token is never an argument, a log line or an error. A call still running 30 seconds after it
//! started, on the factory's clock, is killed with everything it started and is
//! [`TrackerError::Timeout`]. [`finish`] reads how a call ended, for the real `gh` and for the
//! fake alike.
//!
//! Every call is counted per credential (a login, or `app:<owner>`) in a [`LoginBudget`] its
//! trackers share. The first
//! call after an hour on the clock logs one line with the hour's counts and starts them again.
//!
//! A budget that GitHub says is spent is paused for the login: [`GhCli`] refuses that budget's
//! commands with [`TrackerError::Paused`], without starting `gh`, until GitHub's reset time when
//! it is known and [`UNKNOWN_RESET_WAIT`] otherwise. A secondary limit or HTTP 429 has no known
//! reset time. The pause is logged once when it starts and once when it ends: when the first
//! call after it succeeds, or when a rate-limit read below finds points left. The other
//! budget, and other logins, go on.
//!
//! A GraphQL pause, whatever started it, does not trust the end it started with. While it
//! holds, a GraphQL call first reads `gh api rate_limit` with the login's token, at most once
//! every [`RATE_LIMIT_READ_EVERY`] from the pause's start; GitHub does not charge that read, and
//! neither budget counts or refuses it. Points left end the pause at once, none left move its
//! end to the reset that answer names, and a read that fails changes nothing (it is logged at
//! debug). An answer settles only the pause it was read under, never one that started while
//! it ran. The read only settles the pause: the quota stays the last GraphQL answer's. That
//! endpoint reports only the primary quota, so a secondary limit's pause can end on it too,
//! though never before the first read at [`RATE_LIMIT_READ_EVERY`], past the minute GitHub
//! asks a client to wait.
//!
//! Each label write that succeeded is counted by its repo there too ([`label_write_of`]), and
//! [`Gh::label_writes`] reads the count, so a snapshot can tell it moved.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::{Gh, OtherKind, TrackerError};
use crate::clock::Clock;
use crate::factory::ledger::{WallClock, format_ts, parse_ts};
use crate::factory::text::escape_line_ends;
use crate::lock::lock;
use crate::process;
use crate::wall::system_ms;

/// How long one `gh` call may run before it is killed.
pub const LIMIT: Duration = Duration::from_secs(30);

/// The most `gh` may print on stdout. Output is never cut short: past this the call fails.
pub const OUTPUT_LIMIT: usize = 8 * 1024 * 1024;

/// How long a budget stays paused when the time GitHub resets it is not known: after a restart,
/// for a REST limit, for a secondary limit or HTTP 429, or when the last known reset has passed.
/// One call then probes. A GraphQL pause can end sooner, at a rate-limit read that finds points
/// left, the first of them [`RATE_LIMIT_READ_EVERY`] after it started.
pub const UNKNOWN_RESET_WAIT: Duration = Duration::from_secs(5 * 60);

/// How often, at most, a paused GraphQL budget reads `GET /rate_limit` to learn whether GitHub
/// has points for it again, counted from the pause's start.
pub const RATE_LIMIT_READ_EVERY: Duration = Duration::from_secs(2 * 60);

/// How one `gh` call ended, before it is read as an answer or a [`TrackerError`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// `gh` exited: `status` is `None` when a signal ended it.
    Exit {
        status: Option<i32>,
        stdout: String,
        stderr: String,
    },
    /// `gh` was still running at [`LIMIT`] and was killed.
    TimedOut,
    /// `gh` printed more than [`OUTPUT_LIMIT`] bytes on stdout.
    TooLarge,
    /// `gh` could not be started, and why.
    NotStarted(String),
}

impl Answer {
    /// A call that exited 0 and printed `stdout`.
    pub fn ok(stdout: impl Into<String>) -> Self {
        Answer::Exit {
            status: Some(0),
            stdout: stdout.into(),
            stderr: String::new(),
        }
    }

    /// A call that exited 0, printed `stdout` and warned `stderr`.
    pub fn ok_warning(stdout: impl Into<String>, stderr: impl Into<String>) -> Self {
        Answer::Exit {
            status: Some(0),
            stdout: stdout.into(),
            stderr: stderr.into(),
        }
    }

    /// A call that exited with `status` and said `stderr`.
    pub fn fail(status: i32, stderr: impl Into<String>) -> Self {
        Answer::Exit {
            status: Some(status),
            stdout: String::new(),
            stderr: stderr.into(),
        }
    }

    /// A call a signal ended.
    pub fn signal_killed() -> Self {
        Answer::Exit {
            status: None,
            stdout: String::new(),
            stderr: String::new(),
        }
    }
}

/// The command for error messages. Comment bodies (the value after `--body`, or a `body=` raw
/// field) are shown as their size in bytes, and newlines in the other arguments are escaped, so
/// the command part stays on one line. The stderr an error quotes after it is as `gh` printed
/// it, as the runner does.
pub fn command_text(args: &[String]) -> String {
    let mut shown = vec!["gh".to_string()];
    let mut after_body_flag = false;
    for arg in args {
        if after_body_flag {
            shown.push(format!("<{} bytes>", arg.len()));
        } else if let Some(body) = arg.strip_prefix("body=") {
            shown.push(format!("body=<{} bytes>", body.len()));
        } else {
            shown.push(escape_line_ends(arg));
        }
        after_body_flag = arg == "--body";
    }
    shown.join(" ")
}

/// The error for a call whose output was not what it expected.
pub fn parse_error(args: &[String], expected: &str) -> TrackerError {
    TrackerError::Other {
        kind: OtherKind::Parse,
        message: format!(
            "`{}` returned unexpected output: {expected}",
            command_text(args)
        ),
    }
}

/// The error for an argument refused before any call, since it could leave the path it is
/// put in.
pub fn invalid_argument(argument: &str, expected: &str) -> TrackerError {
    TrackerError::Other {
        kind: OtherKind::InvalidArgument,
        message: format!(
            "refused \"{}\" before calling gh: expected {expected}",
            escape_line_ends(argument)
        ),
    }
}

/// Whether `stderr` says GitHub is rate limiting the login.
fn rate_limited(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    ["api rate limit", "secondary rate limit", "http 429"]
        .iter()
        .any(|said| lower.contains(said))
}

/// Whether a rate-limited `stderr` names GitHub's secondary limit or an HTTP 429 rather than
/// the primary limit alone. Either one wins over "API rate limit" in the same text: the pause
/// is then the short one, and a probe finds out sooner.
fn secondary_limit(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("secondary rate limit") || lower.contains("http 429")
}

/// Whether `stderr` says the login's credentials were refused or missing.
fn auth_refused(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    [
        "http 401",
        "bad credentials",
        "gh auth login",
        "requires authentication",
    ]
    .iter()
    .any(|said| lower.contains(said))
}

/// Whether `gh`, failing with `stderr`, got no answer from GitHub ([`OtherKind::NoAnswer`]),
/// or GitHub refused the call ([`OtherKind::Failed`]). [`finish`] asks it of every call that
/// fails, whatever the command; `gh pr ready --undo` is the call the wrappers below were read
/// from.
///
/// A shape this does not name is a refusal. That is the runner's reading (every failure to
/// draft but a rate limit is stuck, "exited with status 1: boom" included), and the safe side:
/// a refusal stops where a person sees it at once and loses nothing, while a real refusal
/// taken for no answer would be asked again every pass and end with a reason that names
/// nothing.
///
/// No answer is told only by the wrappers around what `gh` prints, as gh 2.105.0's source
/// writes them, never by a list of failure words. Foundry's own (a call a signal ended, an
/// answer over [`OUTPUT_LIMIT`]) are read by [`finish`]; the rest here:
///
/// - gh's `printError`: a `*net.DNSError` anywhere in the chain prints
///   `error connecting to <host>`.
/// - Go's `*url.Error`, the transport's failure at any step: the method as net/http's
///   `urlErrorOp` writes it (`Post`, `Get`), the quoted URL, `": "`, then any cause.
/// - A lookup before a mutation: GitHub's answer is go-gh's `HTTP <status>...` or
///   `GraphQL: ...`, and a 5xx is no answer.
/// - A mutation (`gh pr ready`): `ready.go` wraps its error as `API call failed: <error>`.
///   Inside it, GitHub's answer is a status in shurcooL-graphql's words
///   (`non-200 OK status code: <status> ...`, a 5xx is no answer) or `GraphQL: ...`; anything
///   else there is the request not reaching GitHub or its answer not being read, which is no
///   answer.
///
/// So Go's bare transport errors outside both wrappers (what a lookup whose answer was cut
/// short prints) are refusals. Only what `gh` said is read, never the command, which names the
/// repo.
fn gave_no_answer(stderr: &str) -> bool {
    let said = stderr.trim_end();
    if said.starts_with("error connecting to ") {
        return true;
    }
    let (mutation, error) = match said.strip_prefix("API call failed: ") {
        Some(error) => (true, error),
        None => (false, said),
    };
    if let Some(status) = answered_status(error) {
        return status >= 500;
    }
    if error.starts_with("GraphQL: ") {
        return false;
    }
    mutation || is_url_error(error)
}

/// The status of GitHub's answer that `error` starts with, in go-gh's words
/// (`HTTP 502: Bad Gateway (<url>)`) or shurcooL-graphql's
/// (`non-200 OK status code: 502 Bad Gateway body: "..."`).
fn answered_status(error: &str) -> Option<u16> {
    let rest = error
        .strip_prefix("HTTP ")
        .or_else(|| error.strip_prefix("non-200 OK status code: "))?;
    let digits = rest.get(..3)?;
    if rest[3..].starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Whether `error` is Go's `*url.Error` (`%s %q: %s`): the method as `urlErrorOp` writes it
/// (one capital, then lower case), the quoted `http` or `https` URL, `": "`, the cause.
fn is_url_error(error: &str) -> bool {
    error.split_once(' ').is_some_and(|(method, rest)| {
        let mut letters = method.chars();
        letters.next().is_some_and(|c| c.is_ascii_uppercase())
            && letters.all(|c| c.is_ascii_lowercase())
            && (rest.starts_with("\"http://") || rest.starts_with("\"https://"))
            && rest.contains("\": ")
    })
}

/// Reads how the call with `args` ended: its stdout, or the error it is.
pub fn finish(args: &[String], answer: Answer) -> Result<String, TrackerError> {
    let command = command_text(args);
    match answer {
        Answer::NotStarted(why) => Err(TrackerError::Other {
            kind: OtherKind::NotStarted,
            message: format!("cannot start `{command}`: {why}"),
        }),
        Answer::TimedOut => Err(TrackerError::Timeout {
            command,
            seconds: LIMIT.as_secs(),
        }),
        Answer::TooLarge => Err(TrackerError::Other {
            kind: OtherKind::NoAnswer,
            message: format!("`{command}` printed more than {OUTPUT_LIMIT} bytes"),
        }),
        Answer::Exit {
            status: Some(0),
            stdout,
            ..
        } => Ok(stdout),
        // A shell's "command not found" and "not executable"; gh itself never exits so.
        Answer::Exit {
            status: Some(status @ (126 | 127)),
            stderr,
            ..
        } => {
            let why = match stderr.trim() {
                "" => format!("the shell exited with status {status}"),
                said => said.to_string(),
            };
            Err(TrackerError::Other {
                kind: OtherKind::NotStarted,
                message: format!("cannot start `{command}`: {why}"),
            })
        }
        Answer::Exit { status, stderr, .. } => {
            let signalled = status.is_none();
            let status = status.unwrap_or(-1);
            if rate_limited(&stderr) {
                Err(TrackerError::RateLimited { command, stderr })
            } else if auth_refused(&stderr) {
                Err(TrackerError::Auth { command, stderr })
            } else if stderr.contains("HTTP 404") {
                Err(TrackerError::NotFound {
                    command,
                    status,
                    stderr,
                })
            } else {
                let kind = if signalled || gave_no_answer(&stderr) {
                    OtherKind::NoAnswer
                } else {
                    OtherKind::Failed
                };
                Err(TrackerError::Other {
                    kind,
                    message: format!(
                        "`{command}` exited with status {status}: {}",
                        stderr.trim_end()
                    ),
                })
            }
        }
    }
}

/// How long the counts of a login run before they are logged and start again.
const REPORT_EVERY: Duration = Duration::from_secs(3600);

/// The most keys the hourly line names.
const MOST: usize = 5;

const LONGEST_ARGUMENT: usize = 128 * 1024 - 1;

fn long_field_as_stdin(args: &[String]) -> Option<(Vec<String>, Vec<u8>)> {
    let at = args
        .windows(2)
        .position(|pair| pair[0] == "--raw-field" && pair[1].len() > LONGEST_ARGUMENT)?;
    let (name, value) = args[at + 1].split_once('=')?;
    let mut short = args.to_vec();
    short[at] = "--field".into();
    short[at + 1] = format!("{name}=@-");
    Some((short, value.as_bytes().to_vec()))
}

/// The GitHub rate limit a call spends from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Budget {
    /// The GraphQL budget: `gh issue …`, `gh pr …`, `gh release …` and `gh api graphql`.
    Graphql,
    /// The REST budget: every other command, such as `gh api <path>` and `gh label create`.
    Rest,
}

impl fmt::Display for Budget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Budget::Graphql => "GraphQL",
            Budget::Rest => "REST",
        })
    }
}

/// The first positional argument after `api`: the path, or `graphql`.
fn api_path(args: &[String]) -> Option<&str> {
    if args.first().map(String::as_str) != Some("api") {
        return None;
    }
    let mut rest = args[1..].iter();
    while let Some(arg) = rest.next() {
        if !arg.starts_with('-') {
            return Some(arg);
        }
        let takes_value = matches!(
            arg.as_str(),
            "-X" | "--method"
                | "-H"
                | "--header"
                | "-f"
                | "--raw-field"
                | "-F"
                | "--field"
                | "-q"
                | "--jq"
                | "-t"
                | "--template"
                | "--input"
                | "--hostname"
                | "--cache"
                | "-p"
                | "--preview"
        );
        if takes_value {
            rest.next();
        }
    }
    None
}

/// The budget the call with `args` spends from: GraphQL for `issue …`, `pr …`, `release …` and
/// `api graphql`, REST for every other command.
pub fn budget_of(args: &[String]) -> Budget {
    match (args.first().map(String::as_str), api_path(args)) {
        (Some("issue" | "pr" | "release"), _) | (_, Some("graphql")) => Budget::Graphql,
        _ => Budget::Rest,
    }
}

/// The key the call with `args` is counted under: the first two words of `issue`, `pr` and
/// other commands, `api graphql`, or `api ` and the REST path with its query dropped and each
/// all-digit segment written `N`.
pub fn command_key(args: &[String]) -> String {
    match api_path(args) {
        Some("graphql") => "api graphql".to_string(),
        Some(path) => {
            let path = path.split('?').next().unwrap_or_default();
            let path: Vec<&str> = path
                .split('/')
                .map(|part| {
                    if !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()) {
                        "N"
                    } else {
                        part
                    }
                })
                .collect();
            format!("api {}", path.join("/"))
        }
        None => args
            .iter()
            .take(2)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// The repo a label write names: `issue edit` with `--add-label` or `--remove-label`, `issue
/// close` or `issue reopen`, with its `--repo` (or `-R`). `None` for any other call, and for
/// one that names no repo.
pub fn label_write_of(args: &[String]) -> Option<&str> {
    let labels = match (
        args.first().map(String::as_str),
        args.get(1).map(String::as_str),
    ) {
        (Some("issue"), Some("edit")) => args.iter().any(|arg| {
            ["--add-label", "--remove-label"].iter().any(|flag| {
                arg == flag
                    || arg
                        .strip_prefix(flag)
                        .is_some_and(|rest| rest.starts_with('='))
            })
        }),
        (Some("issue"), Some("close" | "reopen")) => true,
        _ => false,
    };
    if !labels {
        return None;
    }
    args.windows(2)
        .find(|pair| pair[0] == "--repo" || pair[0] == "-R")
        .map(|pair| pair[1].as_str())
}

/// The last known GraphQL quota of a login.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quota {
    /// Points left in the hour.
    pub remaining: u64,
    /// Points the hour starts with.
    pub limit: u64,
    /// When the hour ends, as GitHub wrote it.
    pub reset_at: String,
}

/// Until when a budget is paused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spent {
    /// The factory clock's reading at which the pause ends, immune to steps of the wall clock.
    pub until: Duration,
    /// The same instant as RFC 3339 UTC, for the log, the refusal and the status.
    pub until_text: String,
    /// A GraphQL pause only: the factory clock's reading from which its next `GET /rate_limit`
    /// may go out, [`RATE_LIMIT_READ_EVERY`] after the pause started or its last read went out.
    /// `None` for a REST pause, which reads nothing.
    pub read_at: Option<Duration>,
}

/// How a call ended, as the pause reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallEnd {
    /// GitHub's primary limit is spent: its rate-limit error, or an answer with no points left.
    /// A GraphQL pause lasts until the known reset, when it is still to come, or until a
    /// rate-limit read finds points left or names another reset.
    Spent,
    /// GitHub's secondary limit, or an HTTP 429. That limit has no reset time the factory
    /// knows (`resetAt` is the primary quota's), so the pause lasts [`UNKNOWN_RESET_WAIT`],
    /// unless a GraphQL pause's rate-limit read ends it or moves it first.
    Throttled,
    /// The call answered.
    Answered,
    /// The call failed some other way.
    Failed,
}

/// A line the pause writes to the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PauseLine {
    /// A pause started: a warning.
    Started(String),
    /// A pause ended: the first call after it answered, or a rate-limit read found GraphQL
    /// points left. Info.
    Reset(String),
}

impl PauseLine {
    fn log(&self) {
        match self {
            PauseLine::Started(line) => tracing::warn!("{line}"),
            PauseLine::Reset(line) => tracing::info!("{line}"),
        }
    }
}

/// What the calls of one login have spent, shared by every [`GhCli`] for the login. It is the
/// per-login state at the seam, held as `Arc<Mutex<LoginBudget>>`. It also holds each budget's
/// pause: a budget in `spent_until` refuses its commands until the pause has passed.
#[derive(Debug, Default)]
pub struct LoginBudget {
    /// Calls since `since`, by budget and command key.
    pub counts: BTreeMap<(Budget, String), u64>,
    /// GraphQL points foundryd spent since `since`.
    pub points: u64,
    /// The quota the last answer with a rate limit reported.
    pub quota: Option<Quota>,
    /// The clock reading when the current counts started.
    pub since: Option<Duration>,
    /// The budgets GitHub said are spent, and until when. A record whose time has passed stays
    /// until a call of its budget succeeds, which logs that the limit has reset.
    pub spent_until: BTreeMap<Budget, Spent>,
    /// The label writes that succeeded, by the repo they named: kept across the hours, so a
    /// count read before a write differs from one read after it.
    pub label_writes: BTreeMap<String, u64>,
}

impl LoginBudget {
    /// Counts one call of `key` in `budget` at `now`. When the hour of the counts has turned,
    /// returns the line to log for it and starts new counts; the quota is kept.
    pub fn count(
        &mut self,
        login: &str,
        now: Duration,
        budget: Budget,
        key: String,
    ) -> Option<String> {
        let mut line = None;
        match self.since {
            Some(since) if now.saturating_sub(since) >= REPORT_EVERY => {
                line = Some(hourly_line(login, self));
                self.counts.clear();
                self.points = 0;
                self.since = Some(now);
            }
            Some(_) => {}
            None => self.since = Some(now),
        }
        *self.counts.entry((budget, key)).or_insert(0) += 1;
        line
    }

    /// The refusal for a call in `budget` at `now`, while that budget is paused.
    pub fn refusal(&self, login: &str, now: Duration, budget: Budget) -> Option<TrackerError> {
        let spent = self.spent_until.get(&budget)?;
        (now < spent.until).then(|| TrackerError::Paused {
            login: login.to_string(),
            budget,
            until: spent.until_text.clone(),
        })
    }

    /// Reads how a call in `budget` ended, at `now` on the factory clock and `wall_now` on the
    /// wall clock. A spent call with no pause active starts one; an answer after a pause has
    /// passed ends it. Returns the line to log for either, for the caller to write once it has
    /// let go of the login's lock, as it does the line of [`LoginBudget::count`].
    pub fn settle(
        &mut self,
        login: &str,
        now: Duration,
        wall_now: u64,
        budget: Budget,
        ended: CallEnd,
    ) -> Option<PauseLine> {
        let pause = self.spent_until.get(&budget).map(|spent| spent.until);
        match ended {
            CallEnd::Spent | CallEnd::Throttled => {
                if pause.is_some_and(|until| now < until) {
                    return None;
                }
                let known = match (&self.quota, budget, ended) {
                    (Some(quota), Budget::Graphql, CallEnd::Spent) => parse_ts(&quota.reset_at),
                    _ => None,
                };
                let until_ms = known.filter(|reset| *reset > wall_now).unwrap_or_else(|| {
                    wall_now.saturating_add(
                        u64::try_from(UNKNOWN_RESET_WAIT.as_millis()).unwrap_or(u64::MAX),
                    )
                });
                let until_text = format_ts(until_ms);
                let line = format!(
                    "factory: GitHub's {budget} limit for {} is spent until {until_text}; no {budget} calls until then",
                    escape_line_ends(login)
                );
                self.spent_until.insert(
                    budget,
                    Spent {
                        until: now.saturating_add(Duration::from_millis(until_ms - wall_now)),
                        until_text,
                        read_at: (budget == Budget::Graphql)
                            .then(|| now.saturating_add(RATE_LIMIT_READ_EVERY)),
                    },
                );
                Some(PauseLine::Started(line))
            }
            CallEnd::Answered if pause.is_some_and(|until| now >= until) => {
                Some(self.end_pause(login, budget))
            }
            CallEnd::Answered | CallEnd::Failed => None,
        }
    }

    /// Ends the pause of `budget`, returning the line that says it has reset.
    fn end_pause(&mut self, login: &str, budget: Budget) -> PauseLine {
        self.spent_until.remove(&budget);
        PauseLine::Reset(format!(
            "factory: GitHub's {budget} limit for {} has reset",
            escape_line_ends(login)
        ))
    }

    /// Whether a call in `budget` at `now` first reads `GET /rate_limit`: the budget is
    /// GraphQL, its pause still holds, and the pause's read is due. A read that is due is
    /// claimed here, so calls that arrive together make one read between them. Returns the
    /// end of the pause the read was claimed under, which names that pause to
    /// [`LoginBudget::settle_rate_limit`].
    pub fn rate_limit_read_due(&mut self, now: Duration, budget: Budget) -> Option<Duration> {
        if budget != Budget::Graphql {
            return None;
        }
        let spent = self.spent_until.get_mut(&Budget::Graphql)?;
        let read_at = spent.read_at?;
        if now >= spent.until || now < read_at {
            return None;
        }
        spent.read_at = Some(now.saturating_add(RATE_LIMIT_READ_EVERY));
        Some(spent.until)
    }

    /// Reads the answer of a `GET /rate_limit` at `now` on the factory clock and `wall_now` on
    /// the wall clock: its GraphQL numbers as [`graphql_rate_limit`] reads them, or `None` when
    /// the read failed or the answer lacked them. It settles only the GraphQL
    /// pause it was read under, the one whose end is `claimed`: a pause that ended, or one that
    /// started while the read ran, is left as it is. GraphQL points left end that pause, and
    /// the line that says so is returned for the caller to log once it has let go of the
    /// login's lock. No points left move the pause's end to the answer's reset, with no line;
    /// a reset that has passed ends the refusals, so the next call probes. `None` changes
    /// nothing. The quota is left as the last GraphQL answer reported it.
    pub fn settle_rate_limit(
        &mut self,
        login: &str,
        claimed: Duration,
        now: Duration,
        wall_now: u64,
        numbers: Option<(u64, u64)>,
    ) -> Option<PauseLine> {
        let (remaining, reset_ms) = numbers?;
        let spent = self
            .spent_until
            .get_mut(&Budget::Graphql)
            .filter(|spent| spent.until == claimed)?;
        if remaining > 0 {
            return Some(self.end_pause(login, Budget::Graphql));
        }
        spent.until = now.saturating_add(Duration::from_millis(reset_ms.saturating_sub(wall_now)));
        spent.until_text = format_ts(reset_ms);
        None
    }

    /// Counts the call with `args` as a label write of its repo, if it is one.
    fn note_label_write(&mut self, args: &[String]) {
        if let Some(repo) = label_write_of(args) {
            *self.label_writes.entry(repo.to_owned()).or_insert(0) += 1;
        }
    }

    /// Adds the cost and keeps the quota of the `rateLimit` in a GraphQL answer, if it has one.
    /// Answers whether this answer says no points are left.
    fn note_rate_limit(&mut self, stdout: &str) -> bool {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(stdout) else {
            return false;
        };
        let Some(limit) = value.pointer("/data/rateLimit") else {
            return false;
        };
        let number = |name: &str| limit.get(name).and_then(serde_json::Value::as_u64);
        if let Some(cost) = number("cost") {
            self.points += cost;
        }
        if let (Some(remaining), Some(total), Some(reset_at)) = (
            number("remaining"),
            number("limit"),
            limit.get("resetAt").and_then(serde_json::Value::as_str),
        ) {
            self.quota = Some(Quota {
                remaining,
                limit: total,
                reset_at: reset_at.to_string(),
            });
        }
        number("remaining") == Some(0)
    }
}

/// The GraphQL points left and the reset in Unix epoch milliseconds, from the
/// `resources.graphql` of a `GET /rate_limit` answer. `None` when the answer is not JSON or
/// lacks either of them.
fn graphql_rate_limit(stdout: &str) -> Option<(u64, u64)> {
    let value = serde_json::from_str::<serde_json::Value>(stdout).ok()?;
    let graphql = value.pointer("/resources/graphql")?;
    let number = |name: &str| graphql.get(name).and_then(serde_json::Value::as_u64);
    Some((number("remaining")?, number("reset")?.checked_mul(1000)?))
}

/// The [`LoginBudget`] of each login, made once.
#[derive(Debug, Default)]
pub struct Budgets(Mutex<BTreeMap<String, Arc<Mutex<LoginBudget>>>>);

impl Budgets {
    /// The budget of `login`, the same one on every call.
    pub fn of(&self, login: &str) -> Arc<Mutex<LoginBudget>> {
        let mut all = lock(&self.0);
        all.entry(login.to_string()).or_default().clone()
    }
}

/// The line that reports what `login` spent in the hour of `budget`'s counts.
fn hourly_line(login: &str, budget: &LoginBudget) -> String {
    let calls = |kind: Budget| -> u64 {
        budget
            .counts
            .iter()
            .filter(|((of, _), _)| *of == kind)
            .map(|(_, n)| n)
            .sum()
    };
    let quota = match &budget.quota {
        Some(quota) => format!(
            "remaining {} of {}, resets {}",
            quota.remaining,
            quota.limit,
            escape_line_ends(&quota.reset_at)
        ),
        None => "remaining unknown".to_string(),
    };
    let mut keys: Vec<(&str, u64)> = budget
        .counts
        .iter()
        .map(|((_, key), n)| (key.as_str(), *n))
        .collect();
    keys.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let most: Vec<String> = keys
        .iter()
        .take(MOST)
        .map(|(key, n)| format!("{} {n}", escape_line_ends(key)))
        .collect();
    format!(
        "factory: GitHub use by {} in the last hour: graphql {} calls, {} points; rest {} calls; {quota}; most: {}",
        escape_line_ends(login),
        calls(Budget::Graphql),
        budget.points,
        calls(Budget::Rest),
        most.join(", ")
    )
}

/// The tracker for one GitHub login, through the `gh` CLI.
pub struct GhCli {
    login: String,
    token: String,
    clock: Arc<dyn Clock>,
    budget: Arc<Mutex<LoginBudget>>,
    program: PathBuf,
    wall: WallClock,
}

impl fmt::Debug for GhCli {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GhCli")
            .field("login", &self.login)
            .field("program", &self.program)
            .finish_non_exhaustive()
    }
}

impl GhCli {
    /// The tracker that acts as `login` with `token`, timing each call on `clock` and counting
    /// it in `budget`, the one every tracker for the login shares.
    pub fn new(
        login: impl Into<String>,
        token: impl Into<String>,
        clock: Arc<dyn Clock>,
        budget: Arc<Mutex<LoginBudget>>,
    ) -> Self {
        Self {
            login: login.into(),
            token: token.into(),
            clock,
            budget,
            program: PathBuf::from("gh"),
            wall: Arc::new(system_ms),
        }
    }

    /// The budget this tracker counts in, shared by every tracker for its login.
    pub fn budget(&self) -> &Arc<Mutex<LoginBudget>> {
        &self.budget
    }

    /// The same tracker running `program` in place of `gh`, for tests.
    pub fn with_program(mut self, program: impl Into<PathBuf>) -> Self {
        self.program = program.into();
        self
    }

    /// The same tracker reading the wall clock from `wall`, which GitHub's reset times are
    /// compared with, for tests.
    pub fn with_wall(mut self, wall: WallClock) -> Self {
        self.wall = wall;
        self
    }

    /// The login the calls act as.
    pub fn login(&self) -> &str {
        &self.login
    }

    /// Reads `gh api rate_limit` with the login's token while its GraphQL budget is paused, and
    /// settles the pause whose end is `claimed` by the answer. The read is neither counted nor
    /// refused: GitHub does not charge it. A read that fails is logged at debug and changes
    /// nothing.
    fn read_rate_limit(&self, claimed: Duration) {
        // Issue #481 chose this read. Follow-up #495 amends P2d D7, which says
        // "Never REST `/rate_limit`".
        let args = ["api".to_string(), "rate_limit".to_string()];
        let numbers = match finish(&args, self.run(&args)) {
            Ok(stdout) => {
                let numbers = graphql_rate_limit(&stdout);
                if numbers.is_none() {
                    tracing::debug!(
                        "factory: GitHub's rate limit for {} answered without GraphQL's numbers",
                        escape_line_ends(&self.login)
                    );
                }
                numbers
            }
            Err(error) => {
                tracing::debug!(
                    "factory: reading GitHub's rate limit for {} failed: {error}",
                    escape_line_ends(&self.login)
                );
                None
            }
        };
        let line = lock(&self.budget).settle_rate_limit(
            &self.login,
            claimed,
            self.clock.now(),
            (self.wall)(),
            numbers,
        );
        if let Some(line) = line {
            line.log();
        }
    }

    /// The command for one call: the token and the settings that keep `gh` from prompting, and
    /// no other host or token that the daemon's environment may hold.
    fn command(&self, args: &[String]) -> Command {
        let mut command = Command::new(&self.program);
        crate::git_auth::gh_without_prompts(&mut command);
        command
            .args(args)
            .env(crate::git_auth::GH_TOKEN_VAR, &self.token)
            // Another host or token in the daemon's environment would act as someone else.
            .env_remove("GH_HOST")
            .env_remove("GH_ENTERPRISE_TOKEN")
            .env_remove("GITHUB_ENTERPRISE_TOKEN")
            .env_remove("GITHUB_TOKEN");
        command
    }

    /// Runs the program once with `args` and the token in its environment. The call is killed,
    /// with everything it started, once [`LIMIT`] has passed on the clock before `gh` has
    /// exited and closed its output.
    fn run(&self, args: &[String]) -> Answer {
        // Without a token `gh` would use `GITHUB_TOKEN` or the machine's stored login.
        if self.token.trim().is_empty() {
            return Answer::NotStarted(format!("no token for {}", self.login));
        }
        // The OS refuses such an argument with an error that quotes it, and it could be a body.
        if args.iter().any(|arg| arg.contains('\0')) {
            return Answer::NotStarted("an argument contains a NUL byte".into());
        }
        let (mut command, stdin) = match long_field_as_stdin(args) {
            Some((short, value)) => (self.command(&short), Some(value)),
            None => (self.command(args), None),
        };
        let ran = process::run_bounded(
            &mut command,
            LIMIT,
            OUTPUT_LIMIT + 1,
            self.clock.as_ref(),
            stdin,
        );
        match ran {
            process::Ran::Exit { held: true, .. } => Answer::TimedOut,
            process::Ran::Exit { stdout, .. } if stdout.len() > OUTPUT_LIMIT => Answer::TooLarge,
            process::Ran::Exit {
                code,
                stdout,
                mut stderr,
                ..
            } => {
                stderr.truncate(OUTPUT_LIMIT);
                Answer::Exit {
                    status: code,
                    stdout: String::from_utf8_lossy(&stdout).into_owned(),
                    stderr: String::from_utf8_lossy(&stderr).into_owned(),
                }
            }
            process::Ran::TimedOut => Answer::TimedOut,
            process::Ran::NotStarted(error) => Answer::NotStarted(error.to_string()),
        }
    }
}

impl Gh for GhCli {
    fn gh(&self, args: &[String]) -> Result<String, TrackerError> {
        let kind = budget_of(args);
        let claimed = lock(&self.budget).rate_limit_read_due(self.clock.now(), kind);
        if let Some(claimed) = claimed {
            self.read_rate_limit(claimed);
        }
        let line = {
            let mut budget = lock(&self.budget);
            if let Some(refused) = budget.refusal(&self.login, self.clock.now(), kind) {
                return Err(refused);
            }
            budget.count(&self.login, self.clock.now(), kind, command_key(args))
        };
        if let Some(line) = line {
            tracing::info!("{line}");
        }
        let answer = self.run(args);
        let mut no_points_left = false;
        if api_path(args) == Some("graphql")
            && let Answer::Exit { stdout, .. } = &answer
        {
            no_points_left = lock(&self.budget).note_rate_limit(stdout);
        }
        let result = finish(args, answer);
        let ended = match &result {
            Err(TrackerError::RateLimited { stderr, .. })
                if !secondary_limit(stderr)
                    && api_path(args).is_some_and(|path| path.starts_with("search/")) =>
            {
                CallEnd::Failed
            }
            Err(TrackerError::RateLimited { stderr, .. }) if secondary_limit(stderr) => {
                CallEnd::Throttled
            }
            Err(TrackerError::RateLimited { .. }) => CallEnd::Spent,
            _ if no_points_left => CallEnd::Spent,
            Ok(_) => CallEnd::Answered,
            Err(_) => CallEnd::Failed,
        };
        let pause =
            lock(&self.budget).settle(&self.login, self.clock.now(), (self.wall)(), kind, ended);
        if let Some(pause) = pause {
            pause.log();
        }
        if result.is_ok() {
            lock(&self.budget).note_label_write(args);
        }
        result
    }

    fn label_writes(&self, repo: &str) -> u64 {
        lock(&self.budget)
            .label_writes
            .get(repo)
            .copied()
            .unwrap_or(0)
    }
}

/// Fake `gh` programs, for the tests of the crate that run a real [`GhCli`].
#[cfg(test)]
#[cfg(not(macos_check))]
pub(crate) mod testing {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    /// The wall clock's reading, in milliseconds, where the pause tests start.
    pub(crate) const WALL0: u64 = 1_795_000_000_000;

    /// A `gh` at `dir/gh` that runs `body` with `sh`.
    pub(crate) fn fake_gh(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("gh");
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// A `gh` that records each call in `calls.log` beside it and rate limits a budget while
    /// `limited-rest` or `limited-graphql` exists (see [`limit`]), printing that file on stderr
    /// or, when it is empty, GitHub's primary-limit error; any other call prints `answer` when
    /// that file exists, else `ok`.
    ///
    /// `gh api rate_limit`, which GitHub does not charge, is recorded in `rate-limit.log` with
    /// the token it ran with, never in `calls.log`, and is never limited: it prints
    /// `rate-limit` when that file exists, else fails as an HTTP 502.
    pub(crate) fn limiting_gh(dir: &Path) -> PathBuf {
        fake_gh(
            dir,
            r#"d=$(dirname "$0")
if [ "$1" = api ] && [ "$2" = rate_limit ]; then
  echo "$GH_TOKEN" >> "$d/rate-limit.log"
  if [ -f "$d/rate-limit" ]; then cat "$d/rate-limit"; exit 0; fi
  echo 'HTTP 502: Bad Gateway (https://api.github.com/rate_limit)' >&2; exit 1
fi
echo "$@" >> "$d/calls.log"
if [ "$1" = api ] && [ "$2" != graphql ]; then kind=rest; else kind=graphql; fi
if [ -s "$d/limited-$kind" ]; then cat "$d/limited-$kind" >&2; exit 1; fi
if [ -f "$d/limited-$kind" ]; then echo 'gh: API rate limit exceeded (HTTP 403)' >&2; exit 1; fi
if [ -f "$d/answer" ]; then cat "$d/answer"; exit 0; fi
echo ok"#,
        )
    }

    /// How many calls the `gh` in `dir` has recorded.
    pub(crate) fn calls_in(dir: &Path) -> usize {
        fs::read_to_string(dir.join("calls.log")).map_or(0, |log| log.lines().count())
    }

    /// Makes the [`limiting_gh`] in `dir` rate limit the budget `name` (`rest` or `graphql`)
    /// with `stderr` as gh's error.
    pub(crate) fn limit_saying(dir: &Path, name: &str, stderr: &str) {
        fs::write(dir.join(format!("limited-{name}")), stderr).unwrap();
    }

    /// Makes the [`limiting_gh`] in `dir` rate limit the budget `name` (`rest` or `graphql`),
    /// or stop.
    pub(crate) fn limit(dir: &Path, name: &str, on: bool) {
        let file = dir.join(format!("limited-{name}"));
        if on {
            fs::write(file, "").unwrap();
        } else {
            let _ = fs::remove_file(file);
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    use nix::unistd::Pid;

    use super::testing::{WALL0, calls_in, fake_gh, limit, limit_saying, limiting_gh};
    use super::*;
    use crate::clock::FakeClock;

    const TOKEN: &str = "ghp_madeUpToken1234567890abcdefABCDEF";

    fn args(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|part| part.to_string()).collect()
    }

    fn gh_at(program: &Path, clock: Arc<dyn Clock>) -> GhCli {
        GhCli::new("rawphp", TOKEN, clock, Budgets::default().of("rawphp")).with_program(program)
    }

    fn counts_of(budget: &Arc<Mutex<LoginBudget>>) -> BTreeMap<(Budget, String), u64> {
        budget.lock().unwrap().counts.clone()
    }

    fn count(budget: &Arc<Mutex<LoginBudget>>, kind: Budget, key: &str) -> u64 {
        counts_of(budget)
            .get(&(kind, key.to_string()))
            .copied()
            .unwrap_or(0)
    }

    #[test]
    fn each_command_has_a_budget_and_a_key() {
        let long_since = "api repos/o/r/issues/5/comments?since=2026-01-01T00:00:00Z&per_page=100";
        for (call, budget, key) in [
            ("issue list --repo o/r", Budget::Graphql, "issue list"),
            ("issue view 5", Budget::Graphql, "issue view"),
            ("issue edit 5 --add-label x", Budget::Graphql, "issue edit"),
            ("pr view 7", Budget::Graphql, "pr view"),
            ("release list", Budget::Graphql, "release list"),
            ("api graphql -f query=x", Budget::Graphql, "api graphql"),
            (
                "api repos/o/r/issues/5/dependencies/blocked_by",
                Budget::Rest,
                "api repos/o/r/issues/N/dependencies/blocked_by",
            ),
            (long_since, Budget::Rest, "api repos/o/r/issues/N/comments"),
            (
                "api -X PATCH repos/o/r/issues/comments/123 -f body=secret",
                Budget::Rest,
                "api repos/o/r/issues/comments/N",
            ),
            (
                "api --method=PATCH -H Accept:x repos/o/r/issues/comments/123 -f body=secret",
                Budget::Rest,
                "api repos/o/r/issues/comments/N",
            ),
            ("label create --repo o/r", Budget::Rest, "label create"),
            ("auth status", Budget::Rest, "auth status"),
            (
                "api -f body=secret repos/o/r/issues/comments/1",
                Budget::Rest,
                "api repos/o/r/issues/comments/N",
            ),
            ("api -F x=1 --jq .a graphql", Budget::Graphql, "api graphql"),
        ] {
            let call: Vec<String> = call.split(' ').map(String::from).collect();
            assert_eq!(budget_of(&call), budget, "{call:?}");
            assert_eq!(command_key(&call), key, "{call:?}");
            assert!(!command_key(&call).contains("secret"));
        }
        assert_eq!(command_key(&args(&["version"])), "version");
    }

    #[test]
    fn one_login_has_one_budget_and_each_login_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_gh(dir.path(), "echo ok");
        let budgets = Budgets::default();
        let clock: Arc<dyn Clock> = Arc::new(FakeClock::new());
        let make = |login: &str| {
            GhCli::new(login, TOKEN, clock.clone(), budgets.of(login)).with_program(&program)
        };
        make("tomkaczocha")
            .gh(&args(&["issue", "view", "1"]))
            .unwrap();
        make("tomkaczocha")
            .gh(&args(&["issue", "view", "2"]))
            .unwrap();
        make("rawphp").gh(&args(&["issue", "view", "3"])).unwrap();
        assert!(Arc::ptr_eq(
            &budgets.of("tomkaczocha"),
            &budgets.of("tomkaczocha")
        ));
        assert_eq!(
            count(&budgets.of("tomkaczocha"), Budget::Graphql, "issue view"),
            2
        );
        assert_eq!(
            count(&budgets.of("rawphp"), Budget::Graphql, "issue view"),
            1
        );
    }

    #[test]
    fn a_failing_call_is_counted() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_gh(dir.path(), "echo boom >&2; exit 1");
        let budget = Budgets::default().of("rawphp");
        let gh = GhCli::new("rawphp", TOKEN, Arc::new(FakeClock::new()), budget.clone())
            .with_program(&program);
        gh.gh(&args(&["api", "repos/o/r/issues/5"])).unwrap_err();
        assert_eq!(count(&budget, Budget::Rest, "api repos/o/r/issues/N"), 1);
    }

    #[test]
    fn graphql_points_and_quota_come_from_rate_limit() {
        let dir = tempfile::tempdir().unwrap();
        let answer = dir.path().join("answer");
        let program = fake_gh(dir.path(), &format!("cat '{}'", answer.display()));
        let budget = Budgets::default().of("rawphp");
        let gh = GhCli::new("rawphp", TOKEN, Arc::new(FakeClock::new()), budget.clone())
            .with_program(&program);
        let call = args(&["api", "graphql", "-f", "query=x"]);
        let limited = |cost: u64, remaining: u64| {
            format!(
                r#"{{"data":{{"rateLimit":{{"cost":{cost},"remaining":{remaining},"limit":5000,"resetAt":"2026-11-28T12:00:00Z"}}}}}}"#
            )
        };
        fs::write(&answer, limited(2, 4990)).unwrap();
        gh.gh(&call).unwrap();
        {
            let held = budget.lock().unwrap();
            assert_eq!(held.points, 2);
            let quota = held.quota.as_ref().unwrap();
            assert_eq!(
                (quota.remaining, quota.limit, quota.reset_at.as_str()),
                (4990, 5000, "2026-11-28T12:00:00Z")
            );
        }
        fs::write(&answer, limited(3, 4987)).unwrap();
        gh.gh(&call).unwrap();
        assert_eq!(budget.lock().unwrap().points, 5);
        assert_eq!(
            budget.lock().unwrap().quota.as_ref().unwrap().remaining,
            4987
        );
        let rest = args(&["api", "repos/o/r"]);
        fs::write(&answer, limited(7, 100)).unwrap();
        gh.gh(&rest).unwrap();
        {
            let held = budget.lock().unwrap();
            assert_eq!(held.points, 5);
            assert_eq!(held.quota.as_ref().unwrap().remaining, 4987);
        }
        for other in [r#"{"data":{"viewer":{"login":"x"}}}"#, "not json at all"] {
            fs::write(&answer, other).unwrap();
            gh.gh(&call).unwrap();
            let held = budget.lock().unwrap();
            assert_eq!(held.points, 5, "{other}");
            assert_eq!(held.quota.as_ref().unwrap().remaining, 4987, "{other}");
        }
    }

    #[test]
    fn a_failed_graphql_answer_still_spends_its_points_but_one_cut_short_adds_none() {
        const LIMITED: &str = r#"{"data":{"rateLimit":{"cost":6,"remaining":4000,"limit":5000,"resetAt":"2026-11-28T12:00:00Z"}}}"#;
        let call = args(&["api", "graphql", "-f", "query=x"]);
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(FakeClock::new());
        let budget = Budgets::default().of("rawphp");
        let gh_running = |body: &str| {
            GhCli::new("rawphp", TOKEN, clock.clone(), budget.clone())
                .with_program(fake_gh(dir.path(), body))
        };

        // GitHub charges a GraphQL answer that carries errors, so its points are spent.
        let failed = gh_running(&format!(
            "echo '{LIMITED}'; echo 'GraphQL: Something' >&2; exit 1"
        ));
        failed.gh(&call).unwrap_err();
        {
            let held = budget.lock().unwrap();
            assert_eq!(held.points, 6);
            assert_eq!(held.quota.as_ref().unwrap().remaining, 4000);
        }

        let too_large = gh_running(&format!(
            "echo '{LIMITED}'; head -c {} /dev/zero",
            OUTPUT_LIMIT
        ));
        too_large.gh(&call).unwrap_err();

        let started = dir.path().join("started");
        let hangs = gh_running(&format!(
            "echo '{LIMITED}'; echo $$ > '{}'; sleep 47.3191 & wait",
            started.display()
        ));
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(hangs.gh(&call));
        });
        pid_in(&started);
        clock.advance(Duration::from_secs(30));
        let timed_out = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("killed once 30 s passed on the clock");
        assert!(
            matches!(timed_out, Err(TrackerError::Timeout { .. })),
            "{timed_out:?}"
        );

        let held = budget.lock().unwrap();
        assert_eq!(held.points, 6);
        assert_eq!(held.quota.as_ref().unwrap().remaining, 4000);
        assert_eq!(
            held.counts[&(Budget::Graphql, "api graphql".to_string())],
            3
        );
    }

    #[test]
    fn points_restart_with_the_hour_and_the_quota_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_gh(
            dir.path(),
            r#"echo '{"data":{"rateLimit":{"cost":4,"remaining":4990,"limit":5000,"resetAt":"2026-11-28T12:00:00Z"}}}'"#,
        );
        let clock = Arc::new(FakeClock::new());
        let budget = Budgets::default().of("rawphp");
        let gh = GhCli::new("rawphp", TOKEN, clock.clone(), budget.clone()).with_program(&program);
        let logged = crate::test_log::Logged::default();
        let _capture = logged.capture();
        let call = args(&["api", "graphql", "-f", "query=x"]);
        gh.gh(&call).unwrap();
        clock.advance(Duration::from_secs(3600));
        gh.gh(&call).unwrap();
        let text = logged.text();
        assert!(text.contains("4 points"), "{text}");
        assert!(text.contains("remaining 4990 of 5000"), "{text}");
        let held = budget.lock().unwrap();
        assert_eq!(held.points, 4);
        assert_eq!(held.quota.as_ref().unwrap().remaining, 4990);
    }

    #[test]
    fn a_label_write_is_an_edit_of_labels_a_close_or_a_reopen_and_names_its_repo() {
        for (call, repo) in [
            (
                "issue edit 5 --repo o/r --add-label factory:triage",
                Some("o/r"),
            ),
            (
                "issue edit 5 --repo o/r --remove-label factory:ready",
                Some("o/r"),
            ),
            (
                "issue edit 5 --repo o/r --add-label factory:building --remove-label factory:triage",
                Some("o/r"),
            ),
            ("issue edit 5 -R o/r --add-label=factory:stuck", Some("o/r")),
            ("issue close 5 --repo o/r", Some("o/r")),
            ("issue reopen 5 --repo o/r", Some("o/r")),
            ("issue edit 5 --repo o/r --add-assignee rawphp", None),
            ("issue edit 5 --repo o/r --remove-assignee rawphp", None),
            ("issue comment 5 --repo o/r --body x", None),
            ("issue view 5 --repo o/r --json labels", None),
            ("pr edit 5 --repo o/r --add-label factory:ready", None),
            ("issue edit 5 --add-label factory:ready", None),
            ("api repos/o/r/issues/5/labels -X POST", None),
        ] {
            let parts: Vec<&str> = call.split(' ').collect();
            assert_eq!(label_write_of(&args(&parts)), repo, "{call}");
        }
    }

    #[test]
    fn only_a_label_write_that_succeeded_is_counted_for_its_repo() {
        let dir = tempfile::tempdir().unwrap();
        let answer = dir.path().join("status");
        let program = fake_gh(dir.path(), &format!("exit $(cat '{}')", answer.display()));
        let budget = Budgets::default().of("rawphp");
        let gh = GhCli::new("rawphp", TOKEN, Arc::new(FakeClock::new()), budget.clone())
            .with_program(&program);
        let edit = args(&[
            "issue",
            "edit",
            "5",
            "--repo",
            "o/r",
            "--add-label",
            "factory:triage",
        ]);
        fs::write(&answer, "0").unwrap();
        gh.gh(&edit).unwrap();
        gh.gh(&args(&["issue", "close", "6", "--repo", "o/r"]))
            .unwrap();
        gh.gh(&args(&["issue", "reopen", "6", "--repo", "o/s"]))
            .unwrap();
        gh.gh(&args(&[
            "issue", "comment", "6", "--repo", "o/r", "--body", "x",
        ]))
        .unwrap();
        fs::write(&answer, "1").unwrap();
        gh.gh(&edit).unwrap_err();
        assert_eq!(
            budget.lock().unwrap().label_writes,
            BTreeMap::from([("o/r".to_string(), 2), ("o/s".to_string(), 1)])
        );
        assert_eq!(gh.label_writes("o/r"), 2);
        assert_eq!(gh.label_writes("o/s"), 1);
        assert_eq!(gh.label_writes("o/t"), 0);
    }

    #[test]
    fn the_hour_turning_keeps_the_label_writes() {
        let mut budget = LoginBudget::default();
        budget.label_writes.insert("o/r".into(), 3);
        budget.count(
            "rawphp",
            Duration::ZERO,
            Budget::Graphql,
            "issue view".into(),
        );
        let line = budget.count(
            "rawphp",
            Duration::from_secs(3600),
            Budget::Graphql,
            "issue view".into(),
        );
        assert!(line.is_some());
        assert_eq!(budget.label_writes["o/r"], 3);
    }

    #[test]
    fn counting_turns_the_hour_at_sixty_minutes() {
        let mut budget = LoginBudget::default();
        let call = |budget: &mut LoginBudget, minutes: u64| {
            budget.count(
                "rawphp",
                Duration::from_secs(minutes * 60),
                Budget::Graphql,
                "issue view".into(),
            )
        };
        assert_eq!(call(&mut budget, 0), None);
        assert_eq!(call(&mut budget, 59), None);
        budget.points = 3;
        let line = call(&mut budget, 60).unwrap();
        assert!(line.contains("graphql 2 calls, 3 points"), "{line}");
        assert_eq!(budget.points, 0);
        assert_eq!(budget.counts.values().sum::<u64>(), 1);
        assert_eq!(budget.since, Some(Duration::from_secs(3600)));
    }

    fn quota_budget() -> LoginBudget {
        let mut budget = LoginBudget::default();
        budget
            .counts
            .insert((Budget::Graphql, "issue view".into()), 40);
        budget
            .counts
            .insert((Budget::Graphql, "api graphql".into()), 3);
        budget
            .counts
            .insert((Budget::Rest, "api repos/o/r/issues/N".into()), 7);
        budget.points = 12;
        budget
    }

    #[test]
    fn the_hourly_line_reads_exactly() {
        let mut budget = quota_budget();
        assert_eq!(
            hourly_line("rawphp", &budget),
            "factory: GitHub use by rawphp in the last hour: graphql 43 calls, 12 points; \
             rest 7 calls; remaining unknown; \
             most: issue view 40, api repos/o/r/issues/N 7, api graphql 3"
        );
        budget.quota = Some(Quota {
            remaining: 4900,
            limit: 5000,
            reset_at: "2026-11-28T12:00:00Z".into(),
        });
        assert_eq!(
            hourly_line("rawphp", &budget),
            "factory: GitHub use by rawphp in the last hour: graphql 43 calls, 12 points; \
             rest 7 calls; remaining 4900 of 5000, resets 2026-11-28T12:00:00Z; \
             most: issue view 40, api repos/o/r/issues/N 7, api graphql 3"
        );
    }

    #[test]
    fn the_hourly_line_names_five_keys_at_most_and_breaks_ties_by_key() {
        let mut budget = LoginBudget::default();
        for (key, n) in [
            ("pr d", 1),
            ("pr a", 1),
            ("pr c", 1),
            ("pr b", 1),
            ("pr f", 1),
            ("pr e", 1),
            ("pr z", 9),
        ] {
            budget.counts.insert((Budget::Graphql, key.into()), n);
        }
        let line = hourly_line("rawphp", &budget);
        assert!(
            line.ends_with("most: pr z 9, pr a 1, pr b 1, pr c 1, pr d 1"),
            "{line}"
        );
    }

    #[test]
    fn the_line_comes_with_the_first_call_after_an_hour_and_only_once() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_gh(dir.path(), "echo ok");
        let clock = Arc::new(FakeClock::new());
        let budget = Budgets::default().of("rawphp");
        let gh = GhCli::new("rawphp", TOKEN, clock.clone(), budget.clone()).with_program(&program);
        let logged = crate::test_log::Logged::default();
        let _capture = logged.capture();
        let call = args(&["issue", "view", "1"]);
        gh.gh(&call).unwrap();
        clock.advance(Duration::from_secs(59 * 60));
        gh.gh(&call).unwrap();
        assert!(
            !logged.text().contains("GitHub use by"),
            "{}",
            logged.text()
        );
        clock.advance(Duration::from_secs(60));
        gh.gh(&call).unwrap();
        let text = logged.text();
        assert_eq!(text.matches("GitHub use by").count(), 1, "{text}");
        assert!(text.contains("INFO"), "{text}");
        assert!(text.contains("graphql 2 calls"), "{text}");
        assert_eq!(count(&budget, Budget::Graphql, "issue view"), 1);
        gh.gh(&call).unwrap();
        assert_eq!(logged.text().matches("GitHub use by").count(), 1);
    }

    #[test]
    fn the_line_holds_no_token_title_or_body() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_gh(
            dir.path(),
            r#"echo '{"title":"Secret plan ghp_titleLeak","body":"Body text xyzzy"}'"#,
        );
        let clock = Arc::new(FakeClock::new());
        let budget = Budgets::default().of("rawphp");
        let gh = GhCli::new("rawphp", TOKEN, clock.clone(), budget).with_program(&program);
        let logged = crate::test_log::Logged::default();
        let _capture = logged.capture();
        let call = args(&[
            "api",
            "-X",
            "PATCH",
            "repos/o/r/issues/comments/9",
            "-f",
            "body=Body text xyzzy",
        ]);
        gh.gh(&call).unwrap();
        clock.advance(Duration::from_secs(3600));
        gh.gh(&call).unwrap();
        let text = logged.text();
        assert!(text.contains("GitHub use by rawphp"), "{text}");
        for secret in [TOKEN, "Secret plan", "ghp_titleLeak", "Body text", "xyzzy"] {
            assert!(!text.contains(secret), "{secret} in {text}");
        }
    }

    #[test]
    fn each_other_failure_says_its_kind() {
        let call = args(&["api", "user"]);
        let kind = |result: Result<String, TrackerError>| match result.unwrap_err() {
            TrackerError::Other { kind, .. } => kind,
            other => panic!("not Other: {other}"),
        };
        for (answer, want) in [
            (
                Answer::NotStarted("no such file".into()),
                OtherKind::NotStarted,
            ),
            (
                Answer::fail(127, "sh: gh: not found"),
                OtherKind::NotStarted,
            ),
            (Answer::fail(126, ""), OtherKind::NotStarted),
            (Answer::TooLarge, OtherKind::NoAnswer),
            (Answer::fail(1, "boom"), OtherKind::Failed),
            (Answer::signal_killed(), OtherKind::NoAnswer),
        ] {
            assert_eq!(kind(finish(&call, answer.clone())), want, "{answer:?}");
        }
        assert_eq!(kind(Err(parse_error(&call, "a user"))), OtherKind::Parse);
        assert_eq!(
            kind(Err(invalid_argument("../x", "a branch name"))),
            OtherKind::InvalidArgument
        );
    }

    /// The call `gh pr ready --undo` prints its failures for, as gh 2.105.0 words them.
    fn undo(slug: &str) -> Vec<String> {
        args(&["pr", "ready", "12", "--repo", slug, "--undo"])
    }

    /// The kind `finish` gives `gh pr ready --undo` on `slug` exiting with `status` and
    /// `stderr`, with the message it words.
    fn failed(slug: &str, status: Option<i32>, stderr: &str) -> (OtherKind, String) {
        let answer = Answer::Exit {
            status,
            stdout: String::new(),
            stderr: stderr.into(),
        };
        match finish(&undo(slug), answer).unwrap_err() {
            TrackerError::Other { kind, message } => (kind, message),
            other => panic!("not a failure of gh: {other}"),
        }
    }

    /// Asserts each of `stderrs` on a `gh` exiting with status 1 is `want`, with the words a
    /// failure of `gh` has always had.
    fn assert_kind(want: OtherKind, stderrs: &[&str]) {
        for stderr in stderrs {
            let (kind, message) = failed("acme/widgets", Some(1), stderr);
            assert_eq!(kind, want, "{stderr}");
            assert_eq!(
                message,
                format!(
                    "`gh pr ready 12 --repo acme/widgets --undo` exited with status 1: {}",
                    stderr.trim_end()
                )
            );
        }
    }

    /// Foundry's own: a call a signal ended.
    #[test]
    fn a_call_a_signal_ended_is_no_answer() {
        let (kind, message) = failed("acme/widgets", None, "");
        assert_eq!(kind, OtherKind::NoAnswer);
        assert_eq!(
            message,
            "`gh pr ready 12 --repo acme/widgets --undo` exited with status -1: "
        );
    }

    /// Foundry's own: an answer over the output limit.
    #[test]
    fn an_answer_over_the_output_limit_is_no_answer() {
        let error = finish(&undo("acme/widgets"), Answer::TooLarge).unwrap_err();
        assert_eq!(
            error,
            TrackerError::Other {
                kind: OtherKind::NoAnswer,
                message: format!(
                    "`gh pr ready 12 --repo acme/widgets --undo` printed more than \
                     {OUTPUT_LIMIT} bytes"
                ),
            }
        );
    }

    /// gh's `printError`: a `*net.DNSError` anywhere in the chain.
    #[test]
    fn error_connecting_to_a_host_is_no_answer() {
        assert_kind(
            OtherKind::NoAnswer,
            &[
                "error connecting to api.github.com\ncheck your internet connection or https://githubstatus.com",
                "error connecting to github.example.com\n",
            ],
        );
    }

    /// Go's `*url.Error`: `urlErrorOp`'s method, the quoted `http` or `https` URL, then any
    /// cause. One that is not (no such method, no cause, no web URL) is a refusal.
    #[test]
    fn a_go_url_error_is_no_answer() {
        assert_kind(
            OtherKind::NoAnswer,
            &[
                "Post \"https://api.github.com/graphql\": dial tcp 140.82.112.5:443: connect: connection refused",
                "Post \"https://api.github.com/graphql\": net/http: TLS handshake timeout",
                "Post \"https://api.github.com/graphql\": context deadline exceeded (Client.Timeout exceeded while awaiting headers)",
                "Get \"https://api.github.com\": EOF",
                "Get \"http://github.example.com/api/v3\": EOF",
                "Get \"https://api.github.com/repos/acme/widgets\": something nobody has worded yet",
            ],
        );
        assert_kind(
            OtherKind::Failed,
            &[
                "POST \"https://api.github.com/graphql\": EOF",
                "get \"https://api.github.com\": EOF",
                "Post \"https://api.github.com/graphql\"",
                "Get \"ftp://example.com\": EOF",
                "Post https://api.github.com/graphql: EOF",
            ],
        );
    }

    /// go-gh's `HTTPError` on the lookup before the mutation: a 5xx is no answer, any other
    /// status GitHub's refusal. A status not of three digits is no status.
    #[test]
    fn go_gh_s_http_5xx_is_no_answer() {
        assert_kind(
            OtherKind::NoAnswer,
            &[
                "HTTP 502: Bad Gateway (https://api.github.com/graphql)",
                "HTTP 503 (https://api.github.com/graphql)",
                "HTTP 500",
                "HTTP 504: Gateway Timeout",
            ],
        );
        assert_kind(
            OtherKind::Failed,
            &[
                "HTTP 422: Unprocessable Entity",
                "HTTP 403: Resource not accessible",
                "HTTP 5xx",
                "HTTP 5021",
                "HTTP 50",
                "see HTTP 5 docs",
            ],
        );
    }

    /// `ready.go`'s `API call failed: ` around the mutation: a 5xx in shurcooL-graphql's words,
    /// or any inner text but `non-200 OK status code: <n>` and `GraphQL:`, is no answer.
    #[test]
    fn api_call_failed_around_no_answer_from_github_is_no_answer() {
        assert_kind(
            OtherKind::NoAnswer,
            &[
                "API call failed: non-200 OK status code: 502 Bad Gateway body: \"\"",
                "API call failed: non-200 OK status code: 504 Gateway Timeout body: \"<html></html>\"",
                "API call failed: Post \"https://api.github.com/graphql\": http2: stream error: stream ID 3; INTERNAL_ERROR; received from peer",
                "API call failed: read tcp 10.0.0.2:50000->140.82.112.6:443: read: connection reset by peer",
                "API call failed: unexpected EOF",
                "API call failed: invalid character '<' looking for beginning of value",
                "API call failed: something nobody has worded yet",
            ],
        );
        assert_kind(
            OtherKind::Failed,
            &[
                "API call failed: GraphQL: Resource not accessible by integration (convertPullRequestToDraft)",
                "API call failed: GraphQL: Pull request is already merged",
                "API call failed: non-200 OK status code: 403 Forbidden body: \"{}\"",
                "API call failed: non-200 OK status code: 422 Unprocessable Entity body: \"\"",
            ],
        );
    }

    /// A shape no wrapper names is a refusal, the runner's reading: Go's bare transport errors
    /// outside `API call failed: ` and a `*url.Error` (what a lookup whose answer was cut short
    /// prints) included, and a wrapper's words that do not start what `gh` said.
    #[test]
    fn a_failure_in_a_shape_no_wrapper_names_is_a_refusal() {
        assert_kind(
            OtherKind::Failed,
            &[
                "boom",
                "",
                "something nobody has worded yet",
                "GraphQL: Pull request is already closed",
                "unknown flag: --undo",
                "read tcp 10.0.0.2:5000->140.82.112.5:443: connection reset by peer",
                "unexpected EOF",
                "boom: API call failed: unexpected EOF",
                "the lookup said HTTP 502",
                "x error connecting to api.github.com",
            ],
        );
    }

    /// Only what `gh` said is read, never the command text: a repo whose name holds a wrapper's
    /// words does not make a refusal no answer.
    #[test]
    fn a_refusal_is_not_no_answer_whatever_the_repo_is_called() {
        for slug in [
            "acme/kafka-connect",
            "rustls/rustls",
            "x/network-tools",
            "a/eof-tools",
            "c/dial-tcp",
            "d/tls-proxy",
        ] {
            for status in [Some(1), Some(2)] {
                assert_eq!(failed(slug, status, "boom").0, OtherKind::Failed, "{slug}");
            }
        }
    }

    // The runner's "runs gh with the config dir, a 60 s limit and separate stderr on every
    // call": Foundry gives the token in the environment and a 30 s limit.
    #[test]
    fn runs_gh_with_the_token_in_its_environment_a_30_s_limit_and_separate_stderr_on_every_call() {
        let dir = tempfile::tempdir().unwrap();
        let seen = dir.path().join("seen");
        let program = fake_gh(
            dir.path(),
            &format!(
                "for a in \"$@\"; do printf '%s\\n' \"$a\" >> '{seen}.args'; done\n\
                 printf '%s' \"$GH_TOKEN\" > '{seen}.token'\n\
                 printf 'warning' >&2\n\
                 printf '[]'",
                seen = seen.display()
            ),
        );
        let gh = gh_at(&program, Arc::new(FakeClock::new()));
        let call = args(&["issue", "list", "--repo", "rawphp/softfac"]);
        assert_eq!(gh.gh(&call).unwrap(), "[]");
        assert_eq!(
            fs::read_to_string(format!("{}.token", seen.display())).unwrap(),
            TOKEN
        );
        let argv = fs::read_to_string(format!("{}.args", seen.display())).unwrap();
        assert_eq!(argv, "issue\nlist\n--repo\nrawphp/softfac\n");
        assert_eq!(LIMIT, Duration::from_secs(30));
        assert_eq!(OUTPUT_LIMIT, 8 * 1024 * 1024);
    }

    #[test]
    fn the_token_is_in_no_argument() {
        let dir = tempfile::tempdir().unwrap();
        let seen = dir.path().join("argv");
        let program = fake_gh(
            dir.path(),
            &format!("printf '%s\\n' \"$0\" \"$@\" > '{}'", seen.display()),
        );
        let gh = gh_at(&program, Arc::new(FakeClock::new()));
        gh.gh(&args(&["api", "user"])).unwrap();
        let argv = fs::read_to_string(&seen).unwrap();
        assert!(!argv.contains(TOKEN), "{argv}");
        assert!(argv.ends_with("api\nuser\n"), "{argv}");
    }

    /// The token is in neither the message nor the debug form of `error`.
    fn assert_no_token(error: &TrackerError) {
        assert!(!error.to_string().contains(TOKEN), "{error}");
        assert!(!format!("{error:?}").contains(TOKEN), "{error:?}");
    }

    #[test]
    fn a_gh_that_sleeps_is_killed_at_30_seconds_on_the_fake_clock_and_is_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let gpid_file = dir.path().join("gpid");
        // A distinctive duration, so a stray is easy to tell from any other sleep.
        let program = fake_gh(
            dir.path(),
            &format!(
                "echo $$ > '{}'\nsleep 47.3191 &\necho $! > '{}'\nwait\necho late",
                pid_file.display(),
                gpid_file.display()
            ),
        );
        let clock = Arc::new(FakeClock::new());
        let gh = gh_at(&program, clock.clone());
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(gh.gh(&args(&["issue", "list", "--repo", "rawphp/softfac"])));
        });

        let pid = pid_in(&pid_file);
        let gpid = pid_in(&gpid_file);
        // The sleeper is in the shell's group, so the kill that takes the shell takes it.
        assert_eq!(
            nix::unistd::getpgid(Some(Pid::from_raw(gpid))).unwrap(),
            Pid::from_raw(pid)
        );
        clock.advance(Duration::from_millis(29_999));
        assert!(
            rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "killed before 30 s on the clock"
        );

        clock.advance(Duration::from_millis(1));
        let result = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("killed once 30 s passed on the clock");
        let error = result.unwrap_err();
        assert_no_token(&error);
        assert_eq!(
            error,
            TrackerError::Timeout {
                command: "gh issue list --repo rawphp/softfac".into(),
                seconds: 30,
            }
        );
        assert_eq!(
            error.to_string(),
            "`gh issue list --repo rawphp/softfac` timed out after 30 s"
        );

        // The group went with it: neither the shell's pid nor the sleeper's answers a signal.
        assert!(goes_away(pid), "the shell outlived the call");
        assert!(goes_away(gpid), "the grandchild outlived the call");
    }

    /// The pid the script wrote to `file`, once it has.
    fn pid_in(file: &Path) -> i32 {
        let begun = Instant::now();
        while begun.elapsed() < Duration::from_secs(10) {
            if let Some(pid) = fs::read_to_string(file)
                .ok()
                .and_then(|text| text.trim().parse().ok())
            {
                return pid;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("no pid in {}", file.display());
    }

    /// Whether `pid` answers no signal within 5 seconds.
    fn goes_away(pid: i32) -> bool {
        let begun = Instant::now();
        while nix::sys::signal::kill(Pid::from_raw(pid), None).is_ok()
            && begun.elapsed() < Duration::from_secs(5)
        {
            thread::sleep(Duration::from_millis(10));
        }
        nix::sys::signal::kill(Pid::from_raw(pid), None).is_err()
    }

    #[test]
    fn a_descendant_holding_the_pipes_after_the_leader_exits_is_still_killed_at_30_seconds() {
        // The leader exits at once; the background sleep keeps both pipes, then only stdout,
        // then only stderr open.
        for redirect in ["", " 2>/dev/null", " >/dev/null"] {
            let dir = tempfile::tempdir().unwrap();
            let gpid_file = dir.path().join("gpid");
            let program = fake_gh(
                dir.path(),
                &format!(
                    "sleep 47.3191{redirect} &\necho $! > '{}'\nprintf ok",
                    gpid_file.display()
                ),
            );
            let clock = Arc::new(FakeClock::new());
            let gh = gh_at(&program, clock.clone());
            let (tx, rx) = mpsc::channel();
            thread::spawn(move || {
                let _ = tx.send(gh.gh(&args(&["issue", "list", "--repo", "rawphp/softfac"])));
            });
            let gpid = pid_in(&gpid_file);

            clock.advance(Duration::from_millis(29_999));
            assert!(
                rx.recv_timeout(Duration::from_millis(300)).is_err(),
                "answered before 30 s on the clock with `{redirect}`"
            );
            clock.advance(Duration::from_millis(1));
            let error = rx
                .recv_timeout(Duration::from_secs(10))
                .expect("answered once 30 s passed on the clock")
                .unwrap_err();
            assert!(matches!(error, TrackerError::Timeout { .. }), "{error:?}");
            assert!(goes_away(gpid), "the descendant outlived the call");
        }
    }

    #[test]
    fn the_command_sets_the_token_and_clears_every_other_credential_variable() {
        let gh = GhCli::new(
            "rawphp",
            TOKEN,
            Arc::new(FakeClock::new()),
            Budgets::default().of("rawphp"),
        );
        let command = gh.command(&args(&["api", "user"]));
        let envs: std::collections::HashMap<_, _> = command
            .get_envs()
            .map(|(key, value)| (key.to_owned(), value.map(|v| v.to_owned())))
            .collect();
        let set = |name: &str| envs.get(std::ffi::OsStr::new(name)).cloned();
        assert_eq!(set("GH_TOKEN"), Some(Some(TOKEN.into())));
        assert_eq!(set("GH_PROMPT_DISABLED"), Some(Some("1".into())));
        assert_eq!(set("GH_NO_UPDATE_NOTIFIER"), Some(Some("1".into())));
        for removed in [
            "GH_HOST",
            "GH_ENTERPRISE_TOKEN",
            "GITHUB_ENTERPRISE_TOKEN",
            "GITHUB_TOKEN",
        ] {
            assert_eq!(set(removed), Some(None), "{removed} is not removed");
        }
    }

    #[test]
    fn an_empty_token_never_starts_gh() {
        for token in ["", "  ", "\t\n"] {
            let dir = tempfile::tempdir().unwrap();
            let ran = dir.path().join("ran");
            let program = fake_gh(dir.path(), &format!("touch '{}'", ran.display()));
            let gh = GhCli::new(
                "rawphp",
                token,
                Arc::new(FakeClock::new()),
                Budgets::default().of("rawphp"),
            )
            .with_program(&program);
            let error = gh.gh(&args(&["api", "user"])).unwrap_err();
            let TrackerError::Other {
                kind: OtherKind::NotStarted,
                message,
            } = error
            else {
                panic!("not Other: {error:?}");
            };
            assert!(message.contains("no token for rawphp"), "{message}");
            assert!(!ran.exists(), "gh ran with token {token:?}");
        }
    }

    #[test]
    fn a_gh_on_the_system_clock_answers_well_inside_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_gh(dir.path(), "printf ok");
        let gh = gh_at(&program, crate::clock::system());
        assert_eq!(gh.gh(&args(&["api", "user"])).unwrap(), "ok");
    }

    #[test]
    fn output_past_the_cap_is_an_error_never_a_truncation() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_gh(
            dir.path(),
            &format!("head -c {} /dev/zero", OUTPUT_LIMIT + 1),
        );
        let gh = gh_at(&program, Arc::new(FakeClock::new()));
        let error = gh.gh(&args(&["issue", "list"])).unwrap_err();
        assert_no_token(&error);
        assert_eq!(
            error.to_string(),
            format!("`gh issue list` printed more than {OUTPUT_LIMIT} bytes")
        );

        let exact = fake_gh(dir.path(), &format!("head -c {OUTPUT_LIMIT} /dev/zero"));
        let gh = gh_at(&exact, Arc::new(FakeClock::new()));
        assert_eq!(
            gh.gh(&args(&["issue", "list"])).unwrap().len(),
            OUTPUT_LIMIT
        );
    }

    mod bounded_children {
        use super::*;

        #[test]
        fn stderr_past_the_cap_is_cut_and_the_answer_still_read() {
            let dir = tempfile::tempdir().unwrap();
            let program = fake_gh(
                dir.path(),
                &format!("head -c {} /dev/zero >&2\nprintf ok", OUTPUT_LIMIT + 2),
            );
            let gh = gh_at(&program, Arc::new(FakeClock::new()));
            assert_eq!(
                gh.run(&args(&["issue", "list"])),
                Answer::Exit {
                    status: Some(0),
                    stdout: "ok".into(),
                    stderr: "\0".repeat(OUTPUT_LIMIT),
                }
            );
        }

        #[test]
        fn a_gh_that_exits_while_a_child_holds_its_output_has_timed_out_at_the_limit() {
            let dir = tempfile::tempdir().unwrap();
            let pid_file = dir.path().join("pid");
            let gpid_file = dir.path().join("gpid");
            let program = fake_gh(
                dir.path(),
                &format!(
                    "echo $$ > '{}'\nsleep 47.3197 &\necho $! > '{}'\nprintf ok\nexit 0",
                    pid_file.display(),
                    gpid_file.display()
                ),
            );
            let clock = Arc::new(FakeClock::new());
            let gh = gh_at(&program, clock.clone());
            let (tx, rx) = mpsc::channel();
            thread::spawn(move || {
                let _ = tx.send(gh.run(&args(&["issue", "list"])));
            });

            let pid = pid_in(&pid_file);
            let gpid = pid_in(&gpid_file);
            assert!(goes_away(pid), "the leader never exited");
            assert!(
                rx.recv_timeout(Duration::from_millis(300)).is_err(),
                "answered while a child held the output"
            );
            clock.advance(LIMIT);
            let answer = rx
                .recv_timeout(Duration::from_secs(10))
                .expect("killed once 30 s passed on the clock");
            assert_eq!(answer, Answer::TimedOut);
            assert!(goes_away(gpid), "the child outlived the call");
        }
    }

    #[test]
    fn a_gh_that_cannot_be_found_is_a_spawn_error() {
        let dir = tempfile::tempdir().unwrap();
        let gh = gh_at(&dir.path().join("no-such-gh"), Arc::new(FakeClock::new()));
        let error = gh.gh(&args(&["api", "user"])).unwrap_err();
        assert_no_token(&error);
        let TrackerError::Other {
            kind: OtherKind::NotStarted,
            message,
        } = error
        else {
            panic!("not Other");
        };
        assert!(
            message.starts_with("cannot start `gh api user`: "),
            "{message}"
        );
    }

    #[test]
    fn a_signal_killed_gh_is_no_answer_with_status_minus_1() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_gh(dir.path(), "kill -9 $$");
        let gh = gh_at(&program, Arc::new(FakeClock::new()));
        let error = gh.gh(&args(&["issue", "edit", "6"])).unwrap_err();
        assert_eq!(
            error,
            TrackerError::Other {
                kind: OtherKind::NoAnswer,
                message: "`gh issue edit 6` exited with status -1: ".into()
            }
        );
    }

    #[test]
    fn a_nul_byte_in_an_argument_is_refused_before_gh_starts_and_never_reaches_the_message() {
        let dir = tempfile::tempdir().unwrap();
        let ran = dir.path().join("ran");
        let program = fake_gh(dir.path(), &format!("touch '{}'", ran.display()));
        let gh = gh_at(&program, Arc::new(FakeClock::new()));
        let error = gh
            .gh(&args(&["issue", "comment", "6", "--body", "secret\0body"]))
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "cannot start `gh issue comment 6 --body <11 bytes>`: an argument contains a NUL byte"
        );
        assert!(!error.to_string().contains("secret"), "{error}");
        assert!(!ran.exists());
    }

    #[test]
    fn a_field_too_long_for_one_argument_goes_through_stdin_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let (seen, got) = (dir.path().join("seen"), dir.path().join("got"));
        let program = fake_gh(
            dir.path(),
            &format!(
                "for one in \"$@\"; do printf '%.20s\\n' \"$one\"; done > '{}'\ncat > '{}'",
                seen.display(),
                got.display()
            ),
        );
        let gh = gh_at(&program, Arc::new(FakeClock::new()));
        let most = 131_071 - "body=".len();
        for (length, field, rest) in [
            (most, "--raw-field", "body=@=aaaaaaaaaaaaa"),
            (most + 1, "--field", "body=@-"),
        ] {
            let text = format!("@={}é\n", "a".repeat(length - 5));
            assert_eq!(text.len(), length);
            let body = format!("body={text}");
            gh.gh(&args(&[
                "api",
                "repos/acme/app/issues/6/comments",
                "--raw-field",
                "side=RIGHT",
                "--raw-field",
                &body,
                "--jq",
                ".id",
            ]))
            .unwrap();
            let seen = fs::read_to_string(&seen).unwrap();
            let seen: Vec<&str> = seen.lines().skip(2).collect();
            assert_eq!(
                seen,
                ["--raw-field", "side=RIGHT", field, rest, "--jq", ".id"]
            );
            let sent = if length > most { text } else { String::new() };
            assert!(fs::read_to_string(&got).unwrap() == sent, "{length}");
        }
    }

    #[test]
    fn neither_debug_nor_an_error_shows_the_token() {
        let dir = tempfile::tempdir().unwrap();
        let program = fake_gh(
            dir.path(),
            "echo \"bad: $GH_TOKEN\" >/dev/null; echo nope >&2; exit 1",
        );
        let gh = gh_at(&program, Arc::new(FakeClock::new()));
        let shown = format!("{gh:?}");
        assert!(!shown.contains(TOKEN), "{shown}");
        assert!(shown.contains("rawphp"), "{shown}");
        assert_eq!(gh.login(), "rawphp");
        let error = gh.gh(&args(&["api", "user"])).unwrap_err();
        assert!(!error.to_string().contains(TOKEN));
        assert!(!format!("{error:?}").contains(TOKEN));
    }

    // finish: how a call's end is read, for the real gh and the fake alike.

    #[test]
    fn a_non_zero_exit_carries_args_status_and_stderr() {
        let call = args(&["issue", "list", "--repo", "rawphp/softfac"]);
        let error = finish(&call, Answer::fail(4, "unknown flag --x\n")).unwrap_err();
        assert_eq!(
            error.to_string(),
            "`gh issue list --repo rawphp/softfac` exited with status 4: unknown flag --x"
        );
    }

    #[test]
    fn only_a_failure_with_http_404_in_stderr_is_not_found() {
        let call = args(&["api", "repos/rawphp/softfac/branches/x"]);
        for stderr in ["gh: Not Found (HTTP 404)", "HTTP 404: Not Found\n"] {
            let error = finish(&call, Answer::fail(1, stderr)).unwrap_err();
            assert_eq!(
                error,
                TrackerError::NotFound {
                    command: "gh api repos/rawphp/softfac/branches/x".into(),
                    status: 1,
                    stderr: stderr.into(),
                }
            );
        }
        let error = finish(&call, Answer::fail(4, "HTTP 404: Not Found\n")).unwrap_err();
        assert_eq!(
            error,
            TrackerError::NotFound {
                command: "gh api repos/rawphp/softfac/branches/x".into(),
                status: 4,
                stderr: "HTTP 404: Not Found\n".into(),
            }
        );
        for other in [
            Answer::fail(1, "gh: Server Error (HTTP 500)"),
            Answer::fail(1, "gh: Forbidden (HTTP 403)"),
            Answer::TimedOut,
            Answer::NotStarted("HTTP 404".into()),
            Answer::TooLarge,
            Answer::fail(1, "HTTP 404 API rate limit"),
        ] {
            let error = finish(&call, other.clone()).unwrap_err();
            assert!(
                !matches!(error, TrackerError::NotFound { .. }),
                "{other:?} is {error:?}"
            );
        }
    }

    #[test]
    fn a_gh_the_shell_cannot_find_or_run_is_a_spawn_error_not_a_failed_call() {
        let call = args(&["issue", "list", "--repo", "rawphp/softfac"]);
        for (status, stderr) in [
            (127, "sh: gh: not found\n"),
            (126, "sh: /usr/local/bin/gh: Permission denied\n"),
        ] {
            let error = finish(&call, Answer::fail(status, stderr)).unwrap_err();
            assert_eq!(
                error,
                TrackerError::Other {
                    kind: OtherKind::NotStarted,
                    message: format!(
                        "cannot start `gh issue list --repo rawphp/softfac`: {}",
                        stderr.trim()
                    )
                }
            );
        }
        let error = finish(&call, Answer::fail(127, "")).unwrap_err();
        assert_eq!(
            error.to_string(),
            "cannot start `gh issue list --repo rawphp/softfac`: the shell exited with status 127"
        );
        let other = finish(&call, Answer::fail(2, "unknown flag")).unwrap_err();
        assert_eq!(
            other.to_string(),
            "`gh issue list --repo rawphp/softfac` exited with status 2: unknown flag"
        );
    }

    #[test]
    fn a_timed_out_gh_is_a_timeout_error() {
        let call = args(&["issue", "list", "--repo", "rawphp/softfac"]);
        let error = finish(&call, Answer::TimedOut).unwrap_err();
        assert_eq!(
            error,
            TrackerError::Timeout {
                command: "gh issue list --repo rawphp/softfac".into(),
                seconds: 30,
            }
        );
    }

    #[test]
    fn only_the_rate_limit_is_read_as_a_rate_limit() {
        let call = args(&["issue", "list", "--repo", "rawphp/softfac"]);
        for stderr in [
            "GraphQL: API rate limit already exceeded for user ID 1.",
            "gh: API rate limit exceeded (HTTP 403)",
            "HTTP 403: You have exceeded a secondary rate limit. Please wait a few minutes before you try again.",
            "gh: Too Many Requests (HTTP 429)",
        ] {
            let error = finish(&call, Answer::fail(1, stderr)).unwrap_err();
            assert_eq!(
                error,
                TrackerError::RateLimited {
                    command: "gh issue list --repo rawphp/softfac".into(),
                    stderr: stderr.into(),
                }
            );
            assert_eq!(
                error.to_string(),
                format!("`gh issue list --repo rawphp/softfac` hit GitHub's rate limit: {stderr}")
            );
        }
        let other = finish(&call, Answer::fail(1, "HTTP 404: Not Found")).unwrap_err();
        assert!(matches!(other, TrackerError::NotFound { .. }), "{other:?}");
    }

    #[test]
    fn a_success_that_mentions_the_rate_limit_is_not_an_error() {
        let call = args(&["issue", "list"]);
        assert_eq!(
            finish(&call, Answer::ok_warning("[]", "API rate limit")).unwrap(),
            "[]"
        );
    }

    #[test]
    fn refused_or_missing_credentials_are_auth() {
        let call = args(&["api", "user"]);
        for stderr in [
            "gh: Bad credentials (HTTP 401)",
            "HTTP 401: Bad credentials (https://api.github.com/graphql)",
            "To get started with GitHub CLI, please run:  gh auth login\n",
            "gh: This API operation needs the \"repo\" scope. Requires authentication (HTTP 401)",
        ] {
            let error = finish(&call, Answer::fail(1, stderr)).unwrap_err();
            assert_eq!(
                error,
                TrackerError::Auth {
                    command: "gh api user".into(),
                    stderr: stderr.into(),
                }
            );
            assert_eq!(
                error.to_string(),
                format!(
                    "`gh api user` was refused GitHub's authentication: {}",
                    stderr.trim()
                )
            );
        }
    }

    #[test]
    fn output_past_the_cap_is_too_large_and_a_spawn_failure_names_the_command() {
        let call = args(&["issue", "list", "--repo", "rawphp/softfac"]);
        assert_eq!(
            finish(&call, Answer::TooLarge).unwrap_err().to_string(),
            format!("`gh issue list --repo rawphp/softfac` printed more than {OUTPUT_LIMIT} bytes")
        );
        assert_eq!(
            finish(&call, Answer::NotStarted("gh not found".into()))
                .unwrap_err()
                .to_string(),
            "cannot start `gh issue list --repo rawphp/softfac`: gh not found"
        );
    }

    #[test]
    fn error_text_hides_comment_bodies_but_the_error_keeps_them() {
        // "hello\nworld" + "\n\n" + the 16-byte marker = 29 bytes.
        let call = args(&[
            "issue",
            "comment",
            "6",
            "--repo",
            "rawphp/softfac",
            "--body",
            "hello\nworld\n\n<!-- softfac -->",
        ]);
        assert_eq!(
            finish(&call, Answer::fail(1, "boom"))
                .unwrap_err()
                .to_string(),
            "`gh issue comment 6 --repo rawphp/softfac --body <29 bytes>` exited with status 1: boom"
        );
        // Counted in bytes, not characters: "héllo ✓" is 7 chars and 10 bytes, plus 18.
        let utf8 = args(&[
            "issue",
            "comment",
            "6",
            "--body",
            "héllo ✓\n\n<!-- softfac -->",
        ]);
        let shown = finish(&utf8, Answer::fail(1, "boom"))
            .unwrap_err()
            .to_string();
        assert!(shown.contains("--body <28 bytes>"), "{shown}");
        assert!(!shown.contains("llo"), "{shown}");
    }

    #[test]
    fn error_text_hides_raw_field_bodies() {
        let call = args(&[
            "api",
            "-X",
            "PATCH",
            "repos/rawphp/softfac/issues/comments/77",
            "-f",
            "body=private status\n\n<!-- softfac:status -->",
        ]);
        let shown = finish(&call, Answer::fail(1, "gone"))
            .unwrap_err()
            .to_string();
        assert!(
            shown.contains("repos/rawphp/softfac/issues/comments/77 -f body=<39 bytes>"),
            "{shown}"
        );
        assert!(!shown.contains("private"), "{shown}");
    }

    #[test]
    fn error_text_escapes_newlines_in_other_arguments() {
        assert_eq!(
            parse_error(&args(&["issue", "edit", "a\nb\r\nc"]), "x").to_string(),
            "`gh issue edit a\\nb\\r\\nc` returned unexpected output: x"
        );
        assert_eq!(
            invalid_argument("a\nb", "a plain file path").to_string(),
            "refused \"a\\nb\" before calling gh: expected a plain file path"
        );
        assert_eq!(
            finish(&args(&["--body"]), Answer::NotStarted("nope".into()))
                .unwrap_err()
                .to_string(),
            "cannot start `gh --body`: nope"
        );
    }

    struct PauseRig {
        dir: tempfile::TempDir,
        clock: Arc<FakeClock>,
        wall: Arc<std::sync::atomic::AtomicU64>,
        budgets: Budgets,
        budget: Arc<Mutex<LoginBudget>>,
        gh: GhCli,
    }

    impl PauseRig {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let program = limiting_gh(dir.path());
            let clock = Arc::new(FakeClock::new());
            let wall = Arc::new(std::sync::atomic::AtomicU64::new(WALL0));
            let budgets = Budgets::default();
            let budget = budgets.of("rawphp");
            let gh = GhCli::new("rawphp", TOKEN, clock.clone(), budget.clone())
                .with_program(&program)
                .with_wall({
                    let wall = wall.clone();
                    Arc::new(move || wall.load(std::sync::atomic::Ordering::SeqCst))
                });
            Self {
                dir,
                clock,
                wall,
                budgets,
                budget,
                gh,
            }
        }

        fn advance(&self, by: Duration) {
            self.clock.advance(by);
            self.wall.fetch_add(
                u64::try_from(by.as_millis()).unwrap(),
                std::sync::atomic::Ordering::SeqCst,
            );
        }

        fn calls(&self) -> usize {
            calls_in(self.dir.path())
        }

        fn limit(&self, name: &str, on: bool) {
            limit(self.dir.path(), name, on);
        }

        fn rest(&self) -> Result<String, TrackerError> {
            self.gh.gh(&args(&["api", "user"]))
        }

        fn graphql(&self) -> Result<String, TrackerError> {
            self.gh.gh(&args(&["issue", "view", "1"]))
        }

        /// How many times `gh api rate_limit` ran, and the token of each.
        fn rate_limit_reads(&self) -> Vec<String> {
            fs::read_to_string(self.dir.path().join("rate-limit.log"))
                .map(|log| log.lines().map(str::to_string).collect())
                .unwrap_or_default()
        }

        /// Makes `gh api rate_limit` answer `remaining` GraphQL points, resetting `reset_after`
        /// past [`WALL0`], as GitHub writes it.
        fn rate_limit_answers(&self, remaining: u64, reset_after: Duration) {
            fs::write(
                self.dir.path().join("rate-limit"),
                rate_limit_answer(remaining, reset_after),
            )
            .unwrap();
        }

        /// Starts a GraphQL pause at [`WALL0`] that GitHub's last known reset ends 47 minutes on.
        fn pause_graphql_for_47_minutes(&self) {
            self.reset_at(Duration::from_secs(47 * 60));
            self.limit("graphql", true);
            rate_limited_error(self.graphql());
            assert_eq!(
                paused_until(self.graphql(), Budget::Graphql),
                crate::factory::ledger::format_ts(WALL0 + 47 * 60 * 1000)
            );
        }

        fn reset_at(&self, after: Duration) {
            let ms = WALL0 + u64::try_from(after.as_millis()).unwrap();
            self.budget.lock().unwrap().quota = Some(Quota {
                remaining: 0,
                limit: 5000,
                reset_at: crate::factory::ledger::format_ts(ms),
            });
        }
    }

    fn paused_until(result: Result<String, TrackerError>, budget: Budget) -> String {
        match result {
            Err(TrackerError::Paused {
                budget: of, until, ..
            }) if of == budget => until,
            other => panic!("not paused on {budget:?}: {other:?}"),
        }
    }

    /// A `GET /rate_limit` answer with `remaining` GraphQL points, resetting `reset_after` past
    /// [`WALL0`], as GitHub writes it.
    fn rate_limit_answer(remaining: u64, reset_after: Duration) -> String {
        let reset = WALL0 / 1000 + reset_after.as_secs();
        format!(
            r#"{{"resources":{{"core":{{"limit":5000,"used":12,"remaining":4988,"reset":{reset}}},"graphql":{{"limit":5000,"used":{used},"remaining":{remaining},"reset":{reset}}}}},"rate":{{"limit":5000,"used":12,"remaining":4988,"reset":{reset}}}}}"#,
            used = 5000 - remaining
        )
    }

    fn rate_limited_error(result: Result<String, TrackerError>) {
        assert!(
            matches!(result, Err(TrackerError::RateLimited { .. })),
            "{result:?}"
        );
    }

    #[test]
    fn a_call_in_flight_before_the_pause_neither_moves_it_nor_clears_it() {
        let mut budget = LoginBudget::default();
        let t0 = Duration::from_secs(10);
        let started = budget.settle("rawphp", t0, WALL0, Budget::Rest, CallEnd::Spent);
        assert!(
            matches!(started, Some(PauseLine::Started(_))),
            "{started:?}"
        );
        let first = budget.spent_until.get(&Budget::Rest).unwrap().clone();
        // Call B was in flight before the pause and is limited too: no second line, no move.
        assert_eq!(
            budget.settle("rawphp", t0, WALL0, Budget::Rest, CallEnd::Spent),
            None
        );
        assert_eq!(
            budget.settle(
                "rawphp",
                t0 + Duration::from_secs(5),
                WALL0 + 5_000,
                Budget::Rest,
                CallEnd::Spent,
            ),
            None
        );
        assert_eq!(budget.spent_until.get(&Budget::Rest), Some(&first));
        // Call B' answered while the pause still holds: it does not clear it.
        assert_eq!(
            budget.settle(
                "rawphp",
                t0 + Duration::from_secs(1),
                WALL0 + 1_000,
                Budget::Rest,
                CallEnd::Answered,
            ),
            None
        );
        assert_eq!(budget.spent_until.get(&Budget::Rest), Some(&first));
    }

    /// A log writer that notes, for each line, whether the login's lock was free as it wrote.
    #[derive(Clone)]
    struct LockProbe {
        budget: Arc<Mutex<LoginBudget>>,
        free: Arc<Mutex<Vec<bool>>>,
    }

    impl std::io::Write for LockProbe {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let free = self.budget.try_lock().is_ok();
            self.free.lock().unwrap().push(free);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_pause_lines_are_written_after_the_logins_lock_is_let_go() {
        let spent = PauseRig::new();
        let probe = LockProbe {
            budget: spent.budget.clone(),
            free: Arc::new(Mutex::new(Vec::new())),
        };
        let free = probe.free.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || probe.clone())
            .with_ansi(false)
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);
        spent.limit("rest", true);
        rate_limited_error(spent.rest());
        spent.advance(UNKNOWN_RESET_WAIT);
        spent.limit("rest", false);
        spent.rest().unwrap();
        assert_eq!(*free.lock().unwrap(), vec![true, true]);
    }

    #[test]
    fn a_rest_rate_limit_pauses_rest_for_that_login_only() {
        let spent = PauseRig::new();
        spent.limit("rest", true);
        rate_limited_error(spent.rest());
        assert_eq!(spent.calls(), 1);
        paused_until(spent.rest(), Budget::Rest);
        assert_eq!(spent.calls(), 1, "a refused call starts no gh");
        // GraphQL still goes through.
        assert_eq!(spent.graphql().unwrap().trim(), "ok");
        assert_eq!(spent.calls(), 2);
        // Another login still goes through to gh, and is limited by gh, not refused.
        let other = GhCli::new(
            "other",
            TOKEN,
            spent.clock.clone(),
            spent.budgets.of("other"),
        )
        .with_program(spent.dir.path().join("gh"));
        rate_limited_error(other.gh(&args(&["api", "user"])));
        assert_eq!(spent.calls(), 3);
    }

    #[test]
    fn a_secondary_limit_or_http_429_waits_the_unknown_wait_and_a_primary_limit_the_known_reset() {
        let unknown = WALL0 + u64::try_from(UNKNOWN_RESET_WAIT.as_millis()).unwrap();
        let known = WALL0 + 50 * 60 * 1000;
        for (stderr, until) in [
            (
                "gh: You have exceeded a secondary rate limit. Please wait a few minutes before you try again. (HTTP 403)",
                unknown,
            ),
            ("gh: HTTP 429: Too Many Requests", unknown),
            (
                "GraphQL: API rate limit exceeded for user ID 1. (HTTP 403)",
                known,
            ),
        ] {
            let spent = PauseRig::new();
            // The last answer had points left; its reset is the primary quota's.
            spent.budget.lock().unwrap().quota = Some(Quota {
                remaining: 4000,
                limit: 5000,
                reset_at: crate::factory::ledger::format_ts(known),
            });
            limit_saying(spent.dir.path(), "graphql", stderr);
            rate_limited_error(spent.graphql());
            assert_eq!(
                paused_until(spent.graphql(), Budget::Graphql),
                crate::factory::ledger::format_ts(until),
                "{stderr}"
            );
        }
    }

    #[test]
    fn a_graphql_rate_limit_pauses_until_the_known_reset() {
        let spent = PauseRig::new();
        spent.reset_at(Duration::from_secs(90));
        spent.limit("graphql", true);
        rate_limited_error(spent.graphql());
        let until = paused_until(spent.graphql(), Budget::Graphql);
        assert_eq!(until, crate::factory::ledger::format_ts(WALL0 + 90_000));
        spent.advance(Duration::from_millis(89_999));
        paused_until(spent.graphql(), Budget::Graphql);
        assert_eq!(spent.calls(), 1);
        spent.limit("graphql", false);
        spent.advance(Duration::from_millis(1));
        assert_eq!(spent.graphql().unwrap().trim(), "ok");
        assert_eq!(spent.calls(), 2);
        // REST was never paused.
        assert_eq!(spent.rest().unwrap().trim(), "ok");
    }

    #[test]
    fn a_graphql_answer_with_no_points_left_pauses_until_its_reset() {
        let spent = PauseRig::new();
        let reset = crate::factory::ledger::format_ts(WALL0 + 600_000);
        fs::write(
            spent.dir.path().join("answer"),
            format!(
                r#"{{"data":{{"rateLimit":{{"cost":1,"remaining":0,"limit":5000,"resetAt":"{reset}"}}}}}}"#
            ),
        )
        .unwrap();
        let answer = spent.gh.gh(&args(&["api", "graphql", "-f", "query=x"]));
        assert!(answer.unwrap().contains("remaining"));
        let until = paused_until(spent.graphql(), Budget::Graphql);
        assert_eq!(until, reset);
        assert_eq!(spent.calls(), 1);
        spent.advance(Duration::from_secs(599));
        paused_until(spent.graphql(), Budget::Graphql);
        spent.advance(Duration::from_secs(1));
        spent.graphql().unwrap();
    }

    #[test]
    fn an_answer_with_points_left_pauses_nothing() {
        let spent = PauseRig::new();
        let reset = crate::factory::ledger::format_ts(WALL0 + 600_000);
        fs::write(
            spent.dir.path().join("answer"),
            format!(
                r#"{{"data":{{"rateLimit":{{"cost":1,"remaining":4999,"limit":5000,"resetAt":"{reset}"}}}}}}"#
            ),
        )
        .unwrap();
        spent
            .gh
            .gh(&args(&["api", "graphql", "-f", "query=x"]))
            .unwrap();
        spent.graphql().unwrap();
    }

    #[test]
    fn with_no_known_reset_or_one_in_the_past_the_pause_lasts_the_unknown_wait() {
        for known in [false, true] {
            let spent = PauseRig::new();
            if known {
                spent.budget.lock().unwrap().quota = Some(Quota {
                    remaining: 0,
                    limit: 5000,
                    reset_at: crate::factory::ledger::format_ts(WALL0 - 1000),
                });
            }
            spent.limit("graphql", true);
            rate_limited_error(spent.graphql());
            let until = paused_until(spent.graphql(), Budget::Graphql);
            assert_eq!(
                until,
                crate::factory::ledger::format_ts(
                    WALL0 + u64::try_from(UNKNOWN_RESET_WAIT.as_millis()).unwrap()
                )
            );
            spent.advance(UNKNOWN_RESET_WAIT - Duration::from_secs(1));
            paused_until(spent.graphql(), Budget::Graphql);
            spent.advance(Duration::from_secs(1));
            rate_limited_error(spent.graphql());
            assert_eq!(spent.calls(), 2);
        }
    }

    #[test]
    fn a_rest_pause_ignores_the_graphql_reset() {
        let spent = PauseRig::new();
        spent.reset_at(Duration::from_secs(90));
        spent.limit("rest", true);
        rate_limited_error(spent.rest());
        let until = paused_until(spent.rest(), Budget::Rest);
        assert_eq!(
            until,
            crate::factory::ledger::format_ts(
                WALL0 + u64::try_from(UNKNOWN_RESET_WAIT.as_millis()).unwrap()
            )
        );
    }

    #[test]
    fn a_probe_that_is_limited_again_restarts_the_pause_and_one_that_succeeds_logs_the_reset() {
        let spent = PauseRig::new();
        let logged = crate::test_log::Logged::default();
        let _capture = logged.capture();
        spent.limit("rest", true);
        rate_limited_error(spent.rest());
        spent.advance(UNKNOWN_RESET_WAIT);
        rate_limited_error(spent.rest());
        assert_eq!(logged.warnings().len(), 2, "{}", logged.text());
        spent.advance(UNKNOWN_RESET_WAIT - Duration::from_secs(1));
        paused_until(spent.rest(), Budget::Rest);
        spent.advance(Duration::from_secs(1));
        spent.limit("rest", false);
        spent.rest().unwrap();
        let text = logged.text();
        let reset = "factory: GitHub's REST limit for rawphp has reset";
        assert_eq!(text.matches(reset).count(), 1, "{text}");
        let line = text.lines().find(|line| line.contains(reset)).unwrap();
        assert!(line.contains("INFO"), "{line}");
        spent.rest().unwrap();
        spent.advance(Duration::from_secs(1));
        spent.rest().unwrap();
        assert_eq!(logged.text().matches(reset).count(), 1);
        assert_eq!(logged.warnings().len(), 2);
    }

    #[test]
    fn a_failure_after_the_pause_keeps_it_recorded_until_a_call_succeeds() {
        let spent = PauseRig::new();
        let logged = crate::test_log::Logged::default();
        let _capture = logged.capture();
        spent.limit("rest", true);
        rate_limited_error(spent.rest());
        spent.advance(UNKNOWN_RESET_WAIT);
        // gh fails with something else: no reset line yet.
        spent.limit("rest", false);
        fs::write(
            spent.dir.path().join("gh"),
            "#!/bin/sh\necho 'gh: HTTP 404' >&2\nexit 1\n",
        )
        .unwrap();
        assert!(spent.rest().is_err());
        assert!(!logged.text().contains("has reset"), "{}", logged.text());
        limiting_gh(spent.dir.path());
        spent.rest().unwrap();
        assert_eq!(logged.text().matches("has reset").count(), 1);
    }

    #[test]
    fn the_pause_lines_read_exactly_hold_no_token_and_are_written_once() {
        let spent = PauseRig::new();
        let logged = crate::test_log::Logged::default();
        let _capture = logged.capture();
        spent.limit("rest", true);
        rate_limited_error(spent.rest());
        for _ in 0..20 {
            paused_until(spent.rest(), Budget::Rest);
        }
        let until = crate::factory::ledger::format_ts(
            WALL0 + u64::try_from(UNKNOWN_RESET_WAIT.as_millis()).unwrap(),
        );
        let warns = logged.warnings();
        assert_eq!(warns.len(), 1, "{}", logged.text());
        assert!(
            warns[0].contains(&format!(
                "factory: GitHub's REST limit for rawphp is spent until {until}; no REST calls until then"
            )),
            "{}",
            warns[0]
        );
        assert!(!logged.text().contains(TOKEN));
        assert_eq!(logged.text().lines().count(), 1, "{}", logged.text());
        // GraphQL's line names GraphQL.
        spent.limit("graphql", true);
        rate_limited_error(spent.graphql());
        let warns = logged.warnings();
        assert_eq!(warns.len(), 2);
        assert!(
            warns[1].contains("factory: GitHub's GraphQL limit for rawphp is spent until "),
            "{}",
            warns[1]
        );
        assert!(
            warns[1].ends_with("; no GraphQL calls until then"),
            "{}",
            warns[1]
        );
    }

    const TWO_MINUTES: Duration = Duration::from_secs(120);

    #[test]
    fn a_paused_graphql_budget_ends_when_the_rate_limit_read_reports_points_left() {
        let spent = PauseRig::new();
        let logged = crate::test_log::Logged::default();
        let _capture = logged.capture();
        spent.pause_graphql_for_47_minutes();
        spent.rate_limit_answers(4337, Duration::from_secs(47 * 60));
        spent.advance(TWO_MINUTES - Duration::from_secs(1));
        paused_until(spent.graphql(), Budget::Graphql);
        assert!(
            spent.rate_limit_reads().is_empty(),
            "no read before 2 minutes"
        );
        spent.advance(Duration::from_secs(1));
        // GitHub reports points left while the stored reset is 45 minutes off.
        spent.limit("graphql", false);
        assert_eq!(spent.graphql().unwrap().trim(), "ok");
        assert_eq!(spent.rate_limit_reads(), vec![TOKEN.to_string()]);
        assert_eq!(spent.calls(), 2, "the GraphQL call went out");
        let text = logged.text();
        let reset = "factory: GitHub's GraphQL limit for rawphp has reset";
        assert_eq!(text.matches(reset).count(), 1, "{text}");
        let line = text.lines().find(|line| line.contains(reset)).unwrap();
        assert!(line.contains("INFO"), "{line}");
        assert_eq!(logged.warnings().len(), 1, "{text}");
        // The read counts against neither budget.
        let counts = counts_of(&spent.budget);
        assert!(
            counts.keys().all(|(_, key)| key != "api rate_limit"),
            "{counts:?}"
        );
        assert_eq!(count(&spent.budget, Budget::Graphql, "issue view"), 2);
        // The quota stays the last GraphQL answer's: the read only settles the pause.
        assert_eq!(
            spent.budget.lock().unwrap().quota,
            Some(Quota {
                remaining: 0,
                limit: 5000,
                reset_at: crate::factory::ledger::format_ts(WALL0 + 47 * 60 * 1000),
            })
        );
        // No pause is left, so no more reads.
        spent.advance(TWO_MINUTES);
        spent.graphql().unwrap();
        assert_eq!(spent.rate_limit_reads().len(), 1);
    }

    #[test]
    fn a_rate_limit_read_with_no_points_left_moves_the_pause_to_its_reset() {
        let spent = PauseRig::new();
        let logged = crate::test_log::Logged::default();
        let _capture = logged.capture();
        spent.pause_graphql_for_47_minutes();
        spent.rate_limit_answers(0, Duration::from_secs(10 * 60));
        spent.advance(TWO_MINUTES);
        assert_eq!(
            paused_until(spent.graphql(), Budget::Graphql),
            crate::factory::ledger::format_ts(WALL0 + 10 * 60 * 1000)
        );
        assert_eq!(spent.rate_limit_reads().len(), 1);
        assert_eq!(spent.calls(), 1);
        assert_eq!(
            spent
                .budget
                .lock()
                .unwrap()
                .quota
                .as_ref()
                .map(|quota| quota.reset_at.clone()),
            Some(crate::factory::ledger::format_ts(WALL0 + 47 * 60 * 1000)),
            "the read does not become the quota"
        );
        spent.advance(Duration::from_secs(8 * 60) - Duration::from_secs(1));
        paused_until(spent.graphql(), Budget::Graphql);
        assert_eq!(spent.calls(), 1, "refused until the new reset");
        assert_eq!(logged.warnings().len(), 1, "{}", logged.text());
        spent.limit("graphql", false);
        spent.advance(Duration::from_secs(1));
        assert_eq!(spent.graphql().unwrap().trim(), "ok");
        assert_eq!(spent.calls(), 2);
        assert_eq!(logged.warnings().len(), 1, "{}", logged.text());
        assert_eq!(
            logged
                .text()
                .matches("factory: GitHub's GraphQL limit for rawphp has reset")
                .count(),
            1
        );
    }

    #[test]
    fn a_failed_or_unparsable_rate_limit_read_keeps_the_pause_and_is_tried_two_minutes_later() {
        let spent = PauseRig::new();
        let until = crate::factory::ledger::format_ts(WALL0 + 47 * 60 * 1000);
        spent.pause_graphql_for_47_minutes();
        spent.advance(TWO_MINUTES);
        // The read fails.
        assert_eq!(paused_until(spent.graphql(), Budget::Graphql), until);
        assert_eq!(spent.rate_limit_reads().len(), 1);
        for _ in 0..5 {
            assert_eq!(paused_until(spent.graphql(), Budget::Graphql), until);
        }
        spent.advance(TWO_MINUTES - Duration::from_secs(1));
        assert_eq!(paused_until(spent.graphql(), Budget::Graphql), until);
        assert_eq!(
            spent.rate_limit_reads().len(),
            1,
            "at most one read in 2 minutes"
        );
        // At T+4 minutes it reads again, and the answer is not GitHub's.
        fs::write(spent.dir.path().join("rate-limit"), "not json").unwrap();
        spent.advance(Duration::from_secs(1));
        assert_eq!(paused_until(spent.graphql(), Budget::Graphql), until);
        assert_eq!(spent.rate_limit_reads().len(), 2);
        // An answer with no GraphQL numbers changes nothing either.
        fs::write(
            spent.dir.path().join("rate-limit"),
            r#"{"resources":{"core":{"limit":5000,"used":0,"remaining":5000,"reset":1}}}"#,
        )
        .unwrap();
        spent.advance(TWO_MINUTES);
        assert_eq!(paused_until(spent.graphql(), Budget::Graphql), until);
        assert_eq!(spent.rate_limit_reads().len(), 3);
        assert_eq!(spent.calls(), 1);
        spent.limit("graphql", false);
        spent.rate_limit_answers(4337, Duration::from_secs(47 * 60));
        spent.advance(TWO_MINUTES);
        assert_eq!(spent.graphql().unwrap().trim(), "ok");
        assert_eq!(spent.rate_limit_reads().len(), 4);
    }

    #[test]
    fn a_rate_limit_read_whose_reset_has_passed_lets_one_call_probe() {
        let spent = PauseRig::new();
        let logged = crate::test_log::Logged::default();
        let _capture = logged.capture();
        spent.pause_graphql_for_47_minutes();
        // No points left, and the reset the answer names is a minute behind the wall clock.
        spent.rate_limit_answers(0, Duration::from_secs(60));
        spent.advance(TWO_MINUTES);
        spent.limit("graphql", false);
        assert_eq!(spent.graphql().unwrap().trim(), "ok");
        assert_eq!(spent.rate_limit_reads().len(), 1);
        assert_eq!(spent.calls(), 2, "the call went out as the probe");
        assert_eq!(logged.warnings().len(), 1, "{}", logged.text());
        assert_eq!(
            logged
                .text()
                .matches("factory: GitHub's GraphQL limit for rawphp has reset")
                .count(),
            1
        );
    }

    #[test]
    fn a_rate_limit_answer_with_no_graphql_pause_held_changes_nothing() {
        let mut budget = LoginBudget::default();
        let now = Duration::from_secs(10);
        for remaining in [4337, 0] {
            let answer = rate_limit_answer(remaining, Duration::from_secs(600));
            assert_eq!(
                budget.settle_rate_limit("rawphp", now, now, WALL0, graphql_rate_limit(&answer)),
                None
            );
            assert!(budget.spent_until.is_empty());
        }
    }

    #[test]
    fn a_rate_limit_answer_settles_only_the_pause_it_was_read_under() {
        let mut budget = LoginBudget::default();
        let t0 = Duration::from_secs(10);
        budget.settle("rawphp", t0, WALL0, Budget::Graphql, CallEnd::Throttled);
        let claimed = budget
            .rate_limit_read_due(t0 + TWO_MINUTES, Budget::Graphql)
            .expect("a read is due at 2 minutes");
        // While that read runs, the pause runs out, a probe is limited and a new pause starts.
        let later = t0 + UNKNOWN_RESET_WAIT;
        let wall_later = WALL0 + u64::try_from(UNKNOWN_RESET_WAIT.as_millis()).unwrap();
        let started = budget.settle(
            "rawphp",
            later,
            wall_later,
            Budget::Graphql,
            CallEnd::Throttled,
        );
        assert!(
            matches!(started, Some(PauseLine::Started(_))),
            "{started:?}"
        );
        let new_pause = budget.spent_until.get(&Budget::Graphql).unwrap().clone();
        // The old read's answer lands: it neither ends nor moves the new pause.
        for remaining in [4337, 0] {
            let answer = rate_limit_answer(remaining, Duration::from_secs(600));
            assert_eq!(
                budget.settle_rate_limit(
                    "rawphp",
                    claimed,
                    later,
                    wall_later,
                    graphql_rate_limit(&answer)
                ),
                None
            );
            assert_eq!(budget.spent_until.get(&Budget::Graphql), Some(&new_pause));
        }
        // The new pause reads on its own schedule: 2 minutes after it started.
        assert_eq!(
            budget.rate_limit_read_due(
                later + TWO_MINUTES - Duration::from_secs(1),
                Budget::Graphql
            ),
            None
        );
        assert_eq!(
            budget.rate_limit_read_due(later + TWO_MINUTES, Budget::Graphql),
            Some(new_pause.until)
        );
    }

    #[test]
    fn a_rate_limit_read_with_no_points_left_can_move_the_pause_later() {
        let spent = PauseRig::new();
        limit_saying(
            spent.dir.path(),
            "graphql",
            "gh: You have exceeded a secondary rate limit. Please wait a few minutes before you try again. (HTTP 403)",
        );
        rate_limited_error(spent.graphql());
        // The secondary limit's pause would end at 5 minutes; the read at 2 names a reset at 50.
        spent.rate_limit_answers(0, Duration::from_secs(50 * 60));
        spent.advance(TWO_MINUTES);
        let moved = crate::factory::ledger::format_ts(WALL0 + 50 * 60 * 1000);
        assert_eq!(paused_until(spent.graphql(), Budget::Graphql), moved);
        assert_eq!(spent.rate_limit_reads().len(), 1);
        spent.limit("graphql", false);
        spent.advance(UNKNOWN_RESET_WAIT - TWO_MINUTES);
        assert_eq!(paused_until(spent.graphql(), Budget::Graphql), moved);
        spent.advance(Duration::from_secs(50 * 60) - UNKNOWN_RESET_WAIT - Duration::from_secs(1));
        assert_eq!(paused_until(spent.graphql(), Budget::Graphql), moved);
        assert_eq!(spent.calls(), 1, "refused until the reset the read named");
        spent.advance(Duration::from_secs(1));
        assert_eq!(spent.graphql().unwrap().trim(), "ok");
        assert_eq!(spent.calls(), 2);
    }

    #[test]
    fn a_secondary_limit_or_http_429_graphql_pause_reads_the_rate_limit_too() {
        for stderr in [
            "gh: You have exceeded a secondary rate limit. Please wait a few minutes before you try again. (HTTP 403)",
            "gh: HTTP 429: Too Many Requests",
        ] {
            let unknown = crate::factory::ledger::format_ts(
                WALL0 + u64::try_from(UNKNOWN_RESET_WAIT.as_millis()).unwrap(),
            );
            let spent = PauseRig::new();
            limit_saying(spent.dir.path(), "graphql", stderr);
            rate_limited_error(spent.graphql());
            // Any GraphQL pause reads at 2 minutes: a failed read leaves the unknown wait.
            spent.advance(TWO_MINUTES - Duration::from_secs(1));
            assert_eq!(paused_until(spent.graphql(), Budget::Graphql), unknown);
            assert!(spent.rate_limit_reads().is_empty(), "{stderr}");
            spent.advance(Duration::from_secs(1));
            assert_eq!(paused_until(spent.graphql(), Budget::Graphql), unknown);
            assert_eq!(spent.rate_limit_reads().len(), 1, "{stderr}");
            // Two minutes on, the read reports points left and the pause ends.
            spent.rate_limit_answers(4337, Duration::from_secs(47 * 60));
            spent.limit("graphql", false);
            spent.advance(TWO_MINUTES);
            assert_eq!(spent.graphql().unwrap().trim(), "ok", "{stderr}");
            assert_eq!(spent.rate_limit_reads().len(), 2, "{stderr}");
            assert_eq!(spent.calls(), 2, "{stderr}");
        }
    }

    #[test]
    fn a_graphql_pause_that_has_run_out_makes_no_rate_limit_read() {
        let spent = PauseRig::new();
        spent.limit("graphql", true);
        rate_limited_error(spent.graphql());
        // Reads at 2 and 4 minutes fail; the pause runs out at 5 with a read due again at 6.
        spent.advance(TWO_MINUTES);
        paused_until(spent.graphql(), Budget::Graphql);
        spent.advance(TWO_MINUTES);
        paused_until(spent.graphql(), Budget::Graphql);
        assert_eq!(spent.rate_limit_reads().len(), 2);
        spent.limit("graphql", false);
        spent.advance(TWO_MINUTES);
        assert_eq!(spent.graphql().unwrap().trim(), "ok");
        assert_eq!(spent.rate_limit_reads().len(), 2, "the call itself probes");
        assert_eq!(spent.calls(), 2);
    }

    #[test]
    fn a_rest_pause_reads_no_rate_limit_and_does_not_hold_back_the_graphql_read() {
        let spent = PauseRig::new();
        spent.limit("rest", true);
        rate_limited_error(spent.rest());
        let rest_until = paused_until(spent.rest(), Budget::Rest);
        spent.advance(TWO_MINUTES);
        assert_eq!(paused_until(spent.rest(), Budget::Rest), rest_until);
        assert!(spent.rate_limit_reads().is_empty());
        // GraphQL pauses too; its read goes out though REST is paused, and leaves REST paused.
        spent.pause_graphql_for_47_minutes();
        spent.rate_limit_answers(4337, Duration::from_secs(47 * 60));
        spent.limit("graphql", false);
        spent.advance(TWO_MINUTES);
        // The GraphQL read is due, but a REST call does not make it.
        assert_eq!(paused_until(spent.rest(), Budget::Rest), rest_until);
        assert!(spent.rate_limit_reads().is_empty());
        assert_eq!(spent.graphql().unwrap().trim(), "ok");
        assert_eq!(spent.rate_limit_reads().len(), 1);
        assert_eq!(paused_until(spent.rest(), Budget::Rest), rest_until);
        assert_eq!(spent.calls(), 3);
    }

    #[test]
    fn a_pause_with_no_known_reset_lasts_five_minutes() {
        assert_eq!(UNKNOWN_RESET_WAIT, Duration::from_secs(300));
        let spent = PauseRig::new();
        spent.limit("rest", true);
        rate_limited_error(spent.rest());
        let until = paused_until(spent.rest(), Budget::Rest);
        assert_eq!(until, crate::factory::ledger::format_ts(WALL0 + 300_000));
    }

    #[test]
    fn a_refused_call_is_not_counted() {
        let spent = PauseRig::new();
        spent.limit("rest", true);
        rate_limited_error(spent.rest());
        for _ in 0..5 {
            paused_until(spent.rest(), Budget::Rest);
        }
        assert_eq!(count(&spent.budget, Budget::Rest, "api user"), 1);
    }

    #[test]
    fn a_pause_shows_in_the_error_text_the_status_reason_is() {
        let error = TrackerError::Paused {
            login: "rawphp".into(),
            budget: Budget::Graphql,
            until: "2026-11-28T12:00:00.000Z".into(),
        };
        assert_eq!(
            error.to_string(),
            "GitHub's GraphQL limit for rawphp is spent until 2026-11-28T12:00:00.000Z"
        );
        assert_eq!(Budget::Rest.to_string(), "REST");
    }

    mod issue_search {
        use super::*;

        fn search(rig: &PauseRig) -> Result<String, TrackerError> {
            rig.gh.gh(&args(&[
                "api",
                "-X",
                "GET",
                "search/issues",
                "-f",
                "per_page=30",
                "-f",
                "q=palette repo:rawphp/softfac",
            ]))
        }

        fn blockers(rig: &PauseRig) -> Result<String, TrackerError> {
            rig.gh.gh(&args(&[
                "api",
                "repos/rawphp/softfac/issues/7/dependencies/blocked_by",
            ]))
        }

        #[test]
        fn a_rate_limited_search_does_not_pause_the_labels_rest_reads() {
            let rig = PauseRig::new();
            rig.limit("rest", true);
            rate_limited_error(search(&rig));
            rig.limit("rest", false);
            assert_eq!(blockers(&rig).unwrap().trim(), "ok");
            assert_eq!(rig.calls(), 2);
            assert!(rig.budget.lock().unwrap().spent_until.is_empty());
        }

        #[test]
        fn a_search_is_refused_without_a_call_while_the_labels_rest_budget_is_paused() {
            let rig = PauseRig::new();
            rig.limit("rest", true);
            rate_limited_error(blockers(&rig));
            rig.limit("rest", false);
            paused_until(search(&rig), Budget::Rest);
            assert_eq!(rig.calls(), 1);
        }

        #[test]
        fn a_secondary_limit_or_429_on_a_search_still_pauses_the_labels_rest_reads() {
            for stderr in [
                "gh: You have exceeded a secondary rate limit. Please wait a few minutes before you try again. (HTTP 403)",
                "gh: HTTP 429: Too Many Requests",
            ] {
                let rig = PauseRig::new();
                limit_saying(rig.dir.path(), "rest", stderr);
                rate_limited_error(search(&rig));
                rig.limit("rest", false);
                paused_until(blockers(&rig), Budget::Rest);
                assert_eq!(rig.calls(), 1, "{stderr}");
            }
        }

        #[test]
        fn a_search_is_a_rest_call() {
            assert_eq!(
                budget_of(&args(&["api", "-X", "GET", "search/issues", "-f", "q=x"])),
                Budget::Rest
            );
        }
    }
}
