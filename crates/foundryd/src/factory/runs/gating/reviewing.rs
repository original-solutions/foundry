use super::{
    ARCHIVE_TRIES, Archive, GATE_CUT_OFF, Gate, GateStep, Kind, LEFT_GONE, LEFT_UNREACHABLE, Log,
    Mode, NO_GATE_SLOT, Req, ReqKind, SavedRound, end_call, end_session_in,
    end_surfacing_refusal_in, live, session_shown, stop_council_in, waiting_to_hear,
};
use std::sync::Arc;
use std::time::Duration;

use foundry_proto::director_thread::CouncilAbsent;
use foundry_proto::factory::{IssueKey, RunEvent, RunId};
use foundry_proto::ids::{MachineId, WorkspaceId};
use foundry_proto::messages::{
    BUILT_IN_REVIEW_SINCE, COUNCIL_REOPENS_SINCE, COUNCIL_REVIEW_SINCE, REVIEW_SESSION_SINCE,
    REVIEW_SETTLES_SINCE,
};
use foundry_proto::settings::SharedSettings;

use crate::factory::config;
use crate::factory::council::{self, ready};
use crate::factory::gate;
use crate::factory::gate_spend;
use crate::factory::github::{CouncilPoster, InstructorComments, NoPoster};
use crate::factory::ledger::cut_output;
use crate::factory::ledger::events::{CauseStep, Event, causes};
use crate::factory::ledger::steps::Step;
use crate::factory::ledger::steps::{CouncilEnd, CouncilKind, CouncilSeatEnd, SessionStuck};
use crate::factory::messages::{self, Message, prepare_output_tail};
use crate::factory::placing;
use crate::factory::review::{self, Outcome, Saved, Stuck};
use crate::factory::runs::building;
use crate::factory::runs::progress::PassRecord;
use crate::factory::runs::question::FindingIds;
use crate::factory::runs::stuck::StuckCode;
use crate::factory::runs::{RunContext, RunError, Stop, question, ruling, workspace_id};
use crate::factory::text::short_sha;
use crate::factory::worker::{
    CouncilDone, CouncilFindingGiven, CouncilReviewRead, CouncilReviewStart, CouncilSeatDone,
    CouncilSeatStart, FactoryFile, ReviewRead, ReviewStart, ReviewState, Target, WorkerError,
};
use crate::review_prompts::Prompts;
use crate::secrets::Hider;
use crate::sessions::factory::{BODY_PATH, CouncilStart};
use crate::workspaces::review_result::ReviewExit;
use crate::workspaces::{BuiltInReview, ReviewSettle, ReviewSetup};

fn last_verdict(text: &str) -> &str {
    if text.starts_with("commit: ") {
        return text;
    }
    text.rfind("\ncommit: ").map_or("", |at| &text[at + 1..])
}

pub(super) fn ended_open(log: &Log, req: &Req, text: &str) -> bool {
    let open = |saved: &Saved| saved.status == "open" && saved.head.eq_ignore_ascii_case(&req.sha);
    if let Some(round) = log.saved.iter().find(|round| round.k == req.k) {
        return open(&round.saved);
    }
    let Some((code, _)) = &req.ended else {
        return false;
    };
    review::parse(last_verdict(text).as_bytes())
        .is_some_and(|file| file.exit == i64::from(*code) && file.last.as_ref().is_some_and(open))
}

pub(in crate::factory::runs) struct CouncilOf {
    pub run: String,
    pub review: u64,
    pub issue: IssueKey,
    pub pr: u64,
    pub base: String,
    pub head: String,
    pub next_free: u64,
    pub seats: Vec<CouncilSeatStart>,
}

const COUNCIL_NO_CHANGE: &str =
    "the council was asked to review a head it already reviewed with findings still open";
const COUNCIL_ROUNDS_SPENT: &str =
    "the council still had open findings when the review rounds ran out";
const COUNCIL_NO_PROGRESS: &str =
    "a council review left exactly the same findings open as the review before it";

fn words(stuck: Stuck) -> &'static str {
    match stuck {
        Stuck::RoundsSpent => "review-gate still had open findings when the review rounds ran out",
        Stuck::NoProgress => {
            "a review-gate round left exactly the same findings open as the round before it"
        }
        Stuck::NoChange => {
            "review-gate was asked to review a head it already reviewed with findings still open"
        }
        Stuck::FileChanged => "the pull request changes .review.md, so a person reviews it",
        Stuck::StateChanged => "review-gate's state on the pull request changed under the run",
        Stuck::HandedOff => "review-gate's state no longer fits in a pull request comment",
        Stuck::CouldNotRun => "the review could not run",
    }
}

fn exit_reason(code: i32) -> String {
    let exit = u8::try_from(code)
        .ok()
        .and_then(|code| ReviewExit::try_from(code).ok());
    let step = match exit {
        Some(ReviewExit::NotStarted) => Some("the review round did not start"),
        Some(ReviewExit::DiffFailed) => Some("the review round could not build the diff to review"),
        Some(ReviewExit::StateFailed) => Some("the review round could not read the review state"),
        Some(ReviewExit::BranchFailed) => Some("the review round could not set up its branch"),
        Some(ReviewExit::ReviewFailed) => Some("the review did not run to its end"),
        Some(ReviewExit::PostFailed) => Some("the review round could not post its result"),
        Some(ReviewExit::TimedOut) => Some("the review round ran out of time"),
        Some(ReviewExit::WriteFailed) => Some("the review round could not write its result"),
        Some(ReviewExit::Incomplete) => Some("the review ended incomplete"),
        Some(
            ReviewExit::Done
            | ReviewExit::Open
            | ReviewExit::HandedOff
            | ReviewExit::FileChanged
            | ReviewExit::NoChange
            | ReviewExit::Stale,
        )
        | None => None,
    };
    match step {
        Some(step) => format!("{step} (exit {code})"),
        None => format!("the review round exited {code}"),
    }
}

fn left_on_gone_machine(req: &Req) -> bool {
    req.session
        && !req.archived
        && req.ended.is_none()
        && req.archive_failed < ARCHIVE_TRIES
        && matches!(req.left.as_deref(), Some(LEFT_GONE | LEFT_UNREACHABLE))
}

fn verdict_on<'a>(file: &'a review::ResultFile, req: &Req) -> Option<&'a Saved> {
    file.last
        .as_ref()
        .filter(|saved| saved.head.eq_ignore_ascii_case(&req.sha))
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

fn unshown_pass(log: &Log, round: &SavedRound) -> bool {
    round.saved.status == "done"
        && round.saved.score == "5"
        && !log.review_passed.contains(&round.k)
}

fn may_name<'a>(log: &'a Log, req: &Req) -> Vec<Option<&'a Saved>> {
    let mut states = Vec::new();
    for round in log.saved.iter().rev() {
        if round.k == req.k {
            break;
        }
        states.push(Some(&round.saved));
        if !unshown_pass(log, round) {
            return states;
        }
    }
    states.push(None);
    states
}

fn finding_ids(ids: &[String]) -> FindingIds {
    ids.iter().map(String::as_str).collect()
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

const REVIEW_VERDICT: &str = "the review's verdict";
pub(in crate::factory::runs) const COUNCIL_NOT_STARTED: &str = "the council could not be started: ";
pub(in crate::factory::runs) const COUNCIL_LOST: &str =
    "the council review ended with no result for this commit";
pub(in crate::factory::runs) const SEAT_SILENT: &str = "a council seat gave no verdict";

fn store_unread(waits: &str) -> RunError {
    RunError::Invalid(format!("{waits} waits: the secret store could not be read"))
}

impl Gate<'_, '_> {
    pub(super) fn reviewed_or_finished(
        &self,
        pass: &PassRecord,
        turn: Option<u64>,
    ) -> Result<GateStep, RunError> {
        if !self.ctx.config.review_gate {
            return self.finish_pass(pass, true);
        }
        let (_, log) = self.fresh()?;
        if self.review_passed(&log, pass.attempt, &pass.sha) {
            return self.finish_pass(pass, true);
        }
        self.advance_review(pass.attempt, &pass.sha, turn, &log)
    }

    pub(super) fn review_while_ci_pending(
        &self,
        attempt: u32,
        sha: &str,
        turn: Option<u64>,
    ) -> Result<GateStep, RunError> {
        let (_, log) = self.fresh()?;
        if self.review_passed(&log, attempt, sha) {
            return Ok(GateStep::ChecksPending);
        }
        self.advance_review(attempt, sha, turn, &log)
    }

    fn advance_review(
        &self,
        attempt: u32,
        sha: &str,
        turn: Option<u64>,
        log: &Log,
    ) -> Result<GateStep, RunError> {
        if let Some(req) = log
            .reviews
            .reqs
            .last()
            .filter(|req| req.attempt == attempt && req.cut_short(log))
        {
            return self.could_not_run_as(ReqKind::Review, log, attempt, req.k, GATE_CUT_OFF, None);
        }
        if let Some(req) = log
            .reviews
            .reqs
            .iter()
            .rev()
            .find(|req| req.attempt == attempt && !req.cnr)
            .filter(|req| !req.session && (req.ended.is_some() || req.held()))
            .cloned()
        {
            if req.ended.is_none() {
                return self.could_not_run_as(
                    ReqKind::Review,
                    log,
                    attempt,
                    req.k,
                    "an older build placed this review in a workspace of its own",
                    None,
                );
            }
            return self.settle_review(req, turn);
        }
        let Some(gate_req) = log.session_req(attempt) else {
            return self.review_stuck(
                Stuck::CouldNotRun,
                Some("the pass has no gate session to review in"),
                None,
            );
        };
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
                            StuckCode::GateEndRefused,
                            "a gate session could not be ended",
                            &error.to_string(),
                        );
                    }
                    Err(error)
                }
                Err(error) => Err(error),
            };
        }
        if self.carry_review(attempt, sha, log)? {
            return Ok(GateStep::ChecksPending);
        }
        if log.reviews.reqs.iter().any(|req| {
            req.attempt == attempt
                && !req.cnr
                && !req.dropped
                && req.held()
                && req.council.is_some() != self.council()
        }) {
            let step = self.drop_reviews_for(attempt, log)?;
            return Ok(step.unwrap_or(GateStep::Running));
        }
        if self.council() {
            return self.council_in_session(attempt, sha, turn, gate_req, log);
        }
        self.review_in_session(attempt, sha, turn, gate_req, log)
    }

    fn end_dropped_rounds(&self, attempt: u32, log: &Log) -> Result<bool, RunError> {
        for dropped in log
            .reviews
            .reqs
            .iter()
            .filter(|req| req.attempt == attempt && req.dropped && req.held())
        {
            if dropped.session {
                stop_council_in(self.ctx, dropped)?;
                end_session_in(self.ctx, dropped)?;
            }
            if self.archive_gate(ReqKind::Review, dropped, Mode::Place)? == Archive::Waiting {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn review_workspace(
        &self,
        attempt: u32,
        gate_req: &Req,
    ) -> Result<Result<(u32, String), GateStep>, RunError> {
        let (_, now) = self.fresh()?;
        let k = now.max_k + 1;
        let held = now.session_req(attempt).map_or(gate_req.held(), Req::held);
        let created = match gate_req.created.clone() {
            _ if !held => None,
            None if now.ruled_from.contains_key(&attempt) => match self.create_ruled(gate_req)? {
                Ok(workspace) => Some(workspace),
                Err(reason) => {
                    return self
                        .could_not_run_as(ReqKind::Review, &now, attempt, k, &reason, None)
                        .map(Err);
                }
            },
            created => created,
        };
        match created {
            Some(workspace) => Ok(Ok((k, workspace))),
            None => self
                .could_not_run_as(
                    ReqKind::Review,
                    &now,
                    attempt,
                    k,
                    "the gate session has no workspace to review in",
                    None,
                )
                .map(Err),
        }
    }

    fn create_ruled(&self, req: &Req) -> Result<Result<String, String>, RunError> {
        let target = req.target()?;
        Ok(match self.session_workspace(req, target)? {
            Ok(id) => Ok(id.0.to_string()),
            Err(error) => Err(gate::could_not_run(Some(&error), Duration::ZERO, None)
                .unwrap_or_else(|| error.to_string())),
        })
    }

    pub(super) fn end_left_rounds(&self, log: &Log) -> Result<bool, RunError> {
        let mut wrote = false;
        for req in log
            .reviews
            .reqs
            .iter()
            .filter(|req| left_on_gone_machine(req))
        {
            let (Some(created), Some(machine)) = (req.created.as_deref(), req.machine_id()) else {
                continue;
            };
            if !self.ctx.view.online(Target::Machine(machine)) {
                continue;
            }
            stop_council_in(self.ctx, req)?;
            match end_call(self.ctx, workspace_id(created)?) {
                Ok(()) => {}
                Err(error @ RunError::LeaseLost(_)) => return Err(error),
                Err(RunError::Worker(WorkerError::Unreachable(_) | WorkerError::NotRouted(_))) => {
                    continue;
                }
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

    fn speaks_below(&self, req: &Req, since: u16) -> Option<u16> {
        req.machine_id()
            .and_then(|machine| self.ctx.view.protocol(Target::Machine(machine)))
            .filter(|speaks| *speaks < since)
    }

    fn speaks_below_review_session(&self, req: &Req) -> Option<u16> {
        self.speaks_below(req, REVIEW_SESSION_SINCE)
    }

    fn below_council_review(&self, req: &Req) -> Option<String> {
        self.speaks_below(req, COUNCIL_REVIEW_SINCE).map(|speaks| {
            format!("the gate's machine speaks protocol {speaks}, below COUNCIL_REVIEW_SINCE")
        })
    }

    fn review_in_session(
        &self,
        attempt: u32,
        sha: &str,
        turn: Option<u64>,
        gate_req: &Req,
        log: &Log,
    ) -> Result<GateStep, RunError> {
        let ctx = self.ctx;
        if !self.end_dropped_rounds(attempt, log)? {
            return Ok(GateStep::NotReady);
        }
        let Some(req) = log
            .reviews
            .reqs
            .iter()
            .rev()
            .find(|req| {
                req.attempt == attempt
                    && req.session
                    && req.council.is_none()
                    && !req.cnr
                    && !req.dropped
            })
            .cloned()
        else {
            if let Some(step) = self.wait_out_could_not_run(ReqKind::Review, log, attempt)? {
                return Ok(step);
            }
            let (k, workspace) = match self.review_workspace(attempt, gate_req)? {
                Ok(at) => at,
                Err(step) => return Ok(step),
            };
            self.write(
                &Step::ReviewSessionRequested {
                    attempt,
                    k,
                    head: sha.to_owned(),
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
        match ctx.worker()?.review_state(workspace, sha) {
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
                ..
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
            Ok(
                done @ ReviewRead {
                    state: ReviewState::Done,
                    ..
                },
            ) => self.read_review_result(&req, gate_req, workspace, turn, done),
            Err(error) => self.read_waits(
                &req,
                &format!("the review session's state could not be read: {error}"),
            ),
        }
    }

    pub(super) fn council(&self) -> bool {
        self.ctx.config.review_gate && self.ctx.config.review == config::Review::Council
    }

    pub(super) fn review_passed(&self, log: &Log, attempt: u32, sha: &str) -> bool {
        if log.carried(attempt, sha).is_some() {
            return true;
        }
        if self.council() {
            log.council_passed(attempt, sha)
        } else {
            log.passed_review(attempt, sha).is_some()
        }
    }

    fn council_in_session(
        &self,
        attempt: u32,
        sha: &str,
        turn: Option<u64>,
        gate_req: &Req,
        log: &Log,
    ) -> Result<GateStep, RunError> {
        if !self.end_dropped_rounds(attempt, log)? {
            return Ok(GateStep::NotReady);
        }
        let Some(req) = log
            .reviews
            .reqs
            .iter()
            .rev()
            .find(|req| req.attempt == attempt && req.council.is_some() && !req.cnr && !req.dropped)
            .cloned()
        else {
            return self.request_council(attempt, sha, gate_req, log);
        };
        if req
            .council
            .as_ref()
            .is_some_and(|council| council.saved.is_some())
        {
            return self.settle_council(req, turn);
        }
        let Some(created) = req.created.as_deref() else {
            return Err(RunError::Invalid(
                "the council review has no workspace".into(),
            ));
        };
        let workspace = workspace_id(created)?;
        if !req.review_started {
            return self.start_council(&req, workspace, log);
        }
        self.read_council(&req, workspace, turn, log)
    }

    fn council_waits(
        &self,
        req: &Req,
        at_limit: Option<String>,
    ) -> Result<Option<GateStep>, RunError> {
        let Some(machine) = req.machine_id() else {
            return Ok(None);
        };
        let paused = placing::paused(self.shared);
        let can_take = placing::could_take(
            self.ctx.view,
            &paused,
            placing::For::any(&self.ctx.project.fleet_login),
            placing::Need::Council,
        );
        if !can_take.contains(&machine) && paused.contains(&machine) {
            return Ok(Some(GateStep::Waiting {
                reason: format!(
                    "{}{}: paused",
                    placing::MACHINES_PAUSED,
                    self.ctx.target_name(Target::Machine(machine))
                ),
            }));
        }
        if let Some(reason) = at_limit {
            return Ok(Some(GateStep::Waiting {
                reason: format!(
                    "waiting for its machine: {}: {reason}",
                    self.ctx.target_name(Target::Machine(machine))
                ),
            }));
        }
        self.waits_to_hear(machine)
    }

    fn seats_wait(&self, req: &Req, seats: &[CouncilSeatStart]) -> Option<String> {
        let machine = req.machine_id()?;
        let project = self.ctx.project;
        let seats = placing::For::project(&project.fleet_login, self.shared, project.id)
            .ready_for(self.shared, ready::wanted(seats));
        placing::seats_wait(self.ctx.view, &seats, machine)
    }

    fn no_seat_can_run(&self, req: &Req, seats: &[CouncilSeatStart]) -> Option<String> {
        let machine = req.machine_id()?;
        let split = self.ctx.seats_split(self.shared, seats, machine);
        if !split.ran.is_empty() || split.waits {
            return None;
        }
        self.ctx.seats_missing_on(self.shared, seats, machine)
    }

    fn seats_that_can_run(
        &self,
        req: &Req,
        seats: Vec<CouncilSeatStart>,
    ) -> Result<SeatsToStart, RunError> {
        if let Some(reason) = self.no_seat_can_run(req, &seats) {
            return Ok(SeatsToStart::CouldNot(reason));
        }
        if let Some(step) = self.council_waits(req, self.seats_wait(req, &seats))? {
            return Ok(SeatsToStart::Wait(step));
        }
        Ok(match req.machine_id() {
            Some(machine) => {
                let split = self.ctx.seats_split(self.shared, &seats, machine);
                SeatsToStart::Start(split.pick(&seats), split.absent)
            }
            None => SeatsToStart::Start(seats, Vec::new()),
        })
    }

    fn seats_settled(
        &self,
        req: &Req,
        seats: Vec<CouncilSeatStart>,
        missing: Vec<CouncilAbsent>,
    ) -> Result<SeatsToStart, RunError> {
        let mut at_limit = None;
        if let Some(machine) = req.machine_id() {
            if let Some(reason) = self.ctx.seats_missing_on(self.shared, &seats, machine) {
                return Ok(SeatsToStart::CouldNot(reason));
            }
            let accounts =
                ready::at_limit_on(&ready::wanted(&seats), self.shared, self.ctx.view, machine);
            at_limit = (!accounts.is_empty()).then(|| accounts.join(", "));
        }
        Ok(match self.council_waits(req, at_limit)? {
            Some(step) => SeatsToStart::Wait(step),
            None => SeatsToStart::Start(seats, missing),
        })
    }

    fn seats_on_record(req: &Req) -> Option<(&[CouncilSeatStart], &[CouncilAbsent])> {
        let council = req.council.as_ref()?;
        Some((council.seats.as_deref()?, &council.missing))
    }

    pub(super) fn waits_to_hear(&self, machine: MachineId) -> Result<Option<GateStep>, RunError> {
        let unheard = self.ctx.not_heard(Target::Machine(machine));
        let slot_wait = self.slot_wait.get();
        if unheard.is_none() && slot_wait.is_none() {
            building::end_machine_wait(self.ctx, self.run, CauseStep::Gate)?;
            return Ok(None);
        }
        let events = self.ctx.ledger.read(self.run)?;
        if !waiting_to_hear(&events) || !building::waits_for_a_machine(&events) {
            building::end_machine_wait(self.ctx, self.run, CauseStep::Gate)?;
            building::write_machine_wait(
                self.ctx,
                self.run,
                &self.cause(causes::GATE_WAITS_TO_HEAR),
            )?;
        }
        if let Some(reason) = unheard {
            return Ok(Some(GateStep::Waiting {
                reason: format!("waiting for its machine: {reason}"),
            }));
        }
        if let Some((attempt, need, since)) = slot_wait {
            self.room.wait(placing::GateWait {
                run: self.run,
                attempt,
                need,
                room: false,
                login: &self.ctx.project.fleet_login,
                since: Some(since),
                now: self.ctx.ledger.now_ms(),
                provider: self.provider,
                floor: placing::Floor::Any,
            });
        }
        Ok(Some(GateStep::Waiting {
            reason: NO_GATE_SLOT.into(),
        }))
    }

    fn council_on_record(&self) -> Result<council::Record, RunError> {
        Ok(council::Record::read(
            self.ctx.ledger,
            self.ctx.repo(),
            self.issue,
            self.pr,
            CouncilKind::Review,
        )?)
    }

    fn council_record(&self) -> Result<council::Record, RunError> {
        self.ctx
            .council_record(self.issue, self.pr, CouncilKind::Review)
    }

    fn request_council(
        &self,
        attempt: u32,
        sha: &str,
        gate_req: &Req,
        log: &Log,
    ) -> Result<GateStep, RunError> {
        if let Some(step) = self.wait_out_could_not_run(ReqKind::Review, log, attempt)? {
            return Ok(step);
        }
        let seats = self.ctx.council_seats(self.shared);
        if self.gate_machine_gone(gate_req).is_none()
            && self.no_seat_can_run(gate_req, &seats).is_none()
            && let Some(step) = self.council_waits(gate_req, self.seats_wait(gate_req, &seats))?
        {
            return Ok(step);
        }
        let reviews = council::reviews(self.ctx.ledger, self.ctx.repo(), self.issue, self.pr)?;
        let own = |review: u32| {
            log.reviews
                .reqs
                .iter()
                .filter(|req| req.attempt == attempt)
                .filter_map(|req| req.council.as_ref())
                .any(|council| council.review == review && council.saved.is_some())
        };
        let before: Vec<&council::Reviewed> = reviews
            .iter()
            .filter(|round| round.head.eq_ignore_ascii_case(sha) && !own(round.review))
            .collect();
        if !before.is_empty() {
            let record = self.council_record()?;
            let mut still = record.open();
            still.retain(|id| {
                record
                    .get(id)
                    .is_some_and(|held| held.head.eq_ignore_ascii_case(sha))
                    || before.iter().any(|round| round.open.contains(id))
            });
            if !still.is_empty() {
                return self.council_stop(Stuck::NoChange, COUNCIL_NO_CHANGE, &record, &still);
            }
        }
        let review = u32::try_from(reviews.len()).unwrap_or(u32::MAX - 1) + 1;
        let (k, workspace) = match self.review_workspace(attempt, gate_req)? {
            Ok(at) => at,
            Err(step) => return Ok(step),
        };
        self.write(
            &Step::CouncilRequested {
                attempt,
                k,
                head: sha.to_owned(),
                target: gate_req.machine.clone(),
                workspace,
                review,
            },
            "council-requested",
            Some(attempt),
        )?;
        Ok(GateStep::Running)
    }

    fn start_council(
        &self,
        req: &Req,
        workspace: WorkspaceId,
        log: &Log,
    ) -> Result<GateStep, RunError> {
        let ctx = self.ctx;
        let could_not =
            |why: &str| self.could_not_run_as(ReqKind::Review, log, req.attempt, req.k, why, None);
        if let Some(reason) = self.below_council_review(req) {
            return could_not(&reason);
        }
        if let Some(reason) = self.gate_machine_gone(req) {
            return could_not(&reason);
        }
        let to_start = match Self::seats_on_record(req) {
            Some((seats, missing)) => self.seats_settled(req, seats.to_vec(), missing.to_vec())?,
            None => self.seats_that_can_run(req, ctx.council_seats(self.shared))?,
        };
        let (seats, missing) = match to_start {
            SeatsToStart::Start(seats, missing) => (seats, missing),
            SeatsToStart::Wait(step) => return Ok(step),
            SeatsToStart::CouldNot(reason) => return could_not(&reason),
        };
        if self.round_left_in(req, log) {
            return Ok(GateStep::Running);
        }
        let start = match self.council_start(req, seats) {
            Ok(Ok(start)) => start,
            Ok(Err(why)) => return could_not(&why),
            Err(RunError::Tracker(error)) => return self.request_waits(req, &error),
            Err(error) => return Err(error),
        };
        self.record_seats(req, &start, missing)?;
        if req
            .council
            .as_ref()
            .is_some_and(|council| council.base.is_empty())
        {
            self.write(
                &Step::CouncilBase {
                    k: req.k,
                    base: start.base.clone(),
                },
                "council-base",
                Some(req.attempt),
            )?;
        }
        self.keep_council_start();
        match ctx
            .worker()?
            .start_council(workspace, ctx.council_start_for(req.machine_id(), start))
        {
            Ok(()) => {
                self.write(
                    &Step::CouncilStarted { k: req.k },
                    "council-started",
                    Some(req.attempt),
                )?;
                Ok(GateStep::Running)
            }
            Err(WorkerError::Unreachable(_)) => self.session_machine_gone(req, log),
            Err(error) => could_not(&self.ctx.council_refused(error)),
        }
    }

    fn keep_council_start(&self) {
        self.ctx
            .reads()
            .keep_council_start(self.run, self.ctx.clock.now());
    }

    fn restart_council(
        &self,
        req: &Req,
        workspace: WorkspaceId,
        reason: String,
        log: &Log,
    ) -> Result<GateStep, RunError> {
        let could_not =
            |why: &str| self.could_not_run_as(ReqKind::Review, log, req.attempt, req.k, why, None);
        if let Some(reason) = self.below_council_review(req) {
            return could_not(&reason);
        }
        if let Some(reason) = self.gate_machine_gone(req) {
            return could_not(&reason);
        }
        let mut seats = self.ctx.council_seats(self.shared);
        if let Some((recorded, _)) = Self::seats_on_record(req) {
            keep_the_lenses(&mut seats, recorded);
        }
        let (seats, missing) = match self.seats_that_can_run(req, seats)? {
            SeatsToStart::Start(seats, missing) => (seats, missing),
            SeatsToStart::Wait(step) => return Ok(step),
            SeatsToStart::CouldNot(reason) => return could_not(&reason),
        };
        if self.ctx.reads().council_start_holds(
            self.run,
            self.ctx.clock.now(),
            super::COUNCIL_START_EVERY,
        ) {
            let fault = self.ctx.reads().council_fault(self.run);
            return Ok(GateStep::Waiting {
                reason: fault.unwrap_or(reason),
            });
        }
        self.keep_council_start();
        let start = match self.council_start(req, seats) {
            Ok(Ok(start)) => start,
            Ok(Err(why)) => return could_not(&why),
            Err(RunError::Tracker(error)) => {
                let error = self.ctx.hide(&error.to_string());
                tracing::warn!(run = %self.run, k = req.k, %error, "a waiting council was not started again");
                let fault = format!("the council could not be started again: {error}");
                self.ctx.reads().keep_council_fault(self.run, &fault);
                return Ok(GateStep::Waiting { reason: fault });
            }
            Err(error) => return Err(error),
        };
        self.record_seats(req, &start, missing)?;
        match self.ctx.worker()?.start_council(
            workspace,
            self.ctx.council_start_for(req.machine_id(), start),
        ) {
            Ok(()) | Err(WorkerError::Unreachable(_)) => Ok(GateStep::Waiting { reason }),
            Err(error) => could_not(&self.ctx.council_refused(error)),
        }
    }

    fn record_seats(
        &self,
        req: &Req,
        start: &CouncilReviewStart,
        missing: Vec<CouncilAbsent>,
    ) -> Result<(), RunError> {
        let missing = self.ctx.missing_hidden(missing);
        let council = req.council.as_ref();
        if council.is_none_or(|council| council.missing != missing) {
            self.write(
                &Step::CouncilMissing {
                    kind: CouncilKind::Review,
                    k: req.k,
                    missing,
                },
                "council-missing",
                Some(req.attempt),
            )?;
        }
        if council.and_then(|council| council.seats.as_ref()) == Some(&start.seats) {
            return Ok(());
        }
        self.write(
            &Step::CouncilSeats {
                kind: CouncilKind::Review,
                k: req.k,
                seats: start.seats.clone(),
            },
            "council-seats",
            Some(req.attempt),
        )
    }

    fn council_start(
        &self,
        req: &Req,
        seats: Vec<CouncilSeatStart>,
    ) -> Result<Result<CouncilReviewStart, String>, RunError> {
        let ctx = self.ctx;
        if let Err(why) = ctx.council_poster()? {
            return Ok(Err(why));
        }
        let record = self.council_record()?;
        let sent = req.council.as_ref().map_or("", |council| &council.base);
        let base = if sent.is_empty() {
            let (seen, _) = self.fresh()?;
            ctx.tracker()?
                .branch_tip(ctx.repo(), self.base(&seen))?
                .to_lowercase()
        } else {
            sent.to_owned()
        };
        let of = CouncilOf {
            run: gate::worker_run(self.run, req.k),
            review: req
                .council
                .as_ref()
                .map_or(1, |council| u64::from(council.review)),
            issue: self.issue,
            pr: self.pr,
            base,
            head: req.sha.clone(),
            next_free: record.next_free(),
            seats,
        };
        ctx.council_start(of, &record).map(Ok)
    }

    fn read_council(
        &self,
        req: &Req,
        workspace: WorkspaceId,
        turn: Option<u64>,
        log: &Log,
    ) -> Result<GateStep, RunError> {
        let could_not =
            |why: &str| self.could_not_run_as(ReqKind::Review, log, req.attempt, req.k, why, None);
        let name = gate::worker_run(self.run, req.k);
        match self.ctx.worker()?.council_state(workspace, &name, &req.sha) {
            Ok(CouncilReviewRead::Running) | Err(WorkerError::Unreachable(_)) => {
                self.session_machine_gone(req, log)
            }
            Ok(CouncilReviewRead::Waits { reason }) => {
                self.restart_council(req, workspace, reason, log)
            }
            Ok(CouncilReviewRead::Lost) => could_not(COUNCIL_LOST),
            Ok(CouncilReviewRead::CouldNotRun { reason, .. }) => could_not(&reason),
            Ok(CouncilReviewRead::Done(done)) => self.record_council(req, done, turn, log),
            Ok(CouncilReviewRead::Unknown) => self.read_waits(
                req,
                "the council review's state is one this build does not know",
            ),
            Err(error) => self.read_waits(
                req,
                &format!("the council review's state could not be read: {error}"),
            ),
        }
    }

    fn record_council(
        &self,
        req: &Req,
        done: CouncilDone,
        turn: Option<u64>,
        log: &Log,
    ) -> Result<GateStep, RunError> {
        let could_not =
            |why: &str| self.could_not_run_as(ReqKind::Review, log, req.attempt, req.k, why, None);
        let Some(council) = req
            .council
            .as_ref()
            .filter(|council| !council.base.is_empty())
        else {
            return could_not("the council's base commit is not on record");
        };
        let Some(said) = self.ctx.council_said(done.seats)? else {
            return could_not(SEAT_SILENT);
        };
        if !council::all_answered(council.seats.as_deref(), &said.seats) {
            return could_not(SEAT_SILENT);
        }
        let record = match self.council_record() {
            Ok(record) => record,
            Err(RunError::Tracker(error)) => {
                return self.read_waits(
                    req,
                    &format!("the pull request's comments could not be read: {error}"),
                );
            }
            Err(error) => return Err(error),
        };
        let ended = Step::council_ended(
            req.k,
            CouncilEnd {
                seats: said.seats,
                clean: done.clean_pass,
                diff_facts: done.diff_facts,
                diff_facts_failed: done.diff_facts_failed,
            },
        );
        if Step::parse(&ended.to_string()) != ended {
            return could_not("the council's answer cannot be recorded");
        }
        if req.ended.is_none() {
            self.write(&ended, "council-ended", Some(req.attempt))?;
        }
        let completed = council::Completed {
            review: council.review,
            head: req.sha.clone(),
            base: council.base.clone(),
            given_closed: record.closed_before_settles(),
            next_free: done.next_free,
            passed_in_turn_one: done.clean_pass,
            turn_one: said.turn_one,
            seats: said.verdicts,
        };
        for step in council::complete(&record, &completed) {
            let label = match step {
                Step::CouncilFinding { .. } => "council-finding",
                _ => "council-saved",
            };
            self.write(&step, label, Some(req.attempt))?;
        }
        let (_, log) = self.fresh()?;
        let Some(saved) = log
            .reviews
            .reqs
            .iter()
            .find(|found| {
                found.k == req.k
                    && found
                        .council
                        .as_ref()
                        .is_some_and(|council| council.saved.is_some())
            })
            .cloned()
        else {
            return Err(RunError::Invalid(
                "the council review is not on record".into(),
            ));
        };
        self.settle_council(saved, turn)
    }

    pub(super) fn settle_open_verdict(
        &self,
        log: &Log,
        attempt: u32,
        sha: &str,
        turn: Option<u64>,
    ) -> Result<Option<GateStep>, RunError> {
        if self.ctx.config.review_gate
            && let Some(req) = log
                .reviews
                .reqs
                .iter()
                .rev()
                .find(|req| {
                    req.attempt == attempt
                        && req.council.is_none()
                        && !req.cnr
                        && !req.dropped
                        && req.ended.is_some()
                })
                .filter(|req| req.sha.eq_ignore_ascii_case(sha))
            && ended_open(log, req, &self.ended_text(req)?)
        {
            return self.settle_review(req.clone(), turn).map(Some);
        }
        if self.council()
            && let Some(req) = log.council_with_findings(attempt, sha)
        {
            return self.settle_council(req.clone(), turn).map(Some);
        }
        Ok(None)
    }

    fn ended_text(&self, req: &Req) -> Result<String, RunError> {
        match &req.ended {
            Some((_, tail)) => self.hidden(tail, REVIEW_VERDICT),
            None => Ok(String::new()),
        }
    }

    pub(super) fn settle_council(&self, req: Req, turn: Option<u64>) -> Result<GateStep, RunError> {
        let Some((council, end, open)) = req
            .council
            .as_ref()
            .and_then(|council| Some((council, council.end.as_ref()?, council.saved.as_ref()?)))
        else {
            return Err(RunError::Invalid("the council review has no result".into()));
        };
        if self.archive_gate(ReqKind::Review, &req, Mode::Place)? == Archive::Waiting {
            return Ok(GateStep::NotReady);
        }
        if council.posted.is_none()
            && let Some(step) = self.post_council(&req, council, end, open)?
        {
            return Ok(step);
        }
        let (seen, log) = self.fresh()?;
        if log.council_passed(req.attempt, &req.sha) {
            let pass = seen.pass.clone().filter(|pass| {
                pass.attempt == req.attempt
                    && pass.sha.eq_ignore_ascii_case(&req.sha)
                    && !log.moved.contains(&pass.attempt)
            });
            return match pass {
                Some(pass) => self.reviewed_pass(&pass, turn),
                None => Ok(GateStep::ChecksPending),
            };
        }
        if open.is_empty() {
            return self.could_not_run_as(
                ReqKind::Review,
                &log,
                req.attempt,
                req.k,
                "the council did not pass and left no open finding",
                None,
            );
        }
        let spend = log.tally(req.attempt).spend(
            gate_spend::Event::ReviewOpen(gate_spend::Open {
                blockers: 0,
                actions: open.len() as u64,
                ids: open.clone(),
            }),
            &self.ctx.config.limits,
        );
        let events = self.ctx.ledger.read(self.run)?;
        let stuck = spend.stuck.map(spent_as).or_else(|| {
            council::no_progress(&council::marks(&events)).then_some(Stuck::NoProgress)
        });
        if let Some(stuck) = stuck {
            return self.council_stuck(stuck, open);
        }
        self.mark_failing(&log, req.attempt, Kind::Review)?;
        if let Some(step) = self.drop_session(req.attempt, &self.fresh()?.1)? {
            return Ok(step);
        }
        self.send_back(req.attempt, Kind::Review, turn)
    }

    fn council_stuck(&self, stuck: Stuck, open: &[String]) -> Result<GateStep, RunError> {
        let said = if stuck == Stuck::RoundsSpent {
            COUNCIL_ROUNDS_SPENT
        } else {
            COUNCIL_NO_PROGRESS
        };
        self.council_stop(stuck, said, &self.council_on_record()?, open)
    }

    fn council_stop(
        &self,
        stuck: Stuck,
        said: &str,
        record: &council::Record,
        open: &[String],
    ) -> Result<GateStep, RunError> {
        let findings: Vec<String> = open
            .iter()
            .filter_map(|id| record.get(id))
            .map(council::finding_line)
            .collect();
        self.stuck(
            stuck.into(),
            Stop {
                reason: format!("{said}, open findings {}", open.join(", ")),
                session_text: Some(prepare_output_tail(&findings.join("\n")))
                    .filter(|text| !text.is_empty()),
                ..Stop::default()
            },
        )
    }

    fn post_council(
        &self,
        req: &Req,
        council: &super::CouncilReq,
        end: &CouncilEnd,
        open: &[String],
    ) -> Result<Option<GateStep>, RunError> {
        let ctx = self.ctx;
        let repo = ctx.repo();
        let poster = match ctx.tracker()?.council_poster() {
            Ok(poster) => poster,
            Err(NoPoster::Later(error)) => {
                return self
                    .read_waits(
                        req,
                        &format!("the review's poster could not be named: {error}"),
                    )
                    .map(Some);
            }
            Err(NoPoster::Never(why) | NoPoster::Missing(why)) => {
                let (_, log) = self.fresh()?;
                return self
                    .could_not_run_as(
                        ReqKind::Review,
                        &log,
                        req.attempt,
                        req.k,
                        &format!("no login can post the review: {why}"),
                        None,
                    )
                    .map(Some);
            }
        };
        let marker = council::marker(self.run, council.review, &req.sha);
        let posted = match poster.marked(repo, self.pr, &marker) {
            Ok(Some(comment)) => comment,
            Ok(None) => {
                let record = self.council_on_record()?;
                let held: Vec<&council::Held> =
                    open.iter().filter_map(|id| record.get(id)).collect();
                let unread = std::cell::Cell::new(false);
                let text = council::record_text(
                    &council::Posted {
                        repo,
                        review: council.review,
                        head: &req.sha,
                        base: &council.base,
                        seats: &end.seats,
                        started: council.seats.as_deref().unwrap_or_default(),
                        missing: &council.missing,
                        open: &held,
                        passed: council.clean(),
                    },
                    &|text| {
                        self.hidden(text, REVIEW_VERDICT).unwrap_or_else(|_| {
                            unread.set(true);
                            String::new()
                        })
                    },
                );
                if unread.get() {
                    return Err(store_unread(REVIEW_VERDICT));
                }
                match poster.post(repo, self.pr, &text, &marker) {
                    Ok(comment) => comment,
                    Err(error) => {
                        return self
                            .read_waits(
                                req,
                                &format!("the council's record could not be posted: {error}"),
                            )
                            .map(Some);
                    }
                }
            }
            Err(error) => {
                return self
                    .read_waits(
                        req,
                        &format!("the pull request's comments could not be read: {error}"),
                    )
                    .map(Some);
            }
        };
        self.write(
            &Step::CouncilPosted {
                k: req.k,
                comment: posted,
            },
            "council-posted",
            Some(req.attempt),
        )?;
        Ok(None)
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

    pub(super) fn gate_machine_gone(&self, req: &Req) -> Option<String> {
        self.ctx
            .machine_gone(Target::Machine(req.machine_id()?), "the gate's machine")
    }

    fn session_machine_gone(&self, req: &Req, log: &Log) -> Result<GateStep, RunError> {
        match self.gate_machine_gone(req) {
            Some(reason) => {
                self.could_not_run_as(ReqKind::Review, log, req.attempt, req.k, &reason, None)
            }
            None => Ok(GateStep::Running),
        }
    }

    fn round_left_in(&self, req: &Req, log: &Log) -> bool {
        log.reviews.reqs.iter().any(|left| {
            left_on_gone_machine(left)
                && left.k != req.k
                && left.created.is_some()
                && left.created == req.created
        })
    }

    fn start_review_session(
        &self,
        req: &Req,
        workspace: WorkspaceId,
        log: &Log,
    ) -> Result<GateStep, RunError> {
        let ctx = self.ctx;
        if let Some(speaks) = self.speaks_below_review_session(req) {
            return self.could_not_run_as(
                ReqKind::Review,
                log,
                req.attempt,
                req.k,
                &format!("the gate's machine speaks protocol {speaks}, below REVIEW_SESSION_SINCE"),
                None,
            );
        }
        if let Some(reason) = self.gate_machine_gone(req) {
            return self.could_not_run_as(ReqKind::Review, log, req.attempt, req.k, &reason, None);
        }
        if self.round_left_in(req, log) {
            return Ok(GateStep::Running);
        }
        if let Some(machine) = req.machine_id()
            && let Some(step) = self.waits_to_hear(machine)?
        {
            return Ok(step);
        }
        let Some(settles) = self.settles(req, log)? else {
            return self.read_waits(req, "the protocol of the review's machine is not known");
        };
        let prompts = self.review_prompts(req, log);
        if prompts.is_some()
            && let Some(reason) = self.below_built_in_review(req)
        {
            return self.could_not_run_as(ReqKind::Review, log, req.attempt, req.k, &reason, None);
        }
        let review = match self.review_setup(req, settles, prompts) {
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
        self.settles_sent(req, log, &review.settles)?;
        let built_in = review.built_in.is_some();
        let token = Hider::from_values(std::slice::from_ref(&review.token));
        if let Some(sent) = &review.built_in {
            self.prompts_sent(req, log, &sent.prompts)?;
        }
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
            Err(error) => {
                let said = built_in.then(|| ctx.hide(&token.hide(&error.into_reason())));
                let reason = saying("the review session could not be started", said.as_deref());
                self.could_not_run_as(ReqKind::Review, log, req.attempt, req.k, &reason, None)
            }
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
        done: ReviewRead,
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
            return could_not(&saying(
                "the review session left no result file",
                done.why.as_deref(),
            ));
        };
        if done.posted == Some(false) {
            return could_not(&saying(
                "the review was not posted: post wrote no result",
                done.why.as_deref(),
            ));
        }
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
        let why = (code == i32::from(u8::from(ReviewExit::Incomplete)))
            .then(|| done.why.as_deref().map(|why| ctx.hide(why)))
            .flatten();
        self.settle_review_saying(ended, turn, why.as_deref())
    }

    pub(super) fn drop_reviews(
        &self,
        pass: &PassRecord,
        log: &Log,
    ) -> Result<Option<GateStep>, RunError> {
        self.drop_reviews_for(pass.attempt, log)
    }

    fn save_posted_before_drop(&self, req: &Req, log: &Log) -> Result<(), RunError> {
        if !req.session
            || req.council.is_some()
            || !req.review_started
            || req.ended.is_some()
            || log.saved.iter().any(|round| round.k == req.k)
        {
            return Ok(());
        }
        let Some(created) = req.created.as_deref() else {
            return Ok(());
        };
        let workspace = workspace_id(created)?;
        let Ok(ReviewRead {
            state: ReviewState::Done,
            posted: None | Some(true),
            ..
        }) = self.ctx.worker()?.review_state(workspace, &req.sha)
        else {
            return Ok(());
        };
        let Ok(read) =
            self.ctx
                .worker()?
                .factory_file(workspace, FactoryFile::ReviewResult, &req.sha)
        else {
            return Ok(());
        };
        let wrote = super::session_wrote(&read, req);
        let Some(text) = read.text else {
            return Ok(());
        };
        let Some(file) = review::parse(text.as_bytes()) else {
            return Ok(());
        };
        if let Some(saved) = verdict_on(&file, req) {
            if !wrote && log.tail_of(req.k).is_none() {
                self.record(
                    Event::GateCleanupFailed {
                        dir: gate::name(self.run, req.k),
                        error: cut_output(&text).to_owned(),
                    },
                    "gate-output",
                    req.attempt,
                )?;
            }
            self.save_round(log, req, saved)?;
        }
        Ok(())
    }

    pub(super) fn drop_reviews_for(
        &self,
        attempt: u32,
        log: &Log,
    ) -> Result<Option<GateStep>, RunError> {
        for req in log
            .reviews
            .reqs
            .iter()
            .filter(|req| req.attempt == attempt && req.held())
        {
            if !req.dropped {
                self.save_posted_before_drop(req, log)?;
                self.write(
                    &Step::ReviewDropped { k: req.k },
                    "review-dropped",
                    Some(req.attempt),
                )?;
            }
            if req.session {
                stop_council_in(self.ctx, req)?;
                end_session_in(self.ctx, req)?;
            }
            if self.archive_gate(ReqKind::Review, req, Mode::Place)? == Archive::Waiting {
                return Ok(Some(GateStep::NotReady));
            }
        }
        Ok(None)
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

    pub(super) fn review_setup(
        &self,
        req: &Req,
        settles: Vec<ReviewSettle>,
        prompts: Option<Prompts>,
    ) -> Result<Result<ReviewSetup, String>, RunError> {
        let ctx = self.ctx;
        let tracker = ctx.tracker()?;
        let repo = ctx.repo();
        let (title, body) = tracker.pull_request_text(repo, self.pr)?;
        let issue = tracker.issue(repo, self.issue)?;
        let (seen, _) = self.fresh()?;
        let poster = match tracker.review_poster() {
            Ok(poster) => poster,
            Err(NoPoster::Later(error)) => return Err(RunError::Tracker(error)),
            Err(NoPoster::Never(why) | NoPoster::Missing(why)) => {
                return Ok(Err(format!("no login can post the review: {why}")));
            }
        };
        let built_in = match prompts {
            Some(prompts) => Some(BuiltInReview {
                prompts,
                pull_request: format!("{title}\n\n{body}"),
                issue: issue.body.clone(),
                comments: messages::instructor_comments_listed(
                    &ctx.instructor_comments(self.issue)?,
                ),
            }),
            None => None,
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
            settles,
            built_in,
        }))
    }

    fn below_built_in_review(&self, req: &Req) -> Option<String> {
        self.speaks_below(req, BUILT_IN_REVIEW_SINCE).map(|speaks| {
            format!("the gate's machine speaks protocol {speaks}, below BUILT_IN_REVIEW_SINCE")
        })
    }

    fn review_prompts(&self, req: &Req, log: &Log) -> Option<Prompts> {
        if let Some(sent) = log.review_prompts.get(&req.k) {
            return Some(sent.clone());
        }
        let no_checkout = log.placed_for_built_in(req) && !self.holds_the_checkout(req);
        let settings = &self.shared.review_gate;
        let started = log
            .retry_of(req)
            .map(|first| log.review_prompts.get(&first.k));
        match started {
            Some(Some(sent)) => Some(sent.clone()),
            Some(None) if !no_checkout => None,
            None if !settings.built_in && !no_checkout => None,
            _ => Some(Prompts::of(settings)),
        }
    }

    fn holds_the_checkout(&self, req: &Req) -> bool {
        req.machine_id()
            .and_then(|machine| self.ctx.view.held(Target::Machine(machine)))
            .is_some_and(|held| held.review)
    }

    fn prompts_sent(&self, req: &Req, log: &Log, prompts: &Prompts) -> Result<(), RunError> {
        if log.review_prompts.contains_key(&req.k) {
            return Ok(());
        }
        for part in prompts.parts() {
            let step = Step::ReviewPrompts { k: req.k, part };
            self.write(&step, "review-prompts", Some(req.attempt))?;
        }
        Ok(())
    }

    fn review_protocol(&self, req: &Req) -> Option<u16> {
        let machine = req.machine_id()?;
        self.ctx.view.protocol(Target::Machine(machine))
    }

    fn settles_sent(&self, req: &Req, log: &Log, settles: &[ReviewSettle]) -> Result<(), RunError> {
        let mut seen = FindingIds::default();
        let ids: Vec<String> = settles
            .iter()
            .filter(|settle| seen.insert(&settle.id))
            .map(|settle| settle.id.clone())
            .collect();
        if log.settles_sent.get(&req.k) == Some(&ids) {
            return Ok(());
        }
        self.write(
            &Step::ReviewSettlesSent { k: req.k, ids },
            "review-settles-sent",
            Some(req.attempt),
        )?;
        Ok(())
    }

    fn settles(&self, req: &Req, log: &Log) -> Result<Option<Vec<ReviewSettle>>, RunError> {
        let mut owed = self.settles_owed(req.k)?;
        if let Some(chosen) = log.settles_sent.get(&req.k) {
            let chosen = finding_ids(chosen);
            owed.retain(|settle| chosen.holds(&settle.id));
        }
        if owed.is_empty() {
            return Ok(Some(owed));
        }
        Ok(self.review_protocol(req).map(|speaks| {
            if speaks >= REVIEW_SETTLES_SINCE {
                owed
            } else {
                Vec::new()
            }
        }))
    }

    pub(super) fn settles_owed(&self, k: u32) -> Result<Vec<ReviewSettle>, RunError> {
        let ctx = self.ctx;
        let director = &ctx.settings.project.director;
        let mut settles: Vec<ReviewSettle> = ruling::owed_rulings(&ctx.ledger.read(self.run)?, k)
            .into_iter()
            .map(|settle| question::credited(director, settle))
            .collect();
        settles.extend(question::kept_settles(ctx, self.run, self.pr, k)?);
        Ok(settles)
    }

    fn reviewed_pass(&self, pass: &PassRecord, turn: Option<u64>) -> Result<GateStep, RunError> {
        let (seen, log) = self.fresh()?;
        if !self.rereads(&log, pass) {
            return self.finish_pass(pass, true);
        }
        let state = self.ctx.view.session_state(self.session);
        self.reread_after_review(&seen, &log, pass, state, turn)
    }

    fn unposted_pass(&self, log: &Log, req: &Req) -> Result<Option<GateStep>, RunError> {
        let tracker = self.ctx.tracker()?;
        let login = match tracker.review_poster() {
            Ok(poster) => poster.login,
            Err(NoPoster::Never(why) | NoPoster::Missing(why)) => {
                return self
                    .could_not_run_as(
                        ReqKind::Review,
                        log,
                        req.attempt,
                        req.k,
                        &format!("no login can post the review: {why}"),
                        None,
                    )
                    .map(Some);
            }
            Err(NoPoster::Later(e)) => {
                return self
                    .read_waits(req, &format!("the review's poster could not be named: {e}"))
                    .map(Some);
            }
        };
        let comments = match tracker.pr_comments(self.ctx.repo(), self.pr) {
            Ok(comments) => comments,
            Err(e) => {
                return self
                    .read_waits(
                        req,
                        &format!("review-gate's comment could not be read from GitHub: {e}"),
                    )
                    .map(Some);
            }
        };
        match review::posted_pass(&comments, &login, &req.sha) {
            Ok(()) => Ok(None),
            Err(why) => self
                .could_not_run_as(
                    ReqKind::Review,
                    log,
                    req.attempt,
                    req.k,
                    &format!("GitHub does not show review-gate's 5/5 on this head: {why}"),
                    None,
                )
                .map(Some),
        }
    }

    pub(super) fn settle_review(&self, req: Req, turn: Option<u64>) -> Result<GateStep, RunError> {
        self.settle_review_saying(req, turn, None)
    }

    fn settle_review_saying(
        &self,
        req: Req,
        turn: Option<u64>,
        why: Option<&str>,
    ) -> Result<GateStep, RunError> {
        let Some((code, tail)) = req.ended.clone() else {
            return Err(RunError::Invalid("the review has no verdict".into()));
        };
        if self.archive_gate(ReqKind::Review, &req, Mode::Place)? == Archive::Waiting {
            return Ok(GateStep::NotReady);
        }
        let text = self.review_text(&tail)?;
        let (seen, log) = self.fresh()?;
        let pass = seen.pass.clone().filter(|pass| {
            pass.attempt == req.attempt
                && pass.sha.eq_ignore_ascii_case(&req.sha)
                && !log.moved.contains(&pass.attempt)
        });
        let last = log
            .saved
            .last()
            .filter(|round| round.k != req.k)
            .map(|round| &round.saved);
        let arbiter_settled = ruling::arbiter_settled(&self.ctx.ledger.read(self.run)?, req.k);
        let file = review::parse(text.as_bytes());
        let outcome = may_name(&log, &req)
            .into_iter()
            .map(|state_must_name| {
                review::verdict(
                    text.as_bytes(),
                    &review::Round {
                        gated: &req.sha,
                        head: &req.sha,
                        state_must_name,
                        arbiter_settled,
                    },
                )
            })
            .find(|outcome| *outcome != Some(Outcome::StateChanged))
            .unwrap_or(Some(Outcome::StateChanged))
            .filter(|_| {
                file.as_ref()
                    .is_some_and(|file| file.exit == i64::from(code))
            });
        let findings = file.as_ref().map_or(&[][..], |file| &file.findings[..]);
        let stale = file
            .as_ref()
            .is_some_and(|file| file.exit == i64::from(u8::from(ReviewExit::Stale)));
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
            Outcome::NoChange => match file.as_ref().and_then(|file| file.last.clone()) {
                Some(saved)
                    if saved.status == "open"
                        && saved.head.eq_ignore_ascii_case(&req.sha)
                        && !log.saved.iter().any(|round| {
                            round.k != req.k
                                && round.saved.head.eq_ignore_ascii_case(&req.sha)
                                && !unshown_pass(&log, round)
                        }) =>
                {
                    Outcome::Findings {
                        saved,
                        findings: findings.to_vec(),
                    }
                }
                _ => Outcome::NoChange,
            },
            outcome => outcome,
        });
        match outcome {
            Some(Outcome::Pass(saved)) => {
                self.save_round(&log, &req, &saved)?;
                if !log.review_passed.contains(&req.k)
                    && let Some(step) = self.unposted_pass(&log, &req)?
                {
                    return Ok(step);
                }
                if !log.review_passed.contains(&req.k) {
                    self.write(
                        &Step::ReviewPassed { k: req.k },
                        "review-passed",
                        Some(req.attempt),
                    )?;
                }
                match pass {
                    Some(pass) => self.reviewed_pass(&pass, turn),
                    None => Ok(GateStep::ChecksPending),
                }
            }
            Some(Outcome::Findings { saved, findings }) => {
                self.save_round(&log, &req, &saved)?;
                let spend = log.tally(req.attempt).spend(
                    gate_spend::Event::ReviewOpen(saved.open.clone()),
                    &self.ctx.config.limits,
                );
                match spend.stuck {
                    Some(stuck) => {
                        self.review_stuck(spent_as(stuck), None, Some((&saved, &findings)))
                    }
                    None => {
                        self.mark_failing(&log, req.attempt, Kind::Review)?;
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
                let reason = saying(&exit_reason(code), why);
                self.could_not_run_as(ReqKind::Review, &log, req.attempt, req.k, &reason, None)
            }
            Some(Outcome::HeadMoved { .. }) | None => {
                let reason = saying(&exit_reason(code), why);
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
                ids: saved.open.ids.clone(),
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
            stuck.into(),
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

    fn saved_findings(&self) -> Result<Vec<String>, RunError> {
        let (_, log) = self.fresh()?;
        let Some(round) = log.saved.last() else {
            return Ok(Vec::new());
        };
        let Some((_, tail)) = log
            .reviews
            .reqs
            .iter()
            .rev()
            .find(|req| req.k == round.k)
            .and_then(|req| req.ended.as_ref())
        else {
            return Ok(Vec::new());
        };
        let text = self.review_text(tail)?;
        Ok(review::parse(text.as_bytes())
            .map(|file| file.findings)
            .unwrap_or_default())
    }

    pub(super) fn hidden(&self, text: &str, waits: &str) -> Result<String, RunError> {
        self.ctx.hidden(text, waits)
    }

    pub(super) fn review_text(&self, tail: &str) -> Result<String, RunError> {
        let hidden = self.hidden(tail, REVIEW_VERDICT)?;
        Ok(last_verdict(&hidden).to_owned())
    }

    pub(super) fn review_found(
        &self,
        log: &Log,
        attempt: u32,
        room: usize,
    ) -> Result<Message, RunError> {
        let not_on_record = || RunError::Invalid("the review's findings are not on record".into());
        let req = log
            .reviews
            .reqs
            .iter()
            .rev()
            .find(|req| req.attempt == attempt && req.ended.is_some())
            .ok_or_else(not_on_record)?;
        if let Some(council) = &req.council {
            let (Some(open), Some(comment)) = (&council.saved, council.posted) else {
                return Err(not_on_record());
            };
            let record = self.council_on_record()?;
            let findings: Vec<String> = open
                .iter()
                .filter_map(|id| record.get(id))
                .map(council::finding_line)
                .collect();
            return Ok(messages::council_found_within(
                u64::from(council.review),
                &req.sha,
                &format!(
                    "{}#issuecomment-{comment}",
                    crate::factory::pull_url(self.ctx.repo(), self.pr)
                ),
                council::repeats(&council::marks(&self.ctx.ledger.read(self.run)?)),
                &findings,
                BODY_PATH,
                room,
            ));
        }
        let (_, tail) = req.ended.clone().ok_or_else(not_on_record)?;
        let text = self.review_text(&tail)?;
        let file = review::parse(text.as_bytes()).ok_or_else(not_on_record)?;
        let saved = file.last.ok_or_else(not_on_record)?;
        Ok(messages::review_found_within(
            &saved,
            log.tally(attempt).repeats(&saved.open),
            &file.findings,
            BODY_PATH,
            room,
        ))
    }
}

pub(in crate::factory::runs) struct SeatsSaid {
    pub seats: Vec<CouncilSeatEnd>,
    pub turn_one: Vec<council::Finding>,
    pub verdicts: Vec<council::Verdict>,
}

pub(in crate::factory::runs) struct Reviewed {
    pub k: u32,
    pub head: String,
    pub in_ci: bool,
    pub needs_person: Option<u32>,
}

pub(in crate::factory::runs) fn reviewed_by_review_gate(events: &[RunEvent]) -> Vec<Reviewed> {
    let log = Log::read(events);
    log.reviews
        .reqs
        .iter()
        .filter(|req| req.session && req.council.is_none())
        .map(|req| Reviewed {
            k: req.k,
            head: req.sha.clone(),
            in_ci: log.is_ci(req.attempt),
            needs_person: log.needing_a_person(req.attempt, &req.sha),
        })
        .collect()
}

enum SeatsToStart {
    Start(Vec<CouncilSeatStart>, Vec<CouncilAbsent>),
    Wait(GateStep),
    CouldNot(String),
}

fn keep_the_lenses(seats: &mut [CouncilSeatStart], recorded: &[CouncilSeatStart]) {
    for seat in seats {
        if let Some(kept) = recorded
            .iter()
            .find(|kept| kept.lens == seat.lens && kept.added.is_some())
        {
            seat.added.clone_from(&kept.added);
        }
    }
}

impl RunContext<'_> {
    pub(in crate::factory::runs) fn saved_review_findings(
        &self,
        run: &RunId,
    ) -> Result<Vec<String>, RunError> {
        let seen = self.seen(run)?;
        match Gate::of_the_ledger(self, run, &seen)? {
            Some(gate) => gate.saved_findings(),
            None => Ok(Vec::new()),
        }
    }

    pub(in crate::factory::runs) fn hidden(
        &self,
        text: &str,
        waits: &str,
    ) -> Result<String, RunError> {
        crate::secrets::if_read(text, self.hide(text)).ok_or_else(|| store_unread(waits))
    }

    pub(in crate::factory::runs) fn machine_gone(
        &self,
        target: Target,
        role: &str,
    ) -> Option<String> {
        gate::is_gone(self.view.unreachable_for(target)).then(|| {
            format!(
                "{role} {} was unreachable for {} minutes",
                self.target_name(target),
                gate::GONE_MINUTES
            )
        })
    }

    pub(in crate::factory::runs) fn council_poster(
        &self,
    ) -> Result<Result<Arc<dyn CouncilPoster>, String>, RunError> {
        match self.tracker()?.council_poster() {
            Ok(poster) => Ok(Ok(poster)),
            Err(NoPoster::Later(error)) => Err(RunError::Tracker(error)),
            Err(NoPoster::Never(why) | NoPoster::Missing(why)) => {
                Ok(Err(format!("no login can post the review: {why}")))
            }
        }
    }

    pub(in crate::factory::runs) fn council_start(
        &self,
        of: CouncilOf,
        record: &council::Record,
    ) -> Result<CouncilReviewStart, RunError> {
        let tracker = self.tracker()?;
        let (title, pull_request_body) = tracker.pull_request_text(self.repo(), of.pr)?;
        Ok(CouncilReviewStart {
            project: self.project.id,
            repo: self.repo().to_owned(),
            pull_request: of.pr,
            run: of.run,
            review: of.review,
            base: of.base,
            head: of.head,
            issue_body: self.issue_with_instructor_comments(of.issue)?,
            title,
            pull_request_body,
            findings: record.standing(),
            closed: record.closed(),
            next_free: of.next_free,
            seats: of.seats,
        })
    }

    pub(in crate::factory::runs) fn instructor_comments(
        &self,
        issue: IssueKey,
    ) -> Result<InstructorComments, RunError> {
        Ok(self
            .tracker()?
            .instructor_comments(self.repo(), issue, &self.config.instructors)?)
    }

    pub(in crate::factory::runs) fn issue_with_instructor_comments(
        &self,
        issue: IssueKey,
    ) -> Result<String, RunError> {
        let comments = self.instructor_comments(issue)?;
        let body = self.tracker()?.issue(self.repo(), issue)?.body;
        let section = messages::instructor_comments_section(&comments, messages::BODY_LIMIT);
        Ok(format!("{body}{section}"))
    }

    pub(in crate::factory::runs) fn council_start_for(
        &self,
        machine: Option<MachineId>,
        mut start: CouncilReviewStart,
    ) -> CouncilReviewStart {
        let reopens = machine
            .and_then(|machine| self.view.protocol(Target::Machine(machine)))
            .is_some_and(|speaks| speaks >= COUNCIL_REOPENS_SINCE);
        if !reopens {
            start.closed.clear();
        }
        start
    }

    pub(in crate::factory::runs) fn council_record(
        &self,
        issue: IssueKey,
        pr: u64,
        kind: CouncilKind,
    ) -> Result<council::Record, RunError> {
        let mut record = council::Record::read(self.ledger, self.repo(), issue, pr, kind)?;
        let comments = self.tracker()?.typed_comments(self.repo(), pr)?;
        let identity = self.project.identity();
        let mut never = identity.logins;
        never.extend(identity.bots);
        never.push(self.settings.project.director.clone());
        never.retain(|login| !login.is_empty());
        let settles = council::settles(&comments, &self.config.instructors, &never, &record);
        record.settle(settles);
        Ok(record)
    }

    pub(in crate::factory::runs) fn council_refused(&self, error: WorkerError) -> String {
        format!("{COUNCIL_NOT_STARTED}{}", self.hide(&error.into_reason()))
    }

    pub(in crate::factory::runs) fn council_seats(
        &self,
        shared: &SharedSettings,
    ) -> Vec<CouncilSeatStart> {
        CouncilStart::for_seats(self.project.id, shared)
            .into_iter()
            .filter_map(|seat| {
                Some(CouncilSeatStart {
                    provider: seat.provider,
                    lens: seat.lens?,
                    model: seat.model,
                    effort: seat.effort,
                    account: seat.account,
                    added: seat.added,
                })
            })
            .collect()
    }

    pub(in crate::factory::runs) fn seats_split(
        &self,
        shared: &SharedSettings,
        seats: &[CouncilSeatStart],
        machine: MachineId,
    ) -> ready::Split {
        match self.view.held(Target::Machine(machine)) {
            Some(_) => ready::split_on(&ready::wanted(seats), shared, self.view, machine),
            None => ready::Split {
                ran: (0..seats.len()).collect(),
                ..ready::Split::default()
            },
        }
    }

    pub(in crate::factory::runs) fn missing_hidden(
        &self,
        mut missing: Vec<CouncilAbsent>,
    ) -> Vec<CouncilAbsent> {
        for absent in &mut missing {
            absent.reason = self.hide(&absent.reason);
        }
        missing
    }

    pub(in crate::factory::runs) fn seats_missing_on(
        &self,
        shared: &SharedSettings,
        seats: &[CouncilSeatStart],
        machine: MachineId,
    ) -> Option<String> {
        self.view.held(Target::Machine(machine))?;
        let missing = ready::missing_on(&ready::wanted(seats), shared, self.view, machine);
        (!missing.is_empty()).then(|| {
            format!(
                "{} cannot run the council's seats: {}",
                self.target_name(Target::Machine(machine)),
                missing.join(", ")
            )
        })
    }

    pub(in crate::factory::runs) fn seats_not_ready(
        &self,
        shared: &SharedSettings,
        seats: &[CouncilSeatStart],
    ) -> Option<String> {
        if self.fleet_unheard(shared) {
            return None;
        }
        ready::not_ready(&ready::wanted(seats), shared, self.view)
    }

    pub(in crate::factory::runs) fn recorded_seats_not_ready(
        &self,
        shared: &SharedSettings,
        seats: &[CouncilSeatStart],
    ) -> Option<String> {
        if self.fleet_unheard(shared) {
            return None;
        }
        ready::not_all_ready(&ready::wanted(seats), shared, self.view)
    }

    fn fleet_unheard(&self, shared: &SharedSettings) -> bool {
        let heard = |listed: &foundry_proto::settings::Machine| {
            self.view.held(Target::Machine(listed.id)).is_some()
        };
        !shared.machines.is_empty() && !shared.machines.iter().any(heard)
    }

    pub(in crate::factory::runs) fn council_said(
        &self,
        done: Vec<CouncilSeatDone>,
    ) -> Result<Option<SeatsSaid>, RunError> {
        let finding = |found: CouncilFindingGiven| -> Result<council::Finding, RunError> {
            Ok(council::Finding {
                id: council::FindingId::Known(found.id),
                site: council::site_of(found.site.as_ref()),
                text: self.hidden(&found.text, REVIEW_VERDICT)?,
            })
        };
        let mut seats = Vec::new();
        let mut turn_one = Vec::new();
        let mut verdicts = Vec::new();
        for mut seat in done {
            let Some(last) = seat.verdicts.pop() else {
                return Ok(None);
            };
            for found in seat.verdicts.into_iter().flat_map(|said| said.findings) {
                turn_one.push(finding(found)?);
            }
            seats.push(CouncilSeatEnd {
                lens: seat.lens,
                model: seat.model,
                effort: seat.effort,
                ready: last.ready,
                win: last.win,
                risk: last.risk,
            });
            verdicts.push(council::Verdict {
                ready: last.ready,
                win: last.win.unwrap_or(council::Win::Low),
                risk: last.risk.unwrap_or(council::Risk::High),
                findings: last
                    .findings
                    .into_iter()
                    .map(finding)
                    .collect::<Result<_, RunError>>()?,
                still_open: last.still_open,
            });
        }
        Ok(Some(SeatsSaid {
            seats,
            turn_one,
            verdicts,
        }))
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod review_exit_reasons {
    use super::exit_reason;
    use crate::workspaces::review_result::ReviewExit;

    #[test]
    fn each_review_result_names_its_step_with_the_code_after_it() {
        let rows = [
            (
                ReviewExit::NotStarted,
                "the review round did not start (exit 2)",
            ),
            (
                ReviewExit::DiffFailed,
                "the review round could not build the diff to review (exit 3)",
            ),
            (
                ReviewExit::StateFailed,
                "the review round could not read the review state (exit 4)",
            ),
            (
                ReviewExit::BranchFailed,
                "the review round could not set up its branch (exit 5)",
            ),
            (
                ReviewExit::ReviewFailed,
                "the review did not run to its end (exit 6)",
            ),
            (
                ReviewExit::PostFailed,
                "the review round could not post its result (exit 7)",
            ),
            (
                ReviewExit::TimedOut,
                "the review round ran out of time (exit 8)",
            ),
            (
                ReviewExit::WriteFailed,
                "the review round could not write its result (exit 9)",
            ),
            (
                ReviewExit::Incomplete,
                "the review ended incomplete (exit 11)",
            ),
        ];
        for (code, reason) in rows {
            assert_eq!(exit_reason(i32::from(u8::from(code))), reason);
        }
    }

    #[test]
    fn an_unlisted_code_reads_as_the_exit_code() {
        assert_eq!(exit_reason(1), "the review round exited 1");
        assert_eq!(exit_reason(137), "the review round exited 137");
    }

    #[test]
    fn a_stale_exit_and_a_number_no_variant_has_read_as_the_exit_code() {
        assert_eq!(exit_reason(15), "the review round exited 15");
        assert_eq!(exit_reason(99), "the review round exited 99");
    }
}
