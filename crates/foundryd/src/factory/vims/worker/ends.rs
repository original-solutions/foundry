//! The rest of a Vims workspace's life after its setup (P2c, V7 and V12, "How a run maps"):
//! `rest`, `wake`, `keep`, `end_sessions` and `archive`.
//!
//! Each is a keyed step, recorded in the run's `host_run` record before it is sent: `pause:<k>`
//! and `start:<k>` for the k-th pause and the start after it, `cancel:<operation>` for what
//! still runs, `stop` and `remove`. `keep` and `archive` only record what is owed (the
//! workspace's `stop`, or its `remove`) and carry it on once; what Vims has not yet done is
//! carried on again by [`VimsWorker::tidy`] each pass, by a new holder too, since the record
//! says what is owed. So a stop or a removal asked while Vims cannot be reached is sent on the
//! first pass that reaches it, and a run that goes stuck or is stopped does not wait on Vims.
//!
//! A workspace whose stop or removal is recorded is ending: it is never started again and sends
//! no further setup step. `end_sessions` alone cancels what runs and leaves the workspace live,
//! since P2 ends a workspace's sessions before it starts one there again. A remove is sent once
//! nothing runs in the workspace, and the record lets the workspace go only when Vims says it
//! has gone: a remove that timed out, or one answered with the workspace still there, is no
//! success, and a remove Vims refused is sent again under the next attempt, each pass, without
//! making the run stuck. Ending a turn is #362's, and the room a create or a start needs is
//! #364's.

use super::*;

/// What a workspace that is ending says it waits on before its first carry-on in this holder's
/// life.
const NOT_YET: &str = "its end has not been sent to Vims yet";

/// What a workspace that is ending waits on while Vims cannot be reached, before the reason.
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

/// Where a workspace's pauses and starts stand. `start:<k>` is the k-th start whatever caused
/// it, and a start sent for a workspace Vims put to sleep while a turn ran (`sleep_starts`) is no
/// wake: only the others end a rest of ours.
struct Rounds {
    /// The k of the newest `pause:<k>`.
    pauses: u32,
    /// How many starts were wakes.
    wakes: u32,
    /// The k of the newest `start:<k>` of any kind.
    newest: u32,
    /// The k of the newest wake, or 0.
    newest_wake: u32,
}

impl Rounds {
    fn of(entry: &VimsWorkspace) -> Self {
        let ks = |prefix: &str| -> Vec<u32> {
            entry
                .attempts
                .keys()
                .filter_map(|step| step.strip_prefix(prefix)?.parse().ok())
                .collect()
        };
        let starts = ks("start:");
        let wakes: Vec<u32> = starts
            .iter()
            .copied()
            .filter(|k| !entry.sleep_starts.contains(k))
            .collect();
        Rounds {
            pauses: ks("pause:").into_iter().max().unwrap_or(0),
            wakes: u32::try_from(wakes.len()).unwrap_or(u32::MAX),
            newest: starts.into_iter().max().unwrap_or(0),
            newest_wake: wakes.into_iter().max().unwrap_or(0),
        }
    }

    /// Whether a workspace is at rest: its pauses are ahead of its wakes.
    fn at_rest(&self) -> bool {
        self.pauses > self.wakes
    }
}

/// The key of `step` of the workspace of `entry` at the attempt the record holds.
fn key_at(run: &RunId, entry: &VimsWorkspace, step: &Step) -> Option<String> {
    let attempt = entry.attempts.get(&step.to_string())?;
    Some(key(run, entry.role, step, *attempt))
}

/// Whether a workspace Vims shows in `state` has had `step` done to it. A removal is never seen
/// in a workspace that is still there.
fn reached(step: &Step, state: &WorkspaceState) -> bool {
    match step {
        Step::Pause(_) => matches!(
            state,
            WorkspaceState::Paused | WorkspaceState::Asleep | WorkspaceState::Stopped
        ),
        Step::Start(_) => *state == WorkspaceState::Running,
        Step::Stop => *state == WorkspaceState::Stopped,
        _ => false,
    }
}

/// What the record's Vims id is needed for and missing.
fn no_vims_id(run: &RunId, role: Role) -> WorkerError {
    WorkerError::Failed(format!(
        "the record of {run} holds no Vims id for its {role} workspace"
    ))
}

impl VimsWorker<'_> {
    /// `step` of the workspace of `entry`, at the attempt the record holds: done already, seen
    /// through with `vims show` when Vims answered it with the workspace, its operation looked up
    /// by its key and read, or sent when Vims never took the key. Only a lost lease or a step the
    /// record does not hold is an error.
    fn drive(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
        step: &Step,
    ) -> Result<Came, WorkerError> {
        let workspace = workspace_id(run, entry.role);
        let key = key_at(run, entry, step).ok_or_else(|| {
            WorkerError::Failed(format!("the record of {run} has no attempt of {step}"))
        })?;
        if self.state.is_done(workspace, &key) {
            return Ok(Came::Done);
        }
        if self.state.is_shown(workspace, &key) {
            return Ok(self.by_show(vims, entry, workspace, &key, step));
        }
        let operation = match self.op_for(vims, workspace, &key) {
            Ok(Some(operation)) => operation,
            Ok(None) => return self.send_change(vims, run, entry, step, &key),
            // A lookup that cannot be read never allows a repeat. A change to the workspace
            // that Vims shows done is done, which sends nothing; anything else waits, since the
            // key may never have been sent.
            Err(error @ VimsError::Unknown { .. })
                if matches!(
                    step,
                    Step::Pause(_) | Step::Start(_) | Step::Stop | Step::Remove
                ) =>
            {
                return Ok(match self.by_show(vims, entry, workspace, &key, step) {
                    Came::Done => Came::Done,
                    // A workspace Vims no longer has: `end` settles a removal or a stop.
                    Came::Refused(refusal)
                        if refusal.code == "NOT_FOUND"
                            && matches!(step, Step::Remove | Step::Stop) =>
                    {
                        Came::Refused(refusal)
                    }
                    _ => Came::NoAnswer(said(&error)),
                });
            }
            Err(error) => return Ok(Came::NoAnswer(said(&error))),
        };
        Ok(match vims.operation(&operation) {
            Ok(shown) => self.came(workspace, &key, &shown),
            Err(VimsError::Refused { refusal, .. }) if refusal.code == "NOT_FOUND" => Came::Failed(
                format!("Vims no longer knows the operation of its {step} (key {key})"),
            ),
            Err(error) => Came::NoAnswer(said(&error)),
        })
    }

    /// What `operation` of the step under `key` says: done once it has finished. One that
    /// ended on quota, credit or a member's limit is refused for it, as if Vims had said so up
    /// front (V10), so a wake waits rather than fail.
    fn came(&self, workspace: WorkspaceId, key: &str, operation: &Operation) -> Came {
        match &operation.state {
            OpState::Running | OpState::Other(_) => Came::Pending,
            OpState::Finished => {
                self.state.mark_done(workspace, key);
                Came::Done
            }
            OpState::Failed | OpState::Cancelled => {
                let ended = format!("its operation ended {:?}", operation.state);
                let error = operation.error.as_deref();
                match error.map(|code| Refusal::new(code, ended.clone())) {
                    Some(refusal) if refusal.limit.is_some() => Came::Refused(refusal),
                    _ => Came::Failed(format!(
                        "{ended} ({})",
                        text::for_comment(error.unwrap_or("no error given"))
                    )),
                }
            }
        }
    }

    /// `step`, which Vims answered with the workspace, as `vims show` gives the workspace now:
    /// done once the workspace is in the change's end state.
    fn by_show(
        &self,
        vims: &dyn Vims,
        entry: &VimsWorkspace,
        workspace: WorkspaceId,
        key: &str,
        step: &Step,
    ) -> Came {
        let Some(vims_id) = entry.vims_id.as_deref() else {
            return Came::Pending;
        };
        match vims.show(vims_id) {
            Ok(shown) if reached(step, &shown.state) => {
                self.state.mark_done(workspace, key);
                Came::Done
            }
            Ok(_) => Came::Pending,
            // A workspace Vims no longer has is a refusal `end` settles: a removal is done, and
            // a stop is seen done by `stopped`.
            Err(VimsError::Refused { refusal, .. }) => Came::Refused(refusal),
            Err(error) => Came::NoAnswer(said(&error)),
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
            // A cancel answered with the workspace has nothing more to show.
            Ok(Change::Workspace(_)) if matches!(step, Step::Cancel(_)) => {
                self.state.mark_done(workspace, key);
                Came::Done
            }
            Ok(Change::Workspace(shown)) if reached(step, &shown.state) => {
                self.state.mark_done(workspace, key);
                Came::Done
            }
            // The workspace is not there yet: later passes see it through with `vims show`.
            Ok(Change::Workspace(_)) => {
                self.state.mark_shown(workspace, key);
                Came::Pending
            }
            Ok(Change::Done) => {
                self.state.mark_done(workspace, key);
                Came::Done
            }
            Err(VimsError::Refused { refusal, .. }) => Came::Refused(refusal),
            Err(error) => Came::NoAnswer(said(&error)),
        })
    }

    /// Writes `step` of the workspace at attempt 1 when the record holds no attempt of it, and
    /// answers the entry as it stands.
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
        let rounds = Rounds::of(&entry);
        let k = if rounds.at_rest() {
            rounds.pauses
        } else {
            rounds.pauses + 1
        };
        let step = Step::Pause(k);
        let entry = self.owe(&run, entry, &step)?;
        let failed = |what: String| {
            tracing::warn!(
                "factory: the {} workspace of {run} was not put at rest: {}",
                entry.role,
                text::for_comment(&what)
            );
            Ok(())
        };
        match self.drive(vims, &run, &entry, &step)? {
            Came::NoAnswer(why) => Err(WorkerError::Unreachable(format!(
                "putting the workspace at rest: {why}"
            ))),
            Came::Refused(refusal) => failed(format!("Vims refused it: {refusal}")),
            Came::Failed(why) => failed(why),
            Came::Done | Came::Pending => Ok(()),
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
        let rounds = Rounds::of(&entry);
        if rounds.pauses == 0 {
            return Ok(());
        }
        let vims = self.client()?;
        // The wake after a rest is the next start of the workspace, whatever the starts before
        // it were for; one awake already carries on the wake it has.
        let step = Step::Start(if rounds.at_rest() {
            rounds.newest + 1
        } else {
            rounds.newest_wake
        });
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
                    && let Some(key) = key_at(&run, &entry, &step)
                {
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

    /// Cancels what still runs in the workspace, and leaves it live: no stop or removal is
    /// recorded, so a session may be started in it again.
    pub(super) fn end_sessions_of(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        let Some((run, entry)) = self.located(workspace) else {
            return Ok(());
        };
        self.end(&run, entry.role)
    }

    /// Records the workspace's `stop`, then carries it on.
    pub(super) fn keep_of(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.owe_end(workspace, &Step::Stop)
    }

    /// Records the workspace's `remove`, then carries it on.
    pub(super) fn archive_of(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        self.owe_end(workspace, &Step::Remove)
    }

    /// Records `step` at attempt 1, written before anything is sent, and carries the end on
    /// once; one already owed is left to [`tidy`](Self::tidy), so a call asked again in a pass
    /// spends no second attempt. A workspace the records do not hold is not Foundry's, or has
    /// gone. What Vims answers is the carry-on's to keep: only a record that cannot be written,
    /// or a lost lease, is an error.
    fn owe_end(&self, workspace: WorkspaceId, step: &Step) -> Result<(), WorkerError> {
        let Some((run, entry)) = self.located(workspace) else {
            return Ok(());
        };
        if entry.attempts.contains_key(&step.to_string()) {
            return Ok(());
        }
        let role = entry.role;
        self.owe(&run, entry, step)?;
        self.end(&run, role)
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

    /// The workspaces that are ending, as the records stand now, each with what is still owed
    /// on it: `None` once every step asked has been done.
    pub fn to_remove(&self) -> Vec<HostWorkspace> {
        self.snapshot()
            .iter()
            .flat_map(|host| {
                let HostRunBody::Vims(vims) = &host.body;
                vims.workspaces
                    .iter()
                    .filter(|w| ending(w))
                    .map(|w| HostWorkspace {
                        kind: HostKind::Vims,
                        run: host.run.clone(),
                        name: workspace_name(&host.run, w.role),
                        waits_on: self
                            .state
                            .owed(workspace_id(&host.run, w.role))
                            .unwrap_or_else(|| Some(NOT_YET.to_owned())),
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// One carry-on of the end of the workspace of `role`: what runs in it cancelled, its stop
    /// when owed, then its removal when owed and nothing runs. What is still owed is kept for
    /// the status, with the reason when Vims gave no answer.
    fn end(&self, run: &RunId, role: Role) -> Result<(), WorkerError> {
        let Some(mut entry) = self.entry(run, role) else {
            return Ok(());
        };
        let workspace = workspace_id(run, role);
        let away = |why: &str| {
            self.state
                .set_owed(workspace, Some(format!("{AWAY} ({why})")));
            Ok(())
        };
        let vims = match self.client() {
            Ok(vims) => vims,
            Err(
                WorkerError::Unreachable(why)
                | WorkerError::Failed(why)
                | WorkerError::NotWritten(why),
            ) => return away(&why),
        };
        if entry.vims_id.is_none() {
            match self.made(vims, run, &entry) {
                Made::Named(vims_id) => {
                    entry = self.write_entry(run, role, |e| e.vims_id = Some(vims_id))?;
                }
                // Nothing to end: a workspace that is ending lets its record go.
                Made::Nothing if ending(&entry) => return self.let_go(run, role),
                Made::Nothing => return Ok(()),
                Made::NoAnswer(why) => return away(&why),
                Made::Unsettled(why) => {
                    self.state.set_owed(workspace, Some(why));
                    return Ok(());
                }
            }
        }
        let mut owed = Vec::new();
        match self.running(vims, run, &entry) {
            // V7's steps wait for nothing (P2c, "Keys"): the stop is still sent, and only the
            // removal waits until what runs in the workspace can be read.
            Err(why) => owed.push(format!(
                "whether its setup still runs cannot be read ({why}), so the workspace may still be running"
            )),
            Ok(None) => {}
            Ok(Some(operation)) => {
                let step = Step::Cancel(operation);
                entry = self.owe(run, entry, &step)?;
                match self.drive(vims, run, &entry, &step)? {
                    // As above: the stop is still sent, and the removal waits.
                    Came::NoAnswer(why) => owed.push(format!(
                        "the cancel of what runs in it has no answer to read ({why})"
                    )),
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
        // Something is being cancelled, or whether anything runs cannot be read.
        let may_run = !owed.is_empty();
        if entry.attempts.contains_key(&Step::Stop.to_string()) {
            match self.drive(vims, run, &entry, &Step::Stop)? {
                Came::Done => {}
                Came::Pending => owed.push("its stop is under way".to_owned()),
                // An owed removal is still sent: it ends the workspace whatever its stop did.
                Came::NoAnswer(why) => owed.push(format!("{AWAY} ({why})")),
                Came::Refused(_) if self.stopped(vims, &entry) => {
                    if let Some(key) = key_at(run, &entry, &Step::Stop) {
                        self.state.mark_done(workspace, &key);
                    }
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
            if may_run {
                owed.push("its removal waits until nothing runs in it".to_owned());
            } else {
                match self.drive(vims, run, &entry, &Step::Remove)? {
                    Came::Done => return self.let_go(run, role),
                    Came::Refused(refusal) if refusal.code == "NOT_FOUND" => {
                        return self.let_go(run, role);
                    }
                    Came::Pending => owed.push("its removal is under way".to_owned()),
                    Came::NoAnswer(why) => return away(&why),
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

    /// Whether Vims says it no longer has the workspace.
    fn gone(&self, vims: &dyn Vims, entry: &VimsWorkspace) -> bool {
        entry.vims_id.as_deref().is_some_and(|vims_id| {
            matches!(
                vims.show(vims_id),
                Err(VimsError::Refused { refusal, .. }) if refusal.code == "NOT_FOUND"
            )
        })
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
    /// can, since each step is sent once the one before it has finished. `Err` is no answer
    /// that can be read, with what Vims said.
    fn running(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
    ) -> Result<Option<String>, String> {
        let workspace = workspace_id(run, entry.role);
        if matches!(
            self.state.setup(workspace),
            SetupState::Done | SetupState::Failed { .. }
        ) {
            return Ok(None);
        }
        let Some(key) = steps_of(entry)
            .iter()
            .rev()
            .find_map(|step| key_at(run, entry, step))
        else {
            return Ok(None);
        };
        if self.state.is_done(workspace, &key) {
            return Ok(None);
        }
        let found = match self.op_for(vims, workspace, &key) {
            Ok(found) => found,
            // Nothing runs in a workspace Vims no longer has; any other answer is none.
            Err(VimsError::Unknown { .. }) if self.gone(vims, entry) => return Ok(None),
            Err(error) => return Err(said(&error)),
        };
        // Vims never took it, and an ending workspace never sends it.
        let Some(operation) = found else {
            return Ok(None);
        };
        let runs = match vims.operation(&operation) {
            Ok(shown) => matches!(shown.state, OpState::Running | OpState::Other(_)),
            Err(VimsError::Refused { .. }) => false,
            Err(error) => return Err(said(&error)),
        };
        if !runs {
            // Ended, and an operation that has ended does not run again.
            self.state.mark_done(workspace, &key);
        }
        Ok(runs.then_some(operation))
    }

    /// The workspace a create whose answer named none made, found by the create's key at the
    /// attempt the record holds; following refusals to later attempts is the takeover's (#365).
    /// A create that cannot be settled keeps its record, listed and holding back replacements,
    /// until Vims settles it (P2c "Keys").
    fn made(&self, vims: &dyn Vims, run: &RunId, entry: &VimsWorkspace) -> Made {
        let workspace = workspace_id(run, entry.role);
        let Some(key) = key_at(run, entry, &Step::Create) else {
            return Made::Nothing;
        };
        let operation = match self.op_for(vims, workspace, &key) {
            Ok(Some(operation)) => operation,
            Ok(None) => return Made::Nothing,
            Err(error) => return Made::NoAnswer(said(&error)),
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
            Err(error) => Made::NoAnswer(said(&error)),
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
    /// Vims gave no answer, with what it said.
    NoAnswer(String),
    /// Vims answered, and whether a workspace was made cannot be told yet.
    Unsettled(String),
}
