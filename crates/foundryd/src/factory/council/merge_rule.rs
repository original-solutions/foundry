use foundry_proto::settings::CouncilLens;

use super::{Risk, Win};
use crate::factory::arbiter::for_github;
use crate::factory::text::digits;

pub const NOT_MERGED: &str = "Not merged by the factory: ";
pub const WILL_MERGE: &str = "The factory will merge this once <wait> clears.";
pub const COULD_NOT_READ: &str = "<what> could not be read.";
pub const PASS_SECOND_TURN: &str = "the council passed on its second turn, not its first.";
pub const NO_LENS: &str = "No council seat had the <lens> lens.";
pub const SEAT_NOT_RUN: &str = "a council seat did not run.";
pub const RISK_MEDIUM: &str = "a seat rated the risk medium.";
pub const RISK_HIGH: &str = "a seat rated the risk high.";
pub const WIN_MEDIUM: &str = "a seat rated the win medium.";
pub const WIN_LOW: &str = "a seat rated the win low.";
pub const NOT_GATED_IN_CI: &str = "the run was not gated in CI.";
pub const BUILT_ON_VIMS: &str = "the run was built on Vims.";
pub const NO_REQUIRED_CHECK: &str = "no required check is set for the default branch.";
pub const CHECK_NOT_BOUND: &str =
    "the required check <name> is not from a workflow run of this pull request.";
pub const CHECK_BRANCH_GONE: &str = "the pull request's branch was deleted, so GitHub can no longer show that the required check <name> ran on it.";
pub const CHECK_TIMED_OUT: &str = "the required check <name> did not finish in time.";
pub const CHECK_FAILED: &str = "the required check <name> failed.";
pub const SETTLED: &str = "a finding on this pull request was settled by a person or a ruling.";
pub const PROTECTED_PATH: &str = "the change touches the protected path <path>.";
pub const LINK_PATH: &str = "the change touches a symlink or submodule at <path>.";
pub const TOO_MANY_LINES: &str = "the change is <n> lines, over the limit of <max>.";
pub const BINARY_FILE: &str = "the change includes the binary file <path>.";
pub const NOT_OWN: &str = "the pull request is not the factory's own.";
pub const CLOSED: &str = "the pull request is closed.";
pub const DRAFT: &str = "the pull request is a draft.";
pub const OTHER_REPOSITORY: &str = "the pull request comes from another repository.";
pub const NOT_DEFAULT_BRANCH: &str = "the pull request does not target the default branch.";
pub const BASE_MOVED: &str = "the default branch moved after the review.";
pub const NO_RULESET: &str =
    "the default branch has no ruleset requiring checks and up-to-date branches.";
pub const RULESET_BYPASSABLE: &str = "the ruleset <name> can be bypassed by the merging login.";
pub const RULESET_SILENT: &str =
    "the ruleset <name> does not say whether the merging login can bypass it.";
pub const CONFLICT: &str = "GitHub reports a merge conflict.";
pub const MERGEABLE_UNKNOWN: &str =
    "GitHub did not say the pull request is mergeable after three reads.";
pub const UNRESOLVED_THREAD: &str = "the pull request has an unresolved review thread.";
pub const CHANGES_REQUESTED: &str = "a review requests changes.";
pub const INSTRUCTOR_WROTE: &str = "an instructor has written on this pull request, or on its issue since it was first set to factory:ready.";
pub const READY_NOT_SHOWN: &str = "GitHub does not show when the issue was first set to factory:ready, so the factory cannot tell what an instructor wrote since.";
pub const NEEDS_A_PERSON: &str = "1 acceptance criterion needs a person.";
pub const NEED_A_PERSON: &str = "<n> acceptance criteria need a person.";
pub const WAIT_MERGEABILITY: &str = "GitHub's mergeability check";
pub const WAIT_CHECK: &str = "the required check <name>";
pub const WAIT_FACTORY_PAUSE: &str = "the factory pause";
pub const WAIT_SWITCH: &str = "the project's Factory switch";
pub const WAIT_MACHINE_PAUSE: &str = "the pause on this machine";

const WHAT_PASS: &str = "the council's pass";
const WHAT_SEATS: &str = "the seats' verdicts";
const WHAT_GATE: &str = "the run's gate";
const WHAT_MACHINE: &str = "the run's machine";
const WHAT_CHECKS: &str = "the required checks";
const WHAT_FINDINGS: &str = "the pull request's findings";
const WHAT_FILES: &str = "the change's file list";
const WHAT_PULL_REQUEST: &str = "the pull request";
const WHAT_TIP: &str = "the default branch's tip";
const WHAT_RULES: &str = "the default branch's rules";
const WHAT_RULESETS: &str = "the rulesets";
const WHAT_MERGEABILITY: &str = "GitHub's mergeability";
const WHAT_THREADS: &str = "the pull request's review threads";
const WHAT_REVIEWS: &str = "the pull request's reviews";
const WHAT_NEEDS_PERSON: &str = "the criteria that need a person";

const FIXED_PROTECTED: [&str; 7] = [
    ".github",
    ".dw",
    ".claude",
    ".review.md",
    "claude.md",
    "agents.md",
    ".gitmodules",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeatVerdict {
    pub lens: CouncilLens,
    pub win: Win,
    pub risk: Risk,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckState {
    Green,
    Pending { within_checks_minutes: bool },
    Red,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequiredCheck {
    pub name: String,
    pub state: Option<CheckState>,
    pub bound: bool,
    pub branch_gone: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ruleset {
    pub name: String,
    pub current_user_can_bypass: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mergeable {
    Clean,
    Conflicting,
    Unknown { passes: u32 },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Standing {
    pub own: Option<bool>,
    pub open: Option<bool>,
    pub draft: Option<bool>,
    pub same_repo: Option<bool>,
    pub targets_default: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeFacts {
    pub clean_pass: Option<bool>,
    pub seats: Option<Vec<SeatVerdict>>,
    pub every_seat_ran: bool,
    pub ci_attempt: Option<bool>,
    pub built_on_vims: Option<bool>,
    pub checks: Option<Vec<RequiredCheck>>,
    pub settled_by_person_or_ruling: Option<bool>,
    pub diff_facts: Option<Vec<u8>>,
    pub protected: Vec<String>,
    pub max_lines: u64,
    pub own: Option<bool>,
    pub open: Option<bool>,
    pub draft: Option<bool>,
    pub same_repo: Option<bool>,
    pub targets_default: Option<bool>,
    pub base_is_tip: Option<bool>,
    pub rules_require_checks_and_up_to_date: Option<bool>,
    pub rulesets: Option<Vec<Ruleset>>,
    pub mergeable: Option<Mergeable>,
    pub unresolved_threads: Option<u32>,
    pub changes_requested: Option<u32>,
    pub factory_paused: Option<bool>,
    pub factory_switch_on: Option<bool>,
    pub coordinator_paused: Option<bool>,
    pub needs_person: Option<u32>,
    pub head_moved: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Condition {
    Holds,
    Fails(String),
    Waits(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    GateGone,
    Fails { condition: usize, words: String },
    Waits { wait: String },
    Merge,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileFact {
    pub old_path: String,
    pub new_path: String,
    pub old_mode: String,
    pub new_mode: String,
    pub status: char,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unreadable;

pub const MERGE_LOST: &str =
    "Not merged by the factory: the answer to its merge was lost, so it will not send it again.";

pub fn merge_refused(message: &str) -> String {
    let message = message.trim_end_matches('.');
    format!("{NOT_MERGED}GitHub refused the merge: {message}.")
}

pub fn will_merge_once(wait: &str) -> String {
    WILL_MERGE.replace("<wait>", wait)
}

pub(super) fn fail(words: &str) -> Condition {
    Condition::Fails(format!("{NOT_MERGED}{words}"))
}

fn unread(what: &str) -> Condition {
    fail(&COULD_NOT_READ.replace("<what>", what))
}

fn with_name(template: &str, name: &str) -> String {
    template.replace("<name>", &for_github(name))
}

fn with_path(template: &str, path: &str) -> String {
    template.replace("<path>", &for_github(path))
}

fn first_failure(items: impl IntoIterator<Item = Condition>) -> Condition {
    items
        .into_iter()
        .find(|item| item != &Condition::Holds)
        .unwrap_or(Condition::Holds)
}

fn flag(value: Option<bool>, what: &str, holds_when: bool, words: &str) -> Option<Condition> {
    match value {
        None => Some(unread(what)),
        Some(got) if got != holds_when => Some(fail(words)),
        Some(_) => None,
    }
}

fn condition_1(facts: &MergeFacts) -> Condition {
    flag(facts.clean_pass, WHAT_PASS, true, PASS_SECOND_TURN).unwrap_or(Condition::Holds)
}

fn condition_2(facts: &MergeFacts) -> Condition {
    let Some(seats) = facts.seats.as_ref().filter(|seats| !seats.is_empty()) else {
        return unread(WHAT_SEATS);
    };
    let missing = CouncilLens::ALL
        .into_iter()
        .find(|lens| seats.iter().all(|seat| seat.lens != *lens));
    if let Some(lens) = missing {
        fail(&NO_LENS.replace("<lens>", &lens.as_str().replace('_', " ")))
    } else if !facts.every_seat_ran {
        fail(SEAT_NOT_RUN)
    } else if seats.iter().any(|seat| seat.risk == Risk::High) {
        fail(RISK_HIGH)
    } else if seats.iter().any(|seat| seat.risk == Risk::Medium) {
        fail(RISK_MEDIUM)
    } else if seats.iter().any(|seat| seat.win == Win::Low) {
        fail(WIN_LOW)
    } else if seats.iter().any(|seat| seat.win == Win::Medium) {
        fail(WIN_MEDIUM)
    } else {
        Condition::Holds
    }
}

fn condition_3(facts: &MergeFacts) -> Condition {
    if let Some(found) = flag(facts.ci_attempt, WHAT_GATE, true, NOT_GATED_IN_CI) {
        return found;
    }
    if let Some(found) = flag(facts.built_on_vims, WHAT_MACHINE, false, BUILT_ON_VIMS) {
        return found;
    }
    checks_condition(facts.checks.as_deref())
}

pub fn checks_condition(checks: Option<&[RequiredCheck]>) -> Condition {
    let Some(checks) = checks else {
        return unread(WHAT_CHECKS);
    };
    if checks.is_empty() {
        return fail(NO_REQUIRED_CHECK);
    }
    let mut wait = None;
    for check in checks {
        match (&check.state, check.bound) {
            (None, _) => return unread(&with_name(WAIT_CHECK, &check.name)),
            (_, false) if check.branch_gone => {
                return fail(&with_name(CHECK_BRANCH_GONE, &check.name));
            }
            (_, false) => return fail(&with_name(CHECK_NOT_BOUND, &check.name)),
            (Some(CheckState::Red), _) => return fail(&with_name(CHECK_FAILED, &check.name)),
            (
                Some(CheckState::Pending {
                    within_checks_minutes: false,
                }),
                _,
            ) => return fail(&with_name(CHECK_TIMED_OUT, &check.name)),
            (
                Some(CheckState::Pending {
                    within_checks_minutes: true,
                }),
                _,
            ) => {
                wait.get_or_insert_with(|| with_name(WAIT_CHECK, &check.name));
            }
            (Some(CheckState::Green), _) => {}
        }
    }
    wait.map_or(Condition::Holds, Condition::Waits)
}

fn condition_4(facts: &MergeFacts) -> Condition {
    flag(
        facts.settled_by_person_or_ruling,
        WHAT_FINDINGS,
        false,
        SETTLED,
    )
    .unwrap_or(Condition::Holds)
}

fn condition_5(facts: &MergeFacts, files: Option<&[FileFact]>) -> Condition {
    let Some(files) = files else {
        return unread(WHAT_FILES);
    };
    match touch(files, &facts.protected) {
        Some(Touch::Path(path)) => fail(&with_path(PROTECTED_PATH, &path)),
        Some(Touch::Link(path)) => fail(&with_path(LINK_PATH, &path)),
        None => Condition::Holds,
    }
}

pub(super) fn line_total(files: &[FileFact]) -> u64 {
    files
        .iter()
        .map(|file| {
            file.additions
                .unwrap_or(0)
                .saturating_add(file.deletions.unwrap_or(0))
        })
        .fold(0, u64::saturating_add)
}

fn condition_6(facts: &MergeFacts, files: Option<&[FileFact]>) -> Condition {
    let Some(files) = files else {
        return unread(WHAT_FILES);
    };
    let total = line_total(files);
    if total > facts.max_lines {
        return fail(
            &TOO_MANY_LINES
                .replace("<n>", &total.to_string())
                .replace("<max>", &facts.max_lines.to_string()),
        );
    }
    match files
        .iter()
        .find(|file| file.additions.is_none() || file.deletions.is_none())
    {
        Some(file) => fail(&with_path(BINARY_FILE, &file.new_path)),
        None => Condition::Holds,
    }
}

fn condition_7(facts: &MergeFacts) -> Condition {
    standing_condition(&Standing {
        own: facts.own,
        open: facts.open,
        draft: facts.draft,
        same_repo: facts.same_repo,
        targets_default: facts.targets_default,
    })
}

pub fn standing_condition(pull: &Standing) -> Condition {
    first_failure(
        [
            flag(pull.own, WHAT_PULL_REQUEST, true, NOT_OWN),
            flag(pull.open, WHAT_PULL_REQUEST, true, CLOSED),
            flag(pull.draft, WHAT_PULL_REQUEST, false, DRAFT),
            flag(pull.same_repo, WHAT_PULL_REQUEST, true, OTHER_REPOSITORY),
            flag(
                pull.targets_default,
                WHAT_PULL_REQUEST,
                true,
                NOT_DEFAULT_BRANCH,
            ),
        ]
        .into_iter()
        .map(|found| found.unwrap_or(Condition::Holds)),
    )
}

fn condition_8(facts: &MergeFacts) -> Condition {
    if let Some(found) = flag(facts.base_is_tip, WHAT_TIP, true, BASE_MOVED) {
        return found;
    }
    if let Some(found) = flag(
        facts.rules_require_checks_and_up_to_date,
        WHAT_RULES,
        true,
        NO_RULESET,
    ) {
        return found;
    }
    if facts.rulesets.as_ref().is_some_and(Vec::is_empty) {
        return fail(NO_RULESET);
    }
    bypass_condition(facts.rulesets.as_deref())
}

pub fn bypass_condition(rulesets: Option<&[Ruleset]>) -> Condition {
    let Some(rulesets) = rulesets else {
        return unread(WHAT_RULESETS);
    };
    for ruleset in rulesets {
        match ruleset.current_user_can_bypass.as_deref() {
            None => return fail(&with_name(RULESET_SILENT, &ruleset.name)),
            Some("never") => {}
            Some(_) => return fail(&with_name(RULESET_BYPASSABLE, &ruleset.name)),
        }
    }
    Condition::Holds
}

fn condition_9(facts: &MergeFacts) -> Condition {
    match &facts.mergeable {
        None => unread(WHAT_MERGEABILITY),
        Some(Mergeable::Clean) => Condition::Holds,
        Some(Mergeable::Conflicting) => fail(CONFLICT),
        Some(Mergeable::Unknown { passes }) if *passes < 3 => {
            Condition::Waits(WAIT_MERGEABILITY.to_owned())
        }
        Some(Mergeable::Unknown { .. }) => fail(MERGEABLE_UNKNOWN),
    }
}

fn condition_10(facts: &MergeFacts) -> Condition {
    reviews_condition(facts.unresolved_threads, facts.changes_requested)
}

fn reviews_condition(threads: Option<u32>, changes_requested: Option<u32>) -> Condition {
    match threads {
        None => unread(WHAT_THREADS),
        Some(threads) if threads > 0 => fail(UNRESOLVED_THREAD),
        Some(_) => changes_condition(changes_requested),
    }
}

pub fn changes_condition(changes_requested: Option<u32>) -> Condition {
    match changes_requested {
        None => unread(WHAT_REVIEWS),
        Some(reviews) if reviews > 0 => fail(CHANGES_REQUESTED),
        Some(_) => Condition::Holds,
    }
}

fn condition_11(facts: &MergeFacts) -> Condition {
    let (Some(paused), Some(switch_on), Some(machine_paused)) = (
        facts.factory_paused,
        facts.factory_switch_on,
        facts.coordinator_paused,
    ) else {
        return if facts.factory_paused.is_none() {
            unread(WAIT_FACTORY_PAUSE)
        } else if facts.factory_switch_on.is_none() {
            unread(WAIT_SWITCH)
        } else {
            unread(WAIT_MACHINE_PAUSE)
        };
    };
    pause_wait(paused, switch_on, machine_paused)
        .map_or(Condition::Holds, |wait| Condition::Waits(wait.to_owned()))
}

fn condition_12(facts: &MergeFacts) -> Condition {
    match facts.needs_person {
        None => unread(WHAT_NEEDS_PERSON),
        Some(0) => Condition::Holds,
        Some(1) => fail(NEEDS_A_PERSON),
        Some(n) => fail(&NEED_A_PERSON.replace("<n>", &n.to_string())),
    }
}

pub fn pause_wait(paused: bool, switch_on: bool, machine_paused: bool) -> Option<&'static str> {
    if paused {
        Some(WAIT_FACTORY_PAUSE)
    } else if !switch_on {
        Some(WAIT_SWITCH)
    } else if machine_paused {
        Some(WAIT_MACHINE_PAUSE)
    } else {
        None
    }
}

pub fn check_waited(wait: &str) -> Option<&str> {
    wait.strip_prefix(WAIT_CHECK.strip_suffix("<name>")?)
}

pub fn conditions(facts: &MergeFacts) -> [Condition; 12] {
    let files = facts
        .diff_facts
        .as_deref()
        .and_then(|raw| diff_facts(raw).ok());
    [
        condition_1(facts),
        condition_2(facts),
        condition_3(facts),
        condition_4(facts),
        condition_5(facts, files.as_deref()),
        condition_6(facts, files.as_deref()),
        condition_7(facts),
        condition_8(facts),
        condition_9(facts),
        condition_10(facts),
        condition_11(facts),
        condition_12(facts),
    ]
}

pub fn decide(facts: &MergeFacts) -> Decision {
    let red = facts.checks.as_ref().is_some_and(|checks| {
        checks
            .iter()
            .any(|check| check.state == Some(CheckState::Red))
    });
    if facts.head_moved || red {
        return Decision::GateGone;
    }
    let all = conditions(facts);
    for (index, found) in all.iter().enumerate() {
        if let Condition::Fails(words) = found {
            return Decision::Fails {
                condition: index + 1,
                words: words.clone(),
            };
        }
    }
    for found in &all {
        if let Condition::Waits(wait) = found {
            return Decision::Waits { wait: wait.clone() };
        }
    }
    Decision::Merge
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Touch {
    Path(String),
    Link(String),
}

fn is_protected_path(path: &str, prefixes: &[String]) -> bool {
    let lower = path.to_lowercase();
    let segments: Vec<&str> = lower.split('/').collect();
    if segments
        .iter()
        .any(|segment| FIXED_PROTECTED.contains(segment))
    {
        return true;
    }
    prefixes.iter().any(|prefix| {
        let prefix = prefix.to_lowercase();
        let wanted: Vec<&str> = prefix.split('/').collect();
        !prefix.is_empty()
            && segments.len() >= wanted.len()
            && segments[..wanted.len()] == wanted[..]
    })
}

fn is_link_mode(mode: &str) -> bool {
    mode == "120000" || mode == "160000"
}

fn touched(files: &[FileFact], prefixes: &[String]) -> Vec<Touch> {
    let mut found = Vec::new();
    for file in files {
        let old = Some(&file.old_path).filter(|old| **old != file.new_path);
        let paths = old.into_iter().chain([&file.new_path]);
        let before = found.len();
        found.extend(
            paths
                .filter(|path| is_protected_path(path, prefixes))
                .map(|path| Touch::Path(path.clone())),
        );
        let link = is_link_mode(&file.old_mode) || is_link_mode(&file.new_mode);
        if found.len() == before && link {
            found.push(Touch::Link(file.new_path.clone()));
        }
    }
    found
}

fn touch(files: &[FileFact], prefixes: &[String]) -> Option<Touch> {
    touched(files, prefixes).into_iter().next()
}

pub fn protected(files: &[FileFact], prefixes: &[String]) -> Option<String> {
    touch(files, prefixes).map(|found| match found {
        Touch::Path(path) | Touch::Link(path) => path,
    })
}

struct RawEntry {
    old_path: String,
    new_path: String,
    old_mode: String,
    new_mode: String,
    status: char,
}

fn mode_of(text: &str) -> Result<String, Unreadable> {
    if text.len() == 6 && text.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        Ok(text.to_owned())
    } else {
        Err(Unreadable)
    }
}

fn status_of(text: &str) -> Result<char, Unreadable> {
    let mut chars = text.chars();
    match (chars.next(), chars.as_str()) {
        (Some(letter @ ('A' | 'D' | 'M' | 'T')), "") => Ok(letter),
        (Some('R'), score) if score.bytes().all(|b| b.is_ascii_digit()) => Ok('R'),
        _ => Err(Unreadable),
    }
}

fn path_token<'a>(tokens: &[&'a str], at: usize) -> Result<&'a str, Unreadable> {
    match tokens.get(at) {
        Some(path) if !path.is_empty() => Ok(path),
        _ => Err(Unreadable),
    }
}

fn raw_entry(tokens: &[&str], at: &mut usize) -> Result<RawEntry, Unreadable> {
    let header = tokens[*at].strip_prefix(':').ok_or(Unreadable)?;
    let fields: Vec<&str> = header.split(' ').collect();
    let [old_mode, new_mode, _, _, status] = fields[..] else {
        return Err(Unreadable);
    };
    let old_mode = mode_of(old_mode)?;
    let new_mode = mode_of(new_mode)?;
    let status = status_of(status)?;
    let first = path_token(tokens, *at + 1)?.to_owned();
    let (old_path, new_path) = if status == 'R' {
        let second = path_token(tokens, *at + 2)?.to_owned();
        *at += 3;
        (first, second)
    } else {
        *at += 2;
        (first.clone(), first)
    };
    Ok(RawEntry {
        old_path,
        new_path,
        old_mode,
        new_mode,
        status,
    })
}

fn count_of(text: &str) -> Result<Option<u64>, Unreadable> {
    if text == "-" {
        return Ok(None);
    }
    digits(text).map(Some).ok_or(Unreadable)
}

pub fn diff_facts(raw: &[u8]) -> Result<Vec<FileFact>, Unreadable> {
    let Some((&last, body)) = raw.split_last() else {
        return Ok(Vec::new());
    };
    if last != 0 {
        return Err(Unreadable);
    }
    let tokens = body
        .split(|byte| *byte == 0)
        .map(|token| std::str::from_utf8(token).map_err(|_| Unreadable))
        .collect::<Result<Vec<&str>, Unreadable>>()?;
    let mut at = 0;
    let mut entries = Vec::new();
    while tokens.get(at).is_some_and(|token| token.starts_with(':')) {
        entries.push(raw_entry(&tokens, &mut at)?);
    }
    let mut files = Vec::with_capacity(entries.len());
    for entry in entries {
        let header = tokens.get(at).ok_or(Unreadable)?;
        let mut parts = header.splitn(3, '\t');
        let (Some(additions), Some(deletions), Some(path)) =
            (parts.next(), parts.next(), parts.next())
        else {
            return Err(Unreadable);
        };
        let additions = count_of(additions)?;
        let deletions = count_of(deletions)?;
        if additions.is_none() != deletions.is_none() {
            return Err(Unreadable);
        }
        if entry.status == 'R' {
            if !path.is_empty()
                || tokens.get(at + 1) != Some(&entry.old_path.as_str())
                || tokens.get(at + 2) != Some(&entry.new_path.as_str())
            {
                return Err(Unreadable);
            }
            at += 3;
        } else {
            if path != entry.new_path {
                return Err(Unreadable);
            }
            at += 1;
        }
        files.push(FileFact {
            old_path: entry.old_path,
            new_path: entry.new_path,
            old_mode: entry.old_mode,
            new_mode: entry.new_mode,
            status: entry.status,
            additions,
            deletions,
        });
    }
    if at != tokens.len() {
        return Err(Unreadable);
    }
    Ok(files)
}
