//! What a run asks of a machine, and its fake.
//!
//! [`Worker`] is the seam between a run and the fleet: it makes workspaces, starts and talks to
//! sessions, and reads their turns. [`Guard`] says whether the factory may still act at all.
//! [`FleetView`] is what a run reads of the fleet in one pass, and [`StoreView`] its source,
//! taken from the store. [`FakeWorker`] and [`StoreView::builder`] stand in for both in tests,
//! so a run is tested with no daemon.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Mutex;
use std::time::Duration;

use foundry_proto::factory::{
    AccountRecord, HostKind, HostWorkspace, IssueKey, MachineHeld, OnHost, Power, Provider,
    ResumeFailure, RunId, SessionTurn, TurnMode,
};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::messages::PROTOCOL;
use foundry_proto::record::{AnyRecord, MachineSample, Record, Session, Terminal, Workspace};
use foundry_proto::settings::{AddedLens, CouncilLens};
use foundry_proto::state::{SessionState, TerminalState};
use serde::{Deserialize, Serialize};

use crate::factory::messages::Message;
use crate::factory::receipt::SkipTokenOrEmpty;
use crate::factory::release_manager::{Candidate, Placed};
use crate::factory::runs::progress::names_a_factory_workspace;
use crate::lock::lock;
use crate::sessions::factory::{FactoryStart, GateStart, SendRefused};
use crate::sessions::turns::TurnText;
use crate::store::{Store, StoreError};
use crate::sync::as_seen;
use crate::workspaces::{BaseMerge, Checkout, FactoryTag, ReviewSetup, Setup};

/// What a new workspace is made from. Where it is made is a separate argument of
/// [`Worker::create`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateWorkspace {
    /// The project the workspace belongs to.
    pub project: ProjectId,
    /// The workspace's name.
    pub name: String,
    /// How its worktree is checked out.
    pub checkout: Checkout,
    /// The setup it runs.
    pub setup: Setup,
    /// What marks it as the factory's, so a second create answers with the first.
    pub tag: FactoryTag,
    #[serde(default, skip_serializing_if = "TurnMode::is_headless")]
    pub turn_mode: TurnMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<String>,
}

/// Why a call to a worker did not do its work. A reason never holds a secret.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum WorkerError {
    /// The call could not be done now, and the caller waits and spends nothing: the machine
    /// could not be reached or did not answer in time, or the host held the step back (no room,
    /// a condition that fails, a pause still under way, a refusal waited out).
    #[error("the machine is unreachable: {0}")]
    Unreachable(String),
    /// The machine answered, and the call failed.
    #[error("the call failed: {0}")]
    Failed(String),
    /// The owner said the turn will never be written: its session ended before writing it. Only
    /// [`Worker::turn`] answers it.
    #[error("the turn will not be written: {0}")]
    NotWritten(String),
    #[error("the call failed: {0}")]
    Gone(String),
    #[error("the machine is unreachable: {0}")]
    NotRouted(String),
    #[error("the machine cannot take the session now: {0}")]
    Held(String),
}

impl WorkerError {
    /// The reason alone, whatever kind of failure it is.
    pub fn into_reason(self) -> String {
        match self {
            Self::Unreachable(why)
            | Self::Failed(why)
            | Self::NotWritten(why)
            | Self::Gone(why)
            | Self::NotRouted(why)
            | Self::Held(why) => why,
        }
    }
}

pub const NO_COUNCIL: &str = "this worker runs no council seats";
pub const NO_RELEASE_MANAGER: &str = "this worker runs no release manager session";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resumed {
    pub session: SessionId,
    pub terminal: TerminalId,
    pub comment: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ResumeRefused {
    #[error("the conversation is gone: {0}")]
    Gone(String),
    #[error("no such session to resume: {0}")]
    Unknown(String),
    #[error("the resume failed: {0}")]
    Failed(String),
    #[error("the resume was refused: {0}")]
    Refused(String),
    #[error("the machine is unreachable: {0}")]
    Unreachable(String),
}

impl ResumeRefused {
    pub fn failure(&self) -> ResumeFailure {
        match self {
            Self::Gone(_) => ResumeFailure::Gone,
            Self::Unknown(_) => ResumeFailure::Unknown,
            Self::Failed(_) => ResumeFailure::Error,
            Self::Refused(_) => ResumeFailure::Refused,
            Self::Unreachable(_) => ResumeFailure::Unreachable,
        }
    }

    pub fn reason(&self) -> &str {
        match self {
            Self::Gone(why)
            | Self::Unknown(why)
            | Self::Failed(why)
            | Self::Refused(why)
            | Self::Unreachable(why) => why,
        }
    }

    pub fn answered(&self) -> bool {
        !matches!(self, Self::Unreachable(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FactoryFile {
    AcReceipt,
    ReviewResult,
    ArbiterResult,
    DirectorResult,
    CouncilResult,
    ReleaseManagerResult,
}

impl FactoryFile {
    pub const fn path(self) -> &'static str {
        match self {
            Self::AcReceipt => ".factory/ac-receipt.txt",
            Self::ReviewResult => crate::workspaces::REVIEW_RESULT,
            Self::ArbiterResult => ".factory/arbiter-result.txt",
            Self::DirectorResult => crate::factory::director::RESULT_PATH,
            Self::CouncilResult => ".factory/council-result.json",
            Self::ReleaseManagerResult => crate::factory::release_manager::RESULT_PATH,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FileRead {
    pub text: Option<String>,
    pub head: String,
    pub status: Vec<String>,
    pub blobs: BTreeSet<String>,
    pub texts: BTreeMap<String, SkipTokenOrEmpty>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub too_large: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct ReviewStart {
    pub project: ProjectId,
    pub model: String,
    pub effort: String,
    pub review: ReviewSetup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewState {
    Running,
    Done,
    Lost,
    TimedOut,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewRead {
    pub state: ReviewState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub posted: Option<bool>,
}

impl From<ReviewState> for ReviewRead {
    fn from(state: ReviewState) -> Self {
        Self {
            state,
            why: None,
            posted: None,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RulingStart {
    pub project: ProjectId,
    pub effort: String,
    pub token: String,
    pub login: String,
    pub repo: String,
    pub pull_request: u64,
    pub issue_body: String,
    pub title: String,
    pub pull_request_body: String,
    pub findings: Vec<String>,
    pub message: String,
    pub base: String,
    pub head: String,
    pub run: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unseen_commits: Option<bool>,
}

impl std::fmt::Debug for RulingStart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RulingStart")
            .field("project", &self.project)
            .field("effort", &self.effort)
            .field("token", &if self.token.is_empty() { "" } else { "***" })
            .field("login", &self.login)
            .field("repo", &self.repo)
            .field("pull_request", &self.pull_request)
            .field("findings", &self.findings.len())
            .field("base", &self.base)
            .field("head", &self.head)
            .field("run", &self.run)
            .field("unseen_commits", &self.unseen_commits)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RulingState {
    Running,
    Done,
    Lost,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RulingRead {
    pub state: RulingState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub head: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub status: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<String>,
}

impl From<RulingState> for RulingRead {
    fn from(state: RulingState) -> Self {
        Self {
            state,
            result: None,
            head: String::new(),
            status: Vec::new(),
            transcript: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RulingStop {
    BeforePost,
    Posting,
    Finished,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RulingStopRead {
    pub stop: RulingStop,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "SentSeatStart")]
pub struct CouncilSeatStart {
    pub lens: foundry_proto::settings::CouncilLens,
    #[serde(default, skip_serializing_if = "Provider::is_claude")]
    pub provider: Provider,
    pub model: String,
    pub effort: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added: Option<AddedLens>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SentSeatStart {
    lens: CouncilLens,
    #[serde(default)]
    provider: Provider,
    model: String,
    effort: String,
    #[serde(default)]
    added: Option<AddedLens>,
    #[serde(default, rename = "account")]
    _account: serde::de::IgnoredAny,
}

impl From<SentSeatStart> for CouncilSeatStart {
    fn from(sent: SentSeatStart) -> Self {
        Self {
            lens: sent.lens,
            provider: sent.provider,
            model: sent.model,
            effort: sent.effort,
            added: sent.added,
        }
    }
}

impl CouncilSeatStart {
    pub fn knows_its_lens(&self) -> bool {
        match (self.lens, &self.added) {
            (CouncilLens::Added(id), Some(added)) => {
                added.id == id && !added.name.is_empty() && !added.question.is_empty()
            }
            (lens, None) => lens.is_built_in(),
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(test, derive(ts_rs::TS))]
pub enum CouncilFindingState {
    Open,
    Settled,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CouncilFindingHeld {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<crate::factory::ledger::steps::CouncilSite>,
    pub text: String,
    pub state: CouncilFindingState,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CouncilReviewStart {
    pub project: ProjectId,
    pub repo: String,
    pub pull_request: u64,
    pub run: String,
    pub review: u64,
    pub base: String,
    pub head: String,
    pub issue_body: String,
    pub title: String,
    pub pull_request_body: String,
    pub findings: Vec<CouncilFindingHeld>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub closed: Vec<String>,
    pub next_free: u64,
    pub seats: Vec<CouncilSeatStart>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CouncilNoRun {
    NoVerdict,
    Ended,
    TimedOut,
    Wrote,
    ReadRefused,
    StartFailed,
    Unprepared,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CouncilFindingGiven {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<crate::factory::ledger::steps::CouncilSite>,
    pub text: String,
}

fn known_word<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let said = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(said).ok())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CouncilVerdict {
    pub ready: bool,
    #[serde(
        default,
        deserialize_with = "known_word",
        skip_serializing_if = "Option::is_none"
    )]
    pub win: Option<crate::factory::council::Win>,
    #[serde(
        default,
        deserialize_with = "known_word",
        skip_serializing_if = "Option::is_none"
    )]
    pub risk: Option<crate::factory::council::Risk>,
    #[serde(default)]
    pub findings: Vec<CouncilFindingGiven>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub still_open: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CouncilSeatDone {
    pub lens: foundry_proto::settings::CouncilLens,
    pub model: String,
    pub effort: String,
    pub turn_one: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_two: Option<String>,
    #[serde(default)]
    pub verdicts: Vec<CouncilVerdict>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CouncilDone {
    pub seats: Vec<CouncilSeatDone>,
    pub clean_pass: bool,
    pub next_free: u64,
    #[serde(default)]
    pub diff_facts: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub diff_facts_failed: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CouncilReviewRead {
    Running,
    Waits {
        reason: String,
    },
    Lost,
    CouldNotRun {
        kind: CouncilNoRun,
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quoted: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn: Option<u64>,
    },
    Done(CouncilDone),
    #[serde(other)]
    Unknown,
}

impl CouncilReviewRead {
    pub fn redacted(self) -> CouncilReviewRead {
        use crate::secrets::redact;
        let hide = |text: Option<String>| text.map(|text| redact(&text));
        match self {
            Self::Waits { reason } => Self::Waits {
                reason: redact(&reason),
            },
            Self::CouldNotRun {
                kind,
                reason,
                quoted,
                turn,
            } => Self::CouldNotRun {
                kind,
                reason: redact(&reason),
                quoted: hide(quoted),
                turn,
            },
            Self::Done(done) => Self::Done(CouncilDone {
                seats: done
                    .seats
                    .into_iter()
                    .map(|seat| CouncilSeatDone {
                        lens: seat.lens,
                        model: redact(&seat.model),
                        effort: redact(&seat.effort),
                        turn_one: redact(&seat.turn_one),
                        turn_two: hide(seat.turn_two),
                        verdicts: seat
                            .verdicts
                            .into_iter()
                            .map(|verdict| CouncilVerdict {
                                ready: verdict.ready,
                                win: verdict.win,
                                risk: verdict.risk,
                                findings: verdict
                                    .findings
                                    .into_iter()
                                    .map(|finding| CouncilFindingGiven {
                                        id: redact(&finding.id),
                                        site: finding.site.map(|site| {
                                            crate::factory::ledger::steps::CouncilSite {
                                                path: redact(&site.path),
                                                line: site.line,
                                            }
                                        }),
                                        text: redact(&finding.text),
                                    })
                                    .collect(),
                                still_open: verdict
                                    .still_open
                                    .map(|ids| ids.iter().map(|id| redact(id)).collect()),
                            })
                            .collect(),
                    })
                    .collect(),
                clean_pass: done.clean_pass,
                next_free: done.next_free,
                diff_facts: done.diff_facts,
                diff_facts_failed: redact(&done.diff_facts_failed),
            }),
            other => other,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectorStart {
    pub run: String,
    pub project: ProjectId,
    pub effort: String,
    pub head: String,
    pub request: DirectorRequest,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectorRequest {
    pub issue: IssueKey,
    pub title: String,
    pub issue_body: String,
    pub instructor_comments: Vec<DirectorComment>,
    #[serde(default)]
    pub other_comments: Vec<DirectorComment>,
    pub pull_request: Option<DirectorPullRequest>,
    pub question: String,
    #[serde(deserialize_with = "exact_learnings")]
    pub learnings: Vec<foundry_proto::factory::DirectorLearning>,
}

fn exact_learnings<'de, D: serde::Deserializer<'de>>(
    given: D,
) -> Result<Vec<foundry_proto::factory::DirectorLearning>, D::Error> {
    use serde::de::Error;
    Vec::<serde_json::Value>::deserialize(given)?
        .into_iter()
        .map(|value| {
            let learning: foundry_proto::factory::DirectorLearning =
                serde_json::from_value(value.clone()).map_err(D::Error::custom)?;
            if serde_json::to_value(&learning).map_err(D::Error::custom)? != value {
                return Err(D::Error::custom(
                    "a learning carries a field a learning does not have",
                ));
            }
            Ok(learning)
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectorComment {
    pub author: String,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectorPullRequest {
    pub title: String,
    pub body: String,
    pub paths: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectorCitation {
    Learning(u64),
    Read(String),
    Issue,
    #[serde(untagged)]
    Unknown(serde_json::Value),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DirectorResult {
    Answer {
        text: String,
        citations: Vec<DirectorCitation>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        learnings: Vec<foundry_proto::factory::DirectorLearning>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transcript: Option<String>,
    },
    Person {
        reason: String,
    },
    Failed {
        code: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum DirectorState {
    Running,
    Lost,
    Done {
        result: DirectorResult,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectorRead {
    #[serde(flatten)]
    pub state: DirectorState,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub head: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub status: Vec<String>,
}

impl From<DirectorState> for DirectorRead {
    fn from(state: DirectorState) -> Self {
        Self {
            state,
            head: String::new(),
            status: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseManagerStart {
    pub project: ProjectId,
    pub effort: String,
    pub head: String,
    pub waiting: Vec<Candidate>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub testing: Vec<Candidate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReleaseManagerResult {
    Order {
        order: Vec<Placed>,
    },
    NoAnswer {
        why: String,
    },
    Noted {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        order: Vec<Placed>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        why: String,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ReleaseManagerState {
    Running,
    Lost,
    Done {
        result: ReleaseManagerResult,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseManagerRead {
    #[serde(flatten)]
    pub state: ReleaseManagerState,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub head: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub status: Vec<String>,
}

impl From<ReleaseManagerState> for ReleaseManagerRead {
    fn from(state: ReleaseManagerState) -> Self {
        Self {
            state,
            head: String::new(),
            status: Vec::new(),
        }
    }
}

pub use foundry_proto::factory::Target;

/// The machine of the fleet a call is for. A worker that runs only on the fleet refuses a host
/// with [`WorkerError::Failed`], naming its kind, and so does every path that needs a machine of
/// the fleet.
pub fn fleet_machine(target: Target) -> Result<MachineId, WorkerError> {
    match target {
        Target::Machine(machine) => Ok(machine),
        Target::Host(kind) => Err(WorkerError::Failed(format!(
            "the fleet worker makes no workspace on host {kind}"
        ))),
    }
}

/// What a pass reads of a host project's standing: why it may not start anything (a condition of
/// "Claiming" that fails), and what some step of it waits on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostState {
    /// Why a condition of the host fails (the sign-in, the login, a template): the project is
    /// left idle with it, and each pass checks again.
    pub refused: Option<String>,
    /// The host's reason for a refusal for quota, credit or a member's limit that some step of
    /// the project waits on.
    pub waits: Option<String>,
    /// Why the host could not be asked this pass, though it may have answered its sign-in: a
    /// pass like this counts toward "factory idle" as one on which the host did not answer.
    pub unasked: Option<String>,
}

/// The order a pass gives room in on a host (P2c, "Claiming"): wakes, then gates, then resumes,
/// feedback rounds and the retries of refused creates, then claims. The pass works its runs in
/// this order, and a host's step held back for room keeps the steps of later turns back for the
/// rest of the pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Turn {
    Wake = 0,
    Gate = 1,
    Round = 2,
    Claim = 3,
}

/// A run's place on its host, as its worker knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostPlace {
    /// The name of the run's active workspace on the host: its newest workspace that is not
    /// a gate's and not ending, else its build workspace's.
    pub workspace: String,
    /// What the run waits on, when it waits on the host.
    pub waits_on: Option<String>,
    /// Whether a workspace of the run is at rest: its newest pause is done, and no start has
    /// been taken since. Its next start is a wake.
    pub rested: bool,
    /// Whether its create was refused for a limit and the next attempt is not yet taken: the
    /// run has no workspace and holds no slot.
    pub slotless: bool,
    /// The spans, in milliseconds on the ledger's wall clock (start, end), in which the run
    /// waited on a refusal for a limit or for room, closed waits and the open one. `limits.minutes`
    /// leaves out the part of them that falls in the run's running stint.
    pub excused: Vec<(u64, u64)>,
    pub power: Option<Power>,
    pub workspaces: Vec<OnHost>,
}

/// What a run asks of the fleet. Every call is made after [`Guard::check`] passes.
pub trait Worker: Send + Sync {
    /// Makes a workspace at `target`. A second create at the same target with the same tag and
    /// name answers with the first workspace, while it is not archived.
    fn create(&self, target: Target, request: CreateWorkspace) -> Result<WorkspaceId, WorkerError>;

    /// Starts a factory session in `workspace` with `first` as its first message.
    fn start_session(
        &self,
        workspace: WorkspaceId,
        start: FactoryStart,
        first: Message,
    ) -> Result<SessionId, WorkerError>;

    fn start_gate_session(
        &self,
        workspace: WorkspaceId,
        start: GateStart,
        first: Message,
    ) -> Result<SessionId, WorkerError>;

    fn factory_file(
        &self,
        workspace: WorkspaceId,
        file: FactoryFile,
        commit: &str,
    ) -> Result<FileRead, WorkerError>;

    fn start_review(&self, workspace: WorkspaceId, start: ReviewStart) -> Result<(), WorkerError>;

    fn review_state(&self, workspace: WorkspaceId, commit: &str)
    -> Result<ReviewRead, WorkerError>;

    fn start_arbiter(&self, workspace: WorkspaceId, start: RulingStart) -> Result<(), WorkerError>;

    fn arbiter_state(
        &self,
        workspace: WorkspaceId,
        commit: &str,
    ) -> Result<RulingRead, WorkerError>;

    fn stop_arbiter(&self, workspace: WorkspaceId) -> Result<RulingStop, WorkerError>;

    fn start_council(
        &self,
        _workspace: WorkspaceId,
        _start: CouncilReviewStart,
    ) -> Result<(), WorkerError> {
        Err(WorkerError::Failed(NO_COUNCIL.to_owned()))
    }

    fn council_state(
        &self,
        _workspace: WorkspaceId,
        _run: &str,
        _head: &str,
    ) -> Result<CouncilReviewRead, WorkerError> {
        Err(WorkerError::Failed(NO_COUNCIL.to_owned()))
    }

    fn stop_council(&self, _workspace: WorkspaceId) -> Result<(), WorkerError> {
        Err(WorkerError::Failed(NO_COUNCIL.to_owned()))
    }

    fn start_director(
        &self,
        workspace: WorkspaceId,
        start: DirectorStart,
    ) -> Result<(), WorkerError>;

    fn director_state(
        &self,
        workspace: WorkspaceId,
        run: &str,
        commit: &str,
    ) -> Result<DirectorRead, WorkerError>;

    fn start_release_manager(
        &self,
        _workspace: WorkspaceId,
        _start: ReleaseManagerStart,
    ) -> Result<(), WorkerError> {
        Err(WorkerError::Failed(NO_RELEASE_MANAGER.to_owned()))
    }

    fn release_manager_state(
        &self,
        _workspace: WorkspaceId,
        _commit: &str,
    ) -> Result<ReleaseManagerRead, WorkerError> {
        Err(WorkerError::Failed(NO_RELEASE_MANAGER.to_owned()))
    }

    fn stop_release_manager(&self, _workspace: WorkspaceId) -> Result<(), WorkerError> {
        Err(WorkerError::Failed(NO_RELEASE_MANAGER.to_owned()))
    }

    fn merge_base(&self, _workspace: WorkspaceId, _base: &str) -> Result<BaseMerge, WorkerError> {
        Ok(BaseMerge::LeftAlone)
    }

    /// Sends `message` to `session`, only if it has had no more than `only_if_prompts` prompts
    /// when one is given. Answers the count of prompts before the send. A call that could not
    /// reach the machine is [`SendRefused::Failed`].
    fn send(
        &self,
        session: SessionId,
        message: Message,
        only_if_prompts: Option<u64>,
    ) -> Result<u64, SendRefused>;

    fn resume_session(
        &self,
        session: SessionId,
        start: FactoryStart,
        first: Message,
        comment: Option<u64>,
    ) -> Result<Resumed, ResumeRefused>;

    fn already_resumed(
        &self,
        session: SessionId,
        run: &RunId,
    ) -> Result<Option<Resumed>, ResumeRefused>;

    /// The final message and the waiting question of turn `n` of `session`. This is the only call
    /// that answers [`WorkerError::NotWritten`], when the owner says the turn will never be
    /// written; any other failure of the call is [`WorkerError::Failed`] or
    /// [`WorkerError::Unreachable`].
    fn turn(&self, session: SessionId, n: u64) -> Result<TurnText, WorkerError>;

    /// The output of `terminal`, from its end.
    fn tail(&self, terminal: TerminalId) -> Result<String, WorkerError>;

    /// Ends every factory session of `workspace`. The workspace stays usable: a session may be
    /// started in it again.
    fn end_sessions(&self, workspace: WorkspaceId) -> Result<(), WorkerError>;

    /// Archives `workspace`, forced: uncommitted work is lost. On a host, `Ok` says the removal
    /// is recorded and under way: [`tidy`](HostWorker::tidy) carries it on each pass, the workspace
    /// stays in the view and in [`to_remove`](HostWorker::to_remove) until the host says it has
    /// gone, and no other workspace of the issue is made until then.
    fn archive(&self, workspace: WorkspaceId) -> Result<(), WorkerError>;

    /// Takes one more step of the setup of a workspace that is still being set up. A host whose
    /// create is a row of calls sends the next when the one under way has finished. Called each
    /// pass, under the lease guard. The fleet does nothing.
    fn advance(&self, workspace: WorkspaceId) -> Result<(), WorkerError>;

    /// Puts a workspace whose session reported its pull request at rest, so its gate has room.
    /// Resting one that is at rest does nothing. The fleet does nothing.
    fn rest(&self, workspace: WorkspaceId) -> Result<(), WorkerError>;

    /// Wakes a workspace that was put at rest, before a message is sent to its session. Waking
    /// one that is awake does nothing. The fleet does nothing.
    fn wake(&self, workspace: WorkspaceId) -> Result<(), WorkerError>;

    /// Keeps the workspace of a run that went stuck, with its files, and ends what it runs. The
    /// fleet does nothing. On a host, `Ok` says the stop is recorded and under way, as for
    /// [`archive`](Worker::archive); the workspace is never started again.
    fn keep(&self, workspace: WorkspaceId) -> Result<(), WorkerError>;

    fn host(&self) -> Option<&dyn HostWorker> {
        None
    }
}

/// Why the factory may no longer act.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the lease is lost: {reason}")]
pub struct LeaseLost {
    /// What was found.
    pub reason: String,
}

/// Whether the factory still holds its project's lease. It is called before every change on
/// GitHub and every call to a worker.
pub trait Guard: Send + Sync {
    /// The lease generation, while the lease is held.
    fn check(&self) -> Result<u64, LeaseLost>;
}

/// A guard that always holds the lease, at this generation, for tests.
#[derive(Clone, Copy, Debug)]
pub struct AlwaysHeld(pub u64);

impl Guard for AlwaysHeld {
    fn check(&self) -> Result<u64, LeaseLost> {
        Ok(self.0)
    }
}

/// A guard that has lost the lease, for tests.
#[derive(Clone, Copy, Debug)]
pub struct Lost;

impl Guard for Lost {
    fn check(&self) -> Result<u64, LeaseLost> {
        Err(LeaseLost {
            reason: "the test's guard is lost".into(),
        })
    }
}

/// The store's source of [`FleetView`]: a snapshot of the fleet taken once a pass, so a pass
/// reads no store twice. Sessions and terminals are held as stored; the offline rule of
/// [`as_seen`] is applied when one is read.
#[derive(Clone, Debug, Default)]
pub struct StoreView {
    workspaces: Vec<Record<Workspace>>,
    sessions: Vec<Record<Session>>,
    terminals: BTreeMap<TerminalId, Record<Terminal>>,
    turns: BTreeMap<SessionId, SessionTurn>,
    online: BTreeSet<MachineId>,
    unreachable: BTreeMap<MachineId, Duration>,
    samples: Vec<Record<MachineSample>>,
    held: BTreeMap<MachineId, MachineHeld>,
    protocols: BTreeMap<MachineId, u16>,
    accounts: Vec<AccountRecord>,
}

#[derive(Default)]
pub struct KeptView(Option<((u64, i64), MachineId, StoreView)>);

impl StoreView {
    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub fn speaking(mut self, machine: MachineId, protocol: u16) -> Self {
        self.protocols.insert(machine, protocol);
        self
    }

    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub fn holding(mut self, machine: MachineId, held: MachineHeld) -> Self {
        self.held.insert(machine, held);
        self
    }

    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub fn not_heard_speaking(mut self, machine: MachineId) -> Self {
        self.protocols.remove(&machine);
        self
    }

    /// Reads the snapshot from `store`. `online` is the machines heard from, as P1's
    /// `Peers::online` gives them, and `unreachable` how long each offline machine has been
    /// unreachable, measured by the caller on the sleep-counting clock of [`crate::clock`].
    ///
    /// A record this build cannot read fails the whole read, unlike P1's views, which leave
    /// that owner out. The factory acts on this view, and a view missing one machine's records
    /// would show its workspaces and sessions as never made, so a pass on it would be
    /// half-applied. Such a record is one a newer build wrote, and it stays until this machine
    /// runs a build that reads it, so every pass fails until then. A held record this build
    /// cannot read is the exception: [`Store::helds`] leaves it out with a warning naming the
    /// machine, which the view then holds as one that has not said what it holds, so a pass
    /// places nothing there and the rest of the fleet is read as usual. A failed read of one
    /// owner's records, the turns or the holdings logs a warning with the store's error, which
    /// tells a record this build cannot parse from a database error and names the owner, the
    /// session or the machine of the row. The turns and the holdings are one query each, so a
    /// read makes the same number of them for any number of sessions; a turn is kept only for
    /// a session in the view that is not deleted (the turn of a deleted session is never read),
    /// a holding only for a machine that has records (a row keyed by an id this build does not
    /// spell is left out).
    pub fn read(
        store: &Store,
        me: MachineId,
        online: BTreeSet<MachineId>,
        unreachable: BTreeMap<MachineId, Duration>,
    ) -> Result<StoreView, StoreError> {
        Self::read_whole(store, me, online, unreachable).map(|(view, _)| view)
    }

    fn read_whole(
        store: &Store,
        me: MachineId,
        online: BTreeSet<MachineId>,
        unreachable: BTreeMap<MachineId, Duration>,
    ) -> Result<(StoreView, bool), StoreError> {
        let mut builder = StoreView::builder();
        builder.view.online = online;
        builder.view.unreachable = unreachable;
        let versions = store.versions()?;
        let mut machines: BTreeSet<MachineId> = versions.keys().copied().collect();
        machines.extend(store.factory_versions()?.into_keys());
        for &owner in versions.keys() {
            let records = store.since(owner, 0).inspect_err(|error| {
                tracing::warn!("factory: reading the records of {owner} failed: {error}");
            })?;
            for record in records {
                match record {
                    AnyRecord::Workspace(r) => builder.view.workspaces.push(r),
                    AnyRecord::Session(r) => builder.view.sessions.push(r),
                    AnyRecord::Terminal(r) => {
                        builder.view.terminals.insert(r.body.id, r);
                    }
                    AnyRecord::MachineSample(r) => builder.view.samples.push(r),
                }
            }
        }
        // One read of every turn and one of every machine's holdings, whatever the fleet's size.
        let mut turns = store.session_turns().inspect_err(|error| {
            tracing::warn!("factory: reading the turns of the sessions failed: {error}");
        })?;
        for session in builder.view.sessions.iter().filter(|r| !r.deleted) {
            if let Some(turn) = turns.remove(&session.body.id) {
                builder.view.turns.insert(session.body.id, turn);
            }
        }
        let whole = builder.read_holdings(store, me, machines)?;
        Ok((builder.build(), whole))
    }

    pub fn read_placing(
        store: &Store,
        me: MachineId,
        online: BTreeSet<MachineId>,
        unreachable: BTreeMap<MachineId, Duration>,
    ) -> Result<StoreView, StoreError> {
        let mut builder = StoreView::builder();
        builder.view.online = online;
        builder.view.unreachable = unreachable;
        let machines: BTreeSet<MachineId> = store.versions()?.into_keys().collect();
        for &machine in &machines {
            builder.view.samples.extend(store.machine_sample(machine)?);
        }
        builder.read_holdings(store, me, machines)?;
        Ok(builder.build())
    }

    pub fn read_ready(
        store: &Store,
        me: MachineId,
        settings: &foundry_proto::settings::SharedSettings,
    ) -> Result<StoreView, StoreError> {
        let mut builder = StoreView::builder();
        let machines = settings.machines.iter().map(|listed| listed.id).collect();
        builder.read_holdings(store, me, machines)?;
        Ok(builder.build())
    }

    pub fn read_kept(
        kept: &mut KeptView,
        store: &Store,
        me: MachineId,
        online: BTreeSet<MachineId>,
        unreachable: BTreeMap<MachineId, Duration>,
    ) -> Result<StoreView, StoreError> {
        let revision = store.fleet_revision()?;
        if let Some((at, owner, view)) = &kept.0
            && *at == revision
            && *owner == me
        {
            let mut view = view.clone();
            view.online = online;
            view.unreachable = unreachable;
            return Ok(view);
        }
        let (view, whole) = Self::read_whole(store, me, online, unreachable)?;
        kept.0 = whole.then(|| (revision, me, view.clone()));
        Ok(view)
    }

    /// A builder for a view made of records given directly, for tests.
    pub fn builder() -> FleetViewBuilder {
        FleetViewBuilder::default()
    }

    /// `record` put through the offline rule of [`as_seen`].
    fn seen_session(&self, record: &Record<Session>) -> Record<Session> {
        if record.body.run.is_some() && !self.online.contains(&record.owner) {
            let mut seen = record.clone();
            seen.body.state = SessionState::Unreachable;
            seen.body.since = None;
            return seen;
        }
        match as_seen(AnyRecord::Session(record.clone()), &self.online) {
            AnyRecord::Session(seen) => seen,
            _ => unreachable!("as_seen keeps the kind of a record"),
        }
    }

    /// `record` put through the offline rule of [`as_seen`].
    fn seen_terminal(&self, record: &Record<Terminal>) -> Record<Terminal> {
        match as_seen(AnyRecord::Terminal(record.clone()), &self.online) {
            AnyRecord::Terminal(seen) => seen,
            _ => unreachable!("as_seen keeps the kind of a record"),
        }
    }
}

/// The fleet as one pass of the factory sees it. A run reads it through this trait, so a host
/// can give its own answers; [`StoreView`] is the fleet's source taken from the store.
pub trait FleetView: Send + Sync {
    /// The workspace of `project` named `name` that is not archived. The first in the order
    /// held. A run may have workspaces of one name on two machines, after a
    /// relaunch on another machine: the caller then reads [`FleetView::workspaces_named`].
    fn workspace_named(&self, project: ProjectId, name: &str) -> Option<&Record<Workspace>> {
        self.workspaces_named(project, name).into_iter().next()
    }

    fn workspace(&self, id: WorkspaceId) -> Option<&Record<Workspace>>;

    /// Every workspace of `project` named `name` that is not archived, in the order held.
    fn workspaces_named(&self, project: ProjectId, name: &str) -> Vec<&Record<Workspace>>;

    fn live_workspaces(&self, project: ProjectId) -> Vec<&Record<Workspace>>;

    /// Whether the fleet shows `workspace` archived: its record is held, and deleted. Its
    /// sessions ended with it, and its owner no longer knows it.
    fn archived(&self, workspace: WorkspaceId) -> bool;

    /// The session of `workspace` to read, as seen: its state is
    /// [`SessionState::Unreachable`] while its owner is offline, as [`FleetView::session_state`]
    /// gives. The rank is a session with a turn, then a live one before an ended one, then the
    /// highest version; an ended session is still answered when it is the best there is.
    ///
    /// A caller that holds the id `start_session` returned (kept in the run's events) reads
    /// that session by id with [`FleetView::session_state`] and [`FleetView::session_turn`];
    /// this is for finding a workspace's session when no id is known.
    fn session_of(&self, workspace: WorkspaceId) -> Option<Record<Session>>;

    /// The state of `session`, as its owner's record shows it: [`SessionState::Unreachable`]
    /// while its owner is offline. `None` for one unknown or deleted.
    fn session_state(&self, session: SessionId) -> Option<SessionState>;

    fn session_since(&self, session: SessionId) -> Option<u64>;

    /// The state and exit code of `terminal`. `None` for one unknown. A terminal whose owner
    /// is offline is unreachable, and a deleted one has exited, as P1 treats it.
    fn terminal(&self, terminal: TerminalId) -> Option<(TerminalState, Option<i32>)>;

    /// The newest turn of `session`, when it is a factory session.
    fn session_turn(&self, session: SessionId) -> Option<&SessionTurn>;

    /// Why the host cannot go on with the newest turn of `session`, through P2's rule for
    /// comments: the turn's script ran, failed and left nothing behind, so nothing was
    /// launched, or (on Vims) the workspace put to sleep under the turn could not be started
    /// again. Nothing is sent again. The run goes stuck with it at once, spending no resume.
    /// `None` for the fleet, which never refuses a launch, and for a turn that can go on.
    fn session_refused(&self, session: SessionId) -> Option<String> {
        let _ = session;
        None
    }

    fn session_cut_off(&self, session: SessionId) -> bool {
        let _ = session;
        false
    }

    fn session_ended(&self, session: SessionId) -> bool {
        let _ = session;
        false
    }

    fn session_unread(&self, session: SessionId) -> bool {
        let _ = session;
        false
    }

    /// Whether `target` has been heard from.
    fn online(&self, target: Target) -> bool;

    /// How long `target` has been unreachable: zero while it is online, and zero when no span
    /// was given.
    fn unreachable_for(&self, target: Target) -> Duration;

    /// Every machine sample held.
    fn samples(&self) -> &[Record<MachineSample>];

    /// The logins `target` holds tokens for, when it has said.
    fn held(&self, target: Target) -> Option<&MachineHeld>;

    fn protocol(&self, target: Target) -> Option<u16>;

    fn accounts(&self) -> &[AccountRecord] {
        &[]
    }
}

impl FleetView for StoreView {
    fn accounts(&self) -> &[AccountRecord] {
        &self.accounts
    }

    fn workspace(&self, id: WorkspaceId) -> Option<&Record<Workspace>> {
        self.workspaces
            .iter()
            .find(|r| !r.deleted && r.body.id == id)
    }

    /// The order held is by owner machine id, then version, for [`StoreView::read`], and the
    /// order given for the builder.
    fn workspaces_named(&self, project: ProjectId, name: &str) -> Vec<&Record<Workspace>> {
        self.workspaces
            .iter()
            .filter(|r| !r.deleted && r.body.project == project && r.body.name == name)
            .collect()
    }

    fn live_workspaces(&self, project: ProjectId) -> Vec<&Record<Workspace>> {
        self.workspaces
            .iter()
            .filter(|r| {
                !r.deleted && r.body.project == project && names_a_factory_workspace(&r.body.name)
            })
            .collect()
    }

    fn archived(&self, workspace: WorkspaceId) -> bool {
        self.workspaces
            .iter()
            .any(|r| r.deleted && r.body.id == workspace)
    }

    /// Ranked on the records as stored, then the chosen one put through the offline rule of
    /// [`as_seen`].
    ///
    /// A factory session is known only by its turn record, which its machine first writes
    /// after the session's first hook and which syncs apart from the session record. Until
    /// the store's snapshot holds it, a factory session ranks like any other session of the
    /// workspace, so a person's P1 session there can be answered instead.
    fn session_of(&self, workspace: WorkspaceId) -> Option<Record<Session>> {
        let chosen = self
            .sessions
            .iter()
            .filter(|r| !r.deleted && r.body.workspace == workspace)
            .max_by_key(|r| {
                let ended = r.body.state.is_ended();
                (self.turns.contains_key(&r.body.id), !ended, r.version)
            })?;
        Some(self.seen_session(chosen))
    }

    fn session_state(&self, session: SessionId) -> Option<SessionState> {
        let record = self
            .sessions
            .iter()
            .find(|r| !r.deleted && r.body.id == session)?;
        Some(self.seen_session(record).body.state)
    }

    fn session_since(&self, session: SessionId) -> Option<u64> {
        let record = self
            .sessions
            .iter()
            .find(|r| !r.deleted && r.body.id == session)?;
        self.seen_session(record).body.since
    }

    fn terminal(&self, terminal: TerminalId) -> Option<(TerminalState, Option<i32>)> {
        let seen = self.seen_terminal(self.terminals.get(&terminal)?);
        let code = seen.body.exit_code;
        if seen.body.state == TerminalState::Unreachable {
            Some((TerminalState::Unreachable, code))
        } else if seen.deleted {
            Some((TerminalState::Exited, code))
        } else {
            Some((seen.body.state, code))
        }
    }

    fn session_turn(&self, session: SessionId) -> Option<&SessionTurn> {
        self.turns.get(&session)
    }

    fn session_cut_off(&self, session: SessionId) -> bool {
        self.sessions
            .iter()
            .any(|r| !r.deleted && r.body.id == session && r.body.cut_off)
    }

    /// A [`Target::Host`] reads as offline: this source knows machines only, by id.
    fn online(&self, target: Target) -> bool {
        match target {
            Target::Machine(machine) => self.online.contains(&machine),
            Target::Host(_) => false,
        }
    }

    /// A [`Target::Host`] has no span, as this source knows machines only: zero.
    fn unreachable_for(&self, target: Target) -> Duration {
        let Target::Machine(machine) = target else {
            return Duration::ZERO;
        };
        if self.online.contains(&machine) {
            return Duration::ZERO;
        }
        self.unreachable.get(&machine).copied().unwrap_or_default()
    }

    fn samples(&self) -> &[Record<MachineSample>] {
        &self.samples
    }

    /// A [`Target::Host`] holds nothing: this source knows machines only, by id.
    fn held(&self, target: Target) -> Option<&MachineHeld> {
        match target {
            Target::Machine(machine) => self.held.get(&machine),
            Target::Host(_) => None,
        }
    }

    fn protocol(&self, target: Target) -> Option<u16> {
        match target {
            Target::Machine(machine) => self.protocols.get(&machine).copied(),
            Target::Host(_) => None,
        }
    }
}

/// Builds a [`StoreView`] from records given directly.
#[derive(Debug, Default)]
pub struct FleetViewBuilder {
    view: StoreView,
}

impl FleetViewBuilder {
    fn read_holdings(
        &mut self,
        store: &Store,
        me: MachineId,
        machines: BTreeSet<MachineId>,
    ) -> Result<bool, StoreError> {
        let mut helds = store.helds().inspect_err(|error| {
            tracing::warn!("factory: reading what the machines hold failed: {error}");
        })?;
        for machine in machines {
            if let Some(held) = helds.remove(&machine) {
                self.view.held.insert(machine, held);
            }
        }
        self.view.accounts = store.accounts().inspect_err(|error| {
            tracing::warn!("factory: reading the AI accounts of the machines failed: {error}");
        })?;
        let links = store.last_links();
        let whole = links.is_ok();
        self.view.protocols = links.unwrap_or_else(|error| {
            tracing::warn!(
                "factory: reading the protocols of the links failed, so no machine is known to \
                 speak a protocol a review needs: {error}"
            );
            BTreeMap::new()
        });
        self.view.protocols.insert(me, PROTOCOL);
        Ok(whole)
    }

    /// Adds a workspace record, archived or not.
    pub fn workspace(mut self, record: Record<Workspace>) -> Self {
        self.view.workspaces.push(record);
        self
    }

    /// Adds a session record, ended or not.
    pub fn session(mut self, record: Record<Session>) -> Self {
        self.view.sessions.push(record);
        self
    }

    /// Adds a terminal record.
    pub fn terminal(mut self, record: Record<Terminal>) -> Self {
        self.view.terminals.insert(record.body.id, record);
        self
    }

    pub fn account(mut self, record: AccountRecord) -> Self {
        self.view.accounts.push(record);
        self
    }

    /// Adds a factory session's newest turn.
    pub fn turn(mut self, turn: SessionTurn) -> Self {
        self.view.turns.insert(turn.session, turn);
        self
    }

    /// Marks `machine` online.
    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub fn online(mut self, machine: MachineId) -> Self {
        self.view.online.insert(machine);
        self.view
            .protocols
            .entry(machine)
            .or_insert(foundry_proto::messages::PROTOCOL);
        self
    }

    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub fn protocol_unknown(mut self, machine: MachineId) -> Self {
        self.view.protocols.remove(&machine);
        self
    }

    /// Says `machine` has been unreachable for `span`.
    pub fn unreachable(mut self, machine: MachineId, span: Duration) -> Self {
        self.view.unreachable.insert(machine, span);
        self
    }

    /// Adds a machine sample.
    pub fn sample(mut self, record: Record<MachineSample>) -> Self {
        self.view.samples.push(record);
        self
    }

    /// Says what `machine` holds.
    pub fn held(mut self, machine: MachineId, held: MachineHeld) -> Self {
        self.view.held.insert(machine, held);
        self
    }

    pub fn speaks(mut self, machine: MachineId, protocol: u16) -> Self {
        self.view.protocols.insert(machine, protocol);
        self
    }

    /// The view. Its records are held as stored; the offline rule applies when one is read.
    pub fn build(self) -> StoreView {
        self.view
    }
}

/// A worker for the workspaces of one kind of host, beside the fleet's.
///
/// It says which ids are its own, so [`Routed`] sends every call about a workspace, a session or
/// a terminal to the worker that made it. A host's ids are worked out by the host (Vims's are
/// version 5 UUIDs of its keys), so ownership is a question the host answers, not one the id's
/// shape does.
pub trait HostWorker: Worker {
    /// The kind of host this worker is for.
    fn kind(&self) -> HostKind;

    /// Whether `id` is a workspace of this host.
    fn owns_workspace(&self, id: WorkspaceId) -> bool;

    /// Whether `id` is the setup terminal of a workspace of this host.
    fn owns_terminal(&self, id: TerminalId) -> bool;

    /// Whether `id` is the session of a workspace of this host.
    fn owns_session(&self, id: SessionId) -> bool;

    fn tidy(&self);

    fn to_remove(&self) -> Option<Vec<HostWorkspace>>;

    fn room(&self, gate: bool) -> Result<(), String>;

    fn gate_room(&self, run: &RunId, k: u32) -> Result<(), String>;

    fn host_state(&self) -> Option<HostState>;

    fn host_place(&self, run: &RunId) -> Option<HostPlace>;

    fn grant(&self, run: &RunId);

    fn revoke(&self, run: &RunId);

    fn ended(&self, run: &RunId);
}

/// The worker a pass calls: the fleet's, and a host's when the project is on one. A create goes
/// by its target, and every call about an id to the host that owns the id, else to the fleet.
pub struct Routed<'a> {
    /// The fleet's worker, which makes the workspaces of a machine.
    pub fleet: &'a dyn Worker,
    /// The worker of the project's host, if it is on one.
    pub host: Option<&'a dyn HostWorker>,
}

impl Routed<'_> {
    /// The host's worker when it owns the workspace, else the fleet's.
    fn of_workspace(&self, id: WorkspaceId) -> &dyn Worker {
        match self.host {
            Some(host) if host.owns_workspace(id) => host,
            _ => self.fleet,
        }
    }

    /// The host's worker when it owns the session, else the fleet's.
    fn of_session(&self, id: SessionId) -> &dyn Worker {
        match self.host {
            Some(host) if host.owns_session(id) => host,
            _ => self.fleet,
        }
    }
}

impl Worker for Routed<'_> {
    /// A machine's create goes to the fleet, a host's to its worker; a host with none fails
    /// naming its kind.
    fn create(&self, target: Target, request: CreateWorkspace) -> Result<WorkspaceId, WorkerError> {
        match (target, self.host) {
            (Target::Machine(_), _) => self.fleet.create(target, request),
            (Target::Host(kind), Some(host)) if host.kind() == kind => host.create(target, request),
            (Target::Host(kind), _) => Err(WorkerError::Failed(format!(
                "no worker for host {kind} is set up for this project"
            ))),
        }
    }

    fn start_session(
        &self,
        workspace: WorkspaceId,
        start: FactoryStart,
        first: Message,
    ) -> Result<SessionId, WorkerError> {
        self.of_workspace(workspace)
            .start_session(workspace, start, first)
    }

    fn start_gate_session(
        &self,
        workspace: WorkspaceId,
        start: GateStart,
        first: Message,
    ) -> Result<SessionId, WorkerError> {
        self.of_workspace(workspace)
            .start_gate_session(workspace, start, first)
    }

    fn factory_file(
        &self,
        workspace: WorkspaceId,
        file: FactoryFile,
        commit: &str,
    ) -> Result<FileRead, WorkerError> {
        self.of_workspace(workspace)
            .factory_file(workspace, file, commit)
    }

    fn start_review(&self, workspace: WorkspaceId, start: ReviewStart) -> Result<(), WorkerError> {
        self.of_workspace(workspace).start_review(workspace, start)
    }

    fn review_state(
        &self,
        workspace: WorkspaceId,
        commit: &str,
    ) -> Result<ReviewRead, WorkerError> {
        self.of_workspace(workspace).review_state(workspace, commit)
    }

    fn start_arbiter(&self, workspace: WorkspaceId, start: RulingStart) -> Result<(), WorkerError> {
        self.of_workspace(workspace).start_arbiter(workspace, start)
    }

    fn arbiter_state(
        &self,
        workspace: WorkspaceId,
        commit: &str,
    ) -> Result<RulingRead, WorkerError> {
        self.of_workspace(workspace)
            .arbiter_state(workspace, commit)
    }

    fn stop_arbiter(&self, workspace: WorkspaceId) -> Result<RulingStop, WorkerError> {
        self.of_workspace(workspace).stop_arbiter(workspace)
    }

    fn start_council(
        &self,
        workspace: WorkspaceId,
        start: CouncilReviewStart,
    ) -> Result<(), WorkerError> {
        self.of_workspace(workspace).start_council(workspace, start)
    }

    fn council_state(
        &self,
        workspace: WorkspaceId,
        run: &str,
        head: &str,
    ) -> Result<CouncilReviewRead, WorkerError> {
        self.of_workspace(workspace)
            .council_state(workspace, run, head)
    }

    fn stop_council(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.of_workspace(workspace).stop_council(workspace)
    }

    fn start_director(
        &self,
        workspace: WorkspaceId,
        start: DirectorStart,
    ) -> Result<(), WorkerError> {
        self.of_workspace(workspace)
            .start_director(workspace, start)
    }

    fn director_state(
        &self,
        workspace: WorkspaceId,
        run: &str,
        commit: &str,
    ) -> Result<DirectorRead, WorkerError> {
        self.of_workspace(workspace)
            .director_state(workspace, run, commit)
    }

    fn start_release_manager(
        &self,
        workspace: WorkspaceId,
        start: ReleaseManagerStart,
    ) -> Result<(), WorkerError> {
        self.of_workspace(workspace)
            .start_release_manager(workspace, start)
    }

    fn release_manager_state(
        &self,
        workspace: WorkspaceId,
        commit: &str,
    ) -> Result<ReleaseManagerRead, WorkerError> {
        self.of_workspace(workspace)
            .release_manager_state(workspace, commit)
    }

    fn stop_release_manager(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.of_workspace(workspace).stop_release_manager(workspace)
    }

    fn merge_base(&self, workspace: WorkspaceId, base: &str) -> Result<BaseMerge, WorkerError> {
        self.of_workspace(workspace).merge_base(workspace, base)
    }

    fn send(
        &self,
        session: SessionId,
        message: Message,
        only_if_prompts: Option<u64>,
    ) -> Result<u64, SendRefused> {
        self.of_session(session)
            .send(session, message, only_if_prompts)
    }

    fn resume_session(
        &self,
        session: SessionId,
        start: FactoryStart,
        first: Message,
        comment: Option<u64>,
    ) -> Result<Resumed, ResumeRefused> {
        self.of_session(session)
            .resume_session(session, start, first, comment)
    }

    fn already_resumed(
        &self,
        session: SessionId,
        run: &RunId,
    ) -> Result<Option<Resumed>, ResumeRefused> {
        self.of_session(session).already_resumed(session, run)
    }

    fn turn(&self, session: SessionId, n: u64) -> Result<TurnText, WorkerError> {
        self.of_session(session).turn(session, n)
    }

    fn tail(&self, terminal: TerminalId) -> Result<String, WorkerError> {
        match self.host {
            Some(host) if host.owns_terminal(terminal) => host.tail(terminal),
            _ => self.fleet.tail(terminal),
        }
    }

    fn end_sessions(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.of_workspace(workspace).end_sessions(workspace)
    }

    fn archive(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.of_workspace(workspace).archive(workspace)
    }

    fn advance(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.of_workspace(workspace).advance(workspace)
    }

    fn rest(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.of_workspace(workspace).rest(workspace)
    }

    fn wake(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.of_workspace(workspace).wake(workspace)
    }

    fn keep(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.of_workspace(workspace).keep(workspace)
    }

    fn host(&self) -> Option<&dyn HostWorker> {
        self.host
    }
}

/// What a pass read of a host, once: the host's side of a [`HostedView`].
pub trait HostSource: Send + Sync {
    /// The workspaces of `project` named `name`, as the host's records show them.
    fn workspaces_named(&self, project: ProjectId, name: &str) -> Vec<&Record<Workspace>>;

    /// The state and exit code of the host's terminal `terminal`, when it is the host's.
    fn terminal(&self, terminal: TerminalId) -> Option<(TerminalState, Option<i32>)>;

    /// Whether the host answered this pass.
    fn online(&self) -> bool;

    /// How long the host has not answered: zero while it does.
    fn unreachable_for(&self) -> Duration;

    /// The state of `session` when it is one of the host's: what its newest turn shows. `None`
    /// for a session the host does not know, which the fleet answers.
    fn session_state(&self, session: SessionId) -> Option<SessionState> {
        let _ = session;
        None
    }

    fn session_since(&self, session: SessionId) -> Option<u64> {
        let _ = session;
        None
    }

    /// The newest turn of `session` when it is one of the host's.
    fn session_turn(&self, session: SessionId) -> Option<&SessionTurn> {
        let _ = session;
        None
    }

    /// The session of `workspace` when the workspace is the host's and has one.
    fn session_of(&self, workspace: WorkspaceId) -> Option<Record<Session>> {
        let _ = workspace;
        None
    }

    /// Why the host refused to launch `session`'s newest turn, when it did
    /// ([`FleetView::session_refused`]).
    fn session_refused(&self, session: SessionId) -> Option<String> {
        let _ = session;
        None
    }

    fn session_ended(&self, session: SessionId) -> bool {
        let _ = session;
        false
    }

    fn session_unread(&self, session: SessionId) -> bool {
        let _ = session;
        false
    }
}

/// What a pass reads when its project may be on a host: the fleet's [`StoreView`] and, for a
/// project on a host, the one read of that host it made. A workspace is looked for in the fleet
/// and then the host; a terminal is the host's when the host knows it; a host's reachability is
/// the host's and a machine's is the fleet's. A session is the host's when the host knows it
/// (a host's session is read from the host's own turns) and the fleet's otherwise. Archives and
/// samples are the fleet's: a host's workspace is gone once its records let it go.
pub struct HostedView<'a> {
    /// The fleet, read from the store.
    pub fleet: &'a StoreView,
    /// The project's host, with its kind, when the project is on one.
    pub host: Option<(HostKind, &'a dyn HostSource)>,
}

impl HostedView<'_> {
    /// The host's side, for a call about `kind` of host.
    fn of(&self, kind: HostKind) -> Option<&dyn HostSource> {
        self.host
            .filter(|(held, _)| *held == kind)
            .map(|(_, source)| source)
    }
}

impl FleetView for HostedView<'_> {
    fn accounts(&self) -> &[AccountRecord] {
        self.fleet.accounts()
    }

    fn workspace(&self, id: WorkspaceId) -> Option<&Record<Workspace>> {
        self.fleet.workspace(id)
    }

    fn workspaces_named(&self, project: ProjectId, name: &str) -> Vec<&Record<Workspace>> {
        let mut found = self.fleet.workspaces_named(project, name);
        if let Some((_, host)) = self.host {
            found.extend(host.workspaces_named(project, name));
        }
        found
    }

    fn live_workspaces(&self, project: ProjectId) -> Vec<&Record<Workspace>> {
        self.fleet.live_workspaces(project)
    }

    fn archived(&self, workspace: WorkspaceId) -> bool {
        self.fleet.archived(workspace)
    }

    fn session_of(&self, workspace: WorkspaceId) -> Option<Record<Session>> {
        self.host
            .and_then(|(_, host)| host.session_of(workspace))
            .or_else(|| self.fleet.session_of(workspace))
    }

    fn session_state(&self, session: SessionId) -> Option<SessionState> {
        self.host
            .and_then(|(_, host)| host.session_state(session))
            .or_else(|| self.fleet.session_state(session))
    }

    fn session_since(&self, session: SessionId) -> Option<u64> {
        match self.host {
            Some((_, host)) if host.session_state(session).is_some() => host.session_since(session),
            _ => self.fleet.session_since(session),
        }
    }

    fn terminal(&self, terminal: TerminalId) -> Option<(TerminalState, Option<i32>)> {
        self.host
            .and_then(|(_, host)| host.terminal(terminal))
            .or_else(|| self.fleet.terminal(terminal))
    }

    fn session_turn(&self, session: SessionId) -> Option<&SessionTurn> {
        self.host
            .and_then(|(_, host)| host.session_turn(session))
            .or_else(|| self.fleet.session_turn(session))
    }

    fn session_unread(&self, session: SessionId) -> bool {
        self.host
            .is_some_and(|(_, host)| host.session_unread(session))
    }

    fn session_refused(&self, session: SessionId) -> Option<String> {
        self.host
            .and_then(|(_, host)| host.session_refused(session))
            .or_else(|| self.fleet.session_refused(session))
    }

    fn session_cut_off(&self, session: SessionId) -> bool {
        self.fleet.session_cut_off(session)
    }

    fn session_ended(&self, session: SessionId) -> bool {
        self.host
            .is_some_and(|(_, host)| host.session_ended(session))
    }

    fn online(&self, target: Target) -> bool {
        match target {
            Target::Machine(_) => self.fleet.online(target),
            Target::Host(kind) => self.of(kind).is_some_and(HostSource::online),
        }
    }

    fn unreachable_for(&self, target: Target) -> Duration {
        match target {
            Target::Machine(_) => self.fleet.unreachable_for(target),
            Target::Host(kind) => self
                .of(kind)
                .map_or(Duration::ZERO, HostSource::unreachable_for),
        }
    }

    fn samples(&self) -> &[Record<MachineSample>] {
        self.fleet.samples()
    }

    fn held(&self, target: Target) -> Option<&MachineHeld> {
        match target {
            Target::Machine(_) => self.fleet.held(target),
            Target::Host(_) => None,
        }
    }

    fn protocol(&self, target: Target) -> Option<u16> {
        self.fleet.protocol(target)
    }
}

/// One call to a [`FakeWorker`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum Call {
    /// [`Worker::create`].
    Create {
        target: Target,
        request: CreateWorkspace,
    },
    /// [`Worker::start_session`], with the four fields of its [`FactoryStart`].
    StartSession {
        workspace: WorkspaceId,
        project: ProjectId,
        login: String,
        model: String,
        effort: String,
        first: Message,
    },
    StartGateSession {
        workspace: WorkspaceId,
        project: ProjectId,
        model: String,
        effort: String,
        first: Message,
    },
    FactoryFile {
        workspace: WorkspaceId,
        file: FactoryFile,
        commit: String,
    },
    StartReview {
        workspace: WorkspaceId,
        head: String,
    },
    ReviewState {
        workspace: WorkspaceId,
        commit: String,
    },
    StartArbiter {
        workspace: WorkspaceId,
        run: String,
        head: String,
    },
    ArbiterState {
        workspace: WorkspaceId,
        commit: String,
    },
    StopArbiter {
        workspace: WorkspaceId,
    },
    StartCouncil {
        workspace: WorkspaceId,
        run: String,
        head: String,
    },
    CouncilState {
        workspace: WorkspaceId,
        run: String,
        head: String,
    },
    StopCouncil {
        workspace: WorkspaceId,
    },
    StartDirector {
        workspace: WorkspaceId,
        run: String,
        head: String,
    },
    DirectorState {
        workspace: WorkspaceId,
        run: String,
        commit: String,
    },
    StartReleaseManager {
        workspace: WorkspaceId,
        head: String,
    },
    ReleaseManagerState {
        workspace: WorkspaceId,
        commit: String,
    },
    StopReleaseManager {
        workspace: WorkspaceId,
    },
    /// [`Worker::send`].
    Send {
        session: SessionId,
        message: Message,
        only_if_prompts: Option<u64>,
    },
    AlreadyResumed {
        session: SessionId,
        run: RunId,
    },
    ResumeSession {
        session: SessionId,
        project: ProjectId,
        login: String,
        model: String,
        effort: String,
        run: Option<RunId>,
        first: Message,
        comment: Option<u64>,
    },
    /// [`Worker::turn`].
    Turn {
        session: SessionId,
        n: u64,
    },
    /// [`Worker::tail`].
    Tail {
        terminal: TerminalId,
    },
    /// [`Worker::end_sessions`].
    EndSessions {
        workspace: WorkspaceId,
    },
    /// [`Worker::archive`].
    Archive {
        workspace: WorkspaceId,
    },
}

/// One call to a [`FakeWorker`] of [`Worker::advance`], [`Worker::rest`], [`Worker::wake`] or
/// [`Worker::keep`]. These are kept apart from [`Call`], which the fleet's calls fill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostCall {
    /// [`Worker::advance`].
    Advance { workspace: WorkspaceId },
    /// [`Worker::rest`].
    Rest { workspace: WorkspaceId },
    /// [`Worker::wake`].
    Wake { workspace: WorkspaceId },
    /// [`Worker::keep`].
    Keep { workspace: WorkspaceId },
    /// [`HostWorker::tidy`].
    Tidy,
}

/// A worker that answers from a script and records every call, in order.
///
/// Each method answers from its own queue, one answer per call in order; a method whose queue
/// is empty gives its default.
#[derive(Debug, Default)]
pub struct FakeWorker {
    state: Mutex<FakeState>,
}

#[derive(Debug, Default)]
struct FakeState {
    calls: Vec<Call>,
    /// The host calls, each with how many of `calls` had been made before it.
    host_calls: Vec<(usize, HostCall)>,
    merge_base: VecDeque<Result<BaseMerge, WorkerError>>,
    base_merges: Vec<(usize, WorkspaceId, String)>,
    create: VecDeque<Result<WorkspaceId, WorkerError>>,
    start_session: VecDeque<Result<SessionId, WorkerError>>,
    factory_file: VecDeque<Result<FileRead, WorkerError>>,
    start_review: VecDeque<Result<(), WorkerError>>,
    gate_runs: Vec<Option<RunId>>,
    review_starts: Vec<ReviewStart>,
    started_runs: Vec<Option<RunId>>,
    started_suites_elsewhere: Vec<bool>,
    started_providers: Vec<Provider>,
    started_builders: Vec<String>,
    review_state: VecDeque<Result<ReviewRead, WorkerError>>,
    send: VecDeque<Result<u64, SendRefused>>,
    resume_session: VecDeque<Result<Resumed, ResumeRefused>>,
    already_resumed: VecDeque<Result<Option<Resumed>, ResumeRefused>>,
    turn: VecDeque<Result<TurnText, WorkerError>>,
    tail: VecDeque<Result<String, WorkerError>>,
    end_sessions: VecDeque<Result<(), WorkerError>>,
    stop_arbiter: VecDeque<Result<RulingStop, WorkerError>>,
    council_state: VecDeque<Result<CouncilReviewRead, WorkerError>>,
    start_council: VecDeque<Result<(), WorkerError>>,
    council_starts: Vec<CouncilReviewStart>,
    start_release_manager: VecDeque<Result<(), WorkerError>>,
    release_manager_starts: Vec<ReleaseManagerStart>,
    arbiter_starts: Vec<RulingStart>,
    release_manager_state: VecDeque<Result<ReleaseManagerRead, WorkerError>>,
    archive: VecDeque<Result<(), WorkerError>>,
    advance: VecDeque<Result<(), WorkerError>>,
    rest: VecDeque<Result<(), WorkerError>>,
    wake: VecDeque<Result<(), WorkerError>>,
    keep: VecDeque<Result<(), WorkerError>>,
    /// The workspaces the default create made, by machine, tag and name.
    made: Vec<(Target, FactoryTag, String, WorkspaceId)>,
    /// How many messages each session was delivered.
    delivered: BTreeMap<SessionId, u64>,
    /// The workspace each started session belongs to.
    homes: BTreeMap<SessionId, WorkspaceId>,
    /// What `to_remove` answers.
    to_remove: Option<Vec<HostWorkspace>>,
    /// The answers of `room`, one a call; `Ok` when none is left.
    room: VecDeque<Result<(), String>>,
    /// Every call of `room`, with its `gate` argument; a `gate_room` is a `room` for a gate.
    rooms: Vec<bool>,
    /// The run and the gate of every call of `gate_room`.
    gate_rooms: Vec<(RunId, u32)>,
    /// What `host_state` answers.
    host_state: Option<HostState>,
    /// What `host_place` answers for each run.
    places: BTreeMap<RunId, HostPlace>,
    /// Every run `grant` was called for, in order.
    grants: Vec<RunId>,
    /// Every run `revoke` was called for, in order.
    revokes: Vec<RunId>,
    hosts: bool,
    /// Every run `ended` was called for, in order.
    ended: Vec<RunId>,
    /// What `host_place` answers for a run from the call of `grant` for it on.
    after_grant: BTreeMap<RunId, HostPlace>,
    /// What `host_state` answers once a workspace has been created.
    after_create: Option<HostState>,
}

impl FakeState {
    /// Forgets the sessions started in `workspace`, as a real worker does once they are ended.
    fn forget_sessions(&mut self, workspace: WorkspaceId) {
        let gone: Vec<SessionId> = self
            .homes
            .iter()
            .filter(|(_, home)| **home == workspace)
            .map(|(session, _)| *session)
            .collect();
        for session in gone {
            self.homes.remove(&session);
            self.delivered.remove(&session);
        }
    }
}

impl FakeWorker {
    /// A worker with nothing scripted.
    pub fn new() -> Self {
        Self::default()
    }

    /// Every call so far, in order, whether it was answered from the script or not, and
    /// whether it failed.
    pub fn calls(&self) -> Vec<Call> {
        self.lock().calls.clone()
    }

    /// Every call of [`Worker::advance`], [`Worker::rest`], [`Worker::wake`] and
    /// [`Worker::keep`] so far, in order, each with the number of [`FakeWorker::calls`] made
    /// before it, whether it failed or not. They are not in [`FakeWorker::calls`].
    pub fn host_calls(&self) -> Vec<(usize, HostCall)> {
        self.lock().host_calls.clone()
    }

    pub fn on_merge_base(&self, answer: Result<BaseMerge, WorkerError>) -> &Self {
        self.lock().merge_base.push_back(answer);
        self
    }

    pub fn base_merges(&self) -> Vec<(usize, WorkspaceId, String)> {
        self.lock().base_merges.clone()
    }

    /// Queues an answer for [`Worker::create`].
    pub fn on_create(&self, answer: Result<WorkspaceId, WorkerError>) -> &Self {
        self.lock().create.push_back(answer);
        self
    }

    /// Queues an answer for [`Worker::start_session`].
    pub fn on_start_session(&self, answer: Result<SessionId, WorkerError>) -> &Self {
        self.lock().start_session.push_back(answer);
        self
    }

    pub fn on_factory_file(&self, answer: Result<FileRead, WorkerError>) -> &Self {
        self.lock().factory_file.push_back(answer);
        self
    }

    pub fn on_start_review(&self, answer: Result<(), WorkerError>) -> &Self {
        self.lock().start_review.push_back(answer);
        self
    }

    pub fn gate_runs(&self) -> Vec<Option<RunId>> {
        self.lock().gate_runs.clone()
    }

    pub fn review_starts(&self) -> Vec<ReviewStart> {
        self.lock().review_starts.clone()
    }

    pub fn started_runs(&self) -> Vec<Option<RunId>> {
        self.lock().started_runs.clone()
    }

    pub fn started_suites_elsewhere(&self) -> Vec<bool> {
        self.lock().started_suites_elsewhere.clone()
    }

    pub fn started_providers(&self) -> Vec<Provider> {
        self.lock().started_providers.clone()
    }

    pub fn started_builders(&self) -> Vec<String> {
        self.lock().started_builders.clone()
    }

    pub fn on_review_state(&self, answer: Result<ReviewState, WorkerError>) -> &Self {
        self.on_review_read(answer.map(ReviewRead::from))
    }

    pub fn on_review_read(&self, answer: Result<ReviewRead, WorkerError>) -> &Self {
        self.lock().review_state.push_back(answer);
        self
    }

    /// Queues an answer for [`Worker::send`].
    pub fn on_send(&self, answer: Result<u64, SendRefused>) -> &Self {
        self.lock().send.push_back(answer);
        self
    }

    pub fn on_already_resumed(&self, answer: Result<Option<Resumed>, ResumeRefused>) -> &Self {
        self.lock().already_resumed.push_back(answer);
        self
    }

    pub fn on_resume_session(&self, answer: Result<Resumed, ResumeRefused>) -> &Self {
        self.lock().resume_session.push_back(answer);
        self
    }

    /// Queues an answer for [`Worker::turn`].
    pub fn on_turn(&self, answer: Result<TurnText, WorkerError>) -> &Self {
        self.lock().turn.push_back(answer);
        self
    }

    pub fn fail_next_turn(&self, error: WorkerError) -> &Self {
        self.lock().turn.push_front(Err(error));
        self
    }

    /// Queues an answer for [`Worker::tail`].
    pub fn on_tail(&self, answer: Result<String, WorkerError>) -> &Self {
        self.lock().tail.push_back(answer);
        self
    }

    /// Queues an answer for [`Worker::end_sessions`].
    pub fn on_end_sessions(&self, answer: Result<(), WorkerError>) -> &Self {
        self.lock().end_sessions.push_back(answer);
        self
    }

    pub fn on_stop_arbiter(&self, answer: Result<RulingStop, WorkerError>) -> &Self {
        self.lock().stop_arbiter.push_back(answer);
        self
    }

    pub fn on_start_council(&self, answer: Result<(), WorkerError>) -> &Self {
        self.lock().start_council.push_back(answer);
        self
    }

    pub fn council_starts(&self) -> Vec<CouncilReviewStart> {
        self.lock().council_starts.clone()
    }

    pub fn on_start_release_manager(&self, answer: Result<(), WorkerError>) -> &Self {
        self.lock().start_release_manager.push_back(answer);
        self
    }

    pub fn arbiter_starts(&self) -> Vec<RulingStart> {
        self.lock().arbiter_starts.clone()
    }

    pub fn release_manager_starts(&self) -> Vec<ReleaseManagerStart> {
        self.lock().release_manager_starts.clone()
    }

    pub fn on_release_manager_state(
        &self,
        answer: Result<ReleaseManagerRead, WorkerError>,
    ) -> &Self {
        self.lock().release_manager_state.push_back(answer);
        self
    }

    pub fn on_council_state(&self, answer: Result<CouncilReviewRead, WorkerError>) -> &Self {
        self.lock().council_state.push_back(answer);
        self
    }

    /// Queues an answer for [`Worker::archive`].
    pub fn on_archive(&self, answer: Result<(), WorkerError>) -> &Self {
        self.lock().archive.push_back(answer);
        self
    }

    /// Queues an answer for [`Worker::advance`].
    pub fn on_advance(&self, answer: Result<(), WorkerError>) -> &Self {
        self.lock().advance.push_back(answer);
        self
    }

    /// Queues an answer for [`Worker::rest`].
    pub fn on_rest(&self, answer: Result<(), WorkerError>) -> &Self {
        self.lock().rest.push_back(answer);
        self
    }

    /// Queues an answer for [`Worker::wake`].
    pub fn on_wake(&self, answer: Result<(), WorkerError>) -> &Self {
        self.lock().wake.push_back(answer);
        self
    }

    /// What [`HostWorker::to_remove`] answers from now on.
    pub fn on_to_remove(&self, left: Option<Vec<HostWorkspace>>) -> &Self {
        self.lock().to_remove = left;
        self
    }

    /// Queues an answer for [`Worker::keep`].
    pub fn on_keep(&self, answer: Result<(), WorkerError>) -> &Self {
        self.lock().keep.push_back(answer);
        self
    }

    pub fn takes_hosts(&self) -> &Self {
        self.lock().hosts = true;
        self
    }

    /// Queues an answer for [`HostWorker::room`]; once none is left it answers `Ok`.
    pub fn on_room(&self, answer: Result<(), String>) -> &Self {
        self.lock().room.push_back(answer);
        self
    }

    /// What [`HostWorker::host_state`] answers from now on.
    pub fn on_host_state(&self, state: Option<HostState>) -> &Self {
        self.lock().host_state = state;
        self
    }

    /// What [`HostWorker::host_place`] answers for `run` from now on.
    pub fn on_host_place(&self, run: &RunId, place: HostPlace) -> &Self {
        self.lock().places.insert(run.clone(), place);
        self
    }

    /// What [`HostWorker::host_place`] answers for `run` once [`HostWorker::grant`] was called for it:
    /// a retry that was sent.
    pub fn on_place_after_grant(&self, run: &RunId, place: HostPlace) -> &Self {
        self.lock().after_grant.insert(run.clone(), place);
        self
    }

    /// What [`HostWorker::host_state`] answers once a workspace has been created.
    pub fn on_host_state_after_create(&self, state: HostState) -> &Self {
        self.lock().after_create = Some(state);
        self
    }

    /// The `gate` argument of every call of [`HostWorker::room`], in order.
    pub fn rooms(&self) -> Vec<bool> {
        self.lock().rooms.clone()
    }

    /// The run and the gate of every call of [`HostWorker::gate_room`], in order.
    pub fn gate_rooms(&self) -> Vec<(RunId, u32)> {
        self.lock().gate_rooms.clone()
    }

    /// Every run [`HostWorker::ended`] was called for, in order.
    pub fn ended_runs(&self) -> Vec<RunId> {
        self.lock().ended.clone()
    }

    /// Every run [`HostWorker::revoke`] was called for, in order.
    pub fn revokes(&self) -> Vec<RunId> {
        self.lock().revokes.clone()
    }

    /// Every run [`HostWorker::grant`] was called for, in order.
    pub fn grants(&self) -> Vec<RunId> {
        self.lock().grants.clone()
    }

    /// Records `call` and answers from its own queue, `Ok` when that is empty.
    fn host_call(&self, call: HostCall) -> Result<(), WorkerError> {
        let mut state = self.lock();
        let before = state.calls.len();
        state.host_calls.push((before, call));
        let queue = match call {
            HostCall::Advance { .. } => &mut state.advance,
            HostCall::Rest { .. } => &mut state.rest,
            HostCall::Wake { .. } => &mut state.wake,
            HostCall::Keep { .. } => &mut state.keep,
            HostCall::Tidy => return Ok(()),
        };
        queue.pop_front().unwrap_or(Ok(()))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, FakeState> {
        lock(&self.state)
    }
}

impl Worker for FakeWorker {
    fn create(&self, target: Target, request: CreateWorkspace) -> Result<WorkspaceId, WorkerError> {
        let mut state = self.lock();
        state.calls.push(Call::Create {
            target,
            request: request.clone(),
        });
        if let Some(after) = state.after_create.take() {
            state.host_state = Some(after);
        }
        if !state.hosts {
            fleet_machine(target)?;
        }
        if let Some(answer) = state.create.pop_front() {
            return answer;
        }
        let known = state.made.iter().find(|(on, tag, name, _)| {
            *on == target && *tag == request.tag && *name == request.name
        });
        if let Some((_, _, _, made)) = known {
            return Ok(*made);
        }
        let made = WorkspaceId::random();
        state.made.push((target, request.tag, request.name, made));
        Ok(made)
    }

    fn start_session(
        &self,
        workspace: WorkspaceId,
        start: FactoryStart,
        first: Message,
    ) -> Result<SessionId, WorkerError> {
        let mut state = self.lock();
        state.started_runs.push(start.run);
        state.started_suites_elsewhere.push(start.suite_elsewhere);
        state.started_providers.push(start.provider);
        state.started_builders.push(start.builder);
        state.calls.push(Call::StartSession {
            workspace,
            project: start.project,
            login: start.login,
            model: start.model,
            effort: start.effort,
            first,
        });
        let answer = state
            .start_session
            .pop_front()
            .unwrap_or_else(|| Ok(SessionId::random()));
        if let Ok(session) = &answer {
            state.delivered.insert(*session, 1);
            state.homes.insert(*session, workspace);
        }
        answer
    }

    fn start_gate_session(
        &self,
        workspace: WorkspaceId,
        start: GateStart,
        first: Message,
    ) -> Result<SessionId, WorkerError> {
        let mut state = self.lock();
        state.gate_runs.push(start.run);
        state.calls.push(Call::StartGateSession {
            workspace,
            project: start.project,
            model: start.model,
            effort: start.effort,
            first,
        });
        let answer = state
            .start_session
            .pop_front()
            .unwrap_or_else(|| Ok(SessionId::random()));
        if let Ok(session) = &answer {
            state.delivered.insert(*session, 1);
            state.homes.insert(*session, workspace);
        }
        answer
    }

    fn factory_file(
        &self,
        workspace: WorkspaceId,
        file: FactoryFile,
        commit: &str,
    ) -> Result<FileRead, WorkerError> {
        let mut state = self.lock();
        state.calls.push(Call::FactoryFile {
            workspace,
            file,
            commit: commit.to_owned(),
        });
        state
            .factory_file
            .pop_front()
            .unwrap_or_else(|| Ok(FileRead::default()))
    }

    fn start_review(&self, workspace: WorkspaceId, start: ReviewStart) -> Result<(), WorkerError> {
        let mut state = self.lock();
        state.calls.push(Call::StartReview {
            workspace,
            head: start.review.head.clone(),
        });
        state.review_starts.push(start);
        state.start_review.pop_front().unwrap_or(Ok(()))
    }

    fn review_state(
        &self,
        workspace: WorkspaceId,
        commit: &str,
    ) -> Result<ReviewRead, WorkerError> {
        let mut state = self.lock();
        state.calls.push(Call::ReviewState {
            workspace,
            commit: commit.to_owned(),
        });
        state
            .review_state
            .pop_front()
            .unwrap_or(Ok(ReviewRead::from(ReviewState::Running)))
    }

    fn start_arbiter(&self, workspace: WorkspaceId, start: RulingStart) -> Result<(), WorkerError> {
        let mut state = self.lock();
        state.calls.push(Call::StartArbiter {
            workspace,
            run: start.run.clone(),
            head: start.head.clone(),
        });
        state.arbiter_starts.push(start);
        Ok(())
    }

    fn arbiter_state(
        &self,
        workspace: WorkspaceId,
        commit: &str,
    ) -> Result<RulingRead, WorkerError> {
        self.lock().calls.push(Call::ArbiterState {
            workspace,
            commit: commit.to_owned(),
        });
        Ok(RulingRead::from(RulingState::Running))
    }

    fn stop_arbiter(&self, workspace: WorkspaceId) -> Result<RulingStop, WorkerError> {
        let mut state = self.lock();
        state.calls.push(Call::StopArbiter { workspace });
        state
            .stop_arbiter
            .pop_front()
            .unwrap_or(Ok(RulingStop::Finished))
    }

    fn start_council(
        &self,
        workspace: WorkspaceId,
        start: CouncilReviewStart,
    ) -> Result<(), WorkerError> {
        let mut state = self.lock();
        state.calls.push(Call::StartCouncil {
            workspace,
            run: start.run.clone(),
            head: start.head.clone(),
        });
        state.council_starts.push(start);
        state.start_council.pop_front().unwrap_or(Ok(()))
    }

    fn council_state(
        &self,
        workspace: WorkspaceId,
        run: &str,
        head: &str,
    ) -> Result<CouncilReviewRead, WorkerError> {
        let mut state = self.lock();
        state.calls.push(Call::CouncilState {
            workspace,
            run: run.to_owned(),
            head: head.to_owned(),
        });
        state
            .council_state
            .pop_front()
            .unwrap_or(Ok(CouncilReviewRead::Running))
    }

    fn stop_council(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.lock().calls.push(Call::StopCouncil { workspace });
        Ok(())
    }

    fn start_director(
        &self,
        workspace: WorkspaceId,
        start: DirectorStart,
    ) -> Result<(), WorkerError> {
        self.lock().calls.push(Call::StartDirector {
            workspace,
            run: start.run,
            head: start.head,
        });
        Ok(())
    }

    fn director_state(
        &self,
        workspace: WorkspaceId,
        run: &str,
        commit: &str,
    ) -> Result<DirectorRead, WorkerError> {
        self.lock().calls.push(Call::DirectorState {
            workspace,
            run: run.to_owned(),
            commit: commit.to_owned(),
        });
        Ok(DirectorRead::from(DirectorState::Running))
    }

    fn start_release_manager(
        &self,
        workspace: WorkspaceId,
        start: ReleaseManagerStart,
    ) -> Result<(), WorkerError> {
        let mut state = self.lock();
        state.calls.push(Call::StartReleaseManager {
            workspace,
            head: start.head.clone(),
        });
        state.release_manager_starts.push(start);
        state.start_release_manager.pop_front().unwrap_or(Ok(()))
    }

    fn release_manager_state(
        &self,
        workspace: WorkspaceId,
        commit: &str,
    ) -> Result<ReleaseManagerRead, WorkerError> {
        let mut state = self.lock();
        state.calls.push(Call::ReleaseManagerState {
            workspace,
            commit: commit.to_owned(),
        });
        state
            .release_manager_state
            .pop_front()
            .unwrap_or(Ok(ReleaseManagerRead::from(ReleaseManagerState::Running)))
    }

    fn stop_release_manager(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.lock()
            .calls
            .push(Call::StopReleaseManager { workspace });
        Ok(())
    }

    fn merge_base(&self, workspace: WorkspaceId, base: &str) -> Result<BaseMerge, WorkerError> {
        let mut state = self.lock();
        let before = state.calls.len();
        state.base_merges.push((before, workspace, base.to_owned()));
        state
            .merge_base
            .pop_front()
            .unwrap_or(Ok(BaseMerge::NotNeeded))
    }

    fn send(
        &self,
        session: SessionId,
        message: Message,
        only_if_prompts: Option<u64>,
    ) -> Result<u64, SendRefused> {
        let mut state = self.lock();
        state.calls.push(Call::Send {
            session,
            message,
            only_if_prompts,
        });
        let before = state.delivered.get(&session).copied();
        let answer = state
            .send
            .pop_front()
            .unwrap_or(match (before, only_if_prompts) {
                (None, _) => Err(SendRefused::NoSuchSession),
                (Some(before), Some(k)) if before > k => {
                    Err(SendRefused::CountRose { now: before })
                }
                (Some(before), _) => Ok(before),
            });
        if answer.is_ok() {
            // Only a session the fake knows is counted: a scripted answer never brings back
            // one that was ended, archived or never started.
            if let Some(n) = state.delivered.get_mut(&session) {
                *n += 1;
            }
        }
        answer
    }

    fn already_resumed(
        &self,
        session: SessionId,
        run: &RunId,
    ) -> Result<Option<Resumed>, ResumeRefused> {
        let mut state = self.lock();
        state.calls.push(Call::AlreadyResumed {
            session,
            run: run.clone(),
        });
        state.already_resumed.pop_front().unwrap_or(Ok(None))
    }

    fn resume_session(
        &self,
        session: SessionId,
        start: FactoryStart,
        first: Message,
        comment: Option<u64>,
    ) -> Result<Resumed, ResumeRefused> {
        let mut state = self.lock();
        state.started_suites_elsewhere.push(start.suite_elsewhere);
        state.started_providers.push(start.provider);
        state.started_builders.push(start.builder);
        state.calls.push(Call::ResumeSession {
            session,
            project: start.project,
            login: start.login,
            model: start.model,
            effort: start.effort,
            run: start.run,
            first,
            comment,
        });
        state
            .resume_session
            .pop_front()
            .unwrap_or(Err(ResumeRefused::Unknown(
                "the fake knows no session to resume".into(),
            )))
    }

    fn turn(&self, session: SessionId, n: u64) -> Result<TurnText, WorkerError> {
        let mut state = self.lock();
        state.calls.push(Call::Turn { session, n });
        state.turn.pop_front().unwrap_or_else(|| {
            Ok(TurnText {
                message: String::new(),
                question: None,
                api_error: None,
            })
        })
    }

    fn tail(&self, terminal: TerminalId) -> Result<String, WorkerError> {
        let mut state = self.lock();
        state.calls.push(Call::Tail { terminal });
        state.tail.pop_front().unwrap_or_else(|| Ok(String::new()))
    }

    fn end_sessions(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        let mut state = self.lock();
        state.calls.push(Call::EndSessions { workspace });
        let answer = state.end_sessions.pop_front().unwrap_or(Ok(()));
        if answer.is_ok() {
            state.forget_sessions(workspace);
        }
        answer
    }

    fn archive(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        let mut state = self.lock();
        state.calls.push(Call::Archive { workspace });
        let answer = state.archive.pop_front().unwrap_or(Ok(()));
        if answer.is_ok() {
            state.made.retain(|(_, _, _, made)| *made != workspace);
            state.forget_sessions(workspace);
        }
        answer
    }

    fn advance(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.host_call(HostCall::Advance { workspace })
    }

    fn rest(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.host_call(HostCall::Rest { workspace })
    }

    fn wake(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.host_call(HostCall::Wake { workspace })
    }

    fn keep(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.host_call(HostCall::Keep { workspace })
    }

    fn host(&self) -> Option<&dyn HostWorker> {
        Some(self)
    }
}

impl HostWorker for FakeWorker {
    fn kind(&self) -> HostKind {
        HostKind::Vims
    }

    fn owns_workspace(&self, _id: WorkspaceId) -> bool {
        false
    }

    fn owns_terminal(&self, _id: TerminalId) -> bool {
        false
    }

    fn owns_session(&self, _id: SessionId) -> bool {
        false
    }

    fn tidy(&self) {
        let _ = self.host_call(HostCall::Tidy);
    }

    fn to_remove(&self) -> Option<Vec<HostWorkspace>> {
        self.lock().to_remove.clone()
    }

    fn room(&self, gate: bool) -> Result<(), String> {
        let mut state = self.lock();
        state.rooms.push(gate);
        state.room.pop_front().unwrap_or(Ok(()))
    }

    fn gate_room(&self, run: &RunId, k: u32) -> Result<(), String> {
        self.lock().gate_rooms.push((run.clone(), k));
        self.room(true)
    }

    fn host_state(&self) -> Option<HostState> {
        self.lock().host_state.clone()
    }

    fn host_place(&self, run: &RunId) -> Option<HostPlace> {
        self.lock().places.get(run).cloned()
    }

    fn grant(&self, run: &RunId) {
        let mut state = self.lock();
        state.grants.push(run.clone());
        if let Some(place) = state.after_grant.remove(run) {
            state.places.insert(run.clone(), place);
        }
    }

    fn revoke(&self, run: &RunId) {
        self.lock().revokes.push(run.clone());
    }

    fn ended(&self, run: &RunId) {
        self.lock().ended.push(run.clone());
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use foundry_proto::factory::{
        AccountKind, AccountStatus, FactoryBody, FactoryRecord, IdentityKey, Plan, Provider,
    };
    use foundry_proto::ids::AccountId;

    use super::*;
    use crate::factory::runs::testing::{Revise, sample, session_record, workspace_record};
    use crate::test_log::Logged;

    fn id(n: u128) -> uuid::Uuid {
        uuid::Uuid::from_u128(n)
    }

    fn machine(n: u128) -> MachineId {
        MachineId(id(n))
    }

    fn project(n: u128) -> ProjectId {
        ProjectId(id(n))
    }

    fn msg(line: &str) -> Message {
        Message {
            line: line.into(),
            body: None,
        }
    }

    fn request(name: &str, run: &str) -> CreateWorkspace {
        CreateWorkspace {
            project: project(1),
            name: name.into(),
            checkout: Checkout::NewBranch {
                base: "main".into(),
                branch: None,
            },
            setup: Setup::None,
            tag: FactoryTag {
                project: project(1),
                run: run.into(),
            },
            turn_mode: Default::default(),
            login: None,
        }
    }

    fn start() -> FactoryStart {
        FactoryStart {
            builder: String::new(),
            project: project(1),
            login: "bot".into(),
            model: "m".into(),
            effort: "high".into(),
            run: None,
            suite_elsewhere: false,
            provider: foundry_proto::factory::Provider::Claude,
        }
    }

    fn terminal_record(
        owner: MachineId,
        deleted: bool,
        tid: u128,
        state: TerminalState,
        exit_code: Option<i32>,
    ) -> Record<Terminal> {
        Record {
            owner,
            version: 1,
            deleted,
            body: Terminal {
                id: TerminalId(id(tid)),
                workspace: WorkspaceId(id(1)),
                state,
                exit_code,
            },
        }
    }

    fn turn_of(sid: u128, wid: u128) -> SessionTurn {
        SessionTurn {
            session: SessionId(id(sid)),
            workspace: WorkspaceId(id(wid)),
            project: project(1),
            turn: 2,
            prompts: 3,
            question: false,
        }
    }

    fn open() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("foundry.db")).unwrap();
        (dir, store)
    }

    #[test]
    fn the_fake_records_each_call_in_order() {
        let fake = FakeWorker::new();
        let m = machine(1);
        let ws = WorkspaceId(id(5));
        let asked = SessionId(id(6));
        let term = TerminalId(id(7));
        fake.archive(ws).unwrap();
        fake.tail(term).unwrap();
        let req = request("a", "r1");
        fake.create(Target::Machine(m), req.clone()).unwrap();
        fake.turn(asked, 3).unwrap();
        let sess = fake.start_session(ws, start(), msg("go")).unwrap();
        fake.end_sessions(ws).unwrap();
        fake.on_send(Ok(1));
        fake.send(sess, msg("hi"), Some(2)).unwrap();
        assert_eq!(
            fake.calls(),
            vec![
                Call::Archive { workspace: ws },
                Call::Tail { terminal: term },
                Call::Create {
                    target: Target::Machine(m),
                    request: req
                },
                Call::Turn {
                    session: asked,
                    n: 3
                },
                Call::StartSession {
                    workspace: ws,
                    project: project(1),
                    login: "bot".into(),
                    model: "m".into(),
                    effort: "high".into(),
                    first: msg("go"),
                },
                Call::EndSessions { workspace: ws },
                Call::Send {
                    session: sess,
                    message: msg("hi"),
                    only_if_prompts: Some(2)
                },
            ]
        );
    }

    #[test]
    fn the_fake_refuses_a_host_create_naming_the_kind_and_records_it() {
        let fake = FakeWorker::new();
        let host = Target::Host(HostKind::Vims);
        let req = request("a", "r1");
        let Err(WorkerError::Failed(said)) = fake.create(host, req.clone()) else {
            panic!("a host create is refused");
        };
        assert!(said.contains("vims"), "{said}");
        assert_eq!(
            fake.calls(),
            vec![Call::Create {
                target: host,
                request: req
            }]
        );
        // A queued answer does not make a host create succeed, and is left for the next call.
        let scripted = WorkspaceId(id(9));
        fake.on_create(Ok(scripted));
        let Err(WorkerError::Failed(said)) = fake.create(host, request("a", "r1")) else {
            panic!("a host create is refused whatever is queued");
        };
        assert!(said.contains("vims"), "{said}");
        let m = Target::Machine(machine(1));
        assert_eq!(fake.create(m, request("a", "r1")), Ok(scripted));
    }

    #[test]
    fn the_fleet_machine_of_a_host_is_a_refusal_naming_the_kind() {
        let m = machine(1);
        assert_eq!(fleet_machine(Target::Machine(m)), Ok(m));
        let Err(WorkerError::Failed(said)) = fleet_machine(Target::Host(HostKind::Vims)) else {
            panic!("a host is refused");
        };
        assert!(said.contains("vims"), "{said}");
    }

    #[test]
    fn the_fake_records_the_four_host_calls_apart_from_its_calls() {
        let fake = FakeWorker::new();
        let ws = WorkspaceId(id(5));
        let other = WorkspaceId(id(6));
        fake.archive(ws).unwrap();
        fake.advance(ws).unwrap();
        fake.rest(ws).unwrap();
        fake.archive(other).unwrap();
        fake.wake(other).unwrap();
        fake.keep(ws).unwrap();
        assert_eq!(
            fake.calls(),
            vec![
                Call::Archive { workspace: ws },
                Call::Archive { workspace: other }
            ]
        );
        assert_eq!(
            fake.host_calls(),
            vec![
                (1, HostCall::Advance { workspace: ws }),
                (1, HostCall::Rest { workspace: ws }),
                (2, HostCall::Wake { workspace: other }),
                (2, HostCall::Keep { workspace: ws }),
            ]
        );
    }

    #[test]
    fn each_host_call_answers_from_its_own_queue_and_a_failed_one_is_recorded_too() {
        let fake = FakeWorker::new();
        let ws = WorkspaceId(id(5));
        let no = |what: &str| Err(WorkerError::Failed(what.into()));
        fake.on_advance(no("advance"))
            .on_rest(no("rest"))
            .on_wake(no("wake"))
            .on_keep(no("keep"));
        assert_eq!(fake.keep(ws), no("keep"));
        assert_eq!(fake.wake(ws), no("wake"));
        assert_eq!(fake.rest(ws), no("rest"));
        assert_eq!(fake.advance(ws), no("advance"));
        for answer in [
            fake.advance(ws),
            fake.rest(ws),
            fake.wake(ws),
            fake.keep(ws),
        ] {
            assert_eq!(answer, Ok(()));
        }
        assert_eq!(fake.host_calls().len(), 8);
    }

    #[test]
    fn a_failed_call_is_recorded_too() {
        let fake = FakeWorker::new();
        let ws = WorkspaceId(id(5));
        fake.on_archive(Err(WorkerError::Unreachable("down".into())));
        assert_eq!(
            fake.archive(ws),
            Err(WorkerError::Unreachable("down".into()))
        );
        assert_eq!(fake.calls(), vec![Call::Archive { workspace: ws }]);
    }

    #[test]
    fn scripted_answers_come_in_order_then_the_default() {
        let fake = FakeWorker::new();
        let ws = WorkspaceId(id(5));
        fake.on_end_sessions(Err(WorkerError::Failed("one".into())))
            .on_end_sessions(Err(WorkerError::Failed("two".into())));
        assert_eq!(
            fake.end_sessions(ws),
            Err(WorkerError::Failed("one".into()))
        );
        assert_eq!(
            fake.end_sessions(ws),
            Err(WorkerError::Failed("two".into()))
        );
        assert_eq!(fake.end_sessions(ws), Ok(()));
        let term = TerminalId(id(7));
        fake.on_tail(Ok("out".into()));
        assert_eq!(fake.tail(term), Ok("out".into()));
        assert_eq!(fake.tail(term), Ok(String::new()));
    }

    #[test]
    fn an_unscripted_method_gives_its_default() {
        let fake = FakeWorker::new();
        let sess = SessionId(id(6));
        assert_eq!(
            fake.turn(sess, 1),
            Ok(TurnText {
                message: String::new(),
                question: None,
                api_error: None
            })
        );
        assert_eq!(fake.tail(TerminalId(id(7))), Ok(String::new()));
        assert_eq!(fake.archive(WorkspaceId(id(5))), Ok(()));
        let a = fake.start_session(WorkspaceId(id(5)), start(), msg("x"));
        let b = fake.start_session(WorkspaceId(id(5)), start(), msg("x"));
        assert_ne!(a.unwrap(), b.unwrap());
    }

    #[test]
    fn a_second_default_create_with_the_same_tag_and_name_answers_the_first() {
        let fake = FakeWorker::new();
        let m = machine(1);
        let first = fake.create(Target::Machine(m), request("a", "r1")).unwrap();
        assert_eq!(
            fake.create(Target::Machine(m), request("a", "r1")).unwrap(),
            first
        );
        assert_ne!(
            fake.create(Target::Machine(m), request("b", "r1")).unwrap(),
            first
        );
        assert_ne!(
            fake.create(Target::Machine(m), request("a", "r2")).unwrap(),
            first
        );
    }

    #[test]
    fn a_scripted_create_is_not_made_the_first_of_its_tag() {
        let fake = FakeWorker::new();
        let m = machine(1);
        let scripted = WorkspaceId(id(9));
        fake.on_create(Ok(scripted));
        assert_eq!(
            fake.create(Target::Machine(m), request("a", "r1")).unwrap(),
            scripted
        );
        let fresh = fake.create(Target::Machine(m), request("a", "r1")).unwrap();
        assert_ne!(fresh, scripted, "the scripted answer answered one call");
        assert_eq!(
            fake.create(Target::Machine(m), request("a", "r1")).unwrap(),
            fresh
        );
    }

    #[test]
    fn a_default_create_is_per_machine_and_forgets_an_archived_workspace() {
        let fake = FakeWorker::new();
        let (a, b) = (machine(1), machine(2));
        let first = fake.create(Target::Machine(a), request("a", "r1")).unwrap();
        let elsewhere = fake.create(Target::Machine(b), request("a", "r1")).unwrap();
        assert_ne!(elsewhere, first);
        assert_eq!(
            fake.create(Target::Machine(a), request("a", "r1")).unwrap(),
            first
        );
        fake.archive(first).unwrap();
        let again = fake.create(Target::Machine(a), request("a", "r1")).unwrap();
        assert_ne!(again, first);
        assert_eq!(
            fake.create(Target::Machine(b), request("a", "r1")).unwrap(),
            elsewhere
        );
    }

    #[test]
    fn a_failed_archive_does_not_forget_the_workspace() {
        let fake = FakeWorker::new();
        let m = machine(1);
        let first = fake.create(Target::Machine(m), request("a", "r1")).unwrap();
        fake.on_archive(Err(WorkerError::Failed("no".into())));
        assert!(fake.archive(first).is_err());
        assert_eq!(
            fake.create(Target::Machine(m), request("a", "r1")).unwrap(),
            first
        );
    }

    #[test]
    fn the_default_send_refuses_a_session_it_never_started_and_a_count_that_rose() {
        let fake = FakeWorker::new();
        let ws = WorkspaceId(id(5));
        assert_eq!(
            fake.send(SessionId(id(6)), msg("a"), None),
            Err(SendRefused::NoSuchSession)
        );
        let sess = fake.start_session(ws, start(), msg("go")).unwrap();
        assert_eq!(
            fake.send(sess, msg("a"), Some(0)),
            Err(SendRefused::CountRose { now: 1 })
        );
        assert_eq!(fake.send(sess, msg("a"), Some(1)), Ok(1));
        assert_eq!(
            fake.send(sess, msg("a"), Some(1)),
            Err(SendRefused::CountRose { now: 2 })
        );
        assert_eq!(fake.send(sess, msg("a"), None), Ok(2));
    }

    #[test]
    fn the_default_send_answers_the_count_of_messages_delivered_before() {
        let fake = FakeWorker::new();
        let ws = WorkspaceId(id(5));
        let sess = fake.start_session(ws, start(), msg("go")).unwrap();
        assert_eq!(fake.send(sess, msg("a"), None), Ok(1));
        assert_eq!(fake.send(sess, msg("b"), None), Ok(2));
    }

    #[test]
    fn a_refused_send_is_not_counted() {
        let fake = FakeWorker::new();
        let ws = WorkspaceId(id(5));
        let sess = fake.start_session(ws, start(), msg("go")).unwrap();
        fake.on_send(Err(SendRefused::NotIdle));
        assert_eq!(fake.send(sess, msg("a"), None), Err(SendRefused::NotIdle));
        // The refusal delivered nothing, so a send after it still follows the start alone.
        assert_eq!(fake.send(sess, msg("a"), None), Ok(1));
        assert_eq!(fake.send(sess, msg("b"), None), Ok(2));
        assert_eq!(fake.calls().len(), 4);
    }

    #[test]
    fn ending_a_workspaces_sessions_makes_a_later_default_send_find_none() {
        let fake = FakeWorker::new();
        let (ws, other) = (WorkspaceId(id(5)), WorkspaceId(id(6)));
        let sess = fake.start_session(ws, start(), msg("go")).unwrap();
        let kept = fake.start_session(other, start(), msg("go")).unwrap();
        fake.on_end_sessions(Err(WorkerError::Failed("no".into())));
        assert!(fake.end_sessions(ws).is_err());
        assert_eq!(fake.send(sess, msg("a"), None), Ok(1));
        fake.end_sessions(ws).unwrap();
        assert_eq!(
            fake.send(sess, msg("a"), None),
            Err(SendRefused::NoSuchSession)
        );
        assert_eq!(fake.send(kept, msg("a"), None), Ok(1));
    }

    #[test]
    fn archiving_a_workspace_makes_a_later_default_send_find_none() {
        let fake = FakeWorker::new();
        let ws = WorkspaceId(id(5));
        let sess = fake.start_session(ws, start(), msg("go")).unwrap();
        fake.on_start_session(Ok(SessionId(id(77))));
        let scripted = fake.start_session(ws, start(), msg("go")).unwrap();
        fake.on_archive(Err(WorkerError::Failed("no".into())));
        assert!(fake.archive(ws).is_err());
        assert_eq!(fake.send(sess, msg("a"), None), Ok(1));
        fake.archive(ws).unwrap();
        assert_eq!(
            fake.send(sess, msg("a"), None),
            Err(SendRefused::NoSuchSession)
        );
        assert_eq!(
            fake.send(scripted, msg("a"), None),
            Err(SendRefused::NoSuchSession)
        );
    }

    #[test]
    fn the_guards_answer_the_generation_or_a_loss() {
        assert_eq!(AlwaysHeld(7).check(), Ok(7));
        assert!(Lost.check().is_err());
    }

    #[test]
    fn a_host_target_reads_as_offline_never_unreachable_and_holding_nothing() {
        let m = machine(1);
        let held = MachineHeld {
            logins: vec!["bot".into()],
            skill: false,
            ..Default::default()
        };
        let view = StoreView::builder()
            .online(m)
            .unreachable(machine(2), Duration::from_secs(90))
            .held(m, held.clone())
            .held(machine(2), held.clone())
            .build();
        let host = Target::Host(HostKind::Vims);
        assert!(!view.online(host));
        assert_eq!(view.unreachable_for(host), Duration::ZERO);
        assert!(view.held(host).is_none());
        assert!(view.online(Target::Machine(m)));
        assert_eq!(
            view.unreachable_for(Target::Machine(machine(2))),
            Duration::from_secs(90)
        );
        assert_eq!(view.held(Target::Machine(m)), Some(&held));
    }

    #[test]
    fn the_view_answers_workspace_named_as_a_dyn_fleet_view() {
        let m = machine(1);
        let view = StoreView::builder()
            .workspace(
                workspace_record(m, WorkspaceId(id(10)), "run")
                    .with(|w| w.project = project(1))
                    .gone(),
            )
            .workspace(
                workspace_record(m, WorkspaceId(id(11)), "run")
                    .with(|w| w.project = project(1))
                    .at(2),
            )
            .build();
        let dynamic: &dyn FleetView = &view;
        assert_eq!(
            dynamic.workspace_named(project(1), "run").unwrap().body.id,
            WorkspaceId(id(11))
        );
        assert_eq!(dynamic.workspaces_named(project(1), "run").len(), 1);
        assert!(dynamic.workspace_named(project(2), "run").is_none());
    }

    #[test]
    fn workspace_named_ignores_an_archived_workspace() {
        let m = machine(1);
        let view = StoreView::builder()
            .workspace(
                workspace_record(m, WorkspaceId(id(10)), "run")
                    .with(|w| w.project = project(1))
                    .gone(),
            )
            .workspace(
                workspace_record(m, WorkspaceId(id(11)), "run")
                    .with(|w| w.project = project(1))
                    .at(2),
            )
            .workspace(
                workspace_record(m, WorkspaceId(id(12)), "run")
                    .with(|w| w.project = project(2))
                    .at(3),
            )
            .build();
        let found = view.workspace_named(project(1), "run").unwrap();
        assert_eq!(found.body.id, WorkspaceId(id(11)));
        assert_eq!(
            view.workspace_named(project(2), "run").unwrap().body.id,
            WorkspaceId(id(12))
        );
        assert!(view.workspace_named(project(3), "run").is_none());

        let only_archived = StoreView::builder()
            .workspace(
                workspace_record(m, WorkspaceId(id(10)), "run")
                    .with(|w| w.project = project(1))
                    .gone(),
            )
            .build();
        assert!(only_archived.workspace_named(project(1), "run").is_none());
    }

    mod live_workspaces {
        use super::*;

        #[test]
        fn a_projects_live_factory_workspaces_are_listed_and_no_other() {
            let m = machine(1);
            let at = |n: u128, name: &str| {
                workspace_record(m, WorkspaceId(id(n)), name).with(|w| w.project = project(1))
            };
            let view = StoreView::builder()
                .workspace(at(10, "fac/8-1-s1"))
                .workspace(at(11, "fac/8-1"))
                .workspace(at(12, "fac/9-1-s2").gone())
                .workspace(at(13, "my-branch"))
                .workspace(at(14, "fac/7-1-s1").with(|w| w.project = project(2)))
                .build();
            let listed = |view: &dyn FleetView, project| {
                let mut names: Vec<String> = view
                    .live_workspaces(project)
                    .into_iter()
                    .map(|record| record.body.name.clone())
                    .collect();
                names.sort();
                names
            };
            assert_eq!(listed(&view, project(1)), ["fac/8-1", "fac/8-1-s1"]);
            assert_eq!(listed(&view, project(2)), ["fac/7-1-s1"]);
            assert!(listed(&view, project(3)).is_empty());
        }
    }

    #[test]
    fn workspace_named_finds_a_factory_workspace_whose_record_arrived_after_its_create() {
        let (_dir, mut store) = open();
        let m = machine(1);
        let fake = FakeWorker::new();
        let made = fake
            .create(Target::Machine(m), request("run", "r1"))
            .unwrap();
        let view =
            StoreView::read(&store, machine(0), BTreeSet::from([m]), BTreeMap::new()).unwrap();
        assert!(view.workspace_named(project(1), "run").is_none());

        let record = workspace_record(m, made, "run").with(|w| w.project = project(1));
        store.apply(&AnyRecord::Workspace(record), m).unwrap();
        let view =
            StoreView::read(&store, machine(0), BTreeSet::from([m]), BTreeMap::new()).unwrap();
        assert_eq!(
            view.workspace_named(project(1), "run").unwrap().body.id,
            made
        );
    }

    #[test]
    fn a_view_read_for_placing_knows_the_machines_as_a_whole_read_does_and_no_session() {
        use foundry_proto::record::MachineSample;
        let (_dir, mut store) = open();
        let (a, b) = (machine(1), machine(2));
        let work = workspace_record(a, WorkspaceId(id(10)), "run");
        store.apply(&AnyRecord::Workspace(work), a).unwrap();
        for owner in [a, b] {
            let sample = Record {
                owner,
                version: 7,
                deleted: false,
                body: MachineSample::fixture(),
            };
            store
                .apply(&AnyRecord::MachineSample(sample), owner)
                .unwrap();
            let held = FactoryRecord {
                owner,
                version: 1,
                body: FactoryBody::Held(MachineHeld::default()),
            };
            store.apply_factory(&held, owner).unwrap();
        }
        store.note_factory_link(a, PROTOCOL).unwrap();
        let away = BTreeMap::from([(b, Duration::from_secs(9))]);
        let whole = StoreView::read(&store, machine(0), BTreeSet::from([a]), away.clone()).unwrap();
        let placing =
            StoreView::read_placing(&store, machine(0), BTreeSet::from([a]), away).unwrap();
        assert_eq!(whole.workspaces.len(), 1);
        assert!(placing.workspaces.is_empty());
        let owners = |view: &StoreView| {
            view.samples
                .iter()
                .map(|sample| sample.owner)
                .collect::<BTreeSet<_>>()
        };
        assert_eq!(owners(&placing), BTreeSet::from([a, b]));
        assert_eq!(owners(&placing), owners(&whole));
        assert_eq!(placing.held.len(), 2);
        assert_eq!(placing.held, whole.held);
        assert_eq!(placing.protocols, whole.protocols);
        assert_eq!(placing.online, whole.online);
        assert_eq!(placing.unreachable, whole.unreachable);
    }

    #[test]
    fn a_record_this_build_cannot_read_fails_the_read() {
        let (dir, mut store) = open();
        let (a, b) = (machine(1), machine(2));
        store
            .apply(
                &AnyRecord::Workspace(workspace_record(a, WorkspaceId(id(10)), "run")),
                a,
            )
            .unwrap();
        store
            .apply(
                &AnyRecord::Workspace(workspace_record(b, WorkspaceId(id(11)), "other")),
                b,
            )
            .unwrap();
        let online = BTreeSet::from([a, b]);
        assert!(StoreView::read(&store, machine(0), online.clone(), BTreeMap::new()).is_ok());

        // A newer build on b left a row before a rollback. The factory acts on the view, so a
        // view without b's records would be a half-applied pass: the read fails instead.
        let conn = rusqlite::Connection::open(dir.path().join("foundry.db")).unwrap();
        conn.execute(
            "INSERT INTO records (kind, id, owner, version, record) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                "printer",
                "unreadable",
                b.to_string(),
                1000,
                r#"{"kind":"printer"}"#
            ],
        )
        .unwrap();
        let logged = Logged::default();
        let _capture = logged.capture();
        assert!(StoreView::read(&store, machine(0), online, BTreeMap::new()).is_err());
        // The row stays until this machine runs a build that reads it, so every pass fails
        // until then: the warning names the owner whose records stop the pass.
        let warnings = logged.warnings();
        assert!(
            warnings
                .iter()
                .any(|w| w.contains(&b.to_string()) && w.contains("printer")),
            "{warnings:?}"
        );
        assert!(
            !warnings.iter().any(|w| w.contains(&a.to_string())),
            "{warnings:?}"
        );
    }

    #[test]
    fn links_this_build_cannot_read_leave_every_peers_protocol_unknown_and_the_view_read() {
        let (dir, mut store) = open();
        let a = machine(1);
        store
            .apply(
                &AnyRecord::Workspace(
                    workspace_record(a, WorkspaceId(id(10)), "run")
                        .with(|w| w.project = project(1)),
                ),
                a,
            )
            .unwrap();
        store.note_factory_link(a, PROTOCOL).unwrap();
        let conn = rusqlite::Connection::open(dir.path().join("foundry.db")).unwrap();
        conn.execute(
            "UPDATE factory_catch_up SET spoke = 'newer' WHERE peer = ?1",
            rusqlite::params![a.to_string()],
        )
        .unwrap();
        let logged = Logged::default();
        let _capture = logged.capture();

        let view =
            StoreView::read(&store, machine(0), BTreeSet::from([a]), BTreeMap::new()).unwrap();

        assert!(view.workspace_named(project(1), "run").is_some());
        assert_eq!(view.protocol(Target::Machine(a)), None);
        assert_eq!(view.protocol(Target::Machine(machine(0))), Some(PROTOCOL));
        let warnings = logged.warnings();
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("protocols of the links")),
            "{warnings:?}"
        );
    }

    /// A held record this build cannot read leaves that machine with no held entry, as one
    /// that has never said what it holds, with a warning naming it; the rest of the view is
    /// read as usual, the other machine's held record with it.
    #[test]
    fn a_held_record_this_build_cannot_read_leaves_only_its_machine_without_a_held_entry() {
        let (dir, mut store) = open();
        let (a, b) = (machine(1), machine(2));
        store
            .apply(
                &AnyRecord::Workspace(
                    workspace_record(a, WorkspaceId(id(10)), "run")
                        .with(|w| w.project = project(1)),
                ),
                a,
            )
            .unwrap();
        store
            .apply(
                &AnyRecord::Session(session_record(
                    b,
                    SessionId(id(20)),
                    WorkspaceId(id(10)),
                    SessionState::Idle,
                )),
                b,
            )
            .unwrap();
        let held = MachineHeld {
            logins: vec!["bot".into()],
            skill: true,
            ..Default::default()
        };
        for machine in [a, b] {
            let record = FactoryRecord {
                owner: machine,
                version: 1,
                body: FactoryBody::Held(held.clone()),
            };
            store.apply_factory(&record, machine).unwrap();
        }
        let conn = rusqlite::Connection::open(dir.path().join("foundry.db")).unwrap();
        let changed = conn
            .execute(
                "UPDATE factory_records SET record = ?1 WHERE kind = 'machine_held' AND id = ?2",
                rusqlite::params![r#"{"kind":"printer"}"#, a.to_string()],
            )
            .unwrap();
        assert_eq!(changed, 1);
        let logged = Logged::default();
        let _capture = logged.capture();

        let view =
            StoreView::read(&store, machine(0), BTreeSet::from([a, b]), BTreeMap::new()).unwrap();

        assert_eq!(view.held(Target::Machine(b)), Some(&held));
        assert_eq!(view.held(Target::Machine(a)), None);
        assert!(view.workspace_named(project(1), "run").is_some());
        assert_eq!(
            view.session_state(SessionId(id(20))),
            Some(SessionState::Idle)
        );
        let warnings = logged.warnings();
        assert!(
            warnings.iter().any(|w| w.contains(&a.to_string())),
            "{warnings:?}"
        );
        assert!(
            !warnings.iter().any(|w| w.contains("printer")),
            "{warnings:?}"
        );
    }

    /// A held read that fails otherwise than on a record that cannot be decoded (here a
    /// `machine_held` row that holds another kind of record) still fails the whole read, with a
    /// warning that names the machine.
    #[test]
    fn a_held_row_of_another_kind_fails_the_read() {
        let (dir, mut store) = open();
        let (a, b) = (machine(1), machine(2));
        store
            .apply(
                &AnyRecord::Workspace(workspace_record(a, WorkspaceId(id(10)), "run")),
                a,
            )
            .unwrap();
        let held = FactoryRecord {
            owner: b,
            version: 1,
            body: FactoryBody::Held(MachineHeld {
                logins: vec!["bot".into()],
                skill: true,
                ..Default::default()
            }),
        };
        store.apply_factory(&held, b).unwrap();
        let turn = FactoryRecord {
            owner: a,
            version: 1,
            body: FactoryBody::Turn(SessionTurn {
                session: SessionId(id(20)),
                workspace: WorkspaceId(id(10)),
                project: project(1),
                turn: 1,
                prompts: 1,
                question: false,
            }),
        };
        let conn = rusqlite::Connection::open(dir.path().join("foundry.db")).unwrap();
        conn.execute(
            "INSERT INTO factory_records (kind, id, owner, version, record) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                "machine_held",
                a.to_string(),
                a.to_string(),
                1,
                serde_json::to_string(&turn).unwrap()
            ],
        )
        .unwrap();
        let logged = Logged::default();
        let _capture = logged.capture();
        assert!(
            StoreView::read(&store, machine(0), BTreeSet::from([a, b]), BTreeMap::new()).is_err()
        );
        let warnings = logged.warnings();
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("reading what the machines hold failed")
                    && w.contains(&a.to_string())),
            "{warnings:?}"
        );
    }

    #[test]
    fn a_turn_record_this_build_cannot_read_fails_the_read() {
        let (dir, mut store) = open();
        let a = machine(1);
        store
            .apply(
                &AnyRecord::Session(session_record(
                    a,
                    SessionId(id(20)),
                    WorkspaceId(id(10)),
                    SessionState::Idle,
                )),
                a,
            )
            .unwrap();
        let conn = rusqlite::Connection::open(dir.path().join("foundry.db")).unwrap();
        conn.execute(
            "INSERT INTO factory_records (kind, id, owner, version, record) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                "session_turn",
                format!("{}/{a}", SessionId(id(20))),
                a.to_string(),
                1,
                r#"{"kind":"printer"}"#
            ],
        )
        .unwrap();
        let logged = Logged::default();
        let _capture = logged.capture();
        assert!(StoreView::read(&store, machine(0), BTreeSet::from([a]), BTreeMap::new()).is_err());
        let warnings = logged.warnings();
        assert!(
            warnings
                .iter()
                .any(|w| w.contains(&SessionId(id(20)).to_string())),
            "{warnings:?}"
        );
    }

    /// A deleted session's turn is never looked at, so one this build cannot read is no failure.
    #[test]
    fn an_unreadable_turn_of_a_deleted_session_does_not_fail_the_read() {
        let (dir, mut store) = open();
        let a = machine(1);
        store
            .apply(
                &AnyRecord::Session(
                    session_record(
                        a,
                        SessionId(id(20)),
                        WorkspaceId(id(10)),
                        SessionState::Idle,
                    )
                    .gone(),
                ),
                a,
            )
            .unwrap();
        let conn = rusqlite::Connection::open(dir.path().join("foundry.db")).unwrap();
        conn.execute(
            "INSERT INTO factory_records (kind, id, owner, version, record) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                "session_turn",
                format!("{}/{a}", SessionId(id(20))),
                a.to_string(),
                1,
                r#"{"kind":"printer"}"#
            ],
        )
        .unwrap();
        let view =
            StoreView::read(&store, machine(0), BTreeSet::from([a]), BTreeMap::new()).unwrap();
        assert_eq!(view.session_turn(SessionId(id(20))), None);
    }

    /// A holding keyed by a machine id spelt otherwise is a key no `held(machine)` names, so
    /// the read leaves it out rather than failing.
    #[test]
    fn a_held_row_keyed_by_an_id_spelt_otherwise_does_not_fail_the_read() {
        let (dir, mut store) = open();
        let a = machine(0xab);
        store
            .apply(
                &AnyRecord::Session(session_record(
                    a,
                    SessionId(id(20)),
                    WorkspaceId(id(10)),
                    SessionState::Idle,
                )),
                a,
            )
            .unwrap();
        let record = FactoryRecord {
            owner: a,
            version: 1,
            body: FactoryBody::Held(MachineHeld {
                logins: vec!["bot".into()],
                skill: true,
                ..Default::default()
            }),
        };
        let conn = rusqlite::Connection::open(dir.path().join("foundry.db")).unwrap();
        conn.execute(
            "INSERT INTO factory_records (kind, id, owner, version, record) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                "machine_held",
                a.to_string().to_uppercase(),
                a.to_string(),
                1,
                serde_json::to_string(&record).unwrap()
            ],
        )
        .unwrap();
        let view =
            StoreView::read(&store, machine(0), BTreeSet::from([a]), BTreeMap::new()).unwrap();
        assert!(view.held(Target::Machine(a)).is_none());
    }

    /// The factory queries one `read` makes, for a fleet of `sessions` live sessions spread
    /// over three machines, each with a turn and each machine with a held record.
    fn queries_of_a_read(sessions: u128) -> usize {
        let (_dir, mut store) = open();
        let machines = [machine(1), machine(2), machine(3)];
        for &m in &machines {
            store
                .apply_factory(
                    &FactoryRecord {
                        owner: m,
                        version: 1,
                        body: FactoryBody::Held(MachineHeld {
                            logins: vec!["bot".into()],
                            skill: true,
                            ..Default::default()
                        }),
                    },
                    m,
                )
                .unwrap();
        }
        for n in 0..sessions {
            let m = machines[(n % 3) as usize];
            let sid = 100 + n;
            store
                .apply(
                    &AnyRecord::Session(session_record(
                        m,
                        SessionId(id(sid)),
                        WorkspaceId(id(10)),
                        SessionState::Idle,
                    )),
                    m,
                )
                .unwrap();
            store
                .apply_factory(
                    &FactoryRecord {
                        owner: m,
                        version: 10 + n as u64,
                        body: FactoryBody::Turn(turn_of(sid, 10)),
                    },
                    m,
                )
                .unwrap();
        }
        let before = Store::factory_queries();
        let view = StoreView::read(
            &store,
            machine(0),
            machines.into_iter().collect(),
            BTreeMap::new(),
        )
        .unwrap();
        let queries = Store::factory_queries() - before;
        for n in 0..sessions {
            assert_eq!(
                view.session_turn(SessionId(id(100 + n))),
                Some(&turn_of(100 + n, 10))
            );
        }
        for m in machines {
            assert!(view.held(Target::Machine(m)).is_some());
        }
        queries
    }

    #[test]
    fn a_read_makes_the_same_two_factory_queries_however_many_sessions() {
        assert_eq!(queries_of_a_read(1), 2);
        assert_eq!(queries_of_a_read(20), 2);
    }

    #[test]
    fn a_read_carries_sessions_terminals_turns_held_and_samples() {
        let (_dir, mut store) = open();
        let m = machine(1);
        let gone = machine(2);
        store
            .apply(
                &AnyRecord::Workspace(workspace_record(m, WorkspaceId(id(10)), "run")),
                m,
            )
            .unwrap();
        store
            .apply(
                &AnyRecord::Session(
                    session_record(
                        m,
                        SessionId(id(20)),
                        WorkspaceId(id(10)),
                        SessionState::Idle,
                    )
                    .at(2)
                    .with(|s| s.terminal = TerminalId(id(1020))),
                ),
                m,
            )
            .unwrap();
        store
            .apply(
                &AnyRecord::Terminal(terminal_record(
                    m,
                    false,
                    1020,
                    TerminalState::Running,
                    None,
                )),
                m,
            )
            .unwrap();
        store
            .apply(&AnyRecord::MachineSample(sample(m, 1).at(4)), m)
            .unwrap();
        // A session and a terminal of a machine that is not online.
        store
            .apply(
                &AnyRecord::Session(session_record(
                    gone,
                    SessionId(id(21)),
                    WorkspaceId(id(11)),
                    SessionState::Working,
                )),
                gone,
            )
            .unwrap();
        store
            .apply(
                &AnyRecord::Terminal(terminal_record(
                    gone,
                    false,
                    30,
                    TerminalState::Running,
                    None,
                )),
                gone,
            )
            .unwrap();
        let turn = turn_of(20, 10);
        store
            .apply_factory(
                &FactoryRecord {
                    owner: m,
                    version: 1,
                    body: FactoryBody::Turn(turn.clone()),
                },
                m,
            )
            .unwrap();
        let held = MachineHeld {
            logins: vec!["bot".into()],
            skill: true,
            ..Default::default()
        };
        store
            .apply_factory(
                &FactoryRecord {
                    owner: m,
                    version: 2,
                    body: FactoryBody::Held(held.clone()),
                },
                m,
            )
            .unwrap();

        let view = StoreView::read(
            &store,
            machine(0),
            BTreeSet::from([m]),
            BTreeMap::from([(gone, Duration::from_secs(90))]),
        )
        .unwrap();
        assert_eq!(
            view.session_of(WorkspaceId(id(10))).unwrap().body.id,
            SessionId(id(20))
        );
        assert_eq!(
            view.session_state(SessionId(id(20))),
            Some(SessionState::Idle)
        );
        assert_eq!(
            view.terminal(TerminalId(id(1020))),
            Some((TerminalState::Running, None))
        );
        assert_eq!(view.session_turn(SessionId(id(20))), Some(&turn));
        assert_eq!(view.held(Target::Machine(m)), Some(&held));
        assert_eq!(view.held(Target::Machine(gone)), None);
        assert_eq!(view.samples().len(), 1);
        assert!(view.online(Target::Machine(m)));
        assert!(!view.online(Target::Machine(gone)));
        assert_eq!(
            view.session_state(SessionId(id(21))),
            Some(SessionState::Unreachable)
        );
        assert_eq!(
            view.terminal(TerminalId(id(30))),
            Some((TerminalState::Unreachable, None))
        );
        assert_eq!(
            view.unreachable_for(Target::Machine(gone)),
            Duration::from_secs(90)
        );
    }

    #[test]
    fn session_of_prefers_a_factory_session_and_ignores_deleted_ones() {
        let m = machine(1);
        let view = StoreView::builder()
            .online(m)
            .session(
                session_record(
                    m,
                    SessionId(id(20)),
                    WorkspaceId(id(10)),
                    SessionState::Idle,
                )
                .at(5),
            )
            .session(
                session_record(
                    m,
                    SessionId(id(21)),
                    WorkspaceId(id(10)),
                    SessionState::Idle,
                )
                .at(3),
            )
            .session(
                session_record(
                    m,
                    SessionId(id(22)),
                    WorkspaceId(id(10)),
                    SessionState::Idle,
                )
                .at(9)
                .gone(),
            )
            .turn(turn_of(21, 10))
            .build();
        let found = view.session_of(WorkspaceId(id(10))).unwrap();
        assert_eq!(found.body.id, SessionId(id(21)));
        assert_eq!(view.session_state(SessionId(id(22))), None);

        let plain = StoreView::builder()
            .session(
                session_record(
                    m,
                    SessionId(id(23)),
                    WorkspaceId(id(10)),
                    SessionState::Idle,
                )
                .at(6),
            )
            .session(
                session_record(
                    m,
                    SessionId(id(20)),
                    WorkspaceId(id(10)),
                    SessionState::Idle,
                )
                .at(5),
            )
            .session(
                session_record(
                    m,
                    SessionId(id(22)),
                    WorkspaceId(id(10)),
                    SessionState::Idle,
                )
                .at(9)
                .gone(),
            )
            .build();
        assert_eq!(
            plain.session_of(WorkspaceId(id(10))).unwrap().body.id,
            SessionId(id(23))
        );
        assert!(plain.session_of(WorkspaceId(id(99))).is_none());
    }

    #[test]
    fn session_of_ranks_a_factory_session_above_a_live_one_without_a_turn() {
        let m = machine(1);
        let view = StoreView::builder()
            .online(m)
            .session(
                session_record(
                    m,
                    SessionId(id(20)),
                    WorkspaceId(id(10)),
                    SessionState::Finished,
                )
                .at(5),
            )
            .session(
                session_record(
                    m,
                    SessionId(id(21)),
                    WorkspaceId(id(10)),
                    SessionState::Idle,
                )
                .at(3),
            )
            .turn(turn_of(20, 10))
            .build();
        assert_eq!(
            view.session_of(WorkspaceId(id(10))).unwrap().body.id,
            SessionId(id(20))
        );
        let only_ended = StoreView::builder()
            .online(m)
            .session(
                session_record(
                    m,
                    SessionId(id(20)),
                    WorkspaceId(id(10)),
                    SessionState::Finished,
                )
                .at(5),
            )
            .build();
        assert_eq!(
            only_ended.session_of(WorkspaceId(id(10))).unwrap().body.id,
            SessionId(id(20))
        );
    }

    #[test]
    fn session_of_ranks_a_live_factory_session_above_an_ended_one_online_or_not() {
        let m = machine(1);
        for online in [true, false] {
            for ended in [SessionState::Finished, SessionState::Failed] {
                let mut builder = StoreView::builder();
                if online {
                    builder = builder.online(m);
                }
                let view = builder
                    .session(session_record(m, SessionId(id(20)), WorkspaceId(id(10)), ended).at(9))
                    .session(
                        session_record(
                            m,
                            SessionId(id(21)),
                            WorkspaceId(id(10)),
                            SessionState::Working,
                        )
                        .at(3),
                    )
                    .turn(turn_of(20, 10))
                    .turn(turn_of(21, 10))
                    .build();
                assert_eq!(
                    view.session_of(WorkspaceId(id(10))).unwrap().body.id,
                    SessionId(id(21)),
                    "online {online}, ended {ended:?}"
                );
            }
        }
    }

    #[test]
    fn session_of_shows_an_offline_owners_session_as_unreachable() {
        let m = machine(1);
        let view = StoreView::builder()
            .session(
                session_record(
                    m,
                    SessionId(id(20)),
                    WorkspaceId(id(10)),
                    SessionState::Working,
                )
                .at(5),
            )
            .turn(turn_of(20, 10))
            .build();
        let found = view.session_of(WorkspaceId(id(10))).unwrap();
        assert_eq!(found.body.state, SessionState::Unreachable);
        assert_eq!(
            Some(found.body.state),
            view.session_state(SessionId(id(20)))
        );
        let online = StoreView::builder()
            .online(m)
            .session(
                session_record(
                    m,
                    SessionId(id(20)),
                    WorkspaceId(id(10)),
                    SessionState::Working,
                )
                .at(5),
            )
            .build();
        assert_eq!(
            online.session_of(WorkspaceId(id(10))).unwrap().body.state,
            SessionState::Working
        );
    }

    #[test]
    fn a_factory_session_without_a_turn_ranks_like_any_other() {
        // Every session of a workspace is written by the workspace's machine, so their versions
        // compare. Session 20 is the factory's, with no turn yet; 23 is a person's.
        let m = machine(1);
        let view = StoreView::builder()
            .online(m)
            .session(
                session_record(
                    m,
                    SessionId(id(20)),
                    WorkspaceId(id(10)),
                    SessionState::Idle,
                )
                .at(5),
            )
            .session(
                session_record(
                    m,
                    SessionId(id(23)),
                    WorkspaceId(id(10)),
                    SessionState::Idle,
                )
                .at(6),
            )
            .build();
        let found = view.session_of(WorkspaceId(id(10))).unwrap();
        assert_eq!(found.body.id, SessionId(id(23)));
        assert_eq!(found.version, 6);
    }

    #[test]
    fn a_scripted_ok_send_does_not_bring_back_an_ended_session() {
        let fake = FakeWorker::new();
        let ws = WorkspaceId(id(5));
        let sess = fake.start_session(ws, start(), msg("go")).unwrap();
        fake.end_sessions(ws).unwrap();
        fake.on_send(Ok(9));
        assert_eq!(fake.send(sess, msg("a"), None), Ok(9));
        assert_eq!(
            fake.send(sess, msg("b"), None),
            Err(SendRefused::NoSuchSession)
        );
    }

    #[test]
    fn session_of_ranks_a_factory_session_first_with_its_owner_offline() {
        let m = machine(1);
        let view = StoreView::builder()
            .session(
                session_record(
                    m,
                    SessionId(id(20)),
                    WorkspaceId(id(10)),
                    SessionState::Finished,
                )
                .at(5),
            )
            .session(
                session_record(
                    m,
                    SessionId(id(21)),
                    WorkspaceId(id(10)),
                    SessionState::Idle,
                )
                .at(3),
            )
            .turn(turn_of(20, 10))
            .build();
        assert_eq!(
            view.session_of(WorkspaceId(id(10))).unwrap().body.id,
            SessionId(id(20))
        );
    }

    #[test]
    fn archived_is_a_held_record_of_the_workspace_that_is_deleted() {
        let a = machine(1);
        let view = StoreView::builder()
            .workspace(workspace_record(a, WorkspaceId(id(10)), "run").gone())
            .workspace(workspace_record(a, WorkspaceId(id(11)), "run").at(2))
            .build();
        assert!(view.archived(WorkspaceId(id(10))));
        assert!(!view.archived(WorkspaceId(id(11))), "live");
        assert!(!view.archived(WorkspaceId(id(12))), "never shown");
    }

    #[test]
    fn workspaces_named_gives_every_live_workspace_of_the_name() {
        let (a, b) = (machine(1), machine(2));
        let view = StoreView::builder()
            .workspace(
                workspace_record(a, WorkspaceId(id(10)), "run").with(|w| w.project = project(1)),
            )
            .workspace(
                workspace_record(b, WorkspaceId(id(11)), "run").with(|w| w.project = project(1)),
            )
            .workspace(
                workspace_record(b, WorkspaceId(id(12)), "run")
                    .with(|w| w.project = project(1))
                    .at(2)
                    .gone(),
            )
            .workspace(
                workspace_record(b, WorkspaceId(id(13)), "other")
                    .with(|w| w.project = project(1))
                    .at(3),
            )
            .workspace(
                workspace_record(b, WorkspaceId(id(14)), "run")
                    .with(|w| w.project = project(2))
                    .at(4),
            )
            .build();
        let ids: Vec<WorkspaceId> = view
            .workspaces_named(project(1), "run")
            .iter()
            .map(|r| r.body.id)
            .collect();
        assert_eq!(ids, vec![WorkspaceId(id(10)), WorkspaceId(id(11))]);
        assert_eq!(
            view.workspace_named(project(1), "run").unwrap().body.id,
            WorkspaceId(id(10))
        );
        assert!(view.workspaces_named(project(3), "run").is_empty());
    }

    #[test]
    fn each_machine_speaks_the_protocol_of_its_last_link_and_this_one_its_own() {
        let (_dir, mut store) = open();
        let (me, peer, unknown) = (machine(1), machine(2), machine(3));
        store.note_factory_link(peer, PROTOCOL - 1).unwrap();
        let view = StoreView::read(&store, me, BTreeSet::new(), BTreeMap::new()).unwrap();
        assert_eq!(view.protocol(Target::Machine(me)), Some(PROTOCOL));
        assert_eq!(view.protocol(Target::Machine(peer)), Some(PROTOCOL - 1));
        assert_eq!(view.protocol(Target::Machine(unknown)), None);
    }

    #[test]
    fn a_machine_that_holds_only_a_factory_record_is_read() {
        let (_dir, mut store) = open();
        let m = machine(1);
        let held = MachineHeld {
            logins: vec!["bot".into()],
            skill: false,
            ..Default::default()
        };
        store
            .apply_factory(
                &FactoryRecord {
                    owner: m,
                    version: 1,
                    body: FactoryBody::Held(held.clone()),
                },
                m,
            )
            .unwrap();
        let view = StoreView::read(&store, machine(0), BTreeSet::new(), BTreeMap::new()).unwrap();
        assert_eq!(view.held(Target::Machine(m)), Some(&held));
    }

    #[test]
    fn a_deleted_session_with_a_stored_turn_has_no_turn_in_the_view() {
        let (_dir, mut store) = open();
        let m = machine(1);
        store
            .apply(
                &AnyRecord::Session(
                    session_record(
                        m,
                        SessionId(id(20)),
                        WorkspaceId(id(10)),
                        SessionState::Idle,
                    )
                    .at(2)
                    .gone(),
                ),
                m,
            )
            .unwrap();
        store
            .apply_factory(
                &FactoryRecord {
                    owner: m,
                    version: 1,
                    body: FactoryBody::Turn(turn_of(20, 10)),
                },
                m,
            )
            .unwrap();
        let view =
            StoreView::read(&store, machine(0), BTreeSet::from([m]), BTreeMap::new()).unwrap();
        assert_eq!(view.session_turn(SessionId(id(20))), None);
    }

    #[test]
    fn online_added_after_the_records_still_applies() {
        let (a, b) = (machine(1), machine(2));
        let view = StoreView::builder()
            .session(session_record(
                a,
                SessionId(id(20)),
                WorkspaceId(id(10)),
                SessionState::Idle,
            ))
            .terminal(terminal_record(a, false, 30, TerminalState::Running, None))
            .session(session_record(
                b,
                SessionId(id(21)),
                WorkspaceId(id(10)),
                SessionState::Idle,
            ))
            .online(a)
            .build();
        assert_eq!(
            view.session_state(SessionId(id(20))),
            Some(SessionState::Idle)
        );
        assert_eq!(
            view.session_state(SessionId(id(21))),
            Some(SessionState::Unreachable)
        );
        assert_eq!(
            view.terminal(TerminalId(id(30))),
            Some((TerminalState::Running, None))
        );
    }

    #[test]
    fn a_deleted_terminal_reads_as_exited_with_its_code() {
        let m = machine(1);
        let view = StoreView::builder()
            .online(m)
            .terminal(terminal_record(
                m,
                true,
                30,
                TerminalState::Running,
                Some(3),
            ))
            .build();
        assert_eq!(
            view.terminal(TerminalId(id(30))),
            Some((TerminalState::Exited, Some(3)))
        );
        assert_eq!(view.terminal(TerminalId(id(31))), None);
    }

    #[test]
    fn a_deleted_terminal_of_an_offline_owner_reads_as_unreachable_with_its_code() {
        let m = machine(1);
        let view = StoreView::builder()
            .terminal(terminal_record(
                m,
                true,
                30,
                TerminalState::Running,
                Some(3),
            ))
            .build();
        assert_eq!(
            view.terminal(TerminalId(id(30))),
            Some((TerminalState::Unreachable, Some(3)))
        );
    }

    #[test]
    fn unreachable_for_is_zero_online_and_the_span_offline() {
        let a = machine(1);
        let b = machine(2);
        let c = machine(3);
        let view = StoreView::builder()
            .online(a)
            .unreachable(a, Duration::from_secs(5))
            .unreachable(b, Duration::from_secs(40))
            .build();
        assert_eq!(view.unreachable_for(Target::Machine(a)), Duration::ZERO);
        assert_eq!(
            view.unreachable_for(Target::Machine(b)),
            Duration::from_secs(40)
        );
        assert_eq!(view.unreachable_for(Target::Machine(c)), Duration::ZERO);
    }

    #[test]
    fn a_fake_worker_answers_a_turn_never_written_and_then_the_default() {
        let worker = FakeWorker::new();
        worker.on_turn(Err(WorkerError::NotWritten("gone".into())));
        assert_eq!(
            worker.turn(SessionId(id(1)), 1),
            Err(WorkerError::NotWritten("gone".into()))
        );
        assert_eq!(
            worker.turn(SessionId(id(1)), 2),
            Ok(TurnText {
                message: String::new(),
                question: None,
                api_error: None
            })
        );
    }

    // The routed worker and the combined view of a project on a host.

    /// A host's worker: a fake that owns the ids it was given.
    #[derive(Default)]
    struct HostFake {
        worker: FakeWorker,
        workspaces: Vec<WorkspaceId>,
        terminals: Vec<TerminalId>,
        sessions: Vec<SessionId>,
    }

    impl Worker for HostFake {
        fn create(&self, t: Target, r: CreateWorkspace) -> Result<WorkspaceId, WorkerError> {
            self.worker.create(t, r)
        }
        fn start_session(
            &self,
            w: WorkspaceId,
            s: FactoryStart,
            m: Message,
        ) -> Result<SessionId, WorkerError> {
            self.worker.start_session(w, s, m)
        }
        fn start_gate_session(
            &self,
            w: WorkspaceId,
            s: crate::sessions::factory::GateStart,
            f: Message,
        ) -> Result<SessionId, WorkerError> {
            self.worker.start_gate_session(w, s, f)
        }
        fn factory_file(
            &self,
            w: WorkspaceId,
            f: crate::factory::worker::FactoryFile,
            c: &str,
        ) -> Result<crate::factory::worker::FileRead, WorkerError> {
            self.worker.factory_file(w, f, c)
        }
        fn start_review(&self, w: WorkspaceId, s: ReviewStart) -> Result<(), WorkerError> {
            self.worker.start_review(w, s)
        }
        fn review_state(&self, w: WorkspaceId, c: &str) -> Result<ReviewRead, WorkerError> {
            self.worker.review_state(w, c)
        }
        fn start_arbiter(&self, w: WorkspaceId, s: RulingStart) -> Result<(), WorkerError> {
            self.worker.start_arbiter(w, s)
        }
        fn arbiter_state(&self, w: WorkspaceId, c: &str) -> Result<RulingRead, WorkerError> {
            self.worker.arbiter_state(w, c)
        }
        fn stop_arbiter(&self, w: WorkspaceId) -> Result<RulingStop, WorkerError> {
            self.worker.stop_arbiter(w)
        }
        fn start_director(&self, w: WorkspaceId, s: DirectorStart) -> Result<(), WorkerError> {
            self.worker.start_director(w, s)
        }
        fn director_state(
            &self,
            w: WorkspaceId,
            r: &str,
            c: &str,
        ) -> Result<DirectorRead, WorkerError> {
            self.worker.director_state(w, r, c)
        }
        fn send(&self, s: SessionId, m: Message, o: Option<u64>) -> Result<u64, SendRefused> {
            self.worker.send(s, m, o)
        }
        fn already_resumed(
            &self,
            s: SessionId,
            r: &RunId,
        ) -> Result<Option<Resumed>, ResumeRefused> {
            self.worker.already_resumed(s, r)
        }
        fn resume_session(
            &self,
            s: SessionId,
            st: FactoryStart,
            f: Message,
            c: Option<u64>,
        ) -> Result<Resumed, ResumeRefused> {
            self.worker.resume_session(s, st, f, c)
        }
        fn turn(&self, s: SessionId, n: u64) -> Result<TurnText, WorkerError> {
            self.worker.turn(s, n)
        }
        fn tail(&self, t: TerminalId) -> Result<String, WorkerError> {
            self.worker.tail(t)
        }
        fn end_sessions(&self, w: WorkspaceId) -> Result<(), WorkerError> {
            self.worker.end_sessions(w)
        }
        fn archive(&self, w: WorkspaceId) -> Result<(), WorkerError> {
            self.worker.archive(w)
        }
        fn advance(&self, w: WorkspaceId) -> Result<(), WorkerError> {
            self.worker.advance(w)
        }
        fn rest(&self, w: WorkspaceId) -> Result<(), WorkerError> {
            self.worker.rest(w)
        }
        fn wake(&self, w: WorkspaceId) -> Result<(), WorkerError> {
            self.worker.wake(w)
        }
        fn keep(&self, w: WorkspaceId) -> Result<(), WorkerError> {
            self.worker.keep(w)
        }
        fn host(&self) -> Option<&dyn HostWorker> {
            Some(self)
        }
    }

    impl HostWorker for HostFake {
        fn kind(&self) -> HostKind {
            HostKind::Vims
        }
        fn owns_workspace(&self, id: WorkspaceId) -> bool {
            self.workspaces.contains(&id)
        }
        fn owns_terminal(&self, id: TerminalId) -> bool {
            self.terminals.contains(&id)
        }
        fn owns_session(&self, id: SessionId) -> bool {
            self.sessions.contains(&id)
        }
        fn tidy(&self) {
            self.worker.tidy();
        }
        fn to_remove(&self) -> Option<Vec<HostWorkspace>> {
            self.worker.to_remove()
        }
        fn room(&self, gate: bool) -> Result<(), String> {
            self.worker.room(gate)
        }
        fn gate_room(&self, run: &RunId, k: u32) -> Result<(), String> {
            self.worker.gate_room(run, k)
        }
        fn host_state(&self) -> Option<HostState> {
            self.worker.host_state()
        }
        fn host_place(&self, run: &RunId) -> Option<HostPlace> {
            self.worker.host_place(run)
        }
        fn grant(&self, run: &RunId) {
            self.worker.grant(run);
        }
        fn revoke(&self, run: &RunId) {
            self.worker.revoke(run);
        }
        fn ended(&self, run: &RunId) {
            self.worker.ended(run);
        }
    }

    fn the_host() -> HostFake {
        HostFake {
            workspaces: vec![WorkspaceId(id(10))],
            terminals: vec![TerminalId(id(11))],
            sessions: vec![SessionId(id(12))],
            ..HostFake::default()
        }
    }

    fn a_run() -> RunId {
        RunId::new("acme/widgets", 7, 1).unwrap()
    }

    #[test]
    fn a_routed_room_state_place_and_grant_reach_the_host_through_host_and_a_fleet_has_none() {
        let (fleet, host) = (FakeWorker::new(), the_host());
        let place = HostPlace {
            workspace: "fac/7-1".into(),
            waits_on: Some("the quota".into()),
            rested: true,
            slotless: false,
            excused: vec![(1_000, 4_000)],
            power: None,
            workspaces: Vec::new(),
        };
        let state = HostState {
            waits: Some("the quota".into()),
            ..HostState::default()
        };
        host.worker.on_room(Err("no room".into()));
        host.worker.on_host_state(Some(state.clone()));
        host.worker.on_host_place(&a_run(), place.clone());
        let with_host = Routed {
            fleet: &fleet,
            host: Some(&host),
        };
        let routed = with_host.host().expect("the host's worker");
        assert_eq!(routed.room(true), Err("no room".to_owned()));
        assert_eq!(routed.room(false), Ok(()));
        assert_eq!(host.worker.rooms(), [true, false]);
        host.worker.on_room(Err("no room for the gate".into()));
        assert_eq!(
            routed.gate_room(&a_run(), 2),
            Err("no room for the gate".to_owned())
        );
        assert_eq!(host.worker.gate_rooms(), [(a_run(), 2)]);
        assert_eq!(routed.host_state(), Some(state));
        assert_eq!(routed.host_place(&a_run()), Some(place));
        routed.grant(&a_run());
        assert_eq!(host.worker.grants(), [a_run()]);
        routed.revoke(&a_run());
        assert_eq!(host.worker.revokes(), [a_run()]);
        routed.ended(&a_run());
        assert_eq!(host.worker.ended_runs(), [a_run()]);
        let none = Routed {
            fleet: &fleet,
            host: None,
        };
        assert!(none.host().is_none());
    }

    #[test]
    fn a_routed_create_goes_to_the_worker_of_its_target() {
        let (fleet, host) = (FakeWorker::new(), the_host());
        let routed = Routed {
            fleet: &fleet,
            host: Some(&host),
        };
        let on_machine = Target::Machine(machine(1));
        let on_vims = Target::Host(HostKind::Vims);
        routed.create(on_machine, request("a", "r")).unwrap();
        let _ = routed.create(on_vims, request("b", "r"));
        let creates = |worker: &FakeWorker| -> Vec<Target> {
            worker
                .calls()
                .into_iter()
                .filter_map(|call| match call {
                    Call::Create { target, .. } => Some(target),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(creates(&fleet), vec![on_machine]);
        assert_eq!(creates(&host.worker), vec![on_vims]);
    }

    #[test]
    fn a_routed_tidy_and_what_is_left_to_remove_reach_the_host_through_host_and_a_fleet_has_none() {
        let (fleet, host) = (FakeWorker::new(), the_host());
        let left = HostWorkspace {
            kind: HostKind::Vims,
            run: "acme__widgets__7__1".parse().unwrap(),
            name: "fac/7-1".into(),
            waits_on: None,
            on_host: None,
        };
        host.worker.on_to_remove(Some(vec![left.clone()]));
        let with_host = Routed {
            fleet: &fleet,
            host: Some(&host),
        };
        let routed = with_host.host().expect("the host's worker");
        routed.tidy();
        assert_eq!(routed.to_remove(), Some(vec![left]));
        let tidied = |worker: &FakeWorker| {
            worker
                .host_calls()
                .iter()
                .filter(|(_, call)| *call == HostCall::Tidy)
                .count()
        };
        assert_eq!(tidied(&host.worker), 1);
        let fleet_only = Routed {
            fleet: &fleet,
            host: None,
        };
        assert!(fleet_only.host().is_none());
    }

    #[test]
    fn a_routed_create_at_a_host_with_no_worker_for_it_fails_naming_the_kind() {
        let fleet = FakeWorker::new();
        let routed = Routed {
            fleet: &fleet,
            host: None,
        };
        let Err(WorkerError::Failed(said)) =
            routed.create(Target::Host(HostKind::Vims), request("a", "r"))
        else {
            panic!("no worker for the host");
        };
        assert!(said.contains("vims"), "{said}");
        assert!(fleet.calls().is_empty());
    }

    #[test]
    fn a_routed_call_about_an_id_goes_to_the_host_that_owns_it_else_to_the_fleet() {
        let (fleet, host) = (FakeWorker::new(), the_host());
        let routed = Routed {
            fleet: &fleet,
            host: Some(&host),
        };
        let (mine, other) = (WorkspaceId(id(10)), WorkspaceId(id(20)));
        for workspace in [mine, other] {
            routed.advance(workspace).unwrap();
            routed.rest(workspace).unwrap();
            routed.wake(workspace).unwrap();
            routed.keep(workspace).unwrap();
            routed.end_sessions(workspace).unwrap();
            routed.archive(workspace).unwrap();
            routed.start_session(workspace, start(), msg("hi")).unwrap();
        }
        for session in [SessionId(id(12)), SessionId(id(22))] {
            routed.turn(session, 1).unwrap();
            let _ = routed.send(session, msg("hi"), None);
        }
        for terminal in [TerminalId(id(11)), TerminalId(id(21))] {
            routed.tail(terminal).unwrap();
        }
        let owners = |worker: &FakeWorker| -> (Vec<(usize, HostCall)>, Vec<Call>) {
            (worker.host_calls(), worker.calls())
        };
        let (host_calls, calls) = owners(&host.worker);
        assert_eq!(
            host_calls.iter().map(|(_, c)| *c).collect::<Vec<_>>(),
            vec![
                HostCall::Advance { workspace: mine },
                HostCall::Rest { workspace: mine },
                HostCall::Wake { workspace: mine },
                HostCall::Keep { workspace: mine },
            ]
        );
        assert_eq!(calls.len(), 6);
        assert!(matches!(calls[0], Call::EndSessions { workspace } if workspace == mine));
        assert!(matches!(calls[1], Call::Archive { workspace } if workspace == mine));
        assert!(matches!(calls[2], Call::StartSession { workspace, .. } if workspace == mine));
        assert!(matches!(calls[3], Call::Turn { session, .. } if session == SessionId(id(12))));
        let (fleet_host_calls, fleet_calls) = owners(&fleet);
        assert_eq!(fleet_host_calls.len(), 4);
        assert!(fleet_host_calls.iter().all(
            |(_, c)| matches!(c, HostCall::Advance { workspace: w }
                    | HostCall::Rest { workspace: w }
                    | HostCall::Wake { workspace: w }
                    | HostCall::Keep { workspace: w } if *w == other)
        ));
        assert_eq!(fleet_calls.len(), 6);
        assert!(
            fleet_calls
                .iter()
                .any(|c| matches!(c, Call::Tail { terminal } if *terminal == TerminalId(id(21))))
        );
        assert!(
            host.worker
                .calls()
                .iter()
                .any(|c| matches!(c, Call::Tail { terminal } if *terminal == TerminalId(id(11))))
        );
    }

    /// A host's side of a view: one workspace named `fac/7-1` and its setup terminal.
    struct Source {
        online: bool,
        unreachable: Duration,
        workspaces: Vec<Record<Workspace>>,
        terminal: TerminalId,
    }

    impl HostSource for Source {
        fn workspaces_named(&self, project: ProjectId, name: &str) -> Vec<&Record<Workspace>> {
            self.workspaces
                .iter()
                .filter(|r| r.body.project == project && r.body.name == name)
                .collect()
        }
        fn terminal(&self, terminal: TerminalId) -> Option<(TerminalState, Option<i32>)> {
            (terminal == self.terminal).then_some((TerminalState::Running, None))
        }
        fn online(&self) -> bool {
            self.online
        }
        fn unreachable_for(&self) -> Duration {
            self.unreachable
        }
    }

    fn the_source(online: bool) -> Source {
        Source {
            online,
            unreachable: if online {
                Duration::ZERO
            } else {
                Duration::from_secs(77)
            },
            workspaces: vec![
                workspace_record(machine(9), WorkspaceId(id(6)), "fac/7-1")
                    .with(|w| w.project = project(1)),
            ],
            terminal: TerminalId(id(60)),
        }
    }

    const VIMS: HostKind = HostKind::Vims;

    #[test]
    fn a_hosted_view_gives_the_fleets_workspaces_then_the_hosts() {
        let fleet = StoreView::builder()
            .workspace(
                workspace_record(machine(1), WorkspaceId(id(5)), "fac/7-1")
                    .with(|w| w.project = project(1)),
            )
            .build();
        let host = the_source(true);
        let hosted = HostedView {
            fleet: &fleet,
            host: Some((VIMS, &host)),
        };
        let found = hosted.workspaces_named(project(1), "fac/7-1");
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].owner, machine(1));
        assert_eq!(found[1].owner, machine(9));
        assert!(hosted.workspaces_named(project(1), "fac/8-1").is_empty());
        let alone = HostedView {
            fleet: &fleet,
            host: None,
        };
        assert_eq!(alone.workspaces_named(project(1), "fac/7-1").len(), 1);
    }

    #[test]
    fn a_hosted_view_gives_the_fleets_accounts_with_a_host_and_without_one() {
        let key = AccountId::random();
        let fleet = StoreView::builder()
            .account(AccountRecord {
                id: key,
                owner: machine(1),
                provider: Provider::Codex,
                kind: AccountKind::ApiKey,
                identity: IdentityKey::new("key", "council"),
                email: "council".into(),
                plan: Plan::default(),
                directory: format!("/accounts/{key}"),
                default_login: false,
                status: AccountStatus::Ready,
                at_limit: None,
                removed: false,
            })
            .build();
        let vims = the_source(true);
        for host in [None, Some((VIMS, &vims as &dyn HostSource))] {
            let hosted = HostedView {
                fleet: &fleet,
                host,
            };
            let held: Vec<AccountId> = hosted.accounts().iter().map(|held| held.id).collect();
            assert_eq!(held, [key]);
        }
    }

    #[test]
    fn a_hosted_view_reads_a_terminal_from_the_host_when_it_knows_it_else_from_the_fleet() {
        let fleet = StoreView::builder()
            .online(machine(1))
            .terminal(terminal_record(
                machine(1),
                false,
                31,
                TerminalState::Exited,
                Some(3),
            ))
            .build();
        let host = the_source(true);
        let hosted = HostedView {
            fleet: &fleet,
            host: Some((VIMS, &host)),
        };
        assert_eq!(
            hosted.terminal(TerminalId(id(31))),
            Some((TerminalState::Exited, Some(3)))
        );
        assert_eq!(
            hosted.terminal(host.terminal),
            Some((TerminalState::Running, None))
        );
        assert_eq!(hosted.terminal(TerminalId(id(99))), None);
    }

    #[test]
    fn a_hosted_view_answers_a_hosts_reachability_from_vims_and_a_machines_from_the_fleet() {
        let fleet = StoreView::builder()
            .online(machine(1))
            .unreachable(machine(2), Duration::from_secs(40))
            .build();
        let vims = Target::Host(HostKind::Vims);
        let up = the_source(true);
        let hosted = HostedView {
            fleet: &fleet,
            host: Some((VIMS, &up)),
        };
        assert!(hosted.online(vims));
        assert_eq!(hosted.unreachable_for(vims), Duration::ZERO);
        assert!(hosted.online(Target::Machine(machine(1))));
        assert_eq!(
            hosted.unreachable_for(Target::Machine(machine(2))),
            Duration::from_secs(40)
        );
        let down = the_source(false);
        let hosted = HostedView {
            fleet: &fleet,
            host: Some((VIMS, &down)),
        };
        assert!(!hosted.online(vims));
        assert_eq!(hosted.unreachable_for(vims), Duration::from_secs(77));
        assert!(hosted.online(Target::Machine(machine(1))));
        let none = HostedView {
            fleet: &fleet,
            host: None,
        };
        assert!(!none.online(vims));
        assert_eq!(none.unreachable_for(vims), Duration::ZERO);
        assert_eq!(none.held(vims), None);
    }

    /// A host that has one session, of the workspace `id(5)`, which it says refused its launch.
    struct SessionSource {
        session: SessionId,
        since: Option<u64>,
        turn: SessionTurn,
    }

    impl SessionSource {
        fn new() -> Self {
            Self {
                session: SessionId(id(77)),
                since: None,
                turn: SessionTurn {
                    session: SessionId(id(77)),
                    workspace: WorkspaceId(id(5)),
                    project: project(1),
                    turn: 2,
                    prompts: 3,
                    question: true,
                },
            }
        }
    }

    impl HostSource for SessionSource {
        fn workspaces_named(&self, _: ProjectId, _: &str) -> Vec<&Record<Workspace>> {
            Vec::new()
        }
        fn terminal(&self, _: TerminalId) -> Option<(TerminalState, Option<i32>)> {
            None
        }
        fn online(&self) -> bool {
            true
        }
        fn unreachable_for(&self) -> Duration {
            Duration::ZERO
        }
        fn session_state(&self, session: SessionId) -> Option<SessionState> {
            (session == self.session).then_some(SessionState::WaitingForYou)
        }
        fn session_since(&self, session: SessionId) -> Option<u64> {
            self.since.filter(|_| session == self.session)
        }
        fn session_turn(&self, session: SessionId) -> Option<&SessionTurn> {
            (session == self.session).then_some(&self.turn)
        }
        fn session_of(&self, workspace: WorkspaceId) -> Option<Record<Session>> {
            (workspace == WorkspaceId(id(5))).then(|| {
                session_record(
                    machine(9),
                    SessionId(id(77)),
                    WorkspaceId(id(5)),
                    SessionState::WaitingForYou,
                )
                .at(4)
            })
        }
        fn session_refused(&self, session: SessionId) -> Option<String> {
            (session == self.session).then(|| "the script said no".to_owned())
        }
        fn session_unread(&self, session: SessionId) -> bool {
            session == self.session
        }
    }

    #[test]
    fn a_view_says_which_sessions_their_worker_cut_off() {
        let cut_off = session_record(
            machine(1),
            SessionId(id(41)),
            WorkspaceId(id(6)),
            SessionState::Failed,
        )
        .with(|body| body.cut_off = true);
        let failed = session_record(
            machine(1),
            SessionId(id(42)),
            WorkspaceId(id(6)),
            SessionState::Failed,
        );
        let fleet = StoreView::builder()
            .online(machine(1))
            .session(cut_off)
            .session(failed)
            .build();
        let host = SessionSource::new();
        let hosted = HostedView {
            fleet: &fleet,
            host: Some((VIMS, &host)),
        };
        for view in [&fleet as &dyn FleetView, &hosted] {
            assert!(view.session_cut_off(SessionId(id(41))));
            assert!(!view.session_cut_off(SessionId(id(42))));
            assert!(!view.session_cut_off(SessionId(id(77))));
        }
    }

    #[test]
    fn a_hosted_view_asks_the_host_for_its_sessions_first_and_the_fleet_for_the_rest() {
        let fleet = StoreView::builder()
            .online(machine(1))
            .session(session_record(
                machine(1),
                SessionId(id(40)),
                WorkspaceId(id(6)),
                SessionState::Working,
            ))
            .build();
        let host = SessionSource::new();
        let hosted = HostedView {
            fleet: &fleet,
            host: Some((VIMS, &host)),
        };
        assert_eq!(
            hosted.session_state(SessionId(id(77))),
            Some(SessionState::WaitingForYou)
        );
        assert_eq!(hosted.session_turn(SessionId(id(77))), Some(&host.turn));
        assert_eq!(
            hosted.session_of(WorkspaceId(id(5))).unwrap().body.id,
            SessionId(id(77))
        );
        assert_eq!(
            hosted.session_refused(SessionId(id(77))),
            Some("the script said no".to_owned())
        );
        // What the host does not know is the fleet's.
        assert_eq!(
            hosted.session_state(SessionId(id(40))),
            Some(SessionState::Working)
        );
        assert!(hosted.session_of(WorkspaceId(id(6))).is_some());
        assert_eq!(hosted.session_refused(SessionId(id(40))), None);
        assert!(hosted.session_turn(SessionId(id(40))).is_none());
        // The fleet never refuses a launch.
        assert_eq!(fleet.session_refused(SessionId(id(77))), None);
        // A host that answers nothing for sessions (the trait's defaults) leaves them to the fleet.
        let plain = the_source(true);
        let hosted = HostedView {
            fleet: &fleet,
            host: Some((VIMS, &plain)),
        };
        assert_eq!(
            hosted.session_state(SessionId(id(40))),
            Some(SessionState::Working)
        );
        assert_eq!(hosted.session_refused(SessionId(id(40))), None);
    }

    #[test]
    fn only_a_host_says_a_session_of_its_own_could_not_be_read() {
        let fleet = StoreView::builder().online(machine(1)).build();
        let host = SessionSource::new();
        let hosted = HostedView {
            fleet: &fleet,
            host: Some((VIMS, &host)),
        };
        assert!(hosted.session_unread(SessionId(id(77))));
        assert!(!hosted.session_unread(SessionId(id(40))));
        assert!(!fleet.session_unread(SessionId(id(77))));
        let plain = the_source(true);
        let hosted = HostedView {
            fleet: &fleet,
            host: Some((VIMS, &plain)),
        };
        assert!(!hosted.session_unread(SessionId(id(77))));
    }

    mod when_a_session_last_changed_state {
        use super::*;

        fn fleet() -> StoreView {
            let since = |session, at| {
                session_record(
                    machine(1),
                    SessionId(id(session)),
                    WorkspaceId(id(5)),
                    SessionState::Idle,
                )
                .with(|body| body.since = Some(at))
            };
            StoreView::builder()
                .online(machine(1))
                .session(since(40, 1_000))
                .session(since(77, 2_000))
                .build()
        }

        #[test]
        fn the_fleets_record_says_since_when() {
            let fleet = fleet();
            assert_eq!(fleet.session_since(SessionId(id(40))), Some(1_000));
            assert_eq!(fleet.session_since(SessionId(id(41))), None);
        }

        #[test]
        fn a_session_on_an_offline_machine_has_no_time() {
            let offline = StoreView::builder()
                .session(
                    session_record(
                        machine(1),
                        SessionId(id(40)),
                        WorkspaceId(id(5)),
                        SessionState::Idle,
                    )
                    .with(|body| body.since = Some(1_000)),
                )
                .build();
            let session = SessionId(id(40));
            assert_eq!(
                offline.session_state(session),
                Some(SessionState::Unreachable)
            );
            assert_eq!(offline.session_since(session), None);
        }

        #[test]
        fn a_hosts_own_session_is_never_read_from_the_fleet() {
            let fleet = fleet();
            for since in [Some(3_000), None] {
                let host = SessionSource {
                    since,
                    ..SessionSource::new()
                };
                let hosted = HostedView {
                    fleet: &fleet,
                    host: Some((VIMS, &host)),
                };
                assert_eq!(hosted.session_since(SessionId(id(77))), since);
                assert_eq!(hosted.session_since(SessionId(id(40))), Some(1_000));
            }
            let hosted = HostedView {
                fleet: &fleet,
                host: None,
            };
            assert_eq!(hosted.session_since(SessionId(id(77))), Some(2_000));
        }
    }

    #[test]
    fn a_hosted_view_keeps_sessions_archives_and_samples_to_the_fleet() {
        let fleet = StoreView::builder()
            .online(machine(1))
            .workspace(workspace_record(machine(1), WorkspaceId(id(5)), "fac/7-1").gone())
            .session(session_record(
                machine(1),
                SessionId(id(40)),
                WorkspaceId(id(5)),
                SessionState::Working,
            ))
            .build();
        let hosted = HostedView {
            fleet: &fleet,
            host: None,
        };
        assert!(hosted.archived(WorkspaceId(id(5))));
        assert!(hosted.session_of(WorkspaceId(id(5))).is_some());
        assert_eq!(
            hosted.session_state(SessionId(id(40))),
            Some(SessionState::Working)
        );
        assert!(hosted.samples().is_empty());
        assert!(hosted.session_turn(SessionId(id(40))).is_none());
    }

    #[test]
    fn a_create_with_a_turn_mode_from_a_later_build_reads_as_relay() {
        let mut json = serde_json::to_value(request("fac/8-1", "run")).unwrap();
        json["turn_mode"] = serde_json::json!("later");
        let read: CreateWorkspace = serde_json::from_value(json).unwrap();
        assert_eq!(read.turn_mode, TurnMode::Relay);
    }

    mod host_hooks {
        use super::*;

        struct Bare;

        fn bare() -> WorkerError {
            WorkerError::Failed("bare".into())
        }

        impl Worker for Bare {
            fn create(&self, _: Target, _: CreateWorkspace) -> Result<WorkspaceId, WorkerError> {
                Err(bare())
            }
            fn start_session(
                &self,
                _: WorkspaceId,
                _: FactoryStart,
                _: Message,
            ) -> Result<SessionId, WorkerError> {
                Err(bare())
            }
            fn start_gate_session(
                &self,
                _: WorkspaceId,
                _: crate::sessions::factory::GateStart,
                _: Message,
            ) -> Result<SessionId, WorkerError> {
                Err(bare())
            }
            fn factory_file(
                &self,
                _: WorkspaceId,
                _: crate::factory::worker::FactoryFile,
                _: &str,
            ) -> Result<crate::factory::worker::FileRead, WorkerError> {
                Err(bare())
            }
            fn start_review(&self, _: WorkspaceId, _: ReviewStart) -> Result<(), WorkerError> {
                Err(bare())
            }
            fn review_state(&self, _: WorkspaceId, _: &str) -> Result<ReviewRead, WorkerError> {
                Err(bare())
            }
            fn start_arbiter(&self, _: WorkspaceId, _: RulingStart) -> Result<(), WorkerError> {
                Err(bare())
            }
            fn arbiter_state(&self, _: WorkspaceId, _: &str) -> Result<RulingRead, WorkerError> {
                Err(bare())
            }
            fn stop_arbiter(&self, _: WorkspaceId) -> Result<RulingStop, WorkerError> {
                Err(bare())
            }
            fn start_director(&self, _: WorkspaceId, _: DirectorStart) -> Result<(), WorkerError> {
                Err(bare())
            }
            fn director_state(
                &self,
                _: WorkspaceId,
                _: &str,
                _: &str,
            ) -> Result<DirectorRead, WorkerError> {
                Err(bare())
            }
            fn send(&self, _: SessionId, _: Message, _: Option<u64>) -> Result<u64, SendRefused> {
                Err(SendRefused::NoSuchSession)
            }
            fn already_resumed(
                &self,
                _: SessionId,
                _: &RunId,
            ) -> Result<Option<Resumed>, ResumeRefused> {
                Err(ResumeRefused::Failed("bare".into()))
            }
            fn resume_session(
                &self,
                _: SessionId,
                _: FactoryStart,
                _: Message,
                _: Option<u64>,
            ) -> Result<Resumed, ResumeRefused> {
                Err(ResumeRefused::Failed("bare".into()))
            }
            fn turn(&self, _: SessionId, _: u64) -> Result<TurnText, WorkerError> {
                Err(bare())
            }
            fn tail(&self, _: TerminalId) -> Result<String, WorkerError> {
                Err(bare())
            }
            fn end_sessions(&self, _: WorkspaceId) -> Result<(), WorkerError> {
                Err(bare())
            }
            fn archive(&self, _: WorkspaceId) -> Result<(), WorkerError> {
                Err(bare())
            }
            fn advance(&self, _: WorkspaceId) -> Result<(), WorkerError> {
                Err(bare())
            }
            fn rest(&self, _: WorkspaceId) -> Result<(), WorkerError> {
                Err(bare())
            }
            fn wake(&self, _: WorkspaceId) -> Result<(), WorkerError> {
                Err(bare())
            }
            fn keep(&self, _: WorkspaceId) -> Result<(), WorkerError> {
                Err(bare())
            }
        }

        #[test]
        fn a_fleet_worker_has_no_host_and_a_routed_one_reaches_its_hosts_hooks() {
            let fleet = Bare;
            assert!(fleet.host().is_none());
            let none = Routed {
                fleet: &fleet,
                host: None,
            };
            assert!(none.host().is_none());
            let host = the_host();
            host.worker.on_room(Err("no room".into()));
            let routed = Routed {
                fleet: &fleet,
                host: Some(&host),
            };
            let reached = routed.host().expect("the host's worker");
            assert_eq!(reached.kind(), HostKind::Vims);
            assert_eq!(reached.room(false), Err("no room".to_owned()));
            assert_eq!(host.worker.rooms(), [false]);
            reached.ended(&a_run());
            assert_eq!(host.worker.ended_runs(), [a_run()]);
            assert!(reached.owns_workspace(WorkspaceId(id(10))));
        }
    }

    mod gate_session {
        use super::*;
        use crate::sessions::factory::GateStart;

        fn gate() -> GateStart {
            GateStart {
                project: project(1),
                model: "m".into(),
                effort: "high".into(),
                run: None,
            }
        }

        #[test]
        fn the_fake_records_a_gate_start_and_answers_like_a_start() {
            let fake = FakeWorker::new();
            let ws = WorkspaceId(id(5));
            fake.on_start_session(Ok(SessionId(id(77))));

            let session = fake.start_gate_session(ws, gate(), msg("go")).unwrap();

            assert_eq!(session, SessionId(id(77)));
            assert_eq!(
                fake.calls(),
                vec![Call::StartGateSession {
                    workspace: ws,
                    project: project(1),
                    model: "m".into(),
                    effort: "high".into(),
                    first: msg("go"),
                }]
            );
            assert_eq!(fake.send(session, msg("hi"), None), Ok(1));
        }
    }

    mod review_session {
        use super::*;
        use crate::workspaces::ReviewSetup;

        const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

        fn start(token: &str) -> ReviewStart {
            ReviewStart {
                project: project(1),
                model: "m".into(),
                effort: "high".into(),
                review: ReviewSetup {
                    head: HEAD.into(),
                    token: token.into(),
                    ..ReviewSetup::default()
                },
            }
        }

        #[test]
        fn a_review_start_never_prints_its_token() {
            let shown = format!("{:?}", start("ghs_secret_token_value"));

            assert!(!shown.contains("ghs_secret_token_value"), "{shown}");
            assert!(shown.contains(HEAD), "{shown}");
        }

        #[test]
        fn a_review_state_is_a_snake_case_string() {
            for (state, text) in [
                (ReviewState::Running, "running"),
                (ReviewState::Done, "done"),
                (ReviewState::Lost, "lost"),
                (ReviewState::TimedOut, "timed_out"),
            ] {
                assert_eq!(serde_json::to_value(state).unwrap(), text);
                assert_eq!(
                    serde_json::from_value::<ReviewState>(serde_json::json!(text)).unwrap(),
                    state
                );
            }
        }

        #[test]
        fn the_fake_records_a_start_without_its_token_and_answers_from_its_script() {
            let fake = FakeWorker::new();
            let ws = WorkspaceId(id(5));
            fake.on_start_review(Err(WorkerError::Failed("no".into())));
            fake.on_review_state(Ok(ReviewState::Done));

            let first = fake.start_review(ws, start("ghs_secret_token_value"));
            let second = fake.start_review(ws, start("ghs_secret_token_value"));
            let state = fake.review_state(ws, HEAD);
            let after = fake.review_state(ws, HEAD);

            assert_eq!(first, Err(WorkerError::Failed("no".into())));
            assert_eq!(second, Ok(()));
            assert_eq!(state, Ok(ReviewRead::from(ReviewState::Done)));
            assert_eq!(after, Ok(ReviewRead::from(ReviewState::Running)));
            assert_eq!(
                fake.calls(),
                vec![
                    Call::StartReview {
                        workspace: ws,
                        head: HEAD.into()
                    },
                    Call::StartReview {
                        workspace: ws,
                        head: HEAD.into()
                    },
                    Call::ReviewState {
                        workspace: ws,
                        commit: HEAD.into()
                    },
                    Call::ReviewState {
                        workspace: ws,
                        commit: HEAD.into()
                    },
                ]
            );
            assert!(!format!("{:?}", fake.calls()).contains("ghs_secret_token_value"));
        }

        #[test]
        fn routed_asks_the_fleet_for_a_workspace_no_host_owns() {
            let fleet = FakeWorker::new();
            fleet.on_review_state(Ok(ReviewState::Lost));
            let routed = Routed {
                fleet: &fleet,
                host: None,
            };

            let started = routed.start_review(WorkspaceId(id(5)), start("t"));
            let state = routed.review_state(WorkspaceId(id(5)), HEAD);

            assert_eq!(started, Ok(()));
            assert_eq!(state, Ok(ReviewRead::from(ReviewState::Lost)));
            assert_eq!(fleet.calls().len(), 2);
        }

        mod review_session_reads {
            use super::*;

            #[test]
            fn a_state_this_build_does_not_know_parses_as_unknown() {
                assert_eq!(
                    serde_json::from_value::<ReviewState>(serde_json::json!("paused")).unwrap(),
                    ReviewState::Unknown
                );
            }

            #[test]
            fn a_read_with_no_sentence_is_the_state_alone_and_one_without_why_parses() {
                let read = ReviewRead::from(ReviewState::Done);
                assert_eq!(read.why, None);
                assert_eq!(
                    serde_json::to_value(&read).unwrap(),
                    serde_json::json!({"state": "done"})
                );
                assert_eq!(
                    serde_json::from_value::<ReviewRead>(serde_json::json!({"state": "lost"}))
                        .unwrap(),
                    ReviewRead::from(ReviewState::Lost)
                );
                let said = ReviewRead {
                    state: ReviewState::Lost,
                    why: Some("it has no review-gate checkout".into()),
                    ..ReviewRead::from(ReviewState::Lost)
                };
                assert_eq!(
                    serde_json::to_value(&said).unwrap(),
                    serde_json::json!({"state": "lost", "why": "it has no review-gate checkout"})
                );
            }

            mod posted {
                use super::*;

                #[test]
                fn an_older_workers_answer_with_its_diff_facts_is_read_without_them() {
                    for older in [
                        serde_json::json!({"state": "done", "diff_facts": "3a00"}),
                        serde_json::json!({
                            "state": "done",
                            "diff_facts_failed": "the copy is shallow"
                        }),
                    ] {
                        assert_eq!(
                            serde_json::from_value::<ReviewRead>(older).unwrap(),
                            ReviewRead::from(ReviewState::Done)
                        );
                    }
                }

                #[test]
                fn a_done_read_says_when_post_wrote_nothing_and_an_older_answer_does_not() {
                    let unposted = ReviewRead {
                        posted: Some(false),
                        ..ReviewRead::from(ReviewState::Done)
                    };
                    let sent = serde_json::to_value(&unposted).unwrap();
                    assert_eq!(sent, serde_json::json!({"state": "done", "posted": false}));
                    assert_eq!(
                        serde_json::from_value::<ReviewRead>(sent).unwrap(),
                        unposted
                    );
                    let older = serde_json::json!({"state": "done"});
                    let read: ReviewRead = serde_json::from_value(older.clone()).unwrap();
                    assert_eq!(read.posted, None);
                    assert_eq!(serde_json::to_value(&read).unwrap(), older);
                }
            }

            #[test]
            fn the_fake_answers_a_read_with_its_sentence() {
                let fake = FakeWorker::new();
                let said = ReviewRead {
                    state: ReviewState::Lost,
                    why: Some("review-round prepare exited 2".into()),
                    ..ReviewRead::from(ReviewState::Lost)
                };
                fake.on_review_read(Ok(said.clone()));
                assert_eq!(fake.review_state(WorkspaceId(id(5)), HEAD), Ok(said));
            }
        }
    }

    mod director {
        use super::*;

        fn start() -> serde_json::Value {
            serde_json::json!({
                "run": "9-1-d1",
                "project": project(5),
                "effort": "high",
                "head": "0123456789abcdef0123456789abcdef01234567",
                "request": {
                    "issue": 9,
                    "title": "feat: the widget turns",
                    "issue_body": "Make the widget turn.",
                    "instructor_comments": [],
                    "other_comments": [],
                    "pull_request": null,
                    "question": "Which way?",
                    "learnings": [{"number": 3, "text": "Clockwise."}],
                },
            })
        }

        #[test]
        fn a_director_start_reads_with_its_learnings_as_numbers_and_texts() {
            let read: DirectorStart = serde_json::from_value(start()).unwrap();
            assert_eq!(read.run, "9-1-d1");
            let learnings: Vec<foundry_proto::factory::DirectorLearning> = read.request.learnings;
            assert_eq!(
                learnings,
                vec![foundry_proto::factory::DirectorLearning {
                    number: 3,
                    text: "Clockwise.".into(),
                }]
            );
        }

        #[test]
        fn a_start_reads_with_an_older_coordinators_other_comments_and_without_the_field() {
            let mut older = start();
            older["request"]["other_comments"] =
                serde_json::json!([{"author": "zed", "body": "Turn it off."}]);
            let read: DirectorStart = serde_json::from_value(older).unwrap();
            assert_eq!(read.request.other_comments.len(), 1);

            let mut later = start();
            later["request"]
                .as_object_mut()
                .unwrap()
                .remove("other_comments");
            let read: DirectorStart = serde_json::from_value(later).unwrap();
            assert!(read.request.other_comments.is_empty());
        }

        #[test]
        fn a_start_still_writes_the_empty_list_an_older_machine_requires() {
            let read: DirectorStart = serde_json::from_value(start()).unwrap();
            assert_eq!(
                serde_json::to_value(&read).unwrap()["request"]["other_comments"],
                serde_json::json!([])
            );
        }

        #[test]
        fn an_answers_learnings_are_the_drafts_learnings_and_read_with_a_later_field() {
            let read: DirectorResult = serde_json::from_value(serde_json::json!({
                "kind": "answer",
                "text": "Turn it.",
                "citations": [{"learning": 3}],
                "learnings": [{"number": 3, "text": "Clockwise.", "later": true}],
            }))
            .unwrap();
            let DirectorResult::Answer { learnings, .. } = read else {
                panic!("not an answer: {read:?}");
            };
            let kept: Vec<foundry_proto::factory::DirectorLearning> = learnings;
            assert_eq!(
                kept,
                vec![foundry_proto::factory::DirectorLearning {
                    number: 3,
                    text: "Clockwise.".into(),
                }]
            );
        }

        #[test]
        fn an_answer_without_learnings_still_reads_and_an_empty_list_is_not_written() {
            let read: DirectorResult = serde_json::from_value(serde_json::json!({
                "kind": "answer",
                "text": "Turn it.",
                "citations": [{"learning": 3}],
            }))
            .unwrap();
            assert_eq!(
                read,
                DirectorResult::Answer {
                    text: "Turn it.".into(),
                    citations: vec![DirectorCitation::Learning(3)],
                    learnings: Vec::new(),
                    transcript: None,
                }
            );
            assert!(!serde_json::to_string(&read).unwrap().contains("learnings"));
            assert!(!serde_json::to_string(&read).unwrap().contains("transcript"));
        }

        #[test]
        fn an_answer_carries_its_sessions_transcript_and_reads_back_the_same() {
            let sent = serde_json::json!({
                "kind": "answer",
                "text": "Turn it.",
                "citations": [],
                "transcript": "/t/a.jsonl",
            });
            let read: DirectorResult = serde_json::from_value(sent.clone()).unwrap();
            assert!(
                matches!(&read, DirectorResult::Answer { transcript, .. }
                    if transcript.as_deref() == Some("/t/a.jsonl")),
                "{read:?}"
            );
            assert_eq!(serde_json::to_value(&read).unwrap(), sent);
        }

        #[test]
        fn a_director_start_with_a_token_or_a_login_is_refused_as_an_unknown_field() {
            for field in ["token", "login"] {
                let mut sent = start();
                sent[field] = serde_json::json!("ghs_x");
                let error = serde_json::from_value::<DirectorStart>(sent).unwrap_err();
                assert!(error.to_string().contains("unknown field"), "{error}");
                let mut sent = start();
                sent["request"][field] = serde_json::json!("ghs_x");
                let error = serde_json::from_value::<DirectorStart>(sent).unwrap_err();
                assert!(error.to_string().contains("unknown field"), "{error}");
            }
        }

        #[test]
        fn a_done_state_carries_its_result_and_reads_back_the_same() {
            for result in [
                DirectorResult::Answer {
                    text: "Turn it.\nperson x\nfailed timed-out".into(),
                    citations: vec![
                        DirectorCitation::Learning(3),
                        DirectorCitation::Read("src/a.rs".into()),
                        DirectorCitation::Issue,
                    ],
                    learnings: vec![foundry_proto::factory::DirectorLearning {
                        number: 3,
                        text: "Clockwise.".into(),
                    }],
                    transcript: Some("/t/a.jsonl".into()),
                },
                DirectorResult::Person {
                    reason: "a product call".into(),
                },
                DirectorResult::Failed {
                    code: "timed-out".into(),
                },
            ] {
                let read = DirectorRead {
                    state: DirectorState::Done { result },
                    head: "abc".into(),
                    status: vec![" M a.rs".into()],
                };
                let sent = serde_json::to_string(&read).unwrap();
                assert_eq!(serde_json::from_str::<DirectorRead>(&sent).unwrap(), read);
            }
            for state in [DirectorState::Running, DirectorState::Lost] {
                let sent = serde_json::to_string(&DirectorRead::from(state.clone())).unwrap();
                assert_eq!(
                    serde_json::from_str::<DirectorRead>(&sent).unwrap().state,
                    state
                );
            }
        }

        #[test]
        fn the_director_result_file_is_where_the_director_module_names_it() {
            assert_eq!(
                FactoryFile::DirectorResult.path(),
                crate::factory::director::RESULT_PATH
            );
        }
    }

    mod release_manager {
        use super::*;

        fn candidate() -> Candidate {
            Candidate {
                number: 7,
                title: "feat: a".into(),
                waited_minutes: 3,
                ..Candidate::default()
            }
        }

        #[test]
        fn a_start_and_every_read_survive_the_wire() {
            let start = ReleaseManagerStart {
                project: ProjectId(uuid::Uuid::from_u128(1)),
                effort: "high".into(),
                head: "abc".into(),
                waiting: vec![candidate()],
                testing: Vec::new(),
                note: None,
            };
            let sent = serde_json::to_value(&start).unwrap();
            assert_eq!(sent.get("testing"), None);
            assert_eq!(
                serde_json::from_value::<ReleaseManagerStart>(sent).unwrap(),
                start
            );
            for state in [
                ReleaseManagerState::Running,
                ReleaseManagerState::Lost,
                ReleaseManagerState::Done {
                    result: ReleaseManagerResult::Order {
                        order: vec![Placed {
                            number: 7,
                            why: "small".into(),
                        }],
                    },
                },
                ReleaseManagerState::Done {
                    result: ReleaseManagerResult::NoAnswer {
                        why: "it ran past its time limit".into(),
                    },
                },
            ] {
                let read = ReleaseManagerRead {
                    state,
                    head: "abc".into(),
                    status: vec![" M a.rs".into()],
                };
                let sent = serde_json::to_string(&read).unwrap();
                assert_eq!(
                    serde_json::from_str::<ReleaseManagerRead>(&sent).unwrap(),
                    read
                );
            }
        }

        #[test]
        fn a_state_or_a_result_from_a_later_build_still_parses() {
            let read = |sent| {
                serde_json::from_value::<ReleaseManagerRead>(sent)
                    .unwrap()
                    .state
            };
            assert_eq!(
                read(serde_json::json!({"state": "resting", "new": 1})),
                ReleaseManagerState::Unknown
            );
            assert_eq!(
                read(serde_json::json!({"state": "done", "result": {"kind": "vote", "for": 2}})),
                ReleaseManagerState::Done {
                    result: ReleaseManagerResult::Unknown
                }
            );
        }

        #[test]
        fn the_result_file_is_where_the_release_manager_module_names_it() {
            assert_eq!(
                FactoryFile::ReleaseManagerResult.path(),
                crate::factory::release_manager::RESULT_PATH
            );
        }
    }

    mod factory_file {
        use super::*;

        fn read() -> FileRead {
            FileRead {
                text: Some("receipt".into()),
                head: "abc123".into(),
                status: vec!["a.rs".into()],
                blobs: ["a.rs".to_owned()].into(),
                texts: [("a.rs".to_owned(), "fn a() {}".to_owned())].into(),
                too_large: Vec::new(),
            }
        }

        #[test]
        fn each_factory_file_names_its_path() {
            assert_eq!(FactoryFile::AcReceipt.path(), ".factory/ac-receipt.txt");
            assert_eq!(
                FactoryFile::ReviewResult.path(),
                ".factory/review-result.txt"
            );
        }

        #[test]
        fn the_fake_records_a_file_read_and_answers_from_its_script_then_with_nothing() {
            let fake = FakeWorker::new();
            let ws = WorkspaceId(id(5));
            fake.on_factory_file(Ok(read()));
            fake.on_factory_file(Err(WorkerError::Failed("no".into())));

            let first = fake.factory_file(ws, FactoryFile::AcReceipt, "abc123");
            let second = fake.factory_file(ws, FactoryFile::ReviewResult, "abc123");
            let third = fake.factory_file(ws, FactoryFile::ReviewResult, "def456");

            assert_eq!(first, Ok(read()));
            assert_eq!(second, Err(WorkerError::Failed("no".into())));
            assert_eq!(third, Ok(FileRead::default()));
            assert_eq!(
                fake.calls(),
                vec![
                    Call::FactoryFile {
                        workspace: ws,
                        file: FactoryFile::AcReceipt,
                        commit: "abc123".into()
                    },
                    Call::FactoryFile {
                        workspace: ws,
                        file: FactoryFile::ReviewResult,
                        commit: "abc123".into()
                    },
                    Call::FactoryFile {
                        workspace: ws,
                        file: FactoryFile::ReviewResult,
                        commit: "def456".into()
                    },
                ]
            );
        }

        #[test]
        fn routed_asks_the_fleet_for_a_workspace_no_host_owns() {
            let fleet = FakeWorker::new();
            fleet.on_factory_file(Ok(read()));
            let routed = Routed {
                fleet: &fleet,
                host: None,
            };

            let answer = routed.factory_file(WorkspaceId(id(5)), FactoryFile::AcReceipt, "abc");

            assert_eq!(answer, Ok(read()));
            assert_eq!(fleet.calls().len(), 1);
        }
    }

    #[test]
    fn a_kept_view_is_read_again_after_each_write_to_a_row_it_holds() {
        let (dir, mut store) = open();
        let (me, m, peer, other) = (machine(0), machine(1), machine(2), machine(3));
        store
            .apply(
                &AnyRecord::Session(session_record(
                    m,
                    SessionId(id(20)),
                    WorkspaceId(id(10)),
                    SessionState::Idle,
                )),
                m,
            )
            .unwrap();
        let mut kept = KeptView::default();
        let mut read = |store: &Store| {
            StoreView::read_kept(&mut kept, store, me, BTreeSet::from([m]), BTreeMap::new())
                .unwrap()
        };
        assert_eq!(read(&store).session_turn(SessionId(id(20))), None);

        let turn = turn_of(20, 10);
        store
            .write_own_factory(m, FactoryBody::Turn(turn.clone()))
            .unwrap();
        assert_eq!(read(&store).session_turn(SessionId(id(20))), Some(&turn));

        let held = MachineHeld {
            logins: vec!["bot".into()],
            skill: true,
            ..Default::default()
        };
        store
            .write_own_factory(m, FactoryBody::Held(held.clone()))
            .unwrap();
        assert_eq!(read(&store).held(Target::Machine(m)), Some(&held));

        store
            .apply_factory(
                &FactoryRecord {
                    owner: peer,
                    version: 1,
                    body: FactoryBody::Held(held.clone()),
                },
                peer,
            )
            .unwrap();
        assert_eq!(read(&store).held(Target::Machine(peer)), Some(&held));

        store.note_factory_link(peer, PROTOCOL - 1).unwrap();
        assert_eq!(
            read(&store).protocol(Target::Machine(peer)),
            Some(PROTOCOL - 1)
        );

        let mut second = Store::open(dir.path().join("foundry.db")).unwrap();
        second
            .apply_factory(
                &FactoryRecord {
                    owner: other,
                    version: 1,
                    body: FactoryBody::Held(held.clone()),
                },
                other,
            )
            .unwrap();
        assert_eq!(read(&store).held(Target::Machine(other)), Some(&held));
    }

    #[test]
    fn a_kept_view_shows_an_account_as_soon_as_its_owner_says_it_changed() {
        use foundry_proto::factory::{
            AccountKind, AccountRecord, AccountStatus, IdentityKey, Plan, Provider,
        };
        use foundry_proto::ids::AccountId;

        let (_dir, mut store) = open();
        let (me, peer) = (machine(0), machine(2));
        let mut kept = KeptView::default();
        let mut read = |store: &Store| {
            StoreView::read_kept(&mut kept, store, me, BTreeSet::new(), BTreeMap::new())
                .unwrap()
                .accounts()
                .to_vec()
        };
        assert_eq!(read(&store), []);

        let mut account = AccountRecord {
            id: AccountId::random(),
            owner: peer,
            provider: Provider::Codex,
            kind: AccountKind::ApiKey,
            identity: IdentityKey::new("key", "ours"),
            email: "ours".into(),
            plan: Plan::default(),
            directory: "/accounts/ours".into(),
            default_login: false,
            status: AccountStatus::Ready,
            at_limit: None,
            removed: false,
        };
        for (version, status) in [(1, AccountStatus::Ready), (2, AccountStatus::Failed)] {
            account.status = status;
            store
                .apply_factory(
                    &FactoryRecord {
                        owner: peer,
                        version,
                        body: FactoryBody::Account(account.clone()),
                    },
                    peer,
                )
                .unwrap();
            assert_eq!(read(&store), [account.clone()]);
        }
    }

    #[test]
    fn a_kept_view_takes_the_online_and_unreachable_machines_of_each_read() {
        let (_dir, store) = open();
        let (me, m) = (machine(0), machine(1));
        let mut kept = KeptView::default();
        let first =
            StoreView::read_kept(&mut kept, &store, me, BTreeSet::from([m]), BTreeMap::new())
                .unwrap();
        assert!(first.online(Target::Machine(m)));
        assert_eq!(first.unreachable_for(Target::Machine(m)), Duration::ZERO);

        let away = Duration::from_secs(90);
        let revision = store.fleet_revision().unwrap();
        let second = StoreView::read_kept(
            &mut kept,
            &store,
            me,
            BTreeSet::new(),
            BTreeMap::from([(m, away)]),
        )
        .unwrap();
        assert_eq!(store.fleet_revision().unwrap(), revision);
        assert!(kept.0.as_ref().is_some_and(|(at, _, _)| *at == revision));
        assert!(!second.online(Target::Machine(m)));
        assert_eq!(second.unreachable_for(Target::Machine(m)), away);
    }

    #[test]
    fn a_view_whose_link_protocols_failed_to_read_is_not_kept() {
        let (dir, mut store) = open();
        let (me, peer) = (machine(0), machine(2));
        store.note_factory_link(peer, PROTOCOL - 1).unwrap();
        let other = rusqlite::Connection::open(dir.path().join("foundry.db")).unwrap();
        other
            .execute("UPDATE factory_catch_up SET spoke = 'not a number'", [])
            .unwrap();
        let mut kept = KeptView::default();
        let read = |kept: &mut KeptView| {
            StoreView::read_kept(kept, &store, me, BTreeSet::new(), BTreeMap::new()).unwrap()
        };

        assert_eq!(read(&mut kept).protocol(Target::Machine(peer)), None);
        assert!(kept.0.is_none());
        assert_eq!(read(&mut kept).protocol(Target::Machine(peer)), None);
        assert!(kept.0.is_none());

        other
            .execute(
                "UPDATE factory_catch_up SET spoke = ?1",
                [i64::from(PROTOCOL - 1)],
            )
            .unwrap();
        assert_eq!(
            read(&mut kept).protocol(Target::Machine(peer)),
            Some(PROTOCOL - 1)
        );
        assert!(kept.0.is_some());
    }

    mod factory_build_session {
        use super::*;
        use crate::sync::as_seen;
        use foundry_proto::factory::RunId;

        fn ended_with_a_conversation(owner: MachineId, run: Option<RunId>) -> Record<Session> {
            session_record(
                owner,
                SessionId(id(20)),
                WorkspaceId(id(10)),
                SessionState::Finished,
            )
            .with(|s| {
                s.conversation = Some("conv-a".into());
                s.run = run;
            })
        }

        fn run() -> Option<RunId> {
            Some(RunId::new("acme/widgets", 2056, 1).unwrap())
        }

        #[test]
        fn an_offline_owners_ended_build_session_with_a_conversation_reads_unreachable() {
            let m = machine(1);
            let record = ended_with_a_conversation(m, run());
            let view = StoreView::builder()
                .session(record.clone())
                .turn(turn_of(20, 10))
                .build();
            assert_eq!(
                view.session_state(SessionId(id(20))),
                Some(SessionState::Unreachable)
            );
            let found = view.session_of(WorkspaceId(id(10))).unwrap();
            assert_eq!(
                (found.body.state, found.body.since),
                (SessionState::Unreachable, None)
            );
            let AnyRecord::Session(seen) = as_seen(AnyRecord::Session(record), &BTreeSet::new())
            else {
                panic!("a session");
            };
            assert_eq!(seen.body.state, SessionState::Finished);
        }

        #[test]
        fn an_online_owners_ended_build_session_reads_as_ended() {
            let m = machine(1);
            let view = StoreView::builder()
                .online(m)
                .session(ended_with_a_conversation(m, run()))
                .build();
            assert_eq!(
                view.session_state(SessionId(id(20))),
                Some(SessionState::Finished)
            );
        }

        #[test]
        fn an_offline_owners_ended_person_session_with_a_conversation_still_reads_as_ended() {
            let view = StoreView::builder()
                .session(ended_with_a_conversation(machine(1), None))
                .build();
            assert_eq!(
                view.session_state(SessionId(id(20))),
                Some(SessionState::Finished)
            );
        }
    }

    mod held_from_the_machine {
        use super::*;

        #[test]
        fn a_held_start_says_the_machine_cannot_take_the_session_now_and_why() {
            assert_eq!(
                WorkerError::Held("no sandbox".into()).to_string(),
                "the machine cannot take the session now: no sandbox"
            );
            assert_eq!(
                WorkerError::Held("no sandbox".into()).into_reason(),
                "no sandbox"
            );
        }
    }

    mod gone_and_not_routed {
        use super::*;

        #[test]
        fn a_gone_prints_as_a_failed_and_a_not_routed_as_an_unreachable() {
            assert_eq!(
                WorkerError::Gone("x".into()).to_string(),
                WorkerError::Failed("x".into()).to_string()
            );
            assert_eq!(
                WorkerError::NotRouted("x".into()).to_string(),
                WorkerError::Unreachable("x".into()).to_string()
            );
        }

        #[test]
        fn the_reason_of_a_gone_or_a_not_routed_is_its_words() {
            assert_eq!(WorkerError::Gone("gone".into()).into_reason(), "gone");
            assert_eq!(
                WorkerError::NotRouted("not yet".into()).into_reason(),
                "not yet"
            );
        }
    }

    mod ruling_transcript {
        use super::*;

        #[test]
        fn a_ruling_state_carries_its_sessions_transcript_and_writes_none_when_it_has_none() {
            let read: RulingRead =
                serde_json::from_str(r#"{"state":"done","transcript":"/t/r.jsonl"}"#).unwrap();
            assert_eq!(read.transcript.as_deref(), Some("/t/r.jsonl"));
            assert_eq!(
                serde_json::from_str::<RulingRead>(&serde_json::to_string(&read).unwrap()).unwrap(),
                read
            );

            let older: RulingRead = serde_json::from_str(r#"{"state":"done"}"#).unwrap();
            assert_eq!(older.transcript, None);
            assert!(
                !serde_json::to_string(&older)
                    .unwrap()
                    .contains("transcript")
            );
        }
    }

    mod ruling_stop {
        use super::*;

        #[test]
        fn each_stop_word_reads_as_its_answer_and_any_other_as_unknown() {
            let read = |text: &str| serde_json::from_str::<RulingStopRead>(text).unwrap().stop;
            assert_eq!(read(r#"{"stop":"before_post"}"#), RulingStop::BeforePost);
            assert_eq!(read(r#"{"stop":"posting"}"#), RulingStop::Posting);
            assert_eq!(read(r#"{"stop":"finished"}"#), RulingStop::Finished);
            assert_eq!(read(r#"{"stop":"halfway"}"#), RulingStop::Unknown);
        }

        #[test]
        fn a_stop_is_written_as_its_snake_case_word() {
            let written = serde_json::to_string(&RulingStopRead {
                stop: RulingStop::BeforePost,
            })
            .unwrap();
            assert_eq!(written, r#"{"stop":"before_post"}"#);
        }

        #[test]
        fn a_fake_worker_answers_its_queued_stop_then_finished_and_records_each_call() {
            let worker = FakeWorker::default();
            worker.on_stop_arbiter(Ok(RulingStop::BeforePost));
            assert_eq!(
                worker
                    .stop_arbiter(WorkspaceId(uuid::Uuid::from_u128(4)))
                    .unwrap(),
                RulingStop::BeforePost
            );
            assert_eq!(
                worker
                    .stop_arbiter(WorkspaceId(uuid::Uuid::from_u128(4)))
                    .unwrap(),
                RulingStop::Finished
            );
            assert_eq!(
                worker
                    .calls()
                    .into_iter()
                    .filter(|call| matches!(call, Call::StopArbiter { .. }))
                    .count(),
                2
            );
        }
    }

    mod factory_resume {
        use super::*;

        fn start() -> FactoryStart {
            FactoryStart {
                builder: String::new(),
                project: project(1),
                login: "bot".into(),
                model: "opus".into(),
                effort: "high".into(),
                run: Some(RunId::new("a/b", 7, 2).unwrap()),
                suite_elsewhere: false,
                provider: foundry_proto::factory::Provider::Claude,
            }
        }

        #[test]
        fn each_refusal_maps_to_its_failure_cause() {
            let cases = [
                (ResumeRefused::Gone("x".into()), ResumeFailure::Gone, true),
                (
                    ResumeRefused::Unknown("x".into()),
                    ResumeFailure::Unknown,
                    true,
                ),
                (
                    ResumeRefused::Failed("x".into()),
                    ResumeFailure::Error,
                    true,
                ),
                (
                    ResumeRefused::Refused("x".into()),
                    ResumeFailure::Refused,
                    true,
                ),
                (
                    ResumeRefused::Unreachable("x".into()),
                    ResumeFailure::Unreachable,
                    false,
                ),
            ];
            for (refused, cause, answered) in cases {
                assert_eq!(refused.failure(), cause);
                assert_eq!(refused.answered(), answered);
                assert_eq!(refused.reason(), "x");
            }
        }

        #[test]
        fn the_fake_records_the_call_and_answers_from_its_script() {
            let fake = FakeWorker::default();
            let session = SessionId(id(5));
            let resumed = Resumed {
                session: SessionId(id(6)),
                terminal: TerminalId(id(7)),
                comment: Some(11),
            };
            fake.on_resume_session(Ok(resumed));
            assert_eq!(
                fake.resume_session(session, start(), msg("go"), Some(11))
                    .unwrap(),
                resumed
            );
            assert!(matches!(
                fake.resume_session(session, start(), msg("go"), None),
                Err(ResumeRefused::Unknown(_))
            ));
            let calls = fake.calls();
            assert!(matches!(
                &calls[0],
                Call::ResumeSession { session: s, run: Some(_), first, comment: Some(11), .. }
                    if *s == session && first.line == "go"
            ));
        }

        #[test]
        fn whether_one_started_is_asked_of_the_host_that_owns_its_session_else_of_the_fleet() {
            let (fleet, host) = (FakeWorker::new(), the_host());
            let routed = Routed {
                fleet: &fleet,
                host: Some(&host),
            };
            let run = a_run();
            let (mine, other) = (SessionId(id(12)), SessionId(id(22)));
            for session in [mine, other] {
                assert_eq!(routed.already_resumed(session, &run).unwrap(), None);
            }
            for (worker, asked) in [(&host.worker, mine), (&fleet, other)] {
                assert!(matches!(
                    &worker.calls()[..],
                    [Call::AlreadyResumed { session, run: about }]
                        if *session == asked && *about == run
                ));
            }
        }
    }

    mod council_calls {
        use foundry_proto::settings::CouncilLens;

        use super::*;
        use crate::factory::council::{Risk, Win};
        use crate::factory::ledger::steps::CouncilSite;

        const REFUSED: &str = "this worker runs no council seats";

        fn start() -> CouncilReviewStart {
            CouncilReviewStart {
                project: ProjectId(id(1)),
                repo: "rawphp/softfac".to_owned(),
                pull_request: 12,
                run: "8-1-a1".to_owned(),
                review: 2,
                base: "a".repeat(40),
                head: "b".repeat(40),
                issue_body: "Fix it.".to_owned(),
                title: "fix: it".to_owned(),
                pull_request_body: "Closes #8".to_owned(),
                findings: vec![CouncilFindingHeld {
                    id: "c2".to_owned(),
                    site: Some(CouncilSite {
                        path: "src/a.rs".to_owned(),
                        line: 4,
                    }),
                    text: "the cap".to_owned(),
                    state: CouncilFindingState::Open,
                }],
                closed: Vec::new(),
                next_free: 3,
                seats: CouncilLens::ALL
                    .into_iter()
                    .map(|lens| CouncilSeatStart {
                        provider: foundry_proto::factory::Provider::Claude,
                        lens,
                        model: "opus".to_owned(),
                        effort: "high".to_owned(),
                        added: None,
                    })
                    .collect(),
            }
        }

        fn refused<T: std::fmt::Debug>(answer: Result<T, WorkerError>) {
            match answer {
                Err(WorkerError::Failed(said)) => assert_eq!(said, REFUSED),
                other => panic!("expected the refusal, got {other:?}"),
            }
        }

        #[test]
        fn a_worker_that_does_not_name_the_council_calls_refuses_each_of_them() {
            let host = HostFake::default();
            let ws = WorkspaceId(id(10));
            refused(host.start_council(ws, start()));
            refused(host.council_state(ws, "8-1-a1", &"b".repeat(40)));
            refused(host.stop_council(ws));
            assert!(host.worker.calls().is_empty());
        }

        #[test]
        fn the_council_result_has_its_own_factory_file() {
            assert_eq!(
                FactoryFile::CouncilResult.path(),
                ".factory/council-result.json"
            );
        }

        #[test]
        fn a_start_carries_no_token_and_reads_back_whole() {
            let written = serde_json::to_string(&start()).unwrap();
            assert!(!written.contains("token"));
            let read: CouncilReviewStart = serde_json::from_str(&written).unwrap();
            assert_eq!(read, start());
            let extra = written.replacen('{', r#"{"token":"x","#, 1);
            assert!(serde_json::from_str::<CouncilReviewStart>(&extra).is_err());
        }

        mod reopening {
            use super::*;

            #[test]
            fn closed_ids_are_written_only_when_there_are_some_and_a_start_without_them_reads() {
                let none = serde_json::to_value(start()).unwrap();
                assert!(none.get("closed").is_none(), "{none}");
                let read: CouncilReviewStart = serde_json::from_value(none).unwrap();
                assert!(read.closed.is_empty());

                let mut some = start();
                some.closed = vec!["c1".to_owned()];
                let written = serde_json::to_value(&some).unwrap();
                assert_eq!(written["closed"], serde_json::json!(["c1"]));
                assert_eq!(
                    serde_json::from_value::<CouncilReviewStart>(written).unwrap(),
                    some
                );
            }
        }

        #[test]
        fn each_council_state_reads_by_its_word_and_an_unknown_word_is_unknown() {
            let read = |text: &str| serde_json::from_str::<CouncilReviewRead>(text).unwrap();
            assert_eq!(read(r#"{"state":"running"}"#), CouncilReviewRead::Running);
            assert_eq!(read(r#"{"state":"lost"}"#), CouncilReviewRead::Lost);
            assert_eq!(
                read(r#"{"state":"waits","reason":"at limit"}"#),
                CouncilReviewRead::Waits {
                    reason: "at limit".to_owned()
                }
            );
            assert_eq!(
                read(r#"{"state":"could_not_run","kind":"timed_out","reason":"turn 2","turn":2}"#),
                CouncilReviewRead::CouldNotRun {
                    kind: CouncilNoRun::TimedOut,
                    reason: "turn 2".to_owned(),
                    quoted: None,
                    turn: Some(2),
                }
            );
            let quoting = r#"{"state":"could_not_run","kind":"ended","reason":"seat 2: gone","quoted":"gone"}"#;
            assert_eq!(
                read(quoting),
                CouncilReviewRead::CouldNotRun {
                    kind: CouncilNoRun::Ended,
                    reason: "seat 2: gone".to_owned(),
                    quoted: Some("gone".to_owned()),
                    turn: None,
                }
            );
            assert_eq!(serde_json::to_string(&read(quoting)).unwrap(), quoting);
            assert_eq!(
                read(r#"{"state":"could_not_run","kind":"melted","reason":"x"}"#),
                CouncilReviewRead::CouldNotRun {
                    kind: CouncilNoRun::Unknown,
                    reason: "x".to_owned(),
                    quoted: None,
                    turn: None,
                }
            );
            assert_eq!(read(r#"{"state":"pondering"}"#), CouncilReviewRead::Unknown);
            for kind in [
                (CouncilNoRun::NoVerdict, "no_verdict"),
                (CouncilNoRun::Ended, "ended"),
                (CouncilNoRun::TimedOut, "timed_out"),
                (CouncilNoRun::Wrote, "wrote"),
                (CouncilNoRun::ReadRefused, "read_refused"),
                (CouncilNoRun::StartFailed, "start_failed"),
                (CouncilNoRun::Unprepared, "unprepared"),
            ] {
                assert_eq!(serde_json::to_value(kind.0).unwrap(), kind.1);
            }
        }

        #[test]
        fn a_verdicts_win_and_risk_are_words_and_a_word_not_known_is_no_rating() {
            for (win, word) in [
                (Win::High, "high"),
                (Win::Medium, "medium"),
                (Win::Low, "low"),
            ] {
                assert_eq!(serde_json::to_value(win).unwrap(), word);
                assert_eq!(serde_json::from_value::<Win>(word.into()).unwrap(), win);
            }
            for (risk, word) in [
                (Risk::Low, "low"),
                (Risk::Medium, "medium"),
                (Risk::High, "high"),
            ] {
                assert_eq!(serde_json::to_value(risk).unwrap(), word);
                assert_eq!(serde_json::from_value::<Risk>(word.into()).unwrap(), risk);
            }
            for word in ["HIGH", "", "unknown", "severe"] {
                assert!(
                    serde_json::from_value::<Win>(word.into()).is_err(),
                    "{word}"
                );
                assert!(
                    serde_json::from_value::<Risk>(word.into()).is_err(),
                    "{word}"
                );
            }
            for (win, risk) in [
                (serde_json::json!("HIGH"), serde_json::json!("")),
                (serde_json::json!("severe"), serde_json::json!(7)),
                (serde_json::Value::Null, serde_json::Value::Null),
            ] {
                let verdict = serde_json::json!({
                    "ready": true, "win": win, "risk": risk, "findings": []
                });
                let read: CouncilVerdict = serde_json::from_value(verdict).unwrap();
                assert_eq!((read.win, read.risk), (None, None));
            }
            let bare: CouncilVerdict =
                serde_json::from_value(serde_json::json!({"ready": false})).unwrap();
            assert_eq!((bare.win, bare.risk), (None, None));
            let written = serde_json::to_value(&bare).unwrap();
            assert!(written.get("win").is_none() && written.get("risk").is_none());
            let verdict = serde_json::json!({
                "ready": true, "win": "low", "risk": "high", "findings": []
            });
            let read: CouncilVerdict = serde_json::from_value(verdict).unwrap();
            assert_eq!((read.win, read.risk), (Some(Win::Low), Some(Risk::High)));
        }

        #[test]
        fn a_done_review_reads_back_whole_with_its_seats_and_facts() {
            let done = CouncilReviewRead::Done(CouncilDone {
                seats: vec![CouncilSeatDone {
                    lens: CouncilLens::Intent,
                    model: "opus".to_owned(),
                    effort: "high".to_owned(),
                    turn_one: "COUNCIL-READY: yes\nWIN: high\nRISK: low".to_owned(),
                    turn_two: None,
                    verdicts: vec![CouncilVerdict {
                        ready: false,
                        win: Some(Win::High),
                        risk: Some(Risk::Medium),
                        findings: vec![CouncilFindingGiven {
                            id: "c3".to_owned(),
                            site: None,
                            text: "gap".to_owned(),
                        }],
                        still_open: Some(vec!["c2".to_owned()]),
                    }],
                }],
                clean_pass: false,
                next_free: 4,
                diff_facts: Some("3a00".to_owned()),
                diff_facts_failed: String::new(),
            });
            let written = serde_json::to_string(&done).unwrap();
            assert!(written.starts_with(r#"{"state":"done","#));
            assert!(!written.contains("diff_facts_failed"));
            assert!(!written.contains("turn_two"));
            assert_eq!(
                serde_json::from_str::<CouncilReviewRead>(&written).unwrap(),
                done
            );
        }

        #[test]
        fn the_fake_records_each_council_call_and_answers_its_queued_state_then_running() {
            let fake = FakeWorker::new();
            let ws = WorkspaceId(id(5));
            fake.on_council_state(Ok(CouncilReviewRead::Lost));
            fake.start_council(ws, start()).unwrap();
            assert_eq!(
                fake.council_state(ws, "8-1-a1", "bb").unwrap(),
                CouncilReviewRead::Lost
            );
            assert_eq!(
                fake.council_state(ws, "8-1-a1", "bb").unwrap(),
                CouncilReviewRead::Running
            );
            fake.stop_council(ws).unwrap();
            assert_eq!(
                fake.calls(),
                vec![
                    Call::StartCouncil {
                        workspace: ws,
                        run: "8-1-a1".to_owned(),
                        head: "b".repeat(40),
                    },
                    Call::CouncilState {
                        workspace: ws,
                        run: "8-1-a1".to_owned(),
                        head: "bb".to_owned(),
                    },
                    Call::CouncilState {
                        workspace: ws,
                        run: "8-1-a1".to_owned(),
                        head: "bb".to_owned(),
                    },
                    Call::StopCouncil { workspace: ws },
                ]
            );
        }

        #[test]
        fn a_routed_council_call_goes_to_the_owning_host_else_to_the_fleet() {
            let (fleet, host) = (FakeWorker::new(), the_host());
            let routed = Routed {
                fleet: &fleet,
                host: Some(&host),
            };
            let other = WorkspaceId(id(20));
            routed.start_council(other, start()).unwrap();
            routed.council_state(other, "8-1-a1", "bb").unwrap();
            routed.stop_council(other).unwrap();
            assert_eq!(fleet.calls().len(), 3);
            refused(routed.start_council(WorkspaceId(id(10)), start()));
            assert_eq!(fleet.calls().len(), 3);
        }

        #[test]
        fn a_routed_base_merge_goes_to_the_owning_host_which_leaves_it_alone_else_to_the_fleet() {
            let (fleet, host) = (FakeWorker::new(), the_host());
            let routed = Routed {
                fleet: &fleet,
                host: Some(&host),
            };
            let (other, vim) = (WorkspaceId(id(20)), WorkspaceId(id(10)));
            let merged = BaseMerge::Merged {
                commit: "b".repeat(40),
            };
            fleet.on_merge_base(Ok(merged.clone()));
            assert_eq!(routed.merge_base(other, "main"), Ok(merged));
            assert_eq!(routed.merge_base(vim, "main"), Ok(BaseMerge::LeftAlone));
            assert_eq!(fleet.base_merges(), [(0, other, "main".to_owned())]);
        }

        #[test]
        fn a_routed_release_manager_call_goes_to_the_owning_host_which_refuses_it_else_to_the_fleet()
         {
            let (fleet, host) = (FakeWorker::new(), the_host());
            let routed = Routed {
                fleet: &fleet,
                host: Some(&host),
            };
            let start = || ReleaseManagerStart {
                project: ProjectId(id(4)),
                effort: "high".to_owned(),
                head: "b".repeat(40),
                waiting: Vec::new(),
                testing: Vec::new(),
                note: None,
            };
            let (other, vim) = (WorkspaceId(id(20)), WorkspaceId(id(10)));
            routed.start_release_manager(other, start()).unwrap();
            routed.release_manager_state(other, "bb").unwrap();
            routed.stop_release_manager(other).unwrap();
            assert_eq!(fleet.calls().len(), 3);
            let no = || Err(WorkerError::Failed(NO_RELEASE_MANAGER.to_owned()));
            assert_eq!(routed.start_release_manager(vim, start()), no());
            assert_eq!(routed.release_manager_state(vim, "bb").map(|_| ()), no());
            assert_eq!(routed.stop_release_manager(vim), no());
            assert_eq!(fleet.calls().len(), 3);
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod agent_providers {
    use foundry_proto::factory::Provider;
    use foundry_proto::settings::CouncilLens;

    use super::CouncilSeatStart;

    #[test]
    fn a_seat_start_says_its_provider_only_when_it_is_not_claude() {
        let plain = serde_json::json!({ "lens": "intent", "model": "opus", "effort": "high" });
        let seat: CouncilSeatStart = serde_json::from_value(plain.clone()).unwrap();
        assert_eq!(seat.provider, Provider::Claude);
        assert_eq!(serde_json::to_value(&seat).unwrap(), plain);

        let codex = CouncilSeatStart {
            provider: Provider::Codex,
            lens: CouncilLens::Intent,
            ..seat
        };
        assert_eq!(serde_json::to_value(&codex).unwrap()["provider"], "codex");
    }

    #[test]
    fn a_seat_start_that_still_sends_an_account_is_taken_and_the_account_is_ignored() {
        let plain = serde_json::json!({
            "lens": "intent", "provider": "grok", "model": "grok-4.5", "effort": "high"
        });
        for account in [
            serde_json::json!("org/one@example.com"),
            serde_json::json!("not a key"),
        ] {
            let mut sent = plain.clone();
            sent["account"] = account;
            let seat: CouncilSeatStart = serde_json::from_value(sent.clone()).unwrap();
            assert_eq!(serde_json::to_value(&seat).unwrap(), plain, "{sent}");
        }
    }

    #[test]
    fn a_seat_start_with_any_other_unknown_key_is_refused() {
        let sent = serde_json::json!({
            "lens": "intent", "provider": "grok", "model": "grok-4.5", "effort": "high",
            "efort": "low"
        });
        let refused = serde_json::from_value::<CouncilSeatStart>(sent).unwrap_err();
        assert!(
            refused.to_string().contains("unknown field `efort`"),
            "{refused}"
        );
    }
}
