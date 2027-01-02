use std::time::Duration;

use foundry_proto::ids::WorkspaceId;

use super::{
    ARCHIVE_TRIES, Archive, Gate, GateStep, LEFT_GONE, LEFT_REFUSED, LEFT_UNREACHABLE,
    LEFT_UNSHOWN, Mode, Req, ReqKind, UNSEEN_PASSES, archive_call, end_call,
};
use crate::factory::gate;
use crate::factory::ledger::steps::Step;
use crate::factory::runs::progress::is_lost;
use crate::factory::runs::stuck::StuckCode;
use crate::factory::runs::{RunError, Stop, workspace_id};
use crate::factory::worker::{Target, WorkerError};

impl Gate<'_, '_> {
    pub(super) fn archive_build(&self) -> Result<Option<GateStep>, RunError> {
        let (seen, log) = self.fresh()?;
        if log.build_archived || log.build_left {
            return Ok(None);
        }
        if let Some(workspace) = self.build_workspace(&seen)? {
            let left = |why: &str| {
                self.write(
                    &Step::BuildLeft {
                        why: why.to_owned(),
                    },
                    "build-left",
                    None,
                )
                .map(|()| None)
            };
            if self.build_machine_gone(&seen, workspace) {
                return left(LEFT_GONE);
            }
            if !log.build_archiving {
                self.write(&Step::BuildArchiving, "build-archiving", None)?;
            }
            match archive_call(self.ctx, workspace) {
                Ok(()) => {}
                Err(error @ RunError::LeaseLost(_)) => return Err(error),
                Err(RunError::Worker(WorkerError::Unreachable(_) | WorkerError::NotRouted(_))) => {
                    let waited = self.waited(
                        log.build_waiting,
                        |generation, ms| Step::BuildArchiveWaiting { generation, ms },
                        "build-archive-waiting",
                    )?;
                    if is_lost(waited) {
                        return left(LEFT_UNREACHABLE);
                    }
                    return Ok(Some(GateStep::NotReady));
                }
                Err(error) => {
                    self.write(&Step::BuildArchiveFailed, "build-archive-failed", None)?;
                    if log.build_failed + 1 >= ARCHIVE_TRIES {
                        return Ok(Some(self.archive_stuck(
                            StuckCode::BuildArchiveFailed,
                            "the build workspace could not be archived",
                            &error.to_string(),
                        )?));
                    }
                    return Err(error);
                }
            }
        }
        self.write(&Step::BuildArchived, "build-archived", None)?;
        Ok(None)
    }

    pub(super) fn waited(
        &self,
        since: Option<(u64, u64)>,
        start: impl FnOnce(u64, u64) -> Step,
        reason: &str,
    ) -> Result<Duration, RunError> {
        let (generation, now) = match self.wait_reading(since)? {
            Ok(waited) => return Ok(waited),
            Err(start) => start,
        };
        self.write(&start(generation, now), reason, None)?;
        Ok(Duration::ZERO)
    }

    pub(super) fn archive_stuck(
        &self,
        code: StuckCode,
        what: &str,
        error: &str,
    ) -> Result<GateStep, RunError> {
        let stop = Stop {
            reason: what.into(),
            detail: Some(format!("{what}: {}", error.replace('\n', " "))),
            ..Stop::default()
        };
        self.stuck(code, stop)
    }

    pub(super) fn archive_gate(
        &self,
        kind: ReqKind,
        req: &Req,
        mode: Mode,
    ) -> Result<Archive, RunError> {
        if req.archived {
            return Ok(Archive::Done);
        }
        if req.left.is_some() && mode != Mode::PrOpen {
            return Ok(Archive::Done);
        }
        let session = kind == ReqKind::Review && req.session;
        if session && !(req.ended.is_none() && req.created.is_some()) {
            self.write(&Step::GateArchived { k: req.k }, "gate-archived", None)?;
            return Ok(Archive::Done);
        }
        let ctx = self.ctx;
        let name = kind.workspace_name(self.run, req.k);
        let live = if session {
            Vec::new()
        } else {
            ctx.view.workspaces_named(ctx.project.id, &name)
        };
        let recorded = req.created.as_deref().map(workspace_id).transpose()?;
        let made_again = !session
            && recorded.is_some_and(|id| {
                ctx.view
                    .workspace(id)
                    .is_some_and(|record| record.body.name == gate::resumed_name(self.run, req.k))
            });
        let mut ids: Vec<WorkspaceId> = recorded.filter(|_| !made_again).into_iter().collect();
        for record in &live {
            if !ids.contains(&record.body.id) {
                ids.push(record.body.id);
            }
        }
        let machine = live
            .first()
            .map(|record| record.owner)
            .or_else(|| req.machine_id());
        let left = |why: &str| {
            if req.left.is_some() {
                return Ok(Archive::Done);
            }
            let named = ids.first().map_or("-".to_owned(), |id| id.0.to_string());
            self.write(
                &Step::GateLeft {
                    k: req.k,
                    workspace: named,
                    why: why.to_owned(),
                },
                "gate-left",
                None,
            )
            .map(|()| Archive::Done)
        };
        if machine.is_some_and(|machine| {
            gate::is_gone(ctx.view.unreachable_for(Target::Machine(machine)))
        }) {
            return left(LEFT_GONE);
        }
        if ids.is_empty() && made_again {
            self.write(&Step::GateArchived { k: req.k }, "gate-archived", None)?;
            return Ok(Archive::Done);
        }
        if ids.is_empty() {
            if mode != Mode::Place || req.unseen + 1 >= UNSEEN_PASSES {
                return left(LEFT_UNSHOWN);
            }
            self.write(
                &Step::GateUnseen { k: req.k },
                "gate-unseen",
                Some(req.attempt),
            )?;
            return Ok(Archive::Waiting);
        }
        if !req.archiving {
            self.write(&Step::GateArchiving { k: req.k }, "gate-archiving", None)?;
        }
        for id in ids.clone() {
            let called = if session {
                super::stop_council_in(ctx, req)?;
                end_call(ctx, id)
            } else {
                archive_call(ctx, id)
            };
            match called {
                Ok(()) => {}
                Err(error @ RunError::LeaseLost(_)) => return Err(error),
                Err(error) => {
                    let unreachable = matches!(
                        error,
                        RunError::Worker(WorkerError::Unreachable(_) | WorkerError::NotRouted(_))
                    );
                    if mode == Mode::Exit {
                        return left(if unreachable {
                            LEFT_UNREACHABLE
                        } else {
                            LEFT_REFUSED
                        });
                    }
                    if unreachable {
                        let k = req.k;
                        if gate::is_gone(self.waited(
                            req.archive_waiting,
                            |generation, ms| Step::GateArchiveWaiting { k, generation, ms },
                            "gate-archive-waiting",
                        )?) {
                            return left(LEFT_UNREACHABLE);
                        }
                        return Ok(Archive::Waiting);
                    }
                    self.write(
                        &Step::GateArchiveFailed { k: req.k },
                        "gate-archive-failed",
                        None,
                    )?;
                    if req.archive_failed + 1 >= ARCHIVE_TRIES {
                        return match mode {
                            Mode::PrOpen => Ok(Archive::Refused(error.to_string())),
                            _ => left(LEFT_REFUSED),
                        };
                    }
                    return Err(error);
                }
            }
        }
        self.write(&Step::GateArchived { k: req.k }, "gate-archived", None)?;
        Ok(Archive::Done)
    }

    pub(super) fn archive_all(&self) -> Result<(), RunError> {
        self.archive_all_except(|_, _| false)
    }

    pub(super) fn archive_all_except(
        &self,
        kept: impl Fn(ReqKind, &Req) -> bool,
    ) -> Result<(), RunError> {
        let (_, log) = self.fresh()?;
        for (kind, req) in log
            .all_reqs()
            .filter(|(kind, req)| !kept(*kind, req))
            .filter(|(_, req)| req.held())
        {
            self.archive_gate(kind, req, Mode::Exit)?;
        }
        Ok(())
    }
}
