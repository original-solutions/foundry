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
//! making the run stuck. Ending the sessions also ends the newest turn (`end-turn:<n>`): the
//! end is recorded first, which stops any later launch, and the supervisor's processes are
//! ended by one command, or the workspace's one `stop` is owed when no supervisor id was
//! written.
//!
//! The room a create or a start needs (P2c, "Claiming") is counted here too: the vCPU of the
//! workspaces the records hold as running, which is every workspace but one whose create Vims
//! never took, one whose stop is done, and one at rest (its newest pause is done and no start
//! after it has been taken). What this holder cannot tell after a restart is looked up read-only
//! by its key, and what stays unknown counts as running.

use super::turns::{key_of, newest, probe_turn, turns_ending};
use super::*;
use crate::factory::vims::turns as scripts;
use crate::factory::vims::turns::Probe;

/// What a rest waits on while its pause has been taken and has not finished.
const PAUSE_UNDER_WAY: &str = "the build workspace's pause is under way";

/// How many times a pause that Vims refused or that failed is sent. After that nothing more is
/// sent, and the rest waits until Vims shows the workspace at rest.
const PAUSE_TRIES: u32 = 3;

/// What a create that was refused waits on for a run slot.
const NO_SLOT: &str = "no run slot is free to send the create again";

/// What a workspace that is ending says it waits on before its first carry-on in this holder's
/// life.
const NOT_YET: &str = "its end has not been sent to Vims yet";

/// What a workspace that is ending waits on while Vims cannot be reached, before the reason.
const AWAY: &str = "Vims cannot be reached, so the workspace may still be running";

/// What one change step came to, this pass.
pub(super) enum Came {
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
pub(super) struct Rounds {
    /// The k of the newest `pause:<k>`.
    pub pauses: u32,
    /// How many starts were wakes.
    pub wakes: u32,
    /// The k of the newest `start:<k>` of any kind.
    pub newest: u32,
    /// The k of the newest wake, or 0.
    pub newest_wake: u32,
}

impl Rounds {
    pub(super) fn of(entry: &VimsWorkspace) -> Self {
        let steps = || entry.attempts.keys().filter_map(|name| Step::parse(name));
        let starts: Vec<u32> = steps()
            .filter_map(|step| match step {
                Step::Start(k) => Some(k),
                _ => None,
            })
            .collect();
        let pauses = steps().filter_map(|step| match step {
            Step::Pause(k) => Some(k),
            _ => None,
        });
        let wakes: Vec<u32> = starts
            .iter()
            .copied()
            .filter(|k| !entry.sleep_starts.contains(k))
            .collect();
        Rounds {
            pauses: pauses.max().unwrap_or(0),
            wakes: u32::try_from(wakes.len()).unwrap_or(u32::MAX),
            newest: starts.into_iter().max().unwrap_or(0),
            newest_wake: wakes.into_iter().max().unwrap_or(0),
        }
    }

    /// Whether a workspace is at rest: its pauses are ahead of its wakes.
    pub(super) fn at_rest(&self) -> bool {
        self.pauses > self.wakes
    }
}

/// The attempt the record holds for `step`, 1 when it holds none.
pub(super) fn attempt_of(entry: &VimsWorkspace, step: &Step) -> u32 {
    entry.attempts.get(&step.to_string()).copied().unwrap_or(1)
}

/// The key of `step` of the workspace of `entry` at the attempt the record holds.
pub(super) fn key_at(run: &RunId, entry: &VimsWorkspace, step: &Step) -> Option<String> {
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
pub(super) fn no_vims_id(run: &RunId, role: Role) -> WorkerError {
    WorkerError::Failed(format!(
        "the record of {run} holds no Vims id for its {role} workspace"
    ))
}

impl VimsWorker<'_> {
    /// `step` of the workspace of `entry`, at the attempt the record holds: done already, seen
    /// through with `vims show` when Vims answered it with the workspace, its operation looked up
    /// by its key and read, or sent when Vims never took the key. Only a lost lease or a step the
    /// record does not hold is an error.
    pub(super) fn drive(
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
            Ok(shown) => self.came(workspace, &key, &shown, step),
            Err(VimsError::Refused { refusal, .. }) if refusal.code == "NOT_FOUND" => Came::Failed(
                format!("Vims no longer knows the operation of its {step} (key {key})"),
            ),
            Err(error) => Came::NoAnswer(said(&error)),
        })
    }

    /// What `operation` of the step under `key` says: done once it has finished. One that
    /// ended on quota, credit or a member's limit is refused for it, as if Vims had said so up
    /// front (V10), so a wake waits rather than fail.
    fn came(&self, workspace: WorkspaceId, key: &str, operation: &Operation, step: &Step) -> Came {
        match &operation.state {
            OpState::Running | OpState::Other(_) => Came::Pending,
            // The end of a turn is a command: one that exited with a failure has not ended it.
            OpState::Finished
                if matches!(step, Step::EndTurn(_)) && operation.exit_code != Some(0) =>
            {
                Came::Failed(format!(
                    "its command exited with {}",
                    operation
                        .exit_code
                        .map_or("no exit code".to_owned(), |code| format!("code {code}"))
                ))
            }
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
        self.sending(key);
        let vims_id = entry.vims_id.as_deref();
        let on = || vims_id.ok_or_else(|| no_vims_id(run, entry.role));
        let answer = match step {
            Step::Pause(_) => vims.pause(on()?, key),
            Step::Start(_) => vims.start(on()?, key),
            Step::Stop => vims.stop(on()?, key),
            Step::Remove => vims.remove(on()?, key),
            Step::Cancel(operation) => vims.cancel(operation, key),
            // The end of a turn is a command run in the workspace, keyed like any other step.
            Step::EndTurn(n) => vims
                .exec(
                    on()?,
                    &scripts::end_exec(&scripts::session_dir(session_id(run, entry.role)), *n),
                    key,
                )
                .map(Change::Operation),
            other => {
                return Err(WorkerError::Failed(format!(
                    "{other} is not a change the Vims worker sends"
                )));
            }
        };
        Ok(match answer {
            Ok(Change::Operation(operation)) => {
                self.state.keep_op(workspace, key, &operation.id);
                self.came(workspace, key, &operation, step)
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
            Err(error) => {
                // Vims may have taken the start: this pass counts the workspace as running.
                if matches!(step, Step::Start(_)) {
                    self.state
                        .unanswered(workspace, Unanswered::Start { pass: self.pass });
                }
                Came::NoAnswer(said(&error))
            }
        })
    }

    /// Writes `step` of the workspace at attempt 1 when the record holds no attempt of it, and
    /// answers the entry as it stands.
    pub(super) fn owe(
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
    pub(super) fn again(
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
    /// asked again of a workspace at rest sends nothing new. It answers `Ok` once the pause has
    /// finished, so a gate is made only on a pass that has seen it finish; a pause under way, and
    /// no answer from Vims, wait. A pause Vims refused or whose operation failed is done when
    /// Vims shows the workspace paused, asleep or stopped; otherwise it is sent again under the
    /// next attempt, at most [`PAUSE_TRIES`] times, and the rest waits.
    ///
    /// While the rest waits, the run waits on it, with the reason, so the Factory view says why
    /// its gate is not made; the wait counts toward `limits.minutes`, which ends a pause that
    /// never finishes. It ends once the pause has.
    pub(super) fn rest_of(&self, workspace: WorkspaceId) -> Result<(), WorkerError> {
        let Some((run, entry)) = self.located(workspace) else {
            return Ok(());
        };
        if ending(&entry) || entry.vims_id.is_none() {
            return Ok(());
        }
        let rested = self.pause(workspace, run.clone(), entry);
        match &rested {
            Ok(()) => self.state.clear_wait(workspace, self.now_ms()),
            Err(WorkerError::Unreachable(why)) => {
                self.state
                    .hold(workspace, &run, why, self.now(), self.now_ms(), false);
            }
            Err(_) => {}
        }
        rested
    }

    /// [`rest_of`](Self::rest_of)'s pause of the workspace, which exists and is not ending.
    fn pause(
        &self,
        workspace: WorkspaceId,
        run: RunId,
        entry: VimsWorkspace,
    ) -> Result<(), WorkerError> {
        let vims = self.client()?;
        let rounds = Rounds::of(&entry);
        let k = if rounds.at_rest() {
            rounds.pauses
        } else {
            rounds.pauses + 1
        };
        let step = Step::Pause(k);
        let entry = self.owe(&run, entry, &step)?;
        let not_done = |what: String| -> Result<(), WorkerError> {
            tracing::warn!(
                "factory: the {} workspace of {run} was not put at rest: {}",
                entry.role,
                text::for_comment(&what)
            );
            let shown = entry.vims_id.as_deref().map(|vims_id| vims.show(vims_id));
            match shown {
                Some(Ok(shown)) if reached(&step, &shown.state) => {
                    if let Some(key) = key_at(&run, &entry, &step) {
                        self.state.mark_done(workspace, &key);
                    }
                    return Ok(());
                }
                // No answer says nothing of the workspace: wait, and spend no attempt.
                Some(Err(error)) if !matches!(error, VimsError::Refused { .. }) => {
                    return Err(WorkerError::Unreachable(format!(
                        "putting the workspace at rest: {}",
                        said(&error)
                    )));
                }
                _ => {}
            }
            // Sent three times and still not resting: nothing more is sent. Later rests only
            // look at the workspace with `vims show`, and the gate waits until Vims shows it at
            // rest (P2c "Claiming": a gate is made only once the pause is seen to finish).
            if entry.attempts.get(&step.to_string()).copied().unwrap_or(1) >= PAUSE_TRIES {
                if let Some(key) = key_at(&run, &entry, &step) {
                    self.state.mark_shown(workspace, &key);
                }
                return Err(WorkerError::Unreachable(format!(
                    "Vims refused the build workspace's pause {PAUSE_TRIES} times, so the gate waits until Vims shows it at rest"
                )));
            }
            self.again(&run, &entry, &step)?;
            Err(WorkerError::Unreachable(
                "the build workspace's pause was refused and is sent again".into(),
            ))
        };
        match self.drive(vims, &run, &entry, &step)? {
            Came::NoAnswer(why) => Err(WorkerError::Unreachable(format!(
                "putting the workspace at rest: {why}"
            ))),
            Came::Refused(refusal) => not_done(format!("Vims refused it: {refusal}")),
            Came::Failed(why) => not_done(why),
            Came::Done => Ok(()),
            Came::Pending => Err(WorkerError::Unreachable(PAUSE_UNDER_WAY.into())),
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
        // A start Vims never took is sent only with the conditions and the room (P2c, "Claiming").
        self.may_start(vims, &run, &entry, &step)?;
        match self.drive(vims, &run, &entry, &step)? {
            Came::Done => {
                self.state.clear_wait(workspace, self.now_ms());
                // The session goes on: a gate it waited for, if any, no longer waits.
                self.state.end_gate_waits(&run, None, self.now_ms());
                Ok(())
            }
            Came::Pending => {
                self.state.clear_wait(workspace, self.now_ms());
                Err(WorkerError::Unreachable(
                    "the workspace's start is under way".into(),
                ))
            }
            Came::NoAnswer(why) => Err(WorkerError::Unreachable(format!(
                "starting the workspace: {why}"
            ))),
            Came::Refused(refusal)
                if matches!(
                    retry(&step, attempt_of(&entry, &step), &refusal),
                    Retry::Again
                ) =>
            {
                self.again(&run, &entry, &step)?;
                let reason = self.refusal_waits(workspace, &run, &refusal);
                Err(WorkerError::Unreachable(format!(
                    "the workspace's start waits: {reason}"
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

    /// Cancels what still runs in the workspace and ends its newest turn for good
    /// (`end-turn:<n>`): no turn is launched in it after that. No removal is recorded, and a stop
    /// only when the turn's processes cannot be ended otherwise. P2 ends a workspace's sessions
    /// before it starts one again only when its view shows none, and a Vims workspace with a
    /// turn always shows its session, so P2 adopts that session instead.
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
        // A workspace that is ending waits on no start or create.
        self.state.clear_wait(workspace, self.now_ms());
        self.state.create_settled(workspace);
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
                    .filter(|w| ending(w) || turns_ending(w))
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
        self.tidy_turns();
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
            Err(error) => return away(&error.into_reason()),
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
        // The turn's processes: ended before the stop, which is still sent whatever this owes.
        let mut turn_owed = Vec::new();
        entry = self.end_turn(vims, run, entry, &mut turn_owed)?;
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
        // A turn's processes that may still run hold the removal back, unless Vims shows the
        // workspace stopped, which ends them.
        let turn_runs = !turn_owed.is_empty() && !self.stopped(vims, &entry);
        owed.extend(turn_owed);
        if entry.attempts.contains_key(&Step::Remove.to_string()) {
            if may_run || turn_runs {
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

    /// Ends the workspace's newest turn, as far as Vims lets it this pass: records `end-turn:<n>`
    /// (from then on no turn is launched), and, only when Vims says the workspace runs and the
    /// turn's supervisor id was written, runs the script that signals the supervisor's
    /// descendants and its session and sees that none is left. A turn launched with no id written
    /// cannot be found that way: the workspace's one `stop` is owed instead. What is still owed
    /// is added to `owed`.
    fn end_turn(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: VimsWorkspace,
        owed: &mut Vec<String>,
    ) -> Result<VimsWorkspace, WorkerError> {
        let last = newest(&entry);
        if last == 0 || is_gate(entry.role) {
            return Ok(entry);
        }
        let step = Step::EndTurn(last);
        let mut entry = self.owe(run, entry, &step)?;
        let workspace = workspace_id(run, entry.role);
        let Some(end_key) = key_at(run, &entry, &step) else {
            return Ok(entry);
        };
        if self.state.is_done(workspace, &end_key) {
            return Ok(entry);
        }
        // The command is sent already, by this holder or an earlier one: it is carried on.
        let sent = match self.op_for(vims, workspace, &end_key) {
            Ok(found) => found.is_some(),
            Err(error) => {
                owed.push(format!(
                    "whether turn {last}'s end was sent cannot be read ({})",
                    said(&error)
                ));
                return Ok(entry);
            }
        };
        if !sent {
            match self.to_end(vims, run, &entry, last) {
                ToEnd::Nothing => {
                    self.state.mark_done(workspace, &end_key);
                    return Ok(entry);
                }
                ToEnd::Wait(why) => {
                    owed.push(why);
                    return Ok(entry);
                }
                ToEnd::Stop(why) => {
                    entry = self.owe(run, entry, &Step::Stop)?;
                    self.state.mark_done(workspace, &end_key);
                    owed.push(why);
                    return Ok(entry);
                }
                ToEnd::Processes => {}
            }
        }
        match self.drive(vims, run, &entry, &step)? {
            Came::Done => {}
            Came::Pending => owed.push(format!("turn {last}'s processes are being ended")),
            Came::NoAnswer(why) => owed.push(format!(
                "turn {last}'s processes may still run: its end has no answer to read ({why})"
            )),
            Came::Refused(refusal) => match retry(&step, attempt_of(&entry, &step), &refusal) {
                Retry::Again => {
                    entry = self.again(run, &entry, &step)?;
                    owed.push(text::for_comment(&format!(
                        "Vims refused to end turn {last}'s processes ({refusal}), which is sent again"
                    )));
                }
                Retry::Fail(why) => {
                    let why = format!("turn {last}'s processes were not ended: {why}");
                    entry = self.end_not_done(run, entry, &step, why, owed)?;
                }
            },
            Came::Failed(why) => {
                let why = format!("the end of turn {last}'s processes failed ({why})");
                entry = self.end_not_done(run, entry, &step, why, owed)?;
            }
        }
        Ok(entry)
    }

    /// An end of a turn that did not end its processes, for `why`, is not sent again ([`retry`]):
    /// the workspace's one `stop` is owed instead, which ends whatever still runs in it (P2c,
    /// `end_sessions`: what the end cannot find, `vims stop` ends), so a process the end cannot
    /// kill never holds back the removal.
    fn end_not_done(
        &self,
        run: &RunId,
        entry: VimsWorkspace,
        step: &Step,
        why: String,
        owed: &mut Vec<String>,
    ) -> Result<VimsWorkspace, WorkerError> {
        let entry = self.owe(run, entry, &Step::Stop)?;
        if let Some(key) = key_at(run, &entry, step) {
            self.state.mark_done(workspace_id(run, entry.role), &key);
        }
        owed.push(format!("{why}, so the workspace is stopped"));
        Ok(entry)
    }

    /// What there is to end of turn `last`: read from its launch's operation, whether the
    /// workspace runs, and one short `vims exec` that says whether a supervisor id was written.
    fn to_end(&self, vims: &dyn Vims, run: &RunId, entry: &VimsWorkspace, last: u32) -> ToEnd {
        let workspace = workspace_id(run, entry.role);
        let launch = key_of(run, entry, &Step::Turn(last));
        let operation = match self.op_for(vims, workspace, &launch) {
            // Vims never took it: nothing ran, and it is never sent now.
            Ok(None) => return ToEnd::Nothing,
            Ok(Some(operation)) => operation,
            Err(error) => {
                return ToEnd::Wait(format!(
                    "whether turn {last} was launched cannot be read ({})",
                    said(&error)
                ));
            }
        };
        let shown = match vims.operation(&operation) {
            Ok(shown) => shown,
            Err(VimsError::Refused { refusal, .. }) if refusal.code == "NOT_FOUND" => {
                return ToEnd::Stop(format!(
                    "Vims no longer knows turn {last}'s launch, so the workspace is stopped"
                ));
            }
            Err(error) => {
                return ToEnd::Wait(format!(
                    "turn {last}'s launch cannot be read ({})",
                    said(&error)
                ));
            }
        };
        match shown.state {
            // Not cancelled: the script may be making its folder as it is read.
            OpState::Running | OpState::Other(_) => {
                return ToEnd::Wait(format!("turn {last}'s launch is being settled"));
            }
            OpState::Failed | OpState::Cancelled if shown.exit_code.is_none() => {
                return ToEnd::Stop(format!(
                    "whether turn {last} was launched cannot be told, so the workspace is stopped"
                ));
            }
            _ => {}
        }
        let Some(vims_id) = entry.vims_id.as_deref() else {
            return ToEnd::Wait("the workspace's Vims id is not known".to_owned());
        };
        match vims.show(vims_id) {
            Ok(shown) if shown.state != WorkspaceState::Running => return ToEnd::Nothing,
            Ok(_) => {}
            Err(VimsError::Refused { refusal, .. }) if refusal.code == "NOT_FOUND" => {
                return ToEnd::Nothing;
            }
            Err(error) => {
                return ToEnd::Wait(format!(
                    "whether the workspace runs cannot be read ({})",
                    said(&error)
                ));
            }
        }
        let dir = scripts::session_dir(session_id(run, entry.role));
        match probe_turn(vims, &self.state, workspace, vims_id, &dir, last) {
            None => ToEnd::Wait(format!("turn {last}'s supervisor is being looked for")),
            Some(Probe::NoFolder) => ToEnd::Nothing,
            Some(Probe::NoPid) => ToEnd::Stop(format!(
                "turn {last} was launched with no supervisor id written, so the workspace is stopped"
            )),
            Some(Probe::Alive | Probe::Gone { .. }) => ToEnd::Processes,
        }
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
            Ok(Some(operation)) => {
                self.state.create_settled(workspace);
                operation
            }
            Ok(None) => {
                self.state.create_settled(workspace);
                return Made::Nothing;
            }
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
    /// never made it. The run keeps its excused spans: a resume removes the run's last workspace
    /// before it makes the next, in the same stint. The workspace's own wait ended, its span
    /// kept, when its end was owed ([`owe_end`](Self::owe_end)).
    fn let_go(&self, run: &RunId, role: Role) -> Result<(), WorkerError> {
        self.write(run, |vims| vims.workspaces.retain(|w| w.role != role))?;
        self.state.forget(workspace_id(run, role));
        Ok(())
    }
}

impl VimsWorker<'_> {
    /// Whether a pause or a stop has been done to the workspace: seen done already, or looked up
    /// by its key and read. Nothing is sent. What cannot be told is not done.
    fn change_done(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
        step: &Step,
    ) -> bool {
        let Some(key) = key_at(run, entry, step) else {
            return false;
        };
        let workspace = workspace_id(run, entry.role);
        if self.state.is_done(workspace, &key) {
            return true;
        }
        if self.state.is_shown(workspace, &key) {
            return matches!(self.by_show(vims, entry, workspace, &key, step), Came::Done);
        }
        match self.op_for(vims, workspace, &key) {
            Ok(Some(operation)) => vims
                .operation(&operation)
                .is_ok_and(|shown| matches!(self.came(workspace, &key, &shown, step), Came::Done)),
            _ => false,
        }
    }

    /// Whether Vims took the start `step` of the workspace: its key is known taken, or looked up
    /// and found. A lookup that cannot be read says yes, so the caller's own read of the key
    /// decides what to do.
    fn start_taken(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
        step: &Step,
    ) -> bool {
        let Some(key) = key_at(run, entry, step) else {
            return false;
        };
        let workspace = workspace_id(run, entry.role);
        if self.state.is_done(workspace, &key)
            || self.state.is_shown(workspace, &key)
            || self.state.op(workspace, &key).is_some()
        {
            return true;
        }
        !matches!(self.op_for(vims, workspace, &key), Ok(None))
    }

    /// Whether the workspace counts as running: its create was taken, it is not stopped, and it
    /// is not at rest.
    fn runs_now(&self, vims: &dyn Vims, run: &RunId, entry: &VimsWorkspace) -> bool {
        let workspace = workspace_id(run, entry.role);
        if let Some(known) = self.memo().running.get(&workspace) {
            return *known;
        }
        let runs = self.runs_now_asked(vims, run, entry);
        self.memo().running.insert(workspace, runs);
        runs
    }

    /// [`runs_now`](Self::runs_now) as Vims answers it, asked afresh.
    fn runs_now_asked(&self, vims: &dyn Vims, run: &RunId, entry: &VimsWorkspace) -> bool {
        let workspace = workspace_id(run, entry.role);
        let unanswered = match self.state.unanswered_of(workspace) {
            Some(Unanswered::Create) => entry.vims_id.is_none() && !ending(entry),
            Some(Unanswered::Start { pass }) => pass == self.pass,
            None => false,
        };
        if unanswered {
            return true;
        }
        if entry.vims_id.is_none() {
            let taken = key_at(run, entry, &Step::Create).is_some_and(|key| {
                self.state.op(workspace, &key).is_some()
                    || !matches!(self.op_for(vims, workspace, &key), Ok(None))
            });
            if !taken {
                return false;
            }
        }
        if entry.attempts.contains_key(&Step::Stop.to_string())
            && self.change_done(vims, run, entry, &Step::Stop)
        {
            return false;
        }
        // At rest once its newest pause is done, until the wake after it is taken.
        let rounds = Rounds::of(entry);
        if rounds.pauses > 0 && self.change_done(vims, run, entry, &Step::Pause(rounds.pauses)) {
            let started = rounds.wakes >= rounds.pauses
                && self.start_taken(vims, run, entry, &Step::Start(rounds.newest_wake));
            return started;
        }
        true
    }

    /// The vCPU of the workspaces the records hold as running, leaving out `exclude`: each at the
    /// gate template's machine when it is a gate's, else the build template's.
    fn used_vcpu(&self, vims: &dyn Vims, sizes: Sizes, exclude: Option<WorkspaceId>) -> u32 {
        let held: Vec<(RunId, VimsWorkspace)> = self
            .snapshot()
            .iter()
            .flat_map(|host| {
                let HostRunBody::Vims(vims) = &host.body;
                vims.workspaces
                    .iter()
                    .map(|w| (host.run.clone(), w.clone()))
                    .collect::<Vec<_>>()
            })
            .collect();
        held.iter()
            .filter(|(run, w)| Some(workspace_id(run, w.role)) != exclude)
            .filter(|(run, w)| self.runs_now(vims, run, w))
            .map(|(_, w)| {
                if is_gate(w.role) {
                    sizes.gate
                } else {
                    sizes.build
                }
            })
            .fold(0, u32::saturating_add)
    }

    /// Whether the vCPU limit leaves room for a machine of `vcpu`, counting every workspace but
    /// `exclude` that runs. `Err` is the reason it does not.
    pub(super) fn room_for(
        &self,
        vims: &dyn Vims,
        room: &Room,
        sizes: Sizes,
        vcpu: u32,
        exclude: Option<WorkspaceId>,
    ) -> Result<(), String> {
        room::room_left(room.vcpu_limit, self.used_vcpu(vims, sizes, exclude), vcpu)
    }

    /// Whether a step earlier in the pass's order than `turn` was held back for room this pass.
    pub(super) fn behind(&self, turn: Turn) -> bool {
        self.held_for_room.load(Ordering::SeqCst) < turn as u8
    }

    /// [`room_for`](Self::room_for) for a step of `turn`: it waits while an earlier step of the
    /// pass waits for room, and a step it holds back keeps later turns back.
    fn room_in_turn(
        &self,
        vims: &dyn Vims,
        room: &Room,
        sizes: Sizes,
        vcpu: u32,
        exclude: Option<WorkspaceId>,
        turn: Turn,
    ) -> Result<(), String> {
        if self.behind(turn) {
            return Err(HELD_FOR_ROOM.to_owned());
        }
        self.room_for(vims, room, sizes, vcpu, exclude)
            .inspect_err(|_| {
                self.held_for_room.fetch_min(turn as u8, Ordering::SeqCst);
            })
    }

    /// Notes Vims's refusal of the create or start of `workspace` as the run's wait when it is
    /// for quota, credit or a member's limit (V10), and answers the reason in Vims's words.
    pub(super) fn refusal_waits(
        &self,
        workspace: WorkspaceId,
        run: &RunId,
        refusal: &Refusal,
    ) -> String {
        let reason = text::for_comment(&format!("Vims refused it: {refusal}"));
        if let Some(limit) = refusal.limit {
            self.state
                .refuse(workspace, run, &reason, limit, self.now(), self.now_ms());
        }
        reason
    }

    /// Whether the create or start of `workspace` is held back, for its refusal for credit or a
    /// member's limit, until `feedback_seconds` have passed. A refusal for quota waits for room
    /// only.
    fn waiting_out(&self, workspace: WorkspaceId) -> bool {
        let Some(room) = &self.paced else {
            return false;
        };
        matches!(
            self.state.refusal(workspace),
            Some((limit, at)) if limit != Limit::Quota
                && room.now < at.saturating_add(room.retry_after)
        )
    }

    /// The conditions and the room for a create or a start of `workspace` of `run`, whose machine
    /// has `size` vCPU. A worker that is not paced has none. A wait is noted, and answered as the
    /// run's wait.
    pub(super) fn start_room(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        workspace: WorkspaceId,
        exclude: Option<WorkspaceId>,
        turn: Turn,
        size: impl Fn(&Sizes) -> u32,
    ) -> Result<(), WorkerError> {
        let Some(room) = &self.paced else {
            return Ok(());
        };
        // Only a hold for room is excused from `limits.minutes`: a condition that fails is not.
        let mut excuse = false;
        let checked = match &room.ready {
            Ok(sizes) => {
                excuse = true;
                self.room_in_turn(vims, room, *sizes, size(sizes), exclude, turn)
            }
            Err(why) => Err(why.reason().to_owned()),
        };
        checked.map_err(|why| {
            self.state
                .hold(workspace, run, &why, room.now, self.now_ms(), excuse);
            WorkerError::Unreachable(why)
        })
    }

    /// Whether the start `step` of the workspace is held back: it was never taken, and it has not
    /// waited out a refusal, or the conditions or the room fail. `Err` is the wait, noted.
    pub(super) fn may_start(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
        step: &Step,
    ) -> Result<(), WorkerError> {
        if self.paced.is_none() || self.start_taken(vims, run, entry, step) {
            return Ok(());
        }
        let workspace = workspace_id(run, entry.role);
        if self.waiting_out(workspace) {
            let why = "the workspace's start waits to be sent again after Vims refused it";
            // Excused only on a pass that found Vims ready: an outage or a failing condition
            // counts, interval or not.
            let ready = self.paced.as_ref().is_some_and(|room| room.ready.is_ok());
            self.state
                .hold(workspace, run, why, self.now(), self.now_ms(), ready);
            return Err(WorkerError::Unreachable(why.into()));
        }
        self.start_room(vims, run, workspace, Some(workspace), Turn::Wake, |sizes| {
            sizes.build
        })
    }

    /// Whether the retry of a create Vims refused is held back this pass, which notes the wait:
    /// the pass gave the run no slot, the interval after a refusal for credit or a member's limit
    /// has not passed, the conditions fail, or there is no room.
    pub(super) fn hold_retry(&self, vims: &dyn Vims, run: &RunId, workspace: WorkspaceId) -> bool {
        let Some(room) = &self.paced else {
            return false;
        };
        let granted = self
            .granted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(run);
        // The reason, and whether it is a hold for room, which `limits.minutes` leaves out.
        let why = if !granted {
            Some((NO_SLOT.to_owned(), false))
        } else if self.waiting_out(workspace) {
            // Excused only on a pass that found Vims ready, as in `may_start`.
            Some((
                "the create waits to be sent again after Vims refused it".to_owned(),
                room.ready.is_ok(),
            ))
        } else {
            match &room.ready {
                Err(why) => Some((why.reason().to_owned(), false)),
                Ok(sizes) => self
                    .room_in_turn(
                        vims,
                        room,
                        *sizes,
                        sizes.build,
                        Some(workspace),
                        Turn::Round,
                    )
                    .err()
                    .map(|why| (why, true)),
            }
        };
        match why {
            Some((why, excuse)) => {
                self.state
                    .hold(workspace, run, &why, room.now, self.now_ms(), excuse);
                true
            }
            None => false,
        }
    }

    /// Where `run` stands on this host, from the records and what this holder knows. Nothing is
    /// asked of Vims.
    pub(super) fn place_of(&self, run: &RunId) -> Option<HostPlace> {
        let entries: Vec<VimsWorkspace> = self
            .snapshot()
            .iter()
            .filter(|host| host.run == *run)
            .flat_map(|host| {
                let HostRunBody::Vims(vims) = &host.body;
                vims.workspaces.clone()
            })
            .collect();
        let ignored: HashSet<WorkspaceId> = entries
            .iter()
            .filter(|w| ending(w))
            .map(|w| workspace_id(run, w.role))
            .collect();
        let waits_on = self.state.waits_of(run, &ignored);
        let excused = self.state.excused(run, self.now_ms());
        if entries.is_empty() && waits_on.is_none() && excused.is_empty() {
            return None;
        }
        let mine = || entries.iter().filter(|w| !is_gate(w.role));
        let active = mine()
            .rev()
            .find(|w| !ending(w))
            .map_or_else(|| build_name(run), |w| workspace_name(run, w.role));
        let known = |w: &VimsWorkspace, step: &Step| {
            let workspace = workspace_id(run, w.role);
            key_at(run, w, step).is_some_and(|key| {
                self.state.is_done(workspace, &key) || self.state.is_shown(workspace, &key)
            })
        };
        let taken = |w: &VimsWorkspace, step: &Step| {
            let workspace = workspace_id(run, w.role);
            known(w, step)
                || key_at(run, w, step).is_some_and(|key| self.state.op(workspace, &key).is_some())
        };
        let rested = mine().any(|w| {
            let rounds = Rounds::of(w);
            rounds.pauses > 0
                && known(w, &Step::Pause(rounds.pauses))
                && !(rounds.wakes >= rounds.pauses && taken(w, &Step::Start(rounds.newest_wake)))
        });
        let slotless = mine().any(|w| {
            let workspace = workspace_id(run, w.role);
            !ending(w)
                && w.vims_id.is_none()
                && w.attempts
                    .get(&Step::Create.to_string())
                    .is_some_and(|a| *a > 1)
                && self.state.has_refusal(workspace)
                && self.state.unanswered_of(workspace) != Some(Unanswered::Create)
                && key_at(run, w, &Step::Create)
                    .is_some_and(|key| self.state.op(workspace, &key).is_none())
                && self.state.setup(workspace) == SetupState::Running
        });
        Some(HostPlace {
            workspace: active,
            waits_on,
            rested,
            slotless,
            excused,
        })
    }

    /// What this host says of the project this pass: a condition that fails, and the reason of a
    /// refusal some step waits on, or the standing of a create found with no slot after a restart.
    pub(super) fn state_of(&self) -> HostState {
        let refused = match &self.paced {
            Some(Room {
                ready: Err(NotReady::Refused(why)),
                ..
            }) => Some(why.clone()),
            _ => None,
        };
        let records = self.snapshot();
        let runs: Vec<RunId> = {
            let mut runs: Vec<RunId> = records.iter().map(|h| h.run.clone()).collect();
            runs.sort();
            runs
        };
        // A step waits on a refusal while its workspace is not ending.
        let waits = runs.iter().find_map(|run| {
            let live: Vec<WorkspaceId> = records
                .iter()
                .filter(|host| host.run == *run)
                .flat_map(|host| {
                    let HostRunBody::Vims(vims) = &host.body;
                    vims.workspaces
                        .iter()
                        .filter(|w| !ending(w))
                        .map(|w| workspace_id(run, w.role))
                        .collect::<Vec<_>>()
                })
                .collect();
            self.state.refused_reason(&live)
        });
        let unasked = match &self.paced {
            Some(Room {
                ready: Err(NotReady::Unasked(why)),
                ..
            }) => Some(why.clone()),
            _ => None,
        };
        HostState {
            refused,
            waits,
            unasked,
        }
    }
}

/// What a turn that is to end leaves to do.
enum ToEnd {
    /// Nothing ran, or nothing runs.
    Nothing,
    /// Something cannot be read yet: asked again next pass, with the words for the status.
    Wait(String),
    /// The turn cannot be found: the workspace is stopped, which ends whatever runs.
    Stop(String),
    /// The supervisor's id was written: its processes are ended by the command.
    Processes,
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
