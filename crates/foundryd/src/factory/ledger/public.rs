use std::collections::{BTreeMap, BTreeSet};

use foundry_proto::factory::{PrEnd, RunEvent, StuckCode};
use serde::{Serialize, Serializer};

use super::events::{Event, Outcome, cause_reason, causes};
use super::format_ts;
use super::steps::{CouncilEnd, CouncilKind, Step};
use crate::factory::council::all_answered;
use crate::factory::lifecycle::State;
use crate::factory::pull_url;
use crate::factory::runs::StuckStop;
use crate::factory::runs::directing::REVIEW_KIND;
use crate::factory::text::is_commit_id;
use crate::factory::worker::CouncilSeatStart;

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;

pub const CONTRACT: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PublicEvent {
    RunClaimed,
    RunNeedsInfo,
    RunStuck,
    RunEnded,
    BuildStarted,
    BuildPullRequest,
    GatePassed,
    GateFailed,
    ReviewPassed,
    ReviewFindings,
    PullRequestReady,
    PullRequestMerged,
}

impl PublicEvent {
    pub const ALL: [PublicEvent; 12] = [
        PublicEvent::RunClaimed,
        PublicEvent::RunNeedsInfo,
        PublicEvent::RunStuck,
        PublicEvent::RunEnded,
        PublicEvent::BuildStarted,
        PublicEvent::BuildPullRequest,
        PublicEvent::GatePassed,
        PublicEvent::GateFailed,
        PublicEvent::ReviewPassed,
        PublicEvent::ReviewFindings,
        PublicEvent::PullRequestReady,
        PublicEvent::PullRequestMerged,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            PublicEvent::RunClaimed => "run.claimed",
            PublicEvent::RunNeedsInfo => "run.needs_info",
            PublicEvent::RunStuck => "run.stuck",
            PublicEvent::RunEnded => "run.ended",
            PublicEvent::BuildStarted => "build.started",
            PublicEvent::BuildPullRequest => "build.pull_request",
            PublicEvent::GatePassed => "gate.passed",
            PublicEvent::GateFailed => "gate.failed",
            PublicEvent::ReviewPassed => "review.passed",
            PublicEvent::ReviewFindings => "review.findings",
            PublicEvent::PullRequestReady => "pull_request.ready",
            PublicEvent::PullRequestMerged => "pull_request.merged",
        }
    }
}

impl Serialize for PublicEvent {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Place<'a> {
    pub project: &'a str,
    pub address: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Payload {
    pub contract: u32,
    pub id: String,
    pub event: PublicEvent,
    pub seq: u64,
    pub at: String,
    pub project: String,
    pub repo: String,
    pub issue: String,
    pub run: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    pub link: String,
}

#[derive(Debug, Default)]
pub struct Given {
    head: Option<String>,
    code: Option<StuckCode>,
}

impl Given {
    fn at(head: Option<String>) -> Self {
        Given { head, code: None }
    }
}

pub struct Moment<'a> {
    event: &'a RunEvent,
    known: Option<Event>,
    step: Option<Step>,
    before: &'a Before,
}

type Reads = fn(&Moment<'_>) -> Option<Given>;

pub const TABLE: [(PublicEvent, Reads); 16] = [
    (PublicEvent::RunClaimed, claimed),
    (PublicEvent::RunNeedsInfo, asked),
    (PublicEvent::RunStuck, stuck),
    (PublicEvent::RunEnded, ended),
    (PublicEvent::BuildStarted, launched),
    (PublicEvent::BuildPullRequest, opened),
    (PublicEvent::GatePassed, gate_passed),
    (PublicEvent::GateFailed, gate_failing),
    (PublicEvent::GateFailed, gate_failed_for_the_last_time),
    (PublicEvent::ReviewPassed, review_passed),
    (PublicEvent::ReviewPassed, council_passed),
    (PublicEvent::ReviewPassed, review_carried),
    (PublicEvent::ReviewFindings, review_failing),
    (PublicEvent::ReviewFindings, review_open_at_the_stop),
    (PublicEvent::PullRequestReady, ready),
    (PublicEvent::PullRequestMerged, merged),
];

pub fn payloads(events: &[RunEvent], place: Place<'_>) -> Vec<Payload> {
    let mut before = Before::default();
    let mut given = Vec::new();
    for (seq, event) in (1..).zip(events) {
        let moment = Moment {
            event,
            known: Event::from_parts(&event.event, &event.data),
            step: Step::of(event),
            before: &before,
        };
        let public = TABLE
            .iter()
            .find_map(|(public, reads)| reads(&moment).map(|given| (*public, given)));
        let Moment { known, step, .. } = moment;
        before.take(known, step);
        if let Some((public, extra)) = public {
            given.push(payload(event, seq, public, extra, before.pr, place));
        }
    }
    given
}

fn payload(
    event: &RunEvent,
    seq: u64,
    public: PublicEvent,
    given: Given,
    pr: Option<u64>,
    place: Place<'_>,
) -> Payload {
    let run = &event.run;
    Payload {
        contract: CONTRACT,
        id: format!("{run}:{seq}"),
        event: public,
        seq,
        at: format_ts(event.ms),
        project: place.project.to_owned(),
        repo: run.repo().to_owned(),
        issue: run.issue().to_string(),
        run: run.to_string(),
        head: given.head.filter(|head| is_commit_id(head)),
        pull_request: pr.map(|pr| pull_url(run.repo(), pr)),
        code: given.code.map(|code| code.as_str().to_owned()),
        link: format!("{}/?card={run}", place.address.trim_end_matches('/')),
    }
}

fn claimed(now: &Moment<'_>) -> Option<Given> {
    matches!(now.known, Some(Event::Claimed { .. })).then(Given::default)
}

fn asked(now: &Moment<'_>) -> Option<Given> {
    matches!(now.known, Some(Event::QuestionsPosted { .. })).then(Given::default)
}

fn stuck(now: &Moment<'_>) -> Option<Given> {
    matches!(now.known, Some(Event::Stuck { .. })).then(|| Given {
        head: None,
        code: cause_reason(now.event)
            .and_then(fixed_code)
            .or_else(|| now.before.stop.clone()),
    })
}

fn merged(now: &Moment<'_>) -> Option<Given> {
    matches!(
        now.known,
        Some(Event::Finished {
            pr_end: Some(PrEnd::Merged),
            ..
        })
    )
    .then(Given::default)
}

fn ended(now: &Moment<'_>) -> Option<Given> {
    match &now.known {
        Some(Event::Finished {
            pr_end: Some(PrEnd::Merged),
            ..
        }) => None,
        Some(Event::Finished {
            outcome: Outcome::PrOpen,
            pr_url: Some(_),
            pr_end: None,
            ..
        }) => None,
        Some(Event::Finished { .. }) => Some(Given::default()),
        _ => None,
    }
}

fn launched(now: &Moment<'_>) -> Option<Given> {
    matches!(now.known, Some(Event::SessionLaunched { .. })).then(Given::default)
}

fn opened(now: &Moment<'_>) -> Option<Given> {
    let Some(Event::PrOpened { pr, .. }) = &now.known else {
        return None;
    };
    let first = !now.before.prs.contains(pr);
    (first && cause_reason(now.event) != Some(causes::RESUMED)).then(Given::default)
}

fn gate_passed(now: &Moment<'_>) -> Option<Given> {
    let Some(Step::GatePassed { sha, .. }) = &now.step else {
        return None;
    };
    (now.before.passed.as_ref() != Some(sha)).then(|| Given::at(Some(sha.clone())))
}

fn gate_failing(now: &Moment<'_>) -> Option<Given> {
    match &now.step {
        Some(Step::GateFailing { attempt, kind }) if is_gate_kind(kind) => {
            Some(Given::at(now.before.heads.get(attempt).cloned()))
        }
        _ => None,
    }
}

fn gate_failed_for_the_last_time(now: &Moment<'_>) -> Option<Given> {
    given_by_the_stop(now, PublicEvent::GateFailed)
}

fn review_open_at_the_stop(now: &Moment<'_>) -> Option<Given> {
    given_by_the_stop(now, PublicEvent::ReviewFindings)
}

fn given_by_the_stop(now: &Moment<'_>, public: PublicEvent) -> Option<Given> {
    let Some(Step::StuckStop { decision }) = &now.step else {
        return None;
    };
    let before = now.before;
    (before.owed_at_a_stop(stop_code(decision).as_ref()) == Some(public))
        .then(|| Given::at(before.heads.get(&before.attempt).cloned()))
}

fn review_failing(now: &Moment<'_>) -> Option<Given> {
    match &now.step {
        Some(Step::GateFailing { attempt, kind }) if kind == REVIEW_KIND => {
            Some(Given::at(now.before.heads.get(attempt).cloned()))
        }
        _ => None,
    }
}

fn review_passed(now: &Moment<'_>) -> Option<Given> {
    match &now.step {
        Some(Step::ReviewPassed { k }) => Some(Given::at(
            now.before.asked.get(k).map(|(_, head)| head.clone()),
        )),
        _ => None,
    }
}

fn council_passed(now: &Moment<'_>) -> Option<Given> {
    let Some(Step::CouncilPosted { k, .. }) = &now.step else {
        return None;
    };
    let council = now.before.councils.get(k)?;
    council
        .passed()
        .then(|| Given::at(Some(council.head.clone())))
}

fn review_carried(now: &Moment<'_>) -> Option<Given> {
    match &now.step {
        Some(Step::ReviewCarried { head, .. }) => Some(Given::at(Some(head.clone()))),
        _ => None,
    }
}

fn ready(now: &Moment<'_>) -> Option<Given> {
    matches!(now.step, Some(Step::GateReadyMarked { .. }))
        .then(|| Given::at(now.before.passed.clone()))
}

const CONFLICT_COMMAND: &str = "merge";

fn is_gate_kind(kind: &str) -> bool {
    matches!(kind, "command" | "conflict" | "checks" | "receipt")
}

fn fixed_code(code: &str) -> Option<StuckCode> {
    match StuckCode::from(code) {
        StuckCode::Other(_) => None,
        code => Some(code),
    }
}

fn stop_code(decision: &str) -> Option<StuckCode> {
    let stop: StuckStop = serde_json::from_str(decision).ok()?;
    fixed_code(stop.code.as_str())
}

#[derive(Default)]
struct Before {
    attempt: u32,
    heads: BTreeMap<u32, String>,
    asked: BTreeMap<u32, (u32, String)>,
    councils: BTreeMap<u32, Council>,
    gate_failure_given_by_a_stop: BTreeSet<u32>,
    findings_given_by_a_stop: BTreeSet<u32>,
    sent_back: Option<u32>,
    latest: Latest,
    passed: Option<String>,
    prs: BTreeSet<u64>,
    pr: Option<u64>,
    stop: Option<StuckCode>,
}

#[derive(Default)]
struct Latest {
    commands: BTreeMap<String, i32>,
    suite: Option<Suite>,
    checks_failed: bool,
    receipt_failed: bool,
    review_open: bool,
}

struct Suite {
    k: u32,
    failed: bool,
}

impl Latest {
    fn gate_failed(&self) -> bool {
        self.checks_failed
            || self.receipt_failed
            || self.suite.as_ref().is_some_and(|suite| suite.failed)
            || self.commands.values().any(|code| *code != 0)
    }

    fn suite_ended(&mut self, k: u32, failed: bool) {
        if let Some(suite) = self.suite.as_mut().filter(|suite| suite.k == k) {
            suite.failed = failed;
        }
    }
}

struct Council {
    review: u32,
    head: String,
    seats: Option<Vec<CouncilSeatStart>>,
    end: Option<CouncilEnd>,
    open: Option<Vec<String>>,
}

impl Council {
    fn passed(&self) -> bool {
        self.open.as_ref().is_some_and(Vec::is_empty)
            && self.end.as_ref().is_some_and(|end| {
                end.seats.iter().all(|seat| seat.ready)
                    && all_answered(self.seats.as_deref(), &end.seats)
            })
    }
}

impl Before {
    fn asked(&mut self, attempt: u32, k: u32, head: String) {
        self.asked.insert(k, (attempt, head.clone()));
        self.on(attempt, head);
    }

    fn on(&mut self, attempt: u32, head: String) {
        self.reach(attempt);
        let moved = self
            .heads
            .insert(attempt, head.clone())
            .is_some_and(|last| !last.eq_ignore_ascii_case(&head));
        if moved && attempt == self.attempt {
            self.latest = Latest::default();
        }
    }

    fn reach(&mut self, attempt: u32) {
        if attempt > self.attempt {
            self.attempt = attempt;
            self.latest = Latest::default();
        }
    }

    fn gate_begins(&mut self, attempt: u32) {
        if attempt == self.attempt {
            self.latest.commands.clear();
            self.latest.suite = None;
            self.latest.receipt_failed = false;
        }
    }

    fn conflict_is_gone(&mut self, attempt: u32) {
        if attempt == self.attempt {
            self.latest.commands.remove(CONFLICT_COMMAND);
        }
    }

    fn latest_on(&mut self, k: u32, head: Option<&str>) -> Option<&mut Latest> {
        let (attempt, asked) = self.asked.get(&k)?;
        (*attempt == self.attempt && head.is_none_or(|head| asked.eq_ignore_ascii_case(head)))
            .then_some(&mut self.latest)
    }

    fn owed_at_a_stop(&self, code: Option<&StuckCode>) -> Option<PublicEvent> {
        if self.sent_back == Some(self.attempt) {
            return None;
        }
        let retries_used_up = matches!(
            code,
            Some(StuckCode::GateRetriesUsedUp | StuckCode::ChecksRetriesUsedUp)
        );
        if self.latest.review_open && !retries_used_up {
            (!self.findings_given_by_a_stop.contains(&self.attempt))
                .then_some(PublicEvent::ReviewFindings)
        } else {
            ((retries_used_up || self.latest.gate_failed())
                && !self.gate_failure_given_by_a_stop.contains(&self.attempt))
            .then_some(PublicEvent::GateFailed)
        }
    }

    fn take(&mut self, known: Option<Event>, step: Option<Step>) {
        match known {
            Some(
                Event::PrOpened { pr, .. } | Event::PrAdopted { pr, .. } | Event::PrLeft { pr, .. },
            ) => {
                self.prs.insert(pr);
                self.pr = Some(pr);
            }
            Some(Event::GateCommand {
                attempt,
                command,
                exit_code,
                ..
            }) => {
                self.reach(attempt);
                if attempt == self.attempt {
                    self.latest.commands.insert(command, exit_code);
                }
            }
            Some(Event::ChecksRead { sha, checks }) => {
                let read = self.heads.get(&self.attempt);
                if read.is_some_and(|head| head.eq_ignore_ascii_case(&sha)) {
                    self.latest.checks_failed = checks.iter().any(|check| check.state == "failed");
                }
            }
            Some(Event::StateChanged {
                to: State::Building,
                ..
            }) => self.passed = None,
            _ => {}
        }
        if let Some(step) = step {
            self.take_step(step);
        }
    }

    fn take_step(&mut self, step: Step) {
        match step {
            Step::GateRequested {
                attempt, k, head, ..
            } => {
                self.asked(attempt, k, head);
                self.gate_begins(attempt);
                if attempt == self.attempt {
                    self.latest.suite = Some(Suite { k, failed: false });
                }
            }
            Step::GateSessionRequested {
                attempt, k, head, ..
            } => {
                self.asked(attempt, k, head);
                self.gate_begins(attempt);
            }
            Step::GateEnded { k, code } => self.latest.suite_ended(k, code != 0),
            Step::GateCouldNotRun { attempt, k, .. } => {
                self.latest.suite_ended(k, false);
                self.conflict_is_gone(attempt);
            }
            Step::GateQueued { attempt, .. } => self.conflict_is_gone(attempt),
            Step::ReviewRequested {
                attempt, k, head, ..
            }
            | Step::ReviewSessionRequested {
                attempt, k, head, ..
            }
            | Step::RulingGateRequested {
                attempt, k, head, ..
            } => self.asked(attempt, k, head),
            Step::CiWaiting { attempt, head, .. } => {
                self.on(attempt, head);
                self.gate_begins(attempt);
            }
            Step::CouncilRequested {
                attempt,
                k,
                head,
                review,
                ..
            } => {
                self.councils.insert(
                    k,
                    Council {
                        review,
                        head: head.clone(),
                        seats: None,
                        end: None,
                        open: None,
                    },
                );
                self.asked(attempt, k, head);
            }
            Step::CouncilSeats {
                kind: CouncilKind::Review,
                k,
                seats,
            } => {
                if let Some(council) = self.councils.get_mut(&k) {
                    council.seats = Some(seats);
                }
            }
            Step::CouncilEnded { k, end } => {
                if let Some(council) = self.councils.get_mut(&k) {
                    council.end = Some(end);
                }
            }
            Step::CouncilSaved {
                kind: CouncilKind::Review,
                review,
                head,
                open,
                ..
            } => {
                if let Some((&k, council)) = self.councils.iter_mut().rev().find(|(_, council)| {
                    council.review == review
                        && council.end.is_some()
                        && council.head.eq_ignore_ascii_case(&head)
                }) {
                    let any_open = !open.is_empty();
                    council.open = Some(open);
                    if let Some(latest) = self.latest_on(k, None) {
                        latest.review_open = any_open;
                    }
                }
            }
            Step::GateReceiptFailed { k } => {
                if let Some(latest) = self.latest_on(k, None) {
                    latest.receipt_failed = true;
                }
            }
            Step::ReviewSaved {
                k, status, head, ..
            } => {
                if let Some(latest) = self.latest_on(k, Some(&head)) {
                    latest.review_open = status == "open";
                }
            }
            Step::GateFailing { attempt, kind } => {
                self.reach(attempt);
                self.sent_back = Some(attempt);
                if is_gate_kind(&kind) {
                    self.passed = None;
                }
            }
            Step::GatePassed { sha, .. } => {
                self.passed = Some(sha);
                self.latest = Latest::default();
            }
            Step::StuckStop { decision } => {
                self.stop = stop_code(&decision);
                match self.owed_at_a_stop(self.stop.as_ref()) {
                    Some(PublicEvent::ReviewFindings) => {
                        self.findings_given_by_a_stop.insert(self.attempt)
                    }
                    Some(_) => self.gate_failure_given_by_a_stop.insert(self.attempt),
                    None => false,
                };
            }
            _ => {}
        }
    }
}
