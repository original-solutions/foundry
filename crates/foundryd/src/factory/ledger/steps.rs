use super::events::{CauseStep, Event, names};

use std::collections::BTreeSet;
use std::convert::Infallible;
use std::fmt;
use std::str::FromStr;

use foundry_proto::director_thread::CouncilAbsent;
use foundry_proto::factory::{Provider, RunEvent, RunId};
use foundry_proto::ids::{MachineId, SessionId};
use foundry_proto::settings::{CouncilLens, skill_name_ok};
use uuid::Uuid;

use crate::factory::council::{Risk, Win};
use crate::factory::receipt::NeedsPerson;
use crate::factory::text::is_commit_id;
use crate::factory::worker::CouncilSeatStart;
use crate::review_prompts::Part;
use crate::secrets::is_login;

pub(crate) fn canonical<T: FromStr>(text: &str) -> Option<T> {
    let plain = !text.is_empty()
        && text.bytes().all(|b| b.is_ascii_digit())
        && (text == "0" || !text.starts_with('0'));
    if plain { text.parse().ok() } else { None }
}

pub const SERVER_ERROR_RETRIES: u32 = 12;

fn lenient<T: FromStr>(text: &str) -> Option<T> {
    text.parse().ok()
}

fn review_ids(text: &str) -> Option<Vec<String>> {
    let mut ids: Vec<String> = Vec::new();
    for id in text.split(',') {
        if id.is_empty() || ids.iter().any(|seen| seen == id) {
            return None;
        }
        ids.push(id.to_owned());
    }
    Some(ids)
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ruling {
    pub id: String,
    pub ruling: Ruled,
    pub reason: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Ruled {
    Stands,
    Wrong,
    Unsure,
}

fn rulings(text: &str) -> Option<Vec<Ruling>> {
    let rulings: Vec<Ruling> = serde_json::from_str(text).ok()?;
    let mut ids: Vec<&str> = Vec::new();
    for ruling in &rulings {
        let id = ruling.id.as_str();
        if id.is_empty() || id.contains([' ', ',']) || ids.contains(&id) {
            return None;
        }
        ids.push(id);
    }
    (!rulings.is_empty()).then_some(rulings)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CouncilKind {
    Review,
    Shadow,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeHeld {
    Condition { condition: usize, words: String },
    Refused { message: String },
    Lost,
}

pub const MERGE_CONDITIONS: usize = 12;

impl MergeHeld {
    fn parse(text: &str) -> Option<MergeHeld> {
        match text.split_once(' ') {
            None => (text == "lost").then_some(MergeHeld::Lost),
            Some(("refused", message)) => Some(MergeHeld::Refused {
                message: message.to_owned(),
            }),
            Some((condition, words)) => Some(MergeHeld::Condition {
                condition: canonical::<usize>(condition)
                    .filter(|condition| (1..=MERGE_CONDITIONS).contains(condition))?,
                words: Some(words).filter(|words| !words.is_empty())?.to_owned(),
            }),
        }
    }
}

impl fmt::Display for MergeHeld {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MergeHeld::Condition { condition, words } => write!(f, "{condition} {words}"),
            MergeHeld::Refused { message } => write!(f, "refused {message}"),
            MergeHeld::Lost => f.write_str("lost"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueJoinedBy {
    Press,
    Itself,
}

impl QueueJoinedBy {
    fn parse(text: &str) -> Option<QueueJoinedBy> {
        match text {
            "press" => Some(QueueJoinedBy::Press),
            "itself" => Some(QueueJoinedBy::Itself),
            _ => None,
        }
    }
}

impl fmt::Display for QueueJoinedBy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            QueueJoinedBy::Press => "press",
            QueueJoinedBy::Itself => "itself",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueueResult {
    Passed,
    Failed { checks: String },
    NoResult { what: String },
}

impl QueueResult {
    fn parse(text: &str) -> Option<QueueResult> {
        match text.split_once(' ') {
            None => (text == "passed").then_some(QueueResult::Passed),
            Some(("failed", checks)) => Some(QueueResult::Failed {
                checks: words(checks)?,
            }),
            Some(("no-result", what)) => Some(QueueResult::NoResult { what: words(what)? }),
            Some(_) => None,
        }
    }
}

impl fmt::Display for QueueResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            QueueResult::Passed => f.write_str("passed"),
            QueueResult::Failed { checks } => write!(f, "failed {checks}"),
            QueueResult::NoResult { what } => write!(f, "no-result {what}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueueSentBack {
    Conflict,
    Checks { names: String, run: Option<String> },
}

impl QueueSentBack {
    fn parse(text: &str) -> Option<QueueSentBack> {
        match text.split_once(' ') {
            None => (text == "conflict").then_some(QueueSentBack::Conflict),
            Some(("checks", rest)) => match rest.split_once(' ') {
                Some((run, names)) if run.starts_with("https://") && !names.is_empty() => {
                    Some(QueueSentBack::Checks {
                        names: names.to_owned(),
                        run: Some(run.to_owned()),
                    })
                }
                _ => Some(QueueSentBack::Checks {
                    names: words(rest)?,
                    run: None,
                }),
            },
            Some(_) => None,
        }
    }
}

impl fmt::Display for QueueSentBack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            QueueSentBack::Conflict => f.write_str("conflict"),
            QueueSentBack::Checks { names, run: None } => write!(f, "checks {names}"),
            QueueSentBack::Checks {
                names,
                run: Some(run),
            } => write!(f, "checks {run} {names}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueFailure {
    pub tree: String,
    pub checks: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueueUnbuilt {
    Conflict,
    Nothing,
    Refused { words: String },
}

impl QueueUnbuilt {
    fn parse(text: &str) -> Option<QueueUnbuilt> {
        match (text, text.split_once(' ')) {
            ("conflict", _) => Some(QueueUnbuilt::Conflict),
            ("nothing", _) => Some(QueueUnbuilt::Nothing),
            (_, Some(("refused", said))) => Some(QueueUnbuilt::Refused {
                words: words(said)?,
            }),
            _ => None,
        }
    }
}

impl fmt::Display for QueueUnbuilt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            QueueUnbuilt::Conflict => f.write_str("conflict"),
            QueueUnbuilt::Nothing => f.write_str("nothing"),
            QueueUnbuilt::Refused { words } => write!(f, "refused {words}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueueSteppedOut {
    Failed { checks: Vec<String> },
    Beside { pull: u64 },
    TipRed { checks: Vec<String> },
    Unanswered,
}

impl QueueSteppedOut {
    fn parse(text: &str) -> Option<QueueSteppedOut> {
        if text == "unanswered" {
            return Some(QueueSteppedOut::Unanswered);
        }
        match text.split_once(' ')? {
            ("failed", checks) => Some(QueueSteppedOut::Failed {
                checks: check_names(checks)?,
            }),
            ("beside", pull) => Some(QueueSteppedOut::Beside {
                pull: canonical::<u64>(pull).filter(|pull| *pull > 0)?,
            }),
            ("tip-red", checks) => Some(QueueSteppedOut::TipRed {
                checks: check_names(checks)?,
            }),
            _ => None,
        }
    }
}

impl fmt::Display for QueueSteppedOut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            QueueSteppedOut::Failed { checks } => write!(f, "failed {}", check_names_text(checks)),
            QueueSteppedOut::Beside { pull } => write!(f, "beside {pull}"),
            QueueSteppedOut::TipRed { checks } => {
                write!(f, "tip-red {}", check_names_text(checks))
            }
            QueueSteppedOut::Unanswered => f.write_str("unanswered"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueHeldKind {
    SentBackTwice,
    NothingToMerge,
    BuildRefused,
    MergeRefused,
    AnswerLost,
    NoLanding,
    OtherTree,
}

impl QueueHeldKind {
    const ALL: [QueueHeldKind; 7] = [
        QueueHeldKind::SentBackTwice,
        QueueHeldKind::NothingToMerge,
        QueueHeldKind::BuildRefused,
        QueueHeldKind::MergeRefused,
        QueueHeldKind::AnswerLost,
        QueueHeldKind::NoLanding,
        QueueHeldKind::OtherTree,
    ];

    fn parse(text: &str) -> Option<QueueHeldKind> {
        QueueHeldKind::ALL
            .into_iter()
            .find(|kind| kind.as_str() == text)
    }

    fn as_str(self) -> &'static str {
        match self {
            QueueHeldKind::SentBackTwice => "sent-back-twice",
            QueueHeldKind::NothingToMerge => "nothing-to-merge",
            QueueHeldKind::BuildRefused => "build-refused",
            QueueHeldKind::MergeRefused => "merge-refused",
            QueueHeldKind::AnswerLost => "answer-lost",
            QueueHeldKind::NoLanding => "no-landing",
            QueueHeldKind::OtherTree => "other-tree",
        }
    }
}

impl fmt::Display for QueueHeldKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl CouncilKind {
    fn parse(text: &str) -> Option<CouncilKind> {
        match text {
            "review" => Some(CouncilKind::Review),
            "shadow" => Some(CouncilKind::Shadow),
            _ => None,
        }
    }
}

impl fmt::Display for CouncilKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            CouncilKind::Review => "review",
            CouncilKind::Shadow => "shadow",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CouncilSite {
    pub path: String,
    pub line: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CouncilSettle {
    pub id: String,
    pub login: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CouncilSeatEnd {
    pub lens: CouncilLens,
    pub model: String,
    pub effort: String,
    pub ready: bool,
    pub win: Option<Win>,
    pub risk: Option<Risk>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CouncilEnd {
    pub seats: Vec<CouncilSeatEnd>,
    pub clean: bool,
    pub diff_facts: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub diff_facts_failed: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum QueuedKind {
    Gate,
    Review,
    Council,
}

impl QueuedKind {
    fn parse(text: &str) -> Option<QueuedKind> {
        match text {
            "gate" => Some(QueuedKind::Gate),
            "review" => Some(QueuedKind::Review),
            "council" => Some(QueuedKind::Council),
            _ => None,
        }
    }
}

impl fmt::Display for QueuedKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            QueuedKind::Gate => "gate",
            QueuedKind::Review => "review",
            QueuedKind::Council => "council",
        })
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CouncilFound {
    site: Option<CouncilSite>,
    text: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CouncilOutcome {
    clean: bool,
    open: Vec<String>,
    closed: Vec<String>,
    settled: Vec<CouncilSettle>,
}

pub(crate) fn council_number(id: &str) -> Option<u64> {
    id.strip_prefix('c')
        .and_then(canonical::<u64>)
        .filter(|n| *n > 0)
}

const NONE_GIVEN: &str = "-";

const COUNCIL_REVIEWER: &str = "council";

const GATE_REVIEWER: &str = "review-gate";

fn canonical_machine(text: &str) -> Option<MachineId> {
    let machine = MachineId(Uuid::parse_str(text).ok()?);
    (machine.to_string() == text).then_some(machine)
}

fn named_provider(text: &str) -> Option<Provider> {
    [Provider::Claude, Provider::Codex]
        .into_iter()
        .find(|provider| provider.as_str() == text)
}

fn shadow_given(text: &str) -> Option<Vec<String>> {
    if text == NONE_GIVEN {
        return Some(Vec::new());
    }
    text.split(',')
        .map(|id| council_number(id).map(|_| id.to_owned()))
        .collect()
}

fn council_pr(text: &str) -> Option<u64> {
    canonical::<u64>(text).filter(|pr| *pr > 0)
}

fn needs_person(text: &str) -> Option<Vec<NeedsPerson>> {
    let items: Vec<NeedsPerson> = serde_json::from_str(text).ok()?;
    let printed = needs_person_json(&items)?;
    (!items.is_empty() && printed == text).then_some(items)
}

fn needs_person_json(items: &[NeedsPerson]) -> Option<String> {
    Some(serde_json::to_string(items).ok()?.replace('@', "\\u0040"))
}

fn council_found(text: &str) -> Option<CouncilFound> {
    let found: CouncilFound = serde_json::from_str(text).ok()?;
    let site_ok = found
        .site
        .as_ref()
        .is_none_or(|site| !site.path.is_empty() && site.line > 0);
    (site_ok && !found.text.is_empty()).then_some(found)
}

fn council_end(text: &str) -> Option<CouncilEnd> {
    let end: CouncilEnd = serde_json::from_str(text).ok()?;
    let facts_ok = end.diff_facts.as_deref().is_none_or(is_facts);
    let seats_ok = !end.seats.is_empty() && end.seats.iter().all(|seat| !seat.model.is_empty());
    (facts_ok && seats_ok).then_some(end)
}

fn is_lower_hex(byte: u8) -> bool {
    matches!(byte, b'0'..=b'9' | b'a'..=b'f')
}

fn is_facts(text: &str) -> bool {
    text.len().is_multiple_of(2) && text.bytes().all(is_lower_hex)
}

fn council_outcome(text: &str) -> Option<CouncilOutcome> {
    let outcome: CouncilOutcome = serde_json::from_str(text).ok()?;
    let mut seen: Vec<&str> = Vec::new();
    let ids = outcome
        .open
        .iter()
        .chain(&outcome.closed)
        .map(String::as_str)
        .chain(outcome.settled.iter().map(|settle| settle.id.as_str()));
    for id in ids {
        if council_number(id).is_none() || seen.contains(&id) {
            return None;
        }
        seen.push(id);
    }
    let settles_ok = outcome
        .settled
        .iter()
        .all(|settle| settled_by(&settle.login) && !settle.reason.is_empty());
    settles_ok.then_some(outcome)
}

pub const PERSON_AT_FOUNDRY: &str = "person@foundry";

fn settled_by(login: &str) -> bool {
    login == PERSON_AT_FOUNDRY || is_login(login)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    GateRequested {
        attempt: u32,
        k: u32,
        head: String,
        base: String,
        target: String,
    },
    GateSessionRequested {
        attempt: u32,
        k: u32,
        head: String,
        base: String,
        target: String,
        criteria: Vec<String>,
    },
    GateSessionStarted {
        k: u32,
        session: String,
    },
    GateReceiptNeedsPerson {
        k: u32,
        items: Vec<NeedsPerson>,
    },
    GateReceiptPassed {
        k: u32,
    },
    GateReceiptFailed {
        k: u32,
    },
    GateSending {
        attempt: u32,
        ordinal: u32,
    },
    GatePassed {
        sha: String,
        n: u32,
    },
    GateFailing {
        attempt: u32,
        kind: String,
    },
    GateHeadMoved {
        attempt: u32,
        head: String,
    },
    GateMovedWhilePending {
        attempt: u32,
        head: String,
    },
    GateSessionRetried {
        attempt: u32,
        k: u32,
        failures: u32,
        reason: String,
    },
    GateSessionStuck {
        attempt: u32,
        k: u32,
        verdict: SessionStuck,
    },
    GateReadyMarked {
        attempt: u32,
    },
    GateCouldNotRun {
        attempt: u32,
        k: u32,
        failures: u32,
        wait: String,
        reason: String,
    },
    GateWaiting {
        failures: String,
    },
    GateQueued {
        attempt: u32,
        kind: QueuedKind,
        ms: u64,
    },
    CiWaiting {
        attempt: u32,
        head: String,
        generation: u64,
        ms: u64,
        base: String,
    },
    ChecksWaiting {
        generation: u64,
        ms: u64,
    },
    ChecksRereading {
        attempt: u32,
        generation: u64,
        ms: u64,
    },
    ChecksSpent {
        ms: u64,
    },
    GateResultsCommenting {
        above: Option<u64>,
    },
    GateResultsPosted,
    GateCreated {
        k: u32,
        workspace: String,
    },
    GateEnded {
        k: u32,
        code: i32,
    },
    GateUnseen {
        k: u32,
    },
    GateArchiving {
        k: u32,
    },
    GateArchived {
        k: u32,
    },
    GateArchiveWaiting {
        k: u32,
        generation: u64,
        ms: u64,
    },
    GateArchiveFailed {
        k: u32,
    },
    GateEndRefused {
        k: u32,
    },
    ReviewDropped {
        k: u32,
    },
    GateLeft {
        k: u32,
        workspace: String,
        why: String,
    },
    ReviewRequested {
        attempt: u32,
        k: u32,
        head: String,
        target: String,
    },
    ReviewSessionRequested {
        attempt: u32,
        k: u32,
        head: String,
        target: String,
        workspace: String,
    },
    ReviewSessionStarted {
        k: u32,
    },
    ReviewSettlesSent {
        k: u32,
        ids: Vec<String>,
    },
    ReviewPrompts {
        k: u32,
        part: Part,
    },
    ReviewCouldNotRun {
        attempt: u32,
        k: u32,
        failures: u32,
        wait: String,
        reason: String,
    },
    ReviewWaiting {
        failures: String,
    },
    ReviewSaved {
        k: u32,
        status: String,
        round: u64,
        score: String,
        head: String,
        blockers: u64,
        actions: u64,
        settled: u64,
        comment: String,
        ids: Vec<String>,
    },
    ReviewPassed {
        k: u32,
    },
    ReviewCarried {
        attempt: u32,
        reviewed: String,
        head: String,
    },
    RulingRequested {
        k: u32,
        head: String,
        machine: String,
        ids: Vec<String>,
    },
    RulingSaved {
        k: u32,
        comment: Option<String>,
        rulings: Vec<Ruling>,
    },
    CouncilFinding {
        pr: u64,
        kind: CouncilKind,
        id: String,
        head: String,
        site: Option<CouncilSite>,
        text: String,
    },
    CouncilSaved {
        pr: u64,
        kind: CouncilKind,
        review: u32,
        head: String,
        base: String,
        clean: bool,
        open: Vec<String>,
        closed: Vec<String>,
        settled: Vec<CouncilSettle>,
    },
    CouncilRequested {
        attempt: u32,
        k: u32,
        head: String,
        target: String,
        workspace: String,
        review: u32,
    },
    CouncilSeats {
        kind: CouncilKind,
        k: u32,
        seats: Vec<CouncilSeatStart>,
    },
    CouncilMissing {
        kind: CouncilKind,
        k: u32,
        missing: Vec<CouncilAbsent>,
    },
    CouncilBase {
        k: u32,
        base: String,
    },
    CouncilStarted {
        k: u32,
    },
    CouncilEnded {
        k: u32,
        end: CouncilEnd,
    },
    CouncilPosted {
        k: u32,
        comment: u64,
    },
    CouncilShadowAsked {
        k: u32,
        workspace: String,
        base: String,
        given: Vec<String>,
        machine: Option<MachineId>,
    },
    CouncilShadowChosen {
        k: u32,
    },
    CouncilShadowStarted {
        k: u32,
    },
    CouncilShadowWhy {
        k: u32,
        why: String,
    },
    GateSessionReviewer {
        k: u32,
        council: bool,
    },
    GateSessionBuiltIn {
        k: u32,
    },
    CouncilShadow {
        k: u32,
        head: String,
        complete: bool,
        comment: u64,
    },
    MergeWaiting {
        head: String,
        wait: String,
    },
    MergeUnknown {
        head: String,
    },
    MergeHeld {
        head: String,
        held: MergeHeld,
    },
    MergeSent {
        head: String,
    },
    MergeRecorded {
        head: String,
        sha: String,
    },
    MergeCommented {
        head: String,
    },
    QueueJoined {
        head: String,
        by: QueueJoinedBy,
    },
    QueueBuilding {
        head: String,
        k: u32,
    },
    QueueBuilt {
        head: String,
        k: u32,
        commit: String,
        tree: String,
        on: String,
    },
    QueueResult {
        head: String,
        k: u32,
        result: QueueResult,
    },
    QueueLeft {
        head: String,
        why: String,
    },
    QueueSentBack {
        head: String,
        why: QueueSentBack,
    },
    QueueOrdered {
        head: String,
        gave: Vec<u64>,
        rule: Vec<u64>,
        why: String,
    },
    QueueWindow {
        head: String,
        k: u32,
        entered: u64,
        on: String,
        misses: u32,
        failed: Option<QueueFailure>,
    },
    QueueUnbuilt {
        head: String,
        k: u32,
        why: QueueUnbuilt,
    },
    QueueSteppedOut {
        head: String,
        k: u32,
        why: QueueSteppedOut,
    },
    QueueRefused {
        head: String,
        k: u32,
        tip: String,
        words: String,
    },
    QueueHeld {
        head: String,
        k: u32,
        kind: QueueHeldKind,
        words: String,
    },
    QueueCleared {
        head: String,
        k: u32,
    },
    RulingUnseen {
        k: u32,
    },
    RulingStarted {
        k: u32,
    },
    RulingRefused {
        k: u32,
    },
    RulingEnded {
        k: u32,
    },
    RulingLogin {
        k: u32,
        login: String,
    },
    RulingBase {
        k: u32,
        base: String,
    },
    RulingSecretWaiting {
        k: u32,
    },
    RulingSecretHeld {
        k: u32,
    },
    RulingSecretCommenting {
        above: u64,
    },
    RulingSecretPosted {
        k: u32,
    },
    RulingGateRequested {
        attempt: u32,
        k: u32,
        head: String,
        target: String,
        from: u32,
    },
    BuildSessionEnded,
    BuildSessionWaiting {
        generation: u64,
        ms: u64,
    },
    BuildSessionLeft {
        why: String,
    },
    BuildArchiving,
    BuildArchived,
    BuildArchiveFailed,
    BuildArchiveWaiting {
        generation: u64,
        ms: u64,
    },
    BuildLeft {
        why: String,
    },
    ReconcileSessionEnded,
    ReconcileEndRefused {
        workspace: String,
    },
    ReconcileArchiving {
        workspace: String,
    },
    ReconcileArchived {
        workspace: String,
    },
    ReconcileLeft {
        workspace: String,
        why: String,
    },
    RoundArchiving {
        kind: RoundKind,
        k: u32,
        workspace: Option<String>,
    },
    RoundArchiveAsked {
        kind: RoundKind,
        k: u32,
    },
    RoundMachine {
        kind: RoundKind,
        k: u32,
        machine: Option<String>,
    },
    RoundMachineGivenUp {
        kind: RoundKind,
        k: u32,
        machine: Option<String>,
    },
    RoundRequested {
        kind: RoundKind,
        k: u32,
        name: Option<String>,
    },
    RoundWorkspace {
        kind: RoundKind,
        k: u32,
        workspace: Option<String>,
    },
    RoundEndingSessions {
        kind: RoundKind,
        k: u32,
    },
    RoundSending {
        kind: RoundKind,
        k: u32,
    },
    RoundResending {
        kind: RoundKind,
        k: u32,
        count: u64,
    },
    ResumeTurnFailing {
        session: SessionId,
        turn: u64,
        generation: u64,
        ms: u64,
    },
    ResumeTurnAnswered {
        session: SessionId,
        turn: u64,
    },
    ResumeTurnWaiting {
        session: SessionId,
        turn: u64,
        generation: u64,
        ms: u64,
    },
    ResumeTurnShown {
        session: SessionId,
        turn: u64,
    },
    FeedbackRead {
        generation: u64,
        ms: u64,
        result: Option<ReadResult>,
    },
    ConflictsAsked,
    ConflictsRound {
        n: u32,
        head: String,
        base: String,
    },
    ClaimMoved {
        machine: String,
    },
    ClaimMovedGivenUp {
        machine: String,
    },
    LaunchSending,
    LaunchSendingResumed {
        branch: String,
    },
    LaunchPullRequest {
        branch: String,
        url: Option<String>,
    },
    LaunchBase {
        branch: String,
    },
    LaunchModel {
        model: String,
    },
    LaunchProvider {
        provider: Provider,
        model: String,
        effort: String,
    },
    LaunchResuming {
        branch: String,
    },
    LaunchResending {
        count: u64,
    },
    LaunchEndingSessions,
    SandboxWaiting,
    MachineWaiting,
    MachineWaitOver,
    LaunchTaken {
        count: String,
    },
    LaunchResent {
        count: String,
    },
    WorkspaceRequested {
        name: String,
    },
    WorkspaceCreated {
        workspace: String,
    },
    Approved {
        at: String,
    },
    ApprovalWithdrawn,
    ApprovalRechecked,
    DirectorAccepted {
        run: RunId,
    },
    Builder {
        skill: String,
    },
    ResumeByComment,
    DirectorAsked {
        asked: String,
    },
    DirectorAnswered {
        answered: String,
    },
    StuckCommenting {
        above: Option<u64>,
    },
    StuckStop {
        decision: String,
    },
    StuckDetail {
        detail: String,
    },
    QuestionsCommenting {
        above: Option<String>,
    },
    SendIntent {
        key: String,
        count: u64,
    },
    SendRefused {
        key: String,
    },
    SendTyped {
        key: String,
    },
    TurnRead {
        n: u64,
    },
    ResultLineReminding {
        k: u64,
    },
    ResultLineReminded,
    InterruptionSent {
        resumes: u32,
    },
    RateLimitedSent {
        run_ordinal: u32,
    },
    ServerErrorRetry {
        k: u32,
        of: u32,
        n: u64,
    },
    AgentDiedResumed {
        k: u32,
    },
    ForwardWait {
        k: u32,
    },
    ForwardWaitCancelled {
        k: u32,
    },
    CommentsUnreadFrom {
        ms: u64,
    },
    CommentRefused {
        id: String,
    },
    CommentDropped {
        id: String,
    },
    BodyEditRefused {
        edited_at: String,
    },
    BodyEditDropped {
        edited_at: String,
    },
    BodyEditForwarded {
        edited_at: String,
    },
    ClaimRepairedFinished,
    ClaimRepairedReleased,
    ClaimAssigning,
    TurnModeRelay,
    Unknown(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionStuck {
    Wrote,
    Waited,
}

impl SessionStuck {
    pub fn reason(self) -> &'static str {
        match self {
            Self::Wrote => "gate-session-wrote",
            Self::Waited => "gate-session-waited",
        }
    }

    pub fn text(self) -> &'static str {
        match self {
            Self::Wrote => "the gate session wrote outside .factory/ or made a commit",
            Self::Waited => "the gate session stopped in waiting for you",
        }
    }

    fn from_reason(reason: &str) -> Option<Self> {
        match reason {
            "gate-session-wrote" => Some(Self::Wrote),
            "gate-session-waited" => Some(Self::Waited),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadResult {
    Clean,
    Found,
}

impl Step {
    pub fn parse(text: &str) -> Step {
        parse_gate(text).unwrap_or_else(|| Step::Unknown(text.to_owned()))
    }

    pub fn of(event: &RunEvent) -> Option<Step> {
        if event.event != names::STEP_CHANGED {
            return None;
        }
        match Event::from_parts(&event.event, &event.data)? {
            Event::StepChanged { step } => Some(Step::parse(&step)),
            _ => None,
        }
    }

    pub fn asks_for_the_gate(&self) -> bool {
        matches!(
            self,
            Step::GateQueued { .. }
                | Step::GateWaiting { .. }
                | Step::GateRequested { .. }
                | Step::GateSessionRequested { .. }
                | Step::CiWaiting { .. }
                | Step::ChecksWaiting { .. }
                | Step::GateCouldNotRun { .. }
                | Step::GateHeadMoved { .. }
                | Step::GateMovedWhilePending { .. }
                | Step::GatePassed { .. }
                | Step::GateFailing { .. }
                | Step::GateReadyMarked { .. }
                | Step::ReviewRequested { .. }
                | Step::ReviewSessionRequested { .. }
                | Step::RulingRequested { .. }
                | Step::CouncilRequested { .. }
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SendTries {
    pub count: u64,
    pub tries: u32,
    pub refused: u32,
    pub typed: bool,
}

impl SendTries {
    pub fn may_have_typed(&self) -> bool {
        self.refused < self.tries
    }

    pub fn pending(&self) -> bool {
        self.may_have_typed() && !self.typed
    }

    pub fn tried(&mut self, count: u64) {
        if self.tries == 0 || self.count != count {
            *self = SendTries {
                count,
                ..SendTries::default()
            };
        }
        self.tries += 1;
    }

    pub fn was_refused(&mut self) {
        self.refused = (self.refused + 1).min(self.tries);
    }

    pub fn was_typed(&mut self) {
        self.typed = true;
    }
}

pub fn is_forward(key: &str) -> bool {
    key.starts_with("forward-")
}

#[derive(Debug, Default)]
pub struct Reported {
    ms: Option<u64>,
    overtaken: Option<Overtaken>,
}

#[derive(Debug)]
struct Overtaken {
    key: String,
    sent: SendTries,
    ms: u64,
}

impl Reported {
    pub fn ms(&self) -> Option<u64> {
        self.ms
    }

    pub fn opened(&mut self, ms: u64) {
        *self = Reported {
            ms: Some(ms),
            overtaken: None,
        };
    }

    pub fn cleared(&mut self) {
        *self = Reported::default();
    }

    pub fn launched(&mut self) {
        self.overtaken = None;
    }

    pub fn step(&mut self, step: &Step) {
        if self.overtaken.as_ref().is_some_and(|over| over.sent.typed) {
            match step {
                Step::BodyEditForwarded { .. } => {}
                Step::TurnRead { .. } => self.restored(),
                _ => self.overtaken = None,
            }
            return;
        }
        match step {
            Step::SendIntent { key, count } => self.sending(key, *count),
            Step::SendRefused { key } => {
                if let Some(sent) = self.overtaken_by(key) {
                    sent.was_refused();
                    if !sent.may_have_typed() {
                        self.restored();
                    }
                }
            }
            Step::SendTyped { key } => {
                if let Some(sent) = self.overtaken_by(key) {
                    sent.was_typed();
                }
            }
            _ => {}
        }
    }

    fn overtaken_by(&mut self, key: &str) -> Option<&mut SendTries> {
        self.overtaken
            .as_mut()
            .filter(|over| over.key == key)
            .map(|over| &mut over.sent)
    }

    fn restored(&mut self) {
        self.ms = self.overtaken.take().map(|over| over.ms);
    }

    fn sending(&mut self, key: &str, count: u64) {
        if let Some(sent) = self.overtaken_by(key) {
            sent.tried(count);
        } else if is_forward(key)
            && let Some(ms) = self.ms.take()
        {
            let mut sent = SendTries::default();
            sent.tried(count);
            self.overtaken = Some(Overtaken {
                key: key.to_owned(),
                sent,
                ms,
            });
        }
    }
}

fn parse_gate(text: &str) -> Option<Step> {
    let (name, rest) = match text.split_once(' ') {
        Some((name, rest)) => (name, Some(rest)),
        None => (text, None),
    };
    match (name, rest) {
        ("gate-results-commenting", None) => Some(Step::GateResultsCommenting { above: None }),
        ("gate-results-commenting", Some(rest)) => Some(Step::GateResultsCommenting {
            above: Some(lenient(rest)?),
        }),
        ("gate-results-posted", None) => Some(Step::GateResultsPosted),
        ("build-session-ended", None) => Some(Step::BuildSessionEnded),
        ("build-archiving", None) => Some(Step::BuildArchiving),
        ("build-archived", None) => Some(Step::BuildArchived),
        ("build-archive-failed", None) => Some(Step::BuildArchiveFailed),
        ("reconcile-session-ended", None) => Some(Step::ReconcileSessionEnded),
        ("launch-sending", None) => Some(Step::LaunchSending),
        ("launch-ending-sessions", None) => Some(Step::LaunchEndingSessions),
        ("sandbox-waiting", None) => Some(Step::SandboxWaiting),
        ("machine-waiting", None) => Some(Step::MachineWaiting),
        ("machine-wait-over", None) => Some(Step::MachineWaitOver),
        ("approval-withdrawn", None) => Some(Step::ApprovalWithdrawn),
        ("approval-rechecked", None) => Some(Step::ApprovalRechecked),
        ("resume-by-comment", None) => Some(Step::ResumeByComment),
        ("stuck-commenting", None) => Some(Step::StuckCommenting { above: None }),
        ("questions-commenting", None) => Some(Step::QuestionsCommenting { above: None }),
        ("result-line-reminded", None) => Some(Step::ResultLineReminded),
        ("claim-assigning", None) => Some(Step::ClaimAssigning),
        ("resolve-conflicts-asked", None) => Some(Step::ConflictsAsked),
        (_, None) => None,
        ("send-intent", Some(rest)) => {
            let (key, count) = rest.rsplit_once(' ')?;
            Some(Step::SendIntent {
                key: key.to_owned(),
                count: lenient(count)?,
            })
        }
        ("director-accepted", Some(rest)) => rest
            .parse::<RunId>()
            .ok()
            .filter(|run| run.attempt() > 0 && run.to_string() == rest)
            .map(|run| Step::DirectorAccepted { run }),
        ("builder", Some(rest)) => skill_name_ok(rest).then(|| Step::Builder {
            skill: rest.to_owned(),
        }),
        ("send-refused", Some(rest)) => Some(Step::SendRefused {
            key: rest.to_owned(),
        }),
        ("send-typed", Some(rest)) => Some(Step::SendTyped {
            key: rest.to_owned(),
        }),
        ("turn-read", Some(rest)) => Some(Step::TurnRead {
            n: canonical(rest)?,
        }),
        ("result-line-reminding", Some(rest)) => Some(Step::ResultLineReminding {
            k: canonical(rest)?,
        }),
        ("interruption-sent", Some(rest)) => Some(Step::InterruptionSent {
            resumes: canonical(rest)?,
        }),
        ("rate-limited-sent", Some(rest)) => Some(Step::RateLimitedSent {
            run_ordinal: canonical(rest)?,
        }),
        ("server-error-retry", Some(rest)) => {
            let (k, rest) = rest.split_once(" of ")?;
            let (of, n) = rest.split_once(" turn ")?;
            let k: u32 = canonical(k)?;
            let of: u32 = canonical(of)?;
            (1..=of).contains(&k).then_some(())?;
            Some(Step::ServerErrorRetry {
                k,
                of,
                n: canonical(n)?,
            })
        }
        ("agent-died-resumed", Some(rest)) => Some(Step::AgentDiedResumed {
            k: canonical(rest)?,
        }),
        ("forward-wait", Some(rest)) => Some(Step::ForwardWait {
            k: canonical(rest)?,
        }),
        ("forward-wait-cancelled", Some(rest)) => Some(Step::ForwardWaitCancelled {
            k: canonical(rest)?,
        }),
        ("comments-unread-from", Some(rest)) => Some(Step::CommentsUnreadFrom {
            ms: canonical(rest)?,
        }),
        ("comment-refused", Some(rest)) => Some(Step::CommentRefused {
            id: rest.to_owned(),
        }),
        ("comment-dropped", Some(rest)) => {
            let plain =
                !rest.is_empty() && !rest.chars().any(|c| c.is_whitespace() || c.is_control());
            plain.then(|| Step::CommentDropped {
                id: rest.to_owned(),
            })
        }
        ("body-edit-refused", Some(rest)) => Some(Step::BodyEditRefused {
            edited_at: rest.to_owned(),
        }),
        ("body-edit-dropped", Some(rest)) => Some(Step::BodyEditDropped {
            edited_at: rest.to_owned(),
        }),
        ("body-edit-forwarded", Some(rest)) => Some(Step::BodyEditForwarded {
            edited_at: rest.to_owned(),
        }),
        ("claim-repaired", Some("finished")) => Some(Step::ClaimRepairedFinished),
        ("claim-repaired", Some("released")) => Some(Step::ClaimRepairedReleased),
        ("turn-mode", Some("relay")) => Some(Step::TurnModeRelay),
        ("launch-sending", Some(rest)) => Some(Step::LaunchSendingResumed {
            branch: rest.strip_prefix("resumed-from ")?.to_owned(),
        }),
        ("launch-pull-request", Some(rest)) => {
            let (branch, url) = match rest.split_once(' ') {
                Some((branch, url)) => (branch, Some(url.to_owned())),
                None => (rest, None),
            };
            Some(Step::LaunchPullRequest {
                branch: branch.to_owned(),
                url,
            })
        }
        ("launch-base", Some(rest)) => Some(Step::LaunchBase {
            branch: rest.to_owned(),
        }),
        ("launch-model", Some(rest)) => Some(Step::LaunchModel {
            model: rest.to_owned(),
        }),
        ("launch-provider", Some(rest)) => {
            let words: Vec<&str> = rest.split(' ').collect();
            let [provider, model, effort] = words[..] else {
                return None;
            };
            if model.is_empty() || effort.is_empty() {
                return None;
            }
            Some(Step::LaunchProvider {
                provider: named_provider(provider)?,
                model: model.to_owned(),
                effort: effort.to_owned(),
            })
        }
        ("launch-resuming", Some(rest)) => Some(Step::LaunchResuming {
            branch: rest.to_owned(),
        }),
        ("launch-resending", Some(rest)) => Some(Step::LaunchResending {
            count: canonical(rest)?,
        }),
        ("launch-taken", Some(rest)) => Some(Step::LaunchTaken {
            count: rest.to_owned(),
        }),
        ("launch-resent", Some(rest)) => Some(Step::LaunchResent {
            count: rest.to_owned(),
        }),
        ("workspace-requested", Some(rest)) => Some(Step::WorkspaceRequested {
            name: rest.to_owned(),
        }),
        ("workspace-created", Some(rest)) => Some(Step::WorkspaceCreated {
            workspace: rest.to_owned(),
        }),
        ("approved", Some(rest)) => Some(Step::Approved {
            at: rest.to_owned(),
        }),
        ("director-asked", Some(rest)) => Some(Step::DirectorAsked {
            asked: rest.to_owned(),
        }),
        ("director-answered", Some(rest)) => Some(Step::DirectorAnswered {
            answered: rest.to_owned(),
        }),
        ("stuck-commenting", Some(rest)) => Some(Step::StuckCommenting {
            above: Some(lenient(rest)?),
        }),
        ("stuck-stop", Some(rest)) => Some(Step::StuckStop {
            decision: rest.to_owned(),
        }),
        ("stuck-detail", Some(rest)) => Some(Step::StuckDetail {
            detail: rest.to_owned(),
        }),
        ("questions-commenting", Some(rest)) => Some(Step::QuestionsCommenting {
            above: Some(rest.to_owned()),
        }),
        ("resume-turn-failing", Some(rest)) => {
            let (session, turn, generation, ms) = turn_since(rest)?;
            Some(Step::ResumeTurnFailing {
                session,
                turn,
                generation,
                ms,
            })
        }
        ("resume-turn-waiting", Some(rest)) => {
            let (session, turn, generation, ms) = turn_since(rest)?;
            Some(Step::ResumeTurnWaiting {
                session,
                turn,
                generation,
                ms,
            })
        }
        ("resume-turn-answered", Some(rest)) => {
            let (session, turn) = turn_of(rest)?;
            Some(Step::ResumeTurnAnswered { session, turn })
        }
        ("resume-turn-shown", Some(rest)) => {
            let (session, turn) = turn_of(rest)?;
            Some(Step::ResumeTurnShown { session, turn })
        }
        ("feedback-read", Some(rest)) => {
            let mut part = rest.split(' ');
            let (generation, ms) = (canonical(part.next()?)?, canonical(part.next()?)?);
            let result = match part.next() {
                None => None,
                Some("clean") => Some(ReadResult::Clean),
                Some("found") => Some(ReadResult::Found),
                Some(_) => return None,
            };
            if part.next().is_some() {
                return None;
            }
            Some(Step::FeedbackRead {
                generation,
                ms,
                result,
            })
        }
        ("claim-moved", Some(rest)) => Some(Step::ClaimMoved {
            machine: rest.to_owned(),
        }),
        ("claim-moved-given-up", Some(rest)) => Some(Step::ClaimMovedGivenUp {
            machine: rest.to_owned(),
        }),
        ("gate-requested", Some(rest)) => {
            let mut part = rest.split(' ');
            Some(Step::GateRequested {
                attempt: lenient(part.next()?)?,
                k: lenient(part.next()?)?,
                head: part.next()?.to_owned(),
                base: part.next()?.to_owned(),
                target: part.next()?.to_owned(),
            })
        }
        ("gate-session-requested", Some(rest)) => {
            let mut part = rest.splitn(6, ' ');
            Some(Step::GateSessionRequested {
                attempt: lenient(part.next()?)?,
                k: lenient(part.next()?)?,
                head: part.next()?.to_owned(),
                base: part.next()?.to_owned(),
                target: part.next()?.to_owned(),
                criteria: match part.next() {
                    Some(json) => serde_json::from_str(json).ok()?,
                    None => Vec::new(),
                },
            })
        }
        ("gate-session-started", Some(rest)) => {
            let (k, session) = rest.split_once(' ')?;
            Some(Step::GateSessionStarted {
                k: lenient(k)?,
                session: session.to_owned(),
            })
        }
        ("gate-receipt-needs-person", Some(rest)) => {
            let (k, json) = rest.split_once(' ')?;
            Some(Step::GateReceiptNeedsPerson {
                k: canonical(k)?,
                items: needs_person(json)?,
            })
        }
        ("gate-receipt-passed", Some(rest)) => Some(Step::GateReceiptPassed { k: lenient(rest)? }),
        ("gate-receipt-failed", Some(rest)) => Some(Step::GateReceiptFailed { k: lenient(rest)? }),
        ("gate-sending", Some(rest)) => {
            let mut part = rest.split(' ');
            let (attempt, ordinal) = (part.next()?, part.next()?);
            if part.next().is_some() {
                return None;
            }
            Some(Step::GateSending {
                attempt: canonical(attempt)?,
                ordinal: canonical(ordinal)?,
            })
        }
        ("gate-passed", Some(rest)) => {
            let mut part = rest.split(' ');
            let (sha, n) = (part.next()?, part.next()?);
            if part.next().is_some() || !is_commit_id(sha) {
                return None;
            }
            match canonical(n)? {
                0 => None,
                n => Some(Step::GatePassed {
                    sha: sha.to_owned(),
                    n,
                }),
            }
        }
        ("gate-failing", Some(rest)) => {
            let (attempt, kind) = rest.split_once(' ')?;
            Some(Step::GateFailing {
                attempt: lenient(attempt)?,
                kind: kind.to_owned(),
            })
        }
        ("gate-head-moved", Some(rest)) => {
            let mut part = rest.split(' ');
            Some(Step::GateHeadMoved {
                attempt: lenient(part.next()?)?,
                head: part.next().unwrap_or_default().to_owned(),
            })
        }
        ("gate-moved-while-pending", Some(rest)) => {
            let mut part = rest.split(' ');
            Some(Step::GateMovedWhilePending {
                attempt: lenient(part.next()?)?,
                head: part.next().unwrap_or_default().to_owned(),
            })
        }
        ("gate-session-retried", Some(rest)) => {
            let mut part = rest.splitn(4, ' ');
            Some(Step::GateSessionRetried {
                attempt: lenient(part.next()?)?,
                k: lenient(part.next()?)?,
                failures: lenient(part.next()?)?,
                reason: part.next()?.to_owned(),
            })
        }
        ("gate-session-stuck", Some(rest)) => {
            let mut part = rest.splitn(3, ' ');
            Some(Step::GateSessionStuck {
                attempt: lenient(part.next()?)?,
                k: lenient(part.next()?)?,
                verdict: SessionStuck::from_reason(part.next()?)?,
            })
        }
        ("gate-ready-marked", Some(rest)) => Some(Step::GateReadyMarked {
            attempt: lenient(rest)?,
        }),
        ("gate-could-not-run", Some(rest)) => {
            let mut part = rest.splitn(5, ' ');
            Some(Step::GateCouldNotRun {
                attempt: lenient(part.next()?)?,
                k: lenient(part.next()?)?,
                failures: lenient(part.next()?)?,
                wait: part.next()?.to_owned(),
                reason: part.next()?.to_owned(),
            })
        }
        ("gate-waiting", Some(rest)) => Some(Step::GateWaiting {
            failures: rest.to_owned(),
        }),
        ("gate-queued", Some(rest)) => {
            let part: Vec<&str> = rest.split(' ').collect();
            let [attempt, kind, ms] = part.as_slice() else {
                return None;
            };
            Some(Step::GateQueued {
                attempt: canonical(attempt)?,
                kind: QueuedKind::parse(kind)?,
                ms: canonical(ms)?,
            })
        }
        ("ci-waiting", Some(rest)) => {
            let mut part = rest.split(' ');
            let (attempt, head, generation, ms, base) = (
                part.next()?,
                part.next()?,
                part.next()?,
                part.next()?,
                part.next()?,
            );
            if part.next().is_some() || !is_commit_id(head) || base.is_empty() {
                return None;
            }
            Some(Step::CiWaiting {
                attempt: canonical(attempt)?,
                head: head.to_owned(),
                generation: canonical(generation)?,
                ms: canonical(ms)?,
                base: base.to_owned(),
            })
        }
        ("checks-waiting", Some(rest)) => {
            let (generation, ms) = rest.split_once(' ')?;
            Some(Step::ChecksWaiting {
                generation: lenient(generation)?,
                ms: lenient(ms)?,
            })
        }
        ("checks-rereading", Some(rest)) => {
            let mut part = rest.split(' ');
            let (attempt, generation, ms) = (part.next()?, part.next()?, part.next()?);
            if part.next().is_some() {
                return None;
            }
            Some(Step::ChecksRereading {
                attempt: canonical(attempt)?,
                generation: canonical(generation)?,
                ms: canonical(ms)?,
            })
        }
        ("checks-spent", Some(ms)) => Some(Step::ChecksSpent { ms: canonical(ms)? }),
        ("gate-created", Some(rest)) => {
            let (k, workspace) = rest.split_once(' ')?;
            Some(Step::GateCreated {
                k: lenient(k)?,
                workspace: workspace.to_owned(),
            })
        }
        ("gate-ended", Some(rest)) => {
            let (k, code) = rest.split_once(' ')?;
            Some(Step::GateEnded {
                k: lenient(k)?,
                code: lenient(code)?,
            })
        }
        ("gate-unseen", Some(rest)) => Some(Step::GateUnseen { k: lenient(rest)? }),
        ("gate-archiving", Some(rest)) => Some(Step::GateArchiving { k: lenient(rest)? }),
        ("gate-archived", Some(rest)) => Some(Step::GateArchived { k: lenient(rest)? }),
        ("gate-archive-failed", Some(rest)) => Some(Step::GateArchiveFailed { k: lenient(rest)? }),
        ("gate-end-refused", Some(rest)) => Some(Step::GateEndRefused { k: lenient(rest)? }),
        ("review-dropped", Some(rest)) => Some(Step::ReviewDropped { k: lenient(rest)? }),
        ("gate-archive-waiting", Some(rest)) => {
            let (k, since) = rest.split_once(' ')?;
            let (generation, ms) = since.split_once(' ')?;
            Some(Step::GateArchiveWaiting {
                k: lenient(k)?,
                generation: lenient(generation)?,
                ms: lenient(ms)?,
            })
        }
        ("gate-left", Some(rest)) => {
            let mut part = rest.splitn(3, ' ');
            Some(Step::GateLeft {
                k: lenient(part.next()?)?,
                workspace: part.next().unwrap_or_default().to_owned(),
                why: part.next().unwrap_or_default().to_owned(),
            })
        }
        ("review-requested", Some(rest)) => {
            let part: Vec<&str> = rest.split(' ').collect();
            let [attempt, k, head, target] = part[..] else {
                return None;
            };
            if !is_commit_id(head) || target.is_empty() {
                return None;
            }
            Some(Step::ReviewRequested {
                attempt: canonical(attempt)?,
                k: canonical(k)?,
                head: head.to_owned(),
                target: target.to_owned(),
            })
        }
        ("review-session-requested", Some(rest)) => {
            let part: Vec<&str> = rest.split(' ').collect();
            let [attempt, k, head, target, workspace] = part[..] else {
                return None;
            };
            if !is_commit_id(head) || target.is_empty() || workspace.is_empty() {
                return None;
            }
            Some(Step::ReviewSessionRequested {
                attempt: canonical(attempt)?,
                k: canonical(k)?,
                head: head.to_owned(),
                target: target.to_owned(),
                workspace: workspace.to_owned(),
            })
        }
        ("review-session-started", Some(rest)) => Some(Step::ReviewSessionStarted {
            k: canonical(rest)?,
        }),
        ("review-settles-sent", Some(rest)) => {
            let (k, ids) = match rest.split_once(' ') {
                Some((_, ids)) if ids.contains(' ') => return None,
                Some((k, ids)) => (k, review_ids(ids)?),
                None => (rest, Vec::new()),
            };
            Some(Step::ReviewSettlesSent {
                k: canonical(k)?,
                ids,
            })
        }
        ("review-prompts", Some(rest)) => {
            let (k, part) = rest.split_once(' ')?;
            Some(Step::ReviewPrompts {
                k: canonical(k)?,
                part: Part::parse(part)?,
            })
        }
        ("review-could-not-run", Some(rest)) => {
            let mut part = rest.splitn(5, ' ');
            Some(Step::ReviewCouldNotRun {
                attempt: canonical(part.next()?)?,
                k: canonical(part.next()?)?,
                failures: canonical(part.next()?)?,
                wait: part.next()?.to_owned(),
                reason: part.next()?.to_owned(),
            })
        }
        ("review-waiting", Some(rest)) => Some(Step::ReviewWaiting {
            failures: rest.to_owned(),
        }),
        ("review-saved", Some(rest)) => {
            let mut part: Vec<&str> = rest.split(' ').collect();
            let ids = match part.len() {
                10 => review_ids(part.pop()?)?,
                _ => Vec::new(),
            };
            let [
                k,
                status,
                round,
                score,
                head,
                blockers,
                actions,
                settled,
                comment,
            ] = part[..]
            else {
                return None;
            };
            if status.is_empty() || score.is_empty() || !is_commit_id(head) || comment.is_empty() {
                return None;
            }
            Some(Step::ReviewSaved {
                k: canonical(k)?,
                status: status.to_owned(),
                round: canonical(round)?,
                score: score.to_owned(),
                head: head.to_owned(),
                blockers: canonical(blockers)?,
                actions: canonical(actions)?,
                settled: canonical(settled)?,
                comment: comment.to_owned(),
                ids,
            })
        }
        ("review-passed", Some(rest)) => Some(Step::ReviewPassed {
            k: canonical(rest)?,
        }),
        ("review-carried", Some(rest)) => {
            let (attempt, reviewed, head) = numbered_commits(rest)?;
            Some(Step::ReviewCarried {
                attempt,
                reviewed,
                head,
            })
        }
        ("resolve-conflicts-from", Some(rest)) => {
            let (n, head, base) = numbered_commits(rest)?;
            Some(Step::ConflictsRound { n, head, base })
        }
        ("ruling-requested", Some(rest)) => {
            let part: Vec<&str> = rest.split(' ').collect();
            let [k, head, machine, ids] = part[..] else {
                return None;
            };
            if !is_commit_id(head) || machine.is_empty() {
                return None;
            }
            Some(Step::RulingRequested {
                k: canonical(k)?,
                head: head.to_owned(),
                machine: machine.to_owned(),
                ids: review_ids(ids)?,
            })
        }
        ("ruling-saved", Some(rest)) => {
            let mut part = rest.splitn(3, ' ');
            let k = canonical(part.next()?)?;
            let comment = match part.next()? {
                "" => return None,
                "-" => None,
                url => Some(url.to_owned()),
            };
            Some(Step::RulingSaved {
                k,
                comment,
                rulings: rulings(part.next()?)?,
            })
        }
        ("ruling-unseen", Some(rest)) => Some(Step::RulingUnseen {
            k: canonical(rest)?,
        }),
        ("ruling-started", Some(rest)) => Some(Step::RulingStarted {
            k: canonical(rest)?,
        }),
        ("ruling-refused", Some(rest)) => Some(Step::RulingRefused {
            k: canonical(rest)?,
        }),
        ("ruling-ended", Some(rest)) => Some(Step::RulingEnded {
            k: canonical(rest)?,
        }),
        ("ruling-secret-waiting", Some(rest)) => Some(Step::RulingSecretWaiting {
            k: canonical(rest)?,
        }),
        ("ruling-secret-held", Some(rest)) => Some(Step::RulingSecretHeld {
            k: canonical(rest)?,
        }),
        ("ruling-secret-commenting", Some(rest)) => Some(Step::RulingSecretCommenting {
            above: canonical(rest)?,
        }),
        ("ruling-secret-posted", Some(rest)) => Some(Step::RulingSecretPosted {
            k: canonical(rest)?,
        }),
        ("ruling-login", Some(rest)) => {
            let (k, login) = rest.split_once(' ')?;
            if !is_login(login.strip_suffix("[bot]").unwrap_or(login)) {
                return None;
            }
            Some(Step::RulingLogin {
                k: canonical(k)?,
                login: login.to_owned(),
            })
        }
        ("ruling-base", Some(rest)) => {
            let (k, base) = rest.split_once(' ')?;
            if !is_commit_id(base) {
                return None;
            }
            Some(Step::RulingBase {
                k: canonical(k)?,
                base: base.to_owned(),
            })
        }
        ("ruling-gate-requested", Some(rest)) => {
            let part: Vec<&str> = rest.split(' ').collect();
            let [attempt, k, head, target, from] = part[..] else {
                return None;
            };
            if !is_commit_id(head) || target.is_empty() {
                return None;
            }
            let attempt = canonical(attempt)?;
            let from = canonical(from)?;
            if from == 0 || from >= attempt {
                return None;
            }
            Some(Step::RulingGateRequested {
                attempt,
                k: canonical(k)?,
                head: head.to_owned(),
                target: target.to_owned(),
                from,
            })
        }
        ("build-session-waiting", Some(rest)) => {
            let (generation, ms) = rest.split_once(' ')?;
            Some(Step::BuildSessionWaiting {
                generation: lenient(generation)?,
                ms: lenient(ms)?,
            })
        }
        ("build-archive-waiting", Some(rest)) => {
            let (generation, ms) = rest.split_once(' ')?;
            Some(Step::BuildArchiveWaiting {
                generation: lenient(generation)?,
                ms: lenient(ms)?,
            })
        }
        ("build-session-left", Some(rest)) => Some(Step::BuildSessionLeft {
            why: rest.to_owned(),
        }),
        ("build-left", Some(rest)) => Some(Step::BuildLeft {
            why: rest.to_owned(),
        }),
        ("reconcile-end-refused", Some(rest)) => Some(Step::ReconcileEndRefused {
            workspace: rest.to_owned(),
        }),
        ("reconcile-archiving", Some(rest)) => Some(Step::ReconcileArchiving {
            workspace: rest.to_owned(),
        }),
        ("reconcile-archived", Some(rest)) => Some(Step::ReconcileArchived {
            workspace: rest.to_owned(),
        }),
        ("reconcile-left", Some(rest)) => {
            let (workspace, why) = rest.split_once(' ').unwrap_or((rest, ""));
            Some(Step::ReconcileLeft {
                workspace: workspace.to_owned(),
                why: why.to_owned(),
            })
        }
        ("council-finding", Some(rest)) => {
            let part: Vec<&str> = rest.splitn(5, ' ').collect();
            let [pr, kind, id, head, json] = part[..] else {
                return None;
            };
            council_number(id)?;
            if !is_commit_id(head) {
                return None;
            }
            let found = council_found(json)?;
            Some(Step::CouncilFinding {
                pr: council_pr(pr)?,
                kind: CouncilKind::parse(kind)?,
                id: id.to_owned(),
                head: head.to_owned(),
                site: found.site,
                text: found.text,
            })
        }
        ("council-requested", Some(rest)) => {
            let part: Vec<&str> = rest.split(' ').collect();
            let [attempt, k, head, target, workspace, review] = part[..] else {
                return None;
            };
            if !is_commit_id(head) || target.is_empty() || workspace.is_empty() {
                return None;
            }
            Some(Step::CouncilRequested {
                attempt: canonical(attempt)?,
                k: canonical(k)?,
                head: head.to_owned(),
                target: target.to_owned(),
                workspace: workspace.to_owned(),
                review: canonical::<u32>(review).filter(|review| *review > 0)?,
            })
        }
        ("council-seats", Some(rest)) => {
            let (kind, rest) = rest.split_once(' ')?;
            let (k, json) = rest.split_once(' ')?;
            let seats: Vec<CouncilSeatStart> = serde_json::from_str(json).ok()?;
            if seats.is_empty() || !seats.iter().all(CouncilSeatStart::knows_its_lens) {
                return None;
            }
            Some(Step::CouncilSeats {
                kind: CouncilKind::parse(kind)?,
                k: canonical(k)?,
                seats,
            })
        }
        ("council-missing", Some(rest)) => {
            let (kind, rest) = rest.split_once(' ')?;
            let (k, json) = rest.split_once(' ')?;
            Some(Step::CouncilMissing {
                kind: CouncilKind::parse(kind)?,
                k: canonical(k)?,
                missing: serde_json::from_str(json).ok()?,
            })
        }
        ("council-base", Some(rest)) => {
            let (k, base) = rest.split_once(' ')?;
            if !is_commit_id(base) {
                return None;
            }
            Some(Step::CouncilBase {
                k: canonical(k)?,
                base: base.to_owned(),
            })
        }
        ("council-started", Some(k)) => Some(Step::CouncilStarted { k: canonical(k)? }),
        ("council-ended", Some(rest)) => {
            let (k, json) = rest.split_once(' ')?;
            Some(Step::CouncilEnded {
                k: canonical(k)?,
                end: council_end(json)?,
            })
        }
        ("council-posted", Some(rest)) => {
            let (k, comment) = rest.split_once(' ')?;
            Some(Step::CouncilPosted {
                k: canonical(k)?,
                comment: canonical::<u64>(comment).filter(|comment| *comment > 0)?,
            })
        }
        ("council-shadow-asked", Some(rest)) => {
            let part: Vec<&str> = rest.split(' ').collect();
            let (k, workspace, base, given, machine) = match part[..] {
                [k, workspace, base, given] => (k, workspace, base, given, None),
                [k, workspace, base, given, machine] => {
                    (k, workspace, base, given, Some(canonical_machine(machine)?))
                }
                _ => return None,
            };
            if workspace.is_empty() || !is_commit_id(base) {
                return None;
            }
            Some(Step::CouncilShadowAsked {
                k: canonical(k)?,
                workspace: workspace.to_owned(),
                base: base.to_owned(),
                given: shadow_given(given)?,
                machine,
            })
        }
        ("council-shadow-chosen", Some(k)) => Some(Step::CouncilShadowChosen { k: canonical(k)? }),
        ("council-shadow-started", Some(k)) => {
            Some(Step::CouncilShadowStarted { k: canonical(k)? })
        }
        ("council-shadow-why", Some(rest)) => {
            let (k, json) = rest.split_once(' ')?;
            Some(Step::CouncilShadowWhy {
                k: canonical(k)?,
                why: serde_json::from_str(json).ok()?,
            })
        }
        ("gate-session-reviewer", Some(rest)) => {
            let (k, reviewer) = rest.split_once(' ')?;
            Some(Step::GateSessionReviewer {
                k: canonical(k)?,
                council: match reviewer {
                    COUNCIL_REVIEWER => true,
                    GATE_REVIEWER => false,
                    _ => return None,
                },
            })
        }
        ("gate-session-built-in", Some(rest)) => Some(Step::GateSessionBuiltIn {
            k: canonical(rest)?,
        }),
        ("council-shadow", Some(rest)) => {
            let part: Vec<&str> = rest.split(' ').collect();
            let [k, head, outcome, comment] = part[..] else {
                return None;
            };
            if !is_commit_id(head) {
                return None;
            }
            Some(Step::CouncilShadow {
                k: canonical(k)?,
                head: head.to_owned(),
                complete: match outcome {
                    "complete" => true,
                    "incomplete" => false,
                    _ => return None,
                },
                comment: canonical::<u64>(comment).filter(|comment| *comment > 0)?,
            })
        }
        ("merge-waiting", Some(rest)) => {
            let (head, wait) = rest.split_once(' ')?;
            Some(Step::MergeWaiting {
                head: commit(head)?,
                wait: Some(wait).filter(|wait| !wait.is_empty())?.to_owned(),
            })
        }
        ("merge-unknown", Some(head)) => Some(Step::MergeUnknown {
            head: commit(head)?,
        }),
        ("merge-held", Some(rest)) => {
            let (head, held) = rest.split_once(' ')?;
            Some(Step::MergeHeld {
                head: commit(head)?,
                held: MergeHeld::parse(held)?,
            })
        }
        ("merge-sent", Some(head)) => Some(Step::MergeSent {
            head: commit(head)?,
        }),
        ("merge-recorded", Some(rest)) => {
            let (head, sha) = rest.split_once(' ')?;
            Some(Step::MergeRecorded {
                head: commit(head)?,
                sha: commit(sha)?,
            })
        }
        ("merge-commented", Some(head)) => Some(Step::MergeCommented {
            head: commit(head)?,
        }),
        ("queue-joined", Some(rest)) => {
            let (head, by) = rest.split_once(' ')?;
            Some(Step::QueueJoined {
                head: commit(head)?,
                by: QueueJoinedBy::parse(by)?,
            })
        }
        ("queue-building", Some(rest)) => {
            let (head, k) = rest.split_once(' ')?;
            Some(Step::QueueBuilding {
                head: commit(head)?,
                k: queue_build(k)?,
            })
        }
        ("queue-built", Some(rest)) => {
            let part: Vec<&str> = rest.split(' ').collect();
            let [head, k, made, tree, on] = part[..] else {
                return None;
            };
            Some(Step::QueueBuilt {
                head: commit(head)?,
                k: queue_build(k)?,
                commit: commit(made)?,
                tree: commit(tree)?,
                on: commit(on)?,
            })
        }
        ("queue-result", Some(rest)) => {
            let (head, rest) = rest.split_once(' ')?;
            let (k, result) = rest.split_once(' ')?;
            Some(Step::QueueResult {
                head: commit(head)?,
                k: queue_build(k)?,
                result: QueueResult::parse(result)?,
            })
        }
        ("queue-left", Some(rest)) => {
            let (head, why) = rest.split_once(' ')?;
            Some(Step::QueueLeft {
                head: commit(head)?,
                why: words(why)?,
            })
        }
        ("queue-sent-back", Some(rest)) => {
            let (head, why) = rest.split_once(' ')?;
            Some(Step::QueueSentBack {
                head: commit(head)?,
                why: QueueSentBack::parse(why)?,
            })
        }
        ("queue-ordered", Some(rest)) => {
            let [head, gave, rule, why] = rest.splitn(4, ' ').collect::<Vec<_>>()[..] else {
                return None;
            };
            let (gave, rule) = (pull_order(gave)?, pull_order(rule)?);
            let the_same = gave.iter().collect::<BTreeSet<_>>() == rule.iter().collect();
            the_same.then_some(Step::QueueOrdered {
                head: commit(head)?,
                gave,
                rule,
                why: words(why)?,
            })
        }
        ("queue-window", Some(rest)) => {
            let (window, failed) = match rest.splitn(7, ' ').collect::<Vec<_>>()[..] {
                [head, k, entered, on, misses] => ([head, k, entered, on, misses], None),
                [head, k, entered, on, misses, tree, checks] => (
                    [head, k, entered, on, misses],
                    Some(QueueFailure {
                        tree: commit(tree)?,
                        checks: check_names(checks)?,
                    }),
                ),
                _ => return None,
            };
            let [head, k, entered, on, misses] = window;
            Some(Step::QueueWindow {
                head: commit(head)?,
                k: queue_build(k)?,
                entered: canonical(entered)?,
                on: commit(on)?,
                misses: canonical(misses)?,
                failed,
            })
        }
        ("queue-unbuilt", Some(rest)) => {
            let (head, k, why) = queue_candidate(rest)?;
            Some(Step::QueueUnbuilt {
                head,
                k,
                why: QueueUnbuilt::parse(why)?,
            })
        }
        ("queue-stepped-out", Some(rest)) => {
            let (head, k, why) = queue_candidate(rest)?;
            Some(Step::QueueSteppedOut {
                head,
                k,
                why: QueueSteppedOut::parse(why)?,
            })
        }
        ("queue-refused", Some(rest)) => {
            let (head, k, refused) = queue_candidate(rest)?;
            let (tip, text) = refused.split_once(' ')?;
            Some(Step::QueueRefused {
                head,
                k,
                tip: commit(tip)?,
                words: words(text)?,
            })
        }
        ("queue-held", Some(rest)) => {
            let (head, k, held) = queue_candidate(rest)?;
            let (kind, text) = held.split_once(' ')?;
            Some(Step::QueueHeld {
                head,
                k,
                kind: QueueHeldKind::parse(kind)?,
                words: words(text)?,
            })
        }
        ("queue-cleared", Some(rest)) => {
            let (head, k) = rest.split_once(' ')?;
            Some(Step::QueueCleared {
                head: commit(head)?,
                k: queue_build(k)?,
            })
        }
        ("council-saved", Some(rest)) => {
            let part: Vec<&str> = rest.splitn(6, ' ').collect();
            let [pr, kind, review, head, base, json] = part[..] else {
                return None;
            };
            if !is_commit_id(head) || !is_commit_id(base) {
                return None;
            }
            let outcome = council_outcome(json)?;
            Some(Step::CouncilSaved {
                pr: council_pr(pr)?,
                kind: CouncilKind::parse(kind)?,
                review: canonical::<u32>(review).filter(|review| *review > 0)?,
                head: head.to_owned(),
                base: base.to_owned(),
                clean: outcome.clean,
                open: outcome.open,
                closed: outcome.closed,
                settled: outcome.settled,
            })
        }
        (name, Some(rest)) => parse_round(name, rest),
    }
}

fn parse_round(name: &str, rest: &str) -> Option<Step> {
    let (kind, step) = match name.split_once('-')? {
        ("resume", step) => (RoundKind::Resume, step),
        ("feedback", step) => (RoundKind::Feedback, step),
        _ => return None,
    };
    if step == "resending" {
        let (k, count) = rest.split_once(' ')?;
        return Some(Step::RoundResending {
            kind,
            k: canonical(k)?,
            count: canonical(count)?,
        });
    }
    let (k, tail) = match rest.split_once(' ') {
        Some((k, tail)) => (k, Some(tail.to_owned())),
        None => (rest, None),
    };
    let k = canonical(k)?;
    match step {
        "archiving" => Some(Step::RoundArchiving {
            kind,
            k,
            workspace: tail,
        }),
        "archive-asked" => Some(Step::RoundArchiveAsked { kind, k }),
        "machine" => Some(Step::RoundMachine {
            kind,
            k,
            machine: tail,
        }),
        "machine-given-up" => Some(Step::RoundMachineGivenUp {
            kind,
            k,
            machine: tail,
        }),
        "requested" => Some(Step::RoundRequested {
            kind,
            k,
            name: tail,
        }),
        "workspace" => Some(Step::RoundWorkspace {
            kind,
            k,
            workspace: tail,
        }),
        "ending-sessions" => Some(Step::RoundEndingSessions { kind, k }),
        "sending" => Some(Step::RoundSending { kind, k }),
        _ => None,
    }
}

fn words(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_owned())
}

fn pull_order(text: &str) -> Option<Vec<u64>> {
    let mut seen = BTreeSet::new();
    text.split(',')
        .map(|number| canonical::<u64>(number).filter(|pull| *pull > 0 && seen.insert(*pull)))
        .collect()
}

fn pull_order_text(pulls: &[u64]) -> String {
    pulls
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

fn queue_build(text: &str) -> Option<u32> {
    canonical::<u32>(text).filter(|k| *k > 0)
}

fn queue_candidate(text: &str) -> Option<(String, u32, &str)> {
    let (head, rest) = text.split_once(' ')?;
    let (k, rest) = rest.split_once(' ')?;
    Some((commit(head)?, queue_build(k)?, rest))
}

fn check_names(text: &str) -> Option<Vec<String>> {
    let names: Vec<String> = serde_json::from_str(text).ok()?;
    (!names.is_empty() && check_names_text(&names) == text).then_some(names)
}

fn check_names_text(names: &[String]) -> String {
    serde_json::to_string(names).expect("a list of names is JSON")
}

fn commit(text: &str) -> Option<String> {
    is_commit_id(text).then(|| text.to_owned())
}

fn numbered_commits(rest: &str) -> Option<(u32, String, String)> {
    let [n, first, second] = rest.split(' ').collect::<Vec<_>>()[..] else {
        return None;
    };
    Some((canonical(n)?, commit(first)?, commit(second)?))
}

fn session(text: &str) -> Option<SessionId> {
    let id = Uuid::parse_str(text).ok()?;
    (id.to_string() == text).then_some(SessionId(id))
}

fn turn_of(rest: &str) -> Option<(SessionId, u64)> {
    let (id, turn) = rest.split_once(' ')?;
    Some((session(id)?, canonical(turn)?))
}

fn turn_since(rest: &str) -> Option<(SessionId, u64, u64, u64)> {
    let mut part = rest.split(' ');
    let (id, turn, generation, ms) = (part.next()?, part.next()?, part.next()?, part.next()?);
    if part.next().is_some() {
        return None;
    }
    Some((
        session(id)?,
        canonical(turn)?,
        lenient(generation)?,
        lenient(ms)?,
    ))
}

fn tail(f: &mut fmt::Formatter<'_>, tail: &Option<String>) -> fmt::Result {
    match tail {
        Some(tail) => write!(f, " {tail}"),
        None => Ok(()),
    }
}

impl FromStr for Step {
    type Err = Infallible;

    fn from_str(text: &str) -> Result<Step, Infallible> {
        Ok(Step::parse(text))
    }
}

pub const FACTS_TOO_LARGE: &str = "the diff's facts were too large to keep";

impl Step {
    pub fn council_ended(k: u32, end: CouncilEnd) -> Step {
        let step = Step::CouncilEnded { k, end };
        if step.to_string().len() <= super::OUTPUT_LIMIT {
            return step;
        }
        match step {
            Step::CouncilEnded { k, end } => Step::CouncilEnded {
                k,
                end: CouncilEnd {
                    diff_facts: None,
                    diff_facts_failed: FACTS_TOO_LARGE.to_owned(),
                    ..end
                },
            },
            other => other,
        }
    }
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Step::GateRequested {
                attempt,
                k,
                head,
                base,
                target,
            } => write!(f, "gate-requested {attempt} {k} {head} {base} {target}"),
            Step::GateSessionRequested {
                attempt,
                k,
                head,
                base,
                target,
                criteria,
            } => {
                write!(
                    f,
                    "gate-session-requested {attempt} {k} {head} {base} {target}"
                )?;
                if criteria.is_empty() {
                    return Ok(());
                }
                let json = serde_json::to_string(criteria).map_err(|_| fmt::Error)?;
                write!(f, " {json}")
            }
            Step::GateSessionStarted { k, session } => {
                write!(f, "gate-session-started {k} {session}")
            }
            Step::GateReceiptNeedsPerson { k, items } => {
                let json = needs_person_json(items).ok_or(fmt::Error)?;
                write!(f, "gate-receipt-needs-person {k} {json}")
            }
            Step::GateReceiptPassed { k } => write!(f, "gate-receipt-passed {k}"),
            Step::GateReceiptFailed { k } => write!(f, "gate-receipt-failed {k}"),
            Step::GateSending { attempt, ordinal } => {
                write!(f, "gate-sending {attempt} {ordinal}")
            }
            Step::GatePassed { sha, n } => write!(f, "gate-passed {sha} {n}"),
            Step::GateFailing { attempt, kind } => write!(f, "gate-failing {attempt} {kind}"),
            Step::GateHeadMoved { attempt, head } => {
                write!(f, "gate-head-moved {attempt} {head}")
            }
            Step::GateMovedWhilePending { attempt, head } => {
                write!(f, "gate-moved-while-pending {attempt} {head}")
            }
            Step::GateSessionRetried {
                attempt,
                k,
                failures,
                reason,
            } => write!(f, "gate-session-retried {attempt} {k} {failures} {reason}"),
            Step::GateSessionStuck {
                attempt,
                k,
                verdict,
            } => write!(f, "gate-session-stuck {attempt} {k} {}", verdict.reason()),
            Step::GateReadyMarked { attempt } => write!(f, "gate-ready-marked {attempt}"),
            Step::GateCouldNotRun {
                attempt,
                k,
                failures,
                wait,
                reason,
            } => write!(
                f,
                "gate-could-not-run {attempt} {k} {failures} {wait} {reason}"
            ),
            Step::GateWaiting { failures } => write!(f, "gate-waiting {failures}"),
            Step::GateQueued { attempt, kind, ms } => {
                write!(f, "gate-queued {attempt} {kind} {ms}")
            }
            Step::CiWaiting {
                attempt,
                head,
                generation,
                ms,
                base,
            } => write!(f, "ci-waiting {attempt} {head} {generation} {ms} {base}"),
            Step::ChecksWaiting { generation, ms } => {
                write!(f, "checks-waiting {generation} {ms}")
            }
            Step::ChecksRereading {
                attempt,
                generation,
                ms,
            } => write!(f, "checks-rereading {attempt} {generation} {ms}"),
            Step::ChecksSpent { ms } => write!(f, "checks-spent {ms}"),
            Step::GateResultsCommenting { above: None } => f.write_str("gate-results-commenting"),
            Step::GateResultsCommenting { above: Some(above) } => {
                write!(f, "gate-results-commenting {above}")
            }
            Step::GateResultsPosted => f.write_str("gate-results-posted"),
            Step::GateCreated { k, workspace } => write!(f, "gate-created {k} {workspace}"),
            Step::GateEnded { k, code } => write!(f, "gate-ended {k} {code}"),
            Step::GateUnseen { k } => write!(f, "gate-unseen {k}"),
            Step::GateArchiving { k } => write!(f, "gate-archiving {k}"),
            Step::GateArchived { k } => write!(f, "gate-archived {k}"),
            Step::GateArchiveWaiting { k, generation, ms } => {
                write!(f, "gate-archive-waiting {k} {generation} {ms}")
            }
            Step::GateArchiveFailed { k } => write!(f, "gate-archive-failed {k}"),
            Step::GateEndRefused { k } => write!(f, "gate-end-refused {k}"),
            Step::ReviewDropped { k } => write!(f, "review-dropped {k}"),
            Step::GateLeft { k, workspace, why } => write!(f, "gate-left {k} {workspace} {why}"),
            Step::ReviewRequested {
                attempt,
                k,
                head,
                target,
            } => write!(f, "review-requested {attempt} {k} {head} {target}"),
            Step::ReviewSessionRequested {
                attempt,
                k,
                head,
                target,
                workspace,
            } => write!(
                f,
                "review-session-requested {attempt} {k} {head} {target} {workspace}"
            ),
            Step::ReviewSessionStarted { k } => write!(f, "review-session-started {k}"),
            Step::ReviewSettlesSent { k, ids } if ids.is_empty() => {
                write!(f, "review-settles-sent {k}")
            }
            Step::ReviewSettlesSent { k, ids } => {
                write!(f, "review-settles-sent {k} {}", ids.join(","))
            }
            Step::ReviewPrompts { k, part } => write!(f, "review-prompts {k} {part}"),
            Step::ReviewCouldNotRun {
                attempt,
                k,
                failures,
                wait,
                reason,
            } => write!(
                f,
                "review-could-not-run {attempt} {k} {failures} {wait} {reason}"
            ),
            Step::ReviewWaiting { failures } => write!(f, "review-waiting {failures}"),
            Step::ReviewSaved {
                k,
                status,
                round,
                score,
                head,
                blockers,
                actions,
                settled,
                comment,
                ids,
            } => {
                write!(
                    f,
                    "review-saved {k} {status} {round} {score} {head} {blockers} {actions} {settled} {comment}"
                )?;
                if ids.is_empty() {
                    Ok(())
                } else {
                    write!(f, " {}", ids.join(","))
                }
            }
            Step::ReviewPassed { k } => write!(f, "review-passed {k}"),
            Step::ReviewCarried {
                attempt,
                reviewed,
                head,
            } => write!(f, "review-carried {attempt} {reviewed} {head}"),
            Step::RulingRequested {
                k,
                head,
                machine,
                ids,
            } => write!(f, "ruling-requested {k} {head} {machine} {}", ids.join(",")),
            Step::RulingSaved {
                k,
                comment,
                rulings,
            } => {
                let json = serde_json::to_string(rulings).map_err(|_| fmt::Error)?;
                let comment = comment.as_deref().unwrap_or("-");
                write!(f, "ruling-saved {k} {comment} {json}")
            }
            Step::RulingUnseen { k } => write!(f, "ruling-unseen {k}"),
            Step::RulingStarted { k } => write!(f, "ruling-started {k}"),
            Step::RulingRefused { k } => write!(f, "ruling-refused {k}"),
            Step::RulingEnded { k } => write!(f, "ruling-ended {k}"),
            Step::RulingLogin { k, login } => write!(f, "ruling-login {k} {login}"),
            Step::RulingBase { k, base } => write!(f, "ruling-base {k} {base}"),
            Step::RulingSecretWaiting { k } => write!(f, "ruling-secret-waiting {k}"),
            Step::RulingSecretHeld { k } => write!(f, "ruling-secret-held {k}"),
            Step::RulingSecretCommenting { above } => {
                write!(f, "ruling-secret-commenting {above}")
            }
            Step::RulingSecretPosted { k } => write!(f, "ruling-secret-posted {k}"),
            Step::RulingGateRequested {
                attempt,
                k,
                head,
                target,
                from,
            } => write!(
                f,
                "ruling-gate-requested {attempt} {k} {head} {target} {from}"
            ),
            Step::BuildSessionEnded => f.write_str("build-session-ended"),
            Step::BuildSessionWaiting { generation, ms } => {
                write!(f, "build-session-waiting {generation} {ms}")
            }
            Step::BuildSessionLeft { why } => write!(f, "build-session-left {why}"),
            Step::BuildArchiving => f.write_str("build-archiving"),
            Step::BuildArchived => f.write_str("build-archived"),
            Step::BuildArchiveFailed => f.write_str("build-archive-failed"),
            Step::BuildArchiveWaiting { generation, ms } => {
                write!(f, "build-archive-waiting {generation} {ms}")
            }
            Step::BuildLeft { why } => write!(f, "build-left {why}"),
            Step::ReconcileSessionEnded => f.write_str("reconcile-session-ended"),
            Step::ReconcileEndRefused { workspace } => {
                write!(f, "reconcile-end-refused {workspace}")
            }
            Step::ReconcileArchiving { workspace } => write!(f, "reconcile-archiving {workspace}"),
            Step::ReconcileArchived { workspace } => write!(f, "reconcile-archived {workspace}"),
            Step::ReconcileLeft { workspace, why } => {
                write!(f, "reconcile-left {workspace} {why}")
            }
            Step::RoundArchiving { kind, k, workspace } => {
                write!(f, "{}{k}", kind.archiving())?;
                tail(f, workspace)
            }
            Step::RoundArchiveAsked { kind, k } => write!(f, "{}{k}", kind.archive_asked()),
            Step::RoundMachine { kind, k, machine } => {
                write!(f, "{}{k}", kind.machine())?;
                tail(f, machine)
            }
            Step::RoundMachineGivenUp { kind, k, machine } => {
                write!(f, "{}{k}", kind.machine_given_up())?;
                tail(f, machine)
            }
            Step::RoundRequested { kind, k, name } => {
                write!(f, "{}{k}", kind.requested())?;
                tail(f, name)
            }
            Step::RoundWorkspace { kind, k, workspace } => {
                write!(f, "{}{k}", kind.workspace())?;
                tail(f, workspace)
            }
            Step::RoundEndingSessions { kind, k } => {
                write!(f, "{}{k}", kind.ending_sessions())
            }
            Step::RoundSending { kind, k } => write!(f, "{}{k}", kind.sending()),
            Step::RoundResending { kind, k, count } => {
                write!(f, "{}{k} {count}", kind.resending())
            }
            Step::ResumeTurnFailing {
                session,
                turn,
                generation,
                ms,
            } => write!(f, "resume-turn-failing {session} {turn} {generation} {ms}"),
            Step::ResumeTurnAnswered { session, turn } => {
                write!(f, "resume-turn-answered {session} {turn}")
            }
            Step::ResumeTurnWaiting {
                session,
                turn,
                generation,
                ms,
            } => write!(f, "resume-turn-waiting {session} {turn} {generation} {ms}"),
            Step::ResumeTurnShown { session, turn } => {
                write!(f, "resume-turn-shown {session} {turn}")
            }
            Step::FeedbackRead {
                generation,
                ms,
                result,
            } => {
                write!(f, "feedback-read {generation} {ms}")?;
                match result {
                    None => Ok(()),
                    Some(ReadResult::Clean) => f.write_str(" clean"),
                    Some(ReadResult::Found) => f.write_str(" found"),
                }
            }
            Step::ConflictsAsked => f.write_str("resolve-conflicts-asked"),
            Step::ConflictsRound { n, head, base } => {
                write!(f, "resolve-conflicts-from {n} {head} {base}")
            }
            Step::ClaimMoved { machine } => write!(f, "claim-moved {machine}"),
            Step::ClaimMovedGivenUp { machine } => write!(f, "claim-moved-given-up {machine}"),
            Step::LaunchSending => f.write_str("launch-sending"),
            Step::LaunchSendingResumed { branch } => {
                write!(f, "launch-sending resumed-from {branch}")
            }
            Step::LaunchPullRequest { branch, url } => {
                write!(f, "launch-pull-request {branch}")?;
                match url {
                    Some(url) => write!(f, " {url}"),
                    None => Ok(()),
                }
            }
            Step::LaunchBase { branch } => write!(f, "launch-base {branch}"),
            Step::LaunchModel { model } => write!(f, "launch-model {model}"),
            Step::LaunchProvider {
                provider,
                model,
                effort,
            } => write!(f, "launch-provider {} {model} {effort}", provider.as_str()),
            Step::LaunchResuming { branch } => write!(f, "launch-resuming {branch}"),
            Step::LaunchResending { count } => write!(f, "launch-resending {count}"),
            Step::LaunchEndingSessions => f.write_str("launch-ending-sessions"),
            Step::SandboxWaiting => f.write_str("sandbox-waiting"),
            Step::MachineWaiting => f.write_str("machine-waiting"),
            Step::MachineWaitOver => f.write_str("machine-wait-over"),
            Step::LaunchTaken { count } => write!(f, "launch-taken {count}"),
            Step::LaunchResent { count } => write!(f, "launch-resent {count}"),
            Step::WorkspaceRequested { name } => write!(f, "workspace-requested {name}"),
            Step::WorkspaceCreated { workspace } => write!(f, "workspace-created {workspace}"),
            Step::Approved { at } => write!(f, "approved {at}"),
            Step::ApprovalWithdrawn => f.write_str("approval-withdrawn"),
            Step::ApprovalRechecked => f.write_str("approval-rechecked"),
            Step::DirectorAccepted { run } => write!(f, "director-accepted {run}"),
            Step::Builder { skill } => write!(f, "builder {skill}"),
            Step::ResumeByComment => f.write_str("resume-by-comment"),
            Step::DirectorAsked { asked } => write!(f, "director-asked {asked}"),
            Step::DirectorAnswered { answered } => write!(f, "director-answered {answered}"),
            Step::StuckCommenting { above } => {
                f.write_str("stuck-commenting")?;
                match above {
                    Some(above) => write!(f, " {above}"),
                    None => Ok(()),
                }
            }
            Step::StuckStop { decision } => write!(f, "stuck-stop {decision}"),
            Step::StuckDetail { detail } => write!(f, "stuck-detail {detail}"),
            Step::QuestionsCommenting { above } => {
                f.write_str("questions-commenting")?;
                match above {
                    Some(above) => write!(f, " {above}"),
                    None => Ok(()),
                }
            }
            Step::SendIntent { key, count } => write!(f, "send-intent {key} {count}"),
            Step::SendRefused { key } => write!(f, "send-refused {key}"),
            Step::SendTyped { key } => write!(f, "send-typed {key}"),
            Step::TurnRead { n } => write!(f, "turn-read {n}"),
            Step::ResultLineReminding { k } => write!(f, "result-line-reminding {k}"),
            Step::ResultLineReminded => f.write_str("result-line-reminded"),
            Step::InterruptionSent { resumes } => write!(f, "interruption-sent {resumes}"),
            Step::RateLimitedSent { run_ordinal } => write!(f, "rate-limited-sent {run_ordinal}"),
            Step::ServerErrorRetry { k, of, n } => {
                write!(f, "server-error-retry {k} of {of} turn {n}")
            }
            Step::AgentDiedResumed { k } => write!(f, "agent-died-resumed {k}"),
            Step::ForwardWait { k } => write!(f, "forward-wait {k}"),
            Step::ForwardWaitCancelled { k } => write!(f, "forward-wait-cancelled {k}"),
            Step::CommentsUnreadFrom { ms } => write!(f, "comments-unread-from {ms}"),
            Step::CommentRefused { id } => write!(f, "comment-refused {id}"),
            Step::CommentDropped { id } => write!(f, "comment-dropped {id}"),
            Step::BodyEditRefused { edited_at } => write!(f, "body-edit-refused {edited_at}"),
            Step::BodyEditDropped { edited_at } => write!(f, "body-edit-dropped {edited_at}"),
            Step::BodyEditForwarded { edited_at } => write!(f, "body-edit-forwarded {edited_at}"),
            Step::ClaimRepairedFinished => f.write_str("claim-repaired finished"),
            Step::ClaimRepairedReleased => f.write_str("claim-repaired released"),
            Step::ClaimAssigning => f.write_str("claim-assigning"),
            Step::TurnModeRelay => f.write_str("turn-mode relay"),
            Step::CouncilFinding {
                pr,
                kind,
                id,
                head,
                site,
                text,
            } => {
                let json = serde_json::to_string(&CouncilFound {
                    site: site.clone(),
                    text: text.clone(),
                })
                .map_err(|_| fmt::Error)?;
                write!(f, "council-finding {pr} {kind} {id} {head} {json}")
            }
            Step::CouncilSaved {
                pr,
                kind,
                review,
                head,
                base,
                clean,
                open,
                closed,
                settled,
            } => {
                let json = serde_json::to_string(&CouncilOutcome {
                    clean: *clean,
                    open: open.clone(),
                    closed: closed.clone(),
                    settled: settled.clone(),
                })
                .map_err(|_| fmt::Error)?;
                write!(f, "council-saved {pr} {kind} {review} {head} {base} {json}")
            }
            Step::CouncilRequested {
                attempt,
                k,
                head,
                target,
                workspace,
                review,
            } => write!(
                f,
                "council-requested {attempt} {k} {head} {target} {workspace} {review}"
            ),
            Step::CouncilSeats { kind, k, seats } => {
                let json = serde_json::to_string(seats).map_err(|_| fmt::Error)?;
                write!(f, "council-seats {kind} {k} {json}")
            }
            Step::CouncilMissing { kind, k, missing } => {
                let json = serde_json::to_string(missing).map_err(|_| fmt::Error)?;
                write!(f, "council-missing {kind} {k} {json}")
            }
            Step::CouncilBase { k, base } => write!(f, "council-base {k} {base}"),
            Step::CouncilStarted { k } => write!(f, "council-started {k}"),
            Step::CouncilEnded { k, end } => {
                let json = serde_json::to_string(end).map_err(|_| fmt::Error)?;
                write!(f, "council-ended {k} {json}")
            }
            Step::CouncilPosted { k, comment } => write!(f, "council-posted {k} {comment}"),
            Step::CouncilShadowAsked {
                k,
                workspace,
                base,
                given,
                machine,
            } => {
                let given = if given.is_empty() {
                    NONE_GIVEN.to_owned()
                } else {
                    given.join(",")
                };
                write!(f, "council-shadow-asked {k} {workspace} {base} {given}")?;
                machine.map_or(Ok(()), |machine| write!(f, " {machine}"))
            }
            Step::CouncilShadowChosen { k } => write!(f, "council-shadow-chosen {k}"),
            Step::CouncilShadowStarted { k } => write!(f, "council-shadow-started {k}"),
            Step::CouncilShadowWhy { k, why } => {
                let json = serde_json::to_string(why).map_err(|_| fmt::Error)?;
                write!(f, "council-shadow-why {k} {json}")
            }
            Step::GateSessionReviewer { k, council } => {
                let reviewer = if *council {
                    COUNCIL_REVIEWER
                } else {
                    GATE_REVIEWER
                };
                write!(f, "gate-session-reviewer {k} {reviewer}")
            }
            Step::GateSessionBuiltIn { k } => write!(f, "gate-session-built-in {k}"),
            Step::CouncilShadow {
                k,
                head,
                complete,
                comment,
            } => {
                let outcome = if *complete { "complete" } else { "incomplete" };
                write!(f, "council-shadow {k} {head} {outcome} {comment}")
            }
            Step::MergeWaiting { head, wait } => write!(f, "merge-waiting {head} {wait}"),
            Step::MergeUnknown { head } => write!(f, "merge-unknown {head}"),
            Step::MergeHeld { head, held } => write!(f, "merge-held {head} {held}"),
            Step::MergeSent { head } => write!(f, "merge-sent {head}"),
            Step::MergeRecorded { head, sha } => write!(f, "merge-recorded {head} {sha}"),
            Step::MergeCommented { head } => write!(f, "merge-commented {head}"),
            Step::QueueJoined { head, by } => write!(f, "queue-joined {head} {by}"),
            Step::QueueBuilding { head, k } => write!(f, "queue-building {head} {k}"),
            Step::QueueBuilt {
                head,
                k,
                commit,
                tree,
                on,
            } => write!(f, "queue-built {head} {k} {commit} {tree} {on}"),
            Step::QueueResult { head, k, result } => {
                write!(f, "queue-result {head} {k} {result}")
            }
            Step::QueueLeft { head, why } => write!(f, "queue-left {head} {why}"),
            Step::QueueSentBack { head, why } => write!(f, "queue-sent-back {head} {why}"),
            Step::QueueOrdered {
                head,
                gave,
                rule,
                why,
            } => write!(
                f,
                "queue-ordered {head} {} {} {why}",
                pull_order_text(gave),
                pull_order_text(rule)
            ),
            Step::QueueWindow {
                head,
                k,
                entered,
                on,
                misses,
                failed,
            } => {
                write!(f, "queue-window {head} {k} {entered} {on} {misses}")?;
                match failed {
                    Some(failed) => {
                        write!(f, " {} {}", failed.tree, check_names_text(&failed.checks))
                    }
                    None => Ok(()),
                }
            }
            Step::QueueUnbuilt { head, k, why } => write!(f, "queue-unbuilt {head} {k} {why}"),
            Step::QueueSteppedOut { head, k, why } => {
                write!(f, "queue-stepped-out {head} {k} {why}")
            }
            Step::QueueRefused {
                head,
                k,
                tip,
                words,
            } => write!(f, "queue-refused {head} {k} {tip} {words}"),
            Step::QueueHeld {
                head,
                k,
                kind,
                words,
            } => write!(f, "queue-held {head} {k} {kind} {words}"),
            Step::QueueCleared { head, k } => write!(f, "queue-cleared {head} {k}"),
            Step::Unknown(text) => f.write_str(text),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RoundKind {
    Resume,
    Feedback,
}

impl RoundKind {
    pub fn archiving(self) -> &'static str {
        match self {
            Self::Resume => "resume-archiving ",
            Self::Feedback => "feedback-archiving ",
        }
    }

    pub fn archive_asked(self) -> &'static str {
        match self {
            Self::Resume => "resume-archive-asked ",
            Self::Feedback => "feedback-archive-asked ",
        }
    }

    pub fn machine(self) -> &'static str {
        match self {
            Self::Resume => "resume-machine ",
            Self::Feedback => "feedback-machine ",
        }
    }

    pub fn machine_given_up(self) -> &'static str {
        match self {
            Self::Resume => "resume-machine-given-up ",
            Self::Feedback => "feedback-machine-given-up ",
        }
    }

    pub fn requested(self) -> &'static str {
        match self {
            Self::Resume => "resume-requested ",
            Self::Feedback => "feedback-requested ",
        }
    }

    pub fn workspace(self) -> &'static str {
        match self {
            Self::Resume => "resume-workspace ",
            Self::Feedback => "feedback-workspace ",
        }
    }

    pub fn ending_sessions(self) -> &'static str {
        match self {
            Self::Resume => "resume-ending-sessions ",
            Self::Feedback => "feedback-ending-sessions ",
        }
    }

    pub fn sending(self) -> &'static str {
        match self {
            Self::Resume => "resume-sending ",
            Self::Feedback => "feedback-sending ",
        }
    }

    pub fn resending(self) -> &'static str {
        match self {
            Self::Resume => "resume-resending ",
            Self::Feedback => "feedback-resending ",
        }
    }

    pub fn cause_step(self) -> CauseStep {
        match self {
            Self::Resume => CauseStep::Advance,
            Self::Feedback => CauseStep::Forward,
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    mod typed {
        use foundry_proto::director_thread::CouncilAbsent;

        use super::super::{
            CouncilEnd, CouncilKind, CouncilSeatEnd, CouncilSettle, CouncilSite, MergeHeld,
            QueuedKind, ReadResult, RoundKind, Step,
        };
        use super::super::{
            council_forms, director_forms, end_forms, gate_forms, launch_forms, merge_forms,
            round_forms, send_forms,
        };
        use crate::factory::council::Win;
        use crate::factory::receipt::NeedsPerson;
        use crate::review_prompts::Part;
        use foundry_proto::factory::Provider;
        use foundry_proto::ids::SessionId;
        use foundry_proto::settings::CouncilLens;

        fn variant(step: &Step) -> &'static str {
            match step {
                Step::GateRequested { .. } => "GateRequested",
                Step::GateSessionRequested { .. } => "GateSessionRequested",
                Step::GateSessionStarted { .. } => "GateSessionStarted",
                Step::GateReceiptNeedsPerson { .. } => "GateReceiptNeedsPerson",
                Step::GateReceiptPassed { .. } => "GateReceiptPassed",
                Step::GateReceiptFailed { .. } => "GateReceiptFailed",
                Step::GateSending { .. } => "GateSending",
                Step::GatePassed { .. } => "GatePassed",
                Step::GateFailing { .. } => "GateFailing",
                Step::GateHeadMoved { .. } => "GateHeadMoved",
                Step::GateMovedWhilePending { .. } => "GateMovedWhilePending",
                Step::GateSessionRetried { .. } => "GateSessionRetried",
                Step::GateSessionStuck { .. } => "GateSessionStuck",
                Step::GateReadyMarked { .. } => "GateReadyMarked",
                Step::GateCouldNotRun { .. } => "GateCouldNotRun",
                Step::GateWaiting { .. } => "GateWaiting",
                Step::GateQueued { .. } => "GateQueued",
                Step::CiWaiting { .. } => "CiWaiting",
                Step::ChecksWaiting { .. } => "ChecksWaiting",
                Step::ChecksRereading { .. } => "ChecksRereading",
                Step::ChecksSpent { .. } => "ChecksSpent",
                Step::GateResultsCommenting { .. } => "GateResultsCommenting",
                Step::GateResultsPosted => "GateResultsPosted",
                Step::GateCreated { .. } => "GateCreated",
                Step::GateEnded { .. } => "GateEnded",
                Step::GateUnseen { .. } => "GateUnseen",
                Step::GateArchiving { .. } => "GateArchiving",
                Step::GateArchived { .. } => "GateArchived",
                Step::GateArchiveWaiting { .. } => "GateArchiveWaiting",
                Step::GateArchiveFailed { .. } => "GateArchiveFailed",
                Step::GateEndRefused { .. } => "GateEndRefused",
                Step::ReviewDropped { .. } => "ReviewDropped",
                Step::GateLeft { .. } => "GateLeft",
                Step::ReviewRequested { .. } => "ReviewRequested",
                Step::ReviewSessionRequested { .. } => "ReviewSessionRequested",
                Step::ReviewSessionStarted { .. } => "ReviewSessionStarted",
                Step::ReviewSettlesSent { .. } => "ReviewSettlesSent",
                Step::ReviewPrompts { .. } => "ReviewPrompts",
                Step::ReviewCouldNotRun { .. } => "ReviewCouldNotRun",
                Step::ReviewWaiting { .. } => "ReviewWaiting",
                Step::ReviewSaved { .. } => "ReviewSaved",
                Step::ReviewPassed { .. } => "ReviewPassed",
                Step::ReviewCarried { .. } => "ReviewCarried",
                Step::RulingRequested { .. } => "RulingRequested",
                Step::RulingSaved { .. } => "RulingSaved",
                Step::RulingUnseen { .. } => "RulingUnseen",
                Step::RulingStarted { .. } => "RulingStarted",
                Step::RulingRefused { .. } => "RulingRefused",
                Step::RulingEnded { .. } => "RulingEnded",
                Step::RulingLogin { .. } => "RulingLogin",
                Step::RulingBase { .. } => "RulingBase",
                Step::RulingSecretWaiting { .. } => "RulingSecretWaiting",
                Step::RulingSecretHeld { .. } => "RulingSecretHeld",
                Step::RulingSecretCommenting { .. } => "RulingSecretCommenting",
                Step::RulingSecretPosted { .. } => "RulingSecretPosted",
                Step::RulingGateRequested { .. } => "RulingGateRequested",
                Step::BuildSessionEnded => "BuildSessionEnded",
                Step::BuildSessionWaiting { .. } => "BuildSessionWaiting",
                Step::BuildSessionLeft { .. } => "BuildSessionLeft",
                Step::BuildArchiving => "BuildArchiving",
                Step::BuildArchived => "BuildArchived",
                Step::BuildArchiveFailed => "BuildArchiveFailed",
                Step::BuildArchiveWaiting { .. } => "BuildArchiveWaiting",
                Step::BuildLeft { .. } => "BuildLeft",
                Step::ReconcileSessionEnded => "ReconcileSessionEnded",
                Step::ReconcileEndRefused { .. } => "ReconcileEndRefused",
                Step::ReconcileArchiving { .. } => "ReconcileArchiving",
                Step::ReconcileArchived { .. } => "ReconcileArchived",
                Step::ReconcileLeft { .. } => "ReconcileLeft",
                Step::RoundArchiving { .. } => "RoundArchiving",
                Step::RoundArchiveAsked { .. } => "RoundArchiveAsked",
                Step::RoundMachine { .. } => "RoundMachine",
                Step::RoundMachineGivenUp { .. } => "RoundMachineGivenUp",
                Step::RoundRequested { .. } => "RoundRequested",
                Step::RoundWorkspace { .. } => "RoundWorkspace",
                Step::RoundEndingSessions { .. } => "RoundEndingSessions",
                Step::RoundSending { .. } => "RoundSending",
                Step::RoundResending { .. } => "RoundResending",
                Step::ResumeTurnFailing { .. } => "ResumeTurnFailing",
                Step::ResumeTurnAnswered { .. } => "ResumeTurnAnswered",
                Step::ResumeTurnWaiting { .. } => "ResumeTurnWaiting",
                Step::ResumeTurnShown { .. } => "ResumeTurnShown",
                Step::FeedbackRead { .. } => "FeedbackRead",
                Step::ConflictsAsked => "ConflictsAsked",
                Step::ConflictsRound { .. } => "ConflictsRound",
                Step::ClaimMoved { .. } => "ClaimMoved",
                Step::ClaimMovedGivenUp { .. } => "ClaimMovedGivenUp",
                Step::LaunchSending => "LaunchSending",
                Step::LaunchSendingResumed { .. } => "LaunchSendingResumed",
                Step::LaunchPullRequest { .. } => "LaunchPullRequest",
                Step::LaunchBase { .. } => "LaunchBase",
                Step::LaunchModel { .. } => "LaunchModel",
                Step::LaunchProvider { .. } => "LaunchProvider",
                Step::LaunchResuming { .. } => "LaunchResuming",
                Step::LaunchResending { .. } => "LaunchResending",
                Step::LaunchEndingSessions => "LaunchEndingSessions",
                Step::SandboxWaiting => "SandboxWaiting",
                Step::MachineWaiting => "MachineWaiting",
                Step::MachineWaitOver => "MachineWaitOver",
                Step::LaunchTaken { .. } => "LaunchTaken",
                Step::LaunchResent { .. } => "LaunchResent",
                Step::WorkspaceRequested { .. } => "WorkspaceRequested",
                Step::WorkspaceCreated { .. } => "WorkspaceCreated",
                Step::Approved { .. } => "Approved",
                Step::DirectorAccepted { .. } => "DirectorAccepted",
                Step::Builder { .. } => "Builder",
                Step::ApprovalWithdrawn => "ApprovalWithdrawn",
                Step::ApprovalRechecked => "ApprovalRechecked",
                Step::ResumeByComment => "ResumeByComment",
                Step::DirectorAsked { .. } => "DirectorAsked",
                Step::DirectorAnswered { .. } => "DirectorAnswered",
                Step::StuckCommenting { .. } => "StuckCommenting",
                Step::StuckStop { .. } => "StuckStop",
                Step::StuckDetail { .. } => "StuckDetail",
                Step::QuestionsCommenting { .. } => "QuestionsCommenting",
                Step::SendIntent { .. } => "SendIntent",
                Step::SendRefused { .. } => "SendRefused",
                Step::SendTyped { .. } => "SendTyped",
                Step::TurnRead { .. } => "TurnRead",
                Step::ResultLineReminding { .. } => "ResultLineReminding",
                Step::ResultLineReminded => "ResultLineReminded",
                Step::InterruptionSent { .. } => "InterruptionSent",
                Step::RateLimitedSent { .. } => "RateLimitedSent",
                Step::ServerErrorRetry { .. } => "ServerErrorRetry",
                Step::AgentDiedResumed { .. } => "AgentDiedResumed",
                Step::ForwardWait { .. } => "ForwardWait",
                Step::ForwardWaitCancelled { .. } => "ForwardWaitCancelled",
                Step::CommentsUnreadFrom { .. } => "CommentsUnreadFrom",
                Step::CommentRefused { .. } => "CommentRefused",
                Step::CommentDropped { .. } => "CommentDropped",
                Step::BodyEditRefused { .. } => "BodyEditRefused",
                Step::BodyEditDropped { .. } => "BodyEditDropped",
                Step::BodyEditForwarded { .. } => "BodyEditForwarded",
                Step::ClaimRepairedFinished => "ClaimRepairedFinished",
                Step::ClaimRepairedReleased => "ClaimRepairedReleased",
                Step::ClaimAssigning => "ClaimAssigning",
                Step::TurnModeRelay => "TurnModeRelay",
                Step::CouncilFinding { .. } => "CouncilFinding",
                Step::CouncilSaved { .. } => "CouncilSaved",
                Step::CouncilRequested { .. } => "CouncilRequested",
                Step::CouncilSeats { .. } => "CouncilSeats",
                Step::CouncilMissing { .. } => "CouncilMissing",
                Step::CouncilBase { .. } => "CouncilBase",
                Step::CouncilStarted { .. } => "CouncilStarted",
                Step::CouncilEnded { .. } => "CouncilEnded",
                Step::CouncilPosted { .. } => "CouncilPosted",
                Step::CouncilShadowAsked { .. } => "CouncilShadowAsked",
                Step::CouncilShadowChosen { .. } => "CouncilShadowChosen",
                Step::CouncilShadowStarted { .. } => "CouncilShadowStarted",
                Step::CouncilShadowWhy { .. } => "CouncilShadowWhy",
                Step::GateSessionReviewer { .. } => "GateSessionReviewer",
                Step::GateSessionBuiltIn { .. } => "GateSessionBuiltIn",
                Step::CouncilShadow { .. } => "CouncilShadow",
                Step::MergeWaiting { .. } => "MergeWaiting",
                Step::MergeUnknown { .. } => "MergeUnknown",
                Step::MergeHeld { .. } => "MergeHeld",
                Step::MergeSent { .. } => "MergeSent",
                Step::MergeRecorded { .. } => "MergeRecorded",
                Step::MergeCommented { .. } => "MergeCommented",
                Step::QueueJoined { .. } => "QueueJoined",
                Step::QueueBuilding { .. } => "QueueBuilding",
                Step::QueueBuilt { .. } => "QueueBuilt",
                Step::QueueResult { .. } => "QueueResult",
                Step::QueueLeft { .. } => "QueueLeft",
                Step::QueueSentBack { .. } => "QueueSentBack",
                Step::QueueOrdered { .. } => "QueueOrdered",
                Step::QueueWindow { .. } => "QueueWindow",
                Step::QueueUnbuilt { .. } => "QueueUnbuilt",
                Step::QueueSteppedOut { .. } => "QueueSteppedOut",
                Step::QueueRefused { .. } => "QueueRefused",
                Step::QueueHeld { .. } => "QueueHeld",
                Step::QueueCleared { .. } => "QueueCleared",
                Step::Unknown(_) => "Unknown",
            }
        }

        #[test]
        fn every_form_is_tagged_with_a_variant_and_every_variant_has_an_accepted_form() {
            let names: Vec<&str> = examples().iter().map(variant).collect();
            let mut distinct = names.clone();
            distinct.sort_unstable();
            distinct.dedup();
            assert_eq!(distinct.len(), 146);
            for name in launch_forms::NAMES.iter().chain(send_forms::NAMES) {
                assert!(distinct.contains(name), "{name}");
            }
            for (tag, text) in gate_forms::ACCEPTED
                .iter()
                .chain(gate_forms::LENIENT)
                .chain(gate_forms::REJECTED)
                .chain(end_forms::ACCEPTED)
                .chain(end_forms::LENIENT)
                .chain(end_forms::REJECTED)
                .chain(round_forms::ACCEPTED)
                .chain(round_forms::LENIENT)
                .chain(round_forms::REJECTED)
                .chain(launch_forms::ACCEPTED)
                .chain(send_forms::ACCEPTED)
                .chain(launch_forms::LENIENT)
                .chain(send_forms::LENIENT)
                .chain(launch_forms::REJECTED)
                .chain(send_forms::REJECTED)
                .chain(director_forms::ACCEPTED)
                .chain(director_forms::LENIENT)
                .chain(director_forms::REJECTED)
                .chain(council_forms::ACCEPTED)
                .chain(merge_forms::ACCEPTED)
                .chain(council_forms::LENIENT)
                .chain(merge_forms::LENIENT)
                .chain(council_forms::REJECTED)
                .chain(merge_forms::REJECTED)
            {
                assert!(names.contains(tag), "{tag}: {text:?}");
            }
            for name in &names {
                assert!(
                    gate_forms::ACCEPTED
                        .iter()
                        .chain(end_forms::ACCEPTED)
                        .chain(round_forms::ACCEPTED)
                        .chain(launch_forms::ACCEPTED)
                        .chain(send_forms::ACCEPTED)
                        .chain(director_forms::ACCEPTED)
                        .chain(council_forms::ACCEPTED)
                        .chain(merge_forms::ACCEPTED)
                        .any(|(tag, _)| tag == name),
                    "{name}"
                );
            }
        }

        fn examples() -> Vec<Step> {
            let mut steps = gate_and_end_examples();
            for kind in [RoundKind::Resume, RoundKind::Feedback] {
                steps.extend(round_examples(kind));
            }
            steps.extend(turn_read_and_claim_examples());
            steps.extend(launch_examples());
            steps.extend(send_examples());
            steps.extend(council_examples());
            steps.extend(merge_examples());
            steps
        }

        fn merge_examples() -> Vec<Step> {
            let head = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567".to_owned();
            let held = |held| Step::MergeHeld {
                head: head.clone(),
                held,
            };
            vec![
                Step::MergeWaiting {
                    head: head.clone(),
                    wait: "the required check web tests".into(),
                },
                Step::MergeUnknown { head: head.clone() },
                held(MergeHeld::Condition {
                    condition: 2,
                    words: "a seat rated the risk medium.".into(),
                }),
                held(MergeHeld::Refused {
                    message: "Head branch was modified.".into(),
                }),
                held(MergeHeld::Lost),
                Step::MergeSent { head: head.clone() },
                Step::MergeRecorded {
                    head: head.clone(),
                    sha: "0a1b2c3d4e5f60718293a4b5c6d7e8f901234567".into(),
                },
                Step::MergeCommented { head: head.clone() },
            ]
        }

        fn council_examples() -> Vec<Step> {
            let head = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567".to_owned();
            vec![
                Step::CouncilFinding {
                    pr: 7,
                    kind: CouncilKind::Review,
                    id: "c1".into(),
                    head: head.clone(),
                    site: Some(CouncilSite {
                        path: "src/a.rs".into(),
                        line: 3,
                    }),
                    text: "no test pins the retry".into(),
                },
                Step::CouncilSaved {
                    pr: 7,
                    kind: CouncilKind::Shadow,
                    review: 2,
                    head: head.clone(),
                    base: head,
                    clean: false,
                    open: vec!["c2".into()],
                    closed: vec!["c1".into()],
                    settled: vec![CouncilSettle {
                        id: "c3".into(),
                        login: "octocat".into(),
                        reason: "out of scope".into(),
                    }],
                },
                Step::CouncilRequested {
                    attempt: 2,
                    k: 3,
                    head: "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567".into(),
                    target: "machine".into(),
                    workspace: "workspace".into(),
                    review: 4,
                },
                Step::CouncilSeats {
                    kind: CouncilKind::Review,
                    k: 2,
                    seats: vec![
                        crate::factory::worker::CouncilSeatStart {
                            lens: CouncilLens::Correctness,
                            provider: Provider::Claude,
                            model: "opus".into(),
                            effort: "high".into(),
                            account: None,
                            added: None,
                        },
                        crate::factory::worker::CouncilSeatStart {
                            lens: CouncilLens::Correctness,
                            provider: Provider::Codex,
                            model: "gpt-6".into(),
                            effort: String::new(),
                            account: None,
                            added: None,
                        },
                    ],
                },
                Step::CouncilMissing {
                    kind: CouncilKind::Review,
                    k: 2,
                    missing: vec![CouncilAbsent {
                        provider: Provider::Grok,
                        reason: "not signed in".into(),
                    }],
                },
                Step::CouncilBase {
                    k: 3,
                    base: "b".repeat(40),
                },
                Step::CouncilStarted { k: 3 },
                Step::CouncilShadowAsked {
                    k: 3,
                    workspace: "workspace".into(),
                    base: "b".repeat(40),
                    given: vec!["c1".into(), "c12".into()],
                    machine: Some(foundry_proto::ids::MachineId(uuid::Uuid::from_u128(0x5a))),
                },
                Step::CouncilShadowAsked {
                    k: 3,
                    workspace: "workspace".into(),
                    base: "b".repeat(40),
                    given: Vec::new(),
                    machine: None,
                },
                Step::CouncilShadowChosen { k: 3 },
                Step::CouncilShadowStarted { k: 3 },
                Step::CouncilShadowWhy {
                    k: 3,
                    why: "a \"seat\" is not\nsigned in".into(),
                },
                Step::GateSessionReviewer {
                    k: 3,
                    council: true,
                },
                Step::GateSessionReviewer {
                    k: 3,
                    council: false,
                },
                Step::CouncilShadow {
                    k: 3,
                    head: "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567".into(),
                    complete: true,
                    comment: 99,
                },
                Step::CouncilEnded {
                    k: 3,
                    end: CouncilEnd {
                        seats: vec![CouncilSeatEnd {
                            lens: CouncilLens::ShippingRisk,
                            model: "opus".into(),
                            effort: "high".into(),
                            ready: true,
                            win: Some(Win::High),
                            risk: None,
                        }],
                        clean: true,
                        diff_facts: Some("3a00".into()),
                        diff_facts_failed: String::new(),
                    },
                },
                Step::CouncilPosted { k: 3, comment: 99 },
            ]
        }

        fn send_examples() -> Vec<Step> {
            let at = "2026-12-02T09:10:00Z".to_owned();
            vec![
                Step::SendIntent {
                    key: "forward-comment c1".into(),
                    count: 2,
                },
                Step::SendIntent {
                    key: format!("forward-body-edit body-edit-forwarded {at}"),
                    count: 0,
                },
                Step::SendRefused {
                    key: "forward-comment c1".into(),
                },
                Step::SendTyped {
                    key: "forward-comment c1".into(),
                },
                Step::TurnRead { n: 3 },
                Step::ResultLineReminding { k: 2 },
                Step::ResultLineReminded,
                Step::InterruptionSent { resumes: 1 },
                Step::RateLimitedSent { run_ordinal: 2 },
                Step::ServerErrorRetry { k: 2, of: 12, n: 5 },
                Step::AgentDiedResumed { k: 2 },
                Step::ForwardWait { k: 2 },
                Step::ForwardWaitCancelled { k: 2 },
                Step::CommentsUnreadFrom {
                    ms: 1_790_000_000_000,
                },
                Step::CommentRefused {
                    id: "7340045757".into(),
                },
                Step::CommentDropped {
                    id: "7340045757".into(),
                },
                Step::BodyEditRefused {
                    edited_at: at.clone(),
                },
                Step::BodyEditDropped {
                    edited_at: at.clone(),
                },
                Step::BodyEditForwarded { edited_at: at },
                Step::ClaimRepairedFinished,
                Step::ClaimRepairedReleased,
                Step::ClaimAssigning,
                Step::TurnModeRelay,
            ]
        }

        fn launch_examples() -> Vec<Step> {
            let branch = "fac/853-1".to_owned();
            vec![
                Step::LaunchSending,
                Step::LaunchSendingResumed {
                    branch: branch.clone(),
                },
                Step::LaunchPullRequest {
                    branch: branch.clone(),
                    url: Some("https://github.com/o/r/pull/9".into()),
                },
                Step::LaunchPullRequest {
                    branch: branch.clone(),
                    url: None,
                },
                Step::LaunchBase {
                    branch: "release".into(),
                },
                Step::LaunchModel {
                    model: "claude-sonnet-5-5".into(),
                },
                Step::LaunchProvider {
                    provider: Provider::Codex,
                    model: "gpt-5.5-codex".into(),
                    effort: "high".into(),
                },
                Step::LaunchResuming { branch },
                Step::LaunchResending { count: 0 },
                Step::LaunchEndingSessions,
                Step::SandboxWaiting,
                Step::MachineWaiting,
                Step::MachineWaitOver,
                Step::LaunchTaken { count: "1".into() },
                Step::LaunchResent { count: "0".into() },
                Step::WorkspaceRequested {
                    name: "o-r-853-1".into(),
                },
                Step::WorkspaceCreated {
                    workspace: "4c1d2e3f-5a6b-4c7d-8e9f-0a1b2c3d4e5f".into(),
                },
                Step::Approved {
                    at: "2026-12-02T08:52:27Z".into(),
                },
                Step::DirectorAccepted {
                    run: "rawphp__softfac__8__1".parse().unwrap(),
                },
                Step::Builder {
                    skill: "acme-build".into(),
                },
                Step::ApprovalWithdrawn,
                Step::ApprovalRechecked,
                Step::ResumeByComment,
                Step::DirectorAsked {
                    asked: r#"{"k":1,"questions":[]}"#.into(),
                },
                Step::DirectorAnswered {
                    answered: r#"{"answers":[{"id":"F1","text":"a  b"}]}"#.into(),
                },
                Step::StuckCommenting { above: None },
                Step::StuckCommenting {
                    above: Some(7_340_045_757),
                },
                Step::StuckStop {
                    decision: r#"{"code":"session-stuck","stop":{"reason":"said so"}}"#.into(),
                },
                Step::StuckStop {
                    decision: "{\"a\":\n \"b c\"} ".into(),
                },
                Step::StuckDetail {
                    detail: "refused: a b".into(),
                },
                Step::QuestionsCommenting { above: None },
                Step::QuestionsCommenting {
                    above: Some("7340045757".into()),
                },
            ]
        }

        fn round_examples(kind: RoundKind) -> Vec<Step> {
            let machine = "6321ff09-b303-4af7-8813-1bad1aa02f83";
            let workspace = "4c1d2e3f-5a6b-4c7d-8e9f-0a1b2c3d4e5f";
            vec![
                Step::RoundArchiving {
                    kind,
                    k: 1,
                    workspace: Some(workspace.into()),
                },
                Step::RoundArchiving {
                    kind,
                    k: 2,
                    workspace: Some("none".into()),
                },
                Step::RoundArchiving {
                    kind,
                    k: 3,
                    workspace: None,
                },
                Step::RoundArchiveAsked { kind, k: 1 },
                Step::RoundMachine {
                    kind,
                    k: 1,
                    machine: Some(machine.into()),
                },
                Step::RoundMachine {
                    kind,
                    k: 0,
                    machine: None,
                },
                Step::RoundMachineGivenUp {
                    kind,
                    k: 1,
                    machine: Some(machine.into()),
                },
                Step::RoundMachineGivenUp {
                    kind,
                    k: 7,
                    machine: None,
                },
                Step::RoundRequested {
                    kind,
                    k: 1,
                    name: Some("o-r-853-1-resume-1".into()),
                },
                Step::RoundRequested {
                    kind,
                    k: 1,
                    name: None,
                },
                Step::RoundWorkspace {
                    kind,
                    k: 1,
                    workspace: Some(workspace.into()),
                },
                Step::RoundWorkspace {
                    kind,
                    k: 1,
                    workspace: None,
                },
                Step::RoundEndingSessions { kind, k: 1 },
                Step::RoundSending { kind, k: 1 },
                Step::RoundResending {
                    kind,
                    k: 1,
                    count: 0,
                },
            ]
        }

        fn turn_read_and_claim_examples() -> Vec<Step> {
            let session = SessionId(uuid::Uuid::parse_str(round_forms::SESSION).unwrap());
            let machine = "6321ff09-b303-4af7-8813-1bad1aa02f83";
            vec![
                Step::ResumeTurnFailing {
                    session,
                    turn: 3,
                    generation: 1,
                    ms: 60000,
                },
                Step::ResumeTurnAnswered { session, turn: 3 },
                Step::ResumeTurnWaiting {
                    session,
                    turn: 1,
                    generation: 1,
                    ms: 60000,
                },
                Step::ResumeTurnShown { session, turn: 1 },
                Step::FeedbackRead {
                    generation: 1,
                    ms: 60000,
                    result: None,
                },
                Step::FeedbackRead {
                    generation: 1,
                    ms: 60000,
                    result: Some(ReadResult::Clean),
                },
                Step::FeedbackRead {
                    generation: 2,
                    ms: 0,
                    result: Some(ReadResult::Found),
                },
                Step::ConflictsAsked,
                Step::ConflictsRound {
                    n: 2,
                    head: "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567".into(),
                    base: "89abcdef0123456789abcdef0123456789abcdef".into(),
                },
                Step::ClaimMoved {
                    machine: machine.into(),
                },
                Step::ClaimMoved {
                    machine: String::new(),
                },
                Step::ClaimMovedGivenUp {
                    machine: machine.into(),
                },
            ]
        }

        fn gate_and_end_examples() -> Vec<Step> {
            let head = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567".to_owned();
            vec![
                Step::GateRequested {
                    attempt: 1,
                    k: 2,
                    head: head.clone(),
                    base: "a".repeat(40),
                    target: "vims".into(),
                },
                Step::GateSending {
                    attempt: 1,
                    ordinal: 2,
                },
                Step::GatePassed {
                    sha: head.clone(),
                    n: 5,
                },
                Step::GateFailing {
                    attempt: 1,
                    kind: "command".into(),
                },
                Step::GateHeadMoved {
                    attempt: 1,
                    head: head.clone(),
                },
                Step::GateMovedWhilePending {
                    attempt: 1,
                    head: head.clone(),
                },
                Step::GateSessionRetried {
                    attempt: 1,
                    k: 2,
                    failures: 1,
                    reason: "the gate session failed".into(),
                },
                Step::GateSessionStuck {
                    attempt: 1,
                    k: 2,
                    verdict: crate::factory::ledger::steps::SessionStuck::Waited,
                },
                Step::GateReadyMarked { attempt: 1 },
                Step::GateCouldNotRun {
                    attempt: 1,
                    k: 2,
                    failures: 1,
                    wait: "3".into(),
                    reason: "its machine is gone".into(),
                },
                Step::GateWaiting {
                    failures: "1".into(),
                },
                Step::GateQueued {
                    attempt: 1,
                    kind: QueuedKind::Council,
                    ms: 1700,
                },
                Step::CiWaiting {
                    attempt: 1,
                    head: head.clone(),
                    generation: 1,
                    ms: 0,
                    base: "main".into(),
                },
                Step::ChecksWaiting {
                    generation: 1,
                    ms: 60000,
                },
                Step::ChecksRereading {
                    attempt: 1,
                    generation: 1,
                    ms: 60000,
                },
                Step::ChecksSpent { ms: 600000 },
                Step::GateResultsCommenting { above: None },
                Step::GateResultsCommenting { above: Some(9) },
                Step::GateResultsPosted,
                Step::GateSessionRequested {
                    attempt: 1,
                    k: 2,
                    head: head.clone(),
                    base: "a".repeat(40),
                    target: "00000000-0000-0000-0000-000000000002".into(),
                    criteria: vec!["It \"works\" fine.".into(), "Second  one".into()],
                },
                Step::GateSessionStarted {
                    k: 2,
                    session: "00000000-0000-0000-0000-0000000006e2".into(),
                },
                Step::GateReceiptNeedsPerson {
                    k: 2,
                    items: vec![
                        NeedsPerson {
                            criterion: "It \"works\" on https://preview.example.com".into(),
                            what: "@alice opens the page".into(),
                        },
                        NeedsPerson {
                            criterion: "Second  one".into(),
                            what: String::new(),
                        },
                    ],
                },
                Step::GateReceiptPassed { k: 2 },
                Step::GateReceiptFailed { k: 2 },
                Step::GateCreated {
                    k: 2,
                    workspace: "00000000-0000-0000-0000-000000000b02".into(),
                },
                Step::GateEnded { k: 2, code: -1 },
                Step::GateUnseen { k: 2 },
                Step::GateArchiving { k: 2 },
                Step::GateArchived { k: 2 },
                Step::GateArchiveWaiting {
                    k: 2,
                    generation: 1,
                    ms: 5000,
                },
                Step::GateArchiveFailed { k: 2 },
                Step::GateEndRefused { k: 2 },
                Step::ReviewDropped { k: 3 },
                Step::GateLeft {
                    k: 2,
                    workspace: "00000000-0000-0000-0000-000000000b02".into(),
                    why: "its machine is gone".into(),
                },
                Step::ReviewRequested {
                    attempt: 1,
                    k: 3,
                    head: head.clone(),
                    target: "00000000-0000-0000-0000-000000000002".into(),
                },
                Step::ReviewSessionRequested {
                    attempt: 1,
                    k: 4,
                    head,
                    target: "00000000-0000-0000-0000-000000000002".into(),
                    workspace: "00000000-0000-0000-0000-000000000b02".into(),
                },
                Step::ReviewSessionStarted { k: 4 },
                Step::ReviewSettlesSent {
                    k: 4,
                    ids: vec!["F2".into(), "F1".into()],
                },
                Step::ReviewSettlesSent { k: 4, ids: vec![] },
                Step::ReviewPrompts {
                    k: 4,
                    part: Part::Shared("Read.\n\nThen answer.\n".into()),
                },
                Step::ReviewPrompts {
                    k: 4,
                    part: Part::Whole { personas: 11 },
                },
                Step::GateSessionBuiltIn { k: 4 },
                Step::ReviewCouldNotRun {
                    attempt: 1,
                    k: 3,
                    failures: 1,
                    wait: "1".into(),
                    reason: "no machine can review now: vps: no review-gate".into(),
                },
                Step::ReviewWaiting {
                    failures: "1".into(),
                },
                Step::ReviewSaved {
                    k: 3,
                    status: "open".into(),
                    round: 2,
                    score: "4".into(),
                    head: "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567".into(),
                    blockers: 1,
                    actions: 2,
                    settled: 3,
                    comment: "https://github.com/o/r/pull/7#issuecomment-99".into(),
                    ids: vec!["F1".into(), "F2".into(), "F3".into()],
                },
                Step::ReviewPassed { k: 4 },
                Step::ReviewCarried {
                    attempt: 2,
                    reviewed: "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567".into(),
                    head: "89abcdef0123456789abcdef0123456789abcdef".into(),
                },
                Step::BuildSessionEnded,
                Step::BuildSessionWaiting {
                    generation: 1,
                    ms: 5000,
                },
                Step::BuildSessionLeft {
                    why: "its machine is gone".into(),
                },
                Step::BuildArchiving,
                Step::BuildArchived,
                Step::BuildArchiveFailed,
                Step::BuildArchiveWaiting {
                    generation: 1,
                    ms: 5000,
                },
                Step::BuildLeft {
                    why: "its machine is gone".into(),
                },
                Step::ReconcileSessionEnded,
                Step::ReconcileEndRefused {
                    workspace: "a1".into(),
                },
                Step::ReconcileArchiving {
                    workspace: "a1".into(),
                },
                Step::ReconcileArchived {
                    workspace: "a1".into(),
                },
                Step::ReconcileLeft {
                    workspace: "a1".into(),
                    why: "its machine is gone".into(),
                },
            ]
        }

        #[test]
        fn every_accepted_form_parses_to_its_variant_and_prints_back_byte_for_byte() {
            for (name, text) in gate_forms::ACCEPTED
                .iter()
                .chain(end_forms::ACCEPTED)
                .chain(round_forms::ACCEPTED)
                .chain(launch_forms::ACCEPTED)
                .chain(send_forms::ACCEPTED)
                .chain(director_forms::ACCEPTED)
                .chain(council_forms::ACCEPTED)
                .chain(merge_forms::ACCEPTED)
            {
                let step = Step::parse(text);
                assert_eq!(variant(&step), *name, "{text:?}");
                assert_eq!(step.to_string(), *text);
                assert_eq!(text.parse::<Step>(), Ok(step));
            }
        }

        #[test]
        fn every_lenient_form_parses_to_its_variant() {
            for (name, text) in gate_forms::LENIENT
                .iter()
                .chain(end_forms::LENIENT)
                .chain(round_forms::LENIENT)
                .chain(launch_forms::LENIENT)
                .chain(send_forms::LENIENT)
                .chain(director_forms::LENIENT)
                .chain(council_forms::LENIENT)
                .chain(merge_forms::LENIENT)
            {
                assert_eq!(variant(&Step::parse(text)), *name, "{text:?}");
            }
        }

        #[test]
        fn every_rejected_form_is_unknown_and_prints_back_whole() {
            for (_, text) in gate_forms::REJECTED
                .iter()
                .chain(end_forms::REJECTED)
                .chain(round_forms::REJECTED)
                .chain(launch_forms::REJECTED)
                .chain(send_forms::REJECTED)
                .chain(director_forms::REJECTED)
                .chain(council_forms::REJECTED)
                .chain(merge_forms::REJECTED)
            {
                let step = Step::parse(text);
                assert_eq!(step, Step::Unknown((*text).to_owned()), "{text:?}");
                assert_eq!(step.to_string(), *text);
            }
        }

        #[test]
        fn unknown_keeps_any_text() {
            for text in ["", " ", "launch-mode x", "gate-creat 2 abc", "\u{1f600} é"] {
                let step = Step::parse(text);
                assert_eq!(step, Step::Unknown(text.to_owned()));
                assert_eq!(step.to_string(), text);
            }
        }

        #[test]
        fn an_example_of_each_variant_prints_back_byte_for_byte_and_parses_to_its_own_variant() {
            let examples = examples();
            let mut named = std::collections::BTreeMap::new();
            for step in &examples {
                let text = step.to_string();
                let parsed = Step::parse(&text);
                assert_eq!(parsed.to_string(), text);
                assert_eq!(parsed, *step, "{text:?}");
                named.insert(variant(step), variant(&parsed));
            }
            assert_eq!(named.len(), 146);
            assert!(!named.contains_key("Unknown"));
            let parsed: std::collections::BTreeSet<&str> = named.values().copied().collect();
            assert_eq!(parsed.len(), named.len());
            for (name, parsed) in &named {
                assert_eq!(name, parsed);
            }
        }

        mod queue_steps {
            use super::super::super::{QueueJoinedBy, QueueResult, QueueSentBack, queue_forms};
            use super::*;

            const HEAD: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";
            const COMMIT: &str = "0a1b2c3d4e5f60718293a4b5c6d7e8f901234567";
            const TREE: &str = "1b2c3d4e5f60718293a4b5c6d7e8f90123456789";
            const ON: &str = "2c3d4e5f60718293a4b5c6d7e8f901234567890a";

            #[test]
            fn each_step_of_the_queue_is_written_as_its_own_words() {
                let head = || HEAD.to_owned();
                let result = |k, result| Step::QueueResult {
                    head: head(),
                    k,
                    result,
                };
                let back = |why| Step::QueueSentBack { head: head(), why };
                let steps = [
                    (
                        Step::QueueJoined {
                            head: head(),
                            by: QueueJoinedBy::Press,
                        },
                        format!("queue-joined {HEAD} press"),
                    ),
                    (
                        Step::QueueJoined {
                            head: head(),
                            by: QueueJoinedBy::Itself,
                        },
                        format!("queue-joined {HEAD} itself"),
                    ),
                    (
                        Step::QueueBuilding { head: head(), k: 2 },
                        format!("queue-building {HEAD} 2"),
                    ),
                    (
                        Step::QueueBuilt {
                            head: head(),
                            k: 2,
                            commit: COMMIT.into(),
                            tree: TREE.into(),
                            on: ON.into(),
                        },
                        format!("queue-built {HEAD} 2 {COMMIT} {TREE} {ON}"),
                    ),
                    (
                        result(2, QueueResult::Passed),
                        format!("queue-result {HEAD} 2 passed"),
                    ),
                    (
                        result(
                            2,
                            QueueResult::Failed {
                                checks: "web tests, rust".into(),
                            },
                        ),
                        format!("queue-result {HEAD} 2 failed web tests, rust"),
                    ),
                    (
                        result(
                            3,
                            QueueResult::NoResult {
                                what: "GitHub did not answer".into(),
                            },
                        ),
                        format!("queue-result {HEAD} 3 no-result GitHub did not answer"),
                    ),
                    (
                        Step::QueueLeft {
                            head: head(),
                            why: "the head moved".into(),
                        },
                        format!("queue-left {HEAD} the head moved"),
                    ),
                    (
                        Step::QueueOrdered {
                            head: head(),
                            gave: vec![14, 12, 13],
                            rule: vec![12, 13, 14],
                            why: "it fixes what 12 needs".into(),
                        },
                        format!("queue-ordered {HEAD} 14,12,13 12,13,14 it fixes what 12 needs"),
                    ),
                    (
                        back(QueueSentBack::Conflict),
                        format!("queue-sent-back {HEAD} conflict"),
                    ),
                    (
                        back(QueueSentBack::Checks {
                            names: "web tests".into(),
                            run: None,
                        }),
                        format!("queue-sent-back {HEAD} checks web tests"),
                    ),
                    (
                        back(QueueSentBack::Checks {
                            names: "web tests, lint".into(),
                            run: Some("https://github.com/o/r/actions/runs/7".into()),
                        }),
                        format!(
                            "queue-sent-back {HEAD} checks https://github.com/o/r/actions/runs/7 web tests, lint"
                        ),
                    ),
                ];
                for (step, text) in steps {
                    assert_eq!(step.to_string(), text);
                    assert_eq!(Step::parse(&text), step);
                }
            }

            #[test]
            fn every_accepted_form_parses_to_its_variant_and_prints_back_byte_for_byte() {
                for (name, text) in queue_forms::ACCEPTED {
                    let step = Step::parse(text);
                    assert_eq!(variant(&step), *name, "{text:?}");
                    assert_eq!(step.to_string(), *text);
                }
            }

            #[test]
            fn every_rejected_form_is_unknown_and_prints_back_whole() {
                for (_, text) in queue_forms::REJECTED {
                    let step = Step::parse(text);
                    assert_eq!(step, Step::Unknown((*text).to_owned()), "{text:?}");
                    assert_eq!(step.to_string(), *text);
                }
            }

            #[test]
            fn a_build_that_has_no_such_step_reads_it_as_unknown_and_keeps_it_whole() {
                for (_, text) in queue_forms::ACCEPTED {
                    let later = text.replacen("queue-", "queue-later-", 1);
                    let step = Step::parse(&later);
                    assert_eq!(step, Step::Unknown(later.clone()));
                    assert_eq!(step.to_string(), later);
                }
            }

            #[test]
            fn an_old_ledger_never_parses_as_a_step_of_the_queue() {
                let old = gate_forms::ACCEPTED
                    .iter()
                    .chain(end_forms::ACCEPTED)
                    .chain(round_forms::ACCEPTED)
                    .chain(launch_forms::ACCEPTED)
                    .chain(send_forms::ACCEPTED)
                    .chain(director_forms::ACCEPTED)
                    .chain(council_forms::ACCEPTED)
                    .chain(merge_forms::ACCEPTED);
                for (name, text) in old {
                    assert_eq!(variant(&Step::parse(text)), *name, "{text:?}");
                    assert!(!queue_forms::NAMES.contains(name), "{text:?}");
                }
            }
        }
    }

    mod round_kind {
        use super::super::RoundKind;
        use crate::factory::ledger::events::CauseStep;

        fn prefixes(kind: RoundKind) -> [&'static str; 9] {
            [
                kind.archiving(),
                kind.archive_asked(),
                kind.machine(),
                kind.machine_given_up(),
                kind.requested(),
                kind.workspace(),
                kind.ending_sessions(),
                kind.sending(),
                kind.resending(),
            ]
        }

        #[test]
        fn a_resume_names_its_own_steps_under_advance() {
            assert_eq!(
                prefixes(RoundKind::Resume),
                [
                    "resume-archiving ",
                    "resume-archive-asked ",
                    "resume-machine ",
                    "resume-machine-given-up ",
                    "resume-requested ",
                    "resume-workspace ",
                    "resume-ending-sessions ",
                    "resume-sending ",
                    "resume-resending ",
                ]
            );
            assert_eq!(RoundKind::Resume.cause_step(), CauseStep::Advance);
        }

        #[test]
        fn a_feedback_round_names_its_own_steps_under_forward() {
            assert_eq!(
                prefixes(RoundKind::Feedback),
                [
                    "feedback-archiving ",
                    "feedback-archive-asked ",
                    "feedback-machine ",
                    "feedback-machine-given-up ",
                    "feedback-requested ",
                    "feedback-workspace ",
                    "feedback-ending-sessions ",
                    "feedback-sending ",
                    "feedback-resending ",
                ]
            );
            assert_eq!(RoundKind::Feedback.cause_step(), CauseStep::Forward);
        }
    }

    mod arbiter {
        use super::super::{Ruled, Ruling, Step};
        use super::super::{end_forms, gate_forms, launch_forms, round_forms, send_forms};

        const HEAD: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";
        const VPS: &str = "00000000-0000-0000-0000-000000000002";
        const URL: &str = "https://github.com/o/r/pull/7#issuecomment-101";

        fn accepted() -> Vec<(String, Step)> {
            vec![
                (
                    format!("ruling-requested 1 {HEAD} {VPS} f1"),
                    Step::RulingRequested {
                        k: 1,
                        head: HEAD.to_owned(),
                        machine: VPS.to_owned(),
                        ids: vec!["f1".to_owned()],
                    },
                ),
                (
                    format!("ruling-requested 2 {HEAD} {VPS} F2,F1,rg-7"),
                    Step::RulingRequested {
                        k: 2,
                        head: HEAD.to_owned(),
                        machine: VPS.to_owned(),
                        ids: vec!["F2".to_owned(), "F1".to_owned(), "rg-7".to_owned()],
                    },
                ),
                (
                    format!(
                        r#"ruling-saved 1 {URL} [{{"id":"f1","ruling":"wrong","reason":"the test covers it"}}]"#
                    ),
                    Step::RulingSaved {
                        k: 1,
                        comment: Some(URL.to_owned()),
                        rulings: vec![Ruling {
                            id: "f1".to_owned(),
                            ruling: Ruled::Wrong,
                            reason: "the test covers it".to_owned(),
                        }],
                    },
                ),
                (
                    r#"ruling-saved 2 - [{"id":"f1","ruling":"stands","reason":"no test pins it"},{"id":"f2","ruling":"unsure","reason":""}]"#
                        .to_owned(),
                    Step::RulingSaved {
                        k: 2,
                        comment: None,
                        rulings: vec![
                            Ruling {
                                id: "f1".to_owned(),
                                ruling: Ruled::Stands,
                                reason: "no test pins it".to_owned(),
                            },
                            Ruling {
                                id: "f2".to_owned(),
                                ruling: Ruled::Unsure,
                                reason: String::new(),
                            },
                        ],
                    },
                ),
                ("ruling-unseen 1".to_owned(), Step::RulingUnseen { k: 1 }),
                ("ruling-started 2".to_owned(), Step::RulingStarted { k: 2 }),
                ("ruling-refused 3".to_owned(), Step::RulingRefused { k: 3 }),
                ("ruling-ended 3".to_owned(), Step::RulingEnded { k: 3 }),
                (
                    "ruling-login 2 foundry-arbiter".to_owned(),
                    Step::RulingLogin {
                        k: 2,
                        login: "foundry-arbiter".to_owned(),
                    },
                ),
                (
                    format!("ruling-base 2 {HEAD}"),
                    Step::RulingBase {
                        k: 2,
                        base: HEAD.to_owned(),
                    },
                ),
                (
                    "ruling-secret-waiting 1".to_owned(),
                    Step::RulingSecretWaiting { k: 1 },
                ),
                (
                    "ruling-secret-held 2".to_owned(),
                    Step::RulingSecretHeld { k: 2 },
                ),
                (
                    "ruling-secret-commenting 4012".to_owned(),
                    Step::RulingSecretCommenting { above: 4012 },
                ),
                (
                    "ruling-secret-commenting 0".to_owned(),
                    Step::RulingSecretCommenting { above: 0 },
                ),
                (
                    "ruling-secret-posted 3".to_owned(),
                    Step::RulingSecretPosted { k: 3 },
                ),
                (
                    format!("ruling-gate-requested 2 3 {HEAD} {VPS} 1"),
                    Step::RulingGateRequested {
                        attempt: 2,
                        k: 3,
                        head: HEAD.to_owned(),
                        target: VPS.to_owned(),
                        from: 1,
                    },
                ),
            ]
        }

        #[test]
        fn each_ruling_step_round_trips_byte_for_byte() {
            for (text, step) in accepted() {
                let parsed = Step::parse(&text);
                assert_eq!(parsed, step, "{text:?}");
                assert_eq!(parsed.to_string(), text);
                assert_eq!(step.to_string(), text);
            }
        }

        #[test]
        fn a_ruling_saved_in_another_key_order_or_spacing_still_parses() {
            let wanted = Step::RulingSaved {
                k: 1,
                comment: None,
                rulings: vec![Ruling {
                    id: "f1".to_owned(),
                    ruling: Ruled::Wrong,
                    reason: "a b".to_owned(),
                }],
            };
            for text in [
                r#"ruling-saved 1 - [{"reason":"a b","ruling":"wrong","id":"f1"}]"#,
                r#"ruling-saved 1 - [ { "id": "f1", "ruling": "wrong", "reason": "a b" } ]"#,
            ] {
                assert_eq!(Step::parse(text), wanted, "{text:?}");
            }
        }

        #[test]
        fn a_malformed_ruling_step_is_unknown_and_prints_back_whole() {
            let rejected = [
                format!("ruling-requested 01 {HEAD} {VPS} f1"),
                format!("ruling-requested 1 nothead {VPS} f1"),
                format!("ruling-requested 1 {HEAD} {VPS}"),
                format!("ruling-requested 1 {HEAD} {VPS} f1,f1"),
                format!("ruling-requested 1 {HEAD} {VPS} f1,"),
                format!("ruling-requested 1 {HEAD}  f1"),
                format!("ruling-requested 1 {HEAD} {VPS} f1 f2"),
                "ruling-requested".to_owned(),
                "ruling-saved 1 - []".to_owned(),
                "ruling-saved 1 -".to_owned(),
                format!("ruling-saved 1 {URL} not json"),
                r#"ruling-saved x - [{"id":"f1","ruling":"wrong","reason":"r"}]"#.to_owned(),
                r#"ruling-saved 1 - [{"id":"f1","ruling":"maybe","reason":"r"}]"#.to_owned(),
                r#"ruling-saved 1 - [{"id":"f1","ruling":"wrong"}]"#.to_owned(),
                r#"ruling-saved 1 - [{"id":"","ruling":"wrong","reason":"r"}]"#.to_owned(),
                r#"ruling-saved 1 - [{"id":"f 1","ruling":"wrong","reason":"r"}]"#.to_owned(),
                r#"ruling-saved 1 - [{"id":"f1,f2","ruling":"wrong","reason":"r"}]"#.to_owned(),
                r#"ruling-saved 1 - [{"id":"f1","ruling":"wrong","reason":"r"},{"id":"f1","ruling":"stands","reason":"s"}]"#.to_owned(),
                r#"ruling-saved 1 - {"id":"f1","ruling":"wrong","reason":"r"}"#.to_owned(),
                "ruling-unseen".to_owned(),
                "ruling-unseen 01".to_owned(),
                "ruling-unseen x".to_owned(),
                "ruling-started".to_owned(),
                "ruling-started 01".to_owned(),
                "ruling-started x".to_owned(),
                "ruling-started 1 2".to_owned(),
                "ruling-refused".to_owned(),
                "ruling-refused 01".to_owned(),
                "ruling-refused x".to_owned(),
                "ruling-refused 1 2".to_owned(),
                "ruling-ended".to_owned(),
                "ruling-ended 01".to_owned(),
                "ruling-ended x".to_owned(),
                "ruling-ended 1 2".to_owned(),
                "ruling-login".to_owned(),
                "ruling-login 1".to_owned(),
                "ruling-login 1 ".to_owned(),
                "ruling-login 01 foundry-arbiter".to_owned(),
                "ruling-login x foundry-arbiter".to_owned(),
                "ruling-login 1 a.b".to_owned(),
                "ruling-login 1 a/b".to_owned(),
                "ruling-login 1 foundry-arbiter x".to_owned(),
                "ruling-secret-waiting".to_owned(),
                "ruling-secret-waiting 01".to_owned(),
                "ruling-secret-waiting x".to_owned(),
                "ruling-secret-waiting 1 2".to_owned(),
                "ruling-secret-held".to_owned(),
                "ruling-secret-held 01".to_owned(),
                "ruling-secret-held x".to_owned(),
                "ruling-secret-held 1 2".to_owned(),
                "ruling-secret-commenting".to_owned(),
                "ruling-secret-commenting 01".to_owned(),
                "ruling-secret-commenting x".to_owned(),
                "ruling-secret-commenting 1 2".to_owned(),
                "ruling-secret-posted".to_owned(),
                "ruling-secret-posted 01".to_owned(),
                "ruling-secret-posted x".to_owned(),
                "ruling-secret-posted 1 2".to_owned(),
                format!("ruling-gate-requested 2 3 {HEAD} {VPS} 2"),
                format!("ruling-gate-requested 2 3 {HEAD} {VPS} 3"),
                format!("ruling-gate-requested 2 3 {HEAD} {VPS} 0"),
                format!("ruling-gate-requested 2 3 {HEAD} {VPS}"),
                format!("ruling-gate-requested 2 3 {HEAD}  1"),
                format!("ruling-gate-requested 2 3 nothead {VPS} 1"),
                format!("ruling-gate-requested 02 3 {HEAD} {VPS} 1"),
                format!("ruling-gate-requested 2 3 {HEAD} {VPS} 1 x"),
            ];
            for text in rejected {
                let parsed = Step::parse(&text);
                assert_eq!(parsed, Step::Unknown(text.clone()), "{text:?}");
                assert_eq!(parsed.to_string(), text);
            }
        }

        mod the_recorded_login {
            use super::super::super::Step;
            use super::{HEAD, VPS};

            #[test]
            fn a_ruling_login_round_trips_byte_for_byte() {
                let text = "ruling-login 1 foundry-arbiter";
                let step = Step::RulingLogin {
                    k: 1,
                    login: "foundry-arbiter".to_owned(),
                };
                assert_eq!(Step::parse(text), step);
                assert_eq!(step.to_string(), text);
            }

            #[test]
            fn a_ruling_login_with_an_underscore_round_trips() {
                let text = "ruling-login 1 a_b";
                let step = Step::RulingLogin {
                    k: 1,
                    login: "a_b".to_owned(),
                };
                assert_eq!(Step::parse(text), step);
                assert_eq!(step.to_string(), text);
            }

            #[test]
            fn a_ruling_login_that_is_a_github_app_round_trips() {
                for login in ["softfac-app[bot]", &format!("{}[bot]", "a".repeat(39))] {
                    let text = format!("ruling-login 1 {login}");
                    let step = Step::RulingLogin {
                        k: 1,
                        login: login.to_owned(),
                    };
                    assert_eq!(Step::parse(&text), step);
                    assert_eq!(step.to_string(), text);
                }
            }

            #[test]
            fn a_ruling_login_that_only_looks_like_a_github_app_is_unknown() {
                let long = format!("ruling-login 1 {}[bot]", "a".repeat(40));
                for text in [
                    "ruling-login 1 [bot]",
                    "ruling-login 1 not.a.login[bot]",
                    "ruling-login 1 softfac-app[bot][bot]",
                    "ruling-login 1 softfac-app[bot] x",
                    "ruling-login 1 softfac-app [bot]",
                    "ruling-login 1 softfac-app[BOT]",
                    "ruling-login 1 softfac-app[bot",
                    "ruling-login 1 softfac-app[other]",
                    long.as_str(),
                ] {
                    let parsed = Step::parse(text);
                    assert_eq!(parsed, Step::Unknown(text.to_owned()), "{text:?}");
                    assert_eq!(parsed.to_string(), text);
                }
            }

            #[test]
            fn a_ruling_requested_line_keeps_its_four_parts() {
                let text = format!("ruling-requested 1 {HEAD} {VPS} f1,F2");
                let step = Step::RulingRequested {
                    k: 1,
                    head: HEAD.to_owned(),
                    machine: VPS.to_owned(),
                    ids: vec!["f1".to_owned(), "F2".to_owned()],
                };
                assert_eq!(Step::parse(&text), step);
                assert_eq!(step.to_string(), text);
            }

            #[test]
            fn a_ruling_login_whose_login_is_no_login_is_unknown() {
                for text in [
                    "ruling-login 1 ",
                    "ruling-login 1 not.a.login",
                    "ruling-login 1 a/b",
                    "ruling-login 1 foundry-arbiter x",
                ] {
                    let parsed = Step::parse(text);
                    assert_eq!(parsed, Step::Unknown(text.to_owned()), "{text:?}");
                    assert_eq!(parsed.to_string(), text);
                }
            }

            #[test]
            fn a_five_part_ruling_requested_line_is_unknown() {
                let text = format!("ruling-requested 1 {HEAD} {VPS} f1 foundry-arbiter");
                let parsed = Step::parse(&text);
                assert_eq!(parsed, Step::Unknown(text.clone()));
                assert_eq!(parsed.to_string(), text);
            }
        }

        mod the_recorded_base {
            use super::super::super::Step;
            use super::{HEAD, VPS};

            const BASE: &str = "0a1b2c3d4e5f60718293a4b5c6d7e8f901234567";

            #[test]
            fn a_ruling_base_round_trips_byte_for_byte() {
                let text = format!("ruling-base 2 {BASE}");
                let step = Step::RulingBase {
                    k: 2,
                    base: BASE.to_owned(),
                };
                assert_eq!(Step::parse(&text), step);
                assert_eq!(step.to_string(), text);
            }

            #[test]
            fn a_ruling_base_read_back_parses_to_the_step_written() {
                let step = Step::RulingBase {
                    k: 7,
                    base: "f".repeat(64),
                };
                let written = step.to_string();
                assert_eq!(Step::parse(&written), step);
                assert_eq!(Step::parse(&written).to_string(), written);
            }

            #[test]
            fn a_malformed_ruling_base_is_unknown_and_prints_back_whole() {
                for text in [
                    "ruling-base".to_owned(),
                    "ruling-base 1".to_owned(),
                    "ruling-base 1 ".to_owned(),
                    format!("ruling-base 01 {BASE}"),
                    format!("ruling-base x {BASE}"),
                    "ruling-base 1 nothead".to_owned(),
                    format!("ruling-base 1 {}", &BASE[..39]),
                    format!("ruling-base 1 {BASE} x"),
                    format!("ruling-base 1  {BASE}"),
                ] {
                    let parsed = Step::parse(&text);
                    assert_eq!(parsed, Step::Unknown(text.clone()), "{text:?}");
                    assert_eq!(parsed.to_string(), text);
                }
            }

            #[test]
            fn a_ruling_requested_line_with_no_base_still_parses_as_it_did() {
                let text = format!("ruling-requested 3 {HEAD} {VPS} f1");
                let step = Step::RulingRequested {
                    k: 3,
                    head: HEAD.to_owned(),
                    machine: VPS.to_owned(),
                    ids: vec!["f1".to_owned()],
                };
                assert_eq!(Step::parse(&text), step);
                assert_eq!(step.to_string(), text);
            }
        }

        #[test]
        fn no_ruling_step_holds_the_arbiters_token() {
            for (text, step) in accepted() {
                assert!(!text.to_lowercase().contains("token"), "{text:?}");
                match step {
                    Step::RulingRequested {
                        k: _,
                        head: _,
                        machine: _,
                        ids: _,
                    }
                    | Step::RulingUnseen { k: _ }
                    | Step::RulingStarted { k: _ }
                    | Step::RulingRefused { k: _ }
                    | Step::RulingEnded { k: _ }
                    | Step::RulingLogin { k: _, login: _ }
                    | Step::RulingBase { k: _, base: _ }
                    | Step::RulingSecretWaiting { k: _ }
                    | Step::RulingSecretHeld { k: _ }
                    | Step::RulingSecretCommenting { above: _ }
                    | Step::RulingSecretPosted { k: _ }
                    | Step::RulingGateRequested {
                        attempt: _,
                        k: _,
                        head: _,
                        target: _,
                        from: _,
                    } => {}
                    Step::RulingSaved {
                        k: _,
                        comment: _,
                        rulings,
                    } => {
                        for Ruling {
                            id: _,
                            ruling: _,
                            reason: _,
                        } in rulings
                        {}
                    }
                    other => panic!("{other:?}"),
                }
            }
            let carried =
                r#"ruling-saved 1 - [{"id":"f1","ruling":"wrong","reason":"r","token":"ghs_x"}]"#;
            assert_eq!(Step::parse(carried), Step::Unknown(carried.to_owned()));
        }

        #[test]
        fn an_old_ledger_still_parses_as_it_did() {
            let old = gate_forms::ACCEPTED
                .iter()
                .chain(end_forms::ACCEPTED)
                .chain(round_forms::ACCEPTED)
                .chain(launch_forms::ACCEPTED)
                .chain(send_forms::ACCEPTED);
            for (_, text) in old {
                let parsed = Step::parse(text);
                assert!(
                    !matches!(
                        parsed,
                        Step::RulingRequested { .. }
                            | Step::RulingSaved { .. }
                            | Step::RulingUnseen { .. }
                            | Step::RulingStarted { .. }
                            | Step::RulingRefused { .. }
                            | Step::RulingEnded { .. }
                            | Step::RulingLogin { .. }
                            | Step::RulingBase { .. }
                            | Step::RulingSecretWaiting { .. }
                            | Step::RulingSecretHeld { .. }
                            | Step::RulingSecretCommenting { .. }
                            | Step::RulingSecretPosted { .. }
                            | Step::RulingGateRequested { .. }
                            | Step::Unknown(_)
                    ),
                    "{text:?}"
                );
                assert_eq!(parsed.to_string(), *text);
            }
            let review = format!("review-requested 1 3 {HEAD} {VPS}");
            assert!(matches!(
                Step::parse(&review),
                Step::ReviewRequested { k: 3, .. }
            ));
            assert_eq!(Step::parse("gate-unseen 1"), Step::GateUnseen { k: 1 });
        }
    }

    mod council {
        use super::super::super::OUTPUT_LIMIT;
        use super::super::{
            CouncilEnd, CouncilKind, CouncilSeatEnd, CouncilSettle, CouncilSite, Step,
        };
        use super::super::{
            director_forms, end_forms, gate_forms, launch_forms, round_forms, send_forms,
        };
        use crate::factory::council::{Risk, Win};
        use foundry_proto::settings::CouncilLens;

        const HEAD: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";
        const BASE: &str = "0a1b2c3d4e5f60718293a4b5c6d7e8f901234567";

        fn accepted() -> Vec<(String, Step)> {
            vec![
                (
                    format!(
                        r#"council-finding 7 review c1 {HEAD} {{"site":{{"path":"src/a b.rs","line":12}},"text":"the | split is lost"}}"#
                    ),
                    Step::CouncilFinding {
                        pr: 7,
                        kind: CouncilKind::Review,
                        id: "c1".to_owned(),
                        head: HEAD.to_owned(),
                        site: Some(CouncilSite {
                            path: "src/a b.rs".to_owned(),
                            line: 12,
                        }),
                        text: "the | split is lost".to_owned(),
                    },
                ),
                (
                    format!(
                        r#"council-finding 12 shadow c30 {HEAD} {{"site":null,"text":"no test pins the retry"}}"#
                    ),
                    Step::CouncilFinding {
                        pr: 12,
                        kind: CouncilKind::Shadow,
                        id: "c30".to_owned(),
                        head: HEAD.to_owned(),
                        site: None,
                        text: "no test pins the retry".to_owned(),
                    },
                ),
                (
                    format!(
                        r#"council-saved 7 review 1 {HEAD} {BASE} {{"clean":false,"open":["c1","c2"],"closed":[],"settled":[]}}"#
                    ),
                    Step::CouncilSaved {
                        pr: 7,
                        kind: CouncilKind::Review,
                        review: 1,
                        head: HEAD.to_owned(),
                        base: BASE.to_owned(),
                        clean: false,
                        open: vec!["c1".to_owned(), "c2".to_owned()],
                        closed: Vec::new(),
                        settled: Vec::new(),
                    },
                ),
                (
                    format!(
                        r#"council-saved 7 shadow 3 {HEAD} {BASE} {{"clean":true,"open":[],"closed":["c1"],"settled":[{{"id":"c2","login":"octo-cat","reason":"out of scope: a later issue"}}]}}"#
                    ),
                    Step::CouncilSaved {
                        pr: 7,
                        kind: CouncilKind::Shadow,
                        review: 3,
                        head: HEAD.to_owned(),
                        base: BASE.to_owned(),
                        clean: true,
                        open: Vec::new(),
                        closed: vec!["c1".to_owned()],
                        settled: vec![CouncilSettle {
                            id: "c2".to_owned(),
                            login: "octo-cat".to_owned(),
                            reason: "out of scope: a later issue".to_owned(),
                        }],
                    },
                ),
            ]
        }

        #[test]
        fn each_council_step_round_trips_byte_for_byte() {
            for (text, step) in accepted() {
                let parsed = Step::parse(&text);
                assert_eq!(parsed, step, "{text:?}");
                assert_eq!(parsed.to_string(), text);
                assert_eq!(step.to_string(), text);
            }
        }

        mod added_lens {
            use super::*;

            const LENS: &str = "6f1c2d3e-4a5b-4071-8293-a4b5c6d7e8f9";

            fn asks(id: &str, question: &str) -> String {
                format!(
                    r#"council-seats review 2 [{{"lens":"{LENS}","model":"opus","effort":"high","account":"org/seat@example.com","added":{{"id":"{id}","name":"Security","question":"{question}"}}}}]"#
                )
            }

            #[test]
            fn a_seats_added_lens_keeps_its_id_name_and_question_and_its_account() {
                let text = asks(LENS, "Can a stranger reach this?");
                let step = Step::parse(&text);
                let Step::CouncilSeats { seats, .. } = &step else {
                    panic!("{step:?}");
                };
                let added = seats[0].added.as_ref().unwrap();
                assert_eq!(added.name, "Security");
                assert_eq!(added.question, "Can a stranger reach this?");
                assert!(seats[0].account.is_some());
                assert_eq!(step.to_string(), text);
            }

            #[test]
            fn an_added_lens_with_no_question_or_another_lenss_is_not_a_step() {
                for text in [
                    asks(LENS, ""),
                    asks("7f1c2d3e-4a5b-4071-8293-a4b5c6d7e8f9", "Can it?"),
                ] {
                    assert_eq!(Step::parse(&text), Step::Unknown(text.clone()));
                }
            }
        }

        mod settle_from_foundry {
            use super::*;

            fn saved_by(login: &str) -> Step {
                Step::CouncilSaved {
                    pr: 7,
                    kind: CouncilKind::Review,
                    review: 2,
                    head: HEAD.to_owned(),
                    base: BASE.to_owned(),
                    clean: true,
                    open: Vec::new(),
                    closed: Vec::new(),
                    settled: vec![CouncilSettle {
                        id: "c1".to_owned(),
                        login: login.to_owned(),
                        reason: "out of scope".to_owned(),
                    }],
                }
            }

            #[test]
            fn a_finding_settled_from_foundry_round_trips_in_a_saved_step() {
                let step = saved_by("person@foundry");
                assert_eq!(Step::parse(&step.to_string()), step);
            }

            #[test]
            fn no_other_text_that_is_no_login_is_read_as_one() {
                for login in ["person@foundr", "Person@Foundry", "x@foundry", "@", ""] {
                    let text = saved_by(login).to_string();
                    assert_eq!(Step::parse(&text), Step::Unknown(text.clone()), "{login:?}");
                }
            }
        }

        #[test]
        fn a_council_step_in_another_key_order_or_spacing_still_parses() {
            let finding = format!(
                r#"council-finding 7 review c1 {HEAD} {{ "text": "t", "site": {{ "line": 3, "path": "a.rs" }} }}"#
            );
            assert_eq!(
                Step::parse(&finding),
                Step::CouncilFinding {
                    pr: 7,
                    kind: CouncilKind::Review,
                    id: "c1".to_owned(),
                    head: HEAD.to_owned(),
                    site: Some(CouncilSite {
                        path: "a.rs".to_owned(),
                        line: 3,
                    }),
                    text: "t".to_owned(),
                }
            );
            let saved = format!(
                r#"council-saved 7 review 2 {HEAD} {BASE} {{"settled":[],"closed":["c1"],"open":[],"clean":false}}"#
            );
            assert!(matches!(
                Step::parse(&saved),
                Step::CouncilSaved { review: 2, .. }
            ));
        }

        #[test]
        fn a_malformed_council_step_is_unknown_and_prints_back_whole() {
            let site = r#"{"site":null,"text":"t"}"#;
            let saved = r#"{"clean":false,"open":["c1"],"closed":[],"settled":[]}"#;
            let rejected = [
                format!("council-finding 07 review c1 {HEAD} {site}"),
                format!("council-finding 0 review c1 {HEAD} {site}"),
                format!("council-finding x review c1 {HEAD} {site}"),
                format!("council-finding 7 REVIEW c1 {HEAD} {site}"),
                format!("council-finding 7 gate c1 {HEAD} {site}"),
                format!("council-finding 7 review f1 {HEAD} {site}"),
                format!("council-finding 7 review c0 {HEAD} {site}"),
                format!("council-finding 7 review c01 {HEAD} {site}"),
                format!("council-finding 7 review c {HEAD} {site}"),
                format!("council-finding 7 review C1 {HEAD} {site}"),
                format!("council-finding 7 review c1 nothead {site}"),
                format!("council-finding 7 review c1 {HEAD}"),
                format!("council-finding 7 review c1 {HEAD} not json"),
                format!(r#"council-finding 7 review c1 {HEAD} {{"site":null,"text":""}}"#),
                format!(r#"council-finding 7 review c1 {HEAD} {{"site":null}}"#),
                format!(
                    r#"council-finding 7 review c1 {HEAD} {{"site":{{"path":"a.rs","line":0}},"text":"t"}}"#
                ),
                format!(
                    r#"council-finding 7 review c1 {HEAD} {{"site":{{"path":"","line":1}},"text":"t"}}"#
                ),
                format!(
                    r#"council-finding 7 review c1 {HEAD} {{"site":{{"path":"a.rs"}},"text":"t"}}"#
                ),
                format!(
                    r#"council-finding 7 review c1 {HEAD} {{"site":null,"text":"t","token":"ghs_x"}}"#
                ),
                "council-finding".to_owned(),
                format!("council-saved 07 review 1 {HEAD} {BASE} {saved}"),
                format!("council-saved 0 review 1 {HEAD} {BASE} {saved}"),
                format!("council-saved 7 Shadow 1 {HEAD} {BASE} {saved}"),
                format!("council-saved 7 review 0 {HEAD} {BASE} {saved}"),
                format!("council-saved 7 review 01 {HEAD} {BASE} {saved}"),
                format!("council-saved 7 review 1 nothead {BASE} {saved}"),
                format!("council-saved 7 review 1 {HEAD} notbase {saved}"),
                format!("council-saved 7 review 1 {HEAD} {BASE}"),
                format!("council-saved 7 review 1 {HEAD} {BASE} []"),
                format!(
                    r#"council-saved 7 review 1 {HEAD} {BASE} {{"open":[],"closed":[],"settled":[]}}"#
                ),
                format!(
                    r#"council-saved 7 review 1 {HEAD} {BASE} {{"clean":false,"open":["c1","c1"],"closed":[],"settled":[]}}"#
                ),
                format!(
                    r#"council-saved 7 review 1 {HEAD} {BASE} {{"clean":false,"open":["c1"],"closed":["c1"],"settled":[]}}"#
                ),
                format!(
                    r#"council-saved 7 review 1 {HEAD} {BASE} {{"clean":false,"open":["f1"],"closed":[],"settled":[]}}"#
                ),
                format!(
                    r#"council-saved 7 review 1 {HEAD} {BASE} {{"clean":false,"open":[],"closed":["c2"],"settled":[{{"id":"c2","login":"octocat","reason":"r"}}]}}"#
                ),
                format!(
                    r#"council-saved 7 review 1 {HEAD} {BASE} {{"clean":false,"open":[],"closed":[],"settled":[{{"id":"c2","login":"not a login","reason":"r"}}]}}"#
                ),
                format!(
                    r#"council-saved 7 review 1 {HEAD} {BASE} {{"clean":false,"open":[],"closed":[],"settled":[{{"id":"c2","login":"octocat","reason":""}}]}}"#
                ),
                format!(
                    r#"council-saved 7 review 1 {HEAD} {BASE} {{"clean":false,"open":[],"closed":[],"settled":[{{"id":"c2","login":"octocat"}}]}}"#
                ),
                format!(
                    r#"council-saved 7 review 1 {HEAD} {BASE} {{"clean":false,"open":[],"closed":[],"settled":[],"token":"ghs_x"}}"#
                ),
                "council-saved".to_owned(),
            ];
            for text in rejected {
                let parsed = Step::parse(&text);
                assert_eq!(parsed, Step::Unknown(text.clone()), "{text:?}");
                assert_eq!(parsed.to_string(), text);
            }
        }

        fn ended(facts: usize) -> CouncilEnd {
            CouncilEnd {
                seats: vec![CouncilSeatEnd {
                    lens: CouncilLens::Intent,
                    model: "opus".to_owned(),
                    effort: "high".to_owned(),
                    ready: true,
                    win: Some(Win::High),
                    risk: Some(Risk::Low),
                }],
                clean: true,
                diff_facts: Some("ab".repeat(facts)),
                diff_facts_failed: String::new(),
            }
        }

        #[test]
        fn facts_that_fit_the_ledgers_cut_are_kept_and_one_byte_more_leaves_them_out() {
            let bare = Step::council_ended(3, ended(0)).to_string().len();
            let room = (OUTPUT_LIMIT - bare) / 2;
            let kept = Step::council_ended(3, ended(room));
            assert!(OUTPUT_LIMIT - kept.to_string().len() < 2);
            assert_eq!(
                kept,
                Step::CouncilEnded {
                    k: 3,
                    end: ended(room)
                }
            );
            assert_eq!(Step::parse(&kept.to_string()), kept);
            let cut = Step::council_ended(3, ended(room + 1));
            assert_eq!(
                cut,
                Step::CouncilEnded {
                    k: 3,
                    end: CouncilEnd {
                        diff_facts: None,
                        diff_facts_failed: "the diff's facts were too large to keep".to_owned(),
                        ..ended(0)
                    },
                }
            );
            assert_eq!(Step::parse(&cut.to_string()), cut);
        }

        mod multi_provider_seats {
            use super::*;

            fn seat(model: &str, effort: &str) -> Step {
                let mut end = ended(0);
                end.seats[0].model = model.to_owned();
                end.seats[0].effort = effort.to_owned();
                Step::CouncilEnded { k: 3, end }
            }

            #[test]
            fn a_seat_whose_model_carries_its_effort_is_recorded_and_read_back() {
                let Step::CouncilEnded { k, end } = seat("gemini-3.6-pro", "") else {
                    unreachable!()
                };
                let step = Step::council_ended(k, end.clone());
                assert_eq!(step, Step::CouncilEnded { k, end });
                assert_eq!(Step::parse(&step.to_string()), step);
            }

            #[test]
            fn a_seat_with_no_model_is_still_refused() {
                let text = seat("", "high").to_string();
                assert_eq!(Step::parse(&text), Step::Unknown(text));
            }
        }

        #[test]
        fn an_old_ledger_never_parses_as_a_council_or_merge_step() {
            let old = gate_forms::ACCEPTED
                .iter()
                .chain(end_forms::ACCEPTED)
                .chain(round_forms::ACCEPTED)
                .chain(launch_forms::ACCEPTED)
                .chain(send_forms::ACCEPTED)
                .chain(director_forms::ACCEPTED);
            for (_, text) in old {
                let parsed = Step::parse(text);
                assert!(
                    !matches!(
                        parsed,
                        Step::CouncilFinding { .. }
                            | Step::CouncilSaved { .. }
                            | Step::CouncilRequested { .. }
                            | Step::CouncilSeats { .. }
                            | Step::CouncilMissing { .. }
                            | Step::CouncilBase { .. }
                            | Step::CouncilStarted { .. }
                            | Step::CouncilEnded { .. }
                            | Step::CouncilPosted { .. }
                            | Step::CouncilShadowAsked { .. }
                            | Step::CouncilShadowChosen { .. }
                            | Step::CouncilShadowStarted { .. }
                            | Step::CouncilShadowWhy { .. }
                            | Step::GateSessionReviewer { .. }
                            | Step::CouncilShadow { .. }
                            | Step::MergeWaiting { .. }
                            | Step::MergeUnknown { .. }
                            | Step::MergeHeld { .. }
                            | Step::MergeSent { .. }
                            | Step::MergeRecorded { .. }
                            | Step::MergeCommented { .. }
                            | Step::Unknown(_)
                    ),
                    "{text:?}"
                );
                assert_eq!(parsed.to_string(), *text);
            }
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod carried_reviews {
    use super::*;

    const REVIEWED: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";
    const RESOLVED: &str = "89abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn the_round_and_the_carried_review_are_read_and_print_back() {
        for text in [
            format!("resolve-conflicts-from 1 {REVIEWED} {RESOLVED}"),
            format!("review-carried 2 {REVIEWED} {RESOLVED}"),
        ] {
            let step = Step::parse(&text);
            assert!(!matches!(step, Step::Unknown(_)), "{text}");
            assert_eq!(step.to_string(), text);
        }
    }

    #[test]
    fn one_that_is_cut_or_names_no_whole_commit_is_not_read() {
        for name in ["resolve-conflicts-from", "review-carried"] {
            for rest in [
                String::new(),
                format!(" 1 {REVIEWED}"),
                format!(" 01 {REVIEWED} {RESOLVED}"),
                format!(" 1 {REVIEWED} {}", &RESOLVED[..7]),
                format!(" 1 {} {RESOLVED}", &REVIEWED[..7]),
                format!(" 1 {REVIEWED} {RESOLVED} more"),
            ] {
                let text = format!("{name}{rest}");
                assert_eq!(Step::parse(&text), Step::Unknown(text.clone()));
            }
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod retired_review_facts {
    use super::*;

    #[test]
    fn a_line_an_older_ledger_holds_is_kept_as_it_was_written() {
        for diff in [
            r#"{"diff_facts":"3a00"}"#,
            r#"{"diff_facts":null,"diff_facts_failed":"the copy is shallow"}"#,
        ] {
            let line = format!("review-facts 3 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 {diff}");
            let step = Step::parse(&line);
            assert_eq!(step, Step::Unknown(line.clone()));
            assert_eq!(step.to_string(), line);
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
pub(crate) mod gate_forms {
    pub(crate) const ACCEPTED: &[(&str, &str)] = &[
        (
            "GateRequested",
            "gate-requested 1 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 00000000-0000-0000-0000-000000000002",
        ),
        (
            "GateRequested",
            "gate-requested 1 2 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 00000000-0000-0000-0000-000000000003",
        ),
        (
            "GateRequested",
            "gate-requested 2 2 89abcdef0123456789abcdef0123456789abcdef aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa vims",
        ),
        (
            "GateRequested",
            "gate-requested 1 1 0123456789abcdef0123456789abcdef01234567 0123456789abcdef0123456789abcdef01234567 00000000-0000-0000-0000-000000000002",
        ),
        (
            "GateRequested",
            "gate-requested 2 3 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 00000000-0000-0000-0000-000000000002",
        ),
        (
            "GateRequested",
            "gate-requested 1 5 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 00000000-0000-0000-0000-000000000002",
        ),
        (
            "GateRequested",
            "gate-requested 3 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa vims",
        ),
        (
            "GateRequested",
            "gate-requested 1 2 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 6321ff09-b303-4af7-8813-1bad1aa02f83",
        ),
        (
            "GateRequested",
            "gate-requested 1 1   00000000-0000-0000-0000-000000000002",
        ),
        (
            "GateRequested",
            "gate-requested 1 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa ",
        ),
        ("GateSending", "gate-sending 1 1"),
        ("GateSending", "gate-sending 1 2"),
        ("GateSending", "gate-sending 2 1"),
        ("GateSending", "gate-sending 0 0"),
        (
            "GatePassed",
            "gate-passed 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 2",
        ),
        (
            "GatePassed",
            "gate-passed 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1",
        ),
        (
            "GatePassed",
            "gate-passed 0123456789abcdef0123456789abcdef01234567 1",
        ),
        (
            "GatePassed",
            "gate-passed 0123456789ABCDEF0123456789abcdef01234567 2",
        ),
        (
            "GatePassed",
            "gate-passed bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb 1",
        ),
        (
            "GatePassed",
            "gate-passed 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 12",
        ),
        ("GateFailing", "gate-failing 1 command"),
        ("GateFailing", "gate-failing 1 checks"),
        ("GateFailing", "gate-failing 2 command"),
        ("GateFailing", "gate-failing 1 "),
        ("GateFailing", "gate-failing 1 two words"),
        (
            "GateHeadMoved",
            "gate-head-moved 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        (
            "GateHeadMoved",
            "gate-head-moved 1 89abcdef0123456789abcdef0123456789abcdef",
        ),
        (
            "GateHeadMoved",
            "gate-head-moved 2 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        ("GateHeadMoved", "gate-head-moved 1 "),
        (
            "GateMovedWhilePending",
            "gate-moved-while-pending 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        ("GateMovedWhilePending", "gate-moved-while-pending 2 "),
        (
            "GateSessionRetried",
            "gate-session-retried 1 2 1 the gate session failed",
        ),
        (
            "GateSessionRetried",
            "gate-session-retried 2 1 4 the gate session wrote no receipt",
        ),
        (
            "GateSessionStuck",
            "gate-session-stuck 1 2 gate-session-waited",
        ),
        (
            "GateSessionStuck",
            "gate-session-stuck 2 1 gate-session-wrote",
        ),
        ("GateReadyMarked", "gate-ready-marked 1"),
        ("GateReadyMarked", "gate-ready-marked 2"),
        ("GateCouldNotRun", "gate-could-not-run 1 1 5 - disk full"),
        ("GateCouldNotRun", "gate-could-not-run 1 0 1 1 earlier"),
        (
            "GateCouldNotRun",
            "gate-could-not-run 1 1 1 1 the gate was cut off",
        ),
        (
            "GateCouldNotRun",
            "gate-could-not-run 1 5 5 - the gate was cut off",
        ),
        (
            "GateCouldNotRun",
            "gate-could-not-run 2 3 2 1 its machine is gone",
        ),
        (
            "GateCouldNotRun",
            "gate-could-not-run 1 2 1 3 the gate workspace's setup failed",
        ),
        ("GateCouldNotRun", "gate-could-not-run 1 1 1 1 "),
        ("GateWaiting", "gate-waiting 1"),
        ("GateWaiting", "gate-waiting 2"),
        ("GateWaiting", "gate-waiting 3"),
        ("GateWaiting", "gate-waiting "),
        ("GateWaiting", "gate-waiting 1 2"),
        ("GateQueued", "gate-queued 1 gate 1700000000000"),
        ("GateQueued", "gate-queued 2 review 0"),
        ("GateQueued", "gate-queued 2 council 5"),
        (
            "CiWaiting",
            "ci-waiting 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 0 main",
        ),
        (
            "CiWaiting",
            "ci-waiting 3 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 2 600000 main",
        ),
        (
            "CiWaiting",
            "ci-waiting 1 0123456789abcdef0123456789abcdef01234567 1 0 release/x",
        ),
        (
            "CiWaiting",
            "ci-waiting 2 0123456789ABCDEF0123456789abcdef01234567 7 123 main",
        ),
        (
            "CiWaiting",
            "ci-waiting 1 bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb 1 0 main",
        ),
        ("ChecksWaiting", "checks-waiting 1 0"),
        ("ChecksWaiting", "checks-waiting 1 600000"),
        ("ChecksWaiting", "checks-waiting 1 300000"),
        ("ChecksWaiting", "checks-waiting 2 123"),
        ("ChecksRereading", "checks-rereading 1 1 0"),
        ("ChecksRereading", "checks-rereading 2 7 1800000"),
        ("ChecksSpent", "checks-spent 0"),
        ("ChecksSpent", "checks-spent 600000"),
        ("GateResultsCommenting", "gate-results-commenting"),
        ("GateResultsCommenting", "gate-results-commenting 9"),
        ("GateResultsCommenting", "gate-results-commenting 12"),
        ("GateResultsCommenting", "gate-results-commenting 0"),
        (
            "GateResultsCommenting",
            "gate-results-commenting 7340045757",
        ),
        ("GateResultsPosted", "gate-results-posted"),
        (
            "ReviewRequested",
            "review-requested 1 3 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 00000000-0000-0000-0000-000000000002",
        ),
        (
            "ReviewSessionRequested",
            "review-session-requested 1 4 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 00000000-0000-0000-0000-000000000002 00000000-0000-0000-0000-000000000b02",
        ),
        ("ReviewSessionStarted", "review-session-started 4"),
        ("ReviewSettlesSent", "review-settles-sent 4"),
        ("ReviewSettlesSent", "review-settles-sent 4 F1"),
        ("ReviewSettlesSent", "review-settles-sent 4 F2,F1"),
        (
            "ReviewPrompts",
            "review-prompts 4 persona {\"id\":\"security\",\"name\":\"Security\",\"on\":true}\nLook.\n\nTwice.\n",
        ),
        ("ReviewPrompts", "review-prompts 4 shared\nRead.\n"),
        ("ReviewPrompts", "review-prompts 4 checker\n"),
        ("ReviewPrompts", "review-prompts 4 whole 11"),
        ("GateSessionBuiltIn", "gate-session-built-in 4"),
        (
            "ReviewCouldNotRun",
            "review-could-not-run 1 3 2 2 no machine can review now: vps: no review-gate",
        ),
        (
            "ReviewCouldNotRun",
            "review-could-not-run 1 3 5 - the review's workspace is not in the fleet",
        ),
        ("ReviewWaiting", "review-waiting 1"),
        (
            "ReviewSaved",
            "review-saved 3 open 2 4 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 2 3 https://github.com/o/r/pull/7#issuecomment-99",
        ),
        (
            "ReviewSaved",
            "review-saved 4 done 3 5 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 0 0 0 https://github.com/o/r/pull/7#issuecomment-100",
        ),
        (
            "ReviewSaved",
            "review-saved 3 open 2 4 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 2 3 https://github.com/o/r/pull/7#issuecomment-99 F2,F1,rg-7",
        ),
        (
            "ReviewSaved",
            "review-saved 3 open 2 4 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 0 1 0 https://github.com/o/r/pull/7#issuecomment-99 F1",
        ),
        ("ReviewPassed", "review-passed 4"),
        (
            "ReviewCarried",
            "review-carried 2 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 89abcdef0123456789abcdef0123456789abcdef",
        ),
    ];

    pub(crate) const LENIENT: &[(&str, &str)] = &[
        (
            "GateRequested",
            "gate-requested 01 +1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 00000000-0000-0000-0000-000000000002",
        ),
        (
            "GateRequested",
            "gate-requested 1 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 00000000-0000-0000-0000-000000000002 extra",
        ),
        ("GateFailing", "gate-failing 01 command"),
        ("GateFailing", "gate-failing +1 command"),
        ("GateHeadMoved", "gate-head-moved 1"),
        (
            "GateHeadMoved",
            "gate-head-moved 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 extra",
        ),
        (
            "GateHeadMoved",
            "gate-head-moved 01 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        (
            "GateHeadMoved",
            "gate-head-moved +1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        ("GateMovedWhilePending", "gate-moved-while-pending 1"),
        (
            "GateMovedWhilePending",
            "gate-moved-while-pending 01 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        (
            "GateMovedWhilePending",
            "gate-moved-while-pending 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 extra",
        ),
        ("GateSessionRetried", "gate-session-retried 01 1 1 r"),
        ("GateSessionRetried", "gate-session-retried 1 +1 1 r"),
        (
            "GateSessionStuck",
            "gate-session-stuck 01 +1 gate-session-waited",
        ),
        ("GateReadyMarked", "gate-ready-marked +1"),
        ("GateReadyMarked", "gate-ready-marked 01"),
        ("GateCouldNotRun", "gate-could-not-run 01 +1 1 - r"),
        ("ChecksWaiting", "checks-waiting 01 +2"),
        ("GateResultsCommenting", "gate-results-commenting +9"),
        ("GateResultsCommenting", "gate-results-commenting 09"),
    ];

    pub(crate) const REJECTED: &[(&str, &str)] = &[
        (
            "ReviewRequested",
            "review-requested 1 3 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        (
            "ReviewRequested",
            "review-requested 1 3 nothex 00000000-0000-0000-0000-000000000002",
        ),
        (
            "ReviewRequested",
            "review-requested 01 3 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 vps",
        ),
        (
            "ReviewSessionRequested",
            "review-session-requested 1 4 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 vps",
        ),
        (
            "ReviewSessionRequested",
            "review-session-requested 1 4 nothex vps ws",
        ),
        (
            "ReviewSessionRequested",
            "review-session-requested 01 4 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 vps ws",
        ),
        ("ReviewSessionStarted", "review-session-started"),
        ("ReviewSessionStarted", "review-session-started 04"),
        ("ReviewSessionStarted", "review-session-started 4 extra"),
        ("ReviewSettlesSent", "review-settles-sent"),
        ("ReviewSettlesSent", "review-settles-sent 4 "),
        ("ReviewSettlesSent", "review-settles-sent 04"),
        ("ReviewSettlesSent", "review-settles-sent 04 F1"),
        ("ReviewSettlesSent", "review-settles-sent 4 F1,F1"),
        ("ReviewSettlesSent", "review-settles-sent 4 F1 F2"),
        ("ReviewPrompts", "review-prompts 4"),
        ("ReviewPrompts", "review-prompts 04 shared\nRead."),
        ("ReviewPrompts", "review-prompts 4 shared"),
        ("ReviewPrompts", "review-prompts 4 whole"),
        ("ReviewPrompts", "review-prompts 4 whole 011"),
        ("ReviewPrompts", "review-prompts 4 persona {}\nLook."),
        ("ReviewPrompts", "review-prompts 4 rules\nRead."),
        ("GateSessionBuiltIn", "gate-session-built-in"),
        ("GateSessionBuiltIn", "gate-session-built-in 04"),
        ("GateSessionBuiltIn", "gate-session-built-in 4 more"),
        ("ReviewCouldNotRun", "review-could-not-run 1 3 1 1"),
        ("ReviewCouldNotRun", "review-could-not-run x 3 1 1 why"),
        ("ReviewWaiting", "review-waiting"),
        (
            "ReviewSaved",
            "review-saved 3 open 2 4 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 2",
        ),
        (
            "ReviewSaved",
            "review-saved 3 open two 4 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 2 0 https://x",
        ),
        (
            "ReviewSaved",
            "review-saved 3 open 2 4 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 2 0 https://x F1,F2 more",
        ),
        (
            "ReviewSaved",
            "review-saved 3 open 2 4 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 2 0 https://x F1,,F2",
        ),
        (
            "ReviewSaved",
            "review-saved 3 open 2 4 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 2 0 https://x F1,F2,",
        ),
        (
            "ReviewSaved",
            "review-saved 3 open 2 4 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 2 0 https://x F1,F1",
        ),
        (
            "ReviewSaved",
            "review-saved 3 open 2 4 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 2 0 https://x ",
        ),
        ("ReviewCarried", "review-carried"),
        (
            "ReviewCarried",
            "review-carried 2 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        ("ReviewPassed", "review-passed"),
        ("ReviewPassed", "review-passed 04"),
        ("ReviewPassed", "review-passed 4 5"),
        (
            "GateRequested",
            "gate-requested 1 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ),
        ("GateRequested", "gate-requested 1"),
        ("GateRequested", "gate-requested"),
        (
            "GateRequested",
            "gate-requested x 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 00000000-0000-0000-0000-000000000002",
        ),
        (
            "GateRequested",
            "gate-requested 1 -1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 00000000-0000-0000-0000-000000000002",
        ),
        (
            "GateRequested",
            "gate-requestedx 1 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 00000000-0000-0000-0000-000000000002",
        ),
        ("GateSending", "gate-sending"),
        ("GateSending", "gate-sending "),
        ("GateSending", "gate-sending 1"),
        ("GateSending", "gate-sending 1 2 3"),
        ("GateSending", "gate-sending 01 2"),
        ("GateSending", "gate-sending 1 02"),
        ("GateSending", "gate-sending +1 2"),
        ("GateSending", "gate-sending 1 -2"),
        ("GateSending", "gate-sending x 1"),
        ("GateSending", "gate-sending  1 2"),
        ("GateSending", "gate-sendingx 1 2"),
        ("GateSending", "gate-sending 1 2 "),
        ("GatePassed", "gate-passed"),
        ("GatePassed", "gate-passed "),
        ("GatePassed", "gate-passed 4f1c2d3"),
        (
            "GatePassed",
            "gate-passed zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
        ),
        (
            "GatePassed",
            "gate-passed 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        (
            "GatePassed",
            "gate-passed 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 0",
        ),
        (
            "GatePassed",
            "gate-passed 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 02",
        ),
        (
            "GatePassed",
            "gate-passed 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 2 3",
        ),
        (
            "GatePassed",
            "gate-passed 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 two",
        ),
        (
            "GatePassed",
            "gate-passed 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 +2",
        ),
        (
            "GatePassed",
            "gate-passed  4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 2",
        ),
        (
            "GatePassed",
            "Gate-passed 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 2",
        ),
        (
            "GatePassed",
            "xgate-passed 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 2",
        ),
        (
            "GatePassed",
            "gate-passedx 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 2",
        ),
        ("GateFailing", "gate-failing"),
        ("GateFailing", "gate-failing "),
        ("GateFailing", "gate-failing 1"),
        ("GateFailing", "gate-failing x command"),
        ("GateFailing", "gate-failing -1 command"),
        ("GateFailing", "gate-failingx 1 command"),
        ("GateMovedWhilePending", "gate-moved-while-pending"),
        ("GateMovedWhilePending", "gate-moved-while-pending "),
        ("GateMovedWhilePending", "gate-moved-while-pending x abc"),
        ("GateSessionRetried", "gate-session-retried"),
        ("GateSessionRetried", "gate-session-retried 1 1 1"),
        ("GateSessionRetried", "gate-session-retried x 1 1 r"),
        ("GateSessionStuck", "gate-session-stuck"),
        ("GateSessionStuck", "gate-session-stuck 1 1"),
        ("GateSessionStuck", "gate-session-stuck 1 1 "),
        (
            "GateSessionStuck",
            "gate-session-stuck 1 1 gate-session-lost",
        ),
        (
            "GateSessionStuck",
            "gate-session-stuck x 1 gate-session-waited",
        ),
        (
            "GateSessionStuck",
            "gate-session-stuck 1 -1 gate-session-waited",
        ),
        ("GateHeadMoved", "gate-head-moved"),
        ("GateHeadMoved", "gate-head-moved "),
        (
            "GateHeadMoved",
            "gate-head-moved x 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        (
            "GateHeadMoved",
            "gate-head-moved -1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        (
            "GateHeadMoved",
            "gate-head-movedx 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        ("GateReadyMarked", "gate-ready-marked"),
        ("GateReadyMarked", "gate-ready-marked "),
        ("GateReadyMarked", "gate-ready-marked x"),
        ("GateReadyMarked", "gate-ready-marked 1 2"),
        ("GateReadyMarked", "gate-ready-marked -1"),
        ("GateReadyMarked", "gate-ready-markedx 1"),
        ("GateCouldNotRun", "gate-could-not-run"),
        ("GateCouldNotRun", "gate-could-not-run "),
        ("GateCouldNotRun", "gate-could-not-run 1 1 1 -"),
        ("GateCouldNotRun", "gate-could-not-run 1 1 1"),
        ("GateCouldNotRun", "gate-could-not-run x 1 1 - r"),
        ("GateCouldNotRun", "gate-could-not-run 1 x 1 - r"),
        ("GateCouldNotRun", "gate-could-not-run 1 1 x - r"),
        ("GateCouldNotRun", "gate-could-not-runx 1 1 1 - r"),
        ("GateWaiting", "gate-waiting"),
        ("GateWaiting", "gate-waitingx 1"),
        ("GateQueued", "gate-queued"),
        ("GateQueued", "gate-queued 1 gate"),
        ("GateQueued", "gate-queued 1 gate 5 6"),
        ("GateQueued", "gate-queued 1 build 5"),
        ("GateQueued", "gate-queued x gate 5"),
        ("GateQueued", "gate-queued 1 gate x"),
        ("GateQueued", "gate-queued 01 gate 5"),
        ("GateQueued", "gate-queuedx 1 gate 5"),
        (
            "CiWaiting",
            "ci-waiting 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 0",
        ),
        ("CiWaiting", "ci-waiting 1 not-a-commit 1 0 main"),
        (
            "CiWaiting",
            "ci-waiting x 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 0 main",
        ),
        (
            "CiWaiting",
            "ci-waiting 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 0 main extra",
        ),
        (
            "CiWaiting",
            "ci-waiting 01 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 0 main",
        ),
        (
            "CiWaiting",
            "ci-waiting 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 01 0 main",
        ),
        (
            "CiWaiting",
            "ci-waiting 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 00 main",
        ),
        (
            "CiWaiting",
            "ci-waiting +1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 0 main",
        ),
        (
            "CiWaiting",
            "ci-waiting 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 0 ",
        ),
        ("CiWaiting", "ci-waiting"),
        (
            "CiWaiting",
            "ci-waitingx 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 0 main",
        ),
        ("ChecksWaiting", "checks-waiting"),
        ("ChecksWaiting", "checks-waiting "),
        ("ChecksWaiting", "checks-waiting 1"),
        ("ChecksWaiting", "checks-waiting 1 2 3"),
        ("ChecksWaiting", "checks-waiting x 1"),
        ("ChecksWaiting", "checks-waiting 1 x"),
        ("ChecksWaiting", "checks-waiting -1 2"),
        ("ChecksWaiting", "checks-waitingx 1 2"),
        ("ChecksRereading", "checks-rereading"),
        ("ChecksRereading", "checks-rereading 1 2"),
        ("ChecksRereading", "checks-rereading 1 2 3 4"),
        ("ChecksRereading", "checks-rereading 01 2 3"),
        ("ChecksRereading", "checks-rereading 1 x 3"),
        ("ChecksRereading", "checks-rereading 1 2 3 "),
        ("ChecksSpent", "checks-spent"),
        ("ChecksSpent", "checks-spent "),
        ("ChecksSpent", "checks-spent 01"),
        ("ChecksSpent", "checks-spent x"),
        ("ChecksSpent", "checks-spent 1 2"),
        ("GateResultsCommenting", "gate-results-commenting "),
        ("GateResultsCommenting", "gate-results-commenting x"),
        ("GateResultsCommenting", "gate-results-commenting -1"),
        ("GateResultsCommenting", "gate-results-commenting 9 9"),
        ("GateResultsCommenting", "gate-results-commentingx"),
        (
            "GateResultsCommenting",
            "gate-results-commenting 99999999999999999999999",
        ),
        ("GateResultsPosted", "gate-results-posted "),
        ("GateResultsPosted", "gate-results-posted x"),
        ("GateResultsPosted", "gate-results-postedx"),
        ("GateResultsPosted", "gate-results-poste"),
    ];
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod needs_person_through_the_ledger_hide {
    use super::Step;
    use crate::factory::ledger::testing::hiding;
    use crate::factory::receipt::NeedsPerson;

    fn step() -> Step {
        Step::GateReceiptNeedsPerson {
            k: 1,
            items: vec![
                NeedsPerson {
                    criterion: "Opens https://preview.example.com".into(),
                    what: "@alice".into(),
                },
                NeedsPerson {
                    criterion: "Mails https://mail.example.com".into(),
                    what: "a@b".into(),
                },
            ],
        }
    }

    #[test]
    fn a_link_in_one_field_and_an_at_in_the_next_come_back_whole_through_the_ledger_hide() {
        let text = step().to_string();
        assert!(!text.contains('@'), "{text}");
        let hidden = hiding("ghp_0123456789abcdefghijklmnopqrstuvwxyzAB")(&text);
        assert_eq!(hidden, text);
        assert_eq!(Step::parse(&hidden), step());
    }

    #[test]
    fn the_url_redaction_alone_leaves_the_step_whole() {
        let text = step().to_string();
        assert_eq!(crate::secrets::redact(&text), text);
        assert_eq!(Step::parse(&crate::secrets::redact(&text)), step());
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
pub(crate) mod end_forms {
    pub(crate) const NAMES: &[&str] = &[
        "GateSessionRequested",
        "GateSessionStarted",
        "GateReceiptNeedsPerson",
        "GateReceiptPassed",
        "GateReceiptFailed",
        "GateCreated",
        "GateEnded",
        "GateUnseen",
        "GateArchiving",
        "GateArchived",
        "GateArchiveWaiting",
        "GateArchiveFailed",
        "GateEndRefused",
        "ReviewDropped",
        "GateLeft",
        "BuildSessionEnded",
        "BuildSessionWaiting",
        "BuildSessionLeft",
        "BuildArchiving",
        "BuildArchived",
        "BuildArchiveFailed",
        "BuildArchiveWaiting",
        "BuildLeft",
        "ReconcileSessionEnded",
        "ReconcileEndRefused",
        "ReconcileArchiving",
        "ReconcileArchived",
        "ReconcileLeft",
    ];

    pub(crate) const KS: &[u32] = &[0, 1, 2, 5, u32::MAX];

    pub(crate) const ACCEPTED: &[(&str, &str)] = &[
        (
            "GateSessionRequested",
            "gate-session-requested 1 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa 00000000-0000-0000-0000-000000000002",
        ),
        (
            "GateSessionStarted",
            "gate-session-started 1 00000000-0000-0000-0000-0000000006e1",
        ),
        (
            "GateReceiptNeedsPerson",
            r#"gate-receipt-needs-person 1 [{"criterion":"The first thing works.","what":"the pull request names the flag"}]"#,
        ),
        (
            "GateReceiptNeedsPerson",
            r#"gate-receipt-needs-person 2 [{"criterion":"A \"b\"\nc","what":"\u0040d [e](f) <!--"},{"criterion":"g","what":""}]"#,
        ),
        ("GateReceiptPassed", "gate-receipt-passed 1"),
        ("GateReceiptFailed", "gate-receipt-failed 2"),
        (
            "GateCreated",
            "gate-created 2 00000000-0000-0000-0000-000000000b02",
        ),
        (
            "GateCreated",
            "gate-created 1 00000000-0000-0000-0000-000000000b01",
        ),
        (
            "GateCreated",
            "gate-created 1 00000000-0000-0000-0000-0000000006a7",
        ),
        (
            "GateCreated",
            "gate-created 1 00000000-0000-0000-0000-0000000006a6",
        ),
        ("GateCreated", "gate-created 2 "),
        ("GateCreated", "gate-created 2 a b c"),
        ("GateCreated", "gate-created 0 x"),
        ("GateCreated", "gate-created 4294967295 x"),
        ("GateEnded", "gate-ended 1 101"),
        ("GateEnded", "gate-ended 1 0"),
        ("GateEnded", "gate-ended 2 0"),
        ("GateEnded", "gate-ended 2 -1"),
        ("GateEnded", "gate-ended 2 2147483647"),
        ("GateEnded", "gate-ended 2 -2147483648"),
        ("GateEnded", "gate-ended 0 1"),
        ("GateEnded", "gate-ended 4294967295 1"),
        ("GateUnseen", "gate-unseen 2"),
        ("GateUnseen", "gate-unseen 1"),
        ("GateUnseen", "gate-unseen 0"),
        ("GateUnseen", "gate-unseen 4294967295"),
        ("GateArchiving", "gate-archiving 1"),
        ("GateArchiving", "gate-archiving 2"),
        ("GateArchiving", "gate-archiving 5"),
        ("GateArchiving", "gate-archiving 0"),
        ("GateArchiving", "gate-archiving 4294967295"),
        ("GateArchived", "gate-archived 1"),
        ("GateArchived", "gate-archived 2"),
        ("GateArchived", "gate-archived 5"),
        ("GateArchived", "gate-archived 0"),
        ("GateArchived", "gate-archived 4294967295"),
        ("GateArchiveWaiting", "gate-archive-waiting 2 1 60000"),
        ("GateArchiveWaiting", "gate-archive-waiting 1 3 0"),
        ("GateArchiveWaiting", "gate-archive-waiting 0 1 1"),
        (
            "GateArchiveWaiting",
            "gate-archive-waiting 2 18446744073709551615 18446744073709551615",
        ),
        ("GateArchiveFailed", "gate-archive-failed 2"),
        ("GateArchiveFailed", "gate-archive-failed 1"),
        ("GateArchiveFailed", "gate-archive-failed 0"),
        ("GateArchiveFailed", "gate-archive-failed 4294967295"),
        ("GateEndRefused", "gate-end-refused 2"),
        ("GateEndRefused", "gate-end-refused 0"),
        ("ReviewDropped", "review-dropped 2"),
        ("ReviewDropped", "review-dropped 0"),
        (
            "GateLeft",
            "gate-left 1 00000000-0000-0000-0000-000000000b01 ",
        ),
        ("GateLeft", "gate-left 1 - "),
        ("GateLeft", "gate-left 1 - its create was refused"),
        ("GateLeft", "gate-left 5 - its create was refused"),
        (
            "GateLeft",
            "gate-left 1 00000000-0000-0000-0000-000000000b01 its archive was unreachable",
        ),
        (
            "GateLeft",
            "gate-left 2 00000000-0000-0000-0000-000000000b02 its machine is gone",
        ),
        ("GateLeft", "gate-left 2 - why with spaces"),
        ("GateLeft", "gate-left 2 ws "),
        ("GateLeft", "gate-left 2  why"),
        ("GateLeft", "gate-left 0 - no workspace was shown for it"),
        ("GateLeft", "gate-left 4294967295 - why"),
        ("BuildSessionEnded", "build-session-ended"),
        ("BuildSessionWaiting", "build-session-waiting 1 60000"),
        ("BuildSessionWaiting", "build-session-waiting 3 0"),
        (
            "BuildSessionWaiting",
            "build-session-waiting 18446744073709551615 18446744073709551615",
        ),
        ("BuildSessionLeft", "build-session-left its machine is gone"),
        (
            "BuildSessionLeft",
            "build-session-left its archive was unreachable",
        ),
        ("BuildSessionLeft", "build-session-left "),
        ("BuildSessionLeft", "build-session-left a b  c"),
        ("BuildArchiving", "build-archiving"),
        ("BuildArchived", "build-archived"),
        ("BuildArchiveFailed", "build-archive-failed"),
        ("BuildArchiveWaiting", "build-archive-waiting 1 60000"),
        ("BuildArchiveWaiting", "build-archive-waiting 3 0"),
        (
            "BuildArchiveWaiting",
            "build-archive-waiting 18446744073709551615 18446744073709551615",
        ),
        ("BuildLeft", "build-left its machine is gone"),
        ("BuildLeft", "build-left its archive was unreachable"),
        ("BuildLeft", "build-left "),
        ("BuildLeft", "build-left x y"),
        ("ReconcileSessionEnded", "reconcile-session-ended"),
        (
            "ReconcileEndRefused",
            "reconcile-end-refused 00000000-0000-0000-0000-000000000f11",
        ),
        (
            "ReconcileArchiving",
            "reconcile-archiving 00000000-0000-0000-0000-000000000f11",
        ),
        (
            "ReconcileArchiving",
            "reconcile-archiving 4c1d2e3f-5a6b-4c7d-8e9f-0a1b2c3d4e5f",
        ),
        ("ReconcileArchiving", "reconcile-archiving "),
        ("ReconcileArchiving", "reconcile-archiving a b"),
        (
            "ReconcileArchived",
            "reconcile-archived 00000000-0000-0000-0000-000000000f11",
        ),
        (
            "ReconcileArchived",
            "reconcile-archived 4c1d2e3f-5a6b-4c7d-8e9f-0a1b2c3d4e5f",
        ),
        ("ReconcileArchived", "reconcile-archived "),
        ("ReconcileArchived", "reconcile-archived a b"),
        (
            "ReconcileLeft",
            "reconcile-left 00000000-0000-0000-0000-000000000f11 its machine is gone",
        ),
        (
            "ReconcileLeft",
            "reconcile-left 4c1d2e3f-5a6b-4c7d-8e9f-0a1b2c3d4e5f its machine is gone",
        ),
        ("ReconcileLeft", "reconcile-left a b c"),
        ("ReconcileLeft", "reconcile-left a "),
        ("ReconcileLeft", "reconcile-left  why"),
    ];

    pub(crate) const LENIENT: &[(&str, &str)] = &[
        ("GateCreated", "gate-created 02 ws"),
        ("GateCreated", "gate-created +2 ws"),
        ("GateEnded", "gate-ended 02 0"),
        ("GateEnded", "gate-ended +2 0"),
        ("GateEnded", "gate-ended 2 +0"),
        ("GateEnded", "gate-ended 2 -0"),
        ("GateEnded", "gate-ended 2 01"),
        ("GateEnded", "gate-ended 2 +1"),
        ("GateUnseen", "gate-unseen 02"),
        ("GateUnseen", "gate-unseen +2"),
        ("GateArchiving", "gate-archiving 02"),
        ("GateArchiving", "gate-archiving +2"),
        ("GateArchived", "gate-archived 02"),
        ("GateArchived", "gate-archived +2"),
        ("GateArchiveWaiting", "gate-archive-waiting 02 1 60000"),
        ("GateArchiveWaiting", "gate-archive-waiting 2 01 +5"),
        ("GateArchiveFailed", "gate-archive-failed 02"),
        ("GateArchiveFailed", "gate-archive-failed +2"),
        ("GateEndRefused", "gate-end-refused 02"),
        ("ReviewDropped", "review-dropped +2"),
        ("GateLeft", "gate-left 2"),
        ("GateLeft", "gate-left 2 ws"),
        ("GateLeft", "gate-left 02 - why"),
        ("GateLeft", "gate-left +2 - why"),
        ("BuildSessionWaiting", "build-session-waiting 01 +2"),
        ("BuildArchiveWaiting", "build-archive-waiting 01 +2"),
        ("ReconcileLeft", "reconcile-left abc"),
        ("ReconcileLeft", "reconcile-left "),
    ];

    pub(crate) const REJECTED: &[(&str, &str)] = &[
        (
            "GateSessionRequested",
            "gate-session-requested 1 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ),
        ("GateSessionRequested", "gate-session-requested"),
        ("GateSessionStarted", "gate-session-started"),
        ("GateSessionStarted", "gate-session-started 1"),
        ("GateSessionStarted", "gate-session-started x s"),
        ("GateSessionStarted", "Gate-session-started 1 s"),
        ("GateReceiptNeedsPerson", "gate-receipt-needs-person"),
        ("GateReceiptNeedsPerson", "gate-receipt-needs-person 1"),
        ("GateReceiptNeedsPerson", "gate-receipt-needs-person 1 "),
        ("GateReceiptNeedsPerson", "gate-receipt-needs-person 1 []"),
        (
            "GateReceiptNeedsPerson",
            r#"gate-receipt-needs-person x [{"criterion":"a","what":"b"}]"#,
        ),
        (
            "GateReceiptNeedsPerson",
            r#"gate-receipt-needs-person 01 [{"criterion":"a","what":"b"}]"#,
        ),
        (
            "GateReceiptNeedsPerson",
            r#"gate-receipt-needs-person 1 {"criterion":"a","what":"b"}"#,
        ),
        (
            "GateReceiptNeedsPerson",
            r#"gate-receipt-needs-person 1 [{"criterion":"a"}]"#,
        ),
        (
            "GateReceiptNeedsPerson",
            r#"gate-receipt-needs-person 1 [{"criterion":"a","what":"b","token":"c"}]"#,
        ),
        (
            "GateReceiptNeedsPerson",
            r#"gate-receipt-needs-person 1 [ {"criterion":"a","what":"b"} ]"#,
        ),
        (
            "GateReceiptNeedsPerson",
            r#"gate-receipt-needs-person 1 [{"what":"b","criterion":"a"}]"#,
        ),
        (
            "GateReceiptNeedsPerson",
            r#"gate-receipt-needs-person 1 [{"criterion":"a","what":"b"}] x"#,
        ),
        (
            "GateReceiptNeedsPerson",
            r#"gate-receipt-needs-person 1 [{"criterion":"a","what":"@b"}]"#,
        ),
        ("GateReceiptPassed", "gate-receipt-passed"),
        ("GateReceiptPassed", "gate-receipt-passed x"),
        ("GateReceiptPassed", "gate-receipt-passed 1 2"),
        ("GateReceiptFailed", "gate-receipt-failed"),
        ("GateReceiptFailed", "gate-receipt-failed -1"),
        ("GateReceiptFailed", "gate-receipt-failed 1 2"),
        ("GateCreated", "gate-created"),
        ("GateCreated", "gate-created "),
        ("GateCreated", "gate-created 2"),
        ("GateCreated", "gate-created x ws"),
        ("GateCreated", "gate-created -1 ws"),
        ("GateCreated", "gate-created 4294967296 ws"),
        ("GateCreated", "gate-created  2 ws"),
        ("GateCreated", "Gate-created 2 ws"),
        ("GateCreated", "xgate-created 2 ws"),
        ("GateCreated", "gate-createdx 2 ws"),
        ("GateEnded", "gate-ended"),
        ("GateEnded", "gate-ended "),
        ("GateEnded", "gate-ended 2"),
        ("GateEnded", "gate-ended 2 "),
        ("GateEnded", "gate-ended 2 x"),
        ("GateEnded", "gate-ended 2 1 2"),
        ("GateEnded", "gate-ended 2 2147483648"),
        ("GateEnded", "gate-ended x 0"),
        ("GateEnded", "gate-ended -1 0"),
        ("GateEnded", "gate-ended 4294967296 0"),
        ("GateEnded", "gate-endedx 2 0"),
        ("GateEnded", "Gate-ended 2 0"),
        ("GateUnseen", "gate-unseen"),
        ("GateUnseen", "gate-unseen "),
        ("GateUnseen", "gate-unseen x"),
        ("GateUnseen", "gate-unseen -1"),
        ("GateUnseen", "gate-unseen 2 3"),
        ("GateUnseen", "gate-unseen 4294967296"),
        ("GateUnseen", "gate-unseenx 2"),
        ("GateUnseen", "xgate-unseen 2"),
        ("GateArchiving", "gate-archiving"),
        ("GateArchiving", "gate-archiving "),
        ("GateArchiving", "gate-archiving x"),
        ("GateArchiving", "gate-archiving -1"),
        ("GateArchiving", "gate-archiving 2 3"),
        ("GateArchiving", "gate-archiving 4294967296"),
        ("GateArchiving", "gate-archivingx 2"),
        ("GateArchiving", "Gate-archiving 2"),
        ("GateArchived", "gate-archived"),
        ("GateArchived", "gate-archived "),
        ("GateArchived", "gate-archived x"),
        ("GateArchived", "gate-archived -1"),
        ("GateArchived", "gate-archived 2 3"),
        ("GateArchived", "gate-archived 4294967296"),
        ("GateArchived", "gate-archivedx 2"),
        ("GateArchived", "xgate-archived 2"),
        ("GateArchiveWaiting", "gate-archive-waiting"),
        ("GateArchiveWaiting", "gate-archive-waiting "),
        ("GateArchiveWaiting", "gate-archive-waiting 2"),
        ("GateArchiveWaiting", "gate-archive-waiting 2 1"),
        ("GateArchiveWaiting", "gate-archive-waiting x 1 2"),
        ("GateArchiveWaiting", "gate-archive-waiting 2 x 1"),
        ("GateArchiveWaiting", "gate-archive-waiting 2 1 x"),
        ("GateArchiveWaiting", "gate-archive-waiting 2 1 2 3"),
        ("GateArchiveWaiting", "gate-archive-waiting 2 -1 2"),
        (
            "GateArchiveWaiting",
            "gate-archive-waiting 2 18446744073709551616 1",
        ),
        ("GateArchiveWaiting", "gate-archive-waitingx 2 1 2"),
        ("GateArchiveFailed", "gate-archive-failed"),
        ("GateArchiveFailed", "gate-archive-failed "),
        ("GateArchiveFailed", "gate-archive-failed x"),
        ("GateArchiveFailed", "gate-archive-failed -1"),
        ("GateArchiveFailed", "gate-archive-failed 2 3"),
        ("GateArchiveFailed", "gate-archive-failed 4294967296"),
        ("GateArchiveFailed", "gate-archive-failedx 2"),
        ("GateEndRefused", "gate-end-refused"),
        ("GateEndRefused", "gate-end-refused x"),
        ("GateEndRefused", "gate-end-refused 2 3"),
        ("ReviewDropped", "review-dropped"),
        ("ReviewDropped", "review-dropped -1"),
        ("ReviewDropped", "review-dropped 3 4"),
        ("GateLeft", "gate-left"),
        ("GateLeft", "gate-left "),
        ("GateLeft", "gate-left x"),
        ("GateLeft", "gate-left x ws why"),
        ("GateLeft", "gate-left -1 - why"),
        ("GateLeft", "gate-left 4294967296 - why"),
        ("GateLeft", "gate-left  2 - why"),
        ("GateLeft", "gate-leftx 2 - why"),
        ("GateLeft", "Gate-left 2 - why"),
        ("BuildSessionEnded", "build-session-ended "),
        ("BuildSessionEnded", "build-session-ended x"),
        ("BuildSessionEnded", "build-session-endedx"),
        ("BuildSessionEnded", "Build-session-ended"),
        ("BuildSessionEnded", " build-session-ended"),
        ("BuildSessionWaiting", "build-session-waiting"),
        ("BuildSessionWaiting", "build-session-waiting "),
        ("BuildSessionWaiting", "build-session-waiting 1"),
        ("BuildSessionWaiting", "build-session-waiting 1 x"),
        ("BuildSessionWaiting", "build-session-waiting x 1"),
        ("BuildSessionWaiting", "build-session-waiting 1 2 3"),
        ("BuildSessionWaiting", "build-session-waiting -1 2"),
        (
            "BuildSessionWaiting",
            "build-session-waiting 1 18446744073709551616",
        ),
        ("BuildSessionWaiting", "build-session-waitingx 1 2"),
        ("BuildSessionLeft", "build-session-left"),
        ("BuildSessionLeft", "build-session-leftx why"),
        ("BuildSessionLeft", "Build-session-left why"),
        ("BuildArchiving", "build-archiving "),
        ("BuildArchiving", "build-archiving x"),
        ("BuildArchiving", "build-archivingx"),
        ("BuildArchiving", "Build-archiving"),
        ("BuildArchived", "build-archived "),
        ("BuildArchived", "build-archived x"),
        ("BuildArchived", "build-archivedx"),
        ("BuildArchived", "xbuild-archived"),
        ("BuildArchiveFailed", "build-archive-failed "),
        ("BuildArchiveFailed", "build-archive-failed x"),
        ("BuildArchiveFailed", "build-archive-failedx"),
        ("BuildArchiveWaiting", "build-archive-waiting"),
        ("BuildArchiveWaiting", "build-archive-waiting "),
        ("BuildArchiveWaiting", "build-archive-waiting 1"),
        ("BuildArchiveWaiting", "build-archive-waiting 1 x"),
        ("BuildArchiveWaiting", "build-archive-waiting x 1"),
        ("BuildArchiveWaiting", "build-archive-waiting 1 2 3"),
        ("BuildArchiveWaiting", "build-archive-waiting -1 2"),
        (
            "BuildArchiveWaiting",
            "build-archive-waiting 18446744073709551616 1",
        ),
        ("BuildArchiveWaiting", "build-archive-waitingx 1 2"),
        ("BuildLeft", "build-left"),
        ("BuildLeft", "build-leftx why"),
        ("BuildLeft", "Build-left why"),
        ("ReconcileSessionEnded", "reconcile-session-ended "),
        ("ReconcileSessionEnded", "reconcile-session-ended x"),
        ("ReconcileSessionEnded", "reconcile-session-endedx"),
        ("ReconcileSessionEnded", "Reconcile-session-ended"),
        ("ReconcileEndRefused", "reconcile-end-refused"),
        ("ReconcileEndRefused", "reconcile-end-refusedx abc"),
        ("ReconcileArchiving", "reconcile-archiving"),
        ("ReconcileArchiving", "reconcile-archivingx abc"),
        ("ReconcileArchiving", "Reconcile-archiving abc"),
        ("ReconcileArchived", "reconcile-archived"),
        ("ReconcileArchived", "reconcile-archivedx abc"),
        ("ReconcileArchived", "xreconcile-archived abc"),
        ("ReconcileLeft", "reconcile-left"),
        ("ReconcileLeft", "reconcile-leftx abc"),
        ("ReconcileLeft", "Reconcile-left abc"),
    ];

    #[test]
    fn every_form_is_tagged_with_one_of_the_twenty_eight_names_and_every_name_has_an_accepted_form()
    {
        assert_eq!(NAMES.len(), 28);
        for (tag, text) in ACCEPTED.iter().chain(LENIENT).chain(REJECTED) {
            assert!(NAMES.contains(tag), "{tag}: {text:?}");
        }
        for name in NAMES {
            assert!(ACCEPTED.iter().any(|(tag, _)| tag == name), "{name}");
            assert!(REJECTED.iter().any(|(tag, _)| tag == name), "{name}");
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
pub(crate) mod round_forms {
    pub(crate) const NAMES: &[&str] = &[
        "RoundArchiving",
        "RoundArchiveAsked",
        "RoundMachine",
        "RoundMachineGivenUp",
        "RoundRequested",
        "RoundWorkspace",
        "RoundEndingSessions",
        "RoundSending",
        "RoundResending",
        "ResumeTurnFailing",
        "ResumeTurnAnswered",
        "ResumeTurnWaiting",
        "ResumeTurnShown",
        "FeedbackRead",
        "ConflictsAsked",
        "ConflictsRound",
        "ClaimMoved",
        "ClaimMovedGivenUp",
    ];

    pub(crate) const SESSION: &str = "7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d";

    pub(crate) const ACCEPTED: &[(&str, &str)] = &[
        (
            "RoundArchiving",
            "resume-archiving 1 4c1d2e3f-5a6b-4c7d-8e9f-0a1b2c3d4e5f",
        ),
        ("RoundArchiving", "resume-archiving 1 none"),
        (
            "RoundArchiving",
            "feedback-archiving 1 4c1d2e3f-5a6b-4c7d-8e9f-0a1b2c3d4e5f",
        ),
        ("RoundArchiving", "feedback-archiving 2 none"),
        ("RoundArchiving", "resume-archiving 1"),
        ("RoundArchiving", "resume-archiving 1 "),
        ("RoundArchiving", "feedback-archiving 0 a b"),
        ("RoundArchiving", "resume-archiving 4294967295 x"),
        ("RoundArchiveAsked", "resume-archive-asked 1"),
        ("RoundArchiveAsked", "feedback-archive-asked 1"),
        ("RoundArchiveAsked", "resume-archive-asked 0"),
        ("RoundArchiveAsked", "feedback-archive-asked 4294967295"),
        (
            "RoundMachine",
            "resume-machine 1 6321ff09-b303-4af7-8813-1bad1aa02f83",
        ),
        (
            "RoundMachine",
            "feedback-machine 1 6321ff09-b303-4af7-8813-1bad1aa02f83",
        ),
        ("RoundMachine", "resume-machine 1 A"),
        ("RoundMachine", "resume-machine 1 B"),
        ("RoundMachine", "resume-machine 1 M2"),
        ("RoundMachine", "resume-machine 1 M3"),
        ("RoundMachine", "resume-machine 1 not-a-machine"),
        ("RoundMachine", "resume-machine 1 vims"),
        ("RoundMachine", "resume-machine 2 B"),
        ("RoundMachine", "resume-machine 2 m"),
        ("RoundMachine", "feedback-machine 0 m"),
        ("RoundMachine", "feedback-machine 1 A"),
        ("RoundMachine", "feedback-machine 1 B"),
        ("RoundMachine", "feedback-machine 1 vims"),
        ("RoundMachine", "feedback-machine 2 M2"),
        ("RoundMachine", "resume-machine 1"),
        ("RoundMachine", "feedback-machine 3 "),
        ("RoundMachine", "resume-machine 1 x y"),
        ("RoundMachine", "resume-machine 4294967295 x"),
        (
            "RoundMachineGivenUp",
            "resume-machine-given-up 1 6321ff09-b303-4af7-8813-1bad1aa02f83",
        ),
        (
            "RoundMachineGivenUp",
            "feedback-machine-given-up 1 6321ff09-b303-4af7-8813-1bad1aa02f83",
        ),
        ("RoundMachineGivenUp", "resume-machine-given-up 1 M2"),
        ("RoundMachineGivenUp", "resume-machine-given-up 2 B"),
        ("RoundMachineGivenUp", "resume-machine-given-up 2 m"),
        ("RoundMachineGivenUp", "feedback-machine-given-up 1 B"),
        ("RoundMachineGivenUp", "feedback-machine-given-up 2 M2"),
        ("RoundMachineGivenUp", "feedback-machine-given-up 7"),
        ("RoundMachineGivenUp", "resume-machine-given-up 1 "),
        ("RoundMachineGivenUp", "resume-machine-given-up 0 x y"),
        ("RoundRequested", "resume-requested 1 fac/8-1-r1"),
        ("RoundRequested", "resume-requested 1 o-r-853-1-resume-1"),
        ("RoundRequested", "feedback-requested 1 fac/8-1-f1"),
        (
            "RoundRequested",
            "feedback-requested 1 o-r-853-1-feedback-1",
        ),
        ("RoundRequested", "feedback-requested 2 fac/8-1-f2"),
        ("RoundRequested", "resume-requested 1"),
        ("RoundRequested", "feedback-requested 3 "),
        ("RoundRequested", "resume-requested 0 a b"),
        (
            "RoundWorkspace",
            "resume-workspace 1 00000000-0000-0000-0000-000000000b22",
        ),
        (
            "RoundWorkspace",
            "resume-workspace 1 4c1d2e3f-5a6b-4c7d-8e9f-0a1b2c3d4e5f",
        ),
        ("RoundWorkspace", "resume-workspace 1 W1"),
        ("RoundWorkspace", "resume-workspace 1 W2"),
        ("RoundWorkspace", "resume-workspace 1 W3"),
        ("RoundWorkspace", "resume-workspace 1 abc"),
        ("RoundWorkspace", "resume-workspace 1 w"),
        ("RoundWorkspace", "resume-workspace 1 x"),
        ("RoundWorkspace", "resume-workspace 12 abc"),
        ("RoundWorkspace", "resume-workspace 2 W2"),
        ("RoundWorkspace", "resume-workspace 2 abc"),
        (
            "RoundWorkspace",
            "feedback-workspace 1 00000000-0000-0000-0000-000000000b22",
        ),
        (
            "RoundWorkspace",
            "feedback-workspace 1 4c1d2e3f-5a6b-4c7d-8e9f-0a1b2c3d4e5f",
        ),
        ("RoundWorkspace", "feedback-workspace 1 F1"),
        ("RoundWorkspace", "feedback-workspace 1 W1"),
        ("RoundWorkspace", "feedback-workspace 1 W2"),
        ("RoundWorkspace", "feedback-workspace 2 W2"),
        ("RoundWorkspace", "feedback-workspace 2 abc"),
        ("RoundWorkspace", "resume-workspace 1"),
        ("RoundWorkspace", "feedback-workspace 1 "),
        ("RoundWorkspace", "resume-workspace 0 a b"),
        ("RoundEndingSessions", "resume-ending-sessions 1"),
        ("RoundEndingSessions", "feedback-ending-sessions 1"),
        ("RoundEndingSessions", "resume-ending-sessions 0"),
        ("RoundSending", "resume-sending 1"),
        ("RoundSending", "resume-sending 2"),
        ("RoundSending", "feedback-sending 1"),
        ("RoundSending", "feedback-sending 4294967295"),
        ("RoundResending", "resume-resending 1 0"),
        ("RoundResending", "feedback-resending 1 0"),
        ("RoundResending", "resume-resending 2 18446744073709551615"),
        (
            "ResumeTurnFailing",
            "resume-turn-failing 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 3 1 60000",
        ),
        (
            "ResumeTurnFailing",
            "resume-turn-failing 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 0 0 0",
        ),
        (
            "ResumeTurnFailing",
            "resume-turn-failing 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 18446744073709551615 18446744073709551615 18446744073709551615",
        ),
        (
            "ResumeTurnAnswered",
            "resume-turn-answered 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 3",
        ),
        (
            "ResumeTurnAnswered",
            "resume-turn-answered 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 0",
        ),
        (
            "ResumeTurnWaiting",
            "resume-turn-waiting 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 1 1 60000",
        ),
        (
            "ResumeTurnWaiting",
            "resume-turn-waiting 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 2 3 0",
        ),
        (
            "ResumeTurnShown",
            "resume-turn-shown 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 1",
        ),
        (
            "ResumeTurnShown",
            "resume-turn-shown 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 3",
        ),
        ("FeedbackRead", "feedback-read 1 0"),
        ("FeedbackRead", "feedback-read 1 0 clean"),
        ("FeedbackRead", "feedback-read 1 0 found"),
        ("FeedbackRead", "feedback-read 1 1000000000"),
        ("FeedbackRead", "feedback-read 1 120000 clean"),
        ("FeedbackRead", "feedback-read 1 1200000"),
        ("FeedbackRead", "feedback-read 1 60000 clean"),
        ("FeedbackRead", "feedback-read 1 600000 clean"),
        ("FeedbackRead", "feedback-read 1 600000 found"),
        ("FeedbackRead", "feedback-read 2 59000"),
        ("FeedbackRead", "feedback-read 0 18446744073709551615"),
        ("ConflictsAsked", "resolve-conflicts-asked"),
        (
            "ConflictsRound",
            "resolve-conflicts-from 2 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 89abcdef0123456789abcdef0123456789abcdef",
        ),
        (
            "ClaimMoved",
            "claim-moved 6321ff09-b303-4af7-8813-1bad1aa02f83",
        ),
        ("ClaimMoved", "claim-moved m"),
        ("ClaimMoved", "claim-moved "),
        ("ClaimMoved", "claim-moved a b"),
        ("ClaimMoved", "claim-moved  x"),
        (
            "ClaimMovedGivenUp",
            "claim-moved-given-up 6321ff09-b303-4af7-8813-1bad1aa02f83",
        ),
        ("ClaimMovedGivenUp", "claim-moved-given-up m"),
        ("ClaimMovedGivenUp", "claim-moved-given-up "),
        ("ClaimMovedGivenUp", "claim-moved-given-up a b"),
    ];

    pub(crate) const LENIENT: &[(&str, &str)] = &[
        ("RoundArchiveAsked", "resume-archive-asked 1 x"),
        ("RoundArchiveAsked", "resume-archive-asked 1 "),
        ("RoundArchiveAsked", "feedback-archive-asked 2 a b"),
        ("RoundEndingSessions", "resume-ending-sessions 1 x"),
        ("RoundEndingSessions", "feedback-ending-sessions 1 "),
        ("RoundSending", "resume-sending 1 x"),
        ("RoundSending", "feedback-sending 2 "),
        (
            "ResumeTurnFailing",
            "resume-turn-failing 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 3 01 60000",
        ),
        (
            "ResumeTurnFailing",
            "resume-turn-failing 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 3 +1 060000",
        ),
        (
            "ResumeTurnWaiting",
            "resume-turn-waiting 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 1 +1 01",
        ),
    ];

    pub(crate) const REJECTED: &[(&str, &str)] = &[
        ("RoundArchiving", "resume-archiving"),
        ("RoundArchiving", "resume-archiving "),
        ("RoundArchiving", "feedback-archiving"),
        ("RoundArchiving", "feedback-archiving "),
        ("RoundArchiving", "resume-archiving 01 x"),
        ("RoundArchiving", "resume-archiving +1 x"),
        ("RoundArchiving", "resume-archiving  1 x"),
        ("RoundArchiving", "resume-archiving x"),
        ("RoundArchiving", "resume-archiving 4294967296 x"),
        ("RoundArchiving", "resume-archivingx 1 x"),
        ("RoundArchiving", "Resume-archiving 1 x"),
        ("RoundArchiveAsked", "resume-archive-asked"),
        ("RoundArchiveAsked", "resume-archive-asked "),
        ("RoundArchiveAsked", "feedback-archive-asked"),
        ("RoundArchiveAsked", "feedback-archive-asked "),
        ("RoundArchiveAsked", "resume-archive-asked 01"),
        ("RoundArchiveAsked", "resume-archive-asked x"),
        ("RoundArchiveAsked", "resume-archive-asked -1"),
        ("RoundArchiveAsked", "resume-archive-askedx 1"),
        ("RoundMachine", "resume-machine"),
        ("RoundMachine", "resume-machine "),
        ("RoundMachine", "feedback-machine"),
        ("RoundMachine", "feedback-machine "),
        ("RoundMachine", "resume-machine +1 x"),
        ("RoundMachine", "resume-machine 01 x"),
        ("RoundMachine", "resume-machine x y"),
        ("RoundMachine", "resume-machine  1 x"),
        ("RoundMachine", "resume-machine 4294967296 x"),
        ("RoundMachine", "resume-machinex 1 x"),
        ("RoundMachine", "Resume-machine 1 x"),
        ("RoundMachine", "review-machine 1 x"),
        ("RoundMachineGivenUp", "resume-machine-given-up"),
        ("RoundMachineGivenUp", "resume-machine-given-up "),
        ("RoundMachineGivenUp", "feedback-machine-given-up"),
        ("RoundMachineGivenUp", "feedback-machine-given-up "),
        ("RoundMachineGivenUp", "resume-machine-given-up 01 x"),
        ("RoundMachineGivenUp", "feedback-machine-given-up x"),
        ("RoundMachineGivenUp", "resume-machine-given-upx 1 x"),
        ("RoundRequested", "resume-requested"),
        ("RoundRequested", "resume-requested "),
        ("RoundRequested", "feedback-requested"),
        ("RoundRequested", "feedback-requested "),
        ("RoundRequested", "resume-requested 01 x"),
        ("RoundRequested", "feedback-requested x"),
        ("RoundWorkspace", "resume-workspace"),
        ("RoundWorkspace", "resume-workspace "),
        ("RoundWorkspace", "feedback-workspace"),
        ("RoundWorkspace", "feedback-workspace "),
        ("RoundWorkspace", "resume-workspace 01 x"),
        ("RoundWorkspace", "resume-workspace +1 x"),
        ("RoundWorkspace", "feedback-workspace x"),
        ("RoundWorkspace", "resume-workspace 4294967296 x"),
        ("RoundWorkspace", "resume-workspacex 1 x"),
        ("RoundEndingSessions", "resume-ending-sessions"),
        ("RoundEndingSessions", "resume-ending-sessions "),
        ("RoundEndingSessions", "feedback-ending-sessions"),
        ("RoundEndingSessions", "feedback-ending-sessions "),
        ("RoundEndingSessions", "resume-ending-sessions 01"),
        ("RoundEndingSessions", "feedback-ending-sessions x"),
        ("RoundSending", "resume-sending"),
        ("RoundSending", "resume-sending "),
        ("RoundSending", "feedback-sending"),
        ("RoundSending", "feedback-sending "),
        ("RoundSending", "resume-sending 01"),
        ("RoundSending", "resume-sending  1"),
        ("RoundSending", "feedback-sending x"),
        ("RoundResending", "resume-resending"),
        ("RoundResending", "resume-resending "),
        ("RoundResending", "feedback-resending "),
        ("RoundResending", "resume-resending 1"),
        ("RoundResending", "resume-resending 1 "),
        ("RoundResending", "resume-resending 01 0"),
        ("RoundResending", "resume-resending 1 00"),
        ("RoundResending", "resume-resending 1 +0"),
        ("RoundResending", "resume-resending 1 0 x"),
        ("RoundResending", "feedback-resending x 0"),
        ("ResumeTurnFailing", "resume-turn-failing"),
        ("ResumeTurnFailing", "resume-turn-failing "),
        (
            "ResumeTurnFailing",
            "resume-turn-failing 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 3 1",
        ),
        (
            "ResumeTurnFailing",
            "resume-turn-failing 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 3 1 60000 ",
        ),
        (
            "ResumeTurnFailing",
            "resume-turn-failing 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 03 1 60000",
        ),
        (
            "ResumeTurnFailing",
            "resume-turn-failing 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 3 -1 60000",
        ),
        (
            "ResumeTurnFailing",
            "resume-turn-failing 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 3 1 x",
        ),
        (
            "ResumeTurnFailing",
            "resume-turn-failing 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 3  60000",
        ),
        (
            "ResumeTurnFailing",
            "resume-turn-failing 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 3 18446744073709551616 0",
        ),
        (
            "ResumeTurnFailing",
            "resume-turn-failing 7A8B9C0D-1E2F-4A3B-8C4D-5E6F7A8B9C0D 3 1 60000",
        ),
        (
            "ResumeTurnFailing",
            "resume-turn-failing 7a8b9c0d1e2f4a3b8c4d5e6f7a8b9c0d 3 1 60000",
        ),
        ("ResumeTurnFailing", "resume-turn-failing x 3 1 60000"),
        ("ResumeTurnFailing", "resume-turn-failing  3 1 60000"),
        (
            "ResumeTurnFailing",
            "feedback-turn-failing 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 3 1 60000",
        ),
        ("ResumeTurnAnswered", "resume-turn-answered"),
        ("ResumeTurnAnswered", "resume-turn-answered "),
        (
            "ResumeTurnAnswered",
            "resume-turn-answered 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d",
        ),
        (
            "ResumeTurnAnswered",
            "resume-turn-answered 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 03",
        ),
        (
            "ResumeTurnAnswered",
            "resume-turn-answered 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d +3",
        ),
        (
            "ResumeTurnAnswered",
            "resume-turn-answered 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 3 ",
        ),
        (
            "ResumeTurnAnswered",
            "resume-turn-answered 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 3 1",
        ),
        (
            "ResumeTurnAnswered",
            "resume-turn-answered 7A8B9C0D-1E2F-4A3B-8C4D-5E6F7A8B9C0D 3",
        ),
        ("ResumeTurnWaiting", "resume-turn-waiting "),
        (
            "ResumeTurnWaiting",
            "resume-turn-waiting 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 01 1 60000",
        ),
        (
            "ResumeTurnWaiting",
            "resume-turn-waiting 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 1 1",
        ),
        ("ResumeTurnShown", "resume-turn-shown"),
        ("ResumeTurnShown", "resume-turn-shown "),
        (
            "ResumeTurnShown",
            "resume-turn-shown 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 01",
        ),
        (
            "ResumeTurnShown",
            "resume-turn-shown 7a8b9c0d-1e2f-4a3b-8c4d-5e6f7a8b9c0d 1 ",
        ),
        ("ConflictsRound", "resolve-conflicts-from"),
        (
            "ConflictsRound",
            "resolve-conflicts-from 2 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        ("ConflictsAsked", "resolve-conflicts-asked "),
        ("ConflictsAsked", "resolve-conflicts-asked x"),
        ("ConflictsAsked", "resolve-conflicts-askedx"),
        ("ConflictsAsked", "resolve-conflicts"),
        ("FeedbackRead", "feedback-read"),
        ("FeedbackRead", "feedback-read "),
        ("FeedbackRead", "feedback-read 1"),
        ("FeedbackRead", "feedback-read 1 -5"),
        ("FeedbackRead", "feedback-read 1 0 "),
        ("FeedbackRead", "feedback-read 1 0 clean again"),
        ("FeedbackRead", "feedback-read 1 0 soon"),
        ("FeedbackRead", "feedback-read 1 0 Clean"),
        ("FeedbackRead", "feedback-read 1 00001"),
        ("FeedbackRead", "feedback-read 01 0"),
        ("FeedbackRead", "feedback-read +1 0"),
        ("FeedbackRead", "feedback-read soon"),
        ("FeedbackRead", "feedback-read 1 18446744073709551616"),
        ("FeedbackRead", "resume-read 1 0"),
        ("ClaimMoved", "claim-moved"),
        ("ClaimMoved", "claim-movedx"),
        ("ClaimMoved", "Claim-moved m"),
        ("ClaimMovedGivenUp", "claim-moved-given-up"),
        ("ClaimMovedGivenUp", "claim-moved-given-upx m"),
    ];

    #[test]
    fn every_form_is_tagged_with_one_of_the_eighteen_names_and_every_name_has_an_accepted_form() {
        assert_eq!(NAMES.len(), 18);
        for (tag, text) in ACCEPTED.iter().chain(LENIENT).chain(REJECTED) {
            assert!(NAMES.contains(tag), "{tag}: {text:?}");
        }
        for name in NAMES {
            assert!(ACCEPTED.iter().any(|(tag, _)| tag == name), "{name}");
            assert!(REJECTED.iter().any(|(tag, _)| tag == name), "{name}");
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
pub(crate) mod launch_forms {
    pub(crate) const NAMES: &[&str] = &[
        "LaunchSending",
        "LaunchSendingResumed",
        "LaunchPullRequest",
        "LaunchBase",
        "LaunchModel",
        "LaunchProvider",
        "LaunchResuming",
        "LaunchResending",
        "LaunchEndingSessions",
        "SandboxWaiting",
        "MachineWaiting",
        "MachineWaitOver",
        "LaunchTaken",
        "LaunchResent",
        "WorkspaceRequested",
        "WorkspaceCreated",
        "Approved",
        "ApprovalWithdrawn",
        "ApprovalRechecked",
        "ResumeByComment",
        "Builder",
        "StuckCommenting",
        "StuckStop",
        "StuckDetail",
        "QuestionsCommenting",
    ];

    pub(crate) const ACCEPTED: &[(&str, &str)] = &[
        ("Builder", "builder acme-build"),
        ("Builder", "builder b2"),
        ("LaunchSending", "launch-sending"),
        (
            "LaunchSendingResumed",
            "launch-sending resumed-from fac/853-1",
        ),
        ("LaunchSendingResumed", "launch-sending resumed-from "),
        ("LaunchSendingResumed", "launch-sending resumed-from a b"),
        (
            "LaunchPullRequest",
            "launch-pull-request fac/853-1 https://github.com/o/r/pull/9",
        ),
        ("LaunchPullRequest", "launch-pull-request fac/853-1"),
        ("LaunchPullRequest", "launch-pull-request "),
        ("LaunchPullRequest", "launch-pull-request fac/853-1 "),
        ("LaunchPullRequest", "launch-pull-request  u"),
        ("LaunchPullRequest", "launch-pull-request a b c"),
        ("LaunchBase", "launch-base release"),
        ("LaunchBase", "launch-base "),
        ("LaunchBase", "launch-base a b"),
        ("LaunchModel", "launch-model claude-sonnet-5-5"),
        ("LaunchModel", "launch-model "),
        ("LaunchModel", "launch-model x"),
        ("LaunchProvider", "launch-provider codex gpt-5.5-codex high"),
        ("LaunchProvider", "launch-provider claude opus low"),
        ("LaunchResuming", "launch-resuming fac/853-1"),
        ("LaunchResuming", "launch-resuming "),
        ("LaunchResuming", "launch-resuming a b"),
        ("LaunchResending", "launch-resending 0"),
        ("LaunchResending", "launch-resending 1"),
        ("LaunchResending", "launch-resending 18446744073709551615"),
        ("LaunchEndingSessions", "launch-ending-sessions"),
        ("SandboxWaiting", "sandbox-waiting"),
        ("MachineWaiting", "machine-waiting"),
        ("MachineWaitOver", "machine-wait-over"),
        ("LaunchTaken", "launch-taken 1"),
        ("LaunchTaken", "launch-taken "),
        ("LaunchTaken", "launch-taken soon"),
        ("LaunchResent", "launch-resent 0"),
        ("LaunchResent", "launch-resent "),
        ("LaunchResent", "launch-resent 00 x"),
        ("WorkspaceRequested", "workspace-requested o-r-853-1"),
        ("WorkspaceRequested", "workspace-requested "),
        ("WorkspaceRequested", "workspace-requested a b"),
        (
            "WorkspaceCreated",
            "workspace-created 4c1d2e3f-5a6b-4c7d-8e9f-0a1b2c3d4e5f",
        ),
        ("WorkspaceCreated", "workspace-created "),
        ("WorkspaceCreated", "workspace-created a b"),
        ("Approved", "approved 2026-12-02T08:52:27Z"),
        ("Approved", "approved "),
        ("Approved", "approved a b"),
        ("ApprovalWithdrawn", "approval-withdrawn"),
        ("ApprovalRechecked", "approval-rechecked"),
        ("ResumeByComment", "resume-by-comment"),
        ("StuckCommenting", "stuck-commenting"),
        ("StuckCommenting", "stuck-commenting 0"),
        ("StuckCommenting", "stuck-commenting 7340045757"),
        ("StuckCommenting", "stuck-commenting 18446744073709551615"),
        (
            "StuckStop",
            r#"stuck-stop {"code":"session-stuck","stop":{"reason":"said so"}}"#,
        ),
        ("StuckStop", "stuck-stop not json"),
        ("StuckStop", "stuck-stop "),
        ("StuckStop", "stuck-stop {\"a\":\n \"b c\"} "),
        ("StuckStop", "stuck-stop  {}\n"),
        ("StuckDetail", "stuck-detail refused: a b\nc"),
        ("StuckDetail", "stuck-detail "),
        ("StuckDetail", "stuck-detail  two spaces "),
        ("QuestionsCommenting", "questions-commenting"),
        ("QuestionsCommenting", "questions-commenting 0"),
        ("QuestionsCommenting", "questions-commenting 7340045757"),
        ("QuestionsCommenting", "questions-commenting "),
        ("QuestionsCommenting", "questions-commenting soon"),
        ("QuestionsCommenting", "questions-commenting 1 2"),
        ("QuestionsCommenting", "questions-commenting +5"),
        ("QuestionsCommenting", "questions-commenting 007"),
    ];

    pub(crate) const LENIENT: &[(&str, &str)] = &[
        ("StuckCommenting", "stuck-commenting +5"),
        ("StuckCommenting", "stuck-commenting 007"),
    ];

    pub(crate) const REJECTED: &[(&str, &str)] = &[
        ("Builder", "builder"),
        ("Builder", "builder "),
        ("Builder", "builder  acme-build"),
        ("Builder", "builder Acme"),
        ("Builder", "builder ../x"),
        ("Builder", "builder acme build"),
        ("Builder", "builderx acme"),
        ("LaunchSending", "launch-sending "),
        ("LaunchSending", "launch-sending x"),
        ("LaunchSending", "launch-sendingx"),
        ("LaunchSending", "Launch-sending"),
        ("LaunchSendingResumed", "launch-sending resumed-from"),
        ("LaunchSendingResumed", "launch-sending resumed-fromx a"),
        ("LaunchSendingResumed", "launch-sending  resumed-from a"),
        ("LaunchSendingResumed", "launch-sending Resumed-from a"),
        ("LaunchPullRequest", "launch-pull-request"),
        ("LaunchPullRequest", "launch-pull-requestx a b"),
        ("LaunchBase", "launch-base"),
        ("LaunchBase", "launch-basex a"),
        ("LaunchModel", "launch-model"),
        ("LaunchModel", "launch-modelx a"),
        ("LaunchModel", "Launch-model a"),
        ("LaunchProvider", "launch-provider"),
        ("LaunchProvider", "launch-provider codex"),
        ("LaunchProvider", "launch-provider codex gpt-5.5-codex"),
        ("LaunchProvider", "launch-provider codex gpt-5.5-codex "),
        ("LaunchProvider", "launch-provider codex  high"),
        (
            "LaunchProvider",
            "launch-provider codex gpt-5.5-codex high more",
        ),
        (
            "LaunchProvider",
            "launch-provider unknown gpt-5.5-codex high",
        ),
        ("LaunchProvider", "launch-provider gemini pro high"),
        ("LaunchProvider", "launch-provider Codex gpt-5.5-codex high"),
        (
            "LaunchProvider",
            "launch-providerx codex gpt-5.5-codex high",
        ),
        ("LaunchResuming", "launch-resuming"),
        ("LaunchResuming", "launch-resumingx a"),
        ("LaunchResending", "launch-resending"),
        ("LaunchResending", "launch-resending "),
        ("LaunchResending", "launch-resending 00"),
        ("LaunchResending", "launch-resending +0"),
        ("LaunchResending", "launch-resending -0"),
        ("LaunchResending", "launch-resending 0 "),
        ("LaunchResending", "launch-resending x"),
        ("LaunchResending", "launch-resending 18446744073709551616"),
        ("LaunchResending", "launch-resendingx 0"),
        ("LaunchEndingSessions", "launch-ending-sessions "),
        ("LaunchEndingSessions", "launch-ending-sessions 1"),
        ("LaunchEndingSessions", "launch-ending-sessionsx"),
        ("SandboxWaiting", "sandbox-waiting "),
        ("MachineWaiting", "machine-waiting "),
        ("MachineWaitOver", "machine-wait-over "),
        ("SandboxWaiting", "sandbox-waiting 1"),
        ("MachineWaiting", "machine-waiting 1"),
        ("MachineWaitOver", "machine-wait-over 1"),
        ("SandboxWaiting", "sandbox-waitingx"),
        ("MachineWaiting", "machine-waitingx"),
        ("MachineWaitOver", "machine-wait-overx"),
        ("LaunchTaken", "launch-taken"),
        ("LaunchTaken", "launch-takenx 1"),
        ("LaunchResent", "launch-resent"),
        ("LaunchResent", "launch-resentx 0"),
        ("WorkspaceRequested", "workspace-requested"),
        ("WorkspaceRequested", "workspace-requestedx a"),
        ("WorkspaceCreated", "workspace-created"),
        ("WorkspaceCreated", "workspace-createdx a"),
        ("Approved", "approved"),
        ("Approved", "approvedx 2026-12-02T08:52:27Z"),
        ("Approved", "Approved 2026-12-02T08:52:27Z"),
        ("ApprovalWithdrawn", "approval-withdrawn "),
        ("ApprovalWithdrawn", "approval-withdrawn x"),
        ("ApprovalWithdrawn", "approval-withdrawnx"),
        ("ApprovalRechecked", "approval-rechecked "),
        ("ApprovalRechecked", "approval-rechecked x"),
        ("ApprovalRechecked", "approval-recheckedx"),
        ("ResumeByComment", "resume-by-comment 1"),
        ("StuckCommenting", "stuck-commenting "),
        ("StuckCommenting", "stuck-commenting x"),
        ("StuckCommenting", "stuck-commenting -1"),
        ("StuckCommenting", "stuck-commenting 1 2"),
        ("StuckCommenting", "stuck-commenting 18446744073709551616"),
        ("StuckCommenting", "stuck-commentingx"),
        ("StuckCommenting", "stuck-commentingx 1"),
        ("StuckStop", "stuck-stop"),
        ("StuckStop", "stuck-stopx {}"),
        ("StuckDetail", "stuck-detail"),
        ("StuckDetail", "stuck-detailx a"),
        ("QuestionsCommenting", "questions-commentingx"),
        ("QuestionsCommenting", "questions-commentingx 1"),
        ("QuestionsCommenting", "Questions-commenting"),
    ];

    #[test]
    fn every_form_is_tagged_with_one_of_the_twenty_five_names_and_every_name_has_an_accepted_form()
    {
        assert_eq!(NAMES.len(), 25);
        for (tag, text) in ACCEPTED.iter().chain(LENIENT).chain(REJECTED) {
            assert!(NAMES.contains(tag), "{tag}: {text:?}");
        }
        for name in NAMES {
            assert!(ACCEPTED.iter().any(|(tag, _)| tag == name), "{name}");
            assert!(REJECTED.iter().any(|(tag, _)| tag == name), "{name}");
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
pub(crate) mod director_forms {
    pub(crate) const NAMES: &[&str] = &["DirectorAccepted", "DirectorAsked", "DirectorAnswered"];

    pub(crate) const ACCEPTED: &[(&str, &str)] = &[
        (
            "DirectorAccepted",
            "director-accepted rawphp__softfac__8__1",
        ),
        ("DirectorAccepted", "director-accepted o__r-2__1720__12"),
        ("DirectorAsked", r#"director-asked {"k":1,"questions":[]}"#),
        ("DirectorAnswered", r#"director-answered {"answers":[]}"#),
    ];

    pub(crate) const LENIENT: &[(&str, &str)] = &[];

    pub(crate) const REJECTED: &[(&str, &str)] = &[
        ("DirectorAsked", "director-asked"),
        ("DirectorAnswered", "director-answered"),
        ("DirectorAccepted", "director-accepted"),
        ("DirectorAccepted", "director-accepted "),
        ("DirectorAccepted", "director-accepted x"),
        ("DirectorAccepted", "director-accepted rawphp__softfac__8"),
        (
            "DirectorAccepted",
            "director-accepted rawphp__softfac__8__0",
        ),
        (
            "DirectorAccepted",
            "director-accepted rawphp__softfac__8__01",
        ),
        (
            "DirectorAccepted",
            "director-accepted Rawphp__softfac__8__1",
        ),
        (
            "DirectorAccepted",
            "director-accepted rawphp__softfac__8__1 x",
        ),
        (
            "DirectorAccepted",
            "director-accepted  rawphp__softfac__8__1",
        ),
        (
            "DirectorAccepted",
            "director-acceptedx rawphp__softfac__8__1",
        ),
        (
            "DirectorAccepted",
            "Director-accepted rawphp__softfac__8__1",
        ),
    ];

    #[test]
    fn every_form_is_tagged_with_the_one_name_and_the_name_has_an_accepted_and_a_rejected_form() {
        for (tag, text) in ACCEPTED.iter().chain(LENIENT).chain(REJECTED) {
            assert!(NAMES.contains(tag), "{tag}: {text:?}");
        }
        for name in NAMES {
            assert!(ACCEPTED.iter().any(|(tag, _)| tag == name), "{name}");
            assert!(REJECTED.iter().any(|(tag, _)| tag == name), "{name}");
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
pub(crate) mod council_forms {
    pub(crate) const NAMES: &[&str] = &[
        "CouncilFinding",
        "CouncilSaved",
        "CouncilRequested",
        "CouncilSeats",
        "CouncilMissing",
        "CouncilBase",
        "CouncilStarted",
        "CouncilEnded",
        "CouncilPosted",
        "CouncilShadowAsked",
        "CouncilShadowChosen",
        "CouncilShadowStarted",
        "CouncilShadowWhy",
        "GateSessionReviewer",
        "CouncilShadow",
    ];

    pub(crate) const ACCEPTED: &[(&str, &str)] = &[
        (
            "CouncilFinding",
            r#"council-finding 7 review c1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 {"site":{"path":"src/a.rs","line":3},"text":"no test pins the retry"}"#,
        ),
        (
            "CouncilFinding",
            r#"council-finding 12 shadow c30 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 {"site":null,"text":"the | split is lost"}"#,
        ),
        (
            "CouncilSaved",
            r#"council-saved 7 shadow 2 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 0a1b2c3d4e5f60718293a4b5c6d7e8f901234567 {"clean":false,"open":["c2"],"closed":["c1"],"settled":[{"id":"c3","login":"octocat","reason":"out of scope"}]}"#,
        ),
        (
            "CouncilSaved",
            r#"council-saved 7 review 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 0a1b2c3d4e5f60718293a4b5c6d7e8f901234567 {"clean":true,"open":[],"closed":[],"settled":[]}"#,
        ),
        (
            "CouncilRequested",
            r#"council-requested 1 2 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 machine workspace 1"#,
        ),
        (
            "CouncilSeats",
            r#"council-seats review 2 [{"lens":"correctness","model":"opus","effort":"high"},{"lens":"correctness","provider":"codex","model":"gpt-6","effort":""}]"#,
        ),
        (
            "CouncilSeats",
            r#"council-seats shadow 1 [{"lens":"intent","model":"opus","effort":"high"}]"#,
        ),
        (
            "CouncilMissing",
            r#"council-missing review 2 [{"provider":"grok","reason":"not signed in"}]"#,
        ),
        ("CouncilMissing", r#"council-missing shadow 1 []"#),
        (
            "CouncilMissing",
            r#"council-missing review 2 [{"provider":"codex","reason":"At limit"},{"provider":"grok","reason":"not signed in"}]"#,
        ),
        (
            "CouncilBase",
            r#"council-base 2 bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"#,
        ),
        ("CouncilStarted", r#"council-started 2"#),
        (
            "CouncilEnded",
            r#"council-ended 2 {"seats":[{"lens":"intent","model":"opus","effort":"high","ready":false,"win":"low","risk":"medium"}],"clean":false,"diff_facts":"3a00"}"#,
        ),
        (
            "CouncilEnded",
            r#"council-ended 2 {"seats":[{"lens":"intent","model":"opus","effort":"high","ready":false,"win":"low","risk":"medium"}],"clean":false,"diff_facts":null,"diff_facts_failed":"the diff's facts were too large to keep"}"#,
        ),
        ("CouncilPosted", r#"council-posted 2 99"#),
        (
            "CouncilShadowAsked",
            r#"council-shadow-asked 2 workspace bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb c1,c12"#,
        ),
        (
            "CouncilShadowAsked",
            r#"council-shadow-asked 2 workspace bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb - 00000000-0000-0000-0000-00000000005a"#,
        ),
        (
            "CouncilShadowAsked",
            r#"council-shadow-asked 2 workspace bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb -"#,
        ),
        ("CouncilShadowChosen", r#"council-shadow-chosen 2"#),
        ("CouncilShadowStarted", r#"council-shadow-started 2"#),
        ("CouncilShadowWhy", r#"council-shadow-why 2 "it is full""#),
        ("GateSessionReviewer", r#"gate-session-reviewer 2 council"#),
        (
            "GateSessionReviewer",
            r#"gate-session-reviewer 2 review-gate"#,
        ),
        (
            "CouncilShadow",
            r#"council-shadow 2 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 complete 99"#,
        ),
        (
            "CouncilShadow",
            r#"council-shadow 3 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 incomplete 100"#,
        ),
    ];

    pub(crate) const LENIENT: &[(&str, &str)] = &[
        (
            "CouncilFinding",
            r#"council-finding 7 review c1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 { "text": "t", "site": { "line": 3, "path": "a.rs" } }"#,
        ),
        (
            "CouncilSaved",
            r#"council-saved 7 review 2 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 0a1b2c3d4e5f60718293a4b5c6d7e8f901234567 {"settled":[],"closed":["c1"],"open":[],"clean":false}"#,
        ),
    ];

    pub(crate) const REJECTED: &[(&str, &str)] = &[
        (
            "CouncilFinding",
            r#"council-finding 07 review c1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 {"site":null,"text":"t"}"#,
        ),
        (
            "CouncilFinding",
            "council-finding 7 review c1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        (
            "CouncilFinding",
            r#"council-finding 7 review c0 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 {"site":null,"text":"t"}"#,
        ),
        (
            "CouncilSaved",
            r#"council-saved 7 gate 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 0a1b2c3d4e5f60718293a4b5c6d7e8f901234567 {"clean":false,"open":[],"closed":[],"settled":[]}"#,
        ),
        (
            "CouncilSaved",
            "council-saved 7 review 1 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 0a1b2c3d4e5f60718293a4b5c6d7e8f901234567 not json",
        ),
        (
            "CouncilRequested",
            r#"council-requested 1 2 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 machine workspace"#,
        ),
        (
            "CouncilRequested",
            r#"council-requested 1 2 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 machine workspace 0"#,
        ),
        (
            "CouncilRequested",
            r#"council-requested 1 2 abc machine workspace 1"#,
        ),
        (
            "CouncilRequested",
            r#"council-requested 01 2 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 machine workspace 1"#,
        ),
        (
            "CouncilShadowAsked",
            r#"council-shadow-asked 02 workspace bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb -"#,
        ),
        (
            "CouncilShadowAsked",
            r#"council-shadow-asked 2 workspace bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"#,
        ),
        (
            "CouncilShadowAsked",
            r#"council-shadow-asked 2 workspace main -"#,
        ),
        (
            "CouncilShadowAsked",
            r#"council-shadow-asked 2  bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb -"#,
        ),
        (
            "CouncilShadowAsked",
            r#"council-shadow-asked 2 workspace bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb c1,"#,
        ),
        (
            "CouncilShadowAsked",
            r#"council-shadow-asked 2 workspace bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb c01"#,
        ),
        (
            "CouncilShadowAsked",
            r#"council-shadow-asked 2 workspace bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb f1"#,
        ),
        (
            "CouncilShadowAsked",
            r#"council-shadow-asked 2 workspace bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb - 1"#,
        ),
        (
            "CouncilShadowAsked",
            r#"council-shadow-asked 2 workspace bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb - 00000000-0000-0000-0000-00000000005A"#,
        ),
        (
            "CouncilShadowAsked",
            r#"council-shadow-asked 2 workspace bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb - 00000000-0000-0000-0000-00000000005a 1"#,
        ),
        ("CouncilShadowChosen", r#"council-shadow-chosen"#),
        ("CouncilShadowChosen", r#"council-shadow-chosen 02"#),
        ("CouncilShadowChosen", r#"council-shadow-chosen 2 3"#),
        ("CouncilShadowStarted", r#"council-shadow-started"#),
        ("CouncilShadowStarted", r#"council-shadow-started 02"#),
        ("CouncilShadowStarted", r#"council-shadow-started 2 3"#),
        ("CouncilShadowWhy", r#"council-shadow-why 2"#),
        ("CouncilShadowWhy", r#"council-shadow-why 2 it"#),
        ("CouncilShadowWhy", r#"council-shadow-why 02 "it""#),
        ("GateSessionReviewer", r#"gate-session-reviewer"#),
        ("GateSessionReviewer", r#"gate-session-reviewer 2"#),
        ("GateSessionReviewer", r#"gate-session-reviewer 02 council"#),
        ("GateSessionReviewer", r#"gate-session-reviewer 2 shadow"#),
        (
            "GateSessionReviewer",
            r#"gate-session-reviewer 2 council 3"#,
        ),
        (
            "CouncilShadow",
            r#"council-shadow 2 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 done 99"#,
        ),
        (
            "CouncilShadow",
            r#"council-shadow 2 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 complete"#,
        ),
        (
            "CouncilShadow",
            r#"council-shadow 2 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 complete 0"#,
        ),
        (
            "CouncilShadow",
            r#"council-shadow 02 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 complete 99"#,
        ),
        ("CouncilShadow", r#"council-shadow 2 abc complete 99"#),
        (
            "CouncilShadow",
            r#"council-shadow 2 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 complete 99 1"#,
        ),
        ("CouncilStarted", r#"council-started"#),
        ("CouncilStarted", r#"council-started 2 3"#),
        (
            "CouncilStarted",
            r#"council-started 2 bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"#,
        ),
        ("CouncilSeats", r#"council-seats review 2 []"#),
        (
            "CouncilSeats",
            r#"council-seats review 2 {"seats":[{"lens":"intent","model":"opus","effort":"high"}],"missing":[{"provider":"grok","reason":"not signed in"}]}"#,
        ),
        ("CouncilMissing", r#"council-missing 2 []"#),
        ("CouncilMissing", r#"council-missing other 2 []"#),
        ("CouncilMissing", r#"council-missing review 02 []"#),
        ("CouncilMissing", r#"council-missing review 2"#),
        (
            "CouncilMissing",
            r#"council-missing review 2 [{"provider":"grok"}]"#,
        ),
        (
            "CouncilSeats",
            r#"council-seats 2 [{"lens":"intent","model":"opus","effort":"high"}]"#,
        ),
        (
            "CouncilSeats",
            r#"council-seats gate 2 [{"lens":"intent","model":"opus","effort":"high"}]"#,
        ),
        (
            "CouncilSeats",
            r#"council-seats review 02 [{"lens":"intent","model":"opus","effort":"high"}]"#,
        ),
        (
            "CouncilSeats",
            r#"council-seats review 2 [{"lens":"style","model":"opus","effort":"high"}]"#,
        ),
        (
            "CouncilSeats",
            r#"council-seats review 2 [{"lens":"6f1c2d3e-4a5b-4071-8293-a4b5c6d7e8f9","model":"opus","effort":"high"}]"#,
        ),
        ("CouncilBase", r#"council-base 2"#),
        ("CouncilBase", r#"council-base 2 main"#),
        (
            "CouncilBase",
            r#"council-base 02 bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"#,
        ),
        ("CouncilEnded", r#"council-ended 2"#),
        (
            "CouncilEnded",
            r#"council-ended 2 {"seats":[],"clean":false,"diff_facts":null}"#,
        ),
        (
            "CouncilEnded",
            r#"council-ended 2 {"seats":[{"lens":"intent","model":"opus","effort":"high","ready":false,"win":"low","risk":"medium"}],"clean":false,"diff_facts":"3a0"}"#,
        ),
        (
            "CouncilEnded",
            r#"council-ended 2 {"seats":[{"lens":"intent","model":"opus","effort":"high","ready":false,"win":"low","risk":"medium"}],"clean":false,"diff_facts":"3A00"}"#,
        ),
        ("CouncilPosted", r#"council-posted 2"#),
        ("CouncilPosted", r#"council-posted 2 0"#),
    ];

    #[test]
    fn every_form_is_tagged_with_one_of_the_names_and_every_name_has_an_accepted_and_a_rejected_form()
     {
        for (tag, text) in ACCEPTED.iter().chain(LENIENT).chain(REJECTED) {
            assert!(NAMES.contains(tag), "{tag}: {text:?}");
        }
        for name in NAMES {
            assert!(ACCEPTED.iter().any(|(tag, _)| tag == name), "{name}");
            assert!(REJECTED.iter().any(|(tag, _)| tag == name), "{name}");
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
pub(crate) mod merge_forms {
    pub(crate) const NAMES: &[&str] = &[
        "MergeWaiting",
        "MergeUnknown",
        "MergeHeld",
        "MergeSent",
        "MergeRecorded",
        "MergeCommented",
    ];

    pub(crate) const ACCEPTED: &[(&str, &str)] = &[
        (
            "MergeWaiting",
            "merge-waiting 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 the factory pause",
        ),
        (
            "MergeUnknown",
            "merge-unknown 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        (
            "MergeHeld",
            "merge-held 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 5 it changes the protected file .dw/config.yml.",
        ),
        (
            "MergeHeld",
            "merge-held 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 10 a review thread is unresolved.",
        ),
        (
            "MergeHeld",
            "merge-held 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 12 1 acceptance criterion needs a person.",
        ),
        (
            "MergeHeld",
            "merge-held 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 refused Pull Request is not mergeable",
        ),
        (
            "MergeHeld",
            "merge-held 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 refused ",
        ),
        (
            "MergeHeld",
            "merge-held 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 lost",
        ),
        (
            "MergeSent",
            "merge-sent 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        (
            "MergeRecorded",
            "merge-recorded 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 0a1b2c3d4e5f60718293a4b5c6d7e8f901234567",
        ),
        (
            "MergeCommented",
            "merge-commented 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
    ];

    pub(crate) const LENIENT: &[(&str, &str)] = &[];

    pub(crate) const REJECTED: &[(&str, &str)] = &[
        (
            "MergeWaiting",
            "merge-waiting 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        (
            "MergeWaiting",
            "merge-waiting 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 ",
        ),
        ("MergeWaiting", "merge-waiting main the factory pause"),
        ("MergeUnknown", "merge-unknown"),
        (
            "MergeUnknown",
            "merge-unknown 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1",
        ),
        (
            "MergeHeld",
            "merge-held 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        (
            "MergeHeld",
            "merge-held 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 0 words",
        ),
        (
            "MergeHeld",
            "merge-held 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 13 words",
        ),
        (
            "MergeHeld",
            "merge-held 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 05 words",
        ),
        (
            "MergeHeld",
            "merge-held 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 5",
        ),
        (
            "MergeHeld",
            "merge-held 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 refused",
        ),
        (
            "MergeHeld",
            "merge-held 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 lost again",
        ),
        ("MergeHeld", "merge-held main lost"),
        ("MergeSent", "merge-sent"),
        ("MergeSent", "merge-sent main"),
        (
            "MergeRecorded",
            "merge-recorded 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        (
            "MergeRecorded",
            "merge-recorded 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 main",
        ),
        (
            "MergeRecorded",
            "merge-recorded main 0a1b2c3d4e5f60718293a4b5c6d7e8f901234567",
        ),
        ("MergeCommented", "merge-commented"),
        (
            "MergeCommented",
            "merge-commented 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 9",
        ),
    ];

    #[test]
    fn every_form_is_tagged_with_one_of_the_names_and_every_name_has_an_accepted_and_a_rejected_form()
     {
        for (tag, text) in ACCEPTED.iter().chain(LENIENT).chain(REJECTED) {
            assert!(NAMES.contains(tag), "{tag}: {text:?}");
        }
        for name in NAMES {
            assert!(ACCEPTED.iter().any(|(tag, _)| tag == name), "{name}");
            assert!(REJECTED.iter().any(|(tag, _)| tag == name), "{name}");
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
pub(crate) mod queue_forms {
    pub(crate) const NAMES: &[&str] = &[
        "QueueJoined",
        "QueueBuilding",
        "QueueBuilt",
        "QueueResult",
        "QueueLeft",
        "QueueSentBack",
        "QueueOrdered",
        "QueueWindow",
        "QueueUnbuilt",
        "QueueSteppedOut",
        "QueueRefused",
        "QueueHeld",
        "QueueCleared",
    ];

    pub(crate) const ACCEPTED: &[(&str, &str)] = &[
        (
            "QueueJoined",
            "queue-joined 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 press",
        ),
        (
            "QueueJoined",
            "queue-joined 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 itself",
        ),
        (
            "QueueBuilding",
            "queue-building 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1",
        ),
        (
            "QueueBuilt",
            "queue-built 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 12 0a1b2c3d4e5f60718293a4b5c6d7e8f901234567 1b2c3d4e5f60718293a4b5c6d7e8f90123456789 2c3d4e5f60718293a4b5c6d7e8f901234567890a",
        ),
        (
            "QueueResult",
            "queue-result 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 passed",
        ),
        (
            "QueueResult",
            "queue-result 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 failed rust, web",
        ),
        (
            "QueueResult",
            "queue-result 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 no-result no checks after 60 minutes",
        ),
        (
            "QueueLeft",
            "queue-left 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 it was taken out",
        ),
        (
            "QueueOrdered",
            "queue-ordered 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 14,12 12,14 it fixes what 12 needs",
        ),
        (
            "QueueSentBack",
            "queue-sent-back 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 conflict",
        ),
        (
            "QueueSentBack",
            "queue-sent-back 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 checks rust",
        ),
        (
            "QueueSentBack",
            "queue-sent-back 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 checks https://github.com/o/r/actions/runs/7 rust",
        ),
        (
            "QueueWindow",
            "queue-window 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 2 1 2c3d4e5f60718293a4b5c6d7e8f901234567890a 0",
        ),
        (
            "QueueWindow",
            "queue-window 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 2 1 2c3d4e5f60718293a4b5c6d7e8f901234567890a 1 1b2c3d4e5f60718293a4b5c6d7e8f90123456789 [\"web tests\",\"rust\"]",
        ),
        (
            "QueueUnbuilt",
            "queue-unbuilt 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 conflict",
        ),
        (
            "QueueUnbuilt",
            "queue-unbuilt 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 nothing",
        ),
        (
            "QueueUnbuilt",
            "queue-unbuilt 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 refused Resource not accessible",
        ),
        (
            "QueueSteppedOut",
            "queue-stepped-out 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 failed [\"rust\"]",
        ),
        (
            "QueueSteppedOut",
            "queue-stepped-out 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 beside 14",
        ),
        (
            "QueueSteppedOut",
            "queue-stepped-out 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 tip-red [\"rust\"]",
        ),
        (
            "QueueSteppedOut",
            "queue-stepped-out 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 unanswered",
        ),
        (
            "QueueHeld",
            "queue-held 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 3 sent-back-twice It waits for you",
        ),
        (
            "QueueHeld",
            "queue-held 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 3 nothing-to-merge It waits for you",
        ),
        (
            "QueueHeld",
            "queue-held 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 3 build-refused It waits for you",
        ),
        (
            "QueueHeld",
            "queue-held 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 3 merge-refused It waits for you",
        ),
        (
            "QueueHeld",
            "queue-held 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 3 answer-lost It waits for you",
        ),
        (
            "QueueHeld",
            "queue-held 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 3 no-landing It waits for you",
        ),
        (
            "QueueHeld",
            "queue-held 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 3 other-tree It waits for you",
        ),
        (
            "QueueRefused",
            "queue-refused 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 3 9a8b7c6d5e4f30211203f4e5d6c7b8a901234567 Base branch was modified",
        ),
        (
            "QueueCleared",
            "queue-cleared 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 3",
        ),
    ];

    pub(crate) const REJECTED: &[(&str, &str)] = &[
        ("QueueJoined", "queue-joined"),
        (
            "QueueJoined",
            "queue-joined 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        (
            "QueueJoined",
            "queue-joined 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 ",
        ),
        (
            "QueueJoined",
            "queue-joined 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 someone",
        ),
        (
            "QueueJoined",
            "queue-joined 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 press again",
        ),
        ("QueueJoined", "queue-joined main press"),
        (
            "QueueBuilding",
            "queue-building 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        (
            "QueueBuilding",
            "queue-building 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 0",
        ),
        (
            "QueueBuilding",
            "queue-building 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 01",
        ),
        (
            "QueueBuilding",
            "queue-building 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 2",
        ),
        ("QueueBuilding", "queue-building main 1"),
        (
            "QueueBuilt",
            "queue-built 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 0a1b2c3d4e5f60718293a4b5c6d7e8f901234567 1b2c3d4e5f60718293a4b5c6d7e8f90123456789",
        ),
        (
            "QueueBuilt",
            "queue-built 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 0a1b2c3d4e5f60718293a4b5c6d7e8f901234567 1b2c3d4e5f60718293a4b5c6d7e8f90123456789 main",
        ),
        (
            "QueueBuilt",
            "queue-built 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 0a1b2c3d4e5f60718293a4b5c6d7e8f901234567 tree 2c3d4e5f60718293a4b5c6d7e8f901234567890a",
        ),
        (
            "QueueBuilt",
            "queue-built 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 main 1b2c3d4e5f60718293a4b5c6d7e8f90123456789 2c3d4e5f60718293a4b5c6d7e8f901234567890a",
        ),
        (
            "QueueBuilt",
            "queue-built main 1 0a1b2c3d4e5f60718293a4b5c6d7e8f901234567 1b2c3d4e5f60718293a4b5c6d7e8f90123456789 2c3d4e5f60718293a4b5c6d7e8f901234567890a",
        ),
        (
            "QueueBuilt",
            "queue-built 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 0 0a1b2c3d4e5f60718293a4b5c6d7e8f901234567 1b2c3d4e5f60718293a4b5c6d7e8f90123456789 2c3d4e5f60718293a4b5c6d7e8f901234567890a",
        ),
        (
            "QueueBuilt",
            "queue-built 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 0a1b2c3d4e5f60718293a4b5c6d7e8f901234567 1b2c3d4e5f60718293a4b5c6d7e8f90123456789 2c3d4e5f60718293a4b5c6d7e8f901234567890a 2c3d4e5f60718293a4b5c6d7e8f901234567890a",
        ),
        (
            "QueueResult",
            "queue-result 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 passed",
        ),
        (
            "QueueResult",
            "queue-result 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 0 passed",
        ),
        (
            "QueueResult",
            "queue-result 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1",
        ),
        (
            "QueueResult",
            "queue-result 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 passed rust",
        ),
        (
            "QueueResult",
            "queue-result 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 failed",
        ),
        (
            "QueueResult",
            "queue-result 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 failed ",
        ),
        (
            "QueueResult",
            "queue-result 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 no-result",
        ),
        (
            "QueueResult",
            "queue-result 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 no-result ",
        ),
        ("QueueResult", "queue-result main 1 passed"),
        (
            "QueueLeft",
            "queue-left 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        (
            "QueueLeft",
            "queue-left 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 ",
        ),
        ("QueueLeft", "queue-left main it was taken out"),
        ("QueueOrdered", "queue-ordered main 14,12 12,14 small"),
        (
            "QueueOrdered",
            "queue-ordered 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 14,12 12,14",
        ),
        (
            "QueueOrdered",
            "queue-ordered 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 14,12 12,14 ",
        ),
        (
            "QueueOrdered",
            "queue-ordered 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 14,12 12,13 small",
        ),
        (
            "QueueOrdered",
            "queue-ordered 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 14,14 14,14 small",
        ),
        (
            "QueueOrdered",
            "queue-ordered 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 0,12 12,0 small",
        ),
        (
            "QueueOrdered",
            "queue-ordered 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 14,,12 12,14 small",
        ),
        (
            "QueueOrdered",
            "queue-ordered 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 014,12 12,14 small",
        ),
        (
            "QueueSentBack",
            "queue-sent-back 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        (
            "QueueSentBack",
            "queue-sent-back 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 conflict rust",
        ),
        (
            "QueueSentBack",
            "queue-sent-back 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 checks",
        ),
        (
            "QueueSentBack",
            "queue-sent-back 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 checks ",
        ),
        ("QueueSentBack", "queue-sent-back main conflict"),
        (
            "QueueWindow",
            "queue-window 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 2 1 2c3d4e5f60718293a4b5c6d7e8f901234567890a",
        ),
        (
            "QueueWindow",
            "queue-window 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 0 1 2c3d4e5f60718293a4b5c6d7e8f901234567890a 0",
        ),
        (
            "QueueWindow",
            "queue-window 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 2 01 2c3d4e5f60718293a4b5c6d7e8f901234567890a 0",
        ),
        (
            "QueueWindow",
            "queue-window 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 2 1 main 0",
        ),
        (
            "QueueWindow",
            "queue-window main 2 1 2c3d4e5f60718293a4b5c6d7e8f901234567890a 0",
        ),
        (
            "QueueWindow",
            "queue-window 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 2 1 2c3d4e5f60718293a4b5c6d7e8f901234567890a x",
        ),
        (
            "QueueWindow",
            "queue-window 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 2 1 2c3d4e5f60718293a4b5c6d7e8f901234567890a 0 1b2c3d4e5f60718293a4b5c6d7e8f90123456789",
        ),
        (
            "QueueWindow",
            "queue-window 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 2 1 2c3d4e5f60718293a4b5c6d7e8f901234567890a 0 1b2c3d4e5f60718293a4b5c6d7e8f90123456789 rust",
        ),
        (
            "QueueWindow",
            "queue-window 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 2 1 2c3d4e5f60718293a4b5c6d7e8f901234567890a 0 1b2c3d4e5f60718293a4b5c6d7e8f90123456789 []",
        ),
        (
            "QueueWindow",
            "queue-window 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 2 1 2c3d4e5f60718293a4b5c6d7e8f901234567890a 0 1b2c3d4e5f60718293a4b5c6d7e8f90123456789 [ \"rust\"]",
        ),
        (
            "QueueWindow",
            "queue-window 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 2 1 2c3d4e5f60718293a4b5c6d7e8f901234567890a 0 tree [\"rust\"]",
        ),
        (
            "QueueUnbuilt",
            "queue-unbuilt 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1",
        ),
        (
            "QueueUnbuilt",
            "queue-unbuilt 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 0 conflict",
        ),
        (
            "QueueUnbuilt",
            "queue-unbuilt 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 conflict rust",
        ),
        (
            "QueueUnbuilt",
            "queue-unbuilt 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 refused",
        ),
        (
            "QueueUnbuilt",
            "queue-unbuilt 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 refused ",
        ),
        ("QueueUnbuilt", "queue-unbuilt main 1 conflict"),
        (
            "QueueSteppedOut",
            "queue-stepped-out 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 failed",
        ),
        (
            "QueueSteppedOut",
            "queue-stepped-out 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 failed []",
        ),
        (
            "QueueSteppedOut",
            "queue-stepped-out 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 beside",
        ),
        (
            "QueueSteppedOut",
            "queue-stepped-out 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 beside 0",
        ),
        (
            "QueueSteppedOut",
            "queue-stepped-out 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 beside 014",
        ),
        (
            "QueueSteppedOut",
            "queue-stepped-out 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 unanswered ",
        ),
        (
            "QueueSteppedOut",
            "queue-stepped-out 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 1 unanswered 14",
        ),
        (
            "QueueSteppedOut",
            "queue-stepped-out 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 0 beside 14",
        ),
        ("QueueSteppedOut", "queue-stepped-out main 1 beside 14"),
        (
            "QueueRefused",
            "queue-refused 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 3 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        (
            "QueueRefused",
            "queue-refused 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 3 main Base branch was modified",
        ),
        (
            "QueueRefused",
            "queue-refused 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 0 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 Base branch was modified",
        ),
        (
            "QueueHeld",
            "queue-held 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 3 answer-lost",
        ),
        (
            "QueueHeld",
            "queue-held 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 3 answer-lost ",
        ),
        (
            "QueueHeld",
            "queue-held 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 3 bored It waits for you",
        ),
        (
            "QueueHeld",
            "queue-held 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 0 answer-lost It waits for you",
        ),
        (
            "QueueHeld",
            "queue-held main 3 answer-lost It waits for you",
        ),
        (
            "QueueCleared",
            "queue-cleared 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567",
        ),
        (
            "QueueCleared",
            "queue-cleared 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 0",
        ),
        (
            "QueueCleared",
            "queue-cleared 4f1c2d3e4a5b60718293a4b5c6d7e8f901234567 3 4",
        ),
        ("QueueCleared", "queue-cleared main 3"),
    ];

    #[test]
    fn every_form_is_tagged_with_one_of_the_names_and_every_name_has_an_accepted_and_a_rejected_form()
     {
        for (tag, text) in ACCEPTED.iter().chain(REJECTED) {
            assert!(NAMES.contains(tag), "{tag}: {text:?}");
        }
        for name in NAMES {
            assert!(ACCEPTED.iter().any(|(tag, _)| tag == name), "{name}");
            assert!(REJECTED.iter().any(|(tag, _)| tag == name), "{name}");
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
pub(crate) mod send_forms {
    pub(crate) const NAMES: &[&str] = &[
        "SendIntent",
        "SendRefused",
        "SendTyped",
        "TurnRead",
        "ResultLineReminding",
        "ResultLineReminded",
        "InterruptionSent",
        "RateLimitedSent",
        "ServerErrorRetry",
        "AgentDiedResumed",
        "ForwardWait",
        "ForwardWaitCancelled",
        "CommentsUnreadFrom",
        "CommentRefused",
        "CommentDropped",
        "BodyEditRefused",
        "BodyEditDropped",
        "BodyEditForwarded",
        "ClaimRepairedFinished",
        "ClaimRepairedReleased",
        "ClaimAssigning",
        "TurnModeRelay",
    ];

    pub(crate) const ACCEPTED: &[(&str, &str)] = &[
        ("SendIntent", "send-intent forward-comment c1 2"),
        (
            "SendIntent",
            "send-intent forward-body-edit body-edit-forwarded 2026-12-02T09:10:00Z 0",
        ),
        ("SendIntent", "send-intent a 0"),
        ("SendIntent", "send-intent a 18446744073709551615"),
        ("SendIntent", "send-intent  5"),
        ("SendIntent", "send-intent a b 5"),
        ("SendIntent", "send-intent a  5"),
        ("SendRefused", "send-refused forward-comment c1"),
        ("SendRefused", "send-refused "),
        ("SendRefused", "send-refused a b"),
        ("SendRefused", "send-refused a "),
        ("SendTyped", "send-typed forward-comment c1"),
        ("SendTyped", "send-typed "),
        ("SendTyped", "send-typed a b"),
        ("TurnRead", "turn-read 0"),
        ("TurnRead", "turn-read 3"),
        ("TurnRead", "turn-read 18446744073709551615"),
        ("ResultLineReminding", "result-line-reminding 0"),
        ("ResultLineReminding", "result-line-reminding 2"),
        ("ResultLineReminding", "result-line-reminding 4294967295"),
        ("ResultLineReminding", "result-line-reminding 4294967296"),
        (
            "ResultLineReminding",
            "result-line-reminding 18446744073709551615",
        ),
        ("ResultLineReminded", "result-line-reminded"),
        ("InterruptionSent", "interruption-sent 0"),
        ("InterruptionSent", "interruption-sent 1"),
        ("InterruptionSent", "interruption-sent 4294967295"),
        ("RateLimitedSent", "rate-limited-sent 0"),
        ("RateLimitedSent", "rate-limited-sent 2"),
        ("RateLimitedSent", "rate-limited-sent 4294967295"),
        ("ServerErrorRetry", "server-error-retry 1 of 12 turn 1"),
        ("ServerErrorRetry", "server-error-retry 12 of 12 turn 0"),
        (
            "ServerErrorRetry",
            "server-error-retry 7 of 12 turn 18446744073709551615",
        ),
        ("ServerErrorRetry", "server-error-retry 1 of 11 turn 1"),
        ("ServerErrorRetry", "server-error-retry 10 of 10 turn 3"),
        ("AgentDiedResumed", "agent-died-resumed 0"),
        ("AgentDiedResumed", "agent-died-resumed 2"),
        ("AgentDiedResumed", "agent-died-resumed 4294967295"),
        ("ForwardWait", "forward-wait 0"),
        ("ForwardWait", "forward-wait 2"),
        ("ForwardWait", "forward-wait 4294967295"),
        ("ForwardWaitCancelled", "forward-wait-cancelled 0"),
        ("ForwardWaitCancelled", "forward-wait-cancelled 2"),
        ("ForwardWaitCancelled", "forward-wait-cancelled 4294967295"),
        ("CommentsUnreadFrom", "comments-unread-from 0"),
        ("CommentsUnreadFrom", "comments-unread-from 1790000000000"),
        (
            "CommentsUnreadFrom",
            "comments-unread-from 18446744073709551615",
        ),
        ("CommentRefused", "comment-refused 7340045757"),
        ("CommentRefused", "comment-refused "),
        ("CommentRefused", "comment-refused a b"),
        ("CommentRefused", "comment-refused  7"),
        ("CommentDropped", "comment-dropped 7340045757"),
        ("CommentDropped", "comment-dropped x"),
        ("CommentDropped", "comment-dropped é"),
        ("BodyEditRefused", "body-edit-refused 2026-12-02T09:10:00Z"),
        ("BodyEditRefused", "body-edit-refused "),
        ("BodyEditRefused", "body-edit-refused a b"),
        ("BodyEditDropped", "body-edit-dropped 2026-12-02T09:10:00Z"),
        ("BodyEditDropped", "body-edit-dropped "),
        ("BodyEditDropped", "body-edit-dropped a b"),
        (
            "BodyEditForwarded",
            "body-edit-forwarded 2026-12-02T09:10:00Z",
        ),
        ("BodyEditForwarded", "body-edit-forwarded "),
        ("BodyEditForwarded", "body-edit-forwarded a b"),
        ("BodyEditForwarded", "body-edit-forwarded  x"),
        ("ClaimRepairedFinished", "claim-repaired finished"),
        ("ClaimRepairedReleased", "claim-repaired released"),
        ("ClaimAssigning", "claim-assigning"),
        ("TurnModeRelay", "turn-mode relay"),
    ];

    pub(crate) const LENIENT: &[(&str, &str)] = &[
        ("SendIntent", "send-intent a +5"),
        ("SendIntent", "send-intent a 05"),
        ("SendIntent", "send-intent a 00"),
    ];

    pub(crate) const REJECTED: &[(&str, &str)] = &[
        ("SendIntent", "send-intent"),
        ("SendIntent", "send-intent "),
        ("SendIntent", "send-intent 5"),
        ("SendIntent", "send-intent a"),
        ("SendIntent", "send-intent a "),
        ("SendIntent", "send-intent a -1"),
        ("SendIntent", "send-intent a x"),
        ("SendIntent", "send-intent a 5 "),
        ("SendIntent", "send-intent a 18446744073709551616"),
        ("SendIntent", "send-intentx a 5"),
        ("SendIntent", "Send-intent a 5"),
        ("SendRefused", "send-refused"),
        ("SendRefused", "send-refusedx a"),
        ("SendTyped", "send-typed"),
        ("SendTyped", "send-typedx a"),
        ("TurnRead", "turn-read"),
        ("TurnRead", "turn-read "),
        ("TurnRead", "turn-read 007"),
        ("TurnRead", "turn-read 00"),
        ("TurnRead", "turn-read +1"),
        ("TurnRead", "turn-read -1"),
        ("TurnRead", "turn-read 1 "),
        ("TurnRead", "turn-read  1"),
        ("TurnRead", "turn-read x"),
        ("TurnRead", "turn-read 18446744073709551616"),
        ("TurnRead", "turn-readx 1"),
        ("TurnRead", "Turn-read 1"),
        ("ResultLineReminding", "result-line-reminding"),
        ("ResultLineReminding", "result-line-reminding "),
        ("ResultLineReminding", "result-line-reminding 02"),
        ("ResultLineReminding", "result-line-reminding x"),
        (
            "ResultLineReminding",
            "result-line-reminding 18446744073709551616",
        ),
        ("ResultLineReminding", "result-line-reminding5"),
        ("ResultLineReminding", "result-line-reminding 5 "),
        ("ResultLineReminding", "result-line-reminding  5"),
        ("ResultLineReminded", "result-line-reminded "),
        ("ResultLineReminded", "result-line-reminded x"),
        ("ResultLineReminded", "result-line-remindedx"),
        ("InterruptionSent", "interruption-sent"),
        ("InterruptionSent", "interruption-sent +1"),
        ("InterruptionSent", "interruption-sent 1 "),
        ("InterruptionSent", "interruption-sent 4294967296"),
        ("InterruptionSent", "interruption-sentx 1"),
        ("RateLimitedSent", "rate-limited-sent"),
        ("RateLimitedSent", "rate-limited-sent 02"),
        ("RateLimitedSent", "rate-limited-sent x"),
        ("RateLimitedSent", "rate-limited-sent 4294967296"),
        ("ServerErrorRetry", "server-error-retry"),
        ("ServerErrorRetry", "server-error-retry "),
        ("ServerErrorRetry", "server-error-retry 1 of 12"),
        ("ServerErrorRetry", "server-error-retry 1 of 12 turn"),
        ("ServerErrorRetry", "server-error-retry 1 of 12 turn "),
        ("ServerErrorRetry", "server-error-retry 1 of 12 turn 1 "),
        ("ServerErrorRetry", "server-error-retry 1 of 12 turn 01"),
        ("ServerErrorRetry", "server-error-retry 1 of 12 turn x"),
        ("ServerErrorRetry", "server-error-retry 01 of 12 turn 1"),
        ("ServerErrorRetry", "server-error-retry 0 of 12 turn 1"),
        ("ServerErrorRetry", "server-error-retry 13 of 12 turn 1"),
        ("ServerErrorRetry", "server-error-retry 11 of 10 turn 1"),
        ("ServerErrorRetry", "server-error-retry 0 of 0 turn 1"),
        ("ServerErrorRetry", "server-error-retry 1 of 0 turn 1"),
        ("ServerErrorRetry", "server-error-retry 1 of 012 turn 1"),
        ("ServerErrorRetry", "server-error-retry 1  of 12 turn 1"),
        ("ServerErrorRetry", "server-error-retry 1 of 12  turn 1"),
        (
            "ServerErrorRetry",
            "server-error-retry 1 of 12 turn 18446744073709551616",
        ),
        ("ServerErrorRetry", "server-error-retryx 1 of 12 turn 1"),
        ("AgentDiedResumed", "agent-died-resumed"),
        ("AgentDiedResumed", "agent-died-resumed -1"),
        ("AgentDiedResumed", "agent-died-resumed 4294967296"),
        ("ForwardWait", "forward-wait"),
        ("ForwardWait", "forward-wait "),
        ("ForwardWait", "forward-wait 007"),
        ("ForwardWait", "forward-wait -1"),
        ("ForwardWait", "forward-wait 1 "),
        ("ForwardWait", "forward-wait x"),
        ("ForwardWait", "forward-wait 4294967296"),
        ("ForwardWait", "forward-waitx 1"),
        ("ForwardWaitCancelled", "forward-wait-cancelledx 1"),
        ("ForwardWaitCancelled", "forward-wait-cancelled"),
        ("ForwardWaitCancelled", "forward-wait-cancelled "),
        ("ForwardWaitCancelled", "forward-wait-cancelled 02"),
        ("ForwardWaitCancelled", "forward-wait-cancelled x"),
        ("ForwardWaitCancelled", "forward-wait-cancelled 2 "),
        ("ForwardWaitCancelled", "forward-wait-cancelled 4294967296"),
        ("CommentsUnreadFrom", "comments-unread-from"),
        ("CommentsUnreadFrom", "comments-unread-from "),
        ("CommentsUnreadFrom", "comments-unread-from 01"),
        ("CommentsUnreadFrom", "comments-unread-from -1"),
        ("CommentsUnreadFrom", "comments-unread-from 1 "),
        ("CommentsUnreadFrom", "comments-unread-from x"),
        ("CommentsUnreadFrom", "comments-unread-fromx 1"),
        (
            "CommentsUnreadFrom",
            "comments-unread-from 18446744073709551616",
        ),
        ("CommentRefused", "comment-refused"),
        ("CommentRefused", "comment-refusedx 1"),
        ("CommentDropped", "comment-dropped"),
        ("CommentDropped", "comment-dropped "),
        ("CommentDropped", "comment-dropped a b"),
        ("CommentDropped", "comment-dropped  a"),
        ("CommentDropped", "comment-dropped a "),
        ("CommentDropped", "comment-dropped a\tb"),
        ("CommentDropped", "comment-dropped a\nb"),
        ("CommentDropped", "comment-dropped a\u{7}b"),
        ("CommentDropped", "comment-dropped a\u{a0}b"),
        ("CommentDropped", "comment-droppedx 1"),
        ("BodyEditRefused", "body-edit-refused"),
        ("BodyEditRefused", "body-edit-refusedx a"),
        ("BodyEditDropped", "body-edit-dropped"),
        ("BodyEditDropped", "body-edit-droppedx a"),
        ("BodyEditForwarded", "body-edit-forwarded"),
        ("BodyEditForwarded", "body-edit-forwardedx a"),
        ("ClaimRepairedFinished", "claim-repaired finished "),
        ("ClaimRepairedFinished", "claim-repaired Finished"),
        ("ClaimRepairedFinished", "claim-repaired"),
        ("ClaimRepairedReleased", "claim-repaired released "),
        ("ClaimRepairedReleased", "claim-repaired  released"),
        ("ClaimRepairedReleased", "claim-repaired x"),
        ("ClaimAssigning", "claim-assigning "),
        ("ClaimAssigning", "claim-assigning x"),
        ("ClaimAssigning", "claim-assigningx"),
        ("TurnModeRelay", "turn-mode"),
        ("TurnModeRelay", "turn-mode relay "),
        ("TurnModeRelay", "turn-mode headless"),
        ("TurnModeRelay", "turn-mode  relay"),
        ("TurnModeRelay", "Turn-mode relay"),
    ];

    #[test]
    fn every_form_is_tagged_with_one_of_the_twenty_two_names_and_every_name_has_an_accepted_form() {
        assert_eq!(NAMES.len(), 22);
        for (tag, text) in ACCEPTED.iter().chain(LENIENT).chain(REJECTED) {
            assert!(NAMES.contains(tag), "{tag}: {text:?}");
        }
        for name in NAMES {
            assert!(ACCEPTED.iter().any(|(tag, _)| tag == name), "{name}");
            assert!(REJECTED.iter().any(|(tag, _)| tag == name), "{name}");
        }
    }
}
