use super::{
    ARCHIVE_TRIES, Archive, GATE_CUT_OFF, Gate, GateStep, Kind, LEFT_GONE, LEFT_UNREACHABLE, Log,
    Mode, Req, ReqKind, end_call, end_session_in, end_surfacing_refusal_in, live, session_shown,
};
use foundry_proto::ids::WorkspaceId;
use foundry_proto::messages::REVIEW_SESSION_SINCE;
use foundry_proto::state::TerminalState;

use crate::factory::gate;
use crate::factory::gate_spend;
use crate::factory::github::NoPoster;
use crate::factory::ledger::steps::SessionStuck;
use crate::factory::ledger::steps::Step;
use crate::factory::messages::{self, Message, prepare_output_tail};
use crate::factory::placing::{self, Slots};
use crate::factory::review::{self, Outcome, Saved, Stuck};
use crate::factory::runs::progress::{PassRecord, parse_machine};
use crate::factory::runs::{RunError, Stop, workspace_id};
use crate::factory::text::short_sha;
use crate::factory::worker::{
    CreateWorkspace, FactoryFile, ReviewRead, ReviewStart, ReviewState, Target, WorkerError,
};
use crate::sessions::factory::BODY_PATH;
use crate::workspaces::{Checkout, FactoryTag, ReviewSetup, Setup, review_result};

fn words(stuck: Stuck) -> &'static str {
    match stuck {
        Stuck::RoundsSpent => "review-gate still had open findings when the review rounds ran out",
        Stuck::NoProgress => "a review-gate round did not improve on the round before it",
        Stuck::NoChange => {
            "review-gate was asked to review a head it already reviewed with findings still open"
        }
        Stuck::FileChanged => "the pull request changes .review.md, so a person reviews it",
        Stuck::StateChanged => "review-gate's state on the pull request changed under the run",
        Stuck::HandedOff => "review-gate's state no longer fits in a pull request comment",
        Stuck::CouldNotRun => "the review could not run",
    }
}

fn saying(what: &str, said: Option<&str>) -> String {
    match said {
        Some(said) => format!("{what}: {said}"),
        None => what.to_owned(),
    }
}

fn spent_as(stuck: gate_spend::Stuck) -> Stuck {
    match stuck {
        gate_spend::Stuck::ReviewNoProgress => Stuck::NoProgress,
        _ => Stuck::RoundsSpent,
    }
}

fn summary(saved: &Saved, findings: &[String]) -> String {
    let mut text = format!(
        "review-gate round {} scored {}/5 on commit {}. The full review is at {}.",
        saved.round,
        saved.score,
        short_sha(&saved.head),
        saved.comment
    );
    for finding in findings {
        text.push('\n');
        text.push_str(finding);
    }
    text
}

impl Gate<'_, '_> {
    pub(super) fn reviewed_or_finished(
        &self,
        pass: &PassRecord,
        turn: Option<u64>,
        slots: &mut Slots,
    ) -> Result<GateStep, RunError> {
        if !self.ctx.config.review_gate {
            return self.finish_pass(pass, true);
        }
        let (_, log) = self.fresh()?;
        if log.passed_review(pass.attempt, &pass.sha).is_some() {
            return self.finish_pass(pass, true);
        }
        if let Some(gate_req) = log.session_req(pass.attempt) {
            if live(session_shown(self.ctx, gate_req)?) {
                return match end_surfacing_refusal_in(self.ctx, gate_req) {
                    Ok(()) => Ok(GateStep::NotReady),
                    Err(error @ RunError::Worker(_)) => {
                        self.write(
                            &Step::GateEndRefused { k: gate_req.k },
                            "gate-end-refused",
                            None,
                        )?;
                        if gate_req.end_refused + 1 >= ARCHIVE_TRIES {
                            return self.archive_stuck(
                                "gate-end-refused",
                                "a gate session could not be ended",
                                &error.to_string(),
                            );
                        }
                        Err(error)
                    }
                    Err(error) => Err(error),
                };
            }
            if !self.reviews_apart(gate_req, &log, pass.attempt) {
                return self.review_in_session(pass, turn, gate_req, &log);
            }
        }
        let attempt = pass.attempt;
        if let Some(req) = log
            .reviews
            .reqs
            .last()
            .filter(|req| req.attempt == attempt && req.cut_short(&log))
        {
            return self.could_not_run_as(
                ReqKind::Review,
                &log,
                attempt,
                req.k,
                GATE_CUT_OFF,
                None,
            );
        }
        if let Some(req) =
            log.reviews.reqs.last().filter(|req| {
                req.attempt == attempt && !req.cnr && (req.ended.is_some() || req.held())
            })
        {
            if req.ended.is_none() {
                return self.read_placed(ReqKind::Review, req.clone(), slots, false);
            }
            return self.settle_review(req.clone(), turn);
        }
        if let Some(step) = self.wait_out_could_not_run(ReqKind::Review, &log, attempt)? {
            return Ok(step);
        }
        let (_, now) = self.fresh()?;
        if slots.gates_free == 0 {
            self.queue(&now, attempt, placing::Need::Review, false)?;
            return Ok(GateStep::Queued);
        }
        let k = now.max_k + 1;
        let target = match self.place_on(placing::Need::Review, &gate::review_name(self.run, k)) {
            Ok(target) => target,
            Err(refused) => {
                if refused.busy {
                    return self.waiting_for_room(&now, attempt, placing::Need::Review, &refused);
                }
                let reason = format!("no machine can review now: {}", refused.reasons.join("; "));
                return self.could_not_run_as(ReqKind::Review, &now, attempt, k, &reason, None);
            }
        };
        slots.gates_free -= 1;
        self.write(
            &Step::ReviewRequested {
                attempt,
                k,
                head: pass.sha.clone(),
                target: target.to_string(),
            },
            "review-requested",
            Some(attempt),
        )?;
        let req = Req {
            attempt,
            k,
            sha: pass.sha.clone(),
            machine: target.to_string(),
            ..Req::default()
        };
        self.read_placed(ReqKind::Review, req, slots, true)
    }

    pub(super) fn end_left_rounds(&self, log: &Log) -> Result<bool, RunError> {
        let mut wrote = false;
        for req in log.reviews.reqs.iter().filter(|req| {
            req.session
                && !req.archived
                && req.ended.is_none()
                && req.archive_failed < ARCHIVE_TRIES
                && matches!(req.left.as_deref(), Some(LEFT_GONE | LEFT_UNREACHABLE))
        }) {
            let (Some(created), Some(machine)) =
                (req.created.as_deref(), parse_machine(&req.machine))
            else {
                continue;
            };
            if !self.ctx.view.online(Target::Machine(machine)) {
                continue;
            }
            match end_call(self.ctx, workspace_id(created)?) {
                Ok(()) => {}
                Err(error @ RunError::LeaseLost(_)) => return Err(error),
                Err(RunError::Worker(WorkerError::Unreachable(_))) => continue,
                Err(error) => {
                    tracing::warn!(run = %self.run, k = req.k, %error, "a review round left on a gone machine did not end");
                    self.write(
                        &Step::GateArchiveFailed { k: req.k },
                        "gate-archive-failed",
                        None,
                    )?;
                    wrote = true;
                    continue;
                }
            }
            self.write(&Step::GateArchived { k: req.k }, "gate-archived", None)?;
            wrote = true;
        }
        Ok(wrote)
    }

    fn speaks_below_review_session(&self, machine: &str) -> Option<u16> {
        parse_machine(machine)
            .and_then(|machine| self.ctx.view.protocol(Target::Machine(machine)))
            .filter(|speaks| *speaks < REVIEW_SESSION_SINCE)
    }

    fn reviews_apart(&self, gate_req: &Req, log: &Log, attempt: u32) -> bool {
        if let Some(req) = log
            .reviews
            .reqs
            .iter()
            .rev()
            .find(|req| req.attempt == attempt && !req.cnr)
        {
            return !req.session;
        }
        let Some(machine) = parse_machine(&gate_req.machine) else {
            return false;
        };
        self.speaks_below_review_session(&gate_req.machine)
            .is_some()
            || self.ctx.view.unreachable_for(Target::Machine(machine)) >= gate::MACHINE_GONE_AFTER
    }

    fn review_in_session(
        &self,
        pass: &PassRecord,
        turn: Option<u64>,
        gate_req: &Req,
        log: &Log,
    ) -> Result<GateStep, RunError> {
        let ctx = self.ctx;
        let attempt = pass.attempt;
        let Some(req) = log
            .reviews
            .reqs
            .iter()
            .rev()
            .find(|req| req.attempt == attempt && req.session && !req.cnr)
            .cloned()
        else {
            if let Some(step) = self.wait_out_could_not_run(ReqKind::Review, log, attempt)? {
                return Ok(step);
            }
            let (_, now) = self.fresh()?;
            let k = now.max_k + 1;
            let Some(workspace) = gate_req.created.clone() else {
                return self.could_not_run_as(
                    ReqKind::Review,
                    &now,
                    attempt,
                    k,
                    "the gate session has no workspace to review in",
                    None,
                );
            };
            self.write(
                &Step::ReviewSessionRequested {
                    attempt,
                    k,
                    head: pass.sha.clone(),
                    target: gate_req.machine.clone(),
                    workspace,
                },
                "review-session-requested",
                Some(attempt),
            )?;
            return Ok(GateStep::Running);
        };
        if req.ended.is_some() {
            return self.settle_review(req, turn);
        }
        let Some(created) = req.created.clone() else {
            return Err(RunError::Invalid(
                "the review session has no workspace".into(),
            ));
        };
        let workspace = workspace_id(&created)?;
        if !req.review_started {
            return self.start_review_session(&req, workspace, log);
        }
        match ctx.worker()?.review_state(workspace, &pass.sha) {
            Ok(ReviewRead {
                state: ReviewState::Running,
                ..
            })
            | Err(WorkerError::Unreachable(_)) => self.session_machine_gone(&req, log),
            Ok(ReviewRead {
                state: ReviewState::Unknown,
                ..
            }) => self.read_waits(
                &req,
                "the review session's state is one this build does not know",
            ),
            Ok(ReviewRead {
                state: state @ (ReviewState::Lost | ReviewState::TimedOut),
                why: said,
            }) => {
                match self.review_session_wrote(&req, workspace)? {
                    Ok(true) => return self.session_stuck(gate_req, SessionStuck::Wrote),
                    Ok(false) => {}
                    Err(WorkerError::Unreachable(_)) => {
                        return self.session_machine_gone(&req, log);
                    }
                    Err(error) => {
                        return self.read_waits(
                            &req,
                            &format!("the review workspace's status could not be read: {error}"),
                        );
                    }
                }
                let why = if state == ReviewState::Lost {
                    saying(
                        "the review session ended with no review for this commit",
                        said.as_deref(),
                    )
                } else {
                    format!(
                        "the review session ran for {} minutes",
                        crate::workspaces::REVIEW_LIMIT.as_secs() / 60
                    )
                };
                self.could_not_run_as(ReqKind::Review, log, attempt, req.k, &why, None)
            }
            Ok(ReviewRead {
                state: ReviewState::Done,
                why: said,
            }) => self.read_review_result(&req, gate_req, workspace, turn, said.as_deref()),
            Err(error) => self.read_waits(
                &req,
                &format!("the review session's state could not be read: {error}"),
            ),
        }
    }

    fn read_waits(&self, req: &Req, why: &str) -> Result<GateStep, RunError> {
        self.write(
            &Step::GateUnseen { k: req.k },
            "gate-unseen",
            Some(req.attempt),
        )?;
        if req.unseen + 1 < super::UNSEEN_PASSES {
            return Ok(GateStep::Running);
        }
        let (_, log) = self.fresh()?;
        self.could_not_run_as(ReqKind::Review, &log, req.attempt, req.k, why, None)
    }

    fn session_machine_gone(&self, req: &Req, log: &Log) -> Result<GateStep, RunError> {
        let ctx = self.ctx;
        let gone = parse_machine(&req.machine).and_then(|machine| {
            gate::could_not_run(
                None,
                ctx.view.unreachable_for(Target::Machine(machine)),
                None,
            )
        });
        match gone {
            Some(reason) => {
                self.could_not_run_as(ReqKind::Review, log, req.attempt, req.k, &reason, None)
            }
            None => Ok(GateStep::Running),
        }
    }

    fn start_review_session(
        &self,
        req: &Req,
        workspace: WorkspaceId,
        log: &Log,
    ) -> Result<GateStep, RunError> {
        let ctx = self.ctx;
        if let Some(speaks) = self.speaks_below_review_session(&req.machine) {
            return self.could_not_run_as(
                ReqKind::Review,
                log,
                req.attempt,
                req.k,
                &format!("the gate's machine speaks protocol {speaks}, below REVIEW_SESSION_SINCE"),
                None,
            );
        }
        let review = match self.review_setup(req) {
            Ok(Ok(review)) => review,
            Ok(Err(why)) => {
                return self.could_not_run_as(ReqKind::Review, log, req.attempt, req.k, &why, None);
            }
            Err(RunError::Tracker(error)) => return self.request_waits(req, &error),
            Err(error) => return Err(error),
        };
        let base_sha = match ctx.tracker()?.branch_tip(ctx.repo(), &review.base) {
            Ok(tip) => tip.to_lowercase(),
            Err(error) => return self.request_waits(req, &error),
        };
        let review = ReviewSetup { base_sha, ..review };
        let start = ReviewStart {
            project: ctx.project.id,
            model: ctx.settings.fleet.model.clone(),
            effort: ctx.settings.fleet.effort.clone(),
            review,
        };
        match ctx.worker()?.start_review(workspace, start) {
            Ok(()) => {
                self.write(
                    &Step::ReviewSessionStarted { k: req.k },
                    "review-session-started",
                    Some(req.attempt),
                )?;
                Ok(GateStep::Running)
            }
            Err(WorkerError::Unreachable(_)) => self.session_machine_gone(req, log),
            Err(_) => self.could_not_run_as(
                ReqKind::Review,
                log,
                req.attempt,
                req.k,
                "the review session could not be started",
                None,
            ),
        }
    }

    fn review_session_wrote(
        &self,
        req: &Req,
        workspace: WorkspaceId,
    ) -> Result<Result<bool, WorkerError>, RunError> {
        Ok(self
            .ctx
            .worker()?
            .factory_file(workspace, FactoryFile::ReviewResult, &req.sha)
            .map(|read| super::session_wrote(&read, req)))
    }

    fn read_review_result(
        &self,
        req: &Req,
        gate_req: &Req,
        workspace: WorkspaceId,
        turn: Option<u64>,
        said: Option<&str>,
    ) -> Result<GateStep, RunError> {
        let ctx = self.ctx;
        let (_, log) = self.fresh()?;
        let read = match ctx
            .worker()?
            .factory_file(workspace, FactoryFile::ReviewResult, &req.sha)
        {
            Ok(read) => read,
            Err(WorkerError::Unreachable(_)) => return self.session_machine_gone(req, &log),
            Err(error) => {
                return self.read_waits(
                    req,
                    &format!("the review result could not be read: {error}"),
                );
            }
        };
        if super::session_wrote(&read, req) {
            return self.session_stuck(gate_req, SessionStuck::Wrote);
        }
        let could_not =
            |why: &str| self.could_not_run_as(ReqKind::Review, &log, req.attempt, req.k, why, None);
        let Some(text) = read.text else {
            return could_not(&saying("the review session left no result file", said));
        };
        let Some(file) = review::parse(text.as_bytes()) else {
            return could_not("the review session's result file could not be read");
        };
        let code = i32::try_from(file.exit).unwrap_or(i32::MAX);
        self.record_end(req, &log, &gate::name(self.run, req.k), code, || Ok(text))?;
        let (_, log) = self.fresh()?;
        let Some(ended) = log
            .reviews
            .reqs
            .iter()
            .find(|found| found.k == req.k && found.ended.is_some())
            .cloned()
        else {
            return Err(RunError::Invalid(
                "the review's end is not on record".into(),
            ));
        };
        self.settle_review(ended, turn)
    }

    pub(super) fn drop_reviews(
        &self,
        pass: &PassRecord,
        head: &str,
        log: &Log,
    ) -> Result<Option<GateStep>, RunError> {
        for req in log
            .reviews
            .reqs
            .iter()
            .filter(|req| req.attempt == pass.attempt && req.held())
        {
            if !req.dropped {
                self.write(
                    &Step::ReviewDropped { k: req.k },
                    "review-dropped",
                    Some(req.attempt),
                )?;
            }
            if req.session {
                end_session_in(self.ctx, req)?;
            } else if !log.saved.iter().any(|round| round.k == req.k)
                && let Some((_, tail)) = self.ended_review(req, log)?
            {
                let text = self.review_text(&tail)?;
                let round = review::Round {
                    gated: &req.sha,
                    head,
                    state_must_name: None,
                };
                if let Some(Outcome::HeadMoved { saved: Some(saved) }) =
                    review::verdict(text.as_bytes(), &round)
                {
                    self.save_round(log, req, &saved)?;
                }
            }
            if self.archive_gate(ReqKind::Review, req, Mode::Place)? == Archive::Waiting {
                return Ok(Some(GateStep::NotReady));
            }
        }
        Ok(None)
    }

    pub(super) fn ended_review(
        &self,
        req: &Req,
        log: &Log,
    ) -> Result<Option<(i32, String)>, RunError> {
        if let Some(ended) = &req.ended {
            return Ok(Some(ended.clone()));
        }
        let ctx = self.ctx;
        let name = gate::review_name(self.run, req.k);
        let Some(terminal) = ctx
            .view
            .workspace_named(ctx.project.id, &name)
            .and_then(|record| record.body.setup)
        else {
            return Ok(None);
        };
        let Some((TerminalState::Exited, Some(code))) = ctx.view.terminal(terminal) else {
            return Ok(None);
        };
        let tail = self.record_end(req, log, &name, code, || ctx.tail(terminal))?;
        Ok(Some((code, tail)))
    }

    pub(super) fn review_runs(&self, req: &Req) -> bool {
        let ctx = self.ctx;
        ctx.view
            .workspace_named(ctx.project.id, &gate::review_name(self.run, req.k))
            .and_then(|record| record.body.setup)
            .and_then(|terminal| ctx.view.terminal(terminal))
            .is_some_and(|(state, _)| state == TerminalState::Running)
    }

    pub(super) fn ended_by_its_tail(&self, req: &Req, log: &Log) -> Result<bool, RunError> {
        let Some(tail) = log.tail_of(req.k) else {
            return Ok(false);
        };
        let text = self.review_text(tail)?;
        let Some(file) = review::parse(text.as_bytes()).filter(|file| {
            file.last
                .as_ref()
                .is_some_and(|saved| saved.head.eq_ignore_ascii_case(&req.sha))
        }) else {
            return Ok(false);
        };
        let code = i32::try_from(file.exit).unwrap_or(i32::MAX);
        self.write(
            &Step::GateEnded { k: req.k, code },
            "gate-ended",
            Some(req.attempt),
        )?;
        Ok(true)
    }

    pub(super) fn request_waits(
        &self,
        req: &Req,
        error: &crate::factory::github::TrackerError,
    ) -> Result<GateStep, RunError> {
        self.write(
            &Step::GateUnseen { k: req.k },
            "gate-unseen",
            Some(req.attempt),
        )?;
        if req.unseen + 1 < super::UNSEEN_PASSES {
            return Ok(GateStep::BackingOff {
                passes_left: super::UNSEEN_PASSES - (req.unseen + 1),
            });
        }
        let (_, log) = self.fresh()?;
        let reason = format!("the review's request could not be made: {error}");
        self.could_not_run(&log, req.attempt, req.k, &reason)
    }

    pub(super) fn review_setup(&self, req: &Req) -> Result<Result<ReviewSetup, String>, RunError> {
        let ctx = self.ctx;
        let tracker = ctx.tracker()?;
        let repo = ctx.repo();
        let (title, body) = tracker.pull_request_text(repo, self.pr)?;
        let issue = tracker.issue(repo, self.issue)?;
        let (seen, _) = self.fresh()?;
        let poster = match tracker.review_poster() {
            Ok(poster) => poster,
            Err(NoPoster::Later(error)) => return Err(RunError::Tracker(error)),
            Err(NoPoster::Never(why)) => {
                return Ok(Err(format!("no login can post the review: {why}")));
            }
        };
        Ok(Ok(ReviewSetup {
            repo: repo.to_owned(),
            pr: self.pr,
            issue: self.issue,
            attempt: req.attempt,
            k: req.k,
            base: self.base(&seen).to_owned(),
            base_sha: String::new(),
            head: req.sha.clone(),
            title,
            body: review::request_body(&body, self.issue, &issue.body),
            poster: poster.login,
            token: poster.token,
        }))
    }

    pub(super) fn review_request(
        &self,
        req: &Req,
    ) -> Result<Result<CreateWorkspace, String>, RunError> {
        let ctx = self.ctx;
        Ok(self.review_setup(req)?.map(|review| CreateWorkspace {
            project: ctx.project.id,
            name: gate::review_name(self.run, req.k),
            checkout: Checkout::Commit {
                sha: req.sha.clone(),
            },
            setup: Setup::Review(review),
            tag: FactoryTag {
                project: ctx.project.id,
                run: self.run.to_string(),
            },
            turn_mode: Default::default(),
            login: None,
        }))
    }

    fn reviewed_pass(&self, pass: &PassRecord, turn: Option<u64>) -> Result<GateStep, RunError> {
        let (seen, log) = self.fresh()?;
        if !self.rereads(&log, pass) {
            return self.finish_pass(pass, true);
        }
        let state = self.ctx.view.session_state(self.session);
        self.reread_after_review(&seen, &log, pass, state, turn)
    }

    pub(super) fn settle_review(&self, req: Req, turn: Option<u64>) -> Result<GateStep, RunError> {
        let Some((code, tail)) = req.ended.clone() else {
            return Err(RunError::Invalid("the review has no verdict".into()));
        };
        if self.archive_gate(ReqKind::Review, &req, Mode::Place)? == Archive::Waiting {
            return Ok(GateStep::NotReady);
        }
        let text = self.review_text(&tail)?;
        let (seen, log) = self.fresh()?;
        let pass = seen
            .pass
            .clone()
            .ok_or_else(|| RunError::Invalid("the reviewed pass is not on record".into()))?;
        let last = log
            .saved
            .last()
            .filter(|round| round.k != req.k)
            .map(|round| &round.saved);
        let round = review::Round {
            gated: &req.sha,
            head: &req.sha,
            state_must_name: last,
        };
        let file = review::parse(text.as_bytes());
        let outcome = review::verdict(text.as_bytes(), &round).filter(|_| {
            file.as_ref()
                .is_some_and(|file| file.exit == i64::from(code))
        });
        let findings = file.as_ref().map_or(&[][..], |file| &file.findings[..]);
        let stale = file
            .as_ref()
            .is_some_and(|file| file.exit == i64::from(review_result::STALE));
        let outcome = outcome.map(|outcome| match outcome {
            Outcome::CouldNotRun { saved: Some(saved) }
                if !stale && saved.head.eq_ignore_ascii_case(&req.sha) =>
            {
                match saved.status.as_str() {
                    "done" if saved.score == "5" => Outcome::Pass(saved),
                    "open" => Outcome::Findings {
                        saved,
                        findings: findings.to_vec(),
                    },
                    _ => Outcome::CouldNotRun { saved: Some(saved) },
                }
            }
            outcome => outcome,
        });
        match outcome {
            Some(Outcome::Pass(saved)) => {
                self.save_round(&log, &req, &saved)?;
                if !log.review_passed.contains(&req.k) {
                    self.write(
                        &Step::ReviewPassed { k: req.k },
                        "review-passed",
                        Some(req.attempt),
                    )?;
                }
                self.reviewed_pass(&pass, turn)
            }
            Some(Outcome::Findings { saved, findings }) => {
                self.save_round(&log, &req, &saved)?;
                let spend = log.tally(req.attempt).spend(
                    gate_spend::Event::ReviewOpen(saved.open),
                    &self.ctx.config.limits,
                );
                match spend.stuck {
                    Some(stuck) => {
                        self.review_stuck(spent_as(stuck), None, Some((&saved, &findings)))
                    }
                    None => {
                        if let Some(step) = self.drop_session(req.attempt, &self.fresh()?.1)? {
                            return Ok(step);
                        }
                        self.send_back(req.attempt, Kind::Review, turn)
                    }
                }
            }
            Some(Outcome::CouldNotRun { saved }) => {
                if let Some(saved) = saved.filter(|saved| saved.head.eq_ignore_ascii_case(&req.sha))
                {
                    self.save_round(&log, &req, &saved)?;
                }
                let reason = format!("the review round exited {code}");
                self.could_not_run_as(ReqKind::Review, &log, req.attempt, req.k, &reason, None)
            }
            Some(Outcome::HeadMoved { .. }) | None => {
                let reason = format!("the review round exited {code}");
                self.could_not_run_as(ReqKind::Review, &log, req.attempt, req.k, &reason, None)
            }
            Some(outcome) => {
                let stuck = outcome.stuck().unwrap_or(Stuck::CouldNotRun);
                let saved = file
                    .as_ref()
                    .and_then(|file| file.last.clone())
                    .or(last.cloned());
                self.review_stuck(stuck, None, saved.as_ref().map(|saved| (saved, findings)))
            }
        }
    }

    fn save_round(&self, log: &Log, req: &Req, saved: &Saved) -> Result<(), RunError> {
        if log.saved.iter().any(|round| round.k == req.k) {
            return Ok(());
        }
        self.write(
            &Step::ReviewSaved {
                k: req.k,
                status: saved.status.clone(),
                round: saved.round,
                score: saved.score.clone(),
                head: req.sha.clone(),
                blockers: saved.open.blockers,
                actions: saved.open.actions,
                settled: saved.settled,
                comment: saved.comment.clone(),
            },
            "review-saved",
            Some(req.attempt),
        )
    }

    pub(super) fn review_stuck(
        &self,
        stuck: Stuck,
        detail: Option<&str>,
        saved: Option<(&Saved, &[String])>,
    ) -> Result<GateStep, RunError> {
        let on_record = match saved {
            Some((_, findings)) if !findings.is_empty() => None,
            _ => self
                .saved_on_record()?
                .filter(|(round, _)| saved.is_none_or(|(saved, _)| saved.round == round.round)),
        };
        let saved = on_record
            .as_ref()
            .map(|(saved, findings)| (saved, &findings[..]))
            .or(saved);
        let mut reason = words(stuck).to_owned();
        if let Some((saved, findings)) = saved {
            let line = gate::review_line(saved.round, &saved.score, &saved.comment);
            reason.push_str(&format!(". {line}"));
            let ids: Vec<String> = findings
                .iter()
                .filter_map(|finding| finding.split(" | ").next())
                .map(|id| {
                    id.chars()
                        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                        .take(16)
                        .collect::<String>()
                })
                .filter(|id| !id.is_empty())
                .take(20)
                .collect();
            if !ids.is_empty() {
                reason.push_str(&format!(", open findings {}", ids.join(", ")));
            }
        }
        let session_text = saved
            .map(|(saved, findings)| prepare_output_tail(&summary(saved, findings)))
            .filter(|text| !text.is_empty());
        self.stuck(
            stuck.reason(),
            Stop {
                reason: reason.clone(),
                detail: detail.map(|detail| format!("{reason}: {detail}")),
                session_text,
                ..Stop::default()
            },
        )
    }

    fn saved_on_record(&self) -> Result<Option<(Saved, Vec<String>)>, RunError> {
        let (_, log) = self.fresh()?;
        let Some(round) = log.saved.last() else {
            return Ok(None);
        };
        let findings = log
            .reviews
            .reqs
            .iter()
            .rev()
            .find(|req| req.k == round.k)
            .and_then(|req| req.ended.as_ref())
            .and_then(|(_, tail)| self.review_text(tail).ok())
            .and_then(|text| review::parse(text.as_bytes()))
            .map(|file| file.findings)
            .unwrap_or_default();
        Ok(Some((round.saved.clone(), findings)))
    }

    pub(super) fn review_text(&self, tail: &str) -> Result<String, RunError> {
        let hidden = self.ctx.hide(tail);
        if hidden == crate::secrets::HIDDEN_UNREADABLE && tail != hidden {
            return Err(RunError::Invalid(
                "the review's verdict waits: the secret store could not be read".into(),
            ));
        }
        let start = if hidden.starts_with("commit: ") {
            Some(0)
        } else {
            hidden.rfind("\ncommit: ").map(|at| at + 1)
        };
        Ok(start.map_or_else(String::new, |at| hidden[at..].to_owned()))
    }

    pub(super) fn review_found(
        &self,
        log: &Log,
        attempt: u32,
        room: usize,
    ) -> Result<Message, RunError> {
        let not_on_record = || RunError::Invalid("the review's findings are not on record".into());
        let (_, tail) = log
            .reviews
            .reqs
            .iter()
            .rev()
            .find(|req| req.attempt == attempt && req.ended.is_some())
            .and_then(|req| req.ended.clone())
            .ok_or_else(not_on_record)?;
        let text = self.review_text(&tail)?;
        let file = review::parse(text.as_bytes()).ok_or_else(not_on_record)?;
        let saved = file.last.ok_or_else(not_on_record)?;
        Ok(messages::review_found_within(
            &saved,
            &file.findings,
            BODY_PATH,
            room,
        ))
    }
}
