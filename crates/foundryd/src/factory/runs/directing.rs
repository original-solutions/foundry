use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use foundry_proto::director_thread::{DirectorEventKind, DirectorWork};
use foundry_proto::factory::{
    DirectorCitation, DirectorDecision, DirectorDraft, DirectorRecord, DirectorState,
    DirectorStateName, DirectorStop, HeldAnswer, HeldCitation, HeldDraft, HeldDraftKind,
    HeldLearning, HeldRetry, HostKind, RunEvent, RunId,
};
use foundry_proto::ids::{MachineId, ProjectId, WorkspaceId};
use foundry_proto::messages::CREATE_LOGIN_SINCE;
use foundry_proto::settings::{DirectorSettings, NeedsInfoMode, SharedSettings, StuckRetryMode};

use super::gating::UNSEEN_PASSES;
use super::gating::read_required_checks;
use super::progress::{Seen, read_progress, run_names};
use super::{RunProject, StuckCode, StuckStop};
use crate::factory::director;
use crate::factory::director_records::{
    DirectorRecordError, DirectorRecords, Move, New, add_app, is_app_login, names_app,
};
use crate::factory::director_thread::Happened;
use crate::factory::gate;
use crate::factory::github::read::is_factory_comment;
use crate::factory::github::{
    CheckState, CheckStatus, Commenting, DirectorPoster, FactoryIdentity, Hider, Hiding,
    IssueComment, IssueSnapshot, NoPoster, PullRequest, Tracker, TrackerError, marked,
    newest_opening, own_among,
};
use crate::factory::ledger::Ledger;
use crate::factory::ledger::events::{Event, names};
use crate::factory::ledger::steps::Step;
use crate::factory::lifecycle::State;
use crate::factory::lifecycle::approval::TextCheck;
use crate::factory::placing;
use crate::factory::receipt;
use crate::factory::stuck_rounds::{self, Ending};
use crate::factory::text::sha256;
use crate::factory::worker::{
    CreateWorkspace, DirectorCitation as Cited, DirectorComment, DirectorPullRequest, DirectorRead,
    DirectorRequest, DirectorResult, DirectorStart, DirectorState as Reading, FleetView, Guard,
    LeaseLost, Target, Worker, WorkerError,
};
use crate::store::factory::StoredDirector;
use crate::store::{Store, StoreError};
use crate::workspaces::{Checkout, FactoryTag, Setup};

pub const NO_CRITERIA_CAUSE: &str = "no-acceptance-criteria";
pub const REVIEW_KIND: &str = "review";

pub const UNAPPROVED: &str = "This run has no recorded approval.";
pub const NO_CRITERIA: &str =
    "The issue has no acceptance criteria, and a comment cannot add them.";
pub const REVIEWED: &str = "The run stopped after a review sent it back.";
pub const ANSWERED: &str = "The Director has already posted its answers on this issue.";
pub const ON_VIMS: &str = "The run was built on a Vims host.";
pub const PAUSED: &str = "The Director is paused.";
pub const LEFT_LABEL: &str = "The issue left factory:needs-info before a draft was made.";
pub const NEWER: &str = "A newer run of the issue started before a draft was made.";
pub const NO_SLOT: &str = "Waits for a free gate slot.";
pub const BUSY: &str = "No machine is free to run the director session: ";
pub const MACHINES_PAUSED: &str = "Every machine that can take it is paused: ";
pub const NO_MACHINE: &str = "No machine can run the director session.";
pub const NO_ANSWER: &str = "The director session ended with no answer.";
pub const TIMED_OUT: &str = "The director session was stopped after 30 minutes.";
pub const TIMED_OUT_CODE: &str = "timed-out";
pub const WROTE: &str = "The director session wrote in its workspace.";
pub const LEFT_DRAFTING: &str = "The issue left factory:needs-info before the draft was ready.";
pub const NOT_REACHED: &str = "The post did not reach GitHub. Send again.";
pub const APP_UNKNOWN: &str = "A GitHub App posted the Director's comment, and this machine could not read whether it is the project's own App. It looks again on the next pass.";
pub const KIND_OFF: &str = "The Director is off for this kind of stop.";
pub const LABEL_GONE: &str = "The issue no longer carries the stop's label.";
pub const COMMENTED: &str = "Someone commented on the issue after the factory's stop comment.";
pub const TEXT_CHANGED: &str = "The issue's title or body changed after the draft was made.";
pub const APPROVAL_GONE: &str = "The issue's approval no longer holds.";
pub const NO_STOP_COMMENT: &str = "The factory's stop comment is not on the issue.";
pub const STOP_APP_UNKNOWN: &str = "A GitHub App posted the stop comment, and this machine could not read whether it is the project's own App.";
pub const NEWER_RUN: &str = "A newer run of the issue has started.";
pub const MERGED: &str = "A pull request of one of the issue's runs has merged.";
pub const NO_RECORD: &str = "This stop has no director draft.";
pub const WAS_LEFT: &str = "The draft was left.";
pub const BEING_SENT: &str = "The answer is being sent.";
pub const NO_TEXT_TO_EDIT: &str = "a retry has no text to edit, so nothing was sent";

pub fn edit_length() -> String {
    format!(
        "text must be 1 to {} characters after trimming, so nothing was sent",
        director::ANSWER_LIMIT
    )
}

pub fn trimmed_edit(text: &str) -> Option<&str> {
    let text = text.trim();
    (1..=director::ANSWER_LIMIT)
        .contains(&text.chars().count())
        .then_some(text)
}
pub const SENT: &str = "The answer has already been sent.";
pub const NOT_YET: &str = "The answer is not drafted yet.";
pub const POST_UNKNOWN: &str =
    "The post's result is not known yet; a pass will look for it on the issue.";
pub const SERVER_FAILED: &str =
    "The model's server failed on this run's request. Not this run's fault.";
pub const LEFT_STUCK: &str = "The issue left factory:stuck before the retry was sent.";
pub const NEWER_RETRY: &str = "A newer run of the issue started before the retry was sent.";
const NOT_ITS_FAULT: &str = "Not this run's fault.";
const SERVER_ERROR: &str = "server_error";

pub struct Checks<'a> {
    pub required: &'a [String],
    pub in_ci: bool,
}

const NEVER_RETRIED: [StuckCode; 8] = [
    StuckCode::StopRequested,
    StuckCode::ReviewNoProgress,
    StuckCode::ReviewNoChange,
    StuckCode::ArbiterUnsure,
    StuckCode::ArbiterCouldNotRule,
    StuckCode::ArbiterRuledAgain,
    StuckCode::GateNoChange,
    StuckCode::GateCouldNotRun,
];

fn never_retried(seen: &Seen, code: &StuckCode) -> bool {
    !super::retryable(seen)
        || seen.approved_at.is_none()
        || Target::claimed_host(seen.machine.as_deref()) == Some(HostKind::Vims)
        || seen.stop_requested
        || NEVER_RETRIED.contains(code)
}

pub fn classify<T: Tracker + ?Sized>(
    tracker: &T,
    repo: &str,
    run: &RunId,
    seen: &Seen,
    checks: &Checks<'_>,
) -> Result<Option<DirectorDraft>, TrackerError> {
    let Some(decision) = seen
        .stuck_stop
        .as_deref()
        .and_then(|raw| serde_json::from_str::<StuckStop>(raw).ok())
    else {
        return Ok(None);
    };
    if never_retried(seen, &decision.code) {
        return Ok(None);
    }
    if decision.code == StuckCode::SessionApiError
        && decision.stop.api_error.as_deref() == Some(SERVER_ERROR)
    {
        return Ok(Some(DirectorDraft::Retry {
            reason: SERVER_FAILED.into(),
            checks: Vec::new(),
            default_commit: None,
        }));
    }
    let reviewed = seen.sent_back_kind.as_deref() == Some(REVIEW_KIND);
    if reviewed || checks.required.is_empty() {
        return Ok(None);
    }
    let Some(head) = open_head(tracker, repo, run, seen)? else {
        return Ok(None);
    };
    let default = tracker.default_branch(repo)?;
    if head.base_ref != default {
        return Ok(None);
    }
    let on_head =
        read_required_checks(tracker, repo, &head.head_sha, checks.required, checks.in_ci)?;
    let failed: Vec<&String> = checks
        .required
        .iter()
        .filter(|name| failed_in(&on_head, name))
        .collect();
    if failed.is_empty() {
        return Ok(None);
    }
    let tip = tracker.branch_tip(repo, &default)?;
    let on_tip = read_required_checks(tracker, repo, &tip, checks.required, checks.in_ci)?;
    if !failed.iter().all(|name| failed_in(&on_tip, name)) {
        return Ok(None);
    }
    let short: String = tip.chars().take(7).collect();
    let mut reason: Vec<String> = failed
        .iter()
        .map(|name| format!("`{name}` is failing on `{default}` too, at `{short}`."))
        .collect();
    reason.push(NOT_ITS_FAULT.into());
    Ok(Some(DirectorDraft::Retry {
        reason: reason.join(" "),
        checks: failed.into_iter().cloned().collect(),
        default_commit: Some(tip),
    }))
}

fn failed_in(read: &[CheckStatus], name: &str) -> bool {
    read.iter()
        .any(|check| check.name == name && check.state == CheckState::Failed)
}

fn open_head<T: Tracker + ?Sized>(
    tracker: &T,
    repo: &str,
    run: &RunId,
    seen: &Seen,
) -> Result<Option<PullRequest>, TrackerError> {
    if let Some(reported) = &seen.last_pr
        && let Some(pull) = tracker.pull_request(repo, reported.pr)?
        && pull.open
    {
        return Ok(Some(pull));
    }
    let Some(branch) = seen
        .last_branch
        .as_deref()
        .or_else(|| super::progress::regate_branch(seen, run))
    else {
        return Ok(None);
    };
    for listed in tracker.open_pull_requests_on_head(repo, branch)? {
        if listed.cross_repository {
            continue;
        }
        if let Some(pull) = tracker.pull_request(repo, listed.number)?
            && pull.open
        {
            return Ok(Some(pull));
        }
    }
    Ok(None)
}

pub struct Stopped<'a> {
    pub seen: &'a Seen,
    pub held: Option<String>,
    pub answered: usize,
    pub answers_per_issue: u8,
}

pub fn left_for_person(stopped: &Stopped<'_>) -> Option<String> {
    let seen = stopped.seen;
    if seen.approved_at.is_none() {
        return Some(UNAPPROVED.into());
    }
    if seen.questions_cause.as_deref() == Some(NO_CRITERIA_CAUSE) {
        return Some(NO_CRITERIA.into());
    }
    if seen.sent_back_kind.as_deref() == Some(REVIEW_KIND) {
        return Some(REVIEWED.into());
    }
    if let Some(held) = &stopped.held {
        return Some(held.clone());
    }
    if stopped.answered >= usize::from(stopped.answers_per_issue) {
        return Some(ANSWERED.into());
    }
    if Target::claimed_host(seen.machine.as_deref()) == Some(HostKind::Vims) {
        return Some(ON_VIMS.into());
    }
    None
}

pub fn answered(records: &[StoredDirector]) -> usize {
    records
        .iter()
        .filter(|held| held.record.comment.is_some())
        .count()
}

pub fn waiting_reason(paused: bool, never: impl FnOnce() -> Option<String>) -> Option<String> {
    if paused {
        return Some(PAUSED.into());
    }
    never()
}

pub struct First<'a> {
    pub run: &'a RunId,
    pub mode: NeedsInfoMode,
    pub text: Option<(&'a str, &'a str)>,
    pub apps: &'a [String],
    pub seen: &'a Seen,
}

pub fn settle(
    records: &DirectorRecords,
    first: &First<'_>,
    state: DirectorState,
    reason: Option<String>,
) -> Result<bool, DirectorRecordError> {
    let Some(held) = records.read(first.run)? else {
        let Some((title, body)) = first.text else {
            return Ok(false);
        };
        records.write(New {
            run: first.run.clone(),
            stop: DirectorStop::NeedsInfo { mode: first.mode },
            title,
            body,
            approved_at: first.seen.approved_at.as_deref().unwrap_or_default(),
            approved_by: first.seen.approved_by.as_deref().unwrap_or_default(),
            apps: first.apps,
            state,
            reason: reason.as_deref(),
        })?;
        return Ok(true);
    };
    if records.holds(&held, &state, reason.as_deref()) {
        return Ok(false);
    }
    moved(records.move_to(
        first.run,
        DirectorStateName::Waiting,
        Move {
            reason,
            ..Move::to(state)
        },
    ))
}

pub fn bury(
    records: &DirectorRecords,
    run: &RunId,
    reason: &str,
) -> Result<bool, DirectorRecordError> {
    moved(records.move_to(
        run,
        DirectorStateName::Waiting,
        Move {
            reason: Some(reason.to_owned()),
            ..Move::to(DirectorState::Dead)
        },
    ))
}

fn moved(result: Result<DirectorRecord, DirectorRecordError>) -> Result<bool, DirectorRecordError> {
    match result {
        Ok(_) => Ok(true),
        Err(
            DirectorRecordError::Missing { .. }
            | DirectorRecordError::NotIn { .. }
            | DirectorRecordError::Superseded { .. },
        ) => Ok(false),
        Err(error) => Err(error),
    }
}

pub struct Rounds {
    pub stuck_rounds: u64,
    pub window_hours: u64,
    pub now_ms: u64,
}

pub struct Director<'a> {
    pub project: &'a RunProject,
    pub guard: &'a dyn Guard,
    pub ledger: &'a Ledger,
    pub tracker: &'a dyn Commenting,
    pub settings: &'a DirectorSettings,
    pub snapshot: Option<&'a IssueSnapshot>,
    pub endings: Vec<(u64, Option<Ending>)>,
    pub rounds: Rounds,
    pub never: OnceCell<Option<String>>,
    pub checks: Checks<'a>,
}

impl Director<'_> {
    pub fn waiting(&self, records: &[StoredDirector]) -> Vec<DirectorRecord> {
        records
            .iter()
            .map(|held| held.record.clone())
            .filter(waiting_on_the_label)
            .collect()
    }

    pub fn direct(&self, run: &RunId, seen: &Seen) -> Result<bool, LeaseLost> {
        let issue = run.issue();
        let read = self
            .ledger
            .director_records()
            .of_issue(&self.project.repo, issue)
            .and_then(|records| Ok((records, self.apps(seen)?)));
        let (records, apps) = match read {
            Ok(read) => read,
            Err(error) => {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: the issue's director records could not be read, so the stop is not directed this pass: {error}"
                );
                return Ok(false);
            }
        };
        let own = records.iter().find(|held| held.record.run == *run);
        if own.is_some_and(|held| held.record.state != DirectorState::Waiting) {
            return Ok(false);
        }
        let stopped = Stopped {
            seen,
            held: self.held(issue),
            answered: answered(&records),
            answers_per_issue: self.settings.answers_per_issue.get(),
        };
        let (state, reason) = match left_for_person(&stopped) {
            Some(reason) => (DirectorState::LeftForPerson, Some(reason)),
            None => (
                DirectorState::Waiting,
                waiting_reason(self.settings.paused, || self.never()),
            ),
        };
        let ready = state == DirectorState::Waiting && reason.is_none();
        if ready
            && own.is_some_and(|held| held.record.reason.as_deref().is_some_and(waits_for_room))
        {
            return Ok(true);
        }
        let text = if own.is_some() {
            None
        } else {
            match self.text(run) {
                Some(text) => Some(text),
                None => return Ok(false),
            }
        };
        let first = First {
            run,
            mode: self.settings.needs_info,
            text: text
                .as_ref()
                .map(|(title, body)| (title.as_str(), body.as_str())),
            apps: &apps,
            seen,
        };
        let reason = reason.map(|reason| self.tracker.hide(&reason));
        let records = self.records()?;
        if let Err(error) = settle(&records, &first, state, reason) {
            tracing::warn!(
                project = %self.project.id,
                run = %run,
                "factory: the stop's director record was not written: {error}"
            );
        }
        Ok(ready)
    }

    pub fn sweep(
        &self,
        waiting: &[DirectorRecord],
        labelled: &BTreeSet<u64>,
        newest: &BTreeMap<u64, &RunId>,
    ) -> Result<(), LeaseLost> {
        for record in waiting {
            let issue = record.run.issue();
            let reason = if !labelled.contains(&issue) {
                LEFT_LABEL
            } else if newest
                .get(&issue)
                .is_some_and(|run| run.attempt() > record.run.attempt())
            {
                NEWER
            } else {
                continue;
            };
            let records = self.records()?;
            if let Err(error) = bury(&records, &record.run, reason) {
                tracing::warn!(
                    project = %self.project.id,
                    run = %record.run,
                    "factory: the waiting director record was not ended: {error}"
                );
            }
        }
        Ok(())
    }

    pub fn retries(&self, records: &[StoredDirector]) -> Vec<DirectorRecord> {
        records
            .iter()
            .map(|held| held.record.clone())
            .filter(|record| {
                matches!(record.stop, DirectorStop::StuckRetry { .. })
                    && (record.state == DirectorState::Waiting
                        || record.state == DirectorState::Held
                        || (record.state == DirectorState::Drafted && record.decision.is_none()))
            })
            .collect()
    }

    pub fn retry(&self, run: &RunId, seen: &Seen) -> Result<(), LeaseLost> {
        if self.settings.stuck_retry == StuckRetryMode::Off {
            return Ok(());
        }
        let issue = run.issue();
        let read = self
            .ledger
            .director_records()
            .of_issue(&self.project.repo, issue);
        let records = match read {
            Ok(records) => records,
            Err(error) => {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: the issue's director records could not be read, so the stuck stop is not classified this pass: {error}"
                );
                return Ok(());
            }
        };
        let written = match records.iter().find(|held| held.record.run == *run) {
            Some(own) if own.record.draft.is_none() => self.recover(own, seen, &records),
            Some(own) => self.redraft(own),
            None => self.first_retry(run, seen, &records),
        };
        if let Err(error) = written? {
            tracing::warn!(
                project = %self.project.id,
                run = %run,
                "factory: the stuck stop's director record was not written: {error}"
            );
        }
        Ok(())
    }

    pub fn sweep_retries(
        &self,
        retries: &[DirectorRecord],
        labelled: &BTreeSet<u64>,
        newest: &BTreeMap<u64, &RunId>,
    ) -> Result<(), LeaseLost> {
        for record in retries {
            let issue = record.run.issue();
            let reason = if !labelled.contains(&issue) {
                LEFT_STUCK
            } else if newest
                .get(&issue)
                .is_some_and(|run| run.attempt() > record.run.attempt())
            {
                NEWER_RETRY
            } else {
                continue;
            };
            let records = self.records()?;
            let ended = moved(records.move_to(
                &record.run,
                record.state.named(),
                Move {
                    reason: Some(reason.to_owned()),
                    ..Move::to(DirectorState::Dead)
                },
            ));
            if let Err(error) = ended {
                tracing::warn!(
                    project = %self.project.id,
                    run = %record.run,
                    "factory: the retry's director record was not ended: {error}"
                );
            }
        }
        Ok(())
    }

    fn redraft(
        &self,
        own: &StoredDirector,
    ) -> Result<Result<bool, DirectorRecordError>, LeaseLost> {
        let record = &own.record;
        if record.state != DirectorState::Waiting
            || !matches!(record.stop, DirectorStop::StuckRetry { .. })
        {
            return Ok(Ok(false));
        }
        let reason = self.holding().map(|reason| self.tracker.hide(&reason));
        let records = self.records()?;
        if records.holds(own, &DirectorState::Waiting, reason.as_deref()) {
            return Ok(Ok(false));
        }
        let state = if reason.is_some() {
            DirectorState::Waiting
        } else {
            DirectorState::Drafted
        };
        Ok(moved(records.move_to(
            &record.run,
            DirectorStateName::Waiting,
            Move {
                reason,
                ..Move::to(state)
            },
        )))
    }

    fn first_retry(
        &self,
        run: &RunId,
        seen: &Seen,
        held: &[StoredDirector],
    ) -> Result<Result<bool, DirectorRecordError>, LeaseLost> {
        let Some((title, body)) = self.text(run) else {
            return Ok(Ok(false));
        };
        let Some(draft) = self.classified(run, seen) else {
            return Ok(Ok(false));
        };
        let (state, reason) = match &draft {
            None => (DirectorState::NotDrafted, None),
            Some(_) => match self.leaves(run.issue(), held) {
                Some(reason) => (DirectorState::LeftForPerson, Some(reason)),
                None => (DirectorState::Waiting, None),
            },
        };
        let reason = reason.map(|reason| self.tracker.hide(&reason));
        let apps = match self.apps(seen) {
            Ok(apps) => apps,
            Err(error) => return Ok(Err(error.into())),
        };
        let records = self.records()?;
        let new = New {
            run: run.clone(),
            stop: DirectorStop::StuckRetry {
                mode: self.settings.stuck_retry,
            },
            title: &title,
            body: &body,
            approved_at: seen.approved_at.as_deref().unwrap_or_default(),
            approved_by: seen.approved_by.as_deref().unwrap_or_default(),
            apps: &apps,
            state: state.clone(),
            reason: reason.as_deref(),
        };
        if let Err(error) = records.write(new) {
            return Ok(Err(error));
        }
        let Some(draft) = draft.filter(|_| state == DirectorState::Waiting) else {
            return Ok(Ok(true));
        };
        Ok(self.place(&records, run, draft, self.settings.stuck_retry))
    }

    fn recover(
        &self,
        own: &StoredDirector,
        seen: &Seen,
        held: &[StoredDirector],
    ) -> Result<Result<bool, DirectorRecordError>, LeaseLost> {
        let run = &own.record.run;
        if own.record.state != DirectorState::Waiting
            || !matches!(own.record.stop, DirectorStop::StuckRetry { .. })
        {
            return Ok(Ok(false));
        }
        let Some(draft) = self.classified(run, seen) else {
            return Ok(Ok(false));
        };
        let records = self.records()?;
        let Some(draft) = draft else {
            return Ok(moved(records.move_to(
                run,
                DirectorStateName::Waiting,
                Move::to(DirectorState::NotDrafted),
            )));
        };
        if let Some(reason) = self.leaves(run.issue(), held) {
            return Ok(moved(records.move_to(
                run,
                DirectorStateName::Waiting,
                Move {
                    reason: Some(self.tracker.hide(&reason)),
                    ..Move::to(DirectorState::LeftForPerson)
                },
            )));
        }
        let DirectorStop::StuckRetry { mode } = own.record.stop else {
            return Ok(Ok(false));
        };
        Ok(self.place(&records, run, draft, mode))
    }

    fn apps(&self, seen: &Seen) -> Result<Vec<String>, StoreError> {
        known_apps(
            &self.ledger.director_records(),
            seen.director_accepted.as_ref(),
            self.project.bot.clone(),
        )
    }

    fn classified(&self, run: &RunId, seen: &Seen) -> Option<Option<DirectorDraft>> {
        match classify(self.tracker, &self.project.repo, run, seen, &self.checks) {
            Ok(draft) => Some(draft),
            Err(error) => {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: the stuck stop could not be classified this pass: {error}"
                );
                None
            }
        }
    }

    fn place(
        &self,
        records: &DirectorRecords,
        run: &RunId,
        draft: DirectorDraft,
        mode: StuckRetryMode,
    ) -> Result<bool, DirectorRecordError> {
        let waiting = self.holding().map(|reason| self.tracker.hide(&reason));
        let sends = director_sends(mode, self.settings);
        let state = if waiting.is_some() {
            DirectorState::Waiting
        } else if sends {
            DirectorState::Held
        } else {
            DirectorState::Drafted
        };
        let made = happened(self.project.id, run, DirectorEventKind::DraftMade, &draft);
        moved(records.move_telling(
            run,
            DirectorStateName::Waiting,
            Move {
                reason: waiting,
                draft: Some(draft),
                ..Move::to(state)
            },
            |_| Some(made.clone()),
        ))
    }

    fn leaves(&self, issue: u64, held: &[StoredDirector]) -> Option<String> {
        self.held(issue).or_else(|| {
            (answered(held) >= usize::from(self.settings.answers_per_issue.get()))
                .then(|| ANSWERED.to_owned())
        })
    }

    fn holding(&self) -> Option<String> {
        waiting_reason(self.settings.paused, || self.never())
    }

    fn records(&self) -> Result<DirectorRecords, LeaseLost> {
        let generation = self.guard.check()?;
        Ok(self.ledger.at(generation).director_records())
    }

    fn held(&self, issue: u64) -> Option<String> {
        let endings: Vec<Option<Ending>> = self
            .endings
            .iter()
            .filter(|(of, _)| *of == issue)
            .map(|(_, ending)| ending.clone())
            .collect();
        let Rounds {
            stuck_rounds,
            window_hours,
            now_ms,
        } = self.rounds;
        let hold = stuck_rounds::hold(&endings, stuck_rounds, window_hours, now_ms)?;
        Some(stuck_rounds::reason(&hold, stuck_rounds, window_hours))
    }

    fn never(&self) -> Option<String> {
        self.never
            .get_or_init(|| match self.tracker.director_could_post() {
                Err(NoPoster::Never(reason) | NoPoster::Missing(reason)) => Some(reason),
                Ok(()) | Err(NoPoster::Later(_)) => None,
            })
            .clone()
    }

    fn text(&self, run: &RunId) -> Option<(String, String)> {
        let issue = run.issue();
        if let Some(snapped) = self.snapshot.and_then(|snapshot| snapshot.issue(issue)) {
            return Some((snapped.title.clone(), snapped.body.clone()));
        }
        match self.tracker.issue(&self.project.repo, issue) {
            Ok(read) => Some((read.title, read.body)),
            Err(error) => {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: the issue's title and body could not be read, so the stop gets no director record this pass: {error}"
                );
                None
            }
        }
    }
}

pub fn shown(
    store: &Mutex<Store>,
    project: &ProjectId,
    run: &RunId,
    questions: Option<String>,
    shared: &SharedSettings,
) -> Option<HeldDraft> {
    let read = store
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .director_record(run);
    match read {
        Ok(held) => held.and_then(|held| draft_of(&held.record, held.version, questions, shared)),
        Err(error) => {
            tracing::warn!(
                project = %project,
                run = %run,
                "factory: the run's director record could not be read, so it shows no draft: {error}"
            );
            None
        }
    }
}

pub fn waits_for_room(reason: &str) -> bool {
    reason == NO_SLOT || reason.starts_with(BUSY) || reason.starts_with(MACHINES_PAUSED)
}

fn or_none(read: Result<Vec<StoredDirector>, StoreError>, repo: &str) -> Vec<StoredDirector> {
    match read {
        Ok(records) => records,
        Err(error) => {
            tracing::warn!(
                repo = %repo,
                "factory: the director records could not be read, so no drafting session is counted: {error}"
            );
            Vec::new()
        }
    }
}

pub fn records_read(director: &DirectorRecords, repo: &str) -> Vec<StoredDirector> {
    or_none(director.of_project(repo), repo)
}

pub fn count_drafting(records: &[StoredDirector]) -> u32 {
    u32::try_from(
        records
            .iter()
            .filter(|held| matches!(held.record.state, DirectorState::Drafting { .. }))
            .count(),
    )
    .unwrap_or(u32::MAX)
}

pub trait Room {
    fn take(&self, run: &RunId) -> bool;

    fn give(&self);

    fn place(
        &self,
        view: &dyn FleetView,
        shared: &SharedSettings,
        login: &str,
        run: &RunId,
        name: &str,
    ) -> Result<MachineId, placing::Refused>;
}

enum Launched {
    Started(WorkspaceId, (String, String)),
    Later,
    Failed,
}

pub struct Drafter<'a> {
    pub project: &'a RunProject,
    pub guard: &'a dyn Guard,
    pub me: MachineId,
    pub tracker: &'a dyn Commenting,
    pub worker: &'a dyn Worker,
    pub view: &'a dyn FleetView,
    pub shared: &'a SharedSettings,
    pub effort: String,
    pub instructors: &'a [String],
    pub room: &'a dyn Room,
    pub unseen: &'a Mutex<BTreeMap<RunId, u32>>,
    pub resent: &'a Mutex<BTreeSet<RunId>>,
    pub director: DirectorRecords,
    pub drafts: &'a RefCell<Vec<StoredDirector>>,
}

impl Drafter<'_> {
    pub fn drafting(&self) -> Vec<DirectorRecord> {
        self.drafts
            .borrow()
            .iter()
            .map(|held| held.record.clone())
            .filter(|record| {
                matches!(record.state, DirectorState::Drafting { .. })
                    && matches!(record.stop, DirectorStop::NeedsInfo { .. })
            })
            .collect()
    }

    pub fn draft(&self, run: &RunId, seen: &Seen, ready: bool) -> Result<(), LeaseLost> {
        let read = self.director.read(run);
        let record = match read {
            Ok(Some(held)) if matches!(held.record.stop, DirectorStop::NeedsInfo { .. }) => {
                held.record
            }
            Ok(_) => return Ok(()),
            Err(error) => {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: the stop's director record could not be read, so it is not drafted this pass: {error}"
                );
                return Ok(());
            }
        };
        match record.state.clone() {
            DirectorState::Waiting if ready => self.start(run, seen),
            DirectorState::Drafting { machine, workspace } => {
                self.follow(run, seen, &record, machine, workspace)
            }
            _ => {
                self.finished(run);
                Ok(())
            }
        }
    }

    pub fn unvisited(&self, visited: &BTreeSet<RunId>) -> Result<Vec<RunId>, LeaseLost> {
        let mut ended = Vec::new();
        for record in self.drafting() {
            if !visited.contains(&record.run) {
                self.guard.check()?;
                if self.unread_ended(&record.run, &record.state)? {
                    ended.push(record.run);
                }
            }
        }
        Ok(ended)
    }

    pub fn sweep(
        &self,
        drafting: &[DirectorRecord],
        labelled: &BTreeSet<u64>,
        newest: &BTreeMap<u64, &RunId>,
    ) -> Result<(), LeaseLost> {
        for record in drafting {
            let issue = record.run.issue();
            let reason = if !labelled.contains(&issue) {
                LEFT_DRAFTING
            } else if newest
                .get(&issue)
                .is_some_and(|run| run.attempt() > record.run.attempt())
            {
                NEWER
            } else {
                continue;
            };
            self.write(
                &record.run,
                &record.state,
                DirectorState::Dead,
                Some(reason.into()),
                None,
            )?;
        }
        Ok(())
    }

    pub fn cleanup(&self) -> Result<(), LeaseLost> {
        let records = self.drafts.borrow().clone();
        for held in &records {
            let keep = match &held.record.state {
                DirectorState::Drafting { workspace, .. } => Some(*workspace),
                _ => None,
            };
            self.retire(&held.record.run, keep)?;
        }
        Ok(())
    }

    fn upsert(&self, owner: MachineId, version: u64, record: DirectorRecord) {
        let mut drafts = self.drafts.borrow_mut();
        let stored = StoredDirector {
            owner,
            version,
            record,
        };
        match drafts
            .iter_mut()
            .find(|held| held.record.run == stored.record.run)
        {
            Some(held) => *held = stored,
            None => drafts.push(stored),
        }
    }

    fn retire(&self, run: &RunId, keep: Option<WorkspaceId>) -> Result<(), LeaseLost> {
        let name = gate::director_name(run);
        let ids: Vec<WorkspaceId> = self
            .view
            .workspaces_named(self.project.id, &name)
            .into_iter()
            .map(|record| record.body.id)
            .filter(|id| Some(*id) != keep)
            .collect();
        for id in ids {
            self.guard.check()?;
            if let Err(error) = self.worker.end_sessions(id) {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: a director session was not ended: {error}"
                );
            }
            if let Err(error) = self.worker.archive(id) {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: a director workspace was not archived: {error}"
                );
            }
        }
        Ok(())
    }

    fn finished(&self, run: &RunId) {
        self.forget(run);
        self.resent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(run);
    }

    fn forget(&self, run: &RunId) {
        self.unseen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(run);
    }

    fn write(
        &self,
        run: &RunId,
        from: &DirectorState,
        to: DirectorState,
        reason: Option<String>,
        draft: Option<DirectorDraft>,
    ) -> Result<bool, LeaseLost> {
        let to = Move {
            reason,
            draft,
            ..Move::to(to)
        };
        self.write_text(run, from, to, None)
    }

    fn write_text(
        &self,
        run: &RunId,
        from: &DirectorState,
        to: Move,
        tell: Option<Happened>,
    ) -> Result<bool, LeaseLost> {
        self.guard.check()?;
        let to = Move {
            reason: to.reason.map(|reason| self.tracker.hide(&reason)),
            ..to
        };
        let held = match self.director.read(run) {
            Ok(Some(held)) => held,
            Ok(None) => return Ok(false),
            Err(error) => {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: the stop's director record was not read: {error}"
                );
                return Ok(false);
            }
        };
        let unchanged = held.owner == self.me
            && held.record.generation == self.director.generation()
            && held.record.state == to.to
            && held.record.reason == to.reason
            && to.draft.is_none()
            && to.digests.as_ref().is_none_or(|(title, body)| {
                *title == held.record.title_digest && *body == held.record.body_digest
            });
        if held.record.state != *from || unchanged {
            return Ok(false);
        }
        let moved = self
            .director
            .move_telling(run, from.named(), to, |_| tell.clone());
        match moved {
            Ok(record) => {
                self.upsert(self.me, held.version, record);
                Ok(true)
            }
            Err(
                DirectorRecordError::Superseded { .. }
                | DirectorRecordError::NotIn { .. }
                | DirectorRecordError::Missing { .. },
            ) => Ok(false),
            Err(error) => {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: the stop's director record was not written: {error}"
                );
                Ok(false)
            }
        }
    }

    fn start(&self, run: &RunId, seen: &Seen) -> Result<(), LeaseLost> {
        self.guard.check()?;
        let waiting = DirectorState::Waiting;
        if !self.room.take(run) {
            self.write(run, &waiting, waiting.clone(), Some(NO_SLOT.into()), None)?;
            return Ok(());
        }
        let name = gate::director_name(run);
        let machine = match self.room.place(
            self.view,
            self.shared,
            &self.project.fleet_login,
            run,
            &name,
        ) {
            Ok(machine) => machine,
            Err(refused) => {
                self.room.give();
                if refused.busy || refused.paused {
                    let head = if refused.paused {
                        MACHINES_PAUSED
                    } else {
                        BUSY
                    };
                    let reason = format!("{head}{}", refused.reasons.join("; "));
                    self.write(run, &waiting, waiting.clone(), Some(reason), None)?;
                } else {
                    self.write(
                        run,
                        &waiting,
                        DirectorState::LeftForPerson,
                        Some(NO_MACHINE.into()),
                        None,
                    )?;
                }
                return Ok(());
            }
        };
        match self.launch(run, seen, machine, &name)? {
            Launched::Started(workspace, digests) => {
                let drafting = DirectorState::Drafting { machine, workspace };
                let drafting = Move {
                    digests: Some(digests),
                    ..Move::to(drafting)
                };
                if !self.write_text(run, &waiting, drafting, None)? {
                    self.room.give();
                }
            }
            Launched::Later => self.room.give(),
            Launched::Failed => {
                self.room.give();
                self.write(
                    run,
                    &waiting,
                    DirectorState::LeftForPerson,
                    Some(NO_MACHINE.into()),
                    None,
                )?;
            }
        }
        Ok(())
    }

    fn launch(
        &self,
        run: &RunId,
        seen: &Seen,
        machine: MachineId,
        name: &str,
    ) -> Result<Launched, LeaseLost> {
        let Some(commit) = self.commit(run, seen) else {
            return Ok(Launched::Later);
        };
        let Some(request) = self.request(run, seen) else {
            return Ok(Launched::Later);
        };
        let target = Target::Machine(machine);
        self.retire(run, None)?;
        self.guard.check()?;
        let created = self.worker.create(
            target,
            CreateWorkspace {
                project: self.project.id,
                name: name.to_owned(),
                checkout: Checkout::Commit {
                    sha: commit.clone(),
                },
                setup: Setup::None,
                tag: FactoryTag {
                    project: self.project.id,
                    run: run.to_string(),
                },
                turn_mode: Default::default(),
                login: self
                    .view
                    .protocol(target)
                    .is_some_and(|since| since >= CREATE_LOGIN_SINCE)
                    .then(|| self.project.fleet_login.clone()),
            },
        );
        let workspace = match created {
            Ok(workspace) => workspace,
            Err(WorkerError::Unreachable(_)) => return Ok(Launched::Later),
            Err(error) => {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: the director workspace was not created: {error}"
                );
                return Ok(Launched::Failed);
            }
        };
        self.guard.check()?;
        let digests = (sha256(&request.title), sha256(&request.issue_body));
        match self.send(workspace, run, commit, request) {
            Ok(()) => Ok(Launched::Started(workspace, digests)),
            Err(error) => {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: the director session was not started: {error}"
                );
                Ok(Launched::Failed)
            }
        }
    }

    fn send(
        &self,
        workspace: WorkspaceId,
        run: &RunId,
        head: String,
        request: DirectorRequest,
    ) -> Result<(), WorkerError> {
        let sent = self.worker.start_director(
            workspace,
            DirectorStart {
                run: session_run(run),
                project: self.project.id,
                effort: self.effort.clone(),
                head,
                request,
            },
        );
        match sent {
            Err(WorkerError::Unreachable(_)) => Ok(()),
            other => other,
        }
    }

    fn commit(&self, run: &RunId, seen: &Seen) -> Option<String> {
        let repo = &self.project.repo;
        if let Some(branch) = seen
            .last_branch
            .as_deref()
            .filter(|branch| !branch.is_empty())
        {
            match self.tracker.branch_tip(repo, branch) {
                Ok(tip) => return Some(tip),
                Err(crate::factory::github::TrackerError::NotFound { .. }) => {}
                Err(error) => {
                    tracing::warn!(
                        project = %self.project.id,
                        run = %run,
                        "factory: the tip of the stop's branch could not be read, so the stop is not drafted this pass: {error}"
                    );
                    return None;
                }
            }
        }
        let read = self
            .tracker
            .default_branch(repo)
            .and_then(|branch| self.tracker.branch_tip(repo, &branch));
        match read {
            Ok(commit) => Some(commit),
            Err(error) => {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: the commit the director reads could not be found, so the stop is not drafted this pass: {error}"
                );
                None
            }
        }
    }

    fn request(&self, run: &RunId, seen: &Seen) -> Option<DirectorRequest> {
        let repo = &self.project.repo;
        let issue = run.issue();
        let read = (|| {
            let detail = self.tracker.issue(repo, issue)?;
            let comments = self.tracker.issue_comments(repo, issue)?;
            let pull_request = match seen.last_pr.as_ref() {
                Some(pr) => match self.tracker.pull_request(repo, pr.pr)? {
                    Some(found) if found.open => {
                        let (title, body) = self.tracker.pull_request_text(repo, pr.pr)?;
                        let files = self.tracker.pull_request_files(repo, pr.pr)?;
                        let mut paths: Vec<String> = Vec::new();
                        for file in files.files {
                            for path in std::iter::once(file.filename).chain(file.previous_filename)
                            {
                                if !paths.contains(&path) {
                                    paths.push(path);
                                }
                            }
                        }
                        Some(DirectorPullRequest { title, body, paths })
                    }
                    _ => None,
                },
                None => None,
            };
            Ok::<_, crate::factory::github::TrackerError>((detail, comments, pull_request))
        })();
        let (detail, comments, pull_request) = match read {
            Ok(read) => read,
            Err(error) => {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: what the director reads of the issue could not be read, so the stop is not drafted this pass: {error}"
                );
                return None;
            }
        };
        let mut instructor_comments = Vec::new();
        let mut other_comments = Vec::new();
        for comment in comments {
            if is_factory_comment(&comment.body) {
                continue;
            }
            let author = comment.author.unwrap_or_default();
            let instructor = self
                .instructors
                .iter()
                .any(|login| login.eq_ignore_ascii_case(&author));
            let made = DirectorComment {
                author,
                body: comment.body,
            };
            if instructor {
                instructor_comments.push(made);
            } else {
                other_comments.push(made);
            }
        }
        Some(DirectorRequest {
            issue,
            title: detail.title,
            issue_body: detail.body,
            instructor_comments,
            other_comments,
            pull_request,
            question: seen.questions.clone().unwrap_or_default(),
            learnings: self
                .shared
                .learnings
                .get(&self.project.id)
                .into_iter()
                .flatten()
                .map(
                    |(number, learning)| foundry_proto::factory::DirectorLearning {
                        number: *number,
                        text: learning.text.clone(),
                    },
                )
                .collect(),
        })
    }

    fn gone(&self, machine: MachineId) -> bool {
        self.view.unreachable_for(Target::Machine(machine)) >= gate::MACHINE_GONE_AFTER
    }

    fn follow(
        &self,
        run: &RunId,
        seen: &Seen,
        record: &DirectorRecord,
        machine: MachineId,
        workspace: WorkspaceId,
    ) -> Result<(), LeaseLost> {
        let from = &record.state;
        let name = gate::director_name(run);
        let found = self
            .view
            .workspaces_named(self.project.id, &name)
            .into_iter()
            .find(|found| found.body.id == workspace)
            .map(|found| found.body.base.clone());
        let Some(commit) = found else {
            return self.unanswered(run, from, machine, true);
        };
        self.guard.check()?;
        let read = match self
            .worker
            .director_state(workspace, &session_run(run), &commit)
        {
            Ok(read) => read,
            Err(WorkerError::Unreachable(_)) => return self.unanswered(run, from, machine, false),
            Err(error) => {
                tracing::warn!(
                    project = %self.project.id,
                    run = %run,
                    "factory: the director session's state could not be read: {error}"
                );
                return self.unread(run, from);
            }
        };
        if matches!(
            read.state,
            Reading::Unknown
                | Reading::Done {
                    result: DirectorResult::Unknown
                }
        ) {
            return self.unread(run, from);
        }
        self.forget(run);
        if matches!(read.state, Reading::Running | Reading::Done { .. }) && wrote(&read, &commit) {
            self.write(
                run,
                from,
                DirectorState::LeftForPerson,
                Some(WROTE.into()),
                None,
            )?;
            return Ok(());
        }
        match read.state {
            Reading::Running | Reading::Unknown => Ok(()),
            Reading::Lost => {
                let resent = self
                    .resent
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .contains(run);
                if resent {
                    self.write(
                        run,
                        from,
                        DirectorState::LeftForPerson,
                        Some(NO_ANSWER.into()),
                        None,
                    )?;
                    return Ok(());
                }
                let Some(request) = self.request(run, seen) else {
                    return Ok(());
                };
                self.guard.check()?;
                let digests = (sha256(&request.title), sha256(&request.issue_body));
                if let Err(error) = self.send(workspace, run, commit, request) {
                    tracing::warn!(
                        project = %self.project.id,
                        run = %run,
                        "factory: the director session was not started again: {error}"
                    );
                    self.write(
                        run,
                        from,
                        DirectorState::LeftForPerson,
                        Some(NO_ANSWER.into()),
                        None,
                    )?;
                } else {
                    self.resent
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .insert(run.clone());
                    let again = Move {
                        digests: Some(digests),
                        ..Move::to(from.clone())
                    };
                    self.write_text(run, from, again, None)?;
                }
                Ok(())
            }
            Reading::Done { result } => {
                let (to, reason, draft, transcript) = match result {
                    DirectorResult::Answer {
                        text,
                        citations,
                        learnings,
                        transcript,
                    } => (
                        DirectorState::Drafted,
                        None,
                        Some(DirectorDraft::Answer {
                            text: self.tracker.hide(&text),
                            citations: citations.iter().filter_map(cited).collect(),
                            learnings: learnings
                                .into_iter()
                                .map(|learning| foundry_proto::factory::DirectorLearning {
                                    text: self.tracker.hide(&learning.text),
                                    ..learning
                                })
                                .collect(),
                        }),
                        transcript,
                    ),
                    DirectorResult::Person { reason } => (
                        DirectorState::LeftForPerson,
                        Some(
                            Some(reason)
                                .filter(|reason| !reason.is_empty())
                                .unwrap_or_else(|| NO_ANSWER.into()),
                        ),
                        None,
                        None,
                    ),
                    DirectorResult::Failed { code } => (
                        DirectorState::LeftForPerson,
                        Some(
                            if code == TIMED_OUT_CODE {
                                TIMED_OUT
                            } else {
                                NO_ANSWER
                            }
                            .into(),
                        ),
                        None,
                        None,
                    ),
                    DirectorResult::Unknown => return Ok(()),
                };
                let made = draft.as_ref().map(|draft| Happened {
                    work: transcript.map(|transcript| DirectorWork {
                        machine,
                        transcript,
                        turn: None,
                    }),
                    ..happened(self.project.id, run, DirectorEventKind::DraftMade, draft)
                });
                let to = Move {
                    reason,
                    draft,
                    ..Move::to(to)
                };
                self.write_text(run, from, to, made)?;
                Ok(())
            }
        }
    }

    fn unanswered(
        &self,
        run: &RunId,
        from: &DirectorState,
        machine: MachineId,
        missing: bool,
    ) -> Result<(), LeaseLost> {
        if self.gone(machine) {
            let minutes = gate::MACHINE_GONE_AFTER.as_secs() / 60;
            let reason = format!(
                "The director's machine {} was unreachable for {minutes} minutes.",
                self.shared.machine_name(machine)
            );
            self.write(run, from, DirectorState::LeftForPerson, Some(reason), None)?;
            return Ok(());
        }
        if missing {
            return self.unread(run, from);
        }
        Ok(())
    }

    fn unread(&self, run: &RunId, from: &DirectorState) -> Result<(), LeaseLost> {
        self.unread_ended(run, from).map(|_| ())
    }

    fn unread_ended(&self, run: &RunId, from: &DirectorState) -> Result<bool, LeaseLost> {
        let passes = {
            let mut unseen = self.unseen.lock().unwrap_or_else(PoisonError::into_inner);
            let passes = unseen.entry(run.clone()).or_insert(0);
            *passes += 1;
            *passes
        };
        if passes >= UNSEEN_PASSES {
            self.forget(run);
            let reason = format!(
                "The director session's state could not be read for {UNSEEN_PASSES} passes."
            );
            return self.write(run, from, DirectorState::LeftForPerson, Some(reason), None);
        }
        Ok(false)
    }
}

fn session_run(run: &RunId) -> String {
    format!("{}-{}-d1", run.issue(), run.attempt())
}

fn wrote(read: &DirectorRead, started_at: &str) -> bool {
    let head = (!read.head.is_empty()).then_some(read.head.as_str());
    receipt::read_only_session_wrote(started_at, head, &read.status)
}

fn cited(citation: &Cited) -> Option<DirectorCitation> {
    match citation {
        Cited::Learning(number) => Some(DirectorCitation::Learning { number: *number }),
        Cited::Read(path) => Some(DirectorCitation::Read { path: path.clone() }),
        Cited::Issue => Some(DirectorCitation::Issue),
        Cited::Unknown(_) => None,
    }
}

pub fn waiting_on_the_label(record: &DirectorRecord) -> bool {
    record.state == DirectorState::Waiting && matches!(record.stop, DirectorStop::NeedsInfo { .. })
}

pub fn draft_of(
    record: &DirectorRecord,
    version: u64,
    questions: Option<String>,
    shared: &SharedSettings,
) -> Option<HeldDraft> {
    if record.state == DirectorState::NotDrafted {
        return None;
    }
    let kind = match record.stop {
        DirectorStop::NeedsInfo { .. } => HeldDraftKind::NeedsInfo,
        DirectorStop::StuckRetry { .. } => HeldDraftKind::StuckRetry,
    };
    let machine = match &record.state {
        DirectorState::Drafting { machine, .. } => Some(shared.machine_name(*machine)),
        _ => None,
    };
    let (answer, retry) = match &record.draft {
        Some(DirectorDraft::Answer {
            text,
            citations,
            learnings,
        }) => (
            Some(HeldAnswer {
                text: text.clone(),
                citations: citations.iter().map(citation_of).collect(),
                learnings: learnings
                    .iter()
                    .map(|learning| HeldLearning {
                        number: learning.number,
                        text: learning.text.clone(),
                    })
                    .collect(),
            }),
            None,
        ),
        Some(DirectorDraft::Retry {
            reason,
            checks,
            default_commit,
        }) => (
            None,
            Some(HeldRetry {
                reason: reason.clone(),
                checks: checks.clone(),
                commit: default_commit.clone(),
            }),
        ),
        None => (None, None),
    };
    Some(HeldDraft {
        kind,
        state: record.state.name().to_owned(),
        reason: record.reason.clone(),
        machine,
        questions: questions.filter(|text| !text.is_empty() && kind == HeldDraftKind::NeedsInfo),
        answer,
        retry,
        decision: record
            .decision
            .as_ref()
            .map(|decision| decision.name().to_owned()),
        comment: record.comment.clone(),
        version: Some(version),
    })
}

fn citation_of(citation: &DirectorCitation) -> HeldCitation {
    match citation {
        DirectorCitation::Learning { number } => HeldCitation::Learning { number: *number },
        DirectorCitation::Read { path } => HeldCitation::Read { path: path.clone() },
        DirectorCitation::Issue => HeldCitation::Issue,
    }
}

fn happened(
    project: ProjectId,
    run: &RunId,
    event: DirectorEventKind,
    draft: &DirectorDraft,
) -> Happened {
    Happened {
        project: Some(project),
        issue: Some(run.issue()),
        run: Some(run.clone()),
        event,
        text: match draft {
            DirectorDraft::Answer { text, .. } => text.clone(),
            DirectorDraft::Retry { reason, .. } => reason.clone(),
        },
        work: None,
    }
}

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

pub(super) fn known_apps(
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

type Flight = (MachineId, RunId);

/// ```compile_fail,E0599
/// let _ = foundryd::factory::runs::directing::Sending::default();
/// ```
#[derive(Clone)]
#[cfg_attr(test, derive(Default))]
pub struct Sending(Arc<Mutex<BTreeSet<Flight>>>);

impl Sending {
    pub fn process() -> &'static Sending {
        static PROCESS: std::sync::LazyLock<Sending> =
            std::sync::LazyLock::new(|| Sending(Arc::default()));
        &PROCESS
    }

    fn hold(&self, me: MachineId, run: &RunId) -> Option<InFlight<'_>> {
        let flight = (me, run.clone());
        let taken = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(flight.clone());
        taken.then(|| InFlight {
            sending: self,
            flight,
        })
    }
}

struct InFlight<'a> {
    sending: &'a Sending,
    flight: Flight,
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.sending
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.flight);
    }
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

fn pulls_of(events: &[RunEvent]) -> BTreeSet<u64> {
    events
        .iter()
        .filter_map(|event| Event::from_parts(&event.event, &event.data))
        .filter_map(|event| match event {
            Event::PrOpened { pr, .. }
            | Event::PrLeft { pr, .. }
            | Event::PrAdopted { pr, .. }
            | Event::BranchBound { pr, .. } => Some(pr),
            _ => None,
        })
        .collect()
}

fn branches_of(events: &[RunEvent]) -> BTreeSet<String> {
    let mut by_run: BTreeMap<&RunId, Vec<RunEvent>> = BTreeMap::new();
    for event in events {
        by_run.entry(&event.run).or_default().push(event.clone());
    }
    by_run
        .values()
        .flat_map(|events| run_names(events, &read_progress(events)).branches)
        .collect()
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

fn director_sends(first: StuckRetryMode, settings: &DirectorSettings) -> bool {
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
    ) -> Result<Result<(), String>, LeaseLost> {
        self.send_as(run, events, machine, name, None)
    }

    pub fn send_edited(
        &self,
        run: &RunId,
        events: &[RunEvent],
        machine: MachineId,
        name: &str,
        text: &str,
    ) -> Result<Result<(), String>, LeaseLost> {
        self.send_as(run, events, machine, name, Some(text))
    }

    fn send_as(
        &self,
        run: &RunId,
        events: &[RunEvent],
        machine: MachineId,
        name: &str,
        edited: Option<&str>,
    ) -> Result<Result<(), String>, LeaseLost> {
        self.guard.check()?;
        let record = match self.record(run) {
            Ok(record) => record,
            Err(reason) => return Ok(Err(reason)),
        };
        if !matches!(record.state, DirectorState::Drafted | DirectorState::Held) {
            return Ok(Err(not_sendable(&record)));
        }
        let Some(draft) = record.draft.clone() else {
            return Ok(Err(not_sendable(&record)));
        };
        let edited = match (edited.map(str::trim), &draft) {
            (None, _) => None,
            (Some(text), DirectorDraft::Answer { text: drafted, .. }) if text == drafted.trim() => {
                None
            }
            (Some(text), DirectorDraft::Answer { .. }) => match trimmed_edit(text) {
                Some(text) => Some(text.to_owned()),
                None => return Ok(Err(edit_length())),
            },
            (Some(_), DirectorDraft::Retry { .. }) => {
                return Ok(Err(NO_TEXT_TO_EDIT.into()));
            }
        };
        let Some(_flight) = self.sending.hold(self.me, run) else {
            return Ok(Err(BEING_SENT.into()));
        };
        if let Err(reason) = self.gate(&record.stop) {
            return Ok(Err(reason));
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
            Err(reason) => return Ok(Err(reason)),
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
        self.post(&sending, events, &body)?;
        match self.record(run) {
            Ok(record) if matches!(record.state, DirectorState::Drafted | DirectorState::Dead) => {
                Ok(Err(record
                    .reason
                    .clone()
                    .unwrap_or_else(|| not_sendable(&record))))
            }
            Ok(record) if record.state == DirectorState::Sending => Ok(Err(match record.reason {
                Some(reason) => format!("{POST_UNKNOWN} {reason}"),
                None => POST_UNKNOWN.into(),
            })),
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
        self.post(&sending, events, &body)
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
    ) -> Result<(), LeaseLost> {
        let run = &sending.run;
        let from = DirectorState::Sending;
        let poster = match self.gate(&sending.stop) {
            Ok(poster) => poster,
            Err(reason) => {
                self.settle(run, &from, Move::to(DirectorState::Drafted), Some(reason))?;
                return Ok(());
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
                return Ok(());
            }
            Err(reason) => {
                self.settle(run, &from, Move::to(DirectorState::Drafted), Some(reason))?;
                return Ok(());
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
            return Ok(());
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
                self.found(sending, &*poster)?
            }
        };
        match posted {
            Some(posted) => self.label(&posted, events),
            None => Ok(()),
        }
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
                let url = format!(
                    "{}#issuecomment-{}",
                    crate::factory::issue_url(self.repo, run.issue()),
                    comment.id
                );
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
            for pr in pulls_of(&of_issue) {
                let pull = self.tracker.pull_request(self.repo, pr).map_err(hidden)?;
                if pull.is_some_and(|pull| pull.merged) {
                    return Ok(Read::Dead(MERGED));
                }
            }
            for branch in branches_of(&of_issue) {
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
        if sha256(&detail.title) != record.title_digest
            || sha256(&detail.body) != record.body_digest
        {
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
    let recorded = record
        .comment
        .as_deref()
        .and_then(|url| url.rsplit_once("#issuecomment-"))
        .is_some_and(|(_, id)| id == comment.id.to_string());
    (recorded
        || known.is_own_comment(author)
        || author.is_some_and(|author| author.eq_ignore_ascii_case(poster)))
        && director::read_comment(&comment.body, run.issue(), run.attempt())
}

pub fn refusal(director: &str, logins: &[String], instructors: &[String]) -> Option<String> {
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
    Failed(String),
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
        let settings = self
            .store
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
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
        let owner = repo.split_once('/').map_or(repo, |(owner, _)| owner);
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
            Asked::Leave => desk.leave(run, machine),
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
            Ok(Err(reason)) => Err(Refused::Conflict(hide(&reason))),
            Err(_) => Err(Refused::Conflict(format!(
                "this machine lost the lease of {repo}, so the draft was left as it stood; try again"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::OnceCell;
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::{Arc, Mutex};

    use foundry_proto::factory::{DirectorState, RunId};
    use foundry_proto::ids::MachineId;
    use foundry_proto::settings::{DirectorSettings, NeedsInfoMode};

    use super::{Director, First, LEFT_LABEL, NEWER, Rounds, bury, settle};
    use crate::factory::director_records::{DirectorRecordError, DirectorRecords, Move};
    use crate::factory::github::fake::FakeGitHub;
    use crate::factory::ledger::Ledger;
    use crate::factory::ledger::testing::{hiding, open_store, shown};
    use crate::factory::runs::RunProject;
    use crate::factory::runs::progress::Seen;
    use crate::factory::worker::AlwaysHeld;
    use crate::store::factory::StoredDirector;
    use crate::store::{Applied, Store};

    const TOKEN: &str = "ghp_madeUpToken1234567890abcdefABCDEF";

    fn run() -> RunId {
        RunId::new("acme/app", 5, 1).unwrap()
    }

    fn approved() -> Seen {
        Seen {
            approved_at: Some("2026-12-18T09:00:00Z".into()),
            approved_by: Some("tomkaczocha".into()),
            ..Seen::default()
        }
    }

    fn first<'a>(run: &'a RunId, seen: &'a Seen) -> First<'a> {
        First {
            run,
            mode: NeedsInfoMode::Draft,
            text: Some(("Add the director record", "## Outcome")),
            apps: &[],
            seen,
        }
    }

    fn records(store: &Arc<Mutex<Store>>, me: MachineId, generation: u64) -> DirectorRecords {
        DirectorRecords::new(store.clone(), me, generation, shown())
    }

    fn held(store: &Arc<Mutex<Store>>, run: &RunId) -> StoredDirector {
        store.lock().unwrap().director_record(run).unwrap().unwrap()
    }

    #[test]
    fn a_record_past_waiting_is_neither_resettled_nor_buried() {
        let (_dir, store) = open_store();
        let me = MachineId::random();
        let run = run();
        let seen = approved();
        let records = records(&store, me, 3);
        assert!(
            settle(
                &records,
                &first(&run, &seen),
                DirectorState::LeftForPerson,
                Some("held".into())
            )
            .unwrap()
        );
        assert!(!settle(&records, &first(&run, &seen), DirectorState::Waiting, None).unwrap());
        assert!(!bury(&records, &run, "gone").unwrap());
        let held = held(&store, &run);
        assert_eq!(held.record.state, DirectorState::LeftForPerson);
        assert_eq!(held.record.reason.as_deref(), Some("held"));
    }

    #[test]
    fn a_record_of_a_newer_generation_is_neither_resettled_nor_buried() {
        let (_dir, store) = open_store();
        let me = MachineId::random();
        let run = run();
        let seen = approved();
        let newer = records(&store, me, 4);
        assert!(settle(&newer, &first(&run, &seen), DirectorState::Waiting, None).unwrap());
        let older = records(&store, me, 3);
        assert!(
            !settle(
                &older,
                &first(&run, &seen),
                DirectorState::Waiting,
                Some("paused".into())
            )
            .unwrap()
        );
        assert!(!bury(&older, &run, "gone").unwrap());
        let held = held(&store, &run);
        assert_eq!(held.record.generation, 4);
        assert_eq!(held.record.state, DirectorState::Waiting);
        assert_eq!(held.record.reason, None);
    }

    #[test]
    fn an_older_writer_cannot_advance_a_newer_record() {
        let (_dir, store) = open_store();
        let me = MachineId::random();
        let run = run();
        let seen = approved();
        assert!(
            settle(
                &records(&store, me, 4),
                &first(&run, &seen),
                DirectorState::Waiting,
                None
            )
            .unwrap()
        );
        let older = records(&store, me, 3);
        assert!(matches!(
            older.move_to(
                &run,
                DirectorState::Waiting.named(),
                Move {
                    reason: Some("held".into()),
                    ..Move::to(DirectorState::LeftForPerson)
                }
            ),
            Err(DirectorRecordError::Superseded { .. })
        ));
        let held = store
            .lock()
            .unwrap()
            .director_record(&run)
            .unwrap()
            .unwrap();
        assert_eq!(held.record.generation, 4);
        assert_eq!(held.record.state, DirectorState::Waiting);
        assert_eq!(held.record.reason, None);
    }

    #[test]
    fn a_stop_whose_issue_is_not_in_the_snapshot_writes_no_first_record() {
        let (_dir, store) = open_store();
        let me = MachineId::random();
        let run = run();
        let seen = approved();
        let records = records(&store, me, 3);
        let unread = First {
            text: None,
            ..first(&run, &seen)
        };
        assert!(!settle(&records, &unread, DirectorState::Waiting, None).unwrap());
        assert!(
            store
                .lock()
                .unwrap()
                .director_record(&run)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_waiting_record_that_already_holds_the_state_and_reason_gets_no_new_version() {
        let (_dir, store) = open_store();
        let me = MachineId::random();
        let run = run();
        let seen = approved();
        let three = records(&store, me, 3);
        let paused = || Some("paused".to_string());
        assert!(
            settle(
                &three,
                &first(&run, &seen),
                DirectorState::Waiting,
                paused()
            )
            .unwrap()
        );
        let version = held(&store, &run).version;
        assert!(
            !settle(
                &three,
                &first(&run, &seen),
                DirectorState::Waiting,
                paused()
            )
            .unwrap()
        );
        assert_eq!(held(&store, &run).version, version);
        assert!(
            settle(
                &three,
                &first(&run, &seen),
                DirectorState::Waiting,
                Some("refused".into())
            )
            .unwrap()
        );
        let moved = held(&store, &run);
        assert!(moved.version > version);
        assert_eq!(moved.record.reason.as_deref(), Some("refused"));
        let later = records(&store, me, 4);
        assert!(
            settle(
                &later,
                &first(&run, &seen),
                DirectorState::Waiting,
                Some("refused".into())
            )
            .unwrap()
        );
        assert_eq!(held(&store, &run).record.generation, 4);
    }

    #[test]
    fn a_waiting_record_moves_to_left_for_person_and_is_written_by_its_first_settle() {
        let (_dir, store) = open_store();
        let me = MachineId::random();
        let run = run();
        let seen = approved();
        let records = records(&store, me, 3);
        assert!(settle(&records, &first(&run, &seen), DirectorState::Waiting, None).unwrap());
        let written = held(&store, &run);
        assert_eq!(written.owner, me);
        assert_eq!(written.record.approved_by, "tomkaczocha");
        assert_eq!(written.record.approved_at, "2026-12-18T09:00:00Z");
        assert!(
            settle(
                &records,
                &first(&run, &seen),
                DirectorState::LeftForPerson,
                Some("held".into())
            )
            .unwrap()
        );
        let moved = held(&store, &run);
        assert_eq!(moved.record.state, DirectorState::LeftForPerson);
        assert_eq!(moved.record.reason.as_deref(), Some("held"));
    }

    #[test]
    fn a_waiting_record_is_buried_dead_with_its_reason() {
        let (_dir, store) = open_store();
        let me = MachineId::random();
        let run = run();
        let seen = approved();
        let records = records(&store, me, 3);
        settle(&records, &first(&run, &seen), DirectorState::Waiting, None).unwrap();
        assert!(bury(&records, &run, NEWER).unwrap());
        let buried = held(&store, &run);
        assert_eq!(buried.record.state, DirectorState::Dead);
        assert_eq!(buried.record.reason.as_deref(), Some(NEWER));
        assert!(!bury(&records, &run, NEWER).unwrap());
        assert!(!bury(&records, &RunId::new("acme/app", 6, 1).unwrap(), NEWER).unwrap());
    }

    #[test]
    fn a_secret_in_a_settled_reason_is_hidden_by_the_records() {
        let (_dir, store) = open_store();
        let me = MachineId::random();
        let run = run();
        let seen = approved();
        let records = DirectorRecords::new(store.clone(), me, 3, hiding(TOKEN));
        settle(
            &records,
            &first(&run, &seen),
            DirectorState::Waiting,
            Some(format!("token {TOKEN} refused")),
        )
        .unwrap();
        let first_reason = held(&store, &run).record.reason.unwrap();
        assert!(!first_reason.contains(TOKEN), "{first_reason}");
        settle(
            &records,
            &first(&run, &seen),
            DirectorState::LeftForPerson,
            Some(format!("held by {TOKEN}")),
        )
        .unwrap();
        let moved = held(&store, &run).record.reason.unwrap();
        assert!(!moved.contains(TOKEN), "{moved}");
    }

    #[test]
    fn a_waiting_reason_the_records_hide_is_unchanged_when_settled_again() {
        let (_dir, store) = open_store();
        let me = MachineId::random();
        let run = run();
        let seen = approved();
        let records = DirectorRecords::new(store.clone(), me, 3, hiding(TOKEN));
        let reason = || Some(format!("token {TOKEN} refused"));
        assert!(
            settle(
                &records,
                &first(&run, &seen),
                DirectorState::Waiting,
                reason()
            )
            .unwrap()
        );
        let before = held(&store, &run).version;
        assert!(
            !settle(
                &records,
                &first(&run, &seen),
                DirectorState::Waiting,
                reason()
            )
            .unwrap()
        );
        assert_eq!(held(&store, &run).version, before);
    }

    #[test]
    fn a_waiting_record_another_machine_holds_at_the_same_generation_is_an_error_not_unchanged() {
        let (_dir, store) = open_store();
        let owner = MachineId::random();
        let me = MachineId::random();
        let run = run();
        let seen = approved();
        settle(
            &records(&store, owner, 3),
            &first(&run, &seen),
            DirectorState::Waiting,
            None,
        )
        .unwrap();
        let before = held(&store, &run);
        let error = settle(
            &records(&store, me, 3),
            &first(&run, &seen),
            DirectorState::Waiting,
            None,
        )
        .unwrap_err();
        assert!(
            matches!(
                error,
                DirectorRecordError::NotStored {
                    applied: Applied::NotOwner,
                    ..
                }
            ),
            "{error}"
        );
        let after = held(&store, &run);
        assert_eq!(after.owner, owner);
        assert_eq!(after.version, before.version);
    }

    #[test]
    fn the_director_writes_at_the_generation_its_guard_answers_not_its_ledgers() {
        let (_dir, store) = open_store();
        let me = MachineId::random();
        let run = run();
        let seen = approved();
        settle(
            &records(&store, me, 3),
            &first(&run, &seen),
            DirectorState::Waiting,
            None,
        )
        .unwrap();
        let waiting = vec![held(&store, &run).record];
        let ledger = Ledger::new(store.clone(), me, 2, shown());
        let tracker = FakeGitHub::new("fleet", Arc::new(|text: &str| text.to_owned()));
        let settings = DirectorSettings::default();
        let project = RunProject {
            id: crate::factory::runs::testing::project_id(),
            repo: "acme/app".into(),
            fleet_login: "fleet".into(),
            logins: vec!["fleet".into()],
            bot: None,
            host: None,
            finishing: BTreeMap::new(),
            host_login: None,
            overflow: None,
        };
        let director = Director {
            project: &project,
            guard: &AlwaysHeld(5),
            ledger: &ledger,
            tracker: &tracker,
            settings: &settings,
            snapshot: None,
            endings: Vec::new(),
            rounds: Rounds {
                stuck_rounds: 0,
                window_hours: 0,
                now_ms: 0,
            },
            never: OnceCell::new(),
            checks: super::Checks {
                required: &[],
                in_ci: false,
            },
        };
        director
            .sweep(&waiting, &BTreeSet::new(), &BTreeMap::new())
            .unwrap();
        let buried = held(&store, &run);
        assert_eq!(buried.record.state, DirectorState::Dead);
        assert_eq!(buried.record.reason.as_deref(), Some(LEFT_LABEL));
        assert_eq!(buried.record.generation, 5);
    }

    mod the_process_send_in_flight {
        use foundry_proto::ids::MachineId;

        use super::run;
        use crate::factory::runs::directing::Sending;

        #[test]
        fn a_send_held_through_the_process_set_holds_back_every_other_caller_of_it() {
            let me = MachineId(uuid::Uuid::new_v4());
            let held = Sending::process().hold(me, &run());
            assert!(held.is_some());
            assert!(Sending::process().hold(me, &run()).is_none());
            assert!(Sending::process().clone().hold(me, &run()).is_none());
            drop(held);
            assert!(Sending::process().hold(me, &run()).is_some());
        }

        #[test]
        fn the_doctest_that_refuses_a_second_set_names_the_path_sending_is_at() {
            let source = std::fs::read_to_string(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../..")
                    .join(file!()),
            )
            .unwrap();
            let doctest = format!(
                "/// ```compile_fail,E0599\n/// let _ = {}::default();\n/// ```\n#[derive(Clone)]\n#[cfg_attr(test, derive(Default))]\npub struct Sending(",
                std::any::type_name::<Sending>()
            );
            assert!(source.contains(&doctest), "{doctest}");
        }
    }

    mod director_retry {
        use std::cell::OnceCell;
        use std::collections::{BTreeMap, BTreeSet};
        use std::sync::{Arc, Mutex};

        use foundry_proto::factory::{
            DirectorDraft, DirectorState, DirectorStop, RunId, RunOutcome, StuckCode,
        };
        use foundry_proto::ids::MachineId;
        use foundry_proto::settings::{AnswersPerIssue, DirectorSettings, StuckRetryMode};
        use tempfile::TempDir;

        use super::{approved, run};
        use crate::factory::director_records::{DirectorRecords, Move, New};
        use crate::factory::github::fake::{FakeGitHub, FakeIssue, FakePull, Op};
        use crate::factory::github::{CheckState, CheckStatus, TrackerError};
        use crate::factory::ledger::Ledger;
        use crate::factory::ledger::testing::{open_store, shown};
        use crate::factory::runs::RunProject;
        use crate::factory::runs::directing::{
            ANSWERED, Checks, Director, LEFT_STUCK, NEWER_RETRY, PAUSED, Rounds, SERVER_FAILED,
            classify,
        };
        use crate::factory::runs::progress::{PullRequest, Seen};
        use crate::factory::runs::{Stop, StuckStop};
        use crate::factory::stuck_rounds::Ending;
        use crate::factory::worker::AlwaysHeld;
        use crate::store::Store;
        use crate::store::factory::StoredDirector;

        const REPO: &str = "acme/app";
        const BRANCH: &str = "fac/5-1";
        const HEAD: &str = "1111111111111111111111111111111111111111";
        const TIP: &str = "abcdef0123456789abcdef0123456789abcdef01";
        const NOW: u64 = 1_800_000_000_000;

        fn hub() -> FakeGitHub {
            let hub = FakeGitHub::new("fleet", Arc::new(|text: &str| text.to_owned()));
            hub.add_repo(REPO, "main");
            hub.set_tip(REPO, "main", TIP);
            hub.put_pull(REPO, FakePull::new(7, BRANCH, HEAD));
            hub
        }

        fn check(name: &str, state: CheckState) -> CheckStatus {
            CheckStatus {
                name: name.into(),
                state,
                conclusion: String::new(),
                url: None,
            }
        }

        fn red(hub: &FakeGitHub, sha: &str, names: &[&str]) {
            hub.put_checks(
                REPO,
                sha,
                names
                    .iter()
                    .map(|name| check(name, CheckState::Failed))
                    .collect(),
            );
        }

        fn stopped(code: StuckCode, api_error: Option<&str>) -> Seen {
            let decision = StuckStop {
                code,
                stop: Stop {
                    api_error: api_error.map(str::to_owned),
                    ..Stop::new("The session stopped.")
                },
            };
            Seen {
                stuck_stop: Some(serde_json::to_string(&decision).unwrap()),
                last_pr: Some(PullRequest {
                    pr: 7,
                    url: "https://github.com/acme/app/pull/7".into(),
                }),
                last_branch: Some(BRANCH.into()),
                ..approved()
            }
        }

        fn names(required: &[&str]) -> Vec<String> {
            required.iter().map(|name| (*name).to_owned()).collect()
        }

        fn classified(
            hub: &FakeGitHub,
            seen: &Seen,
            required: &[&str],
        ) -> Result<Option<DirectorDraft>, TrackerError> {
            let required = names(required);
            classify(
                hub,
                REPO,
                &run(),
                seen,
                &Checks {
                    required: &required,
                    in_ci: false,
                },
            )
        }

        fn retry(reason: &str, checks: &[&str], commit: Option<&str>) -> DirectorDraft {
            DirectorDraft::Retry {
                reason: reason.into(),
                checks: names(checks),
                default_commit: commit.map(str::to_owned),
            }
        }

        fn failing(check: &str) -> String {
            format!("`{check}` is failing on `main` too, at `abcdef0`.")
        }

        #[test]
        fn a_server_error_stop_is_a_retry_drafted_without_a_read_of_github() {
            let hub = hub();
            let seen = stopped(StuckCode::SessionApiError, Some("server_error"));
            assert_eq!(
                classified(&hub, &seen, &["test"]).unwrap(),
                Some(retry(SERVER_FAILED, &[], None))
            );
            assert_eq!(
                SERVER_FAILED,
                "The model's server failed on this run's request. Not this run's fault."
            );
            assert!(hub.calls().is_empty(), "{:?}", hub.calls());
        }

        #[test]
        fn an_api_error_of_another_kind_or_of_no_kind_is_no_retry() {
            let hub = hub();
            for kind in [Some("rate_limit"), Some("unknown"), None] {
                let seen = stopped(StuckCode::SessionApiError, kind);
                assert_eq!(classified(&hub, &seen, &[]).unwrap(), None, "{kind:?}");
            }
        }

        #[test]
        fn a_check_failing_on_the_head_and_on_the_default_branch_is_a_retry_naming_it() {
            let hub = hub();
            hub.put_checks(
                REPO,
                HEAD,
                vec![
                    check("test", CheckState::Failed),
                    check("lint", CheckState::Passed),
                ],
            );
            red(&hub, TIP, &["test"]);
            let seen = stopped(StuckCode::SessionStuck, None);
            let reason = format!("{} Not this run's fault.", failing("test"));
            assert_eq!(
                reason,
                "`test` is failing on `main` too, at `abcdef0`. Not this run's fault."
            );
            assert_eq!(
                classified(&hub, &seen, &["test", "lint"]).unwrap(),
                Some(retry(&reason, &["test"], Some(TIP)))
            );
        }

        #[test]
        fn three_checks_failing_on_both_heads_are_each_named_in_the_reason() {
            let hub = hub();
            red(&hub, HEAD, &["build", "lint", "test"]);
            red(&hub, TIP, &["build", "lint", "test"]);
            let seen = stopped(StuckCode::SessionStuck, None);
            let reason = format!(
                "{} {} {} Not this run's fault.",
                failing("build"),
                failing("lint"),
                failing("test")
            );
            assert_eq!(
                classified(&hub, &seen, &["build", "lint", "test"]).unwrap(),
                Some(retry(&reason, &["build", "lint", "test"], Some(TIP)))
            );
        }

        #[test]
        fn a_check_failing_on_the_head_and_passing_on_the_default_branch_is_no_retry() {
            let hub = hub();
            red(&hub, HEAD, &["test", "lint"]);
            hub.put_checks(
                REPO,
                TIP,
                vec![
                    check("test", CheckState::Failed),
                    check("lint", CheckState::Passed),
                ],
            );
            let seen = stopped(StuckCode::SessionStuck, None);
            assert_eq!(classified(&hub, &seen, &["test", "lint"]).unwrap(), None);
        }

        #[test]
        fn a_check_pending_or_missing_on_the_default_branch_is_no_failure_there() {
            let hub = hub();
            red(&hub, HEAD, &["test", "lint"]);
            hub.put_checks(
                REPO,
                TIP,
                vec![
                    check("test", CheckState::Failed),
                    check("lint", CheckState::Pending),
                ],
            );
            let seen = stopped(StuckCode::SessionStuck, None);
            assert_eq!(classified(&hub, &seen, &["test", "lint"]).unwrap(), None);
            hub.put_checks(REPO, TIP, vec![check("test", CheckState::Failed)]);
            assert_eq!(classified(&hub, &seen, &["test", "lint"]).unwrap(), None);
        }

        #[test]
        fn a_head_with_no_failed_check_is_no_retry() {
            let hub = hub();
            hub.put_checks(
                REPO,
                HEAD,
                vec![
                    check("test", CheckState::Pending),
                    check("lint", CheckState::Passed),
                ],
            );
            red(&hub, TIP, &["test", "lint"]);
            let seen = stopped(StuckCode::SessionStuck, None);
            assert_eq!(classified(&hub, &seen, &["test", "lint"]).unwrap(), None);
        }

        #[test]
        fn a_pull_request_against_another_base_is_no_retry() {
            let hub = hub();
            let mut pull = FakePull::new(7, BRANCH, HEAD).pull;
            pull.base_ref = "release".into();
            hub.set_pull(REPO, pull);
            red(&hub, HEAD, &["test"]);
            red(&hub, TIP, &["test"]);
            let seen = stopped(StuckCode::SessionStuck, None);
            assert_eq!(classified(&hub, &seen, &["test"]).unwrap(), None);
        }

        #[test]
        fn a_pull_request_the_run_never_reported_is_found_by_its_branch() {
            let hub = hub();
            red(&hub, HEAD, &["test"]);
            red(&hub, TIP, &["test"]);
            let seen = Seen {
                last_pr: None,
                ..stopped(StuckCode::SessionStuck, None)
            };
            let reason = format!("{} Not this run's fault.", failing("test"));
            assert_eq!(
                classified(&hub, &seen, &["test"]).unwrap(),
                Some(retry(&reason, &["test"], Some(TIP)))
            );
            assert!(
                hub.calls()
                    .iter()
                    .any(|(op, _)| *op == Op::OpenPullRequestsOnHead),
                "{:?}",
                hub.calls()
            );
        }

        #[test]
        fn a_pull_request_from_a_fork_on_the_runs_branch_name_is_not_its_pull_request() {
            const FORK_HEAD: &str = "2222222222222222222222222222222222222222";
            let hub = FakeGitHub::new("fleet", Arc::new(|text: &str| text.to_owned()));
            hub.add_repo(REPO, "main");
            hub.set_tip(REPO, "main", TIP);
            let mut fork = FakePull::new(3, BRANCH, FORK_HEAD);
            fork.pull.cross_repository = true;
            hub.put_pull(REPO, fork);
            red(&hub, FORK_HEAD, &["test"]);
            red(&hub, TIP, &["test"]);
            let seen = Seen {
                last_pr: None,
                ..stopped(StuckCode::SessionStuck, None)
            };
            assert_eq!(classified(&hub, &seen, &["test"]).unwrap(), None);
        }

        #[test]
        fn a_run_with_no_open_pull_request_is_no_retry() {
            let hub = hub();
            red(&hub, HEAD, &["test"]);
            red(&hub, TIP, &["test"]);
            let seen = Seen {
                last_pr: None,
                last_branch: Some("fac/5-9".into()),
                ..stopped(StuckCode::SessionStuck, None)
            };
            assert_eq!(classified(&hub, &seen, &["test"]).unwrap(), None);
            let mut closed = FakePull::new(7, BRANCH, HEAD).pull;
            closed.open = false;
            hub.set_pull(REPO, closed);
            let seen = stopped(StuckCode::SessionStuck, None);
            assert_eq!(classified(&hub, &seen, &["test"]).unwrap(), None);
        }

        #[test]
        fn a_project_with_no_required_checks_is_no_retry_and_reads_nothing() {
            let hub = hub();
            red(&hub, HEAD, &["test"]);
            red(&hub, TIP, &["test"]);
            let seen = stopped(StuckCode::SessionStuck, None);
            assert_eq!(classified(&hub, &seen, &[]).unwrap(), None);
            assert!(hub.calls().is_empty(), "{:?}", hub.calls());
        }

        #[test]
        fn a_project_gated_in_ci_reads_the_actions_checks() {
            let hub = hub();
            hub.put_actions_checks(REPO, HEAD, vec![check("test", CheckState::Failed)]);
            hub.put_actions_checks(REPO, TIP, vec![check("test", CheckState::Failed)]);
            let seen = stopped(StuckCode::SessionStuck, None);
            let required = names(&["test"]);
            let draft = classify(
                &hub,
                REPO,
                &run(),
                &seen,
                &Checks {
                    required: &required,
                    in_ci: true,
                },
            )
            .unwrap();
            let reason = format!("{} Not this run's fault.", failing("test"));
            assert_eq!(draft, Some(retry(&reason, &["test"], Some(TIP))));
            assert!(!hub.calls().iter().any(|(op, _)| *op == Op::Checks));
        }

        #[test]
        fn a_failed_read_of_github_is_an_error_not_a_classification() {
            let hub = hub();
            red(&hub, HEAD, &["test"]);
            red(&hub, TIP, &["test"]);
            hub.fail(Op::Checks, 1);
            let seen = stopped(StuckCode::SessionStuck, None);
            assert!(classified(&hub, &seen, &["test"]).is_err());
        }

        #[test]
        fn every_stop_it_never_takes_is_no_retry_with_red_checks_on_both_heads_and_no_read() {
            let base = || stopped(StuckCode::SessionStuck, None);
            let server = || stopped(StuckCode::SessionApiError, Some("server_error"));
            let coded = |code: StuckCode| Seen {
                last_pr: base().last_pr,
                ..stopped(code, Some("server_error"))
            };
            let cases: Vec<(&str, Seen)> = vec![
                ("not retryable", coded(StuckCode::TextChangedDuringBuild)),
                (
                    "no approval",
                    Seen {
                        approved_at: None,
                        ..server()
                    },
                ),
                (
                    "on vims",
                    Seen {
                        machine: Some("vims".into()),
                        ..server()
                    },
                ),
                ("stopped by hand", coded(StuckCode::StopRequested)),
                (
                    "stop requested",
                    Seen {
                        stop_requested: true,
                        ..server()
                    },
                ),
                (
                    "review send-back with red checks",
                    Seen {
                        sent_back_kind: Some("review".into()),
                        ..base()
                    },
                ),
                ("review-no-progress", coded(StuckCode::ReviewNoProgress)),
                ("review-no-change", coded(StuckCode::ReviewNoChange)),
                ("arbiter-unsure", coded(StuckCode::ArbiterUnsure)),
                (
                    "arbiter-could-not-rule",
                    coded(StuckCode::ArbiterCouldNotRule),
                ),
                ("arbiter-ruled-again", coded(StuckCode::ArbiterRuledAgain)),
                ("gate-no-change", coded(StuckCode::GateNoChange)),
                ("gate-could-not-run", coded(StuckCode::GateCouldNotRun)),
            ];
            for (case, seen) in cases {
                let hub = hub();
                red(&hub, HEAD, &["test"]);
                red(&hub, TIP, &["test"]);
                assert_eq!(classified(&hub, &seen, &["test"]).unwrap(), None, "{case}");
                assert!(hub.calls().is_empty(), "{case}: {:?}", hub.calls());
            }
        }

        mod server_error_after_a_review {
            use super::*;
            use crate::factory::runs::directing::NEVER_RETRIED;

            fn after_a_review(code: StuckCode, api_error: Option<&str>) -> Seen {
                Seen {
                    sent_back_kind: Some("review".into()),
                    ..stopped(code, api_error)
                }
            }

            fn reads(seen: &Seen) -> (Option<DirectorDraft>, usize) {
                let hub = hub();
                red(&hub, HEAD, &["test"]);
                red(&hub, TIP, &["test"]);
                let draft = classified(&hub, seen, &["test"]).unwrap();
                (draft, hub.calls().len())
            }

            #[test]
            fn a_server_error_after_a_review_is_drafted_a_retry() {
                let seen = after_a_review(StuckCode::SessionApiError, Some("server_error"));
                assert_eq!(reads(&seen), (Some(retry(SERVER_FAILED, &[], None)), 0));

                let rig = Rig::new();
                rig.retry(&seen);
                let held = rig.record().unwrap().record;
                assert_eq!(held.state, DirectorState::Drafted);
                assert_eq!(held.draft, Some(retry(SERVER_FAILED, &[], None)));
            }

            #[test]
            fn every_other_stop_after_a_review_is_not_drafted() {
                let mut cases: Vec<Seen> = NEVER_RETRIED
                    .into_iter()
                    .chain([
                        StuckCode::SessionStuck,
                        StuckCode::SessionGone,
                        StuckCode::GateRetriesUsedUp,
                    ])
                    .flat_map(|code| {
                        [None, Some("server_error")]
                            .map(|error| after_a_review(code.clone(), error))
                    })
                    .collect();
                cases.extend(
                    [None, Some("rate_limit"), Some("overloaded")]
                        .map(|error| after_a_review(StuckCode::SessionApiError, error)),
                );
                let server = || after_a_review(StuckCode::SessionApiError, Some("server_error"));
                cases.extend([
                    Seen {
                        approved_at: None,
                        ..server()
                    },
                    Seen {
                        machine: Some("vims".into()),
                        ..server()
                    },
                    Seen {
                        stop_requested: true,
                        ..server()
                    },
                ]);
                for seen in cases {
                    let case = format!("{:?} {:?}", seen.stuck_stop, seen.machine);
                    assert_eq!(reads(&seen), (None, 0), "{case}");
                }
            }

            #[test]
            fn each_code_that_is_never_retried_is_named_and_not_drafted_with_or_without_a_review() {
                for code in [
                    StuckCode::StopRequested,
                    StuckCode::ReviewNoProgress,
                    StuckCode::ReviewNoChange,
                    StuckCode::ArbiterUnsure,
                    StuckCode::ArbiterCouldNotRule,
                    StuckCode::ArbiterRuledAgain,
                    StuckCode::GateNoChange,
                    StuckCode::GateCouldNotRun,
                ] {
                    assert!(NEVER_RETRIED.contains(&code), "{code:?}");
                    for kind in [None, Some("review"), Some("gate")] {
                        let seen = Seen {
                            sent_back_kind: kind.map(str::to_owned),
                            ..stopped(code.clone(), Some("server_error"))
                        };
                        assert_eq!(reads(&seen), (None, 0), "{code:?} {kind:?}");
                    }
                }
                assert_eq!(NEVER_RETRIED.len(), 8);
            }
        }

        struct Rig {
            _dir: TempDir,
            store: Arc<Mutex<Store>>,
            me: MachineId,
            ledger: Ledger,
            hub: FakeGitHub,
            settings: DirectorSettings,
            project: RunProject,
            required: Vec<String>,
            endings: Vec<(u64, Option<Ending>)>,
            stuck_rounds: u64,
        }

        impl Rig {
            fn new() -> Self {
                let (dir, store) = open_store();
                let me = MachineId::random();
                let ledger = Ledger::new(store.clone(), me, 5, shown());
                let hub = hub();
                hub.put_issue(
                    REPO,
                    5,
                    FakeIssue {
                        title: "Add the retry".into(),
                        body: "## Outcome".into(),
                        labels: vec!["factory:stuck".into()],
                        ..FakeIssue::default()
                    },
                );
                hub.set_director(Some("ada"));
                red(&hub, HEAD, &["test"]);
                red(&hub, TIP, &["test"]);
                let mut settings = DirectorSettings::default();
                settings.stuck_retry = StuckRetryMode::Draft;
                Self {
                    _dir: dir,
                    store,
                    me,
                    ledger,
                    hub,
                    settings,
                    project: RunProject {
                        id: crate::factory::runs::testing::project_id(),
                        repo: REPO.into(),
                        fleet_login: "fleet".into(),
                        logins: vec!["fleet".into()],
                        bot: None,
                        host: None,
                        finishing: BTreeMap::new(),
                        host_login: None,
                        overflow: None,
                    },
                    required: names(&["test"]),
                    endings: Vec::new(),
                    stuck_rounds: 0,
                }
            }

            fn director(&self) -> Director<'_> {
                Director {
                    project: &self.project,
                    guard: &AlwaysHeld(5),
                    ledger: &self.ledger,
                    tracker: &self.hub,
                    settings: &self.settings,
                    snapshot: None,
                    endings: self.endings.clone(),
                    rounds: Rounds {
                        stuck_rounds: self.stuck_rounds,
                        window_hours: 24,
                        now_ms: NOW,
                    },
                    never: OnceCell::new(),
                    checks: Checks {
                        required: &self.required,
                        in_ci: false,
                    },
                }
            }

            fn retry_at(&self, run: &RunId, seen: &Seen) {
                self.director().retry(run, seen).unwrap();
            }

            fn retry(&self, seen: &Seen) {
                self.retry_at(&run(), seen);
            }

            fn record(&self) -> Option<StoredDirector> {
                self.store.lock().unwrap().director_record(&run()).unwrap()
            }

            fn records(&self) -> DirectorRecords {
                DirectorRecords::new(self.store.clone(), self.me, 5, shown())
            }
        }

        fn the_test_retry() -> DirectorDraft {
            let reason = format!("{} Not this run's fault.", failing("test"));
            retry(&reason, &["test"], Some(TIP))
        }

        #[test]
        fn with_stuck_retry_off_the_stop_is_neither_read_nor_recorded() {
            let mut rig = Rig::new();
            rig.settings.stuck_retry = StuckRetryMode::Off;
            rig.retry(&stopped(StuckCode::SessionStuck, None));
            assert!(rig.record().is_none());
            assert!(rig.hub.calls().is_empty(), "{:?}", rig.hub.calls());
        }

        #[test]
        fn a_fitting_stop_is_written_straight_to_drafted_with_its_draft_approval_and_mode() {
            let rig = Rig::new();
            rig.retry(&stopped(StuckCode::SessionStuck, None));
            let held = rig.record().unwrap().record;
            assert_eq!(held.state, DirectorState::Drafted);
            assert_eq!(held.reason, None);
            assert_eq!(
                held.stop,
                DirectorStop::StuckRetry {
                    mode: StuckRetryMode::Draft
                }
            );
            assert_eq!(held.draft, Some(the_test_retry()));
            assert_eq!(held.approved_at, "2026-12-18T09:00:00Z");
            assert_eq!(held.approved_by, "tomkaczocha");
            assert_eq!(
                held.title_digest,
                crate::factory::text::sha256("Add the retry")
            );
            assert_eq!(held.body_digest, crate::factory::text::sha256("## Outcome"));
            assert_eq!(held.generation, 5);
        }

        #[test]
        fn a_server_error_stop_is_drafted_with_its_reason() {
            let rig = Rig::new();
            rig.retry(&stopped(StuckCode::SessionApiError, Some("server_error")));
            let held = rig.record().unwrap().record;
            assert_eq!(held.state, DirectorState::Drafted);
            assert_eq!(held.draft, Some(retry(SERVER_FAILED, &[], None)));
        }

        #[test]
        fn a_stop_classified_not_drafted_stays_so_when_the_default_branch_goes_red_later() {
            let rig = Rig::new();
            rig.hub
                .put_checks(REPO, TIP, vec![check("test", CheckState::Passed)]);
            let seen = stopped(StuckCode::SessionStuck, None);
            rig.retry(&seen);
            let first = rig.record().unwrap();
            assert_eq!(first.record.state, DirectorState::NotDrafted);
            assert_eq!(first.record.draft, None);
            red(&rig.hub, TIP, &["test"]);
            let calls = rig.hub.calls().len();
            rig.retry(&seen);
            let after = rig.record().unwrap();
            assert_eq!(after.record, first.record);
            assert_eq!(after.version, first.version);
            assert_eq!(rig.hub.calls().len(), calls, "{:?}", rig.hub.calls());
        }

        #[test]
        fn a_stop_it_never_takes_is_not_drafted() {
            let rig = Rig::new();
            rig.retry(&Seen {
                sent_back_kind: Some("review".into()),
                ..stopped(StuckCode::SessionStuck, None)
            });
            assert_eq!(
                rig.record().unwrap().record.state,
                DirectorState::NotDrafted
            );
        }

        #[test]
        fn a_failed_read_writes_nothing_and_the_next_pass_classifies_again() {
            let rig = Rig::new();
            rig.hub.fail(Op::BranchTip, 1);
            let seen = stopped(StuckCode::SessionStuck, None);
            rig.retry(&seen);
            assert!(rig.record().is_none());
            rig.retry(&seen);
            let held = rig.record().unwrap().record;
            assert_eq!(held.state, DirectorState::Drafted);
            assert_eq!(held.draft, Some(the_test_retry()));
        }

        #[test]
        fn an_issue_stuck_rounds_would_hold_leaves_the_retry_for_a_person() {
            let mut rig = Rig::new();
            rig.stuck_rounds = 1;
            rig.endings = vec![(
                5,
                Some(Ending {
                    run: run(),
                    outcome: RunOutcome::Stuck,
                    ms: Some(NOW - 1_000),
                }),
            )];
            rig.retry(&stopped(StuckCode::SessionStuck, None));
            let held = rig.record().unwrap().record;
            assert_eq!(held.state, DirectorState::LeftForPerson);
            assert!(
                held.reason
                    .as_deref()
                    .is_some_and(|reason| reason.starts_with("held: 1 stuck endings")),
                "{:?}",
                held.reason
            );
        }

        #[test]
        fn an_issue_the_director_already_answered_leaves_the_retry_for_a_person() {
            let mut rig = Rig::new();
            rig.settings.answers_per_issue = AnswersPerIssue::new(1).unwrap();
            let earlier = RunId::new(REPO, 5, 1).unwrap();
            let records = rig.records();
            records
                .write(New {
                    run: earlier.clone(),
                    stop: DirectorStop::StuckRetry {
                        mode: StuckRetryMode::Draft,
                    },
                    title: "Add the retry",
                    body: "## Outcome",
                    approved_at: "2026-12-18T09:00:00Z",
                    approved_by: "tomkaczocha",
                    apps: &[],
                    state: DirectorState::Waiting,
                    reason: None,
                })
                .unwrap();
            records
                .move_to(
                    &earlier,
                    foundry_proto::factory::DirectorStateName::Waiting,
                    Move {
                        comment: Some("posted".into()),
                        ..Move::to(DirectorState::Posted)
                    },
                )
                .unwrap();
            let later = RunId::new(REPO, 5, 2).unwrap();
            rig.retry_at(&later, &stopped(StuckCode::SessionStuck, None));
            let held = rig
                .store
                .lock()
                .unwrap()
                .director_record(&later)
                .unwrap()
                .unwrap()
                .record;
            assert_eq!(held.state, DirectorState::LeftForPerson);
            assert_eq!(held.reason.as_deref(), Some(ANSWERED));
        }

        #[test]
        fn while_paused_a_fitting_stop_waits_and_is_drafted_with_its_first_reason_after() {
            let mut rig = Rig::new();
            rig.settings.paused = true;
            let seen = stopped(StuckCode::SessionStuck, None);
            rig.retry(&seen);
            let waiting = rig.record().unwrap().record;
            assert_eq!(waiting.state, DirectorState::Waiting);
            assert_eq!(waiting.reason.as_deref(), Some(PAUSED));
            assert_eq!(waiting.draft, Some(the_test_retry()));
            rig.hub
                .put_checks(REPO, TIP, vec![check("test", CheckState::Passed)]);
            let calls = rig.hub.calls().len();
            let version = rig.record().unwrap().version;
            rig.retry(&seen);
            assert_eq!(rig.record().unwrap().version, version);
            assert_eq!(rig.record().unwrap().record.state, DirectorState::Waiting);
            rig.settings.paused = false;
            rig.retry(&seen);
            let drafted = rig.record().unwrap().record;
            assert_eq!(drafted.state, DirectorState::Drafted);
            assert_eq!(drafted.reason, None);
            assert_eq!(drafted.draft, Some(the_test_retry()));
            assert!(
                !rig.hub.calls()[calls..]
                    .iter()
                    .any(|(op, _)| matches!(op, Op::Checks | Op::BranchTip | Op::PullRequest)),
                "{:?}",
                rig.hub.calls()
            );
        }

        #[test]
        fn a_poster_that_never_answers_keeps_the_retry_waiting() {
            let rig = Rig::new();
            rig.hub.set_director(None);
            rig.retry(&stopped(StuckCode::SessionStuck, None));
            let held = rig.record().unwrap().record;
            assert_eq!(held.state, DirectorState::Waiting);
            assert!(held.reason.is_some());
            assert_eq!(held.draft, Some(the_test_retry()));
        }

        #[test]
        fn a_waiting_reason_that_changes_is_written_again() {
            let mut rig = Rig::new();
            rig.settings.paused = true;
            let seen = stopped(StuckCode::SessionStuck, None);
            rig.retry(&seen);
            rig.settings.paused = false;
            rig.hub.set_director(None);
            rig.retry(&seen);
            let held = rig.record().unwrap().record;
            assert_eq!(held.state, DirectorState::Waiting);
            let reason = held.reason.expect("a reason to wait");
            assert_ne!(reason, PAUSED);
            assert_eq!(held.draft, Some(the_test_retry()));
        }

        #[test]
        fn the_retries_are_the_waiting_and_undecided_drafted_stuck_records() {
            let rig = Rig::new();
            rig.retry(&stopped(StuckCode::SessionStuck, None));
            let drafted = rig.record().unwrap();
            let director = rig.director();
            assert_eq!(
                director.retries(std::slice::from_ref(&drafted)),
                vec![drafted.record.clone()]
            );
            let mut decided = drafted.clone();
            decided.record.decision =
                Some(foundry_proto::factory::DirectorDecision::Left { machine: rig.me });
            assert!(director.retries(&[decided]).is_empty());
            let mut asked = drafted.clone();
            asked.record.stop = DirectorStop::NeedsInfo {
                mode: foundry_proto::settings::NeedsInfoMode::Draft,
            };
            assert!(director.retries(&[asked]).is_empty());
            let mut not_drafted = drafted;
            not_drafted.record.state = DirectorState::NotDrafted;
            assert!(director.retries(&[not_drafted]).is_empty());
        }

        #[test]
        fn a_drafted_retry_whose_issue_left_factory_stuck_is_dead() {
            let rig = Rig::new();
            rig.retry(&stopped(StuckCode::SessionStuck, None));
            let director = rig.director();
            let retries = director.retries(&[rig.record().unwrap()]);
            director
                .sweep_retries(&retries, &BTreeSet::from([5]), &BTreeMap::new())
                .unwrap();
            assert_eq!(rig.record().unwrap().record.state, DirectorState::Drafted);
            director
                .sweep_retries(&retries, &BTreeSet::new(), &BTreeMap::new())
                .unwrap();
            let dead = rig.record().unwrap().record;
            assert_eq!(dead.state, DirectorState::Dead);
            assert_eq!(dead.reason.as_deref(), Some(LEFT_STUCK));
            assert_eq!(
                LEFT_STUCK,
                "The issue left factory:stuck before the retry was sent."
            );
        }

        #[test]
        fn a_waiting_retry_whose_issue_left_factory_stuck_is_dead() {
            let mut rig = Rig::new();
            rig.settings.paused = true;
            rig.retry(&stopped(StuckCode::SessionStuck, None));
            let director = rig.director();
            let retries = director.retries(&[rig.record().unwrap()]);
            director
                .sweep_retries(&retries, &BTreeSet::new(), &BTreeMap::new())
                .unwrap();
            let dead = rig.record().unwrap().record;
            assert_eq!(dead.state, DirectorState::Dead);
            assert_eq!(dead.reason.as_deref(), Some(LEFT_STUCK));
        }

        #[test]
        fn a_drafted_retry_of_an_older_attempt_than_the_issues_newest_run_is_dead() {
            let rig = Rig::new();
            rig.retry(&stopped(StuckCode::SessionStuck, None));
            let director = rig.director();
            let retries = director.retries(&[rig.record().unwrap()]);
            let same = run();
            director
                .sweep_retries(
                    &retries,
                    &BTreeSet::from([5]),
                    &BTreeMap::from([(5, &same)]),
                )
                .unwrap();
            assert_eq!(rig.record().unwrap().record.state, DirectorState::Drafted);
            let newer = RunId::new(REPO, 5, run().attempt() + 1).unwrap();
            director
                .sweep_retries(
                    &retries,
                    &BTreeSet::from([5]),
                    &BTreeMap::from([(5, &newer)]),
                )
                .unwrap();
            let dead = rig.record().unwrap().record;
            assert_eq!(dead.state, DirectorState::Dead);
            assert_eq!(dead.reason.as_deref(), Some(NEWER_RETRY));
            assert_eq!(
                NEWER_RETRY,
                "A newer run of the issue started before the retry was sent."
            );
        }

        fn waiting_with_no_draft(rig: &Rig) {
            rig.records()
                .write(New {
                    run: run(),
                    stop: DirectorStop::StuckRetry {
                        mode: StuckRetryMode::Draft,
                    },
                    title: "Add the retry",
                    body: "## Outcome",
                    approved_at: "2026-12-18T09:00:00Z",
                    approved_by: "tomkaczocha",
                    apps: &[],
                    state: DirectorState::Waiting,
                    reason: None,
                })
                .unwrap();
        }

        #[test]
        fn a_waiting_retry_whose_draft_was_never_written_is_classified_again_and_drafted() {
            let rig = Rig::new();
            waiting_with_no_draft(&rig);
            rig.retry(&stopped(StuckCode::SessionStuck, None));
            let held = rig.record().unwrap().record;
            assert_eq!(held.state, DirectorState::Drafted);
            assert_eq!(held.reason, None);
            assert_eq!(held.draft, Some(the_test_retry()));
        }

        #[test]
        fn a_waiting_retry_with_no_draft_that_no_longer_fits_is_not_drafted() {
            let rig = Rig::new();
            waiting_with_no_draft(&rig);
            rig.hub
                .put_checks(REPO, TIP, vec![check("test", CheckState::Passed)]);
            rig.retry(&stopped(StuckCode::SessionStuck, None));
            let held = rig.record().unwrap().record;
            assert_eq!(held.state, DirectorState::NotDrafted);
            assert_eq!(held.draft, None);
        }

        #[test]
        fn a_waiting_retry_with_no_draft_on_an_issue_stuck_rounds_holds_is_left_for_a_person() {
            let mut rig = Rig::new();
            waiting_with_no_draft(&rig);
            rig.stuck_rounds = 1;
            rig.endings = vec![(
                5,
                Some(Ending {
                    run: run(),
                    outcome: RunOutcome::Stuck,
                    ms: Some(NOW - 1_000),
                }),
            )];
            rig.retry(&stopped(StuckCode::SessionStuck, None));
            let held = rig.record().unwrap().record;
            assert_eq!(held.state, DirectorState::LeftForPerson);
            assert!(
                held.reason
                    .as_deref()
                    .is_some_and(|reason| reason.starts_with("held: 1 stuck endings")),
                "{:?}",
                held.reason
            );
            assert_eq!(held.draft, None);
        }

        #[test]
        fn a_waiting_retry_with_no_draft_stays_so_when_the_read_fails() {
            let rig = Rig::new();
            waiting_with_no_draft(&rig);
            let before = rig.record().unwrap();
            rig.hub.fail(Op::BranchTip, 1);
            rig.retry(&stopped(StuckCode::SessionStuck, None));
            assert_eq!(rig.record().unwrap().version, before.version);
            rig.retry(&stopped(StuckCode::SessionStuck, None));
            assert_eq!(rig.record().unwrap().record.state, DirectorState::Drafted);
        }

        #[test]
        fn a_retry_that_moved_on_since_it_was_listed_is_left_alone() {
            let rig = Rig::new();
            rig.retry(&stopped(StuckCode::SessionStuck, None));
            let director = rig.director();
            let retries = director.retries(&[rig.record().unwrap()]);
            rig.records()
                .move_to(
                    &run(),
                    foundry_proto::factory::DirectorStateName::Drafted,
                    Move {
                        decision: Some(foundry_proto::factory::DirectorDecision::Sent {
                            machine: rig.me,
                        }),
                        ..Move::to(DirectorState::Sending)
                    },
                )
                .unwrap();
            director
                .sweep_retries(&retries, &BTreeSet::new(), &BTreeMap::new())
                .unwrap();
            assert_eq!(rig.record().unwrap().record.state, DirectorState::Sending);
        }

        mod director_sends_retries {
            use super::*;
            use crate::factory::runs::directing::{Desk, Sending, waits_for};

            fn sending() -> Rig {
                let mut rig = Rig::new();
                rig.settings.stuck_retry = StuckRetryMode::Send;
                rig
            }

            #[test]
            fn under_send_a_fitting_stop_is_held_for_the_director_with_its_mode() {
                let rig = sending();
                rig.retry(&stopped(StuckCode::SessionStuck, None));
                let held = rig.record().unwrap().record;
                assert_eq!(held.state, DirectorState::Held);
                assert_eq!(held.reason, None);
                assert_eq!(
                    held.stop,
                    DirectorStop::StuckRetry {
                        mode: StuckRetryMode::Send
                    }
                );
                assert_eq!(held.draft, Some(the_test_retry()));
                assert_eq!(held.decision, None);
            }

            #[test]
            fn a_draft_written_under_draft_stays_a_persons_once_the_mode_is_send() {
                let mut rig = Rig::new();
                let seen = stopped(StuckCode::SessionStuck, None);
                rig.retry(&seen);
                let version = rig.record().unwrap().version;
                rig.settings.stuck_retry = StuckRetryMode::Send;
                rig.retry(&seen);
                let kept = rig.record().unwrap();
                assert_eq!(kept.version, version);
                assert_eq!(kept.record.state, DirectorState::Drafted);
                assert_eq!(
                    kept.record.stop,
                    DirectorStop::StuckRetry {
                        mode: StuckRetryMode::Draft
                    }
                );
            }

            #[test]
            fn a_draft_first_written_waiting_under_pause_is_a_persons_once_pause_lifts() {
                let mut rig = sending();
                rig.settings.paused = true;
                let seen = stopped(StuckCode::SessionStuck, None);
                rig.retry(&seen);
                assert_eq!(rig.record().unwrap().record.state, DirectorState::Waiting);
                rig.settings.paused = false;
                rig.retry(&seen);
                let drafted = rig.record().unwrap().record;
                assert_eq!(drafted.state, DirectorState::Drafted);
                assert_eq!(drafted.reason, None);
                assert_eq!(drafted.draft, Some(the_test_retry()));
            }

            #[test]
            fn a_draft_first_written_waiting_on_a_poster_is_a_persons_once_it_can_post() {
                let rig = sending();
                rig.hub.set_director(None);
                let seen = stopped(StuckCode::SessionStuck, None);
                rig.retry(&seen);
                assert_eq!(rig.record().unwrap().record.state, DirectorState::Waiting);
                rig.hub.set_director(Some("ada"));
                rig.retry(&seen);
                assert_eq!(rig.record().unwrap().record.state, DirectorState::Drafted);
            }

            #[test]
            fn a_waiting_record_with_no_draft_under_send_is_held_once_recovered() {
                let rig = sending();
                rig.records()
                    .write(New {
                        run: run(),
                        stop: DirectorStop::StuckRetry {
                            mode: StuckRetryMode::Send,
                        },
                        title: "Add the retry",
                        body: "## Outcome",
                        approved_at: "2026-12-18T09:00:00Z",
                        approved_by: "tomkaczocha",
                        apps: &[],
                        state: DirectorState::Waiting,
                        reason: None,
                    })
                    .unwrap();
                rig.retry(&stopped(StuckCode::SessionStuck, None));
                let held = rig.record().unwrap().record;
                assert_eq!(held.state, DirectorState::Held);
                assert_eq!(held.draft, Some(the_test_retry()));
            }

            #[test]
            fn a_held_retry_whose_default_branch_cannot_be_read_waits_on_the_default_branch_and_says_so_in_the_log()
             {
                let rig = sending();
                rig.retry(&stopped(StuckCode::SessionStuck, None));
                rig.hub.fail(Op::DefaultBranch, 1);
                let logged = crate::test_log::Logged::default();
                let _capture = logged.capture();

                let records = rig.records();
                let sending = Sending::default();
                let desk = Desk {
                    project: rig.project.id,
                    repo: REPO,
                    me: rig.me,
                    sending: &sending,
                    guard: &AlwaysHeld(5),
                    tracker: &rig.hub,
                    records: &records,
                    settings: &rig.settings,
                    instructors: &[],
                    authors: rig.project.identity(),
                };
                desk.send_held(&run(), &[], false).unwrap();

                let held = rig.record().unwrap().record;
                assert_eq!(held.state, DirectorState::Held);
                assert_eq!(
                    held.reason.as_deref(),
                    Some("Waits for `test` to pass on the default branch.")
                );
                assert!(rig.hub.writes().is_empty(), "{:?}", rig.hub.writes());
                assert!(
                    logged.warnings().iter().any(|line| {
                        line.contains(&run().to_string())
                            && line.contains(
                                "the default branch a held retry waits on could not be read",
                            )
                    }),
                    "{}",
                    logged.text()
                );
            }

            #[test]
            fn what_a_held_retry_waits_for_names_each_check_and_the_branch_or_the_default_branch() {
                let checks = ["test".to_string(), "lint".into(), "build".into()];
                assert_eq!(
                    waits_for(&checks, Some("main")),
                    "Waits for `test`, `lint` and `build` to pass on `main`."
                );
                assert_eq!(
                    waits_for(&checks[..1], None),
                    "Waits for `test` to pass on the default branch."
                );
            }

            #[test]
            fn a_waiting_record_first_written_under_send_is_drafted_once_recovered_under_draft() {
                let mut rig = Rig::new();
                rig.records()
                    .write(New {
                        run: run(),
                        stop: DirectorStop::StuckRetry {
                            mode: StuckRetryMode::Send,
                        },
                        title: "Add the retry",
                        body: "## Outcome",
                        approved_at: "2026-12-18T09:00:00Z",
                        approved_by: "tomkaczocha",
                        apps: &[],
                        state: DirectorState::Waiting,
                        reason: None,
                    })
                    .unwrap();
                rig.settings.stuck_retry = StuckRetryMode::Draft;
                rig.retry(&stopped(StuckCode::SessionStuck, None));
                let drafted = rig.record().unwrap().record;
                assert_eq!(drafted.state, DirectorState::Drafted);
                assert_eq!(drafted.draft, Some(the_test_retry()));
            }

            #[test]
            fn a_waiting_record_first_written_under_draft_is_drafted_once_recovered_under_send() {
                let mut rig = Rig::new();
                rig.records()
                    .write(New {
                        run: run(),
                        stop: DirectorStop::StuckRetry {
                            mode: StuckRetryMode::Draft,
                        },
                        title: "Add the retry",
                        body: "## Outcome",
                        approved_at: "2026-12-18T09:00:00Z",
                        approved_by: "tomkaczocha",
                        apps: &[],
                        state: DirectorState::Waiting,
                        reason: None,
                    })
                    .unwrap();
                rig.settings.stuck_retry = StuckRetryMode::Send;
                rig.retry(&stopped(StuckCode::SessionStuck, None));
                assert_eq!(rig.record().unwrap().record.state, DirectorState::Drafted);
            }

            #[test]
            fn a_held_retry_is_one_of_the_retries_and_dies_once_its_issue_leaves_factory_stuck() {
                let rig = sending();
                rig.retry(&stopped(StuckCode::SessionStuck, None));
                let held = rig.record().unwrap();
                let director = rig.director();
                let retries = director.retries(std::slice::from_ref(&held));
                assert_eq!(retries, vec![held.record.clone()]);
                director
                    .sweep_retries(&retries, &BTreeSet::new(), &BTreeMap::new())
                    .unwrap();
                let dead = rig.record().unwrap().record;
                assert_eq!(dead.state, DirectorState::Dead);
                assert_eq!(dead.reason.as_deref(), Some(LEFT_STUCK));
            }

            #[test]
            fn under_send_the_answers_per_issue_limit_still_leaves_the_stop_for_a_person() {
                let mut rig = sending();
                rig.settings.answers_per_issue = AnswersPerIssue::new(1).unwrap();
                let first = RunId::new(REPO, 5, 1).unwrap();
                rig.records()
                    .write(New {
                        run: first.clone(),
                        stop: DirectorStop::StuckRetry {
                            mode: StuckRetryMode::Send,
                        },
                        title: "Add the retry",
                        body: "## Outcome",
                        approved_at: "2026-12-18T09:00:00Z",
                        approved_by: "tomkaczocha",
                        apps: &[],
                        state: DirectorState::Waiting,
                        reason: None,
                    })
                    .unwrap();
                rig.records()
                    .move_to(
                        &first,
                        foundry_proto::factory::DirectorStateName::Waiting,
                        Move {
                            draft: Some(retry(SERVER_FAILED, &[], None)),
                            ..Move::to(DirectorState::Held)
                        },
                    )
                    .unwrap();
                rig.records()
                    .move_to(
                        &first,
                        foundry_proto::factory::DirectorStateName::Held,
                        Move {
                            decision: Some(foundry_proto::factory::DirectorDecision::Director),
                            ..Move::to(DirectorState::Sending)
                        },
                    )
                    .unwrap();
                rig.records()
                    .move_to(
                        &first,
                        foundry_proto::factory::DirectorStateName::Sending,
                        Move {
                            comment: Some(
                                "https://github.com/acme/app/issues/5#issuecomment-1".into(),
                            ),
                            ..Move::to(DirectorState::Posted)
                        },
                    )
                    .unwrap();
                let second = RunId::new(REPO, 5, 2).unwrap();
                rig.retry_at(&second, &stopped(StuckCode::SessionStuck, None));
                let left = rig
                    .store
                    .lock()
                    .unwrap()
                    .director_record(&second)
                    .unwrap()
                    .unwrap()
                    .record;
                assert_eq!(left.state, DirectorState::LeftForPerson);
                assert_eq!(left.reason.as_deref(), Some(ANSWERED));
            }
        }

        mod director_thread {
            use super::*;
            use foundry_proto::director_thread::{DirectorEvent, DirectorEventKind};
            use foundry_proto::factory::FactoryBody;

            fn events(rig: &Rig) -> Vec<DirectorEvent> {
                rig.ledger
                    .director_thread()
                    .read()
                    .unwrap()
                    .into_iter()
                    .filter_map(|body| match body {
                        FactoryBody::DirectorEvent(event) => Some(event),
                        _ => None,
                    })
                    .collect()
            }

            fn one_drafted_retry(rig: &Rig) {
                let events = events(rig);
                assert_eq!(events.len(), 1, "{events:?}");
                let DirectorDraft::Retry { reason, .. } = the_test_retry() else {
                    panic!("not a retry");
                };
                let made = &events[0];
                assert_eq!(made.event, DirectorEventKind::DraftMade);
                assert_eq!(made.text, reason);
                assert_eq!(made.work, None);
                assert_eq!(made.project, Some(rig.project.id));
                assert_eq!((made.issue, made.run.clone()), (Some(5), Some(run())));
            }

            #[test]
            fn a_retry_draft_writes_one_event_with_its_reason_and_no_work() {
                let rig = Rig::new();
                rig.retry(&stopped(StuckCode::SessionStuck, None));
                one_drafted_retry(&rig);
                rig.retry(&stopped(StuckCode::SessionStuck, None));
                one_drafted_retry(&rig);
            }

            #[test]
            fn a_retry_that_waits_out_a_pause_writes_its_event_once_when_it_is_drafted() {
                let mut rig = Rig::new();
                rig.settings.paused = true;
                rig.retry(&stopped(StuckCode::SessionStuck, None));
                rig.settings.paused = false;
                for _ in 0..3 {
                    rig.retry(&stopped(StuckCode::SessionStuck, None));
                }
                assert_eq!(rig.record().unwrap().record.state, DirectorState::Drafted);
                one_drafted_retry(&rig);
            }

            #[test]
            fn a_stop_with_no_retry_draft_writes_no_event() {
                let mut rig = Rig::new();
                rig.settings.stuck_retry = StuckRetryMode::Off;
                rig.retry(&stopped(StuckCode::SessionStuck, None));
                assert!(events(&rig).is_empty());
            }
        }
    }
}
