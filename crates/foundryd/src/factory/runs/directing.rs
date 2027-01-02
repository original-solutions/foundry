use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use foundry_proto::director_thread::DirectorEventKind;
use foundry_proto::factory::{
    DirectorDraft, DirectorQuestion, DirectorRecord, DirectorState, DirectorStateName,
    DirectorStop, HeldDraft, HostKind, IssueKey, RunId,
};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::settings::{DirectorSettings, NeedsInfoMode, SharedSettings, StuckRetryMode};

use super::gating::failure::Kind;
use super::gating::read_required_checks;
use super::progress::Seen;
use super::{QUESTIONS_HEADER, RunProject, STUCK_HEADER, StuckCode, StuckStop};
use crate::factory::director;
use crate::factory::director_records::{DirectorRecordError, DirectorRecords, Move, New};
use crate::factory::github::{
    CheckState, CheckStatus, CodeHost, Commenting, IssueSnapshot, NoPoster, PullRequest,
    TrackerError,
};
use crate::factory::ledger::Ledger;
use crate::factory::ledger::events::causes;
use crate::factory::stuck_rounds::{self, Ending};
use crate::factory::worker::{Guard, LeaseLost, Target};
use crate::lock::lock;
use crate::store::factory::StoredDirector;
use crate::store::{Store, StoreError};

mod desk;
mod drafter;

pub use desk::*;
pub use drafter::*;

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
pub const CANNOT_BE_TOLD: &str = "The director session cannot start: ";
pub const NO_MACHINE: &str = "No machine can run the director session.";
pub const NO_ANSWER: &str = "The director session ended with no answer.";
pub const TIMED_OUT: &str = "The director session was stopped after 30 minutes.";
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
pub const POST_UNSEEN: &str = "The post got no answer, and its comment was not on the issue yet. Look at the issue before you send again.";
pub const POSTED_NOT_READIED: &str =
    "The Director's comment was posted on the issue, but the issue was not set to factory:ready.";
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

pub fn classify<T: CodeHost + ?Sized>(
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
    let reviewed = seen.sent_back_kind.as_deref() == Some(Kind::Review.name());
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

fn open_head<T: CodeHost + ?Sized>(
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
    if seen.questions_cause.as_deref() == Some(causes::NO_ACCEPTANCE_CRITERIA) {
        return Some(NO_CRITERIA.into());
    }
    if seen.sent_back_kind.as_deref() == Some(Kind::Review.name()) {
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

pub struct Council {
    pub first: bool,
    pub cannot: Option<String>,
}

#[cfg(test)]
const NO_COUNCIL: Council = Council {
    first: false,
    cannot: None,
};

const WAITS_FOR_THE_COUNCIL: &str = "Waits for the council.";

pub struct Director<'a> {
    pub project: &'a RunProject,
    pub guard: &'a dyn Guard,
    pub ledger: &'a Ledger,
    pub tracker: &'a dyn Commenting,
    pub settings: &'a DirectorSettings,
    pub snapshot: Option<&'a IssueSnapshot>,
    pub endings: Vec<(IssueKey, Option<Ending>)>,
    pub rounds: Rounds,
    pub never: OnceCell<Option<String>>,
    pub checks: Checks<'a>,
    pub council: &'a Council,
}

impl Council {
    fn step(&self, asked: Option<&DirectorQuestion>) -> (DirectorState, Option<String>) {
        match asked {
            Some(asked) if asked.open() => (
                DirectorState::Waiting,
                Some(WAITS_FOR_THE_COUNCIL.to_owned()),
            ),
            Some(DirectorQuestion {
                reason: Some(reason),
                ..
            }) => (DirectorState::LeftForPerson, Some(reason.clone())),
            Some(_) => (DirectorState::Waiting, None),
            None => match &self.cannot {
                Some(why) if self.first => (
                    DirectorState::LeftForPerson,
                    Some(format!("The council could not answer: {why}.")),
                ),
                _ => (DirectorState::Waiting, None),
            },
        }
    }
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
        let (state, reason) = match reason {
            None => self
                .council
                .step(own.and_then(|held| held.record.council.as_ref())),
            Some(_) => (state, reason),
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
        labelled: &BTreeSet<IssueKey>,
        newest: &BTreeMap<IssueKey, &RunId>,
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
        labelled: &BTreeSet<IssueKey>,
        newest: &BTreeMap<IssueKey, &RunId>,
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

    fn leaves(&self, issue: IssueKey, held: &[StoredDirector]) -> Option<String> {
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

    fn held(&self, issue: IssueKey) -> Option<String> {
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
    let read = lock(store).director_record(run);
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
    reason == NO_SLOT
        || [BUSY, MACHINES_PAUSED, CANNOT_BE_TOLD]
            .iter()
            .any(|head| reason.starts_with(head))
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
        let taken = lock(&self.0).insert(flight.clone());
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
        lock(&self.sending.0).remove(&self.flight);
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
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
            council: &crate::factory::runs::directing::NO_COUNCIL,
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
            DirectorDraft, DirectorState, DirectorStop, IssueKey, RunId, RunOutcome, StuckCode,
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
            endings: Vec<(IssueKey, Option<Ending>)>,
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
                    council: &crate::factory::runs::directing::NO_COUNCIL,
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
                5.into(),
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
                .sweep_retries(&retries, &BTreeSet::from([5.into()]), &BTreeMap::new())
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
                    &BTreeSet::from([5.into()]),
                    &BTreeMap::from([(5.into(), &same)]),
                )
                .unwrap();
            assert_eq!(rig.record().unwrap().record.state, DirectorState::Drafted);
            let newer = RunId::new(REPO, 5, run().attempt() + 1).unwrap();
            director
                .sweep_retries(
                    &retries,
                    &BTreeSet::from([5.into()]),
                    &BTreeMap::from([(5.into(), &newer)]),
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
                5.into(),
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
                assert_eq!(
                    (made.issue, made.run.clone()),
                    (Some(5.into()), Some(run()))
                );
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
