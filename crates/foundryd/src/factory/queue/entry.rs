use std::collections::BTreeSet;

use foundry_proto::factory::{RunEvent, RunId};

use crate::factory::config::{self, Autonomy, MergeNote, ProjectConfig, Review};
use crate::factory::council::{
    self, Condition, FileFact, NOT_MERGED, READY_NOT_SHOWN, RequiredCheck, Standing, Touch,
};
use crate::factory::github::read::{Comparison, FactoryIdentity, WordsRead};
use crate::factory::github::{Tracker, TrackerError};
use crate::factory::receipt::NeedsPerson;
use crate::factory::runs::feedback;
use crate::factory::runs::gating::{self, GatePass};
use crate::factory::runs::merging::{self, Of, SettledByRuling, read_or_fault};
use crate::factory::text::{sanitize, sha256};

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;

pub const WAITS_TO_BE_ADDED: &str = "It waits to be added.";

pub(super) const NOT_AT_PR_OPEN: &str = "the run is not at its open pull request";
const ISSUE_UNREAD: &str = "the issue could not be read";
const ISSUE_CLOSED: &str = "the issue is closed";
pub(super) const ROUND_WAITING: &str = "a round of feedback or a conflict is waiting";
const HEAD_MOVED: &str = "the head is not the one the gate passed";
const NOT_REVIEWED: &str = "the project's review has not passed the head";
pub const PROJECT_UNREAD: &str = "the project's repo could not be read with its login";
const WORDS_UNREAD: &str = "what the instructors wrote could not be read";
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

#[derive(Clone, Copy, Debug)]
pub enum Candidate<'a> {
    None,
    Unread,
    Read(&'a Comparison),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub branch: String,
    pub config: ProjectConfig,
    pub checks: Vec<String>,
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
    pub issue_events: &'a [RunEvent],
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
    unresolved_threads: Option<u32>,
    changes_requested: Option<u32>,
    words: Option<WordsRead>,
    files: Option<Vec<FileFact>>,
    protected: Vec<String>,
    merge_problems: Vec<MergeNote>,
    rulings: Vec<SettledByRuling>,
    fault: Option<TrackerError>,
}

impl Facts {
    pub fn fault(&self) -> Option<&TrackerError> {
        self.fault.as_ref()
    }
}

pub fn project<G: Tracker + ?Sized>(tracker: &G, repo: &str) -> Result<Project, Stopped> {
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

pub fn read<G: Tracker + ?Sized>(tracker: &G, project: &Project, asked: &Asked<'_>) -> Facts {
    let Asked { repo, pr, run, .. } = *asked;
    let config = &project.config;
    let own: Vec<RunEvent> = asked
        .issue_events
        .iter()
        .filter(|event| event.run == *run)
        .cloned()
        .collect();
    let pass = gating::gate_pass(&own, config.review);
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
    let files = pass
        .as_ref()
        .and_then(|pass| gating::reviewed_files(&own, pass.attempt, &pass.head));
    let review = read_or_fault(
        tracker.review_state(repo, pr, &asked.identity.bots),
        &mut fault,
    );
    let words = read_or_fault(
        tracker.instructor_words(repo, run.issue(), pr, &config.instructors),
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
        round_waiting: feedback::waiting(&own),
        pass,
        review: config.review,
        checks,
        unresolved_threads: review.as_ref().map(|review| review.unresolved_threads()),
        changes_requested: review.as_ref().map(|review| review.changes_requested()),
        words,
        files,
        protected: config.merge.protected.clone(),
        merge_problems: config.merge_notes.clone(),
        rulings: merging::rulings(asked.issue_events, pr),
        fault,
    }
}

pub fn judge(facts: &Facts, mode: Mode, press: Option<&Press>, candidate: Candidate<'_>) -> Answer {
    let (pass, words) = match may_join(facts) {
        Ok(found) => found,
        Err(why) => return Answer::Out { why },
    };
    let press = press.filter(|press| press.head.eq_ignore_ascii_case(&pass.head));
    let q3 = settled_by_any_press(facts, pass);
    let mut named = words_holds(words);
    named.extend(unread_holds(facts, pass));
    named.extend(candidate_holds(facts, candidate));
    let standing = match (mode, press) {
        (Mode::Auto, _) => [q3, named].concat(),
        (Mode::Press, Some(_)) => named,
        (Mode::Press, None) => [vec![hold("press", WAITS_TO_BE_ADDED)], named].concat(),
    };
    let mut told = BTreeSet::new();
    let holds: Vec<Hold> = standing
        .into_iter()
        .filter(|hold| !press.is_some_and(|press| press.waives.contains(&hold.key)))
        .filter(|hold| told.insert(hold.key.clone()))
        .collect();
    if holds.is_empty() {
        Answer::In
    } else {
        Answer::Held { holds }
    }
}

fn may_join(facts: &Facts) -> Result<(&GatePass, &WordsRead), String> {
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
    let found = [
        council::checks_condition(facts.checks.as_deref()),
        council::reviews_condition(facts.unresolved_threads, facts.changes_requested),
    ];
    if let Some(why) = found.into_iter().find_map(lacks) {
        return Err(why);
    }
    match &facts.words {
        None => refuse(WORDS_UNREAD),
        Some(words) => Ok((pass, words)),
    }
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

fn settled_by_any_press(facts: &Facts, pass: &GatePass) -> Vec<Hold> {
    let files = facts.files.as_deref().unwrap_or_default();
    let touched = council::touched(files, &facts.protected)
        .into_iter()
        .map(|touch| match touch {
            Touch::Path(path) => hold(
                path_key(&path),
                format!("It changes the protected file {path}."),
            ),
            Touch::Link(path) => hold(
                format!("link:{path}"),
                format!("It changes a symlink or submodule at {path}."),
            ),
        });
    let criteria = pass.needs_person.iter().flatten().map(criterion);
    let rulings = facts.rulings.iter().map(ruling);
    touched.chain(criteria).chain(rulings).collect()
}

fn path_key(path: &str) -> String {
    format!("path:{path}")
}

fn criterion(needs: &NeedsPerson) -> Hold {
    let NeedsPerson { criterion, what } = needs;
    let digest = sha256(&format!("{criterion}\0{what}"));
    hold(
        format!("criterion:{}", &digest[..16]),
        format!("The criterion \"{criterion}\" needs a person: {what}"),
    )
}

fn ruling(settled: &SettledByRuling) -> Hold {
    let SettledByRuling {
        run,
        ruling,
        finding,
    } = settled;
    hold(
        format!("ruling:{run}:{ruling}:{finding}"),
        format!(
            "Ruling {ruling} of attempt {} settled the finding {finding}.",
            run.attempt()
        ),
    )
}

fn words_holds(read: &WordsRead) -> Vec<Hold> {
    let mut holds: Vec<Hold> = read
        .words
        .iter()
        .map(|word| hold(&word.key, &word.text))
        .collect();
    if !read.ready_shown {
        holds.push(hold("ready-not-shown", READY_NOT_SHOWN));
    }
    holds
}

fn unread_holds(facts: &Facts, pass: &GatePass) -> Vec<Hold> {
    let mut holds = Vec::new();
    match (facts.review, &facts.files) {
        (Review::Off, _) => holds.push(hold(
            "review-off",
            "The project has `review: off`, so no review has read its diff.",
        )),
        (_, Some(_)) => {}
        (Review::Council, None) => holds.push(hold(
            "unread:files",
            "The files its review read could not be read.",
        )),
        (Review::ReviewGate | Review::Shadow, None) => holds.push(hold(
            "unrecorded:files",
            "Its review left no record of the files it read, so protected files were not checked.",
        )),
    }
    if pass.needs_person.is_none() {
        holds.push(hold(
            "unread:receipt",
            "The criteria that need a person could not be read.",
        ));
    }
    holds.extend(facts.merge_problems.iter().map(|note| {
        hold(
            format!("merge-block:{}:{}", note.field, note.reason),
            format!(
                "`{}` in `.dw/config.yml` could not be read: {}.",
                note.field, note.reason
            ),
        )
    }));
    holds
}

fn candidate_holds(facts: &Facts, candidate: Candidate<'_>) -> Vec<Hold> {
    let (files, whole) = match candidate {
        Candidate::None => return Vec::new(),
        Candidate::Unread => (&[][..], false),
        Candidate::Read(comparison) => (&comparison.files[..], comparison.complete),
    };
    let reviewed: BTreeSet<&str> = facts
        .files
        .iter()
        .flatten()
        .flat_map(|file| [file.old_path.as_str(), file.new_path.as_str()])
        .collect();
    let mut holds: Vec<Hold> = files
        .iter()
        .flat_map(|file| file.previous_filename.iter().chain([&file.filename]))
        .filter(|path| !reviewed.contains(path.as_str()))
        .filter(|path| council::is_protected_path(path, &facts.protected))
        .map(|path| {
            let compared = if facts.files.is_some() {
                ", which its own diff does not"
            } else {
                ""
            };
            hold(
                path_key(path),
                format!("Merged with the default branch, it changes the protected file {path}{compared}."),
            )
        })
        .collect();
    if !whole {
        holds.push(hold(
            "candidate-unread",
            "The files it changes once merged with the default branch could not all be read.",
        ));
    }
    holds
}
