//! The rest of a Vims workspace's life after its setup (P2c, V7 and V12, "How a run maps"):
//! `rest`, `wake`, `keep`, `end_sessions` and `archive`.
//!
//! Each is a keyed step, recorded in the run's `host_run` record before it is sent: `pause:<k>`
//! and `start:<k>` for the k-th pause and the start after it, `cancel:<operation>` for what
//! still runs, `stop` and `remove`. `end_sessions`, `keep` and `archive` only record what is
//! owed (the workspace is `ending`, its `stop` or its `remove`) and carry it on at once; what
//! Vims has not yet done is carried on again by [`VimsWorker::tidy`] each pass, by a new holder
//! too, since the record says what is owed. So a stop or a removal asked while Vims cannot be
//! reached is sent on the first pass that reaches it, and a run that goes stuck or is stopped
//! does not wait on Vims.
//!
//! Once a workspace is ending it is never started again and sends no further setup step. Its
//! remove is sent once nothing runs in it, and its record entry goes only when Vims says it has
//! gone: a remove that timed out is no success, and a remove Vims refused is sent again under
//! the next attempt, each pass, without making the run stuck. Ending a turn is #362's, and the
//! room a create or a start needs is #364's.

use super::*;

/// What a workspace that is ending says it waits on before its first carry-on in this holder's
/// life.
pub(super) const NOT_YET: &str = "its end has not been sent to Vims yet";

/// What a workspace that is ending waits on while Vims cannot be reached.
const AWAY: &str = "Vims cannot be reached, so the workspace may still be running";

/// What one change step came to, this pass.
enum Came {
    /// Vims did it.
    Done,
    /// Vims took it, and it is under way.
    Pending,
    /// Vims refused it.
    Refused(Refusal),
    /// Its operation ended without doing it, with what Vims said.
    Failed(String),
    /// Vims gave no answer to read, or could not be called.
    NoAnswer(String),
}

/// The k of the newest `pause:<k>` and `start:<k>` in the record: a workspace is at rest while
/// its pauses are ahead of its starts.
fn rounds(entry: &VimsWorkspace) -> (u32, u32) {
    let newest = |prefix: &str| {
        entry
            .attempts
            .keys()
            .filter_map(|step| step.strip_prefix(prefix)?.parse().ok())
            .max()
            .unwrap_or(0)
    };
    (newest("pause:"), newest("start:"))
}

/// What the record's Vims id is needed for and missing.
fn no_vims_id(run: &RunId, role: Role) -> WorkerError {
    WorkerError::Failed(format!(
        "the record of {run} holds no Vims id for its {role} workspace"
    ))
}

impl VimsWorker<'_> {
    /// `step` of the workspace of `entry`, at the attempt the record holds: done already, its
    /// operation looked up by its key and read, or sent when Vims never took the key. Only a
    /// lost lease or a step the record does not hold is an error.
    fn drive(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
        step: &Step,
    ) -> Result<Came, WorkerError> {
        let workspace = workspace_id(run, entry.role);
        let attempt = *entry.attempts.get(&step.to_string()).ok_or_else(|| {
            WorkerError::Failed(format!("the record of {run} has no attempt of {step}"))
        })?;
        let key = key(run, entry.role, step, attempt);
        if self.state.is_done(workspace, &key) {
            return Ok(Came::Done);
        }
        let operation = match self.state.op(workspace, &key) {
            Some(operation) => operation,
            None => match vims.operations_by_key(&key) {
                Err(error) => return Ok(Came::NoAnswer(said(&error))),
                Ok(found) => match found.into_iter().next() {
                    Some(operation) => {
                        self.state.keep_op(workspace, &key, &operation.id);
                        operation.id
                    }
                    None => return self.send_change(vims, run, entry, step, &key),
                },
            },
        };
        Ok(match vims.operation(&operation) {
            Ok(shown) => self.came(workspace, &key, &shown),
            Err(VimsError::Refused { refusal, .. }) if refusal.code == "NOT_FOUND" => Came::Failed(
                format!("Vims no longer knows the operation of its {step} (key {key})"),
            ),
            Err(error) => Came::NoAnswer(said(&error)),
        })
    }

    /// What `operation` of the step under `key` says: done once it has finished.
    fn came(&self, workspace: WorkspaceId, key: &str, operation: &Operation) -> Came {
        match &operation.state {
            OpState::Running | OpState::Other(_) => Came::Pending,
            OpState::Finished => {
                self.state.mark_done(workspace, key);
                Came::Done
            }
            OpState::Failed | OpState::Cancelled => Came::Failed(format!(
                "its operation ended {:?} ({})",
                operation.state,
                text::for_comment(operation.error.as_deref().unwrap_or("no error given"))
            )),
        }
    }

    /// Sends `step` under `key`, the lease checked first.
    fn send_change(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
        step: &Step,
        key: &str,
    ) -> Result<Came, WorkerError> {
        self.guard
            .check()
            .map_err(|lost| WorkerError::Failed(lost.to_string()))?;
        let workspace = workspace_id(run, entry.role);
        let vims_id = entry.vims_id.as_deref();
        let on = || vims_id.ok_or_else(|| no_vims_id(run, entry.role));
        let answer = match step {
            Step::Pause(_) => vims.pause(on()?, key),
            Step::Start(_) => vims.start(on()?, key),
            Step::Stop => vims.stop(on()?, key),
            Step::Remove => vims.remove(on()?, key),
            Step::Cancel(operation) => vims.cancel(operation, key),
            other => {
                return Err(WorkerError::Failed(format!(
                    "{other} is not a change the Vims worker sends"
                )));
            }
        };
        Ok(match answer {
            Ok(Change::Operation(operation)) => {
                self.state.keep_op(workspace, key, &operation.id);
                self.came(workspace, key, &operation)
            }
            Ok(Change::Workspace(_) | Change::Done) => {
                self.state.mark_done(workspace, key);
                Came::Done
            }
            Err(VimsError::Refused { refusal, .. }) => Came::Refused(refusal),
            Err(error) => Came::NoAnswer(said(&error)),
        })
    }

    /// Writes `step` of the workspace of `role` at attempt 1 when the record holds no attempt
    /// of it, and answers the entry as it stands.
    fn owe(
        &self,
        run: &RunId,
        entry: VimsWorkspace,
        step: &Step,
    ) -> Result<VimsWorkspace, WorkerError> {
        let name = step.to_string();
        if entry.attempts.contains_key(&name) {
            return Ok(entry);
        }
        self.write_entry(run, entry.role, |e| {
            e.attempts.insert(name, 1);
        })
    }

    /// `step` moved to the attempt after the one the record holds, for the next pass to send.
    fn again(
        &self,
        run: &RunId,
        entry: &VimsWorkspace,
        step: &Step,
    ) -> Result<VimsWorkspace, WorkerError> {
        let name = step.to_string();
        let attempt = entry.attempts.get(&name).copied().unwrap_or(0);
        self.write_entry(run, entry.role, |e| {
            e.attempts.insert(name, attempt + 1);
        })
    }

    /// Puts the workspace at rest with `vims pause`, once for each rest after a wake. A rest
    /// asked again of a workspace at rest sends nothing new. Only no answer from Vims waits:
    /// whether the pause has finished is #364's, before the gate is made.
    pub(super) fn rest_of(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        let Some((run, entry)) = self.located(workspace) else {
            return Ok(());
        };
        if ending(&entry) || entry.vims_id.is_none() {
            return Ok(());
        }
        let vims = self.client()?;
        let (pauses, starts) = rounds(&entry);
        let k = if pauses > starts { pauses } else { pauses + 1 };
        let step = Step::Pause(k);
        let entry = self.owe(&run, entry, &step)?;
        match self.drive(vims, &run, &entry, &step)? {
            Came::NoAnswer(why) => Err(WorkerError::Unreachable(format!(
                "putting the workspace at rest: {why}"
            ))),
            Came::Refused(refusal) => {
                tracing::warn!(
                    "factory: Vims refused to put the {} workspace of {run} at rest: {}",
                    entry.role,
                    text::for_comment(&refusal.to_string())
                );
                Ok(())
            }
            Came::Done | Came::Pending | Came::Failed(_) => Ok(()),
        }
    }

    /// Starts a workspace put at rest with `vims start`, and answers once Vims has started it,
    /// so nothing is sent to one that sleeps. A workspace whose run was stopped or went stuck
    /// is never started again. A start refused for quota, credit or a member's limit waits and
    /// is sent again under the next attempt (V10); one refused for anything else stands only
    /// when the workspace does not run.
    pub(super) fn wake_of(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        let Some((run, entry)) = self.located(workspace) else {
            return Ok(());
        };
        if ending(&entry) {
            return Err(WorkerError::Failed(format!(
                "the {} workspace of {run} is ending, so it is not started again",
                entry.role
            )));
        }
        let (pauses, _) = rounds(&entry);
        if pauses == 0 {
            return Ok(());
        }
        let vims = self.client()?;
        let step = Step::Start(pauses);
        let entry = self.owe(&run, entry, &step)?;
        match self.drive(vims, &run, &entry, &step)? {
            Came::Done => Ok(()),
            Came::Pending => Err(WorkerError::Unreachable(
                "the workspace's start is under way".into(),
            )),
            Came::NoAnswer(why) => Err(WorkerError::Unreachable(format!(
                "starting the workspace: {why}"
            ))),
            Came::Refused(refusal) if refusal.limit.is_some() => {
                self.again(&run, &entry, &step)?;
                Err(WorkerError::Unreachable(format!(
                    "the workspace's start waits: {}",
                    text::for_comment(&format!("Vims refused it: {refusal}"))
                )))
            }
            Came::Refused(refusal) => {
                let vims_id = entry
                    .vims_id
                    .as_deref()
                    .ok_or_else(|| no_vims_id(&run, entry.role))?;
                if vims
                    .show(vims_id)
                    .is_ok_and(|shown| shown.state == WorkspaceState::Running)
                {
                    let key = key(&run, entry.role, &step, entry.attempts[&step.to_string()]);
                    self.state.mark_done(workspace, &key);
                    return Ok(());
                }
                Err(WorkerError::Failed(text::for_comment(&format!(
                    "Vims refused the workspace's start: {refusal}"
                ))))
            }
            Came::Failed(why) => Err(WorkerError::Failed(format!(
                "the workspace's start failed: {why}"
            ))),
        }
    }

    /// Records that the workspace's sessions are to end, then carries that on.
    pub(super) fn end_sessions_of(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.owe_end(workspace, None)
    }

    /// Records the workspace's end and its `stop`, then carries them on.
    pub(super) fn keep_of(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.owe_end(workspace, Some(Step::Stop))
    }

    /// Records the workspace's end and its `remove`, then carries them on.
    pub(super) fn archive_of(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.owe_end(workspace, Some(Step::Remove))
    }

    /// Marks the workspace ending, with `then` owed at attempt 1 when the record holds none,
    /// written before anything is sent, and carries its end on. A workspace the records do not
    /// hold is not Foundry's, or has gone. What Vims answers is the carry-on's to keep: only a
    /// record that cannot be written, or a lost lease, is an error.
    fn owe_end(&self, workspace: WorkspaceId, then: Option<Step>) -> Result<(), WorkerError> {
        let Some((run, entry)) = self.located(workspace) else {
            return Ok(());
        };
        let then = then.map(|step| step.to_string());
        let owed = then
            .as_ref()
            .is_none_or(|step| entry.attempts.contains_key(step));
        if !entry.ending || !owed {
            self.write_entry(&run, entry.role, |e| {
                e.ending = true;
                if let Some(step) = then {
                    e.attempts.entry(step).or_insert(1);
                }
            })?;
        }
        self.end(&run, entry.role)
    }

    /// Carries on the end of every workspace of the records that is ending, as far as Vims
    /// lets it this pass. Called once a pass, under the lease guard; a lost lease sends nothing.
    pub fn tidy(&self) {
        if self.guard.check().is_err() {
            return;
        }
        let owed: Vec<(RunId, Role)> = self
            .snapshot()
            .iter()
            .flat_map(|host| {
                let HostRunBody::Vims(vims) = &host.body;
                vims.workspaces
                    .iter()
                    .filter(|w| ending(w))
                    .map(|w| (host.run.clone(), w.role))
                    .collect::<Vec<_>>()
            })
            .collect();
        for (run, role) in owed {
            if let Err(error) = self.end(&run, role) {
                tracing::warn!(
                    "factory: the end of the {role} workspace of {run} was not carried on: {error}"
                );
            }
        }
    }

    /// One carry-on of the end of the workspace of `role`: what runs in it cancelled, its stop
    /// when owed, then its removal when owed and nothing runs. What is still owed is kept for
    /// the status.
    fn end(&self, run: &RunId, role: Role) -> Result<(), WorkerError> {
        let Some(mut entry) = self.entry(run, role) else {
            return Ok(());
        };
        let workspace = workspace_id(run, role);
        let away = || {
            self.state.set_owed(workspace, Some(AWAY.to_owned()));
            Ok(())
        };
        let Ok(vims) = self.client() else {
            return away();
        };
        if entry.vims_id.is_none() {
            match self.made(vims, run, &entry) {
                Made::Named(vims_id) => {
                    entry = self.write_entry(run, role, |e| e.vims_id = Some(vims_id))?;
                }
                Made::Nothing => return self.let_go(run, role),
                Made::NoAnswer => return away(),
                Made::Unsettled(why) => {
                    self.state.set_owed(workspace, Some(why));
                    return Ok(());
                }
            }
        }
        let mut owed = Vec::new();
        match self.running(vims, run, &entry) {
            Err(()) => return away(),
            Ok(None) => {}
            Ok(Some(operation)) => {
                let step = Step::Cancel(operation);
                entry = self.owe(run, entry, &step)?;
                match self.drive(vims, run, &entry, &step)? {
                    Came::NoAnswer(_) => return away(),
                    Came::Done | Came::Pending => {
                        owed.push("what runs in it is being cancelled".to_owned());
                    }
                    Came::Refused(refusal) => {
                        entry = self.again(run, &entry, &step)?;
                        owed.push(text::for_comment(&format!(
                            "Vims refused to cancel what runs in it: {refusal}"
                        )));
                    }
                    Came::Failed(why) => {
                        entry = self.again(run, &entry, &step)?;
                        owed.push(format!("the cancel of what runs in it failed: {why}"));
                    }
                }
            }
        }
        let cancelling = !owed.is_empty();
        if entry.attempts.contains_key(&Step::Stop.to_string()) {
            match self.drive(vims, run, &entry, &Step::Stop)? {
                Came::Done => {}
                Came::Pending => owed.push("its stop is under way".to_owned()),
                Came::NoAnswer(_) => return away(),
                Came::Refused(_) if self.stopped(vims, &entry) => {
                    let attempt = entry.attempts[&Step::Stop.to_string()];
                    self.state
                        .mark_done(workspace, &key(run, role, &Step::Stop, attempt));
                }
                Came::Refused(refusal) => {
                    entry = self.again(run, &entry, &Step::Stop)?;
                    owed.push(text::for_comment(&format!(
                        "Vims refused its stop ({refusal}), which is sent again"
                    )));
                }
                Came::Failed(why) => {
                    entry = self.again(run, &entry, &Step::Stop)?;
                    owed.push(format!("its stop failed ({why}) and is sent again"));
                }
            }
        }
        if entry.attempts.contains_key(&Step::Remove.to_string()) {
            if cancelling {
                owed.push("its removal waits until nothing runs in it".to_owned());
            } else {
                match self.drive(vims, run, &entry, &Step::Remove)? {
                    Came::Done => return self.let_go(run, role),
                    Came::Refused(refusal) if refusal.code == "NOT_FOUND" => {
                        return self.let_go(run, role);
                    }
                    Came::Pending => owed.push("its removal is under way".to_owned()),
                    Came::NoAnswer(_) => return away(),
                    Came::Refused(refusal) => {
                        self.again(run, &entry, &Step::Remove)?;
                        owed.push(text::for_comment(&format!(
                            "Vims refused its removal ({refusal}), which is asked again each pass"
                        )));
                    }
                    Came::Failed(why) => {
                        self.again(run, &entry, &Step::Remove)?;
                        owed.push(format!(
                            "its removal failed ({why}) and is asked again each pass"
                        ));
                    }
                }
            }
        }
        self.state
            .set_owed(workspace, (!owed.is_empty()).then(|| owed.join("; ")));
        Ok(())
    }

    /// Whether Vims shows the workspace stopped, or no longer has it.
    fn stopped(&self, vims: &dyn Vims, entry: &VimsWorkspace) -> bool {
        let Some(vims_id) = entry.vims_id.as_deref() else {
            return false;
        };
        match vims.show(vims_id) {
            Ok(shown) => shown.state == WorkspaceState::Stopped,
            Err(VimsError::Refused { refusal, .. }) => refusal.code == "NOT_FOUND",
            Err(_) => false,
        }
    }

    /// The operation of the workspace's setup that still runs, if any: only the step under way
    /// can, since each step is sent once the one before it has finished. `Err` is no answer.
    fn running(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
    ) -> Result<Option<String>, ()> {
        let workspace = workspace_id(run, entry.role);
        if matches!(
            self.state.setup(workspace),
            SetupState::Done | SetupState::Failed { .. }
        ) {
            return Ok(None);
        }
        let Some(step) = steps_of(entry)
            .into_iter()
            .rev()
            .find(|step| entry.attempts.contains_key(&step.to_string()))
        else {
            return Ok(None);
        };
        let key = key(run, entry.role, &step, entry.attempts[&step.to_string()]);
        if self.state.is_done(workspace, &key) {
            return Ok(None);
        }
        let operation = match self.state.op(workspace, &key) {
            Some(operation) => operation,
            None => match vims.operations_by_key(&key) {
                Ok(found) => match found.into_iter().next() {
                    Some(operation) => {
                        self.state.keep_op(workspace, &key, &operation.id);
                        operation.id
                    }
                    // Vims never took it, and an ending workspace never sends it.
                    None => return Ok(None),
                },
                Err(_) => return Err(()),
            },
        };
        let runs = match vims.operation(&operation) {
            Ok(shown) => matches!(shown.state, OpState::Running | OpState::Other(_)),
            Err(VimsError::Refused { .. }) => false,
            Err(_) => return Err(()),
        };
        if !runs {
            // Ended, and an operation that has ended does not run again.
            self.state.mark_done(workspace, &key);
        }
        Ok(runs.then_some(operation))
    }

    /// The workspace a create whose answer named none made, found by the create's key.
    fn made(&self, vims: &dyn Vims, run: &RunId, entry: &VimsWorkspace) -> Made {
        let workspace = workspace_id(run, entry.role);
        let attempt = entry
            .attempts
            .get(&Step::Create.to_string())
            .copied()
            .unwrap_or(1);
        let key = key(run, entry.role, &Step::Create, attempt);
        let operation = match self.state.op(workspace, &key) {
            Some(operation) => operation,
            None => match vims.operations_by_key(&key) {
                Ok(found) => match found.into_iter().next() {
                    Some(operation) => {
                        self.state.keep_op(workspace, &key, &operation.id);
                        operation.id
                    }
                    None => return Made::Nothing,
                },
                Err(_) => return Made::NoAnswer,
            },
        };
        match vims.operation(&operation) {
            Ok(shown) => match (shown.workspace, shown.state) {
                (Some(vims_id), OpState::Finished) => {
                    self.state.mark_done(workspace, &key);
                    Made::Named(vims_id)
                }
                (Some(vims_id), _) => Made::Named(vims_id),
                (None, OpState::Failed | OpState::Cancelled) => Made::Nothing,
                (None, _) => Made::Unsettled(
                    "Vims has not said whether its create made a workspace".to_owned(),
                ),
            },
            Err(VimsError::Refused { .. }) => Made::Unsettled(
                "Vims no longer knows its create, so whether it made a workspace cannot be told"
                    .to_owned(),
            ),
            Err(_) => Made::NoAnswer,
        }
    }

    /// The workspace of `role` let go from the record: Vims has said it has gone, or that it
    /// never made it.
    fn let_go(&self, run: &RunId, role: Role) -> Result<(), WorkerError> {
        self.write(run, |vims| vims.workspaces.retain(|w| w.role != role))?;
        self.state.forget(workspace_id(run, role));
        Ok(())
    }
}

/// What a create whose answer named no workspace made.
enum Made {
    /// The workspace Vims names.
    Named(String),
    /// None: Vims never took the create, or it ended without one.
    Nothing,
    /// Vims gave no answer.
    NoAnswer,
    /// Vims answered, and whether a workspace was made cannot be told yet.
    Unsettled(String),
}
