use foundry_proto::factory::{RunEvent, RunId};
use foundry_proto::state::{SessionState, TerminalState};

use super::{
    Anchor, CONFIG_DIFFERS, Gate, GateStep, Kind, Log, Needed, SESSION_ENDED, attempts, base_merge,
    can_take_a_message, gone, interrupted_since, resumed, sent_unrecorded,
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
use crate::factory::review;
use crate::factory::runs::progress::Seen;
use crate::factory::runs::stuck::StuckCode;
use crate::factory::runs::{
    ActionPayload, RunContext, RunError, SendPayload, Stop, apply_actions, resume,
};
use crate::factory::text::sanitize;
use crate::sessions::factory::BODY_PATH;

const GATE_VERDICT: &str = "the gate's verdict";

impl Gate<'_, '_> {
    pub(super) fn fail_attempt(
        &self,
        attempt: u32,
        kind: Kind,
        pull: Option<PullRequest>,
        turn: Option<u64>,
    ) -> Result<GateStep, RunError> {
        let (_, log) = self.fresh()?;
        if kind == Kind::Conflict {
            self.mark_conflict_that_stops_work(&log, attempt)?;
        }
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
        let spend = self.spend_for(&log, attempt, &mut tally, kind);
        if spend.stuck.is_some() {
            let since = tally
                .gate_retries
                .saturating_add(log.lone_conflicts(attempt));
            let since = u32::try_from(since).unwrap_or(u32::MAX);
            let note = self.config_note(&seen, &log, attempt, kind, &pull)?;
            let (code, mut stop) = self.used_up(&seen, &log, attempt, kind, since)?;
            if note {
                stop.reason = format!("{}. {CONFIG_DIFFERS}", stop.reason);
            }
            return self.stuck(code, stop);
        }
        self.send_back(attempt, kind, turn)
    }

    fn mark_conflict_that_stops_work(&self, log: &Log, attempt: u32) -> Result<(), RunError> {
        let reviewing = log
            .reviews
            .reqs
            .iter()
            .any(|req| req.attempt == attempt && req.held());
        let session_at_work = Self::open_sessions(log, attempt)
            .any(|req| !self.review_passed(log, attempt, &req.sha));
        if !reviewing && !session_at_work {
            return Ok(());
        }
        let spend = self.spend_for(log, attempt, &mut log.tally(attempt), Kind::Conflict);
        if spend.stuck.is_some() {
            return Ok(());
        }
        self.mark_failing(log, attempt, Kind::Conflict)
    }

    fn spend_for(
        &self,
        log: &Log,
        attempt: u32,
        tally: &mut gate_spend::Tally,
        kind: Kind,
    ) -> gate_spend::Spend {
        let event = match kind {
            Kind::Receipt => gate_spend::Event::ReceiptFailed,
            Kind::Conflict if !log.follows_a_conflict(attempt) => gate_spend::Event::LoneConflict,
            _ => gate_spend::Event::SuiteRed(gate_spend::Suite::Setup),
        };
        tally.spend(event, &self.ctx.config.limits)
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

    pub(super) fn could_not_run_stop(
        &self,
        log: &Log,
        attempt: u32,
        reason: &str,
    ) -> Result<Stop, RunError> {
        let mut detail = format!("the gate could not run: {reason}");
        let ended = log
            .gates
            .reqs
            .iter()
            .rev()
            .filter(|req| req.attempt == attempt)
            .find_map(|req| req.ended.as_ref());
        if let Some((code, tail)) = ended
            && self.out_of_memory(*code, tail)?.is_some()
        {
            let (failure, _) = self.command_failure(log, attempt)?;
            detail.push_str("\n\nThe output of the last command that failed:\n\n");
            detail.push_str(&prepare_output_tail(&failure.output));
        }
        Ok(Stop {
            reason: "the gate could not run".into(),
            detail: Some(detail),
            ..Stop::default()
        })
    }

    pub(super) fn out_of_memory(&self, code: i32, tail: &str) -> Result<Option<String>, RunError> {
        if code == 0 || code == gate::TIMED_OUT {
            return Ok(None);
        }
        let (tail, commands) = self.hidden_tail(tail)?;
        Ok(gate::out_of_memory(code, &tail, &commands))
    }

    pub(super) fn read_tail(
        &self,
        code: i32,
        tail: &str,
    ) -> Result<(GateResult, Vec<String>), RunError> {
        let (tail, commands) = self.hidden_tail(tail)?;
        let result = gate::result(TerminalState::Exited, Some(code), &tail, &commands);
        Ok((result, commands))
    }

    fn hidden_tail(&self, tail: &str) -> Result<(String, Vec<String>), RunError> {
        let commands = self
            .commands()
            .iter()
            .map(|command| self.hidden(command, GATE_VERDICT))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((self.hidden(tail, GATE_VERDICT)?, commands))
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

    pub(super) fn base_to_merge(
        &self,
        seen: &Seen,
        log: &Log,
        attempt: u32,
        kind: Kind,
        pull: &PullRequest,
    ) -> Option<Needed> {
        let needed = match kind {
            Kind::Conflict | Kind::Checks => true,
            Kind::Review | Kind::Receipt => log.conflict_stands(attempt, pull),
            Kind::Command => false,
        };
        needed.then(|| Needed {
            base: self.base(seen).to_owned(),
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn failure_message(
        &self,
        seen: &Seen,
        log: &Log,
        attempt: u32,
        kind: Kind,
        pull: &PullRequest,
        room: Option<usize>,
        merged: Option<&str>,
    ) -> Result<Message, RunError> {
        let note = self.config_note(seen, log, attempt, kind, pull)?;
        let reader = match room {
            Some(_) => messages::Reader::Launch,
            None => messages::Reader::LiveSession,
        };
        let room = match room {
            Some(room) if note => room.saturating_sub(CONFIG_DIFFERS.len() + 2),
            Some(room) => room,
            None => BODY_LIMIT,
        };
        let room = merged.map_or(room, |merged| room.saturating_sub(merged.len() + 2));
        let conflict = (matches!(kind, Kind::Review | Kind::Receipt)
            && log.conflict_stands(attempt, pull))
        .then(|| messages::merge_conflict_text_for(reader, self.base(seen), &[]));
        let room = conflict
            .as_ref()
            .map_or(room, |text| room.saturating_sub(text.len() + 2));
        let message = match kind {
            Kind::Command => {
                let (failure, _) = self.command_failure(log, attempt)?;
                messages::gate_failed_within(
                    reader,
                    &GateFailure::Command(failure),
                    BODY_PATH,
                    room,
                )
            }
            Kind::Conflict => messages::gate_failed_within(
                reader,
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
        let message = match (kind, &seen.checks_failed) {
            (Kind::Checks, Some(failed)) => {
                self.add_posted_findings(message, log, attempt, &failed.sha, room)?
            }
            (Kind::Conflict, _) => {
                self.add_posted_findings(message, log, attempt, &pull.head_sha, room)?
            }
            _ => message,
        };
        let after = if note {
            Some(CONFIG_DIFFERS.to_owned())
        } else {
            conflict
        };
        let message = match after {
            Some(after) => Message::new(
                message.line,
                format!("{}\n\n{after}", message.body.unwrap_or_default()),
            ),
            None => message,
        };
        Ok(match merged {
            Some(merged) => messages::with_base_merge(message, merged),
            None => message,
        })
    }

    fn add_posted_findings(
        &self,
        message: Message,
        log: &Log,
        attempt: u32,
        sha: &str,
        room: usize,
    ) -> Result<Message, RunError> {
        let on_record = log
            .reviews
            .reqs
            .iter()
            .rev()
            .filter(|req| req.attempt == attempt && req.ended.is_none())
            .find(|req| {
                log.saved.iter().any(|round| {
                    round.k == req.k
                        && round.saved.status == "open"
                        && round.saved.head.eq_ignore_ascii_case(sha)
                })
            })
            .and_then(|req| log.tail_of(req.k));
        let Some(tail) = on_record else {
            return Ok(message);
        };
        let text = self.review_text(tail)?;
        let Some(file) = review::parse(text.as_bytes()) else {
            return Ok(message);
        };
        Ok(match file.last {
            Some(saved) if !file.findings.is_empty() => {
                messages::with_posted_findings(message, &saved, &file.findings, room)
            }
            _ => message,
        })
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
            return self
                .owed_to_ended(attempt, state, back.anchor())
                .map(Reach::Done);
        }
        let Some(state) = state else {
            return self
                .stuck(StuckCode::SessionGone, Stop::new(SESSION_GONE))
                .map(Reach::Done);
        };
        if self.builder_out_of_reach(&seen, state)? {
            back.mark(self, &log, attempt)?;
            return self
                .owed_after_a_send(attempt, None, back.anchor())
                .map(Reach::Done);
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
        let needed = self.base_to_merge(&seen, &log, attempt, kind, &pull);
        let merged = match self.build_workspace(&seen)? {
            Some(workspace) => match base_merge::merge(self.ctx, workspace, needed.as_ref())? {
                Ok(merged) => merged,
                Err(stop) => return self.stuck(StuckCode::SessionStuck, stop),
            },
            None => None,
        };
        let message =
            self.failure_message(&seen, &log, attempt, kind, &pull, None, merged.as_deref())?;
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
        let rejected = self.rejected_in_ci(attempt, back)?;
        let step = self.send(attempt, ordinal, message)?;
        if let Some(sha) = rejected {
            self.cancel_ci(&sha);
        }
        Ok(step)
    }

    fn rejected_in_ci(&self, attempt: u32, back: Back) -> Result<Option<String>, RunError> {
        if !matches!(back, Back::Failure(Kind::Review | Kind::Receipt)) {
            return Ok(None);
        }
        let (_, log) = self.fresh()?;
        if log.passed.contains_key(&attempt) {
            return Ok(None);
        }
        Ok(log.ci_of(attempt).map(|wait| wait.sha.clone()))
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
