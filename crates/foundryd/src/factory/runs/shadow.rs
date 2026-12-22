use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use foundry_proto::factory::{HostKind, RunEvent, RunId};
use foundry_proto::ids::{MachineId, WorkspaceId};
use foundry_proto::messages::CREATE_LOGIN_SINCE;
use foundry_proto::settings::SharedSettings;

use super::binding;
use super::gating::{
    COUNCIL_LOST, COUNCIL_START_EVERY, SEAT_SILENT, council_findings, reviewed_by_review_gate,
};
use super::progress::{Seen, read_progress, step_text};
use super::{RunContext, RunError};
use crate::factory::config::Review;
use crate::factory::council::{self, MergeFacts, RequiredCheck, SeatVerdict};
use crate::factory::gate;
use crate::factory::github::read::{CheckState, Mergeable};
use crate::factory::github::{CouncilPoster, NoPoster, PullRequest};
use crate::factory::ledger::LedgerError;
use crate::factory::ledger::events::{Cause, CauseStep};
use crate::factory::ledger::steps::{CouncilKind, CouncilSeatEnd, Step};
use crate::factory::placing::{self, GateRoom};
use crate::factory::worker::{
    CouncilDone, CouncilReviewRead, CouncilReviewStart, CreateWorkspace, Target, WorkerError,
};
use crate::workspaces::{Checkout, FactoryTag, Setup};

const IDS_KEPT_FOR_ONE_REVIEW: u64 = 120;
const COMMENT: &str = "the shadow review's comment";

#[derive(Debug, Default)]
pub struct Shadows {
    kept: BTreeMap<String, Kept>,
    faults: BTreeMap<String, String>,
}

#[derive(Clone, Debug)]
struct Kept {
    run: RunId,
    start: CouncilReviewStart,
    created: bool,
    sent: Option<Sent>,
    refused: Option<String>,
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
}

struct Driver<'a, 'b> {
    ctx: &'a RunContext<'b>,
    shared: &'a SharedSettings,
    room: &'a dyn GateRoom,
    me: MachineId,
}

enum Placed {
    Taken,
    NoRoom,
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
    let (build, k) = name.strip_prefix("fac/")?.rsplit_once("-s")?;
    let (issue, attempt) = build.rsplit_once('-')?;
    let run = RunId::new(repo, issue.parse().ok()?, attempt.parse().ok()?).ok()?;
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
                })
            })
            .collect()
    }

    fn settled(&self, about: &str, done: Result<(), RunError>) -> Result<(), RunError> {
        let error = match done {
            Ok(()) => {
                self.ctx.reads().shadows.faults.remove(about);
                return Ok(());
            }
            Err(error @ RunError::LeaseLost(_)) => return Err(error),
            Err(error) => self.ctx.hide(&error.to_string()),
        };
        let mut reads = self.ctx.reads();
        if reads.shadows.faults.get(about) != Some(&error) {
            tracing::warn!(
                project = %self.ctx.project.id,
                shadow = about,
                "factory: a shadow review waits for a later pass: {error}"
            );
            reads.shadows.faults.insert(about.to_owned(), error);
        }
        Ok(())
    }

    fn forget_ended(&self, live: &[Shadow], unfinished: &[RunId]) {
        let shown: BTreeSet<&str> = live.iter().map(|shadow| shadow.name.as_str()).collect();
        let shadows = &mut self.ctx.reads().shadows;
        shadows
            .kept
            .retain(|name, kept| shown.contains(name.as_str()) || unfinished.contains(&kept.run));
        shadows.faults.retain(|about, _| {
            shown.contains(about.as_str()) || unfinished.iter().any(|run| run.to_string() == *about)
        });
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
        let events = self.ctx.ledger.read(&shadow.run)?;
        if recorded(&events).iter().any(|(k, _)| *k == shadow.k) {
            return self.archive(shadow);
        }
        let kept = self.kept(&shadow.name);
        if let Some(kept) = &kept {
            if kept.sent.is_some_and(|sent| sent.workspace != workspace) {
                return self.ctx.archive(workspace);
            }
            if let Some(reason) = &kept.refused {
                return self.incomplete(shadow, &read_progress(&events), reason);
            }
            if kept.sent.is_none() {
                return self.send(shadow, workspace, kept.clone());
            }
        }
        let run = worker_run(&shadow.run, shadow.k);
        match self
            .ctx
            .worker()?
            .council_state(workspace, &run, &shadow.head)
        {
            Ok(CouncilReviewRead::Running | CouncilReviewRead::Unknown)
            | Err(WorkerError::Unreachable(_)) => Ok(()),
            Ok(CouncilReviewRead::Waits { .. }) => self.ask_again(shadow, workspace, &events, kept),
            Ok(CouncilReviewRead::Lost) => {
                self.incomplete(shadow, &read_progress(&events), COUNCIL_LOST)
            }
            Ok(CouncilReviewRead::CouldNotRun { reason, .. }) => {
                self.incomplete(shadow, &read_progress(&events), &reason)
            }
            Ok(CouncilReviewRead::Done(done)) => {
                self.complete(shadow, &events, kept.as_ref(), done)
            }
            Err(error) => Err(error.into()),
        }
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
            None => {
                let seen = read_progress(events);
                let pr = self.pull_request(&seen)?;
                Kept {
                    run: shadow.run.clone(),
                    start: self.start(shadow, pr, &seen)?,
                    created: true,
                    sent: None,
                    refused: None,
                }
            }
        };
        self.send(shadow, workspace, kept)
    }

    fn send(
        &self,
        shadow: &Shadow,
        workspace: WorkspaceId,
        mut kept: Kept,
    ) -> Result<(), RunError> {
        let sent = self
            .ctx
            .worker()?
            .start_council(workspace, kept.start.clone());
        kept.created = true;
        match sent {
            Ok(()) => {
                kept.sent = Some(Sent {
                    workspace,
                    at: self.ctx.clock.now(),
                });
            }
            Err(WorkerError::Unreachable(_) | WorkerError::NotRouted(_)) => kept.sent = None,
            Err(error) => kept.refused = Some(self.ctx.council_refused(error)),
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
        let mut taken = recorded(&events);
        taken.extend(
            live.iter()
                .filter(|shadow| shadow.run == *run)
                .map(|shadow| (shadow.k, shadow.head.clone())),
        );
        for asked in reviewed_by_review_gate(&events) {
            let shadow = Shadow {
                name: gate::shadow_name(run, asked.k),
                run: run.clone(),
                k: asked.k,
                head: asked.head,
                workspace: None,
            };
            if taken
                .iter()
                .any(|(k, head)| *k == shadow.k || head.eq_ignore_ascii_case(&shadow.head))
            {
                continue;
            }
            taken.push((shadow.k, shadow.head.clone()));
            let kept = self.kept(&shadow.name);
            if kept.as_ref().is_some_and(|kept| kept.created) {
                continue;
            }
            if let Some(reason) = kept.and_then(|kept| kept.refused) {
                self.incomplete(&shadow, &seen, &reason)?;
                continue;
            }
            if let Placed::NoRoom = self.launch(&shadow, pr, &seen)? {
                break;
            }
        }
        Ok(())
    }

    fn launch(&self, shadow: &Shadow, pr: u64, seen: &Seen) -> Result<Placed, RunError> {
        let ctx = self.ctx;
        let poster = self.poster()?;
        let Ok(machine) = self.room.place(
            ctx.view,
            self.shared,
            &ctx.project.fleet_login,
            placing::Need::Council,
            &shadow.run,
            &shadow.name,
        ) else {
            return Ok(Placed::NoRoom);
        };
        let pull = ctx.tracker()?.pull_request(ctx.repo(), pr)?;
        if !pull.is_some_and(|pull| pull.open) {
            return Ok(Placed::Taken);
        }
        let marker = council::shadow_marker(&shadow.run, shadow.k, &shadow.head);
        if let Some(comment) = poster.marked(ctx.repo(), pr, &marker)? {
            self.record(shadow, seen, Vec::new(), false, comment)?;
            return Ok(Placed::Taken);
        }
        let mut kept = Kept {
            run: shadow.run.clone(),
            start: self.start(shadow, pr, seen)?,
            created: false,
            sent: None,
            refused: None,
        };
        self.keep(&shadow.name, kept.clone());
        let target = Target::Machine(machine);
        let request = CreateWorkspace {
            project: ctx.project.id,
            name: shadow.name.clone(),
            checkout: Checkout::Commit {
                sha: shadow.head.clone(),
            },
            setup: Setup::None,
            tag: FactoryTag {
                project: ctx.project.id,
                run: shadow.run.to_string(),
            },
            turn_mode: Default::default(),
            login: ctx
                .view
                .protocol(target)
                .is_some_and(|since| since >= CREATE_LOGIN_SINCE)
                .then(|| ctx.project.fleet_login.clone()),
        };
        match ctx.create(target, request) {
            Ok(workspace) => self.send(shadow, workspace, kept)?,
            Err(RunError::Worker(WorkerError::Unreachable(_))) => {}
            Err(RunError::Worker(error)) => {
                let reason = format!(
                    "the council's workspace could not be made: {}",
                    ctx.hide(&error.into_reason())
                );
                kept.refused = Some(reason.clone());
                self.keep(&shadow.name, kept);
                self.incomplete(shadow, seen, &reason)?;
            }
            Err(error) => return Err(error),
        }
        Ok(Placed::Taken)
    }

    fn start(&self, shadow: &Shadow, pr: u64, seen: &Seen) -> Result<CouncilReviewStart, RunError> {
        let ctx = self.ctx;
        let tracker = ctx.tracker()?;
        let record = ctx.council_record(shadow.run.issue(), pr, CouncilKind::Shadow)?;
        let (title, pull_request_body) = tracker.pull_request_text(ctx.repo(), pr)?;
        Ok(CouncilReviewStart {
            project: ctx.project.id,
            repo: ctx.repo().to_owned(),
            pull_request: pr,
            run: worker_run(&shadow.run, shadow.k),
            review: u64::from(shadow.k),
            base: self.tip(seen)?,
            head: shadow.head.clone(),
            issue_body: tracker.issue(ctx.repo(), shadow.run.issue())?.body,
            title,
            pull_request_body,
            findings: council_findings(&record),
            next_free: self.next_free(shadow, &record),
            seats: ctx.council_seats(self.shared),
        })
    }

    fn next_free(&self, shadow: &Shadow, record: &council::Record) -> u64 {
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
        if shown || asked {
            first + IDS_KEPT_FOR_ONE_REVIEW * u64::from(shadow.k.saturating_sub(1))
        } else {
            first
        }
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
        self.ctx
            .tracker()?
            .council_poster()
            .map_err(|error| match error {
                NoPoster::Later(error) => RunError::Tracker(error),
                NoPoster::Never(why) | NoPoster::Missing(why) => {
                    RunError::Invalid(format!("no login can post the review: {why}"))
                }
            })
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

    fn incomplete(&self, shadow: &Shadow, seen: &Seen, reason: &str) -> Result<(), RunError> {
        let comment = self.posted(shadow, self.pull_request(seen)?, |hide| {
            Ok(council::shadow_incomplete_text(reason, hide))
        })?;
        self.record(shadow, seen, Vec::new(), false, comment)?;
        self.archive(shadow)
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
        let Some((seats, verdicts)) = ctx.council_said(done.seats)? else {
            return self.incomplete(shadow, &seen, SEAT_SILENT);
        };
        let pr = self.pull_request(&seen)?;
        let tip = self.tip(&seen)?;
        let record = ctx.council_record(shadow.run.issue(), pr, CouncilKind::Shadow)?;
        let steps = council::complete(
            &record,
            &council::Completed {
                review: shadow.k,
                head: shadow.head.clone(),
                base: kept.map_or_else(|| tip.clone(), |kept| kept.start.base.clone()),
                passed_in_turn_one: done.clean_pass,
                seats: verdicts,
            },
        );
        let after = record.after(&steps);
        let comment = self.posted(shadow, pr, |hide| {
            let pull = ctx.tracker()?.pull_request(ctx.repo(), pr)?;
            let facts = MergeFacts {
                clean_pass: Some(done.clean_pass),
                seats: verdicts_given(&seats),
                diff_facts: done.diff_facts.map(String::into_bytes),
                settled_by_person_or_ruling: Some(settled(&after, events)),
                base_is_tip: kept.map(|kept| kept.start.base == tip),
                ..self.as_it_stands(shadow, events, &seen, pr, pull.as_ref())?
            };
            let open = after.open();
            let held: Vec<&council::Held> = open.iter().filter_map(|id| after.get(id)).collect();
            Ok(council::shadow_text(&facts, &seats, &held, hide))
        })?;
        self.record(
            shadow,
            &seen,
            self.unwritten(shadow, events, steps),
            true,
            comment,
        )?;
        self.archive(shadow)
    }

    fn unwritten(&self, shadow: &Shadow, events: &[RunEvent], steps: Vec<Step>) -> Vec<Step> {
        let saved = events.iter().any(|event| {
            step_text(event).is_some_and(|text| {
                matches!(
                    Step::parse(&text),
                    Step::CouncilSaved { kind: CouncilKind::Shadow, review, .. }
                        if review == shadow.k
                )
            })
        });
        if saved { Vec::new() } else { steps }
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
        let in_ci = reviewed_by_review_gate(events)
            .iter()
            .any(|asked| asked.k == shadow.k && asked.in_ci);
        let checks = if in_ci {
            let found = ctx.tracker()?.actions_checks(
                ctx.repo(),
                &shadow.head,
                &ctx.config.required_checks,
            )?;
            Some(
                found
                    .into_iter()
                    .map(|check| RequiredCheck {
                        name: check.name,
                        state: match check.state {
                            CheckState::Passed => Some(council::CheckState::Green),
                            CheckState::Failed => Some(council::CheckState::Red),
                            CheckState::Pending => Some(council::CheckState::Pending {
                                within_checks_minutes: true,
                            }),
                            CheckState::Missing => None,
                        },
                        bound: false,
                    })
                    .collect(),
            )
        } else {
            None
        };
        let base = self.base(seen);
        Ok(MergeFacts {
            clean_pass: None,
            seats: None,
            ci_attempt: Some(in_ci),
            built_on_vims: Some(
                Target::claimed_host(seen.machine.as_deref()) == Some(HostKind::Vims),
            ),
            checks,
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
            rules_require_checks_and_up_to_date: None,
            rulesets: None,
            mergeable: pull.map(|pull| match pull.mergeable {
                Mergeable::Mergeable => council::Mergeable::Clean,
                Mergeable::Conflicting => council::Mergeable::Conflicting,
                Mergeable::Unknown => council::Mergeable::Unknown { passes: 0 },
            }),
            unresolved_threads: None,
            changes_requested: None,
            factory_paused: Some(ctx.settings.fleet.paused),
            factory_switch_on: Some(
                self.shared
                    .project_factory
                    .get(&ctx.project.id)
                    .is_some_and(|factory| factory.on),
            ),
            coordinator_paused: Some(placing::paused(self.shared).contains(&self.me)),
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
            return Ok(());
        }
        let last = Step::CouncilShadow {
            k: shadow.k,
            head: shadow.head.clone(),
            complete,
            comment,
        };
        for step in steps.into_iter().chain([last]) {
            let label = match step {
                Step::CouncilFinding { .. } => "council-finding",
                Step::CouncilSaved { .. } => "council-saved",
                _ => "council-shadow",
            };
            match self
                .ctx
                .write_step(&shadow.run, &step, &Cause::new(CauseStep::Gate, label))
            {
                Err(RunError::Ledger(LedgerError::AlreadyFinished { .. })) => return Ok(()),
                written => written?,
            }
        }
        Ok(())
    }

    fn archive(&self, shadow: &Shadow) -> Result<(), RunError> {
        if let Some(workspace) = shadow.workspace {
            self.ctx.archive(workspace)?;
        }
        self.ctx.reads().shadows.kept.remove(&shadow.name);
        Ok(())
    }
}

fn verdicts_given(seats: &[CouncilSeatEnd]) -> Option<Vec<SeatVerdict>> {
    seats
        .iter()
        .map(|seat| {
            Some(SeatVerdict {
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
