use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use foundry_proto::director_thread::CouncilAbsent;
use foundry_proto::factory::{HostKind, RunEvent, RunId};
use foundry_proto::ids::{MachineId, WorkspaceId};
use foundry_proto::settings::{CouncilLens, SharedSettings};

use super::binding;
use super::faults::Faults;
use super::gating::{
    COUNCIL_LOST, COUNCIL_NOT_STARTED, COUNCIL_START_EVERY, CouncilOf, SEAT_SILENT, UNSEEN_PASSES,
    reviewed_by_review_gate, with_its_reviewer,
};
use super::merging;
use super::progress::{Seen, read_progress, run_of_build_name, step_text};
use super::{RunContext, RunError};
use crate::factory::config::Review;
use crate::factory::council::{self, MergeFacts, SeatVerdict, ready};
use crate::factory::gate;
use crate::factory::github::{CouncilPoster, PullRequest};
use crate::factory::ledger::LedgerError;
use crate::factory::ledger::events::{Cause, CauseStep};
use crate::factory::ledger::steps::{CouncilKind, CouncilSeatEnd, Step};
use crate::factory::placing::{self, GateRoom};
use crate::factory::text::has_word;
use crate::factory::worker::{
    CouncilDone, CouncilFindingState, CouncilReviewRead, CouncilReviewStart, CouncilSeatStart,
    Target, WorkerError,
};

const TURNS: usize = 2;
const SEATS_OF_AN_OLD_RECORD: usize = CouncilLens::ALL.len();
const COMMENT: &str = "the shadow review's comment";
const NOT_SHOWN: &str = "its workspace is not in the fleet";
const NO_MACHINE_READY: &str = "no machine has every account and agent the council's seats need";
const MACHINE_NOT_READY: &str =
    "its machine no longer has every account and agent the council's seats need";
const ACCOUNT_NOT_USED: &str = "an account a seat runs on could not be used";
const MACHINE_COULD_NOT: &str = "its machine could not run the council";

const WORKSPACE_NOT_MADE: &str = "the council's workspace could not be made: ";
const STATE_NOT_READ: &str = "the council review's state could not be read: ";

#[derive(Clone, Debug)]
struct Refused {
    whole: String,
    quoted: String,
}

impl Refused {
    fn after(fixed: &str, quoted: String) -> Self {
        Self {
            whole: format!("{fixed}{quoted}"),
            quoted,
        }
    }

    fn by_the_worker(reason: String, quoted: Option<String>) -> Self {
        let quoted = quoted
            .filter(|quoted| reason.contains(quoted.as_str()))
            .unwrap_or_else(|| reason.clone());
        Self {
            whole: reason,
            quoted,
        }
    }
}

#[derive(Debug, Default)]
pub struct Shadows {
    kept: BTreeMap<String, Kept>,
    faults: Faults,
    unseen: BTreeMap<String, u32>,
    unread: BTreeMap<String, u32>,
    missing: BTreeMap<String, u32>,
    ended: BTreeMap<String, Archived>,
}

type Archived = bool;

impl Shadows {
    pub fn made(&self) -> BTreeSet<String> {
        self.kept
            .iter()
            .filter(|(_, kept)| kept.asked())
            .map(|(name, _)| name.clone())
            .collect()
    }

    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub fn making(&mut self, project: foundry_proto::ids::ProjectId, run: &RunId, k: u32) {
        let start = CouncilReviewStart {
            project,
            repo: run.repo().to_owned(),
            pull_request: 1,
            run: worker_run(run, k),
            review: u64::from(k),
            base: String::new(),
            head: String::new(),
            issue_body: String::new(),
            title: String::new(),
            pull_request_body: String::new(),
            findings: Vec::new(),
            closed: Vec::new(),
            next_free: 1,
            seats: Vec::new(),
        };
        let kept = Kept {
            run: run.clone(),
            start,
            created: true,
            machine: None,
            sent: None,
            refused: None,
        };
        self.kept.insert(gate::shadow_name(run, k), kept);
    }
}

#[derive(Clone, Debug)]
struct Kept {
    run: RunId,
    start: CouncilReviewStart,
    created: bool,
    machine: Option<MachineId>,
    sent: Option<Sent>,
    refused: Option<Refused>,
}

impl Kept {
    fn asked(&self) -> bool {
        self.created || self.refused.is_none()
    }
}

#[derive(Clone, Copy, Debug)]
struct Sent {
    workspace: WorkspaceId,
    at: Duration,
}

struct Shadow {
    name: String,
    run: RunId,
    k: u32,
    head: String,
    workspace: Option<WorkspaceId>,
    machine: Option<MachineId>,
}

struct Put {
    workspace: String,
    base: String,
    given: Vec<String>,
    machine: Option<MachineId>,
    started: bool,
}

struct Given {
    base: String,
    open: Vec<String>,
    closed: Vec<String>,
}

struct Driver<'a, 'b> {
    ctx: &'a RunContext<'b>,
    shared: &'a SharedSettings,
    room: &'a dyn GateRoom,
    me: MachineId,
}

pub fn drive(
    ctx: &RunContext<'_>,
    shared: &SharedSettings,
    room: &dyn GateRoom,
    me: MachineId,
) -> Result<(), RunError> {
    let driver = Driver {
        ctx,
        shared,
        room,
        me,
    };
    let live = driver.live();
    for shadow in &live {
        driver.settled(&shadow.name, driver.step(shadow))?;
    }
    let unfinished: Vec<RunId> = ctx
        .ledger
        .runs(ctx.repo())?
        .into_iter()
        .map(|info| info.id)
        .collect();
    for shadow in driver.hidden(&live, &unfinished) {
        driver.settled(&shadow.name, driver.unshown(&shadow))?;
    }
    driver.forget_ended(&live, &unfinished);
    if ctx.config.review == Review::Shadow {
        for run in &unfinished {
            driver.settled(&run.to_string(), driver.start_for(run, &live))?;
        }
    }
    Ok(())
}

fn worker_run(run: &RunId, k: u32) -> String {
    format!("{}-{}-s{k}", run.issue(), run.attempt())
}

fn named(repo: &str, name: &str) -> Option<(RunId, u32)> {
    let (build, k) = name.rsplit_once("-s")?;
    let run = run_of_build_name(repo, build)?;
    let k = k.parse().ok()?;
    (gate::shadow_name(&run, k) == name).then_some((run, k))
}

fn recorded(events: &[RunEvent]) -> Vec<(u32, String)> {
    events
        .iter()
        .filter_map(|event| match Step::parse(&step_text(event)?) {
            Step::CouncilShadow { k, head, .. } => Some((k, head)),
            _ => None,
        })
        .collect()
}

fn put(events: &[RunEvent], k: u32) -> Option<Put> {
    let mut last = None;
    for step in events.iter().filter_map(step_text) {
        match Step::parse(&step) {
            Step::CouncilShadowAsked {
                k: of,
                workspace,
                base,
                given,
                machine,
            } if of == k => {
                last = Some(Put {
                    workspace,
                    base,
                    given,
                    machine,
                    started: false,
                });
            }
            Step::CouncilShadowStarted { k: of } if of == k => {
                if let Some(put) = &mut last {
                    put.started = true;
                }
            }
            _ => {}
        }
    }
    last
}

fn open_in(start: &CouncilReviewStart) -> Vec<String> {
    start
        .findings
        .iter()
        .filter(|held| held.state == CouncilFindingState::Open)
        .map(|held| held.id.clone())
        .collect()
}

fn saved(events: &[RunEvent], which: impl Fn(u32) -> bool) -> bool {
    events.iter().filter_map(step_text).any(|text| {
        matches!(
            Step::parse(&text),
            Step::CouncilSaved { kind: CouncilKind::Shadow, review, .. } if which(review)
        )
    })
}

fn closed_after(events: &[RunEvent], k: u32) -> Vec<String> {
    events
        .iter()
        .filter_map(step_text)
        .filter_map(|text| match Step::parse(&text) {
            Step::CouncilSaved {
                kind: CouncilKind::Shadow,
                review,
                closed,
                ..
            } if review > k => Some(closed),
            _ => None,
        })
        .flatten()
        .collect()
}

fn within(
    mut steps: Vec<Step>,
    given: &Given,
    newer: Option<&[String]>,
    record: &council::Record,
) -> Vec<Step> {
    for step in &mut steps {
        if let Step::CouncilSaved { open, closed, .. } = step {
            closed.retain(|id| newer.is_none() && given.open.contains(id));
            if let Some(closed_since) = newer {
                open.retain(|id| {
                    !(given.open.contains(id) || closed_since.contains(id))
                        || record
                            .get(id)
                            .is_none_or(|held| held.state != council::State::Closed)
                });
            }
        }
    }
    steps
}

fn pull_request_of(seen: &Seen) -> Option<u64> {
    seen.last_pr.as_ref().map(|last| last.pr)
}

impl Driver<'_, '_> {
    fn live(&self) -> Vec<Shadow> {
        self.ctx
            .view
            .live_workspaces(self.ctx.project.id)
            .into_iter()
            .filter_map(|record| {
                let (run, k) = named(self.ctx.repo(), &record.body.name)?;
                Some(Shadow {
                    name: record.body.name.clone(),
                    run,
                    k,
                    head: record.body.base.clone(),
                    workspace: Some(record.body.id),
                    machine: Some(record.owner),
                })
            })
            .collect()
    }

    fn settled(&self, about: &str, done: Result<(), RunError>) -> Result<(), RunError> {
        Faults::settle(
            self.ctx,
            |reads| &mut reads.shadows.faults,
            about,
            done,
            |error| {
                tracing::warn!(
                    project = %self.ctx.project.id,
                    shadow = about,
                    "factory: a shadow review waits for a later pass: {error}"
                );
            },
        )
    }

    fn forget_ended(&self, live: &[Shadow], unfinished: &[RunId]) {
        let shown: BTreeSet<&str> = live.iter().map(|shadow| shadow.name.as_str()).collect();
        let shadows = &mut self.ctx.reads().shadows;
        shadows.kept.retain(|name, kept| {
            kept.asked() || shown.contains(name.as_str()) || unfinished.contains(&kept.run)
        });
        let kept = &shadows.kept;
        shadows.faults.keep(|about| {
            shown.contains(about)
                || kept.contains_key(about)
                || unfinished.iter().any(|run| run.to_string() == about)
        });
        shadows.missing.retain(|name, _| {
            !shown.contains(name.as_str())
                && (kept.contains_key(name)
                    || named(self.ctx.repo(), name)
                        .is_some_and(|(run, _)| unfinished.contains(&run)))
        });
        shadows
            .ended
            .retain(|name, archived| !*archived || shown.contains(name.as_str()));
        shadows
            .unseen
            .retain(|name, _| shown.contains(name.as_str()));
        shadows
            .unread
            .retain(|name, _| shown.contains(name.as_str()));
    }

    fn hidden(&self, live: &[Shadow], unfinished: &[RunId]) -> Vec<Shadow> {
        let asked_again =
            |run: &RunId| self.ctx.config.review == Review::Shadow && unfinished.contains(run);
        self.ctx
            .reads()
            .shadows
            .kept
            .iter()
            .filter(|(name, kept)| {
                (kept.created || kept.asked() && !asked_again(&kept.run))
                    && !live.iter().any(|shadow| shadow.name == **name)
            })
            .filter_map(|(name, kept)| {
                let (run, k) = named(self.ctx.repo(), name)?;
                Some(Shadow {
                    name: name.clone(),
                    run,
                    k,
                    head: kept.start.head.clone(),
                    workspace: None,
                    machine: kept.machine,
                })
            })
            .collect()
    }

    fn away(&self, machine: MachineId) -> bool {
        !self.ctx.view.online(Target::Machine(machine)) && self.shared.machine(machine).is_some()
    }

    fn unshown(&self, shadow: &Shadow) -> Result<(), RunError> {
        let gone = self.machine_gone(shadow);
        if gone.is_none() {
            if shadow.machine.is_some_and(|machine| self.away(machine)) {
                return Ok(());
            }
            let mut reads = self.ctx.reads();
            let missing = reads
                .shadows
                .missing
                .entry(shadow.name.clone())
                .or_default();
            *missing += 1;
            if *missing < UNSEEN_PASSES {
                return Ok(());
            }
        }
        let events = self.ctx.ledger.read(&shadow.run)?;
        if recorded(&events).iter().any(|(k, _)| *k == shadow.k) {
            return self.archive(shadow);
        }
        let refused = self.kept(&shadow.name).and_then(|kept| kept.refused);
        let seen = read_progress(&events);
        match refused {
            Some(refused) => self.incomplete(shadow, &seen, &refused),
            None => self.incomplete_as_said(shadow, &seen, gone.as_deref().unwrap_or(NOT_SHOWN)),
        }
    }

    fn kept(&self, name: &str) -> Option<Kept> {
        self.ctx.reads().shadows.kept.get(name).cloned()
    }

    fn keep(&self, name: &str, kept: Kept) {
        self.ctx.reads().shadows.kept.insert(name.to_owned(), kept);
    }

    fn step(&self, shadow: &Shadow) -> Result<(), RunError> {
        let Some(workspace) = shadow.workspace else {
            return Ok(());
        };
        if self.ctx.reads().shadows.ended.contains_key(&shadow.name) {
            return self.archive(shadow);
        }
        let events = self.ctx.ledger.read(&shadow.run)?;
        if recorded(&events).iter().any(|(k, _)| *k == shadow.k) {
            return self.archive(shadow);
        }
        let kept = self.kept(&shadow.name);
        let put = put(&events, shadow.k);
        let placed_in = kept
            .as_ref()
            .and_then(|kept| kept.sent)
            .map(|sent| sent.workspace.to_string())
            .or_else(|| put.as_ref().map(|put| put.workspace.clone()));
        if placed_in.is_some_and(|placed| placed != workspace.to_string()) {
            return self.ctx.archive(workspace);
        }
        let could_not = |why: &Refused| self.incomplete(shadow, &read_progress(&events), why);
        let as_said = |why: &str| self.incomplete_as_said(shadow, &read_progress(&events), why);
        if let Some(reason) = kept.as_ref().and_then(|kept| kept.refused.as_ref()) {
            return could_not(reason);
        }
        if let Some(reason) = self.machine_gone(shadow) {
            return as_said(&reason);
        }
        if let Some(kept) = kept.as_ref().filter(|kept| kept.sent.is_none()) {
            return self.send(shadow, workspace, kept.clone());
        }
        let run = worker_run(&shadow.run, shadow.k);
        let read = self
            .ctx
            .worker()?
            .council_state(workspace, &run, &shadow.head);
        if matches!(&read, Ok(state) if !matches!(state, CouncilReviewRead::Unknown)) {
            self.ctx.reads().shadows.unseen.remove(&shadow.name);
        }
        match read {
            Ok(CouncilReviewRead::Running) | Err(WorkerError::Unreachable(_)) => Ok(()),
            Ok(CouncilReviewRead::Waits { .. }) => self.ask_again(shadow, workspace, &events, kept),
            Ok(CouncilReviewRead::Lost)
                if kept.is_none() && !put.is_some_and(|put| put.started) =>
            {
                self.send(shadow, workspace, self.fresh(shadow, &events)?)
            }
            Ok(CouncilReviewRead::Lost) => as_said(COUNCIL_LOST),
            Ok(CouncilReviewRead::CouldNotRun { reason, quoted, .. }) => {
                could_not(&Refused::by_the_worker(reason, quoted))
            }
            Ok(CouncilReviewRead::Done(done)) => {
                self.complete(shadow, &events, kept.as_ref(), done)
            }
            Ok(CouncilReviewRead::Unknown) if self.reads_left(shadow) => Ok(()),
            Ok(CouncilReviewRead::Unknown) => {
                as_said("the council review's state is one this build does not know")
            }
            Err(error) if self.reads_left(shadow) => Err(error.into()),
            Err(error) => {
                let whole = error.to_string();
                let said = error.into_reason();
                let kind = whole.strip_suffix(&said).unwrap_or_default();
                could_not(&Refused::after(&format!("{STATE_NOT_READ}{kind}"), said))
            }
        }
    }

    fn machine_gone(&self, shadow: &Shadow) -> Option<String> {
        self.ctx.machine_gone(
            Target::Machine(shadow.machine?),
            "the shadow review's machine",
        )
    }

    fn reads_left(&self, shadow: &Shadow) -> bool {
        let mut reads = self.ctx.reads();
        let unseen = reads.shadows.unseen.entry(shadow.name.clone()).or_default();
        *unseen += 1;
        *unseen < UNSEEN_PASSES
    }

    fn evidence_left(&self, shadow: &Shadow) -> bool {
        let mut reads = self.ctx.reads();
        let unread = reads.shadows.unread.entry(shadow.name.clone()).or_default();
        *unread += 1;
        *unread < UNSEEN_PASSES
    }

    fn fresh(&self, shadow: &Shadow, events: &[RunEvent]) -> Result<Kept, RunError> {
        let seen = read_progress(events);
        let pr = self.pull_request(&seen)?;
        Ok(Kept {
            run: shadow.run.clone(),
            start: self.start(
                shadow,
                pr,
                &seen,
                put(events, shadow.k).map(|put| put.base),
                seats_started(events, shadow.k),
            )?,
            created: true,
            machine: shadow.machine,
            sent: None,
            refused: None,
        })
    }

    fn ask_again(
        &self,
        shadow: &Shadow,
        workspace: WorkspaceId,
        events: &[RunEvent],
        kept: Option<Kept>,
    ) -> Result<(), RunError> {
        let kept = match kept {
            Some(kept) => {
                let now = self.ctx.clock.now();
                if kept
                    .sent
                    .is_some_and(|sent| now.saturating_sub(sent.at) < COUNCIL_START_EVERY)
                {
                    return Ok(());
                }
                kept
            }
            None => self.fresh(shadow, events)?,
        };
        self.send(shadow, workspace, kept)
    }

    fn send(
        &self,
        shadow: &Shadow,
        workspace: WorkspaceId,
        mut kept: Kept,
    ) -> Result<(), RunError> {
        kept.created = true;
        kept.machine = shadow.machine.or(kept.machine);
        self.keep(&shadow.name, kept.clone());
        if let Some(reason) = kept.machine.and_then(|machine| {
            self.ctx
                .seats_missing_on(self.shared, &kept.start.seats, machine)
        }) {
            let events = self.ctx.ledger.read(&shadow.run)?;
            return self.could_not_run(shadow, &read_progress(&events), MACHINE_NOT_READY, &reason);
        }
        let given = open_in(&kept.start);
        let last =
            put(&self.ctx.ledger.read(&shadow.run)?, shadow.k).filter(|put| put.given == given);
        if last.is_none() {
            let asked = Step::CouncilShadowAsked {
                k: shadow.k,
                workspace: workspace.to_string(),
                base: kept.start.base.clone(),
                given,
                machine: kept.machine,
            };
            self.write(&shadow.run, &asked)?;
        }
        let sent = self.ctx.worker()?.start_council(
            workspace,
            self.ctx.council_start_for(kept.machine, kept.start.clone()),
        );
        match sent {
            Ok(()) => {
                kept.sent = Some(Sent {
                    workspace,
                    at: self.ctx.clock.now(),
                });
                self.keep(&shadow.name, kept);
                if !last.is_some_and(|put| put.started) {
                    self.write(&shadow.run, &Step::CouncilShadowStarted { k: shadow.k })?;
                }
                return Ok(());
            }
            Err(WorkerError::Unreachable(_) | WorkerError::NotRouted(_)) => kept.sent = None,
            Err(error) => kept.refused = Some(self.refused(COUNCIL_NOT_STARTED, error)),
        }
        self.keep(&shadow.name, kept);
        Ok(())
    }

    fn start_for(&self, run: &RunId, live: &[Shadow]) -> Result<(), RunError> {
        let events = self.ctx.ledger.read(run)?;
        let seen = read_progress(&events);
        let Some(pr) = pull_request_of(&seen).filter(|_| !seen.finished) else {
            return Ok(());
        };
        let config = with_its_reviewer(self.ctx, run, &events, self.ctx.config.clone())?;
        if config.review != Review::Shadow {
            return Ok(());
        }
        let mut taken = recorded(&events);
        taken.extend(
            live.iter()
                .filter(|shadow| shadow.run == *run)
                .map(|shadow| (shadow.k, shadow.head.clone())),
        );
        let requests = reviewed_by_review_gate(&events);
        let newest = requests.last().map(|asked| asked.k);
        for asked in requests {
            let put = put(&events, asked.k);
            let shadow = Shadow {
                name: gate::shadow_name(run, asked.k),
                run: run.clone(),
                k: asked.k,
                head: asked.head,
                workspace: None,
                machine: put.as_ref().and_then(|put| put.machine),
            };
            if taken
                .iter()
                .any(|(k, head)| *k == shadow.k || head.eq_ignore_ascii_case(&shadow.head))
            {
                continue;
            }
            let kept = self.kept(&shadow.name);
            let asked = put.is_some();
            if kept.is_none() && !asked && !self.chosen(&shadow, &events, newest, pr)? {
                continue;
            }
            taken.push((shadow.k, shadow.head.clone()));
            if kept.as_ref().is_some_and(|kept| kept.created) {
                continue;
            }
            if asked {
                self.unshown(&shadow)?;
                continue;
            }
            if let Some(reason) = kept.and_then(|kept| kept.refused) {
                self.incomplete(&shadow, &seen, &reason)?;
                continue;
            }
            self.launch(&shadow, pr, &seen)?;
        }
        Ok(())
    }

    fn chosen(
        &self,
        shadow: &Shadow,
        events: &[RunEvent],
        newest: Option<u32>,
        pr: u64,
    ) -> Result<bool, RunError> {
        let step = Step::CouncilShadowChosen { k: shadow.k };
        if events
            .iter()
            .filter_map(step_text)
            .any(|text| Step::parse(&text) == step)
        {
            return Ok(true);
        }
        if newest != Some(shadow.k) {
            return Ok(false);
        }
        let pull = self.ctx.tracker()?.pull_request(self.ctx.repo(), pr)?;
        let current =
            pull.is_some_and(|pull| pull.open && pull.head_sha.eq_ignore_ascii_case(&shadow.head));
        Ok(current && self.write(&shadow.run, &step)?)
    }

    fn launch(&self, shadow: &Shadow, pr: u64, seen: &Seen) -> Result<(), RunError> {
        let ctx = self.ctx;
        let poster = self.poster()?;
        let events = ctx.ledger.read(&shadow.run)?;
        let recorded = seats_started(&events, shadow.k);
        let seats = recorded
            .clone()
            .unwrap_or_else(|| ctx.council_seats(self.shared));
        let missing = match recorded.is_some() {
            true => ctx.recorded_seats_not_ready(self.shared, &seats),
            false => ctx.seats_not_ready(self.shared, &seats),
        };
        if let Some(missing) = missing {
            let reason = format!("no machine can run the council's seats: {missing}");
            return self.could_not_run(shadow, seen, NO_MACHINE_READY, &reason);
        }
        let wanted = placing::For::project(&ctx.project.fleet_login, self.shared, ctx.project.id)
            .ready_for(self.shared, ready::wanted(&seats));
        let wanted = match recorded.is_some() {
            true => wanted.with_every_seat(),
            false => wanted,
        };
        let Ok(machine) = self.room.place(
            ctx.view,
            self.shared,
            wanted,
            placing::Need::Shadow,
            &shadow.run,
            &shadow.name,
        ) else {
            return Ok(());
        };
        let pull = ctx.tracker()?.pull_request(ctx.repo(), pr)?;
        if !pull.is_some_and(|pull| pull.open) {
            return Ok(());
        }
        let marker = council::shadow_marker(&shadow.run, shadow.k, &shadow.head);
        if let Some(comment) = poster.marked(ctx.repo(), pr, &marker)? {
            self.record(shadow, seen, Vec::new(), false, comment)?;
            return self.archive(shadow);
        }
        let (picked, missing) = if recorded.is_some() {
            (seats, Vec::new())
        } else {
            let split = ctx.seats_split(self.shared, &seats, machine);
            (split.pick(&seats), ctx.missing_hidden(split.absent))
        };
        let mut kept = Kept {
            run: shadow.run.clone(),
            start: self.start(shadow, pr, seen, None, Some(picked))?,
            created: false,
            machine: Some(machine),
            sent: None,
            refused: None,
        };
        if recorded.is_none() {
            let unsaid = seats_missing(&events, shadow.k) != missing;
            let absent = Step::CouncilMissing {
                kind: CouncilKind::Shadow,
                k: shadow.k,
                missing,
            };
            let ran = Step::CouncilSeats {
                kind: CouncilKind::Shadow,
                k: shadow.k,
                seats: kept.start.seats.clone(),
            };
            if unsaid && !self.write(&shadow.run, &absent)? {
                return Ok(());
            }
            if !self.write(&shadow.run, &ran)? {
                return Ok(());
            }
        }
        self.keep(&shadow.name, kept.clone());
        let target = Target::Machine(machine);
        let request = ctx.project.read_only_workspace(
            ctx.view,
            target,
            shadow.name.clone(),
            &shadow.head,
            shadow.run.to_string(),
        );
        match ctx.create(target, request) {
            Ok(workspace) => self.send(shadow, workspace, kept)?,
            Err(RunError::Worker(WorkerError::Unreachable(_))) => {}
            Err(RunError::Worker(error)) => {
                let reason = self.refused(WORKSPACE_NOT_MADE, error);
                kept.refused = Some(reason.clone());
                self.keep(&shadow.name, kept);
                self.incomplete(shadow, seen, &reason)?;
            }
            Err(error) => return Err(error),
        }
        Ok(())
    }

    fn start(
        &self,
        shadow: &Shadow,
        pr: u64,
        seen: &Seen,
        base: Option<String>,
        recorded: Option<Vec<CouncilSeatStart>>,
    ) -> Result<CouncilReviewStart, RunError> {
        let record = self
            .ctx
            .council_record(shadow.run.issue(), pr, CouncilKind::Shadow)?;
        let of = CouncilOf {
            run: worker_run(&shadow.run, shadow.k),
            review: u64::from(shadow.k),
            issue: shadow.run.issue(),
            pr,
            base: base.map_or_else(|| self.tip(seen), Ok)?,
            head: shadow.head.clone(),
            next_free: self.next_free(shadow, &record)?,
            seats: recorded.unwrap_or_else(|| self.ctx.council_seats(self.shared)),
        };
        self.ctx.council_start(of, &record)
    }

    fn next_free(&self, shadow: &Shadow, record: &council::Record) -> Result<u64, RunError> {
        let beside = |name: &str, run: &RunId| *run == shadow.run && name != shadow.name;
        let shown = self
            .live()
            .iter()
            .any(|other| beside(&other.name, &other.run));
        let asked = self
            .ctx
            .reads()
            .shadows
            .kept
            .iter()
            .any(|(name, kept)| beside(name, &kept.run));
        let first = record.next_free();
        if !shown && !asked {
            return Ok(first);
        }
        let events = self.ctx.ledger.read(&shadow.run)?;
        Ok((1..shadow.k)
            .map(|k| ids_kept(self.seats_of(shadow, &events, k)))
            .fold(first, u64::saturating_add))
    }

    fn seats_of(&self, shadow: &Shadow, events: &[RunEvent], k: u32) -> usize {
        if let Some(seats) = seats_started(events, k) {
            return seats.len();
        }
        let reads = self.ctx.reads();
        reads
            .shadows
            .kept
            .get(&gate::shadow_name(&shadow.run, k))
            .map_or(0, |kept| kept.start.seats.len())
            .max(SEATS_OF_AN_OLD_RECORD)
    }

    fn tip(&self, seen: &Seen) -> Result<String, RunError> {
        Ok(self
            .ctx
            .tracker()?
            .branch_tip(self.ctx.repo(), self.base(seen))?
            .to_lowercase())
    }

    fn base<'s>(&'s self, seen: &'s Seen) -> &'s str {
        seen.base.as_deref().unwrap_or(&self.ctx.config.base)
    }

    fn pull_request(&self, seen: &Seen) -> Result<u64, RunError> {
        pull_request_of(seen)
            .ok_or_else(|| RunError::Invalid("the run's pull request is not on record".into()))
    }

    fn poster(&self) -> Result<std::sync::Arc<dyn CouncilPoster>, RunError> {
        self.ctx.council_poster()?.map_err(RunError::Invalid)
    }

    fn posted(
        &self,
        shadow: &Shadow,
        pr: u64,
        text: impl FnOnce(&dyn Fn(&str) -> String) -> Result<String, RunError>,
    ) -> Result<u64, RunError> {
        let poster = self.poster()?;
        let marker = council::shadow_marker(&shadow.run, shadow.k, &shadow.head);
        if let Some(comment) = poster.marked(self.ctx.repo(), pr, &marker)? {
            return Ok(comment);
        }
        let unread = Cell::new(None);
        let text = text(&|text| {
            self.ctx.hidden(text, COMMENT).unwrap_or_else(|error| {
                unread.set(Some(error));
                String::new()
            })
        })?;
        if let Some(error) = unread.take() {
            return Err(error);
        }
        Ok(poster.post(self.ctx.repo(), pr, &text, &marker)?)
    }

    fn refused(&self, before: &str, error: WorkerError) -> Refused {
        Refused::after(before, self.ctx.hide(&error.into_reason()))
    }

    fn incomplete(&self, shadow: &Shadow, seen: &Seen, refused: &Refused) -> Result<(), RunError> {
        let public = if self.names_an_account(shadow, &refused.quoted)? {
            ACCOUNT_NOT_USED
        } else if self.names_a_machine(&refused.quoted) {
            MACHINE_COULD_NOT
        } else {
            &refused.whole
        };
        self.could_not_run(shadow, seen, public, &refused.whole)
    }

    fn incomplete_as_said(
        &self,
        shadow: &Shadow,
        seen: &Seen,
        reason: &str,
    ) -> Result<(), RunError> {
        self.could_not_run(shadow, seen, reason, reason)
    }

    fn names_a_machine(&self, reason: &str) -> bool {
        let reason = reason.to_lowercase();
        self.shared
            .machines
            .iter()
            .any(|machine| has_word(&reason, &machine.name.to_lowercase(), char::is_alphanumeric))
    }

    fn names_an_account(&self, shadow: &Shadow, reason: &str) -> Result<bool, RunError> {
        let reason = reason.to_lowercase();
        let seats = seats_started(&self.ctx.ledger.read(&shadow.run)?, shadow.k);
        let of_seats = seats
            .into_iter()
            .flatten()
            .filter_map(|seat| seat.account)
            .map(|account| account.email().to_lowercase());
        let of_fleet = self
            .ctx
            .view
            .accounts()
            .iter()
            .map(|account| account.email.to_lowercase());
        Ok(of_seats
            .chain(of_fleet)
            .any(|email| has_word(&reason, &email, char::is_alphanumeric)))
    }

    fn could_not_run(
        &self,
        shadow: &Shadow,
        seen: &Seen,
        public: &str,
        full: &str,
    ) -> Result<(), RunError> {
        let comment = self.posted(shadow, self.pull_request(seen)?, |hide| {
            Ok(council::shadow_incomplete_text(public, hide))
        })?;
        let why = (public != full).then(|| self.ctx.hide(full));
        if let Some(why) = &why {
            tracing::warn!(
                run = %shadow.run,
                review = shadow.k,
                "factory: a shadow review could not run: {why}"
            );
        }
        let kept = why.map(|why| Step::CouncilShadowWhy { k: shadow.k, why });
        self.record(shadow, seen, kept.into_iter().collect(), false, comment)?;
        self.archive(shadow)
    }

    fn given(
        &self,
        shadow: &Shadow,
        events: &[RunEvent],
        kept: Option<&Kept>,
        pr: u64,
    ) -> Result<Option<Given>, RunError> {
        if let Some(kept) = kept {
            return Ok(Some(Given {
                base: kept.start.base.clone(),
                open: open_in(&kept.start),
                closed: kept.start.closed.clone(),
            }));
        }
        let Some(put) = put(events, shadow.k) else {
            return Ok(None);
        };
        let history = self
            .ctx
            .ledger
            .council_history(self.ctx.repo(), shadow.run.issue())?;
        Ok(Some(Given {
            base: put.base,
            open: put.given,
            closed: council::closed_when_shadow_asked(&history, &shadow.run, pr, shadow.k),
        }))
    }

    fn complete(
        &self,
        shadow: &Shadow,
        events: &[RunEvent],
        kept: Option<&Kept>,
        done: CouncilDone,
    ) -> Result<(), RunError> {
        let ctx = self.ctx;
        let seen = read_progress(events);
        let Some(said) = ctx.council_said(done.seats)? else {
            return self.incomplete_as_said(shadow, &seen, SEAT_SILENT);
        };
        let started = seats_started(events, shadow.k);
        let missing = seats_missing(events, shadow.k);
        if !council::all_answered(started.as_deref(), &said.seats) {
            return self.incomplete_as_said(shadow, &seen, SEAT_SILENT);
        }
        let pr = self.pull_request(&seen)?;
        let tip = if merging::queued(self.shared, ctx.project.id) {
            None
        } else {
            Some(self.tip(&seen)?)
        };
        let record = ctx.council_record(shadow.run.issue(), pr, CouncilKind::Shadow)?;
        let given = self.given(shadow, events, kept, pr)?;
        let steps = council::complete(
            &record,
            &council::Completed {
                review: shadow.k,
                head: shadow.head.clone(),
                base: given
                    .as_ref()
                    .map_or_else(String::new, |given| given.base.clone()),
                given_closed: given
                    .as_ref()
                    .map_or_else(|| record.closed(), |given| given.closed.clone()),
                next_free: done.next_free,
                passed_in_turn_one: done.clean_pass,
                turn_one: said.turn_one,
                seats: said.verdicts,
            },
        );
        let after = record.after(&steps);
        let comment = self.posted(shadow, pr, |hide| {
            let diff_facts = done
                .diff_facts
                .and_then(|facts| foundry_proto::hex::decode(&facts));
            let held: Vec<&council::Held> = steps
                .iter()
                .filter_map(|step| match step {
                    Step::CouncilSaved { open, .. } => Some(open),
                    _ => None,
                })
                .flatten()
                .filter_map(|id| after.get(id))
                .collect();
            let started = started.as_deref().unwrap_or_default();
            let missing = missing.as_slice();
            let Some(tip) = &tip else {
                return Ok(council::shadow_text_while_queued(
                    diff_facts.as_deref(),
                    &said.seats,
                    started,
                    missing,
                    &held,
                    hide,
                ));
            };
            let pull = ctx.tracker()?.pull_request(ctx.repo(), pr)?;
            let facts = MergeFacts {
                clean_pass: Some(done.clean_pass),
                seats: verdicts_given(&said.seats),
                every_seat_ran: missing.is_empty(),
                diff_facts,
                settled_by_person_or_ruling: Some(settled(&after, events)),
                base_is_tip: given.as_ref().map(|given| given.base == *tip),
                ..self.as_it_stands(shadow, events, &seen, pr, pull.as_ref())?
            };
            Ok(council::shadow_text(
                &facts,
                &said.seats,
                started,
                missing,
                &held,
                hide,
            ))
        })?;
        let written = match given {
            Some(given) if !saved(events, |review| review == shadow.k) => {
                let newer = saved(events, |review| review > shadow.k)
                    .then(|| closed_after(events, shadow.k));
                within(steps, &given, newer.as_deref(), &record)
            }
            _ => Vec::new(),
        };
        self.record(shadow, &seen, written, true, comment)?;
        self.archive(shadow)
    }

    fn as_it_stands(
        &self,
        shadow: &Shadow,
        events: &[RunEvent],
        seen: &Seen,
        pr: u64,
        pull: Option<&PullRequest>,
    ) -> Result<MergeFacts, RunError> {
        let ctx = self.ctx;
        let asked = reviewed_by_review_gate(events)
            .into_iter()
            .find(|asked| asked.k == shadow.k);
        let in_ci = asked.as_ref().is_some_and(|asked| asked.in_ci);
        let tracker = ctx.tracker()?;
        let default = tracker.default_branch(ctx.repo());
        let proof = merging::evidence(
            tracker,
            ctx.repo(),
            pr,
            &shadow.head,
            default.as_deref().ok(),
            &ctx.config.required_checks,
            true,
        );
        let review = tracker.review_state(ctx.repo(), pr, &ctx.project.identity().bots);
        let (review, unread) = match review {
            Ok(review) => (Some(review), None),
            Err(error) => (None, Some(error)),
        };
        if let Some(error) = default.err().or(proof.fault).or(unread)
            && self.evidence_left(shadow)
        {
            return Err(RunError::Tracker(error));
        }
        let base = self.base(seen);
        Ok(MergeFacts {
            clean_pass: None,
            seats: None,
            every_seat_ran: true,
            ci_attempt: Some(in_ci),
            built_on_vims: Some(
                Target::claimed_host(seen.machine.as_deref()) == Some(HostKind::Vims),
            ),
            checks: proof.checks.filter(|_| in_ci),
            settled_by_person_or_ruling: None,
            diff_facts: None,
            protected: ctx.config.merge.protected.clone(),
            max_lines: ctx.config.merge.max_lines,
            own: Some(binding::check(pull, pr, base, seen).is_none()),
            open: pull.map(|pull| pull.open || pull.merged),
            draft: pull.map(|pull| pull.is_draft),
            same_repo: pull.map(|pull| !pull.cross_repository),
            targets_default: pull.map(|pull| pull.base_ref == base),
            base_is_tip: None,
            rules_require_checks_and_up_to_date: proof.rules_require,
            rulesets: proof.rulesets,
            mergeable: pull.map(|pull| merging::mergeable(pull.mergeable, 0)),
            unresolved_threads: review.as_ref().map(|review| review.unresolved_threads()),
            changes_requested: review.as_ref().map(|review| review.changes_requested()),
            factory_paused: Some(ctx.settings.fleet.paused),
            factory_switch_on: Some(merging::switch_on(self.shared, ctx.project.id)),
            coordinator_paused: Some(placing::paused(self.shared).contains(&self.me)),
            needs_person: asked.and_then(|asked| asked.needs_person),
            head_moved: false,
        })
    }

    fn record(
        &self,
        shadow: &Shadow,
        seen: &Seen,
        steps: Vec<Step>,
        complete: bool,
        comment: u64,
    ) -> Result<(), RunError> {
        if seen.finished {
            self.ended(shadow);
            return Ok(());
        }
        let last = Step::CouncilShadow {
            k: shadow.k,
            head: shadow.head.clone(),
            complete,
            comment,
        };
        for step in steps.into_iter().chain([last]) {
            if !self.write(&shadow.run, &step)? {
                self.ended(shadow);
                return Ok(());
            }
        }
        Ok(())
    }

    fn ended(&self, shadow: &Shadow) {
        self.ctx
            .reads()
            .shadows
            .ended
            .insert(shadow.name.clone(), false);
    }

    fn write(&self, run: &RunId, step: &Step) -> Result<bool, RunError> {
        let label = match step {
            Step::CouncilFinding { .. } => "council-finding",
            Step::CouncilSaved { .. } => "council-saved",
            Step::CouncilSeats { .. } => "council-seats",
            Step::CouncilMissing { .. } => "council-missing",
            Step::CouncilShadowChosen { .. } => "council-shadow-chosen",
            Step::CouncilShadowAsked { .. } => "council-shadow-asked",
            Step::CouncilShadowStarted { .. } => "council-shadow-started",
            Step::CouncilShadowWhy { .. } => "council-shadow-why",
            _ => "council-shadow",
        };
        match self
            .ctx
            .write_step(run, step, &Cause::new(CauseStep::Gate, label))
        {
            Err(RunError::Ledger(LedgerError::AlreadyFinished { .. })) => Ok(false),
            written => written.map(|_| true),
        }
    }

    fn archive(&self, shadow: &Shadow) -> Result<(), RunError> {
        if let Some(workspace) = shadow.workspace {
            if self.machine_gone(shadow).is_some() {
                return Ok(());
            }
            self.ctx.archive(workspace)?;
        }
        let shadows = &mut self.ctx.reads().shadows;
        shadows.kept.remove(&shadow.name);
        shadows.unseen.remove(&shadow.name);
        shadows.unread.remove(&shadow.name);
        shadows.missing.remove(&shadow.name);
        if let Some(archived) = shadows.ended.get_mut(&shadow.name) {
            *archived = shadow.workspace.is_some();
        }
        Ok(())
    }
}

fn ids_kept(seats: usize) -> u64 {
    let ids = council::FINDING_LIMIT
        .saturating_mul(TURNS)
        .saturating_mul(seats);
    u64::try_from(ids).unwrap_or(u64::MAX)
}

fn seats_started(events: &[RunEvent], review: u32) -> Option<Vec<CouncilSeatStart>> {
    events
        .iter()
        .filter_map(step_text)
        .find_map(|text| match Step::parse(&text) {
            Step::CouncilSeats {
                kind: CouncilKind::Shadow,
                k,
                seats,
            } if k == review => Some(seats),
            _ => None,
        })
}

fn seats_missing(events: &[RunEvent], review: u32) -> Vec<CouncilAbsent> {
    events
        .iter()
        .rev()
        .filter_map(step_text)
        .find_map(|text| match Step::parse(&text) {
            Step::CouncilMissing {
                kind: CouncilKind::Shadow,
                k,
                missing,
            } if k == review => Some(missing),
            _ => None,
        })
        .unwrap_or_default()
}

pub(super) fn verdicts_given(seats: &[CouncilSeatEnd]) -> Option<Vec<SeatVerdict>> {
    seats
        .iter()
        .map(|seat| {
            Some(SeatVerdict {
                lens: seat.lens,
                win: seat.win?,
                risk: seat.risk?,
            })
        })
        .collect()
}

fn settled(shadow: &council::Record, events: &[RunEvent]) -> bool {
    let in_shadow = (1..shadow.next_free())
        .filter_map(|n| shadow.get(&format!("c{n}")))
        .any(|held| held.state == council::State::Settled);
    in_shadow
        || events.iter().any(
            |event| match step_text(event).map(|text| Step::parse(&text)) {
                Some(Step::RulingSaved { .. }) => true,
                Some(Step::CouncilSaved { settled, .. }) => !settled.is_empty(),
                _ => false,
            },
        )
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod a_shadow_name_read_back {
    use foundry_proto::factory::IssueKey;

    use super::*;

    const REPO: &str = "acme/widgets";

    #[test]
    fn of_either_key_it_is_its_run_and_its_number() {
        for key in ["123", "ISS-123"] {
            let run = RunId::new(REPO, key.parse::<IssueKey>().unwrap(), 2).unwrap();
            assert_eq!(worker_run(&run, 3), format!("{key}-2-s3"));
            assert_eq!(
                named(REPO, &format!("fac/{key}-2-s3")),
                Some((run.clone(), 3))
            );
        }
    }

    #[test]
    fn a_name_it_would_not_write_is_none() {
        for name in [
            "fac/iss-123-2-s3",
            "fac/ISS-0123-2-s3",
            "fac/ISS123-2-s3",
            "fac/ISS-123-s3",
            "fac/ISS-123-2-s03",
            "fac/ISS-123-2",
        ] {
            assert_eq!(named(REPO, name), None, "{name}");
        }
    }
}
