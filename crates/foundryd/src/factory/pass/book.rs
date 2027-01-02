use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use foundry_proto::factory::{Priority, Provider, RunId};
use foundry_proto::ids::{MachineId, ProjectId, SessionId, WorkspaceId};
use foundry_proto::settings::SharedSettings;

use super::{Known, launched, placements};
use crate::factory::council::ready;
use crate::factory::director_thread::sessions::QuestionPlace;
use crate::factory::gate;
use crate::factory::ledger::steps::QueuedKind;
use crate::factory::lifecycle::State;
use crate::factory::placing;
use crate::factory::runs::progress::is_a_persons;
use crate::factory::worker::FleetView;
use crate::lock::lock;
use crate::sessions::factory::CouncilStart;

#[derive(Debug, Default)]
pub struct Book {
    state: Mutex<BookState>,
}

#[derive(Debug, Default)]
pub(super) struct BookState {
    pub(super) held: BTreeMap<ProjectId, Held>,
    pub(super) holds: BTreeMap<ProjectId, Vec<Hold>>,
    epochs: BTreeMap<ProjectId, u64>,
    grants: u64,
    pub(super) granted: BTreeMap<ProjectId, u64>,
    pub(super) waiting: BTreeMap<ProjectId, Mark>,
    pub(super) seen: BTreeMap<ProjectId, BTreeMap<ProjectId, (u64, u32)>>,
    pub(super) queue: Vec<Queued>,
    threads: Vec<ThreadSlot>,
    question: Option<Hold>,
}

#[derive(Debug)]
struct ThreadSlot {
    hold: Hold,
    starting: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Queued {
    pub(super) project: ProjectId,
    pub(super) run: RunId,
    pub(super) attempt: u32,
    pub(super) need: placing::Need,
    pub(super) room: bool,
    pub(super) login: String,
    pub(super) provider: Provider,
    pub(super) since: u64,
    pub(super) floor: placing::Floor,
    pass: Option<u64>,
    seen: BTreeMap<ProjectId, u32>,
}

impl Queued {
    fn live_for(&self, viewer: ProjectId) -> bool {
        self.project == viewer || self.seen.get(&viewer).copied().unwrap_or(0) < 2
    }

    fn live(&self) -> bool {
        self.seen.values().all(|passes| *passes < 2)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Waited {
    pub(super) run: RunId,
    pub(super) attempt: u32,
    pub(super) kind: QueuedKind,
    pub(super) ms: u64,
    pub(super) login: String,
    pub(super) provider: Provider,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Mark {
    pass: u64,
    login: String,
    pub(super) name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Claimant {
    pub project: ProjectId,
    pub priority: Priority,
    pub runs: u32,
    pub granted: Option<u64>,
}

fn claim_order(a: &Claimant, b: &Claimant) -> Ordering {
    let left = (u64::from(a.runs) + 1) * u64::from(b.priority.weight());
    let right = (u64::from(b.runs) + 1) * u64::from(a.priority.weight());
    left.cmp(&right)
        .then(a.runs.cmp(&b.runs))
        .then(a.granted.cmp(&b.granted))
        .then(a.project.cmp(&b.project))
}

pub(super) fn stronger(a: &Claimant, b: &Claimant) -> bool {
    claim_order(a, b).is_lt()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Held {
    pub(super) runs: u32,
    pub(super) gates: u32,
    pub(super) shadows: BTreeSet<String>,
    pub(super) placing: Vec<Placing>,
    pub(super) queued: Vec<Waited>,
}

impl Held {
    fn slots(&self) -> Held {
        Held {
            runs: self.runs,
            gates: self.gates,
            ..Held::default()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Placing {
    pub(super) run: RunId,
    pub(super) launches: usize,
    pub(super) session: Option<(WorkspaceId, SessionId)>,
    pub(super) record: Option<(MachineId, u64)>,
    pub(super) state: Option<State>,
    pub(super) placements: usize,
    pub(super) given_up: bool,
    pub(super) placed: Option<MachineId>,
    pub(super) left: Option<MachineId>,
    pub(super) gate: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Hold {
    machine: MachineId,
    run: Option<RunId>,
    launches: usize,
    state: Option<State>,
    placements: usize,
    session: Option<(WorkspaceId, SessionId)>,
    session_at: Option<u64>,
    gate: Option<String>,
    workspace: Option<WorkspaceId>,
}

impl Hold {
    fn is_unnamed_claim(&self) -> bool {
        self.run.is_none() && self.gate.is_none()
    }

    fn picked(machine: MachineId) -> Self {
        Hold {
            machine,
            run: None,
            launches: 0,
            state: None,
            placements: 0,
            session: None,
            session_at: None,
            gate: None,
            workspace: None,
        }
    }

    fn noted(&mut self, (owner, version): (MachineId, u64)) {
        self.session_at = Some(if owner == self.machine { version } else { 0 });
    }

    fn note(&mut self, project: ProjectId, view: &dyn FleetView) {
        if self.session_at.is_some() {
            return;
        }
        if let Some(name) = &self.gate {
            let named = view.workspaces_named(project, name);
            if let Some(workspace) = named.into_iter().find(|held| !is_a_persons(&held.body)) {
                self.workspace = Some(workspace.body.id);
            }
            let Some(workspace) = self.workspace else {
                return;
            };
            if let Some(record) = view.session_of(workspace) {
                self.noted((record.owner, record.version));
            } else if view.archived(workspace) {
                self.session_at = Some(0);
            }
            return;
        }
        self.note_session(view);
    }

    fn note_session(&mut self, view: &dyn FleetView) {
        if self.session_at.is_some() {
            return;
        }
        let Some((workspace, id)) = self.session else {
            return;
        };
        match view.session_of(workspace) {
            Some(record) if record.body.id == id => {
                self.noted((record.owner, record.version));
            }
            _ if view.session_state(id).is_some_and(|state| state.is_ended())
                || view.archived(workspace) =>
            {
                self.session_at = Some(0);
            }
            _ => {}
        }
    }

    fn counts(&self, view: &dyn FleetView) -> bool {
        match (self.session_at, placing::sampled(view, self.machine)) {
            (Some(at), Some(newest)) => newest <= at,
            _ => true,
        }
    }
}

pub(super) struct Queueing<'a> {
    pub(super) book: &'a Book,
    pub(super) ticket: Ticket,
    pub(super) pass: u64,
}

impl Queueing<'_> {
    pub(super) fn place_alone(
        &self,
        view: &dyn FleetView,
        settings: &SharedSettings,
        login: &str,
        need: placing::Need,
        name: &str,
    ) -> Result<MachineId, placing::Refused> {
        let mut state = self.book.lock();
        let on = state.counted(view);
        let kept = state.for_gates(
            view,
            settings,
            &settings.paused,
            Some(self.ticket.project),
            None,
            need,
        );
        let count = |machine| on.get(&machine).copied().unwrap_or(0);
        let project = self.ticket.project;
        let who = placing::For::project(login, settings, project).heard_in(project);
        let picked = placing::place_check(view, settings, who, need, &count, &kept)?;
        if state.current(self.ticket) {
            let holds = state.holds.entry(self.ticket.project).or_default();
            holds.retain(|hold| hold.run.is_some() || hold.gate.as_deref() != Some(name));
            holds.push(Hold {
                gate: Some(name.to_owned()),
                ..Hold::picked(picked)
            });
        }
        Ok(picked)
    }
}

impl placing::GateRoom for Queueing<'_> {
    fn wait(&self, wait: placing::GateWait<'_>) -> placing::InLine {
        let mut state = self.book.lock();
        let alone = placing::InLine {
            since: wait.since.unwrap_or(wait.now),
            place: 1,
            of: 1,
        };
        if !state.current(self.ticket) {
            return alone;
        }
        let project = self.ticket.project;
        let review = reviews(wait.need);
        let kept = state
            .queue
            .iter()
            .find(|entry| {
                entry.project == project
                    && &entry.run == wait.run
                    && entry.attempt == wait.attempt
                    && reviews(entry.need) == review
            })
            .map(|entry| entry.since);
        state
            .queue
            .retain(|entry| entry.project != project || &entry.run != wait.run);
        let since = wait.since.or(kept).unwrap_or_else(|| {
            let last = state.queue.iter().map(|entry| entry.since).max();
            last.map_or(wait.now, |last| wait.now.max(last.saturating_add(1)))
        });
        state.queue.push(Queued {
            project,
            run: wait.run.clone(),
            attempt: wait.attempt,
            need: wait.need,
            room: wait.room,
            login: wait.login.to_owned(),
            provider: wait.provider,
            since,
            floor: wait.floor,
            pass: Some(self.pass),
            seen: BTreeMap::new(),
        });
        state.order();
        let live: Vec<&Queued> = state
            .queue
            .iter()
            .filter(|entry| entry.live_for(project))
            .collect();
        let place = live
            .iter()
            .position(|entry| entry.project == project && &entry.run == wait.run)
            .map_or(live.len(), |at| at + 1);
        placing::InLine {
            since,
            place,
            of: live.len(),
        }
    }

    fn place(
        &self,
        view: &dyn FleetView,
        settings: &SharedSettings,
        who: placing::For<'_>,
        need: placing::Need,
        run: &RunId,
        name: &str,
    ) -> Result<MachineId, placing::Refused> {
        let mut state = self.book.lock();
        let mut on = state.counted(view);
        let shadow = gate::is_shadow(run, name);
        if shadow {
            let project = self.ticket.project;
            for hold in state.holds.get(&project).into_iter().flatten() {
                if hold.gate.as_deref() == Some(name)
                    && hold.counts(view)
                    && let Some(n) = on.get_mut(&hold.machine)
                {
                    *n = n.saturating_sub(1);
                }
            }
        }
        let kept = state.for_gates(
            view,
            settings,
            &settings.paused,
            Some(self.ticket.project),
            (!shadow).then_some(run),
            need,
        );
        let picked = placing::place_check(
            view,
            settings,
            who.heard_in(self.ticket.project),
            need,
            &|machine| on.get(&machine).copied().unwrap_or(0),
            &kept,
        )?;
        if state.current(self.ticket) {
            let project = self.ticket.project;
            if !shadow {
                state
                    .queue
                    .retain(|entry| entry.project != project || &entry.run != run);
            }
            if reviews(need) {
                let holds = state.holds.entry(project).or_default();
                holds.retain(|hold| match &hold.gate {
                    None => true,
                    Some(held) if hold.run.as_ref() == Some(run) => {
                        if shadow {
                            held != name
                        } else {
                            gate::is_shadow(run, held)
                        }
                    }
                    Some(_) => true,
                });
                holds.push(Hold {
                    run: Some(run.clone()),
                    gate: Some(name.to_owned()),
                    ..Hold::picked(picked)
                });
            }
        }
        Ok(picked)
    }
}

fn reviews(need: placing::Need) -> bool {
    matches!(
        need,
        placing::Need::GateSession
            | placing::Need::Arbiter
            | placing::Need::Director
            | placing::Need::ReleaseManager
            | placing::Need::NotedReleaseManager
            | placing::Need::Council
            | placing::Need::Shadow
            | placing::Need::Thread { .. }
    )
}

pub(super) struct Booking<'a> {
    pub(super) book: &'a Book,
    pub(super) ticket: Ticket,
    pub(super) step: Option<Step>,
}

#[derive(Clone, Debug)]
pub(super) struct Step {
    pub(super) run: RunId,
    pub(super) launches: usize,
    pub(super) placements: usize,
    pub(super) state: Option<State>,
}

impl Step {
    pub(super) fn of(k: &Known) -> Self {
        let (launches, _) = launched(&k.events);
        Step {
            run: k.info.id.clone(),
            launches,
            placements: placements(&k.events).0,
            state: k.info.state,
        }
    }
}

impl placing::Shares for Booking<'_> {
    fn choose(
        &self,
        view: &dyn FleetView,
        settings: &SharedSettings,
        hold: bool,
        choose: &mut dyn FnMut(&placing::Count<'_>, &placing::ForGates) -> Option<MachineId>,
    ) {
        let mut state = self.book.lock();
        let on = state.counted(view);
        let for_gates = if self.step.is_none() {
            state.for_gates(
                view,
                settings,
                &BTreeSet::new(),
                Some(self.ticket.project),
                None,
                placing::Need::GateSession,
            )
        } else {
            placing::ForGates::default()
        };
        let picked = choose(
            &|machine| on.get(&machine).copied().unwrap_or(0),
            &for_gates,
        );
        if hold
            && state.current(self.ticket)
            && let Some(machine) = picked
        {
            let holds = state.holds.entry(self.ticket.project).or_default();
            let Some(step) = &self.step else {
                holds.push(Hold::picked(machine));
                return;
            };
            holds.retain(|hold| {
                hold.gate.is_some()
                    || hold.run.as_ref() != Some(&step.run)
                    || hold.launches != step.launches
            });
            holds.push(Hold {
                run: Some(step.run.clone()),
                launches: step.launches,
                state: step.state,
                placements: step.placements,
                ..Hold::picked(machine)
            });
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket {
    project: ProjectId,
    epoch: u64,
}

impl BookState {
    fn current(&self, ticket: Ticket) -> bool {
        self.epochs.get(&ticket.project).copied().unwrap_or(0) == ticket.epoch
    }

    fn total(&self, of: impl Fn(&Held) -> u32) -> u32 {
        self.held
            .values()
            .fold(0u32, |sum, held| sum.saturating_add(of(held)))
    }

    fn gates_free(&self, max: u32) -> u32 {
        let threads = u32::try_from(self.threads.len()).unwrap_or(u32::MAX);
        max.saturating_sub(self.total(|h| h.gates))
            .saturating_sub(threads)
            .saturating_sub(u32::from(self.question.is_some()))
    }

    fn unbound(&self, machine: MachineId, starting: bool) -> Option<usize> {
        self.threads.iter().position(|thread| {
            thread.hold.machine == machine
                && thread.hold.session.is_none()
                && thread.starting == starting
        })
    }

    fn order(&mut self) {
        self.queue
            .sort_by(|a, b| (a.since, &a.run).cmp(&(b.since, &b.run)));
    }

    fn for_gates(
        &self,
        view: &dyn FleetView,
        settings: &SharedSettings,
        paused: &BTreeSet<MachineId>,
        viewer: Option<ProjectId>,
        before: Option<&RunId>,
        placing: placing::Need,
    ) -> placing::ForGates {
        let mut machines = BTreeSet::new();
        let mut gates = 0;
        for entry in &self.queue {
            if Some(entry.project) == viewer && before.is_some_and(|run| &entry.run == run) {
                break;
            }
            let live = viewer.map_or_else(|| entry.live(), |viewer| entry.live_for(viewer));
            if !live || !entry.room {
                continue;
            }
            if reviews(entry.need) && !reviews(placing) {
                continue;
            }
            gates += 1;
            let who = placing::For::project(&entry.login, settings, entry.project)
                .heard_in(entry.project)
                .run_on(settings, entry.provider)
                .above(entry.floor);
            let could_take = |who| placing::could_take(view, paused, who, entry.need);
            let with_a_seat = match entry.need {
                placing::Need::Council => {
                    let seats = CouncilStart::for_seats(entry.project, settings);
                    could_take(who.clone().ready_for(settings, ready::wanted(&seats)))
                }
                _ => Vec::new(),
            };
            machines.extend(match with_a_seat.is_empty() {
                true => could_take(who),
                false => with_a_seat,
            });
        }
        placing::ForGates { machines, gates }
    }

    fn enqueue(&mut self, project: ProjectId, queued: &[Waited]) {
        for waited in queued {
            if self
                .queue
                .iter()
                .any(|entry| entry.project == project && entry.run == waited.run)
            {
                continue;
            }
            self.queue.push(Queued {
                project,
                run: waited.run.clone(),
                attempt: waited.attempt,
                need: match waited.kind {
                    QueuedKind::Gate => placing::Need::Gate,
                    QueuedKind::Review => placing::Need::GateSession,
                    QueuedKind::Council => placing::Need::Council,
                },
                room: true,
                login: waited.login.clone(),
                provider: waited.provider,
                since: waited.ms,
                floor: placing::Floor::Any,
                pass: None,
                seen: BTreeMap::new(),
            });
        }
        self.order();
    }

    fn follow(&mut self, project: ProjectId, held: &Held) {
        let holds = self.holds.entry(project).or_default();
        holds.retain_mut(|hold| {
            let Some(run) = &hold.run else {
                return hold
                    .gate
                    .as_ref()
                    .is_none_or(|name| held.shadows.contains(name));
            };
            if let Some(name) = &hold.gate {
                return held.shadows.contains(name)
                    || held
                        .placing
                        .iter()
                        .any(|p| &p.run == run && p.gate == hold.gate);
            }
            let Some(now) = held.placing.iter().find(|p| &p.run == run) else {
                return false;
            };
            if now.left == Some(hold.machine) && now.launches == hold.launches {
                return false;
            }
            if now.launches > hold.launches {
                if now.launches > hold.launches + 1 {
                    return false;
                }
                if hold.session.is_none() {
                    hold.session = now.session;
                }
                if hold.session_at.is_none()
                    && hold.session == now.session
                    && let Some(record) = now.record
                {
                    hold.noted(record);
                }
                return true;
            }
            if now.placements <= hold.placements || now.given_up {
                return false;
            }
            now.state == hold.state || !matches!(now.state, Some(State::Stuck | State::NeedsInfo))
        });
        for now in &held.placing {
            if let Some(machine) = now.placed
                && !holds.iter().any(|hold| {
                    hold.gate.is_none()
                        && hold.run.as_ref() == Some(&now.run)
                        && hold.launches == now.launches
                })
            {
                holds.push(Hold {
                    run: Some(now.run.clone()),
                    launches: now.launches,
                    state: now.state,
                    placements: now.placements.saturating_sub(1),
                    ..Hold::picked(machine)
                });
            }
        }
    }

    fn between_passes(&mut self, project: ProjectId) {
        if let Some(holds) = self.holds.get_mut(&project) {
            holds.retain(|hold| hold.run.is_some() || hold.gate.is_some());
        }
    }

    pub(super) fn counted(&mut self, view: &dyn FleetView) -> BTreeMap<MachineId, u32> {
        let mut on = BTreeMap::new();
        for (project, holds) in &mut self.holds {
            for hold in holds.iter_mut() {
                hold.note(*project, view);
            }
            holds.retain(|hold| hold.gate.is_some() || hold.counts(view));
        }
        for thread in &mut self.threads {
            thread.hold.note_session(view);
        }
        for hold in self
            .holds
            .values()
            .flatten()
            .chain(self.threads.iter().map(|thread| &thread.hold))
            .filter(|hold| hold.counts(view))
            .chain(&self.question)
        {
            let n: &mut u32 = on.entry(hold.machine).or_insert(0);
            *n = n.saturating_add(1);
        }
        on
    }

    pub(super) fn claimant(&self, project: ProjectId, shared: &SharedSettings) -> Claimant {
        Claimant {
            project,
            priority: shared.priority_of(project),
            runs: self.held.get(&project).map_or(0, |held| held.runs),
            granted: self.granted.get(&project).copied(),
        }
    }
}

impl Book {
    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, BookState> {
        lock(&self.state)
    }

    pub(crate) fn ticket(&self, project: ProjectId) -> Ticket {
        let epoch = self.lock().epochs.get(&project).copied().unwrap_or(0);
        Ticket { project, epoch }
    }

    pub(super) fn begin(&self, ticket: Ticket, held: Held) -> bool {
        let mut state = self.lock();
        if !state.current(ticket) {
            return false;
        }
        state.between_passes(ticket.project);
        state.follow(ticket.project, &held);
        state.held.insert(ticket.project, held.slots());
        true
    }

    pub(super) fn finish(&self, ticket: Ticket, held: Held) {
        let mut state = self.lock();
        if state.current(ticket) {
            state.between_passes(ticket.project);
            state.follow(ticket.project, &held);
            state.held.insert(ticket.project, held.slots());
        }
    }

    pub(super) fn update(&self, ticket: Ticket, held: Held) {
        let mut state = self.lock();
        if state.current(ticket) {
            state.follow(ticket.project, &held);
            state.held.insert(ticket.project, held.slots());
        }
    }

    pub(super) fn claimed(&self, ticket: Ticket, run: &RunId) {
        let mut book = self.lock();
        if !book.current(ticket) {
            return;
        }
        if let Some(hold) = book
            .holds
            .get_mut(&ticket.project)
            .and_then(|holds| holds.iter_mut().find(|hold| hold.is_unnamed_claim()))
        {
            hold.run = Some(run.clone());
            hold.state = Some(State::Triage);
        }
    }

    pub(super) fn unclaimed(&self, ticket: Ticket) {
        let mut state = self.lock();
        if state.current(ticket)
            && let Some(holds) = state.holds.get_mut(&ticket.project)
        {
            holds.retain(|hold| !hold.is_unnamed_claim());
        }
    }

    pub(crate) fn take_run(&self, ticket: Ticket, max: u32) -> bool {
        let mut state = self.lock();
        if !state.current(ticket) || state.total(|h| h.runs) >= max {
            return false;
        }
        let held = state.held.entry(ticket.project).or_default();
        held.runs = held.runs.saturating_add(1);
        true
    }

    pub(super) fn grant(&self, ticket: Ticket) {
        let mut state = self.lock();
        if state.current(ticket) {
            state.grants = state.grants.saturating_add(1);
            let grants = state.grants;
            state.granted.insert(ticket.project, grants);
        }
    }

    pub(super) fn wait(&self, ticket: Ticket, pass: u64, login: &str, name: &str) {
        let mut state = self.lock();
        if state.current(ticket) {
            state.waiting.insert(
                ticket.project,
                Mark {
                    pass,
                    login: login.to_owned(),
                    name: name.to_owned(),
                },
            );
        }
    }

    pub(super) fn stop_waiting(&self, ticket: Ticket) {
        let mut state = self.lock();
        if state.current(ticket) {
            state.waiting.remove(&ticket.project);
        }
    }

    pub(super) fn passed(&self, ticket: Ticket) {
        let mut state = self.lock();
        if !state.current(ticket) {
            return;
        }
        let rival = ticket.project;
        let before = state.seen.remove(&rival).unwrap_or_default();
        let now: BTreeMap<ProjectId, (u64, u32)> = state
            .waiting
            .iter()
            .filter(|(project, _)| **project != rival)
            .map(|(project, mark)| {
                let count = match before.get(project) {
                    Some((pass, count)) if *pass == mark.pass => count.saturating_add(1),
                    _ => 1,
                };
                (*project, (mark.pass, count))
            })
            .collect();
        if !now.is_empty() {
            state.seen.insert(rival, now);
        }
        for entry in state
            .queue
            .iter_mut()
            .filter(|entry| entry.project != rival)
        {
            let count = entry.seen.entry(rival).or_insert(0);
            *count = count.saturating_add(1);
        }
    }

    pub(super) fn prune(&self, ticket: Ticket, pass: u64) {
        let mut state = self.lock();
        if state.current(ticket) {
            state
                .queue
                .retain(|entry| entry.project != ticket.project || entry.pass == Some(pass));
        }
    }

    pub(super) fn leave(&self, ticket: Ticket, run: &RunId) {
        let mut state = self.lock();
        if state.current(ticket) {
            state
                .queue
                .retain(|entry| entry.project != ticket.project || &entry.run != run);
        }
    }

    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub(super) fn queued(&self) -> Vec<(RunId, u64, bool)> {
        self.lock()
            .queue
            .iter()
            .map(|entry| (entry.run.clone(), entry.since, entry.room))
            .collect()
    }

    pub(super) fn stronger_waiting(
        &self,
        ticket: Ticket,
        shared: &SharedSettings,
    ) -> Vec<placing::Kept> {
        let state = self.lock();
        if !state.current(ticket) {
            return Vec::new();
        }
        let own = state.claimant(ticket.project, shared);
        let seen = state.seen.get(&ticket.project);
        state
            .waiting
            .iter()
            .filter(|(project, _)| **project != ticket.project)
            .filter(|(project, mark)| {
                let expired = seen
                    .and_then(|seen| seen.get(*project))
                    .is_some_and(|(pass, count)| *pass == mark.pass && *count >= 2);
                !expired && stronger(&state.claimant(**project, shared), &own)
            })
            .map(|(project, mark)| placing::Kept {
                project: *project,
                only_where_heard: false,
                login: mark.login.clone(),
                name: mark.name.clone(),
                machines: placing::allowed_machines(shared, *project)
                    .cloned()
                    .unwrap_or_default(),
                builder: shared
                    .project_factory
                    .get(project)
                    .map(|factory| factory.builder.clone())
                    .unwrap_or_default(),
            })
            .collect()
    }

    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub(super) fn waiting_pass(&self, project: ProjectId) -> Option<u64> {
        self.lock().waiting.get(&project).map(|mark| mark.pass)
    }

    pub(in crate::factory) fn runs_free(&self, max: u32) -> u32 {
        max.saturating_sub(self.lock().total(|h| h.runs))
    }

    pub(crate) fn give_run(&self, ticket: Ticket) {
        let mut state = self.lock();
        if state.current(ticket)
            && let Some(held) = state.held.get_mut(&ticket.project)
        {
            held.runs = held.runs.saturating_sub(1);
        }
    }

    pub(super) fn take_gate(&self, ticket: Ticket, max: u32, run: Option<&RunId>) -> bool {
        let mut state = self.lock();
        if !state.current(ticket) {
            return false;
        }
        let free = state.gates_free(max);
        let ahead = state
            .queue
            .iter()
            .take_while(|entry| {
                entry.project != ticket.project || run.is_none_or(|run| &entry.run != run)
            })
            .filter(|entry| !entry.room && entry.live_for(ticket.project))
            .count();
        if u32::try_from(ahead).unwrap_or(u32::MAX) >= free {
            return false;
        }
        let held = state.held.entry(ticket.project).or_default();
        held.gates = held.gates.saturating_add(1);
        true
    }

    pub(super) fn give_gate(&self, ticket: Ticket) {
        let mut state = self.lock();
        if state.current(ticket)
            && let Some(held) = state.held.get_mut(&ticket.project)
        {
            held.gates = held.gates.saturating_sub(1);
        }
    }

    pub(crate) fn place_question(
        &self,
        view: &dyn FleetView,
        settings: &SharedSettings,
        project: ProjectId,
    ) -> QuestionPlace {
        let members = &settings.council.members;
        if let Some(missing) = ready::cannot_answer(members, settings, view) {
            return QuestionPlace::Never(missing);
        }
        let mut state = self.lock();
        state.question = None;
        let on = state.counted(view);
        let need = placing::Need::Shadow;
        let kept = state.for_gates(view, settings, &settings.paused, None, None, need);
        let place = |who: placing::For<'_>| {
            placing::place_check(
                view,
                settings,
                who.ready_for(settings, ready::wanted(members)),
                need,
                &|machine| on.get(&machine).copied().unwrap_or(0),
                &kept,
            )
            .map_err(|refused| refused.reasons)
        };
        let logins = settings
            .project_factory
            .get(&project)
            .filter(|factory| factory.on)
            .map_or(&[][..], |factory| factory.logins.as_slice());
        let placed = match logins {
            [] => place(placing::For::project("", settings, project).tokenless()),
            [first, rest @ ..] => {
                place(placing::For::project(first, settings, project).or_logins(rest))
            }
        };
        let machine = match placed {
            Ok(machine) => machine,
            Err(reasons) => return QuestionPlace::Waits(reasons.join("; ")),
        };
        let max = settings.factory.clone().unwrap_or_default().max_gates;
        let ahead = state
            .queue
            .iter()
            .filter(|entry| !entry.room && entry.live())
            .count();
        if u32::try_from(ahead).unwrap_or(u32::MAX) >= state.gates_free(max) {
            return QuestionPlace::Waits("no gate slot is free".to_owned());
        }
        state.question = Some(Hold::picked(machine));
        let split = ready::split_on(&ready::wanted(members), settings, view, machine);
        if split.absent.is_empty() {
            return QuestionPlace::On(machine);
        }
        QuestionPlace::Partly {
            machine,
            members: split.pick(members),
            missing: split.absent,
        }
    }

    pub(crate) fn hold_question(&self, machine: Option<MachineId>) {
        self.lock().question = machine.map(Hold::picked);
    }

    pub(crate) fn place_thread(
        &self,
        view: &dyn FleetView,
        settings: &SharedSettings,
        coordinator: MachineId,
        slot: bool,
    ) -> Result<MachineId, placing::ThreadRefused> {
        let mut state = self.lock();
        let on = state.counted(view);
        let need = placing::Need::Thread { slot };
        let kept = state.for_gates(view, settings, &settings.paused, None, None, need);
        let machine = placing::place_thread(
            view,
            settings,
            coordinator,
            slot,
            &|machine| on.get(&machine).copied().unwrap_or(0),
            &kept,
        )?;
        if !slot {
            return Ok(machine);
        }
        let max = settings.factory.clone().unwrap_or_default().max_gates;
        let ahead = state
            .queue
            .iter()
            .filter(|entry| !entry.room && entry.live())
            .count();
        if u32::try_from(ahead).unwrap_or(u32::MAX) >= state.gates_free(max) {
            return Err(placing::ThreadRefused {
                reasons: vec!["no gate slot is free".to_owned()],
                paused: false,
            });
        }
        state.threads.push(ThreadSlot {
            hold: Hold::picked(machine),
            starting: false,
        });
        Ok(machine)
    }

    pub(crate) fn starting_thread(&self, machine: MachineId) -> bool {
        let mut state = self.lock();
        let Some(at) = state.unbound(machine, false) else {
            return false;
        };
        state.threads[at].starting = true;
        true
    }

    pub(crate) fn thread_started(
        &self,
        machine: MachineId,
        workspace: WorkspaceId,
        session: SessionId,
    ) {
        let mut state = self.lock();
        if let Some(at) = state.unbound(machine, true) {
            state.threads[at].hold.session = Some((workspace, session));
        }
    }

    pub(crate) fn thread_not_started(&self, machine: MachineId) {
        let mut state = self.lock();
        if let Some(at) = state.unbound(machine, true) {
            state.threads.remove(at);
        }
    }

    pub(crate) fn thread_ended(&self, session: SessionId) {
        self.lock()
            .threads
            .retain(|thread| thread.hold.session.is_none_or(|(_, held)| held != session));
    }

    #[cfg(test)]
    #[cfg(not(macos_check))]
    pub(crate) fn thread_slots(&self) -> usize {
        self.lock().threads.len()
    }

    pub(super) fn seed(&self, project: ProjectId, held: Held) {
        let mut state = self.lock();
        state.between_passes(project);
        state.follow(project, &held);
        state.enqueue(project, &held.queued);
        state.held.insert(project, held.slots());
        let epoch = state.epochs.entry(project).or_insert(0);
        *epoch = epoch.saturating_add(1);
    }

    pub fn forget(&self, project: ProjectId) {
        let mut state = self.lock();
        state.held.remove(&project);
        state.holds.remove(&project);
        state.waiting.remove(&project);
        state.granted.remove(&project);
        state.seen.remove(&project);
        for seen in state.seen.values_mut() {
            seen.remove(&project);
        }
        state.queue.retain(|entry| entry.project != project);
        for entry in &mut state.queue {
            entry.seen.remove(&project);
        }
        let epoch = state.epochs.entry(project).or_insert(0);
        *epoch = epoch.saturating_add(1);
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod council_seat {
    use super::*;

    #[test]
    fn a_council_seat_is_a_review_need() {
        assert!(reviews(placing::Need::Council));
        assert!(reviews(placing::Need::GateSession));
        assert!(!reviews(placing::Need::Gate));
        assert!(!reviews(placing::Need::Run));
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod council {
    use super::*;
    use crate::factory::ledger::steps::Step;

    #[test]
    fn a_council_gate_queued_before_a_restart_is_queued_again_as_a_council_need() {
        let Step::GateQueued { attempt, kind, ms } = Step::parse("gate-queued 2 council 5") else {
            panic!("not a gate-queued step");
        };
        let run = RunId::new("o/r", 8, 1).unwrap();
        let mut state = BookState::default();
        state.enqueue(
            ProjectId::random(),
            &[Waited {
                run,
                attempt,
                kind,
                ms,
                login: "tom".into(),
                provider: Provider::Claude,
            }],
        );
        let entry = &state.queue[0];
        assert_eq!(entry.need, placing::Need::Council);
        assert_eq!((entry.attempt, entry.since), (2, 5));
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod codex_seats {
    use foundry_proto::factory::{
        AccountKind, AccountRecord, AccountStatus, AgentCan, AgentHeld, AgentModel, IdentityKey,
        MachineHeld, Plan, Provider,
    };
    use foundry_proto::ids::AccountId;
    use foundry_proto::messages::PROTOCOL;
    use foundry_proto::record::{MachineSample, Record};
    use foundry_proto::units::Bytes;

    use super::*;
    use crate::factory::worker::StoreView;

    fn key(owner: MachineId, status: AccountStatus) -> AccountRecord {
        AccountRecord {
            id: AccountId::random(),
            owner,
            provider: Provider::Codex,
            kind: AccountKind::ApiKey,
            identity: IdentityKey::new("key", "ours"),
            email: "ours".into(),
            plan: Plan::default(),
            directory: "/accounts/ours".into(),
            default_login: false,
            status,
            at_limit: None,
            removed: false,
        }
    }

    #[test]
    fn a_waiting_council_keeps_only_the_machines_that_could_run_its_codex_seats() {
        let [ready, failed, without] = [(); 3].map(|()| MachineId::random());
        let mut view = StoreView::builder()
            .account(key(ready, AccountStatus::Ready))
            .account(key(failed, AccountStatus::Failed));
        for machine in [ready, failed, without] {
            view = view
                .sample(Record {
                    owner: machine,
                    version: 1,
                    deleted: false,
                    body: MachineSample {
                        load_per_core: 0.1,
                        free_memory: Bytes(8_000_000_000),
                        free_data_volume: Bytes(100_000_000_000),
                        sessions: 0,
                        ..MachineSample::fixture()
                    },
                })
                .held(
                    machine,
                    MachineHeld {
                        logins: vec!["tom".to_owned()],
                        sandbox: Some(true),
                        agents: vec![AgentHeld {
                            provider: Provider::Codex,
                            version: None,
                            models: Vec::new(),
                            seat: AgentCan {
                                can: true,
                                why: None,
                                account_only: false,
                            },
                            build: AgentCan::default(),
                            signed_in: None,
                            accounts: false,
                        }],
                        ..Default::default()
                    },
                )
                .online(machine)
                .speaks(machine, PROTOCOL);
        }
        let view = view.build();
        let project = ProjectId::random();
        let mut state = BookState::default();
        state.enqueue(
            project,
            &[Waited {
                run: RunId::new("o/r", 8, 1).unwrap(),
                attempt: 1,
                kind: QueuedKind::Council,
                ms: 5,
                login: "tom".into(),
                provider: Provider::Claude,
            }],
        );
        let kept = |settings: &SharedSettings| {
            state
                .for_gates(
                    &view,
                    settings,
                    &BTreeSet::new(),
                    None,
                    None,
                    placing::Need::Council,
                )
                .machines
        };

        let mut settings = SharedSettings::default();
        assert_eq!(kept(&settings), BTreeSet::from([ready, failed, without]));

        settings.council = settings.council.clone().with(
            foundry_proto::settings::CouncilLens::Correctness,
            foundry_proto::settings::CouncilSeat {
                codex: Some(AgentModel {
                    model: "gpt-5.5-codex".into(),
                    effort: "high".into(),
                }),
                ..Default::default()
            },
        );
        assert_eq!(kept(&settings), BTreeSet::from([ready]));
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod codex_builds {
    use foundry_proto::factory::{ClaudeCode, MachineHeld};
    use foundry_proto::messages::PROTOCOL;
    use foundry_proto::record::{MachineSample, Record};
    use foundry_proto::units::Bytes;

    use super::*;
    use crate::factory::ledger::events::Event;
    use crate::factory::ledger::testing::{T0, ledger, open_store, run, step, test_cause, ticking};
    use crate::factory::placing::GateRoom as _;
    use crate::factory::runs::testing::ON_CODEX;
    use crate::factory::worker::StoreView;

    fn without_claude(machine: MachineId) -> StoreView {
        StoreView::builder()
            .sample(Record {
                owner: machine,
                version: 1,
                deleted: false,
                body: MachineSample {
                    load_per_core: 0.1,
                    free_memory: Bytes(8_000_000_000),
                    free_data_volume: Bytes(100_000_000_000),
                    sessions: 0,
                    ..MachineSample::fixture()
                },
            })
            .held(
                machine,
                MachineHeld {
                    logins: vec!["tom".to_owned()],
                    skill: true,
                    sandbox: Some(true),
                    claude: Some(ClaudeCode { version: None }),
                    ..Default::default()
                },
            )
            .online(machine)
            .speaks(machine, PROTOCOL)
            .build()
    }

    fn kept(state: &BookState, view: &StoreView) -> BTreeSet<MachineId> {
        state
            .for_gates(
                view,
                &SharedSettings::default(),
                &BTreeSet::new(),
                None,
                None,
                placing::Need::Gate,
            )
            .machines
    }

    #[test]
    fn a_queued_gate_of_a_codex_run_keeps_a_machine_without_claude_code() {
        let machine = MachineId::random();
        let view = without_claude(machine);
        for (provider, machines) in [
            (Provider::Codex, BTreeSet::from([machine])),
            (Provider::Claude, BTreeSet::new()),
        ] {
            let mut state = BookState::default();
            state.enqueue(
                ProjectId::random(),
                &[Waited {
                    run: RunId::new("o/r", 8, 1).unwrap(),
                    attempt: 1,
                    kind: QueuedKind::Gate,
                    ms: 5,
                    login: "tom".into(),
                    provider,
                }],
            );
            assert_eq!(kept(&state, &view), machines, "{provider:?}");
        }
    }

    #[test]
    fn a_gate_that_joins_the_queue_keeps_the_agent_of_its_run() {
        let machine = MachineId::random();
        let view = without_claude(machine);
        for (provider, machines) in [
            (Provider::Codex, BTreeSet::from([machine])),
            (Provider::Claude, BTreeSet::new()),
        ] {
            let book = Book::default();
            let ticket = book.ticket(ProjectId::random());
            assert!(book.begin(ticket, Held::default()));
            Queueing {
                book: &book,
                ticket,
                pass: 1,
            }
            .wait(placing::GateWait {
                run: &RunId::new("o/r", 8, 1).unwrap(),
                attempt: 1,
                need: placing::Need::Gate,
                room: true,
                login: "tom",
                since: None,
                now: 5,
                provider,
                floor: placing::Floor::Any,
            });
            assert_eq!(kept(&book.lock(), &view), machines, "{provider:?}");
        }
    }

    #[test]
    fn a_gate_queued_before_a_restart_keeps_the_agent_its_ledger_names() {
        let machine = MachineId::random();
        let view = without_claude(machine);
        for (launch, machines) in [
            (Some(ON_CODEX), BTreeSet::from([machine])),
            (None, BTreeSet::new()),
        ] {
            let (_dir, store) = open_store();
            let ledger = ledger(&store, machine, 1, ticking(T0, 1));
            let id = run(8);
            let write = |event: &Event| ledger.write(&id, event, &test_cause()).unwrap();
            write(&Event::StateChanged {
                from: State::Ready,
                to: State::Building,
            });
            for name in launch.into_iter().chain(["gate-queued 1 gate 5"]) {
                write(&step(name));
            }
            let book = Book::default();
            super::super::seed(&book, &ledger, ProjectId::random(), id.repo(), "tom").unwrap();
            assert_eq!(kept(&book.lock(), &view), machines, "{launch:?}");
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod director_thread {
    use foundry_proto::factory::MachineHeld;
    use foundry_proto::ids::TerminalId;
    use foundry_proto::messages::DIRECTOR_CALLS_SINCE;
    use foundry_proto::record::{MachineSample, Record, Session};
    use foundry_proto::settings::Limits;
    use foundry_proto::state::SessionState;
    use foundry_proto::units::Bytes;

    use super::*;
    use crate::factory::worker::{FleetViewBuilder, StoreView};

    fn sampled(machine: MachineId, version: u64) -> FleetViewBuilder {
        StoreView::builder()
            .sample(Record {
                owner: machine,
                version,
                deleted: false,
                body: MachineSample {
                    load_per_core: 0.1,
                    free_memory: Bytes(8_000_000_000),
                    free_data_volume: Bytes(100_000_000_000),
                    sessions: 0,
                    ..MachineSample::fixture()
                },
            })
            .held(
                machine,
                MachineHeld {
                    logins: vec!["tom".to_owned()],
                    skill: true,
                    ..Default::default()
                },
            )
            .online(machine)
            .speaks(machine, DIRECTOR_CALLS_SINCE)
    }

    fn settings(machine: MachineId, max_gates: u32) -> SharedSettings {
        let mut settings = SharedSettings::default();
        settings
            .factory
            .get_or_insert_with(Default::default)
            .max_gates = max_gates;
        settings.limits.insert(
            machine,
            Limits {
                max_sessions: 4,
                max_load_per_core: 1.0,
                min_free_disk: Bytes(10_000_000_000),
            },
        );
        settings
    }

    fn begun(book: &Book, gates: u32) -> Ticket {
        let ticket = book.ticket(ProjectId::random());
        assert!(book.begin(
            ticket,
            Held {
                gates,
                ..Held::default()
            }
        ));
        ticket
    }

    fn no_slot() -> placing::ThreadRefused {
        placing::ThreadRefused {
            reasons: vec!["no gate slot is free".to_owned()],
            paused: false,
        }
    }

    fn waiting(book: &Book, project: ProjectId, room: bool) {
        book.lock().queue.push(Queued {
            project,
            run: RunId::new("o/r", 5, 1).unwrap(),
            attempt: 1,
            need: placing::Need::Gate,
            room,
            floor: placing::Floor::Any,
            login: "tom".to_owned(),
            since: 1,
            pass: Some(1),
            seen: BTreeMap::new(),
            provider: foundry_proto::factory::Provider::Claude,
        });
    }

    #[test]
    fn a_hand_off_takes_a_gate_slot_a_projects_gate_then_finds_taken() {
        let machine = MachineId::random();
        let view = sampled(machine, 1).build();
        let book = Book::default();
        let gate = begun(&book, 0);
        assert_eq!(
            book.place_thread(&view, &settings(machine, 1), machine, true),
            Ok(machine)
        );
        assert!(!book.take_gate(gate, 1, None));
        assert!(book.take_gate(gate, 2, None));
    }

    #[test]
    fn a_hand_off_waits_while_a_projects_gate_holds_the_last_slot() {
        let machine = MachineId::random();
        let view = sampled(machine, 1).build();
        let book = Book::default();
        let gate = begun(&book, 1);
        let one = settings(machine, 1);
        assert_eq!(
            book.place_thread(&view, &one, machine, true),
            Err(no_slot())
        );
        book.give_gate(gate);
        assert_eq!(book.place_thread(&view, &one, machine, true), Ok(machine));
        assert_eq!(
            book.place_thread(&view, &one, machine, true),
            Err(no_slot())
        );
    }

    #[test]
    fn a_conversation_takes_no_gate_slot_and_waits_for_none() {
        let machine = MachineId::random();
        let view = sampled(machine, 1).build();
        let book = Book::default();
        let gate = begun(&book, 0);
        let one = settings(machine, 1);
        assert_eq!(book.place_thread(&view, &one, machine, false), Ok(machine));
        assert!(book.take_gate(gate, 1, None));
        assert_eq!(book.place_thread(&view, &one, machine, false), Ok(machine));
    }

    #[test]
    fn a_paused_fleet_is_said_before_a_slot_is_and_takes_none() {
        let machine = MachineId::random();
        let view = sampled(machine, 1).build();
        let book = Book::default();
        let gate = begun(&book, 0);
        let mut paused = settings(machine, 1);
        paused.paused.insert(machine);
        let refused = book
            .place_thread(&view, &paused, machine, true)
            .unwrap_err();
        assert!(refused.paused);
        assert!(book.take_gate(gate, 1, None));
        assert!(
            book.place_thread(&view, &paused, machine, true)
                .unwrap_err()
                .paused
        );
    }

    #[test]
    fn a_hand_off_whose_start_failed_gives_its_slot_back_once() {
        let machine = MachineId::random();
        let view = sampled(machine, 1).build();
        let book = Book::default();
        let two = settings(machine, 2);
        for _ in 0..2 {
            assert_eq!(book.place_thread(&view, &two, machine, true), Ok(machine));
        }
        let session = SessionId::random();
        assert!(book.starting_thread(machine));
        assert!(book.starting_thread(machine));
        assert!(!book.starting_thread(machine));
        book.thread_started(machine, WorkspaceId::random(), session);
        book.thread_not_started(machine);
        assert_eq!(book.thread_slots(), 1);
        book.thread_not_started(machine);
        assert_eq!(book.thread_slots(), 1);
        book.thread_ended(session);
        book.thread_ended(session);
        assert_eq!(book.thread_slots(), 0);
        assert!(!book.starting_thread(machine));
    }

    #[test]
    fn a_hand_off_goes_behind_the_gates_already_waiting_for_a_slot() {
        let machine = MachineId::random();
        let view = sampled(machine, 1).build();
        let book = Book::default();
        let project = ProjectId::random();
        waiting(&book, project, false);
        assert_eq!(
            book.place_thread(&view, &settings(machine, 1), machine, true),
            Err(no_slot())
        );
        assert_eq!(
            book.place_thread(&view, &settings(machine, 2), machine, true),
            Ok(machine)
        );
        book.lock().queue[0].seen.insert(ProjectId::random(), 2);
        assert_eq!(
            book.place_thread(&view, &settings(machine, 2), machine, true),
            Ok(machine)
        );
    }

    #[test]
    fn a_machine_a_gate_session_waits_for_is_kept_from_a_hand_off_and_not_a_conversation() {
        let machine = MachineId::random();
        let view = sampled(machine, 1).build();
        let book = Book::default();
        waiting(&book, ProjectId::random(), true);
        book.lock().queue[0].need = placing::Need::Arbiter;
        let two = settings(machine, 2);
        let refused = book.place_thread(&view, &two, machine, true).unwrap_err();
        assert_eq!(refused.reasons.len(), 1);
        assert!(
            refused.reasons[0].ends_with(": kept for a waiting gate"),
            "{refused:?}"
        );
        assert_eq!(book.place_thread(&view, &two, machine, false), Ok(machine));
        book.lock().queue[0].need = placing::Need::Gate;
        assert_eq!(book.place_thread(&view, &two, machine, true), Err(refused));
        assert_eq!(book.place_thread(&view, &two, machine, false), Ok(machine));
    }

    #[test]
    fn a_hand_off_counts_on_its_machine_until_a_newer_sample_counts_its_session() {
        let machine = MachineId::random();
        let book = Book::default();
        let before = sampled(machine, 1).build();
        assert_eq!(
            book.place_thread(&before, &settings(machine, 1), machine, true),
            Ok(machine)
        );
        let on = |view: &StoreView| book.lock().counted(view).get(&machine).copied();
        assert_eq!(on(&before), Some(1));
        let (workspace, session) = (WorkspaceId::random(), SessionId::random());
        assert!(book.starting_thread(machine));
        book.thread_started(machine, workspace, session);
        assert_eq!(on(&sampled(machine, 2).build()), Some(1));
        let record = Record {
            owner: machine,
            version: 3,
            deleted: false,
            body: Session {
                id: session,
                workspace,
                terminal: TerminalId::random(),
                model: "fable".to_owned(),
                state: SessionState::Working,
                ..Session::fixture()
            },
        };
        assert_eq!(
            on(&sampled(machine, 2).session(record.clone()).build()),
            Some(1)
        );
        assert_eq!(on(&sampled(machine, 4).session(record).build()), None);
        assert_eq!(book.thread_slots(), 1);
        book.thread_ended(session);
        assert_eq!(on(&before), None);
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod protocol_floor {
    use foundry_proto::factory::MachineHeld;
    use foundry_proto::messages::{REVIEW_SETTLES_SINCE, RULING_UNNAMED_SINCE};
    use foundry_proto::record::{MachineSample, Record};
    use foundry_proto::units::Bytes;

    use super::*;
    use crate::factory::placing::{Floor, GateRoom as _, Need};
    use crate::factory::worker::StoreView;

    fn speaking(fleet: [(MachineId, u16); 2]) -> StoreView {
        let mut view = StoreView::builder();
        for (machine, protocol) in fleet {
            view = view
                .sample(Record {
                    owner: machine,
                    version: 1,
                    deleted: false,
                    body: MachineSample {
                        load_per_core: 0.1,
                        free_memory: Bytes(8_000_000_000),
                        free_data_volume: Bytes(100_000_000_000),
                        sessions: 0,
                        ..MachineSample::fixture()
                    },
                })
                .held(
                    machine,
                    MachineHeld {
                        logins: vec!["tom".to_owned()],
                        skill: true,
                        review: true,
                        sandbox: Some(true),
                        ..Default::default()
                    },
                )
                .online(machine)
                .speaks(machine, protocol);
        }
        view.build()
    }

    fn kept(view: &StoreView, need: Need, floors: &[Floor]) -> BTreeSet<MachineId> {
        let book = Book::default();
        let ticket = book.ticket(ProjectId::random());
        assert!(book.begin(ticket, Held::default()));
        for floor in floors {
            Queueing {
                book: &book,
                ticket,
                pass: 1,
            }
            .wait(placing::GateWait {
                run: &RunId::new("o/r", 8, 1).unwrap(),
                attempt: 1,
                need,
                room: true,
                login: "tom",
                since: None,
                now: 5,
                provider: Provider::Claude,
                floor: *floor,
            });
        }
        let settings = SharedSettings::default();
        let paused = BTreeSet::new();
        book.lock()
            .for_gates(view, &settings, &paused, None, None, need)
            .machines
    }

    #[test]
    fn a_waiting_gate_keeps_only_the_machines_its_own_placement_would_take() {
        let (newer, older) = (MachineId::random(), MachineId::random());
        for (need, floor, since) in [
            (Need::Gate, Floor::Settles, REVIEW_SETTLES_SINCE),
            (Need::Arbiter, Floor::UnnamedRuling, RULING_UNNAMED_SINCE),
        ] {
            let view = speaking([(newer, since), (older, since - 1)]);
            let both = BTreeSet::from([newer, older]);
            assert_eq!(kept(&view, need, &[Floor::Any]), both, "{need:?}");
            let one = BTreeSet::from([newer]);
            assert_eq!(kept(&view, need, &[floor]), one, "{need:?}");
            assert_eq!(kept(&view, need, &[floor, Floor::Any]), both, "{need:?}");
            assert_eq!(kept(&view, need, &[Floor::Any, floor]), one, "{need:?}");
        }
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
#[path = "question_tests.rs"]
mod question_tests;
