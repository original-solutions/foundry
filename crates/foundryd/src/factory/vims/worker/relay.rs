use std::cell::Cell;
use std::sync::Arc;

use foundry_proto::factory::{HostSession, Keyboard, Power, SessionTask};
use foundry_proto::state::SessionState;

use super::ends::{Rounds, key_at};
use super::turns::{Ready, Sent, Skills, UNREADABLE, hidden, turns_ending};
use super::*;
use crate::factory::ledger::events::names;
use crate::factory::ledger::steps;
use crate::factory::messages;
use crate::factory::vims::relay::hook;
use crate::factory::vims::relay::owner::{Plan, Progress};
use crate::factory::vims::relay::schedule::Gate;
use crate::factory::vims::relay::scripts::{self as relay_scripts, Kind, Launch};
use crate::factory::vims::relay::sends::{Queued, TurnRead};
use crate::factory::vims::relay::{Relay, UNSIZED_VCPU};
use crate::lock::lock;
use crate::sessions::factory::BODY_PATH;

fn marked(n: u32, line: &str, body: Option<&String>) -> String {
    match body {
        Some(_) => line.to_owned(),
        None => format!("{line} [foundry message {n}]"),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Reading {
    pub state: SessionState,
    pub question: bool,
    pub refused: Option<String>,
}

pub(super) fn reading(record: &HostSession) -> Reading {
    let plain = |state| Reading {
        state,
        question: false,
        refused: None,
    };
    match (record.state, &record.failure) {
        (SessionState::Stuck, Some(failure)) => Reading {
            state: SessionState::Working,
            question: false,
            refused: Some(failure.clone()),
        },
        (SessionState::WaitingForYou, _) if record.keyboard == Keyboard::Factory => Reading {
            state: SessionState::WaitingForYou,
            question: true,
            refused: None,
        },
        (SessionState::WaitingForYou | SessionState::Idle, _)
            if record.keyboard != Keyboard::Factory =>
        {
            plain(SessionState::Working)
        }
        (state, _) => plain(state),
    }
}

pub(super) enum Unowned {
    Run { vims: String, power: Power },
    Unknown(StoreError),
    NotRun,
}

pub(super) fn unowned(
    run: &RunId,
    entry: &VimsWorkspace,
    record: Result<Option<HostSession>, StoreError>,
    launched: impl FnOnce() -> Result<bool, StoreError>,
) -> Unowned {
    let Some(vims) = entry.vims_id.clone().filter(|_| !turns_ending(entry)) else {
        return Unowned::NotRun;
    };
    match record {
        Err(error) => Unowned::Unknown(error),
        Ok(Some(record)) if record.task == (SessionTask::Factory { run: run.clone() }) => {
            Unowned::Run {
                vims,
                power: record.power,
            }
        }
        Ok(Some(_)) => Unowned::NotRun,
        Ok(None) => match launched() {
            Err(error) => Unowned::Unknown(error),
            Ok(true) => Unowned::Run {
                vims,
                power: Power::Running,
            },
            Ok(false) => Unowned::NotRun,
        },
    }
}

impl VimsView {
    pub fn with_relay(
        mut self,
        relay: &Relay,
        runs: &[HostRun],
        project: ProjectId,
        me: MachineId,
    ) -> VimsView {
        for host in runs {
            let vims = host.vims();
            if vims.turn_mode.is_headless() {
                continue;
            }
            for w in &vims.workspaces {
                if is_gate(w.role) || ending(w) {
                    continue;
                }
                let session = session_id(&host.run, w.role);
                let workspace = workspace_id(&host.run, w.role);
                let read = relay.with(session, |owner, ctx| {
                    let sent = owner.sent().unwrap_or(0);
                    let settled = owner.last_turn_settled(ctx);
                    let turn = if settled { sent } else { sent - 1 };
                    let shown = owner.record().is_some_and(|record| {
                        matches!(owner.factory_keyboard(), Some(Keyboard::HandingBack { target })
                        if record.state == SessionState::Idle
                            && sent == target
                            && u32::try_from(target).is_ok_and(|n| {
                                matches!(owner.turn(ctx, n), TurnRead::Written { .. })
                            }))
                    });
                    let mut read = owner.record().map(reading);
                    if let Some(read) = read.as_mut().filter(|_| shown) {
                        read.state = SessionState::Idle;
                    }
                    let since = owner
                        .record()
                        .filter(|record| {
                            read.as_ref().is_some_and(|read| read.state == record.state)
                        })
                        .and_then(|_| owner.quiet_since());
                    let alive = self.online
                        && owner.heard()
                        && owner.record().is_some_and(|record| {
                            record.state == SessionState::Working && record.power == Power::Running
                        });
                    (read, sent, turn, alive, since)
                });
                let (reading, prompts, turn, alive, since) = match read {
                    Some((Some(reading), sent, turn, alive, since)) => {
                        (reading, sent, turn, alive, since)
                    }
                    Some((None, sent, turn, alive, _)) => (
                        Reading {
                            state: SessionState::Starting,
                            question: false,
                            refused: None,
                        },
                        sent,
                        turn,
                        alive,
                        None,
                    ),
                    None => {
                        if relay.standing(session).is_none() {
                            let ran = || relay.launched(&host.run, session);
                            match unowned(&host.run, w, relay.record_of(session), ran) {
                                Unowned::NotRun => continue,
                                Unowned::Unknown(error) => tracing::warn!(
                                    "relay: whether session {session} is the run's could not be read: {error}"
                                ),
                                Unowned::Run { .. } => {}
                            }
                        }
                        (
                            Reading {
                                state: SessionState::Unreachable,
                                question: false,
                                refused: None,
                            },
                            0,
                            0,
                            false,
                            None,
                        )
                    }
                };
                self.session_by_workspace.insert(workspace, session);
                self.sessions.insert(
                    session,
                    turns::Seen {
                        session,
                        state: reading.state,
                        turn: SessionTurn {
                            session,
                            workspace,
                            project,
                            turn,
                            prompts,
                            question: reading.question,
                        },
                        refused: reading.refused,
                        alive,
                        record: Record {
                            owner: me,
                            version: host.generation,
                            deleted: false,
                            body: Session {
                                provider: foundry_proto::factory::Provider::Claude,
                                id: session,
                                workspace,
                                terminal: setup_terminal(&host.run, w.role),
                                model: w.model.clone().unwrap_or_default(),
                                ran_model: None,
                                state: reading.state,
                                name: None,
                                since,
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
                    },
                );
            }
        }
        self
    }
}

impl VimsWorker<'_> {
    pub(super) fn relay_run(&self, run: &RunId) -> bool {
        self.snapshot()
            .iter()
            .any(|host| &host.run == run && !host.vims().turn_mode.is_headless())
    }

    pub(super) fn relay_reown(&self) {
        let Some(relay) = &self.relay else {
            return;
        };
        let Ok(generation) = self.lease_held() else {
            return;
        };
        let held: Vec<(RunId, VimsWorkspace)> = self
            .snapshot()
            .iter()
            .filter(|host| !host.vims().turn_mode.is_headless())
            .flat_map(|host| {
                host.vims()
                    .workspaces
                    .iter()
                    .filter(|w| !is_gate(w.role) && !ending(w))
                    .map(|w| (host.run.clone(), w.clone()))
                    .collect::<Vec<_>>()
            })
            .collect();
        for (run, entry) in held {
            let session = session_id(&run, entry.role);
            if relay.owns(session) {
                if !turns_ending(&entry) {
                    self.relay_gate(relay, session, &entry);
                    self.relay_hold(relay, &run, &entry);
                }
                continue;
            }
            let record = lock(self.store).newest_host_session(session);
            let ran = || relay.launched(&run, session);
            let Unowned::Run { vims, power } = unowned(&run, &entry, record, ran) else {
                continue;
            };
            relay.own(Plan {
                session,
                workspace: workspace_id(&run, entry.role),
                vims,
                project: self.scope.project,
                task: SessionTask::Factory { run: run.clone() },
                generation,
                vcpu: entry.vcpu.unwrap_or(UNSIZED_VCPU),
                power,
                launch: None,
                prompt: None,
            });
            self.relay_gate(relay, session, &entry);
            self.relay_hold(relay, &run, &entry);
        }
    }

    fn relay_gate(&self, relay: &Relay, session: SessionId, entry: &VimsWorkspace) {
        let at_rest = Rounds::of(entry).at_rest();
        relay.with(session, |owner, _| {
            let held = owner
                .record()
                .is_some_and(|record| record.keyboard != Keyboard::Factory);
            match (at_rest, owner.gate()) {
                (true, Gate::Paused) | (false, Gate::Building | Gate::Waiting) => {}
                (true, _) if held => {}
                (true, _) => owner.set_gate(Gate::Paused),
                (false, Gate::Paused) => owner.set_gate(Gate::Building),
            }
        });
    }

    fn not_the_runs(&self, relay: &Relay, run: &RunId, entry: &VimsWorkspace) -> bool {
        let session = session_id(run, entry.role);
        let record = lock(self.store).newest_host_session(session);
        let unrecorded = matches!(record, Ok(None));
        let ran = || relay.launched(run, session);
        unrecorded && matches!(unowned(run, entry, record, ran), Unowned::NotRun)
    }

    fn relay_keyboard(&self, relay: &Relay, session: SessionId) -> Option<Keyboard> {
        relay
            .with(session, |owner, _| owner.factory_keyboard())
            .flatten()
    }

    fn relay_acted(&self, run: &RunId) -> Option<u64> {
        let events = lock(self.store).run_events(run).ok()?;
        Some(
            events
                .iter()
                .filter(|event| event.event == names::STEP_CHANGED)
                .filter_map(|event| event.data.get("step").and_then(serde_json::Value::as_str))
                .filter_map(|step| match steps::Step::parse(step) {
                    steps::Step::TurnRead { n } => Some(n),
                    _ => None,
                })
                .max()
                .unwrap_or(0),
        )
    }

    fn relay_hold(&self, relay: &Relay, run: &RunId, entry: &VimsWorkspace) {
        let session = session_id(run, entry.role);
        let workspace = workspace_id(run, entry.role);
        let now = self.now_ms();
        let Some(keyboard) = self.relay_keyboard(relay, session) else {
            return;
        };
        let target = match keyboard {
            Keyboard::Factory => {
                self.state.set_hold(workspace, run, false, now);
                return;
            }
            Keyboard::Person => {
                self.state.set_hold(workspace, run, true, now);
                return;
            }
            Keyboard::HandingBack { target } => target,
        };
        let Some(acted) = self.relay_acted(run) else {
            return;
        };
        let reminder = messages::reminder();
        let settled = relay
            .with(session, |owner, ctx| {
                let sent = owner.sent().unwrap_or(0);
                if acted >= target || sent > target {
                    owner.write_keyboard(ctx, Keyboard::Factory);
                    return (true, false);
                }
                let idle = owner
                    .record()
                    .is_some_and(|record| record.state == SessionState::Idle);
                let never = u32::try_from(target)
                    .is_ok_and(|n| matches!(owner.turn(ctx, n), TurnRead::Never));
                if idle
                    && never
                    && let Ok(n) = u32::try_from(target + 1)
                {
                    owner.send(n, marked(n, &reminder.line, None), None);
                }
                (false, owner.send_waiting())
            })
            .unwrap_or((false, false));
        match settled {
            (true, _) => self.state.set_hold(workspace, run, false, now),
            (false, uncertain) => self.state.set_hold(workspace, run, !uncertain, now),
        }
    }

    pub(super) fn relay_before_rest(&self, run: &RunId, entry: &VimsWorkspace) -> Option<String> {
        if !self.relay_run(run) || Rounds::of(entry).at_rest() {
            return None;
        }
        let relay = self.relay.as_ref()?;
        if self
            .relay_keyboard(relay, session_id(run, entry.role))
            .is_some_and(|keyboard| keyboard != Keyboard::Factory)
        {
            return Some("a person holds the session, so its gate is not paused".into());
        }
        let ready = relay.with(session_id(run, entry.role), |owner, _| owner.rest())?;
        (!ready)
            .then(|| "the session's journal is read and its pane captured before its rest".into())
    }

    pub(super) fn relay_asleep_at_rest(
        &self,
        workspace: WorkspaceId,
        run: &RunId,
        entry: &VimsWorkspace,
    ) -> Option<Result<(), WorkerError>> {
        if !self.relay_run(run) {
            return None;
        }
        let relay = self.relay.as_ref()?;
        let sent = relay
            .with(session_id(run, entry.role), |owner, _| {
                let idle = owner.record().is_some_and(|record| {
                    record.state == SessionState::Idle && record.keyboard == Keyboard::Factory
                });
                owner.sent().filter(|sent| idle && *sent >= 1)
            })
            .flatten()?;
        let idle_and_read = self.relay_acted(run)? >= sent;
        let vims_id = entry.vims_id.as_deref()?;
        let asleep = idle_and_read
            && self.client().ok()?.show(vims_id).is_ok_and(|shown| {
                matches!(shown.state, WorkspaceState::Asleep | WorkspaceState::Paused)
            });
        if !asleep {
            return None;
        }
        let rounds = Rounds::of(entry);
        let k = if rounds.at_rest() {
            rounds.pauses
        } else {
            rounds.pauses + 1
        };
        let step = Step::Pause(k);
        let entry = match self.owe(run, entry.clone(), &step) {
            Ok(entry) => entry,
            Err(error) => return Some(Err(error)),
        };
        if let Some(key) = key_at(run, &entry, &step) {
            self.state.mark_done(workspace, &key);
        }
        self.relay_rested(run, &entry);
        Some(Ok(()))
    }

    pub(super) fn relay_rested(&self, run: &RunId, entry: &VimsWorkspace) {
        if let Some(relay) = self.relay.as_ref().filter(|_| self.relay_run(run)) {
            relay.with(session_id(run, entry.role), |owner, _| owner.rested());
        }
    }

    pub(super) fn relay_woke(&self, run: &RunId, entry: &VimsWorkspace) {
        if let Some(relay) = self.relay.as_ref().filter(|_| self.relay_run(run)) {
            relay.with(session_id(run, entry.role), |owner, _| {
                owner.set_gate(Gate::Building)
            });
        }
    }

    pub(super) fn relay_halted(&self, run: &RunId, entry: &VimsWorkspace) {
        if let Some(relay) = self.relay.as_ref().filter(|_| self.relay_run(run)) {
            relay.with(session_id(run, entry.role), |owner, _| {
                owner.set_halted(true)
            });
        }
    }

    fn relay_of(&self) -> Result<&Arc<Relay>, WorkerError> {
        self.relay.as_ref().ok_or_else(|| {
            WorkerError::Failed("this machine runs no relay for the run's sessions".into())
        })
    }

    pub(super) fn relay_start(
        &self,
        run: &RunId,
        entry: &VimsWorkspace,
        start: FactoryStart,
        first: Message,
    ) -> Result<SessionId, WorkerError> {
        let relay = self.relay_of()?;
        let session = session_id(run, entry.role);
        if turns_ending(entry) {
            return Err(WorkerError::Failed(format!(
                "the turns of the {} workspace of {run} were ended, so its session does not run",
                entry.role
            )));
        }
        if first.body.is_some() && !first.line.contains(BODY_PATH) {
            return Err(WorkerError::Failed(
                "the first message has a body and its line names no file".into(),
            ));
        }
        let queued = |relay: &Relay| {
            relay
                .with(session, |owner, _| {
                    owner.sent().is_some() || owner.send_waiting()
                })
                .unwrap_or(false)
        };
        let gone = relay
            .with(session, |owner, _| owner.gone())
            .unwrap_or(false);
        if relay.owns(session) && queued(relay) && !gone {
            return Ok(session);
        }
        let unresumable = gone
            && relay
                .with(session, |owner, ctx| {
                    owner.sent().is_some_and(|sent| sent >= 1)
                        && owner.claude_session(ctx).is_none()
                })
                .unwrap_or(false);
        if unresumable {
            return Err(WorkerError::Failed(
                "the session ended after its brief was typed and kept no Claude session to resume, so a fresh launch would start without the brief".into(),
            ));
        }
        let vims = self.client()?;
        let Some(vims_id) = entry.vims_id.clone() else {
            return Err(WorkerError::Unreachable(
                "the workspace has no Vims id yet".into(),
            ));
        };
        let generation = self.lease_held()?;
        let extra = self.relay_skills(vims, run, entry, &start.builder, session)?;
        let checkout = match self.checkout_path(vims, workspace_id(run, entry.role))? {
            Ok(path) => path,
            Err(why) => return Err(WorkerError::Failed(text::for_comment(&why))),
        };
        let model = start.model.clone();
        let effort = start.effort.clone();
        let folder = relay_scripts::session_dir(session);
        let kind = Kind::Factory {
            effort,
            extra,
            builder: start.builder.clone(),
        };
        let hooks = hook::settings(&kind, &folder, &self.scope.repo).to_string();
        let line = first
            .line
            .replace(BODY_PATH, &relay_scripts::body_path(&folder, 1));
        let body = first.body.map(|body| self.for_vims(body));
        let Some((line, body)) = self.hidden_launch(line, body) else {
            return Err(WorkerError::Failed(UNREADABLE.into()));
        };
        let resume = if gone {
            relay
                .with(session, |owner, ctx| owner.claude_session(ctx))
                .flatten()
        } else {
            None
        };
        let launch = Launch {
            checkout,
            model,
            resume,
            kind,
            hooks,
        };
        if gone {
            relay.with(session, |owner, _| owner.relaunch(launch));
        } else if !relay.owns(session) {
            relay.own(Plan {
                session,
                workspace: workspace_id(run, entry.role),
                vims: vims_id,
                project: self.scope.project,
                task: SessionTask::Factory { run: run.clone() },
                generation,
                vcpu: entry.vcpu.unwrap_or(UNSIZED_VCPU),
                power: Power::Running,
                launch: Some(launch),
                prompt: None,
            });
        }
        let queued = relay.with(session, |owner, _| {
            owner.send(1, marked(1, &line, body.as_ref()), body);
        });
        if queued.is_none() {
            return Err(WorkerError::Unreachable(
                "the relay holds no owner for the session yet".into(),
            ));
        }
        Ok(session)
    }

    fn relay_skills(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        entry: &VimsWorkspace,
        builder: &str,
        session: SessionId,
    ) -> Result<Vec<String>, WorkerError> {
        let folder = relay_scripts::session_dir(session);
        let entry = if entry.attempts.contains_key(&Step::Skills.to_string()) {
            entry.clone()
        } else {
            let attempt = self
                .latest_delivery(vims, run, entry)
                .ok()
                .flatten()
                .map_or(1, |(attempt, _)| attempt);
            self.write_entry(run, entry.role, |e| {
                e.attempts.insert(Step::Skills.to_string(), attempt);
            })?
        };
        let ready: Cell<Option<Ready>> = Cell::new(None);
        let first = !self
            .relay_of()?
            .launched(run, session)
            .map_err(|error| WorkerError::Unreachable(error.to_string()))?;
        match self.carry_skills(
            vims,
            run,
            &entry,
            Sent {
                dir: &folder,
                builder,
            },
            &ready,
            first,
        )? {
            Skills::Carried(_) => Ok(vec![
                "--add-dir".to_owned(),
                format!("{folder}/skills"),
                "--append-system-prompt".to_owned(),
                crate::lessons::lessons_prompt(std::path::Path::new(&format!("{folder}/skills"))),
            ]),
            Skills::Failed(why) => Err(WorkerError::Failed(why)),
            Skills::Waiting => Err(WorkerError::Unreachable(
                "the skills are still being delivered".into(),
            )),
        }
    }

    pub(super) fn relay_send(
        &self,
        run: &RunId,
        entry: &VimsWorkspace,
        message: Message,
        only_if_prompts: Option<u64>,
    ) -> Result<u64, SendRefused> {
        let session = session_id(run, entry.role);
        let relay = self.relay_of().map_err(|e| SendRefused::Failed {
            reason: e.to_string(),
            prompts: None,
        })?;
        if end_recorded(entry) {
            return Err(SendRefused::NoSuchSession);
        }
        if !relay.owns(session) {
            if self.not_the_runs(relay, run, entry) {
                return Err(SendRefused::NoSuchSession);
            }
            return Err(SendRefused::Failed {
                reason: "this machine's relay holds no current owner for the session".into(),
                prompts: None,
            });
        }
        if message.body.is_some() && !message.line.contains(BODY_PATH) {
            return Err(SendRefused::BodyWithoutPath);
        }
        let held = relay
            .with(session, |owner, ctx| {
                (
                    owner.record().is_some(),
                    owner.sent().unwrap_or(0),
                    owner.queued().cloned(),
                    owner.waiting().map(str::to_owned),
                    owner.last_turn_settled(ctx),
                )
            })
            .ok_or(SendRefused::NoSuchSession)?;
        let (settled_owner, sent, queued, waiting, settled) = held;
        if !settled_owner {
            return Err(SendRefused::Failed {
                reason: "the session's owner is still settling".into(),
                prompts: None,
            });
        }
        let failed = |reason: String| SendRefused::Failed {
            reason,
            prompts: Some(sent),
        };
        if only_if_prompts.is_some_and(|count| sent > count) {
            return Err(SendRefused::CountRose { now: sent });
        }
        let allowed = match self.relay_keyboard(relay, session) {
            Some(Keyboard::Person) => false,
            Some(Keyboard::HandingBack { target }) => {
                sent == target && message == messages::reminder()
            }
            _ => true,
        };
        if !allowed {
            return Err(SendRefused::NotIdle);
        }
        let n = u32::try_from(sent + 1).map_err(|_| failed("too many messages".into()))?;
        let folder = relay_scripts::session_dir(session);
        let line = message
            .line
            .replace(BODY_PATH, &relay_scripts::body_path(&folder, n));
        let this = self
            .hidden_launch(line, message.body.map(|body| self.for_vims(body)))
            .map(|(line, body)| Queued {
                n,
                line: marked(n, &line, body.as_ref()),
                body,
            });
        if let Some(queued) = queued {
            return Err(match this {
                Some(this) if this != queued => SendRefused::NotIdle,
                _ => failed(match waiting {
                    Some(why) => format!("message {} is queued and not typed yet: {why}", queued.n),
                    None => format!("message {} is queued and not typed yet", queued.n),
                }),
            });
        }
        if !settled {
            return Err(SendRefused::NotIdle);
        }
        let Some(this) = this else {
            return Err(SendRefused::SecretsUnreadable);
        };
        relay
            .with(session, |owner, _| owner.send(this.n, this.line, this.body))
            .ok_or(SendRefused::NoSuchSession)?;
        Err(failed(format!("message {n} is queued and not typed yet")))
    }

    pub(super) fn relay_turn(
        &self,
        run: &RunId,
        entry: &VimsWorkspace,
        n: u64,
    ) -> Result<TurnText, WorkerError> {
        let session = session_id(run, entry.role);
        let relay = self.relay_of()?;
        let n = u32::try_from(n)
            .ok()
            .filter(|n| *n >= 1)
            .ok_or_else(|| WorkerError::Failed(format!("turn {n} was not launched")))?;
        let read = relay
            .with(session, |owner, ctx| owner.turn(ctx, n))
            .ok_or_else(|| WorkerError::Failed("the relay holds no such session".into()))?;
        let withheld = match self.relay_keyboard(relay, session) {
            Some(Keyboard::Person) => true,
            Some(Keyboard::HandingBack { target }) => u64::from(n) != target,
            _ => false,
        };
        if withheld {
            return Err(WorkerError::Unreachable(format!(
                "turn {n} is held back while a person has the session"
            )));
        }
        match read {
            TurnRead::Written { message, error } => Ok(TurnText {
                message: hidden(&message, &self.scope.repo),
                question: None,
                api_error: error,
            }),
            TurnRead::Pending => Err(WorkerError::Unreachable(format!(
                "turn {n} is not written yet"
            ))),
            TurnRead::Never => Err(WorkerError::NotWritten(format!(
                "turn {n} will not be written: its session ended before writing it"
            ))),
        }
    }

    pub(super) fn relay_end(&self, run: &RunId, entry: &VimsWorkspace) -> Result<(), WorkerError> {
        let session = session_id(run, entry.role);
        let relay = self.relay_of()?;
        if turns_ending(entry) {
            return Ok(());
        }
        let end = |sent: Option<u64>| {
            let n = u32::try_from(sent.unwrap_or(0)).unwrap_or(u32::MAX);
            self.owe(run, entry.clone(), &Step::EndTurn(n)).map(|_| ())
        };
        let halted = entry.vims_id.as_deref().and_then(|vims_id| {
            relay.with(session, |owner, ctx| {
                let running = match self.client()?.show(vims_id) {
                    Ok(shown) => shown.state == WorkspaceState::Running,
                    Err(VimsError::Refused { refusal, .. }) if refusal.is_not_found() => false,
                    Err(error) => {
                        return Err(WorkerError::Unreachable(format!(
                            "whether the workspace runs cannot be read ({})",
                            said(&error)
                        )));
                    }
                };
                if running {
                    return Ok(None);
                }
                if !owner.ends_without_kill(ctx) {
                    return Err(WorkerError::Unreachable(
                        "the session's owner is not ready to end it".into(),
                    ));
                }
                owner.set_halted(true);
                Ok(Some(owner.sent()))
            })
        });
        if let Some(sent) = halted.transpose()?.flatten() {
            return end(sent);
        }
        match relay.with(session, |owner, ctx| (owner.kill(ctx), owner.sent())) {
            None if ending(entry) || self.not_the_runs(relay, run, entry) => Ok(()),
            None => Err(WorkerError::Unreachable(
                "the relay holds no owner for the session yet, so it is not killed yet".into(),
            )),
            Some((Progress::Done, sent)) => end(sent),
            Some((Progress::Overtaken, _)) => Err(WorkerError::Unreachable(
                "the session's owner was overtaken, so it is killed once it is owned again".into(),
            )),
            Some((Progress::Waiting, _)) => Err(WorkerError::Unreachable(
                "the session's owner is not ready to end it".into(),
            )),
            Some((Progress::Failed(why), _)) => Err(WorkerError::Failed(why)),
        }
    }
}
