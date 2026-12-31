use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::away::{AwayPost, ScheduleEvent};
use crate::director_thread::{
    DirectorEvent, DirectorMessage, DirectorReply, DirectorSaved, DirectorSummary, place_key,
};
use crate::ids::{AccountId, MachineId, ProjectId, SessionId, WorkspaceId};
use crate::settings::{NeedsInfoMode, Stamp, StuckRetryMode};
use crate::state::SessionState;

/// One run: a repo, an issue in it, and which attempt at that issue this is. Shown and parsed
/// as `<owner>__<repo>__<issue>__<attempt>`, the runner's run id, which names its run file.
///
/// [`RunId::repo`] is lowercase `owner/name`, as [`RunId::new`] makes it. GitHub names are
/// case-insensitive, and so are macOS file systems, so one repo must be one run id. The fields
/// are private, so [`RunId::new`] and parsing, which both check the repo, are the only ways to
/// make one outside this module:
///
/// ```compile_fail,E0451
/// let id = foundry_proto::factory::RunId { repo: "Rawphp/SoftFac".into(), issue: 8, attempt: 1 };
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(type = "string"))]
pub struct RunId {
    repo: String,
    issue: u64,
    attempt: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct UnendedRun {
    pub run: RunId,
    pub step: String,
}

const SHAPE: &str = "expected <owner>__<repo>__<issue>__<attempt>";
const REPO_REASON: &str = "the repo must be <owner>/<name>: the owner uses letters, digits and `-` plus single `_` between them, the name uses letters, digits, `.`, `_` and `-` and is not `.` or `..`";

impl RunId {
    pub fn new(repo: &str, issue: u64, attempt: u32) -> Result<Self, String> {
        let repo = normalise_repo(repo).ok_or_else(|| refused(repo, REPO_REASON))?;
        Ok(Self {
            repo,
            issue,
            attempt,
        })
    }

    pub fn repo(&self) -> &str {
        &self.repo
    }

    pub fn issue(&self) -> u64 {
        self.issue
    }

    pub fn attempt(&self) -> u32 {
        self.attempt
    }

    fn is_valid(&self) -> bool {
        normalise_repo(&self.repo).as_deref() == Some(self.repo.as_str())
    }
}

#[derive(Serialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct RunParts<'a> {
    pub owner: &'a str,
    pub repo: &'a str,
    pub issue: u64,
    pub attempt: u32,
}

impl RunId {
    pub fn parts(&self) -> RunParts<'_> {
        let (owner, repo) = self
            .repo
            .split_once('/')
            .unwrap_or((self.repo.as_str(), ""));
        RunParts {
            owner,
            repo,
            issue: self.issue,
            attempt: self.attempt,
        }
    }
}

trait NamesRun {
    fn named(&self) -> Option<&RunId>;
}

impl NamesRun for Waiting {
    fn named(&self) -> Option<&RunId> {
        self.run.as_ref()
    }
}

impl NamesRun for LiveRun {
    fn named(&self) -> Option<&RunId> {
        Some(&self.run)
    }
}

impl NamesRun for HeldUp {
    fn named(&self) -> Option<&RunId> {
        Some(&self.run)
    }
}

impl NamesRun for FinishedRun {
    fn named(&self) -> Option<&RunId> {
        Some(&self.run)
    }
}

#[derive(Serialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
struct WithParts<'a, T> {
    #[serde(flatten)]
    #[cfg_attr(any(test, feature = "ts"), ts(flatten))]
    item: &'a T,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    parts: Option<RunParts<'a>>,
}

fn with_parts<T: Serialize + NamesRun, S: Serializer>(
    items: &[T],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(items.iter().map(|item| WithParts {
        item,
        parts: item.named().map(RunId::parts),
    }))
}

fn refused(input: &str, reason: &str) -> String {
    format!("{input:?} is not a run id: {reason}")
}

fn normalise_repo(input: &str) -> Option<String> {
    let repo = input.to_ascii_lowercase();
    let (owner, name) = repo.split_once('/')?;
    let owner_ok = !owner.is_empty()
        && !owner.starts_with('_')
        && !owner.ends_with('_')
        && !owner.contains("__")
        && owner
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
    let name_ok = !name.is_empty()
        && name != "."
        && name != ".."
        && name.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        });
    (owner_ok && name_ok).then_some(repo)
}

fn canonical<T: FromStr>(text: &str) -> Option<T> {
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let leading_zero = text.len() > 1 && text.starts_with('0');
    if digits && !leading_zero {
        text.parse().ok()
    } else {
        None
    }
}

macro_rules! host_kinds {
    ($($variant:ident => ($wire:literal, $display:literal, $since:expr)),+ $(,)?) => {
        #[derive(
            Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
        pub enum HostKind {
            $(
                #[serde(rename = $wire)]
                #[cfg_attr(any(test, feature = "ts"), ts(rename = $wire))]
                $variant,
            )+
        }

        impl HostKind {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $wire),+
                }
            }

            pub fn display_name(self) -> &'static str {
                match self {
                    $(Self::$variant => $display),+
                }
            }

            pub fn since(self) -> u16 {
                match self {
                    $(Self::$variant => $since),+
                }
            }
        }

        impl FromStr for HostKind {
            type Err = String;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                match text {
                    $($wire => Ok(Self::$variant),)+
                    _ => Err(format!("{text:?} is not a host kind this build knows")),
                }
            }
        }
    };
}

host_kinds! {
    Vims => ("vims", "Vims", crate::messages::HOSTS_SINCE),
}

impl fmt::Display for HostKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum HostSettings {
    Vims(VimsSettings),
}

impl HostSettings {
    pub fn kind(&self) -> HostKind {
        match self {
            Self::Vims(_) => HostKind::Vims,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(default)]
pub struct VimsSettings {
    pub login: String,
    pub vcpu_limit: u32,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub relay: bool,
}

impl Default for VimsSettings {
    fn default() -> Self {
        Self {
            login: String::new(),
            vcpu_limit: 8,
            relay: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct ProjectHost {
    #[serde(default)]
    pub on: bool,
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub login: String,
    #[serde(flatten)]
    pub options: HostOptions,
}

impl ProjectHost {
    pub fn kind(&self) -> HostKind {
        self.options.kind()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum HostOptions {
    Vims(VimsOptions),
}

impl HostOptions {
    pub fn kind(&self) -> HostKind {
        match self {
            Self::Vims(_) => HostKind::Vims,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(default)]
pub struct VimsOptions {
    pub template: String,
    pub gate_template: String,
}

impl VimsOptions {
    pub fn template(&self) -> Option<&str> {
        named(&self.template)
    }

    pub fn gate_template(&self) -> Option<&str> {
        named(&self.gate_template)
    }
}

fn named(text: &str) -> Option<&str> {
    (!text.trim().is_empty()).then_some(text)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WorkspaceRole {
    Build,
    Gate(u32),
    Resume(u32),
    Feedback(u32),
}

impl fmt::Display for WorkspaceRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Build => f.write_str("build"),
            Self::Gate(k) => write!(f, "g{k}"),
            Self::Resume(k) => write!(f, "r{k}"),
            Self::Feedback(k) => write!(f, "f{k}"),
        }
    }
}

impl FromStr for WorkspaceRole {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let refused =
            || format!("{text:?} is not a workspace role: expected build, g<k>, r<k> or f<k>");
        if text == "build" {
            return Ok(Self::Build);
        }
        let round = |rest: &str| canonical::<u32>(rest).ok_or_else(refused);
        match text.split_at_checked(1) {
            Some(("g", rest)) => Ok(Self::Gate(round(rest)?)),
            Some(("r", rest)) => Ok(Self::Resume(round(rest)?)),
            Some(("f", rest)) => Ok(Self::Feedback(round(rest)?)),
            _ => Err(refused()),
        }
    }
}

impl Serialize for WorkspaceRole {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for WorkspaceRole {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

impl fmt::Display for RunId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (owner, name) = self.repo.split_once('/').unwrap_or((&self.repo, ""));
        write!(f, "{owner}__{name}__{}__{}", self.issue, self.attempt)
    }
}

impl FromStr for RunId {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let bad = || refused(text, SHAPE);
        let (owner, rest) = text.split_once("__").ok_or_else(bad)?;
        let (rest, attempt) = rest.rsplit_once("__").ok_or_else(bad)?;
        let (name, issue) = rest.rsplit_once("__").ok_or_else(bad)?;
        let attempt = canonical(attempt).ok_or_else(bad)?;
        let issue = canonical(issue).ok_or_else(bad)?;
        let repo = format!("{owner}/{name}");
        let repo = normalise_repo(&repo).ok_or_else(|| refused(text, REPO_REASON))?;
        Ok(Self {
            repo,
            issue,
            attempt,
        })
    }
}

impl Serialize for RunId {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if !self.is_valid() {
            return Err(serde::ser::Error::custom(refused(&self.repo, REPO_REASON)));
        }
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for RunId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FactoryRecord {
    pub owner: MachineId,
    pub version: u64,
    #[serde(flatten)]
    pub body: FactoryBody,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "body")]
pub enum FactoryBody {
    #[serde(rename = "run_event")]
    RunEvent(RunEvent),
    #[serde(rename = "factory_status")]
    Status(FactoryStatus),
    #[serde(rename = "machine_held")]
    Held(MachineHeld),
    #[serde(rename = "session_turn")]
    Turn(SessionTurn),
    #[serde(rename = "host_run")]
    HostRun(HostRun),
    #[serde(rename = "host_session")]
    HostSession(HostSession),
    #[serde(rename = "host_workspace")]
    ManualWorkspace(ManualWorkspace),
    #[serde(rename = "account")]
    Account(AccountRecord),
    #[serde(rename = "director")]
    Director(DirectorRecord),
    #[serde(rename = "resume_ask")]
    ResumeAsk(ResumeAsk),
    #[serde(rename = "schedule_event")]
    ScheduleEvent(ScheduleEvent),
    #[serde(rename = "away_post")]
    AwayPost(AwayPost),
    #[serde(rename = "director_event")]
    DirectorEvent(DirectorEvent),
    #[serde(rename = "director_message")]
    DirectorMessage(DirectorMessage),
    #[serde(rename = "director_reply")]
    DirectorReply(DirectorReply),
    #[serde(rename = "director_summary")]
    DirectorSummary(DirectorSummary),
    #[serde(rename = "director_saved")]
    DirectorSaved(DirectorSaved),
    #[serde(rename = "council_settle")]
    CouncilSettle(CouncilSettleRecord),
    #[serde(rename = "queue")]
    Queue(QueueRecord),
    #[serde(rename = "run_answer")]
    RunAnswer(RunAnswerRecord),
}

impl FactoryBody {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::RunEvent(_) => "run_event",
            Self::Status(_) => "factory_status",
            Self::Held(_) => "machine_held",
            Self::Turn(_) => "session_turn",
            Self::HostRun(_) => "host_run",
            Self::HostSession(_) => "host_session",
            Self::ManualWorkspace(_) => "host_workspace",
            Self::Account(_) => "account",
            Self::Director(_) => "director",
            Self::ResumeAsk(_) => "resume_ask",
            Self::ScheduleEvent(_) => "schedule_event",
            Self::AwayPost(_) => "away_post",
            Self::DirectorEvent(_) => "director_event",
            Self::DirectorMessage(_) => "director_message",
            Self::DirectorReply(_) => "director_reply",
            Self::DirectorSummary(_) => "director_summary",
            Self::DirectorSaved(_) => "director_saved",
            Self::CouncilSettle(_) => "council_settle",
            Self::Queue(_) => "queue",
            Self::RunAnswer(_) => "run_answer",
        }
    }

    pub fn since(&self) -> u16 {
        match self {
            Self::HostRun(_) => crate::messages::HOSTS_SINCE,
            Self::HostSession(_) | Self::ManualWorkspace(_) => crate::messages::HOST_SESSIONS_SINCE,
            Self::Account(_) => crate::messages::ACCOUNTS_SINCE,
            Self::Director(_) => crate::messages::DIRECTOR_SINCE,
            Self::ResumeAsk(_) => crate::messages::FACTORY_RESUME_SINCE,
            Self::ScheduleEvent(_) | Self::AwayPost(_) => crate::messages::AWAY_SINCE,
            Self::DirectorEvent(_)
            | Self::DirectorMessage(_)
            | Self::DirectorReply(_)
            | Self::DirectorSummary(_)
            | Self::DirectorSaved(_) => crate::messages::DIRECTOR_THREAD_SINCE,
            Self::CouncilSettle(_) => crate::messages::COUNCIL_SETTLE_SINCE,
            Self::Queue(_) => crate::messages::QUEUE_RECORD_SINCE,
            Self::RunAnswer(_) => crate::messages::RUN_ANSWER_SINCE,
            Self::RunEvent(_) | Self::Status(_) | Self::Held(_) | Self::Turn(_) => {
                crate::messages::MIN_PROTOCOL
            }
        }
    }

    pub fn place(&self) -> Option<Stamp> {
        match self {
            Self::DirectorEvent(event) => Some(event.place),
            Self::DirectorMessage(message) => Some(message.place),
            Self::DirectorReply(reply) => Some(reply.place),
            Self::DirectorSummary(summary) => Some(summary.place),
            Self::DirectorSaved(_)
            | Self::RunEvent(_)
            | Self::Status(_)
            | Self::Held(_)
            | Self::Turn(_)
            | Self::HostRun(_)
            | Self::HostSession(_)
            | Self::ManualWorkspace(_)
            | Self::Account(_)
            | Self::Director(_)
            | Self::ResumeAsk(_)
            | Self::ScheduleEvent(_)
            | Self::AwayPost(_)
            | Self::CouncilSettle(_)
            | Self::Queue(_)
            | Self::RunAnswer(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FactoryKey {
    pub kind: &'static str,
    pub id: String,
}

impl FactoryRecord {
    pub fn key(&self) -> FactoryKey {
        let id = match &self.body {
            FactoryBody::RunEvent(event) => {
                format!("{}/{}/{}", event.run, self.owner, self.version)
            }
            FactoryBody::Status(status) => format!("{}/{}", status.project, self.owner),
            FactoryBody::Held(_) => self.owner.to_string(),
            FactoryBody::ScheduleEvent(event) => format!(
                "{}/{}/{}/{}",
                event.schedule, event.slot.0, self.owner, self.version
            ),
            FactoryBody::AwayPost(_) => format!("{}/{}", self.owner, self.version),
            FactoryBody::Turn(turn) => format!("{}/{}", turn.session, self.owner),
            FactoryBody::HostRun(host) => format!("{}/{}", host.run, host.generation),
            FactoryBody::HostSession(session) => {
                format!("{}/{}/{}", session.session, session.generation, self.owner)
            }
            FactoryBody::ManualWorkspace(workspace) => {
                format!("{}/{}", workspace.workspace, self.owner)
            }
            FactoryBody::Account(account) => account.id.to_string(),
            FactoryBody::Director(director) => format!("{}/{}", director.run, director.generation),
            FactoryBody::ResumeAsk(ask) => format!("{}/{}", ask.run, ask.generation),
            FactoryBody::DirectorEvent(DirectorEvent { place, .. })
            | FactoryBody::DirectorMessage(DirectorMessage { place, .. })
            | FactoryBody::DirectorReply(DirectorReply { place, .. })
            | FactoryBody::DirectorSummary(DirectorSummary { place, .. }) => place_key(place),
            FactoryBody::DirectorSaved(saved) => format!(
                "{}/{}/{}",
                place_key(&saved.summary),
                saved.proposal,
                self.owner
            ),
            FactoryBody::CouncilSettle(settle) => {
                format!("{}/{}/{}", settle.run, settle.finding, self.owner)
            }
            FactoryBody::Queue(queue) => format!("{}/{}", queue.project, queue.generation),
            FactoryBody::RunAnswer(answer) => format!("{}/{}", answer.run, answer.generation),
        };
        FactoryKey {
            kind: self.body.kind(),
            id,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct RunEvent {
    pub run: RunId,
    pub generation: u64,
    pub ts: String,
    pub ms: u64,
    pub event: String,
    #[cfg_attr(any(test, feature = "ts"), ts(type = "Record<string, unknown>"))]
    pub data: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(type = "Record<string, unknown>"))]
    pub cause: Option<Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostRun {
    pub run: RunId,
    pub generation: u64,
    #[serde(flatten)]
    pub body: HostRunBody,
}

impl HostRun {
    pub fn vims(&self) -> &VimsRun {
        let HostRunBody::Vims(run) = &self.body;
        run
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum HostRunBody {
    Vims(VimsRun),
}

impl HostRunBody {
    pub fn kind(&self) -> HostKind {
        match self {
            Self::Vims(_) => HostKind::Vims,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumeAsk {
    pub run: RunId,
    pub generation: u64,
    pub session: SessionId,
    pub asked_by: ResumeAsker,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub used: Vec<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub public_reason: bool,
    #[serde(flatten)]
    pub state: ResumeState,
}

impl ResumeAsk {
    pub fn starting(&self) -> bool {
        self.state == ResumeState::Starting
    }

    pub fn failed(&self) -> Option<ResumeFailure> {
        match self.state {
            ResumeState::Failed { cause, .. } => Some(cause),
            ResumeState::Starting | ResumeState::Deleted => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "by", rename_all = "snake_case")]
pub enum ResumeAsker {
    Card { machine: MachineId },
    Comment { id: u64, login: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ResumeState {
    Starting,
    Failed {
        cause: ResumeFailure,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    Deleted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResumeFailure {
    Gone,
    Unknown,
    Error,
    Refused,
    Unreachable,
}

impl ResumeFailure {
    pub fn word(self) -> &'static str {
        match self {
            Self::Gone => "gone",
            Self::Unknown => "unknown",
            Self::Error => "error",
            Self::Refused => "refused",
            Self::Unreachable => "unreachable",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CouncilSettleRecord {
    pub run: RunId,
    pub repo: String,
    pub pr: u64,
    pub finding: String,
    pub reason: String,
    pub ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunAnswerRecord {
    pub run: RunId,
    pub generation: u64,
    pub answers: Vec<GivenAnswer>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub logins: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub posted: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resumed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<AnswerFailure>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct GivenAnswer {
    pub id: String,
    pub kind: AnswerKind,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum AnswerKind {
    Settle,
    Fix,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct AnswerFailure {
    pub part: AnswerPart,
    pub reason: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum AnswerPart {
    Post,
    Resume,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectorRecord {
    pub run: RunId,
    pub generation: u64,
    #[serde(flatten)]
    pub stop: DirectorStop,
    pub title_digest: String,
    pub body_digest: String,
    pub approved_at: String,
    pub approved_by: String,
    #[serde(flatten)]
    pub state: DirectorState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<DirectorDraft>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<DirectorDecision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided: Option<DirectorDecided>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub posted_by: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub apps: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused_label: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueRecord {
    pub project: ProjectId,
    pub generation: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<QueuePlace>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub next: Vec<RunId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub presses: Vec<QueuePress>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub try_again: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stops: Vec<QueueStop>,
}

impl QueueRecord {
    pub fn new(project: ProjectId, generation: u64) -> Self {
        Self {
            project,
            generation,
            order: Vec::new(),
            next: Vec::new(),
            presses: Vec::new(),
            try_again: false,
            stops: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueStop {
    pub why: QueueStopWhy,
    pub tip: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tried_again: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum QueueStopWhy {
    Check {
        check: String,
        candidates: Vec<String>,
    },
    TipCheck {
        check: String,
        candidates: Vec<String>,
    },
    OtherContent {
        pull: u64,
        commit: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuePlace {
    pub run: RunId,
    pub head: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuePress {
    pub run: RunId,
    pub head: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waives: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DirectorDecided {
    pub generation: u64,
    pub version: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DirectorStop {
    NeedsInfo { mode: NeedsInfoMode },
    StuckRetry { mode: StuckRetryMode },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum DirectorState {
    Waiting,
    NotDrafted,
    Drafting {
        machine: MachineId,
        workspace: WorkspaceId,
    },
    Drafted,
    LeftForPerson,
    Left,
    Sending,
    Posted,
    Readied {
        attempt: u32,
    },
    Held,
    Dead,
    Refused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectorStateName {
    Waiting,
    NotDrafted,
    Drafting,
    Drafted,
    LeftForPerson,
    Left,
    Sending,
    Posted,
    Readied,
    Held,
    Dead,
    Refused,
}

impl DirectorStateName {
    pub fn name(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::NotDrafted => "not_drafted",
            Self::Drafting => "drafting",
            Self::Drafted => "drafted",
            Self::LeftForPerson => "left_for_person",
            Self::Left => "left",
            Self::Sending => "sending",
            Self::Posted => "posted",
            Self::Readied => "readied",
            Self::Held => "held",
            Self::Dead => "dead",
            Self::Refused => "refused",
        }
    }
}

impl std::fmt::Display for DirectorStateName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

impl DirectorState {
    pub fn named(&self) -> DirectorStateName {
        match self {
            Self::Waiting => DirectorStateName::Waiting,
            Self::NotDrafted => DirectorStateName::NotDrafted,
            Self::Drafting { .. } => DirectorStateName::Drafting,
            Self::Drafted => DirectorStateName::Drafted,
            Self::LeftForPerson => DirectorStateName::LeftForPerson,
            Self::Left => DirectorStateName::Left,
            Self::Sending => DirectorStateName::Sending,
            Self::Posted => DirectorStateName::Posted,
            Self::Readied { .. } => DirectorStateName::Readied,
            Self::Held => DirectorStateName::Held,
            Self::Dead => DirectorStateName::Dead,
            Self::Refused => DirectorStateName::Refused,
        }
    }

    pub fn name(&self) -> &'static str {
        self.named().name()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DirectorDraft {
    Answer {
        text: String,
        citations: Vec<DirectorCitation>,
        learnings: Vec<DirectorLearning>,
    },
    Retry {
        reason: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        checks: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default_commit: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DirectorCitation {
    Learning { number: u64 },
    Read { path: String },
    Issue,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct DirectorLearning {
    pub number: u64,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DirectorDecision {
    Sent { machine: MachineId },
    SentEdited { machine: MachineId, text: String },
    Left { machine: MachineId },
    Director,
}

impl DirectorDecision {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Sent { .. } => "sent",
            Self::SentEdited { .. } => "sent_edited",
            Self::Left { .. } => "left",
            Self::Director => "director",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VimsRun {
    pub workspaces: Vec<VimsWorkspace>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excused: Vec<(u64, u64)>,
    #[serde(default, skip_serializing_if = "TurnMode::is_headless")]
    pub turn_mode: TurnMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placed_by: Option<MachineId>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TurnMode {
    #[default]
    Headless,
    #[serde(other)]
    Relay,
}

impl TurnMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Headless => "headless",
            Self::Relay => "relay",
        }
    }

    pub fn is_headless(&self) -> bool {
        *self == Self::Headless
    }
}

impl fmt::Display for TurnMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VimsWorkspace {
    pub role: WorkspaceRole,
    pub source: String,
    pub commit: String,
    #[serde(default)]
    pub setup: Vec<String>,
    #[serde(default)]
    pub attempts: BTreeMap<String, u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vims_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<VimsLaunch>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub sleep_starts: BTreeSet<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provisions: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_connection: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rederived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vcpu: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct HostSession {
    pub session: SessionId,
    pub generation: u64,
    pub owner: MachineId,
    pub workspace: WorkspaceId,
    pub project: ProjectId,
    pub task: SessionTask,
    pub state: SessionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub since: Option<u64>,
    pub offset: u64,
    pub prompts: u64,
    #[serde(default)]
    pub steps: SessionSteps,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub sent: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub acted: Option<u64>,
    #[serde(default)]
    pub keyboard: Keyboard,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub open: Option<OpenMessage>,
    #[serde(default)]
    pub power: Power,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub pane: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub stop_pending: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub prompt_unconfirmed: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub fresh_resume: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub failure: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<BTreeMap<String, u32>>")
    )]
    pub attempts: BTreeMap<String, u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionTask {
    Manual,
    Factory { run: RunId },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(default)]
pub struct SessionSteps {
    pub launch: u32,
    pub capture: u32,
    pub kill: u32,
    pub wake: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(tag = "holder", rename_all = "snake_case")]
pub enum Keyboard {
    #[default]
    Factory,
    Person,
    HandingBack {
        target: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct OpenMessage {
    pub n: u64,
    pub ended: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(type = "string"))]
#[serde(transparent)]
pub struct IdentityKey(String);

impl IdentityKey {
    pub fn new(org_id: &str, email: &str) -> Self {
        Self(format!("{org_id}/{email}"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn email(&self) -> &str {
        self.0
            .split_once('/')
            .map_or(self.as_str(), |(_, email)| email)
    }

    pub fn is_key(&self) -> bool {
        self.0.starts_with("key/")
    }
}

impl fmt::Display for IdentityKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    #[default]
    Claude,
    Codex,
    Antigravity,
    Grok,
    #[serde(other)]
    Unknown,
}

impl Provider {
    pub fn is_claude(&self) -> bool {
        *self == Self::Claude
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Codex => "codex",
            Provider::Antigravity => "antigravity",
            Provider::Grok => "grok",
            Provider::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum AccountKind {
    #[default]
    Subscription,
    ApiKey,
    Endpoint,
    #[serde(other)]
    Unknown,
}

impl AccountKind {
    pub fn is_subscription(&self) -> bool {
        *self == Self::Subscription
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct AgentModel {
    pub model: String,
    pub effort: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct AgentHeld {
    pub provider: Provider,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Vec<AgentHeldModel>>")
    )]
    pub models: Vec<AgentHeldModel>,
    #[serde(default, skip_serializing_if = "AgentCan::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<AgentCan>"))]
    pub seat: AgentCan,
    #[serde(default, skip_serializing_if = "AgentCan::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<AgentCan>"))]
    pub build: AgentCan,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub signed_in: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct AgentHeldModel {
    pub model: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Vec<String>>"))]
    pub efforts: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct AgentCan {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub can: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub why: Option<String>,
}

impl AgentCan {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

pub const ANTIGRAVITY_SEATS_OPEN: bool = false;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum AccountStatus {
    Ready,
    SignedOut,
    AtLimit,
    Failed,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct AtLimit {
    pub session: SessionId,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct Plan {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub subscription: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub tier: Option<String>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.subscription.is_none() && self.tier.is_none()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct AccountRecord {
    pub id: AccountId,
    pub owner: MachineId,
    pub provider: Provider,
    #[serde(default, skip_serializing_if = "AccountKind::is_subscription")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<AccountKind>"))]
    pub kind: AccountKind,
    pub identity: IdentityKey,
    pub email: String,
    #[serde(default, skip_serializing_if = "Plan::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Plan>"))]
    pub plan: Plan,
    pub directory: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub default_login: bool,
    pub status: AccountStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub at_limit: Option<AtLimit>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub removed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthStatus {
    SignedIn(SignIn),
    SignedOut,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignIn {
    pub identity: IdentityKey,
    pub email: String,
    pub plan: Plan,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthStatusError {
    Unreadable,
    NoLoggedIn,
    Missing(&'static str),
    Invalid(&'static str),
}

impl fmt::Display for AuthStatusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable => {
                f.write_str("auth status is not a JSON object of the expected shape")
            }
            Self::NoLoggedIn => f.write_str("auth status has no loggedIn"),
            Self::Missing(field) => write!(f, "auth status says loggedIn but has no {field}"),
            Self::Invalid(field) => write!(
                f,
                "auth status has an {field} that cannot be part of an identity key"
            ),
        }
    }
}

impl std::error::Error for AuthStatusError {}

#[derive(Deserialize)]
struct RawAuthStatus {
    #[serde(rename = "loggedIn")]
    logged_in: Option<bool>,
    email: Option<String>,
    #[serde(rename = "orgId")]
    org_id: Option<String>,
    #[serde(rename = "subscriptionType")]
    subscription_type: Option<Value>,
    #[serde(rename = "planTier")]
    plan_tier: Option<Value>,
}

fn display_field(value: Option<Value>) -> Option<String> {
    match value? {
        Value::String(text) if !text.is_empty() => Some(text),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

pub fn read_auth_status(text: &str) -> Result<AuthStatus, AuthStatusError> {
    let raw: RawAuthStatus = serde_json::from_str(text).map_err(|_| AuthStatusError::Unreadable)?;
    match raw.logged_in {
        None => return Err(AuthStatusError::NoLoggedIn),
        Some(false) => return Ok(AuthStatus::SignedOut),
        Some(true) => {}
    }
    let email = raw
        .email
        .filter(|email| !email.is_empty())
        .ok_or(AuthStatusError::Missing("email"))?;
    let org_id = raw
        .org_id
        .filter(|org_id| !org_id.is_empty())
        .ok_or(AuthStatusError::Missing("orgId"))?;
    if org_id.contains('/') {
        return Err(AuthStatusError::Invalid("orgId"));
    }
    Ok(AuthStatus::SignedIn(SignIn {
        identity: IdentityKey::new(&org_id, &email),
        email,
        plan: Plan {
            subscription: display_field(raw.subscription_type),
            tier: display_field(raw.plan_tier),
        },
    }))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct ManualWorkspace {
    pub workspace: WorkspaceId,
    pub owner: MachineId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub vims_id: Option<String>,
    pub name: String,
    pub project: ProjectId,
    pub branch: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub vcpu: Option<u32>,
    #[serde(default)]
    pub power: Power,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub created: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub setup_failed: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub removal_asked: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub removed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VimsLaunch {
    pub turn: u32,
    pub line: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct FactoryStatus {
    pub project: ProjectId,
    pub pass: u64,
    pub holds: bool,
    pub generation: u64,
    pub not_holding: Option<NotHolding>,
    pub idle: Option<String>,
    pub owner_ignored: bool,
    #[serde(serialize_with = "with_parts")]
    #[cfg_attr(any(test, feature = "ts"), ts(as = "Vec<WithParts<'static, Waiting>>"))]
    pub ready: Vec<Waiting>,
    #[serde(serialize_with = "with_parts")]
    #[cfg_attr(any(test, feature = "ts"), ts(as = "Vec<WithParts<'static, Waiting>>"))]
    pub feedback_waiting: Vec<Waiting>,
    #[serde(serialize_with = "with_parts")]
    #[cfg_attr(any(test, feature = "ts"), ts(as = "Vec<WithParts<'static, LiveRun>>"))]
    pub runs: Vec<LiveRun>,
    #[serde(serialize_with = "with_parts")]
    #[cfg_attr(any(test, feature = "ts"), ts(as = "Vec<WithParts<'static, HeldUp>>"))]
    pub held_up: Vec<HeldUp>,
    pub gate_infra: Vec<RunId>,
    #[serde(serialize_with = "with_parts")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(as = "Vec<WithParts<'static, FinishedRun>>")
    )]
    pub finished: Vec<FinishedRun>,
    pub foreign: Vec<ForeignClaim>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Vec<HostWorkspace>>")
    )]
    pub to_remove: Vec<HostWorkspace>,
    #[serde(default)]
    #[cfg_attr(any(test, feature = "ts"), ts(as = "Option<ActingAsWritten<'static>>"))]
    pub credential: Option<ActingAs>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub pool: Option<PoolLine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub typical_minutes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub typical_build_minutes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub typical_ready_minutes: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Vec<RunId>>"))]
    pub unreadable: Vec<RunId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Vec<GateInfraDetail>>")
    )]
    pub gate_infra_detail: Vec<GateInfraDetail>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Vec<RunId>>"))]
    pub director_token_missing: Vec<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub queue: Option<QueueLine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub app_to_install: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct GateInfraDetail {
    pub run: RunId,
    pub reason: String,
    pub failures: u32,
    pub passes_left: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct HostWorkspace {
    pub kind: HostKind,
    pub run: RunId,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub waits_on: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub on_host: Option<OnHost>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum Power {
    Running,
    Paused,
    Asleep,
    Stopped,
    #[default]
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct OnHost {
    pub name: String,
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub vcpu: Option<u32>,
    #[serde(default)]
    pub power: Power,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub created: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ActingAs {
    App { slug: String },
    Login { login: String },
}

#[derive(Serialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(rename = "ActingAs"))]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ActingAsWritten<'a> {
    App {
        slug: &'a str,
        #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<String>"))]
        text: String,
    },
    Login {
        login: &'a str,
        #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<String>"))]
        text: String,
    },
}

impl Serialize for ActingAs {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let text = self.to_string();
        match self {
            Self::App { slug } => ActingAsWritten::App { slug, text },
            Self::Login { login } => ActingAsWritten::Login { login, text },
        }
        .serialize(serializer)
    }
}

impl fmt::Display for ActingAs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::App { slug } => write!(f, "app {slug}"),
            Self::Login { login } => write!(f, "login {login}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NotHolding {
    NoToken { login: String },
    HeldBy { machine: MachineId, generation: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct Waiting {
    pub issue: u64,
    pub title: String,
    pub reason: String,
    #[serde(default)]
    pub run: Option<RunId>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub high_priority: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub postponed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Vec<IssueRef>>"))]
    pub blocked_by: Vec<IssueRef>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub blockers_read: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub director: Option<WaitingDirector>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum WaitingDirector {
    Answered,
    Retried,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct IssueRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub repo: Option<String>,
    pub number: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct LiveRun {
    pub run: RunId,
    pub title: String,
    pub step: String,
    pub machine: MachineId,
    pub gate_retries_used: u32,
    pub minutes_used: u64,
    pub workspaces: Vec<WorkspaceId>,
    pub sessions: Vec<SessionId>,
    #[serde(default)]
    pub holds_slot: bool,
    #[serde(default)]
    pub holds_gate: bool,
    #[serde(default)]
    pub relaunching: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub host: Option<RunOnHost>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub gating: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub pr_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub claimed_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub built_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub gate_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub activity: Option<RunActivity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub activity_since: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub ruling: Option<RunRuling>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub decision: Option<RunDecision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub limits_minutes: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub stop_requested: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub gate_machine: Option<MachineId>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub conflict: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub merge_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub merge_blocked: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub gate_attempt: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub queue: Option<RunQueue>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum RunQueueState {
    Testing,
    Waiting,
    Person,
    Out,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct QueueHold {
    pub key: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct RunQueue {
    pub state: RunQueueState,
    pub head: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub place: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub why: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub next: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Vec<QueueHold>>"))]
    pub holds: Vec<QueueHold>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct QueueLine {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub line: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub try_again: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum RunActivity {
    SettingUp,
    Building,
    GateRunning,
    GateSlot,
    GateSession,
    Checks,
    Reviewing,
    SendingBack,
    Ruling,
    Finishing,
    BackingOff,
    Archiving,
    WaitingOnMachine,
    WaitingForTurn,
    WaitingForDirectorToken,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct RunRuling {
    pub k: u32,
    pub ids: Vec<String>,
    pub machine: String,
    pub workspace: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub login: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Vec<RunRulingFinding>>")
    )]
    pub findings: Vec<RunRulingFinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub comment: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub could_not_rule: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct RunDecision {
    pub pr_url: String,
    pub questions: Vec<RunQuestion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Vec<RunRulingFinding>>")
    )]
    pub decided: Vec<RunRulingFinding>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct RunQuestion {
    pub id: String,
    pub question: String,
    pub choices: Vec<RunChoice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub answer: Option<RunAnswer>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct RunChoice {
    pub kind: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct RunAnswer {
    pub kind: String,
    pub text: String,
    pub by: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct RunRulingFinding {
    pub id: String,
    pub ruling: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct RunOnHost {
    pub kind: HostKind,
    pub workspace: String,
    pub unreachable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub waits_on: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub power: Option<Power>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Vec<OnHost>>"))]
    pub workspaces: Vec<OnHost>,
}

macro_rules! stuck_codes {
    ($($variant:ident => $text:literal,)+) => {
        #[derive(Clone, Debug, PartialEq, Eq)]
        pub enum StuckCode {
            $($variant,)+
            Other(String),
        }

        impl StuckCode {
            pub fn as_str(&self) -> &str {
                match self {
                    $(Self::$variant => $text,)+
                    Self::Other(code) => code,
                }
            }
        }

        impl From<&str> for StuckCode {
            fn from(code: &str) -> Self {
                match code {
                    $($text => Self::$variant,)+
                    other => Self::Other(other.to_owned()),
                }
            }
        }
    };
}

stuck_codes! {
    ReviewRoundsSpent => "review-rounds-spent",
    ReviewNoProgress => "review-no-progress",
    GateNoChange => "gate-no-change",
    GateRetriesUsedUp => "gate-retries-used-up",
    ChecksRetriesUsedUp => "checks-retries-used-up",
    HeadKeptMoving => "head-kept-moving",
    ReviewNoChange => "review-no-change",
    ReviewFileChanged => "review-file-changed",
    ReviewStateChanged => "review-state-changed",
    ReviewHandedOff => "review-handed-off",
    ReviewCouldNotRun => "review-could-not-run",
    ArbiterRuledAgain => "arbiter-ruled-again",
    ArbiterCouldNotRule => "arbiter-could-not-rule",
    ArbiterUnsure => "arbiter-unsure",
    GateSessionWrote => "gate-session-wrote",
    GateSessionWaited => "gate-session-waited",
    ThreadGone => "thread-gone",
    SessionEndedBadly => "session-ended-badly",
    MachineUnreachable => "machine-unreachable",
    ClaimBranchKept => "claim-branch-kept",
    ResumeApprovalUnconfirmed => "resume-approval-unconfirmed",
    TurnUnreadable => "turn-unreadable",
    SessionFailedAtLaunch => "session-failed-at-launch",
    GateFailureUnsent => "gate-failure-unsent",
    ResumeSetupFailed => "resume-setup-failed",
    ResumeLaunchFailed => "resume-launch-failed",
    FeedbackSetupFailed => "feedback-setup-failed",
    FeedbackLaunchFailed => "feedback-launch-failed",
    LaunchFailed => "launch-failed",
    SetupFailed => "setup-failed",
    SessionWaiting => "session-waiting",
    TurnRefused => "turn-refused",
    SessionStuck => "session-stuck",
    SessionWrongAccount => "session-wrong-account",
    SessionGone => "session-gone",
    SessionEnded => "session-ended",
    SessionApiError => "session-api-error",
    TimeLimit => "time-limit",
    StopRequested => "stop-requested",
    LabelRemoved => "label-removed",
    AssigneeChanged => "assignee-changed",
    StuckResumed => "stuck-resumed",
    TextChangedBeforeStart => "text-changed-before-start",
    TextChangedDuringBuild => "text-changed-during-build",
    EditsUnverifiable => "edits-unverifiable",
    ApprovalUnconfirmed => "approval-unconfirmed",
    PrNotBound => "pr-not-bound",
    GateCouldNotRun => "gate-could-not-run",
    ChecksTimedOut => "checks-timed-out",
    BuildArchiveFailed => "build-archive-failed",
    GateArchiveFailed => "gate-archive-failed",
    GateEndRefused => "gate-end-refused",
}

impl fmt::Display for StuckCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<String> for StuckCode {
    fn from(code: String) -> Self {
        match Self::from(code.as_str()) {
            Self::Other(_) => Self::Other(code),
            known => known,
        }
    }
}

impl Serialize for StuckCode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for StuckCode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::from)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct HeldUp {
    pub run: RunId,
    pub kind: HeldUpKind,
    pub reason: String,
    #[serde(default)]
    pub workspaces: Vec<WorkspaceId>,
    #[serde(default)]
    pub pr_url: Option<String>,
    #[serde(default, rename = "sessions", with = "last_session")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(rename = "sessions", as = "Vec<SessionId>")
    )]
    pub session: Option<SessionId>,
    #[serde(default)]
    pub retryable: bool,
    #[serde(default)]
    pub approved_at: Option<String>,
    #[serde(default, deserialize_with = "known_target")]
    #[cfg_attr(any(test, feature = "ts"), ts(type = "string | null"))]
    pub machine: Option<Target>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub held_since: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<String>"))]
    pub code: Option<StuckCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub draft: Option<HeldDraft>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub resume: Option<HeldResume>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub decision: Option<RunDecision>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct HeldResume {
    #[serde(default)]
    pub state: HeldResumeState,
    #[serde(default)]
    #[cfg_attr(any(test, feature = "ts"), ts(type = "number"))]
    pub version: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum HeldResumeState {
    Starting,
    Failed,
    #[default]
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum HeldDraftKind {
    #[default]
    NeedsInfo,
    StuckRetry,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct HeldDraft {
    #[serde(default)]
    pub kind: HeldDraftKind,
    #[serde(default)]
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub machine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub questions: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub answer: Option<HeldAnswer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub retry: Option<HeldRetry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub decision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub comment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub version: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct HeldAnswer {
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Vec<HeldCitation>>")
    )]
    pub citations: Vec<HeldCitation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Vec<HeldLearning>>")
    )]
    pub learnings: Vec<HeldLearning>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HeldCitation {
    Learning {
        number: u64,
    },
    Read {
        path: String,
    },
    Issue,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct HeldLearning {
    #[serde(default)]
    pub number: u64,
    #[serde(default)]
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct HeldRetry {
    #[serde(default)]
    pub reason: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Vec<String>>"))]
    pub checks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub commit: Option<String>,
}

mod last_session {
    use serde::{Deserialize, Deserializer, Serializer};

    use crate::ids::SessionId;

    pub fn serialize<S: Serializer>(session: &Option<SessionId>, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(session)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<SessionId>, D::Error> {
        Ok(Vec::<SessionId>::deserialize(d)?.pop())
    }
}

fn known_target<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Target>, D::Error> {
    Ok(Option::<String>::deserialize(d)?.and_then(|text| text.parse().ok()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(type = "string"))]
pub enum Target {
    Machine(MachineId),
    Host(HostKind),
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Machine(machine) => machine.fmt(f),
            Self::Host(kind) => kind.fmt(f),
        }
    }
}

impl FromStr for Target {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if let Ok(uuid) = uuid::Uuid::parse_str(text)
            && uuid.to_string() == text
        {
            return Ok(Self::Machine(MachineId(uuid)));
        }
        text.parse().map(Self::Host)
    }
}

impl Target {
    pub fn claimed_host(claim: Option<&str>) -> Option<HostKind> {
        match claim?.parse() {
            Ok(Self::Host(kind)) => Some(kind),
            _ => None,
        }
    }
}

impl Serialize for Target {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Target {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum HeldUpKind {
    Stuck,
    NeedsInfo,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct FinishedRun {
    pub run: RunId,
    pub title: String,
    pub outcome: RunOutcome,
    pub pr_end: Option<PrEnd>,
    pub pr_url: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case")]
pub enum RunOutcome {
    PrOpen,
    Stuck,
    NeedsInfo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "kebab-case")]
pub enum PrEnd {
    Merged,
    Closed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct ForeignClaim {
    pub issue: u64,
    pub title: String,
    pub state: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct MachineHeld {
    pub logins: Vec<String>,
    pub skill: bool,
    #[serde(default)]
    pub default: Option<String>,
    #[serde(default)]
    pub gateway: Option<GatewayKeys>,
    #[serde(default)]
    pub vims: Option<bool>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub review: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub notify_webhook: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "known_session_keys"
    )]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub session_keys: Option<SessionKeys>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Vec<HubSkill>>"))]
    pub hub: Option<Vec<HubSkill>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Vec<String>>"))]
    pub skipped: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub claude: Option<ClaudeCode>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub writes_lessons: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Vec<AgentHeld>>"))]
    pub agents: Vec<AgentHeld>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Vec<Provider>>"))]
    pub unread_agents: Vec<Provider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub sandbox: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub sandbox_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Vec<ProjectId>>"))]
    pub unheard: Vec<ProjectId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Vec<CliUpdate>>"))]
    pub cli_updates: Vec<CliUpdate>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct CliUpdate {
    pub provider: Provider,
    pub installed: String,
    pub latest: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub failed: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct ClaudeCode {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub version: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum KeysMode {
    Issued,
    IssuedOrStatic,
    Static,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct HubSkill {
    pub name: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<String>"))]
    pub alias: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct SessionKeys {
    pub mode: KeysMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub epoch: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub refused: Option<String>,
}

fn known_session_keys<'de, D: Deserializer<'de>>(d: D) -> Result<Option<SessionKeys>, D::Error> {
    Ok(Option::<Value>::deserialize(d)?.and_then(|keys| serde_json::from_value(keys).ok()))
}

impl MachineHeld {
    pub fn token(&self, kind: HostKind) -> Option<bool> {
        match kind {
            HostKind::Vims => self.vims,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct GatewayKeys {
    pub key: bool,
    pub management: bool,
    #[serde(default, skip_serializing_if = "GatewayUrlSource::is_none")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<GatewayUrlSource>")
    )]
    pub url: GatewayUrlSource,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum GatewayUrlSource {
    Stored,
    Install,
    #[default]
    #[serde(other)]
    None,
}

impl GatewayUrlSource {
    pub fn is_none(&self) -> bool {
        *self == Self::None
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTurn {
    pub session: SessionId,
    pub workspace: WorkspaceId,
    pub project: ProjectId,
    pub turn: u64,
    pub prompts: u64,
    pub question: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(default)]
pub struct FactorySettings {
    pub paused: bool,
    #[serde(
        serialize_with = "write_poll_seconds",
        deserialize_with = "read_poll_seconds"
    )]
    pub poll_seconds: u32,
    pub feedback_seconds: u64,
    pub max_runs: u32,
    pub max_gates: u32,
    pub model: String,
    pub effort: String,
    #[serde(default, skip_serializing_if = "PoolMode::is_ignore")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<PoolMode>"))]
    pub pool: PoolMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub codex: Option<AgentModel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub project_defaults: Option<ProjectDefaults>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(default)]
pub struct ProjectDefaults {
    pub login: String,
    pub on: bool,
    pub priority: Priority,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(default)]
pub struct Follows {
    pub login: bool,
    pub on: bool,
    pub priority: bool,
}

impl Follows {
    pub const ALL: Self = Self {
        login: true,
        on: true,
        priority: true,
    };

    pub fn any(self) -> bool {
        self.login || self.on || self.priority
    }

    pub(crate) fn is_none(&self) -> bool {
        !self.any()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum PoolMode {
    DeferBulk,
    #[default]
    #[serde(other)]
    Ignore,
}

impl PoolMode {
    pub const ALL: [PoolMode; 2] = [Self::Ignore, Self::DeferBulk];

    pub fn name(self) -> &'static str {
        match self {
            Self::Ignore => "ignore",
            Self::DeferBulk => "defer_bulk",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.name() == name)
    }

    pub fn is_ignore(&self) -> bool {
        *self == Self::Ignore
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct PoolLine {
    pub state: PoolState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub horizon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub reason: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum PoolState {
    Free,
    Spent,
    NoAccounts,
    #[default]
    #[serde(other)]
    Unknown,
}

pub const POLL_SECONDS_MIN: u32 = 10;
pub const POLL_SECONDS_MAX: u32 = 60;

fn poll_seconds_refused(seconds: impl fmt::Display) -> String {
    format!("poll_seconds is {seconds}: it must be from {POLL_SECONDS_MIN} to {POLL_SECONDS_MAX}")
}

fn write_poll_seconds<S: Serializer>(seconds: &u32, s: S) -> Result<S::Ok, S::Error> {
    if (POLL_SECONDS_MIN..=POLL_SECONDS_MAX).contains(seconds) {
        s.serialize_u32(*seconds)
    } else {
        Err(serde::ser::Error::custom(poll_seconds_refused(seconds)))
    }
}

fn read_poll_seconds<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    let seconds = u64::deserialize(d)?;
    u32::try_from(seconds)
        .ok()
        .filter(|s| (POLL_SECONDS_MIN..=POLL_SECONDS_MAX).contains(s))
        .ok_or_else(|| serde::de::Error::custom(poll_seconds_refused(seconds)))
}

impl Default for FactorySettings {
    fn default() -> Self {
        Self {
            paused: false,
            poll_seconds: 30,
            feedback_seconds: 600,
            max_runs: 3,
            max_gates: 2,
            model: "opus".into(),
            effort: "high".into(),
            pool: PoolMode::Ignore,
            codex: None,
            project_defaults: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "lowercase")]
pub enum Priority {
    High,
    #[default]
    Normal,
    Low,
}

impl Priority {
    pub fn weight(self) -> u32 {
        match self {
            Self::High => 4,
            Self::Normal => 2,
            Self::Low => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum MergeQueue {
    Press,
    Auto,
    #[default]
    #[serde(other)]
    Off,
}

impl MergeQueue {
    pub fn is_off(&self) -> bool {
        *self == Self::Off
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(default)]
pub struct ProjectQueue {
    pub merge_queue: MergeQueue,
    pub release_manager: bool,
}

impl Default for ProjectQueue {
    fn default() -> Self {
        Self {
            merge_queue: MergeQueue::Off,
            release_manager: true,
        }
    }
}

#[derive(Clone, Debug, Eq)]
#[cfg_attr(
    any(test, feature = "ts"),
    derive(ts_rs::TS),
    ts(as = "ProjectFactoryWrite<'static>", rename = "ProjectFactory")
)]
pub struct ProjectFactory {
    pub on: bool,
    pub logins: Vec<String>,
    pub paused: bool,
    pub priority: Priority,
    pub arbiter: String,
    pub director: String,
    pub machines: BTreeSet<MachineId>,
    pub merge_queue: MergeQueue,
    pub release_manager: bool,
    pub model: String,
    pub effort: String,
    pub follows: Follows,
    pub legacy_login: bool,
}

impl Default for ProjectFactory {
    fn default() -> Self {
        ProjectFactoryRead::default().into()
    }
}

impl PartialEq for ProjectFactory {
    fn eq(&self, other: &Self) -> bool {
        let Self {
            on,
            logins,
            paused,
            priority,
            arbiter,
            director,
            machines,
            merge_queue,
            release_manager,
            model,
            effort,
            follows,
            legacy_login: _,
        } = self;
        *on == other.on
            && *logins == other.logins
            && *paused == other.paused
            && *priority == other.priority
            && *arbiter == other.arbiter
            && *director == other.director
            && *machines == other.machines
            && *merge_queue == other.merge_queue
            && *release_manager == other.release_manager
            && *model == other.model
            && *effort == other.effort
            && *follows == other.follows
    }
}

impl ProjectFactory {
    pub const MERGE_QUEUE: &'static str = "merge_queue";
    pub const RELEASE_MANAGER: &'static str = "release_manager";

    pub fn queue(&self) -> ProjectQueue {
        ProjectQueue {
            merge_queue: self.merge_queue,
            release_manager: self.release_manager,
        }
    }

    pub fn with_queue(self, queue: ProjectQueue) -> Self {
        Self {
            merge_queue: queue.merge_queue,
            release_manager: queue.release_manager,
            ..self
        }
    }

    pub fn queue_with(&self, sent: &ProjectFactory, fields: &[String]) -> ProjectQueue {
        let from = |name: &str| {
            if fields.iter().any(|field| field == name) {
                sent
            } else {
                self
            }
        };
        ProjectQueue {
            merge_queue: from(Self::MERGE_QUEUE).merge_queue,
            release_manager: from(Self::RELEASE_MANAGER).release_manager,
        }
    }

    pub fn first_login(&self) -> &str {
        self.logins.first().map_or("", String::as_str)
    }

    pub fn allowed_machines(&self) -> Option<&BTreeSet<MachineId>> {
        Some(&self.machines).filter(|machines| !machines.is_empty())
    }

    pub fn enabled(&self) -> bool {
        self.on && !self.paused
    }

    pub fn followed(mut self, defaults: &ProjectDefaults) -> Self {
        if self.follows.login {
            self.logins = Some(defaults.login.clone())
                .filter(|login| !login.is_empty())
                .into_iter()
                .collect();
        }
        if self.follows.on {
            if defaults.on {
                self.on = true;
            }
            self.paused = !defaults.on;
        }
        if self.follows.priority {
            self.priority = defaults.priority;
        }
        self
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ProjectFactoryRead {
    on: bool,
    login: Option<String>,
    logins: Option<Vec<String>>,
    paused: bool,
    priority: Priority,
    arbiter: String,
    director: String,
    machines: BTreeSet<MachineId>,
    merge_queue: MergeQueue,
    release_manager: Option<bool>,
    model: String,
    effort: String,
    follows: Follows,
}

#[derive(Serialize)]
#[cfg_attr(
    any(test, feature = "ts"),
    derive(ts_rs::TS),
    ts(rename = "ProjectFactory")
)]
struct ProjectFactoryWrite<'a> {
    on: bool,
    logins: &'a [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    login: Option<&'a str>,
    paused: bool,
    priority: Priority,
    #[serde(skip_serializing_if = "str::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<String>"))]
    arbiter: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<String>"))]
    director: &'a str,
    #[serde(skip_serializing_if = "is_any_machine")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Vec<MachineId>>"))]
    machines: &'a BTreeSet<MachineId>,
    #[serde(skip_serializing_if = "MergeQueue::is_off")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<MergeQueue>"))]
    merge_queue: MergeQueue,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    release_manager: Option<bool>,
    #[serde(skip_serializing_if = "str::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<String>"))]
    model: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<String>"))]
    effort: &'a str,
    #[serde(skip_serializing_if = "Follows::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Follows>"))]
    follows: Follows,
}

fn is_any_machine(machines: &&BTreeSet<MachineId>) -> bool {
    machines.is_empty()
}

impl From<ProjectFactoryRead> for ProjectFactory {
    fn from(read: ProjectFactoryRead) -> Self {
        let logins = match (read.logins, read.login) {
            (Some(logins), _) => logins,
            (None, Some(login)) if !login.is_empty() => vec![login],
            (None, _) => Vec::new(),
        };
        Self {
            on: read.on,
            logins,
            paused: read.paused,
            priority: read.priority,
            arbiter: read.arbiter,
            director: read.director,
            machines: read.machines,
            merge_queue: read.merge_queue,
            release_manager: read.release_manager.unwrap_or(true),
            model: read.model,
            effort: read.effort,
            follows: read.follows,
            legacy_login: false,
        }
    }
}

impl<'de> Deserialize<'de> for ProjectFactory {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        ProjectFactoryRead::deserialize(deserializer).map(Self::from)
    }
}

impl ProjectFactory {
    pub fn with_legacy_login(&self) -> Self {
        Self {
            legacy_login: true,
            ..self.clone()
        }
    }
}

impl Serialize for ProjectFactory {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        ProjectFactoryWrite {
            on: self.on,
            logins: &self.logins,
            login: self.legacy_login.then(|| self.first_login()),
            paused: self.paused,
            priority: self.priority,
            arbiter: &self.arbiter,
            director: &self.director,
            machines: &self.machines,
            merge_queue: self.merge_queue,
            release_manager: (!self.release_manager).then_some(false),
            model: &self.model,
            effort: &self.effort,
            follows: self.follows,
        }
        .serialize(serializer)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ids::{MachineId, ProjectId, SessionId, WorkspaceId};
    use crate::{assert_round_trip, parse_error};

    fn run(text: &str) -> RunId {
        text.parse().expect(text)
    }

    #[test]
    fn every_kind_in_all_round_trips_by_name_and_is_listed_once() {
        assert!(!HostKind::ALL.is_empty());
        for (at, kind) in HostKind::ALL.iter().enumerate() {
            assert_eq!(kind.as_str().parse::<HostKind>(), Ok(*kind));
            assert_eq!(kind.to_string(), kind.as_str());
            let json = serde_json::to_string(kind).unwrap();
            assert_eq!(json, format!("\"{}\"", kind.as_str()));
            assert_eq!(serde_json::from_str::<HostKind>(&json).unwrap(), *kind);
            assert!(!kind.display_name().is_empty());
            assert!(!HostKind::ALL[..at].contains(kind), "{kind:?} twice");
        }
    }

    #[test]
    fn a_host_kind_is_written_in_lower_case_and_read_back() {
        assert_eq!(serde_json::to_string(&HostKind::Vims).unwrap(), "\"vims\"");
        let back: HostKind = serde_json::from_str("\"vims\"").unwrap();
        assert_eq!(back, HostKind::Vims);
        assert_eq!(HostKind::Vims.to_string(), "vims");
        assert_eq!("vims".parse::<HostKind>(), Ok(HostKind::Vims));
        assert!("Vims".parse::<HostKind>().is_err());
        assert!("kubernetes".parse::<HostKind>().is_err());
    }

    fn new_run(repo: &str, issue: u64, attempt: u32) -> RunId {
        RunId::new(repo, issue, attempt).expect(repo)
    }

    #[test]
    fn run_id_converts_to_and_from_its_string() {
        let id = RunId {
            repo: "rawphp/softfac".into(),
            issue: 8,
            attempt: 1,
        };
        assert_eq!(id.to_string(), "rawphp__softfac__8__1");
        assert_eq!(run("rawphp__softfac__8__1"), id);
        assert_eq!(new_run("rawphp/softfac", 8, 1), id);
        assert_eq!(
            (id.repo(), id.issue(), id.attempt()),
            ("rawphp/softfac", 8, 1)
        );
    }

    #[test]
    fn run_id_round_trips_dots_dashes_and_large_numbers() {
        let id = new_run("my-org/my.repo-2", u64::MAX, u32::MAX);
        assert_eq!(
            id.to_string(),
            "my-org__my.repo-2__18446744073709551615__4294967295"
        );
        assert_eq!(run(&id.to_string()), id);
    }

    #[test]
    fn run_id_new_rejects_bad_repos() {
        for repo in [
            "",
            "softfac",
            "rawphp/",
            "/softfac",
            "a/b/c",
            "a\\b/c",
            "a/b c",
            "a/b\\c",
            "a/b\0",
            "a/b\u{1b}",
            "a/bé",
            "a/b~",
            "a/b:c",
            "a/b*",
            "../x",
            "x/..",
            "./x",
            "../../etc/passwd",
            "a b/c",
            "_tom/x",
            "tom_/x",
            "to__m/x",
            "tom_tc_/x",
            "my.org/x",
            "a/.",
            "a/b\n",
            "a\0/b",
            "raé/b",
        ] {
            let error = RunId::new(repo, 1, 1).expect_err(repo);
            assert!(error.contains("repo"), "{repo:?}: {error}");
        }
    }

    #[test]
    fn run_id_round_trips_an_owner_with_an_interior_underscore() {
        for (repo, text) in [
            ("tom_tc/softfac", "tom_tc__softfac__8__1"),
            ("tom_tc/a__b", "tom_tc__a__b__8__1"),
            ("a_b_c/_x_", "a_b_c___x___8__1"),
        ] {
            let id = new_run(repo, 8, 1);
            assert_eq!(id.repo(), repo);
            assert_eq!(id.to_string(), text);
            assert_eq!(run(text), id);
        }
    }

    #[test]
    fn run_ids_for_awkward_owners_and_repos_are_distinct_and_parse_back() {
        let combos: [(&str, &str, u64, u32); 16] = [
            ("tom_tc", "softfac", 8, 1),
            ("tom_tc", "a__b", 8, 1),
            ("tom", "_x", 8, 1),
            ("tom", "x_", 8, 1),
            ("tom", "__", 8, 1),
            ("tom", "_", 8, 1),
            ("tom", "8__1", 8, 1),
            ("tom", "8", 1, 8),
            ("tom", "8__1", 1, 8),
            ("tom_8", "1__2", 3, 4),
            ("tom", "1__2", 3, 4),
            ("a_b_c", "d_e__f_", 12, 34),
            ("a", "b__c", 1, 1),
            ("a_b", "c", 1, 1),
            ("a-b", "c.d-e_f", 0, 0),
            ("x", "y", u64::MAX, u32::MAX),
        ];
        let mut seen = std::collections::BTreeSet::new();
        for (owner, name, issue, attempt) in combos {
            let id = new_run(&format!("{owner}/{name}"), issue, attempt);
            let text = id.to_string();
            assert_eq!(run(&text), id, "{text}");
            assert!(seen.insert(text.clone()), "{text} is not distinct");
        }
        assert_eq!(seen.len(), combos.len());
    }

    #[test]
    fn run_id_round_trips_underscores_in_the_repo_name() {
        for (repo, text) in [
            ("rawphp/my_app", "rawphp__my_app__8__1"),
            ("rawphp/_private", "rawphp___private__8__1"),
            ("rawphp/trailing_", "rawphp__trailing___8__1"),
            ("rawphp/a__b", "rawphp__a__b__8__1"),
            ("rawphp/a__8", "rawphp__a__8__8__1"),
            ("rawphp/__", "rawphp______8__1"),
            ("rawphp/softfac__8__1", "rawphp__softfac__8__1__8__1"),
        ] {
            let id = new_run(repo, 8, 1);
            assert_eq!(id.repo(), repo);
            assert_eq!(id.to_string(), text, "{repo}");
            assert_eq!(run(text), id, "{repo}");
        }
    }

    #[test]
    fn run_id_lowercases_so_one_repo_is_one_id_and_one_file() {
        let mixed = new_run("Rawphp/SoftFac", 8, 1);
        let lower = new_run("rawphp/softfac", 8, 1);
        assert_eq!(mixed, lower);
        assert_eq!(mixed.repo(), "rawphp/softfac");
        assert_eq!(mixed.to_string(), "rawphp__softfac__8__1");
        assert_eq!(run("Rawphp__SoftFac__8__1"), lower);
        assert_eq!(
            new_run("Rawphp/My__App", 8, 1).to_string(),
            "rawphp__my__app__8__1"
        );
        assert_eq!(
            run("RAWPHP__My__App__8__1"),
            new_run("rawphp/my__app", 8, 1)
        );
    }

    #[test]
    fn run_id_lowercases_ascii_only_so_a_lookalike_capital_is_not_folded_into_a_legal_name() {
        assert!(RunId::new("\u{212A}elvin/x", 1, 1).is_err());
        assert!("\u{212A}elvin__x__1__1".parse::<RunId>().is_err());
    }

    #[test]
    fn a_run_id_that_is_not_the_shape_is_refused() {
        for text in [
            "",
            "rawphp",
            "rawphp__softfac",
            "rawphp__softfac__8",
            "rawphp__softfac__08__1",
            "rawphp__softfac__8__01",
            "rawphp__softfac__+8__1",
            "rawphp__softfac__-8__1",
            "rawphp__softfac__8__-1",
            "rawphp__softfac__eng-42__1",
            "rawphp__softfac__ENG-42__1",
            "rawphp__softfac__8__4294967296",
            "rawphp__softfac__18446744073709551616__1",
            "rawphp__softfac__8__1.5",
            "__softfac__8__1",
            "rawphp____8__1",
            "rawphp__..__8__1",
            "rawphp__.__8__1",
            "raw.php__softfac__8__1",
            "rawphp__soft fac__8__1",
            "rawphp__soft/fac__8__1",
        ] {
            assert!(text.parse::<RunId>().is_err(), "{text:?}");
            parse_error::<RunId>(&serde_json::to_string(text).unwrap());
        }
    }

    #[test]
    fn a_run_id_is_written_as_its_string() {
        let id = new_run("original-solutions/foundry", 129, 2);
        assert_eq!(
            serde_json::to_value(&id).unwrap(),
            "original-solutions__foundry__129__2"
        );
        assert_round_trip(&id);
        let read: RunId = serde_json::from_str("\"original-solutions__foundry__129__2\"").unwrap();
        assert_eq!(read, id);
    }

    #[test]
    fn a_hand_built_run_id_that_is_not_in_its_lowercase_form_cannot_be_written() {
        for repo in ["Rawphp/softfac", "../x", "a/b/c", "softfac"] {
            let id = RunId {
                repo: repo.into(),
                issue: 1,
                attempt: 1,
            };
            assert!(serde_json::to_string(&id).is_err(), "{repo}");
        }
    }

    const LEDGER_LINES: [&str; 3] = [
        r#"{"ts":"2026-10-04T10:13:16.123Z","ms":1791108796123,"event":"step_changed","data":{"step":"red"},"cause":{"step":"pass","reason":"claimed"}}"#,
        r#"{"ts":"2026-10-04T10:13:16.123Z","ms":1791108796123,"event":"step_changed","data":{"step":"red"}}"#,
        r#"{"ts":"2026-10-04T10:13:16.123Z","ms":1791108796123,"event":"gate_command","data":{"attempt":1,"command":"cargo test","exit_code":-1,"duration_ms":4200,"extra":null},"cause":{"step":"gate","reason":null}}"#,
    ];

    fn event_from_line(line: &str, run: RunId, generation: u64) -> RunEvent {
        let line: serde_json::Value = serde_json::from_str(line).unwrap();
        RunEvent {
            run,
            generation,
            ts: line["ts"].as_str().unwrap().to_owned(),
            ms: line["ms"].as_u64().unwrap(),
            event: line["event"].as_str().unwrap().to_owned(),
            data: line["data"].clone(),
            cause: line.get("cause").cloned(),
        }
    }

    pub(crate) fn run_event() -> RunEvent {
        event_from_line(
            LEDGER_LINES[0],
            new_run("original-solutions/foundry", 129, 1),
            3,
        )
    }

    #[test]
    fn a_run_event_serialises_to_the_keys_of_a_ledger_line_beside_its_run_and_generation() {
        for line in LEDGER_LINES {
            let id = new_run("rawphp/softfac", 8, 1);
            let event = event_from_line(line, id.clone(), 7);
            let mut json = serde_json::to_value(&event).unwrap();
            let object = json.as_object_mut().unwrap();
            assert_eq!(object.remove("run").unwrap(), "rawphp__softfac__8__1");
            assert_eq!(object.remove("generation").unwrap(), 7);
            let expected: serde_json::Value = serde_json::from_str(line).unwrap();
            assert_eq!(json, expected, "{line}");
            assert_round_trip(&event);
        }
    }

    #[test]
    fn a_run_event_reads_a_ledger_line_with_its_run_and_generation() {
        let line = LEDGER_LINES[1];
        let json = format!(
            r#"{{"run":"rawphp__softfac__8__1","generation":2,{}"#,
            &line[1..]
        );
        let read: RunEvent = serde_json::from_str(&json).unwrap();
        assert_eq!(
            read,
            event_from_line(line, new_run("rawphp/softfac", 8, 1), 2)
        );
        assert_eq!(read.cause, None);
    }

    pub(crate) fn status() -> FactoryStatus {
        let id = new_run("original-solutions/foundry", 129, 1);
        let other = new_run("original-solutions/foundry", 130, 2);
        FactoryStatus {
            project: ProjectId::random(),
            pass: 41,
            holds: true,
            generation: 3,
            not_holding: None,
            idle: Some("`gh` failed three passes running".into()),
            owner_ignored: true,
            ready: vec![Waiting {
                issue: 131,
                title: "feat: the clock".into(),
                reason: "no room".into(),
                run: None,
                high_priority: false,
                postponed: false,
                blocked_by: vec![],
                blockers_read: false,
                director: None,
            }],
            feedback_waiting: vec![Waiting {
                issue: 130,
                title: "feat: the store".into(),
                reason: "every run slot is held".into(),
                run: Some(other.clone()),
                high_priority: false,
                postponed: false,
                blocked_by: vec![],
                blockers_read: false,
                director: None,
            }],
            runs: vec![LiveRun {
                run: id.clone(),
                title: "feat: the shared types".into(),
                step: "building".into(),
                machine: MachineId::random(),
                gate_retries_used: 1,
                minutes_used: 42,
                workspaces: vec![WorkspaceId::random(), WorkspaceId::random()],
                sessions: vec![SessionId::random()],
                holds_slot: true,
                holds_gate: false,
                relaunching: false,
                host: None,
                gating: false,
                pr_url: None,
                built_at: None,
                claimed_at: None,
                gate_at: None,
                activity: None,
                activity_since: None,
                ruling: None,
                note: None,
                limits_minutes: None,
                stop_requested: false,
                gate_machine: None,
                conflict: false,
                merge_note: None,
                merge_blocked: None,
                gate_attempt: Some(2),
                decision: None,
                queue: None,
            }],
            held_up: vec![
                HeldUp {
                    draft: None,
                    code: None,
                    run: other.clone(),
                    kind: HeldUpKind::Stuck,
                    reason: "the gate failed".into(),
                    workspaces: vec![WorkspaceId::random()],
                    pr_url: None,
                    session: None,
                    retryable: true,
                    approved_at: Some("2026-11-20T10:00:00Z".into()),
                    machine: None,
                    held_since: None,
                    title: None,
                    resume: None,
                    decision: None,
                },
                HeldUp {
                    draft: Some(HeldDraft {
                        kind: HeldDraftKind::NeedsInfo,
                        state: "drafted".into(),
                        reason: Some("why".into()),
                        machine: Some("builder".into()),
                        questions: Some("1. Which login?".into()),
                        answer: Some(HeldAnswer {
                            text: "softfac-bot".into(),
                            citations: vec![
                                HeldCitation::Learning { number: 2 },
                                HeldCitation::Read {
                                    path: "docs/a.md".into(),
                                },
                                HeldCitation::Issue,
                            ],
                            learnings: vec![HeldLearning {
                                number: 2,
                                text: "The bot posts.".into(),
                            }],
                        }),
                        retry: Some(HeldRetry {
                            reason: "flaky".into(),
                            checks: vec!["cargo test".into()],
                            commit: Some("abc".into()),
                        }),
                        decision: Some("sent".into()),
                        comment: Some("https://example.com/c".into()),
                        version: Some(3),
                    }),
                    code: None,
                    run: id.clone(),
                    kind: HeldUpKind::NeedsInfo,
                    reason: "1. Which login?".into(),
                    workspaces: vec![],
                    pr_url: None,
                    session: None,
                    retryable: false,
                    approved_at: None,
                    machine: None,
                    held_since: None,
                    title: None,
                    resume: None,
                    decision: None,
                },
            ],
            gate_infra: vec![other.clone()],
            finished: vec![FinishedRun {
                run: new_run("original-solutions/foundry", 99, 1),
                title: "fix: a typo".into(),
                outcome: RunOutcome::PrOpen,
                pr_end: Some(PrEnd::Merged),
                pr_url: Some("https://github.com/original-solutions/foundry/pull/7".into()),
            }],
            foreign: vec![ForeignClaim {
                issue: 12,
                title: "chore: claimed by the runner".into(),
                state: "building".into(),
            }],
            to_remove: vec![],
            credential: None,
            pool: None,
            typical_minutes: None,
            typical_build_minutes: None,
            typical_ready_minutes: None,
            unreadable: vec![],
            gate_infra_detail: vec![],
            director_token_missing: vec![],
            app_to_install: None,
            queue: None,
        }
    }

    #[test]
    fn a_live_run_from_a_peer_before_slots_were_shown_reads_as_holding_neither() {
        let mut json = serde_json::to_value(status().runs[0].clone()).unwrap();
        let fields = json.as_object_mut().unwrap();
        fields.remove("holds_slot");
        fields.remove("holds_gate");
        fields.remove("relaunching");
        let read: LiveRun = serde_json::from_value(json).unwrap();
        assert!(!read.holds_slot);
        assert!(!read.holds_gate);
        assert!(!read.relaunching);
    }

    pub(crate) fn vims_status() -> FactoryStatus {
        let mut status = status();
        status.runs[0].host = Some(RunOnHost {
            kind: HostKind::Vims,
            workspace: "foundry-129-build".into(),
            unreachable: true,
            waits_on: Some("Vims's quota: 8 of 8 vCPU in use".into()),
            power: Some(Power::Asleep),
            workspaces: vec![OnHost {
                name: "foundry-129-build".into(),
                role: "build".into(),
                vcpu: Some(4),
                power: Power::Asleep,
                created: Some("2026-12-03T00:17:53.699Z".into()),
            }],
        });
        status.to_remove = vec![HostWorkspace {
            kind: HostKind::Vims,
            run: new_run("original-solutions/foundry", 99, 1),
            name: "foundry-99-g1".into(),
            waits_on: Some("Vims cannot be reached, so it may still be running".into()),
            on_host: Some(OnHost {
                name: "foundry-99-g1".into(),
                role: "g1".into(),
                vcpu: Some(2),
                power: Power::Stopped,
                created: None,
            }),
        }];
        status
    }

    pub(crate) fn host_run() -> HostRun {
        HostRun {
            run: new_run("Trilogy-Care/tc-supplier-portal-v2", 1680, 2),
            generation: 4,
            body: HostRunBody::Vims(VimsRun {
                workspaces: vec![
                    VimsWorkspace {
                        role: WorkspaceRole::Build,
                        source: "tpl_portal@sha256:aa".into(),
                        commit: "0123456789abcdef0123456789abcdef01234567".into(),
                        setup: vec!["composer install".into(), "npm ci".into()],
                        attempts: [("create".to_owned(), 1), ("provision:1".to_owned(), 3)].into(),
                        vims_id: Some("wsp_01".into()),
                        session: Some("5f3c1c8e-claude".into()),
                        model: None,
                        effort: None,
                        launch: None,
                        sleep_starts: BTreeSet::new(),
                        gate_source: None,
                        provisions: None,
                        gate_path: None,
                        grant_connection: None,
                        rederived: false,
                        vcpu: None,
                    },
                    VimsWorkspace {
                        role: WorkspaceRole::Gate(2),
                        source: "golden:sha256:bb".into(),
                        commit: "89abcdef0123456789abcdef0123456789abcdef".into(),
                        setup: vec![],
                        attempts: [("create".to_owned(), 2)].into(),
                        vims_id: None,
                        session: None,
                        model: None,
                        effort: None,
                        launch: None,
                        sleep_starts: BTreeSet::new(),
                        gate_source: None,
                        provisions: None,
                        gate_path: None,
                        grant_connection: None,
                        rederived: false,
                        vcpu: None,
                    },
                ],
                excused: Vec::new(),
                turn_mode: TurnMode::Headless,
                placed_by: None,
            }),
        }
    }

    #[test]
    fn a_vims_workspace_keeps_what_its_turns_are_launched_with_and_reads_an_older_record() {
        let mut held = host_run();
        let HostRunBody::Vims(vims) = &mut held.body;
        let workspace = &mut vims.workspaces[0];
        workspace.model = Some("opus".into());
        workspace.effort = Some("high".into());
        workspace.launch = Some(VimsLaunch {
            turn: 2,
            line: "Read {body}".into(),
            body: Some("the body".into()),
        });
        workspace.sleep_starts = [3, 5].into();
        let json = serde_json::to_string(&held).unwrap();
        assert_eq!(serde_json::from_str::<HostRun>(&json).unwrap(), held);
        let plain = serde_json::to_value(host_run()).unwrap();
        let text = plain.to_string();
        for field in ["model", "effort", "launch", "sleep_starts"] {
            assert!(!text.contains(&format!("\"{field}\"")), "{field}: {text}");
        }
        let read: HostRun = serde_json::from_value(plain).unwrap();
        let HostRunBody::Vims(vims) = read.body;
        assert_eq!(vims.workspaces[0].model, None);
        assert_eq!(vims.workspaces[0].launch, None);
        assert!(vims.workspaces[0].sleep_starts.is_empty());
        let launch = VimsLaunch {
            turn: 1,
            line: "x".into(),
            body: None,
        };
        let text = serde_json::to_string(&launch).unwrap();
        assert_eq!(serde_json::from_str::<VimsLaunch>(&text).unwrap(), launch);
        assert!(!text.contains("body"), "{text}");
    }

    #[test]
    fn a_vims_workspace_keeps_its_re_derived_mark_and_reads_an_older_record_as_not_re_derived() {
        let mut held = host_run();
        let HostRunBody::Vims(vims) = &mut held.body;
        vims.workspaces[0].rederived = true;
        let json = serde_json::to_string(&held).unwrap();
        assert!(json.contains("\"rederived\":true"), "{json}");
        assert_eq!(serde_json::from_str::<HostRun>(&json).unwrap(), held);
        let plain = serde_json::to_value(host_run()).unwrap();
        assert!(!plain.to_string().contains("\"rederived\""), "{plain}");
        let read: HostRun = serde_json::from_value(plain).unwrap();
        let HostRunBody::Vims(vims) = read.body;
        assert!(vims.workspaces.iter().all(|w| !w.rederived));
    }

    #[test]
    fn a_vims_run_keeps_the_spans_it_waited_in_and_reads_an_older_record() {
        let mut held = host_run();
        let HostRunBody::Vims(vims) = &mut held.body;
        vims.excused = vec![(1_000, 5_000), (9_000, 12_000)];
        let json = serde_json::to_string(&held).unwrap();
        assert_eq!(serde_json::from_str::<HostRun>(&json).unwrap(), held);
        let plain = serde_json::to_value(host_run()).unwrap();
        assert!(!plain.to_string().contains("\"excused\""), "{plain}");
        let read: HostRun = serde_json::from_value(plain).unwrap();
        let HostRunBody::Vims(vims) = read.body;
        assert!(vims.excused.is_empty());
    }

    #[test]
    fn a_vims_workspace_keeps_its_round_s_gate_key_and_a_gate_s_provision_count_and_reads_an_older_record()
     {
        let mut held = host_run();
        let HostRunBody::Vims(vims) = &mut held.body;
        vims.workspaces[0].gate_source = Some("golden:gate".into());
        vims.workspaces[1].provisions = Some(2);
        vims.workspaces[0].gate_path = Some("workspace/gated".into());
        vims.workspaces[1].grant_connection = Some("conn_gh".into());
        let json = serde_json::to_string(&held).unwrap();
        assert_eq!(serde_json::from_str::<HostRun>(&json).unwrap(), held);
        let plain = serde_json::to_value(host_run()).unwrap();
        let text = plain.to_string();
        for field in ["gate_source", "provisions", "gate_path", "grant_connection"] {
            assert!(!text.contains(&format!("\"{field}\"")), "{field}: {text}");
        }
        let read: HostRun = serde_json::from_value(plain).unwrap();
        let HostRunBody::Vims(vims) = read.body;
        assert_eq!(vims.workspaces[0].gate_source, None);
        assert_eq!(vims.workspaces[1].provisions, None);
        assert_eq!(vims.workspaces[0].gate_path, None);
        assert_eq!(vims.workspaces[1].grant_connection, None);
    }

    #[test]
    fn a_credential_reads_as_the_words_a_person_sees() {
        let app = ActingAs::App {
            slug: "original-solutions-foundry".into(),
        };
        let login = ActingAs::Login {
            login: "tomkaczocha".into(),
        };
        assert_eq!(app.to_string(), "app original-solutions-foundry");
        assert_eq!(login.to_string(), "login tomkaczocha");
        assert_eq!(
            serde_json::to_value(&app).unwrap(),
            serde_json::json!({"kind": "app", "slug": "original-solutions-foundry", "text": "app original-solutions-foundry"})
        );
        assert_eq!(
            serde_json::to_value(&login).unwrap(),
            serde_json::json!({"kind": "login", "login": "tomkaczocha", "text": "login tomkaczocha"})
        );
        let older: ActingAs =
            serde_json::from_value(serde_json::json!({"kind": "login", "login": "tomkaczocha"}))
                .unwrap();
        assert_eq!(older, login);
        assert_round_trip(&app);
    }

    pub(crate) fn held() -> MachineHeld {
        MachineHeld {
            agents: Vec::new(),
            unread_agents: Vec::new(),
            writes_lessons: false,
            sandbox: None,
            sandbox_reason: None,
            vims: None,
            logins: vec!["tomkaczocha".into(), "rawphp".into()],
            skill: true,
            default: Some("rawphp".into()),
            gateway: Some(GatewayKeys {
                key: true,
                management: false,
                url: GatewayUrlSource::Stored,
            }),
            review: true,
            notify_webhook: None,
            session_keys: None,
            claude: None,
            hub: None,
            skipped: Vec::new(),
            unheard: Vec::new(),
            cli_updates: Vec::new(),
        }
    }

    pub(crate) fn turn() -> SessionTurn {
        SessionTurn {
            session: SessionId::random(),
            workspace: WorkspaceId::random(),
            project: ProjectId::random(),
            turn: 4,
            prompts: 5,
            question: true,
        }
    }

    pub(crate) fn records() -> Vec<FactoryRecord> {
        let owner = MachineId::random();
        vec![
            FactoryRecord {
                owner,
                version: 1,
                body: FactoryBody::RunEvent(run_event()),
            },
            FactoryRecord {
                owner,
                version: 2,
                body: FactoryBody::Status(status()),
            },
            FactoryRecord {
                owner,
                version: 3,
                body: FactoryBody::Held(held()),
            },
            FactoryRecord {
                owner,
                version: 4,
                body: FactoryBody::Turn(turn()),
            },
            FactoryRecord {
                owner,
                version: 5,
                body: FactoryBody::HostRun(host_run()),
            },
            FactoryRecord {
                owner,
                version: 6,
                body: FactoryBody::HostSession(host_sessions::host_session(owner)),
            },
            FactoryRecord {
                owner,
                version: 7,
                body: FactoryBody::ManualWorkspace(host_sessions::manual_workspace(owner)),
            },
            FactoryRecord {
                owner,
                version: 8,
                body: FactoryBody::Account(accounts::account(owner)),
            },
            FactoryRecord {
                owner,
                version: 9,
                body: FactoryBody::Director(director_records::record()),
            },
            FactoryRecord {
                owner,
                version: 10,
                body: FactoryBody::ResumeAsk(resume_asks::ask()),
            },
            FactoryRecord {
                owner,
                version: 11,
                body: FactoryBody::ScheduleEvent(away::schedule_event()),
            },
            FactoryRecord {
                owner,
                version: 12,
                body: FactoryBody::AwayPost(away::away_post()),
            },
            FactoryRecord {
                owner,
                version: 13,
                body: FactoryBody::CouncilSettle(settle_from_foundry::settle()),
            },
            FactoryRecord {
                owner,
                version: 14,
                body: FactoryBody::Queue(queue_records::queue()),
            },
            FactoryRecord {
                owner,
                version: 15,
                body: FactoryBody::RunAnswer(run_answers::given()),
            },
        ]
    }

    pub(crate) mod away {
        use super::*;
        use crate::away::{AwayPost, Posted, ScheduleEvent, TrailEvent, TrailState};
        use crate::ids::ScheduleId;
        use crate::messages::AWAY_SINCE;
        use crate::settings::OnLimit;
        use crate::units::EpochMs;

        pub(crate) fn schedule_event() -> ScheduleEvent {
            ScheduleEvent {
                schedule: ScheduleId::random(),
                slot: EpochMs(1_700_172_800_000),
                at: EpochMs(1_700_172_801_000),
                event: TrailEvent::Fired {
                    name: "morning-triage".into(),
                },
            }
        }

        pub(crate) fn away_post() -> AwayPost {
            AwayPost {
                at: EpochMs(1_700_172_830_000),
                post: Posted::Item {
                    item: "session-waiting-1".into(),
                    raised_at: EpochMs(1_700_172_800_000),
                },
                delivered: false,
                retry_at: Some(EpochMs(1_700_172_890_000)),
            }
        }

        fn record(body: FactoryBody) -> FactoryRecord {
            FactoryRecord {
                owner: MachineId::random(),
                version: 7,
                body,
            }
        }

        #[test]
        fn every_trail_event_is_written_with_its_tag_and_fields_and_round_trips() {
            let (machine, workspace, session) = (
                MachineId::random(),
                WorkspaceId::random(),
                SessionId::random(),
            );
            let cases = [
                (
                    TrailEvent::Fired {
                        name: "nightly".into(),
                    },
                    serde_json::json!({ "event": "fired", "name": "nightly" }),
                ),
                (
                    TrailEvent::Placed { machine, workspace },
                    serde_json::json!({ "event": "placed", "machine": machine, "workspace": workspace }),
                ),
                (
                    TrailEvent::PlaceFailed {
                        reason: "no room".into(),
                    },
                    serde_json::json!({ "event": "place_failed", "reason": "no room" }),
                ),
                (
                    TrailEvent::Started {
                        session,
                        limit_minutes: 120,
                        on_limit: OnLimit::Stop,
                    },
                    serde_json::json!({
                        "event": "started",
                        "session": session,
                        "limit_minutes": 120,
                        "on_limit": "stop",
                    }),
                ),
                (
                    TrailEvent::FirstPrompt {
                        transcript: Some("/t.jsonl".into()),
                    },
                    serde_json::json!({ "event": "first_prompt", "transcript": "/t.jsonl" }),
                ),
                (
                    TrailEvent::FirstPrompt { transcript: None },
                    serde_json::json!({ "event": "first_prompt" }),
                ),
                (
                    TrailEvent::State {
                        to: TrailState::Idle,
                        waiting_for: None,
                    },
                    serde_json::json!({ "event": "state", "to": "idle" }),
                ),
                (
                    TrailEvent::Ended { code: None },
                    serde_json::json!({ "event": "ended" }),
                ),
                (
                    TrailEvent::Prompted,
                    serde_json::json!({ "event": "prompted" }),
                ),
                (
                    TrailEvent::State {
                        to: TrailState::WaitingForYou,
                        waiting_for: Some("permission".into()),
                    },
                    serde_json::json!({
                        "event": "state",
                        "to": "waiting_for_you",
                        "waiting_for": "permission",
                    }),
                ),
                (
                    TrailEvent::OverLimit {
                        action: OnLimit::Notify,
                        limit_minutes: 30,
                    },
                    serde_json::json!({
                        "event": "over_limit",
                        "action": "notify",
                        "limit_minutes": 30,
                    }),
                ),
                (
                    TrailEvent::LimitDone {
                        action: OnLimit::Stop,
                    },
                    serde_json::json!({ "event": "limit_done", "action": "stop" }),
                ),
                (
                    TrailEvent::StopFailed,
                    serde_json::json!({ "event": "stop_failed" }),
                ),
                (
                    TrailEvent::Ended { code: Some(1) },
                    serde_json::json!({ "event": "ended", "code": 1 }),
                ),
                (
                    TrailEvent::Archived,
                    serde_json::json!({ "event": "archived" }),
                ),
            ];
            for (event, json) in cases {
                assert_eq!(serde_json::to_value(&event).unwrap(), json);
                assert_round_trip(&record(FactoryBody::ScheduleEvent(ScheduleEvent {
                    event,
                    ..schedule_event()
                })));
            }
        }

        #[test]
        fn the_trail_states_are_named_in_snake_case() {
            assert_eq!(
                serde_json::to_value([
                    TrailState::Working,
                    TrailState::Idle,
                    TrailState::WaitingForYou,
                    TrailState::Stuck,
                    TrailState::Failed,
                ])
                .unwrap(),
                serde_json::json!(["working", "idle", "waiting_for_you", "stuck", "failed"])
            );
        }

        #[test]
        fn a_trail_event_this_build_does_not_know_parses_as_unknown() {
            let held = record(FactoryBody::ScheduleEvent(schedule_event()));
            let mut json = serde_json::to_value(&held).unwrap();
            json["body"]["event"] = serde_json::json!({ "event": "snoozed", "until": 5 });
            let read: FactoryRecord = serde_json::from_value(json).unwrap();
            let FactoryBody::ScheduleEvent(event) = read.body else {
                panic!("not a schedule event");
            };
            assert_eq!(event.event, TrailEvent::Unknown);
        }

        #[test]
        fn a_trail_state_this_build_does_not_know_parses_as_unknown_and_keeps_the_event() {
            let held = record(FactoryBody::ScheduleEvent(schedule_event()));
            let mut json = serde_json::to_value(&held).unwrap();
            json["body"]["event"] =
                serde_json::json!({ "event": "state", "to": "napping", "waiting_for": "a nap" });
            let read: FactoryRecord = serde_json::from_value(json).unwrap();
            let FactoryBody::ScheduleEvent(event) = read.body else {
                panic!("not a schedule event");
            };
            assert_eq!(
                event.event,
                TrailEvent::State {
                    to: TrailState::Unknown,
                    waiting_for: Some("a nap".into()),
                }
            );
        }

        #[test]
        fn a_kind_of_post_this_build_does_not_know_parses_as_unknown_and_keeps_the_try() {
            let held = record(FactoryBody::AwayPost(away_post()));
            let mut json = serde_json::to_value(&held).unwrap();
            json["body"]["post"] = serde_json::json!({ "kind": "weekly", "week": 51 });
            let read: FactoryRecord = serde_json::from_value(json).unwrap();
            let FactoryBody::AwayPost(post) = read.body else {
                panic!("not an away post");
            };
            assert_eq!(
                post,
                AwayPost {
                    post: Posted::Unknown,
                    ..away_post()
                }
            );
        }

        #[test]
        fn a_post_is_a_digest_or_an_item_and_round_trips() {
            let item = away_post();
            let json = serde_json::to_value(&item).unwrap();
            assert_eq!(json["post"]["kind"], "item", "{json}");
            assert_eq!(json["post"]["item"], "session-waiting-1", "{json}");
            assert_eq!(json["retry_at"], 1_700_172_890_000_u64, "{json}");
            assert_round_trip(&record(FactoryBody::AwayPost(item)));
            let digest = AwayPost {
                post: Posted::Digest {
                    slot: EpochMs(1_700_172_800_000),
                },
                delivered: true,
                retry_at: None,
                ..away_post()
            };
            let json = serde_json::to_value(&digest).unwrap();
            assert_eq!(json["post"]["kind"], "digest", "{json}");
            assert!(json.get("retry_at").is_none(), "{json}");
            assert_round_trip(&record(FactoryBody::AwayPost(digest)));
        }

        #[test]
        fn both_kinds_need_away_since_and_each_key_names_its_writer() {
            let event = schedule_event();
            let trail = record(FactoryBody::ScheduleEvent(event.clone()));
            let post = record(FactoryBody::AwayPost(away_post()));
            assert_eq!(trail.body.kind(), "schedule_event");
            assert_eq!(post.body.kind(), "away_post");
            assert_eq!(
                (trail.body.since(), post.body.since()),
                (AWAY_SINCE, AWAY_SINCE)
            );
            assert_eq!(
                trail.key().id,
                format!("{}/1700172800000/{}/7", event.schedule, trail.owner)
            );
            assert_eq!(post.key().id, format!("{}/7", post.owner));
        }
    }

    #[test]
    fn a_finished_run_takes_only_the_runners_outcomes_and_pull_request_ends() {
        let finished = |outcome: &str, pr_end: serde_json::Value| {
            serde_json::json!({
                "run": "rawphp__softfac__8__1",
                "title": "feat: x",
                "outcome": outcome,
                "pr_end": pr_end,
                "pr_url": null,
            })
        };
        for (text, outcome) in [
            ("pr-open", RunOutcome::PrOpen),
            ("stuck", RunOutcome::Stuck),
            ("needs-info", RunOutcome::NeedsInfo),
        ] {
            let read: FinishedRun =
                serde_json::from_value(finished(text, serde_json::Value::Null)).unwrap();
            assert_eq!(read.outcome, outcome);
            assert_eq!(read.pr_end, None);
            assert_eq!(serde_json::to_value(&read).unwrap()["outcome"], text);
        }
        for (text, pr_end) in [("merged", PrEnd::Merged), ("closed", PrEnd::Closed)] {
            let read: FinishedRun =
                serde_json::from_value(finished("pr-open", text.into())).unwrap();
            assert_eq!(read.pr_end, Some(pr_end));
            assert_eq!(serde_json::to_value(&read).unwrap()["pr_end"], text);
        }
        for outcome in ["needs_info", "Stuck", "merged", ""] {
            let json = finished(outcome, serde_json::Value::Null);
            assert!(
                serde_json::from_value::<FinishedRun>(json).is_err(),
                "{outcome}"
            );
        }
        for pr_end in ["open", "Merged", ""] {
            let json = finished("pr-open", pr_end.into());
            assert!(
                serde_json::from_value::<FinishedRun>(json).is_err(),
                "{pr_end}"
            );
        }
    }

    #[test]
    fn a_status_writes_each_run_with_its_parts_and_parses_without_them() {
        let status = status();
        let mut json = serde_json::to_value(&status).unwrap();
        let parts = |run: &RunId| {
            let (owner, repo) = run.repo().split_once('/').unwrap();
            serde_json::json!({"owner": owner, "repo": repo, "issue": run.issue(), "attempt": run.attempt()})
        };
        assert_eq!(
            json["runs"][0]["parts"],
            parts(&status.runs[0].run),
            "{json}"
        );
        assert_eq!(
            json["runs"][0]["run"],
            status.runs[0].run.to_string(),
            "{json}"
        );
        for (k, held) in status.held_up.iter().enumerate() {
            assert_eq!(json["held_up"][k]["parts"], parts(&held.run), "{json}");
        }
        assert_eq!(
            json["finished"][0]["parts"],
            parts(&status.finished[0].run),
            "{json}"
        );
        let feedback = status.feedback_waiting[0].run.as_ref().unwrap();
        assert_eq!(
            json["feedback_waiting"][0]["parts"],
            parts(feedback),
            "{json}"
        );
        assert!(json["ready"][0].get("parts").is_none(), "{json}");
        for list in ["runs", "held_up", "finished", "feedback_waiting"] {
            for item in json[list].as_array_mut().unwrap() {
                item.as_object_mut().unwrap().remove("parts");
            }
        }
        assert_eq!(
            serde_json::from_value::<FactoryStatus>(json).unwrap(),
            status
        );
    }

    #[test]
    fn every_factory_type_round_trips() {
        let status = status();
        assert_round_trip(&run_event());
        assert_round_trip(&status);
        assert_round_trip(&held());
        assert_round_trip(&turn());
        for waiting in status.ready.iter().chain(&status.feedback_waiting) {
            assert_round_trip(waiting);
        }
        assert_round_trip(&status.runs[0]);
        for held_up in &status.held_up {
            assert_round_trip(held_up);
            assert_round_trip(&held_up.kind);
        }
        assert_round_trip(&status.finished[0]);
        assert_round_trip(&status.foreign[0]);
        for not_holding in [
            NotHolding::NoToken {
                login: "rawphp".into(),
            },
            NotHolding::HeldBy {
                machine: MachineId::random(),
                generation: 9,
            },
        ] {
            assert_round_trip(&not_holding);
            assert_round_trip(&FactoryStatus {
                holds: false,
                not_holding: Some(not_holding),
                ..status.clone()
            });
        }
        let vims = vims_status();
        assert_round_trip(&vims);
        assert_round_trip(&vims.runs[0]);
        assert_round_trip(&vims.to_remove[0]);
        assert_round_trip(&host_run());
        for credential in [
            ActingAs::App {
                slug: "original-solutions-foundry".into(),
            },
            ActingAs::Login {
                login: "tomkaczocha".into(),
            },
        ] {
            assert_round_trip(&credential);
            assert_round_trip(&FactoryStatus {
                credential: Some(credential),
                ..status.clone()
            });
        }
        assert_round_trip(&FactoryStatus {
            idle: None,
            ready: vec![],
            feedback_waiting: vec![],
            runs: vec![],
            held_up: vec![],
            gate_infra: vec![],
            finished: vec![],
            foreign: vec![],
            ..status
        });
        for record in records() {
            assert_round_trip(&record);
        }
    }

    mod flow_board_fields {
        use super::*;

        const TODAYS_WAITING: &str =
            r#"{"issue":131,"title":"feat: the clock","reason":"no room","run":null}"#;

        fn todays_waiting() -> Waiting {
            Waiting {
                issue: 131,
                title: "feat: the clock".into(),
                reason: "no room".into(),
                run: None,
                high_priority: false,
                postponed: false,
                blocked_by: vec![],
                blockers_read: false,
                director: None,
            }
        }

        #[test]
        fn a_waiting_with_every_new_field_set_round_trips() {
            let waiting = Waiting {
                high_priority: true,
                blocked_by: vec![
                    IssueRef {
                        repo: None,
                        number: 12,
                    },
                    IssueRef {
                        repo: Some("other/repo".into()),
                        number: 3,
                    },
                ],
                blockers_read: true,
                ..todays_waiting()
            };
            assert_round_trip(&waiting);
            let json = serde_json::to_value(&waiting).unwrap();
            assert_eq!(json["high_priority"], true, "{json}");
            assert_eq!(json["blockers_read"], true, "{json}");
            assert_eq!(
                json["blocked_by"],
                serde_json::json!([{"number": 12}, {"repo": "other/repo", "number": 3}]),
                "{json}"
            );
        }

        #[test]
        fn a_waiting_written_before_the_new_fields_reads_them_as_false_and_empty() {
            let read: Waiting = serde_json::from_str(TODAYS_WAITING).unwrap();
            assert_eq!(read, todays_waiting());
            assert!(!read.high_priority);
            assert!(read.blocked_by.is_empty());
            assert!(!read.blockers_read);
        }

        #[test]
        fn a_waiting_whose_new_fields_are_all_default_writes_todays_bytes() {
            assert_eq!(
                serde_json::to_string(&todays_waiting()).unwrap(),
                TODAYS_WAITING
            );
        }

        const RUN_KEYS: &[&str] = &["claimed_at", "built_at", "gate_at"];
        const HELD_KEYS: &[&str] = &["held_since", "title", "code"];
        const STATUS_KEYS: &[&str] = &[
            "typical_minutes",
            "typical_build_minutes",
            "typical_ready_minutes",
        ];

        fn has_none_of(value: &serde_json::Value, keys: &[&str]) -> bool {
            let fields = value.as_object().unwrap();
            keys.iter().all(|key| !fields.contains_key(*key))
        }

        fn bare_run() -> LiveRun {
            LiveRun {
                claimed_at: None,
                built_at: None,
                gate_at: None,
                ..status().runs[0].clone()
            }
        }

        fn bare_held() -> HeldUp {
            HeldUp {
                held_since: None,
                title: None,
                code: None,
                ..status().held_up[0].clone()
            }
        }

        fn bare_status() -> FactoryStatus {
            FactoryStatus {
                typical_minutes: None,
                typical_build_minutes: None,
                typical_ready_minutes: None,
                runs: vec![bare_run()],
                held_up: vec![bare_held()],
                ..status()
            }
        }

        #[test]
        fn a_live_run_with_its_stage_times_set_round_trips() {
            let run = LiveRun {
                claimed_at: Some(1_000),
                built_at: Some(2_000),
                gate_at: Some(3_000),
                ..bare_run()
            };
            assert_round_trip(&run);
            let json = serde_json::to_value(&run).unwrap();
            assert_eq!(json["claimed_at"], 1_000, "{json}");
            assert_eq!(json["built_at"], 2_000, "{json}");
            assert_eq!(json["gate_at"], 3_000, "{json}");
        }

        #[test]
        fn a_held_run_with_its_start_and_title_set_round_trips() {
            let held = HeldUp {
                held_since: Some(4_000),
                title: Some("feat: the clock".into()),
                ..bare_held()
            };
            assert_round_trip(&held);
            let json = serde_json::to_value(&held).unwrap();
            assert_eq!(json["held_since"], 4_000, "{json}");
            assert_eq!(json["title"], "feat: the clock", "{json}");
        }

        #[test]
        fn a_held_run_with_its_stuck_code_set_round_trips_as_the_code_text() {
            for code in [
                StuckCode::TimeLimit,
                StuckCode::SessionWaiting,
                StuckCode::Other("no-such-code".into()),
            ] {
                let held = HeldUp {
                    code: Some(code.clone()),
                    ..bare_held()
                };
                assert_round_trip(&held);
                let json = serde_json::to_value(&held).unwrap();
                assert_eq!(json["code"], code.as_str(), "{json}");
            }
        }

        #[test]
        fn a_held_run_with_its_resume_set_round_trips() {
            for (state, word) in [
                (HeldResumeState::Starting, "starting"),
                (HeldResumeState::Failed, "failed"),
            ] {
                let held = HeldUp {
                    resume: Some(HeldResume { state, version: 7 }),
                    ..bare_held()
                };
                assert_round_trip(&held);
                let json = serde_json::to_value(&held).unwrap();
                assert_eq!(json["resume"]["state"], word, "{json}");
                assert_eq!(json["resume"]["version"], 7, "{json}");
            }
        }

        #[test]
        fn a_held_run_without_a_resume_writes_none_and_reads_as_none() {
            let json = serde_json::to_value(bare_held()).unwrap();
            assert!(json.get("resume").is_none(), "{json}");
            let read: HeldUp = serde_json::from_value(json).unwrap();
            assert_eq!(read.resume, None);
        }

        #[test]
        fn a_held_run_whose_resume_state_a_later_build_named_still_parses() {
            let mut json = serde_json::to_value(bare_held()).unwrap();
            json["resume"] = serde_json::json!({"state": "queued", "version": 3, "more": true});
            let read: HeldUp = serde_json::from_value(json).unwrap();
            assert_eq!(
                read.resume,
                Some(HeldResume {
                    state: HeldResumeState::Unknown,
                    version: 3
                })
            );
        }

        #[test]
        fn a_status_with_its_typical_minutes_set_round_trips() {
            let status = FactoryStatus {
                typical_minutes: Some(53),
                typical_build_minutes: Some(31),
                typical_ready_minutes: Some(44),
                ..bare_status()
            };
            assert_round_trip(&status);
            let json = serde_json::to_value(&status).unwrap();
            assert_eq!(json["typical_minutes"], 53, "{json}");
            assert_eq!(json["typical_build_minutes"], 31, "{json}");
            assert_eq!(json["typical_ready_minutes"], 44, "{json}");
        }

        const TODAYS_RUN: &str = r#"{"run":"original-solutions__foundry__129__1","title":"feat: the shared types","step":"building","machine":"2adbf5e7-c151-48fb-a4c4-476578179f16","gate_retries_used":1,"minutes_used":42,"workspaces":[],"sessions":[],"holds_slot":true,"holds_gate":false,"relaunching":false}"#;
        const TODAYS_HELD: &str =
            r#"{"run":"original-solutions__foundry__130__2","kind":"stuck","reason":"no"}"#;

        fn todays_status() -> String {
            format!(
                r#"{{"project":"d61d4e76-6be5-4d1b-b609-1f62d2a1faad","pass":41,"holds":true,"generation":3,"not_holding":null,"idle":null,"owner_ignored":false,"ready":[],"feedback_waiting":[],"runs":[{TODAYS_RUN}],"held_up":[{TODAYS_HELD}],"gate_infra":[],"finished":[],"foreign":[],"credential":null}}"#
            )
        }

        #[test]
        fn json_written_before_the_stage_fields_reads_them_as_none() {
            let read: LiveRun = serde_json::from_str(TODAYS_RUN).unwrap();
            assert_eq!(
                (read.claimed_at, read.built_at, read.gate_at),
                (None, None, None)
            );
            assert_eq!(read.title, "feat: the shared types");

            let read: HeldUp = serde_json::from_str(TODAYS_HELD).unwrap();
            assert_eq!((read.held_since, read.title), (None, None));
            assert_eq!(read.code, None);
            assert_eq!(read.reason, "no");

            let read: FactoryStatus = serde_json::from_str(&todays_status()).unwrap();
            assert_eq!(read.typical_minutes, None);
            assert_eq!(read.typical_build_minutes, None);
            assert_eq!(read.typical_ready_minutes, None);
            assert_eq!(read.runs[0].claimed_at, None);
            assert_eq!(read.held_up[0].held_since, None);
            assert_eq!(read.held_up[0].code, None);
        }

        #[test]
        fn values_whose_stage_fields_are_none_write_none_of_their_keys() {
            assert!(has_none_of(
                &serde_json::to_value(bare_run()).unwrap(),
                RUN_KEYS
            ));
            assert!(has_none_of(
                &serde_json::to_value(bare_held()).unwrap(),
                HELD_KEYS
            ));
            assert!(has_none_of(
                &serde_json::to_value(bare_status()).unwrap(),
                STATUS_KEYS
            ));
        }
    }

    #[test]
    fn a_factory_record_is_written_with_its_kind_beside_its_owner_and_version() {
        let kinds = [
            "run_event",
            "factory_status",
            "machine_held",
            "session_turn",
            "host_run",
            "host_session",
            "host_workspace",
            "account",
            "director",
            "resume_ask",
            "schedule_event",
            "away_post",
            "council_settle",
            "queue",
            "run_answer",
        ];
        assert_eq!(records().len(), kinds.len());
        for (record, kind) in records().into_iter().zip(kinds) {
            let json = serde_json::to_value(&record).unwrap();
            assert_eq!(json["kind"], kind, "{json}");
            assert_eq!(json["owner"], record.owner.to_string());
            assert_eq!(json["version"], record.version);
            assert!(json["body"].is_object(), "{json}");
            assert_eq!(record.body.kind(), kind);
            assert_eq!(record.key().kind, kind);
        }
    }

    #[test]
    fn a_held_record_from_before_the_default_and_the_gateway_parses_with_neither() {
        let held: MachineHeld = serde_json::from_str(r#"{"logins":["a"],"skill":false}"#).unwrap();
        assert_eq!(
            held,
            MachineHeld {
                agents: Vec::new(),
                unread_agents: Vec::new(),
                writes_lessons: false,
                sandbox: None,
                sandbox_reason: None,
                vims: None,
                logins: vec!["a".into()],
                skill: false,
                default: None,
                gateway: None,
                review: false,
                notify_webhook: None,
                session_keys: None,
                claude: None,
                hub: None,
                skipped: Vec::new(),
                unheard: Vec::new(),
                cli_updates: Vec::new(),
            }
        );
    }

    #[test]
    fn a_host_kind_says_which_protocol_its_token_needs() {
        assert_eq!(HostKind::Vims.since(), crate::messages::HOSTS_SINCE);
    }

    #[test]
    fn a_held_record_without_vims_parses_as_none_and_some_true_round_trips() {
        let held: MachineHeld = serde_json::from_str(r#"{"logins":[],"skill":false}"#).unwrap();
        assert_eq!(held.vims, None);
        let held = MachineHeld {
            vims: Some(true),
            ..MachineHeld::default()
        };
        assert_round_trip(&held);
        let json = serde_json::to_value(&held).unwrap();
        assert_eq!(json["vims"], true);
    }

    #[test]
    fn a_held_record_with_a_default_and_gateway_keys_round_trips() {
        assert_round_trip(&held());
        assert_round_trip(&MachineHeld::default());
    }

    mod gateway_url_source {
        use super::*;

        #[test]
        fn keys_written_before_the_url_parse_as_none_and_none_is_left_out() {
            let keys: GatewayKeys =
                serde_json::from_str(r#"{"key":true,"management":false}"#).unwrap();
            assert_eq!(keys.url, GatewayUrlSource::None);
            let json = serde_json::to_value(GatewayKeys::default()).unwrap();
            assert!(json.get("url").is_none(), "{json}");
        }

        #[test]
        fn stored_and_install_are_written_under_their_names_and_round_trip() {
            for (url, name) in [
                (GatewayUrlSource::Stored, "stored"),
                (GatewayUrlSource::Install, "install"),
            ] {
                let keys = GatewayKeys {
                    key: true,
                    management: false,
                    url,
                };
                assert_eq!(serde_json::to_value(keys).unwrap()["url"], name);
                assert_round_trip(&keys);
            }
            let none: GatewayKeys =
                serde_json::from_str(r#"{"key":false,"management":false,"url":"none"}"#).unwrap();
            assert_eq!(none.url, GatewayUrlSource::None);
        }

        #[test]
        fn a_source_from_a_later_build_parses_as_none() {
            let keys: GatewayKeys =
                serde_json::from_str(r#"{"key":true,"management":true,"url":"later"}"#).unwrap();
            assert_eq!(keys.url, GatewayUrlSource::None);
        }
    }

    mod claude_code_version {
        use super::*;

        #[test]
        fn a_held_record_without_claude_parses_as_none() {
            let held: MachineHeld = serde_json::from_str(r#"{"logins":[],"skill":true}"#).unwrap();
            assert_eq!(held.claude, None);
        }

        #[test]
        fn an_empty_claude_object_is_an_unknown_version() {
            let held: MachineHeld =
                serde_json::from_str(r#"{"logins":[],"skill":true,"claude":{}}"#).unwrap();
            assert_eq!(held.claude, Some(ClaudeCode { version: None }));
        }

        #[test]
        fn a_known_version_round_trips() {
            let mut held = held();
            held.claude = Some(ClaudeCode {
                version: Some("2.1.322".into()),
            });
            assert_round_trip(&held);
            let json = serde_json::to_value(&held).unwrap();
            assert_eq!(json["claude"]["version"], "2.1.322");
        }

        #[test]
        fn none_is_left_out_of_the_wire_form() {
            let json = serde_json::to_value(held()).unwrap();
            assert!(json.get("claude").is_none(), "{json}");
        }

        #[test]
        fn a_key_from_a_later_build_inside_claude_still_parses() {
            let held: MachineHeld = serde_json::from_str(
                r#"{"logins":[],"skill":true,"claude":{"version":"2.2.0","later":1}}"#,
            )
            .unwrap();
            assert_eq!(
                held.claude,
                Some(ClaudeCode {
                    version: Some("2.2.0".into())
                })
            );
        }
    }

    mod not_heard_from_the_coordinator {
        use super::*;

        #[test]
        fn a_held_record_without_the_list_parses_with_none_unheard() {
            let held: MachineHeld = serde_json::from_str(r#"{"logins":[],"skill":true}"#).unwrap();
            assert!(held.unheard.is_empty());
        }

        #[test]
        fn the_list_is_left_out_when_empty_and_round_trips_when_set() {
            let json = serde_json::to_value(MachineHeld::default()).unwrap();
            assert!(json.get("unheard").is_none(), "{json}");
            let held = MachineHeld {
                unheard: vec![ProjectId::random()],
                ..MachineHeld::default()
            };
            let json = serde_json::to_string(&held).unwrap();
            assert_eq!(serde_json::from_str::<MachineHeld>(&json).unwrap(), held);
        }
    }

    mod skills_hub {
        use super::*;

        #[test]
        fn a_held_record_without_the_hub_parses_with_none_and_no_skipped() {
            let held: MachineHeld = serde_json::from_str(r#"{"logins":[],"skill":true}"#).unwrap();
            assert_eq!(held.hub, None);
            assert!(held.skipped.is_empty());
        }

        #[test]
        fn the_hub_and_skipped_are_left_out_when_empty_and_round_trip_when_set() {
            let json = serde_json::to_value(MachineHeld::default()).unwrap();
            assert!(json.get("hub").is_none(), "{json}");
            assert!(json.get("skipped").is_none(), "{json}");
            let held = MachineHeld {
                hub: Some(vec![
                    HubSkill {
                        name: "a".into(),
                        description: "does a".into(),
                        alias: None,
                    },
                    HubSkill {
                        name: "b".into(),
                        description: String::new(),
                        alias: Some("other".into()),
                    },
                ]),
                skipped: vec!["Bad_Name".into()],
                ..MachineHeld::default()
            };
            assert_round_trip(&held);
            let json = serde_json::to_value(&held).unwrap();
            assert!(json["hub"][0].get("alias").is_none(), "{json}");
            assert_eq!(json["hub"][1]["alias"], "other");
            assert_eq!(json["skipped"][0], "Bad_Name");
        }

        #[test]
        fn an_empty_hub_is_kept_distinct_from_no_hub() {
            let held = MachineHeld {
                hub: Some(Vec::new()),
                ..MachineHeld::default()
            };
            assert_eq!(
                serde_json::to_value(&held).unwrap()["hub"],
                serde_json::json!([])
            );
            assert_round_trip(&held);
        }
    }

    mod writes_lessons {
        use super::*;

        #[test]
        fn a_held_record_without_writes_lessons_parses_as_false() {
            let held: MachineHeld = serde_json::from_str(r#"{"logins":[],"skill":true}"#).unwrap();
            assert!(!held.writes_lessons);
        }

        #[test]
        fn writes_lessons_false_is_left_out_and_true_round_trips() {
            let json = serde_json::to_value(MachineHeld::default()).unwrap();
            assert!(json.get("writes_lessons").is_none(), "{json}");
            let held = MachineHeld {
                writes_lessons: true,
                ..MachineHeld::default()
            };
            assert_round_trip(&held);
            assert_eq!(serde_json::to_value(&held).unwrap()["writes_lessons"], true);
        }
    }

    mod held_sandbox {
        use super::*;

        #[test]
        fn a_held_record_without_sandbox_parses_as_not_said() {
            let held: MachineHeld = serde_json::from_str(r#"{"logins":[],"skill":true}"#).unwrap();
            assert_eq!(held.sandbox, None);
        }

        #[test]
        fn a_sandbox_not_said_is_left_out_of_the_wire_form_and_each_answer_round_trips() {
            let json = serde_json::to_value(MachineHeld::default()).unwrap();
            assert!(json.get("sandbox").is_none(), "{json}");
            for able in [true, false] {
                let held = MachineHeld {
                    sandbox: Some(able),
                    ..MachineHeld::default()
                };
                assert_round_trip(&held);
                assert_eq!(serde_json::to_value(&held).unwrap()["sandbox"], able);
            }
        }
    }

    mod held_sandbox_reason {
        use super::*;

        #[test]
        fn a_held_record_without_a_reason_parses_and_leaves_it_out() {
            let held: MachineHeld =
                serde_json::from_str(r#"{"logins":[],"skill":true,"sandbox":false}"#).unwrap();
            assert_eq!(held.sandbox_reason, None);
            let json = serde_json::to_value(&held).unwrap();
            assert!(json.get("sandbox_reason").is_none(), "{json}");
        }

        #[test]
        fn a_reason_round_trips() {
            let held = MachineHeld {
                sandbox: Some(false),
                sandbox_reason: Some("a link".into()),
                ..MachineHeld::default()
            };
            assert_round_trip(&held);
            assert_eq!(
                serde_json::to_value(&held).unwrap()["sandbox_reason"],
                "a link"
            );
        }
    }

    mod held_cli_updates {
        use super::*;

        #[test]
        fn a_held_record_without_cli_updates_parses_and_leaves_them_out() {
            let held: MachineHeld = serde_json::from_str(r#"{"logins":[],"skill":true}"#).unwrap();
            assert!(held.cli_updates.is_empty());
            let json = serde_json::to_value(&held).unwrap();
            assert!(json.get("cli_updates").is_none(), "{json}");
        }

        #[test]
        fn an_update_waiting_is_written_without_running_or_failed() {
            let json = r#"{"provider":"codex","installed":"0.179.0","latest":"0.180.0"}"#;
            let update: CliUpdate = serde_json::from_str(json).unwrap();
            assert_eq!(
                update,
                CliUpdate {
                    provider: Provider::Codex,
                    installed: "0.179.0".into(),
                    latest: "0.180.0".into(),
                    running: false,
                    failed: None,
                }
            );
            assert_eq!(serde_json::to_string(&update).unwrap(), json);
        }

        #[test]
        fn a_running_and_a_failed_update_round_trip() {
            let held = MachineHeld {
                cli_updates: vec![
                    CliUpdate {
                        provider: Provider::Claude,
                        installed: "2.1.0".into(),
                        latest: "2.2.0".into(),
                        running: true,
                        failed: None,
                    },
                    CliUpdate {
                        provider: Provider::Grok,
                        installed: "0.4.0".into(),
                        latest: "0.5.0".into(),
                        running: false,
                        failed: Some("exit 1".into()),
                    },
                ],
                ..MachineHeld::default()
            };
            assert_round_trip(&held);
            let json = serde_json::to_value(&held).unwrap();
            assert_eq!(json["cli_updates"][0]["running"], true);
            assert_eq!(json["cli_updates"][1]["failed"], "exit 1");
        }
    }

    mod held_review {
        use super::*;

        #[test]
        fn a_held_record_without_review_parses_as_false() {
            let held: MachineHeld = serde_json::from_str(r#"{"logins":[],"skill":true}"#).unwrap();
            assert!(!held.review);
        }

        #[test]
        fn review_false_is_left_out_of_the_wire_form_and_true_round_trips() {
            let json = serde_json::to_value(MachineHeld::default()).unwrap();
            assert!(json.get("review").is_none(), "{json}");
            let held = MachineHeld {
                review: true,
                ..MachineHeld::default()
            };
            assert_round_trip(&held);
            assert_eq!(serde_json::to_value(&held).unwrap()["review"], true);
        }

        #[test]
        fn a_held_record_with_review_and_a_field_from_a_later_build_parses() {
            let held: MachineHeld =
                serde_json::from_str(r#"{"logins":["a"],"skill":false,"review":true,"later":1}"#)
                    .unwrap();
            assert!(held.review);
        }
    }

    mod session_keys {
        use super::*;

        #[test]
        fn a_held_record_from_an_older_peer_parses_with_no_session_keys() {
            let held: MachineHeld =
                serde_json::from_str(r#"{"logins":["a"],"skill":false,"review":true}"#).unwrap();
            assert_eq!(held.session_keys, None);
            assert!(held.review);
        }

        #[test]
        fn no_session_keys_is_left_out_of_the_wire_form() {
            let json = serde_json::to_value(MachineHeld::default()).unwrap();
            assert!(json.get("session_keys").is_none(), "{json}");
        }

        #[test]
        fn each_mode_is_written_under_its_wire_name_and_round_trips() {
            for (mode, wire) in [
                (KeysMode::Issued, "issued"),
                (KeysMode::IssuedOrStatic, "issued_or_static"),
                (KeysMode::Static, "static"),
            ] {
                let held = MachineHeld {
                    session_keys: Some(SessionKeys {
                        mode,
                        epoch: None,
                        refused: None,
                    }),
                    ..MachineHeld::default()
                };
                let json = serde_json::to_value(&held).unwrap();
                assert_eq!(
                    json["session_keys"],
                    serde_json::json!({ "mode": wire }),
                    "{json}"
                );
                assert_round_trip(&held);
            }
        }

        #[test]
        fn an_epoch_and_a_refusal_round_trip() {
            let held = MachineHeld {
                session_keys: Some(SessionKeys {
                    mode: KeysMode::IssuedOrStatic,
                    epoch: Some(7),
                    refused: Some("not-enrolled".into()),
                }),
                ..held()
            };
            let json = serde_json::to_value(&held).unwrap();
            assert_eq!(
                json["session_keys"],
                serde_json::json!({"mode": "issued_or_static", "epoch": 7, "refused": "not-enrolled"})
            );
            assert_round_trip(&held);
        }

        #[test]
        fn a_mode_from_a_later_build_parses_as_no_session_keys_and_keeps_the_rest() {
            let held: MachineHeld = serde_json::from_str(
                r#"{"logins":["a"],"skill":true,"session_keys":{"mode":"later","epoch":3,"later":1}}"#,
            )
            .unwrap();
            assert_eq!(held.session_keys, None);
            assert_eq!(held.logins, vec!["a".to_owned()]);
            assert!(held.skill);
        }

        #[test]
        fn session_keys_with_a_field_from_a_later_build_parse() {
            let held: MachineHeld = serde_json::from_str(
                r#"{"logins":[],"skill":false,"session_keys":{"mode":"issued","epoch":2,"later":1}}"#,
            )
            .unwrap();
            assert_eq!(
                held.session_keys,
                Some(SessionKeys {
                    mode: KeysMode::Issued,
                    epoch: Some(2),
                    refused: None,
                })
            );
        }
    }

    #[test]
    fn held_up_and_not_holding_are_written_under_their_names() {
        assert_eq!(
            serde_json::to_value(HeldUpKind::NeedsInfo).unwrap(),
            "needs_info"
        );
        assert_eq!(serde_json::to_value(HeldUpKind::Stuck).unwrap(), "stuck");
        let machine = "67e55044-10b1-426f-9247-bb680e5fe0c8";
        let cases = [
            (
                r#"{"kind":"no_token","login":"rawphp"}"#.to_owned(),
                NotHolding::NoToken {
                    login: "rawphp".into(),
                },
            ),
            (
                format!(r#"{{"kind":"held_by","machine":"{machine}","generation":4}}"#),
                NotHolding::HeldBy {
                    machine: MachineId(machine.parse().unwrap()),
                    generation: 4,
                },
            ),
        ];
        for (json, expected) in cases {
            assert_eq!(serde_json::from_str::<NotHolding>(&json).unwrap(), expected);
            assert_eq!(serde_json::to_string(&expected).unwrap(), json);
        }
    }

    #[test]
    fn a_factory_record_reads_from_its_wire_form() {
        let machine = "67e55044-10b1-426f-9247-bb680e5fe0c8";
        let session = "1b4e28ba-2fa1-11d2-883f-0016d3cca427";
        let workspace = "22222222-2222-4222-8222-222222222222";
        let project = "11111111-1111-4111-8111-111111111111";
        let owner = MachineId(machine.parse().unwrap());
        let cases = [
            (
                format!(
                    r#"{{"kind":"machine_held","owner":"{machine}","version":3,"body":{{"logins":["rawphp"],"skill":false}}}}"#
                ),
                FactoryRecord {
                    owner,
                    version: 3,
                    body: FactoryBody::Held(MachineHeld {
                        logins: vec!["rawphp".into()],
                        skill: false,
                        ..Default::default()
                    }),
                },
            ),
            (
                format!(
                    r#"{{"kind":"session_turn","owner":"{machine}","version":4,"body":{{"session":"{session}","workspace":"{workspace}","project":"{project}","turn":2,"prompts":3,"question":false}}}}"#
                ),
                FactoryRecord {
                    owner,
                    version: 4,
                    body: FactoryBody::Turn(SessionTurn {
                        session: SessionId(session.parse().unwrap()),
                        workspace: WorkspaceId(workspace.parse().unwrap()),
                        project: ProjectId(project.parse().unwrap()),
                        turn: 2,
                        prompts: 3,
                        question: false,
                    }),
                },
            ),
            (
                format!(
                    r#"{{"kind":"run_event","owner":"{machine}","version":5,"body":{{"run":"rawphp__softfac__8__1","generation":1,"ts":"t","ms":0,"event":"claimed","data":{{"machine":"m","github_user":"rawphp"}}}}}}"#
                ),
                FactoryRecord {
                    owner,
                    version: 5,
                    body: FactoryBody::RunEvent(RunEvent {
                        run: new_run("rawphp/softfac", 8, 1),
                        generation: 1,
                        ts: "t".into(),
                        ms: 0,
                        event: "claimed".into(),
                        data: serde_json::json!({"machine": "m", "github_user": "rawphp"}),
                        cause: None,
                    }),
                },
            ),
            (
                format!(
                    r#"{{"kind":"factory_status","owner":"{machine}","version":6,"body":{{"project":"{project}","pass":1,"holds":false,"generation":0,"not_holding":{{"kind":"no_token","login":"rawphp"}},"idle":null,"owner_ignored":false,"ready":[],"feedback_waiting":[],"runs":[],"held_up":[],"gate_infra":[],"finished":[],"foreign":[]}}}}"#
                ),
                FactoryRecord {
                    owner,
                    version: 6,
                    body: FactoryBody::Status(FactoryStatus {
                        project: ProjectId(project.parse().unwrap()),
                        pass: 1,
                        holds: false,
                        generation: 0,
                        not_holding: Some(NotHolding::NoToken {
                            login: "rawphp".into(),
                        }),
                        idle: None,
                        owner_ignored: false,
                        ready: vec![],
                        feedback_waiting: vec![],
                        runs: vec![],
                        held_up: vec![],
                        gate_infra: vec![],
                        finished: vec![],
                        foreign: vec![],
                        to_remove: vec![],
                        credential: None,
                        pool: None,
                        typical_minutes: None,
                        typical_build_minutes: None,
                        typical_ready_minutes: None,
                        unreadable: vec![],
                        gate_infra_detail: vec![],
                        director_token_missing: vec![],
                        app_to_install: None,
                        queue: None,
                    }),
                },
            ),
        ];
        for (json, expected) in cases {
            assert_eq!(
                serde_json::from_str::<FactoryRecord>(&json).expect(&json),
                expected
            );
        }
    }

    #[test]
    fn an_unknown_kind_of_factory_record_is_an_error_that_names_it() {
        let machine = "67e55044-10b1-426f-9247-bb680e5fe0c8";
        let error = parse_error::<FactoryRecord>(&format!(
            r#"{{"kind":"workspace","owner":"{machine}","version":1,"body":{{}}}}"#
        ));
        assert!(error.contains("workspace"), "{error}");
    }

    #[test]
    fn each_record_is_keyed_by_its_kind_and_the_id_that_makes_it_one_record() {
        let owner = MachineId::random();
        let other = MachineId::random();
        let event = run_event();
        let status = status();
        let turn = turn();
        let record = |owner, version, body| FactoryRecord {
            owner,
            version,
            body,
        };

        let first = record(owner, 1, FactoryBody::RunEvent(event.clone()));
        let second = record(owner, 2, FactoryBody::RunEvent(event.clone()));
        let elsewhere = record(other, 1, FactoryBody::RunEvent(event.clone()));
        assert_ne!(first.key(), second.key());
        assert_ne!(first.key(), elsewhere.key());
        assert!(first.key().id.starts_with(&event.run.to_string()));

        let mine = record(owner, 1, FactoryBody::Status(status.clone()));
        let again = record(owner, 9, FactoryBody::Status(status.clone()));
        let theirs = record(other, 1, FactoryBody::Status(status.clone()));
        let next_project = record(
            owner,
            1,
            FactoryBody::Status(FactoryStatus {
                project: ProjectId::random(),
                ..status
            }),
        );
        assert_eq!(mine.key(), again.key());
        assert_ne!(mine.key(), theirs.key());
        assert_ne!(mine.key(), next_project.key());

        let held_mine = record(owner, 1, FactoryBody::Held(held()));
        let held_again = record(owner, 5, FactoryBody::Held(MachineHeld::default()));
        let held_theirs = record(other, 1, FactoryBody::Held(held()));
        assert_eq!(held_mine.key(), held_again.key());
        assert_ne!(held_mine.key(), held_theirs.key());
        assert_eq!(held_mine.key().id, owner.to_string());

        let turn_one = record(owner, 1, FactoryBody::Turn(turn.clone()));
        let turn_two = record(
            owner,
            2,
            FactoryBody::Turn(SessionTurn {
                turn: 5,
                ..turn.clone()
            }),
        );
        let turn_theirs = record(other, 1, FactoryBody::Turn(turn.clone()));
        assert_eq!(turn_one.key(), turn_two.key());
        assert_ne!(turn_one.key(), turn_theirs.key());
        assert_eq!(turn_one.key().id, format!("{}/{owner}", turn.session));

        let host = host_run();
        let run_mine = record(owner, 1, FactoryBody::HostRun(host.clone()));
        let run_again = record(owner, 7, FactoryBody::HostRun(host.clone()));
        let run_next = record(
            other,
            1,
            FactoryBody::HostRun(HostRun {
                generation: 5,
                ..host.clone()
            }),
        );
        let run_other = record(
            owner,
            1,
            FactoryBody::HostRun(HostRun {
                run: new_run("Trilogy-Care/tc-supplier-portal-v2", 1681, 1),
                ..host.clone()
            }),
        );
        assert_eq!(run_mine.key(), run_again.key());
        assert_ne!(run_mine.key(), run_next.key());
        assert_ne!(run_mine.key(), run_other.key());
        assert_eq!(run_mine.key().id, format!("{}/4", host.run));

        let keys = [
            first.key(),
            mine.key(),
            held_mine.key(),
            turn_one.key(),
            run_mine.key(),
        ];
        for (i, a) in keys.iter().enumerate() {
            for b in &keys[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }

    #[test]
    fn an_unknown_field_is_ignored() {
        for record in records() {
            let mut json = serde_json::to_value(&record).unwrap();
            json["added_later"] = serde_json::json!(1);
            json["body"]["added_later"] = serde_json::json!("x");
            let back: FactoryRecord = serde_json::from_value(json).unwrap();
            assert_eq!(back, record);
        }
    }

    #[test]
    fn a_held_up_run_from_an_older_peer_has_no_workspaces() {
        let mut json = serde_json::to_value(status()).unwrap();
        for held in json["held_up"].as_array_mut().unwrap() {
            held.as_object_mut().unwrap().remove("workspaces");
        }
        let read: FactoryStatus = serde_json::from_value(json).unwrap();
        assert_eq!(read.held_up.len(), 2);
        assert!(read.held_up.iter().all(|held| held.workspaces.is_empty()));
    }

    #[test]
    fn a_held_up_run_from_an_older_peer_has_no_pull_request_or_sessions() {
        let mut json = serde_json::to_value(status()).unwrap();
        for held in json["held_up"].as_array_mut().unwrap() {
            let held = held.as_object_mut().unwrap();
            held.remove("pr_url");
            held.remove("sessions");
        }
        let read: FactoryStatus = serde_json::from_value(json).unwrap();
        assert_eq!(read.held_up.len(), 2);
        assert!(
            read.held_up
                .iter()
                .all(|held| held.pr_url.is_none() && held.session.is_none())
        );
    }

    #[test]
    fn a_held_up_run_from_a_peer_before_it_named_its_machine_reads_none() {
        let json = format!(
            r#"{{"run":{},"kind":"stuck","reason":"r"}}"#,
            serde_json::to_string(&new_run("o/r", 1, 1)).unwrap()
        );
        let held: HeldUp = serde_json::from_str(&json).expect(&json);
        assert_eq!(held.machine, None);
    }

    fn held_json(extra: serde_json::Value) -> serde_json::Value {
        let mut json = serde_json::json!({
            "run": new_run("o/r", 1, 1),
            "kind": "stuck",
            "reason": "r",
        });
        json.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        json
    }

    fn held_up(session: Option<SessionId>, machine: Option<Target>) -> HeldUp {
        HeldUp {
            draft: None,
            code: None,
            run: new_run("o/r", 1, 1),
            kind: HeldUpKind::Stuck,
            reason: "r".into(),
            workspaces: vec![],
            pr_url: None,
            session,
            retryable: false,
            approved_at: None,
            machine,
            held_since: None,
            title: None,
            resume: None,
            decision: None,
        }
    }

    #[test]
    fn a_held_ups_draft_is_left_out_when_absent_and_read_back_when_present() {
        let none = serde_json::to_value(held_up(None, None)).unwrap();
        assert!(none.get("draft").is_none(), "{none}");
        assert_eq!(
            serde_json::from_value::<HeldUp>(held_json(serde_json::json!({})))
                .unwrap()
                .draft,
            None
        );
        let answered = HeldUp {
            draft: Some(HeldDraft {
                kind: HeldDraftKind::NeedsInfo,
                state: "drafted".into(),
                reason: Some("why".into()),
                machine: Some("builder".into()),
                questions: Some("1. Which?".into()),
                answer: Some(HeldAnswer {
                    text: "This one.".into(),
                    citations: vec![
                        HeldCitation::Learning { number: 4 },
                        HeldCitation::Read {
                            path: "a.md".into(),
                        },
                        HeldCitation::Issue,
                    ],
                    learnings: vec![HeldLearning {
                        number: 4,
                        text: "A lesson.".into(),
                    }],
                }),
                retry: None,
                decision: Some("sent".into()),
                comment: Some("https://example.com/c".into()),
                version: Some(7),
            }),
            ..held_up(None, None)
        };
        let json = serde_json::to_value(&answered).unwrap();
        assert_eq!(json["draft"]["kind"], "needs_info");
        assert_eq!(json["draft"]["version"], 7);
        assert_eq!(
            json["draft"]["answer"]["citations"],
            serde_json::json!([{"kind": "learning", "number": 4}, {"kind": "read", "path": "a.md"}, {"kind": "issue"}])
        );
        assert_round_trip(&answered);
        let retried = HeldUp {
            draft: Some(HeldDraft {
                kind: HeldDraftKind::StuckRetry,
                state: "waiting".into(),
                retry: Some(HeldRetry {
                    reason: "flaky".into(),
                    checks: vec!["cargo test".into()],
                    commit: None,
                }),
                ..HeldDraft::default()
            }),
            ..held_up(None, None)
        };
        let json = serde_json::to_value(&retried).unwrap();
        assert_eq!(
            json["draft"],
            serde_json::json!({"kind": "stuck_retry", "state": "waiting", "retry": {"reason": "flaky", "checks": ["cargo test"]}})
        );
        assert_round_trip(&retried);
        let later: HeldUp = serde_json::from_value(held_json(
            serde_json::json!({"draft": {"state": "waiting", "next": 1}}),
        ))
        .unwrap();
        assert_eq!(later.draft.map(|draft| draft.state), Some("waiting".into()));
    }

    #[test]
    fn a_held_ups_draft_of_a_later_kind_or_citation_still_reads() {
        let later: HeldUp = serde_json::from_value(held_json(serde_json::json!({
            "draft": {
                "kind": "some_later_kind",
                "state": "drafted",
                "answer": {
                    "text": "This one.",
                    "citations": [{"kind": "web", "url": "https://example.com"}, {"kind": "issue"}]
                }
            }
        })))
        .unwrap();
        let draft = later.draft.expect("the draft reads");
        assert_eq!(draft.kind, HeldDraftKind::Unknown);
        assert_eq!(
            draft.answer.map(|answer| answer.citations),
            Some(vec![HeldCitation::Unknown, HeldCitation::Issue])
        );
    }

    #[test]
    fn a_held_ups_session_is_written_as_a_list_of_at_most_one() {
        let id = SessionId::random();
        let none = serde_json::to_value(held_up(None, None)).unwrap();
        assert_eq!(none["sessions"], serde_json::json!([]));
        assert!(none.get("session").is_none());
        let one = serde_json::to_value(held_up(Some(id), None)).unwrap();
        assert_eq!(one["sessions"], serde_json::json!([id]));
        for held in [held_up(None, None), held_up(Some(id), None)] {
            assert_round_trip(&held);
        }
    }

    #[test]
    fn a_held_ups_sessions_read_as_the_last_one_and_a_missing_key_as_none() {
        let (first, last) = (SessionId::random(), SessionId::random());
        let read = |json: serde_json::Value| serde_json::from_value::<HeldUp>(json).unwrap();
        assert_eq!(read(held_json(serde_json::json!({}))).session, None);
        assert_eq!(
            read(held_json(serde_json::json!({"sessions": []}))).session,
            None
        );
        assert_eq!(
            read(held_json(serde_json::json!({"sessions": [first]}))).session,
            Some(first)
        );
        assert_eq!(
            read(held_json(serde_json::json!({"sessions": [first, last]}))).session,
            Some(last)
        );
    }

    #[test]
    fn a_held_ups_machine_is_written_and_read_as_a_machine_id_or_a_host_kind() {
        let id = MachineId::random();
        for (target, text) in [
            (Target::Machine(id), id.to_string()),
            (Target::Host(HostKind::Vims), "vims".to_owned()),
        ] {
            let held = held_up(None, Some(target));
            let json = serde_json::to_value(&held).unwrap();
            assert_eq!(json["machine"], serde_json::json!(text));
            let read: HeldUp = serde_json::from_value(json).unwrap();
            assert_eq!(read.machine, Some(target));
            assert_round_trip(&held);
        }
        let none = serde_json::to_value(held_up(None, None)).unwrap();
        assert_eq!(none["machine"], serde_json::Value::Null);
        assert_round_trip(&held_up(None, None));
    }

    #[test]
    fn a_held_ups_machine_that_is_null_missing_or_unknown_reads_none() {
        for json in [
            held_json(serde_json::json!({"machine": null})),
            held_json(serde_json::json!({})),
            held_json(serde_json::json!({"machine": "kubernetes"})),
            held_json(serde_json::json!({"machine": "Vims"})),
            held_json(serde_json::json!({"machine": ""})),
        ] {
            let read: HeldUp =
                serde_json::from_value(json.clone()).unwrap_or_else(|e| panic!("{json}: {e}"));
            assert_eq!(read.machine, None, "{json}");
        }
    }

    #[test]
    fn a_target_is_written_as_its_machine_or_its_kind_and_read_back() {
        let m = MachineId::random();
        let id = m.to_string();
        assert_eq!(Target::Machine(m).to_string(), id);
        assert_eq!(id.parse::<Target>(), Ok(Target::Machine(m)));
        assert_eq!(Target::Host(HostKind::Vims).to_string(), "vims");
        assert_eq!("vims".parse::<Target>(), Ok(Target::Host(HostKind::Vims)));
        assert_eq!(
            serde_json::to_value(Target::Machine(m)).unwrap(),
            serde_json::json!(id)
        );
        assert_round_trip(&Target::Machine(m));
        assert_round_trip(&Target::Host(HostKind::Vims));
    }

    #[test]
    fn a_target_is_read_only_in_the_form_foundry_writes_it() {
        let id = MachineId::random().to_string();
        assert!("kubernetes".parse::<Target>().is_err());
        assert!("Vims".parse::<Target>().is_err());
        assert!("".parse::<Target>().is_err());
        assert!(id.to_uppercase().parse::<Target>().is_err());
        assert!(id.replace('-', "").parse::<Target>().is_err());
        assert!(format!("{{{id}}}").parse::<Target>().is_err());
    }

    #[test]
    fn a_priority_is_written_in_lower_case_weighs_4_2_1_and_round_trips() {
        for (priority, text, weight) in [
            (Priority::High, "\"high\"", 4),
            (Priority::Normal, "\"normal\"", 2),
            (Priority::Low, "\"low\"", 1),
        ] {
            assert_eq!(serde_json::to_string(&priority).unwrap(), text);
            assert_eq!(priority.weight(), weight);
            assert_round_trip(&priority);
            let project = ProjectFactory {
                priority,
                ..ProjectFactory::default()
            };
            assert_round_trip(&project);
            assert_eq!(
                serde_json::to_value(&project).unwrap()["priority"],
                text.trim_matches('"')
            );
        }
        assert_eq!(Priority::default(), Priority::Normal);
        assert!(serde_json::from_str::<Priority>("\"urgent\"").is_err());
    }

    #[test]
    fn a_project_setting_without_a_priority_reads_normal() {
        let read: ProjectFactory =
            serde_json::from_str(r#"{"on":true,"login":"rawphp","paused":false}"#).unwrap();
        assert_eq!(read.priority, Priority::Normal);
    }

    #[test]
    fn a_project_setting_with_login_only_reads_a_one_item_list() {
        let read: ProjectFactory =
            serde_json::from_str(r#"{"on":true,"login":"rawphp","paused":false}"#).unwrap();
        assert_eq!(read.logins, vec!["rawphp".to_owned()]);
        assert_eq!(read.first_login(), "rawphp");
        let none: ProjectFactory = serde_json::from_str(r#"{"on":true,"login":""}"#).unwrap();
        assert!(none.logins.is_empty());
        assert_eq!(none.first_login(), "");
    }

    #[test]
    fn a_project_setting_with_logins_writes_the_list_alone() {
        let setting = ProjectFactory {
            on: true,
            logins: vec!["tomkaczocha".into(), "rawphp".into()],
            ..ProjectFactory::default()
        };
        let json = serde_json::to_value(&setting).unwrap();
        assert_eq!(json["logins"], serde_json::json!(["tomkaczocha", "rawphp"]));
        assert!(json.get("login").is_none());
        let back: ProjectFactory = serde_json::from_value(json).unwrap();
        assert_eq!(back, setting);
        let wins: ProjectFactory =
            serde_json::from_str(r#"{"login":"old","logins":["a","b"]}"#).unwrap();
        assert_eq!(wins.logins, vec!["a".to_owned(), "b".to_owned()]);
    }

    #[test]
    fn a_project_setting_marked_for_its_legacy_login_equals_the_same_setting_unmarked() {
        let setting = ProjectFactory {
            on: true,
            logins: vec!["rawphp".into()],
            paused: true,
            priority: Priority::High,
            arbiter: String::new(),
            director: String::new(),
            machines: BTreeSet::new(),
            legacy_login: false,
            merge_queue: MergeQueue::Off,
            release_manager: true,
            model: String::new(),
            effort: String::new(),
            follows: Follows::default(),
        };
        assert_eq!(setting.with_legacy_login(), setting);
        assert_eq!(setting, setting.with_legacy_login());
    }

    #[test]
    fn a_project_setting_differing_in_any_field_but_the_legacy_login_mark_is_unequal() {
        let setting = ProjectFactory {
            on: true,
            logins: vec!["rawphp".into()],
            paused: false,
            priority: Priority::Normal,
            arbiter: String::new(),
            director: String::new(),
            machines: BTreeSet::new(),
            legacy_login: false,
            merge_queue: MergeQueue::Off,
            release_manager: true,
            model: String::new(),
            effort: String::new(),
            follows: Follows::default(),
        };
        let changed = [
            ProjectFactory {
                on: false,
                ..setting.clone()
            },
            ProjectFactory {
                logins: vec!["other".into()],
                ..setting.clone()
            },
            ProjectFactory {
                paused: true,
                ..setting.clone()
            },
            ProjectFactory {
                priority: Priority::Low,
                ..setting.clone()
            },
        ];
        for other in changed {
            assert_ne!(other, setting, "{other:?}");
            assert_ne!(other.with_legacy_login(), setting, "{other:?}");
        }
    }

    #[test]
    fn a_project_setting_written_with_its_legacy_login_carries_the_first_login_and_the_list() {
        let setting = ProjectFactory {
            on: true,
            logins: vec!["tomkaczocha".into(), "rawphp".into()],
            ..ProjectFactory::default()
        };
        let json = serde_json::to_value(setting.with_legacy_login()).unwrap();
        assert_eq!(json["login"], "tomkaczocha");
        assert_eq!(json["logins"], serde_json::json!(["tomkaczocha", "rawphp"]));
        let none = serde_json::to_value(ProjectFactory::default().with_legacy_login()).unwrap();
        assert_eq!(none["login"], "");
        assert!(
            serde_json::to_value(&setting)
                .unwrap()
                .get("login")
                .is_none()
        );
    }

    #[test]
    fn a_project_setting_with_an_empty_list_writes_an_empty_list_alone() {
        let setting = ProjectFactory::default();
        let json = serde_json::to_value(&setting).unwrap();
        assert_eq!(json["logins"], serde_json::json!([]));
        assert!(json.get("login").is_none());
        let back: ProjectFactory = serde_json::from_value(json).unwrap();
        assert_eq!(back, setting);
    }

    mod the_arbiter_login {
        use super::*;

        #[test]
        fn a_project_setting_carries_its_arbiter_login_and_reads_it_back() {
            let setting = ProjectFactory {
                on: true,
                logins: vec!["softfac-bot".into()],
                arbiter: "foundry-arbiter".into(),
                ..ProjectFactory::default()
            };
            let json = serde_json::to_value(&setting).unwrap();
            assert_eq!(json["arbiter"], "foundry-arbiter");
            assert_round_trip(&setting);
        }

        #[test]
        fn a_project_setting_with_no_arbiter_writes_no_field_and_reads_an_absent_one_as_empty() {
            let setting = ProjectFactory {
                on: true,
                logins: vec!["softfac-bot".into()],
                ..ProjectFactory::default()
            };
            let json = serde_json::to_value(&setting).unwrap();
            assert!(json.get("arbiter").is_none(), "{json}");
            let read: ProjectFactory = serde_json::from_str(
                r#"{"on":true,"logins":["softfac-bot"],"paused":false,"priority":"normal"}"#,
            )
            .unwrap();
            assert_eq!(read.arbiter, "");
            assert_eq!(read, setting);
        }

        #[test]
        fn a_project_setting_differing_only_in_its_arbiter_is_unequal() {
            let setting = ProjectFactory {
                on: true,
                logins: vec!["softfac-bot".into()],
                ..ProjectFactory::default()
            };
            let other = ProjectFactory {
                arbiter: "foundry-arbiter".into(),
                ..setting.clone()
            };
            assert_ne!(other, setting);
            assert_ne!(other.with_legacy_login(), setting);
        }
    }

    mod the_director_login {
        use super::*;

        #[test]
        fn a_project_setting_carries_its_director_login_and_reads_it_back() {
            let setting = ProjectFactory {
                on: true,
                logins: vec!["softfac-bot".into()],
                arbiter: "foundry-arbiter".into(),
                director: "foundry-director".into(),
                ..ProjectFactory::default()
            };
            let json = serde_json::to_value(&setting).unwrap();
            assert_eq!(json["director"], "foundry-director");
            assert_round_trip(&setting);
        }

        #[test]
        fn a_project_setting_with_no_director_writes_no_field_and_reads_an_absent_one_as_empty() {
            let setting = ProjectFactory {
                on: true,
                logins: vec!["softfac-bot".into()],
                arbiter: "foundry-arbiter".into(),
                ..ProjectFactory::default()
            };
            let json = serde_json::to_value(&setting).unwrap();
            assert!(json.get("director").is_none(), "{json}");
            let read: ProjectFactory = serde_json::from_str(
                r#"{"on":true,"logins":["softfac-bot"],"paused":false,"priority":"normal","arbiter":"foundry-arbiter"}"#,
            )
            .unwrap();
            assert_eq!(read.director, "");
            assert_eq!(read, setting);
        }

        #[test]
        fn a_project_setting_differing_only_in_its_director_is_unequal() {
            let setting = ProjectFactory {
                on: true,
                logins: vec!["softfac-bot".into()],
                ..ProjectFactory::default()
            };
            let other = ProjectFactory {
                director: "foundry-director".into(),
                ..setting.clone()
            };
            assert_ne!(other, setting);
            assert_ne!(other.with_legacy_login(), setting);
        }
    }

    mod allowed_machines {
        use super::*;

        fn limited(machines: &[u128]) -> ProjectFactory {
            ProjectFactory {
                on: true,
                logins: vec!["softfac-bot".into()],
                machines: machines
                    .iter()
                    .map(|id| MachineId(uuid::Uuid::from_u128(*id)))
                    .collect(),
                ..ProjectFactory::default()
            }
        }

        #[test]
        fn a_project_setting_carries_its_allowed_machines_and_reads_them_back() {
            let setting = limited(&[1, 2]);
            let json = serde_json::to_value(&setting).unwrap();
            assert_eq!(
                json["machines"],
                serde_json::json!([
                    "00000000-0000-0000-0000-000000000001",
                    "00000000-0000-0000-0000-000000000002"
                ])
            );
            assert_round_trip(&setting);
        }

        #[test]
        fn a_project_setting_for_any_machine_writes_no_field_and_reads_an_absent_one_as_any() {
            let json = serde_json::to_value(limited(&[])).unwrap();
            assert!(json.get("machines").is_none(), "{json}");
            let read: ProjectFactory = serde_json::from_str(
                r#"{"on":true,"logins":["softfac-bot"],"paused":false,"priority":"normal"}"#,
            )
            .unwrap();
            assert!(read.machines.is_empty());
            assert_eq!(read, limited(&[]));
        }

        #[test]
        fn a_project_setting_differing_only_in_its_allowed_machines_is_unequal() {
            assert_ne!(limited(&[1]), limited(&[]));
            assert_ne!(limited(&[1]).with_legacy_login(), limited(&[2]));
        }
    }

    mod project_model {
        use super::*;

        fn set(model: &str, effort: &str) -> ProjectFactory {
            ProjectFactory {
                on: true,
                logins: vec!["softfac-bot".into()],
                model: model.into(),
                effort: effort.into(),
                ..ProjectFactory::default()
            }
        }

        #[test]
        fn a_project_setting_carries_its_own_model_and_effort_and_reads_them_back() {
            let setting = set("sonnet", "low");
            let json = serde_json::to_value(&setting).unwrap();
            assert_eq!(json["model"], "sonnet");
            assert_eq!(json["effort"], "low");
            assert_round_trip(&setting);
            for alone in [set("sonnet", ""), set("", "max")] {
                assert_round_trip(&alone);
            }
            let effort_only = serde_json::to_value(set("", "max")).unwrap();
            assert!(effort_only.get("model").is_none(), "{effort_only}");
            assert_eq!(effort_only["effort"], "max");
        }

        #[test]
        fn a_project_setting_on_the_fleets_model_writes_no_field_and_reads_an_absent_one_as_the_fleets()
         {
            let json = serde_json::to_value(set("", "")).unwrap();
            assert!(json.get("model").is_none(), "{json}");
            assert!(json.get("effort").is_none(), "{json}");
            let read: ProjectFactory = serde_json::from_str(
                r#"{"on":true,"logins":["softfac-bot"],"paused":false,"priority":"normal"}"#,
            )
            .unwrap();
            assert_eq!((read.model.as_str(), read.effort.as_str()), ("", ""));
            assert_eq!(read, set("", ""));
        }

        #[test]
        fn a_project_setting_differing_only_in_its_model_or_effort_is_unequal() {
            assert_ne!(set("sonnet", ""), set("", ""));
            assert_ne!(set("", "low"), set("", ""));
            assert_ne!(set("sonnet", "").with_legacy_login(), set("opus", ""));
        }
    }

    mod project_defaults {
        use super::*;

        fn defaults(login: &str, on: bool, priority: Priority) -> ProjectDefaults {
            ProjectDefaults {
                login: login.into(),
                on,
                priority,
            }
        }

        fn following(login: bool, on: bool, priority: bool) -> ProjectFactory {
            ProjectFactory {
                on: true,
                logins: vec!["old-bot".into(), "second".into()],
                priority: Priority::Low,
                follows: Follows {
                    login,
                    on,
                    priority,
                },
                ..ProjectFactory::default()
            }
        }

        #[test]
        fn fleet_settings_without_project_defaults_write_no_field_and_read_an_absent_one_as_none() {
            let json = serde_json::to_value(FactorySettings::default()).unwrap();
            assert!(json.get("project_defaults").is_none(), "{json}");
            let read: FactorySettings = serde_json::from_value(json).unwrap();
            assert_eq!(read.project_defaults, None);
        }

        #[test]
        fn fleet_settings_carry_their_project_defaults_and_read_them_back() {
            let settings = FactorySettings {
                project_defaults: Some(defaults("softfac-bot", false, Priority::High)),
                ..FactorySettings::default()
            };
            let json = serde_json::to_value(&settings).unwrap();
            assert_eq!(
                json["project_defaults"],
                serde_json::json!({"login": "softfac-bot", "on": false, "priority": "high"})
            );
            assert_round_trip(&settings);
        }

        #[test]
        fn a_project_setting_that_follows_nothing_writes_no_field_and_reads_an_absent_one_as_nothing()
         {
            let json = serde_json::to_value(following(false, false, false)).unwrap();
            assert!(json.get("follows").is_none(), "{json}");
            let read: ProjectFactory = serde_json::from_str(
                r#"{"on":false,"logins":[],"paused":false,"priority":"normal"}"#,
            )
            .unwrap();
            assert_eq!(read.follows, Follows::default());
        }

        #[test]
        fn a_project_setting_carries_what_it_follows_and_reads_it_back() {
            let setting = following(true, false, true);
            let json = serde_json::to_value(&setting).unwrap();
            assert_eq!(
                json["follows"],
                serde_json::json!({"login": true, "on": false, "priority": true})
            );
            assert_round_trip(&setting);
            assert_ne!(setting, following(true, false, false));
        }

        #[test]
        fn a_follower_takes_each_default_it_follows_and_keeps_the_rest() {
            let held = defaults("softfac-bot", true, Priority::High);
            let all = following(true, true, true).followed(&held);
            assert_eq!(all.logins, vec!["softfac-bot".to_owned()]);
            assert_eq!(all.priority, Priority::High);
            assert!(all.on && !all.paused);
            let none = following(false, false, false);
            assert_eq!(none.clone().followed(&held), none);
            let login = following(true, false, false).followed(&held);
            assert_eq!(login.logins, vec!["softfac-bot".to_owned()]);
            assert_eq!(login.priority, Priority::Low);
        }

        #[test]
        fn a_follower_of_a_disabled_default_is_paused_and_keeps_its_switch() {
            let off = defaults("", false, Priority::Normal);
            let followed = following(true, true, false).followed(&off);
            assert!(followed.on && followed.paused);
            assert!(followed.logins.is_empty());
            let paused_on = ProjectFactory {
                paused: true,
                ..following(false, true, false)
            };
            let enabled = paused_on.followed(&defaults("", true, Priority::Normal));
            assert!(enabled.on && !enabled.paused);
        }

        #[test]
        fn a_projects_factory_reads_enabled_only_when_on_and_not_paused() {
            let on = ProjectFactory {
                on: true,
                ..ProjectFactory::default()
            };
            assert!(on.enabled());
            assert!(
                !ProjectFactory {
                    paused: true,
                    ..on.clone()
                }
                .enabled()
            );
            assert!(!ProjectFactory::default().enabled());
        }
    }

    #[test]
    fn a_held_up_run_from_an_older_peer_is_not_retryable() {
        let mut json = serde_json::to_value(status()).unwrap();
        assert_eq!(json["held_up"][0]["retryable"], true);
        for held in json["held_up"].as_array_mut().unwrap() {
            held.as_object_mut().unwrap().remove("retryable");
        }
        let read: FactoryStatus = serde_json::from_value(json).unwrap();
        assert_eq!(read.held_up.len(), 2);
        assert!(read.held_up.iter().all(|held| !held.retryable));
    }

    #[test]
    fn a_held_up_run_from_an_older_peer_has_no_approval() {
        let mut json = serde_json::to_value(status()).unwrap();
        assert_eq!(json["held_up"][0]["approved_at"], "2026-11-20T10:00:00Z");
        for held in json["held_up"].as_array_mut().unwrap() {
            held.as_object_mut().unwrap().remove("approved_at");
        }
        let read: FactoryStatus = serde_json::from_value(json).unwrap();
        assert_eq!(read.held_up.len(), 2);
        assert!(read.held_up.iter().all(|held| held.approved_at.is_none()));
    }
    #[test]
    fn a_workspace_role_is_written_as_its_text_and_read_back() {
        let roles = [
            (WorkspaceRole::Build, "build"),
            (WorkspaceRole::Gate(1), "g1"),
            (WorkspaceRole::Resume(2), "r2"),
            (WorkspaceRole::Feedback(10), "f10"),
        ];
        for (role, text) in roles {
            assert_eq!(role.to_string(), text);
            assert_eq!(text.parse::<WorkspaceRole>(), Ok(role));
            assert_eq!(serde_json::to_value(role).unwrap(), text);
            assert_round_trip(&role);
        }
        for text in [
            "", "Build", "g", "g01", "g-1", "x1", "gate1", "build1", "r 1", "f1x",
        ] {
            assert!(text.parse::<WorkspaceRole>().is_err(), "{text}");
            parse_error::<WorkspaceRole>(&format!("\"{text}\""));
        }
    }

    #[test]
    fn a_host_run_names_its_kind_and_is_written_with_it() {
        let host = host_run();
        assert_eq!(host.body.kind(), HostKind::Vims);
        let json = serde_json::to_value(&host).unwrap();
        assert_eq!(json["kind"], "vims", "{json}");
        assert_eq!(json["run"], "trilogy-care__tc-supplier-portal-v2__1680__2");
        assert_eq!(json["generation"], 4);
        assert_eq!(json["workspaces"][0]["role"], "build", "{json}");
        assert_eq!(json["workspaces"][1]["role"], "g2", "{json}");
        assert_eq!(json["workspaces"][0]["attempts"]["provision:1"], 3);
        let gate = json["workspaces"][1].as_object().unwrap();
        assert!(!gate.contains_key("vims_id"), "{json}");
        assert!(!gate.contains_key("session"), "{json}");
    }

    #[test]
    fn a_vims_workspace_keeps_the_vcpu_of_its_machine_and_reads_an_older_record_without_it() {
        let mut held = host_run();
        let HostRunBody::Vims(vims) = &mut held.body;
        vims.workspaces[0].vcpu = Some(4);
        let json = serde_json::to_value(&held).unwrap();
        assert_eq!(json["workspaces"][0]["vcpu"], 4, "{json}");
        assert_eq!(serde_json::from_value::<HostRun>(json).unwrap(), held);
        let plain = serde_json::to_value(host_run()).unwrap();
        let older = plain["workspaces"][0].as_object().unwrap();
        assert!(!older.contains_key("vcpu"), "{plain}");
        let read = serde_json::from_value::<HostRun>(plain).unwrap();
        let HostRunBody::Vims(vims) = &read.body;
        assert_eq!(vims.workspaces[0].vcpu, None);
    }

    #[test]
    fn a_vims_host_run_reads_from_its_wire_form() {
        let machine = "67e55044-10b1-426f-9247-bb680e5fe0c8";
        let json = format!(
            r#"{{"kind":"host_run","owner":"{machine}","version":9,"body":{{"run":"rawphp__softfac__8__1","generation":2,"kind":"vims","workspaces":[{{"role":"f3","source":"tpl@sha256:cc","commit":"abc","setup":["make"],"attempts":{{"create":1,"turn:2":2}},"vims_id":"wsp_9","session":"s-1"}},{{"role":"build","source":"tpl@sha256:cc","commit":"def"}}]}}}}"#
        );
        let read: FactoryRecord = serde_json::from_str(&json).expect(&json);
        assert_eq!(
            read,
            FactoryRecord {
                owner: MachineId(machine.parse().unwrap()),
                version: 9,
                body: FactoryBody::HostRun(HostRun {
                    run: new_run("rawphp/softfac", 8, 1),
                    generation: 2,
                    body: HostRunBody::Vims(VimsRun {
                        workspaces: vec![
                            VimsWorkspace {
                                role: WorkspaceRole::Feedback(3),
                                source: "tpl@sha256:cc".into(),
                                commit: "abc".into(),
                                setup: vec!["make".into()],
                                attempts: [("create".to_owned(), 1), ("turn:2".to_owned(), 2)]
                                    .into(),
                                vims_id: Some("wsp_9".into()),
                                session: Some("s-1".into()),
                                model: None,
                                effort: None,
                                launch: None,
                                sleep_starts: BTreeSet::new(),
                                gate_source: None,
                                provisions: None,
                                gate_path: None,
                                grant_connection: None,
                                rederived: false,
                                vcpu: None,
                            },
                            VimsWorkspace {
                                role: WorkspaceRole::Build,
                                source: "tpl@sha256:cc".into(),
                                commit: "def".into(),
                                setup: vec![],
                                attempts: BTreeMap::new(),
                                vims_id: None,
                                session: None,
                                model: None,
                                effort: None,
                                launch: None,
                                sleep_starts: BTreeSet::new(),
                                gate_source: None,
                                provisions: None,
                                gate_path: None,
                                grant_connection: None,
                                rederived: false,
                                vcpu: None,
                            },
                        ],
                        excused: Vec::new(),
                        turn_mode: TurnMode::Headless,
                        placed_by: None,
                    }),
                }),
            }
        );
        let unknown = json.replace(r#""kind":"vims""#, r#""kind":"kubernetes""#);
        parse_error::<FactoryRecord>(&unknown);
    }

    #[test]
    fn each_factory_record_needs_the_protocol_that_first_carries_it() {
        use crate::messages::{HOST_SESSIONS_SINCE, HOSTS_SINCE, MIN_PROTOCOL};
        for record in records() {
            let needs = match record.body {
                FactoryBody::HostRun(_) => HOSTS_SINCE,
                FactoryBody::HostSession(_) | FactoryBody::ManualWorkspace(_) => {
                    HOST_SESSIONS_SINCE
                }
                FactoryBody::Account(_) => crate::messages::ACCOUNTS_SINCE,
                FactoryBody::Director(_) => crate::messages::DIRECTOR_SINCE,
                FactoryBody::ResumeAsk(_) => crate::messages::FACTORY_RESUME_SINCE,
                FactoryBody::ScheduleEvent(_) | FactoryBody::AwayPost(_) => {
                    crate::messages::AWAY_SINCE
                }
                FactoryBody::CouncilSettle(_) => crate::messages::COUNCIL_SETTLE_SINCE,
                FactoryBody::Queue(_) => crate::messages::QUEUE_RECORD_SINCE,
                FactoryBody::RunAnswer(_) => crate::messages::RUN_ANSWER_SINCE,
                _ => MIN_PROTOCOL,
            };
            assert_eq!(record.body.since(), needs, "{}", record.body.kind());
        }
    }

    #[test]
    fn a_fleet_run_is_written_without_a_host_and_a_status_without_workspaces_to_remove() {
        let json = serde_json::to_value(status()).unwrap();
        let run = json["runs"][0].as_object().unwrap();
        assert!(!run.contains_key("host"), "{json}");
        assert!(json.get("to_remove").is_none(), "{json}");
        let read: FactoryStatus = serde_json::from_value(json).unwrap();
        assert_eq!(read.runs[0].host, None);
        assert!(read.to_remove.is_empty());
    }

    #[test]
    fn a_vims_run_is_written_with_its_host_and_the_workspaces_to_remove() {
        let json = serde_json::to_value(vims_status()).unwrap();
        let host = &json["runs"][0]["host"];
        assert_eq!(host["kind"], "vims", "{json}");
        assert_eq!(host["workspace"], "foundry-129-build");
        assert_eq!(host["unreachable"], true);
        assert_eq!(host["waits_on"], "Vims's quota: 8 of 8 vCPU in use");
        assert_eq!(json["to_remove"][0]["kind"], "vims", "{json}");
        assert_eq!(json["to_remove"][0]["name"], "foundry-99-g1");
        assert_eq!(
            json["to_remove"][0]["run"],
            "original-solutions__foundry__99__1"
        );
        assert_eq!(
            json["to_remove"][0]["waits_on"],
            "Vims cannot be reached, so it may still be running"
        );
        let mut status = vims_status();
        status.runs[0].host.as_mut().unwrap().waits_on = None;
        status.to_remove[0].waits_on = None;
        let json = serde_json::to_value(&status).unwrap();
        assert!(json["runs"][0]["host"].get("waits_on").is_none(), "{json}");
        assert!(json["to_remove"][0].get("waits_on").is_none(), "{json}");
        assert_round_trip(&status);
    }

    #[test]
    fn todays_live_run_and_factory_status_read_a_status_with_hosts() {
        let status = vims_status();
        let json = serde_json::to_string(&status).unwrap();
        let read: v7::FactoryStatus = serde_json::from_str(&json).expect(&json);
        assert_eq!(read.project, status.project);
        assert_eq!(read.runs.len(), 1);
        let (old, new) = (&read.runs[0], &status.runs[0]);
        assert_eq!(old.run, new.run);
        assert_eq!(old.machine, new.machine);
        assert_eq!(old.workspaces, new.workspaces);
        assert_eq!(old.sessions, new.sessions);
        assert_eq!(read.held_up.len(), status.held_up.len());
        for (old, new) in read.held_up.iter().zip(&status.held_up) {
            assert_eq!(old.run, new.run);
            assert!(
                matches!(
                    (&old.kind, new.kind),
                    (v7::HeldUpKind::Stuck, HeldUpKind::Stuck)
                        | (v7::HeldUpKind::NeedsInfo, HeldUpKind::NeedsInfo)
                ),
                "{old:?}"
            );
            assert_eq!(old.reason, new.reason);
            assert_eq!(old.workspaces, new.workspaces);
            assert_eq!(old.pr_url, new.pr_url);
            assert_eq!(old.sessions, new.session.into_iter().collect::<Vec<_>>());
            assert_eq!(old.retryable, new.retryable);
            assert_eq!(old.approved_at, new.approved_at);
        }
        assert_eq!(read.finished.len(), status.finished.len());
        for (old, new) in read.finished.iter().zip(&status.finished) {
            assert_eq!(old.run, new.run);
            assert_eq!(old.title, new.title);
            assert!(
                matches!(
                    (&old.outcome, new.outcome),
                    (v7::RunOutcome::PrOpen, RunOutcome::PrOpen)
                        | (v7::RunOutcome::Stuck, RunOutcome::Stuck)
                        | (v7::RunOutcome::NeedsInfo, RunOutcome::NeedsInfo)
                ),
                "{old:?}"
            );
            assert!(
                matches!(
                    (&old.pr_end, new.pr_end),
                    (None, None)
                        | (Some(v7::PrEnd::Merged), Some(PrEnd::Merged))
                        | (Some(v7::PrEnd::Closed), Some(PrEnd::Closed))
                ),
                "{old:?}"
            );
            assert_eq!(old.pr_url, new.pr_url);
        }
        let record = FactoryRecord {
            owner: MachineId::random(),
            version: 3,
            body: FactoryBody::Status(status),
        };
        let json = serde_json::to_value(&record).unwrap();
        serde_json::from_value::<v7::FactoryStatus>(json["body"].clone()).unwrap();
    }

    #[test]
    fn a_status_not_holding_with_a_held_session_reads_with_the_v7_reader() {
        let session = SessionId::random();
        let machine = MachineId::random();
        for not_holding in [
            NotHolding::NoToken {
                login: "tomkaczocha".into(),
            },
            NotHolding::HeldBy {
                machine,
                generation: 7,
            },
        ] {
            let mut status = status();
            status.holds = false;
            status.not_holding = Some(not_holding.clone());
            status.held_up[0].session = Some(session);
            let json = serde_json::to_string(&status).unwrap();
            let read: v7::FactoryStatus = serde_json::from_str(&json).expect(&json);
            assert_eq!(read.held_up[0].sessions, vec![session]);
            assert!(read.held_up[1].sessions.is_empty());
            match (read.not_holding, not_holding) {
                (
                    Some(v7::NotHolding::NoToken { login: old }),
                    NotHolding::NoToken { login: new },
                ) => assert_eq!(old, new),
                (
                    Some(v7::NotHolding::HeldBy {
                        machine: old_machine,
                        generation: old_generation,
                    }),
                    NotHolding::HeldBy {
                        machine: new_machine,
                        generation: new_generation,
                    },
                ) => {
                    assert_eq!(old_machine, new_machine);
                    assert_eq!(old_generation, new_generation);
                }
                (read, written) => panic!("read {read:?} for {written:?}"),
            }
        }
    }

    mod the_director_up_next_line {
        use super::*;

        fn waiting(director: Option<WaitingDirector>) -> Waiting {
            Waiting {
                issue: 131,
                title: "feat: the clock".into(),
                reason: "no room".into(),
                run: None,
                high_priority: false,
                postponed: false,
                blocked_by: vec![],
                blockers_read: false,
                director,
            }
        }

        #[test]
        fn an_answered_and_a_retried_waiting_round_trip_with_their_words() {
            for (director, word) in [
                (WaitingDirector::Answered, "answered"),
                (WaitingDirector::Retried, "retried"),
            ] {
                let waiting = waiting(Some(director));
                assert_round_trip(&waiting);
                let json = serde_json::to_value(&waiting).unwrap();
                assert_eq!(json["director"], word, "{json}");
            }
        }

        #[test]
        fn a_waiting_the_director_did_not_touch_writes_no_director_key() {
            let json = serde_json::to_value(waiting(None)).unwrap();
            assert!(json.get("director").is_none(), "{json}");
        }

        #[test]
        fn a_waiting_from_an_older_build_reads_no_director() {
            let read: Waiting = serde_json::from_str(
                r#"{"issue":131,"title":"feat: the clock","reason":"no room","run":null}"#,
            )
            .unwrap();
            assert_eq!(read.director, None);
        }

        #[test]
        fn a_director_word_from_a_later_build_reads_as_unknown() {
            let read: Waiting = serde_json::from_str(
                r#"{"issue":131,"title":"t","reason":"r","run":null,"director":"edited"}"#,
            )
            .unwrap();
            assert_eq!(read.director, Some(WaitingDirector::Unknown));
        }
    }

    mod waiting_postponed {
        use super::*;

        fn waiting(postponed: bool) -> Waiting {
            Waiting {
                issue: 131,
                title: "feat: the clock".into(),
                reason: "labelled postponed, so it is not claimed".into(),
                run: None,
                high_priority: false,
                postponed,
                blocked_by: vec![],
                blockers_read: false,
                director: None,
            }
        }

        #[test]
        fn a_postponed_waiting_round_trips_with_its_key() {
            let waiting = waiting(true);
            assert_round_trip(&waiting);
            let json = serde_json::to_value(&waiting).unwrap();
            assert_eq!(json["postponed"], true, "{json}");
        }

        #[test]
        fn a_waiting_that_is_not_postponed_writes_no_postponed_key() {
            let json = serde_json::to_value(waiting(false)).unwrap();
            assert!(json.get("postponed").is_none(), "{json}");
        }

        #[test]
        fn a_waiting_with_no_postponed_key_reads_as_not_postponed() {
            let read: Waiting = serde_json::from_str(
                r#"{"issue":131,"title":"t","reason":"r","run":null,"high_priority":true}"#,
            )
            .unwrap();
            assert!(!read.postponed);
            assert!(read.high_priority);
        }
    }

    mod v7 {
        #![allow(dead_code)]

        use serde::Deserialize;

        use crate::factory::RunId;
        use crate::ids::{MachineId, ProjectId, SessionId, WorkspaceId};

        #[derive(Debug, Deserialize)]
        pub struct FactoryStatus {
            pub project: ProjectId,
            pub pass: u64,
            pub holds: bool,
            pub generation: u64,
            pub not_holding: Option<NotHolding>,
            pub idle: Option<String>,
            pub owner_ignored: bool,
            pub ready: Vec<Waiting>,
            pub feedback_waiting: Vec<Waiting>,
            pub runs: Vec<LiveRun>,
            pub held_up: Vec<HeldUp>,
            pub gate_infra: Vec<RunId>,
            pub finished: Vec<FinishedRun>,
            pub foreign: Vec<ForeignClaim>,
        }

        #[derive(Debug, Deserialize)]
        pub struct LiveRun {
            pub run: RunId,
            pub title: String,
            pub step: String,
            pub machine: MachineId,
            pub gate_retries_used: u32,
            pub minutes_used: u64,
            pub workspaces: Vec<WorkspaceId>,
            pub sessions: Vec<SessionId>,
        }

        #[derive(Debug, Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        pub enum NotHolding {
            NoToken { login: String },
            HeldBy { machine: MachineId, generation: u64 },
        }

        #[derive(Debug, Deserialize)]
        pub struct Waiting {
            pub issue: u64,
            pub title: String,
            pub reason: String,
            #[serde(default)]
            pub run: Option<RunId>,
        }

        #[derive(Debug, Deserialize)]
        pub struct HeldUp {
            pub run: RunId,
            pub kind: HeldUpKind,
            pub reason: String,
            #[serde(default)]
            pub workspaces: Vec<WorkspaceId>,
            #[serde(default)]
            pub pr_url: Option<String>,
            #[serde(default)]
            pub sessions: Vec<SessionId>,
            #[serde(default)]
            pub retryable: bool,
            #[serde(default)]
            pub approved_at: Option<String>,
        }

        #[derive(Debug, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum HeldUpKind {
            Stuck,
            NeedsInfo,
        }

        #[derive(Debug, Deserialize)]
        pub struct FinishedRun {
            pub run: RunId,
            pub title: String,
            pub outcome: RunOutcome,
            pub pr_end: Option<PrEnd>,
            pub pr_url: Option<String>,
        }

        #[derive(Debug, Deserialize)]
        #[serde(rename_all = "kebab-case")]
        pub enum RunOutcome {
            PrOpen,
            Stuck,
            NeedsInfo,
        }

        #[derive(Debug, Deserialize)]
        #[serde(rename_all = "kebab-case")]
        pub enum PrEnd {
            Merged,
            Closed,
        }

        #[derive(Debug, Deserialize)]
        pub struct ForeignClaim {
            pub issue: u64,
            pub title: String,
            pub state: String,
        }
    }
    mod run_activity {
        use super::*;

        const TODAYS_RUN: &str = r#"{"run":"original-solutions__foundry__129__1","title":"feat: the shared types","step":"building","machine":"2adbf5e7-c151-48fb-a4c4-476578179f16","gate_retries_used":1,"minutes_used":42,"workspaces":[],"sessions":[],"holds_slot":true,"holds_gate":false,"relaunching":false,"claimed_at":1000}"#;

        #[test]
        fn an_activity_is_written_in_snake_case_and_one_a_later_build_names_reads_as_unknown() {
            for (activity, text) in [
                (RunActivity::SettingUp, "setting_up"),
                (RunActivity::Building, "building"),
                (RunActivity::GateRunning, "gate_running"),
                (RunActivity::GateSlot, "gate_slot"),
                (RunActivity::GateSession, "gate_session"),
                (RunActivity::Checks, "checks"),
                (RunActivity::Reviewing, "reviewing"),
                (RunActivity::SendingBack, "sending_back"),
                (RunActivity::Ruling, "ruling"),
                (RunActivity::Finishing, "finishing"),
                (RunActivity::BackingOff, "backing_off"),
                (RunActivity::Archiving, "archiving"),
                (RunActivity::WaitingOnMachine, "waiting_on_machine"),
                (RunActivity::WaitingForTurn, "waiting_for_turn"),
                (
                    RunActivity::WaitingForDirectorToken,
                    "waiting_for_director_token",
                ),
                (RunActivity::Unknown, "unknown"),
            ] {
                assert_eq!(serde_json::to_value(activity).unwrap(), text);
                assert_eq!(
                    serde_json::from_value::<RunActivity>(text.into()).unwrap(),
                    activity
                );
            }
            assert_eq!(
                serde_json::from_value::<RunActivity>("merging".into()).unwrap(),
                RunActivity::Unknown
            );
        }

        #[test]
        fn a_live_run_with_its_activity_set_round_trips() {
            let run = LiveRun {
                activity: Some(RunActivity::Checks),
                activity_since: Some(5_000),
                ..status().runs[0].clone()
            };
            assert_round_trip(&run);
            let json = serde_json::to_value(&run).unwrap();
            assert_eq!(json["activity"], "checks", "{json}");
            assert_eq!(json["activity_since"], 5_000, "{json}");
        }

        #[test]
        fn a_live_run_written_before_the_activity_reads_it_as_none() {
            let read: LiveRun = serde_json::from_str(TODAYS_RUN).unwrap();
            assert_eq!((read.activity, read.activity_since), (None, None));
            assert_eq!(read.claimed_at, Some(1_000));
        }

        #[test]
        fn a_live_run_with_no_activity_writes_neither_key() {
            let run = LiveRun {
                activity: None,
                activity_since: None,
                ..status().runs[0].clone()
            };
            let json = serde_json::to_value(&run).unwrap();
            let fields = json.as_object().unwrap();
            assert!(!fields.contains_key("activity"), "{json}");
            assert!(!fields.contains_key("activity_since"), "{json}");
        }
    }

    mod arbiter_ruling {
        use super::*;

        #[test]
        fn a_live_run_without_a_ruling_parses_and_does_not_write_it() {
            let read: LiveRun = serde_json::from_str(TODAYS_RUN_RULING).unwrap();
            assert_eq!(read.ruling, None);
            let json = serde_json::to_value(&read).unwrap();
            assert!(!json.as_object().unwrap().contains_key("ruling"), "{json}");
        }

        const TODAYS_RUN_RULING: &str = r#"{"run":"original-solutions__foundry__129__1","title":"feat: the shared types","step":"building","machine":"2adbf5e7-c151-48fb-a4c4-476578179f16","gate_retries_used":1,"minutes_used":42,"workspaces":[],"sessions":[],"holds_slot":true,"holds_gate":false,"relaunching":false,"claimed_at":1000}"#;

        #[test]
        fn a_ruling_skips_its_empty_findings_and_absent_login_and_comment() {
            let ruling = RunRuling {
                k: 1,
                ids: vec!["f1".into()],
                machine: "forge".into(),
                workspace: "fac/7-1-a1".into(),
                login: None,
                findings: Vec::new(),
                comment: None,
                could_not_rule: false,
            };
            let json = serde_json::to_value(&ruling).unwrap();
            let fields = json.as_object().unwrap();
            for key in ["login", "findings", "comment", "could_not_rule"] {
                assert!(!fields.contains_key(key), "{key} in {json}");
            }
            let read: RunRuling = serde_json::from_value(json).unwrap();
            assert_eq!(read, ruling);
        }

        #[test]
        fn a_live_run_with_a_ruling_round_trips() {
            let ruling = RunRuling {
                k: 2,
                ids: vec!["f1".into()],
                machine: "forge".into(),
                workspace: "fac/7-1-a2".into(),
                login: Some("arb".into()),
                findings: vec![RunRulingFinding {
                    id: "f1".into(),
                    ruling: "wrong".into(),
                    reason: "because".into(),
                }],
                comment: Some("https://example.test/c".into()),
                could_not_rule: false,
            };
            let run = LiveRun {
                ruling: Some(ruling),
                ..status().runs[0].clone()
            };
            assert_round_trip(&run);
            let json = serde_json::to_value(&run).unwrap();
            assert_eq!(json["ruling"]["findings"][0]["ruling"], "wrong", "{json}");
        }

        #[test]
        fn a_ruling_that_could_not_rule_is_written_so_and_round_trips() {
            let ruling = RunRuling {
                k: 1,
                ids: vec!["f1".into()],
                machine: "forge".into(),
                workspace: "fac/7-1-a1".into(),
                login: None,
                findings: Vec::new(),
                comment: None,
                could_not_rule: true,
            };
            let json = serde_json::to_value(&ruling).unwrap();
            assert_eq!(json["could_not_rule"], true, "{json}");
            let read: RunRuling = serde_json::from_value(json).unwrap();
            assert_eq!(read, ruling);
        }

        #[test]
        fn a_decision_is_carried_by_a_live_and_a_held_run_and_absent_from_a_record_without_one() {
            let decision = RunDecision {
                pr_url: "https://github.com/o/r/pull/12".into(),
                questions: Vec::new(),
                decided: Vec::new(),
            };
            let live = LiveRun {
                decision: Some(decision.clone()),
                ..status().runs[0].clone()
            };
            let held = HeldUp {
                decision: Some(decision.clone()),
                ..status().held_up[0].clone()
            };
            assert_round_trip(&live);
            assert_round_trip(&held);
            let json = serde_json::to_value(&held).unwrap();
            assert!(json["decision"].get("decided").is_none(), "{json}");
            let mut before = serde_json::to_value(&live).unwrap();
            before.as_object_mut().unwrap().remove("decision");
            let read: LiveRun = serde_json::from_value(before.clone()).unwrap();
            assert_eq!(read.decision, None);
            assert_eq!(serde_json::to_value(&read).unwrap(), before);
        }

        #[test]
        fn a_question_round_trips_with_and_without_its_answer() {
            let question = |answer| RunQuestion {
                id: "f1".into(),
                question: "Should an empty name be kept?".into(),
                choices: vec![RunChoice {
                    kind: "settle".into(),
                    text: "Keep it.".into(),
                }],
                answer,
            };
            let open = serde_json::to_value(question(None)).unwrap();
            assert!(!open.as_object().unwrap().contains_key("answer"), "{open}");
            assert_round_trip(&question(None));
            assert_round_trip(&question(Some(RunAnswer {
                kind: "fix".into(),
                text: "Refuse it.".into(),
                by: "tom".into(),
            })));
        }
    }

    mod vims_power {
        use super::*;

        #[test]
        fn power_is_written_in_lower_case_and_a_power_a_later_build_names_reads_as_unknown() {
            for (power, text) in [
                (Power::Running, "running"),
                (Power::Paused, "paused"),
                (Power::Asleep, "asleep"),
                (Power::Stopped, "stopped"),
                (Power::Unknown, "unknown"),
            ] {
                assert_eq!(serde_json::to_value(power).unwrap(), text);
                assert_eq!(serde_json::from_value::<Power>(text.into()).unwrap(), power);
            }
            assert_eq!(
                serde_json::from_value::<Power>("hibernating".into()).unwrap(),
                Power::Unknown
            );
            assert_eq!(Power::default(), Power::Unknown);
        }

        #[test]
        fn a_vims_run_is_written_with_its_power_and_workspaces_and_each_to_remove_with_its_place() {
            let status = vims_status();
            let json = serde_json::to_value(&status).unwrap();
            let host = &json["runs"][0]["host"];
            assert_eq!(host["power"], "asleep", "{json}");
            assert_eq!(host["workspaces"][0]["name"], "foundry-129-build");
            assert_eq!(host["workspaces"][0]["role"], "build");
            assert_eq!(host["workspaces"][0]["vcpu"], 4);
            assert_eq!(host["workspaces"][0]["power"], "asleep");
            assert_eq!(host["workspaces"][0]["created"], "2026-12-03T00:17:53.699Z");
            let on_host = &json["to_remove"][0]["on_host"];
            assert_eq!(on_host["role"], "g1", "{json}");
            assert_eq!(on_host["power"], "stopped");
            assert!(on_host.get("created").is_none(), "{json}");
            assert_round_trip(&status);
            assert_round_trip(&status.runs[0]);
            assert_round_trip(&status.to_remove[0]);
        }

        #[test]
        fn a_run_on_a_host_with_no_power_or_workspaces_is_written_without_them() {
            let mut status = vims_status();
            let host = status.runs[0].host.as_mut().unwrap();
            host.power = None;
            host.workspaces.clear();
            status.to_remove[0].on_host = None;
            let json = serde_json::to_value(&status).unwrap();
            let host = json["runs"][0]["host"].as_object().unwrap();
            assert!(!host.contains_key("power"), "{json}");
            assert!(!host.contains_key("workspaces"), "{json}");
            assert!(json["to_remove"][0].get("on_host").is_none(), "{json}");
        }

        #[test]
        fn a_live_run_without_power_or_workspaces_parses_now() {
            let mut json = serde_json::to_value(vims_status()).unwrap();
            let host = json["runs"][0]["host"].as_object_mut().unwrap();
            host.remove("power");
            host.remove("workspaces");
            json["to_remove"][0]
                .as_object_mut()
                .unwrap()
                .remove("on_host");
            let read: FactoryStatus = serde_json::from_value(json).unwrap();
            let host = read.runs[0].host.as_ref().unwrap();
            assert_eq!(host.power, None);
            assert!(host.workspaces.is_empty());
            assert_eq!(host.workspace, "foundry-129-build");
            assert_eq!(read.to_remove[0].on_host, None);
            assert_eq!(read.to_remove[0].name, "foundry-99-g1");
        }

        #[test]
        fn a_live_run_with_power_and_workspaces_parses_with_the_reader_as_it_stood_before_them() {
            let status = vims_status();
            let json = serde_json::to_string(&status).unwrap();
            let read: before::FactoryStatus = serde_json::from_str(&json).expect(&json);
            let host = read.runs[0].host.as_ref().unwrap();
            assert_eq!(host.kind, before::HostKind::Vims);
            assert_eq!(host.workspace, "foundry-129-build");
            assert!(host.unreachable);
            assert_eq!(
                host.waits_on.as_deref(),
                Some("Vims's quota: 8 of 8 vCPU in use")
            );
            assert_eq!(read.to_remove[0].name, "foundry-99-g1");
            assert_eq!(read.to_remove[0].run, status.to_remove[0].run);
            let run = serde_json::to_string(&status.runs[0]).unwrap();
            serde_json::from_str::<before::LiveRun>(&run).expect(&run);
        }

        mod before {
            #![allow(dead_code)]

            use serde::Deserialize;

            use crate::factory::RunId;
            use crate::ids::{MachineId, SessionId, WorkspaceId};

            #[derive(Debug, Deserialize, PartialEq)]
            pub enum HostKind {
                #[serde(rename = "vims")]
                Vims,
            }

            #[derive(Debug, Deserialize)]
            pub struct FactoryStatus {
                pub runs: Vec<LiveRun>,
                #[serde(default)]
                pub to_remove: Vec<HostWorkspace>,
            }

            #[derive(Debug, Deserialize)]
            pub struct LiveRun {
                pub run: RunId,
                pub title: String,
                pub step: String,
                pub machine: MachineId,
                pub gate_retries_used: u32,
                pub minutes_used: u64,
                pub workspaces: Vec<WorkspaceId>,
                pub sessions: Vec<SessionId>,
                #[serde(default)]
                pub host: Option<RunOnHost>,
            }

            #[derive(Debug, Deserialize)]
            pub struct RunOnHost {
                pub kind: HostKind,
                pub workspace: String,
                pub unreachable: bool,
                #[serde(default)]
                pub waits_on: Option<String>,
            }

            #[derive(Debug, Deserialize)]
            pub struct HostWorkspace {
                pub kind: HostKind,
                pub run: RunId,
                pub name: String,
                #[serde(default)]
                pub waits_on: Option<String>,
            }
        }
    }

    mod relay_turns {
        use super::*;

        #[test]
        fn relay_is_off_when_left_out_and_not_written_while_off() {
            let read: VimsSettings =
                serde_json::from_str(r#"{"login":"l","vcpu_limit":4}"#).unwrap();
            assert!(!read.relay);
            let json = serde_json::to_value(&read).unwrap();
            assert_eq!(json, serde_json::json!({"login": "l", "vcpu_limit": 4}));
            assert!(!VimsSettings::default().relay);
        }

        #[test]
        fn a_copy_that_still_holds_owners_parses_and_keeps_its_other_fields() {
            let read: VimsSettings = serde_json::from_str(
                r#"{"owners":["Trilogy-Care"],"login":"tomkaczocha","vcpu_limit":8}"#,
            )
            .unwrap();
            assert_eq!(read.login, "tomkaczocha");
            assert_eq!(read.vcpu_limit, 8);
            assert!(!read.relay);
            let relayed: VimsSettings =
                serde_json::from_str(r#"{"owners":["a"],"login":"l","vcpu_limit":4,"relay":true}"#)
                    .unwrap();
            assert!(relayed.relay);
            assert_eq!(relayed.vcpu_limit, 4);
            assert_eq!(relayed.login, "l");
            assert!(
                !serde_json::to_value(&relayed)
                    .unwrap()
                    .as_object()
                    .unwrap()
                    .contains_key("owners")
            );
        }

        #[test]
        fn relay_on_is_written_and_read_back() {
            let on = HostSettings::Vims(VimsSettings {
                relay: true,
                ..VimsSettings::default()
            });
            let json = serde_json::to_value(&on).unwrap();
            assert_eq!(json["relay"], true, "{json}");
            assert_eq!(serde_json::from_value::<HostSettings>(json).unwrap(), on);
        }

        #[test]
        fn a_vims_run_left_without_a_turn_mode_is_headless_and_headless_is_not_written() {
            let read: VimsRun = serde_json::from_str(r#"{"workspaces":[]}"#).unwrap();
            assert_eq!(read.turn_mode, TurnMode::Headless);
            assert_eq!(TurnMode::default(), TurnMode::Headless);
            let json = serde_json::to_value(&read).unwrap();
            assert_eq!(json, serde_json::json!({"workspaces": []}));
        }

        #[test]
        fn a_vims_run_written_before_placed_by_reads_as_none_and_none_is_not_written() {
            let read: VimsRun = serde_json::from_str(r#"{"workspaces":[]}"#).unwrap();
            assert_eq!(read.placed_by, None);
            let json = serde_json::to_value(&read).unwrap();
            assert!(json.get("placed_by").is_none(), "{json}");
        }

        #[test]
        fn a_vims_run_placed_by_a_machine_reads_back_with_it() {
            let run = VimsRun {
                placed_by: Some(MachineId::random()),
                ..VimsRun::default()
            };
            let json = serde_json::to_value(&run).unwrap();
            assert!(json.get("placed_by").is_some(), "{json}");
            assert_eq!(serde_json::from_value::<VimsRun>(json).unwrap(), run);
        }

        #[test]
        fn a_relay_run_is_written_with_its_turn_mode_and_read_back() {
            let host = HostRun {
                run: new_run("original-solutions/foundry", 798, 2),
                generation: 4,
                body: HostRunBody::Vims(VimsRun {
                    turn_mode: TurnMode::Relay,
                    ..VimsRun::default()
                }),
            };
            let json = serde_json::to_value(&host).unwrap();
            assert_eq!(json["turn_mode"], "relay", "{json}");
            assert_eq!(serde_json::from_value::<HostRun>(json).unwrap(), host);
        }

        #[test]
        fn a_turn_mode_from_a_later_build_reads_as_relay_and_holds_the_floor() {
            let read: VimsRun =
                serde_json::from_str(r#"{"workspaces":[],"turn_mode":"later"}"#).unwrap();
            assert_eq!(read.turn_mode, TurnMode::Relay);
            assert!(!read.turn_mode.is_headless());
        }

        #[test]
        fn a_turn_mode_is_named_by_its_word() {
            assert_eq!(TurnMode::Relay.as_str(), "relay");
            assert_eq!(TurnMode::Relay.to_string(), "relay");
            assert_eq!(TurnMode::Headless.to_string(), "headless");
            assert!(TurnMode::Headless.is_headless());
            assert!(!TurnMode::Relay.is_headless());
        }
    }

    pub(crate) mod host_sessions {
        use super::*;
        use crate::messages::HOST_SESSIONS_SINCE;
        use crate::state::SessionState;

        pub(crate) fn host_session(owner: MachineId) -> HostSession {
            HostSession {
                session: SessionId::random(),
                generation: 3,
                owner,
                workspace: WorkspaceId::random(),
                project: ProjectId::random(),
                task: SessionTask::Factory {
                    run: new_run("original-solutions/foundry", 784, 1),
                },
                state: SessionState::Working,
                since: Some(1_796_000_000_123),
                offset: 4096,
                prompts: 6,
                steps: SessionSteps {
                    launch: 2,
                    capture: 1,
                    kill: 0,
                    wake: 4,
                },
                sent: Some(5),
                acted: Some(4),
                keyboard: Keyboard::HandingBack { target: 5 },
                open: Some(OpenMessage { n: 5, ended: false }),
                power: Power::Running,
                pane: Some(1_796_000_000),
                stop_pending: true,
                prompt_unconfirmed: true,
                fresh_resume: true,
                failure: Some("tmux: no server running on /tmp/tmux-0/default".into()),
                attempts: BTreeMap::from([("launch:1".into(), 3), ("wake:2".into(), 2)]),
            }
        }

        pub(crate) fn manual_workspace(owner: MachineId) -> ManualWorkspace {
            ManualWorkspace {
                workspace: WorkspaceId::random(),
                owner,
                vims_id: Some("wsp_01JEXAMPLE".into()),
                name: "foundry-manual-ab12".into(),
                project: ProjectId::random(),
                branch: "tom/relay-check".into(),
                source: "tpl_foundry@sha256:aa".into(),
                vcpu: Some(4),
                power: Power::Asleep,
                created: Some("2026-12-04T05:00:00.000Z".into()),
                setup_failed: true,
                removal_asked: true,
                removed: true,
            }
        }

        pub(crate) fn bare_session(owner: MachineId) -> HostSession {
            HostSession {
                task: SessionTask::Manual,
                since: None,
                state: SessionState::Starting,
                offset: 0,
                prompts: 0,
                steps: SessionSteps::default(),
                sent: None,
                acted: None,
                keyboard: Keyboard::Factory,
                open: None,
                power: Power::Unknown,
                pane: None,
                stop_pending: false,
                prompt_unconfirmed: false,
                fresh_resume: false,
                failure: None,
                attempts: BTreeMap::new(),
                ..host_session(owner)
            }
        }

        pub(crate) fn bare_workspace(owner: MachineId) -> ManualWorkspace {
            ManualWorkspace {
                vims_id: None,
                vcpu: None,
                power: Power::Unknown,
                created: None,
                setup_failed: false,
                removal_asked: false,
                removed: false,
                ..manual_workspace(owner)
            }
        }

        fn record(owner: MachineId, version: u64, body: FactoryBody) -> FactoryRecord {
            FactoryRecord {
                owner,
                version,
                body,
            }
        }

        #[test]
        fn a_host_session_round_trips_with_every_field_and_with_none_of_its_optional_ones() {
            let owner = MachineId::random();
            assert_round_trip(&host_session(owner));
            assert_round_trip(&bare_session(owner));
            assert_round_trip(&record(
                owner,
                1,
                FactoryBody::HostSession(host_session(owner)),
            ));
        }

        #[test]
        fn a_host_session_is_written_with_the_names_the_spec_gives_its_fields() {
            let owner = MachineId::random();
            let session = host_session(owner);
            let json = serde_json::to_value(&session).unwrap();
            assert_eq!(json["session"], session.session.to_string(), "{json}");
            assert_eq!(json["generation"], 3);
            assert_eq!(json["owner"], owner.to_string());
            assert_eq!(json["workspace"], session.workspace.to_string());
            assert_eq!(json["project"], session.project.to_string());
            assert_eq!(
                json["task"],
                serde_json::json!({"kind": "factory", "run": "original-solutions__foundry__784__1"})
            );
            assert_eq!(json["state"], "working");
            assert_eq!(json["since"], 1_796_000_000_123u64);
            assert_eq!(json["offset"], 4096);
            assert_eq!(json["prompts"], 6);
            assert_eq!(
                json["steps"],
                serde_json::json!({"launch": 2, "capture": 1, "kill": 0, "wake": 4})
            );
            assert_eq!(json["sent"], 5);
            assert_eq!(json["acted"], 4);
            assert_eq!(
                json["keyboard"],
                serde_json::json!({"holder": "handing_back", "target": 5})
            );
            assert_eq!(json["open"], serde_json::json!({"n": 5, "ended": false}));
            assert_eq!(json["power"], "running");
            assert_eq!(json["pane"], 1_796_000_000u64);
            assert_eq!(json["stop_pending"], true);
            assert_eq!(json["prompt_unconfirmed"], true);
            assert_eq!(json["fresh_resume"], true);
            assert_eq!(
                json["failure"],
                "tmux: no server running on /tmp/tmux-0/default"
            );
            assert_eq!(
                json["attempts"],
                serde_json::json!({"launch:1": 3, "wake:2": 2})
            );
            let manual = serde_json::to_value(SessionTask::Manual).unwrap();
            assert_eq!(manual, serde_json::json!({"kind": "manual"}));
        }

        #[test]
        fn a_host_session_leaves_out_what_is_empty_and_reads_it_back_as_empty() {
            let owner = MachineId::random();
            let bare = bare_session(owner);
            let json = serde_json::to_value(&bare).unwrap();
            let written = json.as_object().unwrap();
            for key in [
                "since",
                "sent",
                "acted",
                "open",
                "pane",
                "stop_pending",
                "prompt_unconfirmed",
                "fresh_resume",
                "failure",
                "attempts",
            ] {
                assert!(!written.contains_key(key), "{key} in {json}");
            }
            let mut sparse = json.clone();
            for key in ["steps", "keyboard", "power"] {
                sparse.as_object_mut().unwrap().remove(key);
            }
            let read: HostSession = serde_json::from_value(sparse).unwrap();
            assert_eq!(read, bare);
        }

        #[test]
        fn a_keyboard_is_written_by_its_holder_and_defaults_to_the_factory() {
            for (keyboard, json) in [
                (Keyboard::Factory, serde_json::json!({"holder": "factory"})),
                (Keyboard::Person, serde_json::json!({"holder": "person"})),
                (
                    Keyboard::HandingBack { target: 9 },
                    serde_json::json!({"holder": "handing_back", "target": 9}),
                ),
            ] {
                assert_eq!(serde_json::to_value(keyboard).unwrap(), json);
                assert_eq!(serde_json::from_value::<Keyboard>(json).unwrap(), keyboard);
                assert_round_trip(&keyboard);
            }
            assert_eq!(Keyboard::default(), Keyboard::Factory);
        }

        #[test]
        fn a_manual_workspace_round_trips_and_is_written_with_its_fields() {
            let owner = MachineId::random();
            let workspace = manual_workspace(owner);
            assert_round_trip(&workspace);
            assert_round_trip(&bare_workspace(owner));
            assert_round_trip(&record(
                owner,
                1,
                FactoryBody::ManualWorkspace(workspace.clone()),
            ));
            let json = serde_json::to_value(&workspace).unwrap();
            assert_eq!(json["workspace"], workspace.workspace.to_string(), "{json}");
            assert_eq!(json["owner"], owner.to_string());
            assert_eq!(json["vims_id"], "wsp_01JEXAMPLE");
            assert_eq!(json["name"], "foundry-manual-ab12");
            assert_eq!(json["project"], workspace.project.to_string());
            assert_eq!(json["branch"], "tom/relay-check");
            assert_eq!(json["source"], "tpl_foundry@sha256:aa");
            assert_eq!(json["vcpu"], 4);
            assert_eq!(json["power"], "asleep");
            assert_eq!(json["created"], "2026-12-04T05:00:00.000Z");
            assert_eq!(json["setup_failed"], true);
            assert_eq!(json["removal_asked"], true);
            assert_eq!(json["removed"], true);
        }

        #[test]
        fn a_manual_workspace_leaves_out_what_is_empty_and_reads_it_back_as_empty() {
            let owner = MachineId::random();
            let bare = bare_workspace(owner);
            let json = serde_json::to_value(&bare).unwrap();
            let written = json.as_object().unwrap();
            for key in [
                "vims_id",
                "vcpu",
                "created",
                "setup_failed",
                "removal_asked",
                "removed",
            ] {
                assert!(!written.contains_key(key), "{key} in {json}");
            }
            let mut sparse = json.clone();
            sparse.as_object_mut().unwrap().remove("power");
            let read: ManualWorkspace = serde_json::from_value(sparse).unwrap();
            assert_eq!(read, bare);
        }

        #[test]
        fn both_kinds_are_written_under_their_names_and_need_host_sessions_since() {
            let owner = MachineId::random();
            let session = record(owner, 1, FactoryBody::HostSession(host_session(owner)));
            let workspace = record(
                owner,
                2,
                FactoryBody::ManualWorkspace(manual_workspace(owner)),
            );
            assert_eq!(session.body.kind(), "host_session");
            assert_eq!(workspace.body.kind(), "host_workspace");
            assert_eq!(
                serde_json::to_value(&session).unwrap()["kind"],
                "host_session"
            );
            assert_eq!(
                serde_json::to_value(&workspace).unwrap()["kind"],
                "host_workspace"
            );
            assert_eq!(session.body.since(), HOST_SESSIONS_SINCE);
            assert_eq!(workspace.body.since(), HOST_SESSIONS_SINCE);
        }

        #[test]
        fn a_host_session_is_keyed_by_its_session_its_generation_and_its_owner() {
            let owner = MachineId::random();
            let other = MachineId::random();
            let session = host_session(owner);
            let mine = record(owner, 1, FactoryBody::HostSession(session.clone()));
            let again = record(
                owner,
                9,
                FactoryBody::HostSession(HostSession {
                    state: SessionState::Idle,
                    offset: 8192,
                    ..session.clone()
                }),
            );
            let next_generation = record(
                owner,
                1,
                FactoryBody::HostSession(HostSession {
                    generation: 4,
                    ..session.clone()
                }),
            );
            let same_generation_elsewhere = record(
                other,
                1,
                FactoryBody::HostSession(HostSession {
                    owner: other,
                    ..session.clone()
                }),
            );
            let next_session = record(
                owner,
                1,
                FactoryBody::HostSession(HostSession {
                    session: SessionId::random(),
                    ..session.clone()
                }),
            );
            assert_eq!(mine.key(), again.key());
            assert_ne!(mine.key(), next_generation.key());
            assert_ne!(mine.key(), same_generation_elsewhere.key());
            assert_ne!(mine.key(), next_session.key());
            assert_eq!(mine.key().kind, "host_session");
            assert_eq!(
                mine.key().id,
                format!("{}/{}/{owner}", session.session, session.generation)
            );
        }

        #[test]
        fn a_host_session_written_by_one_machine_naming_another_is_keyed_by_its_writer() {
            let (writer, named) = (MachineId::random(), MachineId::random());
            let session = host_session(named);
            let written = record(writer, 1, FactoryBody::HostSession(session.clone()));
            let owned = record(named, 1, FactoryBody::HostSession(session.clone()));
            assert_ne!(written.key(), owned.key());
            assert_eq!(
                written.key().id,
                format!("{}/{}/{writer}", session.session, session.generation)
            );
        }

        #[test]
        fn a_manual_workspace_is_keyed_by_its_workspace_and_its_owner() {
            let owner = MachineId::random();
            let other = MachineId::random();
            let workspace = manual_workspace(owner);
            let mine = record(owner, 1, FactoryBody::ManualWorkspace(workspace.clone()));
            let again = record(
                owner,
                5,
                FactoryBody::ManualWorkspace(ManualWorkspace {
                    removal_asked: false,
                    power: Power::Running,
                    ..workspace.clone()
                }),
            );
            let theirs = record(
                other,
                1,
                FactoryBody::ManualWorkspace(ManualWorkspace {
                    owner: other,
                    ..workspace.clone()
                }),
            );
            let next = record(
                owner,
                1,
                FactoryBody::ManualWorkspace(ManualWorkspace {
                    workspace: WorkspaceId::random(),
                    ..workspace.clone()
                }),
            );
            assert_eq!(mine.key(), again.key());
            assert_ne!(mine.key(), theirs.key());
            assert_ne!(mine.key(), next.key());
            assert_eq!(mine.key().kind, "host_workspace");
            assert_eq!(mine.key().id, format!("{}/{owner}", workspace.workspace));
        }

        #[test]
        fn a_manual_workspace_written_by_one_machine_naming_another_is_keyed_by_its_writer() {
            let (writer, named) = (MachineId::random(), MachineId::random());
            let workspace = manual_workspace(named);
            let written = record(writer, 1, FactoryBody::ManualWorkspace(workspace.clone()));
            let owned = record(named, 1, FactoryBody::ManualWorkspace(workspace.clone()));
            assert_ne!(written.key(), owned.key());
            assert_eq!(
                written.key().id,
                format!("{}/{writer}", workspace.workspace)
            );
        }

        #[test]
        fn a_step_count_left_out_reads_as_zero() {
            let steps: SessionSteps =
                serde_json::from_value(serde_json::json!({"launch": 1})).unwrap();
            assert_eq!(
                steps,
                SessionSteps {
                    launch: 1,
                    ..SessionSteps::default()
                }
            );
        }
    }

    mod pool_setting {
        use super::*;

        #[test]
        fn settings_written_before_the_pool_setting_parse_as_ignore_and_ignore_is_not_written() {
            let read: FactorySettings = serde_json::from_str(r#"{"max_runs":4}"#).unwrap();
            assert_eq!(read.pool, PoolMode::Ignore);
            assert_eq!(PoolMode::default(), PoolMode::Ignore);
            assert_eq!(FactorySettings::default().pool, PoolMode::Ignore);
            let json = serde_json::to_value(&read).unwrap();
            assert!(json.get("pool").is_none(), "{json}");
        }

        #[test]
        fn defer_bulk_is_written_in_snake_case_and_a_mode_a_later_build_names_reads_as_ignore() {
            let settings = FactorySettings {
                pool: PoolMode::DeferBulk,
                ..FactorySettings::default()
            };
            let json = serde_json::to_value(&settings).unwrap();
            assert_eq!(json["pool"], "defer_bulk", "{json}");
            assert_round_trip(&settings);
            let read: FactorySettings = serde_json::from_str(r#"{"pool":"ignore"}"#).unwrap();
            assert_eq!(read.pool, PoolMode::Ignore);
            let later: FactorySettings = serde_json::from_str(r#"{"pool":"strict"}"#).unwrap();
            assert_eq!(later.pool, PoolMode::Ignore);
        }

        #[test]
        fn every_pool_mode_has_one_name_that_parses_and_round_trips_through_serde() {
            assert_eq!(PoolMode::ALL.len(), 2);
            for mode in PoolMode::ALL {
                let name = mode.name();
                assert_eq!(PoolMode::parse(name), Some(mode));
                assert_eq!(serde_json::to_value(mode).unwrap(), name);
                assert_eq!(
                    serde_json::from_value::<PoolMode>(name.into()).unwrap(),
                    mode
                );
            }
            assert_eq!(PoolMode::parse("strict"), None);
            assert_eq!(PoolMode::parse(""), None);
            assert_eq!(PoolMode::parse("Ignore"), None);
        }

        #[test]
        fn settings_with_a_pool_parse_with_the_reader_from_before_it() {
            let settings = FactorySettings {
                pool: PoolMode::DeferBulk,
                ..FactorySettings::default()
            };
            let json = serde_json::to_string(&settings).unwrap();
            let read: before::FactorySettings = serde_json::from_str(&json).expect(&json);
            assert_eq!(read.max_runs, settings.max_runs);
            assert_eq!(read.model, settings.model);
        }

        #[test]
        fn a_status_with_a_pool_line_parses_with_the_reader_from_before_it() {
            let mut with = status();
            with.pool = Some(PoolLine {
                state: PoolState::Spent,
                horizon: Some("2026-12-05T14:00:00Z".into()),
                reason: None,
            });
            assert_round_trip(&with);
            let json = serde_json::to_string(&with).unwrap();
            let read: before::FactoryStatus = serde_json::from_str(&json).expect(&json);
            assert_eq!(read.pass, with.pass);
            let value = serde_json::to_value(&with).unwrap();
            assert_eq!(value["pool"]["state"], "spent", "{value}");
            assert!(value["pool"].get("reason").is_none(), "{value}");
        }

        #[test]
        fn a_status_without_a_pool_line_writes_no_pool_key_and_one_from_before_reads_none() {
            let without = status();
            assert_eq!(without.pool, None);
            let mut json = serde_json::to_value(&without).unwrap();
            assert!(json.get("pool").is_none(), "{json}");
            json.as_object_mut().unwrap().remove("credential");
            let read: FactoryStatus = serde_json::from_value(json).unwrap();
            assert_eq!(read.pool, None);
        }

        #[test]
        fn a_pool_state_is_written_in_snake_case_and_one_a_later_build_names_reads_as_unknown() {
            for (state, text) in [
                (PoolState::Free, "free"),
                (PoolState::Spent, "spent"),
                (PoolState::NoAccounts, "no_accounts"),
                (PoolState::Unknown, "unknown"),
            ] {
                assert_eq!(serde_json::to_value(state).unwrap(), text);
                assert_eq!(
                    serde_json::from_value::<PoolState>(text.into()).unwrap(),
                    state
                );
            }
            assert_eq!(
                serde_json::from_value::<PoolState>("flooded".into()).unwrap(),
                PoolState::Unknown
            );
            let line = PoolLine {
                state: PoolState::Unknown,
                horizon: None,
                reason: Some("the gateway does not answer".into()),
            };
            assert_round_trip(&line);
            let json = serde_json::to_value(&line).unwrap();
            assert!(json.get("horizon").is_none(), "{json}");
        }

        mod before {
            #![allow(dead_code)]
            use serde::Deserialize;

            use crate::factory::RunId;
            use crate::ids::{MachineId, ProjectId, SessionId, WorkspaceId};

            #[derive(Debug, Deserialize)]
            pub struct FactorySettings {
                pub max_runs: u32,
                pub model: String,
            }

            #[derive(Debug, Deserialize)]
            pub struct FactoryStatus {
                pub project: ProjectId,
                pub pass: u64,
                pub holds: bool,
                pub generation: u64,
                pub not_holding: Option<NotHolding>,
                pub idle: Option<String>,
                pub owner_ignored: bool,
                pub ready: Vec<Waiting>,
                pub feedback_waiting: Vec<Waiting>,
                pub held_up: Vec<HeldUp>,
                pub gate_infra: Vec<RunId>,
                pub finished: Vec<FinishedRun>,
                pub foreign: Vec<ForeignClaim>,
            }

            #[derive(Debug, Deserialize)]
            #[serde(tag = "kind", rename_all = "snake_case")]
            pub enum NotHolding {
                NoToken { login: String },
                HeldBy { machine: MachineId, generation: u64 },
            }

            #[derive(Debug, Deserialize)]
            pub struct Waiting {
                pub issue: u64,
                pub title: String,
                pub reason: String,
                #[serde(default)]
                pub run: Option<RunId>,
            }

            #[derive(Debug, Deserialize)]
            pub struct HeldUp {
                pub run: RunId,
                pub kind: HeldUpKind,
                pub reason: String,
                #[serde(default)]
                pub workspaces: Vec<WorkspaceId>,
                #[serde(default)]
                pub pr_url: Option<String>,
                #[serde(default)]
                pub sessions: Vec<SessionId>,
                #[serde(default)]
                pub retryable: bool,
                #[serde(default)]
                pub approved_at: Option<String>,
            }

            #[derive(Debug, Deserialize)]
            #[serde(rename_all = "snake_case")]
            pub enum HeldUpKind {
                Stuck,
                NeedsInfo,
            }

            #[derive(Debug, Deserialize)]
            pub struct FinishedRun {
                pub run: RunId,
                pub title: String,
                pub outcome: RunOutcome,
                pub pr_end: Option<PrEnd>,
                pub pr_url: Option<String>,
            }

            #[derive(Debug, Deserialize)]
            #[serde(rename_all = "kebab-case")]
            pub enum RunOutcome {
                PrOpen,
                Stuck,
                NeedsInfo,
            }

            #[derive(Debug, Deserialize)]
            #[serde(rename_all = "kebab-case")]
            pub enum PrEnd {
                Merged,
                Closed,
            }

            #[derive(Debug, Deserialize)]
            pub struct ForeignClaim {
                pub issue: u64,
                pub title: String,
                pub state: String,
            }
        }
    }

    mod run_notes_and_gate_detail {
        use super::*;

        const BEFORE_RUN: &str = r#"{"run":"original-solutions__foundry__129__1","title":"feat: the shared types","step":"building","machine":"2adbf5e7-c151-48fb-a4c4-476578179f16","gate_retries_used":1,"minutes_used":42,"workspaces":[],"sessions":[],"holds_slot":true,"holds_gate":false,"relaunching":false,"gating":true,"pr_url":"https://github.com/original-solutions/foundry/pull/9","claimed_at":1000}"#;

        fn before_status() -> String {
            format!(
                r#"{{"project":"d61d4e76-6be5-4d1b-b609-1f62d2a1faad","pass":41,"holds":true,"generation":3,"not_holding":null,"idle":null,"owner_ignored":false,"ready":[],"feedback_waiting":[],"runs":[{BEFORE_RUN}],"held_up":[],"gate_infra":["original-solutions__foundry__129__1"],"finished":[],"foreign":[],"credential":null,"typical_minutes":40}}"#
            )
        }

        fn bare_run() -> LiveRun {
            serde_json::from_str(BEFORE_RUN).unwrap()
        }

        fn bare_status() -> FactoryStatus {
            serde_json::from_str(&before_status()).unwrap()
        }

        #[test]
        fn a_live_run_written_before_the_notes_reads_them_as_empty() {
            let read = bare_run();
            assert_eq!(read.note, None);
            assert_eq!(read.limits_minutes, None);
            assert!(!read.stop_requested);
            assert_eq!(read.gate_machine, None);
            assert!(!read.conflict);
            assert_eq!(read.merge_note, None);
            assert_eq!(read.gate_attempt, None);
            assert!(read.gating);
            assert_eq!(read.claimed_at, Some(1000));
        }

        #[test]
        fn a_status_written_before_the_details_reads_them_as_empty() {
            let read = bare_status();
            assert!(read.unreadable.is_empty());
            assert!(read.gate_infra_detail.is_empty());
            assert_eq!(read.gate_infra.len(), 1);
            assert_eq!(read.typical_minutes, Some(40));
            assert_eq!(read.runs[0].note, None);
        }

        #[test]
        fn values_whose_new_fields_are_empty_write_none_of_their_keys() {
            let run = serde_json::to_value(bare_run()).unwrap();
            for key in [
                "note",
                "limits_minutes",
                "stop_requested",
                "gate_machine",
                "conflict",
                "merge_note",
                "gate_attempt",
            ] {
                assert!(run.get(key).is_none(), "{key}: {run}");
            }
            let status = serde_json::to_value(bare_status()).unwrap();
            for key in ["unreadable", "gate_infra_detail"] {
                assert!(status.get(key).is_none(), "{key}: {status}");
            }
            assert_eq!(serde_json::to_string(&bare_run()).unwrap(), BEFORE_RUN);
        }

        mod merge_blocked {
            use super::*;

            #[test]
            fn a_run_written_without_it_parses_to_none_and_writes_no_key() {
                let run = bare_run();
                assert_eq!(run.merge_blocked, None);
                assert_eq!(serde_json::to_string(&run).unwrap(), BEFORE_RUN);
                assert_eq!(bare_status().runs[0].merge_blocked, None);
            }

            #[test]
            fn the_sentence_round_trips_under_its_own_key() {
                let run = LiveRun {
                    merge_blocked: Some("Checks still running".into()),
                    ..bare_run()
                };
                let json = serde_json::to_value(&run).unwrap();
                assert_eq!(json["merge_blocked"], "Checks still running");
                assert_round_trip(&run);
            }
        }

        #[test]
        fn a_live_run_with_its_notes_set_round_trips() {
            let machine = MachineId::random();
            let run = LiveRun {
                note: Some("the gate waits: no machine is free".into()),
                limits_minutes: Some(180),
                stop_requested: true,
                gate_machine: Some(machine),
                conflict: true,
                merge_note: Some("Not merged by the factory: a seat rated the risk medium.".into()),
                gate_attempt: Some(3),
                ..bare_run()
            };
            assert_round_trip(&run);
            let json = serde_json::to_value(&run).unwrap();
            assert_eq!(json["note"], "the gate waits: no machine is free", "{json}");
            assert_eq!(json["gate_attempt"], 3, "{json}");
            assert_eq!(json["limits_minutes"], 180, "{json}");
            assert_eq!(json["stop_requested"], true, "{json}");
            assert_eq!(json["gate_machine"], machine.to_string(), "{json}");
            assert_eq!(json["conflict"], true, "{json}");
            assert_eq!(
                json["merge_note"], "Not merged by the factory: a seat rated the risk medium.",
                "{json}"
            );
        }

        #[test]
        fn a_status_with_its_unreadable_runs_and_gate_details_round_trips() {
            let run = new_run("original-solutions/foundry", 129, 1);
            let status = FactoryStatus {
                unreadable: vec![new_run("original-solutions/foundry", 140, 1)],
                gate_infra_detail: vec![GateInfraDetail {
                    run: run.clone(),
                    reason: "the clone failed".into(),
                    failures: 2,
                    passes_left: 4,
                }],
                ..bare_status()
            };
            assert_round_trip(&status);
            let json = serde_json::to_value(&status).unwrap();
            assert_eq!(
                json["unreadable"][0], "original-solutions__foundry__140__1",
                "{json}"
            );
            assert_eq!(json["gate_infra_detail"][0]["reason"], "the clone failed");
            assert_eq!(json["gate_infra_detail"][0]["failures"], 2);
            assert_eq!(json["gate_infra_detail"][0]["passes_left"], 4);
            assert_eq!(json["gate_infra_detail"][0]["run"], run.to_string());
        }

        #[test]
        fn a_status_with_the_new_fields_reads_in_a_build_from_before_them() {
            let status = FactoryStatus {
                unreadable: vec![new_run("original-solutions/foundry", 140, 1)],
                gate_infra_detail: vec![GateInfraDetail {
                    run: new_run("original-solutions/foundry", 129, 1),
                    reason: "the clone failed".into(),
                    failures: 2,
                    passes_left: 4,
                }],
                ..bare_status()
            };
            let json = serde_json::to_string(&status).unwrap();
            let read: before::FactoryStatus = serde_json::from_str(&json).unwrap();
            assert_eq!(read.gate_infra.len(), 1);
            assert_eq!(read.runs[0].minutes_used, 42);
        }

        mod before {
            #![allow(dead_code)]
            use serde::Deserialize;

            use crate::factory::RunId;
            use crate::ids::{MachineId, ProjectId, SessionId, WorkspaceId};

            #[derive(Debug, Deserialize)]
            pub struct LiveRun {
                pub run: RunId,
                pub title: String,
                pub step: String,
                pub machine: MachineId,
                pub gate_retries_used: u32,
                pub minutes_used: u64,
                pub workspaces: Vec<WorkspaceId>,
                pub sessions: Vec<SessionId>,
            }

            #[derive(Debug, Deserialize)]
            pub struct FactoryStatus {
                pub project: ProjectId,
                pub pass: u64,
                pub runs: Vec<LiveRun>,
                pub gate_infra: Vec<RunId>,
            }
        }
    }

    mod director_token_missing {
        use super::*;

        const BEFORE: &str = r#"{"project":"d61d4e76-6be5-4d1b-b609-1f62d2a1faad","pass":41,"holds":true,"generation":3,"not_holding":null,"idle":null,"owner_ignored":false,"ready":[],"feedback_waiting":[],"runs":[],"held_up":[],"gate_infra":[],"finished":[],"foreign":[],"credential":null}"#;

        fn bare() -> FactoryStatus {
            serde_json::from_str(BEFORE).unwrap()
        }

        #[test]
        fn a_status_written_before_the_list_reads_it_as_empty() {
            assert!(bare().director_token_missing.is_empty());
        }

        #[test]
        fn an_empty_list_writes_no_key() {
            let json = serde_json::to_value(bare()).unwrap();
            assert!(json.get("director_token_missing").is_none(), "{json}");
            assert_eq!(serde_json::to_string(&bare()).unwrap(), BEFORE);
        }

        #[test]
        fn a_listed_run_round_trips_and_reads_in_a_build_from_before_it() {
            let status = FactoryStatus {
                director_token_missing: vec![new_run("original-solutions/foundry", 129, 1)],
                ..bare()
            };
            assert_round_trip(&status);
            let json = serde_json::to_value(&status).unwrap();
            assert_eq!(
                json["director_token_missing"][0], "original-solutions__foundry__129__1",
                "{json}"
            );
            let read: Before = serde_json::from_str(&json.to_string()).unwrap();
            assert_eq!(read.pass, 41);
        }

        #[derive(Debug, serde::Deserialize)]
        struct Before {
            pass: u64,
        }
    }

    mod app_to_install {
        use super::*;

        const BEFORE: &str = r#"{"project":"d61d4e76-6be5-4d1b-b609-1f62d2a1faad","pass":41,"holds":true,"generation":3,"not_holding":null,"idle":null,"owner_ignored":false,"ready":[],"feedback_waiting":[],"runs":[],"held_up":[],"gate_infra":[],"finished":[],"foreign":[],"credential":{"kind":"login","login":"rawphp","text":"login rawphp"}}"#;

        fn before() -> FactoryStatus {
            serde_json::from_str(BEFORE).unwrap()
        }

        #[test]
        fn a_status_written_before_the_field_names_no_app_and_none_writes_no_key() {
            assert_eq!(before().app_to_install, None);
            assert_eq!(serde_json::to_string(&before()).unwrap(), BEFORE);
        }

        #[test]
        fn the_slug_of_an_app_to_install_round_trips() {
            let status = FactoryStatus {
                app_to_install: Some("original-solutions-foundry".into()),
                ..before()
            };
            assert_round_trip(&status);
            let json = serde_json::to_value(&status).unwrap();
            assert_eq!(json["app_to_install"], "original-solutions-foundry");
        }
    }

    mod merge_queue {
        use super::*;

        const STATUS_BEFORE: &str = r#"{"project":"d61d4e76-6be5-4d1b-b609-1f62d2a1faad","pass":41,"holds":true,"generation":3,"not_holding":null,"idle":null,"owner_ignored":false,"ready":[],"feedback_waiting":[],"runs":[],"held_up":[],"gate_infra":[],"finished":[],"foreign":[],"credential":null}"#;

        fn run() -> serde_json::Value {
            serde_json::json!({
                "run": "original-solutions__foundry__129__1", "title": "t", "step": "pr-open",
                "machine": "2adbf5e7-c151-48fb-a4c4-476578179f16", "gate_retries_used": 0,
                "minutes_used": 1, "workspaces": [], "sessions": [], "holds_slot": false,
                "holds_gate": false, "relaunching": false,
            })
        }

        fn queue(state: RunQueueState) -> RunQueue {
            RunQueue {
                state,
                head: "abc".into(),
                place: None,
                why: None,
                next: false,
                holds: Vec::new(),
            }
        }

        fn assert_run_reads_and_writes(json: serde_json::Value, expected: RunQueue) {
            let mut with = run();
            with["queue"] = json;
            let read: LiveRun = serde_json::from_value(with.clone()).unwrap();
            assert_eq!(read.queue, Some(expected));
            assert_eq!(serde_json::to_value(&read).unwrap(), with);
        }

        #[test]
        fn a_run_reads_and_writes_each_queue_state_of_the_contract() {
            use serde_json::json;
            assert_run_reads_and_writes(
                json!({"state": "testing", "head": "abc", "place": 1}),
                RunQueue {
                    place: Some(1),
                    ..queue(RunQueueState::Testing)
                },
            );
            assert_run_reads_and_writes(
                json!({"state": "waiting", "head": "abc", "place": 4, "why": "unblocks 3 issues", "next": true}),
                RunQueue {
                    place: Some(4),
                    why: Some("unblocks 3 issues".into()),
                    next: true,
                    ..queue(RunQueueState::Waiting)
                },
            );
            assert_run_reads_and_writes(
                json!({"state": "out", "head": "abc", "why": "lint has not finished"}),
                RunQueue {
                    why: Some("lint has not finished".into()),
                    ..queue(RunQueueState::Out)
                },
            );
            assert_run_reads_and_writes(
                json!({"state": "person", "head": "abc", "holds": [{"key": "path:a.yml", "text": "It changes the protected file a.yml."}]}),
                RunQueue {
                    holds: vec![QueueHold {
                        key: "path:a.yml".into(),
                        text: "It changes the protected file a.yml.".into(),
                    }],
                    ..queue(RunQueueState::Person)
                },
            );
        }

        #[test]
        fn a_status_with_a_queue_state_from_a_later_build_reads_it_as_unknown_and_keeps_its_other_runs()
         {
            use serde_json::json;
            let mut later = run();
            later["queue"] = json!({"state": "paused", "head": "abc", "place": 2, "why": "a reason", "until": "soon"});
            let mut waiting = run();
            waiting["run"] = "original-solutions__foundry__130__1".into();
            waiting["queue"] = json!({"state": "waiting", "head": "def", "place": 1});
            let mut plain = run();
            plain["run"] = "original-solutions__foundry__131__1".into();
            let mut status: serde_json::Value = serde_json::from_str(STATUS_BEFORE).unwrap();
            status["runs"] = json!([waiting.clone(), later, plain.clone()]);

            let read: FactoryStatus = serde_json::from_value(status).unwrap();

            assert_eq!(serde_json::to_value(&read.runs[0]).unwrap(), waiting);
            assert_eq!(serde_json::to_value(&read.runs[2]).unwrap(), plain);
            assert_eq!(read.runs.len(), 3);
            assert_eq!(
                read.runs[1].queue,
                Some(RunQueue {
                    place: Some(2),
                    why: Some("a reason".into()),
                    ..queue(RunQueueState::Unknown)
                })
            );
            assert_round_trip(&read);
        }

        #[test]
        fn a_run_and_a_status_from_before_the_queue_read_none_and_write_no_key() {
            let read: LiveRun = serde_json::from_value(run()).unwrap();
            assert_eq!(read.queue, None);
            assert_eq!(serde_json::to_value(&read).unwrap(), run());
            let status: FactoryStatus = serde_json::from_str(STATUS_BEFORE).unwrap();
            assert_eq!(status.queue, None);
            assert_eq!(serde_json::to_string(&status).unwrap(), STATUS_BEFORE);
        }

        #[test]
        fn a_status_reads_and_writes_its_queue_line_and_skips_what_is_empty() {
            for (line, try_again, text) in [
                (
                    Some("main is red: lint"),
                    false,
                    r#"{"line":"main is red: lint"}"#,
                ),
                (
                    Some("Stopped"),
                    true,
                    r#"{"line":"Stopped","try_again":true}"#,
                ),
                (None, false, "{}"),
            ] {
                let mut status: FactoryStatus = serde_json::from_str(STATUS_BEFORE).unwrap();
                status.queue = Some(QueueLine {
                    line: line.map(Into::into),
                    try_again,
                });
                assert_round_trip(&status);
                let json = serde_json::to_value(&status).unwrap();
                assert_eq!(
                    json["queue"],
                    serde_json::from_str::<serde_json::Value>(text).unwrap()
                );
            }
        }
    }

    mod grok {
        use super::*;

        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum OlderProvider {
            Claude,
            Codex,
            Antigravity,
            #[serde(other)]
            Unknown,
        }

        #[test]
        fn grok_is_written_as_its_own_word_and_round_trips() {
            assert_eq!(serde_json::to_value(Provider::Grok).unwrap(), "grok");
            assert_eq!(Provider::Grok.as_str(), "grok");
            assert!(!Provider::Grok.is_claude());
            assert_round_trip(&Provider::Grok);
        }

        #[test]
        fn an_older_build_reads_grok_as_a_provider_it_does_not_know() {
            for (provider, older) in [
                (Provider::Grok, OlderProvider::Unknown),
                (Provider::Claude, OlderProvider::Claude),
                (Provider::Codex, OlderProvider::Codex),
                (Provider::Antigravity, OlderProvider::Antigravity),
            ] {
                let written = serde_json::to_string(&provider).unwrap();
                let read: OlderProvider = serde_json::from_str(&written).unwrap();
                assert_eq!(read, older);
            }
        }
    }

    mod antigravity {
        use super::*;

        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum OlderProvider {
            Claude,
            Codex,
            #[serde(other)]
            Unknown,
        }

        fn held_agent(signed_in: Option<bool>) -> AgentHeld {
            AgentHeld {
                provider: Provider::Antigravity,
                version: Some("1.2.3".into()),
                models: Vec::new(),
                seat: AgentCan::default(),
                build: AgentCan::default(),
                signed_in,
            }
        }

        #[test]
        fn antigravity_is_written_as_its_own_word_and_round_trips() {
            assert_eq!(
                serde_json::to_value(Provider::Antigravity).unwrap(),
                "antigravity"
            );
            assert_eq!(Provider::Antigravity.as_str(), "antigravity");
            assert!(!Provider::Antigravity.is_claude());
            assert_round_trip(&Provider::Antigravity);
        }

        #[test]
        fn an_older_build_reads_antigravity_as_a_provider_it_does_not_know() {
            let written = serde_json::to_string(&Provider::Antigravity).unwrap();
            let read: OlderProvider = serde_json::from_str(&written).unwrap();
            assert_eq!(read, OlderProvider::Unknown);
            for (provider, older) in [
                (Provider::Claude, OlderProvider::Claude),
                (Provider::Codex, OlderProvider::Codex),
            ] {
                let written = serde_json::to_string(&provider).unwrap();
                let read: OlderProvider = serde_json::from_str(&written).unwrap();
                assert_eq!(read, older);
            }
        }

        #[test]
        fn a_held_agent_says_whether_it_is_signed_in_and_writes_nothing_when_that_is_not_known() {
            for signed_in in [Some(true), Some(false)] {
                let agent = held_agent(signed_in);
                assert_round_trip(&agent);
                assert_eq!(
                    serde_json::to_value(&agent).unwrap(),
                    serde_json::json!({
                        "provider": "antigravity",
                        "version": "1.2.3",
                        "signed_in": signed_in,
                    })
                );
            }
            let agent = held_agent(None);
            assert_round_trip(&agent);
            assert_eq!(
                serde_json::to_value(&agent).unwrap(),
                serde_json::json!({ "provider": "antigravity", "version": "1.2.3" })
            );
        }

        #[test]
        fn an_agent_an_older_build_reported_reads_as_not_known_to_be_signed_in() {
            let read: AgentHeld =
                serde_json::from_value(serde_json::json!({ "provider": "codex" })).unwrap();
            assert_eq!(read.signed_in, None);
            let machine = MachineHeld {
                agents: vec![read],
                ..held()
            };
            assert_round_trip(&machine);
        }
    }

    mod agent_providers {
        use super::*;

        fn held_agent() -> AgentHeld {
            AgentHeld {
                provider: Provider::Codex,
                version: Some("0.179.0".into()),
                models: vec![AgentHeldModel {
                    model: "gpt-5.5-codex".into(),
                    efforts: vec!["low".into(), "high".into()],
                }],
                seat: AgentCan {
                    can: true,
                    why: None,
                },
                build: AgentCan {
                    can: false,
                    why: Some("no sandbox".into()),
                },
                signed_in: None,
            }
        }

        #[test]
        fn a_provider_is_written_in_snake_case_and_one_a_later_build_names_reads_as_unknown() {
            assert_eq!(serde_json::to_value(Provider::Codex).unwrap(), "codex");
            assert_eq!(Provider::Codex.as_str(), "codex");
            assert_round_trip(&Provider::Codex);
            let later: Provider = serde_json::from_str("\"gemini\"").unwrap();
            assert_eq!(later, Provider::Unknown);
        }

        #[test]
        fn an_account_with_no_kind_is_a_subscription_and_a_subscription_writes_none() {
            let account = accounts::account(MachineId::random());
            assert_eq!(account.kind, AccountKind::Subscription);
            let json = serde_json::to_value(&account).unwrap();
            assert!(json.get("kind").is_none(), "{json}");
            let read: AccountRecord = serde_json::from_value(json).unwrap();
            assert_eq!(read, account);
        }

        #[test]
        fn every_account_kind_round_trips_and_one_a_later_build_names_reads_as_unknown() {
            for (kind, text) in [
                (AccountKind::ApiKey, "api_key"),
                (AccountKind::Endpoint, "endpoint"),
            ] {
                let account = AccountRecord {
                    kind,
                    ..accounts::account(MachineId::random())
                };
                assert_eq!(serde_json::to_value(&account).unwrap()["kind"], text);
                assert_round_trip(&account);
            }
            assert_eq!(
                serde_json::to_value(AccountKind::Subscription).unwrap(),
                "subscription"
            );
            let mut json = serde_json::to_value(accounts::account(MachineId::random())).unwrap();
            json["kind"] = "voucher".into();
            let read: AccountRecord = serde_json::from_value(json).unwrap();
            assert_eq!(read.kind, AccountKind::Unknown);
        }

        #[test]
        fn an_identity_is_a_key_only_under_the_key_prefix() {
            assert!(IdentityKey::new("key", "a1").is_key());
            for identity in [
                IdentityKey::new("chatgpt", "work"),
                IdentityKey::new("keys", "a1"),
                IdentityKey::new("org", "key/a1"),
            ] {
                assert!(!identity.is_key(), "{identity}");
            }
        }

        #[test]
        fn a_held_record_with_no_agents_writes_none_and_one_with_agents_round_trips() {
            let bare = held();
            assert!(bare.agents.is_empty());
            let json = serde_json::to_value(&bare).unwrap();
            assert!(json.get("agents").is_none(), "{json}");
            let with = MachineHeld {
                agents: vec![held_agent()],
                ..held()
            };
            assert_round_trip(&with);
            let json = serde_json::to_value(&with).unwrap();
            assert_eq!(
                json["agents"],
                serde_json::json!([{
                    "provider": "codex",
                    "version": "0.179.0",
                    "models": [{ "model": "gpt-5.5-codex", "efforts": ["low", "high"] }],
                    "seat": { "can": true },
                    "build": { "why": "no sandbox" },
                }])
            );
        }

        #[test]
        fn a_held_record_names_the_agents_it_could_not_read_only_when_there_are_some() {
            let bare = held();
            assert!(bare.unread_agents.is_empty());
            let json = serde_json::to_value(&bare).unwrap();
            assert!(json.get("unread_agents").is_none(), "{json}");
            let with = MachineHeld {
                unread_agents: vec![Provider::Codex],
                ..held()
            };
            assert_round_trip(&with);
            let mut json = serde_json::to_value(&with).unwrap();
            assert_eq!(json["unread_agents"], serde_json::json!(["codex"]));
            json["unread_agents"] = serde_json::json!(["gemini", "codex"]);
            let later: MachineHeld = serde_json::from_value(json).unwrap();
            assert_eq!(later.unread_agents, [Provider::Unknown, Provider::Codex]);
        }

        #[test]
        fn an_agent_that_reports_only_its_provider_can_do_nothing_and_a_later_one_still_reads() {
            let read: AgentHeld =
                serde_json::from_value(serde_json::json!({ "provider": "codex" })).unwrap();
            assert_eq!(read.version, None);
            assert!(read.models.is_empty());
            assert_eq!(read.seat, AgentCan::default());
            assert!(!read.build.can);
            assert_eq!(
                serde_json::to_value(&read).unwrap(),
                serde_json::json!({ "provider": "codex" })
            );
            let later: AgentHeld = serde_json::from_value(serde_json::json!({
                "provider": "gemini",
                "models": [{ "model": "g", "speed": 3 }],
                "colour": "red",
            }))
            .unwrap();
            assert_eq!(later.provider, Provider::Unknown);
            assert!(later.models[0].efforts.is_empty());
        }

        #[test]
        fn factory_settings_with_no_codex_build_on_claude_and_codex_sits_beside_its_model() {
            let read: FactorySettings = serde_json::from_str(r#"{"max_runs":4}"#).unwrap();
            assert_eq!(read.codex, None);
            assert_eq!(FactorySettings::default().codex, None);
            let json = serde_json::to_value(&read).unwrap();
            assert!(json.get("codex").is_none(), "{json}");
            let with = FactorySettings {
                codex: Some(AgentModel {
                    model: "gpt-5.5-codex".into(),
                    effort: "high".into(),
                }),
                ..FactorySettings::default()
            };
            assert_round_trip(&with);
            let json = serde_json::to_value(&with).unwrap();
            assert_eq!(json["model"], "opus", "{json}");
            assert_eq!(
                json["codex"],
                serde_json::json!({ "model": "gpt-5.5-codex", "effort": "high" })
            );
        }
    }

    pub(crate) mod accounts {
        use super::*;
        use crate::ids::AccountId;

        const ORG: &str = "c0ffee00-1111-2222-3333-444455556666";

        pub(crate) fn account(owner: MachineId) -> AccountRecord {
            AccountRecord {
                id: AccountId::random(),
                owner,
                provider: Provider::Claude,
                kind: AccountKind::Subscription,
                identity: IdentityKey::new(ORG, "tom@example.com"),
                email: "tom@example.com".into(),
                plan: Plan {
                    subscription: Some("max".into()),
                    tier: Some("default_claude_max_5x".into()),
                },
                directory: "/home/tom/.foundry/accounts/a1".into(),
                default_login: true,
                status: AccountStatus::AtLimit,
                at_limit: Some(AtLimit {
                    session: SessionId::random(),
                    name: "fix the thing".into(),
                }),
                removed: true,
            }
        }

        fn bare(owner: MachineId) -> AccountRecord {
            AccountRecord {
                plan: Plan::default(),
                default_login: false,
                status: AccountStatus::Ready,
                at_limit: None,
                removed: false,
                ..account(owner)
            }
        }

        fn signed_in(text: &str) -> SignIn {
            match read_auth_status(text) {
                Ok(AuthStatus::SignedIn(sign_in)) => sign_in,
                other => panic!("{other:?}"),
            }
        }

        fn measured(extra: &str) -> String {
            format!(
                r#"{{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","analyticsDisabled":false,"projectsDirectory":"/home/tom/.claude/projects","configDirectory":"/home/tom/.claude","loginExpiresAt":"2026-12-20T00:00:00Z","consoleProfileSignInOffered":false,"email":"tom@example.com","orgId":"{ORG}","orgName":"Tom's Org","subscriptionType":"max","storedClaudeAiLogin":true,"planTier":"default_claude_max_5x","storedLoginOrganizationUuid":"{ORG}"{extra}}}"#
            )
        }

        #[test]
        fn a_status_or_provider_from_a_later_build_reads_as_unknown_alone_and_in_a_record() {
            let owner = MachineId::random();
            let mut json = serde_json::to_value(bare(owner)).unwrap();
            json["status"] = "something_new".into();
            json["provider"] = "other".into();
            let read: AccountRecord = serde_json::from_value(json.clone()).unwrap();
            assert_eq!(read.status, AccountStatus::Unknown);
            assert_eq!(read.provider, Provider::Unknown);
            assert_eq!(read.email, "tom@example.com");

            let mut record = serde_json::to_value(FactoryRecord {
                owner,
                version: 4,
                body: FactoryBody::Account(bare(owner)),
            })
            .unwrap();
            assert_eq!(record["kind"], "account", "{record}");
            record["body"]["status"] = "something_new".into();
            record["body"]["provider"] = "other".into();
            let read: FactoryRecord = serde_json::from_value(record).unwrap();
            match read.body {
                FactoryBody::Account(account) => {
                    assert_eq!(account.status, AccountStatus::Unknown);
                    assert_eq!(account.provider, Provider::Unknown);
                }
                other => panic!("{other:?}"),
            }
        }

        #[test]
        fn an_account_round_trips_and_is_written_with_its_fields() {
            let owner = MachineId::random();
            let account = account(owner);
            assert_round_trip(&account);
            assert_round_trip(&bare(owner));
            assert_round_trip(&FactoryRecord {
                owner,
                version: 3,
                body: FactoryBody::Account(account.clone()),
            });
            let json = serde_json::to_value(&account).unwrap();
            assert_eq!(json["id"], account.id.to_string(), "{json}");
            assert_eq!(json["owner"], owner.to_string(), "{json}");
            assert_eq!(json["provider"], "claude", "{json}");
            assert_eq!(json["identity"], format!("{ORG}/tom@example.com"), "{json}");
            assert_eq!(json["plan"]["subscription"], "max", "{json}");
            assert_eq!(json["status"], "at_limit", "{json}");
            assert_eq!(json["default_login"], true, "{json}");
            assert_eq!(json["removed"], true, "{json}");
            assert_eq!(json["at_limit"]["name"], "fix the thing", "{json}");
        }

        #[test]
        fn a_bare_account_leaves_out_what_is_empty_and_reads_back_without_it() {
            let owner = MachineId::random();
            let bare = bare(owner);
            let json = serde_json::to_value(&bare).unwrap();
            for key in ["plan", "default_login", "at_limit", "removed"] {
                assert!(json.get(key).is_none(), "{key} in {json}");
            }
            let read: AccountRecord = serde_json::from_value(json).unwrap();
            assert_eq!(read, bare);
        }

        #[test]
        fn every_status_is_written_in_snake_case() {
            for (status, text) in [
                (AccountStatus::Ready, "ready"),
                (AccountStatus::SignedOut, "signed_out"),
                (AccountStatus::AtLimit, "at_limit"),
                (AccountStatus::Failed, "failed"),
            ] {
                assert_eq!(serde_json::to_value(status).unwrap(), text);
                assert_round_trip(&status);
            }
            assert_eq!(Provider::default(), Provider::Claude);
        }

        #[test]
        fn an_account_is_keyed_by_its_local_id_alone_and_needs_accounts_since() {
            let owner = MachineId::random();
            let account = account(owner);
            let record = FactoryRecord {
                owner,
                version: 1,
                body: FactoryBody::Account(account.clone()),
            };
            let key = record.key();
            assert_eq!(key.kind, "account");
            assert_eq!(key.id, account.id.to_string());
            assert_eq!(record.body.kind(), "account");
            assert_eq!(record.body.since(), crate::messages::ACCOUNTS_SINCE);
            let json = serde_json::to_value(&record).unwrap();
            assert_eq!(json["kind"], "account", "{json}");
        }

        #[test]
        fn the_identity_key_is_org_id_slash_email_and_one_string_on_the_wire() {
            let key = IdentityKey::new(ORG, "tom@example.com");
            assert_eq!(key.as_str(), format!("{ORG}/tom@example.com"));
            assert_eq!(key.to_string(), key.as_str());
            assert_eq!(
                serde_json::to_value(&key).unwrap(),
                serde_json::json!(format!("{ORG}/tom@example.com"))
            );
            assert_round_trip(&key);
            assert_ne!(key, IdentityKey::new("other-org", "tom@example.com"));
        }

        #[test]
        fn the_identity_key_gives_back_its_email() {
            assert_eq!(
                IdentityKey::new(ORG, "tom@example.com").email(),
                "tom@example.com"
            );
            assert_eq!(
                IdentityKey::new(ORG, "a/b@example.com").email(),
                "a/b@example.com"
            );
        }

        #[test]
        fn a_claude_ai_login_reads_as_its_org_email_and_plan() {
            let sign_in = signed_in(&measured(""));
            assert_eq!(sign_in.identity, IdentityKey::new(ORG, "tom@example.com"));
            assert_eq!(sign_in.email, "tom@example.com");
            assert_eq!(sign_in.plan.subscription.as_deref(), Some("max"));
            assert_eq!(sign_in.plan.tier.as_deref(), Some("default_claude_max_5x"));
        }

        #[test]
        fn an_unknown_extra_field_is_ignored_and_the_raw_json_is_not_kept() {
            let plain = signed_in(&measured(""));
            let extra = signed_in(&measured(
                r#","accessToken":"sk-ant-oat01-SECRET","next":{"a":1}"#,
            ));
            assert_eq!(plain, extra);
            let shown = format!("{extra:?}");
            assert!(!shown.contains("SECRET"), "{shown}");
            assert!(!shown.contains("analyticsDisabled"), "{shown}");
            assert!(!shown.contains("Tom's Org"), "{shown}");
        }

        #[test]
        fn a_plan_of_a_surprising_type_does_not_fail_the_read() {
            let text = format!(
                r#"{{"loggedIn":true,"email":"a@b.c","orgId":"{ORG}","subscriptionType":{{"x":1}},"planTier":5}}"#
            );
            let sign_in = signed_in(&text);
            assert_eq!(sign_in.plan.subscription, None);
            assert_eq!(sign_in.plan.tier.as_deref(), Some("5"));
        }

        #[test]
        fn a_signed_out_status_is_signed_out_and_needs_no_email() {
            assert_eq!(
                read_auth_status(r#"{"loggedIn":false}"#),
                Ok(AuthStatus::SignedOut)
            );
        }

        #[test]
        fn a_login_with_no_email_or_no_org_id_is_an_error_that_names_the_field_and_no_value() {
            let no_email = format!(
                r#"{{"loggedIn":true,"authMethod":"oauth_token","orgId":"{ORG}","orgName":"Secret Org"}}"#
            );
            let refused = read_auth_status(&no_email).unwrap_err();
            assert_eq!(refused, AuthStatusError::Missing("email"));
            let shown = refused.to_string();
            assert!(shown.contains("email"), "{shown}");
            assert!(
                !shown.contains(ORG) && !shown.contains("Secret Org"),
                "{shown}"
            );

            let empty_email = format!(r#"{{"loggedIn":true,"email":"","orgId":"{ORG}"}}"#);
            assert_eq!(
                read_auth_status(&empty_email),
                Err(AuthStatusError::Missing("email"))
            );

            let no_org = r#"{"loggedIn":true,"email":"tom@example.com"}"#;
            let refused = read_auth_status(no_org).unwrap_err();
            assert_eq!(refused, AuthStatusError::Missing("orgId"));
            let shown = refused.to_string();
            assert!(shown.contains("orgId"), "{shown}");
            assert!(!shown.contains("tom@example.com"), "{shown}");

            let neither = r#"{"loggedIn":true}"#;
            assert_eq!(
                read_auth_status(neither),
                Err(AuthStatusError::Missing("email"))
            );
        }

        #[test]
        fn an_org_id_with_a_slash_is_refused_by_field_name() {
            let text = r#"{"loggedIn":true,"email":"tom@example.com","orgId":"a/b"}"#;
            let refused = read_auth_status(text).unwrap_err();
            assert_eq!(refused, AuthStatusError::Invalid("orgId"));
            assert!(!refused.to_string().contains("a/b"));
        }

        #[test]
        fn text_that_is_not_the_expected_shape_is_refused_without_quoting_it() {
            for text in [
                "not json",
                "[1,2]",
                r#"{"loggedIn":"hunter2-SECRET"}"#,
                r#"{"email":"tom@example.com"}"#,
                "",
            ] {
                let refused = read_auth_status(text).unwrap_err();
                assert!(
                    matches!(
                        refused,
                        AuthStatusError::Unreadable | AuthStatusError::NoLoggedIn
                    ),
                    "{text}: {refused:?}"
                );
                let shown = refused.to_string();
                assert!(
                    !shown.contains("SECRET") && !shown.contains("tom@"),
                    "{shown}"
                );
                assert!(!shown.contains("not json"), "{shown}");
            }
            assert_eq!(
                read_auth_status(r#"{"email":"tom@example.com"}"#),
                Err(AuthStatusError::NoLoggedIn)
            );
            assert!(
                read_auth_status(r#"{"loggedIn":true}"#)
                    .unwrap_err()
                    .to_string()
                    .contains("email")
            );
        }
    }

    pub(crate) mod director_records {
        use super::*;
        use crate::settings::{NeedsInfoMode, StuckRetryMode};

        pub(crate) fn record() -> DirectorRecord {
            DirectorRecord {
                run: new_run("original-solutions/foundry", 1722, 2),
                generation: 3,
                stop: DirectorStop::NeedsInfo {
                    mode: NeedsInfoMode::Draft,
                },
                title_digest: "a".repeat(64),
                body_digest: "b".repeat(64),
                approved_at: "2026-12-18T09:00:00Z".into(),
                approved_by: "tomkaczocha".into(),
                state: DirectorState::Waiting,
                reason: None,
                draft: None,
                comment: None,
                decision: None,
                decided: None,
                posted_by: None,
                apps: Vec::new(),
                refused_label: None,
            }
        }

        fn every_state() -> Vec<(DirectorState, &'static str)> {
            vec![
                (DirectorState::Waiting, "waiting"),
                (DirectorState::NotDrafted, "not_drafted"),
                (
                    DirectorState::Drafting {
                        machine: MachineId::random(),
                        workspace: WorkspaceId::random(),
                    },
                    "drafting",
                ),
                (DirectorState::Drafted, "drafted"),
                (DirectorState::LeftForPerson, "left_for_person"),
                (DirectorState::Left, "left"),
                (DirectorState::Sending, "sending"),
                (DirectorState::Posted, "posted"),
                (DirectorState::Readied { attempt: 3 }, "readied"),
                (DirectorState::Held, "held"),
                (DirectorState::Dead, "dead"),
                (DirectorState::Refused, "refused"),
            ]
        }

        fn answer() -> DirectorDraft {
            DirectorDraft::Answer {
                text: "Use the lease generation in the key.".into(),
                citations: vec![
                    DirectorCitation::Learning { number: 4 },
                    DirectorCitation::Read {
                        path: "crates/foundryd/src/factory/lease.rs".into(),
                    },
                    DirectorCitation::Issue,
                ],
                learnings: vec![DirectorLearning {
                    number: 4,
                    text: "A key carries its lease generation.".into(),
                }],
            }
        }

        #[test]
        fn every_state_is_written_by_its_word_and_reads_back() {
            let states = every_state();
            assert_eq!(states.len(), 12);
            for (state, word) in states {
                assert_eq!(state.name(), word);
                assert_eq!(state.named().name(), word);
                let record = DirectorRecord {
                    state: state.clone(),
                    reason: Some("the card says why".into()),
                    ..record()
                };
                let json = serde_json::to_value(&record).unwrap();
                assert_eq!(json["state"], word, "{json}");
                assert_eq!(json["kind"], "needs_info", "{json}");
                assert_eq!(json["mode"], "draft", "{json}");
                assert_eq!(json["reason"], "the card says why", "{json}");
                assert_round_trip(&record);
                assert_round_trip(&FactoryRecord {
                    owner: MachineId::random(),
                    version: 7,
                    body: FactoryBody::Director(record),
                });
            }
        }

        #[test]
        fn a_drafting_record_names_the_machine_and_workspace_and_a_readied_one_its_attempt() {
            let machine = MachineId::random();
            let workspace = WorkspaceId::random();
            let drafting = DirectorRecord {
                state: DirectorState::Drafting { machine, workspace },
                ..record()
            };
            let json = serde_json::to_value(&drafting).unwrap();
            assert_eq!(json["machine"], machine.to_string(), "{json}");
            assert_eq!(json["workspace"], workspace.to_string(), "{json}");
            let readied = DirectorRecord {
                state: DirectorState::Readied { attempt: 3 },
                ..record()
            };
            assert_eq!(serde_json::to_value(&readied).unwrap()["attempt"], 3);
        }

        #[test]
        fn a_stuck_retry_record_keeps_its_kind_and_the_mode_it_was_in() {
            for (mode, word) in [
                (StuckRetryMode::Draft, "draft"),
                (StuckRetryMode::Send, "send"),
                (StuckRetryMode::Off, "off"),
            ] {
                let record = DirectorRecord {
                    stop: DirectorStop::StuckRetry { mode },
                    ..record()
                };
                let json = serde_json::to_value(&record).unwrap();
                assert_eq!(json["kind"], "stuck_retry", "{json}");
                assert_eq!(json["mode"], word, "{json}");
                assert_round_trip(&record);
            }
        }

        #[test]
        fn what_is_empty_is_left_out_and_reads_back_as_empty() {
            let json = serde_json::to_value(record()).unwrap();
            for key in [
                "reason",
                "draft",
                "comment",
                "decision",
                "decided",
                "posted_by",
                "apps",
                "refused_label",
            ] {
                assert!(json.get(key).is_none(), "{key} in {json}");
            }
            let read: DirectorRecord = serde_json::from_value(json).unwrap();
            assert_eq!(read, record());
        }

        #[test]
        fn an_answer_keeps_its_text_citations_and_learnings_and_a_retry_its_reason_and_checks() {
            let retry = DirectorDraft::Retry {
                reason: "the gate failed on a flaky check".into(),
                checks: vec!["web-e2e".into()],
                default_commit: Some("0123456789abcdef0123456789abcdef01234567".into()),
            };
            let bare_retry = DirectorDraft::Retry {
                reason: "the session ran out of time".into(),
                checks: Vec::new(),
                default_commit: None,
            };
            for draft in [answer(), retry, bare_retry.clone()] {
                let record = DirectorRecord {
                    state: DirectorState::Posted,
                    draft: Some(draft),
                    comment: Some(
                        "https://github.com/original-solutions/foundry/issues/1722#issuecomment-1"
                            .into(),
                    ),
                    ..record()
                };
                assert_round_trip(&record);
            }
            let json = serde_json::to_value(answer()).unwrap();
            assert_eq!(json["kind"], "answer", "{json}");
            assert_eq!(json["citations"][0]["kind"], "learning", "{json}");
            assert_eq!(json["citations"][0]["number"], 4, "{json}");
            assert_eq!(json["citations"][1]["kind"], "read", "{json}");
            assert_eq!(json["citations"][2]["kind"], "issue", "{json}");
            assert_eq!(json["learnings"][0]["number"], 4, "{json}");
            let json = serde_json::to_value(bare_retry).unwrap();
            assert_eq!(json["kind"], "retry", "{json}");
            assert!(json.get("checks").is_none(), "{json}");
            assert!(json.get("default_commit").is_none(), "{json}");
        }

        #[test]
        fn every_decision_is_written_by_its_word_and_reads_back() {
            let machine = MachineId::random();
            for (decision, word) in [
                (DirectorDecision::Sent { machine }, "sent"),
                (
                    DirectorDecision::SentEdited {
                        machine,
                        text: "Use the run id alone.".into(),
                    },
                    "sent_edited",
                ),
                (DirectorDecision::Left { machine }, "left"),
                (DirectorDecision::Director, "director"),
            ] {
                assert_eq!(decision.name(), word);
                let json = serde_json::to_value(&decision).unwrap();
                assert_eq!(json["kind"], word, "{json}");
                let record = DirectorRecord {
                    state: DirectorState::Sending,
                    draft: Some(answer()),
                    decision: Some(decision),
                    ..record()
                };
                assert_round_trip(&record);
            }
        }

        mod the_login_it_was_posted_by {
            use super::*;

            #[test]
            fn is_written_by_name_and_reads_back() {
                let named = DirectorRecord {
                    posted_by: Some("softfac-bot".into()),
                    apps: vec!["acme-foundry[bot]".into()],
                    ..record()
                };
                let json = serde_json::to_value(&named).unwrap();
                assert_eq!(json["posted_by"], "softfac-bot", "{json}");
                assert_eq!(
                    json["apps"],
                    serde_json::json!(["acme-foundry[bot]"]),
                    "{json}"
                );
                assert_eq!(
                    serde_json::from_value::<DirectorRecord>(json).unwrap(),
                    named
                );
            }
        }

        mod the_label_it_was_refused_on {
            use super::*;

            #[test]
            fn is_written_by_its_time_and_reads_back() {
                let refused = DirectorRecord {
                    state: DirectorState::Refused,
                    refused_label: Some("2026-12-20T09:00:00Z".into()),
                    ..record()
                };
                let json = serde_json::to_value(&refused).unwrap();
                assert_eq!(json["refused_label"], "2026-12-20T09:00:00Z", "{json}");
                assert_round_trip(&refused);
            }
        }

        mod the_decided_position {
            use super::*;

            #[test]
            fn a_decided_record_writes_the_generation_and_version_of_its_decision_and_reads_them_back()
             {
                let record = DirectorRecord {
                    generation: 4,
                    state: DirectorState::Readied { attempt: 2 },
                    draft: Some(answer()),
                    decision: Some(DirectorDecision::Sent {
                        machine: MachineId::random(),
                    }),
                    decided: Some(DirectorDecided {
                        generation: 3,
                        version: 41,
                    }),
                    ..record()
                };
                let json = serde_json::to_value(&record).unwrap();
                assert_eq!(json["decided"]["generation"], 3, "{json}");
                assert_eq!(json["decided"]["version"], 41, "{json}");
                assert_eq!(json["generation"], 4, "{json}");
                assert_round_trip(&record);
                assert_round_trip(&FactoryRecord {
                    owner: MachineId::random(),
                    version: 52,
                    body: FactoryBody::Director(record),
                });
            }

            #[test]
            fn a_decided_record_from_an_older_build_reads_with_no_position() {
                let mut json = serde_json::to_value(DirectorRecord {
                    state: DirectorState::Left,
                    draft: Some(answer()),
                    decision: Some(DirectorDecision::Left {
                        machine: MachineId::random(),
                    }),
                    ..record()
                })
                .unwrap();
                json.as_object_mut().unwrap().remove("decided");
                let read: DirectorRecord = serde_json::from_value(json).unwrap();
                assert_eq!(read.decided, None);
            }

            #[test]
            fn positions_order_by_generation_then_version() {
                let early = DirectorDecided {
                    generation: 1,
                    version: 90,
                };
                let later_version = DirectorDecided {
                    generation: 1,
                    version: 91,
                };
                let later_generation = DirectorDecided {
                    generation: 2,
                    version: 3,
                };
                assert!(early < later_version);
                assert!(later_version < later_generation);
            }
        }

        #[test]
        fn a_director_record_is_keyed_by_its_run_and_generation_and_needs_director_since() {
            let record = FactoryRecord {
                owner: MachineId::random(),
                version: 5,
                body: FactoryBody::Director(record()),
            };
            let key = record.key();
            assert_eq!(key.kind, "director");
            assert_eq!(key.id, "original-solutions__foundry__1722__2/3");
            assert_eq!(record.body.kind(), "director");
            assert_eq!(record.body.since(), crate::messages::DIRECTOR_SINCE);
            let json = serde_json::to_value(&record).unwrap();
            assert_eq!(json["kind"], "director", "{json}");
            assert_eq!(json["body"]["generation"], 3, "{json}");
        }

        #[test]
        fn a_state_or_kind_this_build_does_not_know_is_refused() {
            let json = serde_json::to_string(&record()).unwrap();
            parse_error::<DirectorRecord>(&json.replace(r#""waiting""#, r#""pondering""#));
            parse_error::<DirectorRecord>(&json.replace(r#""needs_info""#, r#""gave_up""#));
        }
    }

    pub(crate) mod resume_asks {
        use super::*;

        pub(crate) fn ask() -> ResumeAsk {
            ResumeAsk {
                run: new_run("original-solutions/foundry", 2057, 1),
                generation: 4,
                session: SessionId::random(),
                asked_by: ResumeAsker::Card {
                    machine: MachineId::random(),
                },
                message: None,
                state: ResumeState::Starting,
                used: Vec::new(),
                public_reason: false,
            }
        }

        #[test]
        fn a_resume_ask_is_keyed_by_its_stuck_run_and_generation_and_needs_factory_resume_since() {
            let record = FactoryRecord {
                owner: MachineId::random(),
                version: 5,
                body: FactoryBody::ResumeAsk(ask()),
            };
            let key = record.key();
            assert_eq!(key.kind, "resume_ask");
            assert_eq!(key.id, "original-solutions__foundry__2057__1/4");
            assert_eq!(record.body.kind(), "resume_ask");
            assert_eq!(record.body.since(), crate::messages::FACTORY_RESUME_SINCE);
            let json = serde_json::to_value(&record).unwrap();
            assert_eq!(json["kind"], "resume_ask", "{json}");
            assert_eq!(json["body"]["state"], "starting", "{json}");
            assert_eq!(json["body"]["asked_by"]["by"], "card", "{json}");
            assert!(json["body"].get("message").is_none(), "{json}");
            assert_round_trip(&record);
        }

        #[test]
        fn an_ask_from_a_comment_names_its_id_and_login_and_carries_its_message() {
            let ask = ResumeAsk {
                asked_by: ResumeAsker::Comment {
                    id: 991,
                    login: "tomkaczocha".into(),
                },
                message: Some("Rebase first.".into()),
                ..ask()
            };
            let json = serde_json::to_value(&ask).unwrap();
            assert_eq!(json["asked_by"]["by"], "comment", "{json}");
            assert_eq!(json["asked_by"]["id"], 991, "{json}");
            assert_eq!(json["asked_by"]["login"], "tomkaczocha", "{json}");
            assert_eq!(json["message"], "Rebase first.", "{json}");
            assert_round_trip(&ask);
        }

        #[test]
        fn the_comments_an_ask_used_are_kept_and_an_ask_without_them_still_parses() {
            let mut json = serde_json::to_value(ask()).unwrap();
            assert!(json.get("used").is_none(), "{json}");
            let old: ResumeAsk = serde_json::from_value(json.clone()).unwrap();
            assert_eq!(old.used, Vec::<u64>::new());
            json["used"] = serde_json::json!([991, 992]);
            let ask: ResumeAsk = serde_json::from_value(json).unwrap();
            assert_eq!(ask.used, [991, 992]);
            assert_round_trip(&ask);
        }

        #[test]
        fn every_failure_cause_is_written_by_its_word_and_reads_back() {
            let causes = [
                (ResumeFailure::Gone, "gone"),
                (ResumeFailure::Unknown, "unknown"),
                (ResumeFailure::Error, "error"),
                (ResumeFailure::Refused, "refused"),
                (ResumeFailure::Unreachable, "unreachable"),
            ];
            for (cause, word) in causes {
                let failed = ResumeAsk {
                    state: ResumeState::Failed {
                        cause,
                        reason: Some("the machine said why".into()),
                    },
                    ..ask()
                };
                let json = serde_json::to_value(&failed).unwrap();
                assert_eq!(json["state"], "failed", "{json}");
                assert_eq!(json["cause"], word, "{json}");
                assert_eq!(json["reason"], "the machine said why", "{json}");
                assert_round_trip(&failed);
            }
            let deleted = ResumeAsk {
                state: ResumeState::Deleted,
                ..ask()
            };
            assert_eq!(serde_json::to_value(&deleted).unwrap()["state"], "deleted");
            assert_round_trip(&deleted);
        }

        #[test]
        fn a_state_or_asker_this_build_does_not_know_is_refused() {
            let json = serde_json::to_string(&ask()).unwrap();
            parse_error::<ResumeAsk>(&json.replace(r#""starting""#, r#""pondering""#));
            parse_error::<ResumeAsk>(&json.replace(r#""card""#, r#""pigeon""#));
        }
    }

    mod run_answers {
        use super::super::*;
        use crate::ids::MachineId;
        use crate::{assert_round_trip, parse_error};

        pub(super) fn given() -> RunAnswerRecord {
            RunAnswerRecord {
                run: RunId::new("original-solutions/foundry", 2098, 3).unwrap(),
                generation: 4,
                answers: vec![GivenAnswer {
                    id: "f3".into(),
                    kind: AnswerKind::Settle,
                    text: "The documented restriction is accepted.".into(),
                }],
                logins: Vec::new(),
                posted: None,
                resumed: false,
                failed: None,
            }
        }

        #[test]
        fn a_stored_answer_is_keyed_by_its_run_and_generation() {
            let record = FactoryRecord {
                owner: MachineId::random(),
                version: 6,
                body: FactoryBody::RunAnswer(given()),
            };
            assert_eq!(record.key().kind, "run_answer");
            assert_eq!(record.key().id, "original-solutions__foundry__2098__3/4");
            assert_eq!(record.body.since(), crate::messages::RUN_ANSWER_SINCE);
            assert_round_trip(&record);
        }

        #[test]
        fn a_new_answer_names_only_its_answers_until_it_is_posted() {
            assert_eq!(
                serde_json::to_value(given()).unwrap(),
                serde_json::json!({
                    "run": "original-solutions__foundry__2098__3",
                    "generation": 4,
                    "answers": [{
                        "id": "f3",
                        "kind": "settle",
                        "text": "The documented restriction is accepted.",
                    }],
                })
            );
        }

        #[test]
        fn an_answer_says_what_was_posted_and_which_part_failed() {
            let answer = RunAnswerRecord {
                logins: vec!["para-director".into()],
                posted: Some(
                    "https://github.com/original-solutions/foundry/pull/2117#issuecomment-9".into(),
                ),
                failed: Some(AnswerFailure {
                    part: AnswerPart::Resume,
                    reason: "GitHub did not answer".into(),
                }),
                ..given()
            };
            assert_round_trip(&answer);
            let json = serde_json::to_string(&answer).unwrap();
            assert!(json.contains(r#""part":"resume""#), "{json}");
            parse_error::<RunAnswerRecord>(&json.replace(r#""resume""#, r#""guess""#));
            let later = json.replacen('{', r#"{"asked_by":"someone","#, 1);
            assert_eq!(
                serde_json::from_str::<RunAnswerRecord>(&later).unwrap(),
                answer
            );
        }
    }

    pub(crate) mod queue_records {
        use super::*;

        pub(crate) fn queue() -> QueueRecord {
            QueueRecord {
                project: ProjectId("d61d4e76-6be5-4d1b-b609-1f62d2a1faad".parse().unwrap()),
                generation: 4,
                order: vec![QueuePlace {
                    run: new_run("original-solutions/foundry", 2101, 1),
                    head: "a".repeat(40),
                    why: "unblocks 3 issues".into(),
                }],
                next: vec![
                    new_run("original-solutions/foundry", 2103, 1),
                    new_run("original-solutions/foundry", 2101, 1),
                ],
                presses: vec![QueuePress {
                    run: new_run("original-solutions/foundry", 2102, 2),
                    head: "b".repeat(40),
                    waives: vec!["path:.github/workflows/check.yml".into()],
                }],
                try_again: true,
                stops: vec![QueueStop {
                    why: QueueStopWhy::Check {
                        check: "lint".into(),
                        candidates: vec!["c".repeat(40)],
                    },
                    tip: "d".repeat(40),
                    tried_again: true,
                }],
            }
        }

        #[test]
        fn a_queue_record_is_keyed_by_its_project_and_generation_and_needs_queue_record_since() {
            let record = FactoryRecord {
                owner: MachineId::random(),
                version: 5,
                body: FactoryBody::Queue(queue()),
            };
            let key = record.key();
            assert_eq!(key.kind, "queue");
            assert_eq!(key.id, "d61d4e76-6be5-4d1b-b609-1f62d2a1faad/4");
            assert_eq!(record.body.since(), crate::messages::QUEUE_RECORD_SINCE);
            assert_eq!(record.body.place(), None);
            assert_round_trip(&record);
        }

        #[test]
        fn the_order_the_marks_and_the_presses_keep_their_order_on_the_wire() {
            let json = serde_json::to_value(queue()).unwrap();
            assert_eq!(json["order"][0]["why"], "unblocks 3 issues", "{json}");
            assert_eq!(
                json["next"],
                serde_json::json!([
                    "original-solutions__foundry__2103__1",
                    "original-solutions__foundry__2101__1"
                ])
            );
            assert_eq!(
                json["presses"][0]["waives"],
                serde_json::json!(["path:.github/workflows/check.yml"])
            );
            assert_eq!(json["try_again"], true);
        }

        #[test]
        fn a_stop_says_why_and_one_from_a_later_build_is_read_as_unknown() {
            let json = serde_json::to_value(queue()).unwrap();
            assert_eq!(json["stops"][0]["why"]["kind"], "check", "{json}");
            assert_eq!(json["stops"][0]["why"]["check"], "lint", "{json}");
            assert_eq!(json["stops"][0]["tried_again"], true, "{json}");
            for why in [
                QueueStopWhy::TipCheck {
                    check: "test".into(),
                    candidates: Vec::new(),
                },
                QueueStopWhy::OtherContent {
                    pull: 12,
                    commit: "e".repeat(40),
                },
            ] {
                assert_round_trip(&QueueStop {
                    why,
                    tip: "d".repeat(40),
                    tried_again: false,
                });
            }
            let later: QueueStop =
                serde_json::from_str(r#"{"why":{"kind":"weather","rain":2},"tip":"d"}"#).unwrap();
            assert_eq!(later.why, QueueStopWhy::Unknown);
            assert!(!later.tried_again);
        }

        #[test]
        fn a_queue_nobody_touched_writes_only_its_project_and_generation() {
            let bare = r#"{"project":"d61d4e76-6be5-4d1b-b609-1f62d2a1faad","generation":4}"#;
            let queue: QueueRecord = serde_json::from_str(bare).unwrap();
            assert_eq!(queue, QueueRecord::new(queue.project, 4));
            assert_eq!(serde_json::to_string(&queue).unwrap(), bare);
        }
    }

    mod merge_queue_setting {
        use super::*;

        fn read(json: &str) -> ProjectFactory {
            serde_json::from_str(json).unwrap()
        }

        #[test]
        fn a_setting_from_before_the_queue_reads_it_off_with_the_release_manager_on() {
            let old = read(r#"{"on":true,"logins":["a"],"paused":false,"priority":"normal"}"#);
            assert_eq!(old.merge_queue, MergeQueue::Off);
            assert!(old.release_manager);
            assert_eq!(ProjectFactory::default().merge_queue, MergeQueue::Off);
            assert!(ProjectFactory::default().release_manager);
        }

        #[test]
        fn a_setting_at_its_defaults_writes_none_of_the_queue_fields() {
            let json = serde_json::to_value(ProjectFactory::default()).unwrap();
            assert!(json.get("merge_queue").is_none(), "{json}");
            assert!(json.get("release_manager").is_none(), "{json}");
        }

        #[test]
        fn the_queue_choice_of_a_project_round_trips_and_reads_its_defaults_when_left_out() {
            let read = |json: &str| serde_json::from_str::<ProjectQueue>(json).unwrap();
            assert_eq!(read("{}"), ProjectQueue::default());
            assert_eq!(ProjectQueue::default(), ProjectFactory::default().queue());
            let choice = ProjectQueue {
                merge_queue: MergeQueue::Press,
                release_manager: false,
            };
            assert_round_trip(&choice);
            assert_eq!(ProjectFactory::default().with_queue(choice).queue(), choice);
            assert_eq!(
                read(r#"{"merge_queue":"later","release_manager":false,"more":1}"#),
                ProjectQueue {
                    merge_queue: MergeQueue::Off,
                    release_manager: false,
                }
            );
        }

        #[test]
        fn each_mode_and_a_release_manager_turned_off_round_trip() {
            for (mode, word) in [
                (MergeQueue::Off, "off"),
                (MergeQueue::Press, "press"),
                (MergeQueue::Auto, "auto"),
            ] {
                assert_eq!(serde_json::to_value(mode).unwrap(), word);
                assert_eq!(
                    read(&format!(r#"{{"merge_queue":"{word}"}}"#)).merge_queue,
                    mode
                );
                let setting = ProjectFactory {
                    merge_queue: mode,
                    release_manager: false,
                    ..ProjectFactory::default()
                };
                let json = serde_json::to_value(&setting).unwrap();
                assert_eq!(json["release_manager"], false);
                assert_eq!(read(&json.to_string()), setting);
            }
        }

        #[test]
        fn a_mode_from_a_later_build_reads_as_off_and_leaves_the_rest_of_the_setting() {
            let later = read(r#"{"on":true,"merge_queue":"later","release_manager":false}"#);
            assert_eq!(later.merge_queue, MergeQueue::Off);
            assert!(later.on);
            assert!(!later.release_manager);
        }

        #[test]
        fn settings_that_differ_only_in_the_queue_are_not_equal() {
            let base = ProjectFactory::default();
            let queued = ProjectFactory {
                merge_queue: MergeQueue::Auto,
                ..base.clone()
            };
            let unmanaged = ProjectFactory {
                release_manager: false,
                ..base.clone()
            };
            assert_ne!(base, queued);
            assert_ne!(base, unmanaged);
        }
    }

    mod settle_from_foundry {
        use super::super::*;
        use crate::ids::MachineId;
        use crate::{assert_round_trip, parse_error};

        pub(super) fn settle() -> CouncilSettleRecord {
            CouncilSettleRecord {
                run: RunId::new("original-solutions/foundry", 2098, 2).unwrap(),
                repo: "original-solutions/foundry".into(),
                pr: 2101,
                finding: "c3".into(),
                reason: "the seat misread the lock".into(),
                ms: 1_797_000_000_000,
            }
        }

        fn written(owner: MachineId) -> FactoryRecord {
            FactoryRecord {
                owner,
                version: 6,
                body: FactoryBody::CouncilSettle(settle()),
            }
        }

        #[test]
        fn a_settle_is_written_with_its_pull_request_finding_reason_run_and_time() {
            let record = written(MachineId::random());
            assert_round_trip(&record);
            let json = serde_json::to_value(&record).unwrap();
            assert_eq!(json["kind"], "council_settle", "{json}");
            assert_eq!(
                json["body"],
                serde_json::json!({
                    "run": "original-solutions__foundry__2098__2",
                    "repo": "original-solutions/foundry",
                    "pr": 2101,
                    "finding": "c3",
                    "reason": "the seat misread the lock",
                    "ms": 1_797_000_000_000_u64,
                })
            );
        }

        #[test]
        fn a_settle_is_keyed_by_its_run_finding_and_owner_so_each_key_has_one_writer() {
            let owner = MachineId::random();
            let key = written(owner).key();
            assert_eq!(key.kind, "council_settle");
            assert_eq!(
                key.id,
                format!("original-solutions__foundry__2098__2/c3/{owner}")
            );
            assert_ne!(key, written(MachineId::random()).key());
        }

        #[test]
        fn a_settle_without_its_finding_is_refused_and_a_later_builds_field_is_read_past() {
            let json = serde_json::to_string(&settle()).unwrap();
            parse_error::<CouncilSettleRecord>(&json.replace(r#""finding":"c3","#, ""));
            let later = json.replacen('{', r#"{"asked_by":"someone","#, 1);
            let read: CouncilSettleRecord = serde_json::from_str(&later).unwrap();
            assert_eq!(read, settle());
        }
    }
}
