//! Raises and clears attention items: what needs a person, with what happened and what to do.
//!
//! An item is not stored. It is read from what holds now, so it is raised as soon as its rule
//! holds and cleared as soon as it no longer does. The UI polls the list, so a read loads only
//! the records written since the read before it, never the whole store again. The factory
//! statuses are the exception: a read after a store write takes in full the ones held of each
//! project whose factory is on, one row per project and writing machine:
//!
//! | Item | Raised while | Read from |
//! |---|---|---|
//! | Machine offline | a machine in the settings is not heard from for [`OFFLINE_AFTER`] | the peer links |
//! | Session stuck | a session is stuck | its record |
//! | Session waiting for you | a session waits for you | its record |
//! | Session failed | a session failed and its terminal is not closed | its record and its terminal's |
//! | Setup failed | a live workspace's setup terminal exited other than 0 and is not closed | the workspace's record and its terminal's |
//! | Disk low | a machine's newest sample has less free disk than its limit | the sample and the limits |
//! | Placement waiting | a request of this machine has waited over 5 minutes for a machine | [`crate::placement`] |
//! | Setting overwritten | the shared settings hold an overwritten setting | the settings |
//! | Update refused | a machine's newest sample names a refused tag | the sample |
//! | Gateway unhealthy | this machine's read of the gateway fails | [`crate::gateway`] |
//! | Run stuck | the believed status lists a stuck run | the factory statuses, and the run's session and its terminal |
//! | Run needs info | the believed status lists a run that asked questions | the factory statuses, and the run's session and its terminal |
//! | Factory idle | the believed status gives a reason, or for [`IDLE_AFTER`] since it saw the factory on this machine has neither held the lease nor heard from its holder | the factory statuses and [`Quiet`], given by [`Attention::with_factory`] |
//! | Foreign claim | the believed status lists an issue claimed by something other than Foundry | the factory statuses |
//! | Gate infra | the believed status lists a run whose gate could not run at all | the factory statuses |
//!
//! Every row but the gateway's and placement's comes from the synced records, the shared
//! settings and the factory statuses, so each machine shows the whole fleet's. The one
//! exception within them is "factory idle" for want of word from a holder: [`Quiet`] counts
//! what this machine has heard, so one machine can show it while another does not. Records are read as the rest of the UI sees them: an offline
//! machine's sessions and terminals are unreachable (an ended session with a `conversation` keeps
//! its state), so they raise nothing while its "machine offline" item stands. Another module adds rows through a [`Source`].
//!
//! The factory's rows are read only for a project whose factory is on, from the status
//! [`believed`] picks among the online writers' (P2, "Attention items in P2"). The factory
//! work of such a project raises none of P1's rows for it (G13), since the run's own row
//! covers it:
//!
//! - a session named in a live run by a status of the project at the highest lease generation
//!   any of its statuses gives, or that this machine's [`Marks`] say is one of its factory
//!   sessions of the project, raises no session stuck, waiting or failed item. So a holder
//!   that went offline names its runs' sessions until a newer holder takes over, and a writer
//!   a newer holder superseded names none, even while it is believed. Another
//!   session in a factory workspace, such as one a person starts in a stuck run's workspace,
//!   still raises its items;
//! - a workspace such a status names, that [`Marks`] say is one of this machine's factory
//!   workspaces of the project, or that holds such a factory session, raises no setup failed
//!   item.
//!
//! A project whose factory is off has no factory work: its sessions and workspaces raise P1's
//! items again, as no factory row covers them.
//!
//! - `GET /api/attention`: [`Item`]s in `items`, those a person dismissed only in `dismissed`, and
//!   `login_pending`: true until this machine's Claude login check has answered, else left out.
//! - `POST /api/attention/{id}/dismiss` and `/restore`: dismiss a card for good, or bring it
//!   back, through the coordinator, `204` once the edit is numbered. The id need not name an item
//!   that stands, as the UI has cards the daemon does not list; one that names no card is `409`.
//!   An edit the acting coordinator refuses is `502`, and one it does not answer in time `504`; a
//!   failed one answers with its error, which names no setting's value.
//! - `POST /api/attention/{id}/retry`: retries a "run stuck" item through the acting
//!   coordinator, which moves the run's issue from `factory:stuck` to `factory:ready` as the
//!   project's login, `204` once both labels are edited. Any other item is `409`, as is a run
//!   whose issue no longer carries `factory:stuck`, which is left as it is, and a run that
//!   stopped on its issue text or its approval, whose item says it is not `retryable`: a person
//!   reviews that text and applies `factory:ready` on GitHub. A retry never approves new text:
//!   before the label edit the coordinator runs the factory's own text check against the run's
//!   recorded approval and the instructors of the repo's config, and a text that is not as an
//!   instructor approved it, or a config that does not load, is `409` with nothing written. An id
//!   that names no item is `404`. A coordinator with no usable token for the login is `503`, a GitHub refusal is
//!   `502`, and GitHub or the acting coordinator not answering in time `504`; a failed one
//!   answers with its error, which names no token. An acting coordinator older than this route
//!   does not carry it and refuses it with `400`, and nothing is written.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use foundry_proto::away::{TrailEvent, TrailState};
use foundry_proto::factory::{
    AccountRecord, ActingAs, FactoryStatus, HeldUpKind, HostOptions, HostSession, HostSettings,
    IdentityKey, Keyboard, ManualWorkspace, MergeQueue, NotHolding, Priority, ProjectDefaults,
    RunId, SessionTask, StuckCode,
};
use foundry_proto::ids::{MachineId, ProjectId, ScheduleId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::messages::EDITED_SEND_SINCE;
use foundry_proto::record::{AnyRecord, Origin, Session, Terminal};
use foundry_proto::settings::{
    AwaySettings, CouncilSettings, Day, DirectorSettings, Edit, LensSeat, OnLimit, Project,
    ReviewGateSettings, SettingKey, SettingValue, SharedSettings, Stamp, StampKey, When,
};
use foundry_proto::state::{SessionState, TerminalState};
use foundry_proto::units::EpochMs;

use crate::claude_auth::LoggedOut;
use crate::clock::Clock;
use crate::coordinator::{self, Coordinator, CoordinatorError};
use crate::factory::github::{Hosts, Retried, TrackerError};
use crate::factory::messages::{
    MODEL_REQUEST_FAILED, TIME_LIMIT, director_token_waiting, target_name,
};
use crate::factory::runs::building::SESSION_WAITING;
use crate::factory::runs::directing::NO_TEXT_TO_EDIT;
use crate::factory::runs::progress::shown_name;
use crate::factory::status::{Freshness, SPENT_UNTIL, believed, factory_on};
use crate::lock::lock;
use crate::machine::{Over, over_limits};
use crate::raise::{Fleet, Item, Kind, Source, occurrence, title};
use crate::review_personas::PERSONAS;
use crate::secrets::redact;
use crate::sessions::STUCK_AFTER;
use crate::store::factory::StoredScheduleEvent;
use crate::store::factory::relay_read;
use crate::store::{Store, StoreError};
use crate::sync::{OFFLINE_AFTER, Peers, as_seen, at_one_revision, on_store, store_revision};

impl Source for crate::sessions::account_choice::Login {
    fn items(&self, fleet: &Fleet) -> Vec<Item> {
        self.logged_out()
            .filter(|out| {
                !self.starts_without_default(&fleet.accounts, &fleet.settings, fleet.me, *out)
            })
            .map(|out| Item {
                no_account: out == LoggedOut::NotLoggedIn
                    && self.has_only_default(&fleet.accounts, &fleet.settings, fleet.me),
                ..fleet.item(
                    Kind::ClaudeLoggedOut,
                    fleet.me,
                    fleet.me,
                    out.what().to_owned(),
                    out.todo().to_owned(),
                )
            })
            .into_iter()
            .collect()
    }

    fn pending(&self) -> bool {
        self.check_pending()
    }
}

/// How long a project whose factory is on may go with this machine neither holding its lease
/// nor hearing from its holder before "factory idle" is raised: the cut-off's 10 minutes (G10).
pub const IDLE_AFTER: Duration = crate::factory::cutoff::CUT_OFF_AFTER;

/// What this machine knows as factory work of its own: the mark `sessions` keeps beside a
/// factory session, and the one `workspaces` keeps beside a factory workspace. Asked only of
/// this machine's own records; a peer's are known from the statuses alone.
pub trait Marks: Send + Sync {
    /// The project `session` is one of this machine's factory sessions of, if it is one.
    fn factory_session(&self, session: SessionId) -> Option<ProjectId>;
    /// The project `workspace` is one of this machine's factory workspaces of, if it is one.
    fn factory_workspace(&self, workspace: WorkspaceId) -> Option<ProjectId>;
}

/// How long each project whose factory is on has gone with this machine neither holding its
/// lease nor hearing from its holder, as [`Freshness`] counts it, but never longer than since
/// its factory setting last changed: a factory just turned on is not idle for the time it was
/// off.
///
/// A change is read from the setting's stamp, which every edit of it renews, so a factory
/// turned off and on between two reads of the list still counts from the read that finds the
/// new stamp. A project whose setting is there at the first read counts from when this was
/// made, as [`Freshness`] counts a project never heard from; one whose setting first appears
/// at a later read counts from that read. So a factory turned on before this machine's first
/// read since it started is counted from the start, a factory setting that arrives later is
/// not idle for the time before it arrived, and any edit of a project's factory setting, a
/// new login too, starts its count again at the next read.
pub struct Quiet {
    clock: Arc<dyn Clock>,
    freshness: Arc<Freshness>,
    /// The clock's reading when this was made.
    made: Duration,
    /// Each project's factory setting as last read. `None` until the first read.
    seen: Mutex<Option<Counts>>,
}

/// Each project's factory setting as [`Quiet`] last read it: its stamp, and the clock's reading
/// its count starts from.
type Counts = BTreeMap<ProjectId, ((Option<Stamp>, Option<Stamp>), Duration)>;

impl Quiet {
    /// Reads `freshness`, which must count on `clock`.
    pub fn new(clock: Arc<dyn Clock>, freshness: Arc<Freshness>) -> Self {
        let made = clock.now();
        Self {
            clock,
            freshness,
            made,
            seen: Mutex::new(None),
        }
    }

    /// How long each of `on`, the projects whose factory is on in `settings`, has been quiet.
    fn of(
        &self,
        settings: &SharedSettings,
        on: &BTreeSet<ProjectId>,
    ) -> BTreeMap<ProjectId, Duration> {
        let now = self.clock.now();
        let mut seen = lock(&self.seen);
        // A setting there at the first read counts from when this was made; one that appears
        // later, from the read that first finds it.
        let first_seen = if seen.is_some() { now } else { self.made };
        let seen = seen.get_or_insert_with(Counts::new);
        let tracked: BTreeSet<ProjectId> = settings
            .project_factory
            .keys()
            .chain(settings.project_host.keys())
            .copied()
            .collect();
        seen.retain(|project, _| tracked.contains(project));
        for project in &tracked {
            let factory_on = settings
                .project_factory
                .get(project)
                .is_some_and(|factory| factory.on);
            let host_on = settings
                .project_host
                .get(project)
                .is_some_and(|host| host.on);
            let stamp = (
                settings
                    .stamps
                    .get(&StampKey::Setting(SettingKey::ProjectFactory(*project)))
                    .copied()
                    .filter(|_| factory_on),
                settings
                    .stamps
                    .get(&StampKey::Setting(SettingKey::ProjectHost(*project)))
                    .copied()
                    .filter(|_| host_on),
            );
            let held = seen.entry(*project).or_insert((stamp, first_seen));
            if held.0 != stamp {
                *held = (stamp, now);
            }
        }
        on.iter()
            .map(|project| {
                let since = seen.get(project).map_or(first_seen, |(_, since)| *since);
                let quiet = now.saturating_sub(since);
                (*project, quiet.min(self.freshness.since_holding(*project)))
            })
            .collect()
    }
}

/// What the factory's rows read beside the [`Fleet`].
pub struct FactoryFleet<'a> {
    /// Every status held of each project whose factory is on, from every writer, online or
    /// not. A project left out has none.
    pub statuses: &'a BTreeMap<ProjectId, Vec<(MachineId, FactoryStatus)>>,
    /// This machine's quiet, when it keeps one. Without it "factory idle" is raised only for a
    /// reason a status gives.
    pub quiet: Option<&'a Quiet>,
    /// What this machine marks as factory work, when it is told.
    pub marks: Option<&'a dyn Marks>,
}

/// A project whose factory is on, and the status believed of it with its writer.
struct OnProject<'a> {
    project: &'a Project,
    believed: Option<(MachineId, &'a FactoryStatus)>,
}

/// Each project whose factory is on, with its believed status.
fn on_projects<'a>(
    fleet: &'a Fleet,
    factory: &'a FactoryFleet<'_>,
    acting: MachineId,
) -> Vec<OnProject<'a>> {
    factory_on(&fleet.settings)
        .map(|project| {
            let statuses = factory
                .statuses
                .get(&project.id)
                .map_or(&[][..], Vec::as_slice);
            OnProject {
                project,
                believed: believed(statuses, &fleet.online, acting),
            }
        })
        .collect()
}

/// The sessions and workspaces whose P1 items are left out because they are factory work (G13).
#[derive(Default)]
struct FactoryWork {
    sessions: BTreeSet<SessionId>,
    workspaces: BTreeSet<WorkspaceId>,
}

impl FactoryWork {
    /// For each project whose factory is on: what a status of it at the highest lease
    /// generation any of its statuses gives names in a live run, so a holder that went offline
    /// names its runs' work until a newer holder takes over and a superseded writer names
    /// nothing; and what this machine marks of its own records as the project's. Then each
    /// workspace that holds such a session.
    fn of(fleet: &Fleet, factory: &FactoryFleet<'_>, on: &[OnProject<'_>]) -> Self {
        let mut work = Self::default();
        let on_ids: BTreeSet<ProjectId> = on.iter().map(|p| p.project.id).collect();
        for project in &on_ids {
            let statuses = factory.statuses.get(project).map_or(&[][..], Vec::as_slice);
            // A status that does not hold the lease carries the generation the lease ref names
            // when another machine holds it, so a newer holder seen but not heard from counts.
            let top = statuses.iter().map(|(_, status)| status.generation).max();
            let naming = statuses
                .iter()
                .filter(|(_, status)| Some(status.generation) == top)
                .map(|(_, status)| status);
            for run in naming.flat_map(|status| &status.runs) {
                work.sessions.extend(&run.sessions);
                work.workspaces.extend(&run.workspaces);
            }
        }
        if let Some(marks) = factory.marks {
            let ours = |project: Option<ProjectId>| project.is_some_and(|p| on_ids.contains(&p));
            for record in &fleet.records {
                match record {
                    AnyRecord::Session(r)
                        if r.owner == fleet.me && ours(marks.factory_session(r.body.id)) =>
                    {
                        work.sessions.insert(r.body.id);
                    }
                    AnyRecord::Workspace(r)
                        if r.owner == fleet.me && ours(marks.factory_workspace(r.body.id)) =>
                    {
                        work.workspaces.insert(r.body.id);
                    }
                    _ => {}
                }
            }
        }
        for record in &fleet.records {
            if let AnyRecord::Session(r) = record
                && (r.body.gate.is_some() || work.sessions.contains(&r.body.id))
            {
                work.workspaces.insert(r.body.workspace);
            }
        }
        work
    }

    fn session(&self, session: &Session) -> bool {
        session.director_thread || session.gate.is_some() || self.sessions.contains(&session.id)
    }

    fn workspace(&self, workspace: WorkspaceId) -> bool {
        self.workspaces.contains(&workspace)
    }
}

/// The items the synced records, the shared settings and the factory statuses raise: every
/// row but the gateway's and placement's. A session or workspace that is factory work raises
/// none of P1's session or setup items.
pub fn fleet_items(fleet: &Fleet, factory: &FactoryFleet<'_>) -> Vec<Item> {
    let acting = coordinator::acting(&fleet.settings.priority, &fleet.online);
    let on = on_projects(fleet, factory, acting);
    let mut items = Vec::new();
    for machine in &fleet.settings.machines {
        if !fleet.online.contains(&machine.id) {
            items.push(fleet.item(
                Kind::MachineOffline,
                machine.id,
                machine.id,
                format!(
                    "{} has not been heard from for {} seconds",
                    machine.name,
                    OFFLINE_AFTER.as_secs()
                ),
                "Check that it is on, on the tailnet and running foundryd".to_owned(),
            ));
        }
    }

    let mut workspaces = BTreeMap::new();
    let mut terminals: BTreeMap<TerminalId, (bool, &Terminal)> = BTreeMap::new();
    for record in &fleet.records {
        match record {
            AnyRecord::Workspace(r) => {
                workspaces.insert(r.body.id, r);
            }
            AnyRecord::Terminal(r) => {
                terminals.insert(r.body.id, (r.deleted, &r.body));
            }
            _ => {}
        }
    }
    let workspace_name = |id| {
        workspaces
            .get(&id)
            .map_or("a workspace", |w| shown_name(&w.body))
            .to_owned()
    };
    let closed = |id| terminals.get(&id).is_some_and(|(deleted, _)| *deleted);
    let exit = |id| match terminals.get(&id).and_then(|(_, t)| t.exit_code) {
        Some(code) => format!(" (exit code {code})"),
        None => String::new(),
    };

    let work = FactoryWork::of(fleet, factory, &on);
    let limits = fleet.settings.limits_in_effect();
    for record in &fleet.records {
        match record {
            AnyRecord::Session(r) if !r.deleted && !work.session(&r.body) => {
                let session = &r.body;
                let place = format!(
                    "A session in {} on {}",
                    workspace_name(session.workspace),
                    fleet.name(r.owner)
                );
                let (kind, what, todo) = match session.state {
                    SessionState::Stuck | SessionState::WaitingForYou => {
                        session_item(session.state, &place)
                    }
                    SessionState::Failed
                        if !closed(session.terminal) && fleet.online.contains(&r.owner) =>
                    {
                        (
                            Kind::SessionFailed,
                            format!("{place} failed{}", exit(session.terminal)),
                            "Read its terminal for why, then close it",
                        )
                    }
                    _ => continue,
                };
                let mut item = fleet.item(kind, session.id, r.owner, what, todo.to_owned());
                item.terminal = Some(session.terminal);
                item.raised_at = session.since.map(EpochMs);
                item.sentence = session.origin.as_ref().map(|origin| {
                    let schedule = match origin {
                        Origin::Scheduled { schedule, .. } => {
                            fleet.settings.schedules.get(schedule)
                        }
                        Origin::Unknown => None,
                    };
                    format!(
                        "The scheduled session of {} on {} {}",
                        schedule.map_or("a removed schedule", |schedule| schedule.name.as_str()),
                        fleet.name(r.owner),
                        match kind {
                            Kind::SessionWaiting => "is waiting for you",
                            Kind::SessionStuck => "is stuck",
                            _ => "failed",
                        }
                    )
                });
                items.push(item);
            }
            AnyRecord::Workspace(r) if !r.deleted && !work.workspace(r.body.id) => {
                let Some(setup) = r.body.setup else { continue };
                let failed = terminals.get(&setup).is_some_and(|(deleted, t)| {
                    !deleted && t.state == TerminalState::Exited && t.exit_code != Some(0)
                });
                if failed {
                    let mut item = fleet.item(
                        Kind::SetupFailed,
                        r.body.id,
                        r.owner,
                        format!(
                            "The setup of {} on {} failed{}",
                            r.body.name,
                            fleet.name(r.owner),
                            exit(setup)
                        ),
                        "Read its setup terminal, fix the workspace by hand, then close that \
                         terminal"
                            .to_owned(),
                    );
                    item.terminal = Some(setup);
                    items.push(item);
                }
            }
            AnyRecord::MachineSample(r) if !r.deleted => {
                let name = fleet.name(r.owner);
                if let Some(limits) = limits.get(&r.owner) {
                    for reason in over_limits(r, limits) {
                        if matches!(reason.over, Over::Disk { .. }) {
                            items.push(fleet.item_detailed(
                                Kind::DiskLow,
                                r.owner,
                                r.owner,
                                name.clone(),
                                reason.detail(),
                                "Free disk space on it, or lower its disk limit".to_owned(),
                            ));
                        }
                    }
                }
                if let Some(tag) = &r.body.update_refused {
                    items.push(fleet.item_detailed(
                        Kind::UpdateRefused,
                        r.owner,
                        r.owner,
                        format!("{name} rolled back {tag}"),
                        "it did not become healthy".to_owned(),
                        format!("Fix it in a higher tag; {name} skips {tag} until one ships"),
                    ));
                }
                let failed = r.body.cleanup_failed;
                if failed > 0 {
                    let folders = if failed == 1 { "folder" } else { "folders" };
                    items.push(fleet.item_detailed(
                        Kind::CleanupFailed,
                        r.owner,
                        r.owner,
                        format!("{} on {name}", title(Kind::CleanupFailed)),
                        format!("Foundry could not delete {failed} {folders} and keeps trying."),
                        "Check what holds its folders; this goes once they are deleted".to_owned(),
                    ));
                }
            }
            _ => {}
        }
    }

    for (key, overwritten) in &fleet.settings.overwritten {
        let machine = overwritten.lost_stamp.by;
        let setting = match key {
            SettingKey::Machine(id) => format!("the machine {}", fleet.name(*id)),
            SettingKey::Priority => "the coordinator order".to_owned(),
            SettingKey::Limits(id) => format!("the limits of {}", fleet.name(*id)),
            SettingKey::Paused(id) => format!("the pause of {}", fleet.name(*id)),
            SettingKey::Dismissed(_) => "a dismissed card".to_owned(),
            SettingKey::Project(id) => {
                let named = fleet.settings.project(*id);
                let held = [&overwritten.kept, &overwritten.lost]
                    .into_iter()
                    .flatten()
                    .find_map(|value| match value {
                        SettingValue::Project(p) => Some(p),
                        _ => None,
                    });
                match named.or(held) {
                    Some(project) => format!("the project {}", project.name),
                    None => "a project".to_owned(),
                }
            }
            SettingKey::Factory => "the factory settings".to_owned(),
            SettingKey::ProjectFactory(id) => match fleet.settings.project(*id) {
                Some(project) => format!("the factory of the project {}", project.name),
                None => "the factory of a project".to_owned(),
            },
            SettingKey::Host(kind) => format!("the {kind} host settings"),
            SettingKey::ProjectHost(id) => match fleet.settings.project(*id) {
                Some(project) => format!("the host of the project {}", project.name),
                None => "the host of a project".to_owned(),
            },
            SettingKey::Schedule(id) => {
                let held = fleet.settings.schedules.get(id).or_else(|| {
                    [&overwritten.kept, &overwritten.lost]
                        .into_iter()
                        .flatten()
                        .find_map(|value| match value {
                            SettingValue::Schedule(schedule) => Some(schedule),
                            _ => None,
                        })
                });
                match held {
                    Some(schedule) => format!("the schedule {}", schedule.name),
                    None => "a schedule".to_owned(),
                }
            }
            SettingKey::Skill(id) => {
                let held = fleet.settings.skills.get(id).or_else(|| {
                    [&overwritten.kept, &overwritten.lost]
                        .into_iter()
                        .flatten()
                        .find_map(|value| match value {
                            SettingValue::Skill(skill) => Some(skill),
                            _ => None,
                        })
                });
                match held {
                    Some(skill) => format!("the skill {}", skill.name),
                    None => "a skill".to_owned(),
                }
            }
            SettingKey::Lesson(id) => {
                let held = fleet.settings.lessons.get(id).or_else(|| {
                    [&overwritten.kept, &overwritten.lost]
                        .into_iter()
                        .flatten()
                        .find_map(|value| match value {
                            SettingValue::Lesson(lesson) => Some(lesson),
                            _ => None,
                        })
                });
                match held {
                    Some(lesson) => format!("a lesson for {}", lesson.skill),
                    None => "a skill lesson".to_owned(),
                }
            }
            SettingKey::AccountOrder(provider) => {
                format!("the {} account order", provider.as_str())
            }
            SettingKey::AccountDisabled(provider) => {
                format!("the disabled {} accounts", provider.as_str())
            }
            SettingKey::AccountRemoved(provider) => {
                format!("the removed {} accounts", provider.as_str())
            }
            SettingKey::AccountDefaults => "the session defaults".to_owned(),
            SettingKey::Director => "the Director setting".to_owned(),
            SettingKey::Council => "the council setting".to_owned(),
            SettingKey::Away => "the notification settings".to_owned(),
            SettingKey::FleetLimits => "the fleet's default limits".to_owned(),
            SettingKey::DetailedSessions => "the detailed sessions setting".to_owned(),
            SettingKey::ReviewGate => "the review personas".to_owned(),
            SettingKey::ProjectQueue(id) => {
                let named = fleet.settings.project(*id);
                match named {
                    Some(project) => format!("the merge queue of the project {}", project.name),
                    None => "the merge queue of a project".to_owned(),
                }
            }
            SettingKey::Learning(id, _) => match fleet.settings.project(*id) {
                Some(project) => format!("a learning of the project {}", project.name),
                None => "a learning of a project".to_owned(),
            },
        };
        let text = |value: Option<&SettingValue>| match (key, value) {
            (SettingKey::Paused(_), None) => "unpaused".to_owned(),
            (SettingKey::Dismissed(_), None) => "restored".to_owned(),
            (SettingKey::DetailedSessions, None) => "off".to_owned(),
            (SettingKey::Limits(_), Some(SettingValue::Limits(limits))) => {
                limits_text(limits, "the fleet's")
            }
            _ => value_text(fleet, value),
        };
        items.push(fleet.item_detailed(
            Kind::SettingOverwritten,
            format!(
                "{key}@{}.{}",
                overwritten.lost_stamp.seq, overwritten.lost_stamp.by
            ),
            machine,
            format!("Two sides of a split both edited {setting}"),
            format!(
                "kept {}; replaced {}, the edit made on {}",
                text(overwritten.kept.as_ref()),
                text(overwritten.lost.as_ref()),
                fleet.name(machine)
            ),
            "Check it holds what you want, then dismiss this".to_owned(),
        ));
    }

    items.extend(factory_items(fleet, factory, &on, acting, &closed));
    items
}

fn session_item(state: SessionState, place: &str) -> (Kind, String, &'static str) {
    if state == SessionState::Stuck {
        (
            Kind::SessionStuck,
            format!(
                "{place} has shown no output or hook event for {} minutes",
                STUCK_AFTER.as_secs() / 60
            ),
            "Open its terminal and see what it is doing",
        )
    } else {
        (
            Kind::SessionWaiting,
            format!("{place} is waiting for you"),
            "Open its terminal and answer it",
        )
    }
}

pub fn relay_items(
    fleet: &Fleet,
    sessions: &[HostSession],
    workspaces: &[ManualWorkspace],
) -> Vec<Item> {
    let manual: BTreeMap<WorkspaceId, &ManualWorkspace> =
        workspaces.iter().map(|w| (w.workspace, w)).collect();
    let going = |w: &ManualWorkspace| w.removal_asked || w.removed;
    let on: BTreeSet<ProjectId> = factory_on(&fleet.settings).map(|p| p.id).collect();
    let mut items = Vec::new();
    for session in sessions {
        if !fleet.online.contains(&session.owner) {
            continue;
        }
        if let SessionTask::Factory { run } = &session.task
            && matches!(
                session.keyboard,
                Keyboard::Person | Keyboard::HandingBack { .. }
            )
            && !session.state.is_ended()
        {
            items.push(fleet.item(
                Kind::KeyboardHeld,
                session.session,
                session.owner,
                format!("You hold the keyboard of {:#}", run.issue()),
                match session.keyboard {
                    Keyboard::HandingBack { .. } => {
                        "It is being handed back; the factory takes the keyboard once the session is idle"
                    }
                    _ => "Hand it back from its card or its terminal once you are done",
                }
                .to_owned(),
            ));
        }
        if matches!(session.task, SessionTask::Factory { .. }) && on.contains(&session.project) {
            continue;
        }
        let workspace = manual.get(&session.workspace);
        if workspace.is_some_and(|w| going(w)) {
            continue;
        }
        let place = format!(
            "A session in {} on Vims",
            workspace.map_or("a workspace", |w| w.name.as_str())
        );
        let (kind, what, todo) = match session.state {
            SessionState::Stuck | SessionState::WaitingForYou => {
                session_item(session.state, &place)
            }
            SessionState::Failed => (
                Kind::SessionFailed,
                format!("{place} failed"),
                match session.task {
                    SessionTask::Manual => {
                        "Read its card for why, then resume it or archive its workspace"
                    }
                    SessionTask::Factory { .. } => {
                        "Read its card for why, then check whether its run launched it again"
                    }
                },
            ),
            _ => continue,
        };
        let mut item = fleet.item(kind, session.session, session.owner, what, todo.to_owned());
        item.raised_at = session.since.map(EpochMs);
        items.push(item);
    }
    for workspace in workspaces {
        if !workspace.setup_failed || going(workspace) || !fleet.online.contains(&workspace.owner) {
            continue;
        }
        items.push(fleet.item(
            Kind::SetupFailed,
            workspace.workspace,
            workspace.owner,
            format!("The setup of {} on Vims failed", workspace.name),
            "Open its session's terminal and fix the workspace by hand, or archive it".to_owned(),
        ));
    }
    items
}

/// The factory's rows, for each project whose factory is on.
fn factory_items(
    fleet: &Fleet,
    factory: &FactoryFleet<'_>,
    on: &[OnProject<'_>],
    acting: MachineId,
    closed: &dyn Fn(TerminalId) -> bool,
) -> Vec<Item> {
    let quiet = factory
        .quiet
        .map(|quiet| quiet.of(&fleet.settings, &on.iter().map(|p| p.project.id).collect()))
        .unwrap_or_default();
    // The sessions a held-up run names, found only when some status holds a run up: a session's
    // terminal is offered when its record is held, not deleted, and its terminal is not closed
    // (`closed`, the one the "session failed" row uses).
    let sessions = std::cell::LazyCell::new(|| {
        fleet
            .records
            .iter()
            .filter_map(|record| match record {
                AnyRecord::Session(r) if !r.deleted => Some((r.body.id, r.body.terminal)),
                _ => None,
            })
            .collect::<BTreeMap<SessionId, TerminalId>>()
    });
    let mut items = Vec::new();
    for &OnProject { project, believed } in on {
        let quiet = quiet
            .get(&project.id)
            .is_some_and(|quiet| *quiet >= IDLE_AFTER);
        items.extend(idle(
            fleet,
            project.id,
            &project.name,
            believed,
            quiet,
            acting,
        ));
        let Some((writer, status)) = believed else {
            continue;
        };
        for held in &status.held_up {
            let (kind, title, todo) = match held.kind {
                HeldUpKind::Stuck => (
                    Kind::RunStuck,
                    match held.machine {
                        Some(target) => format!(
                            "The factory's run of {} on {} is stuck",
                            issue(&held.run),
                            target_name(target, &fleet.settings.machines)
                        ),
                        None => format!("The factory's run of {} is stuck", issue(&held.run)),
                    },
                    run_stuck_todo(held.code.as_ref(), &held.reason),
                ),
                HeldUpKind::NeedsInfo => (
                    Kind::RunNeedsInfo,
                    format!("The factory's run of {} asked questions", issue(&held.run)),
                    "Answer them in a comment on the issue",
                ),
            };
            let mut item = fleet.item_detailed(
                kind,
                &held.run,
                writer,
                title,
                redact(&held.reason),
                todo.to_owned(),
            );
            item.issue_url = issue_url(&held.run);
            item.retryable = kind == Kind::RunStuck && held.retryable && held.approved_at.is_some();
            item.approved_at = held.approved_at.clone();
            item.pr_url = held
                .pr_url
                .clone()
                .filter(|url| crate::git_auth::github_page(url));
            item.terminal = held
                .session
                .and_then(|id| sessions.get(&id).copied())
                .filter(|&terminal| !closed(terminal));
            item.raised_at = held.held_since.map(EpochMs);
            item.sentence = Some(format!(
                "The factory's run of {} in {} {}",
                issue(&held.run),
                project.name,
                match held.kind {
                    HeldUpKind::Stuck => "is stuck",
                    HeldUpKind::NeedsInfo => "asked questions",
                }
            ));
            items.push(item);
        }
        for run in &status.unreadable {
            let mut item = fleet.item_detailed(
                Kind::RunStuck,
                format!("{run}:unreadable"),
                writer,
                format!("The factory's run of {} cannot be read", issue(run)),
                "its events cannot be read, and it holds a slot".to_owned(),
                "Check the run's events in the factory's ledger; until they read, the run keeps \
                 its slot"
                    .to_owned(),
            );
            item.issue_url = issue_url(run);
            item.project = Some(project.id);
            items.push(item);
        }
        for run in &status.gate_infra {
            let detail = status
                .gate_infra_detail
                .iter()
                .find(|detail| &detail.run == run)
                .map(|detail| {
                    let failed = match detail.failures {
                        1 => "once".to_owned(),
                        n => format!("{n} times"),
                    };
                    let again = match detail.passes_left {
                        0 => "on the next pass".to_owned(),
                        1 => "in 1 pass".to_owned(),
                        n => format!("in {n} passes"),
                    };
                    format!(
                        "the gate could not run because {}; it failed {failed} and tries again \
                         {again}",
                        redact(&detail.reason)
                    )
                });
            let title = format!(
                "A gate of the factory's run of {} could not run at all",
                issue(run)
            );
            let todo =
                "Check that a machine that holds the project's GitHub login, and review-gate \
                        when the project gates with review_gate, is online with free disk and can \
                        fetch the repo; the factory tries the gate again after 1, 2, 4 and 8 passes"
                    .to_owned();
            let mut item = match detail {
                Some(detail) => {
                    fleet.item_detailed(Kind::GateInfra, run, writer, title, detail, todo)
                }
                None => fleet.item(Kind::GateInfra, run, writer, title, todo),
            };
            item.issue_url = issue_url(run);
            item.project = Some(project.id);
            items.push(item);
        }
        for run in &status.director_token_missing {
            let mut item = fleet.item_detailed(
                Kind::DirectorTokenMissing,
                run,
                writer,
                "Director's token is missing".to_owned(),
                director_token_waiting(&fleet.name(writer)),
                "Set the token of the project's Director login on that machine in Settings → \
                 Machines; the ruling is asked on the next pass once the coordinator holds it"
                    .to_owned(),
            );
            item.issue_url = issue_url(run);
            item.project = Some(project.id);
            items.push(item);
        }
        if status.app_lacks_actions
            && let Some(ActingAs::App { slug }) = &status.credential
        {
            let repo =
                crate::factory::github_repo(&project.repo).unwrap_or_else(|| redact(&project.repo));
            let mut item = fleet.item_detailed(
                Kind::AppLacksActions,
                project.id,
                writer,
                crate::raise::title(Kind::AppLacksActions).to_owned(),
                format!("{slug} may not write to Actions on {repo}"),
                "Set the App's repository permission Actions to Read and write on GitHub, then \
                 have the owner of the installation accept the change"
                    .to_owned(),
            );
            item.project = Some(project.id);
            items.push(item);
        }
        for claim in &status.foreign {
            let mut item = fleet.item(
                Kind::ForeignClaim,
                format!("{}__{}", project.id, claim.issue),
                writer,
                format!(
                    "Issue {:#} of {}, {}, is in factory:{} under a claim that is not Foundry's",
                    claim.issue,
                    project.name,
                    redact(&claim.title),
                    claim.state
                ),
                format!(
                    "Foundry leaves it alone: let whatever claimed it finish, or move the issue \
                     out of factory:{}",
                    claim.state
                ),
            );
            item.project = Some(project.id);
            item.issue_url = crate::factory::github_repo(&project.repo)
                .and_then(|repo| crate::factory::issue_url(&repo, claim.issue));
            items.push(item);
        }
    }
    items
}

/// The GitHub page of `run`'s issue.
fn issue_url(run: &RunId) -> Option<String> {
    crate::factory::issue_url(run.repo(), run.issue())
}

/// `owner/name#N` of `run`'s issue.
fn issue(run: &RunId) -> String {
    run.issue().in_repo(run.repo())
}

fn run_stuck_todo(code: Option<&StuckCode>, reason: &str) -> &'static str {
    let code = code.cloned().or_else(|| {
        [
            (TIME_LIMIT, StuckCode::TimeLimit),
            (MODEL_REQUEST_FAILED, StuckCode::SessionApiError),
            (SESSION_WAITING, StuckCode::SessionWaiting),
        ]
        .into_iter()
        .find(|(opening, _)| reason.starts_with(opening))
        .map(|(_, code)| code)
    });
    match code {
        Some(StuckCode::TimeLimit) => {
            "Check how far the run's branch got. To continue from it, move the issue to \
             factory:ready without editing the issue text"
        }
        Some(StuckCode::SessionApiError) => {
            "Read the API error in the factory's last comment on the issue. Once its cause has \
             cleared, move the issue to factory:ready without editing the issue text to continue \
             from the run's branch"
        }
        Some(StuckCode::SessionWaiting) => {
            "Read the factory's last comment on the issue, answer it there or fix the cause, then \
             move the issue out of factory:stuck"
        }
        Some(StuckCode::ArbiterUnsure) => {
            "Answer the Director's question on the run's card on the Flow board, or as the \
             factory's last comment on the issue says"
        }
        _ => {
            "Read the factory's last comment on the issue, fix the cause, then move the issue out of \
             factory:stuck"
        }
    }
}

/// The "factory idle" item of `project`, when it stands: for a reason the believed status gives, else when this machine has gone [`IDLE_AFTER`] with neither the lease nor word from
/// its holder (`quiet`).
fn idle(
    fleet: &Fleet,
    project: ProjectId,
    name: &str,
    believed: Option<(MachineId, &FactoryStatus)>,
    quiet: bool,
    acting: MachineId,
) -> Option<Item> {
    let item = |machine, what: String, todo: String| {
        let mut item = fleet.item(Kind::FactoryIdle, project, machine, what, todo);
        item.project = Some(project);
        Some(item)
    };
    let detailed = |machine, detail: String, todo: String| {
        let mut item = fleet.item_detailed(
            Kind::FactoryIdle,
            project,
            machine,
            format!("The factory of {name} is idle"),
            detail,
            todo,
        );
        item.project = Some(project);
        Some(item)
    };
    if let Some((writer, status)) = believed {
        if let Some(reason) = status
            .idle
            .as_ref()
            .filter(|_| status.holds || status.not_holding.is_none())
        {
            let todo = match reason.rsplit_once(SPENT_UNTIL) {
                Some((_, until)) => format!(
                    "Wait until {}: GitHub's limit is spent, and the factory starts again on its \
                     first pass after it",
                    redact(until)
                ),
                None => "Fix what it names; the factory starts again on its next pass".to_owned(),
            };
            return detailed(writer, redact(reason), todo);
        }
        if let (false, Some(NotHolding::NoToken { login })) = (status.holds, &status.not_holding) {
            let on = fleet.name(writer);
            return detailed(
                writer,
                format!(
                    "{on}, the acting coordinator, holds no token for the GitHub login {login}"
                ),
                format!("Run `foundryd secret set github:{login}` on {on}"),
            );
        }
    }
    if !quiet {
        return None;
    }
    let minutes = IDLE_AFTER.as_secs() / 60;
    let todo = "Check that the acting coordinator is on, speaks protocol 5 and can reach \
                GitHub"
        .to_owned();
    match believed.and_then(|(_, status)| status.not_holding.as_ref()) {
        Some(NotHolding::HeldBy {
            machine,
            generation,
        }) => {
            let title = format!(
                "The factory of {name} has had no word for {minutes} minutes from {}, which \
                 holds its lease at generation {generation}",
                fleet.name(*machine)
            );
            match believed.and_then(|(_, status)| status.idle.as_deref()) {
                Some(reason) => {
                    let mut item = fleet.item_detailed(
                        Kind::FactoryIdle,
                        project,
                        *machine,
                        title,
                        format!("its status says: {}", redact(reason)),
                        todo,
                    );
                    item.project = Some(project);
                    Some(item)
                }
                None => item(*machine, title, todo),
            }
        }
        _ => item(
            acting,
            format!(
                "The factory of {name} has had no word from a holder of its lease for \
                 {minutes} minutes"
            ),
            todo,
        ),
    }
}

fn priority_word(priority: Priority) -> &'static str {
    match priority {
        Priority::High => "high",
        Priority::Normal => "normal",
        Priority::Low => "low",
    }
}

fn defaults_text(defaults: &ProjectDefaults) -> String {
    let login = match defaults.login.as_str() {
        "" => "no login".to_owned(),
        login => format!("login {login}"),
    };
    format!(
        ", projects default to {login}, {}, {} priority",
        if defaults.on { "enabled" } else { "disabled" },
        priority_word(defaults.priority)
    )
}

fn limits_text(limits: &foundry_proto::settings::Limits, blank: &str) -> String {
    use foundry_proto::settings::Limits;
    let sessions = if limits.max_sessions == Limits::NO_MAX_SESSIONS {
        format!("{blank} session limit")
    } else {
        format!("at most {} sessions", limits.max_sessions)
    };
    let load = if limits.max_load_per_core == Limits::NO_MAX_LOAD_PER_CORE {
        format!("{blank} load limit")
    } else {
        format!("load per core under {}", limits.max_load_per_core)
    };
    let disk = if limits.min_free_disk == Limits::NO_MIN_FREE_DISK {
        format!("{blank} disk limit")
    } else {
        format!("{:.1} GB free disk", limits.min_free_disk.0 as f64 / 1e9)
    };
    format!("{sessions}, {load}, {disk}")
}

/// One value of an overwritten setting as the item shows it, `removed` for none. A project's
/// repo has any password hidden.
fn value_text(fleet: &Fleet, value: Option<&SettingValue>) -> String {
    match value {
        None => "removed".to_owned(),
        Some(SettingValue::Paused) => "paused".to_owned(),
        Some(SettingValue::Dismissed) => "dismissed".to_owned(),
        Some(SettingValue::Machine(machine)) => format!("{} ({})", machine.name, machine.address),
        Some(SettingValue::Priority(order)) => order
            .iter()
            .map(|id| fleet.name(*id))
            .collect::<Vec<_>>()
            .join(", "),
        Some(SettingValue::Project(project)) => {
            format!("{} ({})", project.name, redact(&project.repo))
        }
        Some(SettingValue::Limits(limits)) => limits_text(limits, "no"),
        Some(SettingValue::Factory(factory)) => format!(
            "{}{} runs, {} gates, a pass every {} s, feedback every {} s, {} at {} effort{}",
            if factory.paused {
                "claims paused, "
            } else {
                ""
            },
            factory.max_runs,
            factory.max_gates,
            factory.poll_seconds,
            factory.feedback_seconds,
            factory.model,
            factory.effort,
            factory
                .project_defaults
                .as_ref()
                .map(defaults_text)
                .unwrap_or_default()
        ),
        Some(SettingValue::ProjectFactory(factory)) => {
            let mut text = if factory.on { "on" } else { "off" }.to_owned();
            if !factory.logins.is_empty() {
                text.push_str(&format!(" as {}", factory.logins.join(", ")));
            }
            if factory.paused {
                text.push_str(", claims paused");
            }
            if factory.priority != Priority::Normal {
                text.push_str(&format!(", {} priority", priority_word(factory.priority)));
            }
            for (name, own) in [("model", &factory.model), ("effort", &factory.effort)] {
                if !own.is_empty() {
                    text.push_str(&format!(", own {name} {own}"));
                }
            }
            let own = factory.director_responses;
            for (name, word) in [
                ("needs info", own.needs_info.map(|word| word.as_str())),
                ("retry", own.stuck_retry.map(|word| word.as_str())),
                (
                    "disputed finding",
                    own.disputed_finding.map(|word| word.as_str()),
                ),
            ] {
                if let Some(word) = word {
                    text.push_str(&format!(", own {name} {word}"));
                }
            }
            let followed: Vec<&str> = [
                (factory.follows.login, "login"),
                (factory.follows.on, "factory"),
                (factory.follows.priority, "priority"),
            ]
            .into_iter()
            .filter_map(|(on, name)| on.then_some(name))
            .collect();
            if !followed.is_empty() {
                text.push_str(&format!(", follows the default {}", followed.join(", ")));
            }
            if let Some(allowed) = factory.allowed_machines() {
                let names: Vec<String> = allowed.iter().map(|id| fleet.name(*id)).collect();
                text.push_str(&format!(", allowed machines {}", names.join(", ")));
            }
            text
        }
        Some(SettingValue::ProjectQueue(queue)) => format!(
            "{}, Release Manager {}",
            match queue.merge_queue {
                MergeQueue::Off => "off",
                MergeQueue::Press => "on press",
                MergeQueue::Auto => "automatic",
            },
            if queue.release_manager { "on" } else { "off" }
        ),
        Some(SettingValue::Host(HostSettings::Vims(vims))) => {
            crate::factory::vims::settings_text(vims)
        }
        Some(SettingValue::ProjectHost(host)) => {
            let on = if host.on { "on" } else { "off" };
            let mut text = format!("{} {on}", host.kind());
            if !host.login.is_empty() {
                text.push_str(&format!(" as {}", host.login));
            }
            text.push_str(&match &host.options {
                HostOptions::Vims(vims) => crate::factory::vims::options_text(vims),
            });
            if host.paused {
                text.push_str(", claims paused");
            }
            text
        }
        Some(SettingValue::Schedule(schedule)) => {
            let mut text = format!(
                "{} \u{b7} {} \u{b7} {}",
                schedule.name,
                when_in_words(&schedule.when),
                schedule.zone
            );
            if schedule.paused {
                text.push_str(" \u{b7} paused");
            }
            text
        }
        Some(SettingValue::Skill(skill)) => format!(
            "{} \u{b7} {} \u{b7} {}",
            skill.name,
            skill.size,
            skill.digest.chars().take(8).collect::<String>()
        ),
        Some(SettingValue::Lesson(lesson)) => format!("a lesson for {}", lesson.skill),
        Some(SettingValue::AccountOrder(order)) => identities(order),
        Some(SettingValue::AccountDisabled(accounts) | SettingValue::AccountRemoved(accounts)) => {
            identities(accounts)
        }
        Some(SettingValue::AccountDefaults(defaults)) => format!(
            "{} {} at {} effort",
            defaults.provider, defaults.model, defaults.effort
        ),
        Some(SettingValue::Director(director)) => director_line(director),
        Some(SettingValue::Council(council)) => council_line(council),
        Some(SettingValue::Away(away)) => away_line(away),
        Some(SettingValue::ReviewGate(review_gate)) => review_gate_line(review_gate),
        Some(SettingValue::DetailedSessions) => "on".to_owned(),
        Some(SettingValue::Learning(learning)) => learning.text.clone(),
    }
}

fn review_gate_line(settings: &ReviewGateSettings) -> String {
    let on = PERSONAS
        .iter()
        .filter(|persona| persona.is_on(settings))
        .count();
    let edited = settings
        .personas
        .values()
        .map(|edit| &edit.prompt)
        .chain([&settings.shared, &settings.checker])
        .filter(|prompt| prompt.is_some())
        .count();
    let prompts = if edited == 1 { "prompt" } else { "prompts" };
    format!("{on} personas on \u{b7} {edited} edited {prompts}")
}

fn away_line(away: &AwaySettings) -> String {
    let kinds = match away.notify.len() {
        0 => "nothing".to_owned(),
        1 => "1 kind".to_owned(),
        n => format!("{n} kinds"),
    };
    format!(
        "digest at {} {} \u{b7} {kinds} to the webhook",
        away.digest_at, away.zone
    )
}

fn council_line(council: &CouncilSettings) -> String {
    council
        .seats()
        .iter()
        .zip(council.labels())
        .map(|(LensSeat { seat, .. }, label)| {
            let claude = format!(
                "{} at {}",
                seat.model.as_deref().unwrap_or("Factory's model"),
                seat.effort.as_deref().unwrap_or("Factory's effort")
            );
            let runs = match seat.resolved_agent() {
                Some((provider, model, effort)) => {
                    let mut named = format!("{} {model}", coordinator::agent_name(provider));
                    if let Some(effort) = effort {
                        named = format!("{named} at {effort}");
                    }
                    if seat.model.is_some() || seat.effort.is_some() {
                        named = format!("{named} (Claude: {claude})");
                    }
                    named
                }
                None => claude,
            };
            format!("{}: {runs}", label.replace('_', " "))
        })
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
}

fn director_line(director: &DirectorSettings) -> String {
    let answers = director.answers_per_issue.get();
    let noun = if answers == 1 { "answer" } else { "answers" };
    let mut parts = Vec::new();
    if director.paused {
        parts.push("paused".to_owned());
    }
    parts.push(format!("needs info: {}", director.needs_info.as_str()));
    parts.push(format!("retry: {}", director.stuck_retry.as_str()));
    parts.push(format!("{answers} {noun} per issue"));
    parts.join(" \u{b7} ")
}

fn identities<'a>(accounts: impl IntoIterator<Item = &'a IdentityKey>) -> String {
    let listed: Vec<&str> = accounts.into_iter().map(IdentityKey::as_str).collect();
    if listed.is_empty() {
        "none".to_owned()
    } else {
        listed.join(", ")
    }
}

/// When a schedule runs, in words: `Every day at 09:00`, `Weekdays at 09:00` or
/// `Every Monday at 09:00`. The prompt is never part of it.
fn when_in_words(when: &When) -> String {
    match when {
        When::Day { hour, minute } => format!("Every day at {hour:02}:{minute:02}"),
        When::Weekday { hour, minute } => format!("Weekdays at {hour:02}:{minute:02}"),
        When::Week { day, hour, minute } => {
            let day = match day {
                Day::Mon => "Monday",
                Day::Tue => "Tuesday",
                Day::Wed => "Wednesday",
                Day::Thu => "Thursday",
                Day::Fri => "Friday",
                Day::Sat => "Saturday",
                Day::Sun => "Sunday",
            };
            format!("Every {day} at {hour:02}:{minute:02}")
        }
    }
}

/// What names a record among its owner's.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Workspace(WorkspaceId),
    Terminal(TerminalId),
    Session(SessionId),
    /// An owner has one sample.
    Sample,
}

impl Key {
    fn of(record: &AnyRecord) -> Self {
        match record {
            AnyRecord::Workspace(r) => Self::Workspace(r.body.id),
            AnyRecord::Terminal(r) => Self::Terminal(r.body.id),
            AnyRecord::Session(r) => Self::Session(r.body.id),
            AnyRecord::MachineSample(_) => Self::Sample,
        }
    }
}

/// The records read so far, kept from one read of the list to the next, so that a read loads
/// only what was written since the last one.
#[derive(Default)]
struct Held {
    /// The highest version read from each owner.
    seen: BTreeMap<MachineId, u64>,
    /// The newest copy of each owner's records, deleted ones too: a closed terminal is what
    /// clears a "session failed" item.
    records: BTreeMap<MachineId, BTreeMap<Key, AnyRecord>>,
    snap: Option<AttentionSnap>,
}

struct AttentionSnap {
    revision: (u64, i64),
    accounts: Vec<AccountRecord>,
    settings: SharedSettings,
    statuses: Arc<BTreeMap<ProjectId, Vec<(MachineId, FactoryStatus)>>>,
    relay: Arc<(Vec<HostSession>, Vec<ManualWorkspace>)>,
    trail: Arc<Vec<StoredScheduleEvent>>,
    fleet: Option<(BTreeSet<MachineId>, Arc<Fleet>)>,
}

impl Held {
    /// Takes in what `store` holds above the versions already read, and says how many records
    /// that was. An owner with a record this build cannot read, one a newer build wrote before
    /// a rollback, is left out whole with a warning, as [`Peers::state`] leaves it out, and is
    /// read from its first record again on the next read.
    fn load(&mut self, store: &Store) -> Result<usize, StoreError> {
        let mut read = 0;
        for (owner, newest) in store.versions()? {
            let seen = self.seen.get(&owner).copied().unwrap_or(0);
            if newest <= seen {
                continue;
            }
            match store.since(owner, seen) {
                Ok(records) => {
                    read += records.len();
                    let held = self.records.entry(owner).or_default();
                    for record in records {
                        held.insert(Key::of(&record), record);
                    }
                    self.seen.insert(owner, newest);
                }
                Err(error) => {
                    tracing::warn!("attention: records of {owner} not shown: {error}");
                    self.seen.remove(&owner);
                    self.records.remove(&owner);
                }
            }
        }
        Ok(read)
    }

    /// Every record held, with the sessions and terminals of an owner not in `online` shown
    /// as unreachable, but for an ended session with a `conversation`, which keeps its state.
    fn as_seen(&self, online: &BTreeSet<MachineId>) -> Vec<AnyRecord> {
        self.records
            .values()
            .flat_map(BTreeMap::values)
            .map(|record| as_seen(record.clone(), online))
            .collect()
    }
}

/// The attention list of one machine: the fleet's items and those of each [`Source`].
pub struct Attention {
    retrier: Option<Arc<dyn Retrier>>,
    desk: Option<Arc<dyn Desking>>,
    me: MachineId,
    store: Arc<Mutex<Store>>,
    peers: Peers,
    coordinator: Arc<Coordinator>,
    sources: Vec<Arc<dyn Source>>,
    held: Arc<Mutex<Held>>,
    quiet: Option<Arc<Quiet>>,
    marks: Option<Arc<dyn Marks>>,
}

impl Attention {
    pub fn new(
        me: MachineId,
        store: Arc<Mutex<Store>>,
        peers: Peers,
        coordinator: Arc<Coordinator>,
    ) -> Self {
        Self {
            retrier: None,
            desk: None,
            me,
            store,
            peers,
            coordinator,
            sources: Vec::new(),
            held: Arc::default(),
            quiet: None,
            marks: None,
        }
    }

    /// Retries stuck runs through `retrier`. Without one, a retry this machine would make is
    /// `503`, as it cannot reach GitHub.
    pub fn with_retrier(mut self, retrier: Arc<dyn Retrier>) -> Self {
        self.retrier = Some(retrier);
        self
    }

    pub fn with_desk(mut self, desk: Arc<dyn Desking>) -> Self {
        self.desk = Some(desk);
        self
    }

    /// Adds `source`'s items to the list.
    pub fn with_source(mut self, source: Arc<dyn Source>) -> Self {
        self.sources.push(source);
        self
    }

    /// Reads this machine's `freshness`, which counts on `clock`, for "factory idle", and its
    /// `marks` for the factory work whose P1 items are left out. Without them the factory's
    /// items are still read from the statuses.
    pub fn with_factory(
        mut self,
        clock: Arc<dyn Clock>,
        freshness: Arc<Freshness>,
        marks: Arc<dyn Marks>,
    ) -> Self {
        self.quiet = Some(Arc::new(Quiet::new(clock, freshness)));
        self.marks = Some(marks);
        self
    }

    fn cached(
        &self,
        held: &mut Held,
        revision: (u64, i64),
        online: &BTreeSet<MachineId>,
    ) -> Option<Hit> {
        let snap = held.snap.as_ref().filter(|s| s.revision == revision)?;
        let (statuses, relay) = (Arc::clone(&snap.statuses), Arc::clone(&snap.relay));
        let trail = Arc::clone(&snap.trail);
        let cached = snap
            .fleet
            .as_ref()
            .filter(|(o, _)| o == online)
            .map(|(_, fleet)| Arc::clone(fleet));
        let fleet = match cached {
            Some(fleet) => fleet,
            None => {
                let (accounts, settings) = (snap.accounts.clone(), snap.settings.clone());
                let fleet = Arc::new(Fleet {
                    me: self.me,
                    accounts,
                    records: held.as_seen(online),
                    settings,
                    online: online.clone(),
                });
                if let Some(snap) = held.snap.as_mut() {
                    snap.fleet = Some((online.clone(), Arc::clone(&fleet)));
                }
                fleet
            }
        };
        Some(Hit {
            fleet,
            statuses,
            relay,
            trail,
        })
    }

    /// Every item that stands now and no person dismissed, ordered by kind and then id. Only the records written since
    /// the last read are loaded, and the factory statuses of each project whose factory is on are
    /// read in full only when the store was written since. Records are shown as [`Peers::state`] shows them, so an offline
    /// machine's sessions and terminals are unreachable (an ended session with a `conversation`
    /// keeps its state) and raise nothing but its "machine offline" item.
    pub async fn items(&self) -> Result<Vec<Item>, StoreError> {
        Ok(self.listed().await?.items)
    }

    pub async fn listed(&self) -> Result<Listed, StoreError> {
        let online = self.peers.online();
        let revision = store_revision(&self.store).await?;
        let hit = self.cached(&mut lock(&self.held), revision, &online);

        let (fleet, statuses, relay, trail) = match hit {
            Some(Hit {
                fleet,
                statuses,
                relay,
                trail,
            }) => (fleet, statuses, relay, trail),
            None => {
                let load = on_store(&self.store, {
                    let (held, online) = (Arc::clone(&self.held), online.clone());
                    move |store| {
                        let mut held = lock(&held);
                        held.load(store)?;
                        let accounts = store.accounts()?;
                        let settings = store.settings()?;
                        let mut statuses = BTreeMap::new();
                        for project in factory_on(&settings) {
                            statuses.insert(project.id, store.statuses(project.id)?);
                        }
                        let relay = match (
                            relay_read("attention", store.host_sessions())?,
                            relay_read("attention", store.manual_workspaces())?,
                        ) {
                            (Some(sessions), Some(workspaces)) => (sessions, workspaces),
                            _ => Default::default(),
                        };
                        let since = crate::wall::system_ms()
                            .saturating_sub(crate::usage::KEEP.unsigned_abs() * 1000);
                        let trail = store.over_limit_trails_since(EpochMs(since))?;
                        Ok::<_, StoreError>((
                            held.as_seen(&online),
                            accounts,
                            settings,
                            Arc::new(statuses),
                            Arc::new(relay),
                            Arc::new(trail),
                        ))
                    }
                });
                let ((records, accounts, settings, statuses, relay, trail), save_rev) =
                    at_one_revision(&self.store, revision, load).await?;
                let fleet = Arc::new(Fleet {
                    me: self.me,
                    accounts: accounts.clone(),
                    records,
                    settings: settings.clone(),
                    online: online.clone(),
                });
                if let Some(revision) = save_rev {
                    let mut held = lock(&self.held);
                    held.snap = Some(AttentionSnap {
                        revision,
                        accounts,
                        settings,
                        statuses: Arc::clone(&statuses),
                        relay: Arc::clone(&relay),
                        trail: Arc::clone(&trail),
                        fleet: Some((online.clone(), Arc::clone(&fleet))),
                    });
                }
                (fleet, statuses, relay, trail)
            }
        };

        let factory = FactoryFleet {
            statuses: &statuses,
            quiet: self.quiet.as_deref(),
            marks: self.marks.as_deref(),
        };
        let mut items = fleet_items(&fleet, &factory);
        items.extend(relay_items(&fleet, &relay.0, &relay.1));
        items.extend(limit_items(&fleet, &trail));
        for source in &self.sources {
            items.extend(source.items(&fleet));
        }
        items.sort_by(|a, b| (a.kind, &a.id).cmp(&(b.kind, &b.id)));
        for item in &mut items {
            item.card = item.raised_at.map(|at| occurrence(&item.id, at));
        }
        let (dismissed, items) = items
            .into_iter()
            .partition(|item| fleet.settings.dismissed.contains(item.card()));
        Ok(Listed {
            items,
            dismissed,
            login_pending: self.sources.iter().any(|source| source.pending()),
        })
    }
}

#[derive(serde::Serialize)]
pub struct Listed {
    pub items: Vec<Item>,
    pub dismissed: Vec<Item>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub login_pending: bool,
}

pub fn limit_items(fleet: &Fleet, trail: &[StoredScheduleEvent]) -> Vec<Item> {
    let mut slots: BTreeMap<(ScheduleId, EpochMs), Vec<&StoredScheduleEvent>> = BTreeMap::new();
    for event in trail {
        slots
            .entry((event.body.schedule, event.body.slot))
            .or_default()
            .push(event);
    }
    slots
        .into_iter()
        .filter_map(|((schedule, slot), events)| over_limit_item(fleet, schedule, slot, &events))
        .collect()
}

fn over_limit_item(
    fleet: &Fleet,
    schedule: ScheduleId,
    slot: EpochMs,
    events: &[&StoredScheduleEvent],
) -> Option<Item> {
    let holds = |want: fn(&TrailEvent) -> bool| events.iter().any(|e| want(&e.body.event));
    let (over, action, limit) = events.iter().find_map(|e| match &e.body.event {
        TrailEvent::OverLimit {
            action,
            limit_minutes,
        } => Some((*e, *action, *limit_minutes)),
        _ => None,
    })?;
    if holds(|e| matches!(e, TrailEvent::Prompted | TrailEvent::Archived)) {
        return None;
    }
    let started = events.iter().find_map(|e| match &e.body.event {
        TrailEvent::Started { session, .. } => Some(*session),
        _ => None,
    });
    let origin = Some(Origin::Scheduled { schedule, slot });
    let record = fleet.records.iter().find_map(|record| match record {
        AnyRecord::Session(r) if started.map_or(r.body.origin == origin, |id| r.body.id == id) => {
            Some(r)
        }
        _ => None,
    });
    let session = started.or(record.map(|r| r.body.id))?;
    if record.is_some_and(|r| r.deleted) {
        return None;
    }
    let resumed = fleet.records.iter().any(
        |record| matches!(record, AnyRecord::Session(r) if r.body.resumed_from == Some(session)),
    );
    if resumed {
        return None;
    }
    let workspace = record.map(|r| r.body.workspace).or_else(|| {
        events.iter().find_map(|e| match &e.body.event {
            TrailEvent::Placed { workspace, .. } => Some(*workspace),
            _ => None,
        })
    });
    let archived = workspace.is_some_and(|id| {
        fleet
            .records
            .iter()
            .any(|record| matches!(record, AnyRecord::Workspace(w) if w.body.id == id && w.deleted))
    });
    if archived {
        return None;
    }
    let owner = record.map_or(over.owner, |r| r.owner);
    let ended = holds(|e| matches!(e, TrailEvent::Ended { .. }));
    let name = events
        .iter()
        .find_map(|e| match &e.body.event {
            TrailEvent::Fired { name } => Some(name.clone()),
            _ => None,
        })
        .or_else(|| {
            fleet
                .settings
                .schedules
                .get(&schedule)
                .map(|s| s.name.clone())
        })
        .unwrap_or_else(|| "a removed schedule".to_owned());
    let machine_name = fleet.name(owner);
    let outcome = match (action, ended) {
        (OnLimit::Stop, true) => match waiting_tool(events, over) {
            Some("AskUserQuestion") => format!(
                "stopped after {limit} minutes while waiting for an answer to a question; \
                 Resume it to carry on"
            ),
            Some(tool) => format!(
                "stopped after {limit} minutes while waiting for permission to use {}; \
                 Resume it to carry on",
                redact(tool)
            ),
            None => format!("stopped after {limit} minutes; Resume it to carry on"),
        },
        (OnLimit::Stop, false) if holds(|e| matches!(e, TrailEvent::StopFailed)) => {
            "could not stop it: it is still running".to_owned()
        }
        (OnLimit::Stop, false) => format!("stopping it after {limit} minutes"),
        (OnLimit::Notify, false) => format!("still running past {limit} minutes"),
        (OnLimit::Notify, true) => format!("ran past {limit} minutes and ended"),
    };
    let todo = match (action, ended) {
        (OnLimit::Stop, true) => "Resume it from its card, or archive its workspace",
        _ => "Open its terminal and see what it is doing",
    };
    let terminal = record.map(|r| r.body.terminal).filter(|id| {
        fleet.records.iter().any(
            |record| matches!(record, AnyRecord::Terminal(t) if t.body.id == *id && !t.deleted),
        )
    });
    Some(Item {
        terminal,
        raised_at: Some(over.body.at),
        sentence: Some(format!(
            "The scheduled session of {name} on {machine_name} passed its {limit}-minute limit"
        )),
        ..fleet.item_detailed(
            Kind::ScheduledOverLimit,
            session,
            owner,
            crate::raise::title(Kind::ScheduledOverLimit).to_owned(),
            format!("{name} on {machine_name}: {outcome}"),
            todo.to_owned(),
        )
    })
}

fn waiting_tool<'a>(
    events: &[&'a StoredScheduleEvent],
    over: &StoredScheduleEvent,
) -> Option<&'a str> {
    let state = events
        .iter()
        .filter(|e| e.owner == over.owner && e.version < over.version)
        .filter_map(|e| match &e.body.event {
            TrailEvent::State { to, waiting_for } => Some((e.version, to, waiting_for)),
            _ => None,
        })
        .max_by_key(|(version, ..)| *version)?;
    match state {
        (_, TrailState::WaitingForYou, Some(tool)) => Some(tool.as_str()),
        _ => None,
    }
}

struct Hit {
    fleet: Arc<Fleet>,
    statuses: Arc<BTreeMap<ProjectId, Vec<(MachineId, FactoryStatus)>>>,
    relay: Arc<(Vec<HostSession>, Vec<ManualWorkspace>)>,
    trail: Arc<Vec<StoredScheduleEvent>>,
}

#[derive(Debug)]
pub enum Refusal {
    Missing(String),
    Conflict(String),
    Unavailable(String),
    NoAnswer(String),
    Upstream(String),
    Failed(String),
    Unprocessable {
        message: String,
        field: &'static str,
    },
    Edit(CoordinatorError),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::Missing(message)
            | Refusal::Conflict(message)
            | Refusal::Unavailable(message)
            | Refusal::NoAnswer(message)
            | Refusal::Upstream(message)
            | Refusal::Failed(message)
            | Refusal::Unprocessable { message, .. } => f.write_str(message),
            Refusal::Edit(error) => write!(f, "{error}"),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Retry {
    Done,
    Carry(MachineId),
}

impl Attention {
    pub async fn dismiss(&self, id: &str) -> Result<(), Refusal> {
        self.set_dismissed(id, true).await
    }

    pub async fn restore(&self, id: &str) -> Result<(), Refusal> {
        self.set_dismissed(id, false).await
    }

    async fn set_dismissed(&self, id: &str, dismissed: bool) -> Result<(), Refusal> {
        let names_an_occurrence = id.contains('@');
        let card = if names_an_occurrence {
            id.to_owned()
        } else {
            match self.standing(id).await {
                Ok(item) => item.card().to_owned(),
                Err(Refusal::Missing(_)) => id.to_owned(),
                Err(refusal) => return Err(refusal),
            }
        };
        self.coordinator
            .edit(Edit::SetDismissed { card, dismissed })
            .await
            .map(|_| ())
            .map_err(Refusal::Edit)
    }

    async fn standing(&self, id: &str) -> Result<Item, Refusal> {
        let Listed {
            items, dismissed, ..
        } = self
            .listed()
            .await
            .map_err(|e| Refusal::Failed(e.to_string()))?;
        items
            .into_iter()
            .chain(dismissed)
            .find(|item| item.id == id)
            .ok_or_else(|| Refusal::Missing(format!("no attention item {id:?}")))
    }

    pub async fn retry(&self, id: &str, carried: bool) -> Result<Retry, Refusal> {
        let item = self.standing(id).await?;
        let run = match id
            .strip_prefix("run_stuck:")
            .and_then(|run| run.parse::<RunId>().ok())
        {
            Some(run) if item.kind == Kind::RunStuck => run,
            _ => {
                return Err(Refusal::Conflict(
                    "only a \"run stuck\" item can be retried".to_owned(),
                ));
            }
        };
        let Some(approved_at) = item.approved_at.clone() else {
            return Err(Refusal::Conflict(format!(
                "the factory holds no recorded approval for the run of {}, which a retry checks \
                 the issue text against, so nothing was changed: review the issue text, then \
                 apply factory:ready on GitHub",
                issue(&run)
            )));
        };
        if !item.retryable {
            return Err(Refusal::Conflict(format!(
                "the factory does not mark the run of {} retryable: it stopped on its issue text \
                 or its approval, or its stop is not on record, so nothing was changed: review \
                 the issue text, then apply factory:ready on GitHub",
                issue(&run)
            )));
        }
        let acting = self
            .coordinator
            .acting()
            .await
            .map_err(|e| Refusal::Failed(e.to_string()))?;
        match acting_for(acting, self.me, carried) {
            Acting::Here => {}
            Acting::Carry(acting) => return Ok(Retry::Carry(acting)),
            Acting::NoLonger => {
                return Err(Refusal::Unavailable(
                    "this machine no longer acts as coordinator, so nothing was changed; retry again"
                        .to_owned(),
                ));
            }
        }
        self.retry_here(&run, &approved_at)
            .await
            .map(|()| Retry::Done)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Acted {
    Done,
    Carry(MachineId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    Send,
    Edited(String),
    Leave,
}

pub trait Desking: Send + Sync {
    fn act(&self, run: &RunId, act: Act, machine: MachineId, name: &str) -> Result<(), Refusal>;
}

impl Attention {
    pub async fn act(
        &self,
        id: &str,
        act: Act,
        carried: bool,
        machine: MachineId,
    ) -> Result<Acted, Refusal> {
        let item = self.standing(id).await?;
        let stopped = [
            ("run_needs_info:", Kind::RunNeedsInfo),
            ("run_stuck:", Kind::RunStuck),
        ]
        .into_iter()
        .find_map(|(prefix, kind)| {
            id.strip_prefix(prefix)
                .filter(|_| item.kind == kind)
                .and_then(|run| run.parse::<RunId>().ok())
        });
        let Some(run) = stopped else {
            return Err(Refusal::Conflict(
                "only a \"run needs info\" or \"run stuck\" item has a draft to send or leave"
                    .to_owned(),
            ));
        };
        if matches!(act, Act::Edited(_)) && item.kind == Kind::RunStuck {
            return Err(Refusal::Unprocessable {
                message: NO_TEXT_TO_EDIT.to_owned(),
                field: "text",
            });
        }
        if matches!(act, Act::Send | Act::Edited(_))
            && item.kind == Kind::RunStuck
            && !item.retryable
        {
            return Err(Refusal::Conflict(format!(
                "the factory does not mark the run of {} retryable, so its retry draft is not \
                 sent and nothing was changed: review the issue text, then apply factory:ready \
                 on GitHub",
                issue(&run)
            )));
        }
        let acting = self
            .coordinator
            .acting()
            .await
            .map_err(|e| Refusal::Failed(e.to_string()))?;
        match acting_for(acting, self.me, carried) {
            Acting::Here => {}
            Acting::Carry(acting) => {
                if matches!(act, Act::Edited(_))
                    && self
                        .peers
                        .protocols()
                        .get(&acting)
                        .is_some_and(|speaks| *speaks < EDITED_SEND_SINCE)
                {
                    let name = on_store(&self.store, |store| store.settings())
                        .await
                        .map_err(|e| Refusal::Failed(e.to_string()))?
                        .machine_name(acting);
                    return Err(Refusal::Unavailable(format!(
                        "{name} runs an older Foundry, which cannot send an edited answer, so \
                         nothing was sent: send the draft as it stands, or update {name}"
                    )));
                }
                return Ok(Acted::Carry(acting));
            }
            Acting::NoLonger => {
                return Err(Refusal::Unavailable(
                    "this machine no longer acts as coordinator, so nothing was changed; try again"
                        .to_owned(),
                ));
            }
        }
        let Some(desk) = self.desk.clone() else {
            return Err(Refusal::Unavailable(format!(
                "machine {} cannot reach GitHub for the Director, so nothing was changed",
                self.me
            )));
        };
        let name = on_store(&self.store, |store| store.settings())
            .await
            .map_err(|e| Refusal::Failed(e.to_string()))?
            .machine_name(machine);
        tokio::task::spawn_blocking(move || desk.act(&run, act, machine, &name))
            .await
            .map_err(|e| Refusal::Failed(format!("the Director's desk did not finish: {e}")))?
            .map(|()| Acted::Done)
    }
}

/// What a retry needs of the acting coordinator: GitHub as a project's login, and this
/// machine's known secrets hidden in what it answers.
pub trait Retrier: Send + Sync {
    /// GitHub as `login`; `None` when this machine holds no usable token for it.
    fn tracker(&self, login: &str) -> Option<Hosts>;
    /// `text` with this machine's known secrets hidden.
    fn hide(&self, text: &str) -> String;
}

pub fn no_answer(e: &TrackerError) -> bool {
    e.gave_no_answer()
}

#[derive(Debug, PartialEq, Eq)]
pub enum Acting {
    Here,
    Carry(MachineId),
    NoLonger,
}

pub fn acting_for(acting: MachineId, me: MachineId, carried: bool) -> Acting {
    match (acting == me, carried) {
        (true, _) => Acting::Here,
        (false, false) => Acting::Carry(acting),
        (false, true) => Acting::NoLonger,
    }
}

impl Attention {
    /// Moves `run`'s issue from stuck to ready as the first of its project's logins this machine
    /// holds a token for, on this machine, which
    /// acts as coordinator, only while its text is as an instructor approved it at
    /// `approved_at`: a retry never approves new text.
    async fn retry_here(&self, run: &RunId, approved_at: &str) -> Result<(), Refusal> {
        let settings = on_store(&self.store, |store| store.settings())
            .await
            .map_err(|e| Refusal::Failed(e.to_string()))?;
        let logins = factory_on(&settings)
            .find(|project| {
                crate::factory::github_repo(&project.repo)
                    .is_some_and(|repo| repo.eq_ignore_ascii_case(run.repo()))
            })
            .and_then(|project| {
                match (
                    settings.project_factory.get(&project.id),
                    settings.project_host.get(&project.id),
                ) {
                    (Some(factory), _) if factory.on => Some(factory.logins.clone()),
                    (_, Some(host)) if host.on => Some(vec![host.login.clone()]),
                    _ => None,
                }
            });
        let Some(logins) = logins else {
            return Err(Refusal::Conflict(crate::factory::acting::no_project(
                run.repo(),
            )));
        };
        // The retry acts as the first login this machine can: the factory's acting login. With
        // none, the 503 names the first.
        let login = logins.first().cloned().unwrap_or_default();
        let Some(retrier) = self.retrier.clone() else {
            return Err(no_token(self.me, &login));
        };
        let (repo, issue, approved_at) =
            (run.repo().to_owned(), run.issue(), approved_at.to_owned());
        let retried = tokio::task::spawn_blocking({
            let retrier = retrier.clone();
            move || {
                logins
                    .iter()
                    .find_map(|login| retrier.tracker(login))
                    .map(|hosts| hosts.issues.retry_stuck(&repo, issue, &approved_at))
            }
        })
        .await;
        match retried {
            Ok(None) => Err(no_token(self.me, &login)),
            Ok(Some(Ok(Retried::Ready))) => Ok(()),
            Ok(Some(Ok(Retried::NotStuck))) => Err(Refusal::Conflict(format!(
                "issue {:#} of {} no longer carries factory:stuck, so nothing was changed",
                run.issue(),
                run.repo()
            ))),
            Ok(Some(Ok(Retried::TextNotApproved))) => Err(Refusal::Conflict(format!(
                "the text of issue {:#} of {} is not as an instructor approved it, or that \
                 cannot be told, so nothing was changed: review the issue text, then apply \
                 factory:ready on GitHub",
                run.issue(),
                run.repo()
            ))),
            Ok(Some(Ok(Retried::NoInstructors(why)))) => Err(Refusal::Conflict(format!(
                "{why}, so the text of issue {:#} of {} cannot be checked against its approval \
                 and nothing was changed",
                run.issue(),
                run.repo()
            ))),
            Ok(Some(Err(e))) => {
                let message = retrier.hide(&e.to_string());
                Err(if no_answer(&e) {
                    Refusal::NoAnswer(message)
                } else {
                    Refusal::Upstream(message)
                })
            }
            Err(e) => Err(Refusal::Failed(format!("the retry did not finish: {e}"))),
        }
    }
}

/// The refusal for a machine that holds no usable token for `login`.
fn no_token(me: MachineId, login: &str) -> Refusal {
    Refusal::Unavailable(format!(
        "machine {me} holds no usable GitHub token for {login}, so nothing was changed; run \
         `foundryd secret set github:{login}` there"
    ))
}

#[cfg(test)]
mod tests;
