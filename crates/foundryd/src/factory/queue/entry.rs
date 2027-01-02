use foundry_proto::factory::{RunEvent, RunId};
use foundry_proto::settings::CouncilGate;

use crate::factory::config::{self, Autonomy, ProjectConfig, Review};
use crate::factory::council::{self, CheckState, Condition, NOT_MERGED, RequiredCheck, Standing};
use crate::factory::github::read::FactoryIdentity;
use crate::factory::github::{CodeHost, IssueHost, TrackerError};
use crate::factory::runs::feedback;
use crate::factory::runs::gating::{self, GatePass};
use crate::factory::runs::merging::{self, Of, read_or_fault};
use crate::factory::text::sanitize;

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;

pub const WAITS_TO_BE_ADDED: &str = "Ready. Add it to the queue to merge it.";

pub(super) const NOT_AT_PR_OPEN: &str = "the run is not at its open pull request";
const ISSUE_UNREAD: &str = "the issue could not be read";
const ISSUE_CLOSED: &str = "the issue is closed";
pub(super) const ROUND_WAITING: &str = "a round of feedback or a conflict is waiting";
const HEAD_MOVED: &str = "the head is not the one the gate passed";
const NOT_REVIEWED: &str = "the project's review has not passed the head";
pub const PROJECT_UNREAD: &str = "the project's repo could not be read with its login";
const NO_REVIEW: &str = "The project has `review: off`, so no review has read its diff.";
const NOT_AUTONOMY_PR: &str = "`factory.autonomy` is not `pr`";
const UP_TO_DATE_REQUIRED: &str =
    "a ruleset on the default branch requires branches to be up to date";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hold {
    pub key: String,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Press,
    Auto,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Press {
    pub head: String,
    pub waives: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    In,
    Out { why: String },
    Held { holds: Vec<Hold> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub branch: String,
    pub config: ProjectConfig,
    pub checks: Vec<String>,
}

impl Project {
    pub fn with_gate(self, gate: CouncilGate) -> Project {
        Project {
            config: self.config.with_gate(gate),
            ..self
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stopped {
    pub why: String,
    pub fault: Option<TrackerError>,
}

pub struct Asked<'a> {
    pub identity: &'a FactoryIdentity,
    pub repo: &'a str,
    pub pr: u64,
    pub run: &'a RunId,
    pub events: &'a [RunEvent],
    pub issue_open: bool,
}

#[derive(Clone, Debug)]
pub struct Facts {
    standing: Standing,
    head: Option<String>,
    issue_closed: Option<bool>,
    round_waiting: bool,
    pass: Option<GatePass>,
    review: Review,
    checks: Option<Vec<RequiredCheck>>,
    changes_requested: Option<u32>,
    fault: Option<TrackerError>,
}

impl Facts {
    pub fn fault(&self) -> Option<&TrackerError> {
        self.fault.as_ref()
    }
}

pub fn project<G: CodeHost + ?Sized>(tracker: &G, repo: &str) -> Result<Project, Stopped> {
    let branch = tracker
        .default_branch(repo)
        .map_err(|fault| unanswered("the default branch", fault))?;
    let tip = tracker
        .branch_tip(repo, &branch)
        .map_err(|fault| unanswered("the default branch's tip", fault))?;
    let config = config::read_at(tracker, repo, &branch, &tip)
        .map_err(|fault| unanswered("the default branch's `.dw/config.yml`", fault))?
        .map_err(|why| stopped(shown(&why)))?;
    if config.autonomy_asked != Autonomy::Pr {
        return Err(stopped(NOT_AUTONOMY_PR));
    }
    let rules = tracker
        .branch_rules(repo, &branch)
        .map_err(|fault| unanswered("the default branch's rules", fault))?;
    let checks = merging::required_names(&rules, &config.required_checks);
    if checks.is_empty() {
        return Err(stopped(plain(council::NO_REQUIRED_CHECK)));
    }
    let mut fault = None;
    let rulesets = merging::rulesets(tracker, repo, &rules, &mut fault);
    if let Some(why) = lacks(council::bypass_condition(rulesets.as_deref())) {
        return Err(Stopped { why, fault });
    }
    if merging::require_up_to_date(&rules) {
        return Err(stopped(UP_TO_DATE_REQUIRED));
    }
    Ok(Project {
        branch,
        config,
        checks,
    })
}

pub fn waits_for(machines: &[String]) -> Option<String> {
    (!machines.is_empty()).then(|| format!("Waits for {} to update.", machines.join(", ")))
}

pub fn refused(why: &str) -> String {
    format!("The queue cannot run: {}.", why.trim_end_matches('.'))
}

fn stopped(why: impl Into<String>) -> Stopped {
    Stopped {
        why: why.into(),
        fault: None,
    }
}

fn unanswered(what: &str, fault: TrackerError) -> Stopped {
    Stopped {
        why: unread(what),
        fault: Some(fault),
    }
}

pub fn read<G: IssueHost + CodeHost + ?Sized>(
    tracker: &G,
    project: &Project,
    asked: &Asked<'_>,
) -> Facts {
    let Asked {
        repo,
        pr,
        run,
        events,
        ..
    } = *asked;
    let config = &project.config;
    let pass = gating::gate_pass(events, config);
    let mut fault = None;
    let checks = pass.as_ref().and_then(|pass| {
        let of = Of {
            repo,
            pr,
            head: &pass.head,
            branch: &project.branch,
            within: true,
        };
        merging::checks(tracker, &of, &project.checks, &mut fault)
    });
    let review = read_or_fault(
        tracker.review_state(repo, pr, &asked.identity.bots),
        &mut fault,
    );
    let issue_closed = if asked.issue_open {
        Some(false)
    } else {
        read_or_fault(tracker.issue(repo, run.issue()), &mut fault).map(|issue| issue.closed)
    };
    let pull = read_or_fault(tracker.pull_to_merge(repo, pr), &mut fault);
    Facts {
        standing: pull.as_ref().map_or_else(Standing::default, |pull| {
            merging::standing(pull, repo, Some(&project.branch), asked.identity)
        }),
        head: pull.map(|pull| pull.head_sha),
        issue_closed,
        round_waiting: feedback::waiting(events),
        pass,
        review: config.review,
        checks,
        changes_requested: review.as_ref().map(|review| review.changes_requested()),
        fault,
    }
}

pub fn judge(facts: &Facts, mode: Mode, press: Option<&Press>) -> Answer {
    let pass = match may_join(facts) {
        Ok(pass) => pass,
        Err(why) => return Answer::Out { why },
    };
    if press.is_some_and(|press| press.head.eq_ignore_ascii_case(&pass.head)) {
        return Answer::In;
    }
    let waits = match (mode, facts.review) {
        (Mode::Press, _) => hold("press", WAITS_TO_BE_ADDED),
        (Mode::Auto, Review::Off) => hold("review-off", NO_REVIEW),
        (Mode::Auto, _) => return Answer::In,
    };
    Answer::Held { holds: vec![waits] }
}

pub fn checks_failed(facts: &Facts) -> bool {
    let Some(checks) = facts.checks.as_deref().filter(|_| stands(facts).is_ok()) else {
        return false;
    };
    let ended = checks.iter().all(|check| {
        check.bound && matches!(check.state, Some(CheckState::Green | CheckState::Red))
    });
    ended
        && checks
            .iter()
            .any(|check| check.state == Some(CheckState::Red))
}

fn may_join(facts: &Facts) -> Result<&GatePass, String> {
    let pass = stands(facts)?;
    let found = [
        council::checks_condition(facts.checks.as_deref()),
        council::changes_condition(facts.changes_requested),
    ];
    found.into_iter().find_map(lacks).map_or(Ok(pass), Err)
}

fn stands(facts: &Facts) -> Result<&GatePass, String> {
    let refuse = |why: &str| Err(why.to_owned());
    if let Some(why) = lacks(council::standing_condition(&facts.standing)) {
        return Err(why);
    }
    match facts.issue_closed {
        None => return refuse(ISSUE_UNREAD),
        Some(true) => return refuse(ISSUE_CLOSED),
        Some(false) => {}
    }
    let Some(pass) = &facts.pass else {
        return refuse(NOT_AT_PR_OPEN);
    };
    if facts.round_waiting {
        return refuse(ROUND_WAITING);
    }
    if !facts
        .head
        .as_ref()
        .is_some_and(|head| head.eq_ignore_ascii_case(&pass.head))
    {
        return refuse(HEAD_MOVED);
    }
    if facts.review != Review::Off && !pass.reviewed {
        return refuse(NOT_REVIEWED);
    }
    Ok(pass)
}

fn lacks(condition: Condition) -> Option<String> {
    match condition {
        Condition::Holds => None,
        Condition::Fails(text) => Some(plain(&text)),
        Condition::Waits(what) => Some(shown(&format!("{what} has not finished"))),
    }
}

fn plain(text: &str) -> String {
    let text = text.strip_prefix(NOT_MERGED).unwrap_or(text);
    shown(text.strip_suffix('.').unwrap_or(text))
}

fn unread(what: &str) -> String {
    format!("{what} could not be read")
}

fn shown(text: &str) -> String {
    sanitize(text, false)
}

fn hold(key: impl Into<String>, text: impl AsRef<str>) -> Hold {
    Hold {
        key: key.into(),
        text: shown(text.as_ref()),
    }
}
