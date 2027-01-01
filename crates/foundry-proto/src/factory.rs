use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::away::{AwayPost, ScheduleEvent};
use crate::director_thread::{
    DirectorAction, DirectorEvent, DirectorMessage, DirectorReply, DirectorSaved, DirectorSummary,
    place_key,
};
use crate::ids::{AccountId, MachineId, ProjectId, SessionId, WorkspaceId};
use crate::script::HeldScript;
use crate::settings::{CouncilGate, DirectorResponses, NeedsInfoMode, Stamp, StuckRetryMode};
use crate::state::SessionState;
use crate::tracker::TrackerConnection;

mod issue_key;

pub use issue_key::IssueKey;

/// One run: a repo, an issue in it, and which attempt at that issue this is. Shown and parsed
/// as `<owner>__<repo>__<issue>__<attempt>`, the runner's run id, which names its run file.
///
/// [`RunId::repo`] is lowercase `owner/name`, as [`RunId::new`] makes it. GitHub names are
/// case-insensitive, and so are macOS file systems, so one repo must be one run id. The fields
/// are private, so [`RunId::new`] and parsing, which both check the repo, are the only ways to
/// make one outside this module:
///
/// ```compile_fail,E0451
/// let id = foundry_proto::factory::RunId { repo: "Rawphp/SoftFac".into(), issue: 8.into(), attempt: 1 };
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS), ts(type = "string"))]
pub struct RunId {
    repo: String,
    issue: IssueKey,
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
    pub fn new(repo: &str, issue: impl Into<IssueKey>, attempt: u32) -> Result<Self, String> {
        let repo = normalise_repo(repo).ok_or_else(|| refused(repo, REPO_REASON))?;
        Ok(Self {
            repo,
            issue: issue.into(),
            attempt,
        })
    }

    pub fn repo(&self) -> &str {
        &self.repo
    }

    pub fn issue(&self) -> IssueKey {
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
    pub issue: IssueKey,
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
    Vims => ("vims", "Vims", crate::messages::MIN_PROTOCOL),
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
        let issue = issue.parse().map_err(|_| bad())?;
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
    #[serde(rename = "director_action")]
    DirectorAction(DirectorAction),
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
            Self::DirectorAction(_) => "director_action",
        }
    }

    pub fn since(&self) -> u16 {
        match self {
            Self::HostSession(_) | Self::ManualWorkspace(_) => crate::messages::HOST_SESSIONS_SINCE,
            Self::Account(account) if account.provider == Provider::Antigravity => {
                crate::messages::ANTIGRAVITY_ACCOUNTS_SINCE
            }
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
            Self::DirectorAction(action) => action.act.since(),
            Self::RunEvent(_)
            | Self::Status(_)
            | Self::Held(_)
            | Self::Turn(_)
            | Self::HostRun(_) => crate::messages::MIN_PROTOCOL,
        }
    }

    pub fn place(&self) -> Option<Stamp> {
        match self {
            Self::DirectorEvent(event) => Some(event.place),
            Self::DirectorMessage(message) => Some(message.place),
            Self::DirectorReply(reply) => Some(reply.place),
            Self::DirectorSummary(summary) => Some(summary.place),
            Self::DirectorSaved(_)
            | Self::DirectorAction(_)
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
            FactoryBody::DirectorAction(action) => format!(
                "{}/{:05}/{}",
                place_key(&action.reply),
                action.index,
                self.owner
            ),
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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub unanswered: bool,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<QueueNote>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueNote {
    pub reply: Stamp,
    pub index: u32,
    pub text: String,
    #[serde(flatten)]
    pub state: QueueNoteState,
}

impl QueueNote {
    pub fn is(&self, reply: Stamp, index: u32) -> bool {
        self.reply == reply && self.index == index
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum QueueNoteState {
    Waiting,
    Sent,
    Answered {
        answer: String,
    },
    NoReply,
    Refused {
        reason: String,
    },
    Failed {
        reason: String,
    },
    #[serde(other)]
    Unknown,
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
            note: None,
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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub accounts: bool,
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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub account_only: bool,
}

impl AgentCan {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

pub const ANTIGRAVITY_SEATS_OPEN: bool = false;
pub const ANTIGRAVITY_ACCOUNTS_OPEN: bool = false;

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub council: Option<CouncilRole>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub config_unread: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub runs_unlisted: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub config_missing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum CouncilRole {
    Advises,
    Decides,
    #[serde(other)]
    Unknown,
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
    pub issue: IssueKey,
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
    pub number: IssueKey,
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
    pub issue: IssueKey,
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
    pub claude_unnamed: bool,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub trackers: Option<Vec<ProjectId>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Vec<HeldCheck>>"))]
    pub checks: Vec<HeldCheck>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    pub checks_unable: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Vec<HeldScript>>")
    )]
    pub scripts: Vec<HeldScript>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct HeldCheck {
    pub name: String,
    pub version: String,
    pub digest: String,
    pub minutes: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub network: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<Vec<CheckSecret>>")
    )]
    pub secrets: Vec<CheckSecret>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct CheckSecret {
    pub name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<bool>"))]
    pub set: bool,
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
    pub builder: String,
    pub follows: Follows,
    pub tracker: Option<TrackerConnection>,
    pub council_gate: Option<CouncilGate>,
    pub director_responses: DirectorResponses,
    pub legacy_login: bool,
    pub plain: bool,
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
            builder,
            follows,
            tracker,
            council_gate,
            director_responses,
            legacy_login: _,
            plain: _,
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
            && *builder == other.builder
            && *follows == other.follows
            && *tracker == other.tracker
            && *council_gate == other.council_gate
            && *director_responses == other.director_responses
    }
}

impl ProjectFactory {
    pub const MERGE_QUEUE: &'static str = "merge_queue";
    pub const RELEASE_MANAGER: &'static str = "release_manager";
    pub const BUILDER: &'static str = "builder";
    const KNOWN_NEEDS: [&'static str; 1] = [Self::BUILDER];
    pub const TRACKER: &'static str = "tracker";
    pub const TRACKER_TICKETS: &'static str = "tracker_tickets";
    pub const RESPONSE_NEEDS_INFO: &'static str = "director_responses.needs_info";
    pub const RESPONSE_STUCK_RETRY: &'static str = "director_responses.stuck_retry";
    pub const RESPONSE_DISPUTED_FINDING: &'static str = "director_responses.disputed_finding";
    pub const RESPONSES: [&'static str; 3] = [
        Self::RESPONSE_NEEDS_INFO,
        Self::RESPONSE_STUCK_RETRY,
        Self::RESPONSE_DISPUTED_FINDING,
    ];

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

    pub fn tracker_with(
        &self,
        sent: &ProjectFactory,
        fields: &[String],
    ) -> Option<TrackerConnection> {
        let named = |name: &str| fields.iter().any(|field| field == name);
        if named(Self::TRACKER) {
            return sent.tracker.clone();
        }
        let held = self.tracker.clone()?;
        match &sent.tracker {
            Some(sent) if named(Self::TRACKER_TICKETS) && sent.id == held.id => {
                Some(held.with_tickets(sent.tickets.clone()))
            }
            _ => Some(held),
        }
    }

    pub fn responses_with(&self, sent: &ProjectFactory, fields: &[String]) -> DirectorResponses {
        let from = |name: &str| {
            if fields.iter().any(|field| field == name) {
                sent.director_responses
            } else {
                self.director_responses
            }
        };
        DirectorResponses {
            needs_info: from(Self::RESPONSE_NEEDS_INFO).needs_info,
            stuck_retry: from(Self::RESPONSE_STUCK_RETRY).stuck_retry,
            disputed_finding: from(Self::RESPONSE_DISPUTED_FINDING).disputed_finding,
        }
    }

    pub fn sets_response(&self, next: DirectorResponses) -> bool {
        let was = self.director_responses;
        (next.needs_info.is_some() && next.needs_info != was.needs_info)
            || (next.stuck_retry.is_some() && next.stuck_retry != was.stuck_retry)
            || (next.disputed_finding.is_some() && next.disputed_finding != was.disputed_finding)
    }

    pub fn first_login(&self) -> &str {
        self.logins.first().map_or("", String::as_str)
    }

    pub fn allowed_machines(&self) -> Option<&BTreeSet<MachineId>> {
        Some(&self.machines).filter(|machines| !machines.is_empty())
    }

    fn needs(&self) -> Option<Needs> {
        (!self.builder.is_empty()).then(|| Needs {
            settings: vec![Self::BUILDER.to_owned()],
            on: self.on,
            follows_on: self.follows.on,
        })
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
    builder: String,
    follows: Follows,
    needs: Option<Needs>,
    tracker: Option<TrackerConnection>,
    council_gate: Option<CouncilGate>,
    director_responses: DirectorResponses,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Needs {
    settings: Vec<String>,
    on: bool,
    follows_on: bool,
}

impl Needs {
    fn known(&self) -> bool {
        self.settings
            .iter()
            .all(|name| ProjectFactory::KNOWN_NEEDS.contains(&name.as_str()))
    }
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
    #[serde(skip_serializing_if = "str::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<String>"))]
    builder: &'a str,
    #[serde(skip_serializing_if = "Follows::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Follows>"))]
    follows: Follows,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(skip))]
    needs: Option<Needs>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    tracker: Option<&'a TrackerConnection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional))]
    council_gate: Option<CouncilGate>,
    #[serde(skip_serializing_if = "DirectorResponses::is_empty")]
    #[cfg_attr(
        any(test, feature = "ts"),
        ts(optional, as = "Option<DirectorResponses>")
    )]
    director_responses: DirectorResponses,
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
        let (on, follows_on) = match &read.needs {
            None => (read.on, read.follows.on),
            Some(needs) if needs.known() => (needs.on, needs.follows_on),
            Some(_) => (false, false),
        };
        Self {
            on,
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
            builder: read.builder,
            follows: Follows {
                on: follows_on,
                ..read.follows
            },
            tracker: read.tracker,
            council_gate: read.council_gate,
            director_responses: read.director_responses,
            legacy_login: false,
            plain: false,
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
            plain: true,
            ..self.clone()
        }
    }
}

impl Serialize for ProjectFactory {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let needs = self.needs().filter(|_| !self.plain);
        let shown = needs.is_none();
        ProjectFactoryWrite {
            on: self.on && shown,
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
            builder: &self.builder,
            follows: Follows {
                on: self.follows.on && shown,
                ..self.follows
            },
            needs,
            tracker: self.tracker.as_ref(),
            council_gate: self.council_gate,
            director_responses: self.director_responses,
        }
        .serialize(serializer)
    }
}

#[cfg(test)]
pub(crate) mod tests;
