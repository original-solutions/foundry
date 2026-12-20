use std::collections::{BTreeMap, BTreeSet};

use foundry_proto::factory::RunEvent;

use crate::factory::github::read::is_instructor;
use crate::factory::ledger::Ledger;
use crate::factory::ledger::events::{Event, names};
use crate::factory::ledger::steps::{
    CouncilKind, CouncilSettle, CouncilSite, Step, council_number,
};
use crate::secrets::is_login;
use crate::store::StoreError;

pub const FINDING_LIMIT: usize = 20;
pub const TEXT_LIMIT: usize = 500;
pub const NO_FINDING: &str = "a no that names no finding";

const READY: &str = "COUNCIL-READY: ";
const WIN: &str = "WIN: ";
const RISK: &str = "RISK: ";
const FINDING: &str = "FINDING: ";
const STILL_OPEN: &str = "STILL-OPEN: ";
const SETTLE: &str = "settle ";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Win {
    High,
    Medium,
    Low,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Risk {
    Low,
    Medium,
    High,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Site {
    None,
    At { path: String, line: u32 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FindingId {
    New,
    Known(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub id: FindingId,
    pub site: Site,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub ready: bool,
    pub win: Win,
    pub risk: Risk,
    pub findings: Vec<Finding>,
    pub still_open: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoVerdict {
    Missing,
    Malformed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tag {
    Ready,
    Win,
    Risk,
    Finding,
    StillOpen,
}

impl Tag {
    fn of(line: &str) -> Option<(Tag, &str)> {
        [
            (READY, Tag::Ready),
            (WIN, Tag::Win),
            (RISK, Tag::Risk),
            (FINDING, Tag::Finding),
            (STILL_OPEN, Tag::StillOpen),
        ]
        .into_iter()
        .find_map(|(prefix, tag)| {
            line.strip_prefix(prefix)
                .or_else(|| (line == prefix.trim_end()).then_some(""))
                .map(|rest| (tag, rest))
        })
    }

    fn name(self) -> &'static str {
        match self {
            Tag::Ready => "COUNCIL-READY",
            Tag::Win => "WIN",
            Tag::Risk => "RISK",
            Tag::Finding => "FINDING",
            Tag::StillOpen => "STILL-OPEN",
        }
    }

    fn follows(self, before: Tag) -> bool {
        matches!(
            (before, self),
            (Tag::Ready, Tag::Win)
                | (Tag::Win, Tag::Risk)
                | (Tag::Risk | Tag::Finding, Tag::Finding | Tag::StillOpen)
        )
    }
}

fn malformed(reason: impl Into<String>) -> NoVerdict {
    NoVerdict::Malformed(reason.into())
}

fn word<T: Copy>(value: &str, words: &[(&str, T)]) -> Option<T> {
    let value = value.trim();
    words
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(value))
        .map(|(_, word)| *word)
}

fn known_id(text: &str) -> Option<String> {
    let id = text.trim().to_ascii_lowercase();
    council_number(&id).map(|_| id)
}

fn cut(text: &str) -> String {
    text.chars().take(TEXT_LIMIT).collect()
}

fn finding(rest: &str) -> Result<Finding, NoVerdict> {
    let (id, rest) = rest
        .split_once(" | ")
        .ok_or_else(|| malformed("a FINDING line does not have three fields"))?;
    let (site, text) = rest
        .split_once(" | ")
        .ok_or_else(|| malformed("a FINDING line does not have three fields"))?;
    let id = if id.trim().eq_ignore_ascii_case("new") {
        FindingId::New
    } else {
        FindingId::Known(known_id(id).ok_or_else(|| malformed("a FINDING id is not new or c<n>"))?)
    };
    let site = match site.trim() {
        "-" => Site::None,
        site => {
            let (path, line) = site
                .rsplit_once(':')
                .ok_or_else(|| malformed("a FINDING site is not <path>:<line> or -"))?;
            let line = Some(line)
                .filter(|line| !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|line| line.parse::<u32>().ok())
                .filter(|line| *line > 0)
                .ok_or_else(|| malformed("a FINDING line is not a positive whole number"))?;
            if path.is_empty() {
                return Err(malformed("a FINDING site has no path"));
            }
            Site::At {
                path: path.to_owned(),
                line,
            }
        }
    };
    let text = text.trim();
    if text.is_empty() {
        return Err(malformed("a FINDING line has an empty text"));
    }
    Ok(Finding {
        id,
        site,
        text: cut(text),
    })
}

fn still_open(rest: &str, ids: &Ids) -> Result<Vec<String>, NoVerdict> {
    if rest.trim().eq_ignore_ascii_case("none") {
        return Ok(Vec::new());
    }
    let mut named: Vec<String> = Vec::new();
    for item in rest.split(',') {
        if item.trim().eq_ignore_ascii_case("none") {
            return Err(malformed("STILL-OPEN names none beside an id"));
        }
        let id = known_id(item).ok_or_else(|| malformed("a STILL-OPEN id is not c<n>"))?;
        if named.contains(&id) {
            return Err(malformed(format!("STILL-OPEN names {id} twice")));
        }
        if !ids.earlier.contains(&id) {
            return Err(malformed(format!(
                "STILL-OPEN names {id}, which is not open from an earlier review"
            )));
        }
        named.push(id);
    }
    Ok(named)
}

pub fn parse(message: &str, ids: &Ids) -> Result<Verdict, NoVerdict> {
    let lines: Vec<&str> = message.trim_end().lines().collect();
    let start = lines
        .iter()
        .rposition(|line| Tag::of(line).is_none())
        .map_or(0, |at| at + 1);
    let block = &lines[start..];
    if !matches!(
        block.first().and_then(|line| Tag::of(line)),
        Some((Tag::Ready, _))
    ) {
        return Err(NoVerdict::Missing);
    }
    let mut seen: Vec<Tag> = Vec::new();
    let mut ready = None;
    let mut win = None;
    let mut risk = None;
    let mut findings: Vec<Finding> = Vec::new();
    let mut still: Option<Vec<String>> = None;
    for line in block {
        let Some((tag, rest)) = Tag::of(line) else {
            return Err(NoVerdict::Missing);
        };
        if tag != Tag::Finding && seen.contains(&tag) {
            return Err(malformed(format!("a second {} line", tag.name())));
        }
        if let Some(before) = seen.last()
            && !tag.follows(*before)
        {
            return Err(malformed(format!(
                "the {} line is out of order after {}",
                tag.name(),
                before.name()
            )));
        }
        seen.push(tag);
        match tag {
            Tag::Ready => {
                ready = Some(
                    word(rest, &[("yes", true), ("no", false)])
                        .ok_or_else(|| malformed("COUNCIL-READY is not yes or no"))?,
                );
            }
            Tag::Win => {
                win = Some(
                    word(
                        rest,
                        &[
                            ("high", Win::High),
                            ("medium", Win::Medium),
                            ("low", Win::Low),
                        ],
                    )
                    .ok_or_else(|| malformed("WIN is not high, medium or low"))?,
                );
            }
            Tag::Risk => {
                risk = Some(
                    word(
                        rest,
                        &[
                            ("low", Risk::Low),
                            ("medium", Risk::Medium),
                            ("high", Risk::High),
                        ],
                    )
                    .ok_or_else(|| malformed("RISK is not low, medium or high"))?,
                );
            }
            Tag::Finding => {
                if findings.len() == FINDING_LIMIT {
                    return Err(malformed(format!(
                        "more than {FINDING_LIMIT} FINDING lines"
                    )));
                }
                let found = finding(rest)?;
                if let FindingId::Known(id) = &found.id {
                    if findings.iter().any(|f| f.id == found.id) {
                        return Err(malformed(format!("{id} is on two FINDING lines")));
                    }
                    if !ids.allows(id) {
                        return Err(malformed(format!(
                            "{id} is not an open id of this pull request"
                        )));
                    }
                }
                findings.push(found);
            }
            Tag::StillOpen => still = Some(still_open(rest, ids)?),
        }
    }
    let (Some(ready), Some(win), Some(risk)) = (ready, win, risk) else {
        let lacking = if win.is_none() { "WIN" } else { "RISK" };
        return Err(malformed(format!("the block has no {lacking} line")));
    };
    if still.is_none() && !ids.earlier.is_empty() {
        return Err(malformed(
            "no STILL-OPEN line, and the pull request has open findings",
        ));
    }
    let named = !findings.is_empty() || still.as_ref().is_some_and(|ids| !ids.is_empty());
    if !ready && !named {
        return Err(malformed(NO_FINDING));
    }
    Ok(Verdict {
        ready: ready && !named,
        win,
        risk,
        findings,
        still_open: still,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ids {
    earlier: Vec<String>,
    given: BTreeSet<String>,
}

impl Ids {
    pub fn new(record: &Record, given: &[String]) -> Ids {
        Ids {
            earlier: record.open(),
            given: given
                .iter()
                .filter(|id| record.get(id).is_none())
                .cloned()
                .collect(),
        }
    }

    pub fn allows(&self, id: &str) -> bool {
        self.earlier.iter().any(|open| open == id) || self.given.contains(id)
    }

    pub fn earlier_open(&self) -> Vec<String> {
        self.earlier.clone()
    }
}

pub fn number(turns: &[Verdict], next_free: u64) -> (Vec<Verdict>, u64) {
    let mut next = next_free;
    let numbered = turns
        .iter()
        .map(|verdict| {
            let mut verdict = verdict.clone();
            for finding in &mut verdict.findings {
                if finding.id == FindingId::New {
                    finding.id = FindingId::Known(format!("c{next}"));
                    next += 1;
                }
            }
            verdict
        })
        .collect();
    (numbered, next)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Pending,
    Open,
    Closed,
    Settled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub id: String,
    pub text: String,
    pub site: Site,
    pub state: State,
    pub head: String,
    pub raised_ms: u64,
}

pub type Settle = CouncilSettle;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pr: u64,
    kind: CouncilKind,
    held: BTreeMap<u64, Held>,
    settled: Vec<Settle>,
}

fn step_of(event: &RunEvent) -> Option<Step> {
    if event.event != names::STEP_CHANGED {
        return None;
    }
    match Event::from_parts(&event.event, &event.data)? {
        Event::StepChanged { step } => Some(Step::parse(&step)),
        _ => None,
    }
}

fn site_of(site: Option<&CouncilSite>) -> Site {
    site.map_or(Site::None, |site| Site::At {
        path: site.path.clone(),
        line: site.line,
    })
}

fn council_site(site: &Site) -> Option<CouncilSite> {
    match site {
        Site::None => None,
        Site::At { path, line } => Some(CouncilSite {
            path: path.clone(),
            line: *line,
        }),
    }
}

impl Record {
    pub fn new(pr: u64, kind: CouncilKind) -> Record {
        Record {
            pr,
            kind,
            held: BTreeMap::new(),
            settled: Vec::new(),
        }
    }

    pub fn read(
        ledger: &Ledger,
        repo: &str,
        issue: u64,
        pr: u64,
        kind: CouncilKind,
    ) -> Result<Record, StoreError> {
        let mut record = Record::new(pr, kind);
        for event in ledger.issue_events(repo, issue)? {
            if let Some(step) = step_of(&event) {
                record.fold(&step, event.ms);
            }
        }
        Ok(record)
    }

    fn fold(&mut self, step: &Step, ms: u64) {
        match step {
            Step::CouncilFinding {
                pr,
                kind,
                id,
                head,
                site,
                text,
            } if *pr == self.pr && *kind == self.kind => {
                if let Some(n) = council_number(id) {
                    self.held.entry(n).or_insert_with(|| Held {
                        id: id.clone(),
                        text: text.clone(),
                        site: site_of(site.as_ref()),
                        state: State::Pending,
                        head: head.clone(),
                        raised_ms: ms,
                    });
                }
            }
            Step::CouncilSaved {
                pr,
                kind,
                open,
                closed,
                settled,
                ..
            } if *pr == self.pr && *kind == self.kind => {
                self.mark(open.iter().map(String::as_str), State::Open);
                self.mark(closed.iter().map(String::as_str), State::Closed);
                self.mark(
                    settled.iter().map(|settle| settle.id.as_str()),
                    State::Settled,
                );
            }
            _ => {}
        }
    }

    fn mark<'a>(&mut self, ids: impl Iterator<Item = &'a str>, state: State) {
        for id in ids {
            if let Some(held) = council_number(id).and_then(|n| self.held.get_mut(&n))
                && held.state != State::Settled
            {
                held.state = state;
            }
        }
    }

    pub fn pr(&self) -> u64 {
        self.pr
    }

    pub fn kind(&self) -> CouncilKind {
        self.kind
    }

    pub fn get(&self, id: &str) -> Option<&Held> {
        council_number(id).and_then(|n| self.held.get(&n))
    }

    pub fn open(&self) -> Vec<String> {
        self.held
            .values()
            .filter(|held| held.state == State::Open)
            .map(|held| held.id.clone())
            .collect()
    }

    pub fn next_free(&self) -> u64 {
        self.held.keys().next_back().map_or(1, |n| n + 1)
    }

    pub fn settle(&mut self, settles: Vec<Settle>) {
        for settle in settles {
            let fresh = council_number(&settle.id)
                .and_then(|n| self.held.get_mut(&n))
                .filter(|held| held.state != State::Settled);
            if let Some(held) = fresh {
                held.state = State::Settled;
                self.settled.push(settle);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completed {
    pub review: u32,
    pub head: String,
    pub base: String,
    pub passed_in_turn_one: bool,
    pub seats: Vec<Verdict>,
}

pub fn complete(record: &Record, review: &Completed) -> Vec<Step> {
    let mut steps = Vec::new();
    let mut open: BTreeMap<u64, String> = BTreeMap::new();
    let mut add = |id: &str| -> bool {
        match council_number(id) {
            Some(n)
                if record
                    .held
                    .get(&n)
                    .is_none_or(|held| held.state != State::Settled) =>
            {
                open.insert(n, id.to_owned()).is_none()
            }
            _ => false,
        }
    };
    for verdict in &review.seats {
        for found in &verdict.findings {
            let FindingId::Known(id) = &found.id else {
                continue;
            };
            if add(id) && record.get(id).is_none() {
                steps.push(Step::CouncilFinding {
                    pr: record.pr,
                    kind: record.kind,
                    id: id.clone(),
                    head: review.head.clone(),
                    site: council_site(&found.site),
                    text: found.text.clone(),
                });
            }
        }
        for id in verdict.still_open.iter().flatten() {
            add(id);
        }
    }
    let closed = record
        .held
        .iter()
        .filter(|(n, held)| held.state == State::Open && !open.contains_key(n))
        .map(|(_, held)| held.id.clone())
        .collect();
    let clean = review.passed_in_turn_one
        && open.is_empty()
        && review.seats.iter().all(|verdict| verdict.ready);
    steps.push(Step::CouncilSaved {
        pr: record.pr,
        kind: record.kind,
        review: review.review,
        head: review.head.clone(),
        base: review.base.clone(),
        clean,
        open: open.into_values().collect(),
        closed,
        settled: record.settled.clone(),
    });
    steps
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comment {
    pub author: Option<String>,
    pub typename: String,
    pub at_ms: u64,
    pub body: String,
}

pub fn settles(
    comments: &[Comment],
    instructors: &[String],
    never: &[String],
    record: &Record,
) -> Vec<Settle> {
    let mut found: Vec<Settle> = Vec::new();
    for comment in comments {
        let Some(author) = comment.author.as_deref() else {
            continue;
        };
        let trusted = comment.typename == "User"
            && is_login(author)
            && is_instructor(Some(author), instructors)
            && !never.iter().any(|login| login.eq_ignore_ascii_case(author));
        if !trusted {
            continue;
        }
        for line in comment.body.lines().map(str::trim_end) {
            let Some((id, reason)) = line
                .strip_prefix(SETTLE)
                .and_then(|rest| rest.split_once(": "))
            else {
                continue;
            };
            let reason = reason.trim();
            let settles = record.get(id).is_some_and(|held| {
                matches!(held.state, State::Open | State::Closed) && held.raised_ms < comment.at_ms
            });
            if settles && !reason.is_empty() && !found.iter().any(|settle| settle.id == id) {
                found.push(Settle {
                    id: id.to_owned(),
                    login: author.to_owned(),
                    reason: cut(reason),
                });
            }
        }
    }
    found
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mark {
    Review {
        open: BTreeSet<String>,
        sent_back: bool,
    },
    FeedbackRound,
}

pub fn no_progress(history: &[Mark]) -> bool {
    let Some((Mark::Review { open, .. }, earlier)) = history.split_last() else {
        return false;
    };
    if open.is_empty() {
        return false;
    }
    for mark in earlier.iter().rev() {
        match mark {
            Mark::FeedbackRound => return false,
            Mark::Review {
                open: before,
                sent_back: true,
            } => return before == open,
            Mark::Review { .. } => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use foundry_proto::factory::RunId;
    use foundry_proto::ids::MachineId;
    use tempfile::TempDir;

    use super::*;
    use crate::factory::ledger::Ledger;
    use crate::factory::ledger::events::{Event, Outcome};
    use crate::factory::ledger::steps::{CouncilKind, CouncilSettle, CouncilSite, Step};
    use crate::factory::ledger::testing::{T0, open_store, test_cause, ticking};

    const REPO: &str = "rawphp/softfac";
    const ISSUE: u64 = 8;
    const PR: u64 = 41;
    const HEAD: &str = "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567";
    const NEXT: &str = "9e8d7c6b5a4f30718293a4b5c6d7e8f901234567";
    const BASE: &str = "0a1b2c3d4e5f60718293a4b5c6d7e8f901234567";

    fn open_ledger() -> (TempDir, Ledger) {
        let (dir, store) = open_store();
        let ledger = crate::factory::ledger::testing::ledger(
            &store,
            MachineId::random(),
            1,
            ticking(T0, 1000),
        );
        (dir, ledger)
    }

    fn attempt(n: u32) -> RunId {
        RunId::new(REPO, ISSUE, n).unwrap()
    }

    fn write(ledger: &Ledger, run: &RunId, steps: &[Step]) {
        for step in steps {
            ledger
                .write(
                    run,
                    &Event::StepChanged {
                        step: step.to_string(),
                    },
                    &test_cause(),
                )
                .unwrap();
        }
    }

    fn finish(ledger: &Ledger, run: &RunId) {
        ledger
            .finish(run, Outcome::Stuck, None, None, &test_cause(), None)
            .unwrap();
    }

    fn read(ledger: &Ledger, kind: CouncilKind) -> Record {
        Record::read(ledger, REPO, ISSUE, PR, kind).unwrap()
    }

    fn owned(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    fn raised(id: &str, text: &str) -> Step {
        raised_on(PR, CouncilKind::Review, id, text)
    }

    fn raised_on(pr: u64, kind: CouncilKind, id: &str, text: &str) -> Step {
        Step::CouncilFinding {
            pr,
            kind,
            id: id.to_owned(),
            head: HEAD.to_owned(),
            site: None,
            text: text.to_owned(),
        }
    }

    fn saved(review: u32, open: &[&str], closed: &[&str], settled: &[&str]) -> Step {
        saved_on(PR, CouncilKind::Review, review, open, closed, settled)
    }

    fn saved_on(
        pr: u64,
        kind: CouncilKind,
        review: u32,
        open: &[&str],
        closed: &[&str],
        settled: &[&str],
    ) -> Step {
        Step::CouncilSaved {
            pr,
            kind,
            review,
            head: HEAD.to_owned(),
            base: BASE.to_owned(),
            clean: false,
            open: owned(open),
            closed: owned(closed),
            settled: settled
                .iter()
                .map(|id| CouncilSettle {
                    id: (*id).to_owned(),
                    login: "octocat".to_owned(),
                    reason: "out of scope".to_owned(),
                })
                .collect(),
        }
    }

    fn held() -> (TempDir, Ledger, Record) {
        let (dir, ledger) = open_ledger();
        write(
            &ledger,
            &attempt(1),
            &[
                raised("c1", "one"),
                raised("c2", "two"),
                raised("c3", "three"),
                raised("c4", "four"),
                saved(1, &["c1", "c2", "c3", "c4"], &[], &[]),
                saved(2, &["c1", "c2"], &["c3"], &["c4"]),
            ],
        );
        let record = read(&ledger, CouncilKind::Review);
        (dir, ledger, record)
    }

    fn no_earlier() -> Ids {
        Ids::new(&Record::new(PR, CouncilKind::Review), &[])
    }

    fn block(lines: &[&str]) -> String {
        lines.join("\n")
    }

    fn malformed(message: &str, ids: &Ids) -> String {
        match parse(message, ids) {
            Err(NoVerdict::Malformed(reason)) => {
                assert!(!reason.is_empty(), "{message:?}");
                assert!(!reason.contains('\n'), "{reason:?}");
                reason
            }
            other => panic!("{message:?} gave {other:?}"),
        }
    }

    fn found(id: &str, text: &str) -> Finding {
        Finding {
            id: match id {
                "new" => FindingId::New,
                known => FindingId::Known(known.to_owned()),
            },
            site: Site::None,
            text: text.to_owned(),
        }
    }

    fn verdict(findings: Vec<Finding>, still_open: Option<&[&str]>) -> Verdict {
        Verdict {
            ready: findings.is_empty() && still_open.is_none_or(<[&str]>::is_empty),
            win: Win::High,
            risk: Risk::Low,
            findings,
            still_open: still_open.map(owned),
        }
    }

    mod verdict_parsing {
        use super::*;

        #[test]
        fn a_whole_block_at_the_very_end_is_the_verdict() {
            let message = block(&[
                "I read the patch.",
                "",
                "COUNCIL-READY: no",
                "WIN: medium",
                "RISK: high",
                "FINDING: new | src/a b.rs:12 | the retry is | never | bounded",
                "FINDING: new | - | no test pins it",
                "FINDING: new | C:/x/y.rs:3 | a path with colons",
                "",
                "",
            ]);
            let got = parse(&message, &no_earlier()).unwrap();
            assert_eq!(
                got,
                Verdict {
                    ready: false,
                    win: Win::Medium,
                    risk: Risk::High,
                    findings: vec![
                        Finding {
                            id: FindingId::New,
                            site: Site::At {
                                path: "src/a b.rs".to_owned(),
                                line: 12,
                            },
                            text: "the retry is | never | bounded".to_owned(),
                        },
                        Finding {
                            id: FindingId::New,
                            site: Site::None,
                            text: "no test pins it".to_owned(),
                        },
                        Finding {
                            id: FindingId::New,
                            site: Site::At {
                                path: "C:/x/y.rs".to_owned(),
                                line: 3,
                            },
                            text: "a path with colons".to_owned(),
                        },
                    ],
                    still_open: None,
                }
            );
        }

        #[test]
        fn a_clean_yes_is_ready() {
            let message = block(&["COUNCIL-READY: yes", "WIN: high", "RISK: low"]);
            assert_eq!(
                parse(&message, &no_earlier()),
                Ok(Verdict {
                    ready: true,
                    win: Win::High,
                    risk: Risk::Low,
                    findings: Vec::new(),
                    still_open: None,
                })
            );
        }

        #[test]
        fn values_match_without_case_after_spaces_are_trimmed() {
            let message = block(&[
                "COUNCIL-READY:   No ",
                "WIN: LOW",
                "RISK:  Medium",
                "FINDING:  NEW  |  a.rs:7  |  padded text  ",
            ]);
            let got = parse(&message, &no_earlier()).unwrap();
            assert_eq!(
                (got.ready, got.win, got.risk),
                (false, Win::Low, Risk::Medium)
            );
            assert_eq!(
                got.findings,
                vec![Finding {
                    id: FindingId::New,
                    site: Site::At {
                        path: "a.rs".to_owned(),
                        line: 7,
                    },
                    text: "padded text".to_owned(),
                }]
            );
        }

        #[test]
        fn a_quoted_block_before_the_real_one_is_ignored() {
            let message = block(&[
                "Seat 2 said:",
                "> COUNCIL-READY: yes",
                "> WIN: high",
                "> RISK: low",
                "COUNCIL-READY: yes",
                "WIN: low",
                "RISK: high",
                "",
                "My own answer:",
                "",
                "COUNCIL-READY: no",
                "WIN: medium",
                "RISK: medium",
                "FINDING: new | - | the real one",
            ]);
            let got = parse(&message, &no_earlier()).unwrap();
            assert_eq!((got.ready, got.win), (false, Win::Medium));
            assert_eq!(got.findings, vec![found("new", "the real one")]);
        }

        #[test]
        fn a_block_with_text_after_it_or_no_block_is_missing() {
            let ids = no_earlier();
            for message in [
                String::new(),
                "   \n\n".to_owned(),
                "Looks fine to me.".to_owned(),
                block(&[
                    "COUNCIL-READY: yes",
                    "WIN: high",
                    "RISK: low",
                    "Thanks for reading.",
                ]),
                block(&["COUNCIL-READY: yes", "WIN: high", "RISK: low", ""]) + "\nbye",
                block(&["Intro", "WIN: high", "RISK: low"]),
                block(&["COUNCIL-READY: yes", "", "WIN: high", "RISK: low"]),
                block(&["COUNCIL-READY:yes", "WIN: high", "RISK: low"]),
                block(&["council-ready: yes", "WIN: high", "RISK: low"]),
                block(&[" COUNCIL-READY: yes", "WIN: high", "RISK: low"]),
            ] {
                assert_eq!(
                    parse(&message, &ids),
                    Err(NoVerdict::Missing),
                    "{message:?}"
                );
            }
        }

        #[test]
        fn a_second_ready_win_risk_or_still_open_line_is_malformed() {
            let ids = no_earlier();
            for (lines, word) in [
                (
                    vec![
                        "COUNCIL-READY: yes",
                        "COUNCIL-READY: yes",
                        "WIN: high",
                        "RISK: low",
                    ],
                    "COUNCIL-READY",
                ),
                (
                    vec!["COUNCIL-READY: yes", "WIN: high", "WIN: high", "RISK: low"],
                    "WIN",
                ),
                (
                    vec!["COUNCIL-READY: yes", "WIN: high", "RISK: low", "RISK: low"],
                    "RISK",
                ),
                (
                    vec![
                        "COUNCIL-READY: yes",
                        "WIN: high",
                        "RISK: low",
                        "STILL-OPEN: none",
                        "STILL-OPEN: none",
                    ],
                    "STILL-OPEN",
                ),
                (
                    vec![
                        "COUNCIL-READY: no",
                        "WIN: high",
                        "RISK: low",
                        "FINDING: new | - | t",
                        "COUNCIL-READY: yes",
                    ],
                    "COUNCIL-READY",
                ),
            ] {
                let reason = malformed(&block(&lines), &ids);
                assert!(reason.contains(word), "{lines:?} gave {reason:?}");
            }
        }

        #[test]
        fn lines_out_of_order_or_missing_are_malformed() {
            let ids = no_earlier();
            for lines in [
                vec!["COUNCIL-READY: yes", "RISK: low", "WIN: high"],
                vec!["COUNCIL-READY: yes", "RISK: low"],
                vec!["COUNCIL-READY: yes", "WIN: high"],
                vec!["COUNCIL-READY: yes"],
                vec![
                    "COUNCIL-READY: no",
                    "WIN: high",
                    "FINDING: new | - | t",
                    "RISK: low",
                ],
                vec![
                    "COUNCIL-READY: no",
                    "WIN: high",
                    "RISK: low",
                    "STILL-OPEN: none",
                    "FINDING: new | - | t",
                ],
            ] {
                malformed(&block(&lines), &ids);
            }
        }

        #[test]
        fn a_value_that_is_not_one_of_the_words_is_malformed() {
            let ids = no_earlier();
            for lines in [
                ["COUNCIL-READY: maybe", "WIN: high", "RISK: low"],
                ["COUNCIL-READY: yes", "WIN: huge", "RISK: low"],
                ["COUNCIL-READY: yes", "WIN: high", "RISK: none"],
                ["COUNCIL-READY: ", "WIN: high", "RISK: low"],
                ["COUNCIL-READY: yes no", "WIN: high", "RISK: low"],
            ] {
                malformed(&block(&lines), &ids);
            }
        }

        #[test]
        fn twenty_findings_parse_and_twenty_one_are_malformed() {
            let head = ["COUNCIL-READY: no", "WIN: high", "RISK: low"];
            let lines = |count: usize| -> String {
                let mut all: Vec<String> = head.iter().map(|line| (*line).to_owned()).collect();
                all.extend(
                    (0..count).map(|n| format!("FINDING: new | a.rs:{} | finding {n}", n + 1)),
                );
                all.join("\n")
            };
            assert_eq!(parse(&lines(20), &no_earlier()).unwrap().findings.len(), 20);
            let reason = malformed(&lines(21), &no_earlier());
            assert!(reason.contains("20"), "{reason:?}");
        }

        #[test]
        fn a_finding_line_not_in_its_three_field_form_is_malformed() {
            let ids = no_earlier();
            for finding in [
                "FINDING: new | a.rs:3",
                "FINDING: new | - |",
                "FINDING: new | - |   ",
                "FINDING: new|a.rs:3|t",
                "FINDING:  | a.rs:3 | t",
                "FINDING: next | a.rs:3 | t",
                "FINDING: f1 | a.rs:3 | t",
                "FINDING: new | a.rs | t",
                "FINDING: new | a.rs:0 | t",
                "FINDING: new | a.rs:-3 | t",
                "FINDING: new | a.rs:+3 | t",
                "FINDING: new | a.rs:x | t",
                "FINDING: new | a.rs:1.5 | t",
                "FINDING: new | a.rs: | t",
                "FINDING: new | :3 | t",
                "FINDING: new | a.rs:99999999999 | t",
                "FINDING: new |  | t",
            ] {
                let message = block(&["COUNCIL-READY: no", "WIN: high", "RISK: low", finding]);
                malformed(&message, &ids);
            }
        }

        #[test]
        fn a_finding_text_is_cut_at_five_hundred_chars() {
            let long = "é".repeat(700);
            let message = block(&[
                "COUNCIL-READY: no",
                "WIN: high",
                "RISK: low",
                &format!("FINDING: new | - | {long}"),
            ]);
            let text = &parse(&message, &no_earlier()).unwrap().findings[0].text;
            assert_eq!(text.chars().count(), 500);
            assert_eq!(*text, "é".repeat(500));
        }

        #[test]
        fn one_known_id_on_two_lines_is_malformed_and_two_new_lines_are_two_findings() {
            let (_dir, _ledger, record) = held();
            let ids = Ids::new(&record, &[]);
            let twice = block(&[
                "COUNCIL-READY: no",
                "WIN: high",
                "RISK: low",
                "FINDING: c1 | - | a",
                "FINDING: C1 | - | b",
                "STILL-OPEN: none",
            ]);
            assert!(malformed(&twice, &ids).contains("c1"));
            let two_new = block(&[
                "COUNCIL-READY: no",
                "WIN: high",
                "RISK: low",
                "FINDING: new | - | same",
                "FINDING: new | - | same",
                "STILL-OPEN: none",
            ]);
            assert_eq!(parse(&two_new, &ids).unwrap().findings.len(), 2);
        }

        #[test]
        fn an_unknown_closed_or_settled_id_is_malformed_and_an_open_or_given_one_parses() {
            let (_dir, _ledger, record) = held();
            let ids = Ids::new(&record, &owned(&["c5", "c6"]));
            for id in ["c9", "c3", "c4", "c0"] {
                let message = block(&[
                    "COUNCIL-READY: no",
                    "WIN: high",
                    "RISK: low",
                    &format!("FINDING: {id} | - | t"),
                    "STILL-OPEN: none",
                ]);
                malformed(&message, &ids);
            }
            let message = block(&[
                "COUNCIL-READY: no",
                "WIN: high",
                "RISK: low",
                "FINDING: c1 | - | open",
                "FINDING: C6 | a.rs:2 | given in turn one",
                "STILL-OPEN: none",
            ]);
            let got = parse(&message, &ids).unwrap();
            assert_eq!(
                got.findings
                    .iter()
                    .map(|f| f.id.clone())
                    .collect::<Vec<_>>(),
                vec![
                    FindingId::Known("c1".to_owned()),
                    FindingId::Known("c6".to_owned())
                ]
            );
        }

        #[test]
        fn a_settled_or_closed_id_given_in_turn_one_is_still_not_allowed() {
            let (_dir, _ledger, record) = held();
            let ids = Ids::new(&record, &owned(&["c3", "c4", "c5"]));
            assert!(ids.allows("c1"));
            assert!(ids.allows("c5"));
            assert!(!ids.allows("c3"));
            assert!(!ids.allows("c4"));
            assert!(!ids.allows("c7"));
        }

        #[test]
        fn still_open_none_is_an_empty_list() {
            let (_dir, _ledger, record) = held();
            let message = block(&[
                "COUNCIL-READY: yes",
                "WIN: high",
                "RISK: low",
                "STILL-OPEN:  NONE ",
            ]);
            let got = parse(&message, &Ids::new(&record, &[])).unwrap();
            assert_eq!(got.still_open, Some(Vec::new()));
            assert!(got.ready);
        }

        #[test]
        fn still_open_lists_open_ids_from_an_earlier_review() {
            let (_dir, _ledger, record) = held();
            let ids = Ids::new(&record, &owned(&["c5"]));
            assert_eq!(ids.earlier_open(), owned(&["c1", "c2"]));
            let message = block(&[
                "COUNCIL-READY: no",
                "WIN: high",
                "RISK: low",
                "STILL-OPEN: c2 ,C1",
            ]);
            assert_eq!(
                parse(&message, &ids).unwrap().still_open,
                Some(owned(&["c2", "c1"]))
            );
        }

        #[test]
        fn a_bad_still_open_list_is_malformed() {
            let (_dir, _ledger, record) = held();
            let ids = Ids::new(&record, &owned(&["c5"]));
            for still in [
                "STILL-OPEN: none, c1",
                "STILL-OPEN: c1, none",
                "STILL-OPEN: c1, c1",
                "STILL-OPEN: c1, C1",
                "STILL-OPEN: c3",
                "STILL-OPEN: c4",
                "STILL-OPEN: c5",
                "STILL-OPEN: c9",
                "STILL-OPEN: c1,,c2",
                "STILL-OPEN: ",
                "STILL-OPEN: first",
            ] {
                let message = block(&["COUNCIL-READY: no", "WIN: high", "RISK: low", still]);
                malformed(&message, &ids);
            }
        }

        #[test]
        fn no_still_open_line_is_malformed_only_when_earlier_findings_are_open() {
            let (_dir, _ledger, record) = held();
            let message = block(&["COUNCIL-READY: yes", "WIN: high", "RISK: low"]);
            malformed(&message, &Ids::new(&record, &[]));
            assert!(parse(&message, &no_earlier()).unwrap().ready);
        }

        #[test]
        fn a_yes_with_a_finding_or_a_still_open_id_is_not_ready() {
            let (_dir, _ledger, record) = held();
            let ids = Ids::new(&record, &[]);
            let with_finding = block(&[
                "COUNCIL-READY: yes",
                "WIN: high",
                "RISK: low",
                "FINDING: new | - | t",
                "STILL-OPEN: none",
            ]);
            assert!(!parse(&with_finding, &ids).unwrap().ready);
            let with_still_open = block(&[
                "COUNCIL-READY: yes",
                "WIN: high",
                "RISK: low",
                "STILL-OPEN: c2",
            ]);
            let got = parse(&with_still_open, &ids).unwrap();
            assert!(!got.ready);
            assert_eq!(got.still_open, Some(owned(&["c2"])));
        }

        #[test]
        fn a_no_that_names_no_finding_is_malformed() {
            let (_dir, _ledger, record) = held();
            let reason = "a no that names no finding".to_owned();
            let bare = block(&["COUNCIL-READY: no", "WIN: high", "RISK: low"]);
            assert_eq!(
                parse(&bare, &no_earlier()),
                Err(NoVerdict::Malformed(reason.clone()))
            );
            let none = block(&[
                "COUNCIL-READY: no",
                "WIN: high",
                "RISK: low",
                "STILL-OPEN: none",
            ]);
            assert_eq!(
                parse(&none, &Ids::new(&record, &[])),
                Err(NoVerdict::Malformed(reason))
            );
            let still = block(&[
                "COUNCIL-READY: no",
                "WIN: high",
                "RISK: low",
                "STILL-OPEN: c1",
            ]);
            assert!(!parse(&still, &Ids::new(&record, &[])).unwrap().ready);
        }

        #[test]
        fn a_reason_is_one_short_line_even_for_a_long_line() {
            let long = format!("FINDING: {} | - | t", "x".repeat(5000));
            let message = block(&["COUNCIL-READY: no", "WIN: high", "RISK: low", &long]);
            let reason = malformed(&message, &no_earlier());
            assert!(reason.chars().count() <= 200, "{reason:?}");
        }
    }

    mod ids_across_reviews_and_runs {
        use super::*;

        #[test]
        fn the_first_finding_step_for_an_id_keeps_its_text_head_time_and_settle() {
            let (_dir, ledger) = open_ledger();
            write(
                &ledger,
                &attempt(1),
                &[raised("c1", "one"), saved(1, &[], &[], &["c1"])],
            );
            finish(&ledger, &attempt(1));
            let first = read(&ledger, CouncilKind::Review)
                .get("c1")
                .unwrap()
                .clone();
            write(
                &ledger,
                &attempt(2),
                &[Step::CouncilFinding {
                    pr: PR,
                    kind: CouncilKind::Review,
                    id: "c1".to_owned(),
                    head: NEXT.to_owned(),
                    site: Some(CouncilSite {
                        path: "src/lib.rs".to_owned(),
                        line: 3,
                    }),
                    text: "one, written again".to_owned(),
                }],
            );
            let after = read(&ledger, CouncilKind::Review);
            let held = after.get("c1").unwrap();
            assert_eq!(held, &first);
            assert_eq!(held.text, "one");
            assert_eq!(held.head, HEAD);
            assert_eq!(held.site, Site::None);
            assert_eq!(held.state, State::Settled);
            assert!(!Ids::new(&after, &owned(&["c1"])).allows("c1"));
        }

        #[test]
        fn an_empty_record_starts_at_one() {
            let (_dir, ledger) = open_ledger();
            let record = read(&ledger, CouncilKind::Review);
            assert_eq!(record.next_free(), 1);
            assert!(Ids::new(&record, &[]).earlier_open().is_empty());
        }

        #[test]
        fn new_findings_are_numbered_seat_by_seat_then_line_by_line() {
            let turn = vec![
                verdict(
                    vec![found("new", "a"), found("c2", "known"), found("new", "b")],
                    None,
                ),
                verdict(Vec::new(), None),
                verdict(vec![found("new", "c")], Some(&["c2"])),
            ];
            let (numbered, next) = number(&turn, 5);
            assert_eq!(next, 8);
            let ids: Vec<Vec<FindingId>> = numbered
                .iter()
                .map(|v| v.findings.iter().map(|f| f.id.clone()).collect())
                .collect();
            let known = |id: &str| FindingId::Known(id.to_owned());
            assert_eq!(
                ids,
                vec![
                    vec![known("c5"), known("c2"), known("c6")],
                    vec![],
                    vec![known("c7")]
                ]
            );
            assert_eq!(numbered[0].findings[0].text, "a");
            assert_eq!(numbered[2].still_open, Some(owned(&["c2"])));
            let (again, after) = number(&[verdict(vec![found("new", "d")], None)], next);
            assert_eq!(again[0].findings[0].id, known("c8"));
            assert_eq!(after, 9);
            assert_eq!(number(&numbered, next), (numbered.clone(), next));
        }

        #[test]
        fn next_free_is_one_past_the_highest_id_ever_across_every_run() {
            let (_dir, ledger) = open_ledger();
            write(
                &ledger,
                &attempt(1),
                &[
                    raised("c1", "one"),
                    raised("c2", "two"),
                    raised("c9", "nine"),
                    saved(1, &["c1", "c2", "c9"], &[], &[]),
                    saved(2, &["c1"], &["c9"], &["c2"]),
                ],
            );
            finish(&ledger, &attempt(1));
            write(
                &ledger,
                &attempt(2),
                &[raised("c10", "ten"), saved(3, &["c10"], &["c1"], &[])],
            );
            let record = read(&ledger, CouncilKind::Review);
            assert_eq!(record.next_free(), 11);
            let state = |id: &str| record.get(id).map(|held| held.state);
            assert_eq!(state("c1"), Some(State::Closed));
            assert_eq!(state("c2"), Some(State::Settled));
            assert_eq!(state("c9"), Some(State::Closed));
            assert_eq!(state("c10"), Some(State::Open));
            assert_eq!(state("c3"), None);
            assert_eq!(Ids::new(&record, &[]).earlier_open(), owned(&["c10"]));
        }

        #[test]
        fn a_new_run_after_a_finished_one_starts_from_the_pull_requests_record() {
            let (_dir, ledger) = open_ledger();
            let first = read(&ledger, CouncilKind::Review);
            let (turn, next) = number(
                &[verdict(
                    vec![
                        found("new", "the retry is unbounded"),
                        found("new", "no test"),
                    ],
                    None,
                )],
                first.next_free(),
            );
            let steps = complete(
                &first,
                &Completed {
                    review: 1,
                    head: HEAD.to_owned(),
                    base: BASE.to_owned(),
                    passed_in_turn_one: false,
                    seats: turn,
                },
            );
            assert_eq!(next, 3);
            write(&ledger, &attempt(1), &steps);
            finish(&ledger, &attempt(1));

            let second = read(&ledger, CouncilKind::Review);
            assert_eq!(second.next_free(), 3);
            let ids = Ids::new(&second, &[]);
            assert_eq!(ids.earlier_open(), owned(&["c1", "c2"]));
            let held = second.get("c1").unwrap();
            assert_eq!(held.text, "the retry is unbounded");
            assert_eq!(held.head, HEAD);
            assert_eq!(held.site, Site::None);
            assert_eq!(held.state, State::Open);
            let answer = block(&[
                "COUNCIL-READY: no",
                "WIN: high",
                "RISK: low",
                "FINDING: c2 | - | still no test",
                "FINDING: new | b.rs:4 | another",
                "STILL-OPEN: c2",
            ]);
            let (turn, _) = number(&[parse(&answer, &ids).unwrap()], second.next_free());
            let steps = complete(
                &second,
                &Completed {
                    review: 2,
                    head: NEXT.to_owned(),
                    base: BASE.to_owned(),
                    passed_in_turn_one: false,
                    seats: turn,
                },
            );
            write(&ledger, &attempt(2), &steps);

            let third = read(&ledger, CouncilKind::Review);
            assert_eq!(third.next_free(), 4);
            assert_eq!(third.get("c1").unwrap().state, State::Closed);
            assert_eq!(third.get("c2").unwrap().text, "no test");
            assert_eq!(third.get("c2").unwrap().head, HEAD);
            assert_eq!(third.get("c3").unwrap().head, NEXT);
            assert_eq!(
                third.get("c3").unwrap().site,
                Site::At {
                    path: "b.rs".to_owned(),
                    line: 4,
                }
            );
            assert_eq!(Ids::new(&third, &[]).earlier_open(), owned(&["c2", "c3"]));
        }

        #[test]
        fn review_and_shadow_ids_and_other_pull_requests_are_counted_apart() {
            let (_dir, ledger) = open_ledger();
            write(
                &ledger,
                &attempt(1),
                &[
                    raised_on(PR, CouncilKind::Shadow, "c7", "shadow"),
                    raised_on(PR + 1, CouncilKind::Review, "c5", "other pull request"),
                    raised_on(PR, CouncilKind::Review, "c2", "review"),
                    saved(1, &["c2"], &[], &[]),
                    saved_on(PR, CouncilKind::Shadow, 1, &[], &[], &["c2"]),
                    saved_on(PR + 1, CouncilKind::Review, 1, &[], &["c2"], &[]),
                ],
            );
            let other_issue = RunId::new(REPO, ISSUE + 1, 1).unwrap();
            write(
                &ledger,
                &other_issue,
                &[raised_on(PR, CouncilKind::Review, "c40", "x")],
            );
            let review = read(&ledger, CouncilKind::Review);
            let shadow = read(&ledger, CouncilKind::Shadow);
            assert_eq!(review.next_free(), 3);
            assert_eq!(shadow.next_free(), 8);
            assert!(review.get("c7").is_none());
            assert!(shadow.get("c2").is_none());
            assert!(review.get("c5").is_none());
            assert_eq!(review.get("c2").unwrap().state, State::Open);
            assert_eq!(review.open(), owned(&["c2"]));
        }

        #[test]
        fn a_finding_step_no_saved_step_lists_is_pending_never_open_and_keeps_its_number() {
            let (_dir, ledger) = open_ledger();
            write(
                &ledger,
                &attempt(1),
                &[raised("c1", "one"), saved(1, &["c1"], &[], &[])],
            );
            finish(&ledger, &attempt(1));
            write(
                &ledger,
                &attempt(2),
                &[raised("c2", "half written"), raised("c3", "also half")],
            );
            let record = read(&ledger, CouncilKind::Review);
            assert_eq!(record.get("c2").unwrap().state, State::Pending);
            assert_eq!(record.get("c3").unwrap().state, State::Pending);
            assert_eq!(record.open(), owned(&["c1"]));
            assert_eq!(record.next_free(), 4);
            let ids = Ids::new(&record, &owned(&["c2"]));
            assert_eq!(ids.earlier_open(), owned(&["c1"]));
            assert!(!ids.allows("c2"));
            assert!(!ids.allows("c3"));
            let steps = complete(
                &record,
                &Completed {
                    review: 2,
                    head: HEAD.to_owned(),
                    base: BASE.to_owned(),
                    passed_in_turn_one: true,
                    seats: vec![verdict(Vec::new(), Some(&[]))],
                },
            );
            assert_eq!(
                steps,
                vec![Step::CouncilSaved {
                    pr: PR,
                    kind: CouncilKind::Review,
                    review: 2,
                    head: HEAD.to_owned(),
                    base: BASE.to_owned(),
                    clean: true,
                    open: Vec::new(),
                    closed: owned(&["c1"]),
                    settled: Vec::new(),
                }]
            );
            write(&ledger, &attempt(2), &[saved(2, &["c3"], &["c1"], &[])]);
            let after = read(&ledger, CouncilKind::Review);
            assert_eq!(after.get("c2").unwrap().state, State::Pending);
            assert_eq!(after.get("c3").unwrap().state, State::Open);
            assert_eq!(after.open(), owned(&["c3"]));
        }

        #[test]
        fn raised_ms_is_the_ledger_time_of_the_finding_step() {
            let (_dir, ledger) = open_ledger();
            write(
                &ledger,
                &attempt(1),
                &[raised("c1", "one"), raised("c2", "two")],
            );
            let events = ledger.read(&attempt(1)).unwrap();
            let record = read(&ledger, CouncilKind::Review);
            assert_eq!(record.get("c1").unwrap().raised_ms, events[0].ms);
            assert_eq!(record.get("c2").unwrap().raised_ms, events[1].ms);
            assert!(events[0].ms < events[1].ms);
        }
    }

    mod closing {
        use super::*;

        fn completed(review: u32, passed_in_turn_one: bool, seats: Vec<Verdict>) -> Completed {
            Completed {
                review,
                head: NEXT.to_owned(),
                base: BASE.to_owned(),
                passed_in_turn_one,
                seats,
            }
        }

        fn saved_of(steps: &[Step]) -> &Step {
            steps.last().unwrap()
        }

        #[test]
        fn a_settled_id_a_seat_still_names_is_never_open_again() {
            let (_dir, ledger) = open_ledger();
            write(
                &ledger,
                &attempt(1),
                &[
                    raised("c1", "one"),
                    saved(1, &["c1"], &[], &[]),
                    saved(2, &[], &[], &["c1"]),
                ],
            );
            let record = read(&ledger, CouncilKind::Review);
            let seats = vec![
                verdict(vec![found("c1", "one, raised again")], Some(&["c1"])),
                verdict(Vec::new(), Some(&[])),
            ];
            let steps = complete(&record, &completed(3, false, seats));
            assert_eq!(
                steps,
                vec![Step::CouncilSaved {
                    pr: PR,
                    kind: CouncilKind::Review,
                    review: 3,
                    head: NEXT.to_owned(),
                    base: BASE.to_owned(),
                    clean: false,
                    open: Vec::new(),
                    closed: Vec::new(),
                    settled: Vec::new(),
                }]
            );
        }

        #[test]
        fn ids_no_last_turn_names_are_closed_and_named_ones_stay_open() {
            let (_dir, ledger) = open_ledger();
            write(
                &ledger,
                &attempt(1),
                &[
                    raised("c1", "one"),
                    raised("c2", "two"),
                    raised("c3", "three"),
                    raised("c4", "four"),
                    saved(1, &["c1", "c2", "c3", "c4"], &[], &[]),
                ],
            );
            let record = read(&ledger, CouncilKind::Review);
            let seats = vec![
                verdict(vec![found("c3", "three again, reworded")], Some(&["c1"])),
                verdict(vec![found("c5", "a new one")], Some(&[])),
            ];
            let steps = complete(&record, &completed(2, false, seats));
            assert_eq!(
                steps,
                vec![
                    Step::CouncilFinding {
                        pr: PR,
                        kind: CouncilKind::Review,
                        id: "c5".to_owned(),
                        head: NEXT.to_owned(),
                        site: None,
                        text: "a new one".to_owned(),
                    },
                    Step::CouncilSaved {
                        pr: PR,
                        kind: CouncilKind::Review,
                        review: 2,
                        head: NEXT.to_owned(),
                        base: BASE.to_owned(),
                        clean: false,
                        open: owned(&["c1", "c3", "c5"]),
                        closed: owned(&["c2", "c4"]),
                        settled: Vec::new(),
                    },
                ]
            );
            write(&ledger, &attempt(1), &steps);
            let after = read(&ledger, CouncilKind::Review);
            assert_eq!(after.get("c3").unwrap().text, "three");
            assert_eq!(after.get("c3").unwrap().head, HEAD);
            assert_eq!(after.get("c2").unwrap().state, State::Closed);
            assert_eq!(after.get("c5").unwrap().state, State::Open);
            assert!(!Ids::new(&after, &[]).allows("c2"));
        }

        #[test]
        fn a_new_id_two_seats_repeat_is_raised_once_with_its_site() {
            let record = Record::new(PR, CouncilKind::Shadow);
            let mut first = found("c1", "first wording");
            first.site = Site::At {
                path: "src/x.rs".to_owned(),
                line: 9,
            };
            let seats = vec![
                verdict(vec![first], None),
                verdict(
                    vec![found("c1", "second wording"), found("c2", "other")],
                    None,
                ),
            ];
            let steps = complete(&record, &completed(1, false, seats));
            assert_eq!(steps.len(), 3);
            assert_eq!(
                steps[0],
                Step::CouncilFinding {
                    pr: PR,
                    kind: CouncilKind::Shadow,
                    id: "c1".to_owned(),
                    head: NEXT.to_owned(),
                    site: Some(CouncilSite {
                        path: "src/x.rs".to_owned(),
                        line: 9,
                    }),
                    text: "first wording".to_owned(),
                }
            );
            assert!(matches!(&steps[1], Step::CouncilFinding { id, .. } if id == "c2"));
            assert!(matches!(
                saved_of(&steps),
                Step::CouncilSaved { kind: CouncilKind::Shadow, open, .. } if *open == owned(&["c1", "c2"])
            ));
        }

        #[test]
        fn a_clean_pass_in_turn_one_closes_every_open_id() {
            let (_dir, _ledger, record) = held();
            let seats = vec![
                verdict(Vec::new(), Some(&[])),
                verdict(Vec::new(), Some(&[])),
            ];
            let steps = complete(&record, &completed(3, true, seats.clone()));
            assert_eq!(
                steps,
                vec![Step::CouncilSaved {
                    pr: PR,
                    kind: CouncilKind::Review,
                    review: 3,
                    head: NEXT.to_owned(),
                    base: BASE.to_owned(),
                    clean: true,
                    open: Vec::new(),
                    closed: owned(&["c1", "c2"]),
                    settled: Vec::new(),
                }]
            );
            let late = complete(&record, &completed(3, false, seats));
            assert!(matches!(
                saved_of(&late),
                Step::CouncilSaved { clean: false, .. }
            ));
        }

        #[test]
        fn a_pass_with_open_findings_is_never_clean() {
            let record = Record::new(PR, CouncilKind::Review);
            let steps = complete(
                &record,
                &completed(1, true, vec![verdict(vec![found("c1", "t")], None)]),
            );
            assert!(matches!(
                saved_of(&steps),
                Step::CouncilSaved { clean: false, .. }
            ));
        }
    }

    mod settling {
        use super::*;

        const INSTRUCTOR: &str = "octo-lead";

        fn instructors() -> Vec<String> {
            owned(&[INSTRUCTOR, "foundry-bot", "director-dan"])
        }

        fn never() -> Vec<String> {
            owned(&["Foundry-Bot", "foundry-app[bot]", "Director-Dan"])
        }

        fn comment(author: &str, typename: &str, at_ms: u64, body: &str) -> Comment {
            Comment {
                author: Some(author.to_owned()),
                typename: typename.to_owned(),
                at_ms,
                body: body.to_owned(),
            }
        }

        fn one_open() -> (TempDir, Ledger, Record, u64) {
            let (dir, ledger) = open_ledger();
            write(
                &ledger,
                &attempt(1),
                &[
                    raised("c1", "one"),
                    raised("c2", "two"),
                    saved(1, &["c1", "c2"], &[], &[]),
                ],
            );
            let record = read(&ledger, CouncilKind::Review);
            let raised_ms = record.get("c2").unwrap().raised_ms;
            (dir, ledger, record, raised_ms)
        }

        #[test]
        fn an_instructor_settles_an_id_raised_before_the_comment() {
            let (_dir, _ledger, record, at) = one_open();
            let comments = [comment(
                INSTRUCTOR,
                "User",
                at + 1,
                "Thanks.\r\nsettle c2: out of scope: a later issue  \r\nsettle c1:",
            )];
            assert_eq!(
                settles(&comments, &instructors(), &never(), &record),
                vec![Settle {
                    id: "c2".to_owned(),
                    login: INSTRUCTOR.to_owned(),
                    reason: "out of scope: a later issue".to_owned(),
                }]
            );
        }

        #[test]
        fn an_id_no_completed_review_listed_cannot_be_settled() {
            let (_dir, ledger, _record, at) = one_open();
            write(&ledger, &attempt(1), &[raised("c3", "half written")]);
            let record = read(&ledger, CouncilKind::Review);
            let comments = [comment(
                INSTRUCTOR,
                "User",
                at + 10_000,
                "settle c3: never posted\nsettle c1: fine",
            )];
            assert_eq!(
                settles(&comments, &instructors(), &never(), &record),
                vec![Settle {
                    id: "c1".to_owned(),
                    login: INSTRUCTOR.to_owned(),
                    reason: "fine".to_owned(),
                }]
            );
        }

        #[test]
        fn a_settle_from_before_the_id_existed_settles_nothing() {
            let (_dir, _ledger, record, at) = one_open();
            for at_ms in [at, at - 1, 0] {
                let comments = [comment(INSTRUCTOR, "User", at_ms, "settle c2: fine")];
                assert!(settles(&comments, &instructors(), &never(), &record).is_empty());
            }
            let unknown = [comment(
                INSTRUCTOR,
                "User",
                at + 10,
                "settle c3: never raised",
            )];
            assert!(settles(&unknown, &instructors(), &never(), &record).is_empty());
        }

        #[test]
        fn a_settle_by_anyone_else_settles_nothing() {
            let (_dir, _ledger, record, at) = one_open();
            for (author, typename) in [
                ("someone", "User"),
                ("foundry-bot", "User"),
                ("FOUNDRY-BOT", "User"),
                ("foundry-app[bot]", "Bot"),
                ("foundry-app", "Bot"),
                ("director-dan", "User"),
                ("octo-lead", "Bot"),
                ("octo-lead", "Mannequin"),
            ] {
                let comments = [comment(author, typename, at + 1, "settle c2: fine")];
                assert!(
                    settles(&comments, &instructors(), &never(), &record).is_empty(),
                    "{author} {typename}"
                );
            }
            let ghost = Comment {
                author: None,
                typename: "User".to_owned(),
                at_ms: at + 1,
                body: "settle c2: fine".to_owned(),
            };
            assert!(settles(&[ghost], &instructors(), &never(), &record).is_empty());
        }

        #[test]
        fn a_settle_with_no_reason_or_another_form_settles_nothing() {
            let (_dir, _ledger, record, at) = one_open();
            for body in [
                "settle c2:",
                "settle c2:    ",
                "settle c2 fine",
                "Settle c2: fine",
                "  settle c2: fine",
                "> settle c2: fine",
                "settle c02: fine",
            ] {
                let comments = [comment(INSTRUCTOR, "User", at + 1, body)];
                assert!(
                    settles(&comments, &instructors(), &never(), &record).is_empty(),
                    "{body:?}"
                );
            }
        }

        #[test]
        fn an_id_is_settled_once_and_its_reason_is_cut() {
            let (_dir, _ledger, record, at) = one_open();
            let long = "r".repeat(900);
            let comments = [
                comment(INSTRUCTOR, "User", at + 1, &format!("settle c1: {long}")),
                comment(
                    "OCTO-LEAD",
                    "User",
                    at + 2,
                    "settle c1: again\nsettle c2: two",
                ),
            ];
            let got = settles(&comments, &instructors(), &never(), &record);
            assert_eq!(got.len(), 2);
            assert_eq!(got[0].id, "c1");
            assert_eq!(got[0].reason.chars().count(), 500);
            assert_eq!(
                got[1],
                Settle {
                    id: "c2".to_owned(),
                    login: "OCTO-LEAD".to_owned(),
                    reason: "two".to_owned(),
                }
            );
        }

        #[test]
        fn a_settled_id_is_closed_never_allowed_again_and_recorded_with_the_next_review() {
            let (_dir, ledger, mut record, at) = one_open();
            let comments = [comment(INSTRUCTOR, "User", at + 1, "settle c2: fine as is")];
            let found_settles = settles(&comments, &instructors(), &never(), &record);
            record.settle(found_settles.clone());
            assert_eq!(record.get("c2").unwrap().state, State::Settled);
            let ids = Ids::new(&record, &owned(&["c2"]));
            assert!(!ids.allows("c2"));
            assert_eq!(ids.earlier_open(), owned(&["c1"]));
            assert!(settles(&comments, &instructors(), &never(), &record).is_empty());

            let steps = complete(
                &record,
                &Completed {
                    review: 2,
                    head: NEXT.to_owned(),
                    base: BASE.to_owned(),
                    passed_in_turn_one: false,
                    seats: vec![verdict(Vec::new(), Some(&["c1"]))],
                },
            );
            assert_eq!(
                steps,
                vec![Step::CouncilSaved {
                    pr: PR,
                    kind: CouncilKind::Review,
                    review: 2,
                    head: NEXT.to_owned(),
                    base: BASE.to_owned(),
                    clean: false,
                    open: owned(&["c1"]),
                    closed: Vec::new(),
                    settled: found_settles,
                }]
            );
            write(&ledger, &attempt(2), &steps);
            let after = read(&ledger, CouncilKind::Review);
            assert_eq!(after.get("c2").unwrap().state, State::Settled);
            assert!(!Ids::new(&after, &[]).allows("c2"));
            let reopen = saved(3, &["c2"], &[], &[]);
            write(&ledger, &attempt(2), &[reopen]);
            assert_eq!(
                read(&ledger, CouncilKind::Review).get("c2").unwrap().state,
                State::Settled
            );
        }

        #[test]
        fn an_id_from_a_run_that_finished_before_this_one_can_be_settled() {
            let (_dir, ledger, _record, at) = one_open();
            finish(&ledger, &attempt(1));
            write(&ledger, &attempt(2), &[raised("c3", "three")]);
            let record = read(&ledger, CouncilKind::Review);
            let comments = [comment(INSTRUCTOR, "User", at + 1, "settle c2: done")];
            assert_eq!(
                settles(&comments, &instructors(), &never(), &record)
                    .into_iter()
                    .map(|settle| settle.id)
                    .collect::<Vec<_>>(),
                owned(&["c2"])
            );
        }
    }

    mod no_progress_marks {
        use super::*;

        fn review(open: &[&str], sent_back: bool) -> Mark {
            Mark::Review {
                open: open
                    .iter()
                    .map(|id| (*id).to_owned())
                    .collect::<BTreeSet<_>>(),
                sent_back,
            }
        }

        #[test]
        fn the_same_open_ids_as_the_last_sent_back_review_is_no_progress() {
            assert!(no_progress(&[
                review(&["c1", "c2"], true),
                review(&["c2", "c1"], false)
            ]));
            assert!(no_progress(&[
                review(&["c1"], true),
                review(&["c1", "c2"], false),
                review(&["c1"], true),
            ]));
        }

        #[test]
        fn other_open_ids_or_no_earlier_send_back_is_progress() {
            assert!(!no_progress(&[]));
            assert!(!no_progress(&[review(&["c1"], true)]));
            assert!(!no_progress(&[
                review(&["c1"], true),
                review(&["c1", "c2"], true)
            ]));
            assert!(!no_progress(&[
                review(&["c1"], false),
                review(&["c1"], true)
            ]));
            assert!(!no_progress(&[
                review(&["c1"], true),
                review(&["c2"], true),
                review(&["c1"], true)
            ]));
            assert!(!no_progress(&[review(&["c1"], true), Mark::FeedbackRound]));
        }

        #[test]
        fn a_feedback_round_between_starts_the_comparison_again() {
            assert!(!no_progress(&[
                review(&["c1"], true),
                Mark::FeedbackRound,
                review(&["c1"], true),
            ]));
            assert!(no_progress(&[
                review(&["c1"], true),
                Mark::FeedbackRound,
                review(&["c1"], true),
                review(&["c1"], true),
            ]));
        }

        #[test]
        fn a_review_with_no_open_ids_is_never_no_progress() {
            assert!(!no_progress(&[review(&[], true), review(&[], true)]));
        }
    }
}
