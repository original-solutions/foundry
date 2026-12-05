//! The room a create or a start needs, and the waits it leaves (P2c, "Claiming"; #364).
//!
//! A create or a start asks the acting coordinator for room through `Room.asker`, which every
//! daemon sets: the coordinator counts and orders the asks (`admission`), and the step waits with
//! its reason until granted. With no asker the holder counts for itself, as #723 does: the vCPU of
//! the workspaces the records hold as running (not one whose create Vims never took, whose stop is
//! done, or at rest) against `host:vims.vcpu_limit`, unknowns as running, room by [`Turn`] within
//! a pass. A step held back, or refused by Vims for a limit, waits as the run's wait in
//! [`VimsState`]; [`place_of`] and [`state_of`] say where each run and the project stand.
//!
//! [`place_of`]: VimsWorker::place_of
//! [`state_of`]: VimsWorker::state_of

use super::ends::{Rounds, attempt_of, key_at, reached};
use super::*;
use crate::factory::vims::admission::{self, Admitted, RoomAsk};

pub(super) enum Hold {
    ForRoom(String),
    Failing(String),
}

impl Hold {
    fn excused(&self) -> bool {
        matches!(self, Self::ForRoom(_))
    }

    pub(super) fn into_reason(self) -> String {
        match self {
            Self::ForRoom(why) | Self::Failing(why) => why,
        }
    }
}

/// What a create that was refused waits on for a run slot.
const NO_SLOT: &str = "no run slot is free to send the create again";

const KEEP_EVERY: u64 = 5 * 60_000;

impl VimsWorker<'_> {
    pub(super) fn keep_excused(&self) {
        let now = self.now_ms();
        let runs: Vec<(RunId, Vec<(u64, u64)>)> = self
            .snapshot()
            .iter()
            .map(|host| {
                let HostRunBody::Vims(vims) = &host.body;
                (host.run.clone(), vims.excused.clone())
            })
            .collect();
        for (run, recorded) in runs {
            let spans = self.state.excused(&run, now);
            if spans.is_empty() {
                continue;
            }
            let recorded = merge(recorded);
            let merged = merge(recorded.iter().copied().chain(spans));
            let ended = self
                .state
                .closed_spans(&run)
                .into_iter()
                .any(|span| !covered(&recorded, span));
            if !ended && measure(&merged) < measure(&recorded) + KEEP_EVERY {
                continue;
            }
            if let Err(error) = self.write(&run, |vims| vims.excused = merged) {
                tracing::warn!("factory: the excused time of {run} was not recorded: {error}");
            }
        }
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
            let taken = entry
                .attempts
                .get(&Step::Create.to_string())
                .is_some_and(|from| {
                    !matches!(
                        self.follow_create(vims, run, entry.role, *from),
                        Ok(Followed::Never(_) | Followed::Refused { .. })
                    )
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

    fn runs_elsewhere(&self, vims: &dyn Vims, run: &RunId, entry: &VimsWorkspace) -> bool {
        let workspace = workspace_id(run, entry.role);
        let known = self
            .memo()
            .elsewhere
            .get(&workspace)
            .filter(|(seen, _)| seen == entry)
            .map(|(_, runs)| *runs);
        if let Some(runs) = known {
            return runs;
        }
        let stop = key_at(run, entry, &Step::Stop);
        if stop
            .as_deref()
            .is_some_and(|key| self.state.is_stopped_elsewhere(workspace, key))
        {
            return false;
        }
        let rounds = Rounds::of(entry);
        let asked = stop.is_some()
            || rounds.at_rest()
            || (rounds.pauses > 0
                && !self.start_taken(vims, run, entry, &Step::Start(rounds.newest_wake)));
        let runs = match entry.vims_id.as_deref() {
            Some(id) if asked => {
                let (runs, stopped) = match vims.show(id) {
                    Ok(shown) => (
                        !reached(&Step::Pause(rounds.pauses), &shown.state),
                        reached(&Step::Stop, &shown.state),
                    ),
                    Err(VimsError::Refused { refusal, .. }) if refusal.code == "NOT_FOUND" => {
                        (false, true)
                    }
                    Err(_) => (true, false),
                };
                if let Some(key) = stop.as_deref().filter(|_| stopped) {
                    self.state.mark_stopped_elsewhere(workspace, key);
                }
                runs
            }
            Some(_) if rounds.pauses > 0 => true,
            _ => self.runs_now_asked(vims, run, entry),
        };
        self.memo()
            .elsewhere
            .insert(workspace, (entry.clone(), runs));
        runs
    }

    /// The vCPU of the workspaces every Vims project's records hold as running, leaving out
    /// `exclude`: each at its record's vCPU, else this project's gate or build template's.
    fn used_vcpu(
        &self,
        vims: &dyn Vims,
        sizes: Sizes,
        exclude: Option<WorkspaceId>,
    ) -> Result<u32, String> {
        let others = self
            .store
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .host_runs_beside(&self.scope.repo)
            .map_err(|error| {
                format!("the other Vims projects' host runs could not be read: {error}")
            })?;
        let entries = |records: &[HostRun], mine: bool| {
            Self::workspaces_of(records)
                .map(|(run, w)| (run.clone(), w.clone(), mine))
                .collect::<Vec<_>>()
        };
        let mut held = entries(&self.snapshot(), true);
        held.extend(entries(&others, false));
        Ok(held
            .iter()
            .filter(|(run, w, _)| Some(workspace_id(run, w.role)) != exclude)
            .filter(|(run, w, mine)| {
                if *mine {
                    self.runs_now(vims, run, w)
                } else {
                    self.runs_elsewhere(vims, run, w)
                }
            })
            .map(|(_, w, _)| w.vcpu.unwrap_or(sizes.of(is_gate(w.role))))
            .fold(0, u32::saturating_add))
    }

    pub(super) fn keep_vcpu(&self) {
        let missing: Vec<(RunId, Role, u32)> = Self::workspaces_of(&self.snapshot())
            .filter(|(_, w)| w.vcpu.is_none())
            .filter_map(|(run, w)| Some((run.clone(), w.role, self.machine_vcpu(w.role)?)))
            .collect();
        for (run, role, vcpu) in missing {
            let written = self.write(&run, |vims| {
                if let Some(w) = vims.workspaces.iter_mut().find(|w| w.role == role) {
                    w.vcpu.get_or_insert(vcpu);
                }
            });
            if let Err(error) = written {
                tracing::warn!(
                    "factory: the vCPU of the {role} workspace of {run} was not recorded: {error}"
                );
            }
        }
    }

    pub(super) fn forget_stops_gone(&self) {
        let others = match self
            .store
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .host_runs_beside(&self.scope.repo)
        {
            Ok(others) => others,
            Err(error) => {
                tracing::warn!(
                    "factory: the other Vims projects' host runs could not be read, so no seen-through stop is forgotten this pass: {error}"
                );
                return;
            }
        };
        let held: HashSet<(WorkspaceId, String)> = Self::workspaces_of(&self.snapshot())
            .chain(Self::workspaces_of(&others))
            .filter_map(|(run, w)| {
                key_at(run, w, &Step::Stop).map(|key| (workspace_id(run, w.role), key))
            })
            .collect();
        self.state.forget_stopped_elsewhere(&held);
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
        (key, kind): (String, AskKind),
    ) -> Result<(), Hold> {
        if let Some(asker) = &room.asker {
            return match asker.ask(RoomAsk { key, kind, vcpu }) {
                Admitted::Granted => Ok(()),
                Admitted::Waiting(why) => Err(Hold::ForRoom(why)),
            };
        }
        let used = self
            .used_vcpu(vims, sizes, exclude)
            .map_err(Hold::Failing)?;
        room::room_left(room.vcpu_limit, used, vcpu).map_err(Hold::ForRoom)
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
        (turn, key): (Turn, String),
    ) -> Result<(), Hold> {
        if room.asker.is_some() {
            return self.room_for(vims, room, sizes, vcpu, exclude, (key, kind_of(turn)));
        }
        if self.behind(turn) {
            return Err(Hold::ForRoom(HELD_FOR_ROOM.to_owned()));
        }
        self.room_for(vims, room, sizes, vcpu, exclude, (key, kind_of(turn)))
            .inspect_err(|no| {
                if no.excused() {
                    self.held_for_room.fetch_min(turn as u8, Ordering::SeqCst);
                }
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

    /// Whether the create or start of `workspace` is held back, for its refusal for quota,
    /// credit or a member's limit, until `feedback_seconds` have passed. Room by our own count is
    /// asked after that, for every limit. A step that waits this out asks no room, so it holds no
    /// later turn of the pass back from room that frees up meanwhile.
    fn waiting_out(&self, workspace: WorkspaceId) -> bool {
        let Some(room) = &self.paced else {
            return false;
        };
        matches!(
            self.state.refusal(workspace),
            Some((_, at)) if room.now < at.saturating_add(room.retry_after)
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
        (turn, key): (Turn, String),
        size: impl Fn(&Sizes) -> u32,
    ) -> Result<(), WorkerError> {
        let Some(room) = &self.paced else {
            return Ok(());
        };
        // Only a hold for room is excused from `limits.minutes`: a condition that fails is not.
        let checked = match &room.ready {
            Ok(sizes) => self.room_in_turn(vims, room, *sizes, size(sizes), exclude, (turn, key)),
            Err(why) => Err(Hold::Failing(why.reason().to_owned())),
        };
        checked.map_err(|no| {
            let excuse = no.excused();
            let why = no.into_reason();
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
        let asked = key_at(run, entry, step)
            .unwrap_or_else(|| key(run, entry.role, step, attempt_of(entry, step)));
        self.start_room(
            vims,
            run,
            workspace,
            Some(workspace),
            (Turn::Wake, asked),
            |sizes| sizes.build,
        )
    }

    /// Whether the retry of a create Vims refused is held back this pass, which notes the wait:
    /// the pass gave the run no slot, the interval after the refusal has not passed, the
    /// conditions fail, or there is no room.
    pub(super) fn hold_retry(
        &self,
        vims: &dyn Vims,
        run: &RunId,
        workspace: WorkspaceId,
        asked: String,
    ) -> bool {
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
                        (Turn::Round, asked),
                    )
                    .err()
                    .map(|no| {
                        let excused = no.excused();
                        (no.into_reason(), excused)
                    }),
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

    /// Where `run` stands on this host, from the records, what this holder knows and the pass's
    /// one Vims listing (each workspace's power). Nothing else is asked of Vims, but for a workspace
    /// whose newest pause, or its wake, this holder has not seen (after a restart, a takeover or
    /// a pause under way): those are looked up read-only by their keys once a pass, as vCPU is.
    pub(super) fn place_of(&self, run: &RunId) -> Option<HostPlace> {
        let (entries, recorded): (Vec<VimsWorkspace>, Vec<(u64, u64)>) = {
            let held = self.snapshot();
            let mut found = held.iter().filter(|host| host.run == *run);
            found.next().map_or_else(Default::default, |host| {
                let HostRunBody::Vims(vims) = &host.body;
                (vims.workspaces.clone(), vims.excused.clone())
            })
        };
        let ignored: HashSet<WorkspaceId> = entries
            .iter()
            .filter(|w| ending(w))
            .map(|w| workspace_id(run, w.role))
            .collect();
        let waits_on = self.state.waits_of(run, &ignored);
        let mut excused = self.state.excused(run, self.now_ms());
        let own = merge(excused.iter().copied());
        excused.extend(recorded.into_iter().filter(|span| !covered(&own, *span)));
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
            if rounds.pauses == 0 || ending(w) {
                return false;
            }
            let paused = known(w, &Step::Pause(rounds.pauses));
            let woken = rounds.wakes >= rounds.pauses;
            if paused && !woken {
                return true;
            }
            if paused && taken(w, &Step::Start(rounds.newest_wake)) {
                return false;
            }
            // A pause, or the wake after it, this holder has not seen: at rest when the workspace
            // does not run, as the lookups by key read it (P2c, "Keys"), once a pass.
            let workspace = workspace_id(run, w.role);
            if let Some(rested) = self.memo().rested.get(&workspace).copied() {
                return rested;
            }
            let rested = self.client().is_ok_and(|vims| !self.runs_now(vims, run, w));
            self.memo().rested.insert(workspace, rested);
            rested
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
        let listing = self.listing();
        let workspaces: Vec<OnHost> = entries
            .iter()
            .filter(|w| !ending(w))
            .map(|w| self.on_host(run, w, listing.as_deref().map(Vec::as_slice)))
            .collect();
        let power = workspaces
            .iter()
            .find(|w| w.name == active)
            .map_or(Power::Unknown, |w| w.power);
        Some(HostPlace {
            workspace: active,
            waits_on,
            rested,
            slotless,
            excused,
            power: Some(power),
            workspaces,
        })
    }

    pub(super) fn claim_key(&self, gate: bool) -> String {
        let n = self.snapshot().len() + 1 + self.claims.fetch_add(1, Ordering::SeqCst);
        if gate {
            format!("foundry/{}/gate-claim:{n}", self.scope.repo)
        } else {
            admission::claim_key(&self.scope.repo, n)
        }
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

fn kind_of(turn: Turn) -> AskKind {
    match turn {
        Turn::Wake => AskKind::Wake,
        Turn::Gate => AskKind::Gate,
        Turn::Round => AskKind::Resume,
        Turn::Claim => AskKind::Claim,
    }
}
