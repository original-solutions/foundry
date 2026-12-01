//! Factory records, factory settings, host settings and run ids.
//!
//! Factory records are kept and synced apart from P1's records, on a version per owner of their
//! own, and only on links whose two ends speak protocol 5; a `host_run` record only on links
//! whose two ends speak [`HOSTS_SINCE`](crate::messages::HOSTS_SINCE). Each is written only by
//! its owner, and none is ever deleted. The factory settings are shared settings of their own,
//! under the keys [`SettingKey::Factory`](crate::settings::SettingKey::Factory) and
//! [`SettingKey::ProjectFactory`](crate::settings::SettingKey::ProjectFactory), and the host
//! settings under [`SettingKey::Host`](crate::settings::SettingKey::Host) and
//! [`SettingKey::ProjectHost`](crate::settings::SettingKey::ProjectHost).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::ids::{MachineId, ProjectId, SessionId, WorkspaceId};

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
pub struct RunId {
    repo: String,
    issue: u64,
    attempt: u32,
}

const SHAPE: &str = "expected <owner>__<repo>__<issue>__<attempt>";
const REPO_REASON: &str = "the repo must be <owner>/<name>: the owner uses letters, digits and `-` plus single `_` between them, the name uses letters, digits, `.`, `_` and `-` and is not `.` or `..`";

impl RunId {
    /// A run id for `owner/name`, lowercased. Refuses a repo that is not a legal GitHub one.
    pub fn new(repo: &str, issue: u64, attempt: u32) -> Result<Self, String> {
        let repo = normalise_repo(repo).ok_or_else(|| refused(repo, REPO_REASON))?;
        Ok(Self {
            repo,
            issue,
            attempt,
        })
    }

    /// The repo, lowercase `owner/name`.
    pub fn repo(&self) -> &str {
        &self.repo
    }

    /// The issue number in the repo.
    pub fn issue(&self) -> u64 {
        self.issue
    }

    /// Which attempt at the issue this run is.
    pub fn attempt(&self) -> u32 {
        self.attempt
    }

    /// True when the repo is already in the form [`RunId::new`] makes, so the id names one
    /// file and cannot leave the directory it is written in. Only code in this module can build
    /// one that is not.
    fn is_valid(&self) -> bool {
        normalise_repo(&self.repo).as_deref() == Some(self.repo.as_str())
    }
}

/// A run id's parts, written beside each run of a [`FactoryStatus`] so a reader need not take
/// the id apart: `owner` and `repo` lowercase, as [`RunId::repo`] holds them.
#[derive(Serialize)]
pub struct RunParts<'a> {
    pub owner: &'a str,
    pub repo: &'a str,
    pub issue: u64,
    pub attempt: u32,
}

impl RunId {
    /// The id's parts.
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

/// An item of a [`FactoryStatus`] list that may name a run.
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

/// An item written with its run's `parts` beside its own fields. Read back, `parts` is ignored.
#[derive(Serialize)]
struct WithParts<'a, T> {
    #[serde(flatten)]
    item: &'a T,
    #[serde(skip_serializing_if = "Option::is_none")]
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

/// Lowercase `owner/name` after checking both parts, lowercasing ASCII letters only: a Unicode
/// lowercase would fold U+212A (Kelvin) into a `k`. GitHub owners use `[A-Za-z0-9-]`, and
/// Enterprise Managed User logins add a `_`, so an owner may hold single underscores between
/// other characters: none first, none last, never `__`. That is what lets a parse end the owner
/// at the first `__`. Repo names use `[A-Za-z0-9._-]`.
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

/// A number the way the runner writes it: digits, no sign, no leading zero.
fn canonical<T: FromStr>(text: &str) -> Option<T> {
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let leading_zero = text.len() > 1 && text.starts_with('0');
    if digits && !leading_zero {
        text.parse().ok()
    } else {
        None
    }
}

/// A host that makes a run's workspaces itself, in place of a machine of the fleet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostKind {
    /// Vims.
    Vims,
}

impl HostKind {
    /// Every kind this build knows.
    pub const ALL: [Self; 1] = [Self::Vims];

    /// The kind's name, as a claim marker and the ledger write it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vims => "vims",
        }
    }

    /// The kind's name in words a person reads, as a reason gives it.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Vims => "Vims",
        }
    }

    /// The protocol a machine must speak to be sent this host's token, or to take part in the
    /// host's work: the one place that says so.
    pub fn since(self) -> u16 {
        match self {
            Self::Vims => crate::messages::HOSTS_SINCE,
        }
    }
}

impl fmt::Display for HostKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for HostKind {
    type Err = String;

    /// Parses exactly the spelling [`HostKind::as_str`] gives.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text {
            "vims" => Ok(Self::Vims),
            _ => Err(format!("{text:?} is not a host kind this build knows")),
        }
    }
}

/// One host's fleet settings, the setting `host:<kind>`, written with the host's `kind` beside
/// its own fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum HostSettings {
    Vims(VimsSettings),
}

impl HostSettings {
    /// The host these settings are for.
    pub fn kind(&self) -> HostKind {
        match self {
            Self::Vims(_) => HostKind::Vims,
        }
    }
}

/// Vims's fleet settings, `host:vims`. A field left out reads as its default.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VimsSettings {
    /// The repo owners whose projects may be built on Vims.
    pub owners: Vec<String>,
    /// The one GitHub login Vims runs act as.
    pub login: String,
    /// The vCPU the lease holder counts its running workspaces against.
    pub vcpu_limit: u32,
}

impl Default for VimsSettings {
    fn default() -> Self {
        Self {
            owners: vec!["Trilogy-Care".into()],
            login: "tomkaczocha".into(),
            vcpu_limit: 8,
        }
    }
}

/// One project's host setting, the setting `host:<project id>`: the host's `kind`, its switch,
/// its pause, its login and the host's own options, all at one level. Only the kind must be
/// written; anything else left out reads as off, not paused and blank.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectHost {
    /// The factory builds the project on the host.
    #[serde(default)]
    pub on: bool,
    /// Claims are paused for this project.
    #[serde(default)]
    pub paused: bool,
    /// The GitHub login the project acts as, written when the host is turned on.
    #[serde(default)]
    pub login: String,
    /// The host's kind and its own options.
    #[serde(flatten)]
    pub options: HostOptions,
}

impl ProjectHost {
    /// The host the project is set for.
    pub fn kind(&self) -> HostKind {
        self.options.kind()
    }
}

/// A host's own options for one project, tagged by the host's `kind`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum HostOptions {
    Vims(VimsOptions),
}

impl HostOptions {
    /// The host these options are for.
    pub fn kind(&self) -> HostKind {
        match self {
            Self::Vims(_) => HostKind::Vims,
        }
    }
}

/// Vims's options for one project. A field left out reads as blank, and blank means none.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VimsOptions {
    /// The template a build workspace is made from.
    pub template: String,
    /// The template a gate workspace is made from, when it is not the build template.
    pub gate_template: String,
}

impl VimsOptions {
    /// The build template, or `None` when it is blank.
    pub fn template(&self) -> Option<&str> {
        named(&self.template)
    }

    /// The gate template, or `None` when it is blank, which means the gate uses the build
    /// template.
    pub fn gate_template(&self) -> Option<&str> {
        named(&self.gate_template)
    }
}

/// `text` unless it is blank.
fn named(text: &str) -> Option<&str> {
    (!text.trim().is_empty()).then_some(text)
}

/// A workspace's role in its run and its round, as a `vims` call's idempotency key names it:
/// `build`, or `g<k>`, `r<k>` and `f<k>` for the k-th gate, resume and feedback round.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WorkspaceRole {
    /// The run's build workspace: `build`.
    Build,
    /// The k-th gate's workspace: `g<k>`.
    Gate(u32),
    /// The k-th resume's workspace: `r<k>`.
    Resume(u32),
    /// The k-th feedback round's workspace: `f<k>`.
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

    /// Parses exactly the text [`WorkspaceRole`]'s `Display` gives: the round is digits with no
    /// sign and no leading zero.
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

    /// Parses `<owner>__<repo>__<issue>__<attempt>`, lowercasing the owner and repo. The owner
    /// never holds `__`, so it ends at the first `__`. The last two fields are numbers, so they
    /// are taken from the right. What is left in the middle is the repo name, which may itself
    /// hold `__`.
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

/// A factory record: written only by its owner, under the owner's factory version, which only
/// goes up and is apart from its version for P1's records. Written with the body's `kind` beside
/// the owner and version, as P1's records are.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FactoryRecord {
    pub owner: MachineId,
    pub version: u64,
    #[serde(flatten)]
    pub body: FactoryBody,
}

/// What a factory record holds, tagged by `kind`. A kind this build does not know is an error.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "body")]
pub enum FactoryBody {
    /// One step of a run.
    #[serde(rename = "run_event")]
    RunEvent(RunEvent),
    /// What the factory of one project looks like to the machine that wrote it.
    #[serde(rename = "factory_status")]
    Status(FactoryStatus),
    /// The GitHub logins the owner holds a token for, and whether it has the skill.
    #[serde(rename = "machine_held")]
    Held(MachineHeld),
    /// The newest turn of one of the owner's factory sessions.
    #[serde(rename = "session_turn")]
    Turn(SessionTurn),
    /// What a run's lease holder has asked of the run's host. Carried only from
    /// [`HOSTS_SINCE`](crate::messages::HOSTS_SINCE).
    #[serde(rename = "host_run")]
    HostRun(HostRun),
}

impl FactoryBody {
    /// The `kind` the body is written under.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::RunEvent(_) => "run_event",
            Self::Status(_) => "factory_status",
            Self::Held(_) => "machine_held",
            Self::Turn(_) => "session_turn",
            Self::HostRun(_) => "host_run",
        }
    }

    /// The first protocol whose links carry a record of this kind: a peer on an older one
    /// refuses the kind.
    pub fn since(&self) -> u16 {
        match self {
            Self::HostRun(_) => crate::messages::HOSTS_SINCE,
            Self::RunEvent(_) | Self::Status(_) | Self::Held(_) | Self::Turn(_) => {
                crate::messages::FACTORY_SINCE
            }
        }
    }
}

/// What makes a factory record one record: its kind and an id within the kind. A newer version
/// of a key from the same owner replaces the one held.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FactoryKey {
    pub kind: &'static str,
    pub id: String,
}

impl FactoryRecord {
    /// The record's key. Every run event is a record of its own, `<run>/<owner>/<version>`, as
    /// no event is ever rewritten. A status is one per project and writer,
    /// `<project>/<owner>`. A machine's logins held are keyed by the machine. A session's turn
    /// is one per session and writer, `<session>/<owner>`, so a machine that does not own a
    /// session never takes the key its owner writes the session's turns under; the reader takes
    /// the turn of the machine that owns the session's P1 record. A host run is one per run and
    /// lease generation, `<run>/<generation>`: each generation has one holder, so no machine
    /// writes another's.
    pub fn key(&self) -> FactoryKey {
        let id = match &self.body {
            FactoryBody::RunEvent(event) => {
                format!("{}/{}/{}", event.run, self.owner, self.version)
            }
            FactoryBody::Status(status) => format!("{}/{}", status.project, self.owner),
            FactoryBody::Held(_) => self.owner.to_string(),
            FactoryBody::Turn(turn) => format!("{}/{}", turn.session, self.owner),
            FactoryBody::HostRun(host) => format!("{}/{}", host.run, host.generation),
        };
        FactoryKey {
            kind: self.body.kind(),
            id,
        }
    }
}

/// One step of a run. `ts`, `ms`, `event`, `data` and `cause` are a line of the runner's ledger,
/// unchanged: written without `run` and `generation`, this has the line's keys and values. Keys
/// inside `data` and `cause` are written in sorted order, which the runner's reader does not
/// depend on. A run's events are
/// ordered by `generation`, then by the writer's factory version; never by `ts` or `ms`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunEvent {
    pub run: RunId,
    /// The lease generation the event was written under.
    pub generation: u64,
    /// The writer's wall-clock time, as the runner formats it.
    pub ts: String,
    /// The same time as Unix epoch milliseconds.
    pub ms: u64,
    pub event: String,
    pub data: Value,
    /// Which part of the factory wrote the line, and why. Left out of the line when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<Value>,
}

/// What a run's lease holder has asked of the run's host, so the next holder knows what each
/// call was made with (P2c, "Keys"). Written before the call it describes, one record per run
/// and lease generation. It names the host's `kind`; the rest is that host's own, at the same
/// level.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostRun {
    pub run: RunId,
    /// The lease generation the record was written under.
    pub generation: u64,
    /// The host's kind and its own body.
    #[serde(flatten)]
    pub body: HostRunBody,
}

/// A host's own part of a [`HostRun`], tagged by the host's `kind`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum HostRunBody {
    Vims(VimsRun),
}

impl HostRunBody {
    /// The host the run is on.
    pub fn kind(&self) -> HostKind {
        match self {
            Self::Vims(_) => HostKind::Vims,
        }
    }
}

/// A run's workspaces on Vims. A workspace stays here until Vims has confirmed its removal.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VimsRun {
    pub workspaces: Vec<VimsWorkspace>,
}

/// One Vims workspace of a run, and what its calls were made with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VimsWorkspace {
    pub role: WorkspaceRole,
    /// The source key it is made from: a template's, or `golden:<digest>` read from the
    /// workspace.
    pub source: String,
    /// The commit it is checked out at.
    pub commit: String,
    /// The commands of its setup, in order.
    #[serde(default)]
    pub setup: Vec<String>,
    /// The attempt number each step is on, by the step as its key names it, such as `create`
    /// or `provision:1`.
    #[serde(default)]
    pub attempts: BTreeMap<String, u32>,
    /// Its Vims id (`wsp_…`), once Vims has given it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vims_id: Option<String>,
    /// Claude Code's own session id, once turn 1 has reported it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The model every turn of the workspace is launched with, from the factory settings of
    /// its first turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The effort every turn of the workspace is launched with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The newest turn's launch as it was asked, so a holder that takes over sends the same
    /// `body:<n>` and `turn:<n>` request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<VimsLaunch>,
    /// The k of each `start:<k>` sent for a workspace Vims put to sleep while a turn ran. Such a
    /// start is no wake after a rest of ours.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub sleep_starts: BTreeSet<u32>,
    /// The source key the round's gates are made from, written on the round's build, resume or
    /// feedback entry before its first create: the gate template's, or the build template's own
    /// when the project names none. Absent on an entry a takeover adopted from `vims show`, and
    /// on a gate's entry, whose own key is its `source`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_source: Option<String>,
    /// How many of a gate's `setup` commands after its fetch and checkout are `provision`
    /// commands: the rest are `gate` commands. Only a gate's entry holds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provisions: Option<u32>,
    /// The checkout path of the repo in the template the round's gates are made from, written
    /// with `gate_source` before the round's first create. On a round's entry it is the path its
    /// gates will check out at; on a gate's entry, the path that gate checks out at, copied from
    /// its round with the key its `source` holds, so the path always goes with the key it was
    /// read beside.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate_path: Option<String>,
    /// The connection a gate's read-only grant is put on and taken away from, chosen when the
    /// gate's workspace is made and written before its create is sent. Only a gate's entry holds
    /// it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_connection: Option<String>,
}

/// One turn's launch as it was asked of Vims.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VimsLaunch {
    /// The turn's number.
    pub turn: u32,
    /// The line Claude Code is given on its standard input, with the body's path in it.
    pub line: String,
    /// The body still to be written for the turn, `None` once its `body:<n>` operation has
    /// finished or when the message has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
}

/// One project's factory as one machine sees it, written by the acting coordinator each pass.
/// A writer that does not hold the lease says why in `not_holding`, and nothing more.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FactoryStatus {
    pub project: ProjectId,
    /// The writer's pass count, which only rises.
    pub pass: u64,
    /// Whether the writer holds the project's lease.
    pub holds: bool,
    /// The lease generation the writer holds, or the highest it has seen.
    pub generation: u64,
    pub not_holding: Option<NotHolding>,
    /// Why the factory is idle, when it is.
    pub idle: Option<String>,
    /// The repo sets a `factory.owner`, which is ignored.
    pub owner_ignored: bool,
    /// The ready queue in claim order, each with why it waits.
    #[serde(serialize_with = "with_parts")]
    pub ready: Vec<Waiting>,
    /// Feedback rounds that wait to start.
    #[serde(serialize_with = "with_parts")]
    pub feedback_waiting: Vec<Waiting>,
    #[serde(serialize_with = "with_parts")]
    pub runs: Vec<LiveRun>,
    /// Runs that are stuck or wait for answers.
    #[serde(serialize_with = "with_parts")]
    pub held_up: Vec<HeldUp>,
    /// Runs with a gate that could not run at all.
    pub gate_infra: Vec<RunId>,
    /// The last finished runs, newest first.
    #[serde(serialize_with = "with_parts")]
    pub finished: Vec<FinishedRun>,
    /// Issues in `triage` or `building` whose newest claim is not Foundry's.
    pub foreign: Vec<ForeignClaim>,
    /// The project's workspaces on a host that are still to be removed: a run that has ended is
    /// no longer a live run. Not written when empty, so a peer before
    /// [`HOSTS_SINCE`](crate::messages::HOSTS_SINCE) reads the status as it always has.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub to_remove: Vec<HostWorkspace>,
    /// The GitHub credential the writer's newest pass acted with. `None` before the first pass,
    /// when the writer holds no token, and in a status from a peer that predates the field.
    #[serde(default)]
    pub credential: Option<ActingAs>,
}

/// A workspace on a host that is still to be removed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostWorkspace {
    pub kind: HostKind,
    /// The run it was made for.
    pub run: RunId,
    /// Its name on the host.
    pub name: String,
    /// What is still owed on it before it is stopped or gone, such as a stop that is pending, or
    /// that the host cannot be reached and it may still be running. Not written when nothing is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits_on: Option<String>,
}

/// The GitHub credential a factory pass acts with: the org's GitHub App, by its slug, or a
/// login, by its name. Neither is a secret. Shown as `app <slug>` or `login <login>`.
/// Written with its words beside it, as `text`, so a reader shows them as they are. Read back,
/// `text` is ignored.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ActingAs {
    App { slug: String },
    Login { login: String },
}

/// How [`ActingAs`] is written.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ActingAsWritten<'a> {
    App { slug: &'a str, text: String },
    Login { login: &'a str, text: String },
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

/// Why a writer does not hold a project's lease.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NotHolding {
    /// It holds no token for the project's login.
    NoToken { login: String },
    /// The lease ref names this holder at this generation.
    HeldBy { machine: MachineId, generation: u64 },
}

/// An issue, or a run's feedback round, that waits to start, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiting {
    pub issue: u64,
    pub title: String,
    pub reason: String,
    /// The run a feedback round belongs to. `None` for a ready issue, which has no run yet.
    #[serde(default)]
    pub run: Option<RunId>,
}

/// A run in progress.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveRun {
    pub run: RunId,
    pub title: String,
    pub step: String,
    /// The machine its active workspace is on; for a run on a host, the lease holder.
    pub machine: MachineId,
    pub gate_retries_used: u32,
    pub minutes_used: u64,
    pub workspaces: Vec<WorkspaceId>,
    pub sessions: Vec<SessionId>,
    /// Whether the run holds one of the fleet's run slots, by `ledger::list::holds_slot`. False in
    /// a status from a peer built before it was written.
    #[serde(default)]
    pub holds_slot: bool,
    /// Whether a gate of the run is running, which holds one of the fleet's gate slots. False in
    /// a status from a peer built before it was written.
    #[serde(default)]
    pub holds_gate: bool,
    /// Whether a newer session is owed or on its way: an interruption the factory carries on, a
    /// relaunch it decided whose session the ledger does not name yet, or a feedback round with
    /// no session launched yet. Its listed session is then the old one. False in a status from a
    /// peer built before it was written.
    #[serde(default)]
    pub relaunching: bool,
    /// Where the run is on its host. Absent for a fleet run, and then not written, so a peer
    /// before [`HOSTS_SINCE`](crate::messages::HOSTS_SINCE) reads every run as it always has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<RunOnHost>,
    /// Whether a `building` run's session has reported its pull request, which now waits on its
    /// gate or its required checks. The label stays `building` until the gate passes, so the
    /// step alone cannot say it. Not written when false, so an older peer reads the run as before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gating: bool,
    /// The pull request its session reported, once it has; the newest when a round reported
    /// another. Not written before then, so an older peer reads the run as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_url: Option<String>,
}

/// A run's place on its host, as its lease holder sees it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunOnHost {
    pub kind: HostKind,
    /// The run's active workspace's name on the host.
    pub workspace: String,
    /// Whether the host cannot be reached.
    pub unreachable: bool,
    /// What the run waits on, when it waits. Not written when it waits on nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits_on: Option<String>,
}

/// A run that waits on a person.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldUp {
    pub run: RunId,
    pub kind: HeldUpKind,
    pub reason: String,
    /// The run's current workspaces, as a live run's are. Empty in a status from a peer built
    /// before held-up runs named them.
    #[serde(default)]
    pub workspaces: Vec<WorkspaceId>,
    /// The pull request the run reported, else the one it finished with. `None` in a status
    /// from a peer built before held-up runs named it.
    #[serde(default)]
    pub pr_url: Option<String>,
    /// The session the run launched last (at most one today). Empty in a status from a peer
    /// built before held-up runs named it.
    #[serde(default)]
    pub sessions: Vec<SessionId>,
    /// Whether a person may retry the run from its attention item. False for a run that stopped
    /// on its issue text or its approval, for one whose stop the factory did not record, and in
    /// a status from a peer built before held-up runs said so.
    #[serde(default)]
    pub retryable: bool,
    /// When the instructor's approval the run was started on was recorded (its `approved`
    /// step), in GitHub's form. `None` for a run with none recorded and in a status from a peer
    /// built before held-up runs carried it: such a run is not retried from its item, since a
    /// retry checks the issue text against this approval.
    #[serde(default)]
    pub approved_at: Option<String>,
    /// The machine of the run's newest placed session or workspace, as the run's ledger writes
    /// it: a machine id, or the kind of a host. `None` for a run that placed no session and in a
    /// status from a peer built before held-up runs named it.
    #[serde(default)]
    pub machine: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeldUpKind {
    Stuck,
    NeedsInfo,
}

/// A run that ended, and how, as the runner's `finished` event says it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FinishedRun {
    pub run: RunId,
    pub title: String,
    pub outcome: RunOutcome,
    /// Set for a run that ended because its pull request did.
    pub pr_end: Option<PrEnd>,
    pub pr_url: Option<String>,
}

/// How a run ended: the runner's `Outcome`, written as the runner writes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RunOutcome {
    PrOpen,
    Stuck,
    NeedsInfo,
}

/// How a run's pull request ended: the runner's `PrEnd`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PrEnd {
    Merged,
    Closed,
}

/// An issue claimed by something other than Foundry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForeignClaim {
    pub issue: u64,
    pub title: String,
    /// The factory label it is in, without the `factory:` prefix.
    pub state: String,
}

/// The GitHub logins a machine holds a token for, whether it has the `factory-build` skill, its
/// default login, and which gateway keys it holds. Names only: no value is in the record.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineHeld {
    pub logins: Vec<String>,
    pub skill: bool,
    /// The login `github default` names, when it names one. None from a machine that predates it.
    #[serde(default)]
    pub default: Option<String>,
    /// Which gateway keys are set. None from a machine that predates it, and when the names could
    /// not be read.
    #[serde(default)]
    pub gateway: Option<GatewayKeys>,
    /// Whether the Vims token (`vims`) is set, never its value. None from a peer that predates
    /// it, and when the names could not be read.
    #[serde(default)]
    pub vims: Option<bool>,
}

impl MachineHeld {
    /// Whether the machine holds `kind`'s token: None when its record does not say (a peer that
    /// predates the flag, or names that could not be read).
    pub fn token(&self, kind: HostKind) -> Option<bool> {
        match kind {
            HostKind::Vims => self.vims,
        }
    }
}

/// Which gateway keys a machine holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayKeys {
    /// The gateway key is set.
    pub key: bool,
    /// The gateway management key is set.
    pub management: bool,
}

/// The newest turn of a factory session, written by its machine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTurn {
    pub session: SessionId,
    pub workspace: WorkspaceId,
    pub project: ProjectId,
    /// The newest turn's number, which only rises.
    pub turn: u64,
    /// How many prompts the session has had submitted.
    pub prompts: u64,
    /// Whether a question waits.
    pub question: bool,
}

/// The fleet's factory settings. A field left out reads as its default.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FactorySettings {
    /// Claims are paused for every project.
    pub paused: bool,
    /// How often a pass runs: from [`POLL_SECONDS_MIN`] to [`POLL_SECONDS_MAX`]. Nothing else
    /// parses, and nothing else is written.
    #[serde(
        serialize_with = "write_poll_seconds",
        deserialize_with = "read_poll_seconds"
    )]
    pub poll_seconds: u32,
    /// How often a run in `pr-open` reads new feedback.
    pub feedback_seconds: u64,
    /// Runs that hold a slot at once.
    pub max_runs: u32,
    /// Gates that run at once.
    pub max_gates: u32,
    /// The model a factory session starts with.
    pub model: String,
    /// The effort a factory session starts with.
    pub effort: String,
}

/// The shortest `poll_seconds`.
pub const POLL_SECONDS_MIN: u32 = 10;
/// The longest `poll_seconds`.
pub const POLL_SECONDS_MAX: u32 = 60;

fn poll_seconds_refused(seconds: impl fmt::Display) -> String {
    format!("poll_seconds is {seconds}: it must be from {POLL_SECONDS_MIN} to {POLL_SECONDS_MAX}")
}

/// Refuses to write a `poll_seconds` that would not read back: the receiver would refuse the
/// whole settings copy, as [`crate::serialize_finite`] says of a non-finite number.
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
        }
    }
}

/// How much of the fleet a project's runs may take beside the others'. A project's share is its
/// weight: High 4, Normal 2, Low 1.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Priority {
    High,
    #[default]
    Normal,
    Low,
}

impl Priority {
    /// The project's share of the fleet, against the others'.
    pub fn weight(self) -> u32 {
        match self {
            Self::High => 4,
            Self::Normal => 2,
            Self::Low => 1,
        }
    }
}

/// One project's factory setting. A field left out reads as its default: off, no logins, not
/// paused, normal priority.
///
/// It writes `logins` and also `login` (the first, or empty) so a peer on an older release still
/// reads the first login. It reads `logins` when present, else a non-empty `login` as a one-item
/// list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectFactory {
    /// The factory watches the project.
    pub on: bool,
    /// The GitHub logins the project acts as, in order, written when the factory is turned on.
    pub logins: Vec<String>,
    /// Claims are paused for this project.
    pub paused: bool,
    /// The project's share of the fleet's machines.
    pub priority: Priority,
}

impl ProjectFactory {
    /// The first login, or empty when none.
    pub fn first_login(&self) -> &str {
        self.logins.first().map_or("", String::as_str)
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
}

#[derive(Serialize)]
struct ProjectFactoryWrite<'a> {
    on: bool,
    logins: &'a [String],
    login: &'a str,
    paused: bool,
    priority: Priority,
}

impl<'de> Deserialize<'de> for ProjectFactory {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let read = ProjectFactoryRead::deserialize(deserializer)?;
        let logins = match (read.logins, read.login) {
            (Some(logins), _) => logins,
            (None, Some(login)) if !login.is_empty() => vec![login],
            (None, _) => Vec::new(),
        };
        Ok(Self {
            on: read.on,
            logins,
            paused: read.paused,
            priority: read.priority,
        })
    }
}

impl Serialize for ProjectFactory {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        ProjectFactoryWrite {
            on: self.on,
            logins: &self.logins,
            login: self.first_login(),
            paused: self.paused,
            priority: self.priority,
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
    fn every_host_kind_is_listed_in_all() {
        // No wildcard arm: a new kind stops this compiling until it is named here.
        let kinds = |kind: HostKind| match kind {
            HostKind::Vims => [HostKind::Vims],
        };
        for kind in kinds(HostKind::Vims) {
            assert!(HostKind::ALL.contains(&kind), "{kind:?} is not in ALL");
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

    // The runner's `src/ledger/runId.test.ts` at 8ed9bef, for the numeric issues a GitHub
    // repo has.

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
        // U+212A KELVIN SIGN lowercases to an ASCII `k` under Unicode rules.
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

    // Factory records.

    /// Two lines of the runner's `src/ledger/ledger.test.ts` at 8ed9bef, one with a cause and one
    /// without, and a third made for this test from its `gate_command` data, with a null and a
    /// negative number added.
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
            }],
            feedback_waiting: vec![Waiting {
                issue: 130,
                title: "feat: the store".into(),
                reason: "every run slot is held".into(),
                run: Some(other.clone()),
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
            }],
            held_up: vec![
                HeldUp {
                    run: other.clone(),
                    kind: HeldUpKind::Stuck,
                    reason: "the gate failed".into(),
                    workspaces: vec![WorkspaceId::random()],
                    pr_url: None,
                    sessions: vec![],
                    retryable: true,
                    approved_at: Some("2026-11-20T10:00:00Z".into()),
                    machine: None,
                },
                HeldUp {
                    run: id.clone(),
                    kind: HeldUpKind::NeedsInfo,
                    reason: "1. Which login?".into(),
                    workspaces: vec![],
                    pr_url: None,
                    sessions: vec![],
                    retryable: false,
                    approved_at: None,
                    machine: None,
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

    /// [`status`] for a project on Vims: its run is on the host, and a workspace of an ended
    /// run is still to be removed.
    pub(crate) fn vims_status() -> FactoryStatus {
        let mut status = status();
        status.runs[0].host = Some(RunOnHost {
            kind: HostKind::Vims,
            workspace: "foundry-129-build".into(),
            unreachable: true,
            waits_on: Some("Vims's quota: 8 of 8 vCPU in use".into()),
        });
        status.to_remove = vec![HostWorkspace {
            kind: HostKind::Vims,
            run: new_run("original-solutions/foundry", 99, 1),
            name: "foundry-99-g1".into(),
            waits_on: Some("Vims cannot be reached, so it may still be running".into()),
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
                    },
                ],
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
        // A workspace that holds none of them writes none of them, and a record written before
        // they existed reads with them empty.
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
        // The launch with no body, once its body is written.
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
        // Absent, neither is written, and a record written before they existed reads.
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
            vims: None,
            logins: vec!["tomkaczocha".into(), "rawphp".into()],
            skill: true,
            default: Some("rawphp".into()),
            gateway: Some(GatewayKeys {
                key: true,
                management: false,
            }),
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
        ]
    }

    /// The runner's `Outcome` and `PrEnd` in `src/ledger/events.ts` at 8ed9bef, and nothing else.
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

    #[test]
    fn a_factory_record_is_written_with_its_kind_beside_its_owner_and_version() {
        let kinds = [
            "run_event",
            "factory_status",
            "machine_held",
            "session_turn",
            "host_run",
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
                vims: None,
                logins: vec!["a".into()],
                skill: false,
                default: None,
                gateway: None,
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

        // One record per event: two events of a run, by one owner or two, never share a key.
        let first = record(owner, 1, FactoryBody::RunEvent(event.clone()));
        let second = record(owner, 2, FactoryBody::RunEvent(event.clone()));
        let elsewhere = record(other, 1, FactoryBody::RunEvent(event.clone()));
        assert_ne!(first.key(), second.key());
        assert_ne!(first.key(), elsewhere.key());
        assert!(first.key().id.starts_with(&event.run.to_string()));

        // One status per project and writer, rewritten under new versions.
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

        // One `MachineHeld` per machine.
        let held_mine = record(owner, 1, FactoryBody::Held(held()));
        let held_again = record(owner, 5, FactoryBody::Held(MachineHeld::default()));
        let held_theirs = record(other, 1, FactoryBody::Held(held()));
        assert_eq!(held_mine.key(), held_again.key());
        assert_ne!(held_mine.key(), held_theirs.key());
        assert_eq!(held_mine.key().id, owner.to_string());

        // One `SessionTurn` per session and writer, so a machine that does not own a session
        // never takes the key its owner writes the session's turns under.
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

        // One `host_run` per run and lease generation: the holder rewrites its own under new
        // versions, and the next holder writes its own under the next generation.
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

        // Kinds never share a key.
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

    /// A status from a peer built before held-up runs named their workspaces still parses,
    /// each held-up run with none.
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

    /// A status from a peer built before held-up runs named a pull request and sessions still
    /// parses, each held-up run with no pull request and no sessions.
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
                .all(|held| held.pr_url.is_none() && held.sessions.is_empty())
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
    fn a_project_setting_with_logins_writes_the_list_and_the_first_login() {
        let setting = ProjectFactory {
            on: true,
            logins: vec!["tomkaczocha".into(), "rawphp".into()],
            ..ProjectFactory::default()
        };
        let json = serde_json::to_value(&setting).unwrap();
        assert_eq!(json["logins"], serde_json::json!(["tomkaczocha", "rawphp"]));
        assert_eq!(json["login"], "tomkaczocha");
        let back: ProjectFactory = serde_json::from_value(json).unwrap();
        assert_eq!(back, setting);
        let wins: ProjectFactory =
            serde_json::from_str(r#"{"login":"old","logins":["a","b"]}"#).unwrap();
        assert_eq!(wins.logins, vec!["a".to_owned(), "b".to_owned()]);
    }

    #[test]
    fn a_project_setting_with_an_empty_list_writes_an_empty_login() {
        let setting = ProjectFactory::default();
        let json = serde_json::to_value(&setting).unwrap();
        assert_eq!(json["logins"], serde_json::json!([]));
        assert_eq!(json["login"], "");
        let back: ProjectFactory = serde_json::from_value(json).unwrap();
        assert_eq!(back, setting);
    }

    /// A status from a peer built before held-up runs said whether they can be retried still
    /// parses, and none of its held-up runs can be: an older factory never checked the stop.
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

    /// A status from a peer built before held-up runs carried their approval still parses,
    /// each with none, which no retry goes ahead on.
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
        // What Vims has not given yet is not written.
        let gate = json["workspaces"][1].as_object().unwrap();
        assert!(!gate.contains_key("vims_id"), "{json}");
        assert!(!gate.contains_key("session"), "{json}");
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
                            },
                        ],
                    }),
                }),
            }
        );
        // A host this build does not know is refused.
        let unknown = json.replace(r#""kind":"vims""#, r#""kind":"kubernetes""#);
        parse_error::<FactoryRecord>(&unknown);
    }

    #[test]
    fn each_factory_record_needs_the_protocol_that_first_carries_it() {
        use crate::messages::{FACTORY_SINCE, HOSTS_SINCE};
        for record in records() {
            let needs = match record.body {
                FactoryBody::HostRun(_) => HOSTS_SINCE,
                _ => FACTORY_SINCE,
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
        // And a status from before them reads with neither.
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
        // A run, or a workspace to remove, that waits on nothing does not say so.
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
        assert_eq!(read.held_up, status.held_up);
        assert_eq!(read.finished, status.finished);
        // As a record from a protocol 8 peer, too.
        let record = FactoryRecord {
            owner: MachineId::random(),
            version: 3,
            body: FactoryBody::Status(status),
        };
        let json = serde_json::to_value(&record).unwrap();
        serde_json::from_value::<v7::FactoryStatus>(json["body"].clone()).unwrap();
    }

    /// [`LiveRun`] and [`FactoryStatus`] as they stood at `PROTOCOL = 7`, copied, so a status a
    /// protocol 8 machine writes is checked against what a protocol 7 peer runs.
    mod v7 {
        // Copied as it stood: the test reads only some of what it parses.
        #![allow(dead_code)]

        use serde::Deserialize;

        use crate::factory::{FinishedRun, ForeignClaim, HeldUp, NotHolding, RunId, Waiting};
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
    }
}
