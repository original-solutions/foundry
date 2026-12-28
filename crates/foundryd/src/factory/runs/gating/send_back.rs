use foundry_proto::factory::{RunEvent, RunId};
use foundry_proto::state::{SessionState, TerminalState};

use super::ci::is_refusal;
use super::{
    Anchor, CONFIG_DIFFERS, Gate, GateStep, Kind, Log, SESSION_ENDED, attempts, can_take_a_message,
    gone, interrupted_since, resumed, sent_unrecorded,
};
use crate::factory::config;
use crate::factory::gate::{self, GateResult};
use crate::factory::gate_spend;
use crate::factory::github::{CheckState, CheckStatus, PullRequest, TrackerError};
use crate::factory::ledger::events::Event;
use crate::factory::ledger::steps::Step;
use crate::factory::lifecycle::{Event as LifecycleEvent, State, transition};
use crate::factory::messages::{
    self, BODY_LIMIT, CommandFailure, FailedCheck, GateFailure, Message, SESSION_GONE,
    prepare_output_tail,
};
use crate::factory::runs::progress::Seen;
use crate::factory::runs::stuck::StuckCode;
use crate::factory::runs::{
    ActionPayload, RunContext, RunError, SendPayload, Stop, apply_actions, resume,
};
use crate::factory::text::sanitize;
use crate::sessions::factory::BODY_PATH;

const GATE_VERDICT: &str = "the gate's verdict";

pub(super) enum Cancelled {
    Nothing,
    Runs,
    Refused,
}

fn sha_in_ci(log: &Log, attempt: u32) -> Option<&str> {
    let mut waits = log.ci.iter().rev().map(|(wait, _)| wait);
    let wait = waits.find(|wait| wait.attempt == attempt)?;
    Some(&wait.sha)
}

impl Gate<'_, '_> {
    pub(super) fn fail_attempt(
        &self,
        attempt: u32,
        kind: Kind,
        pull: Option<PullRequest>,
        turn: Option<u64>,
    ) -> Result<GateStep, RunError> {
        let (_, log) = self.fresh()?;
        if let Some(step) = self.drop_reviews_for(attempt, &log)? {
            return Ok(step);
        }
        let (mut seen, mut log) = self.fresh()?;
        if Self::session_open(&log, attempt) {
            if let Some(step) = self.drop_session(attempt, &log)? {
                return Ok(step);
            }
            (seen, log) = self.fresh()?;
        }
        let pull = match pull {
            Some(pull) => pull,
            None => self
                .ctx
                .tracker()?
                .pull_request(self.ctx.repo(), self.pr)?
                .ok_or_else(gone)?,
        };
        if let Some(step) = self.back_to_draft(&pull)? {
            return Ok(step);
        }
        let mut tally = log.tally(attempt);
        let event = match kind {
            Kind::Receipt => gate_spend::Event::ReceiptFailed,
            _ => gate_spend::Event::SuiteRed(gate_spend::Suite::Setup),
        };
        let spend = tally.spend(event, &self.ctx.config.limits);
        if spend.stuck.is_some() {
            let since = u32::try_from(tally.gate_retries).unwrap_or(u32::MAX);
            let note = self.config_note(&seen, &log, attempt, kind, &pull)?;
            let (code, mut stop) = self.used_up(&seen, &log, attempt, kind, since)?;
            if note {
                stop.reason = format!("{}. {CONFIG_DIFFERS}", stop.reason);
            }
            return self.stuck(code, stop);
        }
        self.send_back(attempt, kind, turn)
    }

    fn used_up(
        &self,
        seen: &Seen,
        log: &Log,
        attempt: u32,
        kind: Kind,
        since: u32,
    ) -> Result<(StuckCode, Stop), RunError> {
        let failed_after = format!("the gate failed after {}", attempts(since));
        match kind {
            Kind::Command => {
                let (failure, how) = self.command_failure(log, attempt)?;
                let text = messages::failure_text(&failure);
                Ok((
                    StuckCode::GateRetriesUsedUp,
                    Stop {
                        reason: format!(
                            "{failed_after}: {} failed ({how})",
                            gate::command_code(&failure.command)
                        ),
                        detail: Some(format!("{failed_after}\n\n{}", prepare_output_tail(&text))),
                        ..Stop::default()
                    },
                ))
            }
            Kind::Conflict => {
                let base = self.base(seen).to_owned();
                let text = messages::merge_conflict_text(&base, &[]);
                Ok((
                    StuckCode::GateRetriesUsedUp,
                    Stop {
                        reason: format!(
                            "{failed_after}: the branch conflicts with the base branch {}",
                            sanitize(&base, false)
                        ),
                        detail: Some(format!("{failed_after}\n\n{}", prepare_output_tail(&text))),
                        ..Stop::default()
                    },
                ))
            }
            Kind::Checks => {
                let failed = seen.checks_failed.clone().ok_or_else(|| {
                    RunError::Invalid("the failed checks are not on record".into())
                })?;
                let list = self.failed_checks(log.is_ci(attempt), &failed.sha, &failed.failed)?;
                let text = messages::checks_failure_text(&failed.sha, &list);
                let prepared = prepare_output_tail(&text);
                Ok((
                    StuckCode::ChecksRetriesUsedUp,
                    Stop {
                        reason: format!("the required checks failed after {}", attempts(since)),
                        session_text: (!prepared.is_empty()).then_some(prepared),
                        ..Stop::default()
                    },
                ))
            }
            Kind::Review => Err(RunError::Invalid(
                "a review round spends no gate retry".into(),
            )),
            Kind::Receipt => {
                let text = self.receipt_text(log, attempt)?;
                let prepared = prepare_output_tail(&text);
                Ok((
                    StuckCode::ReviewRoundsSpent,
                    Stop {
                        reason:
                            "the acceptance receipt was rejected and the review rounds are spent"
                                .to_owned(),
                        session_text: (!prepared.is_empty()).then_some(prepared),
                        ..Stop::default()
                    },
                ))
            }
        }
    }

    pub(super) fn receipt_text(&self, log: &Log, attempt: u32) -> Result<String, RunError> {
        log.session_req(attempt)
            .and_then(|req| log.tail_of(req.k))
            .cloned()
            .ok_or_else(|| RunError::Invalid("the rejected receipt is not on record".into()))
    }

    fn command_failure(
        &self,
        log: &Log,
        attempt: u32,
    ) -> Result<(CommandFailure, String), RunError> {
        let req = log
            .gates
            .reqs
            .iter()
            .rev()
            .find(|req| req.attempt == attempt && req.ended.is_some())
            .ok_or_else(|| RunError::Invalid("the gate's verdict is not on record".into()))?;
        let (code, tail) = req.ended.clone().unwrap_or_default();
        match self.read_tail(code, &tail)? {
            (
                GateResult::Failed {
                    command,
                    how,
                    output,
                },
                commands,
            ) => Ok((
                CommandFailure {
                    command: command.unwrap_or_else(|| commands.join(" && ")),
                    ended: gate::ended(code),
                    output,
                    truncated: false,
                },
                how,
            )),
            _ => Err(RunError::Invalid("the gate did not fail".into())),
        }
    }

    pub(super) fn read_tail(
        &self,
        code: i32,
        tail: &str,
    ) -> Result<(GateResult, Vec<String>), RunError> {
        let commands = self
            .commands()
            .iter()
            .map(|command| self.hidden(command, GATE_VERDICT))
            .collect::<Result<Vec<_>, _>>()?;
        let tail = self.hidden(tail, GATE_VERDICT)?;
        let result = gate::result(TerminalState::Exited, Some(code), &tail, &commands);
        Ok((result, commands))
    }

    pub(super) fn failed_checks(
        &self,
        ci: bool,
        sha: &str,
        recorded: &[CheckStatus],
    ) -> Result<Vec<FailedCheck>, RunError> {
        let names: Vec<String> = recorded.iter().map(|check| check.name.clone()).collect();
        let live = match self.read_checks(ci, sha, &names) {
            Ok(live) => live,
            Err(RunError::Tracker(_)) => Vec::new(),
            Err(error) => return Err(error),
        };
        Ok(recorded
            .iter()
            .map(|check| {
                let now = live
                    .iter()
                    .find(|live| live.name == check.name && live.state == CheckState::Failed);
                let shown = now.unwrap_or(check);
                FailedCheck {
                    name: shown.name.clone(),
                    conclusion: shown.conclusion.clone(),
                    url: shown.url.clone(),
                }
            })
            .collect())
    }

    fn config_note(
        &self,
        seen: &Seen,
        log: &Log,
        attempt: u32,
        kind: Kind,
        pull: &PullRequest,
    ) -> Result<bool, RunError> {
        let sha = match kind {
            Kind::Command => log
                .gates
                .reqs
                .iter()
                .rev()
                .find(|req| req.attempt == attempt)
                .map(|req| req.sha.clone())
                .unwrap_or_else(|| pull.head_sha.to_lowercase()),
            Kind::Checks => seen
                .checks_failed
                .as_ref()
                .map_or_else(|| pull.head_sha.to_lowercase(), |failed| failed.sha.clone()),
            Kind::Conflict => pull.head_sha.to_lowercase(),
            Kind::Review | Kind::Receipt => return Ok(false),
        };
        let tracker = self.ctx.tracker()?;
        let repo = self.ctx.repo();
        let default = tracker.default_branch(repo)?;
        let tip = tracker.branch_tip(repo, &default)?;
        let default_text = tracker.file_at(repo, config::PATH, &tip)?;
        let at_head = match tracker.file_at(repo, config::PATH, &sha) {
            Ok(text) => Some(text),
            Err(TrackerError::NotFound { .. }) => None,
            Err(error) => return Err(error.into()),
        };
        Ok(gate::config_differs(&default_text, at_head.as_deref()))
    }

    pub(super) fn failure_message(
        &self,
        seen: &Seen,
        log: &Log,
        attempt: u32,
        kind: Kind,
        pull: &PullRequest,
        room: Option<usize>,
    ) -> Result<Message, RunError> {
        let note = self.config_note(seen, log, attempt, kind, pull)?;
        let room = match room {
            Some(room) if note => room.saturating_sub(CONFIG_DIFFERS.len() + 2),
            Some(room) => room,
            None => BODY_LIMIT,
        };
        let message = match kind {
            Kind::Command => {
                let (failure, _) = self.command_failure(log, attempt)?;
                messages::gate_failed_within(&GateFailure::Command(failure), BODY_PATH, room)
            }
            Kind::Conflict => messages::gate_failed_within(
                &GateFailure::Conflict {
                    base: self.base(seen).to_owned(),
                    paths: vec![],
                },
                BODY_PATH,
                room,
            ),
            Kind::Checks => {
                let failed = seen.checks_failed.clone().ok_or_else(|| {
                    RunError::Invalid("the failed checks are not on record".into())
                })?;
                let list = self.failed_checks(log.is_ci(attempt), &failed.sha, &failed.failed)?;
                messages::check_failed(&failed.sha, &list, BODY_PATH)
            }
            Kind::Review => self.review_found(log, attempt, room)?,
            Kind::Receipt => messages::receipt_failed(&self.receipt_text(log, attempt)?, BODY_PATH),
        };
        if note {
            return Ok(Message::new(
                message.line,
                format!("{}\n\n{CONFIG_DIFFERS}", message.body.unwrap_or_default()),
            ));
        }
        Ok(message)
    }

    pub(super) fn taken_before_the_end(
        &self,
        attempt: u32,
        turn: u32,
    ) -> Result<GateStep, RunError> {
        self.record(
            Event::GateSentBack {
                attempt,
                run_ordinal: turn,
            },
            "gate-failed",
            attempt,
        )?;
        Ok(GateStep::SentBack { attempt })
    }

    fn owed_to_ended(
        &self,
        attempt: u32,
        state: SessionState,
        anchor: Anchor,
    ) -> Result<GateStep, RunError> {
        let events = self.ctx.ledger.read(self.run)?;
        if interrupted_since(&events, attempt, anchor) {
            return Ok(GateStep::NotReady);
        }
        let what = if state == SessionState::Finished {
            "finished"
        } else {
            "failed"
        };
        let step = resume::gate_failure_owed(self.ctx, self.run, attempt, what)?;
        resumed(attempt, step)
    }

    pub(super) fn owed_after_a_send(
        &self,
        attempt: u32,
        sent_under: Option<u32>,
        anchor: Anchor,
    ) -> Result<GateStep, RunError> {
        let events = self.ctx.ledger.read(self.run)?;
        if interrupted_since(&events, attempt, anchor) {
            return Ok(GateStep::NotReady);
        }
        match resume::gate_failure_owed_after_a_send(self.ctx, self.run, attempt)? {
            None => match sent_under {
                Some(sent_under) => self.taken_before_the_end(attempt, sent_under),
                None => Ok(GateStep::NotReady),
            },
            Some(step) => resumed(attempt, step),
        }
    }

    pub(super) fn owed_send_to_ended(
        &self,
        attempt: u32,
        ordinal: u32,
        anchor: Anchor,
    ) -> Result<GateStep, RunError> {
        let turn = self.ctx.view.session_turn(self.session).map(|t| t.turn);
        if turn.is_some_and(|turn| turn > u64::from(ordinal)) {
            return self.taken_before_the_end(attempt, ordinal);
        }
        self.owed_after_a_send(attempt, Some(ordinal), anchor)
    }

    pub(super) fn mark_failing(&self, log: &Log, attempt: u32, kind: Kind) -> Result<(), RunError> {
        if log.failing.contains_key(&attempt) {
            return Ok(());
        }
        self.write(
            &Step::GateFailing {
                attempt,
                kind: kind.name().to_owned(),
            },
            "gate-failing",
            Some(attempt),
        )
    }

    fn reach(&self, attempt: u32, back: Back) -> Result<Reach, RunError> {
        let (seen, log) = self.fresh()?;
        if log.session_done() {
            return self
                .stuck(StuckCode::SessionEnded, Stop::new(SESSION_ENDED))
                .map(Reach::Done);
        }
        let state = self.ctx.view.session_state(self.session);
        if let Some(state) = state.filter(|state| state.is_ended()) {
            if let Some(ordinal) = back.unsent_back(&self.ctx.ledger.read(self.run)?, attempt) {
                return self
                    .owed_send_to_ended(attempt, ordinal, back.anchor())
                    .map(Reach::Done);
            }
            back.mark(self, &log, attempt)?;
            let step = self.owed_to_ended(attempt, state, back.anchor())?;
            self.cancel_once_taken(&log, attempt, back, &step);
            return Ok(Reach::Done(step));
        }
        let Some(state) = state else {
            return self
                .stuck(StuckCode::SessionGone, Stop::new(SESSION_GONE))
                .map(Reach::Done);
        };
        if self.builder_out_of_reach(&seen, state)? {
            back.mark(self, &log, attempt)?;
            let step = self.owed_after_a_send(attempt, None, back.anchor())?;
            self.cancel_once_taken(&log, attempt, back, &step);
            return Ok(Reach::Done(step));
        }
        if !can_take_a_message(state) {
            return Ok(Reach::Done(GateStep::NotReady));
        }
        Ok(Reach::Ready(Box::new((seen, log))))
    }

    pub(super) fn send_back(
        &self,
        attempt: u32,
        kind: Kind,
        turn: Option<u64>,
    ) -> Result<GateStep, RunError> {
        let back = Back::Failure(kind);
        let (seen, log) = match self.reach(attempt, back)? {
            Reach::Done(step) => return Ok(step),
            Reach::Ready(ready) => *ready,
        };
        let ordinal = match seen.sending {
            Some(sending) if sending.attempt == attempt => sending.run_ordinal,
            _ => {
                let turn = turn.ok_or_else(|| {
                    RunError::Invalid("the session has no turn to send under".into())
                })?;
                u32::try_from(turn).unwrap_or(u32::MAX)
            }
        };
        let pull = self
            .ctx
            .tracker()?
            .pull_request(self.ctx.repo(), self.pr)?
            .ok_or_else(gone)?;
        let message = self.failure_message(&seen, &log, attempt, kind, &pull, None)?;
        self.deliver(&seen, attempt, ordinal, message, back)
    }

    fn deliver(
        &self,
        seen: &Seen,
        attempt: u32,
        ordinal: u32,
        message: Message,
        back: Back,
    ) -> Result<GateStep, RunError> {
        let sending = seen
            .sending
            .is_some_and(|sending| sending.attempt == attempt && sending.run_ordinal == ordinal);
        if !sending {
            if let Back::Failure(kind) = back {
                let (_, log) = self.fresh()?;
                self.mark_failing(&log, attempt, kind)?;
            }
            self.write(
                &Step::GateSending { attempt, ordinal },
                "gate-sending",
                Some(attempt),
            )?;
        }
        let sent = self.send(attempt, ordinal, message);
        if !sending
            && matches!(back, Back::Failure(_))
            && let Ok((_, log)) = self.fresh()
        {
            self.cancel_attempt_runs(&log, attempt);
        }
        sent
    }

    fn cancel_once_taken(&self, log: &Log, attempt: u32, back: Back, step: &GateStep) {
        if !matches!(back, Back::Failure(_)) {
            return;
        }
        match step {
            GateStep::NotReady => {}
            GateStep::Resuming { .. } => self.cancel_attempt_runs(log, attempt),
            _ => {
                if let Some(sha) = sha_in_ci(log, attempt) {
                    self.cancel_ci_runs(sha);
                }
            }
        }
    }

    fn cancel_attempt_runs(&self, log: &Log, attempt: u32) {
        let Some(sha) = sha_in_ci(log, attempt) else {
            return;
        };
        if !self.ctx.config.gate_in_ci {
            return;
        }
        let Ok(tracker) = self.ctx.tracker() else {
            return;
        };
        let unsure = Step::CiCancelUnsure { attempt };
        if !self.record_cancel(sha, attempt, &unsure, "ci-cancel-unsure") {
            return;
        }
        let settled = Step::CiCancelSettled { attempt };
        match self.cancel_ci_runs(sha) {
            Cancelled::Nothing => {
                self.record_cancel(sha, attempt, &settled, "ci-cancel-settled");
                return;
            }
            Cancelled::Refused => return,
            Cancelled::Runs => {}
        }
        let listed = match tracker.newest_pull_runs(self.ctx.repo(), sha) {
            Ok(listed) => listed,
            Err(error) => {
                self.warn_of_runs(
                    sha,
                    "the cancelled workflow runs could not be listed",
                    &error,
                );
                return;
            }
        };
        let stopped = listed.into_iter().filter(|run| {
            run.status != "completed" || run.conclusion.as_deref() == Some("cancelled")
        });
        let mut named = true;
        for run in stopped {
            let step = Step::CiCancelled {
                attempt,
                run: run.id,
                run_attempt: run.run_attempt,
            };
            named &= self.record_cancel(sha, attempt, &step, "ci-cancelled");
        }
        if named {
            self.record_cancel(sha, attempt, &settled, "ci-cancel-settled");
        }
    }

    fn record_cancel(&self, sha: &str, attempt: u32, step: &Step, reason: &str) -> bool {
        let written = self.write(step, reason, Some(attempt));
        if let Err(error) = &written {
            self.warn_of_runs(
                sha,
                "the cancel of the workflow runs could not be recorded",
                error,
            );
        }
        written.is_ok()
    }

    pub(super) fn cancel_ci_runs(&self, sha: &str) -> Cancelled {
        if !self.ctx.config.gate_in_ci {
            return Cancelled::Nothing;
        }
        let Ok(tracker) = self.ctx.tracker() else {
            return Cancelled::Nothing;
        };
        match tracker.cancel_pull_runs(self.ctx.repo(), sha) {
            Ok(0) => Cancelled::Nothing,
            Ok(_) => Cancelled::Runs,
            Err(error) => {
                self.warn_of_runs(
                    sha,
                    "the pull request's workflow runs could not be cancelled",
                    &error,
                );
                if is_refusal(&error) {
                    Cancelled::Refused
                } else {
                    Cancelled::Runs
                }
            }
        }
    }

    fn warn_of_runs(&self, sha: &str, what: &str, error: &dyn std::fmt::Display) {
        let error = crate::secrets::redact(&error.to_string());
        tracing::warn!(
            project = %self.ctx.project.id,
            run = %self.run,
            sha,
            "factory: {what}: {error}"
        );
    }

    fn send(&self, attempt: u32, ordinal: u32, message: Message) -> Result<GateStep, RunError> {
        let (seen, _) = self.fresh()?;
        let mut at = self.at(&seen);
        let (_, actions) = transition(
            State::Building,
            &LifecycleEvent::GateFailed {
                output: message.body.clone().unwrap_or_default(),
            },
        )?;
        apply_actions(
            self.ctx,
            self.issue,
            &mut at,
            &actions,
            &self.cause("gate-failed"),
            &ActionPayload {
                send: Some(SendPayload {
                    message,
                    attempt,
                    run_ordinal: ordinal,
                }),
                ..ActionPayload::default()
            },
        )?;
        Ok(GateStep::SentBack { attempt })
    }

    fn send_ruled(&self, attempt: u32, turn: u64, message: Message) -> Result<GateStep, RunError> {
        let ordinal = u32::try_from(turn).unwrap_or(u32::MAX);
        let back = Back::Ruling(ordinal);
        let seen = match self.reach(attempt, back)? {
            Reach::Done(step) => return Ok(step),
            Reach::Ready(ready) => ready.0,
        };
        let shown = self.ctx.view.session_turn(self.session).map(|t| t.turn);
        if shown.is_none_or(|shown| shown < turn) {
            return Ok(GateStep::NotReady);
        }
        self.deliver(&seen, attempt, ordinal, message, back)
    }
}

#[derive(Clone, Copy)]
enum Back {
    Failure(Kind),
    Ruling(u32),
}

impl Back {
    fn anchor(self) -> Anchor {
        match self {
            Back::Failure(_) => Anchor::Failing,
            Back::Ruling(_) => Anchor::Ruled,
        }
    }

    fn unsent_back(self, events: &[RunEvent], attempt: u32) -> Option<u32> {
        match self {
            Back::Failure(_) => None,
            Back::Ruling(ordinal) => sent_unrecorded(events, attempt, ordinal).then_some(ordinal),
        }
    }

    fn mark(self, gate: &Gate<'_, '_>, log: &Log, attempt: u32) -> Result<(), RunError> {
        match self {
            Back::Failure(kind) => gate.mark_failing(log, attempt, kind),
            Back::Ruling(_) => Ok(()),
        }
    }
}

enum Reach {
    Done(GateStep),
    Ready(Box<(Seen, Log)>),
}

impl RunContext<'_> {
    pub(in crate::factory::runs) fn send_ruling_back(
        &self,
        run: &RunId,
        attempt: u32,
        turn: u64,
        message: Message,
    ) -> Result<GateStep, RunError> {
        let seen = self.seen(run)?;
        let Some(gate) = Gate::of_the_ledger(self, run, &seen)? else {
            return Err(RunError::Invalid(
                "the ruling's session or pull request is not on record".into(),
            ));
        };
        gate.send_ruled(attempt, turn, message)
    }
}
