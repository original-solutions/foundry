use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use foundry_proto::director_thread::{DirectorAct, DirectorEventKind, DirectorWork, RulingEnd};
use foundry_proto::factory::{Provider, RunEvent, RunId};
use foundry_proto::ids::SessionId;
use foundry_proto::messages::{
    RULING_RESEND_SINCE, RULING_STOP_SINCE, RULING_UNNAMED_SINCE, RULING_UNSEEN_SINCE,
};
use foundry_proto::settings::{DisputedFindingMode, SharedSettings};

use super::super::ledger::steps::{QueuedKind, Ruled, Ruling as StepRuling, Step};
use super::gating::{GateStep, UNSEEN_PASSES};
use super::progress::{Seen, read_progress, resume_interrupted, step_text};
use super::round::stuck_step;
use super::ruling_council::{self, Answer, Council, Disputed};
use super::stuck::StuckCode;
use super::{
    RunContext, RunError, Stop, go_stuck, progress_from, question, recorded_reason, session_id,
};
use crate::factory::arbiter::{self, Failure, Posted, Verdict};
use crate::factory::council::ready;
use crate::factory::decision::{self, Question};
use crate::factory::director_thread::Happened;
use crate::factory::gate;
use crate::factory::github::{NoPoster, Poster, TrackerError, newest_opening};
use crate::factory::job_failure::JobFailure;
use crate::factory::ledger::events::{Cause, CauseStep, Event, cause_label, causes, names};
use crate::factory::lifecycle::State;
use crate::factory::messages::{self, prepared};
use crate::factory::placing::{self, Floor, Reach, Slots};
use crate::factory::receipt;
use crate::factory::worker::{RulingStart, RulingState, RulingStop, Target, WorkerError};
use crate::secrets::is_login;
use crate::sessions::factory::BODY_PATH;
use crate::sessions::result_line::{self, SessionResult};
use crate::workspaces::ReviewSettle;

const NOT_ON_RECORD: &str = "The Director could not rule: the disputed findings are not on record.";
pub(super) const NO_SETTLES_READER: &str = "the project names no Director login, and no machine that can \
     take its reviews is known to speak REVIEW_SETTLES_SINCE, so a ruling of wrong would not reach \
     the next review: update Foundry on a machine that reviews, or name a Director login in \
     Settings → Projects";
const NO_UNNAMED_RULER: &str = "a build session of the project can hold the login the ruling would \
     post as, and no machine that can take the Director speaks RULING_UNNAMED_SINCE, so a comment \
     the build session wrote could be read as the ruling: update Foundry on a machine that can take \
     the Director, or name a Director login in Settings → Projects";
const UNNAMED_RULER_OLD: &str = "a build session of the project can hold the login the ruling would \
     post as, and the machine it was asked on speaks a protocol below RULING_UNNAMED_SINCE, so a \
     comment the build session wrote could be read as the ruling: update Foundry on that machine, \
     or name a Director login in Settings → Projects";
const SETTLES_READER_AWAY: &str = "waiting for its machine: every machine that can take its \
     reviews and speaks REVIEW_SETTLES_SINCE is offline";
const UNNAMED_RULER_AWAY: &str = "waiting for its machine: every machine that can take the \
                                  Director and speaks RULING_UNNAMED_SINCE is offline";
const UNSURE_REASON: &str =
    "The Director could not settle every disputed finding, so nothing was settled.";
const RULED_AGAIN_REASON: &str =
    "The build session disputed a finding the Director already ruled on in this run.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    pub turn: u64,
    pub ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ruling {
    Ask(Asked),
    InFlight,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dispute {
    Ask(Vec<String>),
    RuledAgain(Vec<arbiter::Ruling>),
    Refused(String),
    Ended(&'static str),
    None,
}

pub fn arbiter_settled(events: &[RunEvent], round: u32) -> u64 {
    settled_rulings(events, round).len() as u64
}

pub fn settled_rulings(events: &[RunEvent], round: u32) -> Vec<ReviewSettle> {
    rulings_since(events, |k| k != round)
}

pub(super) fn owed_rulings(events: &[RunEvent], round: u32) -> Vec<ReviewSettle> {
    let unsent = rounds_sent_none(events);
    rulings_since(events, |k| k != round && !unsent.contains(&k))
}

pub(super) fn rounds_sent_none(events: &[RunEvent]) -> BTreeSet<u32> {
    let mut rounds = BTreeSet::new();
    for step in events.iter().filter_map(step_text) {
        if let Step::ReviewSettlesSent { k, ids } = Step::parse(&step) {
            if ids.is_empty() {
                rounds.insert(k);
            } else {
                rounds.remove(&k);
            }
        }
    }
    rounds
}

fn rulings_since(events: &[RunEvent], ends: impl Fn(u32) -> bool) -> Vec<ReviewSettle> {
    let mut settled = Vec::new();
    for step in events
        .iter()
        .filter_map(step_text)
        .map(|text| Step::parse(&text))
    {
        match step {
            Step::ReviewSaved { k, .. } if ends(k) => settled.clear(),
            step => settled.extend(
                settled_by(step)
                    .into_iter()
                    .flat_map(|(_, settles)| settles),
            ),
        }
    }
    settled
}

pub(super) fn settles_a_finding(event: &RunEvent) -> bool {
    step_text(event)
        .and_then(|text| settled_by(Step::parse(&text)))
        .is_some_and(|(_, settles)| !settles.is_empty())
}

fn settled_by(step: Step) -> Option<(u32, Vec<ReviewSettle>)> {
    let Step::RulingSaved {
        k,
        comment: Some(_),
        rulings,
    } = step
    else {
        return None;
    };
    if rulings.iter().any(|ruling| ruling.ruling == Ruled::Unsure) {
        return None;
    }
    let wrong = rulings
        .into_iter()
        .filter(|ruling| ruling.ruling == Ruled::Wrong)
        .map(|ruling| ReviewSettle {
            id: ruling.id,
            reason: ruling.reason,
        });
    Some((k, wrong.collect()))
}

#[derive(Clone, Debug)]
struct Ask {
    k: u32,
    head: String,
    from: Source,
    ids: Vec<String>,
    login: Option<String>,
    base: Option<String>,
    turn: Option<u64>,
}

pub(super) const FOUND: &str = "-";

#[derive(Clone, Debug, PartialEq, Eq)]
enum Source {
    Arbiter(String),
    Found,
}

impl Source {
    fn read(machine: String) -> Source {
        if machine == FOUND {
            Source::Found
        } else {
            Source::Arbiter(machine)
        }
    }

    fn machine(&self) -> Option<&str> {
        match self {
            Source::Arbiter(machine) => Some(machine),
            Source::Found => None,
        }
    }
}

impl Ask {
    fn is_found(&self) -> bool {
        self.from == Source::Found
    }
}

type Saved = (Option<String>, Vec<StepRuling>);

struct Whole {
    ids: Vec<String>,
    comment: Option<String>,
    rulings: Vec<arbiter::Ruling>,
}

#[derive(Clone, Debug)]
struct Review {
    ids: Vec<String>,
    head: String,
}

#[derive(Default)]
struct Log {
    asks: Vec<Ask>,
    saved: BTreeMap<u32, Saved>,
    unseen: BTreeMap<u32, u32>,
    absent: BTreeMap<u32, u32>,
    started: BTreeSet<u32>,
    ended: BTreeSet<u32>,
    read_after_ask: bool,
    review: Option<Review>,
    sending: Option<(u32, u32)>,
    review_failing: BTreeSet<u32>,
    queued: Option<(u32, u64)>,
    last_queued: Option<(u32, u64)>,
    waiting: Option<u32>,
    waiting_ms: Option<u64>,
    commenting: Option<(u32, u64)>,
    posted: BTreeSet<u32>,
    part: BTreeSet<u32>,
}

pub(crate) const TOKEN_WAIT_LISTED_AFTER_MS: u64 = 30 * 60 * 1000;

pub(crate) fn token_wait_listed(events: &[RunEvent], now_ms: u64) -> bool {
    Log::read(events).token_wait_listed(now_ms)
}

const PAUSED: &str = "the Director was paused";
const TURNED_OFF: &str = "Disputed finding was turned off";

fn asked_turn(event: &RunEvent) -> Option<u64> {
    causes::turn_of(cause_label(event)?)
}

impl Log {
    fn read(events: &[RunEvent]) -> Log {
        let mut log = Log::default();
        for event in events {
            if resume_interrupted(event) {
                log.queued = None;
                log.waiting = None;
                if log
                    .asks
                    .last()
                    .is_some_and(|ask| log.saved.contains_key(&ask.k) && !log.part.contains(&ask.k))
                {
                    log.read_after_ask = true;
                }
                continue;
            }
            match event.event.as_str() {
                names::STATE_CHANGED => {
                    if let Some(Event::StateChanged {
                        to: State::Building,
                        ..
                    }) = Event::from_parts(&event.event, &event.data)
                    {
                        log.sending = None;
                        log.review = None;
                    }
                    continue;
                }
                names::GATE_SENT_BACK => {
                    if let Some(Event::GateSentBack {
                        attempt,
                        run_ordinal,
                    }) = Event::from_parts(&event.event, &event.data)
                    {
                        log.sending = Some((attempt, run_ordinal));
                    }
                    continue;
                }
                names::SESSION_LAUNCHED => {
                    if let Some((_, ordinal)) = &mut log.sending {
                        *ordinal = 0;
                    }
                    continue;
                }
                _ => {}
            }
            let Some(text) = step_text(event) else {
                continue;
            };
            match Step::parse(&text) {
                Step::RulingRequested {
                    k,
                    head,
                    machine,
                    ids,
                } => {
                    log.asks.push(Ask {
                        k,
                        head,
                        from: Source::read(machine),
                        ids,
                        login: None,
                        base: None,
                        turn: asked_turn(event),
                    });
                    log.read_after_ask = false;
                    log.queued = None;
                    log.waiting = None;
                }
                Step::RulingSaved {
                    k,
                    comment,
                    rulings,
                } => {
                    if cause_label(event) == Some(causes::RULING_PART) {
                        log.part.insert(k);
                    }
                    log.saved.insert(k, (comment, rulings));
                    log.queued = None;
                    log.waiting = None;
                }
                Step::GateQueued { attempt, ms, .. }
                    if cause_label(event) == Some(causes::RULING_QUEUED) =>
                {
                    log.queued = Some((attempt, ms));
                    log.last_queued = Some((attempt, ms));
                }
                Step::RulingUnseen { k }
                    if cause_label(event) == Some(causes::RULING_OUT_OF_VIEW) =>
                {
                    *log.absent.entry(k).or_default() += 1;
                }
                Step::RulingUnseen { k } => *log.unseen.entry(k).or_default() += 1,
                Step::RulingStarted { k } => {
                    log.started.insert(k);
                    log.absent.remove(&k);
                    log.waiting = None;
                }
                Step::RulingRefused { k } => {
                    log.absent.remove(&k);
                    log.ended.remove(&k);
                }
                Step::RulingEnded { k } => {
                    log.ended.insert(k);
                }
                Step::RulingSecretWaiting { k } => {
                    log.waiting = Some(k);
                    log.waiting_ms = Some(event.ms);
                    log.queued = None;
                }
                Step::RulingSecretCommenting { above } => {
                    if let Some(k) = log.waiting {
                        log.commenting = Some((k, above));
                    }
                }
                Step::RulingSecretPosted { k } => {
                    log.posted.insert(k);
                }
                Step::RulingSecretHeld { .. } => log.waiting = None,
                Step::RulingLogin { k, login } => {
                    if let Some(ask) = log.asks.iter_mut().rev().find(|ask| ask.k == k) {
                        ask.login = Some(login);
                    }
                }
                Step::RulingBase { k, base } => {
                    if let Some(ask) = log.asks.iter_mut().rev().find(|ask| ask.k == k) {
                        ask.base = Some(base);
                    }
                }
                Step::TurnRead { .. } => {
                    log.read_after_ask = true;
                    log.queued = None;
                    log.waiting = None;
                }
                Step::ReviewSaved { ids, head, .. } => {
                    log.review = Some(Review { ids, head });
                }
                Step::GateSending { attempt, ordinal } => log.sending = Some((attempt, ordinal)),
                Step::GateFailing { attempt, kind } if kind == "review" => {
                    log.review_failing.insert(attempt);
                }
                _ => {}
            }
        }
        log
    }

    fn owned(&self) -> Option<&Ask> {
        self.asks.last().filter(|_| !self.read_after_ask)
    }

    fn next_k(&self) -> u32 {
        self.asks.iter().map(|ask| ask.k).max().unwrap_or(0) + 1
    }

    fn token_wait_since(&self) -> Option<u64> {
        let k = self.waiting?;
        if self.asks.iter().any(|ask| ask.k == k) {
            return None;
        }
        self.waiting_ms
    }

    fn token_wait_listed(&self, now_ms: u64) -> bool {
        self.token_wait_since()
            .is_some_and(|since| now_ms.saturating_sub(since) >= TOKEN_WAIT_LISTED_AFTER_MS)
    }

    fn found_for(&self, ask: &Ask) -> Option<(&Ask, &Saved)> {
        let found = self.asks.iter().rev().find(|found| found.k + 1 == ask.k)?;
        if !found.is_found()
            || found.turn != ask.turn
            || !found.head.eq_ignore_ascii_case(&ask.head)
        {
            return None;
        }
        Some((found, self.saved.get(&found.k)?))
    }

    fn whole(&self, ask: &Ask, comment: Option<&str>, rulings: &[arbiter::Ruling]) -> Whole {
        match self.found_for(ask) {
            Some((found, (found_comment, found_rulings))) => Whole {
                ids: found.ids.iter().chain(&ask.ids).cloned().collect(),
                comment: match (found_comment.as_deref(), comment) {
                    (Some(found), Some(fresh)) => Some(format!("{found} and {fresh}")),
                    (found, fresh) => found.or(fresh).map(str::to_owned),
                },
                rulings: found_rulings
                    .iter()
                    .map(to_ruling)
                    .chain(rulings.iter().cloned())
                    .collect(),
            },
            None => Whole {
                ids: ask.ids.clone(),
                comment: comment.map(str::to_owned),
                rulings: rulings.to_vec(),
            },
        }
    }

    fn saved_whole(&self, k: u32) -> Option<Whole> {
        let ask = self.asks.iter().rev().find(|ask| ask.k == k)?;
        let (comment, rulings) = self.saved.get(&k)?;
        let rulings: Vec<arbiter::Ruling> = rulings.iter().map(to_ruling).collect();
        Some(self.whole(ask, comment.as_deref(), &rulings))
    }

    fn joined_later(&self, k: u32) -> bool {
        self.asks
            .iter()
            .any(|ask| self.found_for(ask).is_some_and(|(found, _)| found.k == k))
    }

    fn part_of_a_turn(&self, k: u32) -> bool {
        self.part.contains(&k) || self.joined_later(k)
    }

    fn unsaved_arbiter_ask(&self) -> Option<&Ask> {
        self.owned()
            .filter(|ask| !ask.is_found() && !self.saved.contains_key(&ask.k))
    }

    fn rulings(&self) -> Vec<arbiter::Ruling> {
        self.saved
            .values()
            .flat_map(|(_, rulings)| rulings.iter().map(to_ruling))
            .collect()
    }
}

fn to_ruling(ruling: &StepRuling) -> arbiter::Ruling {
    arbiter::Ruling {
        id: ruling.id.clone(),
        verdict: match ruling.ruling {
            Ruled::Stands => Verdict::Stands,
            Ruled::Wrong => Verdict::Wrong,
            Ruled::Unsure => Verdict::Unsure,
        },
        reason: ruling.reason.clone(),
    }
}

fn to_step(ruling: &arbiter::Ruling) -> StepRuling {
    StepRuling {
        id: ruling.id.clone(),
        ruling: match ruling.verdict {
            Verdict::Stands => Ruled::Stands,
            Verdict::Wrong => Ruled::Wrong,
            Verdict::Unsure => Ruled::Unsure,
        },
        reason: ruling.reason.clone(),
    }
}

fn ruled_text(rulings: &[arbiter::Ruling]) -> String {
    rulings
        .iter()
        .map(|ruling| format!("{} {}: {}", ruling.id, ruling.verdict.word(), ruling.reason))
        .collect::<Vec<_>>()
        .join("\n")
}

fn work_of(target: Target, transcript: Option<String>) -> Option<DirectorWork> {
    let Target::Machine(machine) = target else {
        return None;
    };
    transcript.map(|transcript| DirectorWork {
        machine,
        transcript,
        turn: None,
    })
}

pub fn owns(events: &[RunEvent]) -> bool {
    Log::read(events).owned().is_some()
}

pub fn waits_on_the_council(events: &[RunEvent]) -> bool {
    let log = Log::read(events);
    !read_progress(events).finished
        && log
            .owned()
            .and_then(|ask| log.saved.get(&ask.k))
            .is_some_and(|(_, rulings)| {
                rulings
                    .iter()
                    .any(|ruling| to_ruling(ruling).verdict == Verdict::Unsure)
            })
}

pub fn queued(
    events: &[RunEvent],
    gated: Option<(u32, QueuedKind, u64)>,
) -> Option<(u32, QueuedKind, u64)> {
    let log = Log::read(events);
    if let Some((attempt, ms)) = log.queued {
        return Some((attempt, QueuedKind::Review, ms));
    }
    match (gated, log.last_queued) {
        (Some((attempt, QueuedKind::Review, ms)), Some(last)) if last == (attempt, ms) => None,
        _ => gated,
    }
}

pub fn holds_slot(events: &[RunEvent]) -> bool {
    Log::read(events).unsaved_arbiter_ask().is_some()
}

fn step_of(event: &RunEvent) -> Option<Step> {
    step_text(event).map(|text| Step::parse(&text))
}

pub(super) struct Card {
    pub(super) k: u32,
    pub(super) machine: Option<String>,
    pub(super) ids: Vec<String>,
    pub(super) login: Option<String>,
    pub(super) rulings: Option<Vec<StepRuling>>,
    pub(super) comment: Option<String>,
}

pub(super) fn card(events: &[RunEvent]) -> Option<Card> {
    let log = Log::read(events);
    let ask = log.asks.last()?;
    let (found_ids, found_rulings, found_comment) = match log.found_for(ask) {
        Some((found, (comment, rulings))) => {
            (found.ids.as_slice(), rulings.as_slice(), comment.as_ref())
        }
        None => (&[][..], &[][..], None),
    };
    let saved = log.saved.get(&ask.k);
    Some(Card {
        k: ask.k,
        machine: ask.from.machine().map(str::to_owned),
        ids: found_ids.iter().chain(&ask.ids).cloned().collect(),
        login: ask.login.clone(),
        rulings: saved.map(|(_, rulings)| found_rulings.iter().chain(rulings).cloned().collect()),
        comment: saved
            .and_then(|(comment, _)| comment.as_ref().or(found_comment))
            .cloned(),
    })
}

pub(super) fn saved_of(events: &[RunEvent], at: usize) -> Option<(u32, bool)> {
    let Step::RulingSaved { k, .. } = step_of(events.get(at)?)? else {
        return None;
    };
    if Log::read(events).part_of_a_turn(k) {
        return None;
    }
    let whole = Log::read(&events[..=at]).saved_whole(k)?;
    Some((
        k,
        matches!(arbiter::end(&whole.rulings), arbiter::End::SendBack),
    ))
}

pub(super) fn ruled_wrong(events: &[RunEvent], k: u32) -> bool {
    let log = Log::read(events);
    if log.part_of_a_turn(k) {
        return false;
    }
    log.saved_whole(k).is_some_and(|whole| {
        !whole.rulings.is_empty()
            && whole
                .rulings
                .iter()
                .all(|ruling| ruling.verdict == Verdict::Wrong)
    })
}

pub(super) fn ruled_message(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    k: u32,
) -> Result<Option<messages::Message>, RunError> {
    let log = Log::read(events);
    let (Some(ask), Some(whole)) = (
        log.asks.iter().rev().find(|ask| ask.k == k),
        log.saved_whole(k),
    ) else {
        return Ok(None);
    };
    let findings = disputed_findings(ctx, run, &whole.ids)?;
    Ok(Some(messages::arbiter_ruled(
        &ask.head,
        whole.comment.as_deref().unwrap_or_default(),
        &findings,
        &whole.rulings,
        BODY_PATH,
    )))
}

fn disputed_findings(
    ctx: &RunContext<'_>,
    run: &RunId,
    ids: &[String],
) -> Result<Vec<String>, RunError> {
    Ok(ctx
        .saved_review_findings(run)?
        .into_iter()
        .filter(|line| {
            arbiter::Finding::parse(line).is_some_and(|finding| ids.contains(&finding.id))
        })
        .collect())
}

pub fn end_on_stop(ctx: &RunContext<'_>, run: &RunId) -> Result<(), RunError> {
    let events = ctx.ledger.read(run)?;
    let log = Log::read(&events);
    let Some(ask) = log.unsaved_arbiter_ask() else {
        return Ok(());
    };
    if let Some(workspace) = ctx
        .view
        .workspace_named(ctx.project.id, &gate::arbiter_name(run, ask.k))
    {
        ctx.end_sessions(workspace.body.id)?;
    }
    Ok(())
}

pub fn dispute(
    ctx: &RunContext<'_>,
    events: &[RunEvent],
    turn: u64,
    message: &str,
) -> Result<Dispute, RunError> {
    if !ctx.config.review_gate || ctx.config.review == crate::factory::config::Review::Council {
        return Ok(Dispute::None);
    }
    let log = Log::read(events);
    if let Some(why) = ended(ctx) {
        return Ok(if log.waiting.is_some() {
            Dispute::Ended(why)
        } else {
            Dispute::None
        });
    }
    let answers_review = log.sending.is_some_and(|(attempt, ordinal)| {
        u64::from(ordinal) < turn && log.review_failing.contains(&attempt)
    });
    if !answers_review {
        return Ok(Dispute::None);
    }
    let Some(review) = log.review.as_ref().filter(|review| !review.ids.is_empty()) else {
        return Ok(Dispute::None);
    };
    let ruled = log.rulings();
    let ruled_ids: Vec<String> = ruled.iter().map(|ruling| ruling.id.clone()).collect();
    let again = arbiter::disputed(message, &ruled_ids);
    if !again.is_empty() {
        let earlier: Vec<arbiter::Ruling> = ruled
            .into_iter()
            .filter(|ruling| again.contains(&ruling.id))
            .collect();
        return Ok(Dispute::RuledAgain(earlier));
    }
    let disputed = arbiter::disputed(message, &review.ids);
    if disputed.is_empty() {
        return Ok(Dispute::None);
    }
    let failed = log.asks.iter().any(|ask| {
        !ask.is_found()
            && !log.saved.contains_key(&ask.k)
            && ask.ids.iter().any(|id| disputed.contains(id))
    });
    if failed {
        return Ok(Dispute::None);
    }
    if let Some(why) = refusal(ctx) {
        return Ok(Dispute::Refused(why));
    }
    Ok(Dispute::Ask(disputed))
}

fn ended(ctx: &RunContext<'_>) -> Option<&'static str> {
    let director = &ctx.settings.director;
    if director.paused {
        Some(PAUSED)
    } else if director.disputed_finding != DisputedFindingMode::Rule {
        Some(TURNED_OFF)
    } else {
        None
    }
}

pub(super) fn unforgeable(
    ctx: &RunContext<'_>,
    run: &RunId,
    login: &str,
) -> Result<bool, RunError> {
    if ctx.project.identity().is_own_login(login) {
        return Ok(false);
    }
    let built_as = read_progress(&ctx.ledger.read(run)?).github_user;
    Ok(!built_as.is_some_and(|built_as| built_as.eq_ignore_ascii_case(login)))
}

pub(super) fn refusal(ctx: &RunContext<'_>) -> Option<String> {
    super::directing::refusal(
        &ctx.settings.project.director,
        &ctx.project.identity().logins,
        &ctx.config.instructors,
    )
}

pub fn refused_stop(reason: &str, why: &str, session_text: Option<&str>) -> Stop {
    Stop {
        reason: format!("{reason}; no ruling was asked: {why}"),
        session_text: session_text.and_then(prepared),
        ..Stop::default()
    }
}

pub fn ended_stop(reason: &str, why: &str, session_text: Option<&str>) -> Stop {
    Stop {
        reason: format!("{reason}; {why}"),
        session_text: session_text.and_then(prepared),
        ..Stop::default()
    }
}

pub fn ruled_again_stop(rulings: &[arbiter::Ruling], session_text: Option<&str>) -> Stop {
    let text = match session_text {
        Some(said) => format!("{said}\n\n{}", arbiter::ruled_again_text(rulings)),
        None => arbiter::ruled_again_text(rulings),
    };
    Stop {
        reason: RULED_AGAIN_REASON.into(),
        session_text: prepared(&text),
        ..Stop::default()
    }
}

pub fn advance(
    ctx: &RunContext<'_>,
    run: &RunId,
    shared: &SharedSettings,
    slots: &mut Slots,
    room: &dyn placing::GateRoom,
    ruling: &Ruling,
) -> Result<GateStep, RunError> {
    let events = ctx.ledger.read(run)?;
    let seen = read_progress(&events);
    if seen.finished {
        return Ok(GateStep::NotReady);
    }
    let Some(thread) = seen.thread_id.clone() else {
        return Ok(GateStep::NotReady);
    };
    let Some(last) = seen.last_pr.clone() else {
        return Ok(GateStep::NotReady);
    };
    let session = session_id(&thread)?;
    let log = Log::read(&events);
    let owned = log.owned().cloned();
    let turn = match (&owned, ruling) {
        (Some(ask), _) => ask.turn.ok_or_else(|| {
            RunError::Invalid("the turn the ruling was asked for is not on record".into())
        })?,
        (None, Ruling::Ask(asked)) => asked.turn,
        (None, Ruling::InFlight) => return Ok(GateStep::NotReady),
    };
    let arbiter = Arbiter {
        ctx,
        run,
        session,
        turn,
        pr: last.pr,
        url: last.url,
        shared,
    };
    match (owned, ruling) {
        (Some(ask), _) if ask.is_found() => {
            arbiter.found_owned(&seen, &log, shared, slots, room, &ask)
        }
        (Some(ask), _) => arbiter.owned(&seen, &log, shared, &ask),
        (None, Ruling::Ask(asked)) => arbiter.ask(&seen, &log, shared, slots, room, &asked.ids),
        (None, Ruling::InFlight) => Ok(GateStep::NotReady),
    }
}

struct Arbiter<'c, 'a> {
    ctx: &'c RunContext<'a>,
    run: &'c RunId,
    session: SessionId,
    turn: u64,
    pr: u64,
    url: String,
    shared: &'c SharedSettings,
}

impl Arbiter<'_, '_> {
    fn cause(&self, reason: &str) -> Cause {
        Cause::new(CauseStep::Gate, reason)
    }

    fn write(&self, step: &Step, reason: &str) -> Result<(), RunError> {
        self.ctx.write_step(self.run, step, &self.cause(reason))
    }

    fn findings(&self, ids: &[String]) -> Result<Vec<String>, RunError> {
        disputed_findings(self.ctx, self.run, ids)
    }

    fn queue(
        &self,
        log: &Log,
        room: &dyn placing::GateRoom,
        has_room: bool,
        floor: Floor,
    ) -> Result<placing::InLine, RunError> {
        let attempt = log.sending.map_or(0, |(attempt, _)| attempt);
        let since = log.queued.map(|(_, ms)| ms);
        let line = room.wait(placing::GateWait {
            run: self.run,
            attempt,
            need: placing::Need::Arbiter,
            room: has_room,
            login: &self.ctx.project.fleet_login,
            since,
            now: self.ctx.ledger.now_ms(),
            provider: Provider::Claude,
            floor,
        });
        let events = self.ctx.ledger.read(self.run)?;
        if since.is_none() || read_progress(&events).clock_runs() {
            self.ctx.write_step(
                self.run,
                &Step::GateQueued {
                    attempt,
                    kind: QueuedKind::Review,
                    ms: line.since,
                },
                &self
                    .cause("gate-queued")
                    .label(causes::RULING_QUEUED)
                    .attempt(attempt),
            )?;
        }
        Ok(line)
    }

    fn message(&self) -> Result<String, RunError> {
        Ok(self.ctx.worker()?.turn(self.session, self.turn)?.message)
    }

    fn said(&self) -> Result<Option<String>, RunError> {
        let message = self.message()?;
        Ok(match result_line::read(Some(&message), self.ctx.repo()) {
            SessionResult::Stuck { session_text, .. } => session_text,
            _ => Some(message),
        })
    }

    fn posts_as(&self) -> Result<Option<String>, RunError> {
        let director = &self.ctx.settings.project.director;
        if !director.is_empty() {
            return Ok(Some(director.clone()));
        }
        match self.ctx.tracker()?.arbiter_poster() {
            Ok(poster) => Ok(Some(poster.login)),
            Err(NoPoster::Never(_) | NoPoster::Missing(_)) => Ok(None),
            Err(NoPoster::Later(error)) => Err(RunError::Tracker(error)),
        }
    }

    fn settles_reader(&self, shared: &SharedSettings) -> Reach {
        if !self.ctx.settings.project.director.is_empty() {
            return Reach::Ready;
        }
        placing::settles_reader(
            self.ctx.view,
            shared,
            placing::For::project(&self.ctx.project.fleet_login, shared, self.ctx.project.id),
            placing::Need::of_review(self.ctx.config.review),
        )
    }

    fn may_resend(
        &self,
        log: &Log,
        shared: &SharedSettings,
        ask: &Ask,
        target: Target,
    ) -> Result<Option<GateStep>, RunError> {
        if let Some(why) = refusal(self.ctx) {
            return self.withheld(log, ask, &why).map(Some);
        }
        let too_old = self
            .ctx
            .view
            .protocol(target)
            .is_some_and(|speaks| speaks < RULING_UNNAMED_SINCE);
        if too_old
            && let Some(login) = self.posts_as()?
            && !self.unforgeable(&login)?
        {
            return self.withheld(log, ask, UNNAMED_RULER_OLD).map(Some);
        }
        match self.settles_reader(shared) {
            Reach::Ready => Ok(None),
            Reach::Away => Ok(Some(GateStep::Running)),
            Reach::None => self.withheld(log, ask, NO_SETTLES_READER).map(Some),
        }
    }

    fn unforgeable(&self, login: &str) -> Result<bool, RunError> {
        unforgeable(self.ctx, self.run, login)
    }

    fn workspace(&self, k: u32) -> Option<foundry_proto::ids::WorkspaceId> {
        self.ctx
            .view
            .workspace_named(self.ctx.project.id, &gate::arbiter_name(self.run, k))
            .map(|record| record.body.id)
    }

    fn stuck(&self, code: StuckCode, stop: Stop) -> Result<GateStep, RunError> {
        self.stuck_telling(code, stop, None)
    }

    fn stuck_telling(
        &self,
        code: StuckCode,
        stop: Stop,
        tell: Option<&dyn Fn() -> Result<(), RunError>>,
    ) -> Result<GateStep, RunError> {
        let seen = self.ctx.seen(self.run)?;
        let mut at = progress_from(self.run, CauseStep::Gate, &seen, State::Building);
        let reason = recorded_reason(&stop);
        Ok(stuck_step(
            go_stuck(self.ctx, self.run.issue(), &mut at, code, stop, tell)?,
            GateStep::Stuck { reason },
            GateStep::Abandoned,
            GateStep::Ended,
        ))
    }

    fn stop_saying(&self, reason: String) -> Result<Stop, RunError> {
        let said = self.said()?;
        Ok(Stop {
            reason,
            session_text: said.as_deref().and_then(prepared),
            ..Stop::default()
        })
    }

    fn could_not_rule(
        &self,
        failure: &Failure,
        posted: Option<&Posted>,
    ) -> Result<GateStep, RunError> {
        let stop = self.stop_saying(arbiter::could_not_rule_text(failure, posted))?;
        self.stuck(arbiter::Stuck::CouldNotRule.into(), stop)
    }

    fn asked_could_not_rule(
        &self,
        log: &Log,
        k: u32,
        stopping: Option<&str>,
        failure: &Failure,
        posted: Option<&Posted>,
        work: Option<DirectorWork>,
    ) -> Result<GateStep, RunError> {
        let text = arbiter::could_not_rule_text(failure, posted);
        let stop = self.stop_saying(text.clone())?;
        let tell = || self.tell_ended(log, k, None, &text, work.clone());
        self.stuck_telling(
            arbiter::Stuck::CouldNotRule.into(),
            stop,
            stopping.is_none().then_some(&tell),
        )
    }

    fn ask(
        &self,
        seen: &Seen,
        log: &Log,
        shared: &SharedSettings,
        slots: &mut Slots,
        room: &dyn placing::GateRoom,
        ids: &[String],
    ) -> Result<GateStep, RunError> {
        if ids.is_empty() {
            return Ok(GateStep::NotReady);
        }
        let findings = self.findings(ids)?;
        if findings.is_empty() {
            return self.not_on_record();
        }
        let tracker = self.ctx.tracker()?;
        let Some(pull) = tracker.pull_request(self.ctx.repo(), self.pr)? else {
            return Err(RunError::Invalid("the run's pull request is gone".into()));
        };
        if let Some(why) = refusal(self.ctx) {
            return self.refused(&why);
        }
        let reusing = log.owned().filter(|ask| {
            ask.is_found()
                && ask.head.eq_ignore_ascii_case(&pull.head_sha)
                && log.saved.contains_key(&ask.k)
        });
        let first_on_head = !log.asks.iter().any(|ask| {
            ask.head.eq_ignore_ascii_case(&pull.head_sha)
                && (!ask.is_found() || log.saved.contains_key(&ask.k))
        });
        let earlier = match reusing {
            Some(found) => log.saved.get(&found.k).map(|(comment, rulings)| {
                (
                    comment.clone().unwrap_or_default(),
                    rulings.iter().map(to_ruling).collect(),
                )
            }),
            None if first_on_head && self.run.attempt() > 1 => self.earlier(&pull.head_sha, ids)?,
            None => None,
        };
        let asked: Vec<String> = ids
            .iter()
            .filter(|id| {
                !earlier
                    .as_ref()
                    .is_some_and(|(_, rulings)| rulings.iter().any(|ruling| &ruling.id == *id))
            })
            .cloned()
            .collect();
        if let Some((comment, rulings)) = &earlier
            && asked.is_empty()
        {
            let found = match reusing {
                Some(found) => found.clone(),
                None => self.found(log, &pull.head_sha, comment, rulings, false)?,
            };
            return self.ends(log, &found, Some(comment), rulings);
        }
        let findings = match earlier {
            Some(_) => self.findings(&asked)?,
            None => findings,
        };
        if findings.is_empty() {
            return self.not_on_record();
        }
        match self.settles_reader(shared) {
            Reach::Ready => {}
            Reach::Away => {
                return Ok(GateStep::Waiting {
                    reason: SETTLES_READER_AWAY.into(),
                });
            }
            Reach::None => return self.refused(NO_SETTLES_READER),
        }
        let poster = match self.poster(None, log.waiting, log.next_k(), GateStep::NotReady)? {
            Ok(poster) => poster,
            Err(GateStep::NotReady) => {
                self.tell_waiting(log)?;
                return Ok(GateStep::NotReady);
            }
            Err(step) => return Ok(step),
        };
        if slots.gates_free == 0 {
            self.queue(log, room, false, Floor::Any)?;
            return Ok(GateStep::Queued);
        }
        let k = log.next_k() + u32::from(earlier.is_some() && reusing.is_none());
        let named = self.unforgeable(&poster.login)?;
        let who = placing::For::project(&self.ctx.project.fleet_login, shared, self.ctx.project.id);
        let floor = if named {
            Floor::Any
        } else {
            Floor::UnnamedRuling
        };
        let asked_of = who.clone().above(floor);
        let could_take = |who: placing::For<'_>| {
            let paused = placing::paused(shared);
            !placing::could_take(self.ctx.view, &paused, who, placing::Need::Arbiter).is_empty()
        };
        let target = match room.place(
            self.ctx.view,
            shared,
            asked_of.clone(),
            placing::Need::Arbiter,
            self.run,
            &gate::arbiter_name(self.run, k),
        ) {
            Ok(machine) => Target::Machine(machine),
            Err(refused) if refused.waits() => {
                let line = self.queue(log, room, true, floor)?;
                return Ok(GateStep::Waiting {
                    reason: format!(
                        "waiting for room, {} of {} in the gate queue; {}{}",
                        line.place,
                        line.of,
                        if refused.paused {
                            placing::MACHINES_PAUSED
                        } else {
                            "no machine can take the Director: "
                        },
                        refused.reasons.join("; ")
                    ),
                });
            }
            Err(_) => {
                let reach = if named {
                    Reach::Ready
                } else {
                    placing::unnamed_ruler(self.ctx.view, shared, who.clone())
                };
                return match reach {
                    Reach::Away => Ok(GateStep::Waiting {
                        reason: UNNAMED_RULER_AWAY.into(),
                    }),
                    Reach::None if could_take(who) => self.refused(NO_UNNAMED_RULER),
                    Reach::Ready | Reach::None => self.could_not_rule(&Failure::NoMachine, None),
                };
            }
        };
        let base = self.base_tip(seen)?;
        slots.gates_free -= 1;
        if let Some((comment, rulings)) = &earlier
            && reusing.is_none()
        {
            self.found(log, &pull.head_sha, comment, rulings, true)?;
        }
        self.ctx.write_step_telling(
            self.run,
            &Step::RulingRequested {
                k,
                head: pull.head_sha.clone(),
                machine: target.to_string(),
                ids: asked,
            },
            &self
                .cause("ruling-requested")
                .label(&causes::turn_label(self.turn)),
            self.happened(DirectorEventKind::RulingAsked, findings.join("\n"), None),
        )?;
        let director = &self.ctx.settings.project.director;
        let login = if director.is_empty() {
            poster.login
        } else {
            director.clone()
        };
        if director.is_empty() || is_login(&login) {
            self.write(&Step::RulingLogin { k, login }, "ruling-login")?;
        }
        self.write(
            &Step::RulingBase {
                k,
                base: base.clone(),
            },
            "ruling-base",
        )?;
        self.launch(
            seen,
            log,
            None,
            k,
            target,
            &pull.head_sha,
            Some(base),
            findings,
        )
    }

    fn earlier(
        &self,
        head: &str,
        ids: &[String],
    ) -> Result<Option<(String, Vec<arbiter::Ruling>)>, RunError> {
        let Some(login) = self.posts_as()? else {
            return Ok(None);
        };
        if !self.unforgeable(&login)? {
            return Ok(None);
        }
        let comments = self.ctx.tracker()?.pr_comments(self.ctx.repo(), self.pr)?;
        let newest = comments
            .iter()
            .filter(|comment| {
                comment
                    .author
                    .as_deref()
                    .is_some_and(|author| author.eq_ignore_ascii_case(&login))
            })
            .filter_map(|comment| {
                arbiter::read_earlier_comment(&comment.body, self.run, head, ids)
                    .map(|earlier| (comment.id, earlier))
            })
            .max_by_key(|(_, earlier)| (earlier.attempt, earlier.k));
        Ok(newest
            .filter(|(_, earlier)| !earlier.rulings.is_empty())
            .map(|(id, earlier)| {
                let rulings = earlier
                    .rulings
                    .into_iter()
                    .map(|ruling| arbiter::Ruling {
                        reason: self.ctx.hide(&ruling.reason),
                        ..ruling
                    })
                    .collect();
                (format!("{}#issuecomment-{id}", self.url), rulings)
            }))
    }

    fn found(
        &self,
        log: &Log,
        head: &str,
        comment: &str,
        rulings: &[arbiter::Ruling],
        part: bool,
    ) -> Result<Ask, RunError> {
        let found = Ask {
            k: log.next_k(),
            head: head.to_owned(),
            from: Source::Found,
            ids: rulings.iter().map(|ruling| ruling.id.clone()).collect(),
            login: None,
            base: None,
            turn: Some(self.turn),
        };
        self.ctx.write_step(
            self.run,
            &Step::RulingRequested {
                k: found.k,
                head: found.head.clone(),
                machine: FOUND.to_owned(),
                ids: found.ids.clone(),
            },
            &self
                .cause("ruling-requested")
                .label(&causes::turn_label(self.turn)),
        )?;
        let cause = self.cause("ruling-saved");
        self.ctx.write_step(
            self.run,
            &Step::RulingSaved {
                k: found.k,
                comment: Some(comment.to_owned()),
                rulings: rulings.iter().map(to_step).collect(),
            },
            &if part {
                cause.label(causes::RULING_PART)
            } else {
                cause
            },
        )?;
        Ok(found)
    }

    #[allow(clippy::too_many_arguments)]
    fn launch(
        &self,
        seen: &Seen,
        log: &Log,
        waiting: Option<u32>,
        k: u32,
        target: Target,
        head: &str,
        base: Option<String>,
        findings: Vec<String>,
    ) -> Result<GateStep, RunError> {
        let poster = match self.poster(Some(log), waiting, k, GateStep::Running)? {
            Ok(poster) => poster,
            Err(step) => return Ok(step),
        };
        let base = self.recorded_or_tip(seen, base)?;
        let request = self.ctx.project.read_only_workspace(
            self.ctx.view,
            target,
            gate::arbiter_name(self.run, k),
            head,
            self.run.to_string(),
        );
        let workspace = match self.ctx.create(target, request) {
            Ok(workspace) => workspace,
            Err(RunError::Worker(WorkerError::Unreachable(_))) => return Ok(GateStep::Running),
            Err(RunError::Worker(_)) => {
                return self.asked_could_not_rule(log, k, None, &Failure::NoMachine, None, None);
            }
            Err(error) => return Err(error),
        };
        self.start(log, k, target, workspace, head, base, findings, poster)
    }

    fn recorded_or_tip(&self, seen: &Seen, base: Option<String>) -> Result<String, RunError> {
        match base {
            Some(base) => Ok(base),
            None => self.base_tip(seen),
        }
    }

    fn base_tip(&self, seen: &Seen) -> Result<String, RunError> {
        let branch = seen.base.as_deref().unwrap_or(&self.ctx.config.base);
        Ok(self
            .ctx
            .tracker()?
            .branch_tip(self.ctx.repo(), branch)?
            .to_lowercase())
    }

    fn unseen_commits(&self, log: &Log, target: Target, head: &str) -> Option<bool> {
        let speaks = self.ctx.view.protocol(target)?;
        if speaks < RULING_UNSEEN_SINCE {
            return None;
        }
        let review = log.review.as_ref()?;
        Some(!review.head.eq_ignore_ascii_case(head))
    }

    #[allow(clippy::too_many_arguments)]
    fn start(
        &self,
        log: &Log,
        k: u32,
        target: Target,
        workspace: foundry_proto::ids::WorkspaceId,
        head: &str,
        base: String,
        findings: Vec<String>,
        poster: Poster,
    ) -> Result<GateStep, RunError> {
        let tracker = self.ctx.tracker()?;
        let issue_body = self.ctx.issue_with_instructor_comments(self.run.issue())?;
        let (title, pull_request_body) = tracker.pull_request_text(self.ctx.repo(), self.pr)?;
        let login = if self.unforgeable(&poster.login)? {
            poster.login
        } else {
            String::new()
        };
        let start = RulingStart {
            project: self.ctx.project.id,
            effort: self.ctx.settings.fleet.effort.clone(),
            token: poster.token,
            login,
            repo: self.ctx.repo().to_owned(),
            pull_request: self.pr,
            issue_body,
            title,
            pull_request_body,
            findings,
            message: self.message()?,
            base,
            head: head.to_owned(),
            run: gate::worker_run(self.run, k),
            unseen_commits: self.unseen_commits(log, target, head),
        };
        match self.ctx.worker()?.start_arbiter(workspace, start) {
            Ok(()) => {
                self.write(&Step::RulingStarted { k }, "ruling-started")?;
                Ok(GateStep::Running)
            }
            Err(WorkerError::Unreachable(_) | WorkerError::NotRouted(_)) => {
                self.unanswered(log, k, target)
            }
            Err(WorkerError::Failed(said)) if said == arbiter::RULING_STOPPED => {
                self.write(&Step::RulingRefused { k }, "ruling-refused")?;
                self.ctx.archive(workspace)?;
                Ok(GateStep::Running)
            }
            Err(error) => self.asked_could_not_rule(
                log,
                k,
                None,
                &Failure::Refused {
                    said: self.ctx.hide(&error.into_reason()),
                },
                None,
                None,
            ),
        }
    }

    fn unanswered(&self, log: &Log, k: u32, target: Target) -> Result<GateStep, RunError> {
        if self.is_gone(target) {
            return self.asked_could_not_rule(
                log,
                k,
                None,
                &Failure::MachineGone {
                    machine: target.to_string(),
                },
                None,
                None,
            );
        }
        Ok(GateStep::Running)
    }

    fn tell_waiting(&self, log: &Log) -> Result<(), RunError> {
        let k = log.next_k();
        if !log.token_wait_listed(self.ctx.ledger.now_ms())
            || log.waiting != Some(k)
            || log.posted.contains(&k)
        {
            return Ok(());
        }
        let cause = self
            .cause("ruling-secret-posted")
            .label(&causes::turn_label(self.turn));
        let intended = log
            .commenting
            .filter(|(at, _)| *at == k)
            .map(|(_, above)| above);
        let machine = self.ctx.target_name(Target::Machine(self.ctx.ledger.me()));
        let body = messages::director_token_waiting_comment(&machine);
        match intended {
            Some(above) => {
                let own = super::own_comments(self.ctx, self.run.issue())?;
                if newest_opening(own, messages::DIRECTOR_TOKEN_WAITING, above).is_none() {
                    self.ctx.post_comment(self.run.issue(), &body)?;
                }
            }
            None => super::post_once(
                self.ctx,
                self.run,
                self.run.issue(),
                |above| Step::RulingSecretCommenting { above },
                None,
                &body,
                &cause,
            )?,
        }
        self.ctx
            .write_step(self.run, &Step::RulingSecretPosted { k }, &cause)
    }

    fn poster(
        &self,
        asked: Option<&Log>,
        waiting: Option<u32>,
        k: u32,
        waits: GateStep,
    ) -> Result<Result<Poster, GateStep>, RunError> {
        match self.ctx.tracker()?.arbiter_poster() {
            Ok(poster) => {
                if waiting == Some(k) {
                    self.ctx.write_step(
                        self.run,
                        &Step::RulingSecretHeld { k },
                        &self
                            .cause("ruling-secret-held")
                            .label(&causes::turn_label(self.turn)),
                    )?;
                }
                Ok(Ok(poster))
            }
            Err(NoPoster::Missing(_)) => {
                if waiting != Some(k) {
                    self.ctx.write_step(
                        self.run,
                        &Step::RulingSecretWaiting { k },
                        &self
                            .cause("ruling-secret-waiting")
                            .label(&causes::turn_label(self.turn)),
                    )?;
                }
                Ok(Err(waits))
            }
            Err(NoPoster::Never(why)) => {
                let failure = if self.ctx.settings.project.director.is_empty() {
                    Failure::CannotPost {
                        why: self.ctx.hide(&why),
                    }
                } else {
                    Failure::TokenMissing
                };
                Ok(Err(match asked {
                    Some(log) => self.asked_could_not_rule(log, k, None, &failure, None, None)?,
                    None => self.could_not_rule(&failure, None)?,
                }))
            }
            Err(NoPoster::Later(error)) => Err(RunError::Tracker(error)),
        }
    }

    fn refused(&self, why: &str) -> Result<GateStep, RunError> {
        end_on_stop(self.ctx, self.run)?;
        let said = self.said()?;
        let stop = refused_stop(result_line::SAID_STUCK, why, said.as_deref());
        self.stuck(StuckCode::SessionStuck, stop)
    }

    fn withheld(&self, log: &Log, ask: &Ask, why: &str) -> Result<GateStep, RunError> {
        end_on_stop(self.ctx, self.run)?;
        self.searched_or_stuck(
            log,
            ask,
            &format!("the ruling asked earlier was not sent again: {why}"),
            false,
        )
    }

    fn searched_or_stuck(
        &self,
        log: &Log,
        ask: &Ask,
        why: &str,
        told: bool,
    ) -> Result<GateStep, RunError> {
        let (logins, found) = self.marked(ask)?;
        if let Some((id, rulings)) = found {
            let url = format!("{}#issuecomment-{id}", self.url);
            return self.save(log, ask, Some(url), rulings, None);
        }
        let posted = arbiter::posted_text(&Posted {
            logins,
            pull_request: self.url.clone(),
        });
        let stop = self.stop_saying(format!("{}; {why}. {posted}", result_line::SAID_STUCK))?;
        let tell = || self.tell_ended(log, ask.k, None, why, None);
        self.stuck_telling(StuckCode::SessionStuck, stop, (!told).then_some(&tell))
    }

    fn not_on_record(&self) -> Result<GateStep, RunError> {
        let stop = self.stop_saying(NOT_ON_RECORD.into())?;
        self.stuck(arbiter::Stuck::CouldNotRule.into(), stop)
    }

    fn asked_not_on_record(&self, log: &Log, ask: &Ask) -> Result<GateStep, RunError> {
        let stop = self.stop_saying(NOT_ON_RECORD.into())?;
        let tell = || self.tell_ended(log, ask.k, None, NOT_ON_RECORD, None);
        self.stuck_telling(arbiter::Stuck::CouldNotRule.into(), stop, Some(&tell))
    }

    fn found_owned(
        &self,
        seen: &Seen,
        log: &Log,
        shared: &SharedSettings,
        slots: &mut Slots,
        room: &dyn placing::GateRoom,
        found: &Ask,
    ) -> Result<GateStep, RunError> {
        let ids = log
            .review
            .as_ref()
            .map(|review| review.ids.clone())
            .unwrap_or_default();
        let disputed = arbiter::disputed(&self.message()?, &ids);
        match log.saved.get(&found.k) {
            Some((comment, rulings)) if disputed.iter().all(|id| found.ids.contains(id)) => {
                let rulings: Vec<arbiter::Ruling> = rulings.iter().map(to_ruling).collect();
                self.ends(log, found, comment.as_deref(), &rulings)
            }
            _ => match ended(self.ctx) {
                Some(why) => {
                    let said = self.said()?;
                    let stop = ended_stop(result_line::SAID_STUCK, why, said.as_deref());
                    self.stuck(StuckCode::SessionStuck, stop)
                }
                None => self.ask(seen, log, shared, slots, room, &disputed),
            },
        }
    }

    fn owned(
        &self,
        seen: &Seen,
        log: &Log,
        shared: &SharedSettings,
        ask: &Ask,
    ) -> Result<GateStep, RunError> {
        if let Some((comment, rulings)) = log.saved.get(&ask.k) {
            let rulings: Vec<arbiter::Ruling> = rulings.iter().map(to_ruling).collect();
            return self.ends(log, ask, comment.as_deref(), &rulings);
        }
        let target: Target = ask
            .from
            .machine()
            .and_then(|machine| machine.parse().ok())
            .ok_or_else(|| RunError::Invalid("the ruling's machine is not on record".into()))?;
        if let Some(why) = ended(self.ctx) {
            return self.stopping(log, ask, target, why);
        }
        let Some(workspace) = self.workspace(ask.k) else {
            if let Some(step) = self.may_resend(log, shared, ask, target)? {
                return Ok(step);
            }
            let findings = self.findings(&ask.ids)?;
            if findings.is_empty() {
                return self.asked_not_on_record(log, ask);
            }
            return self.launch(
                seen,
                log,
                log.waiting,
                ask.k,
                target,
                &ask.head,
                ask.base.clone(),
                findings,
            );
        };
        let resends = self
            .ctx
            .view
            .protocol(target)
            .is_some_and(|since| since >= RULING_RESEND_SINCE);
        if resends && !log.started.contains(&ask.k) {
            if let Some(step) = self.may_resend(log, shared, ask, target)? {
                return Ok(step);
            }
            let findings = self.findings(&ask.ids)?;
            if findings.is_empty() {
                return self.asked_not_on_record(log, ask);
            }
            let poster = match self.poster(Some(log), log.waiting, ask.k, GateStep::Running)? {
                Ok(poster) => poster,
                Err(step) => return Ok(step),
            };
            let base = self.recorded_or_tip(seen, ask.base.clone())?;
            return self.start(
                log, ask.k, target, workspace, &ask.head, base, findings, poster,
            );
        }
        self.read(log, ask, target, workspace, None)
    }

    fn stopping(
        &self,
        log: &Log,
        ask: &Ask,
        target: Target,
        why: &str,
    ) -> Result<GateStep, RunError> {
        let Some(workspace) = self.workspace(ask.k) else {
            return self.absent(log, ask, target, why);
        };
        let speaks = self
            .ctx
            .view
            .protocol(target)
            .is_some_and(|since| since >= RULING_STOP_SINCE);
        let asked = if speaks {
            match self.ctx.worker()?.stop_arbiter(workspace) {
                Ok(stop) => Some(stop),
                Err(WorkerError::Unreachable(_)) => return self.gone(log, ask, target, why),
                Err(_) => None,
            }
        } else {
            None
        };
        let answer = asked.map(|stop| match stop {
            RulingStop::BeforePost => RulingEnd::BeforePost,
            RulingStop::Posting => RulingEnd::Posting,
            RulingStop::Finished => RulingEnd::Finished,
            RulingStop::Unknown => RulingEnd::Unknown,
        });
        let stop = match asked {
            Some(stop) => stop,
            None => match self.ctx.end_sessions(workspace) {
                Err(RunError::Worker(WorkerError::Unreachable(_))) => {
                    return self.gone(log, ask, target, why);
                }
                Ok(()) | Err(RunError::Worker(_)) => RulingStop::Posting,
                Err(error) => return Err(error),
            },
        };
        self.tell_ended(log, ask.k, answer, why, None)?;
        if stop == RulingStop::BeforePost {
            return self.unposted(log, ask, why, true);
        }
        self.read(log, ask, target, workspace, Some(why))
    }

    fn absent(
        &self,
        log: &Log,
        ask: &Ask,
        target: Target,
        why: &str,
    ) -> Result<GateStep, RunError> {
        if self.ctx.view.unreachable_for(target) > Duration::ZERO {
            return self.gone(log, ask, target, why);
        }
        self.ctx.write_step(
            self.run,
            &Step::RulingUnseen { k: ask.k },
            &self
                .cause("ruling-unseen")
                .label(causes::RULING_OUT_OF_VIEW),
        )?;
        let absent = log.absent.get(&ask.k).copied().unwrap_or(0) + 1;
        if absent < UNSEEN_PASSES {
            return Ok(GateStep::Running);
        }
        self.unposted(log, ask, why, false)
    }

    fn is_gone(&self, target: Target) -> bool {
        gate::is_gone(self.ctx.view.unreachable_for(target))
    }

    fn gone(&self, log: &Log, ask: &Ask, target: Target, why: &str) -> Result<GateStep, RunError> {
        if self.is_gone(target) {
            return self.unposted(log, ask, why, false);
        }
        Ok(GateStep::Running)
    }

    fn tell_ended(
        &self,
        log: &Log,
        k: u32,
        answer: Option<RulingEnd>,
        why: &str,
        work: Option<DirectorWork>,
    ) -> Result<(), RunError> {
        if log.ended.contains(&k) {
            return Ok(());
        }
        self.ctx.write_step_telling(
            self.run,
            &Step::RulingEnded { k },
            &self.cause("ruling-ended"),
            self.happened(DirectorEventKind::RulingEnded { answer }, why.into(), work),
        )
    }

    fn happened(
        &self,
        event: DirectorEventKind,
        text: String,
        work: Option<DirectorWork>,
    ) -> Happened {
        Happened {
            project: Some(self.ctx.project.id),
            issue: Some(self.run.issue()),
            run: Some(self.run.clone()),
            event,
            text,
            work,
            actions: Vec::new(),
        }
    }

    fn unposted(&self, log: &Log, ask: &Ask, why: &str, told: bool) -> Result<GateStep, RunError> {
        let moved = self
            .ctx
            .tracker()?
            .pull_request(self.ctx.repo(), self.pr)?
            .is_some_and(|pull| !pull.head_sha.eq_ignore_ascii_case(&ask.head));
        if moved {
            let stop = self.stop_saying(arbiter::could_not_rule_text(&Failure::HeadMoved, None))?;
            let tell = || self.tell_ended(log, ask.k, None, why, None);
            return self.stuck_telling(
                arbiter::Stuck::CouldNotRule.into(),
                stop,
                (!told).then_some(&tell),
            );
        }
        self.searched_or_stuck(log, ask, why, told)
    }

    fn read(
        &self,
        log: &Log,
        ask: &Ask,
        target: Target,
        workspace: foundry_proto::ids::WorkspaceId,
        stopping: Option<&str>,
    ) -> Result<GateStep, RunError> {
        let read = match self.ctx.worker()?.arbiter_state(workspace, &ask.head) {
            Ok(read) => read,
            Err(WorkerError::Unreachable(_)) => {
                return match stopping {
                    Some(why) if self.is_gone(target) => self.unposted(log, ask, why, true),
                    Some(_) => Ok(GateStep::Running),
                    None => self.unanswered(log, ask.k, target),
                };
            }
            Err(_) => return self.unseen(log, ask, stopping),
        };
        if read.state == RulingState::Unknown {
            return self.unseen(log, ask, stopping);
        }
        let work = work_of(target, read.transcript.clone());
        let tracker = self.ctx.tracker()?;
        let moved = tracker
            .pull_request(self.ctx.repo(), self.pr)?
            .is_some_and(|pull| !pull.head_sha.eq_ignore_ascii_case(&ask.head));
        if moved {
            self.ctx.end_sessions(workspace)?;
            return self.asked_could_not_rule(
                log,
                ask.k,
                stopping,
                &Failure::HeadMoved,
                None,
                work,
            );
        }
        if receipt::read_only_job_wrote(&ask.head, &read.head, &read.status) {
            self.ctx.end_sessions(workspace)?;
            return self.asked_could_not_rule(
                log,
                ask.k,
                stopping,
                &Failure::WorkspaceWritten,
                None,
                work,
            );
        }
        match (read.state, stopping) {
            (RulingState::Running | RulingState::Unknown, _) => Ok(GateStep::Running),
            (RulingState::Done, _) => self.done(
                log,
                ask,
                read.result.as_deref().unwrap_or_default(),
                stopping,
                work,
            ),
            (RulingState::Lost, Some(why)) => self.unposted(log, ask, why, true),
            (RulingState::Lost, None) => self.lost(log, ask, work),
        }
    }

    fn unseen(&self, log: &Log, ask: &Ask, stopping: Option<&str>) -> Result<GateStep, RunError> {
        self.write(&Step::RulingUnseen { k: ask.k }, "ruling-unseen")?;
        let unseen = log.unseen.get(&ask.k).copied().unwrap_or(0) + 1;
        if unseen < UNSEEN_PASSES {
            return Ok(GateStep::Running);
        }
        self.asked_could_not_rule(log, ask.k, stopping, &Failure::StateUnreadable, None, None)
    }

    fn done(
        &self,
        log: &Log,
        ask: &Ask,
        result: &str,
        stopping: Option<&str>,
        work: Option<DirectorWork>,
    ) -> Result<GateStep, RunError> {
        let mut rulings = Vec::new();
        let mut questions = Vec::new();
        let mut comment = None;
        for line in result.lines().map(str::trim) {
            if let Some(code) = line.strip_prefix("failed ") {
                let failure = failure(code.trim());
                return match stopping {
                    Some(why) if failure == Failure::CommentRefused => {
                        self.unposted(log, ask, why, true)
                    }
                    _ => self.asked_could_not_rule(log, ask.k, stopping, &failure, None, work),
                };
            }
            if let Some(url) = line.strip_prefix("comment ") {
                comment = Some(url.trim().to_owned());
            }
            if let Some(ruling) = line
                .strip_prefix("ruling ")
                .and_then(|rest| self.ruling(rest))
            {
                rulings.push(ruling);
            }
            if let Some(question) = line
                .strip_prefix("question ")
                .and_then(|rest| self.question(rest))
            {
                questions.push(question);
            }
        }
        let unsure = rulings
            .iter()
            .any(|ruling| ruling.verdict == Verdict::Unsure);
        if rulings.is_empty() || (comment.is_none() && !unsure) {
            return match stopping {
                Some(why) => self.unposted(log, ask, why, true),
                None => {
                    self.asked_could_not_rule(log, ask.k, None, &Failure::WorkerLost, None, work)
                }
            };
        }
        let whole = log.whole(ask, comment.as_deref(), &rulings);
        let (acts, notes) = match stopping {
            Some(_) => (Vec::new(), BTreeMap::new()),
            None => self.council_asked(ask, &rulings)?,
        };
        self.ask_person(ask, &whole.rulings, questions, &notes)?;
        self.save_asking(log, ask, comment, rulings, work, acts)
    }

    fn council_asked(
        &self,
        ask: &Ask,
        rulings: &[arbiter::Ruling],
    ) -> Result<(Vec<DirectorAct>, BTreeMap<String, String>), RunError> {
        let unsure: Vec<&arbiter::Ruling> = rulings
            .iter()
            .filter(|ruling| ruling.verdict == Verdict::Unsure)
            .collect();
        if unsure.is_empty() || ended(self.ctx).is_some() {
            return Ok((Vec::new(), BTreeMap::new()));
        }
        if let Some(why) =
            ready::cannot_answer(&self.shared.council.members, self.shared, self.ctx.view)
        {
            let note = format!("The council was not asked: {why}.");
            return Ok((
                Vec::new(),
                unsure
                    .into_iter()
                    .map(|ruling| (ruling.id.clone(), note.clone()))
                    .collect(),
            ));
        }
        let ids: Vec<String> = rulings.iter().map(|ruling| ruling.id.clone()).collect();
        let said = self.ctx.hide(&self.said()?.unwrap_or_default());
        let disputed = Disputed {
            run: self.run,
            repo: self.ctx.repo(),
            url: &self.url,
            head: &ask.head,
            said: &said,
        };
        Ok((
            ruling_council::acts(&disputed, rulings, &self.findings(&ids)?),
            BTreeMap::new(),
        ))
    }

    fn council(
        &self,
        ask: &Ask,
        rulings: &[arbiter::Ruling],
        gave_up: Option<&str>,
    ) -> Result<Council, RunError> {
        let event = self.ctx.ledger.director_thread().asked_by(self.run)?;
        Ok(ruling_council::read(
            event.as_ref(),
            &ask.head,
            rulings,
            gave_up,
        ))
    }

    fn head_moved(&self, ask: &Ask) -> Result<bool, RunError> {
        Ok(self
            .ctx
            .tracker()?
            .pull_request(self.ctx.repo(), self.pr)?
            .is_some_and(|pull| !pull.head_sha.eq_ignore_ascii_case(&ask.head)))
    }

    fn post_decided(
        &self,
        ask: &Ask,
        rulings: &[arbiter::Ruling],
        ids: &[String],
    ) -> Result<Result<Option<String>, String>, RunError> {
        let owed = question::Owed {
            k: ask.k,
            head: &ask.head,
            pr: self.pr,
            url: &self.url,
            rulings,
            note: &ruling_council::decided_note(ids),
        };
        match question::post(self.ctx, self.shared, self.run, &owed, true) {
            Err(RunError::Tracker(error))
                if error.refused() || matches!(error, TrackerError::Auth { .. }) =>
            {
                Ok(Err(self.ctx.hide(&error.to_string())))
            }
            posted => posted,
        }
    }

    fn council_ends(
        &self,
        log: &Log,
        ask: &Ask,
        comment: Option<&str>,
        rulings: &[arbiter::Ruling],
        answers: Vec<Answer>,
        gave_up: Option<&str>,
    ) -> Result<GateStep, RunError> {
        let mut settled = rulings.to_vec();
        let mut ids = Vec::new();
        let mut notes = BTreeMap::new();
        for answer in answers {
            notes.insert(answer.id.clone(), self.ctx.hide(&answer.said));
            if let Some(decided) = answer.decided
                && let Some(ruling) = settled.iter_mut().find(|ruling| ruling.id == answer.id)
            {
                ruling.verdict = decided.verdict;
                ruling.reason = self.ctx.hide(&decided.reason);
                ids.push(answer.id);
            }
        }
        if gave_up.is_none() && arbiter::end(&settled) == arbiter::End::Stuck {
            return self.to_a_person(log, ask, comment, &settled, &notes);
        }
        let cannot = match gave_up {
            Some(why) => why.to_owned(),
            None if self.head_moved(ask)? => {
                return self.asked_could_not_rule(
                    log,
                    ask.k,
                    None,
                    &Failure::HeadMoved,
                    None,
                    None,
                );
            }
            None => match self.post_decided(ask, &settled, &ids)? {
                Ok(posted) => return self.save(log, ask, posted, settled, None),
                Err(why) => why,
            },
        };
        for id in &ids {
            if let Some(note) = notes.get_mut(id) {
                note.push_str(&format!(
                    "\nThe council's decision was not posted: {cannot}"
                ));
            }
        }
        self.to_a_person(log, ask, comment, rulings, &notes)
    }

    fn to_a_person(
        &self,
        log: &Log,
        ask: &Ask,
        comment: Option<&str>,
        rulings: &[arbiter::Ruling],
        notes: &BTreeMap<String, String>,
    ) -> Result<GateStep, RunError> {
        let whole = log.whole(ask, comment, rulings);
        let asks = self.ask_person(ask, &whole.rulings, Vec::new(), notes)?;
        let said = self.said()?.unwrap_or_default();
        let (reason, session_text) = if asks {
            (arbiter::asks_text(&whole.rulings), prepared(&said))
        } else {
            let rulings = arbiter::unsure_text(&whole.rulings);
            (
                UNSURE_REASON.into(),
                prepared(&format!("{said}\n\n{rulings}")),
            )
        };
        let stop = Stop {
            reason,
            session_text,
            ..Stop::default()
        };
        self.stuck(arbiter::Stuck::Unsure.into(), stop)
    }

    fn question(&self, rest: &str) -> Option<Question> {
        let mut question: Question = serde_json::from_str(rest).ok()?;
        question.text = self.ctx.hide(&question.text);
        for choice in &mut question.choices {
            choice.text = self.ctx.hide(&choice.text);
        }
        Some(question)
    }

    fn ask_person(
        &self,
        ask: &Ask,
        rulings: &[arbiter::Ruling],
        questions: Vec<Question>,
        council: &BTreeMap<String, String>,
    ) -> Result<bool, RunError> {
        let kept = match question::last(&self.ctx.ledger.read(self.run)?) {
            Some(question::Told::Asked(kept)) if kept.k == ask.k => Some(kept),
            _ => None,
        };
        let questions = match &kept {
            Some(kept) => kept.questions.clone(),
            None => questions,
        };
        let questions = decision::complete(questions, rulings);
        if questions.is_empty() {
            return Ok(false);
        }
        if kept.is_some() && council.is_empty() {
            return Ok(true);
        }
        let ids: Vec<String> = rulings.iter().map(|ruling| ruling.id.clone()).collect();
        let said = self.ctx.hide(&self.said()?.unwrap_or_default());
        let mut about = decision::about(rulings, &self.findings(&ids)?, &said);
        for about in &mut about {
            if let Some(note) = council.get(&about.id) {
                about.council.clone_from(note);
            }
        }
        let asked = decision::Asked {
            k: ask.k,
            head: ask.head.clone(),
            pr: self.pr,
            url: self.url.clone(),
            questions,
            decided: decision::decided(rulings),
            about,
            report: decision::report(&said),
        };
        if kept.as_ref() == Some(&asked) {
            return Ok(true);
        }
        let asked =
            serde_json::to_string(&asked).map_err(|error| RunError::Invalid(error.to_string()))?;
        self.write(&Step::DirectorAsked { asked }, "director-asked")?;
        Ok(true)
    }

    fn ruling(&self, rest: &str) -> Option<arbiter::Ruling> {
        let (id, rest) = rest.split_once(' ')?;
        let (word, reason) = rest.split_once(':')?;
        Some(arbiter::Ruling {
            id: id.to_owned(),
            verdict: Verdict::from_word(word.trim())?,
            reason: self.ctx.hide(reason.trim()),
        })
    }

    fn searched(&self, ask: &Ask) -> Result<Vec<String>, RunError> {
        let identity = self.ctx.project.identity();
        let own_posts = self.ctx.settings.project.director.is_empty();
        let directs = |login: &String| is_login(login) && !identity.is_own_login(login);
        let asked = ask.login.iter().cloned();
        let now = self.posts_as()?.filter(|login| own_posts || directs(login));
        let mut logins: Vec<String> = Vec::new();
        for login in asked.chain(now) {
            if !crate::secrets::lists_login(&logins, &login) {
                logins.push(login);
            }
        }
        Ok(logins)
    }

    fn marked(&self, ask: &Ask) -> Result<(Vec<String>, Option<Marked>), RunError> {
        let logins = self.searched(ask)?;
        let mut trusted: Vec<String> = Vec::new();
        for login in &logins {
            if self.unforgeable(login)? {
                trusted.push(login.clone());
            }
        }
        let comments = self.ctx.tracker()?.pr_comments(self.ctx.repo(), self.pr)?;
        let found = comments.iter().rev().find_map(|comment| {
            let by_arbiter = comment
                .author
                .as_deref()
                .is_some_and(|author| crate::secrets::lists_login(&trusted, author));
            if !by_arbiter {
                return None;
            }
            arbiter::read_comment(&comment.body, self.run, ask.k, &ask.head, &ask.ids)
                .map(|rulings| (comment.id, rulings))
        });
        Ok((logins, found))
    }

    fn lost(&self, log: &Log, ask: &Ask, work: Option<DirectorWork>) -> Result<GateStep, RunError> {
        let (logins, found) = self.marked(ask)?;
        match found {
            Some((id, rulings)) => {
                let url = format!("{}#issuecomment-{id}", self.url);
                self.save(log, ask, Some(url), rulings, work)
            }
            None => self.asked_could_not_rule(
                log,
                ask.k,
                None,
                &Failure::WorkerLost,
                Some(&Posted {
                    logins,
                    pull_request: self.url.clone(),
                }),
                work,
            ),
        }
    }

    fn save(
        &self,
        log: &Log,
        ask: &Ask,
        comment: Option<String>,
        rulings: Vec<arbiter::Ruling>,
        work: Option<DirectorWork>,
    ) -> Result<GateStep, RunError> {
        self.save_asking(log, ask, comment, rulings, work, Vec::new())
    }

    fn save_asking(
        &self,
        log: &Log,
        ask: &Ask,
        comment: Option<String>,
        rulings: Vec<arbiter::Ruling>,
        work: Option<DirectorWork>,
        actions: Vec<DirectorAct>,
    ) -> Result<GateStep, RunError> {
        self.ctx.write_step_telling(
            self.run,
            &Step::RulingSaved {
                k: ask.k,
                comment: comment.clone(),
                rulings: rulings.iter().map(to_step).collect(),
            },
            &self.cause("ruling-saved"),
            Happened {
                actions,
                ..self.happened(DirectorEventKind::RulingSaved, ruled_text(&rulings), work)
            },
        )?;
        self.ends(log, ask, comment.as_deref(), &rulings)
    }

    fn archive(&self, k: u32) -> Result<(), RunError> {
        if let Some(workspace) = self.workspace(k) {
            self.ctx.end_sessions(workspace)?;
            self.ctx.archive(workspace)?;
        }
        Ok(())
    }

    fn ends(
        &self,
        log: &Log,
        ask: &Ask,
        comment: Option<&str>,
        rulings: &[arbiter::Ruling],
    ) -> Result<GateStep, RunError> {
        let whole = log.whole(ask, comment, rulings);
        match arbiter::end(&whole.rulings) {
            arbiter::End::Stuck => {
                let gave_up = ended(self.ctx);
                match self.council(ask, rulings, gave_up)? {
                    Council::Waits => Ok(GateStep::Waiting {
                        reason: ruling_council::WAITS.into(),
                    }),
                    Council::Ended(answers) => {
                        self.council_ends(log, ask, comment, rulings, answers, gave_up)
                    }
                    Council::NotAsked => {
                        self.to_a_person(log, ask, comment, rulings, &BTreeMap::new())
                    }
                }
            }
            arbiter::End::SendBack => {
                self.archive(ask.k)?;
                let findings = self.findings(&whole.ids)?;
                let message = messages::arbiter_ruled(
                    &ask.head,
                    whole.comment.as_deref().unwrap_or_default(),
                    &findings,
                    &whole.rulings,
                    BODY_PATH,
                );
                let Some((attempt, _)) = log.sending else {
                    return Err(RunError::Invalid(
                        "the review send-back is not on record".into(),
                    ));
                };
                let step = self
                    .ctx
                    .send_ruling_back(self.run, attempt, self.turn, message)?;
                if matches!(step, GateStep::SentBack { .. }) {
                    self.write(&Step::TurnRead { n: self.turn }, "turn-read")?;
                }
                Ok(step)
            }
            arbiter::End::Gate => {
                self.archive(ask.k)?;
                self.ctx.record(
                    self.run,
                    Event::PrOpened {
                        pr: self.pr,
                        url: self.url.clone(),
                    },
                    &self.cause("pr-opened"),
                )?;
                self.write(&Step::TurnRead { n: self.turn }, "turn-read")?;
                Ok(GateStep::NotReady)
            }
        }
    }
}

type Marked = (u64, Vec<arbiter::Ruling>);

fn failure(code: &str) -> Failure {
    match JobFailure::read(code) {
        Some(JobFailure::TokenMissing) => Failure::TokenMissing,
        Some(JobFailure::TimedOut) => Failure::TimedOut,
        Some(JobFailure::CommentRefused) => Failure::CommentRefused,
        Some(JobFailure::NoLastMessage) => Failure::NoLastMessage,
        Some(JobFailure::FilesNotWritten | JobFailure::SessionNotStarted) | None => {
            Failure::WorkerLost
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod job_failures {
    use super::failure;
    use crate::factory::arbiter::Failure;

    #[test]
    fn each_code_a_machine_sends_is_told_as_its_own_failure() {
        for (code, told) in [
            ("token-missing", Failure::TokenMissing),
            ("timed-out", Failure::TimedOut),
            ("comment-refused", Failure::CommentRefused),
            ("no-last-message", Failure::NoLastMessage),
            ("files-not-written", Failure::WorkerLost),
            ("session-not-started", Failure::WorkerLost),
            ("a-newer-machines-code", Failure::WorkerLost),
        ] {
            assert_eq!(failure(code), told, "{code}");
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod director_token_missing {
    use foundry_proto::factory::{RunEvent, RunId};

    use super::{Log, TOKEN_WAIT_LISTED_AFTER_MS, token_wait_listed};
    use crate::factory::ledger::events::Event;
    use crate::factory::ledger::steps::Step;

    const HEAD: &str = "cb6b77800000000000000000000000000000000a";

    fn token_wait_since(events: &[RunEvent]) -> Option<u64> {
        Log::read(events).token_wait_since()
    }

    fn step(ms: u64, step: &Step) -> RunEvent {
        let (name, data) = Event::StepChanged {
            step: step.to_string(),
        }
        .parts();
        RunEvent {
            run: RunId::new("o/foundry", 7, 1).unwrap(),
            generation: 1,
            ts: String::new(),
            ms,
            event: name.into(),
            data,
            cause: None,
        }
    }

    fn requested(k: u32) -> Step {
        Step::RulingRequested {
            k,
            head: HEAD.into(),
            machine: "2adbf5e7-c151-48fb-a4c4-476578179f16".into(),
            ids: vec!["f1".into()],
        }
    }

    #[test]
    fn the_list_waits_thirty_minutes() {
        assert_eq!(TOKEN_WAIT_LISTED_AFTER_MS, 30 * 60 * 1000);
    }

    #[test]
    fn a_wait_is_listed_from_thirty_minutes_after_its_own_step() {
        let events = [step(10, &Step::RulingSecretWaiting { k: 1 })];
        assert!(!token_wait_listed(
            &events,
            10 + TOKEN_WAIT_LISTED_AFTER_MS - 1
        ));
        assert!(token_wait_listed(&events, 10 + TOKEN_WAIT_LISTED_AFTER_MS));
    }

    #[test]
    fn a_first_ask_waiting_for_the_token_gives_the_waits_own_time() {
        let events = [step(10, &Step::RulingSecretWaiting { k: 1 })];
        assert_eq!(token_wait_since(&events), Some(10));
    }

    #[test]
    fn the_comment_does_not_move_the_waits_time() {
        let events = [
            step(10, &Step::RulingSecretWaiting { k: 1 }),
            step(1_800_010, &Step::RulingSecretCommenting { above: 4012 }),
            step(1_800_020, &Step::RulingSecretPosted { k: 1 }),
        ];
        assert_eq!(token_wait_since(&events), Some(10));
    }

    #[test]
    fn a_wait_that_ended_gives_nothing() {
        let held = [
            step(10, &Step::RulingSecretWaiting { k: 1 }),
            step(20, &Step::RulingSecretHeld { k: 1 }),
        ];
        assert_eq!(token_wait_since(&held), None);
        let asked = [
            step(10, &Step::RulingSecretWaiting { k: 1 }),
            step(20, &Step::RulingSecretHeld { k: 1 }),
            step(30, &requested(1)),
        ];
        assert_eq!(token_wait_since(&asked), None);
    }

    #[test]
    fn a_waiting_resend_is_not_listed() {
        let events = [
            step(10, &requested(1)),
            step(20, &Step::RulingSecretWaiting { k: 1 }),
        ];
        assert_eq!(token_wait_since(&events), None);
    }

    #[test]
    fn a_wait_for_the_next_ask_after_a_ruling_gives_its_own_time() {
        let events = [
            step(10, &requested(1)),
            step(20, &Step::RulingSecretWaiting { k: 2 }),
        ];
        assert_eq!(token_wait_since(&events), Some(20));
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod refused_start {
    use foundry_proto::factory::{RunEvent, RunId};

    use super::Log;
    use crate::factory::ledger::events::{Event, causes};
    use crate::factory::ledger::steps::Step;

    fn step(ms: u64, step: &Step, label: Option<&str>) -> RunEvent {
        let (name, data) = Event::StepChanged {
            step: step.to_string(),
        }
        .parts();
        RunEvent {
            run: RunId::new("o/foundry", 7, 1).unwrap(),
            generation: 1,
            ts: String::new(),
            ms,
            event: name.into(),
            data,
            cause: label.map(|label| serde_json::json!({ "label": label })),
        }
    }

    #[test]
    fn a_start_refused_as_stopped_restarts_the_out_of_view_count_and_spends_no_state_read() {
        let events = [
            step(
                10,
                &Step::RulingUnseen { k: 1 },
                Some(causes::RULING_OUT_OF_VIEW),
            ),
            step(
                20,
                &Step::RulingUnseen { k: 1 },
                Some(causes::RULING_OUT_OF_VIEW),
            ),
            step(
                30,
                &Step::RulingUnseen { k: 2 },
                Some(causes::RULING_OUT_OF_VIEW),
            ),
            step(40, &Step::RulingRefused { k: 1 }, None),
        ];
        let log = Log::read(&events);
        assert_eq!(log.absent.get(&1), None);
        assert_eq!(log.absent.get(&2), Some(&1));
        assert!(log.unseen.is_empty());
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod director_words {
    use super::{NOT_ON_RECORD, RULED_AGAIN_REASON, UNSURE_REASON};

    #[test]
    fn the_stuck_reasons_say_the_director() {
        assert_eq!(
            NOT_ON_RECORD,
            "The Director could not rule: the disputed findings are not on record."
        );
        assert_eq!(
            UNSURE_REASON,
            "The Director could not settle every disputed finding, so nothing was settled."
        );
        assert_eq!(
            RULED_AGAIN_REASON,
            "The build session disputed a finding the Director already ruled on in this run."
        );
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod review_settles {
    use foundry_proto::factory::{RunEvent, RunId};

    use super::{arbiter_settled, owed_rulings, settled_rulings};
    use crate::factory::ledger::events::Event;
    use crate::factory::ledger::steps::{Ruled, Ruling, Step};
    use crate::workspaces::ReviewSettle;

    const COMMENT: &str = "https://github.com/rawphp/softfac/pull/12#issuecomment-2";

    fn step(ms: u64, step: Step) -> RunEvent {
        let (name, data) = Event::StepChanged {
            step: step.to_string(),
        }
        .parts();
        RunEvent {
            run: RunId::new("rawphp/softfac", 8, 1).unwrap(),
            generation: 1,
            ts: String::new(),
            ms,
            event: name.into(),
            data,
            cause: None,
        }
    }

    fn saved(ms: u64, k: u32) -> RunEvent {
        step(
            ms,
            Step::ReviewSaved {
                k,
                status: "open".into(),
                round: k.into(),
                score: "3".into(),
                head: "cb6b77800000000000000000000000000000000a".into(),
                blockers: 1,
                actions: 0,
                settled: 0,
                comment: "https://github.com/rawphp/softfac/pull/12#issuecomment-1".into(),
                ids: vec!["F1".into()],
            },
        )
    }

    fn ruled(ms: u64, k: u32, comment: Option<&str>, rulings: &[(&str, Ruled, &str)]) -> RunEvent {
        step(
            ms,
            Step::RulingSaved {
                k,
                comment: comment.map(str::to_owned),
                rulings: rulings
                    .iter()
                    .map(|(id, ruling, reason)| Ruling {
                        id: (*id).into(),
                        ruling: *ruling,
                        reason: (*reason).into(),
                    })
                    .collect(),
            },
        )
    }

    fn settle(id: &str, reason: &str) -> ReviewSettle {
        ReviewSettle {
            id: id.into(),
            reason: reason.into(),
        }
    }

    #[test]
    fn the_wrong_rulings_since_the_last_saved_round_are_the_ones_counted() {
        let events = [
            saved(1, 1),
            ruled(
                2,
                1,
                Some(COMMENT),
                &[("F1", Ruled::Wrong, "an earlier round")],
            ),
            saved(3, 2),
            ruled(
                4,
                2,
                Some(COMMENT),
                &[
                    ("F2", Ruled::Wrong, "the caller checks it"),
                    ("F3", Ruled::Stands, "it is still there"),
                ],
            ),
            ruled(5, 2, Some(COMMENT), &[("F4", Ruled::Wrong, "out of scope")]),
        ];
        let expected = vec![
            settle("F2", "the caller checks it"),
            settle("F4", "out of scope"),
        ];
        assert_eq!(settled_rulings(&events, 3), expected);
        assert_eq!(arbiter_settled(&events, 3), 2);
    }

    #[test]
    fn a_saved_result_of_the_same_round_does_not_end_the_window() {
        let events = [
            ruled(1, 1, Some(COMMENT), &[("F1", Ruled::Wrong, "r")]),
            saved(2, 2),
        ];
        assert_eq!(settled_rulings(&events, 2), [settle("F1", "r")]);
        assert_eq!(arbiter_settled(&events, 2), 1);
        assert_eq!(settled_rulings(&events, 3), []);
        assert_eq!(arbiter_settled(&events, 3), 0);
    }

    #[test]
    fn a_saved_round_that_was_sent_no_settles_leaves_the_ruling_owed_and_not_counted() {
        let chose = |ms, k, ids: &[&str]| {
            let ids = ids.iter().map(|id| (*id).to_owned()).collect();
            step(ms, Step::ReviewSettlesSent { k, ids })
        };
        let mut events = vec![
            ruled(1, 1, Some(COMMENT), &[("F1", Ruled::Wrong, "r")]),
            chose(2, 2, &[]),
            saved(3, 2),
        ];
        assert_eq!(owed_rulings(&events, 3), [settle("F1", "r")]);
        assert_eq!(arbiter_settled(&events, 3), 0);
        events.extend([chose(4, 3, &["F1"]), saved(5, 3)]);
        assert_eq!(owed_rulings(&events, 3), [settle("F1", "r")]);
        assert_eq!(owed_rulings(&events, 4), []);
    }

    #[test]
    fn a_saved_round_with_no_recorded_choice_ends_what_is_owed() {
        let events = [
            ruled(1, 1, Some(COMMENT), &[("F1", Ruled::Wrong, "r")]),
            saved(2, 2),
        ];
        assert_eq!(owed_rulings(&events, 3), []);
    }

    #[test]
    fn a_ruling_not_posted_or_with_an_unsure_line_settles_nothing() {
        for event in [
            ruled(1, 1, None, &[("F1", Ruled::Wrong, "r")]),
            ruled(
                1,
                1,
                Some(COMMENT),
                &[("F1", Ruled::Wrong, "r"), ("F2", Ruled::Unsure, "r")],
            ),
        ] {
            let events = [event];
            assert_eq!(settled_rulings(&events, 2), []);
            assert_eq!(arbiter_settled(&events, 2), 0);
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod dispute_across_resumes_and_rounds {
    use foundry_proto::factory::{RunEvent, RunId};
    use foundry_proto::settings::DisputedFindingMode;

    use super::{Dispute, dispute};
    use crate::factory::ledger::events::Event;
    use crate::factory::ledger::steps::Step;
    use crate::factory::lifecycle::State;
    use crate::factory::runs::testing::{LOGIN, Rig};

    const HEAD: &str = "cb6b77800000000000000000000000000000000a";
    const STOP: &str = "F1 is already handled.\nFACTORY-STUCK: disputing F1";

    fn run() -> RunId {
        RunId::new("rawphp/softfac", 8, 1).unwrap()
    }

    fn event(ms: u64, event: Event) -> RunEvent {
        let (name, data) = event.parts();
        RunEvent {
            run: run(),
            generation: 1,
            ts: String::new(),
            ms,
            event: name.into(),
            data,
            cause: None,
        }
    }

    fn step(ms: u64, step: Step) -> RunEvent {
        event(
            ms,
            Event::StepChanged {
                step: step.to_string(),
            },
        )
    }

    fn review_saved(ms: u64) -> RunEvent {
        step(
            ms,
            Step::ReviewSaved {
                k: 1,
                status: "open".into(),
                round: 1,
                score: "3".into(),
                head: HEAD.into(),
                blockers: 1,
                actions: 0,
                settled: 0,
                comment: "https://github.com/rawphp/softfac/pull/12#issuecomment-1".into(),
                ids: vec!["F1".into()],
            },
        )
    }

    fn launched(ms: u64, thread_id: &str) -> RunEvent {
        event(
            ms,
            Event::SessionLaunched {
                thread_id: thread_id.into(),
                worktree: None,
                branch: None,
                model_instance: None,
                model: None,
                model_options: None,
                resumed_from: None,
                base: None,
                title: None,
            },
        )
    }

    fn rig() -> Rig {
        let mut rig = Rig::on_fake();
        rig.config.review_gate = true;
        rig.settings.project.director = "director-bot".into();
        rig.settings.director.disputed_finding = DisputedFindingMode::Rule;
        rig.project.fleet_login = LOGIN.into();
        rig
    }

    mod council {
        use super::*;
        use crate::factory::config::Review;

        #[test]
        fn only_a_review_gate_review_can_be_disputed() {
            for (review, review_gate, asked) in [
                (Review::ReviewGate, true, true),
                (Review::Shadow, true, true),
                (Review::Council, true, false),
                (Review::Off, false, false),
            ] {
                let mut rig = rig();
                rig.config.review = review;
                rig.config.review_gate = review_gate;
                let events = [
                    launched(1, "s1"),
                    review_saved(2),
                    step(
                        3,
                        Step::GateFailing {
                            attempt: 1,
                            kind: "review".into(),
                        },
                    ),
                    event(
                        4,
                        Event::GateSentBack {
                            attempt: 1,
                            run_ordinal: 1,
                        },
                    ),
                ];
                let expected = if asked {
                    Dispute::Ask(vec!["F1".into()])
                } else {
                    Dispute::None
                };
                assert_eq!(
                    dispute(&rig.ctx(), &events, 2, STOP).unwrap(),
                    expected,
                    "{review:?}"
                );
            }
        }
    }

    #[test]
    fn a_resumed_session_given_a_review_failure_by_resume_can_dispute_on_turn_one() {
        let rig = rig();
        let events = [
            launched(1, "s1"),
            review_saved(2),
            step(
                3,
                Step::GateFailing {
                    attempt: 1,
                    kind: "review".into(),
                },
            ),
            event(
                4,
                Event::SessionInterrupted {
                    resumes: 1,
                    relaunch: false,
                    run_ordinal: Some(1),
                    branch: None,
                    t3_error: None,
                    ended_in_pass: 0,
                },
            ),
            launched(5, "s2"),
            event(
                6,
                Event::GateSentBack {
                    attempt: 1,
                    run_ordinal: 0,
                },
            ),
        ];
        assert_eq!(
            dispute(&rig.ctx(), &events, 1, STOP).unwrap(),
            Dispute::Ask(vec!["F1".into()])
        );
    }

    #[test]
    fn a_session_resumed_after_a_high_turn_review_send_back_can_dispute_on_turn_one() {
        let rig = rig();
        let events = [
            launched(1, "s1"),
            review_saved(2),
            step(
                3,
                Step::GateFailing {
                    attempt: 1,
                    kind: "review".into(),
                },
            ),
            step(
                4,
                Step::GateSending {
                    attempt: 1,
                    ordinal: 5,
                },
            ),
            event(
                5,
                Event::GateSentBack {
                    attempt: 1,
                    run_ordinal: 5,
                },
            ),
            event(
                6,
                Event::SessionInterrupted {
                    resumes: 1,
                    relaunch: false,
                    run_ordinal: Some(5),
                    branch: None,
                    t3_error: None,
                    ended_in_pass: 0,
                },
            ),
            launched(7, "s2"),
        ];
        assert_eq!(
            dispute(&rig.ctx(), &events, 1, STOP).unwrap(),
            Dispute::Ask(vec!["F1".into()])
        );
    }

    #[test]
    fn a_session_launched_after_a_gate_sending_with_no_send_back_recorded_can_dispute_on_turn_one()
    {
        let rig = rig();
        let events = [
            launched(1, "s1"),
            review_saved(2),
            step(
                3,
                Step::GateFailing {
                    attempt: 1,
                    kind: "review".into(),
                },
            ),
            step(
                4,
                Step::GateSending {
                    attempt: 1,
                    ordinal: 5,
                },
            ),
            launched(5, "s2"),
        ];
        assert_eq!(
            dispute(&rig.ctx(), &events, 1, STOP).unwrap(),
            Dispute::Ask(vec!["F1".into()])
        );
    }

    #[test]
    fn a_feedback_round_clears_an_earlier_rounds_review_send_back() {
        let rig = rig();
        let events = [
            launched(1, "s1"),
            review_saved(2),
            step(
                3,
                Step::GateFailing {
                    attempt: 1,
                    kind: "review".into(),
                },
            ),
            step(
                4,
                Step::GateSending {
                    attempt: 1,
                    ordinal: 1,
                },
            ),
            event(
                5,
                Event::GateSentBack {
                    attempt: 1,
                    run_ordinal: 1,
                },
            ),
            event(
                6,
                Event::StateChanged {
                    from: State::Building,
                    to: State::PrOpen,
                },
            ),
            event(
                7,
                Event::StateChanged {
                    from: State::PrOpen,
                    to: State::Building,
                },
            ),
            launched(8, "s2"),
        ];
        assert_eq!(
            dispute(&rig.ctx(), &events, 2, STOP).unwrap(),
            Dispute::None
        );
    }
}
