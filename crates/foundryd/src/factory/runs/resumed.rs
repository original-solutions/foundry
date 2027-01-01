use std::collections::BTreeSet;
use std::ops::Deref;

use foundry_proto::factory::{
    DirectorState, DirectorStateName, DirectorStop, FactorySettings, IssueKey, ResumeAsk,
    ResumeAsker, ResumeFailure, ResumeState, RunEvent, RunId, Target,
};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, WorkspaceId};
use foundry_proto::messages::{FACTORY_RESUME_SINCE, RESUME_COMMENTS_SINCE};
use foundry_proto::record::{Record, Session};
use foundry_proto::settings::SharedSettings;

use super::directing::known_apps;
use super::feedback::left_for_the_next_run;
use super::gating;
use super::progress::{
    Seen, is_lost, launched_workspace, read_progress, resumed_in_place, run_machine, step_text,
    text_stop, workspace_machine,
};
use super::round::{agent_of, effort_of, model_of};
use super::start::{approval, claims_paused};
use super::{
    RunContext, RunError, STUCK_HEADER, TEXT_STOP_CODES, newest_own, own_comments, recorded_code,
};
use crate::factory::config;
use crate::factory::decision;
use crate::factory::director_records::Move;
use crate::factory::github::{Commenting, FactoryIdentity, OwnComment, TrackerError};
use crate::factory::ledger::Ledger;
use crate::factory::ledger::events::{
    Cause, CauseStep, Event, ModelOption, OptionValue, ResumedFrom, cause_reason, causes, names,
};
use crate::factory::ledger::steps::Step;
use crate::factory::lifecycle::State;
use crate::factory::lifecycle::approval::TextCheck;
use crate::factory::merged_hold::{self, Judged};
use crate::factory::messages::{self, Message};
use crate::factory::pass::{Book, launched};
use crate::factory::resume_asks::{New, ResumeAskError, used_by};
use crate::factory::worker::{ResumeRefused, Resumed};
use crate::placement::why_not;
use crate::sessions::expiry::past_window;
use crate::sessions::factory::FactoryStart;
use crate::store::factory::StoredResumeAsk;
use crate::store::{Store, StoreError};

const RESUMED_BY_A_PERSON: &str = "A person resumed the run before the retry was sent.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResumedStep {
    Left,
    Held(String),
    Withdrawn(String),
    Failed(ResumeFailure),
    Waiting,
    WaitsFor(String),
    Resumed,
}

pub(crate) fn build_record(
    store: &Store,
    run: &RunId,
    workspace: WorkspaceId,
    session: SessionId,
) -> Result<Option<Record<Session>>, StoreError> {
    if let Ok(next) = next_of(run)
        && let Some(replacement) = store.replacement_in(workspace, session, &next)?
    {
        return Ok(Some(replacement));
    }
    Ok(store.session(session)?.filter(|record| !record.deleted))
}

pub fn build_session(
    store: &Store,
    run: &RunId,
    workspace: WorkspaceId,
    session: SessionId,
    now: u64,
) -> Result<Result<MachineId, String>, StoreError> {
    let Some(record) = build_record(store, run, workspace, session)? else {
        return Ok(Err(format!("the session of run {run} is no longer stored")));
    };
    if record.body.id == session && record.body.run.as_ref() != Some(run) {
        return Ok(Err(format!(
            "session of run {run} is not marked with it, so it is not resumed"
        )));
    }
    if record.body.conversation.is_none() {
        return Ok(Err(format!(
            "session of run {run} has no conversation to resume"
        )));
    }
    if past_window(record.body.since, now) {
        return Ok(Err(format!(
            "session of run {run} settled over seven days ago, so it is not resumed"
        )));
    }
    Ok(Ok(record.owner))
}

pub struct Asking<'a> {
    pub ledger: &'a Ledger,
    pub project: ProjectId,
    pub book: &'a Book,
    pub online: &'a dyn Fn() -> BTreeSet<MachineId>,
    pub holds: &'a dyn Fn() -> bool,
    pub asked_by: ResumeAsker,
    pub message: Option<String>,
}

#[derive(Debug)]
pub enum NotAsked {
    NoRun,
    Refused(String),
    LeaseLost(String),
    NoRoom(String),
    Held(String),
    NoTracker,
    Tracker(TrackerError),
    Store(StoreError),
    Unrecorded(ResumeAskError),
}

impl From<TrackerError> for NotAsked {
    fn from(error: TrackerError) -> Self {
        NotAsked::Tracker(error)
    }
}

impl From<StoreError> for NotAsked {
    fn from(error: StoreError) -> Self {
        NotAsked::Store(error)
    }
}

pub(crate) fn copied(event: &RunEvent) -> bool {
    cause_reason(event) == Some(causes::RESUMED)
}

struct Resumable {
    session: SessionId,
    owner: MachineId,
    approved_at: String,
    director_accepted: Option<RunId>,
}

pub fn ask<P>(
    asking: Asking<'_>,
    run: &RunId,
    tracker: impl FnOnce(&SharedSettings) -> Option<(P, FactoryIdentity)>,
) -> Result<(), NotAsked>
where
    P: Deref,
    P::Target: Commenting,
{
    let found = resumable(asking.ledger, run)?;
    let settings = asking.ledger.lock().settings()?;
    let (tracker, identity) = tracker(&settings).ok_or(NotAsked::NoTracker)?;
    let bots = known_apps(
        &asking.ledger.director_records(),
        found.director_accepted.as_ref(),
        identity.bots.first().cloned(),
    )?;
    let asks = asking.ledger.resume_asks();
    if asks.read(run)?.is_some_and(|held| held.record.starting()) {
        return Err(already(run));
    }
    issue_allows(
        &*tracker,
        &asking,
        run,
        &identity,
        &found.approved_at,
        &bots,
    )?;
    let online = (asking.online)();
    let by_comment = matches!(asking.asked_by, ResumeAsker::Comment { .. })
        || asks
            .read_any(run)?
            .is_some_and(|held| !used_by(held.record).is_empty());
    let since = if by_comment {
        RESUME_COMMENTS_SINCE
    } else {
        FACTORY_RESUME_SINCE
    };
    machine_allows(
        &asking.ledger.lock(),
        &settings,
        &online,
        asking.ledger.me(),
        found.owner,
        since,
        run,
    )?;
    if asks.read(run)?.is_some_and(|held| held.record.starting()) {
        return Err(already(run));
    }
    let max = settings.factory.as_ref().map_or_else(
        || FactorySettings::default().max_runs,
        |factory| factory.max_runs,
    );
    let ticket = asking.book.ticket(asking.project);
    if !asking.book.take_run(ticket, max) {
        return Err(NotAsked::NoRoom(
            "no run slot is free, so the resume was not asked; try again once one is".into(),
        ));
    }
    let written = asks.write(New {
        run: run.clone(),
        session: found.session,
        asked_by: asking.asked_by,
        message: asking.message,
    });
    let Err(error) = written else {
        return Ok(());
    };
    asking.book.give_run(ticket);
    Err(match error {
        ResumeAskError::Superseded { .. } => NotAsked::LeaseLost(format!(
            "the lease was lost before the resume was asked, so it was not: {error}"
        )),
        ResumeAskError::Starting { .. } => already(run),
        other => NotAsked::Unrecorded(other),
    })
}

fn already(run: &RunId) -> NotAsked {
    NotAsked::Refused(format!("run {run} already has a resume starting"))
}

fn resumable(ledger: &Ledger, run: &RunId) -> Result<Resumable, NotAsked> {
    let events = ledger.read(run)?;
    if events.is_empty() {
        return Err(NotAsked::NoRun);
    }
    let refused = |said: String| Err(NotAsked::Refused(said));
    if ledger.next_attempt(run.repo(), run.issue())? != run.attempt().saturating_add(1) {
        return refused(format!("run {run} is not the newest attempt of its issue"));
    }
    let seen = read_progress(&events);
    if seen.state != Some(State::Stuck) || !seen.finished {
        return refused(format!("run {run} is not stuck"));
    }
    if recorded_code(&seen).is_some_and(|code| TEXT_STOP_CODES.contains(&code)) {
        return refused(format!(
            "run {run} stopped over its issue's text, so it is not resumed"
        ));
    }
    if Target::claimed_host(seen.machine.as_deref()).is_some() {
        return refused(format!("run {run} ran on Vims, so it is not resumed"));
    }
    let Some((workspace, session)) = launched(&events).1 else {
        return refused(format!("run {run} has no session to resume"));
    };
    let owner = build_session(&ledger.lock(), run, workspace, session, ledger.now_ms())?
        .map_err(NotAsked::Refused)?;
    let Some(approved_at) = seen.approved_at else {
        return refused(format!(
            "run {run} has no approval to check its issue's text against"
        ));
    };
    Ok(Resumable {
        session,
        owner,
        approved_at,
        director_accepted: seen.director_accepted,
    })
}

fn left_stuck(issue: IssueKey, closed: bool, labels: &[String]) -> Option<String> {
    if closed {
        return Some(format!("issue {issue} is closed"));
    }
    let stuck = State::Stuck;
    (!has_label(labels, stuck))
        .then(|| format!("issue {issue} no longer carries {}", stuck.label()))
}

fn has_label(labels: &[String], state: State) -> bool {
    labels.iter().any(|label| label == state.label())
}

fn issue_allows<T: Commenting + ?Sized>(
    tracker: &T,
    asking: &Asking<'_>,
    run: &RunId,
    identity: &FactoryIdentity,
    approved_at: &str,
    bots: &[String],
) -> Result<(), NotAsked> {
    let (repo, issue) = (run.repo(), run.issue());
    let refused = |said: String| Err(NotAsked::Refused(said));
    let labels = tracker.issue_labels(repo, &[issue])?;
    let Some(card) = labels.get(&issue) else {
        return refused(format!("issue {issue} is not on GitHub"));
    };
    if let Some(why) = left_stuck(issue, card.closed, &card.labels) {
        return refused(why);
    }
    let instructors = config::instructors(tracker, repo)?.map_err(NotAsked::Refused)?;
    match merged_hold::judge(asking.ledger, tracker, repo, issue, &instructors)? {
        Judged::Clear => {}
        Judged::Waits(why) => return Err(NotAsked::NoRoom(why)),
        Judged::Held(pull) => {
            if !(asking.holds)() {
                return Err(NotAsked::LeaseLost(format!(
                    "the lease was lost before issue {issue} was put back to {}, so it was not",
                    State::Proposed.label()
                )));
            }
            merged_hold::put_back(tracker, repo, issue, identity, pull.number)
                .map_err(NotAsked::NoRoom)?;
            return Err(NotAsked::Held(merged_hold::reason(issue, pull.number)));
        }
    }
    match tracker.text_check(repo, issue, approved_at, &instructors, bots)? {
        TextCheck::Unchanged => Ok(()),
        _ => refused(text_changed(issue)),
    }
}

fn machine_allows(
    store: &Store,
    settings: &SharedSettings,
    online: &BTreeSet<MachineId>,
    me: MachineId,
    owner: MachineId,
    since: u16,
    run: &RunId,
) -> Result<(), NotAsked> {
    let unlimited = SharedSettings {
        limits: Default::default(),
        fleet_limits: None,
        paused: crate::factory::placing::paused(settings),
        ..settings.clone()
    };
    if let Some(why) = why_not(store, &unlimited, online, owner)? {
        return Err(NotAsked::NoRoom(format!(
            "the session's machine is not free ({why}), so run {run} is not resumed; try again \
             once it is"
        )));
    }
    let Some((machine, speaks)) = store.fleet_behind(me, since)? else {
        return Ok(());
    };
    let name = settings.machine_name(machine);
    Err(NotAsked::Refused(match speaks {
        Some(speaks) => format!(
            "machine {name} speaks protocol {speaks}, below {since}, so run {run} is not \
             resumed"
        ),
        None => {
            format!("the protocol of machine {name} is not known, so run {run} is not resumed")
        }
    }))
}

pub fn next_of(run: &RunId) -> Result<RunId, RunError> {
    RunId::new(run.repo(), run.issue(), run.attempt() + 1).map_err(RunError::Invalid)
}

fn has(events: &[RunEvent], name: &str) -> bool {
    events.iter().any(|event| event.event == name)
}

pub fn from(run: &RunId, events: &[RunEvent]) -> Option<RunId> {
    let seen = read_progress(events);
    let launches = events
        .iter()
        .filter(|event| event.event == names::SESSION_LAUNCHED)
        .count();
    if seen.finished || launches != 1 {
        return None;
    }
    resumed_in_place(run, &seen)
}

pub fn first_message(
    ctx: &RunContext<'_>,
    from: &RunId,
    events: &[RunEvent],
) -> Result<Message, RunError> {
    let started_by = started_by(events);
    let ask = ctx
        .ledger
        .resume_asks()
        .read_any(from)?
        .map(|stored| stored.record);
    if let Some(ask) = &ask
        && asking_comment(ask) == started_by
    {
        return Ok(messages::resume_first(ask.message.as_deref()));
    }
    let Some(id) = started_by else {
        return Ok(messages::resume_first(None));
    };
    let (repo, issue) = (from.repo(), from.issue());
    let said = ctx
        .tracker()?
        .issue_comments(repo, issue)?
        .into_iter()
        .find(|comment| comment.id == id)
        .map(|comment| messages::asking_comment(repo, issue, id, &comment.body));
    Ok(messages::resume_first(said.as_deref()))
}

fn started_by(events: &[RunEvent]) -> Option<u64> {
    events
        .iter()
        .take_while(|event| event.event != names::SESSION_LAUNCHED)
        .find_map(|event| match Event::from_parts(&event.event, &event.data) {
            Some(Event::CommentForwarded { comment_id }) => comment_id.parse().ok(),
            _ => None,
        })
}

const OWED_FAILURE: &str = "owed-gate-failure ";

pub(super) fn owed_failure_key(turn: u64) -> String {
    format!("{OWED_FAILURE}{turn}")
}

fn owed_failure_turn(key: &str) -> Option<u64> {
    key.strip_prefix(OWED_FAILURE)?.parse().ok()
}

#[derive(Clone, Debug)]
pub(super) enum Carried {
    Nothing,
    Taken { key: String },
    Sent,
    Owed { from: RunId, events: Vec<RunEvent> },
}

impl Carried {
    pub(super) fn holds_the_turn(&self) -> bool {
        matches!(self, Carried::Sent | Carried::Owed { .. })
    }
}

pub(super) fn carried(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
    seen: &Seen,
    turn: u64,
) -> Result<Carried, RunError> {
    let newest = seen
        .sends
        .iter()
        .filter(|(_, sent)| sent.typed || sent.pending())
        .filter_map(|(key, sent)| Some((owed_failure_turn(key)?, key, sent)))
        .max_by_key(|(n, ..)| *n);
    if let Some((n, key, sent)) = newest {
        match (turn > n, sent.typed) {
            (true, true) => return Ok(Carried::Nothing),
            (true, false) => return Ok(Carried::Taken { key: key.clone() }),
            (false, true) => return Ok(Carried::Sent),
            (false, false) => {}
        }
    }
    Ok(match unsent_before(ctx, run, events)? {
        Some((from, events)) => Carried::Owed { from, events },
        None => Carried::Nothing,
    })
}

fn unsent_before(
    ctx: &RunContext<'_>,
    run: &RunId,
    events: &[RunEvent],
) -> Result<Option<(RunId, Vec<RunEvent>)>, RunError> {
    let mut run = run.clone();
    let mut events = events.to_vec();
    loop {
        if !has(&events, names::COMMENT_FLOOR) || events.iter().any(failure_typed) {
            return Ok(None);
        }
        let Some(from) = first_resumed_from(&events)
            .and_then(|from| from.run.parse::<RunId>().ok())
            .filter(|from| from.attempt() < run.attempt())
        else {
            return Ok(None);
        };
        let before = ctx.ledger.read(&from)?;
        if gating::went_unsent(&before) {
            return Ok(Some((from, before)));
        }
        (run, events) = (from, before);
    }
}

fn failure_typed(event: &RunEvent) -> bool {
    step_text(event).is_some_and(|text| {
        matches!(Step::parse(&text), Step::SendTyped { key } if owed_failure_turn(&key).is_some())
    })
}

fn finish(ctx: &RunContext<'_>, ask: &ResumeAsk, state: ResumeState) -> Result<(), RunError> {
    ctx.ledger
        .resume_asks()
        .finish(ask, state)
        .map_err(|error| match error {
            ResumeAskError::Store(error) => RunError::Store(error),
            other => RunError::Invalid(other.to_string()),
        })
}

fn unanswered(
    ctx: &RunContext<'_>,
    held: &StoredResumeAsk,
    before: &Seen,
    refused: &ResumeRefused,
) -> Result<ResumedStep, RunError> {
    let ask = &held.record;
    let lost = asking_comment(ask).is_none() && lost_for_long(ctx, before);
    if !lost && !unanswered_for_long(ctx, held) {
        return Ok(ResumedStep::Waiting);
    }
    finish(
        ctx,
        ask,
        ResumeState::Failed {
            cause: ResumeFailure::Unreachable,
            reason: Some(ctx.hide(refused.reason())),
        },
    )?;
    Ok(ResumedStep::Failed(ResumeFailure::Unreachable))
}

fn held_for_a_merge(
    ctx: &RunContext<'_>,
    held: &StoredResumeAsk,
    next: &RunId,
    before: &Seen,
) -> Result<Option<ResumedStep>, RunError> {
    let ask = &held.record;
    let (repo, issue, tracker) = (ctx.repo(), ask.run.issue(), ctx.tracker()?);
    let judged = merged_hold::judge(ctx.ledger, tracker, repo, issue, &ctx.config.instructors)?;
    let pr = match judged {
        Judged::Clear => return Ok(None),
        Judged::Waits(why) => return Ok(Some(ResumedStep::WaitsFor(why))),
        Judged::Held(pull) => pull.number,
    };
    match ctx.worker()?.already_resumed(ask.session, next) {
        Ok(Some(_)) => return Ok(None),
        Ok(None) | Err(ResumeRefused::Refused(_)) => {}
        Err(unsure) => return unanswered(ctx, held, before, &unsure).map(Some),
    }
    ctx.held()?;
    let identity = ctx.project.identity();
    if let Err(why) = merged_hold::put_back(tracker, repo, issue, &identity, pr) {
        return Ok(Some(ResumedStep::WaitsFor(why)));
    }
    end_held(ctx, ask, pr).map(Some)
}

fn moved_by_the_hold(
    ctx: &RunContext<'_>,
    ask: &ResumeAsk,
) -> Result<Option<ResumedStep>, RunError> {
    let (repo, issue) = (ctx.repo(), ask.run.issue());
    let own = newest_own(ctx, issue)?;
    let Some(pr) = own.and_then(|own| merged_hold::told(&own.body)) else {
        return Ok(None);
    };
    let instructors = &ctx.config.instructors;
    match merged_hold::judge(ctx.ledger, ctx.tracker()?, repo, issue, instructors)? {
        Judged::Held(pull) if pull.number == pr => end_held(ctx, ask, pr).map(Some),
        Judged::Waits(why) => Ok(Some(ResumedStep::WaitsFor(why))),
        Judged::Held(_) | Judged::Clear => Ok(None),
    }
}

fn end_held(ctx: &RunContext<'_>, ask: &ResumeAsk, pr: u64) -> Result<ResumedStep, RunError> {
    let why = merged_hold::reason(ask.run.issue(), pr);
    let state = match ask.asked_by {
        ResumeAsker::Card { .. } => ResumeState::Failed {
            cause: ResumeFailure::Refused,
            reason: Some(why.clone()),
        },
        _ => ResumeState::Deleted,
    };
    finish(ctx, ask, state)?;
    Ok(ResumedStep::Held(why))
}

pub fn advance(ctx: &RunContext<'_>, held: &StoredResumeAsk) -> Result<ResumedStep, RunError> {
    let ask = &held.record;
    let run = &ask.run;
    let next = next_of(run)?;
    let events = ctx.ledger.read(&next)?;
    if events.is_empty() && ctx.ledger.next_attempt(run.repo(), run.issue())? > next.attempt() {
        finish(ctx, ask, ResumeState::Deleted)?;
        return Ok(ResumedStep::Left);
    }
    if has(&events, names::FINISHED)
        || (has(&events, names::SESSION_LAUNCHED) && !resumes(&events, run))
    {
        finish(ctx, ask, ResumeState::Deleted)?;
        return Ok(ResumedStep::Left);
    }
    let before = ctx.seen(run)?;
    let session = if has(&events, names::SESSION_LAUNCHED) {
        None
    } else {
        let detail = ctx.tracker()?.issue(ctx.repo(), run.issue())?;
        if let Some(why) = left_stuck(run.issue(), detail.closed, &detail.labels) {
            if !detail.closed
                && has_label(&detail.labels, State::Proposed)
                && let Some(step) = moved_by_the_hold(ctx, ask)?
            {
                return Ok(step);
            }
            finish(ctx, ask, ResumeState::Deleted)?;
            return Ok(ResumedStep::Withdrawn(why));
        }
        let paused = asking_comment(ask).is_some() && claims_paused(ctx.settings).is_some();
        if paused {
            ctx.reads().forget_unanswered(run);
        }
        let mut stops = None;
        if !already_started(ctx, ask, &next)? {
            if paused {
                return Ok(ResumedStep::Waiting);
            }
            if let Some(step) = held_for_a_merge(ctx, held, &next, &before)? {
                return Ok(step);
            }
            if let ResumeAsker::Comment { login, .. } = &ask.asked_by {
                stops = no_longer_allowed(ctx, run, login, &before)?;
            }
        }
        let answer = if let Some(why) = stops {
            match ctx.worker()?.already_resumed(ask.session, &next) {
                Ok(Some(resumed)) => Ok(resumed),
                Ok(None) | Err(ResumeRefused::Refused(_)) => {
                    let refused = ResumeAsk {
                        public_reason: true,
                        ..ask.clone()
                    };
                    finish(
                        ctx,
                        &refused,
                        ResumeState::Failed {
                            cause: ResumeFailure::Refused,
                            reason: Some(why),
                        },
                    )?;
                    return Ok(ResumedStep::Failed(ResumeFailure::Refused));
                }
                Err(unsure) => Err(ResumeRefused::Unreachable(unsure.reason().to_owned())),
            }
        } else {
            let start = FactoryStart {
                builder: before.builder.clone(),
                project: ctx.project.id,
                login: ctx.acting_login(&before).to_owned(),
                model: model_of(ctx, &before),
                effort: effort_of(ctx, &before),
                provider: agent_of(&before),
                run: Some(next.clone()),
                suite_elsewhere: placed_on(&before)
                    .is_some_and(|target| ctx.suite_elsewhere(target)),
            };
            ctx.worker()?.resume_session(
                ask.session,
                start,
                messages::resume_first(ask.message.as_deref()),
                asking_comment(ask),
            )
        };
        match answer {
            Ok(resumed) => Some(resumed),
            Err(refused) if refused.answered() => {
                let cause = refused.failure();
                finish(
                    ctx,
                    ask,
                    ResumeState::Failed {
                        cause,
                        reason: Some(ctx.hide(refused.reason())),
                    },
                )?;
                return Ok(ResumedStep::Failed(cause));
            }
            Err(_) if paused => return Ok(ResumedStep::Waiting),
            Err(refused) => return unanswered(ctx, held, &before, &refused),
        }
    };
    let missing = missing(ctx, ask, &before, &events, session.as_ref())?;
    ctx.record_all(&next, &missing)?;
    finish_on_github(ctx, ask, &before, &next)?;
    Ok(ResumedStep::Resumed)
}

fn asking_comment(ask: &ResumeAsk) -> Option<u64> {
    match ask.asked_by {
        ResumeAsker::Comment { id, .. } => Some(id),
        ResumeAsker::Card { .. } => None,
    }
}

fn already_started(ctx: &RunContext<'_>, ask: &ResumeAsk, next: &RunId) -> Result<bool, RunError> {
    let Some((workspace, _)) = launched(&ctx.ledger.read(&ask.run)?).1 else {
        return Ok(false);
    };
    let started = ctx
        .ledger
        .lock()
        .replacement_in(workspace, ask.session, next)?;
    Ok(started.is_some())
}

fn no_longer_allowed(
    ctx: &RunContext<'_>,
    run: &RunId,
    login: &str,
    before: &Seen,
) -> Result<Option<String>, RunError> {
    if !crate::secrets::lists_login(&ctx.config.instructors, login) {
        return Ok(Some(format!(
            "{login} is no longer an instructor of {}",
            run.repo()
        )));
    }
    let changed = text_stop(ctx, run.issue(), before)?.is_some();
    Ok(changed.then(|| text_changed(run.issue())))
}

fn text_changed(issue: IssueKey) -> String {
    format!("the text of issue {issue} changed since it was approved")
}

pub(super) fn lost_for_long(ctx: &RunContext<'_>, seen: &Seen) -> bool {
    placed_on(seen).is_some_and(|target| is_lost(ctx.view.unreachable_for(target)))
}

fn unanswered_for_long(ctx: &RunContext<'_>, held: &StoredResumeAsk) -> bool {
    is_lost(ctx.reads().unanswered_for(held, ctx.clock.now()))
}

fn placed_on(seen: &Seen) -> Option<Target> {
    launched_workspace(seen)
        .and_then(|workspace| workspace_machine(seen, workspace))
        .map(Target::Machine)
        .or_else(|| run_machine(seen)?.parse().ok())
}

fn first_resumed_from(events: &[RunEvent]) -> Option<ResumedFrom> {
    let first = events
        .iter()
        .find(|event| event.event == names::SESSION_LAUNCHED)?;
    match Event::from_parts(&first.event, &first.data) {
        Some(Event::SessionLaunched { resumed_from, .. }) => resumed_from,
        _ => None,
    }
}

pub(super) fn resumes(events: &[RunEvent], run: &RunId) -> bool {
    first_resumed_from(events).is_some_and(|from| from.run == run.to_string())
}

pub(super) fn resumed_by_person(events: &[RunEvent], run: &RunId) -> bool {
    has(events, names::COMMENT_FLOOR) && resumes(events, run)
}

fn missing(
    ctx: &RunContext<'_>,
    ask: &ResumeAsk,
    before: &Seen,
    events: &[RunEvent],
    resumed: Option<&Resumed>,
) -> Result<Vec<(Event, Cause)>, RunError> {
    let cause = Cause::new(CauseStep::Start, causes::RESUMED);
    let mut missing = Vec::new();
    if let Some(resumed) = resumed {
        let at = read_progress(events);
        if !at.claimed {
            missing.push((
                Event::Claimed {
                    machine: placed_on(before)
                        .map(|target| target.to_string())
                        .or_else(|| before.machine.clone())
                        .unwrap_or_default(),
                    github_user: ctx.acting_login(before).to_owned(),
                },
                cause.clone(),
            ));
        }
        if at.approved_at.is_none()
            && let Some(approved) = &before.approved_at
        {
            missing.push(approval(
                approved,
                before.approved_by.as_deref(),
                CauseStep::Start,
            ));
        }
        if at.director_accepted.is_none()
            && let Some(answered) = &before.director_accepted
        {
            missing.push((
                Event::StepChanged {
                    step: Step::DirectorAccepted {
                        run: answered.clone(),
                    }
                    .to_string(),
                },
                cause.clone(),
            ));
        }
        if at.builder.is_empty() && !before.builder.is_empty() {
            missing.push((
                Event::StepChanged {
                    step: Step::Builder {
                        skill: before.builder.clone(),
                    }
                    .to_string(),
                },
                cause.clone(),
            ));
        }
        if at.last_pr.is_none()
            && let Some(pr) = &before.last_pr
        {
            missing.push((
                Event::PrOpened {
                    pr: pr.pr,
                    url: pr.url.clone(),
                },
                cause.clone(),
            ));
        }
        if let Some(id) = resumed.comment {
            let comment_id = id.to_string();
            if !at.forwarded.contains(&comment_id) {
                missing.push((Event::CommentForwarded { comment_id }, cause.clone()));
            }
        }
        for comment_id in super::director_says::had_by(before, &ctx.ledger.read(&ask.run)?) {
            if !at.forwarded.contains(&comment_id) {
                missing.push((Event::CommentForwarded { comment_id }, cause.clone()));
            }
        }
        if at.launch_provider.is_none()
            && let Some(on) = &before.launch_provider
        {
            missing.push((
                Event::StepChanged {
                    step: Step::LaunchProvider {
                        provider: on.provider,
                        model: on.model.clone(),
                        effort: on.effort.clone(),
                    }
                    .to_string(),
                },
                cause.clone(),
            ));
        }
        let old = launched_of(ctx, &ask.run)?;
        missing.push((
            Event::SessionLaunched {
                thread_id: resumed.session.to_string(),
                worktree: before.worktree.clone(),
                branch: old.branch.clone(),
                model_instance: None,
                model: Some(model_of(ctx, before)),
                model_options: Some(vec![ModelOption {
                    id: "effort".into(),
                    value: OptionValue::Text(effort_of(ctx, before)),
                }]),
                resumed_from: Some(ResumedFrom {
                    run: ask.run.to_string(),
                    branch: old.branch.unwrap_or_default(),
                }),
                base: old.base,
                title: old.title,
            },
            cause.clone(),
        ));
    }
    if !has(events, names::COMMENT_FLOOR) {
        let at = floor(ctx, ask.run.issue(), before)?;
        missing.push((Event::CommentFloor { at }, cause.clone()));
    }
    if !has(events, names::FEEDBACK_LEFT)
        && let Some(left) = left_for_the_next_run(before)
    {
        missing.push((left, cause.clone()));
    }
    if !has(events, names::STATE_CHANGED) {
        missing.push((
            Event::StateChanged {
                from: State::Stuck,
                to: State::Building,
            },
            cause,
        ));
    }
    Ok(missing)
}

struct Launched {
    branch: Option<String>,
    base: Option<String>,
    title: Option<String>,
}

fn launched_of(ctx: &RunContext<'_>, run: &RunId) -> Result<Launched, RunError> {
    let events = ctx.ledger.read(run)?;
    let newest = events
        .iter()
        .rev()
        .filter(|event| event.event == names::SESSION_LAUNCHED)
        .find_map(|event| Event::from_parts(&event.event, &event.data));
    Ok(match newest {
        Some(Event::SessionLaunched {
            branch,
            base,
            title,
            ..
        }) => Launched {
            branch,
            base,
            title,
        },
        _ => Launched {
            branch: None,
            base: None,
            title: None,
        },
    })
}

fn floored(at: &str) -> Option<String> {
    let moment: jiff::Timestamp = at.parse().ok()?;
    let earlier = moment
        .checked_sub(jiff::SignedDuration::from_secs(1))
        .ok()?;
    Some(earlier.strftime("%Y-%m-%dT%H:%M:%SZ").to_string())
}

pub(crate) fn stuck_comment(
    ctx: &RunContext<'_>,
    issue: IssueKey,
    seen: &Seen,
) -> Result<Option<OwnComment>, RunError> {
    let is_stuck = |own: &OwnComment| {
        own.body.starts_with(STUCK_HEADER)
            || own.body.lines().last().is_some_and(decision::is_marker)
    };
    let Some(above) = seen.stuck_commenting else {
        return Ok(newest_own(ctx, issue)?.filter(is_stuck));
    };
    Ok(own_comments(ctx, issue)?
        .into_iter()
        .filter(|own| own.id > above && is_stuck(own))
        .max_by_key(|own| own.id))
}

fn floored_ms(ms: u64) -> Result<String, RunError> {
    let at = jiff::Timestamp::from_millisecond(i64::try_from(ms).unwrap_or_default())
        .map_err(|error| RunError::Invalid(error.to_string()))?;
    Ok(floored(&at.to_string()).unwrap_or_else(|| at.to_string()))
}

#[derive(Clone, Debug)]
pub(crate) struct StuckAt {
    pub comment: Option<u64>,
    pub floor: String,
}

pub(crate) fn stuck_at(
    ctx: &RunContext<'_>,
    issue: IssueKey,
    seen: &Seen,
) -> Result<Option<StuckAt>, RunError> {
    if let Some(own) = stuck_comment(ctx, issue, seen)?
        && let Some(floor) = floored(&own.created_at)
    {
        return Ok(Some(StuckAt {
            comment: Some(own.id),
            floor,
        }));
    }
    let Some(ms) = seen.stuck_ms else {
        return Ok(None);
    };
    Ok(Some(StuckAt {
        comment: None,
        floor: floored_ms(ms)?,
    }))
}

fn floor(ctx: &RunContext<'_>, issue: IssueKey, before: &Seen) -> Result<String, RunError> {
    match stuck_at(ctx, issue, before)? {
        Some(stuck) => Ok(stuck.floor),
        None => floored_ms(before.claimed_ms.unwrap_or_default()),
    }
}

fn finish_on_github(
    ctx: &RunContext<'_>,
    ask: &ResumeAsk,
    before: &Seen,
    next: &RunId,
) -> Result<(), RunError> {
    let issue = ask.run.issue();
    let at = ctx.seen(next)?;
    ctx.assign(issue, ctx.acting_login(before))?;
    ctx.set_state(issue, State::Building)?;
    let machine = placed_on(before).map_or_else(
        || before.machine.clone().unwrap_or_default(),
        |target| ctx.target_name(target),
    );
    let by = match &ask.asked_by {
        ResumeAsker::Card { machine } => ctx.target_name(Target::Machine(*machine)),
        ResumeAsker::Comment { login, .. } => login.clone(),
    };
    let session = at.thread_id.clone();
    ctx.upsert_status(
        issue,
        &messages::resumed_status(
            &machine,
            session.as_deref(),
            before.last_pr.as_ref().map(|pr| pr.pr),
            &by,
        ),
    )?;
    clear_draft(ctx, &ask.run);
    finish(ctx, ask, ResumeState::Deleted)
}

fn clear_draft(ctx: &RunContext<'_>, run: &RunId) {
    let Ok(Some(held)) = ctx.director.read(run) else {
        return;
    };
    let record = held.record;
    if !matches!(record.stop, DirectorStop::StuckRetry { .. })
        || !matches!(
            record.state,
            DirectorState::Waiting
                | DirectorState::NotDrafted
                | DirectorState::Drafted
                | DirectorState::Held
        )
    {
        return;
    }
    let from: DirectorStateName = record.state.named();
    let ended = ctx.director.move_to(
        run,
        from,
        Move {
            reason: Some(RESUMED_BY_A_PERSON.to_owned()),
            ..Move::to(DirectorState::Dead)
        },
    );
    if let Err(error) = ended {
        tracing::warn!(run = %run, "factory: the retry's director record was not ended: {error}");
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod a_repo_whose_owner_has_capitals {
    use crate::factory::github::{CodeHost, IssueHost};
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::{Arc, Mutex};

    use foundry_proto::ids::TerminalId;
    use foundry_proto::record::AnyRecord;
    use foundry_proto::settings::{Machine, Project};
    use foundry_proto::state::SessionState;
    use tempfile::TempDir;

    use super::*;
    use crate::factory::github::fake::TextChecked;
    use crate::factory::github::read::case_sensitive::CaseSensitive;
    use crate::factory::github::{FakeTracker, IssueLabels, MergedHold, Retried, forward_tracker};
    use crate::factory::github_repo;
    use crate::factory::ledger::events::Outcome;
    use crate::factory::ledger::testing::{T0, ledger, open_store, ticking};

    const REPO_URL: &str = "https://github.com/Trilogy-Care/tc-supplier-portal-v2";
    const SPELLED: &str = "Trilogy-Care/tc-supplier-portal-v2";
    const ISSUE: u64 = 2796;
    const CONFIG: &str = "factory:\n  instructors: [softfac-owner]\n  base: main\n  provision: [cargo fetch]\n  gate:\n    - cargo test\n  limits: { minutes: 90, gate_retries: 2 }\n  autonomy: pr\n";

    struct GitHub {
        issues: CaseSensitive,
        rest: TextChecked,
    }

    impl GitHub {
        fn new(issues: CaseSensitive) -> Self {
            Self {
                issues,
                rest: TextChecked::new(FakeTracker::new(), Some(CONFIG), TextCheck::Unchanged),
            }
        }

        fn rest(&self) -> &TextChecked {
            &self.rest
        }
    }

    impl Commenting for GitHub {
        fn hide(&self, text: &str) -> String {
            text.to_owned()
        }
    }

    fn nobody() -> FactoryIdentity {
        FactoryIdentity {
            logins: Vec::new(),
            bots: Vec::new(),
        }
    }

    impl IssueHost for GitHub {
        forward_tracker!(rest => ISSUES except issue_labels, merged_hold);

        fn issue_labels(
            &self,
            repo: &str,
            numbers: &[IssueKey],
        ) -> Result<BTreeMap<IssueKey, IssueLabels>, TrackerError> {
            IssueHost::issue_labels(&self.issues, repo, numbers)
        }

        fn merged_hold(
            &self,
            _repo: &str,
            _issue: IssueKey,
            _prs: &BTreeSet<u64>,
            _branches: &BTreeSet<String>,
            _instructors: &[String],
        ) -> Result<MergedHold, TrackerError> {
            Ok(MergedHold::Clear)
        }

        fn retry_stuck(
            &self,
            repo: &str,
            issue: IssueKey,
            approved_at: &str,
        ) -> Result<Retried, TrackerError> {
            IssueHost::retry_stuck(self.rest(), repo, issue, approved_at)
        }
    }

    impl CodeHost for GitHub {
        forward_tracker!(rest => CODE);
    }

    struct Stuck {
        _dir: TempDir,
        store: Arc<Mutex<Store>>,
        me: MachineId,
        project: ProjectId,
        run: RunId,
    }

    impl Stuck {
        fn ledger(&self) -> Ledger {
            ledger(&self.store, self.me, 3, ticking(T0, 1))
        }

        fn ask(&self, github: &GitHub) -> Result<(), NotAsked> {
            let me = self.me;
            ask(
                Asking {
                    ledger: &self.ledger(),
                    project: self.project,
                    book: &Book::default(),
                    online: &|| BTreeSet::from([me]),
                    holds: &|| true,
                    asked_by: ResumeAsker::Card { machine: me },
                    message: None,
                },
                &self.run,
                |_| Some((github, nobody())),
            )
        }

        fn asked(&self) -> Option<ResumeState> {
            let held = self.store.lock().unwrap().resume_ask(&self.run).unwrap();
            held.map(|held| held.record.state)
        }
    }

    fn stuck_run() -> Stuck {
        let (dir, store) = open_store();
        let (me, project) = (MachineId::random(), ProjectId::random());
        let (session, workspace) = (SessionId::random(), WorkspaceId::random());
        let run = RunId::new(&github_repo(REPO_URL).unwrap(), ISSUE, 1).unwrap();
        {
            let mut store = store.lock().unwrap();
            let mut settings = store.settings().unwrap();
            settings.seq += 1;
            settings.machines.push(Machine {
                id: me,
                name: "machine-0".into(),
                address: "100.64.0.1".into(),
                key: Default::default(),
            });
            settings.projects.push(Project {
                id: project,
                name: "supplier-portal".into(),
                repo: REPO_URL.into(),
                login: None,
            });
            assert!(store.apply_settings(settings).unwrap());
            let version = store.own_next_version().unwrap();
            let body = Session {
                id: session,
                workspace,
                terminal: TerminalId::random(),
                model: "claude-opus-5-5".into(),
                state: SessionState::Idle,
                conversation: Some("conversation-1".into()),
                run: Some(run.clone()),
                ..Session::fixture()
            };
            let record = AnyRecord::Session(Record {
                owner: me,
                version,
                deleted: false,
                body,
            });
            store.apply(&record, me).unwrap();
        }
        let stuck = Stuck {
            _dir: dir,
            store,
            me,
            project,
            run,
        };
        let moved = |from, to| Event::StateChanged { from, to };
        let ledger = stuck.ledger();
        for event in [
            Event::Claimed {
                machine: me.to_string(),
                github_user: "softfac-bot".into(),
            },
            Event::StepChanged {
                step: "approved 2026-12-01T00:00:00Z".into(),
            },
            Event::SessionLaunched {
                thread_id: session.0.to_string(),
                worktree: Some(workspace.0.to_string()),
                branch: Some("fac/2796-1".into()),
                model_instance: None,
                model: None,
                model_options: None,
                resumed_from: None,
                base: None,
                title: None,
            },
            moved(State::Ready, State::Triage),
            moved(State::Triage, State::Building),
            moved(State::Building, State::Stuck),
            Event::Stuck {
                reason: "the gate failed".into(),
                branch: None,
                commits_ahead: None,
            },
            Event::Finished {
                outcome: Outcome::Stuck,
                total_ms: 0,
                gate_attempts: 0,
                review_cycles: None,
                pr_url: None,
                pr_end: None,
            },
        ] {
            let cause = Cause::new(CauseStep::Pass, "resumed");
            ledger.write(&stuck.run, &event, &cause).unwrap();
        }
        stuck
    }

    #[test]
    fn its_stuck_run_is_resumed() {
        let stuck = stuck_run();
        assert_eq!(stuck.run.repo(), "trilogy-care/tc-supplier-portal-v2");
        let github =
            GitHub::new(CaseSensitive::new(SPELLED).with(ISSUE, "OPEN", &["factory:stuck"]));
        let asked = stuck.ask(&github);
        assert!(asked.is_ok(), "{asked:?}");
        assert_eq!(stuck.asked(), Some(ResumeState::Starting));
    }

    #[test]
    fn a_run_whose_issue_github_does_not_have_is_still_refused() {
        let stuck = stuck_run();
        let github = GitHub::new(CaseSensitive::new(SPELLED).with(7, "OPEN", &["factory:stuck"]));
        let refused = stuck.ask(&github).unwrap_err();
        assert!(
            matches!(&refused, NotAsked::Refused(why) if why == "issue 2796 is not on GitHub"),
            "{refused:?}"
        );
        assert_eq!(stuck.asked(), None);
    }

    #[test]
    fn a_repo_whose_name_cannot_be_read_is_a_failed_read_not_a_missing_issue() {
        let stuck = stuck_run();
        let github = GitHub::new(CaseSensitive::new("Trilogy-Care/another"));
        let failed = stuck.ask(&github).unwrap_err();
        assert!(matches!(failed, NotAsked::Tracker(_)), "{failed:?}");
        assert_eq!(stuck.asked(), None);
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod fleet_limits {
    use foundry_proto::record::{AnyRecord, MachineSample};
    use foundry_proto::settings::Limits;

    use super::*;

    fn asked(max_sessions: u32) -> Result<(), NotAsked> {
        let data = tempfile::tempdir().unwrap();
        let mut store = Store::open(data.path().join("foundry.db")).unwrap();
        let machine = MachineId::random();
        let sample = AnyRecord::MachineSample(Record {
            owner: machine,
            version: 1,
            deleted: false,
            body: MachineSample {
                sessions: 2,
                ..MachineSample::fixture()
            },
        });
        store.apply(&sample, machine).unwrap();
        let settings = SharedSettings {
            machines: vec![foundry_proto::settings::Machine {
                id: machine,
                name: "mac".into(),
                address: String::new(),
                key: Default::default(),
            }],
            fleet_limits: Some(Limits {
                max_sessions,
                ..Limits::NONE
            }),
            ..SharedSettings::default()
        };
        machine_allows(
            &store,
            &settings,
            &[machine].into(),
            machine,
            machine,
            0,
            &"acme__shop__1__1".parse().unwrap(),
        )
    }

    #[test]
    fn a_run_resumes_on_a_machine_at_the_fleets_session_limit() {
        let answer = asked(2);
        assert!(answer.is_ok(), "{answer:?}");
    }

    #[test]
    fn a_fleet_limit_of_no_sessions_still_pauses_a_resume() {
        let Err(NotAsked::NoRoom(why)) = asked(0) else {
            panic!("a run resumed on a paused machine");
        };
        assert!(why.contains("mac: paused"), "{why}");
    }
}
