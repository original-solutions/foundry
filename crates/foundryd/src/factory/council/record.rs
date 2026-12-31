use std::collections::{BTreeMap, BTreeSet};

pub(super) use foundry_proto::factory::RunEvent;
use foundry_proto::factory::{IssueKey, RunId};

use super::{Finding, FindingId, SETTLE, Site, Verdict, cut};
use crate::factory::github::read::is_instructor;
use crate::factory::ledger::Ledger;
use crate::factory::ledger::read::CouncilHistory;
use crate::factory::ledger::steps::{
    CouncilKind, CouncilSettle, CouncilSite, PERSON_AT_FOUNDRY, RoundKind, Step, council_number,
};
use crate::factory::worker::{CouncilFindingHeld, CouncilFindingState};
use crate::secrets::is_login;
use crate::store::StoreError;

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
    before_settle: BTreeMap<u64, State>,
}

pub(in crate::factory) fn site_of(site: Option<&CouncilSite>) -> Site {
    site.map_or(Site::None, |site| Site::At {
        path: site.path.clone(),
        line: site.line,
    })
}

pub(in crate::factory) fn council_site(site: &Site) -> Option<CouncilSite> {
    match site {
        Site::None => None,
        Site::At { path, line } => Some(CouncilSite {
            path: path.clone(),
            line: *line,
        }),
    }
}

impl Record {
    pub fn any_settled(&self) -> bool {
        self.held.values().any(|held| held.state == State::Settled)
    }

    pub fn new(pr: u64, kind: CouncilKind) -> Record {
        Record {
            pr,
            kind,
            held: BTreeMap::new(),
            settled: Vec::new(),
            before_settle: BTreeMap::new(),
        }
    }

    pub fn read(
        ledger: &Ledger,
        repo: &str,
        issue: IssueKey,
        pr: u64,
        kind: CouncilKind,
    ) -> Result<Record, StoreError> {
        Ok(Record::of(&ledger.council_history(repo, issue)?, pr, kind))
    }

    pub fn of((events, settles): &CouncilHistory, pr: u64, kind: CouncilKind) -> Record {
        let mut record = Record::new(pr, kind);
        for event in events {
            if let Some(step) = Step::of(event) {
                record.fold(&step, event.ms);
            }
        }
        if kind == CouncilKind::Review {
            record.settle(
                settles
                    .iter()
                    .filter(|settle| settle.pr == pr)
                    .map(|settle| Settle {
                        id: settle.finding.clone(),
                        login: PERSON_AT_FOUNDRY.to_owned(),
                        reason: settle.reason.clone(),
                    })
                    .collect(),
            );
        }
        record
    }

    pub(super) fn fold(&mut self, step: &Step, ms: u64) {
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

    pub fn after(&self, steps: &[Step]) -> Record {
        let mut record = self.clone();
        for step in steps {
            record.fold(step, 0);
        }
        record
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
        self.in_state(State::Open)
    }

    pub fn closed(&self) -> Vec<String> {
        self.in_state(State::Closed)
    }

    pub fn closed_before_settles(&self) -> Vec<String> {
        self.held
            .iter()
            .filter(|(n, held)| *self.before_settle.get(n).unwrap_or(&held.state) == State::Closed)
            .map(|(_, held)| held.id.clone())
            .collect()
    }

    pub(super) fn in_state(&self, state: State) -> Vec<String> {
        self.held
            .values()
            .filter(|held| held.state == state)
            .map(|held| held.id.clone())
            .collect()
    }

    pub fn standing(&self) -> Vec<CouncilFindingHeld> {
        self.held
            .values()
            .filter_map(|held| {
                let state = match held.state {
                    State::Open => CouncilFindingState::Open,
                    State::Settled => CouncilFindingState::Settled,
                    State::Pending | State::Closed => return None,
                };
                Some(CouncilFindingHeld {
                    id: held.id.clone(),
                    site: council_site(&held.site),
                    text: held.text.clone(),
                    state,
                })
            })
            .collect()
    }

    pub fn next_free(&self) -> u64 {
        self.held.keys().next_back().map_or(1, |n| n + 1)
    }

    pub fn settle(&mut self, settles: Vec<Settle>) {
        for settle in settles {
            let fresh = council_number(&settle.id)
                .and_then(|n| self.held.get_mut(&n).map(|held| (n, held)))
                .filter(|(_, held)| held.state != State::Settled);
            if let Some((n, held)) = fresh {
                self.before_settle.insert(n, held.state);
                held.state = State::Settled;
                self.settled.push(settle);
            }
        }
    }
}

pub fn open_at_stop((events, settles): &CouncilHistory, run: &RunId, pr: u64) -> Vec<String> {
    let mut saved = Record::new(pr, CouncilKind::Review);
    let mut left_open_here = Vec::new();
    for event in events {
        let Some(step) = Step::of(event) else {
            continue;
        };
        saved.fold(&step, event.ms);
        if let Step::CouncilSaved {
            pr: of,
            kind: CouncilKind::Review,
            open,
            ..
        } = step
            && of == pr
            && event.run == *run
        {
            left_open_here = open;
        }
    }
    let settled_on_another_run = |id: &String| {
        settles
            .iter()
            .find(|settle| settle.pr == pr && settle.finding == *id)
            .is_some_and(|first| first.run != *run)
    };
    saved
        .open()
        .into_iter()
        .filter(|id| left_open_here.contains(id) || !settled_on_another_run(id))
        .collect()
}

pub fn closed_when_shadow_asked(
    (events, _): &CouncilHistory,
    run: &RunId,
    pr: u64,
    shadow: u32,
) -> Vec<String> {
    let mut saved = Record::new(pr, CouncilKind::Shadow);
    let mut closed = Vec::new();
    for event in events {
        let Some(step) = Step::of(event) else {
            continue;
        };
        saved.fold(&step, event.ms);
        if matches!(step, Step::CouncilShadowAsked { k, .. } if k == shadow) && event.run == *run {
            closed = saved.closed();
        }
    }
    closed
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completed {
    pub review: u32,
    pub head: String,
    pub base: String,
    pub given_closed: Vec<String>,
    pub next_free: u64,
    pub passed_in_turn_one: bool,
    pub turn_one: Vec<Finding>,
    pub seats: Vec<Verdict>,
}

fn known(found: &Finding) -> Option<(u64, &Finding)> {
    match &found.id {
        FindingId::Known(id) => council_number(id).map(|n| (n, found)),
        FindingId::New => None,
    }
}

fn said_under_a_closed_id<'a>(record: &Record, review: &'a Completed) -> Vec<(u64, &'a Finding)> {
    let mut named: Vec<(u64, &Finding)> = review
        .seats
        .iter()
        .flat_map(|verdict| &verdict.findings)
        .filter_map(known)
        .collect();
    let mut kept: BTreeSet<u64> = named.iter().map(|(n, _)| *n).collect();
    let listed = review.seats.iter().flat_map(|verdict| &verdict.still_open);
    kept.extend(listed.flatten().filter_map(|id| council_number(id)));
    let earlier = review.turn_one.iter().filter_map(known);
    named.extend(earlier.filter(|(n, _)| kept.contains(n)));
    let after_named = named.iter().map(|(n, _)| n + 1).max().unwrap_or(1);
    let first = review.next_free.max(after_named);
    let mut next = first;
    let mut said: BTreeMap<u64, &Finding> = BTreeMap::new();
    for (n, found) in named {
        let adds = record.held.get(&n).is_some_and(|held| {
            review.given_closed.contains(&held.id)
                && (held.site != found.site || held.text != found.text)
        });
        if adds {
            said.entry(n).or_insert(found);
        }
    }
    said.into_values()
        .map(|found| {
            let written = record.held.range(first..).find(|(_, held)| {
                held.state == State::Pending
                    && held.head == review.head
                    && held.site == found.site
                    && held.text == found.text
            });
            if let Some((n, _)) = written {
                return (*n, found);
            }
            while record.held.contains_key(&next) {
                next += 1;
            }
            let n = next;
            next += 1;
            (n, found)
        })
        .collect()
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
    for (n, found) in said_under_a_closed_id(record, review) {
        let id = format!("c{n}");
        if record.get(&id).is_none() {
            steps.push(Step::CouncilFinding {
                pr: record.pr,
                kind: record.kind,
                id: id.clone(),
                head: review.head.clone(),
                site: council_site(&found.site),
                text: found.text.clone(),
            });
        }
        open.insert(n, id);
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

pub fn settle_reason(text: &str) -> String {
    cut(text.trim())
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
            && !crate::secrets::lists_login(never, author);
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
            let reason = settle_reason(reason);
            let settles = record.get(id).is_some_and(|held| {
                matches!(held.state, State::Open | State::Closed) && held.raised_ms < comment.at_ms
            });
            if settles && !reason.is_empty() && !found.iter().any(|settle| settle.id == id) {
                found.push(Settle {
                    id: id.to_owned(),
                    login: author.to_owned(),
                    reason,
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
    earlier_with_the_same_findings(history) >= 2
}

pub fn repeats(history: &[Mark]) -> bool {
    earlier_with_the_same_findings(history) >= 1
}

fn earlier_with_the_same_findings(history: &[Mark]) -> usize {
    let Some((Mark::Review { open, .. }, earlier)) = history.split_last() else {
        return 0;
    };
    if open.is_empty() {
        return 0;
    }
    earlier
        .iter()
        .rev()
        .take_while(|mark| !matches!(mark, Mark::FeedbackRound))
        .filter_map(|mark| match mark {
            Mark::Review {
                open,
                sent_back: true,
            } => Some(open),
            _ => None,
        })
        .take_while(|before| *before == open)
        .count()
}

pub struct Reviewed {
    pub review: u32,
    pub head: String,
    pub open: Vec<String>,
}

pub fn reviews(
    ledger: &Ledger,
    repo: &str,
    issue: IssueKey,
    pr: u64,
) -> Result<Vec<Reviewed>, StoreError> {
    Ok(ledger
        .issue_events(repo, issue)?
        .iter()
        .filter_map(Step::of)
        .filter_map(|step| match step {
            Step::CouncilSaved {
                pr: of,
                kind: CouncilKind::Review,
                review,
                head,
                open,
                ..
            } if of == pr => Some(Reviewed { review, head, open }),
            _ => None,
        })
        .collect())
}

pub fn marks(events: &[RunEvent]) -> Vec<Mark> {
    let mut marks: Vec<Mark> = Vec::new();
    for step in events.iter().filter_map(Step::of) {
        match step {
            Step::CouncilSaved {
                kind: CouncilKind::Review,
                open,
                ..
            } => marks.push(Mark::Review {
                open: open.into_iter().collect(),
                sent_back: false,
            }),
            Step::GateFailing { kind, .. } if kind == "review" => {
                if let Some(Mark::Review { sent_back, .. }) = marks
                    .iter_mut()
                    .rev()
                    .find(|mark| matches!(mark, Mark::Review { .. }))
                {
                    *sent_back = true;
                }
            }
            Step::RoundRequested {
                kind: RoundKind::Feedback,
                ..
            } => marks.push(Mark::FeedbackRound),
            _ => {}
        }
    }
    marks
}
