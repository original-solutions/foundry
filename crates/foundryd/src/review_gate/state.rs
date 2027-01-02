use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::finding::{Earlier, Finding, Severity, Site, State, Told, ids_hold};
use super::rules::{Held, How};
use super::run::Reviewed;
use super::score::score;
use crate::base64;
use crate::factory::review::{
    POSTED_HANDED_OFF, POSTED_MARKER, POSTED_STATE, POSTED_STATE_END, last_state_block,
};
use crate::review_prompts::Prompts;

pub const OTHER: &str = "other";
const TOOL_VERSION: &str = "0.1.0";
const MORE: &str = "<!-- foundry-review:more ";

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Past {
    pub round: u32,
    pub head: String,
    pub epoch: String,
    pub score: Option<u8>,
    pub last_comment: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_review: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ran: String,
    pub rounds: Vec<RoundLine>,
    pub findings: Vec<Kept>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Kept {
    #[serde(flatten)]
    pub earlier: Earlier,
    pub class: String,
    pub domain: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub others: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RoundLine {
    pub round: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub found: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed: Option<usize>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Unread {
    HandedOff,
    Corrupt(String),
}

impl Past {
    #[must_use]
    pub fn earlier(&self) -> Vec<Earlier> {
        self.findings
            .iter()
            .map(|one| one.earlier.clone())
            .collect()
    }

    #[must_use]
    pub fn after(&self, head: &str, reviewed: &Reviewed, prompts: &Prompts) -> Past {
        let held = |all: &[Held], id: &str| all.iter().find(|one| one.id == id).cloned();
        let mut findings: Vec<Kept> = self
            .findings
            .iter()
            .map(|one| {
                let id = one.earlier.id.as_str();
                let now = held(&reviewed.open, id)
                    .map(|held| (State::Open, held))
                    .or_else(|| held(&reviewed.fixed, id).map(|held| (State::Fixed, held)));
                let mut next = one.clone();
                if let Some((state, held)) = now {
                    next.take(state, held, reviewed, prompts);
                    return next;
                }
                if let Some(moved) = reviewed.earlier.iter().find(|moved| moved.id == id) {
                    next.earlier = moved.clone();
                }
                if joined_to(reviewed, id).is_some() {
                    next.earlier.state = State::Fixed;
                    next.earlier.changed.clear();
                    next.reason.clear();
                }
                next
            })
            .collect();
        let before = findings.len();
        for held in &reviewed.open {
            if self.findings.iter().any(|one| one.earlier.id == held.id) {
                continue;
            }
            let mut raised = ids(&held.finding.personas, reviewed, prompts).into_iter();
            findings.push(Kept {
                earlier: Earlier {
                    id: held.id.clone(),
                    state: State::Open,
                    finding: held.finding.clone(),
                    changed: Vec::new(),
                },
                class: raised.next().unwrap_or_else(|| OTHER.to_owned()),
                domain: OTHER.to_owned(),
                others: raised.collect(),
                reason: String::new(),
            });
        }
        let found = findings.len() - before;
        findings.sort_by_key(|one| one.earlier.number());
        let round = self.round + 1;
        let score = score(
            findings
                .iter()
                .filter(|one| one.earlier.state == State::Open)
                .map(|one| one.earlier.finding.severity),
        );
        let mut rounds = self.rounds.clone();
        rounds.push(RoundLine {
            round,
            score: Some(score),
            found: Some(found),
            fixed: Some(reviewed.fixed.len()),
        });
        Past {
            round,
            head: head.to_owned(),
            epoch: if self.epoch.is_empty() {
                head.to_owned()
            } else {
                self.epoch.clone()
            },
            score: Some(score),
            last_comment: self.last_comment,
            last_review: self.last_review.clone(),
            ran: reviewed.ran.clone(),
            rounds,
            findings,
        }
    }
}

impl Kept {
    fn take(&mut self, state: State, held: Held, reviewed: &Reviewed, prompts: &Prompts) {
        for id in ids(&held.finding.personas, reviewed, prompts) {
            if id != self.class && !self.others.contains(&id) {
                self.others.push(id);
            }
        }
        self.reason.clear();
        self.earlier = Earlier {
            id: held.id,
            state,
            finding: held.finding,
            changed: Vec::new(),
        };
    }
}

pub(crate) fn joined_to<'a>(reviewed: &'a Reviewed, id: &str) -> Option<&'a str> {
    reviewed
        .did
        .iter()
        .filter(|did| did.id == id)
        .filter_map(|did| did.left.as_ref())
        .find(|left| left.how == How::Joined)
        .map(|left| left.into.as_str())
}

fn ids(names: &[String], reviewed: &Reviewed, prompts: &Prompts) -> Vec<String> {
    let known = || {
        let ran = reviewed.personas.iter().map(|one| (&one.name, &one.id));
        ran.chain(prompts.personas.iter().map(|one| (&one.name, &one.id)))
    };
    names
        .iter()
        .map(|name| {
            known()
                .find(|(known, _)| *known == name)
                .map_or_else(|| name.clone(), |(_, id)| id.clone())
        })
        .collect()
}

#[derive(Deserialize, Serialize)]
struct Block {
    round: u32,
    head: String,
    #[serde(default)]
    tool_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    score: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    status: Option<String>,
    findings: Vec<Row>,
    #[serde(default)]
    reopened: Vec<Value>,
    #[serde(default)]
    thread_epoch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_comment: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_review: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct Row {
    id: String,
    title: String,
    class: String,
    domain: String,
    severity: Severity,
    status: State,
    sites: Vec<Place>,
    scenario: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    fix: String,
    settled_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    other_classes: Vec<String>,
}

#[derive(Deserialize, Serialize)]
struct Place {
    file: String,
    line: u32,
}

#[derive(Deserialize, Serialize)]
struct More {
    round: u32,
    head: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    ran: String,
    rounds: Vec<RoundLine>,
    findings: Vec<Extra>,
}

#[derive(Deserialize, Serialize)]
struct Extra {
    id: String,
    sites: Vec<Site>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    personas: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    changed: Option<Vec<Site>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    joined: Option<Vec<Told>>,
}

pub fn read(body: &str) -> Result<Past, Unread> {
    if !body.starts_with(POSTED_MARKER) {
        return Err(corrupt("it does not start with the review's marker"));
    }
    let block = last_state_block(body).ok_or_else(|| {
        if body.contains(POSTED_HANDED_OFF) {
            Unread::HandedOff
        } else {
            corrupt("it has no state block")
        }
    })?;
    let block: Block = decoded(block)?;
    let more = more_block(body)
        .map(decoded::<More>)
        .transpose()?
        .filter(|more| more.round == block.round && more.head == block.head);
    let (ran, rounds, mut extras) = match more {
        Some(more) => (more.ran, more.rounds, by_id(more.findings)),
        None => (
            String::new(),
            unrecorded(block.round, block.score),
            BTreeMap::new(),
        ),
    };
    let findings = block
        .findings
        .into_iter()
        .map(|row| {
            let extra = extras.remove(&row.id);
            kept(row, extra)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let past = Past {
        epoch: if block.thread_epoch.is_empty() {
            block.head.clone()
        } else {
            block.thread_epoch
        },
        round: block.round,
        head: block.head,
        score: block.score,
        last_comment: block.last_comment.unwrap_or(0),
        last_review: block.last_review,
        ran,
        rounds,
        findings,
    };
    ids_hold(&past.earlier()).map_err(Unread::Corrupt)?;
    Ok(past)
}

fn corrupt(why: &str) -> Unread {
    Unread::Corrupt(why.to_owned())
}

fn decoded<T: for<'de> Deserialize<'de>>(text: &str) -> Result<T, Unread> {
    let bytes = base64::decode(text).ok_or_else(|| corrupt("its state is not base64"))?;
    serde_json::from_slice(&bytes)
        .map_err(|_| corrupt("its state does not have the form of a review's"))
}

fn more_block(body: &str) -> Option<&str> {
    let (_, after) = body.rsplit_once(MORE)?;
    Some(after.split_once(POSTED_STATE_END)?.0)
}

fn by_id(extras: Vec<Extra>) -> BTreeMap<String, Extra> {
    extras
        .into_iter()
        .map(|extra| (extra.id.clone(), extra))
        .collect()
}

fn unrecorded(round: u32, score: Option<u8>) -> Vec<RoundLine> {
    (1..=round)
        .map(|one| RoundLine {
            round: one,
            score: score.filter(|_| one == round),
            found: None,
            fixed: None,
        })
        .collect()
}

fn kept(row: Row, extra: Option<Extra>) -> Result<Kept, Unread> {
    let (sites, personas, changed, joined) = match extra {
        Some(extra) => (
            extra.sites,
            extra.personas,
            extra.changed.unwrap_or_default(),
            extra.joined.unwrap_or_default(),
        ),
        None => (
            row.sites
                .iter()
                .map(|place| {
                    Site::parse(&format!("{}:{}", place.file, place.line)).ok_or_else(|| {
                        Unread::Corrupt(format!("{} names a place outside the repo", row.id))
                    })
                })
                .collect::<Result<_, _>>()?,
            Vec::new(),
            Vec::new(),
            Vec::new(),
        ),
    };
    Ok(Kept {
        earlier: Earlier {
            id: row.id,
            state: row.status,
            finding: Finding {
                title: row.title,
                scenario: row.scenario,
                severity: row.severity,
                fix: row.fix,
                sites,
                evidence: String::new(),
                ruled_out: String::new(),
                personas,
                joined,
            },
            changed,
        },
        class: row.class,
        domain: row.domain,
        others: row.other_classes,
        reason: row.settled_reason.unwrap_or_default(),
    })
}

#[must_use]
pub fn fixed(past: &Past) -> usize {
    past.findings.iter().filter(|one| is_fixed(one)).count()
}

fn is_fixed(one: &Kept) -> bool {
    one.earlier.state == State::Fixed
}

#[must_use]
pub fn blocks_without(past: &Past, oldest_fixed: usize) -> String {
    let mut rows: Vec<Row> = past.findings.iter().map(row).collect();
    let mut extras: Vec<Extra> = past.findings.iter().map(extra).collect();
    let all = past.findings.iter().zip(rows.iter_mut().zip(&mut extras));
    for (_, (row, extra)) in all.filter(|(one, _)| is_fixed(one)).take(oldest_fixed) {
        row.scenario.clear();
        row.sites.clear();
        extra.sites.clear();
        if let Some(changed) = &mut extra.changed {
            changed.clear();
        }
        if let Some(joined) = &mut extra.joined {
            joined.clear();
        }
    }
    let score = past.score;
    let block = Block {
        round: past.round,
        head: past.head.clone(),
        tool_version: TOOL_VERSION.to_owned(),
        score,
        status: score.map(|score| status(score).to_owned()),
        findings: rows,
        reopened: Vec::new(),
        thread_epoch: past.epoch.clone(),
        last_comment: (past.last_comment > 0).then_some(past.last_comment),
        last_review: past.last_review.clone(),
    };
    let more = More {
        round: past.round,
        head: past.head.clone(),
        ran: past.ran.clone(),
        rounds: past.rounds.clone(),
        findings: extras,
    };
    format!(
        "{MORE}{}{POSTED_STATE_END}\n{POSTED_STATE}{}{POSTED_STATE_END}\n",
        encoded(&more),
        encoded(&block)
    )
}

#[must_use]
pub fn status(score: u8) -> &'static str {
    if score == 5 { "done" } else { "open" }
}

fn encoded<T: Serialize>(value: &T) -> String {
    base64::encode(&serde_json::to_vec(value).expect("a review's state is plain JSON"))
}

fn extra(one: &Kept) -> Extra {
    let finding = &one.earlier.finding;
    Extra {
        id: one.earlier.id.clone(),
        sites: finding.sites.clone(),
        personas: finding.personas.clone(),
        changed: (!one.earlier.changed.is_empty()).then(|| one.earlier.changed.clone()),
        joined: (!finding.joined.is_empty()).then(|| finding.joined.clone()),
    }
}

fn row(one: &Kept) -> Row {
    let Earlier {
        id, state, finding, ..
    } = &one.earlier;
    Row {
        id: id.clone(),
        title: finding.title.clone(),
        class: one.class.clone(),
        domain: one.domain.clone(),
        severity: finding.severity,
        status: *state,
        sites: finding
            .sites
            .iter()
            .map(|site| Place {
                file: site.path.clone(),
                line: site.first,
            })
            .collect(),
        scenario: finding.scenario.clone(),
        fix: if *state == State::Open {
            finding.fix.clone()
        } else {
            String::new()
        },
        settled_reason: (*state == State::Settled).then(|| one.reason.clone()),
        other_classes: one.others.clone(),
    }
}
