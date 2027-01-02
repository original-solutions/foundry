//! Which machine takes a run or a gate.
//!
//! Placement is for the fleet: it is not asked for a project built on a host, so it answers a
//! [`Target::Machine`] and never a host.
//!
//! A machine qualifies for the factory only when it is online, has published a [`MachineHeld`] (a
//! machine on protocol 4 never does, so the factory places nothing there), holds a token for the
//! project's login and has the `factory-build` skill, or for a gate session `review-gate`
//! and its protocol. A gate goes to the machine P1's [`placement::place`] picks among those: the
//! lowest load per core under every limit, then the fewest sessions. A run goes to the narrowest
//! machine first: of the machines that pass every limit, the one that lists the fewest distinct
//! logins of projects whose factory is on, so a machine only one project can use is left to it.
//! Machines tied on that keep the order of `place`. [`place_claim`] is a run that is also told
//! which machines are [`Kept`] for a stronger project or a gate (ADR 0109), and passes those over.
//!
//! [`place_claim`] keeps to every limit, the session limit included, and counts
//! each machine it picked earlier with the same [`Reserved`] one session fuller, as the spec's
//! shared settings say of a pass that claims more than one issue. A [`Reserved`] made with
//! [`Reserved::sharing`] counts what a [`Shares`] holds instead, the runs every project's pass
//! placed, and picks under its lock, so two passes never both take a machine's last session.
//! Neither sends anything; the caller makes the workspace.
//!
//! [`slots`] counts what is free of the fleet's `max_runs` and `max_gates`.

use std::collections::{BTreeMap, BTreeSet};

use foundry_proto::factory::{
    AccountRecord, AccountStatus, AgentCan, AgentHeld, FactorySettings, HostKind, MachineHeld,
    ProjectFactory, Provider, RunId,
};
use foundry_proto::ids::{MachineId, ProjectId};
use foundry_proto::messages::{
    ARBITER_SINCE, BUILDER_SINCE, BUILT_IN_REVIEW_SINCE, CODEX_PLANS_SINCE, COUNCIL_REVIEW_SINCE,
    CREATE_LOGIN_SINCE, DIRECTOR_CALLS_SINCE, DIRECTOR_SINCE, DIRECTOR_THREAD_SINCE,
    GATE_SESSION_SINCE, LOGIN_CASE_SINCE, QUEUE_NOTE_SINCE, RELEASE_MANAGER_SINCE,
    REVIEW_SESSION_SINCE, REVIEW_SETTLES_SINCE, RULING_UNNAMED_SINCE, SANDBOX_SINCE,
};
use foundry_proto::record::{MachineSample, Record};
use foundry_proto::settings::{Limits, SharedSettings};

use crate::factory::config::Review;
use crate::factory::council::ready::{self, Wanted, distinct};
use crate::factory::gate;
use crate::factory::held::SANDBOX_NOT_SAID;
use crate::factory::ledger::list::{RunInfo, holds_slot};
use crate::factory::worker::{FleetView, Target};
use crate::machine::Over;
use crate::placement::{self, Work};
use crate::sandbox::SANDBOX_REASON;
use crate::secrets::lists_login;
use crate::sessions::account_choice::factory_candidate;
use crate::sessions::claude::{ClaudeVersion, OLDEST_PASSING};
use crate::sessions::factory::CouncilStart;

/// The runs placed on each machine, each counting its machine one session fuller for every
/// later pick: those [`place_claim`] picked with this one.
///
/// A machine's samples count a run's session only once it has started, after its workspace's
/// setup, which can take minutes and so outlast the pass that placed it. A `Reserved` made with
/// [`Reserved::sharing`] counts and holds in a [`Shares`] that every project's pass reads, and
/// nowhere else, so a run placed by an earlier pass, or by another project's, still keeps the
/// machine's limit.
///
/// It has no `Clone`: a copy that is not the same as its original would be a trap. A copy that
/// counts what the original counts and holds nothing is asked for by name, with
/// [`Reserved::counting`].
#[derive(Default)]
pub struct Reserved<'a> {
    held: BTreeMap<MachineId, u32>,
    sharing: Option<Sharing<'a>>,
}

#[derive(Clone, Copy)]
struct Sharing<'a> {
    by: &'a dyn Shares,
    /// Whether a pick is held, or only counted.
    holds: bool,
}

/// How many runs are held on each machine.
pub type Count<'a> = dyn Fn(MachineId) -> u32 + 'a;

/// What every project's pass shares of the runs placed whose sessions the machines' samples may
/// not count yet.
pub trait Shares: Sync {
    /// Calls `pick` once, under the lock that every pick of every pass takes, with how many runs
    /// are held on each machine as `view` shows the fleet. When `hold`, the machine `pick`
    /// answers is held from then on for the caller.
    fn choose(
        &self,
        view: &dyn FleetView,
        settings: &SharedSettings,
        hold: bool,
        pick: &mut dyn FnMut(&Count<'_>, &ForGates) -> Option<MachineId>,
    );
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ForGates {
    pub machines: BTreeSet<MachineId>,
    pub gates: usize,
}

pub struct GateWait<'s> {
    pub run: &'s RunId,
    pub attempt: u32,
    pub need: Need,
    pub room: bool,
    pub login: &'s str,
    pub since: Option<u64>,
    pub now: u64,
    pub provider: Provider,
    pub floor: Floor,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Floor {
    #[default]
    Any,
    Settles,
    UnnamedRuling,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InLine {
    pub since: u64,
    pub place: usize,
    pub of: usize,
}

pub const NOT_HEARD: &str = "has not heard from the coordinator for over 5 minutes";

pub(crate) fn has_not_heard(held: Option<&MachineHeld>, project: ProjectId) -> bool {
    held.is_some_and(|held| held.unheard.contains(&project))
}

pub(crate) fn not_heard(machine: &str) -> String {
    format!("{machine}: {NOT_HEARD}")
}

#[derive(Clone, Debug, PartialEq)]
pub struct For<'a> {
    login: &'a str,
    other_logins: &'a [String],
    tokenless: bool,
    allowed: Option<BTreeSet<MachineId>>,
    heard: Option<ProjectId>,
    claude_seats: bool,
    codex_seats: Option<&'a SharedSettings>,
    grok_seats: Option<&'a SharedSettings>,
    antigravity_seats: Option<&'a SharedSettings>,
    council: Option<(&'a SharedSettings, Vec<Wanted>)>,
    every_seat: bool,
    codex_build: Option<&'a SharedSettings>,
    builder: &'a str,
    floor: Floor,
    built_in_review: bool,
}

impl<'a> For<'a> {
    pub fn any(login: &'a str) -> Self {
        For {
            login,
            other_logins: &[],
            tokenless: false,
            allowed: None,
            heard: None,
            claude_seats: true,
            codex_seats: None,
            grok_seats: None,
            antigravity_seats: None,
            council: None,
            every_seat: false,
            codex_build: None,
            builder: "",
            floor: Floor::Any,
            built_in_review: false,
        }
    }

    pub fn project(login: &'a str, settings: &'a SharedSettings, project: ProjectId) -> Self {
        let allowed = allowed_machines(settings, project).map(|allowed| {
            settings
                .machines
                .iter()
                .map(|machine| machine.id)
                .filter(|machine| allowed.contains(machine))
                .collect()
        });
        let seats: Vec<Provider> = CouncilStart::for_seats(project, settings)
            .into_iter()
            .map(|seat| seat.provider)
            .collect();
        For {
            allowed,
            built_in_review: settings.review_gate.built_in,
            ..For::any(login)
        }
        .seats_on(settings, &seats)
    }

    pub fn seats_on(self, settings: &'a SharedSettings, seats: &[Provider]) -> Self {
        let on = |provider| seats.contains(&provider);
        For {
            claude_seats: on(Provider::Claude),
            codex_seats: on(Provider::Codex).then_some(settings),
            grok_seats: on(Provider::Grok).then_some(settings),
            antigravity_seats: on(Provider::Antigravity).then_some(settings),
            ..self
        }
    }

    pub fn ready_for(self, settings: &'a SharedSettings, seats: Vec<Wanted>) -> Self {
        let providers: Vec<Provider> = seats.iter().map(|seat| seat.provider).collect();
        For {
            council: Some((settings, seats)),
            ..self.seats_on(settings, &providers)
        }
    }

    pub fn with_every_seat(self) -> Self {
        For {
            every_seat: true,
            ..self
        }
    }

    pub fn or_logins(self, other_logins: &'a [String]) -> Self {
        For {
            other_logins,
            ..self
        }
    }

    pub fn run_on(self, settings: &'a SharedSettings, provider: Provider) -> Self {
        For {
            codex_build: (provider == Provider::Codex).then_some(settings),
            ..self
        }
    }

    pub fn tokenless(self) -> Self {
        For {
            tokenless: true,
            ..self
        }
    }

    pub fn built_by(self, builder: &'a str) -> Self {
        For { builder, ..self }
    }

    pub fn heard_in(self, project: ProjectId) -> Self {
        For {
            heard: Some(project),
            ..self
        }
    }

    pub fn above(self, floor: Floor) -> Self {
        For { floor, ..self }
    }

    fn unheard(&self, held: Option<&MachineHeld>, need: Need) -> bool {
        !matches!(need, Need::Gate | Need::Thread { .. })
            && self
                .heard
                .is_some_and(|project| has_not_heard(held, project))
    }

    fn allowed(&self, need: Need) -> Option<&BTreeSet<MachineId>> {
        self.allowed
            .as_ref()
            .filter(|_| need.keeps_to_allowed_machines())
    }

    fn seat_reasons(
        &self,
        view: &dyn FleetView,
        machine: MachineId,
        held: &MachineHeld,
        need: Need,
    ) -> NotHeld {
        if !need.runs_seats() {
            return NotHeld::default();
        }
        if let Some((settings, seats)) = &self.council {
            let split = ready::split_on(seats, settings, view, machine);
            let enough = match self.every_seat {
                true => split.absent.is_empty(),
                false => seats.is_empty() || !split.ran.is_empty(),
            };
            if enough {
                return NotHeld::default();
            }
            let missing = ready::missing_on(seats, settings, view, machine);
            if self.every_seat {
                let at_limit = ready::at_limit_on(seats, settings, view, machine);
                return NotHeld { missing, at_limit };
            }
            if !split.waits {
                return missing.into();
            }
            let mut at_limit = ready::at_limit_on(seats, settings, view, machine);
            at_limit.extend(missing);
            return NotHeld {
                missing: Vec::new(),
                at_limit,
            };
        }
        let can = |agent: &AgentHeld| agent.seat.clone();
        let codex = self.codex_seats.and_then(|settings| {
            agent_reason(settings, machine, held, CODEX, can, "a Codex seat")
                .or_else(|| no_factory_account(view, settings, machine))
        });
        let grok = self.grok_seats.and_then(|settings| {
            let agent = (Provider::Grok, "Grok");
            agent_reason(settings, machine, held, agent, can, "a Grok seat")
        });
        let antigravity = self.antigravity_seats.and_then(|settings| {
            let agent = (Provider::Antigravity, "Antigravity");
            agent_reason(settings, machine, held, agent, can, "an Antigravity seat")
        });
        NotHeld {
            missing: [codex, grok, antigravity].into_iter().flatten().collect(),
            at_limit: Vec::new(),
        }
    }

    fn codex_build_reason(
        &self,
        view: &dyn FleetView,
        machine: MachineId,
        held: &MachineHeld,
        need: Need,
    ) -> Option<String> {
        let settings = self.codex_build.filter(|_| need == Need::Run)?;
        let can = |codex: &AgentHeld| codex.build.clone();
        agent_reason(settings, machine, held, CODEX, can, "a Codex build")
            .or_else(|| no_factory_account(view, settings, machine))
    }

    pub fn only_allows(&self, machines: &[MachineId]) -> bool {
        self.allowed.as_ref().is_some_and(|allowed| {
            !allowed.is_empty() && allowed.iter().all(|machine| machines.contains(machine))
        })
    }
}

const CODEX: (Provider, &str) = (Provider::Codex, "Codex");

pub(crate) fn agent_reason(
    settings: &SharedSettings,
    machine: MachineId,
    held: &MachineHeld,
    (provider, called): (Provider, &str),
    can: impl Fn(&AgentHeld) -> AgentCan,
    work: &str,
) -> Option<String> {
    let name = settings.machine_name(machine);
    let Some(agent) = held.agents.iter().find(|agent| agent.provider == provider) else {
        return Some(format!("{called} is not installed on {name}."));
    };
    let AgentCan { can, why, .. } = can(agent);
    (!can)
        .then(|| why.unwrap_or_else(|| format!("{name} has not reported that it can run {work}.")))
}

#[cfg(test)]
#[cfg(not(macos_check))]
impl<'a> From<&'a str> for For<'a> {
    fn from(login: &'a str) -> Self {
        For::any(login)
    }
}

pub fn allowed_machines(
    settings: &SharedSettings,
    project: ProjectId,
) -> Option<&BTreeSet<MachineId>> {
    settings
        .project_factory
        .get(&project)
        .and_then(ProjectFactory::allowed_machines)
}

pub trait GateRoom: Sync {
    fn wait(&self, wait: GateWait<'_>) -> InLine;

    fn place(
        &self,
        view: &dyn FleetView,
        settings: &SharedSettings,
        who: For<'_>,
        need: Need,
        run: &RunId,
        name: &str,
    ) -> Result<MachineId, Refused>;
}

pub struct Alone;

impl GateRoom for Alone {
    fn wait(&self, wait: GateWait<'_>) -> InLine {
        InLine {
            since: wait.since.unwrap_or(wait.now),
            place: 1,
            of: 1,
        }
    }

    fn place(
        &self,
        view: &dyn FleetView,
        settings: &SharedSettings,
        who: For<'_>,
        need: Need,
        _: &RunId,
        _: &str,
    ) -> Result<MachineId, Refused> {
        place_check(view, settings, who, need, &|_| 0, &ForGates::default())
    }
}

impl<'a> Reserved<'a> {
    /// A `Reserved` whose picks `by` counts and holds.
    pub fn sharing(by: &'a dyn Shares) -> Self {
        Reserved {
            held: BTreeMap::new(),
            sharing: Some(Sharing { by, holds: true }),
        }
    }

    /// A copy that counts the same sessions on each machine as this one and holds nothing: a
    /// pick made with it reserves no machine, in this one or in its [`Shares`], so it can see
    /// whether a machine could take a run without taking it. A copy of a `Reserved` that does
    /// not share still counts its own picks for its later picks; a copy of a sharing one counts
    /// only what its [`Shares`] holds, so each of its picks sees none of its earlier ones. The
    /// feedback step's check that a round could start (`runs::feedback`) makes one copy per
    /// check and picks with it once.
    pub(crate) fn counting(&self) -> Reserved<'a> {
        Reserved {
            held: self.held.clone(),
            sharing: self.sharing.map(|sharing| Sharing {
                holds: false,
                ..sharing
            }),
        }
    }

    /// Counts `machine` one session fuller for every later [`place_claim`] with this one: a run
    /// is placed there whose session its samples do not count yet. Only a `Reserved` that does
    /// not share is counted this way: a sharing one counts its [`Shares`] alone.
    fn hold(&mut self, machine: MachineId) {
        debug_assert!(
            self.sharing.is_none(),
            "a sharing Reserved holds in its Shares"
        );
        *self.held.entry(machine).or_insert(0) += 1;
    }

    /// How many runs this one holds on `machine`.
    fn on(&self, machine: MachineId) -> u32 {
        self.held.get(&machine).copied().unwrap_or(0)
    }

    /// What `pick` picks, given how many runs are held on each machine: those this one holds,
    /// or, when it shares, those its [`Shares`] holds, under its lock. The machine picked is
    /// held.
    fn choose<E>(
        &mut self,
        view: &dyn FleetView,
        settings: &SharedSettings,
        pick: impl FnOnce(&Count<'_>, &ForGates) -> Result<MachineId, E>,
    ) -> Result<MachineId, E> {
        let Some(sharing) = self.sharing else {
            let machine = pick(&|machine| self.on(machine), &ForGates::default())?;
            self.hold(machine);
            return Ok(machine);
        };
        let mut pick = Some(pick);
        let mut answer = None;
        sharing
            .by
            .choose(view, settings, sharing.holds, &mut |counts, for_gates| {
                let picked = pick.take()?(counts, for_gates);
                let machine = picked.as_ref().ok().copied();
                answer = Some(picked);
                machine
            });
        match (answer, pick) {
            (Some(picked), _) => picked,
            // A `Shares` that never called back: the pick is made on nothing held.
            (None, Some(pick)) => pick(&|_| 0, &ForGates::default()),
            (None, None) => unreachable!("a pick that was made answered"),
        }
    }
}

impl std::fmt::Debug for Reserved<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reserved")
            .field("held", &self.held)
            .field("shared", &self.sharing.is_some())
            .finish()
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
impl PartialEq for Reserved<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.held == other.held && self.sharing.is_some() == other.sharing.is_some()
    }
}

#[cfg(test)]
#[cfg(not(macos_check))]
impl Eq for Reserved<'_> {}

/// The version of `machine`'s newest sample in `view`, or `None` when it has none or that sample
/// is removed.
pub fn sampled(view: &dyn FleetView, machine: MachineId) -> Option<u64> {
    view.samples()
        .iter()
        .filter(|sample| sample.owner == machine)
        .max_by_key(|sample| sample.version)
        .filter(|sample| !sample.deleted)
        .map(|sample| sample.version)
}

/// What is free of the fleet's run and gate slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slots {
    /// Of `max_runs`.
    pub runs_free: u32,
    /// Of `max_gates`.
    pub gates_free: u32,
}

#[cfg(test)]
#[cfg(not(macos_check))]
pub fn place_run<'a>(
    view: &dyn FleetView,
    settings: &SharedSettings,
    who: impl Into<For<'a>>,
    reserved: &mut Reserved<'_>,
) -> Result<Target, Vec<String>> {
    place_claim(view, settings, who, reserved, &[], &[], Work::Fresh)
        .map_err(|refused| refused.reasons)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    pub project: ProjectId,
    pub login: String,
    pub name: String,
    pub machines: BTreeSet<MachineId>,
    pub only_where_heard: bool,
    pub builder: String,
}

impl Kept {
    fn wants(&self, machine: MachineId, held: &MachineHeld, speaks: Option<u16>) -> bool {
        no_token(held, speaks, &self.login).is_none()
            && (self.machines.is_empty() || self.machines.contains(&machine))
            && !(self.only_where_heard && has_not_heard(Some(held), self.project))
            && cannot_build_with(held, speaks, &self.builder).is_none()
    }
}

pub const MACHINES_PAUSED: &str = "every machine that can take it is paused: ";

pub const NO_ALLOWED_MACHINE_LEFT: &str =
    "no allowed machine is left in the fleet: choose one in Settings → Projects";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Allowed {
    #[default]
    Any,
    Waiting,
    NoneLeft,
}

/// Why no machine can take a claim.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Refused {
    pub reasons: Vec<String>,
    /// The distinct names of the projects some machine was kept for, in the order of the
    /// samples.
    pub kept_for: Vec<String>,
    /// There was a refusal, and every one of them was a machine kept for a stronger project.
    pub all_kept: bool,
    pub busy: bool,
    pub paused: bool,
    pub gates: usize,
    pub all_gates: bool,
    pub unheard: bool,
    pub at_limit: bool,
    pub reader: Reach,
    pub allowed: Allowed,
}

impl Refused {
    pub fn waits(&self) -> bool {
        self.busy
            || self.paused
            || self.unheard
            || self.at_limit
            || self.reader == Reach::Away
            || self.allowed != Allowed::Any
    }

    pub fn of_allowed_machines(&self) -> Option<String> {
        match self.allowed {
            Allowed::Any => None,
            Allowed::Waiting => Some(format!(
                "waiting for an allowed machine: {}",
                self.reasons.join("; ")
            )),
            Allowed::NoneLeft => Some(NO_ALLOWED_MACHINE_LEFT.to_owned()),
        }
    }
}

pub fn place_claim<'a>(
    view: &dyn FleetView,
    settings: &SharedSettings,
    who: impl Into<For<'a>>,
    reserved: &mut Reserved<'_>,
    kept: &[Kept],
    avoid: &[MachineId],
    work: Work,
) -> Result<Target, Refused> {
    let who = who.into();
    let limits = settings.limits_in_effect();
    let machine = reserved.choose(view, settings, |on, for_gates| {
        pick(
            view,
            settings,
            &who,
            on,
            &limits,
            kept,
            avoid,
            for_gates,
            Need::Run,
            work,
        )
    })?;
    Ok(Target::Machine(machine))
}

pub fn place_gate<'a>(
    view: &dyn FleetView,
    settings: &SharedSettings,
    who: impl Into<For<'a>>,
    review_gate: bool,
) -> Result<Target, Refused> {
    let need = if review_gate {
        Need::GateSession
    } else {
        Need::Gate
    };
    place_check(view, settings, who, need, &|_| 0, &ForGates::default()).map(Target::Machine)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Need {
    Run,
    Gate,
    GateSession,
    Arbiter,
    Director,
    ReleaseManager,
    NotedReleaseManager,
    Council,
    Shadow,
    Thread { slot: bool },
}

impl Need {
    pub fn of_review(review: Review) -> Need {
        match review {
            Review::Council => Need::Council,
            Review::Off | Review::ReviewGate | Review::Shadow => Need::GateSession,
        }
    }

    fn runs_seats(self) -> bool {
        matches!(self, Need::Council | Need::Shadow)
    }

    fn keeps_to_allowed_machines(self) -> bool {
        match self {
            Need::Run | Need::Gate | Need::GateSession | Need::Council => true,
            Need::Shadow
            | Need::Arbiter
            | Need::Director
            | Need::ReleaseManager
            | Need::NotedReleaseManager
            | Need::Thread { .. } => false,
        }
    }
}

pub fn paused(settings: &SharedSettings) -> BTreeSet<MachineId> {
    let no_sessions = settings
        .limits_in_effect()
        .into_iter()
        .filter(|(_, limits)| limits.max_sessions == 0)
        .map(|(machine, _)| machine);
    settings.paused.iter().copied().chain(no_sessions).collect()
}

pub fn could_take<'a>(
    view: &dyn FleetView,
    paused: &BTreeSet<MachineId>,
    who: impl Into<For<'a>>,
    need: Need,
) -> Vec<MachineId> {
    let who = who.into();
    let allowed = who.allowed(need);
    newest(view.samples())
        .iter()
        .map(|sample| sample.owner)
        .filter(|machine| {
            let target = Target::Machine(*machine);
            view.online(target)
                && !paused.contains(machine)
                && allowed.is_none_or(|allowed| allowed.contains(machine))
                && not_held(view, *machine, &who, need).is_none()
                && !who.unheard(view.held(target), need)
        })
        .collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Reach {
    Ready,
    Away,
    #[default]
    None,
}

pub fn settles_reader<'a>(
    view: &dyn FleetView,
    settings: &SharedSettings,
    who: impl Into<For<'a>>,
    need: Need,
) -> Reach {
    reach(view, settings, who.into().above(Floor::Settles), need)
}

pub fn unnamed_ruler<'a>(
    view: &dyn FleetView,
    settings: &SharedSettings,
    who: impl Into<For<'a>>,
) -> Reach {
    let who = who.into().above(Floor::UnnamedRuling);
    reach(view, settings, who, Need::Arbiter)
}

fn reach(view: &dyn FleetView, settings: &SharedSettings, who: For<'_>, need: Need) -> Reach {
    let allowed = who.allowed(need);
    let paused = paused(settings);
    let listed = |id: MachineId| settings.machine(id).is_some();
    let mut away = false;
    for sample in newest(view.samples()) {
        let machine = sample.owner;
        let refused = paused.contains(&machine)
            || allowed.is_some_and(|allowed| !allowed.contains(&machine))
            || not_held(view, machine, &who, need).is_some();
        if refused {
            continue;
        }
        let target = Target::Machine(machine);
        if view.online(target) {
            return Reach::Ready;
        }
        away |= listed(machine) && !gate::is_gone(view.unreachable_for(target));
    }
    if away { Reach::Away } else { Reach::None }
}

pub fn place_check<'a>(
    view: &dyn FleetView,
    settings: &SharedSettings,
    who: impl Into<For<'a>>,
    need: Need,
    on: &Count<'_>,
    kept: &ForGates,
) -> Result<MachineId, Refused> {
    place_avoiding(view, settings, &who.into(), need, on, kept, &[])
}

fn place_avoiding(
    view: &dyn FleetView,
    settings: &SharedSettings,
    who: &For<'_>,
    need: Need,
    on: &Count<'_>,
    kept: &ForGates,
    avoid: &[MachineId],
) -> Result<MachineId, Refused> {
    let limits = settings
        .limits_in_effect()
        .into_iter()
        .map(|(machine, mut limits)| {
            if !matches!(
                need,
                Need::GateSession
                    | Need::Arbiter
                    | Need::Director
                    | Need::ReleaseManager
                    | Need::NotedReleaseManager
                    | Need::Council
                    | Need::Shadow
                    | Need::Thread { .. }
            ) || limits.max_sessions > 0
            {
                limits.max_sessions = u32::MAX;
            }
            (machine, limits)
        })
        .collect();
    pick(
        view,
        settings,
        who,
        on,
        &limits,
        &[],
        avoid,
        kept,
        need,
        Work::Other,
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadRefused {
    pub reasons: Vec<String>,
    pub paused: bool,
}

pub fn place_thread(
    view: &dyn FleetView,
    settings: &SharedSettings,
    coordinator: MachineId,
    slot: bool,
    on: &Count<'_>,
    kept: &ForGates,
) -> Result<MachineId, ThreadRefused> {
    let need = Need::Thread { slot };
    let who = For::any("");
    let none = ForGates::default();
    let kept = if slot { kept } else { &none };
    if !slot {
        let others: Vec<MachineId> = view
            .samples()
            .iter()
            .map(|sample| sample.owner)
            .filter(|machine| *machine != coordinator)
            .collect();
        if let Ok(machine) = place_avoiding(view, settings, &who, need, on, kept, &others) {
            return Ok(machine);
        }
    }
    place_check(view, settings, who.clone(), need, on, kept).map_err(|refused| {
        let able = could_take(view, &BTreeSet::new(), who, need);
        let paused = paused(settings);
        ThreadRefused {
            reasons: refused.reasons,
            paused: !able.is_empty() && able.iter().all(|machine| paused.contains(machine)),
        }
    })
}

/// The run and gate slots free: `max_runs` less the `runs` that hold a slot as
/// [`holds_slot`] counts them, and `max_gates` less the `gates` running. Never below zero.
pub fn slots(runs: &[RunInfo], gates: usize, settings: &FactorySettings) -> Slots {
    let held = runs.iter().filter(|run| holds_slot(run)).count();
    Slots {
        runs_free: settings.max_runs.saturating_sub(saturated(held)),
        gates_free: settings.max_gates.saturating_sub(saturated(gates)),
    }
}

fn saturated(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

#[allow(clippy::too_many_arguments)]
fn pick(
    view: &dyn FleetView,
    settings: &SharedSettings,
    who: &For<'_>,
    on: &Count<'_>,
    limits: &BTreeMap<MachineId, Limits>,
    kept: &[Kept],
    avoid: &[MachineId],
    for_gates: &ForGates,
    need: Need,
    work: Work,
) -> Result<MachineId, Refused> {
    let allowed = who.allowed(need);
    if allowed.is_some_and(BTreeSet::is_empty) {
        return Err(Refused {
            reasons: vec![NO_ALLOWED_MACHINE_LEFT.to_owned()],
            allowed: Allowed::NoneLeft,
            ..Refused::default()
        });
    }
    let mut samples = newest(view.samples());
    if let Some(allowed) = allowed {
        samples.retain(|sample| allowed.contains(&sample.owner));
    }
    let mut refused: BTreeMap<MachineId, String> = BTreeMap::new();
    // The machines refused as kept, with the project names each is kept for.
    let mut kept_on: BTreeMap<MachineId, Vec<String>> = BTreeMap::new();
    let mut candidates = Vec::new();
    let mut gate_kept: BTreeSet<MachineId> = BTreeSet::new();
    let mut held_back = false;
    let mut unheard = false;
    let mut at_limit = false;
    for sample in &samples {
        let machine = sample.owner;
        let target = Target::Machine(machine);
        if avoid.contains(&machine) {
            held_back = true;
            refused.insert(
                machine,
                format!(
                    "{}: keeps the claim's archived workspace",
                    settings.machine_name(machine)
                ),
            );
            continue;
        }
        // An offline machine is left to `place`, which says so: what it last said it holds may
        // be out of date.
        let online = view.online(target);
        let why = if online {
            not_held(view, machine, who, need)
        } else {
            None
        };
        let names = if online && why.is_none() {
            kept_for(machine, view.held(target), view.protocol(target), kept)
        } else {
            Vec::new()
        };
        if let Some(why) = why {
            at_limit |= why.only_at_limit();
            refused.insert(
                machine,
                format!("{}: {}", settings.machine_name(machine), why.text()),
            );
        } else if online && who.unheard(view.held(target), need) {
            refused.insert(machine, not_heard(&settings.machine_name(machine)));
            held_back = true;
            unheard = true;
        } else if online
            && for_gates.machines.contains(&machine)
            && !settings.paused.contains(&machine)
        {
            refused.insert(
                machine,
                format!(
                    "{}: kept for a waiting gate",
                    settings.machine_name(machine)
                ),
            );
            gate_kept.insert(machine);
        } else if !names.is_empty() {
            refused.insert(
                machine,
                format!(
                    "{}: kept for {}",
                    settings.machine_name(machine),
                    names.join(", ")
                ),
            );
            held_back = true;
            kept_on.insert(machine, names);
        } else {
            let mut sample = sample.clone();
            sample.body.sessions = sample.body.sessions.saturating_add(on(machine));
            candidates.push(sample);
        }
    }
    let online = candidates
        .iter()
        .map(|s| s.owner)
        .filter(|machine| view.online(Target::Machine(*machine)))
        .collect();
    if let Some((shared, seats)) = who.council.as_ref().filter(|_| need.runs_seats()) {
        let runs = |machine| ready::split_on(seats, shared, view, machine).ran.len();
        let takes = |sample: &Record<MachineSample>| {
            let one = std::slice::from_ref(sample);
            placement::place(one, limits, &online, &settings.paused, None, work)
                .map_or_else(|reasons| is_busy(&reasons), |_| true)
        };
        let most = candidates
            .iter()
            .filter(|sample| takes(sample))
            .map(|sample| sample.owner)
            .chain(gate_kept.iter().copied())
            .chain(kept_on.keys().copied())
            .map(runs)
            .max()
            .unwrap_or(0);
        candidates.retain(|sample| {
            let (machine, count) = (sample.owner, runs(sample.owner));
            let enough = count >= most || !takes(sample);
            if !enough {
                refused.insert(
                    machine,
                    format!(
                        "{}: can run {count} of {}, and a busy machine can run {most}",
                        settings.machine_name(machine),
                        seats.len()
                    ),
                );
            }
            enough
        });
    }
    let mut passing = Vec::new();
    let reasons = loop {
        match placement::place(&candidates, limits, &online, &settings.paused, None, work) {
            Ok(machine) => {
                passing.push(machine);
                if !matches!(need, Need::Run) {
                    break Vec::new();
                }
                candidates.retain(|s| s.owner != machine);
            }
            Err(reasons) => break reasons,
        }
    };
    if let Some(first) = passing.first().copied() {
        if !matches!(need, Need::Run) {
            return Ok(first);
        }
        return Ok(narrowest(view, settings, &passing).unwrap_or(first));
    }
    let busy = !gate_kept.is_empty() || is_busy(&reasons);
    let paused = !held_back && paused_or_busy(&reasons);
    for reason in reasons {
        refused.insert(
            reason.machine,
            reason.text(&settings.machine_name(reason.machine)),
        );
    }
    let mut kept_names: Vec<String> = Vec::new();
    for names in samples.iter().filter_map(|s| kept_on.get(&s.owner)) {
        for name in names {
            if !kept_names.contains(name) {
                kept_names.push(name.clone());
            }
        }
    }
    let unsampled = allowed
        .into_iter()
        .flatten()
        .filter(|machine| samples.iter().all(|sample| sample.owner != **machine))
        .map(|machine| {
            let why = if !view.online(Target::Machine(*machine)) {
                "offline"
            } else if settings.paused.contains(machine) {
                "paused"
            } else {
                "has not said how busy it is"
            };
            format!("{}: {why}", settings.machine_name(*machine))
        });
    let reasons: Vec<String> = samples
        .iter()
        .filter_map(|s| refused.remove(&s.owner))
        .chain(unsampled)
        .collect();
    Err(Refused {
        all_kept: !reasons.is_empty() && kept_on.len() == reasons.len(),
        all_gates: !reasons.is_empty() && gate_kept.len() == reasons.len(),
        gates: if gate_kept.is_empty() {
            0
        } else {
            for_gates.gates
        },
        reasons,
        kept_for: kept_names,
        busy,
        paused,
        unheard,
        at_limit,
        reader: Reach::None,
        allowed: match allowed {
            Some(_) => Allowed::Waiting,
            None => Allowed::Any,
        },
    })
}

fn is_busy(reasons: &[placement::Reason]) -> bool {
    reasons.iter().any(|reason| match &reason.why {
        placement::Why::Over(over) => {
            !over.is_empty()
                && over.iter().all(|over| match over {
                    Over::Sessions { limit, .. } => *limit > 0,
                    Over::Load { .. } => true,
                    Over::Disk { .. } => false,
                })
        }
        placement::Why::Compiles(_) => true,
        placement::Why::Offline | placement::Why::Paused | placement::Why::NoSkill(_) => false,
    })
}

fn paused_or_busy(reasons: &[placement::Reason]) -> bool {
    let mut any_paused = false;
    for reason in reasons {
        match &reason.why {
            placement::Why::Paused => any_paused = true,
            placement::Why::Compiles(_) => {}
            placement::Why::Over(over) if !over.is_empty() => {
                for over in over {
                    match over {
                        Over::Sessions { limit: 0, .. } => any_paused = true,
                        Over::Sessions { .. } | Over::Load { .. } => {}
                        Over::Disk { .. } => return false,
                    }
                }
            }
            placement::Why::Over(_) | placement::Why::Offline | placement::Why::NoSkill(_) => {
                return false;
            }
        }
    }
    any_paused
}

/// Of `passing`, in the order of [`placement::place`], the machine that lists the fewest distinct
/// logins of projects whose factory is on, the first of them on a tie.
fn narrowest(
    view: &dyn FleetView,
    settings: &SharedSettings,
    passing: &[MachineId],
) -> Option<MachineId> {
    let on: BTreeSet<String> = settings
        .project_factory
        .values()
        .filter(|f| f.on)
        .flat_map(|f| f.logins.iter().map(|login| login.to_ascii_lowercase()))
        .collect();
    let width = |machine: MachineId| {
        view.held(Target::Machine(machine)).map_or(0, |held| {
            held.logins
                .iter()
                .map(|login| login.to_ascii_lowercase())
                .filter(|login| on.contains(login))
                .collect::<BTreeSet<_>>()
                .len()
        })
    };
    let least = passing.iter().map(|m| width(*m)).min()?;
    passing.iter().copied().find(|m| width(*m) == least)
}

fn kept_for(
    machine: MachineId,
    held: Option<&MachineHeld>,
    speaks: Option<u16>,
    kept: &[Kept],
) -> Vec<String> {
    let Some(held) = held else {
        return Vec::new();
    };
    let mut names: Vec<String> = Vec::new();
    for keep in kept {
        if keep.wants(machine, held, speaks) && !names.contains(&keep.name) {
            names.push(keep.name.clone());
        }
    }
    names
}

pub(crate) fn no_skill(held: &MachineHeld, builder: &str) -> Option<String> {
    let holds = held.hub.iter().flatten().any(|skill| skill.name == builder);
    (!holds).then(|| format!("no {builder} skill"))
}

const NO_FACTORY_BUILD: &str = "no factory-build skill; see docs/install.md";

fn no_token(held: &MachineHeld, speaks: Option<u16>, login: &str) -> Option<String> {
    if held.logins.iter().any(|listed| listed == login) {
        return None;
    }
    if !lists_login(&held.logins, login) {
        return Some(format!("no token for {login}"));
    }
    below(speaks, LOGIN_CASE_SINCE, "LOGIN_CASE_SINCE")
        .map(|why| format!("no token for {login} in that letter case: {why}"))
}

fn no_token_of(held: &MachineHeld, speaks: Option<u16>, who: &For<'_>) -> Vec<String> {
    let logins = std::iter::once(who.login).chain(who.other_logins.iter().map(String::as_str));
    let reasons: Option<Vec<String>> = logins.map(|login| no_token(held, speaks, login)).collect();
    distinct(reasons.unwrap_or_default())
}

fn cannot_build_with(held: &MachineHeld, speaks: Option<u16>, builder: &str) -> Option<String> {
    if builder.is_empty() {
        return (!held.skill).then(|| NO_FACTORY_BUILD.to_owned());
    }
    below(speaks, BUILDER_SINCE, "BUILDER_SINCE").or_else(|| no_skill(held, builder))
}

pub(in crate::factory) fn host_start_out(
    view: &dyn FleetView,
    me: MachineId,
    kind: HostKind,
    builder: &str,
) -> Option<String> {
    if builder.is_empty() {
        return None;
    }
    let held = view.held(Target::Machine(me)).cloned().unwrap_or_default();
    no_skill(&held, builder).map(|why| {
        format!(
            "the machine that starts its {} builds has {why}",
            kind.display_name()
        )
    })
}

#[derive(Debug, Default)]
struct NotHeld {
    missing: Vec<String>,
    at_limit: Vec<String>,
}

impl NotHeld {
    fn is_empty(&self) -> bool {
        self.missing.is_empty() && self.at_limit.is_empty()
    }

    fn only_at_limit(&self) -> bool {
        self.missing.is_empty() && !self.at_limit.is_empty()
    }

    fn text(self) -> String {
        distinct(self.missing.into_iter().chain(self.at_limit)).join(", ")
    }
}

impl From<Vec<String>> for NotHeld {
    fn from(missing: Vec<String>) -> Self {
        Self {
            missing,
            at_limit: Vec::new(),
        }
    }
}

fn not_held(
    view: &dyn FleetView,
    machine: MachineId,
    who: &For<'_>,
    need: Need,
) -> Option<NotHeld> {
    let target = Target::Machine(machine);
    let (held, speaks) = (view.held(target), view.protocol(target));
    if let Need::Thread { .. } = need {
        let why: Vec<String> = [
            below(speaks, SANDBOX_SINCE, "SANDBOX_SINCE"),
            below(speaks, DIRECTOR_THREAD_SINCE, "DIRECTOR_THREAD_SINCE")
                .or_else(|| below(speaks, DIRECTOR_CALLS_SINCE, "DIRECTOR_CALLS_SINCE")),
        ]
        .into_iter()
        .flatten()
        .collect();
        return (!why.is_empty()).then(|| why.into());
    }
    let Some(held) = held else {
        let unsaid = "has said nothing of the logins it holds (protocol 4)".to_owned();
        return Some(vec![unsaid].into());
    };
    let mut why = Vec::new();
    if !who.tokenless {
        why.extend(no_token_of(held, speaks, who));
    }
    if need != Need::Gate {
        why.extend(below(speaks, SANDBOX_SINCE, "SANDBOX_SINCE"));
    }
    match need {
        Need::Run => why.extend(cannot_build_with(held, speaks, who.builder)),
        Need::Gate if !held.skill => why.push(NO_FACTORY_BUILD.to_owned()),
        Need::GateSession if who.built_in_review => {
            why.extend(below(
                speaks,
                BUILT_IN_REVIEW_SINCE,
                "BUILT_IN_REVIEW_SINCE",
            ));
        }
        Need::GateSession if !held.review => why.push("no review-gate".to_owned()),
        Need::GateSession => why.extend(
            below(speaks, GATE_SESSION_SINCE, "GATE_SESSION_SINCE")
                .or_else(|| below(speaks, CREATE_LOGIN_SINCE, "CREATE_LOGIN_SINCE"))
                .or_else(|| below(speaks, REVIEW_SESSION_SINCE, "REVIEW_SESSION_SINCE")),
        ),
        Need::Arbiter => why.extend(below(speaks, ARBITER_SINCE, "ARBITER_SINCE").or_else(|| {
            (who.floor == Floor::UnnamedRuling)
                .then(|| below(speaks, RULING_UNNAMED_SINCE, "RULING_UNNAMED_SINCE"))
                .flatten()
        })),
        Need::Director => why.extend(below(speaks, DIRECTOR_SINCE, "DIRECTOR_SINCE")),
        Need::ReleaseManager => why.extend(below(
            speaks,
            RELEASE_MANAGER_SINCE,
            "RELEASE_MANAGER_SINCE",
        )),
        Need::NotedReleaseManager => {
            why.extend(below(speaks, QUEUE_NOTE_SINCE, "QUEUE_NOTE_SINCE"));
        }
        Need::Council | Need::Shadow => why.extend(
            below(speaks, GATE_SESSION_SINCE, "GATE_SESSION_SINCE")
                .or_else(|| below(speaks, CREATE_LOGIN_SINCE, "CREATE_LOGIN_SINCE"))
                .or_else(|| below(speaks, COUNCIL_REVIEW_SINCE, "COUNCIL_REVIEW_SINCE")),
        ),
        Need::Gate | Need::Thread { .. } => {}
    }
    if who.floor == Floor::Settles && matches!(need, Need::Gate | Need::GateSession | Need::Council)
    {
        why.extend(below(speaks, REVIEW_SETTLES_SINCE, "REVIEW_SETTLES_SINCE"));
    }
    let runs_claude = match need {
        Need::Run | Need::Gate => who.codex_build.is_none(),
        Need::GateSession | Need::Council => true,
        Need::Shadow => who.council.is_none() && who.claude_seats,
        _ => false,
    };
    if runs_claude {
        why.extend(claude_code_reason(held));
    }
    let seats = who.seat_reasons(view, machine, held, need);
    why.extend(seats.missing);
    why.extend(who.codex_build_reason(view, machine, held, need));
    if matches!(
        need,
        Need::Run | Need::GateSession | Need::Council | Need::Shadow
    ) {
        why.extend(sandbox_reason(held));
    }
    let why = NotHeld {
        missing: why,
        at_limit: seats.at_limit,
    };
    (!why.is_empty()).then_some(why)
}

pub fn cannot_run(
    view: &dyn FleetView,
    settings: &SharedSettings,
    who: &For<'_>,
    machine: MachineId,
) -> Option<String> {
    let why = not_held(view, machine, who, Need::Run)?.text();
    Some(format!("{}: {why}", settings.machine_name(machine)))
}

pub fn cannot_run_claude_code(
    view: &dyn FleetView,
    settings: &SharedSettings,
    machine: MachineId,
) -> Option<String> {
    let why = claude_code_reason(view.held(Target::Machine(machine))?)?;
    Some(format!("{}: {why}", settings.machine_name(machine)))
}

pub fn seats_wait(view: &dyn FleetView, who: &For<'_>, machine: MachineId) -> Option<String> {
    let held = view.held(Target::Machine(machine))?;
    let reasons = who.seat_reasons(view, machine, held, Need::Council);
    (!reasons.is_empty()).then(|| reasons.text())
}

pub(crate) fn no_factory_account(
    view: &dyn FleetView,
    settings: &SharedSettings,
    machine: MachineId,
) -> Option<String> {
    let Some(account) = factory_candidate(view.accounts(), settings, machine, Provider::Codex)
    else {
        return Some("no Codex account".to_owned());
    };
    let status = match account.status {
        AccountStatus::Ready => return plan_below(view, machine, account),
        AccountStatus::AtLimit => "At limit",
        AccountStatus::SignedOut => "Signed out",
        AccountStatus::Failed => "Failed",
        AccountStatus::Unknown => "Unknown",
    };
    Some(format!("{} is {status}", account.email))
}

pub(crate) fn plan_below(
    view: &dyn FleetView,
    machine: MachineId,
    account: &AccountRecord,
) -> Option<String> {
    let speaks = view.protocol(Target::Machine(machine));
    account
        .kind
        .is_subscription()
        .then(|| below(speaks, CODEX_PLANS_SINCE, "CODEX_PLANS_SINCE"))
        .flatten()
}

pub(crate) fn sandbox_reason(held: &MachineHeld) -> Option<String> {
    match held.sandbox {
        Some(true) => None,
        Some(false) => Some(
            held.sandbox_reason
                .clone()
                .unwrap_or_else(|| SANDBOX_REASON.to_owned()),
        ),
        None => Some(SANDBOX_NOT_SAID.to_owned()),
    }
}

pub(crate) fn claude_code_reason(held: &MachineHeld) -> Option<String> {
    let claude = held.claude.as_ref()?;
    let Some(found) = claude.version.as_deref().and_then(ClaudeVersion::parse) else {
        return Some("Claude Code version unknown".to_owned());
    };
    (found < OLDEST_PASSING).then(|| {
        format!(
            "Claude Code {found} is older than {OLDEST_PASSING}, the version the contract tests last passed on"
        )
    })
}

fn below(speaks: Option<u16>, since: u16, name: &str) -> Option<String> {
    match speaks {
        Some(speaks) if speaks >= since => None,
        Some(speaks) => Some(format!("speaks protocol {speaks}, below {name}")),
        None => Some(format!(
            "its protocol is not known, so it may be below {name}"
        )),
    }
}

/// Each machine's newest sample, in the order each machine first appears in `samples`. A
/// machine whose newest sample is removed is left out.
fn newest(samples: &[Record<MachineSample>]) -> Vec<Record<MachineSample>> {
    let mut order: Vec<MachineId> = Vec::new();
    let mut newest: BTreeMap<MachineId, &Record<MachineSample>> = BTreeMap::new();
    for sample in samples {
        match newest.get(&sample.owner) {
            None => {
                order.push(sample.owner);
                newest.insert(sample.owner, sample);
            }
            Some(held) if sample.version > held.version => {
                newest.insert(sample.owner, sample);
            }
            Some(_) => {}
        }
    }
    order
        .into_iter()
        .filter_map(|machine| newest.get(&machine).copied())
        .filter(|sample| !sample.deleted)
        .cloned()
        .collect()
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests {
    use foundry_proto::factory::{MachineHeld, RunId};
    use foundry_proto::ids::TerminalId;
    use foundry_proto::messages::PROTOCOL;
    use foundry_proto::record::{MachineSample, Record, Workspace};
    use foundry_proto::settings::{Limits, Machine};
    use foundry_proto::state::TerminalState;
    use std::time::Duration;

    use super::*;
    use crate::factory::lifecycle::state::State;
    use crate::factory::worker::{HostSource, StoreView};
    use foundry_proto::hex::Hex;
    use foundry_proto::units::Bytes;

    const LOGIN: &str = "rawphp";

    fn not_held(
        held: Option<&MachineHeld>,
        speaks: Option<u16>,
        login: &str,
        need: Need,
    ) -> Option<String> {
        let machine = MachineId::random();
        let mut builder = StoreView::builder();
        if let Some(held) = held {
            builder = builder.held(machine, held.clone());
        }
        if let Some(speaks) = speaks {
            builder = builder.speaks(machine, speaks);
        }
        super::not_held(&builder.build(), machine, &For::any(login), need).map(NotHeld::text)
    }

    fn sample(owner: MachineId, sessions: u32, load_per_core: f64) -> Record<MachineSample> {
        Record {
            owner,
            version: 3,
            deleted: false,
            body: MachineSample {
                load_per_core,
                free_memory: Bytes(8_000_000_000),
                free_data_volume: Bytes(100_000_000_000),
                sessions,
                ..MachineSample::fixture()
            },
        }
    }

    fn holds(logins: &[&str], skill: bool) -> MachineHeld {
        MachineHeld {
            logins: logins.iter().map(|l| (*l).to_owned()).collect(),
            skill,
            sandbox: Some(true),
            ..Default::default()
        }
    }

    /// Settings naming each machine, each with a limit of 4 sessions, load 1.0 and 10 GB free.
    fn settings(named: &[(MachineId, &str)]) -> SharedSettings {
        SharedSettings {
            machines: named
                .iter()
                .map(|(id, name)| Machine {
                    id: *id,
                    name: (*name).to_owned(),
                    address: String::new(),
                    key: Hex::default(),
                })
                .collect(),
            limits: named
                .iter()
                .map(|(id, _)| {
                    (
                        *id,
                        Limits {
                            max_sessions: 4,
                            max_load_per_core: 1.0,
                            min_free_disk: Bytes(10_000_000_000),
                        },
                    )
                })
                .collect(),
            ..SharedSettings::default()
        }
    }

    fn two() -> (MachineId, MachineId, SharedSettings) {
        let [mac, vps] = [MachineId::random(), MachineId::random()];
        (mac, vps, settings(&[(mac, "mac"), (vps, "vps")]))
    }

    fn plain() -> MachineHeld {
        holds(&[LOGIN], false)
    }

    fn one(machine: MachineId, sessions: u32, held: MachineHeld, speaks: u16) -> StoreView {
        StoreView::builder()
            .sample(sample(machine, sessions, 0.1))
            .held(machine, held)
            .online(machine)
            .speaks(machine, speaks)
            .build()
    }

    fn one_machine(held: MachineHeld) -> (MachineId, StoreView, SharedSettings) {
        let (mac, _, settings) = two();
        let view = one(mac, 0, held, PROTOCOL);
        (mac, view, settings)
    }

    struct VimsHost;

    impl HostSource for VimsHost {
        fn workspaces_named(&self, _: ProjectId, _: &str) -> Vec<&Record<Workspace>> {
            Vec::new()
        }
        fn terminal(&self, _: TerminalId) -> Option<(TerminalState, Option<i32>)> {
            None
        }
        fn online(&self) -> bool {
            true
        }
        fn unreachable_for(&self) -> Duration {
            Duration::ZERO
        }
    }

    #[test]
    fn a_machine_with_no_token_for_the_login_is_never_picked() {
        let (mac, vps, settings) = two();
        // The mac is the roomier, but holds a token only for another login.
        let view = StoreView::builder()
            .sample(sample(mac, 0, 0.1))
            .sample(sample(vps, 2, 0.8))
            .held(mac, holds(&["someone-else"], true))
            .held(vps, holds(&[LOGIN], true))
            .online(mac)
            .online(vps)
            .build();
        let mut reserved = Reserved::default();
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Ok(Target::Machine(vps))
        );
        assert_eq!(
            place_gate(&view, &settings, LOGIN, false),
            Ok(Target::Machine(vps))
        );
    }

    #[test]
    fn the_reason_a_machine_with_no_token_is_passed_over_names_the_login() {
        let (mac, _, settings) = two();
        let view = StoreView::builder()
            .sample(sample(mac, 0, 0.1))
            .held(mac, holds(&["someone-else"], true))
            .online(mac)
            .build();
        let reasons = vec!["mac: no token for rawphp".to_owned()];
        let mut reserved = Reserved::default();
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Err(reasons.clone())
        );
        assert_eq!(
            place_gate(&view, &settings, LOGIN, false).map_err(|r| r.reasons),
            Err(reasons)
        );
    }

    #[test]
    fn a_login_held_in_another_case_takes_the_run_as_its_token_is_found() {
        let (mac, _, settings) = two();
        let view = StoreView::builder()
            .sample(sample(mac, 0, 0.1))
            .held(mac, holds(&["RawPHP"], true))
            .online(mac)
            .build();
        let mut reserved = Reserved::default();
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Ok(Target::Machine(mac))
        );
    }

    #[test]
    fn a_machine_with_no_machine_held_is_never_picked() {
        let (mac, vps, settings) = two();
        // The mac is on protocol 4: it has published no `MachineHeld`, so says nothing of what
        // it holds, though it is the roomier.
        let view = StoreView::builder()
            .sample(sample(mac, 0, 0.1))
            .sample(sample(vps, 2, 0.8))
            .held(vps, holds(&[LOGIN], true))
            .online(mac)
            .online(vps)
            .build();
        let mut reserved = Reserved::default();
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Ok(Target::Machine(vps))
        );
        assert_eq!(
            place_gate(&view, &settings, LOGIN, false),
            Ok(Target::Machine(vps))
        );

        let alone = StoreView::builder()
            .sample(sample(mac, 0, 0.1))
            .online(mac)
            .build();
        let reasons = vec!["mac: has said nothing of the logins it holds (protocol 4)".to_owned()];
        assert_eq!(
            place_run(&alone, &settings, LOGIN, &mut reserved),
            Err(reasons.clone())
        );
        assert_eq!(
            place_gate(&alone, &settings, LOGIN, false).map_err(|r| r.reasons),
            Err(reasons)
        );
    }

    #[test]
    fn a_machine_without_the_skill_is_never_picked() {
        let (mac, vps, settings) = two();
        let view = StoreView::builder()
            .sample(sample(mac, 0, 0.1))
            .sample(sample(vps, 2, 0.8))
            .held(mac, holds(&[LOGIN], false))
            .held(vps, holds(&[LOGIN], true))
            .online(mac)
            .online(vps)
            .build();
        let mut reserved = Reserved::default();
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Ok(Target::Machine(vps))
        );
        assert_eq!(
            place_gate(&view, &settings, LOGIN, false),
            Ok(Target::Machine(vps))
        );
    }

    #[test]
    fn every_reason_a_machine_is_passed_over_is_given_in_one() {
        let (mac, _, settings) = two();
        let view = StoreView::builder()
            .sample(sample(mac, 0, 0.1))
            .held(mac, holds(&[], false))
            .online(mac)
            .build();
        let mut reserved = Reserved::default();
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Err(vec![
                "mac: no token for rawphp, no factory-build skill; see docs/install.md".to_owned()
            ])
        );
    }

    #[test]
    fn an_offline_machine_is_never_picked() {
        let (mac, vps, settings) = two();
        let view = StoreView::builder()
            .sample(sample(mac, 0, 0.1))
            .sample(sample(vps, 2, 0.8))
            .held(mac, holds(&[LOGIN], true))
            .held(vps, holds(&[LOGIN], true))
            .online(vps)
            .build();
        let mut reserved = Reserved::default();
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Ok(Target::Machine(vps))
        );
        assert_eq!(
            place_gate(&view, &settings, LOGIN, false),
            Ok(Target::Machine(vps))
        );

        let alone = StoreView::builder()
            .sample(sample(mac, 0, 0.1))
            .held(mac, holds(&[LOGIN], true))
            .build();
        assert_eq!(
            place_run(&alone, &settings, LOGIN, &mut reserved),
            Err(vec!["mac: offline".to_owned()])
        );
    }

    #[test]
    fn two_claims_in_one_pass_do_not_both_land_on_the_machine_with_one_free_session() {
        let (mac, vps, settings) = two();
        // The mac has the lower load but only one of its 4 sessions free.
        let view = StoreView::builder()
            .sample(sample(mac, 3, 0.1))
            .sample(sample(vps, 0, 0.5))
            .held(mac, holds(&[LOGIN], true))
            .held(vps, holds(&[LOGIN], true))
            .online(mac)
            .online(vps)
            .build();
        let mut reserved = Reserved::default();
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Ok(Target::Machine(mac))
        );
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Ok(Target::Machine(vps))
        );
    }

    #[test]
    fn a_second_claim_is_refused_when_the_one_free_session_was_taken_this_pass() {
        let (mac, _, settings) = two();
        let view = StoreView::builder()
            .sample(sample(mac, 3, 0.1))
            .held(mac, holds(&[LOGIN], true))
            .online(mac)
            .build();
        let mut reserved = Reserved::default();
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Ok(Target::Machine(mac))
        );
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Err(vec!["mac: sessions 4 at limit 4".to_owned()])
        );
        // A new pass starts with nothing reserved.
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut Reserved::default()),
            Ok(Target::Machine(mac))
        );
    }

    /// A [`Shares`] that counts and holds each pick in a map of its own, as the pass's book
    /// does, and records the `hold` of each pick it was asked for.
    #[derive(Default)]
    struct Book {
        state: std::sync::Mutex<(BTreeMap<MachineId, u32>, Vec<bool>)>,
    }

    impl Shares for Book {
        fn choose(
            &self,
            _: &dyn FleetView,
            _: &SharedSettings,
            hold: bool,
            pick: &mut dyn FnMut(&Count<'_>, &ForGates) -> Option<MachineId>,
        ) {
            let mut state = self.state.lock().unwrap();
            let held = state.0.clone();
            let picked = pick(
                &|machine| held.get(&machine).copied().unwrap_or(0),
                &ForGates::default(),
            );
            state.1.push(hold);
            if hold && let Some(machine) = picked {
                *state.0.entry(machine).or_insert(0) += 1;
            }
        }
    }

    #[test]
    fn a_counting_copy_counts_what_the_original_holds_and_its_picks_leave_the_original_alone() {
        let (mac, _, settings) = two();
        let view = StoreView::builder()
            .sample(sample(mac, 2, 0.1))
            .held(mac, holds(&[LOGIN], true))
            .online(mac)
            .build();
        let mut reserved = Reserved::default();
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Ok(Target::Machine(mac))
        );
        let mut copy = reserved.counting();
        assert_eq!(copy.on(mac), reserved.on(mac), "the copy counts the same");
        // Two sessions sampled and the original's one held: the copy has room for one more.
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut copy),
            Ok(Target::Machine(mac))
        );
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut copy),
            Err(vec!["mac: sessions 4 at limit 4".to_owned()])
        );
        assert_eq!(
            reserved.on(mac),
            1,
            "the copy's pick holds nothing in the original"
        );
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Ok(Target::Machine(mac))
        );
    }

    #[test]
    fn a_counting_copy_of_a_sharing_reserved_counts_what_its_shares_hold_and_holds_nothing() {
        let (mac, _, settings) = two();
        let view = StoreView::builder()
            .sample(sample(mac, 2, 0.1))
            .held(mac, holds(&[LOGIN], true))
            .online(mac)
            .build();
        let book = Book::default();
        let mut reserved = Reserved::sharing(&book);
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved.counting()),
            Ok(Target::Machine(mac))
        );
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Ok(Target::Machine(mac))
        );
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved.counting()),
            Ok(Target::Machine(mac))
        );
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Ok(Target::Machine(mac))
        );
        // Two sessions sampled and two held: the copy counts them all.
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved.counting()),
            Err(vec!["mac: sessions 4 at limit 4".to_owned()])
        );
        let state = book.state.lock().unwrap();
        assert_eq!(
            state.0.get(&mac),
            Some(&2),
            "only the original's picks are held"
        );
        assert_eq!(state.1, vec![false, true, false, true, false]);
    }

    #[test]
    fn a_refused_claim_reserves_nothing() {
        let (mac, vps, settings) = two();
        let full = StoreView::builder()
            .sample(sample(mac, 4, 0.1))
            .held(mac, holds(&[LOGIN], true))
            .online(mac)
            .build();
        let mut reserved = Reserved::default();
        assert!(place_run(&full, &settings, LOGIN, &mut reserved).is_err());
        assert_eq!(reserved, Reserved::default());

        let view = StoreView::builder()
            .sample(sample(mac, 3, 0.1))
            .sample(sample(vps, 0, 0.5))
            .held(mac, holds(&[LOGIN], true))
            .held(vps, holds(&[LOGIN], true))
            .online(mac)
            .online(vps)
            .build();
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Ok(Target::Machine(mac))
        );
    }

    #[test]
    fn a_gate_is_placed_on_a_machine_at_its_session_limit() {
        let (mac, _, settings) = two();
        let view = StoreView::builder()
            .sample(sample(mac, 4, 0.1))
            .held(mac, holds(&[LOGIN], true))
            .online(mac)
            .build();
        let mut reserved = Reserved::default();
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Err(vec!["mac: sessions 4 at limit 4".to_owned()])
        );
        assert_eq!(
            place_gate(&view, &settings, LOGIN, false),
            Ok(Target::Machine(mac))
        );
    }

    /// `settings` with `machine` paused: a session limit of 0.
    fn paused(mut settings: SharedSettings, machine: MachineId) -> SharedSettings {
        settings.limits.get_mut(&machine).unwrap().max_sessions = 0;
        settings
    }

    #[test]
    fn a_paused_machine_gets_no_run_from_place_run_or_place_claim() {
        let (mac, vps, settings) = two();
        let settings = paused(settings, mac);
        // The paused machine is the idler one, so only the pause keeps the run off it.
        let view = StoreView::builder()
            .sample(sample(mac, 0, 0.1))
            .sample(sample(vps, 3, 0.9))
            .held(mac, holds(&[LOGIN], true))
            .held(vps, holds(&[LOGIN], true))
            .online(mac)
            .online(vps)
            .build();
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut Reserved::default()),
            Ok(Target::Machine(vps))
        );
        assert_eq!(
            place_claim(
                &view,
                &settings,
                LOGIN,
                &mut Reserved::default(),
                &[],
                &[],
                Work::Fresh
            ),
            Ok(Target::Machine(vps))
        );

        let alone = StoreView::builder()
            .sample(sample(mac, 0, 0.1))
            .held(mac, holds(&[LOGIN], true))
            .online(mac)
            .build();
        let mut reserved = Reserved::default();
        assert_eq!(
            place_run(&alone, &settings, LOGIN, &mut reserved),
            Err(vec!["mac: sessions 0 at limit 0".to_owned()])
        );
        assert_eq!(
            place_claim(
                &alone,
                &settings,
                LOGIN,
                &mut reserved,
                &[],
                &[],
                Work::Fresh
            )
            .map_err(|r| r.reasons),
            Err(vec!["mac: sessions 0 at limit 0".to_owned()])
        );
        assert_eq!(reserved, Reserved::default());
    }

    #[test]
    fn a_gate_still_goes_to_a_paused_machine() {
        let (mac, _, settings) = two();
        let settings = paused(settings, mac);
        // A run already on it carries on: its session is counted, and the gate is placed anyway.
        let view = StoreView::builder()
            .sample(sample(mac, 1, 0.1))
            .held(mac, holds(&[LOGIN], true))
            .online(mac)
            .build();
        assert_eq!(
            place_gate(&view, &settings, LOGIN, false),
            Ok(Target::Machine(mac))
        );
    }

    #[test]
    fn a_gate_still_keeps_to_the_load_and_disk_limits() {
        let (mac, vps, settings) = two();
        let mut low_disk = sample(vps, 5, 0.1);
        low_disk.body.free_data_volume = Bytes(1_000_000_000);
        let view = StoreView::builder()
            .sample(sample(mac, 5, 1.5))
            .sample(low_disk)
            .held(mac, holds(&[LOGIN], true))
            .held(vps, holds(&[LOGIN], true))
            .online(mac)
            .online(vps)
            .build();
        assert_eq!(
            place_gate(&view, &settings, LOGIN, false).map_err(|r| r.reasons),
            Err(vec![
                "mac: load 1.5 over limit 1.0".to_owned(),
                "vps: free disk 1.0 GB under limit 10.0 GB".to_owned(),
            ])
        );
    }

    #[test]
    fn the_newest_sample_of_a_machine_is_the_one_read() {
        let (mac, vps, settings) = two();
        let mut newer = sample(mac, 4, 0.1);
        newer.version = 9;
        let view = StoreView::builder()
            .sample(sample(mac, 0, 0.1))
            .sample(newer)
            .sample(sample(vps, 0, 0.5))
            .held(mac, holds(&[LOGIN], true))
            .held(vps, holds(&[LOGIN], true))
            .online(mac)
            .online(vps)
            .build();
        let mut reserved = Reserved::default();
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Ok(Target::Machine(vps))
        );

        // The same samples with the newer one held first: the version decides, not the order.
        let mut newer = sample(mac, 4, 0.1);
        newer.version = 9;
        let view = StoreView::builder()
            .sample(newer)
            .sample(sample(mac, 0, 0.1))
            .sample(sample(vps, 0, 0.5))
            .held(mac, holds(&[LOGIN], true))
            .held(vps, holds(&[LOGIN], true))
            .online(mac)
            .online(vps)
            .build();
        let mut reserved = Reserved::default();
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Ok(Target::Machine(vps))
        );
    }

    #[test]
    fn a_machine_whose_sample_was_removed_is_not_picked() {
        let (mac, vps, settings) = two();
        let mut removed = sample(mac, 0, 0.1);
        removed.version = 9;
        removed.deleted = true;
        let view = StoreView::builder()
            .sample(sample(mac, 0, 0.1))
            .sample(removed)
            .sample(sample(vps, 0, 0.5))
            .held(mac, holds(&[LOGIN], true))
            .held(vps, holds(&[LOGIN], true))
            .online(mac)
            .online(vps)
            .build();
        let mut reserved = Reserved::default();
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Ok(Target::Machine(vps))
        );
    }

    #[test]
    fn a_machine_the_settings_do_not_name_is_named_by_its_id() {
        let mac = MachineId::random();
        let view = StoreView::builder()
            .sample(sample(mac, 0, 0.1))
            .held(mac, holds(&[], true))
            .online(mac)
            .build();
        let mut reserved = Reserved::default();
        assert_eq!(
            place_run(&view, &SharedSettings::default(), LOGIN, &mut reserved),
            Err(vec![format!("{mac}: no token for rawphp")])
        );
    }

    #[test]
    fn with_no_machine_there_is_no_pick_and_no_reason() {
        let mut reserved = Reserved::default();
        assert_eq!(
            place_run(
                &StoreView::default(),
                &SharedSettings::default(),
                LOGIN,
                &mut reserved
            ),
            Err(vec![])
        );
    }

    #[test]
    fn a_machine_that_holds_the_login_among_others_is_picked() {
        let (mac, _, settings) = two();
        let view = StoreView::builder()
            .sample(sample(mac, 0, 0.1))
            .held(mac, holds(&["someone-else", LOGIN], true))
            .online(mac)
            .build();
        let mut reserved = Reserved::default();
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Ok(Target::Machine(mac))
        );
        assert_eq!(
            place_gate(&view, &settings, LOGIN, false),
            Ok(Target::Machine(mac))
        );
    }

    #[test]
    fn a_login_that_only_begins_with_the_projects_is_no_token_for_it() {
        let (mac, _, settings) = two();
        let view = StoreView::builder()
            .sample(sample(mac, 0, 0.1))
            .held(mac, holds(&["rawphp-ci"], true))
            .online(mac)
            .build();
        let mut reserved = Reserved::default();
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Err(vec!["mac: no token for rawphp".to_owned()])
        );
    }

    #[test]
    fn an_offline_machine_is_said_to_be_offline_whatever_it_last_said_it_holds() {
        let (mac, vps, settings) = two();
        let view = StoreView::builder()
            .sample(sample(mac, 0, 0.1))
            .sample(sample(vps, 0, 0.1))
            .held(mac, holds(&["someone-else"], false))
            .build();
        let mut reserved = Reserved::default();
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Err(vec!["mac: offline".to_owned(), "vps: offline".to_owned()])
        );
    }

    #[test]
    fn the_reasons_come_in_the_order_of_the_samples() {
        // Ids that sort the other way from the samples, so an order by id would show.
        let mac = MachineId(uuid::Uuid::from_u128(2));
        let vps = MachineId(uuid::Uuid::from_u128(1));
        let settings = settings(&[(mac, "mac"), (vps, "vps")]);
        let view = StoreView::builder()
            .sample(sample(mac, 4, 0.1))
            .sample(sample(vps, 0, 0.1))
            .held(mac, holds(&[LOGIN], true))
            .held(vps, holds(&["someone-else"], true))
            .online(mac)
            .online(vps)
            .build();
        let mut reserved = Reserved::default();
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Err(vec![
                "mac: sessions 4 at limit 4".to_owned(),
                "vps: no token for rawphp".to_owned(),
            ])
        );
    }

    #[test]
    fn a_run_held_on_a_machine_counts_it_one_session_fuller() {
        let (mac, vps, settings) = two();
        // A run placed on the mac in an earlier pass, or by another project's pass, whose
        // session no sample counts yet.
        let mut reserved = Reserved::default();
        reserved.hold(mac);
        let view = StoreView::builder()
            .sample(sample(mac, 3, 0.1))
            .sample(sample(vps, 0, 0.5))
            .held(mac, holds(&[LOGIN], true))
            .held(vps, holds(&[LOGIN], true))
            .online(mac)
            .online(vps)
            .build();
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Ok(Target::Machine(vps))
        );

        let mut reserved = Reserved::default();
        reserved.hold(mac);
        let alone = StoreView::builder()
            .sample(sample(mac, 3, 0.1))
            .held(mac, holds(&[LOGIN], true))
            .online(mac)
            .build();
        assert_eq!(
            place_run(&alone, &settings, LOGIN, &mut reserved),
            Err(vec!["mac: sessions 4 at limit 4".to_owned()])
        );
    }

    #[test]
    fn runs_held_and_placed_on_one_machine_add_up() {
        let (mac, vps, settings) = two();
        let alone = StoreView::builder()
            .sample(sample(mac, 1, 0.1))
            .held(mac, holds(&[LOGIN], true))
            .online(mac)
            .build();
        // Two runs held on the mac at 1 of 4 sessions leave it one: the next claim takes it,
        // and the one after finds it full.
        let mut reserved = Reserved::default();
        reserved.hold(mac);
        reserved.hold(mac);
        assert_eq!(
            place_run(&alone, &settings, LOGIN, &mut reserved),
            Ok(Target::Machine(mac))
        );
        assert_eq!(
            place_run(&alone, &settings, LOGIN, &mut reserved),
            Err(vec!["mac: sessions 4 at limit 4".to_owned()])
        );

        // Two claims placed in one pass add up the same way.
        let view = StoreView::builder()
            .sample(sample(mac, 2, 0.1))
            .sample(sample(vps, 0, 0.5))
            .held(mac, holds(&[LOGIN], true))
            .held(vps, holds(&[LOGIN], true))
            .online(mac)
            .online(vps)
            .build();
        let mut reserved = Reserved::default();
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Ok(Target::Machine(mac))
        );
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Ok(Target::Machine(mac))
        );
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Ok(Target::Machine(vps))
        );
    }

    #[test]
    fn runs_held_on_one_machine_leave_another_as_full_as_its_sample() {
        let (mac, vps, settings) = two();
        // The vps has one session free and the lower load; the runs held are on the mac.
        let mut reserved = Reserved::default();
        reserved.hold(mac);
        reserved.hold(mac);
        let view = StoreView::builder()
            .sample(sample(mac, 0, 0.5))
            .sample(sample(vps, 3, 0.1))
            .held(mac, holds(&[LOGIN], true))
            .held(vps, holds(&[LOGIN], true))
            .online(mac)
            .online(vps)
            .build();
        assert_eq!(
            place_run(&view, &settings, LOGIN, &mut reserved),
            Ok(Target::Machine(vps))
        );
    }

    fn run(issue: u64, state: Option<State>, confirmed: bool, pr_reported: bool) -> RunInfo {
        RunInfo {
            id: RunId::new("acme/app", issue, 1).expect("a legal repo"),
            state,
            unreadable: false,
            confirmed,
            session: confirmed,
            pr_reported,
            base: None,
        }
    }

    #[test]
    fn a_run_slot_is_held_as_holds_slot_counts() {
        let settings = FactorySettings {
            max_runs: 4,
            ..FactorySettings::default()
        };
        let mut unreadable = run(5, None, false, false);
        unreadable.unreadable = true;
        let runs = [
            // Holds one: building.
            run(1, Some(State::Building), true, false),
            // Holds none: waiting on its pull request.
            run(2, Some(State::PrOpen), true, false),
            // Holds none: reported, waiting for the gate.
            run(3, Some(State::Building), true, true),
            // Holds none: never confirmed.
            run(4, Some(State::Triage), false, false),
            // Holds one: its events cannot be read.
            unreadable,
        ];
        assert_eq!(slots(&runs, 0, &settings).runs_free, 2);
    }

    #[test]
    fn a_gate_slot_is_held_by_each_gate_running() {
        let settings = FactorySettings {
            max_gates: 2,
            ..FactorySettings::default()
        };
        assert_eq!(
            slots(&[], 0, &settings),
            Slots {
                runs_free: 3,
                gates_free: 2
            }
        );
        assert_eq!(slots(&[], 1, &settings).gates_free, 1);
    }

    #[test]
    fn more_held_than_the_limit_leaves_none_free() {
        let settings = FactorySettings {
            max_runs: 1,
            max_gates: 1,
            ..FactorySettings::default()
        };
        let runs = [
            run(1, Some(State::Building), true, false),
            run(2, Some(State::Triage), true, false),
        ];
        assert_eq!(
            slots(&runs, 3, &settings),
            Slots {
                runs_free: 0,
                gates_free: 0
            }
        );
    }

    /// `settings` with a factory on for each of `logins`.
    fn with_factories(mut settings: SharedSettings, logins: &[&str]) -> SharedSettings {
        for (n, login) in logins.iter().enumerate() {
            settings.project_factory.insert(
                foundry_proto::ids::ProjectId(uuid::Uuid::from_u128(n as u128 + 1)),
                foundry_proto::factory::ProjectFactory {
                    on: true,
                    logins: vec![(*login).to_owned()],
                    ..Default::default()
                },
            );
        }
        settings
    }

    fn kept(login: &str, name: &str) -> Kept {
        Kept {
            project: ProjectId::random(),
            login: login.to_owned(),
            name: name.to_owned(),
            machines: BTreeSet::new(),
            only_where_heard: false,
            builder: String::new(),
        }
    }

    #[test]
    fn a_run_goes_to_the_narrowest_machine_that_passes_every_limit() {
        let (mac, vps, settings) = two();
        let settings = with_factories(settings, &["tomkaczocha", "rawphp"]);
        // The mac holds only the one login and is the busier; the vps holds both.
        let view = StoreView::builder()
            .sample(sample(mac, 1, 0.6))
            .sample(sample(vps, 0, 0.1))
            .held(mac, holds(&["tomkaczocha"], true))
            .held(vps, holds(&["tomkaczocha", "rawphp"], true))
            .online(mac)
            .online(vps)
            .build();
        let mut reserved = Reserved::default();
        assert_eq!(
            place_run(&view, &settings, "tomkaczocha", &mut reserved),
            Ok(Target::Machine(mac))
        );
        // A gate keeps today's order: the lowest load.
        assert_eq!(
            place_gate(&view, &settings, "tomkaczocha", false),
            Ok(Target::Machine(vps))
        );
    }

    #[test]
    fn a_machine_over_a_limit_is_not_preferred_for_being_narrow() {
        let (mac, vps, settings) = two();
        let settings = with_factories(settings, &["tomkaczocha", "rawphp"]);
        let view = StoreView::builder()
            .sample(sample(mac, 4, 0.1))
            .sample(sample(vps, 0, 0.1))
            .held(mac, holds(&["tomkaczocha"], true))
            .held(vps, holds(&["tomkaczocha", "rawphp"], true))
            .online(mac)
            .online(vps)
            .build();
        assert_eq!(
            place_run(&view, &settings, "tomkaczocha", &mut Reserved::default()),
            Ok(Target::Machine(vps))
        );
    }

    #[test]
    fn a_machine_kept_for_a_stronger_project_is_refused_and_another_is_picked() {
        let (mac, vps, settings) = two();
        let view = StoreView::builder()
            .sample(sample(mac, 0, 0.1))
            .sample(sample(vps, 2, 0.8))
            .held(mac, holds(&[LOGIN, "other"], true))
            .held(vps, holds(&[LOGIN], true))
            .online(mac)
            .online(vps)
            .build();
        let keep = [kept("other", "alpha")];
        let mut reserved = Reserved::default();
        assert_eq!(
            place_claim(
                &view,
                &settings,
                LOGIN,
                &mut reserved,
                &keep,
                &[],
                Work::Fresh
            )
            .map_err(|r| r.reasons),
            Ok(Target::Machine(vps))
        );
        // Both kept: each is refused with the project it is kept for, in the samples' order.
        let both = StoreView::builder()
            .sample(sample(mac, 0, 0.1))
            .sample(sample(vps, 2, 0.8))
            .held(mac, holds(&[LOGIN, "other", "third"], true))
            .held(vps, holds(&[LOGIN, "other"], true))
            .online(mac)
            .online(vps)
            .build();
        let keep = [kept("other", "alpha"), kept("third", "beta")];
        let mut reserved = Reserved::default();
        assert_eq!(
            place_claim(
                &both,
                &settings,
                LOGIN,
                &mut reserved,
                &keep,
                &[],
                Work::Fresh
            )
            .map_err(|r| r.reasons),
            Err(vec![
                "mac: kept for alpha, beta".to_owned(),
                "vps: kept for alpha".to_owned()
            ])
        );
        assert_eq!(reserved, Reserved::default());
        // Nothing kept is today's pick.
        assert_eq!(
            place_claim(
                &both,
                &settings,
                LOGIN,
                &mut reserved,
                &[],
                &[],
                Work::Fresh
            )
            .map_err(|r| r.reasons),
            place_run(&both, &settings, LOGIN, &mut Reserved::default())
        );
    }

    #[test]
    fn a_kept_machine_is_refused_as_kept_whether_or_not_it_is_over_a_limit() {
        let (mac, vps, settings) = two();
        let view = StoreView::builder()
            .sample(sample(mac, 4, 0.1))
            .sample(sample(vps, 0, 0.5))
            .held(mac, holds(&[LOGIN, "other"], true))
            .held(vps, holds(&[LOGIN, "other"], true))
            .online(mac)
            .online(vps)
            .build();
        let keep = [kept("other", "alpha")];
        let refused = place_claim(
            &view,
            &settings,
            LOGIN,
            &mut Reserved::default(),
            &keep,
            &[],
            Work::Fresh,
        )
        .unwrap_err();
        assert_eq!(
            refused.reasons,
            vec![
                "mac: kept for alpha".to_owned(),
                "vps: kept for alpha".to_owned()
            ]
        );
        // Named once, though kept on two machines, and every refusal was a kept one.
        assert_eq!(refused.kept_for, vec!["alpha".to_owned()]);
        assert!(refused.all_kept);
    }

    #[test]
    fn a_machine_with_no_token_keeps_that_reason_and_is_not_kept_for() {
        let (mac, vps, settings) = two();
        let view = StoreView::builder()
            .sample(sample(mac, 0, 0.1))
            .sample(sample(vps, 0, 0.5))
            .held(mac, holds(&["other"], true))
            .held(vps, holds(&[LOGIN, "other"], true))
            .online(mac)
            .online(vps)
            .build();
        let keep = [kept("other", "alpha")];
        let refused = place_claim(
            &view,
            &settings,
            LOGIN,
            &mut Reserved::default(),
            &keep,
            &[],
            Work::Fresh,
        )
        .unwrap_err();
        assert_eq!(
            refused.reasons,
            vec![
                "mac: no token for rawphp".to_owned(),
                "vps: kept for alpha".to_owned()
            ]
        );
        assert_eq!(refused.kept_for, vec!["alpha".to_owned()]);
        assert!(!refused.all_kept, "one refusal was for something else");
    }

    #[test]
    fn a_refusal_with_nothing_kept_is_not_all_kept() {
        let (mac, _, settings) = two();
        let view = StoreView::builder().sample(sample(mac, 0, 0.1)).build();
        let refused = place_claim(
            &view,
            &settings,
            LOGIN,
            &mut Reserved::default(),
            &[],
            &[],
            Work::Fresh,
        )
        .unwrap_err();
        assert!(refused.kept_for.is_empty());
        assert!(!refused.all_kept);
        let none = StoreView::builder().build();
        let refused = place_claim(
            &none,
            &settings,
            LOGIN,
            &mut Reserved::default(),
            &[],
            &[],
            Work::Fresh,
        )
        .unwrap_err();
        assert!(refused.reasons.is_empty());
        assert!(
            !refused.all_kept,
            "no refusal at all is not every refusal kept"
        );
    }

    #[test]
    fn every_login_of_a_project_with_two_makes_a_machine_wider() {
        let (mac, vps, mut settings) = two();
        settings.project_factory.insert(
            foundry_proto::ids::ProjectId(uuid::Uuid::from_u128(1)),
            foundry_proto::factory::ProjectFactory {
                on: true,
                logins: vec!["tomkaczocha".to_owned(), "rawphp".to_owned()],
                ..Default::default()
            },
        );
        // The vps holds both of the project's logins and the mac one: the mac is the narrower
        // though it is the busier, as when two projects name one login each.
        let view = StoreView::builder()
            .sample(sample(mac, 1, 0.6))
            .sample(sample(vps, 0, 0.1))
            .held(mac, holds(&["tomkaczocha"], true))
            .held(vps, holds(&["tomkaczocha", "rawphp"], true))
            .online(mac)
            .online(vps)
            .build();
        assert_eq!(
            place_run(&view, &settings, "tomkaczocha", &mut Reserved::default()),
            Ok(Target::Machine(mac))
        );
    }

    #[test]
    fn a_login_of_a_project_whose_factory_is_off_does_not_make_a_machine_wider() {
        let (mac, vps, settings) = two();
        let mut settings = with_factories(settings, &["tomkaczocha"]);
        settings.project_factory.insert(
            foundry_proto::ids::ProjectId(uuid::Uuid::from_u128(99)),
            foundry_proto::factory::ProjectFactory {
                on: false,
                logins: vec!["rawphp".to_owned()],
                ..Default::default()
            },
        );
        // Both are as narrow as each other for a run, so the lower load decides.
        let view = StoreView::builder()
            .sample(sample(mac, 1, 0.6))
            .sample(sample(vps, 0, 0.1))
            .held(mac, holds(&["tomkaczocha"], true))
            .held(vps, holds(&["tomkaczocha", "rawphp"], true))
            .online(mac)
            .online(vps)
            .build();
        assert_eq!(
            place_run(&view, &settings, "tomkaczocha", &mut Reserved::default()),
            Ok(Target::Machine(vps))
        );
    }

    mod built_in_review {
        use super::*;
        use foundry_proto::messages::BUILT_IN_REVIEW_SINCE;

        fn with(mut settings: SharedSettings, built_in: bool) -> SharedSettings {
            settings.review_gate.built_in = built_in;
            settings
        }

        fn placed(view: &StoreView, settings: &SharedSettings) -> Result<Target, Vec<String>> {
            let who = For::project(LOGIN, settings, ProjectId::random());
            place_gate(view, settings, who, true).map_err(|refused| refused.reasons)
        }

        #[test]
        fn a_free_machine_without_review_gate_takes_a_review_only_with_the_built_in_one_on() {
            let (mac, view, settings) = one_machine(plain());
            assert_eq!(
                placed(&view, &with(settings.clone(), true)),
                Ok(Target::Machine(mac))
            );
            assert_eq!(
                placed(&view, &with(settings, false)),
                Err(vec!["mac: no review-gate".to_owned()])
            );
        }

        #[test]
        fn a_review_goes_to_the_free_machine_whichever_has_review_gate() {
            let (mac, vps, settings) = two();
            let view = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .sample(sample(vps, 0, 0.5))
                .held(mac, plain())
                .held(
                    vps,
                    MachineHeld {
                        review: true,
                        ..plain()
                    },
                )
                .online(mac)
                .online(vps)
                .speaks(mac, PROTOCOL)
                .speaks(vps, PROTOCOL)
                .build();
            assert_eq!(
                placed(&view, &with(settings.clone(), true)),
                Ok(Target::Machine(mac))
            );
            assert_eq!(
                placed(&view, &with(settings, false)),
                Ok(Target::Machine(vps))
            );
        }

        #[test]
        fn a_built_in_review_goes_to_no_machine_older_than_it_or_at_its_gate_slots() {
            let (mac, _, settings) = two();
            let on = with(settings, true);
            let old = one(mac, 0, plain(), BUILT_IN_REVIEW_SINCE - 1);
            assert_eq!(
                placed(&old, &on),
                Err(vec![format!(
                    "mac: speaks protocol {}, below BUILT_IN_REVIEW_SINCE",
                    BUILT_IN_REVIEW_SINCE - 1
                )])
            );
            let now = one(mac, 0, plain(), BUILT_IN_REVIEW_SINCE);
            let who = || For::project(LOGIN, &on, ProjectId::random());
            let full = place_check(
                &now,
                &on,
                who(),
                Need::GateSession,
                &|_| u32::MAX,
                &ForGates::default(),
            );
            assert!(full.is_err());
            assert!(placed(&now, &paused(on.clone(), mac)).is_err());
        }
    }

    mod gate_session {
        use super::*;
        use foundry_proto::messages::{
            CREATE_LOGIN_SINCE, GATE_SESSION_SINCE, REVIEW_SESSION_SINCE, SANDBOX_SINCE,
        };

        fn reviewing() -> MachineHeld {
            MachineHeld {
                review: true,
                ..holds(&[LOGIN], false)
            }
        }

        #[test]
        fn with_review_gate_a_gate_needs_review_gate_and_no_factory_build_skill() {
            let (mac, vps, settings) = two();
            let view = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .sample(sample(vps, 0, 0.5))
                .held(mac, holds(&[LOGIN], true))
                .held(vps, reviewing())
                .online(mac)
                .online(vps)
                .speaks(mac, SANDBOX_SINCE)
                .speaks(vps, SANDBOX_SINCE)
                .build();
            assert_eq!(
                place_gate(&view, &settings, LOGIN, true),
                Ok(Target::Machine(vps))
            );
            assert_eq!(
                place_gate(&view, &settings, LOGIN, false),
                Ok(Target::Machine(mac))
            );
        }

        #[test]
        fn with_review_gate_a_gate_takes_a_machine_at_its_session_limit_but_no_paused_one() {
            let (mac, _, settings) = two();
            let full = StoreView::builder()
                .sample(sample(mac, 4, 0.1))
                .held(mac, reviewing())
                .online(mac)
                .speaks(mac, SANDBOX_SINCE)
                .build();
            assert_eq!(
                place_gate(&full, &settings, LOGIN, true),
                Ok(Target::Machine(mac))
            );
            let free = StoreView::builder()
                .sample(sample(mac, 3, 0.1))
                .held(mac, reviewing())
                .online(mac)
                .speaks(mac, SANDBOX_SINCE)
                .build();
            assert_eq!(
                place_gate(&free, &settings, LOGIN, true),
                Ok(Target::Machine(mac))
            );
            assert!(place_gate(&free, &paused(settings.clone(), mac), LOGIN, true).is_err());
            assert_eq!(
                place_gate(&free, &paused(settings, mac), LOGIN, false).map_err(|r| r.reasons),
                Err(vec![
                    "mac: no factory-build skill; see docs/install.md".to_owned()
                ])
            );
        }

        #[test]
        fn with_review_gate_a_gate_goes_to_no_machine_older_than_gate_session_since() {
            let (_, vps, settings) = two();
            let view = |speaks: Option<u16>| {
                let view = StoreView::builder()
                    .sample(sample(vps, 0, 0.1))
                    .held(vps, reviewing())
                    .online(vps);
                match speaks {
                    Some(speaks) => view.speaks(vps, speaks),
                    None => view.protocol_unknown(vps),
                }
                .build()
            };
            assert_eq!(
                place_gate(&view(Some(GATE_SESSION_SINCE - 1)), &settings, LOGIN, true)
                    .map_err(|r| r.reasons),
                Err(vec![format!(
                    "vps: speaks protocol {0}, below SANDBOX_SINCE, speaks protocol {0}, below GATE_SESSION_SINCE",
                    GATE_SESSION_SINCE - 1
                )])
            );
            assert_eq!(
                place_gate(&view(None), &settings, LOGIN, true).map_err(|r| r.reasons),
                Err(vec![
                    "vps: its protocol is not known, so it may be below SANDBOX_SINCE, its protocol is not known, so it may be below GATE_SESSION_SINCE"
                        .to_owned()
                ])
            );
            assert_eq!(
                place_gate(&view(Some(SANDBOX_SINCE)), &settings, LOGIN, true),
                Ok(Target::Machine(vps))
            );
        }

        #[test]
        fn with_review_gate_a_gate_goes_to_no_machine_older_than_create_login_since() {
            let (_, vps, settings) = two();
            let view = StoreView::builder()
                .sample(sample(vps, 0, 0.1))
                .held(vps, reviewing())
                .online(vps)
                .speaks(vps, CREATE_LOGIN_SINCE - 1)
                .build();
            assert_eq!(
                place_gate(&view, &settings, LOGIN, true).map_err(|r| r.reasons),
                Err(vec![format!(
                    "vps: speaks protocol {0}, below SANDBOX_SINCE, speaks protocol {0}, below CREATE_LOGIN_SINCE",
                    CREATE_LOGIN_SINCE - 1
                )])
            );
        }

        #[test]
        fn with_review_gate_a_gate_goes_to_no_machine_older_than_review_session_since() {
            let (_, vps, settings) = two();
            let view = StoreView::builder()
                .sample(sample(vps, 0, 0.1))
                .held(vps, reviewing())
                .online(vps)
                .speaks(vps, REVIEW_SESSION_SINCE - 1)
                .build();
            assert_eq!(
                place_gate(&view, &settings, LOGIN, true).map_err(|r| r.reasons),
                Err(vec![format!(
                    "vps: speaks protocol {0}, below SANDBOX_SINCE, speaks protocol {0}, below REVIEW_SESSION_SINCE",
                    REVIEW_SESSION_SINCE - 1
                )])
            );
        }

        #[test]
        fn with_review_gate_a_gate_lists_each_machine_it_refused() {
            let (mac, vps, settings) = two();
            let view = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .sample(sample(vps, 4, 1.5))
                .held(mac, holds(&[LOGIN], true))
                .held(vps, reviewing())
                .online(mac)
                .online(vps)
                .speaks(mac, SANDBOX_SINCE)
                .speaks(vps, SANDBOX_SINCE)
                .build();
            assert_eq!(
                place_gate(&view, &settings, LOGIN, true).map_err(|r| r.reasons),
                Err(vec![
                    "mac: no review-gate".to_owned(),
                    "vps: load 1.5 over limit 1.0".to_owned(),
                ])
            );
        }
    }

    mod compiles_waiting {
        use super::*;
        use foundry_proto::messages::PROTOCOL;

        fn view(vps: MachineId, secs: u64) -> StoreView {
            let mut sample = sample(vps, 0, 0.1);
            sample.body.compiles_waiting = 2;
            sample.body.longest_wait_secs = secs;
            StoreView::builder()
                .sample(sample)
                .held(
                    vps,
                    MachineHeld {
                        review: true,
                        ..holds(&[LOGIN], true)
                    },
                )
                .speaks(vps, PROTOCOL)
                .online(vps)
                .build()
        }

        fn claim(view: &StoreView, work: Work) -> Result<Target, Refused> {
            let vps = view.samples()[0].owner;
            let mut settings = settings(&[(vps, "vps")]);
            settings.limits.clear();
            place_claim(
                view,
                &settings,
                LOGIN,
                &mut Reserved::default(),
                &[],
                &[],
                work,
            )
        }

        #[test]
        fn a_minute_of_waiting_is_busy_for_a_fresh_claim_only() {
            let vps = MachineId::random();
            assert_eq!(claim(&view(vps, 59), Work::Fresh), Ok(Target::Machine(vps)));
            let refused = claim(&view(vps, 60), Work::Fresh).unwrap_err();
            assert!(refused.busy);
            assert_eq!(refused.reasons, ["vps: 2 compiles wait for memory"]);
            assert_eq!(
                claim(&view(vps, 600), Work::Other),
                Ok(Target::Machine(vps))
            );
        }

        #[test]
        fn a_paused_machine_and_one_where_compiles_wait_are_paused_and_busy() {
            let [mac, vps] = [MachineId::random(), MachineId::random()];
            let mut waiting = sample(vps, 0, 0.1);
            waiting.body.compiles_waiting = 2;
            waiting.body.longest_wait_secs = 60;
            let held = || MachineHeld {
                review: true,
                ..holds(&[LOGIN], true)
            };
            let view = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .sample(waiting)
                .held(mac, held())
                .held(vps, held())
                .speaks(mac, PROTOCOL)
                .speaks(vps, PROTOCOL)
                .online(mac)
                .online(vps)
                .build();
            let mut settings = settings(&[(mac, "mac"), (vps, "vps")]);
            settings.paused.insert(mac);
            let refused = place_claim(
                &view,
                &settings,
                LOGIN,
                &mut Reserved::default(),
                &[],
                &[],
                Work::Fresh,
            )
            .unwrap_err();
            assert!(refused.paused);
            assert!(refused.busy);
            assert_eq!(
                refused.reasons.iter().collect::<BTreeSet<_>>(),
                BTreeSet::from([
                    &"mac: paused".to_owned(),
                    &"vps: 2 compiles wait for memory".to_owned(),
                ])
            );
        }

        #[test]
        fn a_gate_a_review_a_council_an_arbiter_and_a_director_are_still_placed() {
            let vps = MachineId::random();
            let view = view(vps, 600);
            for need in [
                Need::Gate,
                Need::GateSession,
                Need::Council,
                Need::Arbiter,
                Need::Director,
            ] {
                assert_eq!(
                    place_check(
                        &view,
                        &settings(&[(vps, "vps")]),
                        LOGIN,
                        need,
                        &|_| 0,
                        &ForGates::default()
                    ),
                    Ok(vps),
                    "{need:?}"
                );
            }
        }
    }

    mod busy_refusals {
        use super::*;
        use foundry_proto::messages::SANDBOX_SINCE;

        fn reviewing() -> MachineHeld {
            MachineHeld {
                review: true,
                ..holds(&[LOGIN], true)
            }
        }

        fn short_of_disk(owner: MachineId, sessions: u32) -> Record<MachineSample> {
            let mut sample = sample(owner, sessions, 0.1);
            sample.body.free_data_volume = Bytes(1_000);
            sample
        }

        fn one(
            sample: Record<MachineSample>,
            held: MachineHeld,
            online: bool,
        ) -> (StoreView, SharedSettings) {
            let owner = sample.owner;
            let view = StoreView::builder()
                .sample(sample)
                .held(owner, held)
                .speaks(owner, SANDBOX_SINCE);
            let view = if online { view.online(owner) } else { view };
            (view.build(), settings(&[(owner, "vps")]))
        }

        #[test]
        fn a_machine_at_its_session_limit_is_only_busy_for_a_claim() {
            let vps = MachineId::random();
            let (view, settings) = one(sample(vps, 4, 0.1), reviewing(), true);
            let refused = place_claim(
                &view,
                &settings,
                LOGIN,
                &mut Reserved::default(),
                &[],
                &[],
                Work::Fresh,
            )
            .unwrap_err();
            assert!(refused.busy);
            assert_eq!(refused.reasons, vec!["vps: sessions 4 at limit 4"]);
            assert_eq!(
                place_gate(&view, &settings, LOGIN, true),
                Ok(Target::Machine(vps))
            );
        }

        #[test]
        fn a_machine_at_its_load_limit_is_only_busy_for_a_gate() {
            let vps = MachineId::random();
            let (view, settings) = one(sample(vps, 0, 1.5), reviewing(), true);
            for refused in [
                place_gate(&view, &settings, LOGIN, false).unwrap_err(),
                place_gate(&view, &settings, LOGIN, true).unwrap_err(),
            ] {
                assert!(refused.busy);
                assert_eq!(refused.reasons, vec!["vps: load 1.5 over limit 1.0"]);
            }
        }

        #[test]
        fn a_machine_at_its_session_and_load_limits_is_only_busy() {
            let vps = MachineId::random();
            let (view, settings) = one(sample(vps, 4, 1.5), reviewing(), true);
            let refused = place_claim(
                &view,
                &settings,
                LOGIN,
                &mut Reserved::default(),
                &[],
                &[],
                Work::Fresh,
            )
            .unwrap_err();
            assert!(refused.busy);
            assert_eq!(
                refused.reasons,
                vec!["vps: sessions 4 at limit 4, load 1.5 over limit 1.0"]
            );
            let refused = place_gate(&view, &settings, LOGIN, true).unwrap_err();
            assert!(refused.busy);
            assert_eq!(refused.reasons, vec!["vps: load 1.5 over limit 1.0"]);
        }

        #[test]
        fn a_machine_over_its_disk_limit_is_not_busy() {
            let vps = MachineId::random();
            let (view, settings) = one(short_of_disk(vps, 0), reviewing(), true);
            let refused = place_gate(&view, &settings, LOGIN, true).unwrap_err();
            assert!(!refused.busy);
            assert!(!place_gate(&view, &settings, LOGIN, false).unwrap_err().busy);
            assert_eq!(refused.reasons.len(), 1);
            assert!(refused.reasons[0].starts_with("vps: free disk"));
        }

        #[test]
        fn a_machine_at_its_session_limit_and_over_its_disk_limit_is_not_busy() {
            let vps = MachineId::random();
            let (view, settings) = one(short_of_disk(vps, 4), reviewing(), true);
            let refused = place_claim(
                &view,
                &settings,
                LOGIN,
                &mut Reserved::default(),
                &[],
                &[],
                Work::Fresh,
            )
            .unwrap_err();
            assert!(!refused.busy);
            assert!(refused.reasons[0].starts_with("vps: sessions 4 at limit 4, "));
            let refused = place_gate(&view, &settings, LOGIN, true).unwrap_err();
            assert!(!refused.busy);
            assert!(refused.reasons[0].starts_with("vps: free disk"));
        }

        #[test]
        fn a_fleet_with_no_review_gate_is_not_busy() {
            let vps = MachineId::random();
            let (view, settings) = one(sample(vps, 4, 0.1), holds(&[LOGIN], true), true);
            let refused = place_gate(&view, &settings, LOGIN, true).unwrap_err();
            assert!(!refused.busy);
            assert_eq!(refused.reasons, vec!["vps: no review-gate"]);
        }

        #[test]
        fn a_fleet_with_no_token_for_the_login_is_not_busy() {
            let vps = MachineId::random();
            let held = MachineHeld {
                review: true,
                ..holds(&["someone-else"], true)
            };
            let (view, settings) = one(sample(vps, 4, 0.1), held, true);
            assert!(!place_gate(&view, &settings, LOGIN, true).unwrap_err().busy);
            assert!(!place_gate(&view, &settings, LOGIN, false).unwrap_err().busy);
        }

        #[test]
        fn the_only_qualifying_machine_offline_is_not_busy() {
            let vps = MachineId::random();
            let (view, settings) = one(sample(vps, 4, 0.1), reviewing(), false);
            let refused = place_gate(&view, &settings, LOGIN, true).unwrap_err();
            assert!(!refused.busy);
        }

        #[test]
        fn a_machine_with_no_review_gate_beside_one_at_its_load_limit_is_busy() {
            let (mac, vps, settings) = two();
            let view = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .sample(sample(vps, 4, 1.5))
                .held(mac, holds(&[LOGIN], true))
                .held(vps, reviewing())
                .online(mac)
                .online(vps)
                .speaks(mac, SANDBOX_SINCE)
                .speaks(vps, SANDBOX_SINCE)
                .build();
            let refused = place_gate(&view, &settings, LOGIN, true).unwrap_err();
            assert!(refused.busy);
            assert_eq!(
                refused.reasons,
                vec!["mac: no review-gate", "vps: load 1.5 over limit 1.0"]
            );
        }

        #[test]
        fn a_busy_machine_beside_an_offline_one_is_busy() {
            let (mac, vps, settings) = two();
            let view = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .sample(sample(vps, 4, 1.5))
                .held(mac, reviewing())
                .held(vps, reviewing())
                .online(vps)
                .speaks(mac, SANDBOX_SINCE)
                .speaks(vps, SANDBOX_SINCE)
                .build();
            assert!(place_gate(&view, &settings, LOGIN, true).unwrap_err().busy);
        }

        #[test]
        fn a_busy_machine_beside_one_over_its_disk_limit_is_busy() {
            let (mac, vps, settings) = two();
            let view = StoreView::builder()
                .sample(short_of_disk(mac, 0))
                .sample(sample(vps, 4, 1.5))
                .held(mac, reviewing())
                .held(vps, reviewing())
                .online(mac)
                .online(vps)
                .speaks(mac, SANDBOX_SINCE)
                .speaks(vps, SANDBOX_SINCE)
                .build();
            let refused = place_gate(&view, &settings, LOGIN, true).unwrap_err();
            assert!(refused.busy);
            assert_eq!(refused.reasons.len(), 2);
            assert!(refused.reasons[0].starts_with("mac: free disk"));
            assert_eq!(refused.reasons[1], "vps: load 1.5 over limit 1.0");
        }

        #[test]
        fn a_paused_machine_is_not_busy() {
            let vps = MachineId::random();
            let (view, settings) = one(sample(vps, 0, 0.1), reviewing(), true);
            let settings = paused(settings, vps);
            let refused = place_gate(&view, &settings, LOGIN, true).unwrap_err();
            assert!(!refused.busy);
            assert_eq!(refused.reasons.len(), 1);
        }

        #[test]
        fn a_paused_machine_beside_a_busy_one_is_busy() {
            let (mac, vps, settings) = two();
            let settings = paused(settings, mac);
            let view = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .sample(sample(vps, 4, 1.5))
                .held(mac, reviewing())
                .held(vps, reviewing())
                .online(mac)
                .online(vps)
                .speaks(mac, SANDBOX_SINCE)
                .speaks(vps, SANDBOX_SINCE)
                .build();
            assert!(place_gate(&view, &settings, LOGIN, true).unwrap_err().busy);
        }
    }

    mod gate_session_session_limit_deadlock {
        use super::*;
        use foundry_proto::messages::SANDBOX_SINCE;

        fn reviewing() -> MachineHeld {
            MachineHeld {
                review: true,
                ..holds(&[LOGIN], true)
            }
        }

        fn speaking() -> u16 {
            SANDBOX_SINCE
        }

        fn one_session_at_most(machine: MachineId) -> SharedSettings {
            let mut settings = settings(&[(machine, "vps")]);
            settings.limits.get_mut(&machine).unwrap().max_sessions = 1;
            settings
        }

        fn view(
            sample: Record<MachineSample>,
            held: MachineHeld,
            speaks: u16,
            online: bool,
        ) -> StoreView {
            let owner = sample.owner;
            let view = StoreView::builder()
                .sample(sample)
                .held(owner, held)
                .speaks(owner, speaks);
            if online { view.online(owner) } else { view }.build()
        }

        fn gate_session(view: &StoreView, settings: &SharedSettings) -> Result<MachineId, Refused> {
            place_check(
                view,
                settings,
                LOGIN,
                Need::GateSession,
                &|_| 0,
                &ForGates::default(),
            )
        }

        #[test]
        fn a_gate_session_goes_any_number_of_sessions_past_the_limit_whatever_they_are_doing() {
            let vps = MachineId::random();
            let settings = one_session_at_most(vps);
            let crowded = view(sample(vps, 7, 0.1), reviewing(), speaking(), true);
            assert_eq!(
                place_check(
                    &crowded,
                    &settings,
                    LOGIN,
                    Need::GateSession,
                    &|_| 3,
                    &ForGates::default(),
                ),
                Ok(vps)
            );
            assert_eq!(
                place_run(&crowded, &settings, LOGIN, &mut Reserved::default()),
                Err(vec!["vps: sessions 7 over limit 1".to_owned()])
            );
        }

        #[test]
        fn a_gate_session_ignores_the_session_limit_while_a_run_keeps_to_it() {
            let vps = MachineId::random();
            let settings = one_session_at_most(vps);
            let full = view(sample(vps, 1, 0.1), reviewing(), speaking(), true);
            assert_eq!(gate_session(&full, &settings), Ok(vps));
            assert_eq!(
                place_check(
                    &full,
                    &settings,
                    LOGIN,
                    Need::GateSession,
                    &|_| 1,
                    &ForGates::default(),
                ),
                Ok(vps)
            );
            assert_eq!(
                place_gate(&full, &settings, LOGIN, true),
                Ok(Target::Machine(vps))
            );
            let sessions = vec!["vps: sessions 1 at limit 1".to_owned()];
            assert_eq!(
                place_run(&full, &settings, LOGIN, &mut Reserved::default()),
                Err(sessions.clone())
            );
            let refused = place_claim(
                &full,
                &settings,
                LOGIN,
                &mut Reserved::default(),
                &[],
                &[],
                Work::Fresh,
            )
            .unwrap_err();
            assert_eq!(refused.reasons, sessions);
            assert!(refused.busy);
        }

        #[test]
        fn a_run_still_counts_the_sessions_held_for_runs_placed_before_it() {
            let vps = MachineId::random();
            let settings = one_session_at_most(vps);
            let empty = view(sample(vps, 0, 0.1), reviewing(), speaking(), true);
            let mut reserved = Reserved::default();
            assert_eq!(
                place_run(&empty, &settings, LOGIN, &mut reserved),
                Ok(Target::Machine(vps))
            );
            assert_eq!(
                place_claim(
                    &empty,
                    &settings,
                    LOGIN,
                    &mut reserved,
                    &[],
                    &[],
                    Work::Fresh
                )
                .map_err(|refused| refused.reasons),
                Err(vec!["vps: sessions 1 at limit 1".to_owned()])
            );
            assert_eq!(gate_session(&empty, &settings), Ok(vps));
        }

        #[test]
        fn a_gate_session_still_keeps_to_every_other_check() {
            let vps = MachineId::random();
            let settings = one_session_at_most(vps);
            let mut short_of_disk = sample(vps, 1, 0.1);
            short_of_disk.body.free_data_volume = Bytes(1_000);
            let refusals = [
                (
                    view(sample(vps, 1, 1.5), reviewing(), speaking(), true),
                    "vps: load 1.5 over limit 1.0",
                ),
                (
                    view(short_of_disk, reviewing(), speaking(), true),
                    "vps: free disk",
                ),
                (
                    view(sample(vps, 1, 0.1), holds(&[LOGIN], true), speaking(), true),
                    "vps: no review-gate",
                ),
                (
                    view(sample(vps, 1, 0.1), reviewing(), SANDBOX_SINCE - 1, true),
                    "vps: speaks protocol",
                ),
                (
                    view(
                        sample(vps, 1, 0.1),
                        MachineHeld {
                            review: true,
                            ..holds(&["someone-else"], true)
                        },
                        speaking(),
                        true,
                    ),
                    "vps: no token for rawphp",
                ),
                (
                    view(sample(vps, 1, 0.1), reviewing(), speaking(), false),
                    "vps: offline",
                ),
            ];
            for (view, reason) in refusals {
                let refused = gate_session(&view, &settings).unwrap_err();
                assert_eq!(refused.reasons.len(), 1, "{reason}");
                assert!(
                    refused.reasons[0].starts_with(reason),
                    "{:?} does not start with {reason}",
                    refused.reasons
                );
            }
        }

        #[test]
        fn a_gate_session_still_goes_to_no_paused_machine() {
            let vps = MachineId::random();
            let settings = paused(settings(&[(vps, "vps")]), vps);
            let idle = view(sample(vps, 0, 0.1), reviewing(), speaking(), true);
            let refused = gate_session(&idle, &settings).unwrap_err();
            assert!(!refused.busy);
            assert_eq!(refused.reasons, vec!["vps: sessions 0 at limit 0"]);
        }
    }

    mod a_claim_placed_away_from_its_archived_workspace {
        use super::*;

        const KEEPS: &str = "mac: keeps the claim's archived workspace";

        fn both(mac: MachineId, vps: MachineId) -> StoreView {
            StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .sample(sample(vps, 2, 0.5))
                .held(mac, holds(&[LOGIN], true))
                .held(vps, holds(&[LOGIN], true))
                .online(mac)
                .online(vps)
                .build()
        }

        #[test]
        fn the_machine_that_keeps_the_archived_workspace_is_passed_over_though_it_ranks_first() {
            let (mac, vps, settings) = two();
            let view = both(mac, vps);
            assert_eq!(
                place_run(&view, &settings, LOGIN, &mut Reserved::default()),
                Ok(Target::Machine(mac))
            );
            let mut reserved = Reserved::default();
            assert_eq!(
                place_claim(
                    &view,
                    &settings,
                    LOGIN,
                    &mut reserved,
                    &[],
                    &[mac],
                    Work::Fresh
                )
                .map_err(|refused| refused.reasons),
                Ok(Target::Machine(vps))
            );
            let mut expected = Reserved::default();
            expected.hold(vps);
            assert_eq!(reserved, expected);
        }

        #[test]
        fn with_no_other_machine_the_refusal_names_it_and_reserves_nothing() {
            let (mac, _, settings) = two();
            let view = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .held(mac, holds(&[LOGIN], true))
                .online(mac)
                .build();
            let mut reserved = Reserved::default();
            assert_eq!(
                place_claim(
                    &view,
                    &settings,
                    LOGIN,
                    &mut reserved,
                    &[],
                    &[mac],
                    Work::Fresh
                )
                .map_err(|refused| refused.reasons),
                Err(vec![KEEPS.to_owned()])
            );
            assert_eq!(reserved, Reserved::default());
            assert_eq!(
                place_run(&view, &settings, LOGIN, &mut reserved),
                Ok(Target::Machine(mac))
            );
        }

        #[test]
        fn the_reason_is_given_before_any_limit_or_token_is_looked_at() {
            let (mac, vps, settings) = two();
            let full = StoreView::builder()
                .sample(sample(mac, 4, 0.1))
                .sample(sample(vps, 0, 0.1))
                .held(mac, holds(&[LOGIN], true))
                .held(vps, holds(&["someone-else"], true))
                .online(mac)
                .online(vps)
                .build();
            assert_eq!(
                place_claim(
                    &full,
                    &settings,
                    LOGIN,
                    &mut Reserved::default(),
                    &[],
                    &[mac],
                    Work::Fresh
                )
                .map_err(|refused| refused.reasons),
                Err(vec![
                    KEEPS.to_owned(),
                    "vps: no token for rawphp".to_owned()
                ])
            );
            let tokenless = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .held(mac, holds(&["someone-else"], true))
                .online(mac)
                .build();
            assert_eq!(
                place_claim(
                    &tokenless,
                    &settings,
                    LOGIN,
                    &mut Reserved::default(),
                    &[],
                    &[mac],
                    Work::Fresh
                )
                .map_err(|refused| refused.reasons),
                Err(vec![KEEPS.to_owned()])
            );
        }

        #[test]
        fn a_refusal_holds_nothing_and_an_empty_avoid_list_holds_the_pick() {
            let (mac, _, settings) = two();
            let view = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .held(mac, holds(&[LOGIN], true))
                .online(mac)
                .build();
            let mut one = Reserved::default();
            assert!(
                place_claim(&view, &settings, LOGIN, &mut one, &[], &[mac], Work::Fresh).is_err()
            );
            assert_eq!(one.on(mac), 0);
            assert_eq!(
                place_claim(&view, &settings, LOGIN, &mut one, &[], &[], Work::Fresh)
                    .map_err(|refused| refused.reasons),
                Ok(Target::Machine(mac))
            );
            assert_eq!(one.on(mac), 1);
        }
    }

    mod sandbox {
        use super::*;
        use foundry_proto::factory::ClaudeCode;
        use foundry_proto::messages::PROTOCOL;

        const REASON: &str =
            "the sandbox cannot start on this machine: it needs bwrap, socat and user namespaces";

        const NOT_SAID: &str =
            "its foundryd does not say whether it can start the sandbox: update foundryd on it";

        fn able(sandbox: bool) -> MachineHeld {
            MachineHeld {
                review: true,
                sandbox: Some(sandbox),
                ..holds(&[LOGIN], true)
            }
        }

        #[test]
        fn a_run_a_gate_session_and_a_council_gate_are_refused_with_the_reason() {
            let (mac, view, settings) = one_machine(able(false));
            let why = vec![format!("mac: {REASON}")];
            assert_eq!(
                place_run(&view, &settings, LOGIN, &mut Reserved::default()),
                Err(why.clone())
            );
            assert_eq!(
                place_gate(&view, &settings, LOGIN, true).map_err(|refused| refused.reasons),
                Err(why)
            );
            for need in [Need::Run, Need::GateSession, Need::Council] {
                assert!(could_take(&view, &BTreeSet::new(), LOGIN, need).is_empty());
                assert_eq!(
                    not_held(view.held(Target::Machine(mac)), Some(PROTOCOL), LOGIN, need),
                    Some(REASON.to_owned())
                );
            }
        }

        mod credential_links {
            use super::*;

            const LINK: &str = "a build may be able to read a credential on this machine: the link ~/.aws/credentials leads out to a place the sandbox does not close";

            fn linked(sandbox: bool) -> MachineHeld {
                MachineHeld {
                    sandbox_reason: Some(LINK.into()),
                    ..able(sandbox)
                }
            }

            #[test]
            fn a_run_a_gate_session_and_a_council_gate_are_refused_with_the_link_named() {
                let (mac, view, settings) = one_machine(linked(false));
                let why = vec![format!("mac: {LINK}")];
                assert_eq!(
                    place_run(&view, &settings, LOGIN, &mut Reserved::default()),
                    Err(why.clone())
                );
                assert_eq!(
                    place_gate(&view, &settings, LOGIN, true).map_err(|refused| refused.reasons),
                    Err(why)
                );
                for need in [Need::Run, Need::GateSession, Need::Council] {
                    assert!(could_take(&view, &BTreeSet::new(), LOGIN, need).is_empty());
                    assert_eq!(
                        not_held(view.held(Target::Machine(mac)), Some(PROTOCOL), LOGIN, need),
                        Some(LINK.to_owned())
                    );
                }
                for need in [Need::Gate, Need::Arbiter, Need::Director] {
                    assert_eq!(could_take(&view, &BTreeSet::new(), LOGIN, need), vec![mac]);
                }
            }

            #[test]
            fn a_reason_beside_a_machine_that_can_start_it_refuses_nothing() {
                let (mac, view, settings) = one_machine(linked(true));
                assert_eq!(
                    place_run(&view, &settings, LOGIN, &mut Reserved::default()),
                    Ok(Target::Machine(mac))
                );
            }
        }

        #[test]
        fn a_gate_an_arbiter_and_a_director_are_not_refused() {
            let (mac, view, settings) = one_machine(able(false));
            assert_eq!(
                place_gate(&view, &settings, LOGIN, false),
                Ok(Target::Machine(mac))
            );
            for need in [Need::Gate, Need::Arbiter, Need::Director] {
                assert_eq!(could_take(&view, &BTreeSet::new(), LOGIN, need), vec![mac]);
            }
        }

        #[test]
        fn a_record_that_does_not_name_the_sandbox_takes_neither_and_says_to_update_foundryd() {
            let held: MachineHeld = serde_json::from_str(&format!(
                r#"{{"logins":["{LOGIN}"],"skill":true,"review":true}}"#
            ))
            .unwrap();
            let (mac, view, settings) = one_machine(held);
            assert_eq!(
                place_run(&view, &settings, LOGIN, &mut Reserved::default()),
                Err(vec![format!("mac: {NOT_SAID}")])
            );
            for need in [Need::Run, Need::GateSession, Need::Council] {
                assert!(could_take(&view, &BTreeSet::new(), LOGIN, need).is_empty());
                assert_eq!(
                    not_held(view.held(Target::Machine(mac)), Some(PROTOCOL), LOGIN, need),
                    Some(NOT_SAID.to_owned())
                );
            }
            for need in [Need::Gate, Need::Arbiter, Need::Director] {
                assert_eq!(could_take(&view, &BTreeSet::new(), LOGIN, need), vec![mac]);
            }
        }

        #[test]
        fn a_machine_that_can_start_it_takes_a_run_and_a_gate_session() {
            let (mac, view, settings) = one_machine(able(true));
            assert_eq!(
                place_run(&view, &settings, LOGIN, &mut Reserved::default()),
                Ok(Target::Machine(mac))
            );
            assert_eq!(
                place_gate(&view, &settings, LOGIN, true),
                Ok(Target::Machine(mac))
            );
        }

        #[test]
        fn a_run_and_a_gate_session_go_to_the_machine_that_can_start_it() {
            let (mac, vps, settings) = two();
            let view = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .sample(sample(vps, 2, 0.8))
                .held(mac, able(false))
                .held(vps, able(true))
                .online(mac)
                .online(vps)
                .speaks(mac, PROTOCOL)
                .speaks(vps, PROTOCOL)
                .build();
            assert_eq!(
                place_run(&view, &settings, LOGIN, &mut Reserved::default()),
                Ok(Target::Machine(vps))
            );
            assert_eq!(
                place_gate(&view, &settings, LOGIN, true),
                Ok(Target::Machine(vps))
            );
        }

        #[test]
        fn the_reason_comes_after_the_claude_code_one() {
            let (_, view, settings) = one_machine(MachineHeld {
                claude: Some(ClaudeCode { version: None }),
                ..able(false)
            });
            assert_eq!(
                place_run(&view, &settings, LOGIN, &mut Reserved::default()),
                Err(vec![format!("mac: Claude Code version unknown, {REASON}")])
            );
        }
    }

    mod claude_code_version {
        use super::*;
        use crate::sessions::claude::OLDEST_PASSING;
        use foundry_proto::factory::ClaudeCode;
        use foundry_proto::messages::PROTOCOL;

        fn running(version: Option<&str>) -> MachineHeld {
            MachineHeld {
                review: true,
                claude: Some(ClaudeCode {
                    version: version.map(str::to_owned),
                }),
                ..holds(&[LOGIN], true)
            }
        }

        fn reasons_of(held: MachineHeld) -> [Result<Target, Vec<String>>; 3] {
            let (_, view, settings) = one_machine(held);
            [
                place_run(&view, &settings, LOGIN, &mut Reserved::default()),
                place_gate(&view, &settings, LOGIN, false).map_err(|r| r.reasons),
                place_gate(&view, &settings, LOGIN, true).map_err(|r| r.reasons),
            ]
        }

        #[test]
        fn a_version_below_the_oldest_passing_refuses_a_run_a_gate_and_a_gate_session() {
            let why = format!(
                "mac: Claude Code 2.1.300 is older than {OLDEST_PASSING}, the version the contract tests last passed on"
            );
            for placed in reasons_of(running(Some("2.1.300"))) {
                assert_eq!(placed, Err(vec![why.clone()]));
            }
        }

        #[test]
        fn the_reason_names_both_versions() {
            let [run, ..] = reasons_of(running(Some("1.9.999")));
            assert_eq!(
                run,
                Err(vec![
                    "mac: Claude Code 1.9.999 is older than 2.1.322, the version the contract tests last passed on"
                        .to_owned()
                ])
            );
        }

        #[test]
        fn a_run_a_gate_and_a_gate_session_go_to_a_newer_machine_when_the_roomier_one_is_older() {
            let (mac, vps, settings) = two();
            let view = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .sample(sample(vps, 2, 0.8))
                .held(mac, running(Some("2.1.300")))
                .held(vps, running(Some("2.1.400")))
                .online(mac)
                .online(vps)
                .speaks(mac, PROTOCOL)
                .speaks(vps, PROTOCOL)
                .build();
            assert_eq!(
                place_run(&view, &settings, LOGIN, &mut Reserved::default()),
                Ok(Target::Machine(vps))
            );
            assert_eq!(
                place_gate(&view, &settings, LOGIN, false),
                Ok(Target::Machine(vps))
            );
            assert_eq!(
                place_gate(&view, &settings, LOGIN, true),
                Ok(Target::Machine(vps))
            );
        }

        #[test]
        fn the_oldest_passing_version_and_newer_ones_are_placed() {
            for version in ["2.1.322", "2.1.400", "2.2.0", "3.0.0", "2.1.1000"] {
                let (mac, view, settings) = one_machine(running(Some(version)));
                assert_eq!(
                    place_run(&view, &settings, LOGIN, &mut Reserved::default()),
                    Ok(Target::Machine(mac)),
                    "{version}"
                );
                assert_eq!(
                    place_gate(&view, &settings, LOGIN, false),
                    Ok(Target::Machine(mac)),
                    "{version}"
                );
                assert_eq!(
                    place_gate(&view, &settings, LOGIN, true),
                    Ok(Target::Machine(mac)),
                    "{version}"
                );
            }
        }

        #[test]
        fn an_unknown_version_is_refused_as_unknown() {
            for placed in reasons_of(running(None)) {
                assert_eq!(
                    placed,
                    Err(vec!["mac: Claude Code version unknown".to_owned()])
                );
            }
        }

        #[test]
        fn a_version_that_does_not_parse_is_refused_as_unknown_and_not_as_old() {
            for text in ["banana", "", "2.1", "v2.1.400"] {
                for placed in reasons_of(running(Some(text))) {
                    assert_eq!(
                        placed,
                        Err(vec!["mac: Claude Code version unknown".to_owned()]),
                        "{text:?}"
                    );
                }
            }
        }

        #[test]
        fn a_machine_that_sent_no_version_is_judged_by_the_other_rules_only() {
            let mut held = running(Some("2.1.300"));
            held.claude = None;
            for placed in reasons_of(held) {
                assert!(placed.is_ok(), "{placed:?}");
            }
        }

        #[test]
        fn the_version_reason_comes_after_the_other_reasons() {
            let mut held = running(Some("2.1.300"));
            held.skill = false;
            let [run, ..] = reasons_of(held);
            assert_eq!(
                run,
                Err(vec![
                    "mac: no factory-build skill; see docs/install.md, Claude Code 2.1.300 is older than 2.1.322, the version the contract tests last passed on"
                        .to_owned()
                ])
            );
        }

        #[test]
        fn an_arbiter_or_a_director_is_not_refused_for_the_version() {
            let (mac, view, settings) = one_machine(running(Some("2.1.300")));
            for need in [Need::Arbiter, Need::Director] {
                assert_eq!(
                    place_check(&view, &settings, LOGIN, need, &|_| 0, &ForGates::default()),
                    Ok(mac)
                );
                assert_eq!(could_take(&view, &BTreeSet::new(), LOGIN, need), vec![mac]);
            }
            let (mac, view, settings) = one_machine(running(None));
            assert_eq!(
                place_check(
                    &view,
                    &settings,
                    LOGIN,
                    Need::Arbiter,
                    &|_| 0,
                    &ForGates::default()
                ),
                Ok(mac)
            );
        }

        #[test]
        fn could_take_leaves_out_a_machine_below_the_oldest_passing_version() {
            let (_, view, _) = one_machine(running(Some("2.1.300")));
            assert!(could_take(&view, &BTreeSet::new(), LOGIN, Need::Run).is_empty());
            assert!(could_take(&view, &BTreeSet::new(), LOGIN, Need::Gate).is_empty());
            assert!(could_take(&view, &BTreeSet::new(), LOGIN, Need::GateSession).is_empty());
            let (mac, view, _) = one_machine(running(Some("2.1.322")));
            assert_eq!(
                could_take(&view, &BTreeSet::new(), LOGIN, Need::Run),
                vec![mac]
            );
        }
    }

    mod arbiter {
        use super::*;
        use foundry_proto::messages::{ARBITER_SINCE, REVIEW_SESSION_SINCE, SANDBOX_SINCE};

        fn arbiter(view: &StoreView, settings: &SharedSettings) -> Result<MachineId, Refused> {
            place_check(
                view,
                settings,
                LOGIN,
                Need::Arbiter,
                &|_| 0,
                &ForGates::default(),
            )
        }

        #[test]
        fn a_refused_placement_names_the_machine_without_the_token() {
            let (mac, _, settings) = two();
            let view = one(mac, 0, holds(&["someone-else"], true), SANDBOX_SINCE);
            assert_eq!(
                arbiter(&view, &settings).map_err(|r| r.reasons),
                Err(vec!["mac: no token for rawphp".to_owned()])
            );
        }

        #[test]
        fn it_ignores_max_sessions_unless_the_machine_is_paused_as_a_gate_session_does() {
            let (mac, _, settings) = two();
            let full = one(mac, 4, plain(), SANDBOX_SINCE);
            assert_eq!(arbiter(&full, &settings), Ok(mac));
            assert_eq!(
                place_check(
                    &full,
                    &settings,
                    LOGIN,
                    Need::Arbiter,
                    &|_| 2,
                    &ForGates::default()
                ),
                Ok(mac)
            );
            assert!(arbiter(&full, &paused(settings.clone(), mac)).is_err());
            let building = one(mac, 4, holds(&[LOGIN], true), SANDBOX_SINCE);
            assert_eq!(
                place_run(&building, &settings, LOGIN, &mut Reserved::default()),
                Err(vec!["mac: sessions 4 at limit 4".to_owned()])
            );
        }

        #[test]
        fn a_machine_without_the_project_logins_token_is_not_chosen() {
            let (mac, vps, settings) = two();
            let view = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .sample(sample(vps, 3, 0.9))
                .held(mac, holds(&["someone-else"], true))
                .held(vps, plain())
                .online(mac)
                .online(vps)
                .speaks(mac, SANDBOX_SINCE)
                .speaks(vps, SANDBOX_SINCE)
                .build();
            assert_eq!(arbiter(&view, &settings), Ok(vps));
        }

        #[test]
        fn a_machine_with_no_review_gate_and_no_skill_is_chosen() {
            let (mac, _, settings) = two();
            let held = plain();
            assert!(!held.review && !held.skill);
            let view = one(mac, 0, held, SANDBOX_SINCE);
            assert_eq!(arbiter(&view, &settings), Ok(mac));
            assert_eq!(
                could_take(&view, &BTreeSet::new(), LOGIN, Need::Arbiter),
                vec![mac]
            );
        }

        #[test]
        fn it_needs_the_project_logins_token_and_returns_a_fleet_machine() {
            let (mac, _, settings) = two();
            let view = one(mac, 0, holds(&["someone-else"], false), SANDBOX_SINCE);
            assert!(arbiter(&view, &settings).is_err());
            let view = one(mac, 0, plain(), SANDBOX_SINCE);
            assert_eq!(arbiter(&view, &settings), Ok(mac));
        }

        #[test]
        fn a_machine_below_arbiter_since_is_skipped_with_a_reason_naming_it() {
            let (mac, _, settings) = two();
            let old = ARBITER_SINCE - 1;
            assert!(old >= REVIEW_SESSION_SINCE);
            let view = one(mac, 0, plain(), old);
            assert_eq!(
                arbiter(&view, &settings).map_err(|r| r.reasons),
                Err(vec![format!(
                    "mac: speaks protocol {old}, below SANDBOX_SINCE, speaks protocol {old}, below ARBITER_SINCE"
                )])
            );
            let unknown = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .held(mac, plain())
                .online(mac)
                .protocol_unknown(mac)
                .build();
            assert_eq!(
                arbiter(&unknown, &settings).map_err(|r| r.reasons),
                Err(vec![
                    "mac: its protocol is not known, so it may be below SANDBOX_SINCE, its protocol is not known, so it may be below ARBITER_SINCE".to_owned()
                ])
            );
            assert!(could_take(&view, &BTreeSet::new(), LOGIN, Need::Arbiter).is_empty());
        }
    }

    mod codex_seats {
        use foundry_proto::factory::{
            AccountKind, AccountRecord, AccountStatus, AgentCan, AgentHeld, AgentModel, ClaudeCode,
            IdentityKey, Plan, Provider,
        };
        use foundry_proto::ids::AccountId;
        use foundry_proto::messages::PROTOCOL;
        use foundry_proto::settings::{CouncilLens, CouncilSeat};

        use super::*;

        const PASSING: &str = "9.0.0";
        const OLD: &str = "1.0.0";

        pub(super) fn able() -> AgentCan {
            AgentCan {
                can: true,
                why: None,
                account_only: false,
            }
        }

        fn held(seat: Option<AgentCan>, claude: &str) -> MachineHeld {
            MachineHeld {
                claude: Some(ClaudeCode {
                    version: Some(claude.to_owned()),
                }),
                agents: seat
                    .map(|seat| AgentHeld {
                        provider: Provider::Codex,
                        version: Some("0.180.0".into()),
                        models: Vec::new(),
                        seat,
                        build: AgentCan::default(),
                        signed_in: None,
                        accounts: false,
                    })
                    .into_iter()
                    .collect(),
                ..holds(&[LOGIN], false)
            }
        }

        pub(super) fn account(
            owner: MachineId,
            kind: AccountKind,
            label: &str,
            status: AccountStatus,
        ) -> AccountRecord {
            let id = AccountId::random();
            AccountRecord {
                id,
                owner,
                provider: Provider::Codex,
                kind,
                identity: IdentityKey::new("key", label),
                email: label.to_owned(),
                plan: Plan::default(),
                directory: format!("/accounts/{id}"),
                default_login: false,
                status,
                at_limit: None,
                removed: false,
            }
        }

        pub(super) fn key(owner: MachineId, label: &str, status: AccountStatus) -> AccountRecord {
            account(owner, AccountKind::ApiKey, label, status)
        }

        pub(super) fn view(
            machines: &[(MachineId, MachineHeld)],
            accounts: impl IntoIterator<Item = AccountRecord>,
        ) -> StoreView {
            let mut view = StoreView::builder();
            for (machine, held) in machines {
                view = view
                    .sample(sample(*machine, 0, 0.1))
                    .held(*machine, held.clone())
                    .online(*machine)
                    .speaks(*machine, PROTOCOL);
            }
            for record in accounts {
                view = view.account(record);
            }
            view.build()
        }

        pub(super) fn set_seat(
            settings: &mut SharedSettings,
            lens: CouncilLens,
            seat: CouncilSeat,
        ) {
            settings.council = settings.council.clone().with(lens, seat);
        }

        fn on_codex(mut settings: SharedSettings, lenses: &[CouncilLens]) -> SharedSettings {
            for lens in lenses {
                let seat = CouncilSeat {
                    codex: Some(AgentModel {
                        model: "gpt-5.5-codex".into(),
                        effort: "high".into(),
                    }),
                    ..CouncilSeat::default()
                };
                set_seat(&mut settings, *lens, seat);
            }
            settings
        }

        fn every() -> SharedSettings {
            on_codex(two().2, &CouncilLens::ALL)
        }

        pub(super) fn ordered(mut settings: SharedSettings, labels: &[&str]) -> SharedSettings {
            settings
                .accounts
                .providers
                .entry(Provider::Codex)
                .or_default()
                .order = labels
                .iter()
                .map(|label| IdentityKey::new("key", label))
                .collect();
            settings
        }

        pub(super) fn named(
            settings: SharedSettings,
            named: &[(MachineId, &str)],
        ) -> SharedSettings {
            let listed = super::settings(named);
            SharedSettings {
                machines: listed.machines,
                limits: listed.limits,
                ..settings
            }
        }

        fn placed(
            view: &StoreView,
            settings: &SharedSettings,
            need: Need,
        ) -> Result<MachineId, Vec<String>> {
            let who = For::project(LOGIN, settings, ProjectId::random());
            let taken = could_take(view, &BTreeSet::new(), who.clone(), need);
            let placed = place_check(view, settings, who, need, &|_| 0, &ForGates::default());
            assert_eq!(
                placed.as_ref().ok().into_iter().collect::<Vec<_>>(),
                taken.iter().take(1).collect::<Vec<_>>(),
                "the gate queue asks the question a placement does"
            );
            placed.map_err(|refused| refused.reasons)
        }

        const NEEDS: [Need; 2] = [Need::Council, Need::Shadow];

        #[test]
        fn a_council_goes_where_the_first_codex_key_is_ready_and_never_to_the_next_key() {
            let (b, c) = (MachineId::random(), MachineId::random());
            let settings = named(ordered(every(), &["first", "next"]), &[(b, "b"), (c, "c")]);
            let machines = [
                (b, held(Some(able()), PASSING)),
                (c, held(Some(able()), PASSING)),
            ];
            let accounts = [
                key(b, "first", AccountStatus::Failed),
                key(b, "next", AccountStatus::Ready),
                key(c, "first", AccountStatus::Ready),
            ];
            let view = view(&machines, accounts);
            for need in NEEDS {
                assert_eq!(placed(&view, &settings, need), Ok(c), "{need:?}");
            }
        }

        #[test]
        fn a_council_goes_only_where_the_account_a_seat_names_is_signed_in() {
            let (b, c) = (MachineId::random(), MachineId::random());
            let settings = named(every(), &[(b, "b"), (c, "c")]);
            let machines = [
                (b, held(Some(able()), PASSING)),
                (c, held(Some(able()), PASSING)),
            ];
            for (status, waits) in [
                (AccountStatus::Ready, None),
                (AccountStatus::SignedOut, Some("c: theirs is not signed in")),
                (AccountStatus::AtLimit, Some("c: theirs is At limit")),
            ] {
                let theirs = key(c, "theirs", status);
                let seats = vec![Wanted {
                    provider: Provider::Codex,
                    account: Some(theirs.identity.clone()),
                }];
                let view = view(&machines, [key(b, "first", AccountStatus::Ready), theirs]);
                for need in NEEDS {
                    let who = For::project(LOGIN, &settings, ProjectId::random())
                        .ready_for(&settings, seats.clone());
                    let placed =
                        place_check(&view, &settings, who, need, &|_| 0, &ForGates::default());
                    match waits {
                        None => assert_eq!(placed.ok(), Some(c), "{need:?}"),
                        Some(why) => {
                            let refused = placed.unwrap_err();
                            assert!(
                                refused
                                    .reasons
                                    .contains(&"b: theirs is not signed in".to_owned())
                                    && refused.reasons.contains(&why.to_owned()),
                                "{:?}",
                                refused.reasons
                            );
                            assert_eq!(refused.at_limit, status == AccountStatus::AtLimit);
                        }
                    }
                }
            }
        }

        #[test]
        fn a_council_waits_with_each_machines_reason_when_no_key_is_ready() {
            let (b, c) = (MachineId::random(), MachineId::random());
            let mut settings = named(ordered(every(), &["first"]), &[(b, "b"), (c, "c")]);
            settings
                .accounts
                .providers
                .get_mut(&Provider::Codex)
                .unwrap()
                .disabled
                .insert(IdentityKey::new("key", "only c"));
            let machines = [
                (b, held(Some(able()), PASSING)),
                (c, held(Some(able()), PASSING)),
            ];
            let accounts = [
                key(b, "first", AccountStatus::Failed),
                key(c, "only c", AccountStatus::Ready),
            ];
            let view = view(&machines, accounts);
            for need in NEEDS {
                let mut reasons = placed(&view, &settings, need).unwrap_err();
                reasons.sort();
                assert_eq!(
                    reasons,
                    ["b: first is Failed", "c: no Codex account"],
                    "{need:?}"
                );
            }
        }

        #[test]
        fn each_status_but_ready_is_named_as_the_settings_page_names_it() {
            for (status, word) in [
                (AccountStatus::AtLimit, "At limit"),
                (AccountStatus::SignedOut, "Signed out"),
                (AccountStatus::Failed, "Failed"),
                (AccountStatus::Unknown, "Unknown"),
            ] {
                let mac = MachineId::random();
                let settings = named(every(), &[(mac, "mac")]);
                let view = view(
                    &[(mac, held(Some(able()), PASSING))],
                    [key(mac, "Team key", status)],
                );
                assert_eq!(
                    placed(&view, &settings, Need::Council),
                    Err(vec![format!("mac: Team key is {word}")])
                );
            }
        }

        #[test]
        fn a_chatgpt_plan_pays_by_its_place_in_the_order() {
            let mac = MachineId::random();
            let settings = named(ordered(every(), &["plan", "ours"]), &[(mac, "mac")]);
            let machines = [(mac, held(Some(able()), PASSING))];
            let plan = |status| account(mac, AccountKind::Subscription, "plan", status);
            let (ready, failed) = (AccountStatus::Ready, AccountStatus::Failed);
            let alone = view(&machines, [plan(ready)]);
            assert_eq!(placed(&alone, &settings, Need::Council), Ok(mac));
            for kind in [AccountKind::ApiKey, AccountKind::Endpoint] {
                let ours = |status| account(mac, kind, "ours", status);
                let pays = view(&machines, [plan(ready), ours(failed)]);
                assert_eq!(placed(&pays, &settings, Need::Council), Ok(mac), "{kind:?}");
                let holds = view(&machines, [plan(failed), ours(ready)]);
                assert_eq!(
                    placed(&holds, &settings, Need::Council),
                    Err(vec!["mac: plan is Failed".to_owned()]),
                    "{kind:?}"
                );
            }
        }

        #[test]
        fn a_key_of_another_machine_or_of_claude_is_no_candidate() {
            let (mac, other) = (MachineId::random(), MachineId::random());
            let settings = named(every(), &[(mac, "mac")]);
            let claude = AccountRecord {
                provider: Provider::Claude,
                ..key(mac, "claude", AccountStatus::Ready)
            };
            let removed = AccountRecord {
                removed: true,
                ..key(mac, "removed", AccountStatus::Ready)
            };
            let view = view(
                &[(mac, held(Some(able()), PASSING))],
                [key(other, "ours", AccountStatus::Ready), claude, removed],
            );
            assert_eq!(
                placed(&view, &settings, Need::Council),
                Err(vec!["mac: no Codex account".to_owned()])
            );
        }

        #[test]
        fn a_council_is_checked_for_claude_and_a_shadow_council_only_when_a_seat_uses_it() {
            let (codex, claude, both) = (
                MachineId::random(),
                MachineId::random(),
                MachineId::random(),
            );
            let names = [(codex, "codex"), (claude, "claude"), (both, "both")];
            let old = format!(
                "Claude Code {OLD} is older than {OLDEST_PASSING}, the version the contract tests last passed on"
            );
            let of = |machine: MachineId| match machine {
                m if m == codex => (codex, held(Some(able()), OLD)),
                m if m == claude => (claude, held(None, PASSING)),
                m => (m, held(Some(able()), PASSING)),
            };
            let accounts =
                || [codex, both].map(|machine| key(machine, "ours", AccountStatus::Ready));
            let none = SharedSettings::default();
            let one = on_codex(SharedSettings::default(), &CouncilLens::ALL[..1]);
            let all = on_codex(SharedSettings::default(), &CouncilLens::ALL);
            let on = |machine: MachineId, settings: &SharedSettings, need: Need| {
                let settings = named(settings.clone(), &names);
                placed(&view(&[of(machine)], accounts()), &settings, need).map(|_| ())
            };
            let without_codex = "claude: Codex is not installed on claude.".to_owned();
            for need in NEEDS {
                assert_eq!(on(codex, &one, need), Err(vec![format!("codex: {old}")]));
                assert_eq!(on(codex, &none, need), Err(vec![format!("codex: {old}")]));
                assert_eq!(on(claude, &all, need), Err(vec![without_codex.clone()]));
                assert_eq!(on(claude, &one, need), Err(vec![without_codex.clone()]));
                assert_eq!(on(claude, &none, need), Ok(()), "{need:?}");
                for settings in [&all, &one, &none] {
                    assert_eq!(on(both, settings, need), Ok(()), "{need:?}");
                }
            }
            assert_eq!(on(codex, &all, Need::Shadow), Ok(()));
            assert_eq!(
                on(codex, &all, Need::Council),
                Err(vec![format!("codex: {old}")]),
                "the gate session of a council runs on Claude"
            );
        }

        #[test]
        fn a_machine_that_does_not_report_it_can_run_a_seat_is_passed_over_with_a_reason() {
            for (seat, why) in [
                (None, "Codex is not installed on mac."),
                (
                    Some(AgentCan::default()),
                    "mac has not reported that it can run a Codex seat.",
                ),
                (
                    Some(AgentCan {
                        can: false,
                        why: Some("bwrap is not installed".into()),
                        account_only: false,
                    }),
                    "bwrap is not installed",
                ),
            ] {
                let mac = MachineId::random();
                let settings = named(every(), &[(mac, "mac")]);
                let view = view(
                    &[(mac, held(seat, PASSING))],
                    [key(mac, "ours", AccountStatus::Ready)],
                );
                for need in NEEDS {
                    assert_eq!(
                        placed(&view, &settings, need),
                        Err(vec![format!("mac: {why}")])
                    );
                }
            }
        }

        #[test]
        fn a_need_that_no_seat_runs_for_is_not_asked_about_codex() {
            let mac = MachineId::random();
            let settings = named(every(), &[(mac, "mac")]);
            let able = MachineHeld {
                review: true,
                skill: true,
                ..held(None, PASSING)
            };
            let old = MachineHeld {
                claude: held(None, OLD).claude,
                ..able.clone()
            };
            for need in [Need::Run, Need::Gate, Need::GateSession] {
                assert_eq!(
                    placed(&view(&[(mac, able.clone())], []), &settings, need),
                    Ok(mac)
                );
                assert!(
                    placed(&view(&[(mac, old.clone())], []), &settings, need).is_err(),
                    "{need:?} runs Claude whatever the seats run"
                );
            }
        }
    }

    mod antigravity_seats;
    mod codex_builds;
    mod project_builder;

    mod grok_seat {
        use foundry_proto::factory::{
            AccountStatus, AgentCan, AgentHeld, AgentModel, ClaudeCode, Provider,
        };
        use foundry_proto::settings::{CouncilLens, CouncilSeat, SeatAgent};

        use super::codex_seats::{able, key, named, set_seat, view};
        use super::*;
        use crate::sessions::factory::CouncilStart;

        const NEEDS: [Need; 2] = [Need::Council, Need::Shadow];
        const ONE_GROK: [Provider; 3] = [Provider::Claude, Provider::Grok, Provider::Claude];

        fn agent(provider: Provider, seat: AgentCan) -> AgentHeld {
            AgentHeld {
                provider,
                version: Some("1.0.121".into()),
                models: Vec::new(),
                seat,
                build: AgentCan::default(),
                signed_in: None,
                accounts: false,
            }
        }

        fn unable(why: &str) -> AgentCan {
            AgentCan {
                can: false,
                why: Some(why.into()),
                account_only: false,
            }
        }

        fn held(agents: Vec<AgentHeld>) -> MachineHeld {
            MachineHeld {
                claude: Some(ClaudeCode {
                    version: Some("9.0.0".into()),
                }),
                agents,
                ..holds(&[LOGIN], false)
            }
        }

        fn placed(
            view: &StoreView,
            settings: &SharedSettings,
            seats: [Provider; 3],
            need: Need,
        ) -> Result<MachineId, Vec<String>> {
            let who = For::project(LOGIN, settings, ProjectId::random()).seats_on(settings, &seats);
            place_check(view, settings, who, need, &|_| 0, &ForGates::default())
                .map_err(|refused| refused.reasons)
        }

        #[test]
        fn a_council_with_a_grok_seat_goes_only_to_a_machine_that_can_run_one() {
            let (b, c) = (MachineId::random(), MachineId::random());
            let settings = named(two().2, &[(b, "b"), (c, "c")]);
            for (first, second) in [(b, c), (c, b)] {
                let view = view(
                    &[
                        (first, held(vec![agent(Provider::Grok, unable("no"))])),
                        (second, held(vec![agent(Provider::Grok, able())])),
                    ],
                    [],
                );
                for need in NEEDS {
                    assert_eq!(placed(&view, &settings, ONE_GROK, need), Ok(second));
                }
            }
        }

        fn seat_on(provider: Provider) -> CouncilSeat {
            CouncilSeat {
                agent: Some(SeatAgent {
                    provider,
                    model: "a-model".into(),
                    effort: Some("high".into()),
                }),
                ..CouncilSeat::default()
            }
        }

        #[test]
        fn a_council_whose_settings_name_a_grok_seat_goes_only_to_a_machine_that_can_run_one() {
            let (b, c) = (MachineId::random(), MachineId::random());
            for lens in CouncilLens::ALL {
                let mut settings = named(two().2, &[(b, "b"), (c, "c")]);
                set_seat(&mut settings, lens, seat_on(Provider::Grok));
                let who = For::project(LOGIN, &settings, ProjectId::random());
                for (first, second) in [(b, c), (c, b)] {
                    let view = view(
                        &[
                            (first, held(vec![agent(Provider::Grok, unable("no"))])),
                            (second, held(vec![agent(Provider::Grok, able())])),
                        ],
                        [],
                    );
                    for need in NEEDS {
                        assert_eq!(
                            place_check(
                                &view,
                                &settings,
                                who.clone(),
                                need,
                                &|_| 0,
                                &ForGates::default()
                            )
                            .map_err(|refused| refused.reasons),
                            Ok(second),
                            "{lens:?} {need:?}"
                        );
                    }
                    assert_eq!(seats_wait(&view, &who, first).as_deref(), Some("no"));
                    assert_eq!(seats_wait(&view, &who, second), None);
                }
            }
        }

        mod the_council_runs_where_most_of_it_can {
            use foundry_proto::settings::Limits;
            use foundry_proto::units::Bytes;

            use super::*;

            const FOUR: [Provider; 4] = [
                Provider::Claude,
                Provider::Codex,
                Provider::Grok,
                Provider::Antigravity,
            ];

            struct Worker {
                runs: usize,
                online: bool,
                paused: bool,
                load: f64,
            }

            const fn runs(runs: usize) -> Worker {
                Worker {
                    runs,
                    online: true,
                    paused: false,
                    load: 0.1,
                }
            }

            const fn busy(runs: usize) -> Worker {
                Worker {
                    load: 3.0,
                    ..self::runs(runs)
                }
            }

            fn fleet(workers: &[Worker]) -> (Vec<MachineId>, SharedSettings, StoreView) {
                let ids: Vec<MachineId> = workers.iter().map(|_| MachineId::random()).collect();
                let names = ["a", "b", "c"];
                let listed: Vec<(MachineId, &str)> = ids.iter().copied().zip(names).collect();
                let mut settings = named(two().2, &listed);
                let mut view = StoreView::builder();
                for (id, worker) in ids.iter().zip(workers) {
                    settings.limits.insert(
                        *id,
                        Limits {
                            max_load_per_core: 1.0,
                            ..Limits::NONE
                        },
                    );
                    if worker.paused {
                        settings.paused.insert(*id);
                    }
                    let agents = FOUR[1..]
                        .iter()
                        .enumerate()
                        .map(|(at, provider)| match at + 1 < worker.runs {
                            true => agent(*provider, able()),
                            false => agent(*provider, unable("no")),
                        })
                        .collect();
                    view = view
                        .held(*id, held(agents))
                        .sample(sample(*id, 0, worker.load))
                        .account(key(*id, "codex", AccountStatus::Ready))
                        .account(AccountRecord {
                            provider: Provider::Grok,
                            ..key(*id, "grok", AccountStatus::Ready)
                        })
                        .account(AccountRecord {
                            provider: Provider::Claude,
                            ..key(*id, "claude", AccountStatus::Ready)
                        });
                    if worker.online {
                        view = view.online(*id);
                    }
                }
                (ids, settings, view.build())
            }

            fn place(
                settings: &SharedSettings,
                view: &StoreView,
                need: Need,
            ) -> Result<MachineId, Refused> {
                let seats = FOUR.map(seat_on);
                let who = For::project(LOGIN, settings, ProjectId::random())
                    .ready_for(settings, ready::wanted(&seats));
                place_check(view, settings, who, need, &|_| 0, &ForGates::default())
            }

            #[test]
            fn the_machine_with_the_most_entries_takes_it_when_it_can() {
                let offline = Worker {
                    online: false,
                    ..runs(4)
                };
                let paused = Worker {
                    paused: true,
                    ..runs(4)
                };
                let filling = Worker {
                    load: 0.9,
                    ..runs(4)
                };
                for (case, workers, chosen) in [
                    ("4 of 4 beats 3 of 4", vec![runs(3), runs(4)], 1),
                    ("though it has less room", vec![runs(3), filling], 1),
                    ("3 of 4 when no machine has 4", vec![runs(2), runs(3)], 1),
                    ("an offline 4 holds nothing back", vec![offline, runs(3)], 1),
                    ("a paused 4 holds nothing back", vec![paused, runs(3)], 1),
                    ("a busy 2 holds nothing back", vec![busy(2), runs(3)], 1),
                    ("one entry is enough", vec![runs(1)], 0),
                ] {
                    let (ids, settings, view) = fleet(&workers);
                    for need in NEEDS {
                        assert_eq!(
                            place(&settings, &view, need),
                            Ok(ids[chosen]),
                            "{case} {need:?}"
                        );
                    }
                }
            }

            #[test]
            fn a_busy_machine_with_the_most_entries_is_waited_for() {
                let (_, settings, view) = fleet(&[runs(3), busy(4)]);
                for need in NEEDS {
                    let refused = place(&settings, &view, need).unwrap_err();
                    assert!(refused.busy, "{refused:?}");
                    assert!(
                        refused
                            .reasons
                            .iter()
                            .any(|said| said == "a: can run 3 of 4, and a busy machine can run 4"),
                        "{refused:?}"
                    );
                }
            }

            #[test]
            fn recorded_seats_wait_for_the_machine_that_runs_them_all() {
                let offline = Worker {
                    online: false,
                    ..runs(4)
                };
                let seats = FOUR.map(seat_on);
                for (all, chosen) in [(offline, None), (runs(4), Some(1))] {
                    let (ids, settings, view) = fleet(&[runs(3), all]);
                    for need in [Need::Council, Need::Shadow] {
                        let who = For::project(LOGIN, &settings, ProjectId::random())
                            .ready_for(&settings, ready::wanted(&seats))
                            .with_every_seat();
                        let placed =
                            place_check(&view, &settings, who, need, &|_| 0, &ForGates::default());
                        assert_eq!(placed.ok(), chosen.map(|at: usize| ids[at]), "{need:?}");
                    }
                }
            }

            #[test]
            fn a_paused_or_offline_machine_with_fewer_entries_keeps_its_own_reason() {
                let paused = Worker {
                    paused: true,
                    ..runs(3)
                };
                let offline = Worker {
                    online: false,
                    ..runs(3)
                };
                for (fewer, because) in [(paused, "a: paused"), (offline, "a: offline")] {
                    let (_, settings, view) = fleet(&[fewer, busy(4)]);
                    for need in NEEDS {
                        let refused = place(&settings, &view, need).unwrap_err();
                        assert!(refused.busy, "{refused:?}");
                        assert!(
                            refused.reasons.iter().any(|said| said == because),
                            "{refused:?}"
                        );
                    }
                }
            }

            #[test]
            fn a_machine_kept_for_a_waiting_gate_is_waited_for() {
                let (ids, settings, view) = fleet(&[runs(3), runs(4)]);
                let seats = FOUR.map(seat_on);
                let who = For::project(LOGIN, &settings, ProjectId::random())
                    .ready_for(&settings, ready::wanted(&seats));
                let gates = ForGates {
                    machines: [ids[1]].into(),
                    gates: 1,
                };
                let refused =
                    place_check(&view, &settings, who, Need::Shadow, &|_| 0, &gates).unwrap_err();
                assert!(refused.busy, "{refused:?}");
            }

            #[test]
            fn a_full_disk_holds_nothing_back() {
                let (ids, mut settings, view) = fleet(&[runs(3), runs(4)]);
                settings.limits.get_mut(&ids[1]).unwrap().min_free_disk = Bytes(u64::MAX);
                for need in NEEDS {
                    assert_eq!(place(&settings, &view, need), Ok(ids[0]), "{need:?}");
                }
            }

            #[test]
            fn no_entry_waits_only_when_one_lacks_nothing_but_its_limit() {
                for (status, waits) in [
                    (AccountStatus::AtLimit, true),
                    (AccountStatus::SignedOut, false),
                ] {
                    let mac = MachineId::random();
                    let settings = named(two().2, &[(mac, "mac")]);
                    let view = view(
                        &[(mac, held(vec![agent(Provider::Codex, able())]))],
                        [key(mac, "ours", status)],
                    );
                    let seats = [Provider::Codex, Provider::Grok].map(seat_on);
                    let who = For::project(LOGIN, &settings, ProjectId::random())
                        .ready_for(&settings, ready::wanted(&seats));
                    for need in NEEDS {
                        let refused = place_check(
                            &view,
                            &settings,
                            who.clone(),
                            need,
                            &|_| 0,
                            &ForGates::default(),
                        )
                        .unwrap_err();
                        assert_eq!(refused.at_limit, waits, "{status:?} {need:?}");
                        assert_eq!(refused.reasons.len(), 1);
                    }
                }
            }
        }

        mod council_list {
            use foundry_proto::settings::{CouncilSettings, LensSeat};

            use super::*;

            #[test]
            fn the_last_of_several_seats_on_a_lens_picks_the_machine_too() {
                let (b, c) = (MachineId::random(), MachineId::random());
                for lens in CouncilLens::ALL {
                    let mut settings = named(two().2, &[(b, "b"), (c, "c")]);
                    let on = |seat| LensSeat { lens, seat };
                    settings.council = CouncilSettings::of(vec![
                        on(CouncilSeat::default()),
                        on(CouncilSeat::default()),
                        on(CouncilSeat::default()),
                        on(CouncilSeat::default()),
                        on(seat_on(Provider::Grok)),
                    ]);
                    let who = For::project(LOGIN, &settings, ProjectId::random());
                    let view = view(
                        &[
                            (b, held(vec![agent(Provider::Grok, unable("no"))])),
                            (c, held(vec![agent(Provider::Grok, able())])),
                        ],
                        [],
                    );
                    assert_eq!(seats_wait(&view, &who, b).as_deref(), Some("no"));
                    assert_eq!(seats_wait(&view, &who, c), None);
                }
            }
        }

        #[test]
        fn a_seat_is_placed_on_the_agent_it_starts_on() {
            let project = ProjectId::random();
            let codex = || {
                Some(AgentModel {
                    model: "gpt-5.5-codex".into(),
                    effort: "high".into(),
                })
            };
            for (seat, provider) in [
                (CouncilSeat::default(), Provider::Claude),
                (seat_on(Provider::Claude), Provider::Claude),
                (seat_on(Provider::Codex), Provider::Codex),
                (seat_on(Provider::Grok), Provider::Grok),
                (
                    CouncilSeat {
                        codex: codex(),
                        ..CouncilSeat::default()
                    },
                    Provider::Codex,
                ),
                (
                    CouncilSeat {
                        codex: codex(),
                        ..seat_on(Provider::Grok)
                    },
                    Provider::Grok,
                ),
            ] {
                let mut settings = two().2;
                for lens in CouncilLens::ALL {
                    set_seat(&mut settings, lens, seat.clone());
                }
                let start = CouncilStart::for_seat(project, CouncilLens::Intent, &settings);
                assert_eq!(start.provider, provider, "{seat:?}");
                let who = For::project(LOGIN, &settings, project);
                assert_eq!(
                    who,
                    who.clone().seats_on(&settings, &[provider; 3]),
                    "{seat:?}"
                );
            }
        }

        #[test]
        fn a_machine_that_cannot_run_a_grok_seat_is_passed_over_with_its_own_reason() {
            let build_only = AgentHeld {
                build: able(),
                ..agent(Provider::Grok, AgentCan::default())
            };
            for (agents, why) in [
                (Vec::new(), "Grok is not installed on mac."),
                (
                    vec![agent(Provider::Codex, able())],
                    "Grok is not installed on mac.",
                ),
                (
                    vec![build_only],
                    "mac has not reported that it can run a Grok seat.",
                ),
                (
                    vec![agent(Provider::Grok, unable("No Grok account on mac."))],
                    "No Grok account on mac.",
                ),
            ] {
                let mac = MachineId::random();
                let settings = named(two().2, &[(mac, "mac")]);
                let view = view(&[(mac, held(agents))], []);
                for need in NEEDS {
                    assert_eq!(
                        placed(&view, &settings, ONE_GROK, need),
                        Err(vec![format!("mac: {why}")])
                    );
                }
                let who = For::project(LOGIN, &settings, ProjectId::random());
                assert_eq!(seats_wait(&view, &who, mac), None);
                assert_eq!(
                    seats_wait(&view, &who.seats_on(&settings, &ONE_GROK), mac).as_deref(),
                    Some(why)
                );
            }
        }

        #[test]
        fn a_council_on_codex_and_grok_needs_a_machine_that_can_run_both() {
            let mac = MachineId::random();
            let settings = named(two().2, &[(mac, "mac")]);
            let seats = [Provider::Codex, Provider::Grok, Provider::Claude];
            let both = |codex, grok| {
                let agents = vec![agent(Provider::Codex, codex), agent(Provider::Grok, grok)];
                view(
                    &[(mac, held(agents))],
                    [key(mac, "ours", AccountStatus::Ready)],
                )
            };
            for need in NEEDS {
                assert_eq!(
                    placed(&both(able(), able()), &settings, seats, need),
                    Ok(mac)
                );
                assert_eq!(
                    placed(
                        &both(unable("no codex"), unable("no grok")),
                        &settings,
                        seats,
                        need
                    ),
                    Err(vec!["mac: no codex, no grok".to_owned()])
                );
            }
        }

        #[test]
        fn a_shadow_council_with_every_seat_on_grok_does_not_ask_about_claude_code() {
            let mac = MachineId::random();
            let settings = named(two().2, &[(mac, "mac")]);
            let old = MachineHeld {
                claude: Some(ClaudeCode {
                    version: Some("1.0.0".into()),
                }),
                ..held(vec![agent(Provider::Grok, able())])
            };
            let view = view(&[(mac, old)], []);

            assert_eq!(
                placed(&view, &settings, [Provider::Grok; 3], Need::Shadow),
                Ok(mac)
            );
            assert!(placed(&view, &settings, ONE_GROK, Need::Shadow).is_err());
        }

        #[test]
        fn a_need_that_no_seat_runs_for_is_not_asked_about_grok() {
            let mac = MachineId::random();
            let settings = named(two().2, &[(mac, "mac")]);
            let able = MachineHeld {
                review: true,
                skill: true,
                ..held(Vec::new())
            };
            let view = view(&[(mac, able)], []);
            for need in [Need::Run, Need::Gate, Need::GateSession] {
                assert_eq!(
                    placed(&view, &settings, ONE_GROK, need),
                    Ok(mac),
                    "{need:?}"
                );
            }
        }
    }

    mod council_seat {
        use super::*;
        use crate::sessions::claude::OLDEST_PASSING;
        use foundry_proto::factory::ClaudeCode;
        use foundry_proto::messages::{
            COUNCIL_REVIEW_SINCE, CREATE_LOGIN_SINCE, GATE_SESSION_SINCE, PROTOCOL, SANDBOX_SINCE,
        };

        fn seat(view: &StoreView, settings: &SharedSettings) -> Result<MachineId, Refused> {
            place_check(
                view,
                settings,
                LOGIN,
                Need::Council,
                &|_| 0,
                &ForGates::default(),
            )
        }

        #[test]
        fn a_machine_with_no_review_gate_and_no_skill_takes_a_seat() {
            let (mac, _, settings) = two();
            let held = plain();
            assert!(!held.review && !held.skill);
            let view = one(mac, 0, held, PROTOCOL);
            assert_eq!(seat(&view, &settings), Ok(mac));
            assert_eq!(
                could_take(&view, &BTreeSet::new(), LOGIN, Need::Council),
                vec![mac]
            );
        }

        #[test]
        fn a_machine_at_a_session_limit_of_1_with_sessions_running_still_takes_one() {
            let (mac, _, mut settings) = two();
            settings.limits.get_mut(&mac).unwrap().max_sessions = 1;
            let view = one(mac, 3, plain(), PROTOCOL);
            assert_eq!(seat(&view, &settings), Ok(mac));
            assert_eq!(
                place_check(
                    &view,
                    &settings,
                    LOGIN,
                    Need::Council,
                    &|_| 2,
                    &ForGates::default()
                ),
                Ok(mac)
            );
        }

        #[test]
        fn a_machine_at_a_session_limit_of_0_takes_none() {
            let (mac, _, settings) = two();
            let view = one(mac, 0, plain(), PROTOCOL);
            let refused = seat(&view, &paused(settings, mac)).unwrap_err();
            assert!(refused.paused);
            assert!(!refused.busy);
        }

        #[test]
        fn a_paused_machine_takes_none_and_its_refusal_is_paused() {
            let (mac, _, mut settings) = two();
            settings.paused.insert(mac);
            let view = one(mac, 0, plain(), PROTOCOL);
            let refused = seat(&view, &settings).unwrap_err();
            assert!(refused.paused);
            assert!(!refused.busy);
            assert_eq!(refused.reasons, ["mac: paused"]);
            assert!(could_take(&view, &BTreeSet::from([mac]), LOGIN, Need::Council).is_empty());
        }

        #[test]
        fn could_take_names_the_machines_a_seat_is_placed_on() {
            let (mac, vps, settings) = two();
            let old = MachineId::random();
            let view = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .sample(sample(vps, 0, 0.1))
                .sample(sample(old, 0, 0.1))
                .held(mac, plain())
                .held(vps, holds(&["someone-else"], true))
                .held(old, plain())
                .online(mac)
                .online(vps)
                .online(old)
                .speaks(mac, PROTOCOL)
                .speaks(vps, PROTOCOL)
                .speaks(old, GATE_SESSION_SINCE)
                .build();
            assert_eq!(
                could_take(&view, &BTreeSet::new(), LOGIN, Need::Council),
                vec![mac]
            );
            assert_eq!(seat(&view, &settings), Ok(mac));
            assert!(could_take(&view, &BTreeSet::from([mac]), LOGIN, Need::Council).is_empty());
        }

        #[test]
        fn a_machine_without_the_project_logins_token_is_refused_with_no_review_gate_reason() {
            let (mac, _, settings) = two();
            let view = one(mac, 0, holds(&["someone-else"], false), PROTOCOL);
            assert_eq!(
                seat(&view, &settings).map_err(|r| r.reasons),
                Err(vec!["mac: no token for rawphp".to_owned()])
            );
        }

        #[test]
        fn a_machine_below_gate_session_since_or_create_login_since_is_skipped_naming_it() {
            let (mac, _, settings) = two();
            let view = one(mac, 0, plain(), GATE_SESSION_SINCE - 1);
            assert_eq!(
                seat(&view, &settings).map_err(|r| r.reasons),
                Err(vec![format!(
                    "mac: speaks protocol {0}, below SANDBOX_SINCE, speaks protocol {0}, below GATE_SESSION_SINCE",
                    GATE_SESSION_SINCE - 1
                )])
            );
            let view = one(mac, 0, plain(), CREATE_LOGIN_SINCE - 1);
            assert_eq!(
                seat(&view, &settings).map_err(|r| r.reasons),
                Err(vec![format!(
                    "mac: speaks protocol {0}, below SANDBOX_SINCE, speaks protocol {0}, below CREATE_LOGIN_SINCE",
                    CREATE_LOGIN_SINCE - 1
                )])
            );
        }

        #[test]
        fn a_machine_below_council_review_since_takes_no_seat_and_is_named_with_it() {
            let (mac, _, settings) = two();
            let view = one(mac, 0, plain(), COUNCIL_REVIEW_SINCE - 1);
            assert_eq!(
                seat(&view, &settings).map_err(|r| r.reasons),
                Err(vec![format!(
                    "mac: speaks protocol {0}, below SANDBOX_SINCE, speaks protocol {0}, below COUNCIL_REVIEW_SINCE",
                    COUNCIL_REVIEW_SINCE - 1
                )])
            );
            assert!(could_take(&view, &BTreeSet::new(), LOGIN, Need::Council).is_empty());
            let view = one(mac, 0, plain(), SANDBOX_SINCE);
            assert_eq!(seat(&view, &settings), Ok(mac));
        }

        #[test]
        fn a_machine_below_the_oldest_passing_claude_code_takes_no_seat() {
            let (mac, _, settings) = two();
            let running = |version: &str| MachineHeld {
                claude: Some(ClaudeCode {
                    version: Some(version.to_owned()),
                }),
                ..plain()
            };
            let view = one(mac, 0, running("2.1.300"), PROTOCOL);
            assert_eq!(
                seat(&view, &settings).map_err(|r| r.reasons),
                Err(vec![format!(
                    "mac: Claude Code 2.1.300 is older than {OLDEST_PASSING}, the version the contract tests last passed on"
                )])
            );
            assert!(could_take(&view, &BTreeSet::new(), LOGIN, Need::Council).is_empty());
            let view = one(mac, 0, running(&OLDEST_PASSING.to_string()), PROTOCOL);
            assert_eq!(seat(&view, &settings), Ok(mac));
        }
    }

    mod sandbox_since {
        use super::*;
        use foundry_proto::messages::{PROTOCOL, SANDBOX_SINCE};

        const NEEDS: [Need; 8] = [
            Need::Run,
            Need::Gate,
            Need::GateSession,
            Need::Council,
            Need::Arbiter,
            Need::Director,
            Need::Thread { slot: false },
            Need::Thread { slot: true },
        ];

        fn able() -> MachineHeld {
            MachineHeld {
                review: true,
                ..holds(&[LOGIN], true)
            }
        }

        #[test]
        fn a_machine_below_it_is_refused_every_need_but_a_gate_terminal() {
            for need in NEEDS {
                let refused = not_held(Some(&able()), Some(SANDBOX_SINCE - 1), LOGIN, need);
                if need == Need::Gate {
                    assert_eq!(refused, None);
                    continue;
                }
                let why = refused.unwrap_or_else(|| panic!("{need:?} was let through"));
                assert!(why.contains("SANDBOX_SINCE"), "{need:?}: {why}");
                assert_eq!(
                    not_held(Some(&able()), Some(PROTOCOL), LOGIN, need),
                    None,
                    "{need:?}"
                );
            }
        }

        #[test]
        fn a_machine_whose_protocol_is_not_known_is_refused_a_build_too() {
            let why = not_held(Some(&able()), None, LOGIN, Need::Run).unwrap();
            assert!(why.contains("SANDBOX_SINCE"), "{why}");
            assert_eq!(not_held(Some(&able()), None, LOGIN, Need::Gate), None);
        }

        #[test]
        fn the_login_reason_comes_first() {
            let why = not_held(Some(&able()), Some(SANDBOX_SINCE - 1), "other", Need::Run).unwrap();
            assert!(why.starts_with("no token for other, "), "{why}");
            assert!(why.contains("SANDBOX_SINCE"), "{why}");
        }

        #[test]
        fn a_build_is_placed_on_the_machine_that_speaks_it() {
            let (mac, vps, settings) = two();
            let view = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .sample(sample(vps, 3, 0.9))
                .held(mac, able())
                .held(vps, able())
                .online(mac)
                .online(vps)
                .speaks(mac, SANDBOX_SINCE - 1)
                .speaks(vps, PROTOCOL)
                .build();
            let placed = place_check(
                &view,
                &settings,
                LOGIN,
                Need::Run,
                &|_| 0,
                &ForGates::default(),
            );
            assert_eq!(placed, Ok(vps));
        }
    }

    mod director {
        use super::*;
        use crate::factory::worker::HostedView;
        use foundry_proto::factory::HostKind;
        use foundry_proto::messages::{ARBITER_SINCE, DIRECTOR_SINCE, SANDBOX_SINCE};

        fn director(view: &dyn FleetView, settings: &SharedSettings) -> Result<MachineId, Refused> {
            place_check(
                view,
                settings,
                LOGIN,
                Need::Director,
                &|_| 0,
                &ForGates::default(),
            )
        }

        #[test]
        fn an_unnamed_ruling_is_kept_from_a_machine_that_would_need_the_login() {
            use foundry_proto::messages::RULING_UNNAMED_SINCE;
            let (mac, vps, settings) = two();
            let old = RULING_UNNAMED_SINCE - 1;
            let ruler = |who: For<'_>, newer: u16| {
                let view = StoreView::builder()
                    .sample(sample(mac, 0, 0.1))
                    .held(mac, plain())
                    .online(mac)
                    .speaks(mac, old)
                    .sample(sample(vps, 0, 0.9))
                    .held(vps, plain())
                    .online(vps)
                    .speaks(vps, newer)
                    .build();
                place_check(
                    &view,
                    &settings,
                    who,
                    Need::Arbiter,
                    &|_| 0,
                    &ForGates::default(),
                )
                .map_err(|refused| (refused.waits(), refused.reasons))
            };
            assert_eq!(ruler(For::any(LOGIN), RULING_UNNAMED_SINCE), Ok(mac));
            assert_eq!(
                ruler(
                    For::any(LOGIN).above(Floor::UnnamedRuling),
                    RULING_UNNAMED_SINCE
                ),
                Ok(vps)
            );
            let why = format!("speaks protocol {old}, below RULING_UNNAMED_SINCE");
            assert_eq!(
                ruler(For::any(LOGIN).above(Floor::UnnamedRuling), old),
                Err((false, vec![format!("mac: {why}"), format!("vps: {why}")]))
            );
        }

        #[test]
        fn a_machine_below_director_since_is_skipped_with_a_reason_naming_it() {
            let (mac, _, settings) = two();
            let old = DIRECTOR_SINCE - 1;
            assert!(old >= ARBITER_SINCE);
            let view = one(mac, 0, plain(), old);
            assert_eq!(
                place_check(
                    &view,
                    &settings,
                    LOGIN,
                    Need::Arbiter,
                    &|_| 0,
                    &ForGates::default()
                )
                .map_err(|r| r.reasons),
                Err(vec![format!(
                    "mac: speaks protocol {old}, below SANDBOX_SINCE"
                )])
            );
            assert_eq!(
                director(&view, &settings).map_err(|r| r.reasons),
                Err(vec![format!(
                    "mac: speaks protocol {old}, below SANDBOX_SINCE, speaks protocol {old}, below DIRECTOR_SINCE"
                )])
            );
            let unknown = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .held(mac, plain())
                .online(mac)
                .protocol_unknown(mac)
                .build();
            assert_eq!(
                director(&unknown, &settings).map_err(|r| r.reasons),
                Err(vec![
                    "mac: its protocol is not known, so it may be below SANDBOX_SINCE, its protocol is not known, so it may be below DIRECTOR_SINCE".to_owned()
                ])
            );
            assert!(could_take(&view, &BTreeSet::new(), LOGIN, Need::Director).is_empty());
            let current = one(mac, 0, plain(), SANDBOX_SINCE);
            assert_eq!(director(&current, &settings), Ok(mac));
            assert_eq!(
                could_take(&current, &BTreeSet::new(), LOGIN, Need::Director),
                vec![mac]
            );
        }

        #[test]
        fn max_sessions_0_refuses_it_and_1_with_a_session_running_does_not() {
            let (mac, _, mut settings) = two();
            settings.limits.get_mut(&mac).unwrap().max_sessions = 1;
            let running = one(mac, 1, plain(), SANDBOX_SINCE);
            assert_eq!(director(&running, &settings), Ok(mac));
            assert_eq!(
                place_check(
                    &running,
                    &settings,
                    LOGIN,
                    Need::Director,
                    &|_| 2,
                    &ForGates::default()
                ),
                Ok(mac)
            );
            let full = one(mac, 4, plain(), SANDBOX_SINCE);
            assert_eq!(director(&full, &settings), Ok(mac));
            let paused = paused(settings, mac);
            assert!(director(&running, &paused).is_err());
            assert!(director(&one(mac, 0, plain(), SANDBOX_SINCE), &paused).is_err());
        }

        #[test]
        fn a_machine_without_the_project_logins_token_is_not_chosen() {
            let (mac, vps, settings) = two();
            let view = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .sample(sample(vps, 3, 0.9))
                .held(mac, holds(&["someone-else"], true))
                .held(vps, plain())
                .online(mac)
                .online(vps)
                .speaks(mac, SANDBOX_SINCE)
                .speaks(vps, SANDBOX_SINCE)
                .build();
            assert_eq!(director(&view, &settings), Ok(vps));
            let tokenless = one(mac, 0, holds(&["someone-else"], true), SANDBOX_SINCE);
            assert_eq!(
                director(&tokenless, &settings).map_err(|r| r.reasons),
                Err(vec!["mac: no token for rawphp".to_owned()])
            );
        }

        #[test]
        fn a_machine_with_no_review_gate_and_no_skill_is_chosen() {
            let (mac, _, settings) = two();
            let held = plain();
            assert!(!held.review && !held.skill);
            let view = one(mac, 0, held, SANDBOX_SINCE);
            assert_eq!(director(&view, &settings), Ok(mac));
        }

        #[test]
        fn a_vims_host_is_never_chosen() {
            let (mac, _, settings) = two();
            let host = VimsHost;
            let empty = StoreView::builder().build();
            let hosted = HostedView {
                fleet: &empty,
                host: Some((HostKind::Vims, &host)),
            };
            assert!(hosted.online(Target::Host(HostKind::Vims)));
            assert!(director(&hosted, &settings).is_err());
            assert!(could_take(&hosted, &BTreeSet::new(), LOGIN, Need::Director).is_empty());
            let fleet = one(mac, 0, plain(), SANDBOX_SINCE);
            let hosted = HostedView {
                fleet: &fleet,
                host: Some((HostKind::Vims, &host)),
            };
            assert_eq!(director(&hosted, &settings), Ok(mac));
            assert_eq!(
                could_take(&hosted, &BTreeSet::new(), LOGIN, Need::Director),
                vec![mac]
            );
        }
    }

    mod reviews_that_owe_settles {
        use super::*;
        use crate::factory::worker::FleetViewBuilder;
        use foundry_proto::factory::ProjectFactory;
        use foundry_proto::messages::{PROTOCOL, REVIEW_SETTLES_SINCE};
        use std::time::Duration;

        const REVIEWS: [Need; 3] = [Need::Gate, Need::GateSession, Need::Council];

        fn reviewer() -> MachineHeld {
            MachineHeld {
                review: true,
                ..holds(&[LOGIN], true)
            }
        }

        fn known(
            view: FleetViewBuilder,
            machine: MachineId,
            load: f64,
            speaks: u16,
        ) -> FleetViewBuilder {
            view.sample(sample(machine, 0, load))
                .held(machine, reviewer())
                .speaks(machine, speaks)
        }

        fn away(machine: MachineId, minutes: u64) -> StoreView {
            known(StoreView::builder(), machine, 0.1, REVIEW_SETTLES_SINCE)
                .unreachable(machine, Duration::from_secs(minutes * 60))
                .build()
        }

        #[test]
        fn a_paused_machine_is_no_reader_online_or_away() {
            let (mac, vps, settings) = two();
            let online = known(StoreView::builder(), mac, 0.1, REVIEW_SETTLES_SINCE)
                .online(mac)
                .build();
            let reader = |view: &StoreView, settings: &SharedSettings| {
                settles_reader(view, settings, LOGIN, Need::GateSession)
            };
            assert_eq!(reader(&online, &settings), Reach::Ready);
            let mut paused = settings.clone();
            paused.paused.insert(mac);
            let mut no_sessions = settings.clone();
            no_sessions.limits.insert(
                mac,
                Limits {
                    max_sessions: 0,
                    max_load_per_core: 4.0,
                    min_free_disk: Bytes(0),
                },
            );
            for stopped in [paused, no_sessions] {
                assert_eq!(reader(&online, &stopped), Reach::None);
                assert_eq!(reader(&away(mac, 1), &stopped), Reach::None);
                assert_eq!(reader(&away(vps, 1), &stopped), Reach::Away);
            }
        }

        #[test]
        fn a_machine_taken_out_of_the_settings_is_not_waited_for() {
            let (mac, _, mut settings) = two();
            let reader = |settings: &SharedSettings| {
                settles_reader(&away(mac, 0), settings, LOGIN, Need::GateSession)
            };
            assert_eq!(reader(&settings), Reach::Away);
            settings.machines.retain(|machine| machine.id != mac);
            assert_eq!(reader(&settings), Reach::None);
        }

        #[test]
        fn one_online_machine_that_reads_them_is_enough_whatever_the_others_speak() {
            let (mac, vps, settings) = two();
            let view = known(StoreView::builder(), mac, 0.1, REVIEW_SETTLES_SINCE - 1).online(mac);
            assert_eq!(
                settles_reader(&view.build(), &settings, LOGIN, Need::GateSession),
                Reach::None
            );
            let view = known(StoreView::builder(), mac, 0.1, REVIEW_SETTLES_SINCE - 1).online(mac);
            let view = known(view, vps, 0.1, REVIEW_SETTLES_SINCE).online(vps);
            assert_eq!(
                settles_reader(&view.build(), &settings, LOGIN, Need::GateSession),
                Reach::Ready
            );
        }

        #[test]
        fn a_reader_just_gone_offline_is_away_until_it_is_taken_as_gone() {
            let (mac, _, settings) = two();
            for (minutes, reader) in [
                (0, Reach::Away),
                (4, Reach::Away),
                (5, Reach::None),
                (60, Reach::None),
            ] {
                assert_eq!(
                    settles_reader(&away(mac, minutes), &settings, LOGIN, Need::GateSession),
                    reader,
                    "{minutes}"
                );
            }
        }

        #[test]
        fn an_online_machine_that_can_not_read_them_does_not_hide_a_reader_that_is_away() {
            let (mac, vps, settings) = two();
            let view = known(StoreView::builder(), mac, 0.1, REVIEW_SETTLES_SINCE - 1).online(mac);
            let view = known(view, vps, 0.1, REVIEW_SETTLES_SINCE)
                .unreachable(vps, Duration::from_secs(60))
                .build();
            assert_eq!(
                settles_reader(&view, &settings, LOGIN, Need::GateSession),
                Reach::Away
            );
        }

        #[test]
        fn a_machine_that_can_not_take_the_projects_reviews_is_no_reader() {
            let (mac, vps, mut settings) = two();
            let project = ProjectId::random();
            settings.project_factory.insert(
                project,
                ProjectFactory {
                    machines: [vps].into_iter().collect(),
                    ..Default::default()
                },
            );
            let view = known(StoreView::builder(), mac, 0.1, PROTOCOL)
                .online(mac)
                .build();
            let limited = For::project(LOGIN, &settings, project);
            assert_eq!(
                settles_reader(&view, &settings, limited, Need::GateSession),
                Reach::None
            );
            assert_eq!(
                settles_reader(&view, &settings, "someone-else", Need::GateSession),
                Reach::None
            );
            let no_review = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .held(mac, holds(&[LOGIN], true))
                .speaks(mac, PROTOCOL)
                .online(mac)
                .build();
            assert_eq!(
                settles_reader(&no_review, &settings, LOGIN, Need::GateSession),
                Reach::None
            );
        }

        #[test]
        fn a_review_that_owes_them_skips_a_roomier_machine_that_can_not_read_them() {
            let (mac, vps, settings) = two();
            let view = known(StoreView::builder(), mac, 0.1, REVIEW_SETTLES_SINCE - 1).online(mac);
            let view = known(view, vps, 0.8, REVIEW_SETTLES_SINCE)
                .online(vps)
                .build();
            let placed = |who: For<'_>, need| {
                place_check(&view, &settings, who, need, &|_| 0, &ForGates::default())
            };
            for need in REVIEWS {
                assert_eq!(placed(LOGIN.into(), need), Ok(mac), "{need:?}");
                assert_eq!(
                    placed(For::from(LOGIN).above(Floor::Settles), need),
                    Ok(vps),
                    "{need:?}"
                );
            }
            assert_eq!(
                placed(For::from(LOGIN).above(Floor::Settles), Need::Run),
                Ok(mac)
            );
        }

        #[test]
        fn a_review_that_owes_them_says_what_no_machine_speaks() {
            let (mac, _, settings) = two();
            let view = known(StoreView::builder(), mac, 0.1, REVIEW_SETTLES_SINCE - 1)
                .online(mac)
                .build();
            let refused = place_check(
                &view,
                &settings,
                For::from(LOGIN).above(Floor::Settles),
                Need::GateSession,
                &|_| 0,
                &ForGates::default(),
            )
            .unwrap_err();
            let said = refused.reasons.join("; ");
            assert!(said.contains("REVIEW_SETTLES_SINCE"), "{said}");
        }

        #[test]
        fn a_council_is_the_only_review_placed_on_its_own_need() {
            assert_eq!(Need::of_review(Review::Council), Need::Council);
            for review in [Review::Off, Review::ReviewGate, Review::Shadow] {
                assert_eq!(Need::of_review(review), Need::GateSession, "{review:?}");
            }
        }
    }

    mod allowed_machines {
        use super::*;
        use foundry_proto::factory::ProjectFactory;
        use foundry_proto::messages::PROTOCOL;

        const EVERY_NEED: [(Need, bool); 9] = [
            (Need::Run, true),
            (Need::Gate, true),
            (Need::GateSession, true),
            (Need::Council, true),
            (Need::Shadow, false),
            (Need::Arbiter, false),
            (Need::Director, false),
            (Need::ReleaseManager, false),
            (Need::Thread { slot: false }, false),
        ];

        fn project() -> ProjectId {
            ProjectId(uuid::Uuid::from_u128(0x70))
        }

        fn limited(mut settings: SharedSettings, machines: &[MachineId]) -> SharedSettings {
            settings.project_factory.insert(
                project(),
                ProjectFactory {
                    machines: machines.iter().copied().collect(),
                    ..Default::default()
                },
            );
            settings
        }

        fn view(machines: &[(MachineId, u32)]) -> StoreView {
            let mut view = StoreView::builder();
            for (machine, sessions) in machines {
                view = view
                    .sample(sample(*machine, *sessions, 0.1))
                    .held(
                        *machine,
                        MachineHeld {
                            review: true,
                            ..holds(&[LOGIN], true)
                        },
                    )
                    .online(*machine)
                    .speaks(*machine, PROTOCOL);
            }
            view.build()
        }

        fn claim(view: &StoreView, settings: &SharedSettings) -> Result<Target, Refused> {
            let who = For::project(LOGIN, settings, project());
            place_claim(
                view,
                settings,
                who,
                &mut Reserved::default(),
                &[],
                &[],
                Work::Fresh,
            )
        }

        #[test]
        fn a_run_a_gate_and_a_gate_session_keep_to_the_list_and_the_judging_sessions_do_not() {
            let (mac, vps, settings) = two();
            let settings = limited(settings, &[mac]);
            let view = view(&[(mac, 3), (vps, 0)]);
            for (need, keeps) in EVERY_NEED {
                let who = || For::project(LOGIN, &settings, project());
                let placed =
                    place_check(&view, &settings, who(), need, &|_| 0, &ForGates::default());
                assert_eq!(placed, Ok(if keeps { mac } else { vps }), "{need:?}");
                let could = could_take(&view, &BTreeSet::new(), who(), need);
                let all = if keeps { vec![mac] } else { vec![mac, vps] };
                assert_eq!(could, all, "{need:?}");
            }
        }

        #[test]
        fn a_project_with_no_list_is_placed_on_any_machine() {
            let (mac, vps, settings) = two();
            let settings = limited(settings, &[]);
            assert_eq!(allowed_machines(&settings, project()), None);
            assert_eq!(For::project(LOGIN, &settings, project()), For::any(LOGIN));
            assert_eq!(
                claim(&view(&[(mac, 3), (vps, 0)]), &settings),
                Ok(Target::Machine(vps))
            );
        }

        #[test]
        fn a_refusal_names_the_allowed_machines_alone_and_waits() {
            let (mac, vps, settings) = two();
            let settings = limited(settings, &[mac]);
            let refused = claim(&view(&[(mac, 4), (vps, 0)]), &settings).unwrap_err();
            assert_eq!(refused.reasons, ["mac: sessions 4 at limit 4"]);
            assert_eq!(refused.allowed, Allowed::Waiting);
            assert!(refused.waits());
            assert_eq!(
                refused.of_allowed_machines().as_deref(),
                Some("waiting for an allowed machine: mac: sessions 4 at limit 4")
            );
        }

        #[test]
        fn an_allowed_machine_that_never_said_how_busy_it_is_is_named_with_why() {
            let (mac, vps, settings) = two();
            let settings = limited(settings, &[mac]);
            let reasons = |view: StoreView, settings: &SharedSettings| {
                claim(&view, settings).unwrap_err().reasons
            };
            let silent = || StoreView::builder().sample(sample(vps, 0, 0.1)).online(vps);
            assert_eq!(reasons(silent().build(), &settings), ["mac: offline"]);
            assert_eq!(
                reasons(silent().online(mac).build(), &settings),
                ["mac: has not said how busy it is"]
            );
            let mut stopped = settings.clone();
            stopped.paused.insert(mac);
            assert_eq!(
                reasons(silent().online(mac).build(), &stopped),
                ["mac: paused"]
            );
        }

        #[test]
        fn an_allowed_machine_that_lacks_what_a_build_needs_makes_the_claim_wait() {
            let (mac, vps, settings) = two();
            let settings = limited(settings, &[mac]);
            let view = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .sample(sample(vps, 0, 0.1))
                .held(mac, holds(&[LOGIN], false))
                .held(vps, holds(&[LOGIN], true))
                .online(mac)
                .online(vps)
                .build();
            let refused = claim(&view, &settings).unwrap_err();
            assert!(!refused.busy && !refused.paused, "{refused:?}");
            assert!(refused.waits());
            assert_eq!(
                refused.reasons,
                ["mac: no factory-build skill; see docs/install.md"]
            );
        }

        #[test]
        fn a_list_whose_machines_all_left_the_fleet_allows_none() {
            let (mac, vps, mut settings) = two();
            settings.machines.retain(|machine| machine.id != mac);
            let settings = limited(settings, &[mac]);
            let view = view(&[(mac, 0), (vps, 0)]);
            let refused = claim(&view, &settings).unwrap_err();
            assert_eq!(refused.allowed, Allowed::NoneLeft);
            assert!(refused.waits());
            assert_eq!(
                refused.of_allowed_machines().as_deref(),
                Some(NO_ALLOWED_MACHINE_LEFT)
            );
            let who = For::project(LOGIN, &settings, project());
            let gate = place_gate(&view, &settings, who, false).unwrap_err();
            assert_eq!(gate.allowed, Allowed::NoneLeft);
        }

        #[test]
        fn a_stronger_project_keeps_only_the_machines_it_allows() {
            let (mac, vps, settings) = two();
            let view = view(&[(mac, 0), (vps, 1)]);
            let stronger = |machines: &[MachineId]| {
                [Kept {
                    machines: machines.iter().copied().collect(),
                    ..kept(LOGIN, "ios")
                }]
            };
            let claim = |kept: &[Kept]| {
                place_claim(
                    &view,
                    &settings,
                    LOGIN,
                    &mut Reserved::default(),
                    kept,
                    &[],
                    Work::Fresh,
                )
            };
            assert_eq!(claim(&stronger(&[mac])), Ok(Target::Machine(vps)));
            assert_eq!(claim(&stronger(&[vps])), Ok(Target::Machine(mac)));
            assert!(claim(&stronger(&[])).unwrap_err().all_kept);
        }
    }

    mod release_manager {
        use super::*;
        use crate::factory::worker::HostedView;
        use foundry_proto::factory::HostKind;
        use foundry_proto::messages::{QUEUE_NOTE_SINCE, RELEASE_MANAGER_SINCE, SANDBOX_SINCE};

        fn picked(
            view: &dyn FleetView,
            settings: &SharedSettings,
            here: u32,
        ) -> Result<MachineId, Vec<String>> {
            place_check(
                view,
                settings,
                LOGIN,
                Need::ReleaseManager,
                &|_| here,
                &ForGates::default(),
            )
            .map_err(|refused| refused.reasons)
        }

        #[test]
        fn a_machine_below_its_protocol_is_not_asked() {
            let (mac, _, settings) = two();
            let old = RELEASE_MANAGER_SINCE - 1;
            assert!(old >= SANDBOX_SINCE);
            let view = one(mac, 0, plain(), old);
            assert_eq!(
                picked(&view, &settings, 0),
                Err(vec![format!(
                    "mac: speaks protocol {old}, below RELEASE_MANAGER_SINCE"
                )])
            );
            assert!(could_take(&view, &BTreeSet::new(), LOGIN, Need::ReleaseManager).is_empty());
            let current = one(mac, 0, plain(), RELEASE_MANAGER_SINCE);
            assert_eq!(picked(&current, &settings, 0), Ok(mac));
            assert_eq!(
                could_take(&current, &BTreeSet::new(), LOGIN, Need::ReleaseManager),
                vec![mac]
            );
        }

        #[test]
        fn a_paused_machine_takes_none_and_a_full_one_does() {
            let (mac, _, mut settings) = two();
            settings.limits.get_mut(&mac).unwrap().max_sessions = 1;
            for (sessions, here) in [(1, 0), (1, 2), (4, 0)] {
                let view = one(mac, sessions, plain(), RELEASE_MANAGER_SINCE);
                assert_eq!(
                    picked(&view, &settings, here),
                    Ok(mac),
                    "{sessions} sessions, {here} placed"
                );
            }
            let paused = paused(settings, mac);
            let view = one(mac, 0, plain(), RELEASE_MANAGER_SINCE);
            assert!(picked(&view, &paused, 0).is_err());
        }

        #[test]
        fn a_question_with_a_note_goes_only_to_a_machine_that_reads_one() {
            let (mac, _, settings) = two();
            let noted = |speaks| {
                let view = one(mac, 0, plain(), speaks);
                let need = Need::NotedReleaseManager;
                let here = ForGates::default();
                place_check(&view, &settings, LOGIN, need, &|_| 0, &here)
                    .map_err(|refused| refused.reasons)
            };
            let old = QUEUE_NOTE_SINCE - 1;
            assert_eq!(
                noted(old),
                Err(vec![format!(
                    "mac: speaks protocol {old}, below QUEUE_NOTE_SINCE"
                )])
            );
            assert_eq!(noted(QUEUE_NOTE_SINCE), Ok(mac));
            assert_eq!(picked(&one(mac, 0, plain(), old), &settings, 0), Ok(mac));
        }

        #[test]
        fn a_machine_without_the_project_logins_token_is_not_chosen() {
            let (mac, _, settings) = two();
            let held = holds(&["someone-else"], true);
            assert_eq!(
                picked(&one(mac, 0, held, RELEASE_MANAGER_SINCE), &settings, 0),
                Err(vec!["mac: no token for rawphp".to_owned()])
            );
        }

        #[test]
        fn a_vims_host_is_never_chosen() {
            let (mac, _, settings) = two();
            let host = VimsHost;
            let empty = StoreView::builder().build();
            let fleet = one(mac, 0, plain(), RELEASE_MANAGER_SINCE);
            for (fleet, chosen) in [(&empty, None), (&fleet, Some(mac))] {
                let hosted = HostedView {
                    fleet,
                    host: Some((HostKind::Vims, &host)),
                };
                assert!(hosted.online(Target::Host(HostKind::Vims)));
                assert_eq!(picked(&hosted, &settings, 0).ok(), chosen);
                assert_eq!(
                    could_take(&hosted, &BTreeSet::new(), LOGIN, Need::ReleaseManager),
                    Vec::from_iter(chosen)
                );
            }
        }
    }

    mod director_thread {
        use super::*;
        use crate::factory::worker::HostedView;
        use foundry_proto::factory::HostKind;
        use foundry_proto::messages::{DIRECTOR_CALLS_SINCE, DIRECTOR_THREAD_SINCE};

        fn fleet(machines: &[(MachineId, u32, u16)]) -> StoreView {
            let mut view = StoreView::builder();
            for (machine, sessions, speaks) in machines {
                view = view
                    .sample(sample(*machine, *sessions, 0.1))
                    .online(*machine)
                    .speaks(*machine, *speaks);
            }
            view.build()
        }

        fn thread(
            view: &dyn FleetView,
            settings: &SharedSettings,
            coordinator: MachineId,
            slot: bool,
        ) -> Result<MachineId, ThreadRefused> {
            place_thread(
                view,
                settings,
                coordinator,
                slot,
                &|_| 0,
                &ForGates::default(),
            )
        }

        #[test]
        fn a_machine_that_holds_no_login_takes_a_thread_session() {
            let (mac, _, settings) = two();
            let unsaid = fleet(&[(mac, 0, DIRECTOR_CALLS_SINCE)]);
            let none = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .held(mac, holds(&[], false))
                .online(mac)
                .speaks(mac, DIRECTOR_CALLS_SINCE)
                .build();
            for view in [&unsaid, &none] {
                for slot in [false, true] {
                    assert_eq!(thread(view, &settings, mac, slot), Ok(mac));
                    assert_eq!(
                        could_take(view, &BTreeSet::new(), "", Need::Thread { slot }),
                        vec![mac]
                    );
                }
            }
        }

        #[test]
        fn a_machine_below_director_thread_since_is_refused_by_its_name() {
            let (mac, vps, settings) = two();
            let old = DIRECTOR_THREAD_SINCE - 1;
            let view = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .sample(sample(vps, 0, 0.1))
                .online(mac)
                .online(vps)
                .speaks(mac, old)
                .protocol_unknown(vps)
                .build();
            for slot in [false, true] {
                assert_eq!(
                    thread(&view, &settings, mac, slot),
                    Err(ThreadRefused {
                        reasons: vec![
                            format!(
                                "mac: speaks protocol {old}, below SANDBOX_SINCE, \
                                 speaks protocol {old}, below DIRECTOR_THREAD_SINCE"
                            ),
                            "vps: its protocol is not known, so it may be below SANDBOX_SINCE, \
                             its protocol is not known, so it may be below DIRECTOR_THREAD_SINCE"
                                .to_owned(),
                        ],
                        paused: false,
                    })
                );
            }
        }

        #[test]
        fn a_machine_that_has_the_records_and_not_the_calls_is_refused_by_the_calls_name() {
            let (mac, _, settings) = two();
            let old = DIRECTOR_CALLS_SINCE - 1;
            assert!(old >= DIRECTOR_THREAD_SINCE);
            let view = fleet(&[(mac, 0, old)]);
            for slot in [false, true] {
                assert_eq!(
                    thread(&view, &settings, mac, slot).unwrap_err().reasons,
                    [format!(
                        "mac: speaks protocol {old}, below DIRECTOR_CALLS_SINCE"
                    )]
                );
            }
        }

        #[test]
        fn a_paused_machine_takes_neither_kind() {
            let (mac, vps, settings) = two();
            let view = fleet(&[
                (mac, 0, DIRECTOR_CALLS_SINCE),
                (vps, 3, DIRECTOR_CALLS_SINCE),
            ]);
            for paused in [mac, vps] {
                let mut listed = settings.clone();
                listed.paused.insert(paused);
                let mut limited = settings.clone();
                limited.limits.get_mut(&paused).unwrap().max_sessions = 0;
                let other = if paused == mac { vps } else { mac };
                for settings in [&listed, &limited] {
                    for slot in [false, true] {
                        assert_eq!(thread(&view, settings, paused, slot), Ok(other));
                    }
                }
            }
        }

        #[test]
        fn paused_is_said_only_when_every_machine_that_could_take_it_is_paused() {
            let (mac, vps, settings) = two();
            let mut both = settings.clone();
            both.paused.extend([mac, vps]);
            let mut one = settings;
            one.paused.insert(mac);
            let current = fleet(&[
                (mac, 0, DIRECTOR_CALLS_SINCE),
                (vps, 0, DIRECTOR_CALLS_SINCE),
            ]);
            let old = fleet(&[
                (mac, 0, DIRECTOR_CALLS_SINCE),
                (vps, 0, DIRECTOR_CALLS_SINCE - 1),
            ]);
            let loaded = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .sample(sample(vps, 0, 9.0))
                .online(mac)
                .online(vps)
                .speaks(mac, DIRECTOR_CALLS_SINCE)
                .speaks(vps, DIRECTOR_CALLS_SINCE)
                .build();
            for slot in [false, true] {
                let all = thread(&current, &both, mac, slot).unwrap_err();
                assert_eq!(all.reasons, ["mac: paused", "vps: paused"]);
                assert!(all.paused);
                assert!(thread(&old, &one, mac, slot).unwrap_err().paused);
                assert!(!thread(&loaded, &one, mac, slot).unwrap_err().paused);
                let none = StoreView::builder().build();
                assert!(!thread(&none, &one, mac, slot).unwrap_err().paused);
            }
        }

        #[test]
        fn a_host_is_never_chosen() {
            let (mac, _, settings) = two();
            let host = VimsHost;
            let empty = StoreView::builder().build();
            let hosted = HostedView {
                fleet: &empty,
                host: Some((HostKind::Vims, &host)),
            };
            for slot in [false, true] {
                assert!(thread(&hosted, &settings, mac, slot).is_err());
            }
            let current = fleet(&[(mac, 0, DIRECTOR_CALLS_SINCE)]);
            let hosted = HostedView {
                fleet: &current,
                host: Some((HostKind::Vims, &host)),
            };
            for slot in [false, true] {
                assert_eq!(thread(&hosted, &settings, mac, slot), Ok(mac));
            }
        }

        #[test]
        fn a_conversation_goes_to_the_acting_coordinator_and_a_hand_off_where_placement_picks() {
            let (mac, vps, settings) = two();
            let view = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .sample(sample(vps, 3, 0.9))
                .online(mac)
                .online(vps)
                .speaks(mac, DIRECTOR_CALLS_SINCE)
                .speaks(vps, DIRECTOR_CALLS_SINCE)
                .build();
            assert_eq!(thread(&view, &settings, vps, false), Ok(vps));
            assert_eq!(thread(&view, &settings, mac, false), Ok(mac));
            assert_eq!(thread(&view, &settings, vps, true), Ok(mac));
        }

        #[test]
        fn a_conversation_the_coordinator_cannot_take_goes_to_the_first_other_machine() {
            let (mac, vps, settings) = two();
            let third = MachineId::random();
            let view = StoreView::builder()
                .sample(sample(vps, 3, 0.9))
                .sample(sample(mac, 0, 0.1))
                .sample(sample(third, 0, 0.05))
                .online(mac)
                .online(vps)
                .speaks(mac, DIRECTOR_CALLS_SINCE)
                .speaks(vps, DIRECTOR_CALLS_SINCE)
                .speaks(third, DIRECTOR_CALLS_SINCE)
                .build();
            assert_eq!(thread(&view, &settings, third, false), Ok(mac));
        }

        #[test]
        fn a_session_limit_reached_does_not_hold_either_kind_back() {
            let (mac, _, settings) = two();
            let view = fleet(&[(mac, 40, DIRECTOR_CALLS_SINCE)]);
            for slot in [false, true] {
                assert_eq!(thread(&view, &settings, mac, slot), Ok(mac));
            }
        }

        #[test]
        fn a_machine_kept_for_a_waiting_gate_is_kept_from_a_hand_off_and_not_a_conversation() {
            let (mac, _, settings) = two();
            let view = fleet(&[(mac, 0, DIRECTOR_CALLS_SINCE)]);
            let kept = ForGates {
                machines: BTreeSet::from([mac]),
                gates: 1,
            };
            assert_eq!(
                place_thread(&view, &settings, mac, true, &|_| 0, &kept),
                Err(ThreadRefused {
                    reasons: vec!["mac: kept for a waiting gate".to_owned()],
                    paused: false,
                })
            );
            assert_eq!(
                place_thread(&view, &settings, mac, false, &|_| 0, &kept),
                Ok(mac)
            );
        }
    }

    mod machine_pause {
        use super::*;
        use foundry_proto::messages::PROTOCOL;

        const NEEDS: [Need; 5] = [
            Need::Run,
            Need::Gate,
            Need::GateSession,
            Need::Arbiter,
            Need::Director,
        ];

        fn able() -> MachineHeld {
            MachineHeld {
                review: true,
                ..holds(&[LOGIN], true)
            }
        }

        fn fleet(samples: &[Record<MachineSample>]) -> StoreView {
            let mut view = StoreView::builder();
            for sample in samples {
                view = view
                    .sample(sample.clone())
                    .held(sample.owner, able())
                    .online(sample.owner)
                    .speaks(sample.owner, PROTOCOL);
            }
            view.build()
        }

        fn stopped(mut settings: SharedSettings, machines: &[MachineId]) -> SharedSettings {
            settings.paused.extend(machines.iter().copied());
            settings
        }

        fn checked(
            view: &StoreView,
            settings: &SharedSettings,
            need: Need,
        ) -> Result<MachineId, Refused> {
            place_check(view, settings, LOGIN, need, &|_| 0, &ForGates::default())
        }

        #[test]
        fn a_paused_machine_takes_no_work_of_any_need() {
            let (mac, vps, settings) = two();
            let settings = stopped(settings, &[mac]);
            let view = fleet(&[sample(mac, 0, 0.1), sample(vps, 3, 0.9)]);
            for need in NEEDS {
                assert_eq!(checked(&view, &settings, need), Ok(vps), "{need:?}");
            }
            assert_eq!(
                place_run(&view, &settings, LOGIN, &mut Reserved::default()),
                Ok(Target::Machine(vps))
            );
            assert_eq!(
                place_claim(
                    &view,
                    &settings,
                    LOGIN,
                    &mut Reserved::default(),
                    &[],
                    &[],
                    Work::Fresh
                ),
                Ok(Target::Machine(vps))
            );
            for review_gate in [false, true] {
                assert_eq!(
                    place_gate(&view, &settings, LOGIN, review_gate),
                    Ok(Target::Machine(vps))
                );
            }
        }

        #[test]
        fn with_every_machine_paused_each_need_is_refused_as_paused_and_not_busy() {
            let (mac, vps, settings) = two();
            let settings = stopped(settings, &[mac, vps]);
            let view = fleet(&[sample(mac, 0, 0.1), sample(vps, 0, 0.1)]);
            for need in NEEDS {
                let refused = checked(&view, &settings, need).unwrap_err();
                assert!(refused.paused, "{need:?}");
                assert!(!refused.busy, "{need:?}");
                assert_eq!(refused.reasons, ["mac: paused", "vps: paused"], "{need:?}");
            }
            let refused = place_claim(
                &view,
                &settings,
                LOGIN,
                &mut Reserved::default(),
                &[],
                &[],
                Work::Fresh,
            )
            .unwrap_err();
            assert!(refused.paused && !refused.busy);
        }

        #[test]
        fn could_take_leaves_out_a_paused_machine() {
            let (mac, vps, _) = two();
            let view = fleet(&[sample(mac, 0, 0.1), sample(vps, 0, 0.1)]);
            for need in NEEDS {
                assert_eq!(
                    could_take(&view, &BTreeSet::from([mac]), LOGIN, need),
                    vec![vps],
                    "{need:?}"
                );
            }
        }

        #[test]
        fn a_paused_machine_beside_a_busy_one_is_refused_as_paused_and_busy() {
            let (mac, vps, settings) = two();
            let settings = stopped(settings, &[mac]);
            let view = fleet(&[sample(mac, 0, 0.1), sample(vps, 4, 1.5)]);
            for need in [Need::Gate, Need::GateSession, Need::Arbiter, Need::Director] {
                let refused = checked(&view, &settings, need).unwrap_err();
                assert!(refused.paused, "{need:?}");
                assert!(refused.busy, "{need:?}");
            }
        }

        #[test]
        fn a_session_limit_of_0_counts_as_paused_for_a_gate_session() {
            let (mac, _, settings) = two();
            let mut settings = settings;
            settings.limits.get_mut(&mac).unwrap().max_sessions = 0;
            let view = fleet(&[sample(mac, 0, 0.1)]);
            for need in [Need::GateSession, Need::Arbiter, Need::Director] {
                let refused = checked(&view, &settings, need).unwrap_err();
                assert!(refused.paused, "{need:?}");
                assert!(!refused.busy, "{need:?}");
            }
            let refused = place_claim(
                &view,
                &settings,
                LOGIN,
                &mut Reserved::default(),
                &[],
                &[],
                Work::Fresh,
            )
            .unwrap_err();
            assert!(refused.paused && !refused.busy);
        }

        #[test]
        fn a_session_limit_of_0_with_no_pause_still_refuses_runs() {
            let (mac, _, settings) = two();
            let mut settings = settings;
            settings.limits.get_mut(&mac).unwrap().max_sessions = 0;
            assert!(settings.paused.is_empty());
            let view = fleet(&[sample(mac, 0, 0.1)]);
            assert_eq!(
                place_run(&view, &settings, LOGIN, &mut Reserved::default()),
                Err(vec!["mac: sessions 0 at limit 0".to_owned()])
            );
            assert_eq!(
                place_claim(
                    &view,
                    &settings,
                    LOGIN,
                    &mut Reserved::default(),
                    &[],
                    &[],
                    Work::Fresh
                )
                .map_err(|r| r.reasons),
                Err(vec!["mac: sessions 0 at limit 0".to_owned()])
            );
        }

        #[test]
        fn a_paused_machine_beside_an_offline_one_is_not_refused_as_paused() {
            let (mac, vps, settings) = two();
            let settings = stopped(settings, &[mac]);
            let view = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .sample(sample(vps, 0, 0.1))
                .held(mac, able())
                .held(vps, able())
                .online(mac)
                .speaks(mac, PROTOCOL)
                .speaks(vps, PROTOCOL)
                .build();
            let refused = checked(&view, &settings, Need::GateSession).unwrap_err();
            assert!(!refused.paused);
            assert!(!refused.busy);
        }

        #[test]
        fn a_paused_machine_beside_one_that_keeps_the_archived_workspace_is_not_refused_as_paused()
        {
            let (mac, vps, settings) = two();
            let settings = stopped(settings, &[mac]);
            let view = fleet(&[sample(mac, 0, 0.1), sample(vps, 0, 0.1)]);
            let refused = place_claim(
                &view,
                &settings,
                LOGIN,
                &mut Reserved::default(),
                &[],
                &[vps],
                Work::Fresh,
            )
            .unwrap_err();
            assert!(!refused.paused, "{refused:?}");
            assert!(!refused.busy, "{refused:?}");
        }

        #[test]
        fn a_paused_machine_beside_one_kept_for_another_project_is_not_refused_as_paused() {
            let (mac, vps, settings) = two();
            let settings = stopped(settings, &[mac]);
            let view = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .sample(sample(vps, 0, 0.1))
                .held(mac, able())
                .held(vps, holds(&[LOGIN, "other"], true))
                .online(mac)
                .online(vps)
                .speaks(mac, PROTOCOL)
                .speaks(vps, PROTOCOL)
                .build();
            let keep = [kept("other", "alpha")];
            let refused = place_claim(
                &view,
                &settings,
                LOGIN,
                &mut Reserved::default(),
                &keep,
                &[],
                Work::Fresh,
            )
            .unwrap_err();
            assert_eq!(refused.reasons, ["mac: paused", "vps: kept for alpha"]);
            assert!(!refused.paused, "{refused:?}");
            assert!(!refused.busy, "{refused:?}");
        }

        #[test]
        fn a_paused_machine_beside_one_short_of_disk_is_not_refused_as_paused() {
            let (mac, vps, settings) = two();
            let settings = stopped(settings, &[mac]);
            let mut low = sample(vps, 0, 0.1);
            low.body.free_data_volume = Bytes(1_000);
            let view = fleet(&[sample(mac, 0, 0.1), low]);
            let refused = checked(&view, &settings, Need::Gate).unwrap_err();
            assert!(!refused.paused);
        }

        #[test]
        fn a_machine_that_cannot_take_the_work_does_not_stop_a_pause_counting() {
            let (mac, vps, settings) = two();
            let settings = stopped(settings, &[mac]);
            let view = StoreView::builder()
                .sample(sample(mac, 0, 0.1))
                .sample(sample(vps, 0, 0.1))
                .held(mac, able())
                .held(vps, holds(&["someone-else"], true))
                .online(mac)
                .online(vps)
                .speaks(mac, PROTOCOL)
                .speaks(vps, PROTOCOL)
                .build();
            let refused = checked(&view, &settings, Need::Gate).unwrap_err();
            assert!(refused.paused);
            assert_eq!(refused.reasons, ["mac: paused", "vps: no token for rawphp"]);
        }

        #[test]
        fn a_paused_machine_is_not_kept_for_a_waiting_gate() {
            let (mac, vps, settings) = two();
            let settings = stopped(settings, &[mac]);
            let view = fleet(&[sample(mac, 0, 0.1), sample(vps, 4, 0.1)]);
            let for_gates = ForGates {
                machines: BTreeSet::from([mac]),
                gates: 1,
            };
            let refused = pick(
                &view,
                &settings,
                &LOGIN.into(),
                &|_| 0,
                &settings.limits,
                &[],
                &[],
                &for_gates,
                Need::Run,
                Work::Fresh,
            )
            .unwrap_err();
            assert_eq!(
                refused.reasons,
                ["mac: paused", "vps: sessions 4 at limit 4"]
            );
            assert!(!refused.all_gates);
            assert_eq!(refused.gates, 0);
            assert!(refused.paused && refused.busy);
        }
    }

    mod not_heard_from_the_coordinator {
        use super::*;

        fn able() -> MachineHeld {
            MachineHeld {
                review: true,
                ..holds(&[LOGIN], true)
            }
        }

        const UNHEARD: &str = "vps: has not heard from the coordinator for over 5 minutes";
        const EVERY_NEED: [(Need, bool); 8] = [
            (Need::Run, true),
            (Need::GateSession, true),
            (Need::Arbiter, true),
            (Need::Director, true),
            (Need::ReleaseManager, true),
            (Need::Council, true),
            (Need::Shadow, true),
            (Need::Gate, false),
        ];

        fn project() -> ProjectId {
            ProjectId(uuid::Uuid::from_u128(7))
        }

        fn who() -> For<'static> {
            For::any(LOGIN).heard_in(project())
        }

        fn unheard(projects: &[ProjectId]) -> MachineHeld {
            MachineHeld {
                unheard: projects.to_vec(),
                ..able()
            }
        }

        fn view(machines: &[(MachineId, MachineHeld)]) -> StoreView {
            let mut view = StoreView::builder();
            for (machine, held) in machines {
                view = view
                    .sample(sample(*machine, 0, 0.1))
                    .held(*machine, held.clone())
                    .online(*machine);
            }
            view.build()
        }

        fn check(
            view: &StoreView,
            settings: &SharedSettings,
            who: For<'_>,
            need: Need,
        ) -> Result<MachineId, Refused> {
            place_check(view, settings, who, need, &|_| 0, &ForGates::default())
        }

        #[test]
        fn a_machine_takes_no_session_until_it_hears_the_coordinator_and_the_work_waits() {
            let (_, vps, settings) = two();
            let view = view(&[(vps, unheard(&[project()]))]);
            for (need, refuses) in EVERY_NEED {
                let placed = check(&view, &settings, who(), need);
                let could = could_take(&view, &BTreeSet::new(), who(), need);
                if !refuses {
                    assert_eq!((placed, could), (Ok(vps), vec![vps]), "{need:?}");
                    continue;
                }
                let refused = placed.unwrap_err();
                assert_eq!(refused.reasons, [UNHEARD], "{need:?}");
                assert!(refused.unheard && refused.waits(), "{need:?}");
                assert_eq!(could, [], "{need:?}");
            }
        }

        #[test]
        fn the_work_goes_to_a_machine_that_hears_the_coordinator() {
            let (mac, vps, settings) = two();
            let view = view(&[(mac, able()), (vps, unheard(&[project()]))]);
            for (need, _) in EVERY_NEED.into_iter().filter(|(_, refuses)| *refuses) {
                assert_eq!(check(&view, &settings, who(), need), Ok(mac), "{need:?}");
            }
        }

        #[test]
        fn another_projects_coordinator_does_not_matter() {
            let (_, vps, settings) = two();
            let view = view(&[(vps, unheard(&[ProjectId(uuid::Uuid::from_u128(8))]))]);
            assert_eq!(check(&view, &settings, who(), Need::Run), Ok(vps));
        }

        #[test]
        fn a_machine_that_could_not_take_it_anyway_is_named_for_that() {
            let (_, vps, settings) = two();
            let mut held = unheard(&[project()]);
            held.logins.clear();
            let refused = check(&view(&[(vps, held)]), &settings, who(), Need::Run).unwrap_err();
            assert_eq!(refused.reasons, ["vps: no token for rawphp"]);
            assert!(!refused.unheard && !refused.waits());
        }

        #[test]
        fn a_paused_machine_beside_it_is_not_what_the_work_waits_for() {
            let (mac, vps, mut settings) = two();
            settings.paused.insert(mac);
            let view = view(&[(mac, able()), (vps, unheard(&[project()]))]);
            let refused = check(&view, &settings, who(), Need::Run).unwrap_err();
            assert_eq!(refused.reasons, ["mac: paused", UNHEARD]);
            assert!(refused.unheard && !refused.paused);
        }
    }

    mod fleet_limits {
        use super::*;

        fn followed(max_sessions: u32) -> (MachineId, SharedSettings) {
            let (mac, _, settings) = two();
            let settings = SharedSettings {
                limits: Default::default(),
                fleet_limits: Some(Limits {
                    max_sessions,
                    ..Limits::NONE
                }),
                ..settings
            };
            (mac, settings)
        }

        #[test]
        fn a_claim_is_refused_at_the_fleets_session_limit() {
            let (mac, settings) = followed(2);
            let claimed = |sessions| {
                let view = one(mac, sessions, holds(&[LOGIN], true), PROTOCOL);
                place_claim(
                    &view,
                    &settings,
                    LOGIN,
                    &mut Reserved::default(),
                    &[],
                    &[],
                    Work::Fresh,
                )
                .map_err(|refused| refused.reasons)
            };
            assert_eq!(claimed(1), Ok(Target::Machine(mac)));
            assert_eq!(
                claimed(2),
                Err(vec!["mac: sessions 2 at limit 2".to_owned()])
            );
        }

        #[test]
        fn a_gate_session_is_refused_at_a_fleet_limit_of_no_sessions() {
            let held = MachineHeld {
                review: true,
                ..plain()
            };
            for (max_sessions, taken) in [(0, false), (1, true)] {
                let (mac, settings) = followed(max_sessions);
                let view = one(mac, 0, held.clone(), PROTOCOL);
                let placed = place_check(
                    &view,
                    &settings,
                    LOGIN,
                    Need::GateSession,
                    &|_| 0,
                    &ForGates::default(),
                );
                assert_eq!(placed.is_ok(), taken, "{placed:?}");
            }
        }

        #[test]
        fn a_gate_goes_past_the_fleets_session_limit_and_its_pause() {
            let held = MachineHeld {
                review: true,
                ..holds(&[LOGIN], true)
            };
            for (need, max_sessions) in [(Need::Gate, 0), (Need::Gate, 2), (Need::GateSession, 2)] {
                let (mac, settings) = followed(max_sessions);
                let view = one(mac, 2, held.clone(), PROTOCOL);
                let placed =
                    place_check(&view, &settings, LOGIN, need, &|_| 0, &ForGates::default());
                assert_eq!(placed, Ok(mac), "{need:?} at {max_sessions}");
            }
        }
    }

    mod a_login_in_another_case {
        use super::*;
        use crate::git_auth::first_login_with_token;
        use crate::secrets::{MemorySecrets, Secrets, github_logins};
        use foundry_proto::messages::LOGIN_CASE_SINCE;

        const OLDER: u16 = LOGIN_CASE_SINCE - 1;

        #[test]
        fn a_gate_is_placed_where_the_login_is_held_in_another_case() {
            let (mac, _, settings) = two();
            let view = one(mac, 0, holds(&["RawPHP"], true), PROTOCOL);
            assert_eq!(
                place_gate(&view, &settings, LOGIN, false),
                Ok(Target::Machine(mac))
            );
        }

        #[test]
        fn a_login_that_differs_by_more_than_case_is_still_refused() {
            let (mac, _, settings) = two();
            let view = one(
                mac,
                0,
                holds(&["RawPHP2", "Raw-PHP", "RawPH"], true),
                PROTOCOL,
            );
            assert_eq!(
                place_run(&view, &settings, LOGIN, &mut Reserved::default()),
                Err(vec!["mac: no token for rawphp".to_owned()])
            );
        }

        #[test]
        fn a_machine_is_kept_for_a_project_whose_login_it_holds_in_another_case() {
            let (mac, _, settings) = two();
            let view = one(mac, 0, holds(&[LOGIN, "FM_BOT"], true), PROTOCOL);
            let refused = |login| {
                place_claim(
                    &view,
                    &settings,
                    LOGIN,
                    &mut Reserved::default(),
                    &[kept(login, "alpha")],
                    &[],
                    Work::Fresh,
                )
                .map_err(|refused| refused.reasons)
            };
            assert_eq!(
                refused("fm_bot"),
                Err(vec!["mac: kept for alpha".to_owned()])
            );
            assert_eq!(refused("fm_bots"), Ok(Target::Machine(mac)));
        }

        fn picked(on: &[&str], of_mac: &[&str], of_vps: &[&str]) -> (Target, MachineId, MachineId) {
            let (mac, vps, settings) = two();
            let settings = with_factories(settings, on);
            let view = StoreView::builder()
                .sample(sample(mac, 1, 0.6))
                .sample(sample(vps, 0, 0.1))
                .held(mac, holds(of_mac, true))
                .held(vps, holds(of_vps, true))
                .online(mac)
                .online(vps)
                .build();
            let target = place_run(&view, &settings, LOGIN, &mut Reserved::default()).unwrap();
            (target, mac, vps)
        }

        #[test]
        fn a_machine_is_as_wide_as_the_accounts_it_holds_in_any_case() {
            for (listed, held) in [("fm_bot", "FM_BOT"), ("FM_BOT", "fm_bot")] {
                let (target, mac, _) = picked(&[LOGIN, listed], &[LOGIN], &[LOGIN, held]);
                assert_eq!(target, Target::Machine(mac), "{listed} held as {held}");
            }
        }

        #[test]
        fn one_account_in_two_spellings_makes_a_machine_no_wider() {
            let (target, _, vps) = picked(&[LOGIN, "RawPHP"], &[LOGIN], &[LOGIN, "RawPHP"]);
            assert_eq!(target, Target::Machine(vps));
        }

        #[test]
        fn a_run_is_placed_as_the_first_login_listed_that_the_machine_holds_in_any_case() {
            let secrets = MemorySecrets::default();
            for held in ["FM_BOT", "octo"] {
                secrets
                    .set(&format!("github:{held}"), &format!("token-of-{held}"))
                    .unwrap();
            }
            let (mac, _, settings) = two();
            let held = MachineHeld {
                logins: github_logins(&secrets).unwrap(),
                ..holds(&[], true)
            };
            let view = one(mac, 0, held, PROTOCOL);
            for (listed, acting) in [(["fm_bot", "octo"], "fm_bot"), (["octo", "fm_bot"], "octo")] {
                let login = first_login_with_token(&secrets, &listed.map(str::to_owned))
                    .unwrap()
                    .unwrap();
                assert_eq!(login, acting);
                assert_eq!(
                    place_run(&view, &settings, login.as_str(), &mut Reserved::default()),
                    Ok(Target::Machine(mac)),
                    "{acting}"
                );
            }
        }

        fn too_old() -> String {
            format!(
                "no token for {LOGIN} in that letter case: speaks protocol {OLDER}, below LOGIN_CASE_SINCE"
            )
        }

        #[test]
        fn a_case_only_match_counts_from_the_build_that_finds_its_token() {
            let held = holds(&["RawPHP"], true);
            for need in [Need::Run, Need::Gate] {
                let why = |speaks| not_held(Some(&held), speaks, LOGIN, need);
                assert_eq!(why(Some(OLDER)), Some(too_old()), "{need:?}");
                assert_eq!(why(Some(LOGIN_CASE_SINCE)), None, "{need:?}");
                assert_eq!(why(Some(LOGIN_CASE_SINCE + 1)), None, "{need:?}");
            }
            let unknown = not_held(Some(&held), None, LOGIN, Need::Gate);
            assert_eq!(
                unknown.as_deref(),
                Some(
                    "no token for rawphp in that letter case: its protocol is not known, so it may be below LOGIN_CASE_SINCE"
                )
            );
        }

        #[test]
        fn an_exact_match_counts_on_any_build() {
            for logins in [&[LOGIN][..], &["RawPHP", LOGIN]] {
                let held = holds(logins, true);
                assert_eq!(not_held(Some(&held), Some(OLDER), LOGIN, Need::Run), None);
                assert_eq!(not_held(Some(&held), None, LOGIN, Need::Gate), None);
            }
        }

        #[test]
        fn a_run_passes_over_an_older_machine_for_one_that_finds_the_token() {
            let (mac, vps, settings) = two();
            let fleet = |of_mac: &str| {
                StoreView::builder()
                    .sample(sample(mac, 0, 0.1))
                    .sample(sample(vps, 2, 0.8))
                    .held(mac, holds(&[of_mac], true))
                    .held(vps, holds(&["RawPHP"], true))
                    .online(mac)
                    .online(vps)
                    .speaks(mac, OLDER)
                    .build()
            };
            let placed =
                |view: &StoreView| place_run(view, &settings, LOGIN, &mut Reserved::default());
            assert_eq!(placed(&fleet("RawPHP")), Ok(Target::Machine(vps)));
            assert_eq!(placed(&fleet(LOGIN)), Ok(Target::Machine(mac)));
        }

        #[test]
        fn an_older_machine_is_kept_only_for_a_login_it_holds_exactly() {
            let (mac, _, settings) = two();
            let placed = |held: &str, speaks| {
                let view = one(mac, 0, holds(&[LOGIN, held], true), speaks);
                place_claim(
                    &view,
                    &settings,
                    LOGIN,
                    &mut Reserved::default(),
                    &[kept("fm_bot", "alpha")],
                    &[],
                    Work::Fresh,
                )
                .map_err(|refused| refused.reasons)
            };
            let kept_back = Err(vec!["mac: kept for alpha".to_owned()]);
            assert_eq!(placed("FM_BOT", OLDER), Ok(Target::Machine(mac)));
            assert_eq!(placed("FM_BOT", LOGIN_CASE_SINCE), kept_back);
            assert_eq!(placed("fm_bot", OLDER), kept_back);
        }
    }
}
