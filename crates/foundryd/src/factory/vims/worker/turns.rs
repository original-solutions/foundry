//! A Vims run's turns (P2c, "How a run maps" → Messages, Turns and Session state).
//!
//! `start_session` and `send` write what a turn is launched with into the run's `host_run`
//! record (its line, its body, the model and the effort), then send `body:<n>` and `turn:<n>`,
//! each once under its key, so a holder that dies after Vims took a call finds it by the key and
//! one that dies before sends it once. What is still owed of the newest launch is carried on by
//! [`VimsWorker::tidy`] each pass. The turn is read by the view ([`read_session`]), once a
//! pass: its launch's operation, whether the workspace runs, and one short `vims exec` that says
//! whether the supervisor is there and whether a result is published. Nothing here orders
//! anything by time.

use foundry_proto::factory::{SessionTurn, VimsLaunch};
use foundry_proto::ids::ProjectId;
use foundry_proto::record::Session;
use foundry_proto::state::SessionState;

use super::ends::{Came, Rounds, key_at, no_vims_id};
use super::*;
use crate::factory::lifecycle::result_line::{ends_on_result_line, split_last_line};
use crate::factory::messages::{host_token_sentence, token_sentence};
use crate::factory::vims::turns as scripts;
use crate::factory::vims::turns::{Probe, TurnResult};
use crate::sessions::factory::BODY_PATH;

/// The name of the hold the holder renews while a turn runs.
const HOLD: &str = "foundry";

/// What this holder has settled of one turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TurnSeen {
    /// The supervisor has gone and a result is published.
    Ended(TurnResult),
    /// The supervisor has gone and nothing readable is published: the turn was lost.
    Lost,
    /// The launch ran, failed and left no folder: nothing was launched, and nothing is sent
    /// again. The words go through P2's comment rule.
    Refused(String),
}

/// What one pass read of one turn, kept per workspace in [`VimsState`].
#[derive(Debug, Default)]
pub(super) struct Turns {
    seen: BTreeMap<u32, TurnSeen>,
    /// The operation of a probe that was sent and not yet read, by turn.
    probes: HashMap<u32, String>,
    /// The operation of a read of a result file that was sent and not yet read, by turn.
    reads: HashMap<u32, String>,
    /// This pass's read found the workspace put to sleep with a turn unfinished.
    asleep: bool,
    /// This pass's read found a turn launching or running in a workspace that runs.
    running: bool,
}

impl VimsState {
    fn turns<R>(&self, workspace: WorkspaceId, f: impl FnOnce(&mut Turns) -> R) -> R {
        let mut inner = self.lock();
        f(&mut inner.workspaces.entry(workspace).or_default().turns)
    }

    pub(super) fn turn_seen(&self, workspace: WorkspaceId, n: u32) -> Option<TurnSeen> {
        self.turns(workspace, |t| t.seen.get(&n).cloned())
    }

    pub(super) fn see_turn(&self, workspace: WorkspaceId, n: u32, seen: TurnSeen) {
        self.turns(workspace, |t| {
            t.seen.insert(n, seen);
        });
    }

    fn set_op(&self, workspace: WorkspaceId, n: u32, read: bool, op: Option<String>) {
        self.turns(workspace, |t| {
            let held = if read { &mut t.reads } else { &mut t.probes };
            match op {
                Some(op) => held.insert(n, op),
                None => held.remove(&n),
            };
        });
    }

    fn get_op(&self, workspace: WorkspaceId, n: u32, read: bool) -> Option<String> {
        self.turns(workspace, |t| {
            let held = if read { &t.reads } else { &t.probes };
            held.get(&n).cloned()
        })
    }

    fn set_flags(&self, workspace: WorkspaceId, running: bool, asleep: bool) {
        self.turns(workspace, |t| {
            t.running = running;
            t.asleep = asleep;
        });
    }

    fn flags(&self, workspace: WorkspaceId) -> (bool, bool) {
        self.turns(workspace, |t| (t.running, t.asleep))
    }
}

/// The number of the newest turn the record holds a `turn:<n>` for: 0 when none.
pub(super) fn newest(entry: &VimsWorkspace) -> u32 {
    entry
        .attempts
        .keys()
        .filter_map(|step| step.strip_prefix("turn:")?.parse().ok())
        .max()
        .unwrap_or(0)
}

/// Whether the record says the workspace's turns are to end: from then on no turn is launched.
fn turn_ending(entry: &VimsWorkspace) -> bool {
    entry
        .attempts
        .keys()
        .any(|step| step.starts_with("end-turn:"))
}

/// The key of `step` at the attempt the record holds, or attempt 1.
fn key_of(run: &RunId, entry: &VimsWorkspace, step: &Step) -> String {
    key_at(run, entry, step).unwrap_or_else(|| key(run, entry.role, step, 1))
}

/// `text` as it reaches an event or a comment: through P2's rule for comments, with the result
/// line read first, from the text as it came, and left as it is.
fn hidden(text: &str) -> String {
    match split_last_line(text) {
        Some((before, last)) if ends_on_result_line(text) => {
            if before.trim().is_empty() {
                last.to_owned()
            } else {
                format!("{}\n{last}", text::for_comment(before))
            }
        }
        _ => text::for_comment(text),
    }
}

/// A result as the run reads it: an error with no denied permission is a turn that will not be
/// written (an interruption); anything else is its text and, for a denial, the question.
fn text_of(n: u32, result: &TurnResult) -> Result<TurnText, WorkerError> {
    if result.error && result.denied.is_empty() {
        return Err(WorkerError::NotWritten(format!(
            "turn {n} ended in an error"
        )));
    }
    Ok(TurnText {
        message: hidden(&result.result),
        question: (!result.denied.is_empty()).then(|| text::for_comment(&result.denied.join("; "))),
    })
}

/// A probe of turn `n`, sent now or read from the one still running: what it printed. `None` is
/// no answer yet, or none that can be read: the next pass asks again.
pub(super) fn probe_turn(
    vims: &dyn Vims,
    state: &VimsState,
    workspace: WorkspaceId,
    vims_id: &str,
    dir: &str,
    n: u32,
) -> Option<Probe> {
    let op = match state.get_op(workspace, n, false) {
        Some(op) => op,
        None => {
            let sent = vims.run(vims_id, &scripts::probe_exec(dir, n)).ok()?;
            state.set_op(workspace, n, false, Some(sent.id.clone()));
            sent.id
        }
    };
    let shown = vims.operation(&op).ok()?;
    match shown.state {
        OpState::Running | OpState::Other(_) => None,
        OpState::Finished if shown.exit_code == Some(0) => {
            state.set_op(workspace, n, false, None);
            Probe::read(&vims.operation_logs(&op).ok()?)
        }
        _ => {
            state.set_op(workspace, n, false, None);
            None
        }
    }
}

/// What one pass found of the newest turn of a workspace.
#[derive(Debug)]
pub(super) struct Seen {
    pub session: SessionId,
    pub state: SessionState,
    pub turn: SessionTurn,
    pub refused: Option<String>,
    pub record: Record<Session>,
}

/// The session of the workspace of `role` of `run` as the run reads it, with `vims` the one
/// read of Vims this pass makes (`None` when it does not answer): the newest turn settled as far
/// as Vims says, from what this holder knows of it otherwise. `None` for a workspace with no
/// turn, a gate's, and one that is ending.
pub(super) fn read_session(
    vims: Option<&dyn Vims>,
    state: &VimsState,
    host: &HostRun,
    entry: &VimsWorkspace,
    project: ProjectId,
    me: MachineId,
) -> Option<Seen> {
    let run = &host.run;
    let n = newest(entry);
    if is_gate(entry.role) || ending(entry) || n == 0 {
        return None;
    }
    let workspace = workspace_id(run, entry.role);
    let session = session_id(run, entry.role);
    state.set_flags(workspace, false, false);
    let settled = match state.turn_seen(workspace, n) {
        Some(seen) => Some(seen),
        None => vims.and_then(|vims| settle(vims, state, run, entry, n)),
    };
    let (shown, turn, question, refused) = match &settled {
        Some(TurnSeen::Ended(result)) if !result.denied.is_empty() => {
            (SessionState::WaitingForYou, n, true, None)
        }
        Some(TurnSeen::Ended(result)) if result.error => (SessionState::Failed, n - 1, false, None),
        Some(TurnSeen::Lost) => (SessionState::Failed, n - 1, false, None),
        Some(TurnSeen::Ended(_)) => (SessionState::Idle, n, false, None),
        Some(TurnSeen::Refused(why)) => (SessionState::Working, n - 1, false, Some(why.clone())),
        None => (SessionState::Working, n - 1, false, None),
    };
    Some(Seen {
        session,
        state: shown,
        turn: SessionTurn {
            session,
            workspace,
            project,
            turn: u64::from(turn),
            prompts: u64::from(n),
            question,
        },
        refused,
        record: Record {
            owner: me,
            version: host.generation,
            deleted: false,
            body: Session {
                id: session,
                workspace,
                terminal: setup_terminal(run, entry.role),
                model: entry.model.clone().unwrap_or_default(),
                state: shown,
                name: None,
            },
        },
    })
}

/// Settles turn `n` as far as Vims says this pass, and notes what the holder has to do about
/// it: that a turn runs (its workspace is kept awake) or that its workspace sleeps (it is
/// started again). `None` is a turn still working, or one that cannot be told yet.
fn settle(
    vims: &dyn Vims,
    state: &VimsState,
    run: &RunId,
    entry: &VimsWorkspace,
    n: u32,
) -> Option<TurnSeen> {
    let workspace = workspace_id(run, entry.role);
    let key = key_of(run, entry, &Step::Turn(n));
    let op = op_by_key(vims, state, workspace, &key).ok()??;
    let launched = vims.operation(&op).ok()?;
    if matches!(launched.state, OpState::Running | OpState::Other(_)) {
        state.set_flags(workspace, true, false);
        return None;
    }
    let vims_id = entry.vims_id.as_deref()?;
    match vims.show(vims_id).ok()?.state {
        WorkspaceState::Running => {}
        // Put to sleep by Vims, and not by our own pause: the holder starts it again.
        WorkspaceState::Paused | WorkspaceState::Asleep => {
            if !Rounds::of(entry).at_rest() && !turn_ending(entry) {
                state.set_flags(workspace, false, true);
            }
            return None;
        }
        _ => return None,
    }
    let dir = scripts::session_dir(session_id(run, entry.role));
    match probe_turn(vims, state, workspace, vims_id, &dir, n)? {
        Probe::Alive => {
            state.set_flags(workspace, true, false);
            None
        }
        // A reservation with no process id is waited on.
        Probe::NoPid => None,
        Probe::NoFolder => {
            let ran = matches!(
                launched.state,
                OpState::Finished | OpState::Failed | OpState::Cancelled
            );
            let code = launched.exit_code.filter(|code| *code != 0)?;
            // Nothing was launched and the script said why: a result, never run again.
            if !ran {
                return None;
            }
            let logs = vims
                .operation_logs(&op)
                .map(|logs| text::for_comment(&logs))
                .unwrap_or_default();
            let why = if logs.trim().is_empty() {
                format!("turn {n} was not launched: its script exited with code {code}")
            } else {
                logs
            };
            let seen = TurnSeen::Refused(why);
            state.see_turn(workspace, n, seen.clone());
            Some(seen)
        }
        Probe::Gone { result } => {
            let seen = result
                .as_deref()
                .and_then(TurnResult::read)
                .map_or(TurnSeen::Lost, TurnSeen::Ended);
            state.see_turn(workspace, n, seen.clone());
            Some(seen)
        }
    }
}

/// What the carry-on of one launch step found.
enum Launching {
    /// Vims has the operation of the step.
    Op(String),
    /// No answer yet: tried again next pass.
    Wait,
    /// Vims refused the step: it is never sent again.
    Refused(String),
}

impl VimsWorker<'_> {
    /// The session of `session`'s workspace in the newest records.
    fn session_entry(&self, session: SessionId) -> Option<(RunId, VimsWorkspace)> {
        self.find_held(|run, w| session_id(run, w.role) == session)
    }

    /// Starts the session of a workspace: its body and turn 1, recorded before either is sent.
    /// A start asked again is answered with the same session and sends nothing new.
    pub(super) fn start_session_of(
        &self,
        workspace: WorkspaceId,
        start: FactoryStart,
        first: Message,
    ) -> Result<SessionId, WorkerError> {
        let Some((run, entry)) = self.located(workspace) else {
            return Err(WorkerError::Failed(
                "the Vims worker holds no such workspace".into(),
            ));
        };
        let session = session_id(&run, entry.role);
        if is_gate(entry.role) {
            return Err(WorkerError::Failed(
                "a gate workspace has no session".into(),
            ));
        }
        if ending(&entry) {
            return Err(WorkerError::Failed(format!(
                "the {} workspace of {run} is ending, so no session is started",
                entry.role
            )));
        }
        let vims = self.client()?;
        if entry.attempts.contains_key("turn:1") {
            self.carry_launch(vims, &run, &entry)?;
            return Ok(session);
        }
        if first.body.is_some() && !first.line.contains(BODY_PATH) {
            return Err(WorkerError::Failed(
                "the first message has a body and its line names no file".into(),
            ));
        }
        let line = first
            .line
            .replace(BODY_PATH, &scripts::body_path(session, 1));
        let body = first.body.map(|body| {
            body.replacen(
                &token_sentence(&start.login),
                &host_token_sentence(HostKind::Vims, &start.login),
                1,
            )
        });
        let has_body = body.is_some();
        let written = self.write_entry(&run, entry.role, |e| {
            e.model = Some(start.model);
            e.effort = Some(start.effort);
            e.launch = Some(VimsLaunch {
                turn: 1,
                line,
                body,
            });
            if has_body {
                e.attempts.insert(Step::Body(1).to_string(), 1);
            }
            e.attempts.insert(Step::Turn(1).to_string(), 1);
        })?;
        self.carry_launch(vims, &run, &written)?;
        Ok(session)
    }

    /// Sends the next turn: its body when the message has one, then `claude --resume`, once per
    /// ledger message. Refused unless the turn before has ended with a result.
    pub(super) fn send_of(
        &self,
        session: SessionId,
        message: Message,
        only_if_prompts: Option<u64>,
    ) -> Result<u64, SendRefused> {
        let failed = |reason: String| SendRefused::Failed {
            reason,
            prompts: None,
        };
        let Some((run, entry)) = self.session_entry(session) else {
            return Err(SendRefused::NoSuchSession);
        };
        let last = newest(&entry);
        // Stop was asked, or the sessions ended: no further turn is launched.
        if ending(&entry) || last == 0 || turn_ending(&entry) {
            return Err(SendRefused::NoSuchSession);
        }
        if only_if_prompts.is_some_and(|count| u64::from(last) > count) {
            return Err(SendRefused::CountRose {
                now: u64::from(last),
            });
        }
        let workspace = workspace_id(&run, entry.role);
        if !matches!(
            self.state.turn_seen(workspace, last),
            Some(TurnSeen::Ended(_))
        ) {
            return Err(SendRefused::NotIdle);
        }
        if message.body.is_some() && !message.line.contains(BODY_PATH) {
            return Err(SendRefused::BodyWithoutPath);
        }
        let vims = self.client().map_err(|e| failed(e.to_string()))?;
        let (Some(_), Some(_)) = (&entry.model, &entry.effort) else {
            return Err(failed(
                "the record holds no model or effort for the session's turns".into(),
            ));
        };
        let claude = match &entry.session {
            Some(id) => id.clone(),
            None => self
                .claude_session(vims, &run, &entry)
                .map_err(|e| failed(e.to_string()))?,
        };
        let next = last + 1;
        let line = message
            .line
            .replace(BODY_PATH, &scripts::body_path(session, next));
        let has_body = message.body.is_some();
        let written = self
            .write_entry(&run, entry.role, |e| {
                e.session = Some(claude);
                e.launch = Some(VimsLaunch {
                    turn: next,
                    line,
                    body: message.body,
                });
                if has_body {
                    e.attempts.insert(Step::Body(next).to_string(), 1);
                }
                e.attempts.insert(Step::Turn(next).to_string(), 1);
            })
            .map_err(|e| failed(e.to_string()))?;
        self.carry_launch(vims, &run, &written)
            .map_err(|e| failed(e.to_string()))?;
        Ok(u64::from(last))
    }

    /// Claude Code's own session id: turn 1's result gives it.
    fn claude_session(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
    ) -> Result<String, WorkerError> {
        let workspace = workspace_id(run, entry.role);
        let result = match self.state.turn_seen(workspace, 1) {
            Some(TurnSeen::Ended(result)) => result,
            _ => self.read_result(vims, run, entry, 1)?,
        };
        result.session.ok_or_else(|| {
            WorkerError::Failed("turn 1's result holds no Claude Code session id".into())
        })
    }

    /// The result of turn `n` read from its file with a short `vims exec`: sent now or read
    /// from the one still running. No answer yet, a result that is not there and a read that
    /// cannot be read are all [`WorkerError::Unreachable`]: they decide nothing.
    fn read_result(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
        n: u32,
    ) -> Result<TurnResult, WorkerError> {
        let workspace = workspace_id(run, entry.role);
        let wait =
            |why: &str| WorkerError::Unreachable(format!("reading turn {n}'s result: {why}"));
        let vims_id = entry
            .vims_id
            .as_deref()
            .ok_or_else(|| no_vims_id(run, entry.role))?;
        let dir = scripts::session_dir(session_id(run, entry.role));
        let op = match self.state.get_op(workspace, n, true) {
            Some(op) => op,
            None => {
                let sent = vims
                    .run(vims_id, &scripts::read_exec(&dir, n))
                    .map_err(|e| wait(&said(&e)))?;
                self.state.set_op(workspace, n, true, Some(sent.id.clone()));
                sent.id
            }
        };
        let shown = vims.operation(&op).map_err(|e| wait(&said(&e)))?;
        match shown.state {
            OpState::Running | OpState::Other(_) => Err(wait("it is still running")),
            OpState::Finished if shown.exit_code == Some(0) => {
                self.state.set_op(workspace, n, true, None);
                let logs = vims.operation_logs(&op).map_err(|e| wait(&said(&e)))?;
                TurnResult::read(&logs).ok_or_else(|| wait("what it printed is no result"))
            }
            _ => {
                self.state.set_op(workspace, n, true, None);
                Err(wait("no result is published"))
            }
        }
    }

    /// Turn `n` of `session`: its final message, with the rule for comments applied after the
    /// result line was read, and the question a denied permission is.
    pub(super) fn turn_of(&self, session: SessionId, n: u64) -> Result<TurnText, WorkerError> {
        let Some((run, entry)) = self.session_entry(session) else {
            return Err(WorkerError::Failed(
                "the Vims worker holds no such session".into(),
            ));
        };
        let last = newest(&entry);
        let n = u32::try_from(n)
            .ok()
            .filter(|n| (1..=last).contains(n))
            .ok_or_else(|| WorkerError::Failed(format!("turn {n} was not launched")))?;
        let workspace = workspace_id(&run, entry.role);
        match self.state.turn_seen(workspace, n) {
            Some(TurnSeen::Ended(result)) => return text_of(n, &result),
            Some(TurnSeen::Lost) => {
                return Err(WorkerError::NotWritten(format!(
                    "turn {n}'s process ended with no result"
                )));
            }
            Some(TurnSeen::Refused(why)) => {
                return Err(WorkerError::Failed(format!(
                    "turn {n} was not launched: {why}"
                )));
            }
            None => {}
        }
        let vims = self.client()?;
        let result = self.read_result(vims, &run, &entry, n)?;
        self.state
            .see_turn(workspace, n, TurnSeen::Ended(result.clone()));
        text_of(n, &result)
    }

    /// Carries on the launch the record holds, as far as Vims lets it this pass: the body, then
    /// the turn, each found by its key before it is sent, so a call is sent once. Nothing is
    /// sent once the turns are to end. Only a lost lease or a record that cannot be written is
    /// an error; what Vims says is kept for the next pass.
    pub(super) fn carry_launch(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
    ) -> Result<(), WorkerError> {
        let Some(launch) = entry.launch.clone() else {
            return Ok(());
        };
        let n = launch.turn;
        if ending(entry) || turn_ending(entry) {
            return Ok(());
        }
        let workspace = workspace_id(run, entry.role);
        if matches!(
            self.state.turn_seen(workspace, n),
            Some(TurnSeen::Refused(_))
        ) {
            return Ok(());
        }
        let Some(vims_id) = entry.vims_id.as_deref() else {
            return Ok(());
        };
        let dir = scripts::session_dir(session_id(run, entry.role));
        if let Some(body) = &launch.body {
            let key = key_of(run, entry, &Step::Body(n));
            let exec = scripts::body_exec(&dir, n, body);
            let op = match self.launch_op(vims, workspace, vims_id, &key, &exec)? {
                Launching::Op(op) => op,
                Launching::Wait => return Ok(()),
                Launching::Refused(why) => {
                    self.state.see_turn(workspace, n, TurnSeen::Refused(why));
                    return Ok(());
                }
            };
            let shown = match vims.operation(&op) {
                Ok(shown) => shown,
                Err(error) => {
                    tracing::warn!(
                        "factory: the body of turn {n} of {run} was not read: {}",
                        said(&error)
                    );
                    return Ok(());
                }
            };
            match shown.state {
                OpState::Running | OpState::Other(_) => return Ok(()),
                OpState::Finished if shown.exit_code == Some(0) => {
                    self.write_entry(run, entry.role, |e| {
                        if let Some(held) = e.launch.as_mut().filter(|held| held.turn == n) {
                            held.body = None;
                        }
                    })?;
                }
                _ => {
                    let logs = vims
                        .operation_logs(&op)
                        .map(|logs| text::for_comment(&logs))
                        .unwrap_or_default();
                    let why = if logs.trim().is_empty() {
                        format!("the body of turn {n} could not be written")
                    } else {
                        logs
                    };
                    self.state.see_turn(workspace, n, TurnSeen::Refused(why));
                    return Ok(());
                }
            }
        }
        let key = key_of(run, entry, &Step::Turn(n));
        // Sent already, by this holder or an earlier one: the view reads it.
        if self.state.op(workspace, &key).is_some() {
            return Ok(());
        }
        let (Some(model), Some(effort)) = (&entry.model, &entry.effort) else {
            return Ok(());
        };
        let resume = if n > 1 {
            entry.session.as_deref()
        } else {
            None
        };
        if n > 1 && resume.is_none() {
            return Ok(());
        }
        let checkout = match self.checkout_path(vims, workspace) {
            Ok(Ok(path)) => path,
            Ok(Err(why)) => {
                tracing::warn!(
                    "factory: turn {n} of {run} was not launched: {}",
                    text::for_comment(&why)
                );
                return Ok(());
            }
            Err(error) => {
                tracing::warn!("factory: turn {n} of {run} was not launched: {error}");
                return Ok(());
            }
        };
        let exec = scripts::launch_exec(&dir, n, &checkout, model, effort, resume, &launch.line);
        if let Launching::Refused(why) = self.launch_op(vims, workspace, vims_id, &key, &exec)? {
            self.state.see_turn(workspace, n, TurnSeen::Refused(why));
        }
        Ok(())
    }

    /// The operation of `key`: the one Vims took (found by the key), or the call sent now. A
    /// call Vims refused is never sent under another attempt: it is `Refused`.
    fn launch_op(
        &self,
        vims: &dyn Vims,
        workspace: WorkspaceId,
        vims_id: &str,
        key: &str,
        exec: &Exec,
    ) -> Result<Launching, WorkerError> {
        match op_by_key(vims, &self.state, workspace, key) {
            Ok(Some(op)) => return Ok(Launching::Op(op)),
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(
                    "factory: a turn's call could not be looked up: {}",
                    said(&error)
                );
                return Ok(Launching::Wait);
            }
        }
        self.guard
            .check()
            .map_err(|lost| WorkerError::Failed(lost.to_string()))?;
        Ok(match vims.exec(vims_id, exec, key) {
            Ok(operation) => {
                self.state.keep_op(workspace, key, &operation.id);
                Launching::Op(operation.id)
            }
            Err(error @ VimsError::Refused { .. }) => Launching::Refused(said(&error)),
            Err(error) => {
                tracing::warn!("factory: a turn's call was not answered: {}", said(&error));
                Launching::Wait
            }
        })
    }

    /// What a pass owes the workspaces' turns, under the lease guard: the launch still owed, the
    /// hold of a workspace whose turn runs, a workspace Vims put to sleep with a turn unfinished,
    /// and Claude Code's session id once turn 1 has reported it.
    pub(super) fn tidy_turns(&self) {
        let held: Vec<(RunId, Role)> = self
            .snapshot()
            .iter()
            .flat_map(|host| {
                let HostRunBody::Vims(vims) = &host.body;
                vims.workspaces
                    .iter()
                    .filter(|w| !is_gate(w.role) && newest(w) > 0 && !ending(w))
                    .map(|w| (host.run.clone(), w.role))
                    .collect::<Vec<_>>()
            })
            .collect();
        let Ok(vims) = self.client() else {
            return;
        };
        for (run, role) in held {
            if let Err(error) = self.tidy_turn(vims, &run, role) {
                tracing::warn!(
                    "factory: the turn of the {role} workspace of {run} was not carried on: {error}"
                );
            }
        }
    }

    fn tidy_turn(&self, vims: &dyn Vims, run: &RunId, role: Role) -> Result<(), WorkerError> {
        let Some(mut entry) = self.entry(run, role) else {
            return Ok(());
        };
        let workspace = workspace_id(run, role);
        if entry.session.is_none()
            && let Some(TurnSeen::Ended(result)) = self.state.turn_seen(workspace, 1)
            && let Some(claude) = result.session
        {
            entry = self.write_entry(run, role, |e| e.session = Some(claude))?;
        }
        self.carry_launch(vims, run, &entry)?;
        if turn_ending(&entry) {
            return Ok(());
        }
        let (running, asleep) = self.state.flags(workspace);
        if running
            && let Some(vims_id) = entry.vims_id.as_deref()
            && let Err(error) = vims.hold(vims_id, HOLD, true)
        {
            tracing::warn!(
                "factory: the hold on the {role} workspace of {run} was not renewed: {}",
                said(&error)
            );
        }
        if asleep {
            self.start_for_sleep(vims, run, entry)?;
        }
        Ok(())
    }

    /// Starts a workspace Vims put to sleep with a turn unfinished, under the next `start:<k>`
    /// (recorded as no wake), or carries on the one sent that Vims has not yet done.
    fn start_for_sleep(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: VimsWorkspace,
    ) -> Result<(), WorkerError> {
        let workspace = workspace_id(run, entry.role);
        let pending = entry.sleep_starts.iter().copied().max().filter(|k| {
            let step = Step::Start(*k);
            key_at(run, &entry, &step).is_some_and(|key| !self.state.is_done(workspace, &key))
        });
        let (entry, k) = match pending {
            Some(k) => (entry, k),
            None => {
                let k = Rounds::of(&entry).newest + 1;
                let written = self.write_entry(run, entry.role, |e| {
                    e.attempts.insert(Step::Start(k).to_string(), 1);
                    e.sleep_starts.insert(k);
                })?;
                (written, k)
            }
        };
        let step = Step::Start(k);
        match self.drive(vims, run, &entry, &step)? {
            Came::Done | Came::Pending | Came::NoAnswer(_) => {}
            Came::Refused(refusal) if refusal.limit.is_some() => {
                self.again(run, &entry, &step)?;
            }
            Came::Failed(_) => {
                self.again(run, &entry, &step)?;
            }
            Came::Refused(refusal) => {
                tracing::warn!(
                    "factory: Vims refused to start the {} workspace of {run}: {}",
                    entry.role,
                    text::for_comment(&refusal.to_string())
                );
            }
        }
        Ok(())
    }
}
