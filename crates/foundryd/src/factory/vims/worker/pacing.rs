//! The room a create or a start needs, and the waits it leaves (P2c, "Claiming"; #364).
//!
//! The vCPU of the workspaces the records of every Vims project hold as running is counted
//! against `host:vims.vcpu_limit`, Vims's account quota (#635): every workspace but one whose
//! create Vims never took, one whose stop is done, and one at rest (its newest pause is done and
//! no start after it has been taken). What this holder cannot tell after a restart is looked up
//! read-only by its key, another project's workspace that was stopped or paused is read with
//! `vims show`, and what stays unknown counts as running. Room goes by [`Turn`] within a pass. A
//! step held back, and a step Vims refused for a limit, waits as the run's wait in
//! [`VimsState`]; [`place_of`] and [`state_of`] say where each run and the project stand.
//!
//! [`place_of`]: VimsWorker::place_of
//! [`state_of`]: VimsWorker::state_of

use super::ends::{Rounds, key_at};
use super::*;

/// What a create that was refused waits on for a run slot.
const NO_SLOT: &str = "no run slot is free to send the create again";

impl VimsWorker<'_> {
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

    /// Whether another Vims project's workspace runs, as its record and Vims say (#635). Its
    /// holder is on another machine or pass, so a stop or a pause Vims answered with the
    /// workspace itself left no operation to look up by its key: once one has been asked for,
    /// what `vims show` gives decides. One Vims no longer has runs no more, as its own holder
    /// reads a stop or a removal, and one Vims does not answer for counts as running. Else it
    /// runs once its create was taken, as this project's own do. Asked once a pass, and again
    /// when its record's entry changes; a stop seen through is kept across passes.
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
        // A stop seen through is kept as this project's own are: a stopped workspace does not
        // start again, so it is not shown again while its entry names the same stop.
        let stop = key_at(run, entry, &Step::Stop);
        if stop
            .as_deref()
            .is_some_and(|key| self.state.is_done(workspace, key))
        {
            return false;
        }
        let asked = stop.is_some() || Rounds::of(entry).pauses > 0;
        let runs = match entry.vims_id.as_deref() {
            Some(id) if asked => {
                let (runs, stopped) = match vims.show(id) {
                    Ok(shown) => (
                        !matches!(
                            shown.state,
                            WorkspaceState::Paused
                                | WorkspaceState::Stopped
                                | WorkspaceState::Asleep
                        ),
                        shown.state == WorkspaceState::Stopped,
                    ),
                    Err(VimsError::Refused { refusal, .. }) if refusal.code == "NOT_FOUND" => {
                        (false, true)
                    }
                    Err(_) => (true, false),
                };
                if let Some(key) = stop.as_deref().filter(|_| stopped) {
                    self.state.mark_done(workspace, key);
                }
                runs
            }
            _ => self.runs_now_asked(vims, run, entry),
        };
        self.memo()
            .elsewhere
            .insert(workspace, (entry.clone(), runs));
        runs
    }

    /// The vCPU of the workspaces that run, by this project's records and every other Vims
    /// project's, leaving out `exclude`: each at the vCPU its record holds, or, for a record
    /// written before that was kept, at this project's gate template's machine when it is a
    /// gate's, else the build template's. The other projects' records are read now, the lock let
    /// go before Vims is asked, so a create another project's pass on this machine recorded since
    /// this pass began is counted. `Err` is why they could not be read: room is not counted.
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
            records
                .iter()
                .flat_map(|host| {
                    let HostRunBody::Vims(vims) = &host.body;
                    vims.workspaces
                        .iter()
                        .map(|w| (host.run.clone(), w.clone(), mine))
                        .collect::<Vec<_>>()
                })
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
            .map(|(_, w, _)| {
                w.vcpu.unwrap_or(if is_gate(w.role) {
                    sizes.gate
                } else {
                    sizes.build
                })
            })
            .fold(0, u32::saturating_add))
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
        room::room_left(room.vcpu_limit, self.used_vcpu(vims, sizes, exclude)?, vcpu)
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
    /// the pass gave the run no slot, the interval after the refusal has not passed, the
    /// conditions fail, or there is no room.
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
    /// asked of Vims, but for a workspace whose newest pause, or the wake after it, this holder
    /// has not seen (after a restart or a takeover, or a pause still under way): they are looked
    /// up read-only by their keys, as the vCPU count does, once a pass.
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
