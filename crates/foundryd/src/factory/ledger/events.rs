//! The events a run's ledger holds.
//!
//! Ported from the runner's `src/ledger/events.ts`. Each event is a typed value that writes
//! the runner's `event` and `data`: the same names, the same fields in the same order, `null`
//! where the runner writes `null`, and a field the runner leaves out when absent left out here
//! too. The runner's `docs/reference/ledger.md` (softfac's) is the spec of both. One addition is
//! Foundry's own: a `checks_read` of an attempt gated in CI also carries each check's
//! `conclusion` and `url` ([`CheckRead`]), after the runner's fields, and no other read does.
//!
//! The store keeps an event's `data` and cause as JSON objects whose keys are sorted (the
//! `run_event` record says so). The runner's key order is [`FIELDS`], [`RESUMED_FROM_FIELDS`],
//! [`CHECK_FIELDS`] and [`CAUSE_FIELDS`], and
//! [`read::runner_line`](super::read::runner_line) writes a stored event in it.
//!
//! A [`Cause`] says which part of the factory wrote an event and why. Its text is cleaned and
//! cut as the runner's `makeCause` and `causeObject` do, so no text from a comment, a prompt
//! or a session reaches a cause whole; the ledger hides secrets in it first.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use foundry_proto::factory::RunEvent;
pub use foundry_proto::factory::{PrEnd, RunOutcome as Outcome};

use crate::factory::lifecycle::State;

/// Which part of the factory wrote an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CauseStep {
    Start,
    Watch,
    Forward,
    Advance,
    Gate,
    Pass,
    Retro,
    Operator,
}

/// What an `error` event was about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ErrorKind {
    Github,
    Tracker,
    T3,
    Git,
    Gate,
    Ledger,
    Config,
}

/// One required check in a `checks_read` event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckRead {
    pub name: String,
    pub state: String,
    /// The run's result as GitHub gave it, on a read of an attempt gated in CI, whose results
    /// comment lists it. Absent on any other read, and then not written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conclusion: Option<String>,
    /// The link to the run, on the same reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// The earlier run and branch a launch carried on from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResumedFrom {
    pub run: String,
    pub branch: String,
}

/// A provider option a launch sent with its model, such as a reasoning effort.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelOption {
    pub id: String,
    pub value: OptionValue,
}

/// The value of a [`ModelOption`]: text or a flag.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OptionValue {
    Text(String),
    Flag(bool),
}

/// Something that happened in a run, written as the runner's `{ event, data }`. The variants
/// and their fields are in the runner's order, which is the order they are written in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum Event {
    Claimed {
        machine: String,
        github_user: String,
    },
    TriageResult {
        passed: bool,
        reasons: Vec<String>,
    },
    QuestionsPosted {
        questions: String,
    },
    AnswerReceived {
        comment_id: Option<String>,
        body_edited: bool,
    },
    SessionLaunched {
        thread_id: String,
        worktree: Option<String>,
        branch: Option<String>,
        model_instance: Option<String>,
        model: Option<String>,
        model_options: Option<Vec<ModelOption>>,
        resumed_from: Option<ResumedFrom>,
        /// The branch the run lands on. Left out when absent, as the runner's older lines are.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<String>,
        /// The issue's title at the launch. Left out when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    CommentForwarded {
        comment_id: String,
    },
    CommentFloor {
        at: String,
    },
    FeedbackLeft {
        items: Vec<String>,
        since_ms: u64,
    },
    SessionInterrupted {
        resumes: u32,
        relaunch: bool,
        run_ordinal: Option<u32>,
        branch: Option<String>,
        t3_error: Option<String>,
        ended_in_pass: u64,
    },
    SessionRateLimited {
        run_ordinal: u32,
        branch: Option<String>,
        resumes: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    SessionPaused {
        run_ordinal: Option<u32>,
    },
    StopRequested {
        by: String,
    },
    StepChanged {
        step: String,
    },
    PrOpened {
        pr: u64,
        url: String,
    },
    PrLeft {
        pr: u64,
        url: String,
    },
    PrAdopted {
        pr: u64,
        branch: String,
        run: String,
    },
    BranchBound {
        pr: u64,
        branch: String,
    },
    PrSetDraft {
        pr: u64,
    },
    PrReadyOutside {
        pr: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },
    GateCommand {
        attempt: u32,
        command: String,
        exit_code: i32,
        duration_ms: u64,
    },
    GateSentBack {
        attempt: u32,
        run_ordinal: u32,
    },
    GateCheckout {
        attempt: u32,
        dir: String,
        sha: String,
        base_sha: String,
    },
    GateFinished {
        attempt: u32,
        total_ms: u64,
    },
    GateRegate {
        sha: String,
        base_sha: String,
        previous_base_sha: String,
        /// GitHub said the pull request conflicts with its base. Written only when true.
        #[serde(default, skip_serializing_if = "is_false")]
        conflict: bool,
    },
    RegateRelaunching {
        attempt: u32,
        branch: String,
        message: String,
    },
    FeedbackRelaunching {
        n: u32,
        branch: String,
        items: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        left: Vec<String>,
        message: String,
    },
    FeedbackForwarding {
        n: u32,
        run_ordinal: Option<u32>,
        items: Vec<String>,
        message: String,
    },
    GateCleanupFailed {
        dir: String,
        error: String,
    },
    WorktreeRemoved {
        path: String,
    },
    WorktreeRemoveFailed {
        path: String,
        error: String,
    },
    ChecksRead {
        sha: String,
        checks: Vec<CheckRead>,
    },
    StateChanged {
        #[serde(with = "state_name")]
        from: State,
        #[serde(with = "state_name")]
        to: State,
    },
    Stuck {
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        commits_ahead: Option<u32>,
    },
    Error {
        step: CauseStep,
        kind: ErrorKind,
        message: String,
    },
    /// The run's last event. The ledger fills in `total_ms` and `gate_attempts` itself.
    Finished {
        outcome: Outcome,
        total_ms: u64,
        gate_attempts: u32,
        review_cycles: Option<u32>,
        pr_url: Option<String>,
        pr_end: Option<PrEnd>,
    },
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// A [`State`] written by its name, `needs-info`, as the runner writes a state.
mod state_name {
    use serde::{Deserialize, Deserializer, Serializer};

    use crate::factory::lifecycle::State;

    pub fn serialize<S: Serializer>(state: &State, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(state.name())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<State, D::Error> {
        let name = String::deserialize(d)?;
        State::from_name(&name)
            .ok_or_else(|| serde::de::Error::custom(format!("{name:?} is not a state")))
    }
}

/// The names of the events that the ledger's readers look for, each spelled once. [`Event::name`]
/// and [`FIELDS`] use them, so a rename reaches every reader.
pub mod names {
    pub const CLAIMED: &str = "claimed";
    pub const TRIAGE_RESULT: &str = "triage_result";
    pub const QUESTIONS_POSTED: &str = "questions_posted";
    pub const ANSWER_RECEIVED: &str = "answer_received";
    pub const SESSION_LAUNCHED: &str = "session_launched";
    pub const COMMENT_FORWARDED: &str = "comment_forwarded";
    pub const COMMENT_FLOOR: &str = "comment_floor";
    pub const FEEDBACK_LEFT: &str = "feedback_left";
    pub const SESSION_INTERRUPTED: &str = "session_interrupted";
    pub const SESSION_RATE_LIMITED: &str = "session_rate_limited";
    pub const SESSION_PAUSED: &str = "session_paused";
    pub const STOP_REQUESTED: &str = "stop_requested";
    pub const STEP_CHANGED: &str = "step_changed";
    pub const PR_OPENED: &str = "pr_opened";
    pub const PR_LEFT: &str = "pr_left";
    pub const PR_ADOPTED: &str = "pr_adopted";
    pub const BRANCH_BOUND: &str = "branch_bound";
    pub const PR_SET_DRAFT: &str = "pr_set_draft";
    pub const PR_READY_OUTSIDE: &str = "pr_ready_outside";
    pub const GATE_COMMAND: &str = "gate_command";
    pub const GATE_SENT_BACK: &str = "gate_sent_back";
    pub const GATE_CHECKOUT: &str = "gate_checkout";
    pub const GATE_FINISHED: &str = "gate_finished";
    pub const GATE_REGATE: &str = "gate_regate";
    pub const REGATE_RELAUNCHING: &str = "regate_relaunching";
    pub const FEEDBACK_RELAUNCHING: &str = "feedback_relaunching";
    pub const FEEDBACK_FORWARDING: &str = "feedback_forwarding";
    pub const GATE_CLEANUP_FAILED: &str = "gate_cleanup_failed";
    pub const WORKTREE_REMOVED: &str = "worktree_removed";
    pub const WORKTREE_REMOVE_FAILED: &str = "worktree_remove_failed";
    pub const CHECKS_READ: &str = "checks_read";
    pub const STATE_CHANGED: &str = "state_changed";
    pub const STUCK: &str = "stuck";
    pub const ERROR: &str = "error";
    pub const FINISHED: &str = "finished";
}

pub mod causes {
    pub const GATE_PASSED_CLEAN: &str = "gate-passed-clean";
    pub const SESSION_AT_WORK: &str = "session-at-work";
    pub const SESSION_ENDED: &str = "session-ended";
    pub const GATE_QUEUE_LEFT: &str = "gate-queue-left";
    pub const CHECKS_TIMED_OUT: &str = "checks-timed-out";
    pub const GATE_WAITS_TO_HEAR: &str = "gate-waits-to-hear";
    pub const GATE_HEARS_AGAIN: &str = "gate-hears-again";
    pub const SESSION_CUT_OFF: &str = "session-cut-off";
    pub const RESUMED: &str = "resumed";
    pub const NO_ACCEPTANCE_CRITERIA: &str = "no-acceptance-criteria";
    pub const ISSUE_CLOSED: &str = "issue-closed";

    pub const RULING_QUEUED: &str = "ruling";
    pub const RULING_OUT_OF_VIEW: &str = "out of view";
    pub const RULING_PART: &str = "part";

    pub fn turn_label(turn: u64) -> String {
        format!("turn {turn}")
    }

    pub fn turn_of(label: &str) -> Option<u64> {
        label.strip_prefix("turn ")?.parse().ok()
    }
}

pub fn cause_reason(event: &RunEvent) -> Option<&str> {
    event.cause.as_ref()?.get("reason")?.as_str()
}

pub fn cause_label(event: &RunEvent) -> Option<&str> {
    event.cause.as_ref()?.get("label")?.as_str()
}

impl Event {
    /// The event's name, as it is written.
    pub const fn name(&self) -> &'static str {
        match self {
            Event::Claimed { .. } => names::CLAIMED,
            Event::TriageResult { .. } => names::TRIAGE_RESULT,
            Event::QuestionsPosted { .. } => names::QUESTIONS_POSTED,
            Event::AnswerReceived { .. } => names::ANSWER_RECEIVED,
            Event::SessionLaunched { .. } => names::SESSION_LAUNCHED,
            Event::CommentForwarded { .. } => names::COMMENT_FORWARDED,
            Event::CommentFloor { .. } => names::COMMENT_FLOOR,
            Event::FeedbackLeft { .. } => names::FEEDBACK_LEFT,
            Event::SessionInterrupted { .. } => names::SESSION_INTERRUPTED,
            Event::SessionRateLimited { .. } => names::SESSION_RATE_LIMITED,
            Event::SessionPaused { .. } => names::SESSION_PAUSED,
            Event::StopRequested { .. } => names::STOP_REQUESTED,
            Event::StepChanged { .. } => names::STEP_CHANGED,
            Event::PrOpened { .. } => names::PR_OPENED,
            Event::PrLeft { .. } => names::PR_LEFT,
            Event::PrAdopted { .. } => names::PR_ADOPTED,
            Event::BranchBound { .. } => names::BRANCH_BOUND,
            Event::PrSetDraft { .. } => names::PR_SET_DRAFT,
            Event::PrReadyOutside { .. } => names::PR_READY_OUTSIDE,
            Event::GateCommand { .. } => names::GATE_COMMAND,
            Event::GateSentBack { .. } => names::GATE_SENT_BACK,
            Event::GateCheckout { .. } => names::GATE_CHECKOUT,
            Event::GateFinished { .. } => names::GATE_FINISHED,
            Event::GateRegate { .. } => names::GATE_REGATE,
            Event::RegateRelaunching { .. } => names::REGATE_RELAUNCHING,
            Event::FeedbackRelaunching { .. } => names::FEEDBACK_RELAUNCHING,
            Event::FeedbackForwarding { .. } => names::FEEDBACK_FORWARDING,
            Event::GateCleanupFailed { .. } => names::GATE_CLEANUP_FAILED,
            Event::WorktreeRemoved { .. } => names::WORKTREE_REMOVED,
            Event::WorktreeRemoveFailed { .. } => names::WORKTREE_REMOVE_FAILED,
            Event::ChecksRead { .. } => names::CHECKS_READ,
            Event::StateChanged { .. } => names::STATE_CHANGED,
            Event::Stuck { .. } => names::STUCK,
            Event::Error { .. } => names::ERROR,
            Event::Finished { .. } => names::FINISHED,
        }
    }

    /// The event's name and its `data`, as the ledger stores them: `data` is a JSON object,
    /// whose keys the store keeps sorted. [`read::runner_line`](super::read::runner_line)
    /// writes them in the runner's order again.
    pub fn parts(&self) -> (&'static str, Value) {
        let data = match serde_json::to_value(self) {
            Ok(Value::Object(mut whole)) => whole.remove("data").unwrap_or(Value::Null),
            _ => unreachable!("an event is an object of strings, numbers, flags and lists"),
        };
        (self.name(), data)
    }

    /// The event a stored name and `data` hold, or `None` when this build does not know the
    /// name or the data is not that event's.
    pub fn from_parts(name: &str, data: &Value) -> Option<Event> {
        let whole = serde_json::json!({ "event": name, "data": data });
        serde_json::from_value(whole).ok()
    }
}

/// The 35 events, each with the names of its `data` fields in the order the runner writes them.
pub const FIELDS: [(&str, &[&str]); 35] = [
    (names::CLAIMED, &["machine", "github_user"]),
    (names::TRIAGE_RESULT, &["passed", "reasons"]),
    (names::QUESTIONS_POSTED, &["questions"]),
    (names::ANSWER_RECEIVED, &["comment_id", "body_edited"]),
    (
        names::SESSION_LAUNCHED,
        &[
            "thread_id",
            "worktree",
            "branch",
            "model_instance",
            "model",
            "model_options",
            "resumed_from",
            "base",
            "title",
        ],
    ),
    (names::COMMENT_FORWARDED, &["comment_id"]),
    (names::COMMENT_FLOOR, &["at"]),
    (names::FEEDBACK_LEFT, &["items", "since_ms"]),
    (
        names::SESSION_INTERRUPTED,
        &[
            "resumes",
            "relaunch",
            "run_ordinal",
            "branch",
            "t3_error",
            "ended_in_pass",
        ],
    ),
    (
        names::SESSION_RATE_LIMITED,
        &["run_ordinal", "branch", "resumes", "model"],
    ),
    (names::SESSION_PAUSED, &["run_ordinal"]),
    (names::STOP_REQUESTED, &["by"]),
    (names::STEP_CHANGED, &["step"]),
    (names::PR_OPENED, &["pr", "url"]),
    (names::PR_LEFT, &["pr", "url"]),
    (names::PR_ADOPTED, &["pr", "branch", "run"]),
    (names::BRANCH_BOUND, &["pr", "branch"]),
    (names::PR_SET_DRAFT, &["pr"]),
    (names::PR_READY_OUTSIDE, &["pr", "by"]),
    (
        names::GATE_COMMAND,
        &["attempt", "command", "exit_code", "duration_ms"],
    ),
    (names::GATE_SENT_BACK, &["attempt", "run_ordinal"]),
    (names::GATE_CHECKOUT, &["attempt", "dir", "sha", "base_sha"]),
    (names::GATE_FINISHED, &["attempt", "total_ms"]),
    (
        names::GATE_REGATE,
        &["sha", "base_sha", "previous_base_sha", "conflict"],
    ),
    (names::REGATE_RELAUNCHING, &["attempt", "branch", "message"]),
    (
        names::FEEDBACK_RELAUNCHING,
        &["n", "branch", "items", "left", "message"],
    ),
    (
        names::FEEDBACK_FORWARDING,
        &["n", "run_ordinal", "items", "message"],
    ),
    (names::GATE_CLEANUP_FAILED, &["dir", "error"]),
    (names::WORKTREE_REMOVED, &["path"]),
    (names::WORKTREE_REMOVE_FAILED, &["path", "error"]),
    (names::CHECKS_READ, &["sha", "checks"]),
    (names::STATE_CHANGED, &["from", "to"]),
    (names::STUCK, &["reason", "branch", "commits_ahead"]),
    (names::ERROR, &["step", "kind", "message"]),
    (
        names::FINISHED,
        &[
            "outcome",
            "total_ms",
            "gate_attempts",
            "review_cycles",
            "pr_url",
            "pr_end",
        ],
    ),
];

/// The fields of a `session_launched` event's `resumed_from`, in the runner's order.
pub const RESUMED_FROM_FIELDS: [&str; 2] = ["run", "branch"];

/// The fields of each check in a `checks_read` event, in the runner's order.
pub const CHECK_FIELDS: [&str; 2] = ["name", "state"];

/// The fields of a cause, in the runner's order.
pub const CAUSE_FIELDS: [&str; 6] = ["step", "reason", "actor", "command", "attempt", "label"];

/// The `data` fields of the event called `name` in the runner's order, or `None` for a name the
/// runner does not list.
pub fn fields(name: &str) -> Option<&'static [&'static str]> {
    FIELDS
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, fields)| *fields)
}

/// The longest `reason`, `actor` or `label` a cause keeps, in characters.
const CAUSE_FIELD_LIMIT: usize = 100;

/// The longest `command` a cause keeps, in characters.
const CAUSE_COMMAND_LIMIT: usize = 1_000;

/// Why an event was written: the part of the factory that wrote it, a reason code from the
/// runner's lists, and, only when they apply, who did something, which gate command, which
/// attempt and which label. None of it is text from a comment, a prompt or a session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cause {
    pub step: CauseStep,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

impl Cause {
    /// A cause with no extras.
    pub fn new(step: CauseStep, reason: impl Into<String>) -> Self {
        Self {
            step,
            reason: reason.into(),
            actor: None,
            command: None,
            attempt: None,
            label: None,
        }
    }

    /// Who did it. Kept as given; [`cleaned`](Self::cleaned) cuts it at 100 characters.
    pub fn actor(mut self, actor: &str) -> Self {
        self.actor = Some(actor.to_owned());
        self
    }

    /// Which gate command. Kept as given; [`cleaned`](Self::cleaned) cuts it at 1000
    /// characters.
    pub fn command(mut self, command: &str) -> Self {
        self.command = Some(command.to_owned());
        self
    }

    /// Which attempt.
    pub fn attempt(mut self, attempt: u32) -> Self {
        self.attempt = Some(attempt);
        self
    }

    /// Which label. Kept as given; [`cleaned`](Self::cleaned) cuts it at 100 characters.
    pub fn label(mut self, label: &str) -> Self {
        self.label = Some(label.to_owned());
        self
    }

    /// The cause as it is written: its text on one line with no control or bidi characters,
    /// and cut, so a cause cannot put session or comment text in the ledger whole. `reason`,
    /// `actor` and `label` are cut at 100 characters, `command` at 1000.
    pub fn cleaned(&self) -> Cause {
        self.cleaned_with(&|text: &str| text.to_owned())
    }

    /// [`cleaned`](Self::cleaned), with every text through `hide` as given, before it is
    /// stripped or cut, so neither can leave part of a secret that `hide` would no longer
    /// recognise. A control character, a space or a line break inside a secret is `hide`'s to
    /// see past (`secrets::hide_known` matches a held value across such gaps).
    ///
    /// The strip can still join a secret `hide` left alone: with `hide_known`, a held value too
    /// short to match across gaps, one split by a longer gap than it allows, or a URL password
    /// split from its `@` by a line break. So a text the strip changed goes through `hide` once
    /// more. A cause is one line by design, so hiding what only the join made look like a
    /// secret costs nothing.
    pub fn cleaned_with(&self, hide: &dyn Fn(&str) -> String) -> Cause {
        let clean = |text: &str, limit: usize| -> String {
            let hidden = hide(text);
            let stripped = strip(&hidden);
            let hidden = if stripped == hidden {
                stripped
            } else {
                strip(&hide(&stripped))
            };
            hidden.chars().take(limit).collect()
        };
        let cut = |text: &Option<String>, limit| text.as_deref().map(|text| clean(text, limit));
        Cause {
            step: self.step,
            reason: clean(&self.reason, CAUSE_FIELD_LIMIT),
            actor: cut(&self.actor, CAUSE_FIELD_LIMIT),
            command: cut(&self.command, CAUSE_COMMAND_LIMIT),
            attempt: self.attempt,
            label: cut(&self.label, CAUSE_FIELD_LIMIT),
        }
    }
}

/// A character that must not reach a terminal as itself: C0 and C1 controls, DEL, and the bidi
/// controls that can make text read in another order than it is stored.
fn is_unsafe(c: char) -> bool {
    matches!(c, '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// `text` on one line with no control or bidi characters.
fn strip(text: &str) -> String {
    text.chars().filter(|c| !is_unsafe(*c)).collect()
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::factory::ledger::testing::samples;
    use crate::secrets::{MemorySecrets, Secrets, hide_known};

    /// The keys of `data` in the order `text` writes them.
    fn keys_in_order(text: &str) -> Vec<String> {
        // The data object is the last value of `{"event":..,"data":{..}}`, and every sample's
        // values are flat or nested one level, so its keys are those at depth 2.
        let mut keys = Vec::new();
        let mut depth = 0;
        let mut chars = text.char_indices().peekable();
        let mut in_string = false;
        let mut start = 0;
        let mut after_brace_or_comma = false;
        while let Some((i, c)) = chars.next() {
            if in_string {
                match c {
                    '\\' => {
                        chars.next();
                    }
                    '"' => {
                        in_string = false;
                        if depth == 2 && after_brace_or_comma {
                            keys.push(text[start..i].to_owned());
                        }
                        after_brace_or_comma = false;
                    }
                    _ => {}
                }
                continue;
            }
            match c {
                '"' => {
                    in_string = true;
                    start = i + 1;
                }
                '{' | '[' => {
                    depth += 1;
                    after_brace_or_comma = c == '{';
                }
                '}' | ']' => depth -= 1,
                ',' => after_brace_or_comma = true,
                _ => {}
            }
        }
        keys
    }

    #[test]
    fn event_name_is_the_snake_case_type_and_data_holds_exactly_the_field_list_in_order() {
        for (event, data) in samples() {
            let text = serde_json::to_string(&event).unwrap();
            let (name, written) = event.parts();
            assert_eq!(text, format!(r#"{{"event":"{name}","data":{data}}}"#));
            assert_eq!(
                written,
                serde_json::from_str::<Value>(&data).unwrap(),
                "{name}"
            );
            let fields = fields(name).unwrap();
            // A field that is left out is not written; every other one is, in order.
            let expected: Vec<String> = fields
                .iter()
                .filter(|field| written.get(**field).is_some())
                .map(|field| (*field).to_owned())
                .collect();
            assert_eq!(keys_in_order(&text), expected, "{name}");
            assert_eq!(written.as_object().unwrap().len(), expected.len(), "{name}");
        }
    }

    #[test]
    fn append_writes_the_fields_in_the_doc_order_whatever_order_the_caller_built_the_object_in() {
        // The runner reorders a hand-built object; here the type has one order, and the nested
        // shapes keep the runner's order too.
        let event: Event = serde_json::from_value(json!({
            "event": "session_launched",
            "data": {
                "resumed_from": {"branch": "t3code/abc", "run": "r"},
                "model_options": null,
                "model": "m",
                "model_instance": "i",
                "branch": "b",
                "worktree": "w",
                "thread_id": "t",
            },
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_string(&event).unwrap(),
            r#"{"event":"session_launched","data":{"thread_id":"t","worktree":"w","branch":"b","model_instance":"i","model":"m","model_options":null,"resumed_from":{"run":"r","branch":"t3code/abc"}}}"#
        );
        let checks: Event = serde_json::from_value(json!({
            "event": "checks_read",
            "data": {"checks": [{"state": "passed", "name": "gate"}], "sha": "abc"},
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_string(&checks).unwrap(),
            r#"{"event":"checks_read","data":{"sha":"abc","checks":[{"name":"gate","state":"passed"}]}}"#
        );
        assert_eq!(RESUMED_FROM_FIELDS, ["run", "branch"]);
        assert_eq!(CHECK_FIELDS, ["name", "state"]);
    }

    #[test]
    fn a_check_read_on_an_attempt_gated_in_ci_keeps_its_result_and_link_and_any_other_read_has_neither()
     {
        let ci = Event::ChecksRead {
            sha: "abc".into(),
            checks: vec![CheckRead {
                name: "gate".into(),
                state: "passed".into(),
                conclusion: Some("success".into()),
                url: Some("https://github.com/o/r/actions/runs/1".into()),
            }],
        };
        assert_eq!(
            serde_json::to_string(&ci).unwrap(),
            r#"{"event":"checks_read","data":{"sha":"abc","checks":[{"name":"gate","state":"passed","conclusion":"success","url":"https://github.com/o/r/actions/runs/1"}]}}"#
        );
        let (name, data) = ci.parts();
        assert_eq!(Event::from_parts(name, &data), Some(ci));
        let plain = Event::from_parts(
            names::CHECKS_READ,
            &json!({"sha": "abc", "checks": [{"name": "gate", "state": "passed"}]}),
        );
        let Some(Event::ChecksRead { checks, .. }) = plain else {
            panic!("a checks_read");
        };
        assert_eq!(
            (checks[0].conclusion.clone(), checks[0].url.clone()),
            (None, None)
        );
    }

    #[test]
    fn every_event_reads_back_from_its_name_and_data_as_itself() {
        for (event, _) in samples() {
            let (name, data) = event.parts();
            assert_eq!(Event::from_parts(name, &data), Some(event), "{name}");
        }
        assert_eq!(Event::from_parts("merged", &json!({"sha": "abc"})), None);
        assert_eq!(Event::from_parts("claimed", &json!({"machine": 1})), None);
    }

    #[test]
    fn the_field_table_names_the_35_events_once_each() {
        assert_eq!(FIELDS.len(), 35);
        let mut names: Vec<&str> = FIELDS.iter().map(|(name, _)| *name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 35);
        assert_eq!(fields("finished").unwrap(), FIELDS[34].1);
        assert_eq!(fields("merged"), None);
        assert_eq!(
            CAUSE_FIELDS,
            ["step", "reason", "actor", "command", "attempt", "label"]
        );
    }

    #[test]
    fn a_cause_cleans_actor_and_label_of_control_and_bidi_characters_and_cuts_them_at_100_and_cuts_a_command_at_1000()
     {
        // The builders keep the text as given, so the ledger can hide a secret in it before
        // it is cut; the cause as written is `cleaned`.
        let actor = Cause::new(CauseStep::Start, "approved")
            .actor("al\u{0007}i\u{202e}ce\u{2066}\u{0000}\n\u{007f}\u{0085}")
            .cleaned();
        assert_eq!(actor.actor.as_deref(), Some("alice"));
        let label = Cause::new(CauseStep::Start, "approved")
            .label(&"x".repeat(150))
            .cleaned();
        assert_eq!(label.label, Some("x".repeat(100)));
        // Characters, not bytes.
        let emoji = Cause::new(CauseStep::Start, "approved")
            .actor(&"\u{1f600}".repeat(150))
            .cleaned();
        assert_eq!(emoji.actor.unwrap().chars().count(), 100);
        let command = Cause::new(CauseStep::Gate, "gate-command-ran")
            .command(&"c".repeat(1500))
            .cleaned();
        assert_eq!(command.command, Some("c".repeat(1000)));
        // A command is cleaned the same way as the others: one line, no control characters.
        assert_eq!(
            Cause::new(CauseStep::Gate, "gate-command-ran")
                .command("a\nb\tc")
                .cleaned()
                .command
                .as_deref(),
            Some("abc")
        );
        // Nothing else goes in a cause, and an unset extra is left out.
        assert_eq!(
            serde_json::to_string(&Cause::new(CauseStep::Pass, "claimed")).unwrap(),
            r#"{"step":"pass","reason":"claimed"}"#
        );
    }

    #[test]
    fn a_cause_is_hidden_before_it_is_cut() {
        let cause = Cause::new(CauseStep::Gate, "gate-command-ran")
            .command(&format!("{}SECRET-VALUE", "c".repeat(995)));
        let hide = |text: &str| text.replace("SECRET-VALUE", "***");
        assert_eq!(
            cause.cleaned_with(&hide).command,
            Some(format!("{}***", "c".repeat(995)))
        );
        assert_eq!(
            cause.cleaned().command,
            Some(format!("{}SECRE", "c".repeat(995)))
        );
    }

    #[test]
    fn a_cause_gives_each_text_to_its_hider_as_given_and_again_only_when_the_strip_changed_it() {
        let seen = std::cell::RefCell::new(Vec::new());
        let hide = |text: &str| {
            seen.borrow_mut().push(text.to_owned());
            text.replace("SECRET\nVALUE", "***")
        };
        let long = format!("{}SECRET\nVALUE", "c".repeat(995));
        let cause = Cause::new(CauseStep::Gate, "a\u{7}b")
            .actor("SECRET\nVALUE")
            .command(&long)
            .label("plain label");
        let cleaned = cause.cleaned_with(&hide);
        assert_eq!(cleaned.reason, "ab");
        assert_eq!(cleaned.actor.as_deref(), Some("***"));
        assert_eq!(cleaned.command, Some(format!("{}***", "c".repeat(995))));
        assert_eq!(cleaned.label.as_deref(), Some("plain label"));
        // Each text first as given, before any strip or cut. Only `a\u{7}b` loses a character
        // to the strip, so only it goes to the hider again, stripped.
        assert_eq!(
            *seen.borrow(),
            [
                "a\u{7}b".to_owned(),
                "ab".to_owned(),
                "SECRET\nVALUE".to_owned(),
                long,
                "plain label".to_owned(),
            ]
        );
    }

    /// A cause with `text` in each of its texts, cleaned with `secrets::hide_known` over a store
    /// holding `ghp_Sh0rtV4lue9` (15 characters) and a 40-character token.
    fn cleaned_holding_two(text: &str) -> Cause {
        let secrets = MemorySecrets::default();
        secrets.set("github:short", SHORT).unwrap();
        secrets.set("github:long", LONG).unwrap();
        Cause::new(CauseStep::Gate, text)
            .actor(text)
            .command(text)
            .label(text)
            .cleaned_with(&|text: &str| hide_known(text, &secrets))
    }

    const SHORT: &str = "ghp_Sh0rtV4lue9";
    const LONG: &str = "ghp_A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8";

    /// Each text of `cause` is `expected`.
    fn every_text_is(cause: &Cause, expected: &str) {
        assert_eq!(cause.reason, expected);
        for text in [&cause.actor, &cause.command, &cause.label] {
            assert_eq!(text.as_deref(), Some(expected));
        }
    }

    #[test]
    fn a_held_value_under_16_characters_split_by_a_control_character_is_hidden_in_a_cause() {
        assert_eq!(SHORT.len(), 15);
        for text in ["T=ghp_Sh0rt\u{7}V4lue9 ok", "T=ghp_Sh0rt\nV4lue9 ok"] {
            every_text_is(&cleaned_holding_two(text), "T=*** ok");
        }
    }

    #[test]
    fn a_held_value_split_by_more_than_32_control_characters_is_hidden_in_a_cause() {
        let (head, tail) = LONG.split_at(20);
        for gap in ["\n".repeat(33), "\u{7}".repeat(33)] {
            every_text_is(
                &cleaned_holding_two(&format!("T={head}{gap}{tail}")),
                "T=***",
            );
        }
    }

    #[test]
    fn a_url_credential_split_from_its_at_sign_by_a_line_break_is_hidden_in_a_cause() {
        for text in [
            "https://deploy:pw-Xy12\n@git.example.com/r",
            "https://deploy:pw-Xy12\r\n@git.example.com/r",
        ] {
            every_text_is(&cleaned_holding_two(text), "https://***@git.example.com/r");
        }
    }

    #[test]
    fn a_token_split_by_a_colour_sequence_is_still_hidden_in_a_cause() {
        // The hider sees the sequence whole before the strip leaves its `[31m` behind.
        let (head, tail) = LONG.split_at(20);
        every_text_is(
            &cleaned_holding_two(&format!("T={head}\u{1b}[31m{tail}")),
            "T=***",
        );
        // Text with no secret in it is only stripped.
        every_text_is(&cleaned_holding_two("one\u{7}\ntwo"), "onetwo");
    }

    #[test]
    fn every_event_names_itself_as_it_is_written_and_is_in_the_field_table() {
        for (event, _) in samples() {
            let name = event.name();
            assert_eq!(event.parts().0, name);
            assert_eq!(serde_json::to_value(&event).unwrap()["event"], json!(name));
            assert!(fields(name).is_some(), "{name}");
        }
    }

    #[test]
    fn a_cause_reason_is_cleaned_and_cut_at_100_on_the_way_to_the_file() {
        let cause = Cause {
            step: CauseStep::Pass,
            reason: format!("a\u{202e}\n{}", "r".repeat(150)),
            actor: None,
            command: None,
            attempt: Some(u32::MAX),
            label: None,
        };
        assert_eq!(
            serde_json::to_value(cause.cleaned()).unwrap(),
            json!({"step": "pass", "reason": format!("a{}", "r".repeat(99)), "attempt": 4_294_967_295_u64})
        );
    }

    #[test]
    fn steps_and_kinds_are_written_as_the_runner_writes_them() {
        let steps = [
            (CauseStep::Start, "start"),
            (CauseStep::Watch, "watch"),
            (CauseStep::Forward, "forward"),
            (CauseStep::Advance, "advance"),
            (CauseStep::Gate, "gate"),
            (CauseStep::Pass, "pass"),
            (CauseStep::Retro, "retro"),
            (CauseStep::Operator, "operator"),
        ];
        for (step, name) in steps {
            assert_eq!(serde_json::to_value(step).unwrap(), json!(name));
        }
        let kinds = [
            (ErrorKind::Github, "github"),
            (ErrorKind::Tracker, "tracker"),
            (ErrorKind::T3, "t3"),
            (ErrorKind::Git, "git"),
            (ErrorKind::Gate, "gate"),
            (ErrorKind::Ledger, "ledger"),
            (ErrorKind::Config, "config"),
        ];
        for (kind, name) in kinds {
            assert_eq!(serde_json::to_value(kind).unwrap(), json!(name));
        }
        assert_eq!(
            serde_json::to_value(OptionValue::Flag(true)).unwrap(),
            json!(true)
        );
    }

    #[test]
    fn a_feedback_round_names_the_items_it_left_only_when_there_are_some() {
        let older = json!({"n": 1, "branch": "b", "items": ["review:1"], "message": "m"});
        let decided = |left: Vec<String>| Event::FeedbackRelaunching {
            n: 1,
            branch: "b".into(),
            items: vec!["review:1".into()],
            left,
            message: "m".into(),
        };
        let read = Event::from_parts(names::FEEDBACK_RELAUNCHING, &older).unwrap();
        assert_eq!(read, decided(vec![]));
        assert_eq!(decided(vec![]).parts().1, older);
        let left = decided(vec!["review:2".into()]);
        assert_eq!(left.parts().1["left"], json!(["review:2"]));
        assert_eq!(
            Event::from_parts(names::FEEDBACK_RELAUNCHING, &left.parts().1).unwrap(),
            left
        );
    }

    /// The names the round's reset and the workspace names are read by are the ones the
    /// ledger writes: a rename of either event fails here, not in a silent miscount.
    #[test]
    fn the_event_names_are_the_ledgers() {
        let relaunching = Event::FeedbackRelaunching {
            n: 1,
            branch: "feat/pr-12".into(),
            items: vec![],
            left: vec![],
            message: String::new(),
        };
        assert_eq!(relaunching.name(), names::FEEDBACK_RELAUNCHING);
        let interrupted = Event::SessionInterrupted {
            resumes: 1,
            relaunch: false,
            run_ordinal: None,
            branch: None,
            t3_error: None,
            ended_in_pass: 0,
        };
        assert_eq!(interrupted.name(), names::SESSION_INTERRUPTED);
        // The names as the ledgers already written hold them: `Event::name` returns the
        // constants, so only these catch a rename of one.
        assert_eq!(names::FEEDBACK_RELAUNCHING, "feedback_relaunching");
        assert_eq!(names::SESSION_INTERRUPTED, "session_interrupted");
    }

    mod typed_reads {
        use std::path::Path;

        use serde_json::Value;

        use super::super::{Event, FIELDS, names};

        #[test]
        fn every_line_of_the_runners_run_files_decodes() {
            let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runner");
            let mut read = 0;
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.extension().is_none_or(|ext| ext != "jsonl") {
                    continue;
                }
                for line in std::fs::read_to_string(&path).unwrap().lines() {
                    let whole: Value = serde_json::from_str(line).unwrap();
                    let name = whole["event"].as_str().unwrap();
                    assert!(
                        Event::from_parts(name, &whole["data"]).is_some(),
                        "{}: {line}",
                        path.display()
                    );
                    read += 1;
                }
            }
            assert!(read > 0);
        }

        #[test]
        fn every_event_has_its_constant_in_the_order_of_fields() {
            let constants = [
                names::CLAIMED,
                names::TRIAGE_RESULT,
                names::QUESTIONS_POSTED,
                names::ANSWER_RECEIVED,
                names::SESSION_LAUNCHED,
                names::COMMENT_FORWARDED,
                names::COMMENT_FLOOR,
                names::FEEDBACK_LEFT,
                names::SESSION_INTERRUPTED,
                names::SESSION_RATE_LIMITED,
                names::SESSION_PAUSED,
                names::STOP_REQUESTED,
                names::STEP_CHANGED,
                names::PR_OPENED,
                names::PR_LEFT,
                names::PR_ADOPTED,
                names::BRANCH_BOUND,
                names::PR_SET_DRAFT,
                names::PR_READY_OUTSIDE,
                names::GATE_COMMAND,
                names::GATE_SENT_BACK,
                names::GATE_CHECKOUT,
                names::GATE_FINISHED,
                names::GATE_REGATE,
                names::REGATE_RELAUNCHING,
                names::FEEDBACK_RELAUNCHING,
                names::FEEDBACK_FORWARDING,
                names::GATE_CLEANUP_FAILED,
                names::WORKTREE_REMOVED,
                names::WORKTREE_REMOVE_FAILED,
                names::CHECKS_READ,
                names::STATE_CHANGED,
                names::STUCK,
                names::ERROR,
                names::FINISHED,
            ];
            let written: Vec<&str> = FIELDS.iter().map(|(name, _)| *name).collect();
            assert_eq!(constants.to_vec(), written);
        }
    }

    mod comment_floor {
        use serde_json::json;

        use super::super::{Event, fields, names};

        #[test]
        fn a_comment_floor_is_written_as_its_name_and_the_second_it_holds() {
            let floor = Event::CommentFloor {
                at: "2026-12-21T09:59:59Z".into(),
            };
            assert_eq!(floor.name(), names::COMMENT_FLOOR);
            assert_eq!(names::COMMENT_FLOOR, "comment_floor");
            assert_eq!(
                serde_json::to_value(&floor).unwrap(),
                json!({"event": "comment_floor", "data": {"at": "2026-12-21T09:59:59Z"}})
            );
            assert_eq!(fields("comment_floor"), Some(&["at"][..]));
        }
    }

    mod feedback_left {
        use serde_json::json;

        use super::super::{Event, fields, names};

        #[test]
        fn is_written_as_its_name_the_ids_left_and_when_their_report_was() {
            let left = Event::FeedbackLeft {
                items: vec!["review:9".into(), "issue-comment:4".into()],
                since_ms: 1_791_108_796_123,
            };
            assert_eq!(left.name(), names::FEEDBACK_LEFT);
            let written = json!({
                "event": "feedback_left",
                "data": {
                    "items": ["review:9", "issue-comment:4"],
                    "since_ms": 1_791_108_796_123_u64
                }
            });
            assert_eq!(serde_json::to_value(&left).unwrap(), written);
            assert_eq!(
                Event::from_parts("feedback_left", &written["data"]),
                Some(left)
            );
            assert_eq!(fields("feedback_left"), Some(&["items", "since_ms"][..]));
        }
    }

    mod cause_words {
        use foundry_proto::factory::{RunEvent, RunId};
        use serde_json::{Value, json};

        use super::super::{Cause, CauseStep, cause_label, cause_reason, causes};

        fn caused(cause: Option<Value>) -> RunEvent {
            RunEvent {
                run: RunId::new("o/foundry", 7, 1).unwrap(),
                generation: 1,
                ts: String::new(),
                ms: 0,
                event: "step_changed".into(),
                data: json!({ "step": "machine-wait-over" }),
                cause,
            }
        }

        #[test]
        fn each_word_is_the_text_ledgers_hold() {
            for (word, text) in [
                (causes::GATE_PASSED_CLEAN, "gate-passed-clean"),
                (causes::SESSION_AT_WORK, "session-at-work"),
                (causes::SESSION_ENDED, "session-ended"),
                (causes::GATE_QUEUE_LEFT, "gate-queue-left"),
                (causes::CHECKS_TIMED_OUT, "checks-timed-out"),
                (causes::GATE_WAITS_TO_HEAR, "gate-waits-to-hear"),
                (causes::GATE_HEARS_AGAIN, "gate-hears-again"),
                (causes::SESSION_CUT_OFF, "session-cut-off"),
                (causes::RESUMED, "resumed"),
                (causes::NO_ACCEPTANCE_CRITERIA, "no-acceptance-criteria"),
                (causes::ISSUE_CLOSED, "issue-closed"),
                (causes::RULING_QUEUED, "ruling"),
                (causes::RULING_OUT_OF_VIEW, "out of view"),
                (causes::RULING_PART, "part"),
            ] {
                assert_eq!(word, text);
            }
        }

        #[test]
        fn a_turn_label_reads_back_as_its_turn_and_no_other_text_does() {
            assert_eq!(causes::turn_label(7), "turn 7");
            assert_eq!(causes::turn_of(&causes::turn_label(7)), Some(7));
            for other in ["", "7", "turn ", "turn x", "part"] {
                assert_eq!(causes::turn_of(other), None, "{other:?}");
            }
        }

        #[test]
        fn a_reason_and_a_label_are_read_only_where_the_cause_holds_text() {
            let cause = Cause::new(CauseStep::Gate, "why").label("which");
            let written = caused(Some(serde_json::to_value(&cause).unwrap()));
            assert_eq!(cause_reason(&written), Some("why"));
            assert_eq!(cause_label(&written), Some("which"));
            for (cause, reason, label) in [
                (None, None, None),
                (Some(json!({ "step": "gate" })), None, None),
                (Some(json!({ "reason": 1, "label": ["which"] })), None, None),
                (Some(json!({ "reason": "why" })), Some("why"), None),
                (Some(json!({ "label": "which" })), None, Some("which")),
                (Some(json!("reason")), None, None),
            ] {
                let event = caused(cause);
                assert_eq!(cause_reason(&event), reason, "{:?}", event.cause);
                assert_eq!(cause_label(&event), label, "{:?}", event.cause);
            }
        }

        #[test]
        fn a_cause_with_a_step_this_build_does_not_know_still_gives_its_words() {
            let cause = json!({ "step": "of-a-later-build", "reason": "why", "label": "which" });
            assert!(serde_json::from_value::<Cause>(cause.clone()).is_err());
            let event = caused(Some(cause));
            assert_eq!(cause_reason(&event), Some("why"));
            assert_eq!(cause_label(&event), Some("which"));
        }
    }
}
