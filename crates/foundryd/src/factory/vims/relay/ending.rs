use std::path::PathBuf;
use std::time::Duration;

use foundry_proto::factory::{FactoryBody, FactoryRecord, HostSession, ManualWorkspace, Power};
use foundry_proto::ids::{SessionId, WorkspaceId};
use foundry_proto::state::SessionState;

use super::keys::{self, WorkspaceStep};
use super::owner::{Ctx, Owner, Plan, REFUSED_WAIT};
use super::scripts::{self, Caller, EXIT_NOT_OWNER, EXIT_WORK_FOUND};
use super::{POLL, Relay, UNSIZED_VCPU, lock};
use crate::clock::Clock;
use crate::factory::vims::{Change, OpState, Operation, VimsError};

#[cfg(test)]
mod tests;

const REMOVE_ATTEMPT: &str = "remove-attempt";
const REMOVE_REFUSED: &str = "remove-refused";
const NOT_FOUND: &str = "NOT_FOUND";
const CHECK_WAIT: Duration = Duration::from_secs(120);
const CHECK_KEYS: u32 = 1000;
const NO_SESSION: &str = "no session has run on this workspace, so its work cannot be checked";
const NO_CHECKOUT: &str = "the checkout of this workspace is not known on this machine";
const NOT_SIGNED_IN: &str = "Vims is not signed in on this machine";
const MARKED: &str = "the workspace is being archived";
const REFUSED: &str = "refused";
const AT_WORK: &str = "the workspace's session is still at work; stop it first, or archive anyway";
const STARTING: &str =
    "the workspace is still being set up; archive it once its start has finished";
const UNSETTLED: &str = "the workspace's start has not finished and no session has run on it; archive it once its start has finished, or archive anyway";
const UNLISTED: &str = "Vims does not list the workspace, so its work cannot be checked";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub uncommitted: Vec<String>,
    pub unpushed: Vec<String>,
    pub submodules: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Removal {
    Done,
    Pending,
    Again,
}

impl Removal {
    fn of(operation: &Operation) -> Self {
        match &operation.state {
            OpState::Finished => Self::Done,
            OpState::Failed | OpState::Cancelled => Self::Again,
            OpState::Other(word) if word == REFUSED => Self::Again,
            OpState::Running | OpState::Other(_) => Self::Pending,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    Unknown(String),
    Refused(String),
    Anyway { reason: String, found: Found },
}

impl Refusal {
    fn anyway(reason: impl Into<String>) -> Self {
        Self::Anyway {
            reason: reason.into(),
            found: Found::default(),
        }
    }
}

impl Found {
    fn read(logs: &str) -> Self {
        let mut found = Self::default();
        for line in logs.lines() {
            let Some((kind, rest)) = line.split_once(' ') else {
                continue;
            };
            match kind {
                "uncommitted" => found.uncommitted.push(rest.to_owned()),
                "stash" => found.uncommitted.push(format!("stash@{{{rest}}}")),
                "unpushed" => found.unpushed.push(rest.to_owned()),
                "submodule" => found.submodules.push(rest.to_owned()),
                _ => {}
            }
        }
        found
    }
}

impl Relay {
    pub fn stop(&self, session: SessionId) -> Result<(), Refusal> {
        if self.driven_workspace(session).is_none() {
            return Err(match self.host_session(session)? {
                Some(_) => {
                    Refusal::Refused("the session is not running on this machine".to_owned())
                }
                None => Refusal::Unknown("no such session".to_owned()),
            });
        }
        self.with(session, Owner::stop)
            .ok_or_else(|| Refusal::Refused(NOT_SIGNED_IN.to_owned()))?
            .map_err(Refusal::Refused)
    }

    pub fn resume(&self, session: SessionId) -> Result<(), Refusal> {
        let record = self.host_session(session)?;
        let driven = self.driven_workspace(session);
        let workspace = match (&record, driven) {
            (_, Some(workspace)) => workspace,
            (Some(record), None) => record.workspace,
            (None, None) => return Err(Refusal::Unknown("no such session".to_owned())),
        };
        if record
            .as_ref()
            .is_some_and(|record| record.owner != self.me)
        {
            return Err(Refusal::Refused(
                "the session is owned by another machine".to_owned(),
            ));
        }
        let Some(manual) = self.manual(workspace)? else {
            return Err(Refusal::Refused(
                "the session's workspace is not known".to_owned(),
            ));
        };
        if manual.owner != self.me {
            return Err(Refusal::Refused(
                "the session's workspace is owned by another machine".to_owned(),
            ));
        }
        if driven.is_none() {
            let (Some(record), Some(vims)) = (record, manual.vims_id.clone()) else {
                return Err(Refusal::Refused(
                    "the session's workspace has no Vims workspace".to_owned(),
                ));
            };
            self.own(plan_of(&record, &manual, vims));
        }
        self.with(session, |owner, ctx| {
            if self.marked(workspace)? {
                owner.retire();
                return Err(Refusal::Refused(MARKED.to_owned()));
            }
            owner.resume(ctx).map_err(Refusal::Refused)
        })
        .ok_or_else(|| Refusal::Refused(NOT_SIGNED_IN.to_owned()))?
    }

    pub fn archive(&self, workspace: WorkspaceId, force: bool) -> Result<(), Refusal> {
        let Some(manual) = self.manual(workspace)? else {
            return Err(Refusal::Unknown("no such workspace".to_owned()));
        };
        if manual.owner != self.me {
            return Err(Refusal::Refused(
                "the workspace is owned by another machine".to_owned(),
            ));
        }
        if manual.removed {
            return Ok(());
        }
        if manual.removal_asked {
            self.remove(&manual);
            return Ok(());
        }
        let marked = if self.starting(&manual)? {
            if manual.vims_id.is_none() {
                return Err(Refusal::Refused(STARTING.to_owned()));
            }
            if !force {
                return Err(Refusal::anyway(UNSETTLED));
            }
            self.mark(&manual)?
        } else if force {
            self.mark(&manual)?
        } else {
            self.at_rest(&manual)?;
            let session = self.check(&manual)?;
            self.with(session, |_, _| self.mark_at_rest(workspace))
                .ok_or_else(|| Refusal::anyway(NOT_SIGNED_IN))??
        };
        self.remove(&marked);
        Ok(())
    }

    fn mark_at_rest(&self, workspace: WorkspaceId) -> Result<ManualWorkspace, Refusal> {
        let Some(manual) = self.manual(workspace)? else {
            return Err(Refusal::Unknown("no such workspace".to_owned()));
        };
        if manual.removal_asked || manual.removed {
            return Ok(manual);
        }
        self.at_rest(&manual)?;
        self.mark(&manual)
    }

    fn at_rest(&self, manual: &ManualWorkspace) -> Result<(), Refusal> {
        let newest = self
            .newest_record(manual.workspace)
            .map_err(Refusal::Refused)?;
        let at_work = newest.is_some_and(|record| {
            matches!(
                record.state,
                SessionState::Starting | SessionState::Working | SessionState::WaitingForYou
            )
        });
        if at_work {
            return Err(Refusal::anyway(AT_WORK));
        }
        Ok(())
    }

    pub(super) fn finish_removals(&self) {
        let read = lock(&self.store).manual_workspaces();
        let workspaces = match read {
            Ok(workspaces) => workspaces,
            Err(error) => {
                tracing::warn!(
                    "relay: the workspaces this machine owns could not be read: {error}"
                );
                return;
            }
        };
        for manual in workspaces {
            if manual.owner == self.me && manual.removal_asked && !manual.removed {
                self.remove(&manual);
            }
        }
    }

    pub(super) fn marked(&self, workspace: WorkspaceId) -> Result<bool, Refusal> {
        Ok(self
            .manual(workspace)?
            .is_some_and(|manual| manual.removal_asked || manual.removed))
    }

    fn starting(&self, manual: &ManualWorkspace) -> Result<bool, Refusal> {
        if manual.setup_failed {
            return Ok(false);
        }
        let driven = self
            .driven()
            .into_iter()
            .any(|driven| driven.act(|owner| owner.plan().workspace == manual.workspace));
        if driven {
            return Ok(false);
        }
        let read = lock(&self.store).host_sessions();
        let recorded = read
            .map_err(|error| Refusal::Refused(error.to_string()))?
            .iter()
            .any(|record| record.workspace == manual.workspace);
        Ok(!recorded)
    }

    fn check(&self, manual: &ManualWorkspace) -> Result<SessionId, Refusal> {
        let Some(vims_id) = manual.vims_id.clone() else {
            return Err(Refusal::anyway(
                "the workspace has no Vims workspace, so its work cannot be checked",
            ));
        };
        let Some(ctx) = self.ctx() else {
            return Err(Refusal::anyway(NOT_SIGNED_IN));
        };
        let session = self.checked_session(manual, &vims_id)?;
        let listed = ctx
            .vims
            .list()
            .map_err(|error| Refusal::anyway((self.hide)(&error.to_string())))?;
        let Some(power) = listed
            .into_iter()
            .find(|entry| entry.vims_id == vims_id)
            .map(|entry| entry.power)
        else {
            return Err(Refusal::anyway(UNLISTED));
        };
        let (generation, checkout) = self
            .with(session, |owner, ctx| {
                if power != Power::Running {
                    owner.rouse(power, ctx)?;
                }
                Ok::<_, String>((owner.plan().generation, owner.checkout(ctx)))
            })
            .ok_or_else(|| Refusal::anyway(NOT_SIGNED_IN))?
            .map_err(Refusal::anyway)?;
        let Some(checkout) = checkout else {
            return Err(Refusal::anyway(NO_CHECKOUT));
        };
        let caller = Caller::new(
            session,
            scripts::Owner {
                generation,
                machine: self.me,
            },
        );
        let exec = scripts::check_exec(&caller, &checkout, &manual.branch);
        let key = self.check_key(&ctx, manual.workspace)?;
        let operation = ctx
            .vims
            .exec(&vims_id, &exec, &key)
            .and_then(|operation| ended(&ctx, &*self.clock, operation))
            .map_err(|error| Refusal::anyway((self.hide)(&error.to_string())))?;
        let logs = || {
            ctx.vims
                .operation_logs(&operation.id)
                .map_err(|error| Refusal::anyway((self.hide)(&error.to_string())))
        };
        match (operation.state, operation.exit_code) {
            (OpState::Finished, Some(0)) => Ok(session),
            (OpState::Finished, Some(EXIT_WORK_FOUND)) => Err(Refusal::Anyway {
                reason: "the workspace has work that is not pushed".to_owned(),
                found: Found::read(&logs()?),
            }),
            (OpState::Finished, Some(EXIT_NOT_OWNER)) => Err(Refusal::anyway(
                "the workspace's session is not this machine's, so its work cannot be checked",
            )),
            (OpState::Finished, _) => {
                let said = logs()?;
                let said = said.lines().next().unwrap_or("").trim();
                Err(Refusal::anyway((self.hide)(&format!(
                    "the check of the workspace failed: {said}"
                ))))
            }
            (OpState::Running, _) => Err(Refusal::anyway(
                "the check of the workspace did not end in time",
            )),
            (OpState::Failed | OpState::Cancelled | OpState::Other(_), _) => {
                let said = operation
                    .error_message
                    .or(operation.error)
                    .unwrap_or_default();
                Err(Refusal::anyway((self.hide)(&format!(
                    "the check of the workspace failed: {said}"
                ))))
            }
        }
    }

    fn checked_session(
        &self,
        manual: &ManualWorkspace,
        vims_id: &str,
    ) -> Result<SessionId, Refusal> {
        let driven = self
            .driven()
            .into_iter()
            .map(|driven| driven.act(|owner| (owner.plan().session, owner.plan().workspace)))
            .find(|(session, workspace)| *workspace == manual.workspace && self.owns(*session));
        if let Some((session, _)) = driven {
            return Ok(session);
        }
        let newest = self
            .newest_record(manual.workspace)
            .map_err(Refusal::anyway)?;
        let Some(record) = newest else {
            return Err(Refusal::anyway(NO_SESSION));
        };
        let session = record.session;
        if !self.owns(session) {
            let mut plan = plan_of(&record, manual, vims_id.to_owned());
            plan.launch = None;
            self.own(plan);
        }
        Ok(session)
    }

    fn check_key(&self, ctx: &Ctx, workspace: WorkspaceId) -> Result<String, Refusal> {
        for k in 1..=CHECK_KEYS {
            let key = keys::workspace_key(workspace, &WorkspaceStep::Check(k), 1);
            match ctx.vims.operations_by_key(&key) {
                Ok(found) if found.is_empty() => return Ok(key),
                Ok(_) => {}
                Err(error) => return Err(Refusal::anyway((self.hide)(&error.to_string()))),
            }
        }
        Err(Refusal::anyway("the workspace has been checked too often"))
    }

    fn mark(&self, manual: &ManualWorkspace) -> Result<ManualWorkspace, Refusal> {
        let marked = ManualWorkspace {
            removal_asked: true,
            ..manual.clone()
        };
        if !self.write_workspace(&marked) {
            return Err(Refusal::Refused(
                "the archive could not be stored on this machine".to_owned(),
            ));
        }
        Ok(marked)
    }

    fn remove(&self, manual: &ManualWorkspace) {
        self.retire_on(manual.workspace);
        let Some(vims_id) = manual.vims_id.clone() else {
            if manual.setup_failed {
                self.removed(manual);
            }
            return;
        };
        if !self.again_due(manual.workspace) {
            return;
        }
        let Some(vims) = (self.vims)() else {
            return;
        };
        match vims.show(&vims_id) {
            Ok(_) => {}
            Err(VimsError::Refused { refusal, .. }) if refusal.code == NOT_FOUND => {
                self.removed(manual);
                return;
            }
            Err(error) => {
                self.unanswered(manual, &error);
                return;
            }
        }
        let attempt = self.attempt(manual.workspace);
        let key = keys::workspace_key(manual.workspace, &WorkspaceStep::Remove, attempt);
        let taken = match vims.operations_by_key(&key) {
            Ok(taken) => taken,
            Err(error) => {
                self.unanswered(manual, &error);
                return;
            }
        };
        let removal = if taken.is_empty() {
            match vims.remove(&vims_id, &key) {
                Ok(Change::Done) => Removal::Done,
                Ok(Change::Operation(operation)) => Removal::of(&operation),
                Ok(Change::Workspace(_)) => Removal::Pending,
                Err(VimsError::Refused { refusal, .. }) if refusal.code == NOT_FOUND => {
                    Removal::Done
                }
                Err(VimsError::Refused { refusal, .. }) => {
                    tracing::warn!(
                        "relay: the removal of workspace {} was refused: {}",
                        manual.workspace,
                        (self.hide)(&refusal.to_string())
                    );
                    Removal::Again
                }
                Err(error) => {
                    self.unanswered(manual, &error);
                    Removal::Pending
                }
            }
        } else {
            taken
                .iter()
                .map(Removal::of)
                .min()
                .unwrap_or(Removal::Pending)
        };
        match removal {
            Removal::Done => self.removed(manual),
            Removal::Pending => {}
            Removal::Again => self.next_attempt(manual.workspace, attempt),
        }
    }

    fn unanswered(&self, manual: &ManualWorkspace, error: &VimsError) {
        tracing::warn!(
            "relay: the removal of workspace {} gave no answer: {}",
            manual.workspace,
            (self.hide)(&error.to_string())
        );
    }

    fn attempt(&self, workspace: WorkspaceId) -> u32 {
        std::fs::read_to_string(self.attempt_file(workspace))
            .ok()
            .and_then(|text| text.trim().parse::<u32>().ok())
            .unwrap_or(1)
    }

    fn again_due(&self, workspace: WorkspaceId) -> bool {
        let Some(refused) = std::fs::read_to_string(self.workspace_file(workspace, REMOVE_REFUSED))
            .ok()
            .and_then(|text| text.trim().parse::<u64>().ok())
            .map(Duration::from_millis)
        else {
            return true;
        };
        let now = self.clock.now();
        refused > now || now.saturating_sub(refused) >= REFUSED_WAIT
    }

    fn next_attempt(&self, workspace: WorkspaceId, attempt: u32) {
        let file = self.attempt_file(workspace);
        let next = attempt.saturating_add(1).to_string();
        let refused = u64::try_from(self.clock.now().as_millis())
            .unwrap_or(u64::MAX)
            .to_string();
        let stored = file
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&file, next))
            .and_then(|()| std::fs::write(self.workspace_file(workspace, REMOVE_REFUSED), refused));
        if let Err(error) = stored {
            tracing::warn!(
                "relay: the next removal attempt of workspace {workspace} was not kept: {error}"
            );
        }
    }

    fn removed(&self, manual: &ManualWorkspace) {
        let gone = ManualWorkspace {
            removal_asked: true,
            removed: true,
            ..manual.clone()
        };
        if self.write_workspace(&gone) {
            let _ = std::fs::remove_file(self.attempt_file(manual.workspace));
            let _ = std::fs::remove_file(self.workspace_file(manual.workspace, REMOVE_REFUSED));
        }
    }

    fn retire_on(&self, workspace: WorkspaceId) {
        for driven in self.driven() {
            driven.act(|owner| {
                if owner.plan().workspace == workspace {
                    owner.retire();
                }
            });
        }
    }

    fn write_workspace(&self, manual: &ManualWorkspace) -> bool {
        let stored = {
            let mut store = lock(&self.store);
            store.own_next_factory_version().and_then(|version| {
                store.apply_factory(
                    &FactoryRecord {
                        owner: self.me,
                        version,
                        body: FactoryBody::ManualWorkspace(manual.clone()),
                    },
                    self.me,
                )
            })
        };
        let written = matches!(stored, Ok(crate::store::Applied::Stored));
        if !written {
            tracing::warn!(
                "relay: the record of workspace {} was not stored: {stored:?}",
                manual.workspace
            );
        }
        written
    }

    fn attempt_file(&self, workspace: WorkspaceId) -> PathBuf {
        self.workspace_file(workspace, REMOVE_ATTEMPT)
    }

    fn workspace_file(&self, workspace: WorkspaceId, name: &str) -> PathBuf {
        self.dir
            .join("workspaces")
            .join(workspace.to_string())
            .join(name)
    }

    fn manual(&self, workspace: WorkspaceId) -> Result<Option<ManualWorkspace>, Refusal> {
        let read = lock(&self.store).manual_workspace(workspace);
        read.map_err(|error| Refusal::Refused(error.to_string()))
    }

    fn host_session(&self, session: SessionId) -> Result<Option<HostSession>, Refusal> {
        let read = lock(&self.store).newest_host_session(session);
        read.map_err(|error| Refusal::Refused(error.to_string()))
    }

    fn newest_record(&self, workspace: WorkspaceId) -> Result<Option<HostSession>, String> {
        let read = lock(&self.store).host_sessions();
        Ok(read
            .map_err(|error| error.to_string())?
            .into_iter()
            .filter(|record| record.workspace == workspace && record.owner == self.me)
            .max_by_key(|record| record.generation))
    }

    fn driven_workspace(&self, session: SessionId) -> Option<WorkspaceId> {
        let driven = lock(&self.owners).get(&session).cloned()?;
        Some(driven.act(|owner| owner.plan().workspace))
    }
}

fn plan_of(record: &HostSession, manual: &ManualWorkspace, vims: String) -> Plan {
    Plan {
        session: record.session,
        workspace: record.workspace,
        vims,
        project: record.project,
        task: record.task.clone(),
        generation: record.generation,
        vcpu: manual.vcpu.unwrap_or(UNSIZED_VCPU),
        power: record.power,
        launch: None,
        prompt: None,
    }
}

fn ended(ctx: &Ctx, clock: &dyn Clock, mut operation: Operation) -> Result<Operation, VimsError> {
    let deadline = clock.now().saturating_add(CHECK_WAIT);
    while operation.state == OpState::Running && clock.now() < deadline {
        std::thread::sleep(POLL);
        operation = ctx.vims.operation(&operation.id)?;
    }
    Ok(operation)
}
