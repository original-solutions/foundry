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

use std::cell::Cell;

use foundry_proto::factory::{SessionTurn, VimsLaunch};
use foundry_proto::ids::ProjectId;
use foundry_proto::record::Session;
use foundry_proto::state::SessionState;

use super::ends::{Came, Rounds, attempt_of, key_at, no_vims_id};
use super::*;
use crate::factory::messages::{self, host_token_sentence, token_sentence};
use crate::factory::vims::turns as scripts;
use crate::factory::vims::turns::{Probe, TurnResult};
use crate::lessons;
use crate::lock::lock;
use crate::sessions::factory::BODY_PATH;
use crate::sessions::result_line::{self, SessionResult, split_last_line};
use crate::skills;

/// Why a session is not started while the secret store cannot be read, as the fleet's start
/// fails for it.
pub(super) const UNREADABLE: &str =
    "the secret store cannot be read, so the session's first message is not written";

pub(super) enum Skills {
    Carried(Box<VimsWorkspace>),
    Waiting,
    Failed(String),
}

/// The name of the hold the holder renews while a turn runs.
const HOLD: &str = "foundry";

/// How many probes of a turn whose published result does not read are made before the turn is
/// lost.
const RESULT_READS: u32 = 3;

const TURN_END_PASSES: u64 = 5;

const HARVEST_WAIT_MS: u64 = scripts::HARVEST_SECONDS * 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Slot {
    /// [`scripts::probe_exec`].
    Probe,
    /// [`scripts::read_exec`].
    Read,
    Harvest,
    EndHarvest,
}

/// What this holder has settled of one turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TurnSeen {
    /// The supervisor has gone and a result is published.
    Ended(TurnResult),
    /// The supervisor has gone and nothing readable is published: the turn was lost.
    Lost,
    /// The turn cannot go on and nothing is sent again: its launch ran, failed and left no
    /// folder, so nothing was launched, or the workspace Vims put to sleep under it could not be
    /// started again. The words go through P2's comment rule.
    Refused(String),
}

/// What one pass read of one turn, kept per workspace in [`VimsState`].
#[derive(Debug, Default)]
pub(super) struct Turns {
    seen: BTreeMap<u32, TurnSeen>,
    alive: Option<u32>,
    polls: HashMap<(Slot, u32), String>,
    /// Each turn's launch operation that has finished, by its id: it cannot change, so it is
    /// read from Vims once.
    launched: HashMap<String, Operation>,
    /// How many times each turn's published result has been probed and has not read.
    unreadable: HashMap<u32, u32>,
    /// The keys of the sleep starts this holder wrote or first sent.
    starts: std::collections::BTreeSet<String>,
    /// This pass's read found the workspace put to sleep with a turn unfinished.
    asleep: bool,
    /// This pass's read found a turn launching or running in a workspace that runs.
    running: bool,
    unanswered: std::collections::BTreeSet<String>,
    harvested: u32,
    end_harvested: bool,
    turn_end_passes: (u64, u64),
    end_harvest_sent: Option<u64>,
    rest_began: Option<(u32, u64)>,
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

    fn set_op(&self, workspace: WorkspaceId, n: u32, slot: Slot, op: Option<String>) {
        self.turns(workspace, |t| {
            match op {
                Some(op) => t.polls.insert((slot, n), op),
                None => t.polls.remove(&(slot, n)),
            };
        });
    }

    fn get_op(&self, workspace: WorkspaceId, n: u32, slot: Slot) -> Option<String> {
        self.turns(workspace, |t| t.polls.get(&(slot, n)).cloned())
    }

    fn own_start(&self, workspace: WorkspaceId, key: &str) {
        self.turns(workspace, |t| {
            t.starts.insert(key.to_owned());
        });
    }

    fn owns_start(&self, workspace: WorkspaceId, key: &str) -> bool {
        self.turns(workspace, |t| t.starts.contains(key))
    }

    fn mark_unanswered(&self, workspace: WorkspaceId, key: &str) {
        self.turns(workspace, |t| {
            t.unanswered.insert(key.to_owned());
        });
    }

    fn was_unanswered(&self, workspace: WorkspaceId, key: &str) -> bool {
        self.turns(workspace, |t| t.unanswered.contains(key))
    }

    fn newest_ended(&self, workspace: WorkspaceId) -> Option<u32> {
        self.turns(workspace, |t| {
            t.seen
                .iter()
                .rev()
                .find(|(_, seen)| matches!(seen, TurnSeen::Ended(_)))
                .map(|(n, _)| *n)
        })
    }

    fn harvested(&self, workspace: WorkspaceId) -> u32 {
        self.turns(workspace, |t| t.harvested)
    }

    fn set_harvested(&self, workspace: WorkspaceId, n: u32) {
        self.turns(workspace, |t| t.harvested = t.harvested.max(n));
    }

    fn end_harvested(&self, workspace: WorkspaceId) -> bool {
        self.turns(workspace, |t| t.end_harvested)
    }

    fn set_end_harvested(&self, workspace: WorkspaceId) {
        self.turns(workspace, |t| t.end_harvested = true);
    }

    fn count_turn_end_pass(&self, workspace: WorkspaceId, pass: u64) -> u64 {
        self.turns(workspace, |t| {
            if t.turn_end_passes.0 != pass {
                t.turn_end_passes = (pass, t.turn_end_passes.1 + 1);
            }
            t.turn_end_passes.1
        })
    }

    fn end_harvest_sent(&self, workspace: WorkspaceId, now: u64) -> u64 {
        self.turns(workspace, |t| *t.end_harvest_sent.get_or_insert(now))
    }

    fn rest_began(&self, workspace: WorkspaceId, n: u32, now: u64) -> u64 {
        self.turns(workspace, |t| match t.rest_began {
            Some((held, began)) if held == n => began,
            _ => {
                t.rest_began = Some((n, now));
                now
            }
        })
    }

    fn clear_rest_began(&self, workspace: WorkspaceId) {
        self.turns(workspace, |t| t.rest_began = None);
    }

    fn set_flags(&self, workspace: WorkspaceId, running: bool, asleep: bool) {
        self.turns(workspace, |t| {
            t.running = running;
            t.asleep = asleep;
        });
    }

    /// What this pass's read found, taken: a tidy acts on one read once, and a tidy with no
    /// read since finds nothing to hold awake or start.
    fn take_flags(&self, workspace: WorkspaceId) -> (bool, bool) {
        self.turns(workspace, |t| {
            (
                std::mem::take(&mut t.running),
                std::mem::take(&mut t.asleep),
            )
        })
    }
}

fn runs(vims: &dyn Vims, vims_id: &str) -> bool {
    matches!(vims.show(vims_id), Ok(shown) if shown.state == WorkspaceState::Running)
}

/// The number of the newest turn the record holds a `turn:<n>` for: 0 when none.
pub(super) fn newest(entry: &VimsWorkspace) -> u32 {
    entry
        .attempts
        .keys()
        .filter_map(|step| match Step::parse(step)? {
            Step::Turn(n) => Some(n),
            _ => None,
        })
        .max()
        .unwrap_or(0)
}

/// Whether the record says the workspace's turns are to end (`end-turn:<n>`): from then on no
/// turn is launched or sent, and the end of the newest turn is carried on.
pub(super) fn turns_ending(entry: &VimsWorkspace) -> bool {
    entry
        .attempts
        .keys()
        .any(|step| matches!(Step::parse(step), Some(Step::EndTurn(_))))
}

/// Whether Vims put the workspace to sleep with its turn unfinished, as `vims show` gives it
/// (`shown`): paused or asleep, not put at rest by the run, and its turns not ending. Such a
/// workspace is started again for its turn. A wake of ours still under way after a takeover
/// reads as such a sleep too: a build workspace is put at rest only before a gate's create,
/// which #363 builds, and a wake that waits on quota is #364's, so that case is theirs.
fn slept_by_vims(entry: &VimsWorkspace, shown: &WorkspaceState) -> bool {
    matches!(shown, WorkspaceState::Paused | WorkspaceState::Asleep)
        && !Rounds::of(entry).at_rest()
        && !turns_ending(entry)
}

/// The key of `step` at the attempt the record holds, or attempt 1.
pub(super) fn key_of(run: &RunId, entry: &VimsWorkspace, step: &Step) -> String {
    key_at(run, entry, step).unwrap_or_else(|| key(run, entry.role, step, 1))
}

/// `text` as it reaches an event or a comment: through P2's rule for comments, with the result
/// line read first, from the text as it came. The last line is left as it came only when it is a
/// well-formed result line (exactly `FACTORY-STOP: needs-info` or `FACTORY-STOP: stuck`, or a
/// `FACTORY-DONE: <url>` the run reads as a pull request on `repo`), since the run reads it
/// from what is returned; anything else is hidden whole.
pub(super) fn hidden(text: &str, repo: &str) -> String {
    let Some((before, last)) = split_last_line(text) else {
        return text::for_comment(text);
    };
    let well_formed = matches!(last, result_line::NEEDS_INFO_LINE | result_line::STUCK_LINE)
        || matches!(
            result_line::read(Some(text), repo),
            SessionResult::Done { .. }
        );
    if !well_formed {
        return text::for_comment(text);
    }
    if before.trim().is_empty() {
        last.to_owned()
    } else {
        format!("{}\n{last}", text::for_comment(before))
    }
}

/// A result as the run reads it: an error with no denied permission is a turn that will not be
/// written (an interruption); anything else is its text and, for a denial, the question.
fn text_of(n: u32, result: &TurnResult, repo: &str) -> Result<TurnText, WorkerError> {
    if result.error && result.denied.is_empty() {
        return Err(WorkerError::NotWritten(format!(
            "turn {n} ended in an error"
        )));
    }
    Ok(TurnText {
        message: hidden(&result.result, repo),
        question: (!result.denied.is_empty()).then(|| text::for_comment(&result.denied.join("; "))),
        api_error: None,
    })
}

/// What a short keyless exec said.
enum Polled {
    /// Still running: read again next pass.
    Pending,
    /// It finished with exit code 0, and printed this.
    Done(String),
    /// It ended with no output to read.
    Ended,
}

/// The keyless exec `exec` of turn `n` in the workspace `vims_id`, sent now or read from the one
/// still held in `slot`. An answer that cannot be had is an error, and the held operation is
/// kept for the next pass.
fn poll_exec(
    vims: &dyn Vims,
    state: &VimsState,
    workspace: WorkspaceId,
    vims_id: &str,
    n: u32,
    slot: Slot,
    exec: &Exec,
) -> Result<Polled, VimsError> {
    let op = match state.get_op(workspace, n, slot) {
        Some(op) => op,
        None => {
            let sent = vims.run(vims_id, exec)?;
            state.set_op(workspace, n, slot, Some(sent.id.clone()));
            sent.id
        }
    };
    let shown = match vims.operation(&op) {
        Ok(shown) => shown,
        // An operation Vims no longer knows, or an answer that cannot be read, is not read
        // again: the next pass sends a fresh one.
        Err(error) => {
            if matches!(error, VimsError::Unknown { .. }) || error.is_not_found() {
                state.set_op(workspace, n, slot, None);
            }
            return Err(error);
        }
    };
    match shown.state {
        OpState::Running | OpState::Refused | OpState::Other(_) => Ok(Polled::Pending),
        OpState::Finished if shown.exit_code == Some(0) => {
            state.set_op(workspace, n, slot, None);
            Ok(Polled::Done(vims.operation_stdout(&op)?))
        }
        _ => {
            state.set_op(workspace, n, slot, None);
            Ok(Polled::Ended)
        }
    }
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
    let exec = scripts::probe_exec(dir, n);
    match poll_exec(vims, state, workspace, vims_id, n, Slot::Probe, &exec) {
        Ok(Polled::Done(logs)) => Probe::read(&logs),
        _ => None,
    }
}

/// What one pass found of the newest turn of a workspace.
#[derive(Debug)]
pub(super) struct Seen {
    pub session: SessionId,
    pub state: SessionState,
    pub turn: SessionTurn,
    pub refused: Option<String>,
    pub alive: bool,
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
    let was_alive = state.turns(workspace, |t| t.alive.take()) == Some(n);
    let settled = match state.turn_seen(workspace, n) {
        Some(seen) => Some(seen),
        None => vims.and_then(|vims| settle(vims, state, run, entry, n, was_alive)),
    };
    let alive = state.turns(workspace, |t| t.alive) == Some(n);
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
        alive,
        record: Record {
            owner: me,
            version: host.generation,
            deleted: false,
            body: Session {
                provider: foundry_proto::factory::Provider::Claude,
                id: session,
                workspace,
                terminal: setup_terminal(run, entry.role),
                model: entry.model.clone().unwrap_or_default(),
                ran_model: None,
                state: shown,
                name: None,
                since: None,
                folder: None,
                conversation: None,
                transcript: None,
                resumed_from: None,
                account: None,
                run: None,
                origin: None,
                director_thread: false,
                cut_off: false,
                review: None,
                gate: None,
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
    was_alive: bool,
) -> Option<TurnSeen> {
    let workspace = workspace_id(run, entry.role);
    let key = key_of(run, entry, &Step::Turn(n));
    let op = op_by_key(vims, state, workspace, &key).ok()??;
    // The launch was taken and the turn is not settled: its workspace is held awake, whatever
    // else this pass cannot read, until the turn is settled or Vims shows the workspace in
    // any state but running.
    state.set_flags(workspace, true, false);
    let launched = match state.turns(workspace, |t| t.launched.get(&op).cloned()) {
        Some(launched) => launched,
        None => {
            let shown = vims.operation(&op).ok()?;
            if matches!(
                shown.state,
                OpState::Running | OpState::Refused | OpState::Other(_)
            ) {
                return None;
            }
            state.turns(workspace, |t| t.launched.insert(op.clone(), shown.clone()));
            shown
        }
    };
    let vims_id = entry.vims_id.as_deref()?;
    match vims.show(vims_id).ok()?.state {
        // A start sent for a sleep has done its work once the workspace runs: a later sleep
        // gets a start of its own.
        WorkspaceState::Running => {
            if let Some(key) = entry
                .sleep_starts
                .iter()
                .max()
                .and_then(|k| key_at(run, entry, &Step::Start(*k)))
            {
                state.mark_done(workspace, &key);
            }
        }
        // Put to sleep by Vims, and not by our own pause: the holder starts it again. Nothing
        // runs in it, so nothing is held awake, and one the run put at rest is left alone.
        shown @ (WorkspaceState::Paused | WorkspaceState::Asleep) => {
            state.set_flags(workspace, false, slept_by_vims(entry, &shown));
            return None;
        }
        _ => {
            state.set_flags(workspace, false, false);
            return None;
        }
    }
    let dir = scripts::session_dir(session_id(run, entry.role));
    let probing = || state.get_op(workspace, n, Slot::Probe).is_some();
    let was_probing = probing();
    let probed = probe_turn(vims, state, workspace, vims_id, &dir, n);
    let alive = match probed {
        Some(Probe::Alive) => true,
        None => was_alive && !was_probing && probing(),
        _ => false,
    };
    if alive {
        state.turns(workspace, |t| t.alive = Some(n));
    }
    match probed? {
        Probe::Alive => None,
        // A reservation with no process id is waited on.
        Probe::NoPid => None,
        Probe::NoFolder => {
            let code = launched.exit_code.filter(|code| *code != 0)?;
            // Nothing was launched and the script said why: a result, never run again.
            let why = logs_reason(
                vims,
                &op,
                format!("turn {n} was not launched: its script exited with code {code}"),
            );
            let seen = TurnSeen::Refused(why);
            state.see_turn(workspace, n, seen.clone());
            state.set_flags(workspace, false, false);
            Some(seen)
        }
        Probe::Gone { result } => {
            state.set_flags(workspace, false, false);
            let seen = match result.as_deref().map(TurnResult::read) {
                Some(Some(read)) => TurnSeen::Ended(read),
                // A result is published, which the supervisor does only for a JSON object, and
                // its bytes did not read: they may have come back cut short or mixed with other
                // output. It is probed again on the next passes; the last of
                // [`RESULT_READS`] such reads is a turn lost, as one with no result is.
                Some(None) => {
                    let reads = state.turns(workspace, |t| {
                        let reads = t.unreadable.entry(n).or_default();
                        *reads += 1;
                        *reads
                    });
                    if reads < RESULT_READS {
                        return None;
                    }
                    TurnSeen::Lost
                }
                None => TurnSeen::Lost,
            };
            state.see_turn(workspace, n, seen.clone());
            Some(seen)
        }
    }
}

/// Why a launch step has no operation this pass.
enum Held {
    /// Nothing can be sent yet: tried again next pass.
    Wait,
    /// The workspace sleeps: it is started, and the step is sent on a later pass.
    Asleep,
    /// Vims refused the step where [`retry`] sends it again: it goes under its next attempt.
    Again,
    /// Vims refused the step for good: the launch never happened.
    Refused(String),
}

/// Whether a workspace runs, as far as a call to it is concerned.
#[derive(Clone, Copy)]
pub(super) enum Ready {
    Run,
    Asleep,
    Wait,
}

#[derive(Clone, Copy)]
pub(super) struct Sent<'a> {
    pub dir: &'a str,
    pub builder: &'a str,
}

impl VimsWorker<'_> {
    pub(super) fn for_vims(&self, body: String) -> String {
        let login = &self.scope.login;
        body.replacen(
            &token_sentence(login),
            &host_token_sentence(HostKind::Vims, login),
            1,
        )
    }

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
        if found_unfinished(&entry) {
            return Err(WorkerError::Failed(format!(
                "the {} workspace of {run} was found after a takeover and never set up, so no session is started in it",
                entry.role
            )));
        }
        if self.relay_run(&run) {
            return self.relay_start(&run, &entry, start, first);
        }
        let vims = self.client()?;
        if entry.attempts.contains_key(&Step::Turn(1).to_string()) {
            // A session whose turns were ended will not run: it is no session to answer with.
            // A takeover never asks this of a launch P2 has not recorded: the view shows the
            // session from the record's `turn:1`, and P2 adopts it rather than ending it.
            if turns_ending(&entry) {
                return Err(WorkerError::Failed(format!(
                    "the turns of the {} workspace of {run} were ended, so its session does not run",
                    entry.role
                )));
            }
            self.carry_launch(vims, &run, &entry)?;
            return Ok(session);
        }
        if first.body.is_some() && !first.line.contains(BODY_PATH) {
            return Err(WorkerError::Failed(
                "the first message has a body and its line names no file".into(),
            ));
        }
        let body = first.body.map(|body| self.for_vims(body));
        let line = first
            .line
            .replace(BODY_PATH, &scripts::body_path(session, 1));
        let Some((line, body)) = self.hidden_launch(line, body) else {
            return Err(WorkerError::Failed(UNREADABLE.into()));
        };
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
            e.attempts.insert(Step::Skills.to_string(), 1);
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
        if self.relay_run(&run) {
            return self.relay_send(&run, &entry, message, only_if_prompts);
        }
        let last = newest(&entry);
        // Stop was asked, or the sessions ended: no further turn is launched.
        if end_recorded(&entry) || last == 0 {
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
        let line = message
            .line
            .replace(BODY_PATH, &scripts::body_path(session, last + 1));
        let Some((line, body)) = self.hidden_launch(line, message.body) else {
            return Err(SendRefused::SecretsUnreadable);
        };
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
        let has_body = body.is_some();
        let written = self
            .write_entry(&run, entry.role, |e| {
                e.session = Some(claude);
                e.launch = Some(VimsLaunch {
                    turn: next,
                    line,
                    body,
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

    /// A launch's line and body with what the machine knows to be secret hidden, as the fleet
    /// hides a message's body: `None` when a body is there and the secret store cannot be read,
    /// since then none of it could be shown, and nothing is written or sent.
    pub(super) fn hidden_launch(
        &self,
        line: String,
        body: Option<String>,
    ) -> Option<(String, Option<String>)> {
        let hide = &self.scope.hide;
        let hidden_body = match body {
            Some(body) => Some(crate::secrets::if_read(&body, hide(&body))?),
            None => None,
        };
        // The fleet types a line as it is and hides only a body: a line is hidden when the store
        // can be read, and a message with no body is sent as it is when it cannot.
        let hidden_line = crate::secrets::if_read(&line, hide(&line)).unwrap_or(line);
        Some((hidden_line, hidden_body))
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
        let exec = scripts::read_exec(&dir, n);
        match poll_exec(vims, &self.state, workspace, vims_id, n, Slot::Read, &exec) {
            Err(error) => Err(wait(&said(&error))),
            Ok(Polled::Pending) => Err(wait("it is still running")),
            Ok(Polled::Done(logs)) => {
                TurnResult::read(&logs).ok_or_else(|| wait("what it printed is no result"))
            }
            Ok(Polled::Ended) => Err(wait("no result is published")),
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
        if self.relay_run(&run) {
            return self.relay_turn(&run, &entry, n);
        }
        let last = newest(&entry);
        let n = u32::try_from(n)
            .ok()
            .filter(|n| (1..=last).contains(n))
            .ok_or_else(|| WorkerError::Failed(format!("turn {n} was not launched")))?;
        let workspace = workspace_id(&run, entry.role);
        match self.state.turn_seen(workspace, n) {
            Some(TurnSeen::Ended(result)) => return text_of(n, &result, &self.scope.repo),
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
        // The newest turn is settled by the view, which looks at its supervisor; reading its file
        // here could take a result for the whole of a turn whose process still runs.
        if n == last {
            return Err(WorkerError::Unreachable(format!(
                "turn {n} is settled by the pass's read of Vims, which has not done it yet"
            )));
        }
        let vims = self.client()?;
        let result = self.read_result(vims, &run, &entry, n)?;
        self.state
            .see_turn(workspace, n, TurnSeen::Ended(result.clone()));
        text_of(n, &result, &self.scope.repo)
    }

    /// Carries on the launch the record holds, as far as Vims lets it this pass: the body, the
    /// skills, then the turn, each found by its key before it is sent, so a call is sent once.
    /// Nothing is sent once the turns are to end. Only a lost lease or a record that cannot be
    /// written is an error; what Vims says is kept for the next pass.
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
        if end_recorded(entry) {
            return Ok(());
        }
        let workspace = workspace_id(run, entry.role);
        if matches!(
            self.state.turn_seen(workspace, n),
            Some(TurnSeen::Refused(_))
        ) {
            return Ok(());
        }
        if entry.vims_id.is_none() {
            return Ok(());
        }
        let dir = scripts::session_dir(session_id(run, entry.role));
        // Whether the workspace runs is read once, the first time a call is to be sent.
        let ready = Cell::new(None);
        if let Some(body) = &launch.body {
            let step = Step::Body(n);
            let key = key_of(run, entry, &step);
            let exec = scripts::body_exec(&dir, n, body);
            let op = match self.launch_op(vims, run, entry, &ready, &step, &key, &exec)? {
                Ok(op) => op,
                Err(held) => return self.launch_stopped(vims, run, entry, &step, n, held),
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
                OpState::Running | OpState::Refused | OpState::Other(_) => return Ok(()),
                OpState::Finished if shown.exit_code == Some(0) => {
                    self.write_entry(run, entry.role, |e| {
                        if let Some(held) = e.launch.as_mut().filter(|held| held.turn == n) {
                            held.body = None;
                        }
                    })?;
                }
                // Whether the body was written cannot be told: "Keys" makes the run stuck with
                // that as its reason, and nothing is sent again.
                OpState::Failed | OpState::Cancelled if shown.exit_code.is_none() => {
                    let why = format!(
                        "the outcome of writing turn {n}'s body could not be told: its command ended with no exit code"
                    );
                    self.state.see_turn(workspace, n, TurnSeen::Refused(why));
                    return Ok(());
                }
                _ => {
                    let why = logs_reason(
                        vims,
                        &op,
                        format!("the body of turn {n} could not be written"),
                    );
                    self.state.see_turn(workspace, n, TurnSeen::Refused(why));
                    return Ok(());
                }
            }
        }
        let builder = messages::builder_of(&launch.line);
        let entry =
            match self.carry_skills(vims, run, entry, Sent { dir: &dir, builder }, &ready, true)? {
                Skills::Carried(entry) => *entry,
                Skills::Waiting => return Ok(()),
                Skills::Failed(why) => {
                    self.state.see_turn(workspace, n, TurnSeen::Refused(why));
                    return Ok(());
                }
            };
        let entry = &entry;
        let step = Step::Turn(n);
        let key = key_of(run, entry, &step);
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
            // Vims's answer, or settings that name no template: the turn cannot be launched
            // where its checkout is, a refused launch with those words. No answer waits.
            Ok(Err(why)) | Err(WorkerError::Failed(why)) => {
                let why = text::for_comment(&why);
                self.state.see_turn(workspace, n, TurnSeen::Refused(why));
                return Ok(());
            }
            Err(error) => {
                tracing::warn!("factory: turn {n} of {run} was not launched: {error}");
                return Ok(());
            }
        };
        let exec = scripts::launch_exec(&dir, n, &checkout, model, effort, resume, &launch.line);
        match self.launch_op(vims, run, entry, &ready, &step, &key, &exec)? {
            Ok(_) => Ok(()),
            Err(held) => self.launch_stopped(vims, run, entry, &step, n, held),
        }
    }

    pub(super) fn latest_delivery(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
    ) -> Result<Option<(u32, String)>, String> {
        let workspace = workspace_id(run, entry.role);
        let mut latest = None;
        for attempt in 1..=PRECONDITION_ATTEMPTS {
            let key = key(run, entry.role, &Step::Skills, attempt);
            match look_by_key(vims, &self.state, workspace, &key) {
                Ok(Looked::Taken { id, .. }) => latest = Some((attempt, id)),
                Ok(Looked::Never | Looked::Refused(_)) => {}
                Err(error) => return Err(said(&error)),
            }
        }
        Ok(latest)
    }

    pub(super) fn carry_skills(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
        Sent { dir, builder }: Sent<'_>,
        ready: &Cell<Option<Ready>>,
        first: bool,
    ) -> Result<Skills, WorkerError> {
        let step = Step::Skills;
        let Some(&attempt) = entry.attempts.get(&step.to_string()) else {
            return Ok(Skills::Carried(Box::new(entry.clone())));
        };
        let workspace = workspace_id(run, entry.role);
        let key = key(run, entry.role, &step, attempt);
        match look_by_key(vims, &self.state, workspace, &key) {
            Ok(Looked::Taken { id, .. }) => {
                return self.skills_polled(vims, run, entry, builder, attempt, &id);
            }
            Ok(Looked::Refused(refusal)) => {
                return self.skills_refused(run, entry, builder, attempt, &refusal);
            }
            Ok(Looked::Never) if self.state.was_unanswered(workspace, &key) => {
                return self.skills_spent(run, entry, builder, attempt, "Vims never took its call");
            }
            Ok(Looked::Never) => {}
            Err(error) => {
                let why = format!("its call could not be looked up: {}", said(&error));
                return self.skills_spent(run, entry, builder, attempt, &why);
            }
        }
        if first
            && entry.role == Role::Build
            && self
                .placed_by(run)
                .is_some_and(|placed| placed != self.scope.me)
        {
            match self.latest_delivery(vims, run, entry) {
                Err(why) => {
                    let why = format!("its call could not be looked up: {why}");
                    return self.skills_spent(run, entry, builder, attempt, &why);
                }
                Ok(Some((found, id))) => {
                    let counted = found.max(attempt);
                    let entry = if found > attempt {
                        self.write_entry(run, entry.role, |e| {
                            e.attempts.insert(step.to_string(), found);
                        })?
                    } else {
                        entry.clone()
                    };
                    return self.skills_polled(vims, run, &entry, builder, counted, &id);
                }
                Ok(None) => {}
            }
            return Ok(self.hub_not_reached(
                run,
                entry,
                builder,
                "the run was placed by another machine, whose skills hub this machine cannot send",
            ));
        }
        let Some(hub) = &self.skills else {
            return Ok(self.hub_not_reached(run, entry, builder, "this machine has no skills hub"));
        };
        let listing = skills::hub::list(hub)
            .ok_or(skills::HubRefusal::NoFactoryBuild)
            .and_then(|listing| skills::hub_has_builder(&listing, builder).map(|()| listing));
        let listing = match listing {
            Ok(listing) => listing,
            Err(refusal) => return Ok(self.skills_stuck(run, entry, refusal.says(builder))),
        };
        match self.ready(vims, entry, ready) {
            Ready::Run => {}
            Ready::Asleep => {
                self.start_for_sleep(vims, run, entry.clone())?;
                return Ok(Skills::Waiting);
            }
            Ready::Wait => return Ok(Skills::Waiting),
        }
        let Some(vims_id) = entry.vims_id.as_deref() else {
            return Ok(Skills::Waiting);
        };
        self.lease_held()?;
        let session = session_id(run, entry.role);
        let settings = lock(self.store).settings();
        let settings = match settings {
            Ok(settings) => settings,
            Err(error) => {
                let why = format!("the settings could not be read: {error}");
                return Ok(self.hub_not_reached(run, entry, builder, &why));
            }
        };
        let shown = format!("{dir}/skills");
        let tar = match crate::lessons::vims_tar(&listing, builder, &settings, &shown) {
            Ok(tar) => tar,
            Err(refusal) => {
                for line in refusal.left_out() {
                    tracing::warn!("factory: for session {session} of {run}: {line}");
                }
                return Ok(self.skills_stuck(run, entry, refusal.says(builder)));
            }
        };
        for line in &tar.left_out {
            tracing::warn!("factory: for session {session} of {run}: {line}");
        }
        let exec = crate::factory::vims::skills::vims_exec(&shown, &key, tar.tar);
        match vims.exec(vims_id, &exec, &key) {
            Ok(operation) => {
                self.state.keep_op(workspace, &key, &operation.id);
                self.skills_polled(vims, run, entry, builder, attempt, &operation.id)
            }
            Err(VimsError::Refused { refusal, .. }) => {
                self.skills_refused(run, entry, builder, attempt, &refusal)
            }
            Err(error) => {
                tracing::warn!(
                    "factory: the skills sent for session {session} to the {} workspace {vims_id} of {run} were not answered: {}",
                    entry.role,
                    said(&error)
                );
                self.state.mark_unanswered(workspace, &key);
                Ok(Skills::Waiting)
            }
        }
    }

    fn placed_by(&self, run: &RunId) -> Option<MachineId> {
        self.snapshot()
            .iter()
            .find(|host| host.run == *run)
            .and_then(|host| host.vims().placed_by)
    }

    fn skills_polled(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
        builder: &str,
        attempt: u32,
        operation: &str,
    ) -> Result<Skills, WorkerError> {
        let shown = match vims.operation(operation) {
            Ok(shown) => shown,
            Err(error) => {
                let why = format!("its operation could not be read: {}", said(&error));
                return self.skills_spent(run, entry, builder, attempt, &why);
            }
        };
        match shown.state {
            OpState::Running | OpState::Refused | OpState::Other(_) => Ok(Skills::Waiting),
            OpState::Finished if shown.exit_code == Some(0) => self.skills_dropped(run, entry),
            _ => {
                let why = match shown.exit_code {
                    Some(code) => format!("its script exited with code {code}"),
                    None => "its command ended with no exit code".to_owned(),
                };
                Ok(self.hub_not_reached(run, entry, builder, &why))
            }
        }
    }

    fn skills_refused(
        &self,
        run: &RunId,
        entry: &VimsWorkspace,
        builder: &str,
        attempt: u32,
        refusal: &Refusal,
    ) -> Result<Skills, WorkerError> {
        match retry(&Step::Skills, attempt, refusal) {
            Retry::Again => {
                self.again(run, entry, &Step::Skills)?;
                Ok(Skills::Waiting)
            }
            Retry::Fail(why) => Ok(self.hub_not_reached(run, entry, builder, &why)),
        }
    }

    fn skills_spent(
        &self,
        run: &RunId,
        entry: &VimsWorkspace,
        builder: &str,
        attempt: u32,
        why: &str,
    ) -> Result<Skills, WorkerError> {
        if attempt < PRECONDITION_ATTEMPTS {
            tracing::warn!(
                "factory: the skills of session {} are sent again under a new key: {why}",
                session_id(run, entry.role)
            );
            self.again(run, entry, &Step::Skills)?;
            return Ok(Skills::Waiting);
        }
        let why = format!("{why}, and its {PRECONDITION_ATTEMPTS} attempts are used up");
        Ok(self.hub_not_reached(run, entry, builder, &why))
    }

    fn hub_not_reached(
        &self,
        run: &RunId,
        entry: &VimsWorkspace,
        builder: &str,
        why: &str,
    ) -> Skills {
        self.skills_stuck(
            run,
            entry,
            skills::deliver::hub_not_reached_because(builder, why),
        )
    }

    fn skills_stuck(&self, run: &RunId, entry: &VimsWorkspace, why: String) -> Skills {
        tracing::warn!(
            "factory: the skills of session {} were not delivered to the {} workspace {} of {run}, so turn 1 is not launched: {why}",
            session_id(run, entry.role),
            entry.role,
            entry.vims_id.as_deref().unwrap_or("with no Vims id"),
        );
        Skills::Failed(text::for_comment(&why))
    }

    fn skills_dropped(&self, run: &RunId, entry: &VimsWorkspace) -> Result<Skills, WorkerError> {
        let entry = self.write_entry(run, entry.role, |e| {
            e.attempts.remove(&Step::Skills.to_string());
        })?;
        Ok(Skills::Carried(Box::new(entry)))
    }

    /// What follows a launch step of turn `n` that has no operation: a workspace asleep is
    /// started and the step sent on a later pass; a step [`retry`] sends again is moved to its
    /// next attempt, since the same key only returns the old refusal, and the workspace is
    /// started if it sleeps; any other refusal is a launch that never happened.
    fn launch_stopped(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
        step: &Step,
        n: u32,
        held: Held,
    ) -> Result<(), WorkerError> {
        match held {
            Held::Wait => Ok(()),
            Held::Asleep => self.start_for_sleep(vims, run, entry.clone()),
            Held::Refused(why) => {
                let workspace = workspace_id(run, entry.role);
                self.state.see_turn(workspace, n, TurnSeen::Refused(why));
                Ok(())
            }
            Held::Again => {
                let moved = self.again(run, entry, step)?;
                let asleep = moved.vims_id.as_deref().is_some_and(|id| {
                    vims.show(id)
                        .is_ok_and(|shown| slept_by_vims(&moved, &shown.state))
                });
                if asleep {
                    self.start_for_sleep(vims, run, moved)?;
                }
                Ok(())
            }
        }
    }

    /// Whether the workspace runs, so a call may be sent to it: read once with `vims show`.
    fn ready(&self, vims: &dyn Vims, entry: &VimsWorkspace, memo: &Cell<Option<Ready>>) -> Ready {
        if let Some(ready) = memo.get() {
            return ready;
        }
        let ready = match entry.vims_id.as_deref().map(|id| vims.show(id)) {
            Some(Ok(shown)) => match shown.state {
                WorkspaceState::Running => Ready::Run,
                state if slept_by_vims(entry, &state) => Ready::Asleep,
                _ => Ready::Wait,
            },
            _ => Ready::Wait,
        };
        memo.set(Some(ready));
        ready
    }

    /// The operation of `key`: the one Vims took (found by the key), or the call sent now, when
    /// the workspace runs. `Err` says why the step has none this pass.
    #[allow(clippy::too_many_arguments)]
    fn launch_op(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
        ready: &Cell<Option<Ready>>,
        step: &Step,
        key: &str,
        exec: &Exec,
    ) -> Result<Result<String, Held>, WorkerError> {
        let workspace = workspace_id(run, entry.role);
        match look_by_key(vims, &self.state, workspace, key) {
            Ok(Looked::Taken { id, .. }) => return Ok(Ok(id)),
            Ok(Looked::Refused(refusal)) => {
                return Ok(Err(match retry(step, attempt_of(entry, step), &refusal) {
                    Retry::Again => Held::Again,
                    Retry::Fail(why) => Held::Refused(why),
                }));
            }
            Ok(Looked::Never) => {}
            Err(error) => {
                tracing::warn!(
                    "factory: a turn's call could not be looked up: {}",
                    said(&error)
                );
                return Ok(Err(Held::Wait));
            }
        }
        // Vims never took it. A workspace that does not run is not sent a call.
        match self.ready(vims, entry, ready) {
            Ready::Run => {}
            Ready::Asleep => return Ok(Err(Held::Asleep)),
            Ready::Wait => return Ok(Err(Held::Wait)),
        }
        let Some(vims_id) = entry.vims_id.as_deref() else {
            return Ok(Err(Held::Wait));
        };
        self.lease_held()?;
        Ok(match vims.exec(vims_id, exec, key) {
            Ok(operation) => {
                self.state.keep_op(workspace, key, &operation.id);
                Ok(operation.id)
            }
            Err(VimsError::Refused { refusal, .. }) => {
                match retry(step, attempt_of(entry, step), &refusal) {
                    Retry::Again => Err(Held::Again),
                    Retry::Fail(why) => Err(Held::Refused(why)),
                }
            }
            Err(error) => {
                tracing::warn!("factory: a turn's call was not answered: {}", said(&error));
                Err(Held::Wait)
            }
        })
    }

    /// What a pass owes the workspaces' turns, under the lease guard: the launch still owed, the
    /// hold of a workspace whose turn runs, a workspace Vims put to sleep with a turn unfinished,
    /// and Claude Code's session id once turn 1 has reported it.
    pub(super) fn tidy_turns(&self) {
        let held: Vec<(RunId, Role)> = Self::workspaces_of(&self.snapshot())
            .filter(|(_, w)| !is_gate(w.role) && newest(w) > 0 && !ending(w))
            .map(|(run, w)| (run.clone(), w.role))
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
        if turns_ending(&entry) {
            return Ok(());
        }
        let (running, asleep) = self.state.take_flags(workspace);
        // A hold lasts three minutes and lapses unless renewed (P2c, "Kept awake"), so it is
        // renewed each pass while a turn runs and never let go with `off`.
        if running
            && let Some(vims_id) = entry.vims_id.as_deref()
            && self.lease_held().is_ok()
            && let Err(error) = vims.hold(vims_id, HOLD, true)
        {
            tracing::warn!(
                "factory: the hold on the {role} workspace of {run} was not renewed: {}",
                said(&error)
            );
        }
        if asleep {
            return self.start_for_sleep(vims, run, entry);
        }
        self.harvest_turn(vims, run, &entry);
        Ok(())
    }

    fn harvest_turn(&self, vims: &dyn Vims, run: &RunId, entry: &VimsWorkspace) {
        if self.lessons.is_none() || Rounds::of(entry).at_rest() || self.lease_held().is_err() {
            return;
        }
        let workspace = workspace_id(run, entry.role);
        let Some(n) = self
            .state
            .newest_ended(workspace)
            .filter(|n| *n > self.state.harvested(workspace))
        else {
            return;
        };
        let Some(vims_id) = entry.vims_id.as_deref() else {
            return;
        };
        let held = self.state.get_op(workspace, n, Slot::Harvest).is_some();
        if !held && !runs(vims, vims_id) {
            return;
        }
        let dir = scripts::session_dir(session_id(run, entry.role));
        let exec = scripts::harvest_exec(&dir);
        match poll_exec(
            vims,
            &self.state,
            workspace,
            vims_id,
            n,
            Slot::Harvest,
            &exec,
        ) {
            Ok(Polled::Pending) => {}
            Ok(Polled::Done(logs)) => {
                if self.take_lessons(run, entry.role, &logs) {
                    self.state.set_harvested(workspace, n);
                }
            }
            Ok(Polled::Ended) => tracing::warn!(
                "factory: the lessons of the {} workspace of {run} were not read after turn {n}: the command ended with no output",
                entry.role
            ),
            Err(error) => tracing::warn!(
                "factory: the lessons of the {} workspace of {run} were not read after turn {n}: {}",
                entry.role,
                said(&error)
            ),
        }
    }

    fn elapsed_ms(&self, since: u64) -> u64 {
        self.now_ms().saturating_sub(since)
    }

    pub(super) fn harvest_before_rest(&self, run: &RunId, entry: &VimsWorkspace) -> Option<String> {
        let workspace = workspace_id(run, entry.role);
        let waiting = self.owed_before_rest(run, entry);
        if waiting.is_none() {
            self.state.clear_rest_began(workspace);
        }
        waiting
    }

    fn owed_before_rest(&self, run: &RunId, entry: &VimsWorkspace) -> Option<String> {
        self.lessons.as_ref()?;
        let workspace = workspace_id(run, entry.role);
        let n = self
            .state
            .newest_ended(workspace)
            .filter(|n| *n > self.state.harvested(workspace))?;
        if Rounds::of(entry).at_rest() {
            return None;
        }
        let vims = self.client().ok()?;
        self.harvest_turn(vims, run, entry);
        if self.state.harvested(workspace) >= n {
            return None;
        }
        let held = self.state.get_op(workspace, n, Slot::Harvest).is_some();
        let vims_id = entry.vims_id.as_deref()?;
        if !held && (!runs(vims, vims_id) || self.lease_held().is_err()) {
            return None;
        }
        let began = self.state.rest_began(workspace, n, self.now_ms());
        if self.elapsed_ms(began) >= HARVEST_WAIT_MS {
            tracing::warn!(
                "factory: the lessons of the {} workspace of {run} were not read before its rest, so they are read only if it wakes",
                entry.role
            );
            return None;
        }
        Some(format!("the lessons of turn {n} are being read"))
    }

    pub(super) fn end_harvest(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
        settled: bool,
    ) -> Option<String> {
        self.lessons.as_ref()?;
        let n = newest(entry);
        let workspace = workspace_id(run, entry.role);
        if is_gate(entry.role) || n == 0 || self.state.end_harvested(workspace) {
            return None;
        }
        let vims_id = entry.vims_id.as_deref()?;
        if self.state.get_op(workspace, n, Slot::EndHarvest).is_none() {
            if !runs(vims, vims_id) {
                self.state.set_end_harvested(workspace);
                return None;
            }
            if !settled {
                if self.state.count_turn_end_pass(workspace, self.pass) < TURN_END_PASSES {
                    return Some(format!("its lessons are read once turn {n} has ended"));
                }
                tracing::warn!(
                    "factory: turn {n} of the {} workspace of {run} has not ended in {TURN_END_PASSES} passes, so its lessons are read now",
                    entry.role
                );
            }
        }
        self.lease_held().ok()?;
        let sent = self.state.end_harvest_sent(workspace, self.now_ms());
        let dir = scripts::session_dir(session_id(run, entry.role));
        let exec = scripts::harvest_exec(&dir);
        let expired = self.state.get_op(workspace, n, Slot::EndHarvest).is_none()
            && self.elapsed_ms(sent) >= HARVEST_WAIT_MS;
        let waiting = expired
            || match poll_exec(
                vims,
                &self.state,
                workspace,
                vims_id,
                n,
                Slot::EndHarvest,
                &exec,
            ) {
                Ok(Polled::Pending) => true,
                Ok(Polled::Done(logs)) => !self.take_lessons(run, entry.role, &logs),
                Ok(Polled::Ended) => {
                    tracing::warn!(
                        "factory: the lessons of the {} workspace of {run} were not read at its end: the command ended with no output",
                        entry.role
                    );
                    false
                }
                Err(error) => {
                    tracing::warn!(
                        "factory: the lessons of the {} workspace of {run} were not read at its end: {}",
                        entry.role,
                        said(&error)
                    );
                    self.state.get_op(workspace, n, Slot::EndHarvest).is_some()
                        || (error.refusal().is_none() && !error.is_not_found())
                }
            };
        if waiting {
            if self.elapsed_ms(sent) < HARVEST_WAIT_MS {
                return Some("its lessons are being read".to_owned());
            }
            tracing::warn!(
                "factory: the lessons of the {} workspace of {run} were not read in time, so it is ended without them",
                entry.role
            );
        }
        self.state.set_end_harvested(workspace);
        None
    }

    fn take_lessons(&self, run: &RunId, role: Role, logs: &str) -> bool {
        let Some(sender) = &self.lessons else {
            return false;
        };
        let Some(files) = lessons::read_harvest(logs) else {
            tracing::warn!("factory: the lessons of the {role} workspace of {run} did not read");
            return false;
        };
        let hide = lessons::checked(|text| (self.scope.hide)(text));
        let Ok(found) = lessons::harvest_texts(files, hide) else {
            tracing::warn!(
                "factory: the lessons of the {role} workspace of {run} are not added: the secret store cannot be read"
            );
            return false;
        };
        let settings = lock(self.store).settings();
        let settings = match settings {
            Ok(settings) => settings,
            Err(error) => {
                tracing::warn!(
                    "factory: the lessons of the {role} workspace of {run} are not added: the settings could not be read: {error}"
                );
                return false;
            }
        };
        let at = self.now_ms();
        let session = session_id(run, role);
        for lesson in lessons::adds(session, Some(self.scope.project), at, found, &settings) {
            sender.add(lesson);
        }
        true
    }

    /// Starts a workspace Vims put to sleep with a turn unfinished, under the next `start:<k>`
    /// (recorded as no wake), or carries on the one sent that Vims has not yet done. As a wake,
    /// it waits for the conditions and the room, and a refusal for quota, credit or a member's
    /// limit waits with Vims's reason (#364).
    fn start_for_sleep(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: VimsWorkspace,
    ) -> Result<(), WorkerError> {
        let workspace = workspace_id(run, entry.role);
        let pending = entry.sleep_starts.iter().copied().max().filter(|k| {
            let Some(key) = key_at(run, &entry, &Step::Start(*k)) else {
                return false;
            };
            if self.state.is_done(workspace, &key) {
                return false;
            }
            if self.start_settled(vims, workspace, &key) {
                self.state.mark_done(workspace, &key);
                return false;
            }
            true
        });
        let (entry, k) = match pending {
            Some(k) => (entry, k),
            None => {
                let k = Rounds::of(&entry).newest + 1;
                let written = self.write_entry(run, entry.role, |e| {
                    e.attempts.insert(Step::Start(k).to_string(), 1);
                    e.sleep_starts.insert(k);
                })?;
                if let Some(key) = key_at(run, &written, &Step::Start(k)) {
                    self.state.own_start(workspace, &key);
                }
                (written, k)
            }
        };
        let step = Step::Start(k);
        // A start Vims never took is sent only with the conditions and the room, as a wake's is
        // (P2c, "Claiming"); one held back waits, its hold noted as the run's wait.
        if self.may_start(vims, run, &entry, &step).is_err() {
            return Ok(());
        }
        match self.drive(vims, run, &entry, &step)? {
            Came::Done | Came::Pending => self.state.clear_wait(workspace, self.now_ms()),
            Came::NoAnswer(_) => self.state.clear_wait(workspace, self.now_ms()),
            // A start that ran and failed is a result, as the wake's is, and is not sent again
            // ([`retry`]): it stands as Vims's refusal would.
            Came::Failed(why) => {
                let why = text::for_comment(&format!("the workspace's start failed: {why}"));
                self.start_stands(vims, run, &entry, &step, why);
            }
            Came::Refused(refusal) => match retry(&step, attempt_of(&entry, &step), &refusal) {
                // A refusal for quota, credit or a member's limit waits with Vims's reason, as a
                // wake's does (V10): left out of `limits.minutes`, and paced by `may_start`.
                Retry::Again => {
                    self.again(run, &entry, &step)?;
                    self.refusal_waits(workspace, run, &refusal);
                }
                Retry::Fail(why) => self.start_stands(vims, run, &entry, &step, why),
            },
        }
        Ok(())
    }

    /// Whether the sleep start under `key`, which this holder has not seen done, has settled, so
    /// the sleep read now is a new one and gets a start of its own: its operation finished
    /// well, Vims no longer knows it, which says nothing of this sleep, or it ended badly and
    /// this holder did not send it. One still running, one this holder sent that ran and
    /// failed, and one that cannot be read are not settled.
    fn start_settled(&self, vims: &dyn Vims, workspace: WorkspaceId, key: &str) -> bool {
        let op = match self.op_for(vims, workspace, key) {
            Ok(Some(op)) => op,
            // Vims never took it: this holder sends it now, for this sleep.
            Ok(None) => {
                self.state.own_start(workspace, key);
                return false;
            }
            Err(_) => return false,
        };
        match vims.operation(&op) {
            Ok(shown) => match shown.state {
                OpState::Finished => true,
                // One that ended badly and that this holder neither wrote nor sent was sent by a
                // holder before it, for an earlier sleep: a new start is sent for this one.
                // After a takeover in the middle of a sleep whose start truly failed, that is
                // one more start before a failure stands, a cost accepted since the record does
                // not say which sleep a start was for. One this holder sent stands.
                OpState::Failed | OpState::Cancelled => !self.state.owns_start(workspace, key),
                OpState::Running | OpState::Refused | OpState::Other(_) => false,
            },
            Err(VimsError::Refused { refusal, .. }) => refusal.is_not_found(),
            Err(_) => false,
        }
    }

    /// A start for sleep that will not be sent again, for `why`. As the wake does, it stands
    /// only when the workspace does not run: if it runs, the start is done; if not, the turn
    /// cannot go on, and the run is stuck with `why`.
    fn start_stands(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
        step: &Step,
        why: String,
    ) {
        let workspace = workspace_id(run, entry.role);
        // The start is not sent again: it waits on a refusal no more.
        self.state.clear_wait(workspace, self.now_ms());
        let Some(vims_id) = entry.vims_id.as_deref() else {
            return;
        };
        match vims.show(vims_id) {
            Ok(shown) if shown.state == WorkspaceState::Running => {
                if let Some(key) = key_at(run, entry, step) {
                    self.state.mark_done(workspace, &key);
                }
            }
            // Vims shows the workspace at rest in a state of its own, or no longer has it: the
            // turn cannot go on. It goes stuck as a refused launch does (P2c, "Turns"), under
            // P2's turn-refused line with Vims's words quoted under it.
            Ok(shown)
                if matches!(
                    shown.state,
                    WorkspaceState::Paused | WorkspaceState::Asleep | WorkspaceState::Stopped
                ) =>
            {
                self.state
                    .see_turn(workspace, newest(entry), TurnSeen::Refused(why));
            }
            Err(VimsError::Refused { refusal, .. }) if refusal.is_not_found() => {
                self.state
                    .see_turn(workspace, newest(entry), TurnSeen::Refused(why));
            }
            // A state on the way to another, or no answer, decides nothing: the start is looked
            // at again next pass.
            Ok(_) | Err(_) => {}
        }
    }
}
