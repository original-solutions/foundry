use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use foundry_proto::director_thread::DirectorEventKind;
use foundry_proto::factory::{
    DirectorDecision, DirectorDraft, DirectorRecord, DirectorState, DirectorStateName,
    DirectorStop, RunEvent, RunId,
};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::settings::{DirectorSettings, NeedsInfoMode, StuckRetryMode};

use super::super::gating::read_required_checks;
use super::super::progress::{RunNames, read_progress, run_names};
use super::{
    APP_UNKNOWN, APPROVAL_GONE, BEING_SENT, COMMENTED, KIND_OFF, LABEL_GONE, MERGED, NEWER_RUN,
    NO_RECORD, NO_STOP_COMMENT, NO_TEXT_TO_EDIT, NOT_REACHED, NOT_YET, PAUSED, POST_UNKNOWN,
    POST_UNSEEN, POSTED_NOT_READIED, SENT, STOP_APP_UNKNOWN, Sending, TEXT_CHANGED, WAS_LEFT,
    edit_length, happened, trimmed_edit,
};
use crate::factory::director;
use crate::factory::director_records::{
    DirectorRecordError, DirectorRecords, Move, add_app, is_app_login, names_app,
};
use crate::factory::director_thread::Happened;
use crate::factory::github::read::is_factory_comment;
use crate::factory::github::{
    CheckState, Commenting, DirectorPoster, FactoryIdentity, Hider, Hiding, IssueComment, NoPoster,
    TrackerError, marked, newest_opening, own_among,
};
use crate::factory::issue_comment_name;
use crate::factory::ledger::events::{Event, names};
use crate::factory::ledger::steps::Step;
use crate::factory::lifecycle::State;
use crate::factory::lifecycle::approval::TextCheck;
use crate::factory::run_issue::RunIssue;
use crate::factory::text::sha256;
use crate::factory::worker::{Guard, LeaseLost};
use crate::lock::lock;
use crate::store::{Store, StoreError};

pub struct Desk<'a> {
    pub project: ProjectId,
    pub repo: &'a str,
    pub me: MachineId,
    pub sending: &'a Sending,
    pub guard: &'a dyn Guard,
    pub tracker: &'a dyn Commenting,
    pub records: &'a DirectorRecords,
    pub settings: &'a DirectorSettings,
    pub instructors: &'a [String],
    pub authors: FactoryIdentity,
}

pub fn authors(mut identity: FactoryIdentity, director: &str) -> FactoryIdentity {
    if !director.is_empty() && !identity.is_own_login(director) {
        identity.logins.push(director.to_owned());
    }
    identity
}

fn add_known_apps(bots: &mut Vec<String>, record: &DirectorRecord) {
    for app in std::iter::once(&record.approved_by).chain(&record.apps) {
        add_app(bots, app);
    }
}

pub(in crate::factory::runs) fn known_apps(
    records: &DirectorRecords,
    answered: Option<&RunId>,
    bot: Option<String>,
) -> Result<Vec<String>, StoreError> {
    let mut bots: Vec<String> = bot.into_iter().collect();
    if let Some(stopped) = answered
        && let Some(stored) = records.read(stopped)?
    {
        add_known_apps(&mut bots, &stored.record);
    }
    Ok(bots)
}

pub fn authors_of(mut identity: FactoryIdentity, record: &DirectorRecord) -> FactoryIdentity {
    add_known_apps(&mut identity.bots, record);
    match record.posted_by.as_deref() {
        Some(login) if !is_app_login(login) => authors(identity, login),
        _ => identity,
    }
}

enum Read {
    Holds,
    Landed,
    Dead(&'static str),
}

pub fn stop_label(stop: &DirectorStop) -> State {
    match stop {
        DirectorStop::NeedsInfo { .. } => State::NeedsInfo,
        DirectorStop::StuckRetry { .. } => State::Stuck,
    }
}

fn stop_opener(stop: &DirectorStop) -> &'static str {
    match stop {
        DirectorStop::NeedsInfo { .. } => super::QUESTIONS_HEADER,
        DirectorStop::StuckRetry { .. } => super::STUCK_HEADER,
    }
}

fn names_of(events: &[RunEvent]) -> RunNames {
    let mut by_run: BTreeMap<&RunId, Vec<RunEvent>> = BTreeMap::new();
    for event in events {
        by_run.entry(&event.run).or_default().push(event.clone());
    }
    let mut names = RunNames::default();
    for events in by_run.values() {
        let of_run = run_names(events, &read_progress(events));
        names.branches.extend(of_run.branches);
        names.prs.extend(of_run.prs);
    }
    names
}

pub fn stop_above(events: &[RunEvent], stop: &DirectorStop) -> u64 {
    let mut above = None;
    for event in events
        .iter()
        .filter(|event| event.event == names::STEP_CHANGED)
    {
        let Some(Event::StepChanged { step }) = Event::from_parts(&event.event, &event.data) else {
            continue;
        };
        match (stop, Step::parse(&step)) {
            (DirectorStop::NeedsInfo { .. }, Step::QuestionsCommenting { above: at }) => {
                above = match at {
                    None => Some(0),
                    Some(at) => at.parse().ok().or(above),
                };
            }
            (DirectorStop::StuckRetry { .. }, Step::StuckCommenting { above: at }) => {
                above = Some(at.unwrap_or(0));
            }
            _ => {}
        }
    }
    above.unwrap_or(0)
}

pub(super) fn director_sends(first: StuckRetryMode, settings: &DirectorSettings) -> bool {
    first == StuckRetryMode::Send && settings.stuck_retry == StuckRetryMode::Send
}

pub fn waits_for(checks: &[String], branch: Option<&str>) -> String {
    let named: Vec<String> = checks.iter().map(|name| format!("`{name}`")).collect();
    let names = match named.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    };
    let on = match branch {
        Some(branch) => format!("`{branch}`"),
        None => "the default branch".to_owned(),
    };
    format!("Waits for {names} to pass on {on}.")
}

pub fn not_sendable(record: &DirectorRecord) -> String {
    match &record.state {
        DirectorState::Left => WAS_LEFT.into(),
        DirectorState::Sending => BEING_SENT.into(),
        DirectorState::Posted | DirectorState::Readied { .. } => SENT.into(),
        DirectorState::Waiting | DirectorState::NotDrafted | DirectorState::Drafting { .. } => {
            NOT_YET.into()
        }
        state => record
            .reason
            .clone()
            .unwrap_or_else(|| format!("The draft is {}.", state.named().name())),
    }
}

impl Desk<'_> {
    pub fn leave(&self, run: &RunId, machine: MachineId) -> Result<Result<(), String>, LeaseLost> {
        self.guard.check()?;
        let record = match self.record(run) {
            Ok(record) => record,
            Err(reason) => return Ok(Err(reason)),
        };
        if !matches!(record.state, DirectorState::Drafted | DirectorState::Held) {
            return Ok(Err(not_sendable(&record)));
        }
        let left = Move {
            decision: Some(DirectorDecision::Left { machine }),
            ..Move::to(DirectorState::Left)
        };
        Ok(self
            .decide(run, record.state.named(), left, |record| {
                self.told(run, DirectorEventKind::DraftLeft, record)
            })?
            .map(drop))
    }

    pub fn send(
        &self,
        run: &RunId,
        events: &[RunEvent],
        machine: MachineId,
        name: &str,
    ) -> Result<Result<(), NotSent>, LeaseLost> {
        self.send_as(run, events, machine, name, None)
    }

    pub fn send_edited(
        &self,
        run: &RunId,
        events: &[RunEvent],
        machine: MachineId,
        name: &str,
        text: &str,
    ) -> Result<Result<(), NotSent>, LeaseLost> {
        self.send_as(run, events, machine, name, Some(text))
    }

    fn send_as(
        &self,
        run: &RunId,
        events: &[RunEvent],
        machine: MachineId,
        name: &str,
        edited: Option<&str>,
    ) -> Result<Result<(), NotSent>, LeaseLost> {
        self.guard.check()?;
        let record = match self.record(run) {
            Ok(record) => record,
            Err(reason) => return Ok(Err(reason.into())),
        };
        if !matches!(record.state, DirectorState::Drafted | DirectorState::Held) {
            return Ok(Err(not_sendable(&record).into()));
        }
        let Some(draft) = record.draft.clone() else {
            return Ok(Err(not_sendable(&record).into()));
        };
        let edited = match (edited.map(str::trim), &draft) {
            (None, _) => None,
            (Some(text), DirectorDraft::Answer { text: drafted, .. }) if text == drafted.trim() => {
                None
            }
            (Some(text), DirectorDraft::Answer { .. }) => match trimmed_edit(text) {
                Some(text) => Some(text.to_owned()),
                None => return Ok(Err(edit_length().into())),
            },
            (Some(_), DirectorDraft::Retry { .. }) => {
                return Ok(Err(NO_TEXT_TO_EDIT.to_owned().into()));
            }
        };
        let Some(_flight) = self.sending.hold(self.me, run) else {
            return Ok(Err(BEING_SENT.to_owned().into()));
        };
        if let Err(reason) = self.gate(&record.stop) {
            return Ok(Err(reason.into()));
        }
        let decision = match &edited {
            Some(text) => DirectorDecision::SentEdited {
                machine,
                text: text.clone(),
            },
            None => DirectorDecision::Sent { machine },
        };
        let sending = Move {
            decision: Some(decision),
            ..Move::to(DirectorState::Sending)
        };
        let sending = match self.decide(run, record.state.named(), sending, |_| None)? {
            Ok(sending) => sending,
            Err(reason) => return Ok(Err(reason.into())),
        };
        let sent = director::Sent::Person { machine: name };
        let body = match (&edited, &draft) {
            (Some(text), _) => director::comment(
                run.issue(),
                run.attempt(),
                &self.tracker.hide(text),
                &[],
                &director::Sent::EditedByPerson { machine: name },
            ),
            (
                None,
                DirectorDraft::Answer {
                    text, learnings, ..
                },
            ) => {
                let learnings: Vec<director::Learning> = learnings
                    .iter()
                    .map(|learning| director::Learning {
                        number: learning.number,
                        text: learning.text.clone(),
                    })
                    .collect();
                director::comment(run.issue(), run.attempt(), text, &learnings, &sent)
            }
            (None, DirectorDraft::Retry { reason, .. }) => {
                director::retry_comment(run.issue(), run.attempt(), reason, &sent)
            }
        };
        let Ok(no_answer) = self.post(&sending, events, &body) else {
            return Ok(Err(NotSent::Unanswered(format!(
                "{POST_UNKNOWN} This machine lost the lease of {}.",
                self.repo
            ))));
        };
        match self.record(run) {
            Ok(record) if record.state == DirectorState::Dead && record.comment.is_some() => {
                let reason = record.reason.clone();
                let reason = reason.unwrap_or_else(|| not_sendable(&record));
                Ok(Err(NotSent::Unanswered(format!(
                    "{POSTED_NOT_READIED} {reason}"
                ))))
            }
            Ok(record) if matches!(record.state, DirectorState::Drafted | DirectorState::Dead) => {
                if let Some(error) = no_answer {
                    return Ok(Err(NotSent::Unanswered(format!("{POST_UNSEEN} {error}"))));
                }
                let reason = record.reason.clone();
                Ok(Err(reason.unwrap_or_else(|| not_sendable(&record)).into()))
            }
            Ok(record) if record.state == DirectorState::Sending => {
                Ok(Err(NotSent::Unanswered(match record.reason {
                    Some(reason) => format!("{POST_UNKNOWN} {reason}"),
                    None => POST_UNKNOWN.into(),
                })))
            }
            _ => Ok(Ok(())),
        }
    }

    pub fn send_held(
        &self,
        run: &RunId,
        events: &[RunEvent],
        gate_in_ci: bool,
    ) -> Result<(), LeaseLost> {
        if !self
            .record(run)
            .is_ok_and(|record| record.state == DirectorState::Held)
        {
            return Ok(());
        }
        let Some(_flight) = self.sending.hold(self.me, run) else {
            return Ok(());
        };
        self.guard.check()?;
        let Ok(record) = self.record(run) else {
            return Ok(());
        };
        let from = DirectorState::Held;
        if record.state != from {
            return Ok(());
        }
        let Some(DirectorDraft::Retry {
            reason: retry,
            checks,
            ..
        }) = record.draft.clone()
        else {
            self.settle(run, &from, Move::to(DirectorState::Drafted), None)?;
            return Ok(());
        };
        let sends = matches!(
            record.stop,
            DirectorStop::StuckRetry { mode } if director_sends(mode, self.settings)
        );
        if self.settings.paused || !sends {
            let reason = if self.settings.paused {
                Some(PAUSED.to_owned())
            } else if self.settings.stuck_retry == StuckRetryMode::Off {
                Some(KIND_OFF.to_owned())
            } else {
                None
            };
            self.settle(run, &from, Move::to(DirectorState::Drafted), reason)?;
            return Ok(());
        }
        if let Err(reason) = self.gate(&record.stop) {
            self.settle(run, &from, Move::to(from.clone()), Some(reason))?;
            return Ok(());
        }
        if !checks.is_empty() {
            let (branch, passed) = self.passed_on_default(run, &checks, gate_in_ci);
            if !passed {
                let waits = waits_for(&checks, branch.as_deref());
                self.settle(run, &from, Move::to(from.clone()), Some(waits))?;
                return Ok(());
            }
        }
        match self.read(&record, events, None) {
            Ok(Read::Holds | Read::Landed) => {}
            Ok(Read::Dead(reason)) => {
                self.settle(
                    run,
                    &from,
                    Move::to(DirectorState::Dead),
                    Some(reason.into()),
                )?;
                return Ok(());
            }
            Err(reason) => {
                self.settle(run, &from, Move::to(from.clone()), Some(reason))?;
                return Ok(());
            }
        }
        let sending = Move {
            decision: Some(DirectorDecision::Director),
            ..Move::to(DirectorState::Sending)
        };
        let Ok(sending) = self.decide(run, from.named(), sending, |_| None)? else {
            return Ok(());
        };
        let body =
            director::retry_comment(run.issue(), run.attempt(), &retry, &director::Sent::Nobody);
        self.post(&sending, events, &body).map(|_| ())
    }

    fn passed_on_default(
        &self,
        run: &RunId,
        checks: &[String],
        gate_in_ci: bool,
    ) -> (Option<String>, bool) {
        let branch = match self.tracker.default_branch(self.repo) {
            Ok(branch) => branch,
            Err(error) => {
                tracing::warn!(
                    repo = %self.repo,
                    run = %run,
                    "factory: the default branch a held retry waits on could not be read, so it waits this pass: {error}"
                );
                return (None, false);
            }
        };
        let read = self.tracker.branch_tip(self.repo, &branch).and_then(|tip| {
            read_required_checks(self.tracker, self.repo, &tip, checks, gate_in_ci)
        });
        let read = match read {
            Ok(read) => read,
            Err(error) => {
                tracing::warn!(
                    repo = %self.repo,
                    run = %run,
                    "factory: the checks a held retry waits for could not be read, so it waits this pass: {error}"
                );
                return (Some(branch), false);
            }
        };
        let passed = checks.iter().all(|name| {
            read.iter()
                .any(|check| check.name == *name && check.state == CheckState::Passed)
        });
        (Some(branch), passed)
    }

    pub fn carry_on(&self, run: &RunId, events: &[RunEvent]) -> Result<(), LeaseLost> {
        let carried = |record: &DirectorRecord| {
            matches!(
                record.state,
                DirectorState::Sending | DirectorState::Posted | DirectorState::Readied { .. }
            )
        };
        if !self.record(run).is_ok_and(|record| carried(&record)) {
            return Ok(());
        }
        let Some(_flight) = self.sending.hold(self.me, run) else {
            return Ok(());
        };
        self.guard.check()?;
        let Ok(record) = self.record(run) else {
            return Ok(());
        };
        match record.state {
            DirectorState::Sending => {
                let poster = match self.tracker.director_poster() {
                    Ok(poster) => poster,
                    Err(no) => {
                        let reason = self.no_poster(no);
                        self.settle(
                            run,
                            &record.state,
                            Move::to(DirectorState::Sending),
                            Some(reason),
                        )?;
                        return Ok(());
                    }
                };
                if let Some(posted) = self.found(&record, &*poster)? {
                    self.label(&posted, events)?;
                }
                Ok(())
            }
            DirectorState::Posted | DirectorState::Readied { .. } => self.label(&record, events),
            _ => Ok(()),
        }
    }

    fn post(
        &self,
        sending: &DirectorRecord,
        events: &[RunEvent],
        body: &str,
    ) -> Result<Option<String>, LeaseLost> {
        let run = &sending.run;
        let from = DirectorState::Sending;
        let poster = match self.gate(&sending.stop) {
            Ok(poster) => poster,
            Err(reason) => {
                self.settle(run, &from, Move::to(DirectorState::Drafted), Some(reason))?;
                return Ok(None);
            }
        };
        match self.read(sending, events, None) {
            Ok(Read::Holds | Read::Landed) => {}
            Ok(Read::Dead(reason)) => {
                self.settle(
                    run,
                    &from,
                    Move::to(DirectorState::Dead),
                    Some(reason.into()),
                )?;
                return Ok(None);
            }
            Err(reason) => {
                self.settle(run, &from, Move::to(DirectorState::Drafted), Some(reason))?;
                return Ok(None);
            }
        }
        let Some(sending) = &self.settle(
            run,
            &from,
            Move {
                posted_by: Some(poster.login().to_owned()),
                apps: self.authors.bots.clone(),
                ..Move::to(DirectorState::Sending)
            },
            None,
        )?
        else {
            return Ok(None);
        };
        self.guard.check()?;
        let posted = match poster.post_comment(self.repo, run.issue(), body) {
            Ok(url) => self.settle(
                run,
                &from,
                Move {
                    comment: Some(url),
                    ..Move::to(DirectorState::Posted)
                },
                None,
            )?,
            Err(error) => {
                tracing::warn!(
                    repo = %self.repo,
                    run = %run,
                    "factory: the director's answer was not posted: {}",
                    self.tracker.hide(&error.to_string())
                );
                let found = self.found(sending, &*poster)?;
                if found.is_none() && error.gave_no_answer() {
                    return Ok(Some(self.tracker.hide(&error.to_string())));
                }
                found
            }
        };
        if let Some(posted) = posted {
            self.label(&posted, events)?;
        }
        Ok(None)
    }

    fn found(
        &self,
        sending: &DirectorRecord,
        poster: &dyn DirectorPoster,
    ) -> Result<Option<DirectorRecord>, LeaseLost> {
        let run = &sending.run;
        let from = DirectorState::Sending;
        let comments = match poster.issue_comments(self.repo, run.issue()) {
            Ok(comments) => comments,
            Err(error) => {
                let reason = self.tracker.hide(&error.to_string());
                self.settle(run, &from, Move::to(DirectorState::Sending), Some(reason))?;
                return Ok(None);
            }
        };
        let known = authors_of(self.authors.clone(), sending);
        let found = comments
            .iter()
            .rev()
            .find(|comment| posted_for(comment, sending, &known, poster.login()));
        match found {
            Some(comment) => {
                let url = issue_comment_name(self.repo, run.issue(), comment.id);
                let posted = Move {
                    comment: Some(url),
                    ..Move::to(DirectorState::Posted)
                };
                self.settle(run, &from, posted, None)
            }
            None => {
                let unknown = comments
                    .iter()
                    .any(|comment| self.may_be_the_app_s(comment, sending));
                let (to, reason) = if unknown {
                    (DirectorState::Sending, APP_UNKNOWN)
                } else {
                    (DirectorState::Drafted, NOT_REACHED)
                };
                self.settle(run, &from, Move::to(to), Some(reason.into()))?;
                Ok(None)
            }
        }
    }

    fn label(&self, record: &DirectorRecord, events: &[RunEvent]) -> Result<(), LeaseLost> {
        let run = &record.run;
        let from = record.state.clone();
        let poster = match self.gate(&record.stop) {
            Ok(poster) => poster,
            Err(reason) => {
                self.settle(run, &from, Move::to(from.clone()), Some(reason))?;
                return Ok(());
            }
        };
        match self.read(record, events, Some(poster.login())) {
            Ok(Read::Holds) => {}
            Ok(Read::Landed) => {
                if record.reason.is_some() {
                    self.settle(run, &from, Move::to(from.clone()), None)?;
                }
                return Ok(());
            }
            Ok(Read::Dead(reason)) => {
                self.settle(
                    run,
                    &from,
                    Move::to(DirectorState::Dead),
                    Some(reason.into()),
                )?;
                return Ok(());
            }
            Err(reason) => {
                self.settle(run, &from, Move::to(from.clone()), Some(reason))?;
                return Ok(());
            }
        }
        let readied = DirectorState::Readied {
            attempt: run.attempt() + 1,
        };
        let reason = record.reason.clone().filter(|_| from == readied);
        let moving = Move {
            posted_by: Some(poster.login().to_owned()),
            apps: self.authors.bots.clone(),
            ..Move::to(readied.clone())
        };
        if self.settle(run, &from, moving, reason.clone())?.is_none() {
            return Ok(());
        }
        self.guard.check()?;
        match poster.move_label(
            self.repo,
            run.issue(),
            stop_label(&record.stop),
            State::Ready,
        ) {
            Ok(()) => {
                if reason.is_some() {
                    self.settle(run, &readied, Move::to(readied.clone()), None)?;
                }
            }
            Err(error) => {
                let landed = self
                    .tracker
                    .issue(self.repo, run.issue())
                    .is_ok_and(|detail| !detail.closed && detail.state == Some(State::Ready));
                let reason = (!landed).then(|| self.tracker.hide(&error.to_string()));
                self.settle(run, &readied, Move::to(readied.clone()), reason)?;
            }
        }
        Ok(())
    }

    fn gate(&self, stop: &DirectorStop) -> Result<Arc<dyn DirectorPoster>, String> {
        if self.settings.paused {
            return Err(PAUSED.into());
        }
        let off = match stop {
            DirectorStop::NeedsInfo { .. } => self.settings.needs_info == NeedsInfoMode::Off,
            DirectorStop::StuckRetry { .. } => self.settings.stuck_retry == StuckRetryMode::Off,
        };
        if off {
            return Err(KIND_OFF.into());
        }
        self.tracker
            .director_poster()
            .map_err(|no| self.no_poster(no))
    }

    fn no_poster(&self, no: NoPoster) -> String {
        match no {
            NoPoster::Never(reason) | NoPoster::Missing(reason) => self.tracker.hide(&reason),
            NoPoster::Later(error) => self.tracker.hide(&error.to_string()),
        }
    }

    fn may_be_the_app_s(&self, comment: &IssueComment, record: &DirectorRecord) -> bool {
        let run = &record.run;
        self.authors.bots.is_empty()
            && record.posted_by.is_none()
            && comment.author.as_deref().is_some_and(is_app_login)
            && director::read_comment(&comment.body, run.issue(), run.attempt())
    }

    fn read(
        &self,
        record: &DirectorRecord,
        events: &[RunEvent],
        own: Option<&str>,
    ) -> Result<Read, String> {
        let run = &record.run;
        let issue = run.issue();
        let hidden = |error: TrackerError| self.tracker.hide(&error.to_string());
        let detail = self.tracker.issue(self.repo, issue).map_err(hidden)?;
        let readied = matches!(record.state, DirectorState::Readied { .. });
        if readied && !detail.closed && detail.state == Some(State::Ready) {
            return Ok(Read::Landed);
        }
        if detail.closed || detail.state != Some(stop_label(&record.stop)) {
            return Ok(Read::Dead(LABEL_GONE));
        }
        let of_issue = self
            .records
            .issue_events(self.repo, issue)
            .map_err(|error| self.tracker.hide(&error.to_string()))?;
        if of_issue
            .iter()
            .any(|event| event.run.attempt() > run.attempt())
        {
            return Ok(if readied {
                Read::Landed
            } else {
                Read::Dead(NEWER_RUN)
            });
        }
        if matches!(record.stop, DirectorStop::StuckRetry { .. }) {
            let names = names_of(&of_issue);
            for pr in names.prs {
                let pull = self.tracker.pull_request(self.repo, pr).map_err(hidden)?;
                if pull.is_some_and(|pull| pull.merged) {
                    return Ok(Read::Dead(MERGED));
                }
            }
            for branch in names.branches {
                if self
                    .tracker
                    .branch_merged(self.repo, &branch)
                    .map_err(hidden)?
                {
                    return Ok(Read::Dead(MERGED));
                }
            }
        }
        let above = stop_above(events, &record.stop);
        let opener = stop_opener(&record.stop);
        let comments = self
            .tracker
            .issue_comments(self.repo, issue)
            .map_err(hidden)?;
        let known = authors_of(self.authors.clone(), record);
        let Some(stop) = newest_opening(own_among(&comments, &known), opener, above) else {
            let by_apps = comments
                .iter()
                .filter(|comment| comment.author.as_deref().is_some_and(is_app_login))
                .filter_map(marked);
            if known.bots.is_empty() && newest_opening(by_apps, opener, above).is_some() {
                return Err(STOP_APP_UNKNOWN.into());
            }
            return Ok(Read::Dead(NO_STOP_COMMENT));
        };
        let passes = |comment: &IssueComment| {
            if director::read_comment(&comment.body, issue, run.attempt()) {
                own.is_some_and(|login| posted_for(comment, record, &known, login))
            } else {
                known.is_own_comment(comment.author.as_deref()) && is_factory_comment(&comment.body)
            }
        };
        if comments
            .iter()
            .any(|comment| comment.id > stop.id && !passes(comment))
        {
            return Ok(Read::Dead(COMMENTED));
        }
        let claimed = RunIssue::new(self.tracker, self.repo, issue)
            .claimed()
            .map_err(hidden)?;
        let (title, body) = match &claimed {
            Some(claimed) => (&claimed.title, &claimed.body),
            None => (&detail.title, &detail.body),
        };
        if sha256(title) != record.title_digest || sha256(body) != record.body_digest {
            return Ok(Read::Dead(TEXT_CHANGED));
        }
        let check = self
            .tracker
            .text_check(
                self.repo,
                issue,
                &record.approved_at,
                self.instructors,
                &known.bots,
            )
            .map_err(hidden)?;
        match check {
            TextCheck::Unchanged => Ok(Read::Holds),
            TextCheck::Changed | TextCheck::Unjudged => Ok(Read::Dead(APPROVAL_GONE)),
        }
    }

    fn record(&self, run: &RunId) -> Result<DirectorRecord, String> {
        match self.records.read(run) {
            Ok(Some(held)) => Ok(held.record),
            Ok(None) => Err(NO_RECORD.into()),
            Err(error) => Err(self.tracker.hide(&error.to_string())),
        }
    }

    fn decide(
        &self,
        run: &RunId,
        from: DirectorStateName,
        to: Move,
        tell: impl Fn(&DirectorRecord) -> Option<Happened>,
    ) -> Result<Result<DirectorRecord, String>, LeaseLost> {
        self.guard.check()?;
        Ok(self
            .records
            .move_telling(run, from, to, tell)
            .map_err(|error| match error {
                DirectorRecordError::NotIn { .. } | DirectorRecordError::Decided { .. } => {
                    match self.record(run) {
                        Ok(record) => not_sendable(&record),
                        Err(reason) => reason,
                    }
                }
                error => self.tracker.hide(&error.to_string()),
            }))
    }

    fn settle(
        &self,
        run: &RunId,
        from: &DirectorState,
        to: Move,
        reason: Option<String>,
    ) -> Result<Option<DirectorRecord>, LeaseLost> {
        self.guard.check()?;
        let to = Move {
            reason: reason.map(|reason| self.tracker.hide(&reason)),
            ..to
        };
        if to.to == *from
            && to.comment.is_none()
            && to.decision.is_none()
            && let Ok(Some(held)) = self.records.read(run)
            && held.record.state == *from
            && held.record.reason == to.reason
            && (to.posted_by.is_none() || held.record.posted_by == to.posted_by)
            && to.apps.iter().all(|app| names_app(&held.record.apps, app))
        {
            return Ok(Some(held.record));
        }
        let sent = |record: &DirectorRecord| {
            (*from == DirectorState::Sending && record.state == DirectorState::Posted)
                .then(|| self.sent(run, record))
                .flatten()
        };
        match self.records.move_telling(run, from.named(), to, sent) {
            Ok(record) => Ok(Some(record)),
            Err(error) => {
                tracing::warn!(
                    repo = %self.repo,
                    run = %run,
                    "factory: the director record was not moved: {error}"
                );
                Ok(None)
            }
        }
    }

    fn sent(&self, run: &RunId, record: &DirectorRecord) -> Option<Happened> {
        let Some(DirectorDecision::SentEdited { text, .. }) = &record.decision else {
            return self.told(run, DirectorEventKind::DraftSent, record);
        };
        Some(Happened {
            project: Some(self.project),
            issue: Some(run.issue()),
            run: Some(run.clone()),
            event: DirectorEventKind::DraftEdited,
            text: text.clone(),
            work: None,
        })
    }

    fn told(
        &self,
        run: &RunId,
        event: DirectorEventKind,
        record: &DirectorRecord,
    ) -> Option<Happened> {
        let draft = record.draft.as_ref()?;
        Some(happened(self.project, run, event, draft))
    }
}

fn posted_for(
    comment: &IssueComment,
    record: &DirectorRecord,
    known: &FactoryIdentity,
    poster: &str,
) -> bool {
    let run = &record.run;
    let author = comment.author.as_deref();
    let recorded = record.comment.as_deref().is_some_and(|recorded| {
        recorded == issue_comment_name(run.repo(), run.issue(), comment.id)
            || recorded
                .rsplit_once("#issuecomment-")
                .is_some_and(|(_, id)| id == comment.id.to_string())
    });
    (recorded
        || known.is_own_comment(author)
        || author.is_some_and(|author| author.eq_ignore_ascii_case(poster)))
        && director::read_comment(&comment.body, run.issue(), run.attempt())
}

pub fn refusal(director: &str, logins: &[String], instructors: &[String]) -> Option<String> {
    if director.is_empty() {
        return None;
    }
    crate::factory::config::director_refusal(director, logins, instructors)
        .map(|refusal| refusal.to_string())
}

pub trait Reach: Send + Sync {
    fn tracker(&self, watched: &crate::factory::Watched, hide: Hider) -> Option<Hiding>;
    fn bot(&self, owner: &str) -> Option<String>;
}

impl Reach for crate::factory::Trackers {
    fn tracker(&self, watched: &crate::factory::Watched, hide: Hider) -> Option<Hiding> {
        let (gh, _) = crate::factory::Trackers::tracker(self, &watched.repo, &watched.logins)?;
        Some(
            Hiding::new(Arc::new(gh), hide)
                .with_director_poster(self.director_posting(&watched.repo, &watched.logins)),
        )
    }

    fn bot(&self, owner: &str) -> Option<String> {
        crate::factory::Trackers::bot(self, owner)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked<'n> {
    Send { name: &'n str },
    Edited { name: &'n str, text: &'n str },
    Leave,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    Conflict(String),
    Unavailable(String),
    Upstream(String),
    Unanswered(String),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotSent {
    Refused(String),
    Unanswered(String),
}

impl From<String> for NotSent {
    fn from(reason: String) -> Self {
        NotSent::Refused(reason)
    }
}

pub struct Counter<'a> {
    pub me: MachineId,
    pub sending: &'a Sending,
    pub store: &'a Arc<Mutex<Store>>,
    pub leases: &'a crate::factory::Leases,
    pub reach: &'a dyn Reach,
    pub hide: Hider,
}

impl Counter<'_> {
    pub fn act(&self, run: &RunId, asked: Asked<'_>, machine: MachineId) -> Result<(), Refused> {
        let hide = &self.hide;
        let repo = run.repo();
        let settings = lock(self.store)
            .settings()
            .map_err(|error| Refused::Failed(hide(&error.to_string())))?;
        let Some(watched) = crate::factory::watched(&settings)
            .into_iter()
            .find(|watched| watched.repo.eq_ignore_ascii_case(repo))
        else {
            return Err(Refused::Conflict(format!(
                "no project whose factory is on works {repo}, so nothing was changed"
            )));
        };
        let Some((guard, generation)) = self
            .leases
            .of_repo(repo)
            .and_then(|(_, leased)| leased.holding())
        else {
            return Err(Refused::Conflict(format!(
                "this machine does not hold the lease of {repo}, so nothing was changed; try again"
            )));
        };
        let Some(tracker) = self.reach.tracker(&watched, hide.clone()) else {
            return Err(Refused::Unavailable(format!(
                "this machine holds no GitHub login of {repo}, so nothing was changed"
            )));
        };
        let instructors = match crate::factory::config::instructors(&tracker, &watched.repo) {
            Ok(Ok(instructors)) => instructors,
            Ok(Err(reason)) => {
                return Err(Refused::Conflict(hide(&format!(
                    "the factory config of {repo} could not be read, so nothing was changed: {reason}"
                ))));
            }
            Err(error) => {
                return Err(Refused::Upstream(hide(&format!(
                    "the factory config of {repo} could not be read, so nothing was changed: {error}"
                ))));
            }
        };
        let owner = crate::factory::repo_owner(repo);
        let ledger = crate::factory::ledger::Ledger::new(
            self.store.clone(),
            self.me,
            generation,
            hide.clone(),
        );
        let records = ledger.director_records();
        let desk = Desk {
            project: watched.project,
            repo: &watched.repo,
            me: self.me,
            sending: self.sending,
            guard: &*guard,
            tracker: &tracker,
            records: &records,
            settings: &settings.director,
            instructors: &instructors,
            authors: authors(
                FactoryIdentity {
                    logins: watched.logins.clone(),
                    bots: self.reach.bot(owner).into_iter().collect(),
                },
                &watched.director,
            ),
        };
        let decided = match asked {
            Asked::Leave => desk
                .leave(run, machine)
                .map(|left| left.map_err(NotSent::Refused)),
            Asked::Send { name } => {
                let events = ledger
                    .read(run)
                    .map_err(|error| Refused::Failed(hide(&error.to_string())))?;
                desk.send(run, &events, machine, name)
            }
            Asked::Edited { name, text } => {
                let events = ledger
                    .read(run)
                    .map_err(|error| Refused::Failed(hide(&error.to_string())))?;
                desk.send_edited(run, &events, machine, name, text)
            }
        };
        match decided {
            Ok(Ok(())) => Ok(()),
            Ok(Err(NotSent::Unanswered(reason))) => Err(Refused::Unanswered(hide(&reason))),
            Ok(Err(NotSent::Refused(reason))) => Err(Refused::Conflict(hide(&reason))),
            Err(_) => Err(Refused::Conflict(format!(
                "this machine lost the lease of {repo}, so the draft was left as it stood; try again"
            ))),
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod an_issue_key_with_a_prefix {
    use super::*;
    use foundry_proto::factory::IssueKey;

    fn found(recorded: &str, id: u64) -> bool {
        let run = RunId::new("acme/site", "ISS-123".parse::<IssueKey>().unwrap(), 2).unwrap();
        let comment = IssueComment {
            id,
            author: Some("renamed".into()),
            body: format!("An answer.\n\n{}", director::marker(run.issue(), 2)),
            created_at: "2026-07-26T10:00:00Z".into(),
        };
        let record = DirectorRecord {
            run,
            generation: 1,
            stop: DirectorStop::NeedsInfo {
                mode: NeedsInfoMode::Draft,
            },
            title_digest: String::new(),
            body_digest: String::new(),
            approved_at: String::new(),
            approved_by: String::new(),
            state: DirectorState::Posted,
            reason: None,
            draft: None,
            comment: Some(recorded.into()),
            decision: None,
            decided: None,
            posted_by: None,
            apps: Vec::new(),
            refused_label: None,
        };
        let nobody = FactoryIdentity {
            logins: Vec::new(),
            bots: Vec::new(),
        };
        posted_for(&comment, &record, &nobody, "director")
    }

    #[test]
    fn finds_the_recorded_comment_by_the_name_it_was_kept_under() {
        assert!(found("comment 42 on ISS-123", 42));
        assert!(!found("comment 42 on ISS-123", 2));
        assert!(!found("comment 42 on ISS-12", 42));
    }
}
