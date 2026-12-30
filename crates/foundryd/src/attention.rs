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
//! - `GET /api/attention`: `{"items": [...], "dismissed": [...]}`, each an [`Item`]. An item a
//!   person dismissed stands only in `dismissed`.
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
    AccountRecord, FactoryStatus, HeldUpKind, HostOptions, HostSession, HostSettings, IdentityKey,
    Keyboard, ManualWorkspace, MergeQueue, NotHolding, Priority, ProjectDefaults, RunId,
    SessionTask, StuckCode,
};
use foundry_proto::ids::{MachineId, ProjectId, ScheduleId, SessionId, TerminalId, WorkspaceId};
use foundry_proto::messages::EDITED_SEND_SINCE;
use foundry_proto::record::{AnyRecord, Origin, Session, Terminal};
use foundry_proto::settings::{
    AwaySettings, CouncilSettings, Day, DirectorSettings, Edit, LensSeat, OnLimit, Project,
    SettingKey, SettingValue, SharedSettings, Stamp, StampKey, When,
};
use foundry_proto::state::{SessionState, TerminalState};
use foundry_proto::units::EpochMs;

use crate::claude_auth::LoggedOut;
use crate::clock::Clock;
use crate::coordinator::{self, Coordinator, CoordinatorError};
use crate::factory::github::{OtherKind, Retried, Tracker, TrackerError};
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
use crate::secrets::redact;
use crate::sessions::STUCK_AFTER;
use crate::store::factory::StoredScheduleEvent;
use crate::store::factory::relay_read;
use crate::store::{Store, StoreError};
use crate::sync::{OFFLINE_AFTER, Peers, as_seen, at_one_revision, on_store, store_revision};

impl Source for crate::sessions::claude::Login {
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
                && work.sessions.contains(&r.body.id)
            {
                work.workspaces.insert(r.body.workspace);
            }
        }
        work
    }

    fn session(&self, session: &Session) -> bool {
        session.director_thread || self.sessions.contains(&session.id)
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
                if let Some(limits) = fleet.settings.limits.get(&r.owner) {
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
                format!("You hold the keyboard of #{}", run.issue()),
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
            item.issue_url = Some(issue_url(&held.run));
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
            item.issue_url = Some(issue_url(run));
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
            item.issue_url = Some(issue_url(run));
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
            item.issue_url = Some(issue_url(run));
            item.project = Some(project.id);
            items.push(item);
        }
        for claim in &status.foreign {
            let mut item = fleet.item(
                Kind::ForeignClaim,
                format!("{}__{}", project.id, claim.issue),
                writer,
                format!(
                    "Issue #{} of {}, {}, is in factory:{} under a claim that is not Foundry's",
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
                .map(|repo| crate::factory::issue_url(&repo, claim.issue));
            items.push(item);
        }
    }
    items
}

/// The GitHub page of `run`'s issue.
fn issue_url(run: &RunId) -> String {
    crate::factory::issue_url(run.repo(), run.issue())
}

/// `owner/name#N` of `run`'s issue.
fn issue(run: &RunId) -> String {
    format!("{}#{}", run.repo(), run.issue())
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
        Some(SettingValue::Limits(limits)) => {
            use foundry_proto::settings::Limits;
            let sessions = if limits.max_sessions == Limits::NO_MAX_SESSIONS {
                "no session limit".to_owned()
            } else {
                format!("at most {} sessions", limits.max_sessions)
            };
            let load = if limits.max_load_per_core == Limits::NO_MAX_LOAD_PER_CORE {
                "no load limit".to_owned()
            } else {
                format!("load per core under {}", limits.max_load_per_core)
            };
            let disk = if limits.min_free_disk == Limits::NO_MIN_FREE_DISK {
                "no disk limit".to_owned()
            } else {
                format!("{:.1} GB free disk", limits.min_free_disk.0 as f64 / 1e9)
            };
            format!("{sessions}, {load}, {disk}")
        }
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
        Some(SettingValue::Learning(learning)) => learning.text.clone(),
    }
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
        Ok(Listed { items, dismissed })
    }
}

#[derive(serde::Serialize)]
pub struct Listed {
    pub items: Vec<Item>,
    pub dismissed: Vec<Item>,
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
        let Listed { items, dismissed } = self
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
    fn tracker(&self, login: &str) -> Option<Arc<dyn Tracker>>;
    /// `text` with this machine's known secrets hidden.
    fn hide(&self, text: &str) -> String;
}

pub fn no_answer(e: &TrackerError) -> bool {
    matches!(
        e,
        TrackerError::Timeout { .. }
            | TrackerError::Other {
                kind: OtherKind::NoAnswer,
                ..
            }
    )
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
            return Err(Refusal::Conflict(format!(
                "no project whose factory is on works {}, so nothing was changed",
                run.repo()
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
                    .map(|tracker| tracker.retry_stuck(&repo, issue, &approved_at))
            }
        })
        .await;
        match retried {
            Ok(None) => Err(no_token(self.me, &login)),
            Ok(Some(Ok(Retried::Ready))) => Ok(()),
            Ok(Some(Ok(Retried::NotStuck))) => Err(Refusal::Conflict(format!(
                "issue #{} of {} no longer carries factory:stuck, so nothing was changed",
                run.issue(),
                run.repo()
            ))),
            Ok(Some(Ok(Retried::TextNotApproved))) => Err(Refusal::Conflict(format!(
                "the text of issue #{} of {} is not as an instructor approved it, or that \
                 cannot be told, so nothing was changed: review the issue text, then apply \
                 factory:ready on GitHub",
                run.issue(),
                run.repo()
            ))),
            Ok(Some(Ok(Retried::NoInstructors(why)))) => Err(Refusal::Conflict(format!(
                "{why}, so the text of issue #{} of {} cannot be checked against its approval \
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
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use foundry_proto::ids::{ProjectId, SessionId, WorkspaceId};
    use foundry_proto::messages::{PROTOCOL, PeerMessage};
    use foundry_proto::record::{MachineSample, Record, Session, Workspace};
    use foundry_proto::settings::{
        Limits, Machine, Outcome, Overwritten, Project, Stamp, StampKey,
    };
    use futures::future::BoxFuture;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use foundry_proto::factory::{
        FactoryBody, FactoryRecord, FactoryStatus, ForeignClaim, HeldUp, HeldUpKind, HostKind,
        LiveRun, NotHolding, ProjectFactory, RunId, Target,
    };

    fn setting_of(item: &Item) -> &str {
        item.id.rsplit_once('@').unwrap().0
    }

    #[test]
    fn only_a_timeout_or_no_answer_from_github_is_a_no_answer() {
        let timeout = TrackerError::Timeout {
            command: "gh api".to_owned(),
            seconds: 30,
        };
        let silent = TrackerError::Other {
            kind: OtherKind::NoAnswer,
            message: "no answer".to_owned(),
        };
        let refused = TrackerError::Other {
            kind: OtherKind::Failed,
            message: "refused".to_owned(),
        };
        let auth = TrackerError::Auth {
            command: "gh api".to_owned(),
            stderr: "bad credentials".to_owned(),
        };
        assert!(no_answer(&timeout));
        assert!(no_answer(&silent));
        assert!(!no_answer(&refused));
        assert!(!no_answer(&auth));
    }

    #[test]
    fn a_request_runs_here_carries_once_or_is_refused_once_carried() {
        let (me, other) = (MachineId::random(), MachineId::random());
        assert_eq!(acting_for(me, me, false), Acting::Here);
        assert_eq!(acting_for(me, me, true), Acting::Here);
        assert_eq!(acting_for(other, me, false), Acting::Carry(other));
        assert_eq!(acting_for(other, me, true), Acting::NoLonger);
    }

    use super::*;
    use crate::clock::{Clock, FakeClock};
    use crate::coordinator::CoordinatorError;
    use crate::factory::github::fake::TextChecked;
    use crate::factory::lifecycle::approval::TextCheck;
    use crate::factory::status::{Freshness, PassResults, build, not_holding};
    use crate::sync::{Conn, Dialer};
    use foundry_proto::hex::Hex;
    use foundry_proto::units::{Bytes, EpochMs};

    const GB: u64 = 1_000_000_000;

    /// What this machine marks as factory work, in a test.
    #[derive(Default)]
    struct Marked {
        sessions: BTreeMap<SessionId, ProjectId>,
        workspaces: BTreeMap<WorkspaceId, ProjectId>,
    }

    impl Marks for Marked {
        fn factory_session(&self, session: SessionId) -> Option<ProjectId> {
            self.sessions.get(&session).copied()
        }

        fn factory_workspace(&self, workspace: WorkspaceId) -> Option<ProjectId> {
            self.workspaces.get(&workspace).copied()
        }
    }

    /// This machine and one peer, both named and both heard from, holding nothing yet.
    struct World {
        me: MachineId,
        peer: MachineId,
        records: Vec<AnyRecord>,
        settings: SharedSettings,
        online: BTreeSet<MachineId>,
        version: u64,
        /// Every writer's status of each project.
        statuses: BTreeMap<ProjectId, Vec<(MachineId, FactoryStatus)>>,
        /// This machine's freshness and quiet on a clock the test moves, when it keeps them.
        quiet: Option<(Arc<Freshness>, Quiet)>,
        marked: Marked,
    }

    impl World {
        fn new() -> Self {
            let (me, peer) = (MachineId::random(), MachineId::random());
            let machine = |id, name: &str| Machine {
                id,
                name: name.into(),
                address: "100.64.0.1".into(),
                key: Hex::default(),
            };
            Self {
                me,
                peer,
                records: Vec::new(),
                settings: SharedSettings {
                    machines: vec![machine(me, "this-mac"), machine(peer, "trilogy-mac")],
                    ..SharedSettings::default()
                },
                online: [me, peer].into(),
                version: 0,
                statuses: BTreeMap::new(),
                quiet: None,
                marked: Marked::default(),
            }
        }

        /// A project named `foundry` whose factory is `on`, with this machine first in the
        /// coordinator order, so it acts.
        fn factory_project(&mut self, on: bool) -> ProjectId {
            let id = with_factory_on(self.me, &mut self.settings);
            self.turn(id, on);
            self.settings.priority = vec![self.me, self.peer];
            id
        }

        /// Turns `project`'s factory `on` or off, with a new stamp, as an edit does.
        fn turn(&mut self, project: ProjectId, on: bool) {
            self.settings
                .project_factory
                .get_mut(&project)
                .expect("a factory project")
                .on = on;
            self.settings.seq += 1;
            self.settings.stamps.insert(
                StampKey::Setting(SettingKey::ProjectFactory(project)),
                Stamp {
                    seq: self.settings.seq,
                    by: self.me,
                },
            );
        }

        /// Puts `status` in place of any status `writer` wrote of its project.
        fn status(&mut self, writer: MachineId, status: FactoryStatus) {
            let held = self.statuses.entry(status.project).or_default();
            held.retain(|(w, _)| *w != writer);
            held.push((writer, status));
        }

        /// Gives this machine a freshness and a quiet on a fake clock, and returns the clock.
        fn keep_freshness(&mut self) -> Arc<FakeClock> {
            let (clock, freshness, quiet) = fake_quiet();
            self.quiet = Some((freshness, quiet));
            clock
        }

        fn freshness(&self) -> &Freshness {
            &self.quiet.as_ref().expect("keep_freshness was called").0
        }

        fn record<T>(&mut self, owner: MachineId, deleted: bool, body: T) -> Record<T> {
            self.version += 1;
            Record {
                owner,
                version: self.version,
                deleted,
                body,
            }
        }

        /// Puts `record` in place of any held record of the same kind and id.
        fn put(&mut self, record: AnyRecord) {
            let same = |a: &AnyRecord, b: &AnyRecord| match (a, b) {
                (AnyRecord::Workspace(a), AnyRecord::Workspace(b)) => a.body.id == b.body.id,
                (AnyRecord::Terminal(a), AnyRecord::Terminal(b)) => a.body.id == b.body.id,
                (AnyRecord::Session(a), AnyRecord::Session(b)) => a.body.id == b.body.id,
                (AnyRecord::MachineSample(a), AnyRecord::MachineSample(b)) => a.owner == b.owner,
                _ => false,
            };
            self.records.retain(|held| !same(held, &record));
            self.records.push(record);
        }

        fn workspace(&mut self, owner: MachineId, setup: Option<TerminalId>) -> WorkspaceId {
            let id = WorkspaceId::random();
            self.put_workspace(owner, id, setup, false);
            id
        }

        fn put_workspace(
            &mut self,
            owner: MachineId,
            id: WorkspaceId,
            setup: Option<TerminalId>,
            deleted: bool,
        ) {
            let body = Workspace {
                id,
                project: ProjectId::random(),
                name: "fix login".into(),
                branch: "fix-login".into(),
                base: "main".into(),
                setup,
            };
            let record = self.record(owner, deleted, body);
            self.put(AnyRecord::Workspace(record));
        }

        fn terminal(
            &mut self,
            owner: MachineId,
            id: TerminalId,
            workspace: WorkspaceId,
            exited: Option<Option<i32>>,
            deleted: bool,
        ) {
            let body = Terminal {
                id,
                workspace,
                state: if exited.is_some() {
                    TerminalState::Exited
                } else {
                    TerminalState::Running
                },
                exit_code: exited.flatten(),
            };
            let record = self.record(owner, deleted, body);
            self.put(AnyRecord::Terminal(record));
        }

        /// A session of `owner` in `state`, in a workspace of its own with a running terminal.
        fn session(&mut self, owner: MachineId, state: SessionState) -> Session {
            let workspace = self.workspace(owner, None);
            let terminal = TerminalId::random();
            self.terminal(owner, terminal, workspace, None, false);
            let body = Session {
                provider: foundry_proto::factory::Provider::Claude,
                id: SessionId::random(),
                workspace,
                terminal,
                model: "opus".into(),
                ran_model: None,
                state,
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
            };
            self.put_session(owner, body.clone(), false);
            body
        }

        fn put_session(&mut self, owner: MachineId, body: Session, deleted: bool) {
            let record = self.record(owner, deleted, body);
            self.put(AnyRecord::Session(record));
        }

        fn sample(&mut self, owner: MachineId, free_disk: u64, refused: Option<&str>) {
            let body = MachineSample {
                load_per_core: 0.1,
                free_memory: Bytes(8 * GB),
                free_data_volume: Bytes(free_disk),
                update_refused: refused.map(str::to_owned),
                ..MachineSample::fixture()
            };
            let record = self.record(owner, false, body);
            self.put(AnyRecord::MachineSample(record));
        }

        fn items(&self) -> Vec<Item> {
            let fleet = Fleet {
                me: self.me,
                accounts: Vec::new(),
                records: self.records.clone(),
                settings: self.settings.clone(),
                online: self.online.clone(),
            };
            let factory = FactoryFleet {
                statuses: &self.statuses,
                quiet: self.quiet.as_ref().map(|(_, q)| q),
                marks: Some(&self.marked),
            };
            fleet_items(&fleet, &factory)
        }

        fn of(&self, kind: Kind) -> Vec<Item> {
            self.items()
                .into_iter()
                .filter(|i| i.kind == kind)
                .collect()
        }
    }

    // --- machine offline ---

    #[test]
    fn a_machine_not_heard_from_raises_machine_offline() {
        let mut world = World::new();
        world.online.remove(&world.peer);
        let items = world.of(Kind::MachineOffline);
        assert_eq!(items.len(), 1, "{items:?}");
        let item = &items[0];
        assert_eq!(item.id, format!("machine_offline:{}", world.peer));
        assert_eq!(item.machine, world.peer);
        assert_eq!(item.machine_name, "trilogy-mac");
        assert!(item.what.contains("trilogy-mac"), "{}", item.what);
        assert!(item.what.contains("15 seconds"), "{}", item.what);
        assert!(!item.todo.is_empty());
    }

    #[test]
    fn a_machine_heard_from_again_clears_machine_offline() {
        let mut world = World::new();
        world.online.remove(&world.peer);
        assert_eq!(world.of(Kind::MachineOffline).len(), 1);
        world.online.insert(world.peer);
        assert!(world.of(Kind::MachineOffline).is_empty());
    }

    // --- sessions ---

    #[test]
    fn a_stuck_session_raises_session_stuck() {
        let mut world = World::new();
        let session = world.session(world.peer, SessionState::Stuck);
        let items = world.of(Kind::SessionStuck);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].id, format!("session_stuck:{}", session.id));
        assert_eq!(items[0].machine, world.peer);
        assert_eq!(items[0].terminal, Some(session.terminal));
        assert!(items[0].what.contains("10 minutes"), "{}", items[0].what);
    }

    #[test]
    fn output_or_an_event_or_the_end_of_the_session_clears_session_stuck() {
        for (state, deleted) in [
            (SessionState::Working, false),
            (SessionState::Idle, false),
            (SessionState::Finished, false),
            (SessionState::Stuck, true),
        ] {
            let mut world = World::new();
            let mut session = world.session(world.me, SessionState::Stuck);
            assert_eq!(world.of(Kind::SessionStuck).len(), 1);
            session.state = state;
            world.put_session(world.me, session, deleted);
            assert!(world.of(Kind::SessionStuck).is_empty(), "{state:?}");
        }
    }

    #[test]
    fn a_session_waiting_for_you_raises_session_waiting() {
        let mut world = World::new();
        let session = world.session(world.me, SessionState::WaitingForYou);
        let items = world.of(Kind::SessionWaiting);
        assert_eq!(items.len(), 1, "{items:?}");
        let item = &items[0];
        assert_eq!(item.id, format!("session_waiting:{}", session.id));
        assert_eq!(item.machine_name, "this-mac");
        assert_eq!(item.terminal, Some(session.terminal));
        assert_eq!(
            item.what,
            "A session in fix login on this-mac is waiting for you"
        );
    }

    #[test]
    fn an_answer_clears_session_waiting() {
        let mut world = World::new();
        let mut session = world.session(world.me, SessionState::WaitingForYou);
        assert_eq!(world.of(Kind::SessionWaiting).len(), 1);
        session.state = SessionState::Working;
        world.put_session(world.me, session, false);
        assert!(world.of(Kind::SessionWaiting).is_empty());
    }

    #[test]
    fn a_failed_session_raises_session_failed_with_its_exit_code() {
        let mut world = World::new();
        let peer = world.peer;
        let session = world.session(peer, SessionState::Failed);
        world.terminal(
            peer,
            session.terminal,
            session.workspace,
            Some(Some(2)),
            false,
        );
        let items = world.of(Kind::SessionFailed);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].id, format!("session_failed:{}", session.id));
        assert_eq!(items[0].terminal, Some(session.terminal));
        assert!(
            items[0].what.ends_with("failed (exit code 2)"),
            "{}",
            items[0].what
        );
    }

    #[test]
    fn closing_its_terminal_clears_session_failed() {
        let mut world = World::new();
        let peer = world.peer;
        let session = world.session(peer, SessionState::Failed);
        assert_eq!(world.of(Kind::SessionFailed).len(), 1);
        world.terminal(
            peer,
            session.terminal,
            session.workspace,
            Some(Some(2)),
            true,
        );
        assert!(world.of(Kind::SessionFailed).is_empty());
    }

    mod offline_failed_session {
        use super::*;

        #[test]
        fn an_offline_owners_settled_failed_session_raises_no_session_failed() {
            let mut world = World::new();
            let peer = world.peer;
            let mut session = world.session(peer, SessionState::Failed);
            session.conversation = Some("4a7c1e2f-conversation".into());
            world.put_session(peer, session.clone(), false);
            assert_eq!(world.of(Kind::SessionFailed).len(), 1);

            world.online.remove(&peer);
            let held = world.records.clone();
            world.records = held
                .iter()
                .cloned()
                .map(|record| as_seen(record, &world.online))
                .collect();
            let kept = world.records.iter().any(|record| {
                matches!(record, AnyRecord::Session(r)
                    if r.body.id == session.id && r.body.state == SessionState::Failed)
            });
            assert!(kept, "{:?}", world.records);
            let items = world.of(Kind::SessionFailed);
            assert!(items.is_empty(), "{items:?}");

            world.online.insert(peer);
            world.records = held;
            let items = world.of(Kind::SessionFailed);
            assert_eq!(items.len(), 1, "{items:?}");
            assert_eq!(items[0].id, format!("session_failed:{}", session.id));
        }
    }

    #[test]
    fn a_session_in_any_other_state_raises_nothing() {
        let mut world = World::new();
        for state in [
            SessionState::Starting,
            SessionState::Working,
            SessionState::Idle,
            SessionState::Finished,
            SessionState::Unreachable,
        ] {
            world.session(world.me, state);
        }
        assert!(world.items().is_empty(), "{:?}", world.items());
    }

    // --- setup failed ---

    /// A workspace of the peer whose setup terminal exited with `code`.
    fn setup_exited(world: &mut World, code: Option<i32>) -> (WorkspaceId, TerminalId) {
        let terminal = TerminalId::random();
        let workspace = world.workspace(world.peer, Some(terminal));
        world.terminal(world.peer, terminal, workspace, Some(code), false);
        (workspace, terminal)
    }

    #[test]
    fn a_setup_terminal_that_exits_non_zero_raises_setup_failed() {
        for code in [Some(3), None] {
            let mut world = World::new();
            let (workspace, terminal) = setup_exited(&mut world, code);
            let items = world.of(Kind::SetupFailed);
            assert_eq!(items.len(), 1, "{code:?}: {items:?}");
            assert_eq!(items[0].id, format!("setup_failed:{workspace}"));
            assert_eq!(items[0].machine, world.peer);
            assert_eq!(items[0].terminal, Some(terminal));
            assert!(items[0].what.contains("fix login"), "{}", items[0].what);
        }
    }

    #[test]
    fn a_setup_that_runs_or_passes_raises_nothing() {
        let mut world = World::new();
        setup_exited(&mut world, Some(0));
        let running = TerminalId::random();
        let workspace = world.workspace(world.peer, Some(running));
        world.terminal(world.peer, running, workspace, None, false);
        assert!(world.of(Kind::SetupFailed).is_empty());
    }

    #[test]
    fn archiving_the_workspace_clears_setup_failed() {
        let mut world = World::new();
        let (workspace, terminal) = setup_exited(&mut world, Some(3));
        assert_eq!(world.of(Kind::SetupFailed).len(), 1);
        world.put_workspace(world.peer, workspace, Some(terminal), true);
        assert!(world.of(Kind::SetupFailed).is_empty());
    }

    #[test]
    fn closing_the_setup_terminal_clears_setup_failed() {
        let mut world = World::new();
        let (workspace, terminal) = setup_exited(&mut world, Some(3));
        assert_eq!(world.of(Kind::SetupFailed).len(), 1);
        world.terminal(world.peer, terminal, workspace, Some(Some(3)), true);
        assert!(world.of(Kind::SetupFailed).is_empty());
    }

    // --- disk low ---

    fn limit_disk(world: &mut World, machine: MachineId, min_free_disk: u64) {
        world.settings.limits.insert(
            machine,
            Limits {
                max_sessions: 4,
                max_load_per_core: 1.0,
                min_free_disk: Bytes(min_free_disk),
            },
        );
    }

    #[test]
    fn free_disk_under_the_limit_raises_disk_low() {
        let mut world = World::new();
        let peer = world.peer;
        limit_disk(&mut world, peer, 10 * GB);
        world.sample(world.peer, 8 * GB, None);
        let items = world.of(Kind::DiskLow);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].id, format!("disk_low:{}", world.peer));
        assert_eq!(
            items[0].what,
            "trilogy-mac: free disk 8.0 GB under limit 10.0 GB"
        );
    }

    #[test]
    fn free_disk_back_over_the_limit_clears_disk_low() {
        let mut world = World::new();
        let peer = world.peer;
        limit_disk(&mut world, peer, 10 * GB);
        world.sample(world.peer, 8 * GB, None);
        assert_eq!(world.of(Kind::DiskLow).len(), 1);
        world.sample(world.peer, 12 * GB, None);
        assert!(world.of(Kind::DiskLow).is_empty());
    }

    #[test]
    fn a_machine_over_its_session_or_load_limit_is_not_low_on_disk() {
        let mut world = World::new();
        let peer = world.peer;
        limit_disk(&mut world, peer, 10 * GB);
        let body = MachineSample {
            load_per_core: 3.0,
            free_memory: Bytes(8 * GB),
            free_data_volume: Bytes(100 * GB),
            sessions: 9,
            ..MachineSample::fixture()
        };
        let record = world.record(peer, false, body);
        world.put(AnyRecord::MachineSample(record));
        assert!(world.of(Kind::DiskLow).is_empty(), "{:?}", world.items());
    }

    #[test]
    fn a_machine_with_no_limits_is_never_low_on_disk() {
        let mut world = World::new();
        world.sample(world.peer, 1, None);
        assert!(world.of(Kind::DiskLow).is_empty());
    }

    mod cleanup_failed {
        use super::*;

        fn failing(world: &mut World, machine: MachineId, cleanup_failed: u32) {
            let body = MachineSample {
                cleanup_failed,
                ..MachineSample::fixture()
            };
            let record = world.record(machine, false, body);
            world.put(AnyRecord::MachineSample(record));
        }

        #[test]
        fn a_machine_whose_cleanups_keep_failing_raises_cleanup_failed() {
            let mut world = World::new();
            let peer = world.peer;
            failing(&mut world, peer, 3);
            let items = world.of(Kind::CleanupFailed);
            assert_eq!(items.len(), 1, "{items:?}");
            assert_eq!(items[0].id, format!("cleanup_failed:{peer}"));
            assert_eq!(items[0].machine, peer);
            assert_eq!(
                items[0].title.as_deref(),
                Some("Cleanup failed on trilogy-mac")
            );
            assert_eq!(
                items[0].detail.as_deref(),
                Some("Foundry could not delete 3 folders and keeps trying.")
            );
        }

        #[test]
        fn one_folder_is_named_in_the_singular() {
            let mut world = World::new();
            let peer = world.peer;
            failing(&mut world, peer, 1);
            assert_eq!(
                world.of(Kind::CleanupFailed)[0].detail.as_deref(),
                Some("Foundry could not delete 1 folder and keeps trying.")
            );
        }

        #[test]
        fn the_item_goes_when_a_newer_sample_counts_none() {
            let mut world = World::new();
            let peer = world.peer;
            failing(&mut world, peer, 2);
            assert_eq!(world.of(Kind::CleanupFailed).len(), 1);
            failing(&mut world, peer, 0);
            assert!(world.of(Kind::CleanupFailed).is_empty());
        }

        #[test]
        fn a_removed_sample_raises_nothing() {
            let mut world = World::new();
            let peer = world.peer;
            let body = MachineSample {
                cleanup_failed: 2,
                ..MachineSample::fixture()
            };
            let record = world.record(peer, true, body);
            world.put(AnyRecord::MachineSample(record));
            assert!(world.of(Kind::CleanupFailed).is_empty());
        }
    }

    // --- setting overwritten ---

    fn overwrite_project(world: &mut World) -> (SettingKey, Project) {
        let project = Project {
            id: ProjectId::random(),
            name: "foundry".into(),
            repo: "https://tom:hunter2@github.com/o/foundry.git".into(),
        };
        let key = SettingKey::Project(project.id);
        world.settings.overwritten.insert(
            key.clone(),
            Overwritten {
                kept: Some(SettingValue::Project(project.clone())),
                lost: None,
                lost_stamp: Stamp {
                    seq: 3,
                    by: world.peer,
                },
            },
        );
        (key, project)
    }

    #[test]
    fn an_overwritten_setting_raises_setting_overwritten_with_both_values_and_no_password() {
        let mut world = World::new();
        let (key, project) = overwrite_project(&mut world);
        let lost = Project {
            name: "foundry-old".into(),
            repo: "https://github.com/o/old.git".into(),
            ..project
        };
        world.settings.overwritten.get_mut(&key).unwrap().lost = Some(SettingValue::Project(lost));
        let items = world.of(Kind::SettingOverwritten);
        assert_eq!(items.len(), 1, "{items:?}");
        let item = &items[0];
        let Stamp { seq, by } = world.settings.overwritten[&key].lost_stamp;
        assert_eq!(item.id, format!("setting_overwritten:{key}@{seq}.{by}"));
        assert_eq!(item.machine, world.peer);
        assert!(item.what.contains("the project foundry"), "{}", item.what);
        assert!(
            item.what
                .contains("kept foundry (https://***@github.com/o/foundry.git)"),
            "{}",
            item.what
        );
        assert!(
            item.what
                .contains("replaced foundry-old (https://github.com/o/old.git)"),
            "{}",
            item.what
        );
        let text = serde_json::to_string(item).unwrap();
        assert!(!text.contains("hunter2"), "{text}");
    }

    #[test]
    fn an_overwritten_value_that_was_removed_or_is_limits_or_an_order_reads_plainly() {
        let mut world = World::new();
        let (me, peer) = (world.me, world.peer);
        let limits = Limits {
            max_sessions: 4,
            max_load_per_core: 1.5,
            min_free_disk: Bytes(10 * GB),
        };
        world.settings.overwritten.insert(
            SettingKey::Limits(peer),
            Overwritten {
                kept: Some(SettingValue::Limits(limits)),
                lost: None,
                lost_stamp: Stamp { seq: 2, by: me },
            },
        );
        world.settings.overwritten.insert(
            SettingKey::Priority,
            Overwritten {
                kept: Some(SettingValue::Priority(vec![me, peer])),
                lost: Some(SettingValue::Priority(vec![peer, me])),
                lost_stamp: Stamp { seq: 2, by: peer },
            },
        );
        let items = world.of(Kind::SettingOverwritten);
        let limits = items.iter().find(|i| i.id.contains("limits")).unwrap();
        assert!(
            limits.what.contains(
                "kept at most 4 sessions, load per core under 1.5, 10.0 GB free disk; \
                 replaced removed"
            ),
            "{}",
            limits.what
        );
        let order = items
            .iter()
            .find(|i| setting_of(i).ends_with("priority"))
            .unwrap();
        assert!(
            order
                .what
                .contains("kept this-mac, trilogy-mac; replaced trilogy-mac, this-mac"),
            "{}",
            order.what
        );
    }

    mod overwritten_allowed_machines {
        use foundry_proto::factory::ProjectFactory;

        use super::*;

        #[test]
        fn a_lost_list_is_read_by_the_machines_names() {
            let world = World::new();
            let fleet = Fleet {
                me: world.me,
                accounts: Vec::new(),
                records: Vec::new(),
                settings: world.settings.clone(),
                online: BTreeSet::new(),
            };
            let listed = |machines: BTreeSet<MachineId>| {
                value_text(
                    &fleet,
                    Some(&SettingValue::ProjectFactory(ProjectFactory {
                        on: true,
                        machines,
                        ..Default::default()
                    })),
                )
            };
            assert_eq!(listed(BTreeSet::new()), "on");
            let name = fleet.name(world.peer);
            assert_eq!(
                listed([world.peer].into()),
                format!("on, allowed machines {name}")
            );
            assert!(!name.contains(&world.peer.to_string()), "{name}");
        }

        #[test]
        fn two_values_that_differ_only_in_what_a_project_owns_or_follows_read_differently() {
            use foundry_proto::factory::{FactorySettings, Follows, Priority, ProjectDefaults};

            let world = World::new();
            let fleet = Fleet {
                me: world.me,
                accounts: Vec::new(),
                records: Vec::new(),
                settings: world.settings.clone(),
                online: BTreeSet::new(),
            };
            let own = |factory: ProjectFactory| {
                value_text(&fleet, Some(&SettingValue::ProjectFactory(factory)))
            };
            assert_eq!(
                own(ProjectFactory {
                    model: "sonnet".into(),
                    ..Default::default()
                }),
                "off, own model sonnet"
            );
            assert_eq!(
                own(ProjectFactory {
                    effort: "low".into(),
                    priority: Priority::High,
                    ..Default::default()
                }),
                "off, high priority, own effort low"
            );
            assert_eq!(
                own(ProjectFactory {
                    follows: Follows::ALL,
                    ..Default::default()
                }),
                "off, follows the default login, factory, priority"
            );
            assert_eq!(
                own(ProjectFactory {
                    follows: Follows {
                        priority: true,
                        ..Follows::default()
                    },
                    ..Default::default()
                }),
                "off, follows the default priority"
            );
            let fleets = |defaults: Option<ProjectDefaults>| {
                value_text(
                    &fleet,
                    Some(&SettingValue::Factory(FactorySettings {
                        project_defaults: defaults,
                        ..FactorySettings::default()
                    })),
                )
            };
            let without = fleets(None);
            for (defaults, said) in [
                (
                    ProjectDefaults {
                        login: "ops".into(),
                        on: true,
                        priority: Priority::Low,
                    },
                    "projects default to login ops, enabled, low priority",
                ),
                (
                    ProjectDefaults::default(),
                    "projects default to no login, disabled, normal priority",
                ),
            ] {
                assert_eq!(fleets(Some(defaults)), format!("{without}, {said}"));
            }
        }
    }

    #[test]
    fn an_overwritten_merge_queue_shows_what_was_kept_and_what_was_replaced() {
        use foundry_proto::factory::{MergeQueue, ProjectQueue};

        let mut world = World::new();
        let (me, peer) = (world.me, world.peer);
        let fleet = Fleet {
            me,
            accounts: Vec::new(),
            records: Vec::new(),
            settings: world.settings.clone(),
            online: BTreeSet::new(),
        };
        let queued = |merge_queue, release_manager| {
            value_text(
                &fleet,
                Some(&SettingValue::ProjectQueue(ProjectQueue {
                    merge_queue,
                    release_manager,
                })),
            )
        };
        assert_eq!(queued(MergeQueue::Off, true), "off, Release Manager on");
        assert_eq!(
            queued(MergeQueue::Press, true),
            "on press, Release Manager on"
        );
        assert_eq!(
            queued(MergeQueue::Auto, false),
            "automatic, Release Manager off"
        );

        let project = Project {
            id: ProjectId::random(),
            name: "foundry".into(),
            repo: "https://github.com/o/foundry.git".into(),
        };
        world.settings.projects.push(project.clone());
        let key = SettingKey::ProjectQueue(project.id);
        world.settings.overwritten.insert(
            key.clone(),
            Overwritten {
                kept: Some(SettingValue::ProjectQueue(ProjectQueue {
                    merge_queue: MergeQueue::Press,
                    release_manager: true,
                })),
                lost: Some(SettingValue::ProjectQueue(ProjectQueue {
                    merge_queue: MergeQueue::Auto,
                    release_manager: false,
                })),
                lost_stamp: Stamp { seq: 2, by: peer },
            },
        );
        let items = world.of(Kind::SettingOverwritten);
        assert_eq!(items.len(), 1, "{items:?}");
        assert!(
            setting_of(&items[0]).ends_with(&format!(":{key}")),
            "{items:?}"
        );
        let what = &items[0].what;
        assert!(
            what.contains(
                "edited the merge queue of the project foundry: kept on press, Release Manager \
                 on; replaced automatic, Release Manager off"
            ),
            "{what}"
        );

        world.settings.projects.clear();
        let what = &world.of(Kind::SettingOverwritten)[0].what;
        assert!(
            what.contains("edited the merge queue of a project: kept"),
            "{what}"
        );
    }

    #[test]
    fn an_overwritten_factory_setting_reads_plainly() {
        use foundry_proto::factory::{FactorySettings, ProjectFactory};

        let mut world = World::new();
        let (me, peer) = (world.me, world.peer);
        let project = Project {
            id: ProjectId::random(),
            name: "foundry".into(),
            repo: "https://github.com/o/foundry.git".into(),
        };
        world.settings.projects.push(project.clone());
        world.settings.overwritten.insert(
            SettingKey::Factory,
            Overwritten {
                kept: Some(SettingValue::Factory(FactorySettings {
                    paused: true,
                    ..FactorySettings::default()
                })),
                lost: Some(SettingValue::Factory(FactorySettings::default())),
                lost_stamp: Stamp { seq: 2, by: peer },
            },
        );
        world.settings.overwritten.insert(
            SettingKey::ProjectFactory(project.id),
            Overwritten {
                kept: Some(SettingValue::ProjectFactory(ProjectFactory {
                    on: true,
                    logins: vec!["rawphp".into(), "octocat".into()],
                    paused: false,
                    ..Default::default()
                })),
                lost: Some(SettingValue::ProjectFactory(ProjectFactory {
                    on: false,
                    logins: vec![],
                    paused: true,
                    ..Default::default()
                })),
                lost_stamp: Stamp { seq: 2, by: me },
            },
        );
        let gone = ProjectId::random();
        world.settings.overwritten.insert(
            SettingKey::ProjectFactory(gone),
            Overwritten {
                kept: None,
                lost: Some(SettingValue::ProjectFactory(ProjectFactory::default())),
                lost_stamp: Stamp { seq: 2, by: me },
            },
        );
        let items = world.of(Kind::SettingOverwritten);
        assert_eq!(items.len(), 3, "{items:?}");
        let fleet = items
            .iter()
            .find(|i| setting_of(i).ends_with(":factory"))
            .unwrap();
        assert!(
            fleet.what.contains(
                "edited the factory settings: kept claims paused, 3 runs, 2 gates, a pass \
                 every 30 s, feedback every 600 s, opus at high effort; replaced 3 runs, 2 \
                 gates, a pass every 30 s, feedback every 600 s, opus at high effort"
            ),
            "{}",
            fleet.what
        );
        let one = items
            .iter()
            .find(|i| setting_of(i).ends_with(&format!("factory:{}", project.id)))
            .unwrap();
        assert!(
            one.what.contains(
                "edited the factory of the project foundry: kept on as rawphp, octocat; replaced off, \
                 claims paused"
            ),
            "{}",
            one.what
        );
        let unknown = items
            .iter()
            .find(|i| setting_of(i).ends_with(&format!("factory:{gone}")))
            .unwrap();
        assert!(
            unknown
                .what
                .contains("edited the factory of a project: kept removed; replaced off"),
            "{}",
            unknown.what
        );
    }

    #[test]
    fn an_overwritten_host_setting_reads_plainly() {
        use foundry_proto::factory::{
            HostKind, HostOptions, HostSettings, ProjectHost, VimsOptions, VimsSettings,
        };

        let mut world = World::new();
        let (me, peer) = (world.me, world.peer);
        let project = Project {
            id: ProjectId::random(),
            name: "portal".into(),
            repo: "https://github.com/o/portal.git".into(),
        };
        world.settings.projects.push(project.clone());
        world.settings.overwritten.insert(
            SettingKey::ProjectHost(project.id),
            Overwritten {
                kept: Some(SettingValue::ProjectHost(ProjectHost {
                    on: true,
                    paused: false,
                    login: "tomkaczocha".into(),
                    options: HostOptions::Vims(VimsOptions {
                        template: "portal".into(),
                        gate_template: "portal-gate".into(),
                    }),
                })),
                lost: Some(SettingValue::ProjectHost(ProjectHost {
                    on: false,
                    paused: true,
                    login: String::new(),
                    options: HostOptions::Vims(VimsOptions::default()),
                })),
                lost_stamp: Stamp { seq: 2, by: me },
            },
        );
        let gone = ProjectId::random();
        world.settings.overwritten.insert(
            SettingKey::ProjectHost(gone),
            Overwritten {
                kept: None,
                lost: Some(SettingValue::ProjectHost(ProjectHost {
                    on: false,
                    paused: false,
                    login: String::new(),
                    options: HostOptions::Vims(VimsOptions::default()),
                })),
                lost_stamp: Stamp { seq: 2, by: me },
            },
        );
        world.settings.overwritten.insert(
            SettingKey::Host(HostKind::Vims),
            Overwritten {
                kept: Some(SettingValue::Host(HostSettings::Vims(VimsSettings {
                    login: "tomkaczocha".into(),
                    ..VimsSettings::default()
                }))),
                lost: Some(SettingValue::Host(HostSettings::Vims(VimsSettings {
                    login: String::new(),
                    vcpu_limit: 8,
                    relay: false,
                }))),
                lost_stamp: Stamp { seq: 2, by: peer },
            },
        );
        let items = world.of(Kind::SettingOverwritten);
        assert_eq!(items.len(), 3, "{items:?}");
        let unknown = items
            .iter()
            .find(|i| setting_of(i).ends_with(&format!("host:{gone}")))
            .unwrap();
        assert!(
            unknown
                .what
                .contains("edited the host of a project: kept removed; replaced vims off"),
            "{}",
            unknown.what
        );
        let fleet = items
            .iter()
            .find(|i| setting_of(i).ends_with(":host:vims"))
            .unwrap();
        assert!(
            fleet.what.contains(
                "edited the vims host settings: kept as tomkaczocha, 8 vCPU; replaced 8 vCPU"
            ),
            "{}",
            fleet.what
        );
        let one = items
            .iter()
            .find(|i| setting_of(i).ends_with(&format!("host:{}", project.id)))
            .unwrap();
        assert!(
            one.what.contains(
                "edited the host of the project portal: kept vims on as tomkaczocha, template \
                 portal, gate template portal-gate; replaced vims off, claims paused"
            ),
            "{}",
            one.what
        );
    }

    #[test]
    fn an_overwritten_schedule_is_labelled_by_its_name_and_shows_when_and_where() {
        use foundry_proto::ids::ScheduleId;
        use foundry_proto::settings::{Day, Hour, Minute, Schedule, When};

        let mut world = World::new();
        let (me, peer) = (world.me, world.peer);
        let schedule = |name: &str, when: When, paused: bool| Schedule {
            id: ScheduleId::random(),
            project: ProjectId::random(),
            base: None,
            name: name.into(),
            model: "opus".into(),
            prompt: "a prompt that must not be shown".into(),
            when,
            zone: "Australia/Brisbane".into(),
            paused,
            armed: EpochMs(1),
            fired: None,
            effort: None,
            limit_minutes: None,
            on_limit: None,
            limit_stamp: Stamp::NONE,
        };
        // Held: the label is the name of the schedule the copy holds.
        let held = schedule(
            "triage",
            When::Weekday {
                hour: Hour::new(9).unwrap(),
                minute: Minute::new(0).unwrap(),
            },
            false,
        );
        world.settings.schedules.insert(held.id, held.clone());
        world.settings.overwritten.insert(
            SettingKey::Schedule(held.id),
            Overwritten {
                // Named otherwise than the held copy: the label comes from the held copy first.
                kept: Some(SettingValue::Schedule(Schedule {
                    name: "kept name".into(),
                    ..held.clone()
                })),
                lost: Some(SettingValue::Schedule(Schedule {
                    name: "lost name".into(),
                    when: When::Week {
                        day: Day::Mon,
                        hour: Hour::new(9).unwrap(),
                        minute: Minute::new(5).unwrap(),
                    },
                    paused: true,
                    ..held.clone()
                })),
                lost_stamp: Stamp { seq: 2, by: me },
            },
        );
        // Removed here: the name comes from a value the item holds.
        let removed = schedule(
            "nightly",
            When::Day {
                hour: Hour::new(23).unwrap(),
                minute: Minute::new(30).unwrap(),
            },
            false,
        );
        world.settings.overwritten.insert(
            SettingKey::Schedule(removed.id),
            Overwritten {
                kept: None,
                lost: Some(SettingValue::Schedule(removed.clone())),
                lost_stamp: Stamp { seq: 2, by: peer },
            },
        );
        // Nothing to name it by.
        let unknown = ScheduleId::random();
        world.settings.overwritten.insert(
            SettingKey::Schedule(unknown),
            Overwritten {
                kept: None,
                lost: None,
                lost_stamp: Stamp { seq: 2, by: peer },
            },
        );
        let items = world.of(Kind::SettingOverwritten);
        assert_eq!(items.len(), 3, "{items:?}");
        let find = |id: ScheduleId| {
            items
                .iter()
                .find(|i| setting_of(i).ends_with(&format!("schedule:{id}")))
                .unwrap()
        };
        assert!(
            find(held.id).what.contains(
                "edited the schedule triage: kept kept name \u{b7} Weekdays at 09:00 \u{b7} \
                 Australia/Brisbane; replaced lost name \u{b7} Every Monday at 09:05 \u{b7} \
                 Australia/Brisbane \u{b7} paused"
            ),
            "{}",
            find(held.id).what
        );
        assert!(
            find(removed.id).what.contains(
                "edited the schedule nightly: kept removed; replaced nightly \u{b7} Every day \
                 at 23:30 \u{b7} Australia/Brisbane"
            ),
            "{}",
            find(removed.id).what
        );
        assert!(
            find(unknown)
                .what
                .contains("edited a schedule: kept removed; replaced removed"),
            "{}",
            find(unknown).what
        );
        for item in &items {
            assert!(!item.what.contains("must not be shown"), "{}", item.what);
        }
    }

    #[test]
    fn an_overwritten_skill_is_labelled_by_its_name_and_shows_size_and_the_start_of_its_digest() {
        use foundry_proto::ids::SkillId;
        use foundry_proto::settings::Skill;

        let mut world = World::new();
        let (me, peer) = (world.me, world.peer);
        let skill = |name: &str, digest: &str, size: u64| Skill {
            id: SkillId::random(),
            name: name.into(),
            description: "a description that must not be shown".into(),
            digest: digest.repeat(64),
            size,
            files: 3,
        };
        let held = skill("weekly-deps", "a", 4096);
        world.settings.skills.insert(held.id, held.clone());
        world.settings.overwritten.insert(
            SettingKey::Skill(held.id),
            Overwritten {
                kept: Some(SettingValue::Skill(Skill {
                    name: "kept-name".into(),
                    ..held.clone()
                })),
                lost: Some(SettingValue::Skill(Skill {
                    name: "lost-name".into(),
                    digest: "b".repeat(64),
                    size: 10,
                    ..held.clone()
                })),
                lost_stamp: Stamp { seq: 2, by: me },
            },
        );
        let removed = skill("nightly", "c", 7);
        world.settings.overwritten.insert(
            SettingKey::Skill(removed.id),
            Overwritten {
                kept: None,
                lost: Some(SettingValue::Skill(removed.clone())),
                lost_stamp: Stamp { seq: 2, by: peer },
            },
        );
        let unknown = SkillId::random();
        world.settings.overwritten.insert(
            SettingKey::Skill(unknown),
            Overwritten {
                kept: None,
                lost: None,
                lost_stamp: Stamp { seq: 2, by: peer },
            },
        );
        let items = world.of(Kind::SettingOverwritten);
        assert_eq!(items.len(), 3, "{items:?}");
        let find = |id: SkillId| {
            items
                .iter()
                .find(|i| setting_of(i).ends_with(&format!("skill:{id}")))
                .unwrap()
        };
        assert!(
            find(held.id).what.contains(
                "edited the skill weekly-deps: kept kept-name \u{b7} 4096 \u{b7} aaaaaaaa; \
                 replaced lost-name \u{b7} 10 \u{b7} bbbbbbbb"
            ),
            "{}",
            find(held.id).what
        );
        assert!(
            find(removed.id).what.contains(
                "edited the skill nightly: kept removed; replaced nightly \u{b7} 7 \u{b7} cccccccc"
            ),
            "{}",
            find(removed.id).what
        );
        assert!(
            find(unknown)
                .what
                .contains("edited a skill: kept removed; replaced removed"),
            "{}",
            find(unknown).what
        );
        for item in &items {
            assert!(!item.what.contains("must not be shown"), "{}", item.what);
            assert!(!item.what.contains("aaaaaaaaa"), "{}", item.what);
        }
    }

    #[test]
    fn a_skill_digest_with_a_multibyte_character_across_byte_eight_prints_its_first_eight_characters()
     {
        use foundry_proto::ids::SkillId;
        use foundry_proto::settings::Skill;

        let world = World::new();
        let fleet = Fleet {
            me: world.me,
            accounts: Vec::new(),
            records: Vec::new(),
            settings: world.settings.clone(),
            online: BTreeSet::new(),
        };
        let skill = Skill {
            id: SkillId::random(),
            name: "odd".into(),
            description: "d".into(),
            digest: format!("abcdefg\u{e9}{}", "z".repeat(10)),
            size: 5,
            files: 1,
        };
        let text = value_text(&fleet, Some(&SettingValue::Skill(skill)));
        assert_eq!(text, "odd \u{b7} 5 \u{b7} abcdefg\u{e9}");
    }

    mod limit_left_blank {
        use super::*;
        use foundry_proto::settings::Limits;
        use foundry_proto::units::Bytes;

        fn text(limits: Limits) -> String {
            let world = World::new();
            let fleet = Fleet {
                me: world.me,
                accounts: Vec::new(),
                records: Vec::new(),
                settings: world.settings.clone(),
                online: BTreeSet::new(),
            };
            value_text(&fleet, Some(&SettingValue::Limits(limits)))
        }

        #[test]
        fn a_limit_at_its_no_limit_value_reads_as_no_limit_in_its_place() {
            assert_eq!(
                text(Limits {
                    max_sessions: 0,
                    max_load_per_core: Limits::NO_MAX_LOAD_PER_CORE,
                    min_free_disk: Limits::NO_MIN_FREE_DISK,
                }),
                "at most 0 sessions, no load limit, no disk limit"
            );
            assert_eq!(
                text(Limits {
                    max_sessions: Limits::NO_MAX_SESSIONS,
                    max_load_per_core: 2.0,
                    min_free_disk: Limits::NO_MIN_FREE_DISK,
                }),
                "no session limit, load per core under 2, no disk limit"
            );
            assert_eq!(
                text(Limits {
                    max_sessions: Limits::NO_MAX_SESSIONS,
                    max_load_per_core: Limits::NO_MAX_LOAD_PER_CORE,
                    min_free_disk: Bytes(5_000_000_000),
                }),
                "no session limit, no load limit, 5.0 GB free disk"
            );
        }

        #[test]
        fn limits_that_are_all_set_read_as_before() {
            assert_eq!(
                text(Limits {
                    max_sessions: 4,
                    max_load_per_core: 1.5,
                    min_free_disk: Bytes(10_000_000_000),
                }),
                "at most 4 sessions, load per core under 1.5, 10.0 GB free disk"
            );
        }
    }

    mod kind_names {
        use super::*;

        #[test]
        fn a_kind_is_named_as_serde_names_it() {
            for (kind, name) in [
                (Kind::ClaudeLoggedOut, "claude_logged_out"),
                (Kind::RunNeedsInfo, "run_needs_info"),
            ] {
                assert_eq!(kind.to_string(), name);
                assert_eq!(serde_json::to_value(kind).unwrap(), name);
            }
        }
    }

    mod claude_logged_out {
        use std::os::unix::fs::PermissionsExt as _;

        use foundry_proto::factory::{AccountKind, AccountStatus, Plan, Provider};
        use foundry_proto::ids::AccountId;

        use super::*;
        use crate::sessions::claude::Login;

        const NOT_LOGGED_IN: &str = "Claude Code's default login on this machine, the one `claude auth login` makes for the user foundryd runs as, is not logged in";
        const UNCHECKED: &str = "Claude Code's default login on this machine, the one `claude auth login` makes for the user foundryd runs as, could not be checked; see the daemon log";

        fn fleet(world: &World) -> Fleet {
            Fleet {
                me: world.me,
                accounts: Vec::new(),
                records: Vec::new(),
                settings: world.settings.clone(),
                online: BTreeSet::from([world.me]),
            }
        }

        async fn items_after(world: &World, answering: &str) -> Vec<Item> {
            login_after(answering).await.items(&fleet(world))
        }

        #[test]
        fn the_kind_is_named_claude_logged_out_in_ids_and_on_the_wire() {
            let world = World::new();
            let item = fleet(&world).item(
                Kind::ClaudeLoggedOut,
                world.me,
                world.me,
                "what".into(),
                "todo".into(),
            );

            assert_eq!(Kind::ClaudeLoggedOut.to_string(), "claude_logged_out");
            assert_eq!(item.id, format!("claude_logged_out:{}", world.me));
            assert_eq!(
                serde_json::to_value(&item).unwrap()["kind"],
                "claude_logged_out"
            );
        }

        #[tokio::test]
        async fn a_logged_out_machine_lists_one_item_about_itself_naming_its_default_login() {
            let world = World::new();

            let items = items_after(&world, "printf '{\"loggedIn\": false}'; exit 1").await;

            assert_eq!(items.len(), 1, "{items:?}");
            let item = &items[0];
            assert_eq!(item.kind, Kind::ClaudeLoggedOut);
            assert_eq!(item.id, format!("claude_logged_out:{}", world.me));
            assert_eq!(item.machine, world.me);
            assert_eq!(item.what, NOT_LOGGED_IN);
            assert!(
                item.todo.contains(
                    "Run `claude auth login` on this machine as the user foundryd runs as"
                ),
                "{}",
                item.todo
            );
            assert!(!item.retryable);
            assert_eq!(item.terminal, None);
        }

        #[tokio::test]
        async fn an_answer_that_cannot_be_read_lists_the_default_login_could_not_be_checked() {
            let world = World::new();

            let items = items_after(&world, "printf 'not json'").await;

            assert_eq!(items.len(), 1, "{items:?}");
            assert_eq!(items[0].kind, Kind::ClaudeLoggedOut);
            assert_eq!(items[0].what, UNCHECKED);
            assert!(!items[0].retryable);
            let logged_out = items_after(&world, "printf '{\"loggedIn\": false}'").await;
            assert_ne!(items[0].todo, logged_out[0].todo);
        }

        #[tokio::test]
        async fn neither_item_says_sessions_cannot_start_while_a_start_still_refuses_with_it() {
            let world = World::new();

            for answering in [
                "printf '{\"loggedIn\": false}'; exit 1",
                "printf 'not json'",
            ] {
                let items = items_after(&world, answering).await;
                assert_eq!(items.len(), 1, "{items:?}");
                assert!(
                    !items[0].what.contains("sessions cannot start"),
                    "{}",
                    items[0].what
                );
                assert!(items[0].what.contains("default login"), "{}", items[0].what);
            }
            for out in [
                crate::claude_auth::LoggedOut::NotLoggedIn,
                crate::claude_auth::LoggedOut::Unchecked,
            ] {
                assert!(
                    out.said().starts_with("sessions cannot start: "),
                    "{}",
                    out.said()
                );
            }
        }

        #[tokio::test]
        async fn a_logged_in_machine_lists_none() {
            let items = items_after(&World::new(), "printf '{\"loggedIn\": true}'").await;
            assert_eq!(items, Vec::new());
        }

        fn account(me: MachineId, email: &str) -> AccountRecord {
            AccountRecord {
                kind: AccountKind::Subscription,
                id: AccountId::random(),
                owner: me,
                provider: Provider::Claude,
                identity: IdentityKey::new("org", email),
                email: email.into(),
                plan: Plan::default(),
                directory: format!("/accounts/{email}"),
                default_login: false,
                status: AccountStatus::Ready,
                at_limit: None,
                removed: false,
            }
        }

        const OUT: &str = "printf '{\"loggedIn\": false}'; exit 1";
        const UNREAD: &str = "printf 'not json'";

        async fn login_after(answering: &str) -> Login {
            let dir = tempfile::tempdir().unwrap();
            let script = dir.path().join("claude");
            std::fs::write(&script, format!("#!/bin/sh\n{answering}\n")).unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            let login = Login::new(vec![script.to_string_lossy().into_owned()], None);
            let _ = login.check().await;
            login
        }

        async fn listed_with(
            answering: &str,
            change: impl FnOnce(MachineId, &mut Fleet, AccountRecord),
        ) -> bool {
            let world = World::new();
            let mut fleet = fleet(&world);
            change(world.me, &mut fleet, account(world.me, "me@example.com"));
            !login_after(answering).await.items(&fleet).is_empty()
        }

        #[tokio::test]
        async fn a_machine_whose_starts_run_on_another_signed_in_account_lists_none() {
            for answering in [OUT, UNREAD] {
                for status in [AccountStatus::Ready, AccountStatus::AtLimit] {
                    let listed = listed_with(answering, |_, fleet, account| {
                        fleet.accounts = vec![AccountRecord { status, ..account }];
                    });
                    assert!(!listed.await, "{answering} {status:?}");
                }
            }
        }

        #[tokio::test]
        async fn the_item_says_the_machine_has_no_account_only_when_none_but_the_default_is_listed()
        {
            type Change = fn(&mut Fleet, AccountRecord);
            let signed_out = |account| AccountRecord {
                status: AccountStatus::SignedOut,
                ..account
            };
            let world = World::new();
            let cases: [(&str, &str, Change, Option<bool>); 9] = [
                ("none", OUT, |_, _| {}, Some(true)),
                ("none, unchecked", UNREAD, |_, _| {}, None),
                (
                    "the default login",
                    OUT,
                    |fleet, account| {
                        let default_login = true;
                        fleet.accounts = vec![AccountRecord {
                            default_login,
                            ..account
                        }];
                    },
                    Some(true),
                ),
                (
                    "another account",
                    OUT,
                    |fleet, account| fleet.accounts = vec![account],
                    None,
                ),
                (
                    "a disabled account",
                    OUT,
                    |fleet, account| {
                        let held = fleet.settings.accounts.providers.entry(Provider::Claude);
                        held.or_default().disabled.insert(account.identity.clone());
                        fleet.accounts = vec![account];
                    },
                    None,
                ),
                (
                    "the default login, disabled",
                    OUT,
                    |fleet, account| {
                        let held = fleet.settings.accounts.providers.entry(Provider::Claude);
                        held.or_default().disabled.insert(account.identity.clone());
                        let default_login = true;
                        fleet.accounts = vec![AccountRecord {
                            default_login,
                            ..account
                        }];
                    },
                    None,
                ),
                (
                    "a removed account",
                    OUT,
                    |fleet, account| {
                        let held = fleet.settings.accounts.providers.entry(Provider::Claude);
                        held.or_default().removed.insert(account.identity.clone());
                        fleet.accounts = vec![account];
                    },
                    Some(true),
                ),
                (
                    "another machine's",
                    OUT,
                    |fleet, account| {
                        let owner = MachineId::random();
                        fleet.accounts = vec![AccountRecord { owner, ..account }];
                    },
                    Some(true),
                ),
                (
                    "a Codex account",
                    OUT,
                    |fleet, account| {
                        let provider = Provider::Codex;
                        fleet.accounts = vec![AccountRecord {
                            provider,
                            ..account
                        }];
                    },
                    Some(true),
                ),
            ];
            for (name, answering, change, expected) in cases {
                let mut fleet = fleet(&world);
                change(&mut fleet, signed_out(account(world.me, "me@example.com")));
                let items = login_after(answering).await.items(&fleet);
                let item = serde_json::to_value(&items[0]).unwrap();
                let says = item.get("no_account").and_then(serde_json::Value::as_bool);
                assert_eq!(says, expected, "{name}");
            }
        }

        #[tokio::test]
        async fn an_account_a_start_would_not_run_on_leaves_the_item() {
            type Change = fn(MachineId, &mut Fleet, AccountRecord);
            let cases: [(&str, Change); 8] = [
                ("failed", |_, fleet, account| {
                    let status = AccountStatus::Failed;
                    fleet.accounts = vec![AccountRecord { status, ..account }];
                }),
                (
                    "in a status this build does not know",
                    |_, fleet, account| {
                        let status = AccountStatus::Unknown;
                        fleet.accounts = vec![AccountRecord { status, ..account }];
                    },
                ),
                ("signed out", |_, fleet, account| {
                    let status = AccountStatus::SignedOut;
                    fleet.accounts = vec![AccountRecord { status, ..account }];
                }),
                ("removed", |_, fleet, account| {
                    let removed = true;
                    fleet.accounts = vec![AccountRecord { removed, ..account }];
                }),
                ("another machine's", |_, fleet, account| {
                    let owner = MachineId::random();
                    fleet.accounts = vec![AccountRecord { owner, ..account }];
                }),
                ("another provider's", |_, fleet, account| {
                    let provider = Provider::Codex;
                    fleet.accounts = vec![AccountRecord {
                        provider,
                        ..account
                    }];
                }),
                ("disabled", |_, fleet, account| {
                    let held = fleet.settings.accounts.providers.entry(Provider::Claude);
                    held.or_default().disabled.insert(account.identity.clone());
                    fleet.accounts = vec![account];
                }),
                ("behind a signed-out first choice", |me, fleet, second| {
                    let first = AccountRecord {
                        status: AccountStatus::SignedOut,
                        default_login: true,
                        ..self::account(me, "first@example.com")
                    };
                    let held = fleet.settings.accounts.providers.entry(Provider::Claude);
                    held.or_default().order = vec![first.identity.clone(), second.identity.clone()];
                    fleet.accounts = vec![first, second];
                }),
            ];
            for (name, change) in cases {
                assert!(listed_with(OUT, change).await, "{name}");
            }
        }

        #[tokio::test]
        async fn the_default_login_itself_does_not_hide_that_it_could_not_be_checked() {
            assert!(
                listed_with(UNREAD, |_, fleet, account| {
                    let default_login = true;
                    fleet.accounts = vec![AccountRecord {
                        default_login,
                        ..account
                    }];
                })
                .await
            );
        }

        #[tokio::test]
        async fn an_unordered_api_key_hides_a_logged_out_default_and_not_an_unchecked_one() {
            for (answering, stays) in [(OUT, false), (UNREAD, true)] {
                let listed = listed_with(answering, |_, fleet, account| {
                    let kind = AccountKind::ApiKey;
                    fleet.accounts = vec![AccountRecord { kind, ..account }];
                });
                assert_eq!(listed.await, stays, "{answering}");
            }
        }

        #[tokio::test]
        async fn the_list_drops_the_item_once_an_account_is_written_to_the_store() {
            let served = Served::new(|_, _| {}).await;
            let source: Arc<dyn Source> = Arc::new(login_after(OUT).await);
            let coordinator = Arc::new(Coordinator::new(
                served.me,
                served.store.clone(),
                served.peers.clone(),
            ));
            let attention = Attention::new(
                served.me,
                served.store.clone(),
                served.peers.clone(),
                coordinator,
            )
            .with_source(source.clone());
            let kinds = async || {
                let items = attention.items().await.unwrap();
                items.iter().map(|item| item.kind).collect::<Vec<_>>()
            };
            assert!(kinds().await.contains(&Kind::ClaudeLoggedOut));

            served
                .store
                .lock()
                .unwrap()
                .write_own_factory(
                    served.me,
                    FactoryBody::Account(account(served.me, "me@example.com")),
                )
                .unwrap();

            assert!(!kinds().await.contains(&Kind::ClaudeLoggedOut));

            let mut held = lock(&attention.held);
            let revision = held.snap.as_ref().unwrap().revision;
            let joined = BTreeSet::from([served.me, MachineId::random()]);
            let hit = attention.cached(&mut held, revision, &joined).unwrap();
            assert_eq!(hit.fleet.online, joined);
            assert_eq!(source.items(&hit.fleet), Vec::new());
        }

        #[test]
        fn nothing_is_listed_before_the_first_check() {
            let login = Login::new(vec!["false".into()], None);
            assert_eq!(login.items(&fleet(&World::new())), Vec::new());
        }
    }

    mod lesson_setting {
        use foundry_proto::ids::{LessonId, SessionId};
        use foundry_proto::settings::Lesson;

        use super::*;

        const SECRET: &str = "- never quote this lesson text";

        fn lesson(n: u8, skill: &str) -> Lesson {
            Lesson {
                id: LessonId([n; 16]),
                skill: skill.into(),
                text: SECRET.into(),
                session: SessionId::random(),
                project: None,
                at: 1,
                exported: false,
            }
        }

        fn fleet_of(world: &World) -> Fleet {
            Fleet {
                me: world.me,
                accounts: Vec::new(),
                records: Vec::new(),
                settings: world.settings.clone(),
                online: BTreeSet::new(),
            }
        }

        #[test]
        fn an_overwritten_lesson_is_labelled_by_its_skill_and_never_quotes_the_lesson() {
            let mut world = World::new();
            let (me, peer) = (world.me, world.peer);
            let held = lesson(1, "weekly-deps");
            world.settings.lessons.insert(held.id, held.clone());
            world.settings.overwritten.insert(
                SettingKey::Lesson(held.id),
                Overwritten {
                    kept: Some(SettingValue::Lesson(lesson(1, "kept-skill"))),
                    lost: Some(SettingValue::Lesson(lesson(1, "lost-skill"))),
                    lost_stamp: Stamp { seq: 2, by: me },
                },
            );
            let removed = lesson(2, "nightly");
            world.settings.overwritten.insert(
                SettingKey::Lesson(removed.id),
                Overwritten {
                    kept: None,
                    lost: Some(SettingValue::Lesson(removed.clone())),
                    lost_stamp: Stamp { seq: 2, by: peer },
                },
            );
            let unknown = LessonId([3; 16]);
            world.settings.overwritten.insert(
                SettingKey::Lesson(unknown),
                Overwritten {
                    kept: None,
                    lost: None,
                    lost_stamp: Stamp { seq: 2, by: peer },
                },
            );
            let items = world.of(Kind::SettingOverwritten);
            assert_eq!(items.len(), 3, "{items:?}");
            let find = |id: LessonId| {
                items
                    .iter()
                    .find(|i| setting_of(i).ends_with(&format!("lesson:{id}")))
                    .unwrap()
            };
            assert!(
                find(held.id).what.contains(
                    "edited a lesson for weekly-deps: kept a lesson for kept-skill; \
                     replaced a lesson for lost-skill"
                ),
                "{}",
                find(held.id).what
            );
            assert!(
                find(removed.id).what.contains(
                    "edited a lesson for nightly: kept removed; replaced a lesson for nightly"
                ),
                "{}",
                find(removed.id).what
            );
            assert!(
                find(unknown)
                    .what
                    .contains("edited a skill lesson: kept removed; replaced removed"),
                "{}",
                find(unknown).what
            );
            for item in &items {
                assert!(!item.what.contains(SECRET), "{}", item.what);
                assert!(!item.what.contains("never quote"), "{}", item.what);
            }
        }

        #[test]
        fn an_overwritten_lesson_not_held_is_labelled_by_the_skill_of_its_kept_value() {
            let mut world = World::new();
            let id = LessonId([4; 16]);
            world.settings.overwritten.insert(
                SettingKey::Lesson(id),
                Overwritten {
                    kept: Some(SettingValue::Lesson(lesson(4, "kept-skill"))),
                    lost: Some(SettingValue::Lesson(lesson(4, "lost-skill"))),
                    lost_stamp: Stamp {
                        seq: 2,
                        by: world.peer,
                    },
                },
            );
            let items = world.of(Kind::SettingOverwritten);
            assert_eq!(items.len(), 1, "{items:?}");
            assert!(
                items[0].what.contains("edited a lesson for kept-skill:"),
                "{}",
                items[0].what
            );
        }

        #[test]
        fn a_lesson_value_reads_as_a_lesson_for_its_skill_and_never_as_its_text() {
            let world = World::new();
            let fleet = fleet_of(&world);
            let text = value_text(
                &fleet,
                Some(&SettingValue::Lesson(lesson(1, "weekly-deps"))),
            );
            assert_eq!(text, "a lesson for weekly-deps");
            let exported = Lesson {
                exported: true,
                ..lesson(1, "weekly-deps")
            };
            assert_eq!(
                value_text(&fleet, Some(&SettingValue::Lesson(exported))),
                "a lesson for weekly-deps"
            );
        }
    }

    mod account_setting {
        use foundry_proto::factory::{IdentityKey, Provider};
        use foundry_proto::settings::SessionDefaults;

        use super::*;

        fn who(n: u8) -> IdentityKey {
            IdentityKey::new("acme", &format!("dev{n}@acme.dev"))
        }

        fn overwritten(world: &mut World, key: SettingKey, kept: SettingValue, lost: SettingValue) {
            let by = world.peer;
            world.settings.overwritten.insert(
                key,
                Overwritten {
                    kept: Some(kept),
                    lost: Some(lost),
                    lost_stamp: Stamp { seq: 2, by },
                },
            );
        }

        #[test]
        fn each_overwritten_account_setting_is_named_with_both_of_its_values() {
            let mut world = World::new();
            let claude = Provider::Claude;
            overwritten(
                &mut world,
                SettingKey::AccountOrder(claude),
                SettingValue::AccountOrder(vec![who(2), who(1)]),
                SettingValue::AccountOrder(Vec::new()),
            );
            overwritten(
                &mut world,
                SettingKey::AccountDisabled(claude),
                SettingValue::AccountDisabled([who(1)].into()),
                SettingValue::AccountDisabled([who(1), who(2)].into()),
            );
            overwritten(
                &mut world,
                SettingKey::AccountRemoved(claude),
                SettingValue::AccountRemoved([who(3)].into()),
                SettingValue::AccountRemoved(BTreeSet::new()),
            );
            overwritten(
                &mut world,
                SettingKey::AccountDefaults,
                SettingValue::AccountDefaults(SessionDefaults {
                    provider: claude.as_str().into(),
                    model: "sonnet".into(),
                    effort: "max".into(),
                }),
                SettingValue::AccountDefaults(SessionDefaults {
                    provider: claude.as_str().into(),
                    model: "opus".into(),
                    effort: "high".into(),
                }),
            );
            let items = world.of(Kind::SettingOverwritten);
            assert_eq!(items.len(), 4, "{items:?}");
            let find = |key: &str| {
                items
                    .iter()
                    .find(|item| setting_of(item).ends_with(key))
                    .unwrap_or_else(|| panic!("{key} in {items:?}"))
                    .what
                    .clone()
            };
            for (key, text) in [
                (
                    "account_order:claude",
                    "edited the claude account order: kept acme/dev2@acme.dev, \
                     acme/dev1@acme.dev; replaced none",
                ),
                (
                    "account_disabled:claude",
                    "edited the disabled claude accounts: kept acme/dev1@acme.dev; replaced \
                     acme/dev1@acme.dev, acme/dev2@acme.dev",
                ),
                (
                    "account_removed:claude",
                    "edited the removed claude accounts: kept acme/dev3@acme.dev; replaced none",
                ),
                (
                    "account_defaults",
                    "edited the session defaults: kept claude sonnet at max effort; replaced \
                     claude opus at high effort",
                ),
            ] {
                let what = find(key);
                assert!(what.contains(text), "{what}");
            }
        }
    }

    mod council_list {
        use foundry_proto::settings::{CouncilLens, CouncilSeat, CouncilSettings, LensSeat};

        #[test]
        fn seats_that_share_a_lens_are_numbered() {
            let of = |lenses: &[CouncilLens]| {
                super::super::council_line(&CouncilSettings::of(
                    lenses
                        .iter()
                        .map(|lens| LensSeat {
                            lens: *lens,
                            seat: CouncilSeat {
                                model: Some("opus".into()),
                                effort: Some("high".into()),
                                ..CouncilSeat::default()
                            },
                        })
                        .collect(),
                ))
            };
            assert_eq!(
                of(&[
                    CouncilLens::ShippingRisk,
                    CouncilLens::Intent,
                    CouncilLens::ShippingRisk
                ]),
                "shipping risk 1: opus at high \u{b7} intent: opus at high \u{b7} \
                 shipping risk 2: opus at high"
            );
        }
    }

    mod council {
        use super::*;
        use foundry_proto::settings::CouncilSeat;

        #[test]
        fn an_overwritten_council_setting_is_named_with_both_of_its_values() {
            let mut world = World::new();
            let by = world.peer;
            let seat = |model: Option<&str>, effort: Option<&str>| CouncilSeat {
                agent: None,
                codex: None,
                model: model.map(str::to_owned),
                effort: effort.map(str::to_owned),
            };
            world.settings.overwritten.insert(
                SettingKey::Council,
                Overwritten {
                    kept: Some(SettingValue::Council(
                        CouncilSettings::default()
                            .with(
                                foundry_proto::settings::CouncilLens::Correctness,
                                seat(Some("opus"), Some("high")),
                            )
                            .with(
                                foundry_proto::settings::CouncilLens::ShippingRisk,
                                seat(None, None),
                            )
                            .with(
                                foundry_proto::settings::CouncilLens::Intent,
                                seat(None, Some("low")),
                            ),
                    )),
                    lost: Some(SettingValue::Council(
                        CouncilSettings::default()
                            .with(
                                foundry_proto::settings::CouncilLens::Correctness,
                                seat(None, None),
                            )
                            .with(
                                foundry_proto::settings::CouncilLens::ShippingRisk,
                                seat(Some("sonnet"), None),
                            )
                            .with(
                                foundry_proto::settings::CouncilLens::Intent,
                                seat(None, None),
                            ),
                    )),
                    lost_stamp: Stamp { seq: 2, by },
                },
            );
            let items = world.of(Kind::SettingOverwritten);
            assert_eq!(items.len(), 1, "{items:?}");
            assert!(setting_of(&items[0]).ends_with("council"), "{items:?}");
            let what = &items[0].what;
            assert!(
                what.contains(
                    "edited the council setting: kept correctness: opus at high \u{b7} \
                     shipping risk: Factory's model at Factory's effort \u{b7} intent: \
                     Factory's model at low; replaced correctness: Factory's model at \
                     Factory's effort \u{b7} shipping risk: sonnet at Factory's effort \u{b7} \
                     intent: Factory's model at Factory's effort"
                ),
                "{what}"
            );
        }

        mod multi_provider_seats {
            use super::*;
            use foundry_proto::factory::{AgentModel, Provider};
            use foundry_proto::settings::SeatAgent;

            fn on(provider: Provider, model: &str, effort: Option<&str>) -> CouncilSeat {
                CouncilSeat {
                    agent: Some(SeatAgent {
                        provider,
                        model: model.to_owned(),
                        effort: effort.map(str::to_owned),
                    }),
                    codex: None,
                    model: Some("opus".to_owned()),
                    effort: Some("max".to_owned()),
                }
            }

            #[test]
            fn a_seat_is_named_by_the_agent_it_runs_on_with_its_stored_claude_model_beside_it() {
                let codex = CouncilSeat {
                    agent: None,
                    codex: Some(AgentModel {
                        model: "gpt-5.6-codex".to_owned(),
                        effort: "xhigh".to_owned(),
                    }),
                    model: Some("opus".to_owned()),
                    effort: Some("max".to_owned()),
                };
                assert_eq!(
                    council_line(
                        &CouncilSettings::default()
                            .with(
                                foundry_proto::settings::CouncilLens::Correctness,
                                on(Provider::Grok, "grok-4.5", Some("high"))
                            )
                            .with(
                                foundry_proto::settings::CouncilLens::ShippingRisk,
                                on(Provider::Antigravity, "gemini-3.6-pro", None)
                            )
                            .with(foundry_proto::settings::CouncilLens::Intent, codex)
                    ),
                    "correctness: Grok grok-4.5 at high (Claude: opus at max) \u{b7} shipping \
                     risk: Antigravity gemini-3.6-pro (Claude: opus at max) \u{b7} intent: Codex \
                     gpt-5.6-codex at xhigh (Claude: opus at max)"
                );
            }

            #[test]
            fn a_seat_with_part_of_a_claude_choice_names_factorys_for_the_rest_and_none_adds_nothing()
             {
                let holding = |model: Option<&str>, effort: Option<&str>| CouncilSeat {
                    model: model.map(str::to_owned),
                    effort: effort.map(str::to_owned),
                    ..on(Provider::Grok, "grok-4.5", Some("high"))
                };
                assert_eq!(
                    council_line(
                        &CouncilSettings::default()
                            .with(
                                foundry_proto::settings::CouncilLens::Correctness,
                                holding(Some("opus"), None)
                            )
                            .with(
                                foundry_proto::settings::CouncilLens::ShippingRisk,
                                holding(None, Some("max"))
                            )
                            .with(
                                foundry_proto::settings::CouncilLens::Intent,
                                holding(None, None)
                            )
                    ),
                    "correctness: Grok grok-4.5 at high (Claude: opus at Factory's effort) \u{b7} \
                     shipping risk: Grok grok-4.5 at high (Claude: Factory's model at max) \u{b7} \
                     intent: Grok grok-4.5 at high"
                );
            }

            #[test]
            fn two_values_that_differ_only_in_a_stored_claude_model_read_differently() {
                let line = |model: &str| {
                    council_line(&CouncilSettings::default().with(
                        foundry_proto::settings::CouncilLens::Intent,
                        CouncilSeat {
                            model: Some(model.to_owned()),
                            ..on(Provider::Grok, "grok-4.5", Some("high"))
                        },
                    ))
                };
                assert_ne!(line("opus"), line("sonnet"));
            }

            #[test]
            fn two_values_that_differ_only_in_a_seats_agent_read_differently() {
                let line = |provider| {
                    council_line(&CouncilSettings::default().with(
                        foundry_proto::settings::CouncilLens::Intent,
                        on(provider, "shared-model", Some("high")),
                    ))
                };
                assert_ne!(line(Provider::Grok), line(Provider::Antigravity));
            }
        }
    }

    mod release_manager {
        use super::*;

        fn asks_in(name: &str) -> Vec<String> {
            asks_on(name, "")
        }

        fn asks_on(name: &str, branch: &str) -> Vec<String> {
            let mut world = World::new();
            let session = world.session(world.me, SessionState::WaitingForYou);
            let body = Workspace {
                id: session.workspace,
                project: ProjectId::random(),
                name: name.to_owned(),
                branch: branch.to_owned(),
                base: "main".into(),
                setup: None,
            };
            let record = world.record(world.me, false, body);
            world.put(AnyRecord::Workspace(record));
            world
                .of(Kind::SessionWaiting)
                .into_iter()
                .map(|item| item.what)
                .collect()
        }

        #[test]
        fn a_waiting_session_reads_as_release_manager() {
            let name = crate::factory::runs::progress::release_manager_name();
            assert_eq!(
                asks_in(&name),
                ["A session in Release Manager on this-mac is waiting for you"]
            );
        }

        #[test]
        fn a_person_s_workspace_of_that_name_keeps_it() {
            let name = crate::factory::runs::progress::release_manager_name();
            assert_eq!(
                asks_on(&name, "release-manager"),
                [format!(
                    "A session in {name} on this-mac is waiting for you"
                )]
            );
        }

        #[test]
        fn another_workspace_keeps_its_own_name() {
            for name in ["fac/12-1", "release-manager"] {
                assert_eq!(
                    asks_in(name),
                    [format!(
                        "A session in {name} on this-mac is waiting for you"
                    )]
                );
            }
        }
    }

    mod director {
        use super::*;
        use foundry_proto::settings::{
            AnswersPerIssue, DirectorSettings, NeedsInfoMode, StuckRetryMode,
        };

        #[test]
        fn an_overwritten_director_setting_is_named_with_both_of_its_values() {
            let mut world = World::new();
            let by = world.peer;
            let item = |kept: SettingValue, lost: SettingValue| Overwritten {
                kept: Some(kept),
                lost: Some(lost),
                lost_stamp: Stamp { seq: 2, by },
            };
            world.settings.overwritten.insert(
                SettingKey::Director,
                item(
                    SettingValue::Director(DirectorSettings::new(
                        NeedsInfoMode::Off,
                        StuckRetryMode::Off,
                        AnswersPerIssue::default(),
                        true,
                        foundry_proto::settings::DisputedFindingMode::Off,
                    )),
                    SettingValue::Director(DirectorSettings::new(
                        NeedsInfoMode::Draft,
                        StuckRetryMode::Send,
                        AnswersPerIssue::new(3).unwrap(),
                        false,
                        foundry_proto::settings::DisputedFindingMode::Off,
                    )),
                ),
            );
            let items = world.of(Kind::SettingOverwritten);
            assert_eq!(items.len(), 1, "{items:?}");
            assert!(setting_of(&items[0]).ends_with("director"), "{items:?}");
            let what = &items[0].what;
            assert!(
                what.contains(
                    "edited the Director setting: kept paused \u{b7} needs info: off \u{b7} \
                     retry: off \u{b7} 1 answer per issue; replaced needs info: draft \u{b7} \
                     retry: send \u{b7} 3 answers per issue"
                ),
                "{what}"
            );
        }

        mod sending {
            use super::*;

            struct Desk {
                acts: Mutex<Vec<(RunId, Act, MachineId, String)>>,
                refusal: Option<&'static str>,
            }

            impl Desking for Desk {
                fn act(
                    &self,
                    run: &RunId,
                    act: Act,
                    machine: MachineId,
                    name: &str,
                ) -> Result<(), Refusal> {
                    self.acts
                        .lock()
                        .unwrap()
                        .push((run.clone(), act, machine, name.to_owned()));
                    match self.refusal {
                        Some(reason) => Err(Refusal::Conflict(reason.to_owned())),
                        None => Ok(()),
                    }
                }
            }

            fn desk(refusal: Option<&'static str>) -> Arc<Desk> {
                Arc::new(Desk {
                    acts: Mutex::new(Vec::new()),
                    refusal,
                })
            }

            type Call = (String, Option<String>, Vec<u8>);

            struct Bodies {
                status: u16,
                calls: Arc<Mutex<Vec<Call>>>,
            }

            impl Dialer for Bodies {
                fn dial(&self, _: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
                    let (near, far) = Conn::pair();
                    let (status, calls) = (self.status, self.calls.clone());
                    tokio::spawn(async move {
                        let Conn { send, mut recv } = far;
                        let Some(text) = recv.recv().await else {
                            return;
                        };
                        if let Ok(PeerMessage::Call { call, .. }) = serde_json::from_str(&text) {
                            calls.lock().unwrap().push((
                                call.path,
                                call.content_type,
                                call.body.bytes(),
                            ));
                        }
                        let answer = serde_json::json!({
                            "type": "answer",
                            "status": status,
                            "body": "",
                            "version": 0,
                        });
                        let _ = send.send(answer.to_string()).await;
                    });
                    Box::pin(async { Ok(near) })
                }
            }

            fn named(machines: &[(MachineId, &str)]) -> Vec<Machine> {
                machines
                    .iter()
                    .map(|(id, name)| Machine {
                        id: *id,
                        name: (*name).into(),
                        address: "100.64.0.9".into(),
                        key: Hex::default(),
                    })
                    .collect()
            }

            fn path(id: &str, act: &str) -> String {
                format!("/api/attention/{id}/{act}")
            }

            fn acts() -> [(&'static str, Act); 2] {
                [("send", Act::Send), ("leave", Act::Leave)]
            }

            async fn at_desk(
                desk: Option<Arc<Desk>>,
                kind: HeldUpKind,
                peer: MachineId,
            ) -> (Served, String) {
                served_desking(
                    None,
                    desk.map(|desk| desk as Arc<dyn Desking>),
                    Arc::new(NoDial),
                    held_up(12, kind, "no"),
                    move |me, settings| {
                        settings.machines = named(&[(me, "forge-mac"), (peer, "trilogy-mac")]);
                        settings.priority = vec![me, peer];
                    },
                )
                .await
            }

            fn carried(machine: &str) -> String {
                serde_json::json!({ "machine": machine }).to_string()
            }

            fn marked() -> String {
                format!(
                    "{}: 1\r\nContent-Type: application/json\r\n",
                    crate::sync::call::CARRIED
                )
            }

            #[tokio::test]
            async fn a_dismissed_runs_draft_can_still_be_sent_or_left() {
                for (act, does) in acts() {
                    let desk = desk(None);
                    let peer = MachineId::random();
                    let (served, id) =
                        at_desk(Some(desk.clone()), HeldUpKind::NeedsInfo, peer).await;
                    let (status, body) = served.call("POST", &path(&id, "dismiss")).await;
                    assert_eq!(status, 204, "{act}: {body}");
                    assert_eq!(served.dismissed(), BTreeSet::from([id.clone()]));
                    let (status, body) = served.call("POST", &path(&id, act)).await;
                    assert_eq!(status, 204, "{act}: {body}");
                    let done: Vec<Act> = desk
                        .acts
                        .lock()
                        .unwrap()
                        .iter()
                        .map(|a| a.1.clone())
                        .collect();
                    assert_eq!(done, [does]);
                }
            }

            mod director_held {
                use super::*;
                use foundry_proto::factory::{HeldDraft, HeldDraftKind, HeldRetry};

                fn held_retry() -> HeldUp {
                    HeldUp {
                        draft: Some(HeldDraft {
                            kind: HeldDraftKind::StuckRetry,
                            state: "held".into(),
                            reason: Some("Waits for `test` to pass on `main`.".into()),
                            retry: Some(HeldRetry {
                                reason: "`test` is failing on `main` too, at `0123456`.".into(),
                                checks: vec!["test".into()],
                                commit: Some("0123456".into()),
                            }),
                            ..HeldDraft::default()
                        }),
                        ..held_up(12, HeldUpKind::Stuck, "no")
                    }
                }

                #[tokio::test]
                async fn a_send_or_leave_on_a_held_retry_reaches_the_desk_as_on_a_drafted_one() {
                    for (route, act) in acts() {
                        let desk = desk(None);
                        let peer = MachineId::random();
                        let (served, id) = served_desking(
                            None,
                            Some(desk.clone() as Arc<dyn Desking>),
                            Arc::new(NoDial),
                            held_retry(),
                            move |me, settings| {
                                settings.machines =
                                    named(&[(me, "forge-mac"), (peer, "trilogy-mac")]);
                                settings.priority = vec![me, peer];
                            },
                        )
                        .await;
                        let (status, body) = served.call("POST", &path(&id, route)).await;
                        assert_eq!(status, 204, "{route}: {body}");
                        assert_eq!(
                            *desk.acts.lock().unwrap(),
                            [(run(12), act, served.me, "forge-mac".to_owned())],
                            "{route}"
                        );
                    }
                }
            }

            #[tokio::test]
            async fn a_send_or_leave_made_on_the_coordinator_records_this_machine_by_name_and_answers_204()
             {
                for kind in [HeldUpKind::NeedsInfo, HeldUpKind::Stuck] {
                    for (route, act) in acts() {
                        let desk = desk(None);
                        let (served, id) =
                            at_desk(Some(desk.clone()), kind, MachineId::random()).await;
                        let (status, body) = served.call("POST", &path(&id, route)).await;
                        assert_eq!(status, 204, "{route}: {body}");
                        assert_eq!(
                            *desk.acts.lock().unwrap(),
                            [(run(12), act, served.me, "forge-mac".to_owned())],
                            "{route}"
                        );
                    }
                }
            }

            #[tokio::test]
            async fn a_carried_send_or_leave_records_the_machine_its_body_names_by_name() {
                for (route, act) in acts() {
                    let peer = MachineId::random();
                    let desk = desk(None);
                    let (served, id) =
                        at_desk(Some(desk.clone()), HeldUpKind::NeedsInfo, peer).await;
                    let (status, body) = served
                        .request(
                            "POST",
                            &path(&id, route),
                            &marked(),
                            &carried(&peer.to_string()),
                        )
                        .await;
                    assert_eq!(status, 204, "{route}: {body}");
                    assert_eq!(
                        *desk.acts.lock().unwrap(),
                        [(run(12), act, peer, "trilogy-mac".to_owned())],
                        "{route}"
                    );
                }
            }

            #[tokio::test]
            async fn a_carried_call_without_a_readable_machine_is_400_and_changes_nothing() {
                let unreadable = [
                    String::new(),
                    "{}".to_owned(),
                    "not json".to_owned(),
                    carried("forge-mac"),
                    r#"{"machine":7}"#.to_owned(),
                ];
                for (route, _) in acts() {
                    for body in &unreadable {
                        let desk = desk(None);
                        let (served, id) = at_desk(
                            Some(desk.clone()),
                            HeldUpKind::NeedsInfo,
                            MachineId::random(),
                        )
                        .await;
                        let (status, answer) = served
                            .request("POST", &path(&id, route), &marked(), body)
                            .await;
                        assert_eq!(status, 400, "{route} {body:?}: {answer}");
                        assert!(answer.contains("machine"), "{route} {body:?}: {answer}");
                        assert!(desk.acts.lock().unwrap().is_empty(), "{route} {body:?}");
                    }
                }
            }

            #[tokio::test]
            async fn a_send_or_leave_for_an_acting_peer_is_carried_with_this_machine_in_its_body() {
                for (route, _) in acts() {
                    for status in [204, 409] {
                        let peer = MachineId::random();
                        let desk = desk(None);
                        let calls = Arc::new(Mutex::new(Vec::new()));
                        let (served, id) = served_desking(
                            None,
                            Some(desk.clone()),
                            Arc::new(Bodies {
                                status,
                                calls: calls.clone(),
                            }),
                            held_up(12, HeldUpKind::NeedsInfo, "no"),
                            acting_peer(peer),
                        )
                        .await;
                        let numbered = Outcome::Numbered {
                            stamp: Stamp { seq: 2, by: peer },
                        };
                        served.answering(peer, numbered).await;
                        let (got, body) = served.call("POST", &path(&id, route)).await;
                        assert_eq!(got, status, "{route}: {body}");
                        let calls = calls.lock().unwrap();
                        assert_eq!(calls.len(), 1, "{route}");
                        let (carried_path, content_type, sent) = &calls[0];
                        assert_eq!(*carried_path, path(&id, route));
                        assert_eq!(content_type.as_deref(), Some("application/json"));
                        let sent: serde_json::Value = serde_json::from_slice(sent).unwrap();
                        assert_eq!(sent, serde_json::json!({ "machine": served.me }), "{route}");
                        assert!(desk.acts.lock().unwrap().is_empty(), "{route}");
                    }
                }
            }

            #[tokio::test]
            async fn a_send_or_leave_is_acted_here_or_carried_to_the_acting_peer() {
                for (_, act) in acts() {
                    let (served, id) =
                        at_desk(Some(desk(None)), HeldUpKind::NeedsInfo, MachineId::random()).await;
                    let acted = served
                        .attention
                        .act(&id, act.clone(), false, served.me)
                        .await;
                    assert!(matches!(acted, Ok(Acted::Done)), "{acted:?}");

                    let peer = MachineId::random();
                    let desk = desk(None);
                    let (served, id) = served_desking(
                        None,
                        Some(desk.clone()),
                        Arc::new(NoDial),
                        held_up(12, HeldUpKind::NeedsInfo, "no"),
                        acting_peer(peer),
                    )
                    .await;
                    let numbered = Outcome::Numbered {
                        stamp: Stamp { seq: 2, by: peer },
                    };
                    served.answering(peer, numbered).await;
                    let acted = served.attention.act(&id, act, false, served.me).await;
                    assert!(
                        matches!(acted, Ok(Acted::Carry(acting)) if acting == peer),
                        "{acted:?}"
                    );
                    assert!(desk.acts.lock().unwrap().is_empty());
                }
            }

            #[tokio::test]
            async fn a_carried_send_on_a_machine_that_no_longer_acts_is_503_and_not_carried_on() {
                let peer = MachineId::random();
                let desk = desk(None);
                let (served, id) = served_desking(
                    None,
                    Some(desk.clone()),
                    Arc::new(NoDial),
                    held_up(12, HeldUpKind::NeedsInfo, "no"),
                    acting_peer(peer),
                )
                .await;
                served.hear(peer).await;
                for (route, _) in acts() {
                    let (status, body) = served
                        .request(
                            "POST",
                            &path(&id, route),
                            &marked(),
                            &carried(&peer.to_string()),
                        )
                        .await;
                    assert_eq!(status, 503, "{route}: {body}");
                }
                assert!(desk.acts.lock().unwrap().is_empty());
            }

            #[tokio::test]
            async fn a_refused_send_or_leave_answers_409_with_the_desks_reason() {
                for (route, _) in acts() {
                    let desk = desk(Some("The draft was left, so it is not sent."));
                    let (served, id) =
                        at_desk(Some(desk.clone()), HeldUpKind::Stuck, MachineId::random()).await;
                    let (status, body) = served.call("POST", &path(&id, route)).await;
                    assert_eq!(status, 409, "{route}: {body}");
                    assert!(
                        body.contains("The draft was left, so it is not sent."),
                        "{route}: {body}"
                    );
                }
            }

            #[tokio::test]
            async fn only_a_stopped_runs_standing_item_can_be_sent_or_left() {
                let desk = desk(None);
                let (served, _) =
                    at_desk(Some(desk.clone()), HeldUpKind::Stuck, MachineId::random()).await;
                let other = served
                    .attention
                    .items()
                    .await
                    .unwrap()
                    .into_iter()
                    .find(|item| item.kind == Kind::GatewayUnhealthy)
                    .unwrap()
                    .id;
                for (route, _) in acts() {
                    for id in [format!("run_needs_info:{}", run(12)), "nonsense".to_owned()] {
                        let (status, body) = served.call("POST", &path(&id, route)).await;
                        assert_eq!(status, 404, "{route} {id}: {body}");
                    }
                    let (status, body) = served.call("POST", &path(&other, route)).await;
                    assert_eq!(status, 409, "{route}: {body}");
                }
                assert!(desk.acts.lock().unwrap().is_empty());
            }

            struct Mislabelled;

            impl Source for Mislabelled {
                fn items(&self, fleet: &Fleet) -> Vec<Item> {
                    vec![Item {
                        id: format!("run_stuck:{}", run(12)),
                        ..fleet.item(
                            Kind::GatewayUnhealthy,
                            fleet.me,
                            fleet.me,
                            "mislabelled".into(),
                            "nothing".into(),
                        )
                    }]
                }
            }

            #[tokio::test]
            async fn an_item_whose_id_names_a_stopped_run_but_whose_kind_does_not_is_refused() {
                let data = tempfile::tempdir().unwrap();
                let me = MachineId::random();
                let store = Arc::new(Mutex::new(
                    Store::open(data.path().join("foundry.db")).unwrap(),
                ));
                let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
                let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
                let desk = desk(None);
                let attention = Attention::new(me, store, peers, coordinator)
                    .with_source(Arc::new(Mislabelled))
                    .with_desk(desk.clone());
                let id = format!("run_stuck:{}", run(12));
                for (route, act) in acts() {
                    let refused = attention.act(&id, act, false, me).await;
                    assert!(
                        matches!(&refused, Err(Refusal::Conflict(reason)) if reason.starts_with("only a")),
                        "{route}: {refused:?}"
                    );
                }
                assert!(desk.acts.lock().unwrap().is_empty());
            }

            #[tokio::test]
            async fn without_a_desk_a_send_or_leave_is_503() {
                let (served, id) = at_desk(None, HeldUpKind::NeedsInfo, MachineId::random()).await;
                for (route, _) in acts() {
                    let (status, body) = served.call("POST", &path(&id, route)).await;
                    assert_eq!(status, 503, "{route}: {body}");
                }
            }

            mod stuck_retry_send {
                use super::*;

                #[tokio::test]
                async fn sending_a_retry_draft_for_a_run_the_factory_does_not_mark_retryable_is_409_and_never_reaches_the_desk()
                 {
                    for held in [
                        not_retryable(12, HeldUpKind::Stuck),
                        HeldUp {
                            approved_at: None,
                            ..held_up(12, HeldUpKind::Stuck, "no")
                        },
                    ] {
                        let desk = desk(None);
                        let (served, id) = served_desking(
                            None,
                            Some(desk.clone() as Arc<dyn Desking>),
                            Arc::new(NoDial),
                            held,
                            |_, _| {},
                        )
                        .await;
                        let (status, body) = served.call("POST", &path(&id, "send")).await;
                        assert_eq!(status, 409, "{body}");
                        assert!(body.contains("does not mark the run"), "{body}");
                        assert!(body.contains("nothing was changed"), "{body}");
                        assert!(desk.acts.lock().unwrap().is_empty());
                    }
                }

                #[tokio::test]
                async fn leaving_a_retry_draft_for_a_run_the_factory_does_not_mark_retryable_still_reaches_the_desk()
                 {
                    let desk = desk(None);
                    let (served, id) = served_desking(
                        None,
                        Some(desk.clone() as Arc<dyn Desking>),
                        Arc::new(NoDial),
                        not_retryable(12, HeldUpKind::Stuck),
                        |_, _| {},
                    )
                    .await;
                    let (status, body) = served.call("POST", &path(&id, "leave")).await;
                    assert_eq!(status, 204, "{body}");
                    assert_eq!(desk.acts.lock().unwrap().len(), 1);
                }
            }

            mod edited {
                use super::*;

                fn typed(text: &str) -> String {
                    serde_json::json!({ "text": text }).to_string()
                }

                fn json() -> String {
                    "Content-Type: application/json\r\n".to_owned()
                }

                #[tokio::test]
                async fn a_send_with_text_records_the_trimmed_text_as_an_edited_send() {
                    let desk = desk(None);
                    let (served, id) = at_desk(
                        Some(desk.clone()),
                        HeldUpKind::NeedsInfo,
                        MachineId::random(),
                    )
                    .await;
                    let (status, body) = served
                        .request(
                            "POST",
                            &path(&id, "send"),
                            &json(),
                            &typed("  Use the staging bucket.\n"),
                        )
                        .await;
                    assert_eq!(status, 204, "{body}");
                    assert_eq!(
                        *desk.acts.lock().unwrap(),
                        [(
                            run(12),
                            Act::Edited("Use the staging bucket.".to_owned()),
                            served.me,
                            "forge-mac".to_owned()
                        )]
                    );
                }

                #[tokio::test]
                async fn a_send_without_text_still_sends_the_draft() {
                    for body in [
                        String::new(),
                        "{}".to_owned(),
                        r#"{"text":null}"#.to_owned(),
                    ] {
                        let desk = desk(None);
                        let (served, id) = at_desk(
                            Some(desk.clone()),
                            HeldUpKind::NeedsInfo,
                            MachineId::random(),
                        )
                        .await;
                        let (status, answer) = served
                            .request("POST", &path(&id, "send"), &json(), &body)
                            .await;
                        assert_eq!(status, 204, "{body:?}: {answer}");
                        assert_eq!(
                            *desk.acts.lock().unwrap(),
                            [(run(12), Act::Send, served.me, "forge-mac".to_owned())],
                            "{body:?}"
                        );
                    }
                }

                #[tokio::test]
                async fn a_text_that_is_empty_after_trimming_or_longer_than_the_limit_is_422_naming_text()
                 {
                    let long = "a".repeat(crate::factory::director::ANSWER_LIMIT + 1);
                    for text in ["", "   \n\t ", long.as_str()] {
                        let desk = desk(None);
                        let (served, id) = at_desk(
                            Some(desk.clone()),
                            HeldUpKind::NeedsInfo,
                            MachineId::random(),
                        )
                        .await;
                        let (status, body) = served
                            .request("POST", &path(&id, "send"), &json(), &typed(text))
                            .await;
                        assert_eq!(status, 422, "{body}");
                        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
                        assert_eq!(body["field"], "text", "{body}");
                        assert!(body["error"].as_str().unwrap().contains("text"), "{body}");
                        assert!(desk.acts.lock().unwrap().is_empty());
                    }
                }

                #[tokio::test]
                async fn a_text_of_exactly_the_limit_after_trimming_is_sent() {
                    let text =
                        format!("  {}  ", "é".repeat(crate::factory::director::ANSWER_LIMIT));
                    let desk = desk(None);
                    let (served, id) = at_desk(
                        Some(desk.clone()),
                        HeldUpKind::NeedsInfo,
                        MachineId::random(),
                    )
                    .await;
                    let (status, body) = served
                        .request("POST", &path(&id, "send"), &json(), &typed(&text))
                        .await;
                    assert_eq!(status, 204, "{body}");
                    assert_eq!(desk.acts.lock().unwrap().len(), 1);
                }

                #[tokio::test]
                async fn a_send_with_text_for_a_retry_draft_is_422_saying_a_retry_has_no_text_to_edit()
                 {
                    let desk = desk(None);
                    let (served, id) =
                        at_desk(Some(desk.clone()), HeldUpKind::Stuck, MachineId::random()).await;
                    let (status, body) = served
                        .request("POST", &path(&id, "send"), &json(), &typed("Retry it now."))
                        .await;
                    assert_eq!(status, 422, "{body}");
                    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
                    assert_eq!(body["field"], "text", "{body}");
                    assert!(
                        body["error"]
                            .as_str()
                            .unwrap()
                            .contains("a retry has no text to edit"),
                        "{body}"
                    );
                    assert!(desk.acts.lock().unwrap().is_empty());
                }

                #[tokio::test]
                async fn an_unreadable_send_body_is_400_and_sends_nothing() {
                    let desk = desk(None);
                    let (served, id) = at_desk(
                        Some(desk.clone()),
                        HeldUpKind::NeedsInfo,
                        MachineId::random(),
                    )
                    .await;
                    let (status, body) = served
                        .request("POST", &path(&id, "send"), &json(), "not json")
                        .await;
                    assert_eq!(status, 400, "{body}");
                    assert!(desk.acts.lock().unwrap().is_empty());
                }

                #[tokio::test]
                async fn a_carried_edited_send_records_the_text_its_body_carries() {
                    let peer = MachineId::random();
                    let desk = desk(None);
                    let (served, id) =
                        at_desk(Some(desk.clone()), HeldUpKind::NeedsInfo, peer).await;
                    let body = serde_json::json!({ "machine": peer, "text": "Use staging." });
                    let (status, answer) = served
                        .request("POST", &path(&id, "send"), &marked(), &body.to_string())
                        .await;
                    assert_eq!(status, 204, "{answer}");
                    assert_eq!(
                        *desk.acts.lock().unwrap(),
                        [(
                            run(12),
                            Act::Edited("Use staging.".to_owned()),
                            peer,
                            "trilogy-mac".to_owned()
                        )]
                    );
                }

                #[tokio::test]
                async fn an_edited_send_for_an_acting_peer_is_carried_with_its_text() {
                    let peer = MachineId::random();
                    let desk = desk(None);
                    let calls = Arc::new(Mutex::new(Vec::new()));
                    let (served, id) = served_desking(
                        None,
                        Some(desk.clone()),
                        Arc::new(Bodies {
                            status: 204,
                            calls: calls.clone(),
                        }),
                        held_up(12, HeldUpKind::NeedsInfo, "no"),
                        acting_peer(peer),
                    )
                    .await;
                    let numbered = Outcome::Numbered {
                        stamp: Stamp { seq: 2, by: peer },
                    };
                    served.answering(peer, numbered).await;
                    let (status, body) = served
                        .request(
                            "POST",
                            &path(&id, "send"),
                            &json(),
                            &typed(" Use staging. "),
                        )
                        .await;
                    assert_eq!(status, 204, "{body}");
                    let calls = calls.lock().unwrap();
                    assert_eq!(calls.len(), 1);
                    let (carried_path, _, sent) = &calls[0];
                    assert_eq!(*carried_path, path(&id, "send"));
                    let sent: serde_json::Value = serde_json::from_slice(sent).unwrap();
                    assert_eq!(
                        sent,
                        serde_json::json!({ "machine": served.me, "text": "Use staging." })
                    );
                    assert!(desk.acts.lock().unwrap().is_empty());
                }

                async fn carrying_to(
                    peer: MachineId,
                    speaks: u16,
                ) -> (Served, String, Arc<Desk>, Arc<Mutex<Vec<Call>>>) {
                    let desk = desk(None);
                    let calls = Arc::new(Mutex::new(Vec::new()));
                    let (served, id) = served_desking(
                        None,
                        Some(desk.clone()),
                        Arc::new(Bodies {
                            status: 204,
                            calls: calls.clone(),
                        }),
                        held_up(12, HeldUpKind::NeedsInfo, "no"),
                        acting_peer(peer),
                    )
                    .await;
                    let numbered = Outcome::Numbered {
                        stamp: Stamp { seq: 2, by: peer },
                    };
                    served.answering_at(peer, numbered, speaks).await;
                    (served, id, desk, calls)
                }

                #[tokio::test]
                async fn an_edited_send_for_an_acting_peer_on_an_older_foundry_is_503_and_carries_nothing()
                 {
                    use foundry_proto::messages::EDITED_SEND_SINCE;
                    let peer = MachineId::random();
                    let (served, id, desk, calls) = carrying_to(peer, EDITED_SEND_SINCE - 1).await;
                    let (status, body) = served
                        .request("POST", &path(&id, "send"), &json(), &typed("Use staging."))
                        .await;
                    assert_eq!(status, 503, "{body}");
                    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
                    let error = body["error"].as_str().unwrap();
                    assert!(error.contains("trilogy-mac"), "{error}");
                    assert!(error.contains("older Foundry"), "{error}");
                    assert!(error.contains("nothing was sent"), "{error}");
                    assert!(calls.lock().unwrap().is_empty());
                    assert!(desk.acts.lock().unwrap().is_empty());
                }

                #[tokio::test]
                async fn a_plain_send_for_an_acting_peer_on_an_older_foundry_is_still_carried() {
                    use foundry_proto::messages::EDITED_SEND_SINCE;
                    let peer = MachineId::random();
                    let (served, id, _, calls) = carrying_to(peer, EDITED_SEND_SINCE - 1).await;
                    let (status, body) = served
                        .request("POST", &path(&id, "send"), &json(), "")
                        .await;
                    assert_eq!(status, 204, "{body}");
                    assert_eq!(calls.lock().unwrap().len(), 1);
                }

                #[tokio::test]
                async fn a_carried_text_that_is_empty_after_trimming_or_longer_than_the_limit_is_422_naming_text()
                 {
                    let long = "a".repeat(crate::factory::director::ANSWER_LIMIT + 1);
                    for text in ["", "  \n ", long.as_str()] {
                        let peer = MachineId::random();
                        let desk = desk(None);
                        let (served, id) =
                            at_desk(Some(desk.clone()), HeldUpKind::NeedsInfo, peer).await;
                        let body = serde_json::json!({ "machine": peer, "text": text });
                        let (status, answer) = served
                            .request("POST", &path(&id, "send"), &marked(), &body.to_string())
                            .await;
                        assert_eq!(status, 422, "{answer}");
                        let answer: serde_json::Value = serde_json::from_str(&answer).unwrap();
                        assert_eq!(answer["field"], "text", "{answer}");
                        assert!(desk.acts.lock().unwrap().is_empty());
                    }
                }
            }
        }
    }

    #[test]
    fn every_stored_schedule_item_is_shown_even_when_its_two_values_read_the_same() {
        use foundry_proto::ids::ScheduleId;
        use foundry_proto::settings::{Hour, Minute, Schedule, When};

        let mut world = World::new();
        let me = world.me;
        let schedule = Schedule {
            id: ScheduleId::random(),
            project: ProjectId::random(),
            base: None,
            name: "triage".into(),
            model: "opus".into(),
            prompt: "a prompt".into(),
            when: When::Weekday {
                hour: Hour::new(9).unwrap(),
                minute: Minute::new(0).unwrap(),
            },
            zone: "Australia/Brisbane".into(),
            paused: false,
            armed: EpochMs(0),
            fired: None,
            effort: None,
            limit_minutes: None,
            on_limit: None,
            limit_stamp: Stamp::NONE,
        };
        world
            .settings
            .schedules
            .insert(schedule.id, schedule.clone());
        let item = |kept: Option<Schedule>, lost: Option<Schedule>| Overwritten {
            kept: kept.map(SettingValue::Schedule),
            lost: lost.map(SettingValue::Schedule),
            lost_stamp: Stamp { seq: 2, by: me },
        };
        let shown = |world: &World| {
            let items = world.of(Kind::SettingOverwritten);
            assert_eq!(items.len(), 1, "{items:?}");
            items[0].what.clone()
        };
        // Equal, or differing only in `fired` and `armed`: shown, labelled by the name.
        for lost in [
            schedule.clone(),
            Schedule {
                fired: Some(EpochMs(500)),
                armed: EpochMs(700),
                ..schedule.clone()
            },
        ] {
            world.settings.overwritten.insert(
                SettingKey::Schedule(schedule.id),
                item(Some(schedule.clone()), Some(lost)),
            );
            assert!(shown(&world).contains("the schedule triage"));
        }
        // A pause differs: shown, with the text pinned.
        let paused = Schedule {
            paused: true,
            ..schedule.clone()
        };
        world.settings.overwritten.insert(
            SettingKey::Schedule(schedule.id),
            item(Some(schedule.clone()), Some(paused.clone())),
        );
        assert!(
            shown(&world).contains(
                "edited the schedule triage: kept triage \u{b7} Weekdays at 09:00 \u{b7} \
                 Australia/Brisbane; replaced triage \u{b7} Weekdays at 09:00 \u{b7} Australia/Brisbane \u{b7} paused"
            ),
            "{}",
            shown(&world)
        );
        // A removal is shown, on either side.
        world.settings.overwritten.insert(
            SettingKey::Schedule(schedule.id),
            item(None, Some(schedule.clone())),
        );
        assert_eq!(world.of(Kind::SettingOverwritten).len(), 1);
        world.settings.overwritten.insert(
            SettingKey::Schedule(schedule.id),
            item(Some(schedule.clone()), None),
        );
        assert_eq!(world.of(Kind::SettingOverwritten).len(), 1);
    }

    #[test]
    fn a_schedule_in_words_reads_each_shape() {
        use foundry_proto::settings::{Day, Hour, Minute, When};
        for (when, words) in [
            (
                When::Day {
                    hour: Hour::new(9).unwrap(),
                    minute: Minute::new(0).unwrap(),
                },
                "Every day at 09:00",
            ),
            (
                When::Weekday {
                    hour: Hour::new(0).unwrap(),
                    minute: Minute::new(5).unwrap(),
                },
                "Weekdays at 00:05",
            ),
            (
                When::Week {
                    day: Day::Mon,
                    hour: Hour::new(9).unwrap(),
                    minute: Minute::new(0).unwrap(),
                },
                "Every Monday at 09:00",
            ),
            (
                When::Week {
                    day: Day::Sun,
                    hour: Hour::new(23).unwrap(),
                    minute: Minute::new(59).unwrap(),
                },
                "Every Sunday at 23:59",
            ),
        ] {
            assert_eq!(when_in_words(&when), words);
        }
        for (day, name) in [
            (Day::Tue, "Tuesday"),
            (Day::Wed, "Wednesday"),
            (Day::Thu, "Thursday"),
            (Day::Fri, "Friday"),
            (Day::Sat, "Saturday"),
        ] {
            let when = When::Week {
                day,
                hour: Hour::new(1).unwrap(),
                minute: Minute::new(2).unwrap(),
            };
            assert_eq!(when_in_words(&when), format!("Every {name} at 01:02"));
        }
    }

    #[test]
    fn a_dismissed_setting_clears_setting_overwritten() {
        let mut world = World::new();
        let (key, _) = overwrite_project(&mut world);
        assert_eq!(world.of(Kind::SettingOverwritten).len(), 1);
        world.settings.overwritten.remove(&key);
        assert!(world.of(Kind::SettingOverwritten).is_empty());
    }

    // --- update refused ---

    #[test]
    fn a_refused_tag_raises_update_refused_for_every_machine() {
        let mut world = World::new();
        world.sample(world.me, 100 * GB, Some("v0.2.0"));
        world.sample(world.peer, 100 * GB, Some("v0.3.0"));
        let items = world.of(Kind::UpdateRefused);
        assert_eq!(items.len(), 2, "{items:?}");
        let peer = items.iter().find(|i| i.machine == world.peer).unwrap();
        assert_eq!(peer.id, format!("update_refused:{}", world.peer));
        assert!(peer.what.contains("v0.3.0"), "{}", peer.what);
    }

    #[test]
    fn a_sample_without_a_refused_tag_clears_update_refused() {
        let mut world = World::new();
        world.sample(world.peer, 100 * GB, Some("v0.2.0"));
        assert_eq!(world.of(Kind::UpdateRefused).len(), 1);
        world.sample(world.peer, 100 * GB, None);
        assert!(world.of(Kind::UpdateRefused).is_empty());
    }

    // --- factory items ---

    const MINUTE: Duration = Duration::from_secs(60);

    /// A fake clock, a freshness on it and a quiet that reads both.
    fn fake_quiet() -> (Arc<FakeClock>, Arc<Freshness>, Quiet) {
        let clock = Arc::new(FakeClock::new());
        let dyn_clock: Arc<dyn Clock> = clock.clone();
        let freshness = Arc::new(Freshness::new(dyn_clock.clone()));
        let quiet = Quiet::new(dyn_clock, freshness.clone());
        (clock, freshness, quiet)
    }

    fn run(issue: u64) -> RunId {
        RunId::new("o/foundry", issue, 1).unwrap()
    }

    /// A status that holds `project`'s lease at `generation`, after pass `pass`.
    fn holding(project: ProjectId, generation: u64, pass: u64) -> FactoryStatus {
        build(PassResults {
            generation,
            pass,
            ..PassResults::new(project)
        })
    }

    /// A held-up run of `issue` the factory says can be retried.
    fn held_up(issue: u64, kind: HeldUpKind, reason: &str) -> HeldUp {
        HeldUp {
            draft: None,
            code: None,
            run: run(issue),
            kind,
            reason: reason.into(),
            workspaces: vec![],
            pr_url: None,
            session: None,
            retryable: true,
            approved_at: Some(APPROVED.into()),
            machine: None,
            held_since: None,
            title: None,
            resume: None,
            decision: None,
        }
    }

    /// A held-up run of `issue` the factory says cannot be retried from its item.
    fn not_retryable(issue: u64, kind: HeldUpKind) -> HeldUp {
        HeldUp {
            retryable: false,
            ..held_up(issue, kind, "the issue text was changed during the build")
        }
    }

    // run stuck

    #[test]
    fn a_stuck_run_in_the_believed_status_raises_run_stuck() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status
            .held_up
            .push(held_up(12, HeldUpKind::Stuck, "the gate failed 3 times"));
        world.status(world.peer, status);
        let items = world.of(Kind::RunStuck);
        assert_eq!(items.len(), 1, "{items:?}");
        let item = &items[0];
        assert_eq!(item.id, format!("run_stuck:{}", run(12)));
        assert_eq!(item.machine, world.peer);
        assert_eq!(item.machine_name, "trilogy-mac");
        assert!(item.what.contains("o/foundry#12"), "{}", item.what);
        assert!(
            item.what.contains("the gate failed 3 times"),
            "{}",
            item.what
        );
        assert!(!item.todo.is_empty());
        assert!(world.of(Kind::RunNeedsInfo).is_empty());
    }

    #[test]
    fn a_stuck_run_names_the_machine_its_last_session_ran_on() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.held_up.push(HeldUp {
            machine: Some(Target::Machine(world.peer)),
            ..held_up(12, HeldUpKind::Stuck, "the gate failed 3 times")
        });
        world.status(world.peer, status);
        let items = world.of(Kind::RunStuck);
        assert_eq!(items.len(), 1, "{items:?}");
        assert!(
            items[0]
                .what
                .contains("The factory's run of o/foundry#12 on trilogy-mac is stuck: "),
            "{}",
            items[0].what
        );
    }

    #[test]
    fn a_stuck_run_names_the_machine_it_ran_on_not_the_peer_that_reports_it() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.held_up.push(HeldUp {
            machine: Some(Target::Machine(world.me)),
            ..held_up(12, HeldUpKind::Stuck, "the gate failed 3 times")
        });
        world.status(world.peer, status);
        let items = world.of(Kind::RunStuck);
        assert_eq!(items.len(), 1, "{items:?}");
        assert!(
            items[0].what.contains("on this-mac is stuck"),
            "{}",
            items[0].what
        );
        assert!(!items[0].what.contains("trilogy-mac"), "{}", items[0].what);
    }

    #[test]
    fn a_stuck_run_on_a_machine_the_settings_do_not_name_names_its_id() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        let gone = MachineId(uuid::Uuid::from_u128(
            0xa1b2_c3d4_e5f6_4718_a93a_4b5c_6d7e_8f90,
        ));
        assert!(world.settings.machines.iter().all(|m| m.id != gone));
        status.held_up.push(HeldUp {
            machine: Some(Target::Machine(gone)),
            ..held_up(12, HeldUpKind::Stuck, "the gate failed 3 times")
        });
        world.status(world.peer, status);
        let items = world.of(Kind::RunStuck);
        assert_eq!(items.len(), 1, "{items:?}");
        assert!(
            items[0].what.contains(&format!("on {gone} is stuck: ")),
            "{}",
            items[0].what
        );
    }

    #[test]
    fn a_stuck_run_on_a_host_names_the_host_as_the_ledger_writes_it() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.held_up.push(HeldUp {
            machine: Some(Target::Host(HostKind::Vims)),
            ..held_up(12, HeldUpKind::Stuck, "the gate failed 3 times")
        });
        world.status(world.peer, status);
        let items = world.of(Kind::RunStuck);
        assert!(
            items[0].what.contains("on vims is stuck"),
            "{}",
            items[0].what
        );
    }

    #[test]
    fn a_stuck_run_from_a_peer_that_names_no_machine_raises_the_item_as_before() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status
            .held_up
            .push(held_up(12, HeldUpKind::Stuck, "the gate failed 3 times"));
        world.status(world.peer, status);
        let items = world.of(Kind::RunStuck);
        assert!(
            items[0]
                .what
                .starts_with("The factory's run of o/foundry#12 is stuck: "),
            "{}",
            items[0].what
        );
    }

    /// The todo of the run-stuck item a run of issue 12 stuck for `reason` raises.
    fn stuck_todo(reason: &str) -> String {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.held_up.push(held_up(12, HeldUpKind::Stuck, reason));
        world.status(world.peer, status);
        let items = world.of(Kind::RunStuck);
        assert_eq!(items.len(), 1, "{items:?}");
        items[0].todo.clone()
    }

    #[test]
    fn a_run_stuck_at_its_time_limit_says_to_continue_from_its_branch() {
        let todo = "Check how far the run's branch got. To continue from it, move the issue to \
                    factory:ready without editing the issue text";
        assert_eq!(stuck_todo(crate::factory::messages::TIME_LIMIT), todo);
        assert_eq!(
            stuck_todo(
                "the run passed its time limit (180 min worked; last session activity 2 min \
                 before the stop)"
            ),
            todo
        );
    }

    #[test]
    fn a_run_stuck_on_a_waiting_session_says_to_read_the_last_comment_and_answer_it() {
        use crate::factory::runs::{Stop, building::SESSION_WAITING, recorded_reason};
        // The stuck path has ended the session, and the comment may carry no question (#417).
        let todo = "Read the factory's last comment on the issue, answer it there or fix the \
                    cause, then move the issue out of factory:stuck";
        assert_eq!(stuck_todo(SESSION_WAITING), todo);
        // The reason as the waiting path records it, with the session's question after it.
        let asked = recorded_reason(&Stop {
            reason: SESSION_WAITING.into(),
            session_text: Some("Which login should I use?".into()),
            ..Stop::default()
        });
        assert_eq!(stuck_todo(&asked), todo);
    }

    #[test]
    fn a_run_stuck_on_a_failed_model_request_says_to_clear_its_cause_and_continue_its_branch() {
        use crate::factory::messages::{MODEL_REQUEST_FAILED, output_reason};
        let todo = "Read the API error in the factory's last comment on the issue. Once its cause \
                    has cleared, move the issue to factory:ready without editing the issue text \
                    to continue from the run's branch";
        assert_eq!(stuck_todo(MODEL_REQUEST_FAILED), todo);
        assert_eq!(
            stuck_todo(&output_reason(
                MODEL_REQUEST_FAILED,
                "API Error: Request rejected (429)"
            )),
            todo
        );
    }

    #[test]
    fn a_run_stuck_for_any_other_reason_says_to_read_the_last_comment() {
        let todo = "Read the factory's last comment on the issue, fix the cause, then move the \
                    issue out of factory:stuck";
        assert_eq!(stuck_todo("the gate failed 3 times"), todo);
        // Only a reason that starts with one names it.
        assert_eq!(
            stuck_todo("the gate failed: the run passed its time limit"),
            todo
        );
    }

    mod stuck_code {
        use foundry_proto::factory::StuckCode;

        use super::*;
        use crate::factory::messages::{MODEL_REQUEST_FAILED, TIME_LIMIT};
        use crate::factory::runs::building::SESSION_WAITING;

        const TIME_LIMIT_TODO: &str = "Check how far the run's branch got. To continue from it, \
                                       move the issue to factory:ready without editing the issue \
                                       text";
        const WAITING_TODO: &str = "Read the factory's last comment on the issue, answer it there \
                                    or fix the cause, then move the issue out of factory:stuck";
        const MODEL_REQUEST_TODO: &str = "Read the API error in the factory's last comment on the \
                                          issue. Once its cause has cleared, move the issue to \
                                          factory:ready without editing the issue text to \
                                          continue from the run's branch";
        const OTHER_TODO: &str = "Read the factory's last comment on the issue, fix the cause, \
                                  then move the issue out of factory:stuck";

        const UNSURE_TODO: &str = "Answer the Director's question on the run's card on the Flow \
                                   board, or as the factory's last comment on the issue says";

        fn coded_todo(code: Option<StuckCode>, reason: &str) -> String {
            let mut world = World::new();
            let project = world.factory_project(true);
            let mut status = holding(project, 3, 7);
            status.held_up.push(HeldUp {
                code,
                ..held_up(12, HeldUpKind::Stuck, reason)
            });
            world.status(world.peer, status);
            let items = world.of(Kind::RunStuck);
            assert_eq!(items.len(), 1, "{items:?}");
            items[0].todo.clone()
        }

        #[test]
        fn the_time_limit_code_says_to_continue_from_the_branch_whatever_the_reason_says() {
            for reason in ["the run was stopped", SESSION_WAITING, MODEL_REQUEST_FAILED] {
                assert_eq!(
                    coded_todo(Some(StuckCode::TimeLimit), reason),
                    TIME_LIMIT_TODO,
                    "{reason}"
                );
            }
        }

        #[test]
        fn a_run_that_waits_for_an_answer_says_to_answer_its_question_whatever_the_reason_says() {
            for reason in [TIME_LIMIT, SESSION_WAITING, MODEL_REQUEST_FAILED, "unsure"] {
                assert_eq!(
                    coded_todo(Some(StuckCode::ArbiterUnsure), reason),
                    UNSURE_TODO,
                    "{reason}"
                );
            }
        }

        #[test]
        fn the_waiting_code_says_to_read_the_last_comment_and_answer_it_whatever_the_reason_says() {
            for reason in [
                "the session asked a question",
                TIME_LIMIT,
                MODEL_REQUEST_FAILED,
            ] {
                assert_eq!(
                    coded_todo(Some(StuckCode::SessionWaiting), reason),
                    WAITING_TODO,
                    "{reason}"
                );
            }
        }

        #[test]
        fn the_model_request_code_says_to_clear_its_cause_and_continue_whatever_the_reason_says() {
            for reason in ["the model said no", TIME_LIMIT, SESSION_WAITING] {
                assert_eq!(
                    coded_todo(Some(StuckCode::SessionApiError), reason),
                    MODEL_REQUEST_TODO,
                    "{reason}"
                );
            }
        }

        #[test]
        fn any_other_code_says_to_read_the_last_comment_whatever_the_reason_says() {
            for code in [
                StuckCode::SessionGone,
                StuckCode::GateSessionWaited,
                StuckCode::Other("time-limit-ish".into()),
            ] {
                for reason in [TIME_LIMIT, SESSION_WAITING, MODEL_REQUEST_FAILED] {
                    assert_eq!(
                        coded_todo(Some(code.clone()), reason),
                        OTHER_TODO,
                        "{code} {reason}"
                    );
                }
            }
        }

        #[test]
        fn a_status_without_a_code_falls_back_to_the_opening_words_of_the_reason() {
            assert_eq!(coded_todo(None, TIME_LIMIT), TIME_LIMIT_TODO);
            assert_eq!(coded_todo(None, SESSION_WAITING), WAITING_TODO);
            assert_eq!(coded_todo(None, MODEL_REQUEST_FAILED), MODEL_REQUEST_TODO);
            assert_eq!(coded_todo(None, "the gate failed 3 times"), OTHER_TODO);
        }
    }

    #[test]
    fn a_run_stuck_item_is_retryable_only_when_the_factory_says_its_run_is_and_recorded_its_approval()
     {
        let unapproved = HeldUp {
            approved_at: None,
            machine: None,
            ..held_up(12, HeldUpKind::Stuck, "no")
        };
        for (held, retryable) in [
            (held_up(12, HeldUpKind::Stuck, "no"), true),
            (not_retryable(12, HeldUpKind::Stuck), false),
            (unapproved, false),
        ] {
            let mut world = World::new();
            let project = world.factory_project(true);
            let mut status = holding(project, 3, 7);
            status.held_up.push(held);
            world.status(world.peer, status);
            let items = world.of(Kind::RunStuck);
            assert_eq!(items.len(), 1, "{items:?}");
            assert_eq!(items[0].retryable, retryable);
        }
    }

    #[test]
    fn a_run_needs_info_item_is_never_retryable() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status
            .held_up
            .push(held_up(13, HeldUpKind::NeedsInfo, "asked"));
        world.status(world.peer, status);
        let items = world.of(Kind::RunNeedsInfo);
        assert_eq!(items.len(), 1, "{items:?}");
        assert!(!items[0].retryable);
    }

    #[test]
    fn an_issue_that_leaves_stuck_clears_run_stuck() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.held_up.push(held_up(12, HeldUpKind::Stuck, "no"));
        world.status(world.peer, status);
        assert_eq!(world.of(Kind::RunStuck).len(), 1);
        world.status(world.peer, holding(project, 3, 8));
        assert!(world.of(Kind::RunStuck).is_empty());
    }

    // run needs info

    #[test]
    fn a_run_that_posts_questions_raises_run_needs_info() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status
            .held_up
            .push(held_up(14, HeldUpKind::NeedsInfo, "which login"));
        world.status(world.peer, status);
        let items = world.of(Kind::RunNeedsInfo);
        assert_eq!(items.len(), 1, "{items:?}");
        let item = &items[0];
        assert_eq!(item.id, format!("run_needs_info:{}", run(14)));
        assert_eq!(item.machine, world.peer);
        assert!(item.what.contains("o/foundry#14"), "{}", item.what);
        assert!(item.what.contains("which login"), "{}", item.what);
        assert!(world.of(Kind::RunStuck).is_empty());
    }

    #[test]
    fn an_issue_that_leaves_needs_info_clears_run_needs_info() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status
            .held_up
            .push(held_up(14, HeldUpKind::NeedsInfo, "which login"));
        world.status(world.peer, status);
        assert_eq!(world.of(Kind::RunNeedsInfo).len(), 1);
        world.status(world.peer, holding(project, 3, 8));
        assert!(world.of(Kind::RunNeedsInfo).is_empty());
    }

    /// A status with one stuck run of issue 12 that reports `pr_url` and ran in `session`.
    fn stuck_with(world: &mut World, pr_url: Option<&str>, session: Option<SessionId>) {
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        let mut held = held_up(12, HeldUpKind::Stuck, "no");
        held.pr_url = pr_url.map(str::to_owned);
        held.session = session;
        status.held_up.push(held);
        world.status(world.peer, status);
    }

    #[test]
    fn a_run_stuck_or_needing_info_links_its_issue() {
        let mut world = World::new();
        stuck_with(&mut world, None, None);
        let items = world.of(Kind::RunStuck);
        assert_eq!(
            items[0].issue_url.as_deref(),
            Some("https://github.com/o/foundry/issues/12")
        );
        assert_eq!(items[0].pr_url, None);
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status
            .held_up
            .push(held_up(14, HeldUpKind::NeedsInfo, "which login"));
        world.status(world.peer, status);
        assert_eq!(
            world.of(Kind::RunNeedsInfo)[0].issue_url.as_deref(),
            Some("https://github.com/o/foundry/issues/14")
        );
    }

    #[test]
    fn a_run_stuck_links_the_pull_request_it_reported() {
        let mut world = World::new();
        let url = "https://github.com/o/foundry/pull/40";
        stuck_with(&mut world, Some(url), None);
        assert_eq!(world.of(Kind::RunStuck)[0].pr_url.as_deref(), Some(url));
    }

    #[test]
    fn a_run_stuck_with_no_pull_request_links_none() {
        let mut world = World::new();
        stuck_with(&mut world, None, None);
        assert_eq!(world.of(Kind::RunStuck)[0].pr_url, None);
    }

    #[test]
    fn a_pull_request_url_not_on_github_is_not_linked() {
        for url in [
            "https://evil.example/pull/1",
            "javascript:alert(1)",
            "http://github.com/o/r/pull/1",
        ] {
            let mut world = World::new();
            stuck_with(&mut world, Some(url), None);
            assert_eq!(world.of(Kind::RunStuck)[0].pr_url, None, "{url}");
        }
    }

    #[test]
    fn a_run_stuck_opens_the_terminal_of_its_session_while_it_is_open() {
        let mut world = World::new();
        let peer = world.peer;
        let session = world.session(peer, SessionState::Working);
        stuck_with(&mut world, None, Some(session.id));
        assert_eq!(world.of(Kind::RunStuck)[0].terminal, Some(session.terminal));
    }

    #[test]
    fn a_run_stuck_has_no_terminal_when_its_session_record_is_missing_or_deleted_or_closed() {
        let mut world = World::new();
        stuck_with(&mut world, None, Some(SessionId::random()));
        assert_eq!(world.of(Kind::RunStuck)[0].terminal, None);

        let mut world = World::new();
        let peer = world.peer;
        let session = world.session(peer, SessionState::Working);
        world.terminal(peer, session.terminal, session.workspace, None, true);
        stuck_with(&mut world, None, Some(session.id));
        assert_eq!(world.of(Kind::RunStuck)[0].terminal, None);

        let mut world = World::new();
        let peer = world.peer;
        let session = world.session(peer, SessionState::Working);
        world.put_session(peer, session.clone(), true);
        stuck_with(&mut world, None, Some(session.id));
        assert_eq!(world.of(Kind::RunStuck)[0].terminal, None);
    }

    #[test]
    fn a_run_needing_info_opens_its_terminal_and_links_its_pull_request() {
        let mut world = World::new();
        let peer = world.peer;
        let session = world.session(peer, SessionState::Working);
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        let mut held = held_up(14, HeldUpKind::NeedsInfo, "which login");
        held.pr_url = Some("https://github.com/o/foundry/pull/9".into());
        held.session = Some(session.id);
        status.held_up.push(held);
        world.status(peer, status);
        let item = &world.of(Kind::RunNeedsInfo)[0];
        assert_eq!(item.terminal, Some(session.terminal));
        assert_eq!(
            item.pr_url.as_deref(),
            Some("https://github.com/o/foundry/pull/9")
        );
    }

    #[test]
    fn a_gate_infra_item_links_its_issue_and_other_kinds_link_nothing() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.gate_infra.push(run(30));
        world.status(world.peer, status);
        let item = &world.of(Kind::GateInfra)[0];
        assert_eq!(
            item.issue_url.as_deref(),
            Some("https://github.com/o/foundry/issues/30")
        );
        assert_eq!(item.pr_url, None);
        let mut world = World::new();
        world.online.remove(&world.peer);
        let item = &world.of(Kind::MachineOffline)[0];
        assert_eq!((&item.issue_url, &item.pr_url), (&None, &None));
        let json = serde_json::to_value(item).unwrap();
        assert!(
            json["issue_url"].is_null() && json["pr_url"].is_null(),
            "{json}"
        );
    }

    // factory idle

    #[test]
    fn a_reason_in_the_holders_status_raises_factory_idle() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.idle = Some("gh failed three passes running".into());
        world.status(world.peer, status);
        let items = world.of(Kind::FactoryIdle);
        assert_eq!(items.len(), 1, "{items:?}");
        let item = &items[0];
        assert_eq!(item.id, format!("factory_idle:{project}"));
        assert_eq!(item.project, Some(project));
        let json = serde_json::to_value(item).unwrap();
        assert_eq!(json["project"], serde_json::json!(project.to_string()));
        assert_eq!(item.machine, world.peer);
        assert!(item.what.contains("foundry"), "{}", item.what);
        assert!(
            item.what.contains("gh failed three passes running"),
            "{}",
            item.what
        );
    }

    #[test]
    fn a_project_with_both_switches_on_raises_no_factory_idle_of_its_own() {
        let mut world = World::new();
        let project = world.factory_project(true);
        world.settings.project_host.insert(
            project,
            foundry_proto::factory::ProjectHost {
                on: true,
                paused: false,
                login: String::new(),
                options: foundry_proto::factory::HostOptions::Vims(
                    foundry_proto::factory::VimsOptions::default(),
                ),
            },
        );
        assert!(world.of(Kind::FactoryIdle).is_empty());
    }

    mod why_a_ready_issue_waits_on_both_hosts {
        use super::*;

        #[test]
        fn a_project_with_both_switches_on_raises_factory_idle_naming_vims_from_its_status() {
            let mut world = World::new();
            let project = world.factory_project(true);
            world.settings.project_host.insert(
                project,
                foundry_proto::factory::ProjectHost {
                    on: true,
                    paused: false,
                    login: String::new(),
                    options: foundry_proto::factory::HostOptions::Vims(
                        foundry_proto::factory::VimsOptions::default(),
                    ),
                },
            );
            let mut status = holding(project, 3, 7);
            status.idle = Some("Vims has not answered for 3 passes".into());
            world.status(world.peer, status);
            let items = world.of(Kind::FactoryIdle);
            assert_eq!(items.len(), 1, "{items:?}");
            assert!(
                items[0].what.contains("Vims has not answered for 3 passes"),
                "{}",
                items[0].what
            );
        }
    }

    #[test]
    fn the_reason_going_clears_factory_idle() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.idle = Some(".dw/config.yml does not load".into());
        world.status(world.peer, status);
        assert_eq!(world.of(Kind::FactoryIdle).len(), 1);
        world.status(world.peer, holding(project, 3, 8));
        assert!(world.of(Kind::FactoryIdle).is_empty());
    }

    #[test]
    fn a_coordinator_with_no_token_raises_factory_idle_naming_the_login() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let status = not_holding(
            project,
            NotHolding::NoToken {
                login: "octocat".into(),
            },
        );
        world.status(world.me, status);
        let items = world.of(Kind::FactoryIdle);
        assert_eq!(items.len(), 1, "{items:?}");
        let item = &items[0];
        assert_eq!(item.machine, world.me);
        assert!(item.what.contains("octocat"), "{}", item.what);
        assert!(item.todo.contains("github:octocat"), "{}", item.todo);

        // A holder heard from again clears it.
        world.status(world.peer, holding(project, 1, 1));
        assert!(world.of(Kind::FactoryIdle).is_empty());
    }

    #[test]
    fn ten_minutes_with_no_holding_status_raises_factory_idle_for_a_project_whose_factory_is_on() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let clock = world.keep_freshness();
        clock.advance(10 * MINUTE - Duration::from_secs(1));
        assert!(world.of(Kind::FactoryIdle).is_empty());
        clock.advance(Duration::from_secs(1));
        let items = world.of(Kind::FactoryIdle);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].id, format!("factory_idle:{project}"));
        assert!(items[0].what.contains("10 minutes"), "{}", items[0].what);
    }

    #[test]
    fn a_status_that_does_not_hold_the_lease_for_ten_minutes_raises_factory_idle() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let clock = world.keep_freshness();
        let peer = world.peer;
        let status = not_holding(
            project,
            NotHolding::HeldBy {
                machine: peer,
                generation: 4,
            },
        );
        world.status(world.me, status);
        world.freshness().received(&world.statuses[&project][0].1);
        clock.advance(9 * MINUTE);
        assert!(world.of(Kind::FactoryIdle).is_empty());
        clock.advance(MINUTE);
        let items = world.of(Kind::FactoryIdle);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].machine, world.peer);
        assert!(items[0].what.contains("trilogy-mac"), "{}", items[0].what);
    }

    #[test]
    fn a_project_whose_factory_is_off_raises_no_factory_idle_after_ten_minutes() {
        let mut world = World::new();
        world.factory_project(false);
        let clock = world.keep_freshness();
        clock.advance(60 * MINUTE);
        assert!(
            world.of(Kind::FactoryIdle).is_empty(),
            "{:?}",
            world.items()
        );
    }

    #[test]
    fn holding_the_lease_or_hearing_from_its_holder_clears_factory_idle() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let clock = world.keep_freshness();
        clock.advance(10 * MINUTE);
        assert_eq!(world.of(Kind::FactoryIdle).len(), 1);
        world.freshness().held(project);
        assert!(world.of(Kind::FactoryIdle).is_empty());

        clock.advance(10 * MINUTE);
        assert_eq!(world.of(Kind::FactoryIdle).len(), 1);
        let status = holding(project, 2, 9);
        world.freshness().received(&status);
        world.status(world.peer, status);
        assert!(world.of(Kind::FactoryIdle).is_empty());
    }

    #[test]
    fn a_first_read_long_after_the_start_raises_factory_idle_at_once() {
        let mut world = World::new();
        world.factory_project(true);
        let clock = world.keep_freshness();
        clock.advance(30 * MINUTE);
        assert_eq!(world.of(Kind::FactoryIdle).len(), 1, "{:?}", world.items());
    }

    #[test]
    fn a_factory_turned_off_and_on_between_two_reads_counts_from_the_second() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let clock = world.keep_freshness();
        assert!(world.of(Kind::FactoryIdle).is_empty());
        clock.advance(60 * MINUTE);
        world.turn(project, false);
        world.turn(project, true);
        assert!(
            world.of(Kind::FactoryIdle).is_empty(),
            "{:?}",
            world.items()
        );
        clock.advance(10 * MINUTE);
        assert_eq!(world.of(Kind::FactoryIdle).len(), 1);
    }

    #[test]
    fn a_factory_setting_first_seen_after_a_read_counts_from_that_read() {
        let mut world = World::new();
        let first = world.factory_project(true);
        let clock = world.keep_freshness();
        let idle = |world: &World| {
            let mut ids: Vec<String> = world
                .of(Kind::FactoryIdle)
                .into_iter()
                .map(|i| i.id)
                .collect();
            ids.sort();
            ids
        };
        assert!(idle(&world).is_empty());
        clock.advance(30 * MINUTE);
        // A second project's factory setting arrives after that read, already on. The first
        // project, there at the first read, still counts from the start.
        let second = world.factory_project(true);
        assert_eq!(idle(&world), [format!("factory_idle:{first}")]);
        clock.advance(9 * MINUTE);
        assert_eq!(idle(&world), [format!("factory_idle:{first}")]);
        clock.advance(MINUTE);
        let mut both = vec![
            format!("factory_idle:{first}"),
            format!("factory_idle:{second}"),
        ];
        both.sort();
        assert_eq!(idle(&world), both);
    }

    #[test]
    fn a_holder_that_is_believed_but_sends_nothing_new_for_ten_minutes_raises_factory_idle() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let clock = world.keep_freshness();
        let status = holding(project, 2, 9);
        world.freshness().received(&status);
        world.status(world.peer, status);
        clock.advance(10 * MINUTE);
        let items = world.of(Kind::FactoryIdle);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].machine, world.me);
        assert!(items[0].what.contains("10 minutes"), "{}", items[0].what);

        let status = holding(project, 2, 10);
        world.freshness().received(&status);
        world.status(world.peer, status);
        assert!(world.of(Kind::FactoryIdle).is_empty());
    }

    #[test]
    fn the_ten_minutes_count_from_when_the_factory_is_seen_on() {
        let mut world = World::new();
        let project = world.factory_project(false);
        let clock = world.keep_freshness();
        clock.advance(60 * MINUTE);
        assert!(world.of(Kind::FactoryIdle).is_empty());
        world.turn(project, true);
        assert!(
            world.of(Kind::FactoryIdle).is_empty(),
            "{:?}",
            world.items()
        );
        clock.advance(9 * MINUTE);
        assert!(
            world.of(Kind::FactoryIdle).is_empty(),
            "{:?}",
            world.items()
        );
        clock.advance(MINUTE);
        assert_eq!(world.of(Kind::FactoryIdle).len(), 1);

        // Off and on again: the count starts again.
        world.turn(project, false);
        assert!(world.of(Kind::FactoryIdle).is_empty());
        world.turn(project, true);
        assert!(
            world.of(Kind::FactoryIdle).is_empty(),
            "{:?}",
            world.items()
        );
    }

    #[test]
    fn no_token_names_the_acting_coordinator_when_another_writer_says_the_same() {
        let mut world = World::new();
        let project = world.factory_project(true);
        // The peer was acting before this machine and wrote the same status.
        for writer in [world.peer, world.me] {
            let status = not_holding(
                project,
                NotHolding::NoToken {
                    login: "octocat".into(),
                },
            );
            world.status(writer, status);
        }
        world.settings.priority = vec![world.me, world.peer];
        let items = world.of(Kind::FactoryIdle);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].machine, world.me);
        assert!(items[0].todo.contains("this-mac"), "{}", items[0].todo);

        world.settings.priority = vec![world.peer, world.me];
        let items = world.of(Kind::FactoryIdle);
        assert_eq!(items[0].machine, world.peer);
        assert!(items[0].todo.contains("trilogy-mac"), "{}", items[0].todo);
    }

    #[test]
    fn a_password_in_a_statuses_text_is_hidden_from_every_factory_item() {
        let secret = "git fetch https://tom:hunter2@github.com/o/foundry.git failed";
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.idle = Some(secret.into());
        status.held_up.push(held_up(12, HeldUpKind::Stuck, secret));
        status
            .held_up
            .push(held_up(14, HeldUpKind::NeedsInfo, secret));
        status.foreign.push(ForeignClaim {
            issue: 21,
            title: secret.into(),
            state: "building".into(),
        });
        world.status(world.peer, status);
        let items = factory_items_of(&world);
        assert_eq!(items.len(), 4, "{items:?}");
        for item in &items {
            let text = serde_json::to_string(item).unwrap();
            assert!(!text.contains("hunter2"), "{text}");
            assert!(item.what.contains("***@github.com"), "{}", item.what);
        }
    }

    #[test]
    fn a_machine_that_keeps_no_freshness_raises_factory_idle_only_for_a_reason() {
        let mut world = World::new();
        let project = world.factory_project(true);
        assert!(world.of(Kind::FactoryIdle).is_empty());
        world.status(world.peer, holding(project, 1, 1));
        assert!(world.of(Kind::FactoryIdle).is_empty());
    }

    // foreign claim

    #[test]
    fn a_foreign_claim_in_the_status_raises_foreign_claim() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.foreign.push(ForeignClaim {
            issue: 21,
            title: "port the gate".into(),
            state: "building".into(),
        });
        world.status(world.peer, status);
        let items = world.of(Kind::ForeignClaim);
        assert_eq!(items.len(), 1, "{items:?}");
        let item = &items[0];
        assert_eq!(item.id, format!("foreign_claim:{project}__21"));
        assert_eq!(item.machine, world.peer);
        assert!(item.what.contains("#21"), "{}", item.what);
        assert!(item.what.contains("port the gate"), "{}", item.what);
        assert!(item.what.contains("factory:building"), "{}", item.what);
    }

    #[test]
    fn a_foreign_claim_the_status_no_longer_lists_clears() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.foreign.push(ForeignClaim {
            issue: 21,
            title: "port the gate".into(),
            state: "triage".into(),
        });
        world.status(world.peer, status);
        assert_eq!(world.of(Kind::ForeignClaim).len(), 1);
        world.status(world.peer, holding(project, 3, 8));
        assert!(world.of(Kind::ForeignClaim).is_empty());
    }

    // gate infra

    #[test]
    fn a_gate_that_could_not_run_raises_gate_infra() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.gate_infra.push(run(30));
        world.status(world.peer, status);
        let items = world.of(Kind::GateInfra);
        assert_eq!(items.len(), 1, "{items:?}");
        let item = &items[0];
        assert_eq!(item.id, format!("gate_infra:{}", run(30)));
        assert_eq!(item.machine, world.peer);
        assert!(item.what.contains("o/foundry#30"), "{}", item.what);
        assert_eq!(
            item.todo,
            "Check that a machine that holds the project's GitHub login, and review-gate when the \
             project gates with review_gate, is online with free disk and can fetch the repo; the \
             factory tries the gate again after 1, 2, 4 and 8 passes"
        );
    }

    #[test]
    fn a_gate_that_starts_or_a_run_that_ends_clears_gate_infra() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let mut status = holding(project, 3, 7);
        status.gate_infra.push(run(30));
        world.status(world.peer, status);
        assert_eq!(world.of(Kind::GateInfra).len(), 1);
        world.status(world.peer, holding(project, 3, 8));
        assert!(world.of(Kind::GateInfra).is_empty());
    }

    mod director_token_missing {
        use super::*;

        #[test]
        fn a_run_waiting_long_for_the_directors_token_raises_an_item_naming_the_writer() {
            let mut world = World::new();
            let project = world.factory_project(true);
            let mut status = holding(project, 3, 7);
            status.director_token_missing.push(run(30));
            world.status(world.peer, status);
            let items = world.of(Kind::DirectorTokenMissing);
            assert_eq!(items.len(), 1, "{items:?}");
            let item = &items[0];
            assert_eq!(item.id, format!("director_token_missing:{}", run(30)));
            assert_eq!(item.kind.to_string(), "director_token_missing");
            assert_eq!(item.machine, world.peer);
            assert_eq!(item.title.as_deref(), Some("Director's token is missing"));
            assert_eq!(
                item.detail.as_deref(),
                Some("Waiting: the Director's token is not set on trilogy-mac")
            );
            assert_eq!(
                item.issue_url.as_deref(),
                Some("https://github.com/o/foundry/issues/30")
            );
            assert_eq!(item.project, Some(project));
            assert!(item.todo.contains("Settings"), "{}", item.todo);
            assert!(!item.retryable);
        }

        #[test]
        fn the_item_goes_when_the_wait_ends() {
            let mut world = World::new();
            let project = world.factory_project(true);
            let mut status = holding(project, 3, 7);
            status.director_token_missing.push(run(30));
            world.status(world.peer, status);
            assert_eq!(world.of(Kind::DirectorTokenMissing).len(), 1);
            world.status(world.peer, holding(project, 3, 8));
            assert!(world.of(Kind::DirectorTokenMissing).is_empty());
        }

        #[test]
        fn a_project_whose_factory_is_off_raises_no_item() {
            let mut world = World::new();
            let project = world.factory_project(false);
            let mut status = holding(project, 3, 7);
            status.director_token_missing.push(run(30));
            world.status(world.peer, status);
            assert!(world.of(Kind::DirectorTokenMissing).is_empty());
        }
    }

    mod run_notes_and_gate_detail {
        use foundry_proto::factory::GateInfraDetail;

        use super::*;

        #[test]
        fn a_run_this_build_cannot_read_raises_an_item_that_says_it_holds_a_slot() {
            let mut world = World::new();
            let project = world.factory_project(true);
            let mut status = holding(project, 3, 7);
            status.unreadable.push(run(41));
            world.status(world.peer, status);
            let items: Vec<Item> = world
                .of(Kind::RunStuck)
                .into_iter()
                .filter(|i| i.what.contains("o/foundry#41"))
                .collect();
            assert_eq!(items.len(), 1, "{:?}", world.items());
            let item = &items[0];
            assert_eq!(item.machine, world.peer);
            assert!(item.what.contains("cannot be read"), "{}", item.what);
            assert!(item.what.contains("holds a slot"), "{}", item.what);
            assert_eq!(
                item.issue_url.as_deref(),
                Some("https://github.com/o/foundry/issues/41")
            );
            assert!(!item.retryable);
            world.status(world.peer, holding(project, 3, 8));
            assert!(world.of(Kind::RunStuck).is_empty());
        }

        #[test]
        fn a_gate_infra_item_names_the_reason_the_failures_and_the_passes_left() {
            let mut world = World::new();
            let project = world.factory_project(true);
            let mut status = holding(project, 3, 7);
            status.gate_infra.push(run(30));
            status.gate_infra_detail.push(GateInfraDetail {
                run: run(30),
                reason: "no machine holds review-gate".into(),
                failures: 3,
                passes_left: 4,
            });
            world.status(world.peer, status);
            let items = world.of(Kind::GateInfra);
            assert_eq!(items.len(), 1, "{items:?}");
            let what = &items[0].what;
            assert!(what.contains("o/foundry#30"), "{what}");
            assert!(what.contains("no machine holds review-gate"), "{what}");
            assert!(what.contains("3 times"), "{what}");
            assert!(what.contains("tries again in 4 passes"), "{what}");
        }

        #[test]
        fn a_gate_infra_item_with_no_detail_reads_as_before() {
            let mut world = World::new();
            let project = world.factory_project(true);
            let mut status = holding(project, 3, 7);
            status.gate_infra.push(run(30));
            world.status(world.peer, status);
            let items = world.of(Kind::GateInfra);
            assert_eq!(
                items[0].what,
                "A gate of the factory's run of o/foundry#30 could not run at all"
            );
        }

        #[test]
        fn a_spent_github_limit_tells_the_user_to_wait_until_it_resets() {
            let mut world = World::new();
            let project = world.factory_project(true);
            let mut status = holding(project, 3, 1);
            status.idle =
                Some("GitHub's rest limit for bot is spent until 2026-11-28T12:00:00.000Z".into());
            world.status(world.peer, status);
            let items = world.of(Kind::FactoryIdle);
            assert_eq!(items.len(), 1, "{items:?}");
            assert_eq!(
                items[0].todo,
                "Wait until 2026-11-28T12:00:00.000Z: GitHub's limit is spent, and the factory \
                 starts again on its first pass after it"
            );
        }

        #[test]
        fn a_peers_gate_and_review_terminals_named_in_its_status_raise_no_setup_failed() {
            let mut world = World::new();
            let project = world.factory_project(true);
            let peer = world.peer;
            let failed = |world: &mut World| {
                let setup = TerminalId::random();
                let workspace = world.workspace(peer, Some(setup));
                world.terminal(peer, setup, workspace, Some(Some(1)), false);
                workspace
            };
            let (gate, review) = (failed(&mut world), failed(&mut world));
            assert_eq!(world.of(Kind::SetupFailed).len(), 2);
            name_in_status(&mut world, project, vec![gate, review], Vec::new());
            assert!(
                world.of(Kind::SetupFailed).is_empty(),
                "{:?}",
                world.items()
            );
        }
    }

    mod gate_infra_counts {
        use foundry_proto::factory::GateInfraDetail;

        use super::*;

        fn what(failures: u32, passes_left: u32) -> String {
            let mut world = World::new();
            let project = world.factory_project(true);
            let mut status = holding(project, 3, 7);
            status.gate_infra.push(run(30));
            status.gate_infra_detail.push(GateInfraDetail {
                run: run(30),
                reason: "no machine holds review-gate".into(),
                failures,
                passes_left,
            });
            world.status(world.peer, status);
            let items = world.of(Kind::GateInfra);
            assert_eq!(items.len(), 1, "{items:?}");
            items[0].what.clone()
        }

        #[test]
        fn one_failure_reads_once() {
            let what = what(1, 4);
            assert!(
                what.ends_with(
                    "the gate could not run because no machine holds review-gate; it failed once and tries \
                     again in 4 passes"
                ),
                "{what}"
            );
        }

        #[test]
        fn three_failures_read_three_times() {
            let what = what(3, 4);
            assert!(
                what.ends_with(
                    "the gate could not run because no machine holds review-gate; it failed 3 times and \
                     tries again in 4 passes"
                ),
                "{what}"
            );
        }

        #[test]
        fn no_passes_left_reads_on_the_next_pass() {
            let what = what(1, 0);
            assert!(
                what.ends_with("; it failed once and tries again on the next pass"),
                "{what}"
            );
        }

        #[test]
        fn one_pass_left_reads_in_1_pass() {
            let what = what(3, 1);
            assert!(
                what.ends_with("; it failed 3 times and tries again in 1 pass"),
                "{what}"
            );
        }
    }

    // which status is read

    /// A status that holds the lease and has one of each item a status raises.
    fn busy_status(project: ProjectId, generation: u64) -> FactoryStatus {
        let mut status = holding(project, generation, 7);
        status.idle = Some("gh failed three passes running".into());
        status.held_up.push(held_up(12, HeldUpKind::Stuck, "no"));
        status
            .held_up
            .push(held_up(14, HeldUpKind::NeedsInfo, "which login"));
        status.gate_infra.push(run(30));
        status.foreign.push(ForeignClaim {
            issue: 21,
            title: "port the gate".into(),
            state: "building".into(),
        });
        status
    }

    const FACTORY_KINDS: [Kind; 5] = [
        Kind::RunStuck,
        Kind::RunNeedsInfo,
        Kind::FactoryIdle,
        Kind::ForeignClaim,
        Kind::GateInfra,
    ];

    fn factory_items_of(world: &World) -> Vec<Item> {
        world
            .items()
            .into_iter()
            .filter(|i| FACTORY_KINDS.contains(&i.kind))
            .collect()
    }

    #[test]
    fn a_project_whose_factory_is_off_raises_no_factory_item() {
        let mut world = World::new();
        let project = world.factory_project(false);
        world.status(world.peer, busy_status(project, 3));
        assert!(factory_items_of(&world).is_empty(), "{:?}", world.items());
    }

    #[test]
    fn a_status_from_a_holder_that_is_offline_raises_nothing() {
        let mut world = World::new();
        let project = world.factory_project(true);
        world.status(world.peer, busy_status(project, 3));
        assert_eq!(factory_items_of(&world).len(), 5, "{:?}", world.items());
        world.online.remove(&world.peer);
        assert!(factory_items_of(&world).is_empty(), "{:?}", world.items());
    }

    #[test]
    fn the_holder_at_the_highest_generation_is_believed() {
        let mut world = World::new();
        let project = world.factory_project(true);
        world.status(world.me, busy_status(project, 2));
        world.status(world.peer, holding(project, 3, 1));
        assert!(factory_items_of(&world).is_empty(), "{:?}", world.items());
    }

    // P1's items for factory work (G13)

    /// Names `workspaces` and `sessions` in a live run of a holding status the peer writes.
    fn name_in_status(
        world: &mut World,
        project: ProjectId,
        workspaces: Vec<WorkspaceId>,
        sessions: Vec<SessionId>,
    ) {
        let status = naming(project, 3, world.peer, workspaces, sessions);
        world.status(world.peer, status);
    }

    /// A status that holds `project`'s lease at `generation` and names `workspaces` and
    /// `sessions` in a live run built on `machine`.
    fn naming(
        project: ProjectId,
        generation: u64,
        machine: MachineId,
        workspaces: Vec<WorkspaceId>,
        sessions: Vec<SessionId>,
    ) -> FactoryStatus {
        let mut status = holding(project, generation, 7);
        status.runs.push(LiveRun {
            run: run(12),
            title: "fix login".into(),
            step: "building".into(),
            machine,
            gate_retries_used: 0,
            minutes_used: 4,
            workspaces,
            sessions,
            holds_slot: false,
            holds_gate: false,
            relaunching: false,
            host: None,
            gating: false,
            pr_url: None,
            built_at: None,
            claimed_at: None,
            gate_at: None,
            activity: None,
            activity_since: None,
            ruling: None,
            note: None,
            limits_minutes: None,
            stop_requested: false,
            gate_machine: None,
            conflict: false,
            merge_note: None,
            merge_blocked: None,
            gate_attempt: None,
            decision: None,
            queue: None,
        });
        status
    }

    #[test]
    fn a_factory_session_that_p1_marks_stuck_raises_nothing_and_a_p1_session_still_does() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let peer = world.peer;
        let factory = world.session(peer, SessionState::Stuck);
        let p1 = world.session(peer, SessionState::Stuck);
        name_in_status(&mut world, project, Vec::new(), vec![factory.id]);
        let items = world.of(Kind::SessionStuck);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].id, format!("session_stuck:{}", p1.id));
    }

    #[test]
    fn a_session_or_setup_a_status_names_raises_no_p1_item() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let peer = world.peer;
        let waiting = world.session(peer, SessionState::WaitingForYou);
        let failed = world.session(peer, SessionState::Failed);
        let (setup_workspace, _) = setup_exited(&mut world, Some(1));
        assert_eq!(world.items().len(), 3, "{:?}", world.items());
        name_in_status(
            &mut world,
            project,
            vec![setup_workspace],
            vec![waiting.id, failed.id],
        );
        assert!(world.items().is_empty(), "{:?}", world.items());
    }

    #[test]
    fn a_p1_session_in_a_factory_workspace_still_raises_its_item() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let (me, peer) = (world.me, world.peer);
        // A person's session in a stuck run's workspace, which a status names.
        let named = world.session(peer, SessionState::WaitingForYou);
        name_in_status(&mut world, project, vec![named.workspace], Vec::new());
        // And one in a workspace this machine marks as factory.
        let marked = world.session(me, SessionState::Stuck);
        world.marked.workspaces.insert(marked.workspace, project);
        let mut kinds: Vec<(Kind, String)> =
            world.items().into_iter().map(|i| (i.kind, i.id)).collect();
        kinds.sort();
        assert_eq!(
            kinds,
            [
                (Kind::SessionStuck, format!("session_stuck:{}", marked.id)),
                (
                    Kind::SessionWaiting,
                    format!("session_waiting:{}", named.id)
                ),
            ]
        );
    }

    #[test]
    fn a_status_of_a_holder_that_is_offline_still_names_factory_work() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let me = world.me;
        let session = world.session(me, SessionState::Stuck);
        name_in_status(&mut world, project, Vec::new(), vec![session.id]);
        world.online.remove(&world.peer);
        // The acting coordinator's status is believed now, and names no run.
        let status = not_holding(
            project,
            NotHolding::HeldBy {
                machine: world.peer,
                generation: 3,
            },
        );
        world.status(me, status);
        assert!(
            world.of(Kind::SessionStuck).is_empty(),
            "{:?}",
            world.items()
        );
    }

    #[test]
    fn a_superseded_holder_that_stays_online_names_no_factory_work() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let (me, peer) = (world.me, world.peer);
        // The peer held the lease at generation 2 with a run, then stopped writing. This
        // machine took it at generation 3, and its status names no run.
        let session = world.session(peer, SessionState::Stuck);
        let (setup_workspace, _) = setup_exited(&mut world, Some(1));
        let old = naming(project, 2, peer, vec![setup_workspace], vec![session.id]);
        world.status(peer, old);
        world.status(me, holding(project, 3, 1));
        let mut kinds: Vec<Kind> = world.items().into_iter().map(|i| i.kind).collect();
        kinds.sort();
        assert_eq!(
            kinds,
            [Kind::SessionStuck, Kind::SetupFailed],
            "{:?}",
            world.items()
        );
    }

    #[test]
    fn an_offline_holder_names_its_runs_until_a_newer_holder_takes_over() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let (me, peer) = (world.me, world.peer);
        let session = world.session(me, SessionState::Stuck);
        world.status(peer, naming(project, 3, me, Vec::new(), vec![session.id]));
        world.online.remove(&peer);
        // This machine acts, and sees the lease still held by the peer at generation 3.
        let waiting = not_holding(
            project,
            NotHolding::HeldBy {
                machine: peer,
                generation: 3,
            },
        );
        world.status(me, waiting);
        assert!(
            world.of(Kind::SessionStuck).is_empty(),
            "{:?}",
            world.items()
        );
        // This machine takes the lease at generation 4, and its status names no run.
        world.status(me, holding(project, 4, 1));
        assert_eq!(world.of(Kind::SessionStuck).len(), 1, "{:?}", world.items());
    }

    #[test]
    fn a_believed_status_below_the_top_generation_names_no_factory_work() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let peer = world.peer;
        // The peer held at generation 2 and stalled while online. A newer holder took the
        // lease at generation 3 and went offline, so the peer's stale status is believed. It
        // was superseded all the same, so the sessions it names raise P1's items again.
        let session = world.session(peer, SessionState::Stuck);
        world.status(peer, naming(project, 2, peer, Vec::new(), vec![session.id]));
        world.status(MachineId::random(), holding(project, 3, 1));
        assert_eq!(world.of(Kind::SessionStuck).len(), 1, "{:?}", world.items());
    }

    #[test]
    fn a_newer_holder_the_acting_coordinator_sees_ends_an_offline_holders_cover() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let (me, peer) = (world.me, world.peer);
        let session = world.session(me, SessionState::Stuck);
        world.status(peer, naming(project, 3, me, Vec::new(), vec![session.id]));
        world.online.remove(&peer);
        let held_by = |machine, generation| {
            not_holding(
                project,
                NotHolding::HeldBy {
                    machine,
                    generation,
                },
            )
        };
        // The lease ref still names the offline peer at generation 3: its runs stay covered.
        world.status(me, held_by(peer, 3));
        assert!(
            world.of(Kind::SessionStuck).is_empty(),
            "{:?}",
            world.items()
        );
        // Another machine took it at generation 4, and its status has not arrived yet.
        world.status(me, held_by(MachineId::random(), 4));
        assert_eq!(world.of(Kind::SessionStuck).len(), 1, "{:?}", world.items());
    }

    #[test]
    fn a_status_of_a_project_whose_factory_is_off_names_no_factory_work() {
        let mut world = World::new();
        let project = world.factory_project(false);
        let peer = world.peer;
        let session = world.session(peer, SessionState::Stuck);
        name_in_status(&mut world, project, Vec::new(), vec![session.id]);
        assert_eq!(world.of(Kind::SessionStuck).len(), 1, "{:?}", world.items());
    }

    #[test]
    fn sessions_and_workspaces_this_machine_marks_as_factory_raise_no_p1_item() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let me = world.me;
        let stuck = world.session(me, SessionState::Stuck);
        let waiting = world.session(me, SessionState::WaitingForYou);
        let setup = TerminalId::random();
        let workspace = world.workspace(me, Some(setup));
        world.terminal(me, setup, workspace, Some(Some(1)), false);
        assert_eq!(world.items().len(), 3, "{:?}", world.items());

        world.marked.sessions.insert(stuck.id, project);
        world.marked.sessions.insert(waiting.id, project);
        world.marked.workspaces.insert(workspace, project);
        assert!(world.items().is_empty(), "{:?}", world.items());
    }

    #[test]
    fn factory_work_this_machine_marks_for_a_project_whose_factory_is_off_still_raises_p1_items() {
        let mut world = World::new();
        let project = world.factory_project(false);
        let me = world.me;
        let stuck = world.session(me, SessionState::Stuck);
        let setup = TerminalId::random();
        let workspace = world.workspace(me, Some(setup));
        world.terminal(me, setup, workspace, Some(Some(1)), false);
        world.marked.sessions.insert(stuck.id, project);
        world.marked.workspaces.insert(workspace, project);
        assert_eq!(world.items().len(), 2, "{:?}", world.items());
    }

    #[test]
    fn the_setup_of_a_workspace_with_a_marked_factory_session_raises_nothing() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let me = world.me;
        let setup = TerminalId::random();
        let workspace = world.workspace(me, Some(setup));
        world.terminal(me, setup, workspace, Some(Some(1)), false);
        let session = Session {
            provider: foundry_proto::factory::Provider::Claude,
            id: SessionId::random(),
            workspace,
            terminal: TerminalId::random(),
            model: "opus".into(),
            ran_model: None,
            state: SessionState::Working,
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
        };
        world.put_session(me, session.clone(), false);
        assert_eq!(world.of(Kind::SetupFailed).len(), 1);
        world.marked.sessions.insert(session.id, project);
        assert!(world.items().is_empty(), "{:?}", world.items());
    }

    #[test]
    fn this_machines_marks_say_nothing_of_a_peers_records() {
        let mut world = World::new();
        let project = world.factory_project(true);
        let peer = world.peer;
        let session = world.session(peer, SessionState::Stuck);
        world.marked.sessions.insert(session.id, project);
        world.marked.workspaces.insert(session.workspace, project);
        assert_eq!(world.of(Kind::SessionStuck).len(), 1, "{:?}", world.items());
    }

    #[test]
    fn a_director_session_with_no_project_raises_no_item_on_its_machine_or_another() {
        let mut world = World::new();
        for owner in [world.me, world.peer] {
            for state in [
                SessionState::Stuck,
                SessionState::WaitingForYou,
                SessionState::Failed,
            ] {
                let mut session = world.session(owner, state);
                session.workspace = WorkspaceId::random();
                world.put_session(owner, session.clone(), false);
                let id = session.id.to_string();
                let named = |world: &World| world.items().iter().any(|i| i.id.ends_with(&id));
                assert!(named(&world), "{state:?}");

                session.director_thread = true;
                world.put_session(owner, session, false);

                assert!(!named(&world), "{state:?}: {:?}", world.items());
            }
        }
    }

    #[test]
    fn marks_and_statuses_count_only_for_their_own_projects_factory() {
        let mut world = World::new();
        let on = world.factory_project(true);
        let off = world.factory_project(false);
        let (me, peer) = (world.me, world.peer);
        let failed_setup = |world: &mut World| {
            let setup = TerminalId::random();
            let workspace = world.workspace(me, Some(setup));
            world.terminal(me, setup, workspace, Some(Some(1)), false);
            workspace
        };
        // This machine marks a stuck session and a failed setup of each project.
        let (marked_on, marked_off) = (
            world.session(me, SessionState::Stuck),
            world.session(me, SessionState::Stuck),
        );
        let (setup_on, setup_off) = (failed_setup(&mut world), failed_setup(&mut world));
        world.marked.sessions.insert(marked_on.id, on);
        world.marked.sessions.insert(marked_off.id, off);
        world.marked.workspaces.insert(setup_on, on);
        world.marked.workspaces.insert(setup_off, off);
        // Each project's status names a waiting session of the peer.
        let (named_on, named_off) = (
            world.session(peer, SessionState::WaitingForYou),
            world.session(peer, SessionState::WaitingForYou),
        );
        name_in_status(&mut world, on, Vec::new(), vec![named_on.id]);
        name_in_status(&mut world, off, Vec::new(), vec![named_off.id]);

        let mut p1: Vec<String> = world
            .items()
            .into_iter()
            .filter(|i| {
                [Kind::SessionStuck, Kind::SessionWaiting, Kind::SetupFailed].contains(&i.kind)
            })
            .map(|i| i.id)
            .collect();
        p1.sort();
        let mut want = vec![
            format!("session_stuck:{}", marked_off.id),
            format!("setup_failed:{setup_off}"),
            format!("session_waiting:{}", named_off.id),
        ];
        want.sort();
        assert_eq!(p1, want, "{:?}", world.items());
    }

    // --- the list and its routes ---

    struct NoDial;

    impl Dialer for NoDial {
        fn dial(&self, _: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
            Box::pin(async { Err(std::io::Error::other("no peers in these tests")) })
        }
    }

    /// A source that raises one item, as a later module would, and counts how often it is
    /// read: once for every read of the records.
    #[derive(Default)]
    struct Fixed(AtomicUsize);

    impl Source for Fixed {
        fn items(&self, fleet: &Fleet) -> Vec<Item> {
            self.0.fetch_add(1, Ordering::SeqCst);
            vec![fleet.item(
                Kind::GatewayUnhealthy,
                fleet.me,
                fleet.me,
                "from a source".into(),
                "nothing".into(),
            )]
        }
    }

    struct Served {
        _data: tempfile::TempDir,
        me: MachineId,
        store: Arc<Mutex<Store>>,
        peers: Peers,
        attention: Arc<Attention>,
        source: Arc<Fixed>,
        addr: std::net::SocketAddr,
        _server: tokio::task::JoinHandle<()>,
    }

    impl Served {
        async fn new(settings: impl FnOnce(MachineId, &mut SharedSettings)) -> Self {
            Self::retrying(None, settings).await
        }

        /// A served list whose retries go through `retrier`, when there is one.
        async fn retrying(
            retrier: Option<Arc<dyn Retrier>>,
            settings: impl FnOnce(MachineId, &mut SharedSettings),
        ) -> Self {
            Self::dialing(retrier, Arc::new(NoDial), settings).await
        }

        /// A served list whose retries go through `retrier`, when there is one, and whose calls
        /// to other machines go over the links `dialer` opens.
        async fn dialing(
            retrier: Option<Arc<dyn Retrier>>,
            dialer: Arc<dyn Dialer>,
            settings: impl FnOnce(MachineId, &mut SharedSettings),
        ) -> Self {
            Self::desking(retrier, None, dialer, settings).await
        }

        async fn desking(
            retrier: Option<Arc<dyn Retrier>>,
            desk: Option<Arc<dyn Desking>>,
            dialer: Arc<dyn Dialer>,
            settings: impl FnOnce(MachineId, &mut SharedSettings),
        ) -> Self {
            let data = tempfile::tempdir().unwrap();
            let me = MachineId::random();
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            let mut held = store.settings().unwrap();
            held.seq += 1;
            settings(me, &mut held);
            store.apply_settings(held).unwrap();
            let store = Arc::new(Mutex::new(store));
            let peers = Peers::new(me, store.clone(), dialer);
            let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
            peers.coordinate(coordinator.clone());
            let source = Arc::new(Fixed::default());
            let mut attention = Attention::new(me, store.clone(), peers.clone(), coordinator)
                .with_source(source.clone());
            if let Some(retrier) = retrier {
                attention = attention.with_retrier(retrier);
            }
            if let Some(desk) = desk {
                attention = attention.with_desk(desk);
            }
            let attention = Arc::new(attention);
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let router = crate::api::attention::router(attention.clone(), peers.clone());
            let server = tokio::spawn(async move {
                axum::serve(listener, router).await.unwrap();
            });
            Self {
                _data: data,
                me,
                store,
                peers,
                attention,
                source,
                addr,
                _server: server,
            }
        }

        /// `(status, body)` of `method path`.
        async fn call(&self, method: &str, path: &str) -> (u16, String) {
            self.send(method, path, "").await
        }

        /// `(status, body)` of `method path` marked as carried from another machine.
        async fn call_carried(&self, method: &str, path: &str) -> (u16, String) {
            let marked = format!("{}: 1\r\n", crate::sync::call::CARRIED);
            self.send(method, path, &marked).await
        }

        async fn send(&self, method: &str, path: &str, headers: &str) -> (u16, String) {
            self.request(method, path, headers, "").await
        }

        async fn request(
            &self,
            method: &str,
            path: &str,
            headers: &str,
            body: &str,
        ) -> (u16, String) {
            let mut stream = tokio::net::TcpStream::connect(self.addr).await.unwrap();
            let request = format!(
                "{method} {path} HTTP/1.1\r\nHost: {}\r\n{headers}Connection: close\r\nContent-Length: {}\r\n\r\n{body}",
                self.addr,
                body.len()
            );
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut response = Vec::new();
            tokio::time::timeout(Duration::from_secs(20), stream.read_to_end(&mut response))
                .await
                .expect("the routes answer in time")
                .unwrap();
            let response = String::from_utf8(response).unwrap();
            let (head, body) = response.split_once("\r\n\r\n").unwrap();
            (
                head.split(' ').nth(1).unwrap().parse().unwrap(),
                body.to_owned(),
            )
        }

        /// `peer` says hello and sends nothing, so it is heard from for [`OFFLINE_AFTER`], then
        /// its link drops.
        async fn hear(&self, peer: MachineId) {
            let (ours, theirs) = Conn::pair();
            let accepting = tokio::spawn({
                let peers = self.peers.clone();
                async move { peers.accept(ours).await }
            });
            let hello = PeerMessage::Hello {
                protocol: PROTOCOL,
                machine: peer,
                versions: BTreeMap::new(),
                factory_versions: BTreeMap::new(),
                newer_kinds: None,
            };
            let nothing = PeerMessage::Records {
                protocol: PROTOCOL,
                records: Vec::new(),
            };
            for message in [hello, nothing] {
                theirs
                    .send
                    .send(serde_json::to_string(&message).unwrap())
                    .await
                    .unwrap();
            }
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            while !self.peers.online().contains(&peer) {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "the peer was not heard"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            drop(theirs);
            accepting.await.unwrap();
        }

        /// Opens a link from `peer` that stays open, is heard from, and answers every edit it is
        /// sent with `outcome`, as an acting coordinator on this build would.
        async fn answering(&self, peer: MachineId, outcome: Outcome) {
            self.answering_at(peer, outcome, PROTOCOL).await;
        }

        async fn answering_at(&self, peer: MachineId, outcome: Outcome, speaks: u16) {
            let (ours, theirs) = Conn::pair();
            tokio::spawn({
                let peers = self.peers.clone();
                async move { peers.accept(ours).await }
            });
            let Conn { send, mut recv } = theirs;
            let hello = PeerMessage::Hello {
                protocol: speaks,
                machine: peer,
                versions: BTreeMap::new(),
                factory_versions: BTreeMap::new(),
                newer_kinds: None,
            };
            let nothing = PeerMessage::Records {
                protocol: speaks,
                records: Vec::new(),
            };
            let copy = PeerMessage::Settings {
                protocol: speaks,
                settings: Box::new(
                    self.store
                        .lock()
                        .unwrap()
                        .settings()
                        .unwrap()
                        .for_protocol(speaks),
                ),
            };
            for message in [hello, nothing, copy] {
                send.send(serde_json::to_string(&message).unwrap())
                    .await
                    .unwrap();
            }
            tokio::spawn(async move {
                while let Some(text) = recv.recv().await {
                    let Ok(PeerMessage::Edit { id: Some(id), .. }) = serde_json::from_str(&text)
                    else {
                        continue;
                    };
                    let answer = PeerMessage::Answer {
                        protocol: speaks,
                        id,
                        outcome: outcome.clone(),
                    };
                    let text = serde_json::to_string(&answer).unwrap();
                    if send.send(text).await.is_err() {
                        return;
                    }
                }
            });
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            let copied = || {
                self.store
                    .lock()
                    .unwrap()
                    .factory_catch_up(peer)
                    .unwrap()
                    .spoke
                    == Some(speaks)
            };
            while !(self.peers.online().contains(&peer) && copied()) {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "the peer was not heard"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }

        /// Stores every record `world` holds, as their owners sent them.
        fn hold(&self, world: &World) {
            let mut store = self.store.lock().unwrap();
            for record in &world.records {
                store.apply(record, record.owner()).unwrap();
            }
        }

        async fn kinds(&self) -> Vec<(String, String)> {
            let (status, body) = self.call("GET", "/api/attention").await;
            assert_eq!(status, 200, "{body}");
            let json: serde_json::Value = serde_json::from_str(&body).unwrap();
            json["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| {
                    (
                        i["kind"].as_str().unwrap().to_owned(),
                        i["machine"].as_str().unwrap().to_owned(),
                    )
                })
                .collect()
        }

        /// How many times the records were read to make the list.
        fn reads(&self) -> usize {
            self.source.0.load(Ordering::SeqCst)
        }

        fn overwritten_id(&self) -> String {
            let (key, overwritten) = self.overwritten().into_iter().next().unwrap();
            let Stamp { seq, by } = overwritten.lost_stamp;
            format!("setting_overwritten:{key}@{seq}.{by}")
        }

        fn dismissed(&self) -> BTreeSet<String> {
            self.store.lock().unwrap().settings().unwrap().dismissed
        }

        fn overwritten(&self) -> BTreeMap<SettingKey, Overwritten> {
            self.store.lock().unwrap().settings().unwrap().overwritten
        }
    }

    /// Settings with one overwritten project, whose repo holds a password.
    fn with_overwritten(me: MachineId, settings: &mut SharedSettings) {
        let project = Project {
            id: ProjectId::random(),
            name: "secret-name".into(),
            repo: "https://tom:hunter2@github.com/o/foundry.git".into(),
        };
        settings.overwritten.insert(
            SettingKey::Project(project.id),
            Overwritten {
                kept: Some(SettingValue::Project(project.clone())),
                lost: Some(SettingValue::Project(Project {
                    name: "other-name".into(),
                    ..project
                })),
                lost_stamp: Stamp { seq: 1, by: me },
            },
        );
    }

    #[tokio::test]
    async fn the_list_holds_the_fleets_items_and_each_sources() {
        let served = Served::new(with_overwritten).await;
        let (status, body) = served.call("GET", "/api/attention").await;
        assert_eq!(status, 200, "{body}");
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        let items = json["items"].as_array().unwrap();
        let kinds: Vec<&str> = items.iter().map(|i| i["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["gateway_unhealthy", "setting_overwritten"]);
        for item in items {
            for field in ["id", "what", "todo", "machine", "machine_name"] {
                assert!(item[field].is_string(), "{field}: {item}");
            }
            assert_eq!(item["machine"], served.me.to_string());
        }
        assert!(!body.contains("hunter2"), "{body}");
    }

    /// Settings with a project named `foundry` whose factory is on, and this machine first in
    /// the coordinator order.
    fn with_factory_on(me: MachineId, settings: &mut SharedSettings) -> ProjectId {
        let project = Project {
            id: ProjectId::random(),
            name: "foundry".into(),
            repo: "https://github.com/o/foundry.git".into(),
        };
        let id = project.id;
        settings.projects.push(project);
        settings.project_factory.insert(
            id,
            ProjectFactory {
                on: true,
                logins: vec!["octocat".into()],
                paused: false,
                ..Default::default()
            },
        );
        settings.priority = vec![me];
        id
    }

    #[tokio::test]
    async fn the_list_raises_the_factory_items_of_the_statuses_the_store_holds() {
        let project = Arc::new(Mutex::new(None));
        let served = Served::new({
            let project = project.clone();
            move |me, settings| *project.lock().unwrap() = Some(with_factory_on(me, settings))
        })
        .await;
        let project = project.lock().unwrap().unwrap();
        let mut status = holding(project, 1, 1);
        status.held_up.push(held_up(12, HeldUpKind::Stuck, "no"));
        let session = SessionId::random();
        status.runs.push(LiveRun {
            run: run(13),
            title: "fix login".into(),
            step: "building".into(),
            machine: served.me,
            gate_retries_used: 0,
            minutes_used: 1,
            workspaces: Vec::new(),
            sessions: vec![session],
            holds_slot: false,
            holds_gate: false,
            relaunching: false,
            host: None,
            gating: false,
            pr_url: None,
            built_at: None,
            claimed_at: None,
            gate_at: None,
            activity: None,
            activity_since: None,
            ruling: None,
            note: None,
            limits_minutes: None,
            stop_requested: false,
            gate_machine: None,
            conflict: false,
            merge_note: None,
            merge_blocked: None,
            gate_attempt: None,
            decision: None,
            queue: None,
        });
        let record = FactoryRecord {
            owner: served.me,
            version: 1,
            body: FactoryBody::Status(status),
        };
        // The session the status names is stuck as P1 sees it.
        let stuck = AnyRecord::Session(Record {
            owner: served.me,
            version: 1,
            deleted: false,
            body: Session {
                provider: foundry_proto::factory::Provider::Claude,
                id: session,
                workspace: WorkspaceId::random(),
                terminal: TerminalId::random(),
                model: "opus".into(),
                ran_model: None,
                state: SessionState::Stuck,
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
            },
        });
        {
            let mut store = served.store.lock().unwrap();
            store.apply_factory(&record, served.me).unwrap();
            store.apply(&stuck, served.me).unwrap();
        }
        let kinds = served.kinds().await;
        let me = served.me.to_string();
        assert!(
            kinds.contains(&("run_stuck".to_owned(), me.clone())),
            "{kinds:?}"
        );
        assert!(
            !kinds.contains(&("session_stuck".to_owned(), me)),
            "{kinds:?}"
        );
    }

    #[tokio::test]
    async fn freshness_and_marks_given_to_the_list_are_read() {
        let data = tempfile::tempdir().unwrap();
        let me = MachineId::random();
        let mut store = Store::open(data.path().join("foundry.db")).unwrap();
        let mut held = store.settings().unwrap();
        held.seq += 1;
        let project = with_factory_on(me, &mut held);
        store.apply_settings(held).unwrap();
        // A stuck session of this machine that it marks as factory.
        let session = Session {
            provider: foundry_proto::factory::Provider::Claude,
            id: SessionId::random(),
            workspace: WorkspaceId::random(),
            terminal: TerminalId::random(),
            model: "opus".into(),
            ran_model: None,
            state: SessionState::Stuck,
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
        };
        let record = AnyRecord::Session(Record {
            owner: me,
            version: 1,
            deleted: false,
            body: session.clone(),
        });
        store.apply(&record, me).unwrap();
        let mut marked = Marked::default();
        marked.sessions.insert(session.id, project);
        let store = Arc::new(Mutex::new(store));
        let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
        let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
        let clock = Arc::new(FakeClock::new());
        let dyn_clock: Arc<dyn Clock> = clock.clone();
        let freshness = Arc::new(Freshness::new(dyn_clock.clone()));
        let attention = Attention::new(me, store.clone(), peers, coordinator).with_factory(
            dyn_clock,
            freshness.clone(),
            Arc::new(marked),
        );
        let kinds = |items: Vec<Item>| items.into_iter().map(|i| i.kind).collect::<Vec<_>>();

        assert_eq!(kinds(attention.items().await.unwrap()), []);
        let read_at = store.lock().unwrap().revision().unwrap();
        clock.advance(10 * MINUTE);
        assert_eq!(kinds(attention.items().await.unwrap()), [Kind::FactoryIdle]);
        assert_eq!(store.lock().unwrap().revision().unwrap(), read_at);
        assert!(
            lock(&attention.held)
                .snap
                .as_ref()
                .is_some_and(|snap| snap.revision == read_at)
        );
        freshness.held(project);
        assert_eq!(kinds(attention.items().await.unwrap()), []);
    }

    /// A world whose peer has a session waiting for you, a failed setup and a refused tag.
    fn busy_peer(world: &mut World) {
        let peer = world.peer;
        world.session(peer, SessionState::WaitingForYou);
        let setup = TerminalId::random();
        let workspace = world.workspace(peer, Some(setup));
        world.terminal(peer, setup, workspace, Some(Some(1)), false);
        world.sample(peer, 100 * GB, Some("v0.2.0"));
    }

    #[tokio::test]
    async fn a_peers_records_raise_its_items_on_this_machine() {
        let mut world = World::new();
        busy_peer(&mut world);
        let (peer, machines) = (world.peer, world.settings.machines.clone());
        let served = Served::new(|_, settings| settings.machines = machines).await;
        served.hold(&world);
        served.hear(peer).await;

        let peer = peer.to_string();
        let kinds = served.kinds().await;
        for kind in ["session_waiting", "setup_failed", "update_refused"] {
            assert!(
                kinds.contains(&(kind.to_owned(), peer.clone())),
                "{kind}: {kinds:?}"
            );
        }
        assert!(
            !kinds.contains(&("machine_offline".to_owned(), peer)),
            "{kinds:?}"
        );
    }

    #[tokio::test]
    async fn a_peer_heard_with_no_store_write_drops_its_offline_item_and_keeps_the_sources() {
        let world = World::new();
        let (peer, machines) = (world.peer, world.settings.machines.clone());
        let served = Served::new(|_, settings| settings.machines = machines).await;
        let offline = ("machine_offline".to_owned(), peer.to_string());
        let sourced = ("gateway_unhealthy".to_owned(), served.me.to_string());
        for _ in 0..2 {
            let kinds = served.kinds().await;
            assert!(kinds.contains(&offline), "{kinds:?}");
            assert!(kinds.contains(&sourced), "{kinds:?}");
        }
        served.hear(peer).await;
        for _ in 0..2 {
            let kinds = served.kinds().await;
            assert!(!kinds.contains(&offline), "{kinds:?}");
            assert!(kinds.contains(&sourced), "{kinds:?}");
        }
    }

    #[test]
    fn a_read_takes_in_only_the_records_written_since_the_last_read() {
        let mut world = World::new();
        busy_peer(&mut world);
        let (me, peer) = (world.me, world.peer);
        let waiting = world.session(me, SessionState::WaitingForYou);
        let data = tempfile::tempdir().unwrap();
        let mut store = Store::open(data.path().join("foundry.db")).unwrap();
        for record in &world.records {
            store.apply(record, record.owner()).unwrap();
        }
        let mut held = Held::default();
        assert_eq!(held.load(&store).unwrap(), world.records.len());
        assert_eq!(held.load(&store).unwrap(), 0);

        // One record changes: the next read takes in that one, in place of the copy held.
        world.put_session(
            me,
            Session {
                state: SessionState::Working,
                ..waiting.clone()
            },
            false,
        );
        let changed = world.records.last().unwrap();
        store.apply(changed, me).unwrap();
        assert_eq!(held.load(&store).unwrap(), 1);
        assert_eq!(held.load(&store).unwrap(), 0);
        let mut seen = held.as_seen(&[me, peer].into());
        let by_version = |records: &mut Vec<AnyRecord>| records.sort_by_key(AnyRecord::version);
        by_version(&mut seen);
        by_version(&mut world.records);
        assert_eq!(seen, world.records);
    }

    #[tokio::test]
    async fn the_list_follows_a_record_from_one_read_to_the_next() {
        let mut world = World::new();
        let (peer, machines) = (world.peer, world.settings.machines.clone());
        let waiting = world.session(peer, SessionState::WaitingForYou);
        let served = Served::new(|_, settings| settings.machines = machines).await;
        served.hold(&world);
        served.hear(peer).await;
        let raised = ("session_waiting".to_owned(), peer.to_string());
        assert!(served.kinds().await.contains(&raised));

        // It is answered, then waits again: each read shows the session as it is by then.
        for (state, stands) in [
            (SessionState::Working, false),
            (SessionState::WaitingForYou, true),
        ] {
            let session = Session {
                state,
                ..waiting.clone()
            };
            world.put_session(peer, session, false);
            served.hold(&world);
            let kinds = served.kinds().await;
            assert_eq!(kinds.contains(&raised), stands, "{state:?}: {kinds:?}");
        }
    }

    #[tokio::test]
    async fn a_record_this_build_cannot_read_hides_its_owners_items_and_no_other_owners() {
        let mut world = World::new();
        let (other, peer, machines) = (world.me, world.peer, world.settings.machines.clone());
        world.sample(other, 100 * GB, Some("v0.2.0"));
        world.sample(peer, 100 * GB, Some("v0.2.0"));
        let served = Served::new(|_, settings| settings.machines = machines).await;
        served.hold(&world);
        let refused = |machine: MachineId| ("update_refused".to_owned(), machine.to_string());
        let kinds = served.kinds().await;
        assert!(kinds.contains(&refused(other)), "{kinds:?}");
        assert!(kinds.contains(&refused(peer)), "{kinds:?}");

        // A newer build on the peer left a row before a rollback: the peer's records, the
        // ones already read too, are left out as the state leaves them out.
        let conn = rusqlite::Connection::open(served._data.path().join("foundry.db")).unwrap();
        conn.execute(
            "INSERT INTO records (kind, id, owner, version, record) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                "printer",
                "unreadable",
                peer.to_string(),
                1000,
                r#"{"kind":"printer"}"#
            ],
        )
        .unwrap();
        let kinds = served.kinds().await;
        assert!(kinds.contains(&refused(other)), "{kinds:?}");
        assert!(!kinds.contains(&refused(peer)), "{kinds:?}");
    }

    #[tokio::test]
    async fn an_offline_machines_sessions_and_setup_raise_nothing_but_machine_offline() {
        let mut world = World::new();
        busy_peer(&mut world);
        let (peer, machines) = (world.peer, world.settings.machines.clone());
        let served = Served::new(|_, settings| settings.machines = machines).await;
        served.hold(&world);

        let peer = peer.to_string();
        let mut kinds: Vec<&str> = Vec::new();
        let held = served.kinds().await;
        for (kind, machine) in &held {
            if *machine == peer {
                kinds.push(kind);
            }
        }
        kinds.sort_unstable();
        // The refused tag is the sample's, which an offline machine keeps.
        assert_eq!(kinds, ["machine_offline", "update_refused"], "{held:?}");
    }

    mod dismissed {
        use foundry_proto::messages::DISMISSED_SINCE;

        use super::*;

        async fn listed(served: &Served, list: &str) -> Vec<String> {
            let (status, body) = served.call("GET", "/api/attention").await;
            assert_eq!(status, 200, "{body}");
            let json: serde_json::Value = serde_json::from_str(&body).unwrap();
            let Some(items) = json[list].as_array() else {
                panic!("no {list} in {body}");
            };
            items
                .iter()
                .map(|item| item["id"].as_str().unwrap().to_owned())
                .collect()
        }

        async fn kinds(served: &Served) -> Vec<String> {
            listed(served, "items")
                .await
                .iter()
                .map(|id| id.split(':').next().unwrap().to_owned())
                .collect()
        }

        async fn post(served: &Served, id: &str, does: &str) -> (u16, String) {
            served
                .call("POST", &format!("/api/attention/{id}/{does}"))
                .await
        }

        #[tokio::test]
        async fn a_dismissed_card_leaves_the_items_and_is_listed_as_dismissed() {
            let served = Served::new(with_overwritten).await;
            let (gateway, overwritten) = (
                format!("gateway_unhealthy:{}", served.me),
                served.overwritten_id(),
            );
            assert_eq!(
                listed(&served, "items").await,
                [gateway.clone(), overwritten.clone()]
            );
            assert!(listed(&served, "dismissed").await.is_empty());

            let (status, body) = post(&served, &gateway, "dismiss").await;
            assert_eq!(status, 204, "{body}");
            assert_eq!(listed(&served, "items").await, [overwritten]);
            assert_eq!(listed(&served, "dismissed").await, [gateway]);
            assert_eq!(kinds(&served).await, ["setting_overwritten"]);
        }

        #[tokio::test]
        async fn a_dismissed_card_stays_gone_on_later_passes_and_after_a_restart() {
            let served = Served::new(with_overwritten).await;
            let gateway = format!("gateway_unhealthy:{}", served.me);
            let (status, body) = post(&served, &gateway, "dismiss").await;
            assert_eq!(status, 204, "{body}");
            for _ in 0..3 {
                assert_eq!(kinds(&served).await, ["setting_overwritten"]);
            }

            let store = Arc::new(Mutex::new(
                Store::open(served._data.path().join("foundry.db")).unwrap(),
            ));
            let peers = Peers::new(served.me, store.clone(), Arc::new(NoDial));
            let coordinator = Arc::new(Coordinator::new(served.me, store.clone(), peers.clone()));
            let restarted = Attention::new(served.me, store, peers, coordinator)
                .with_source(served.source.clone());
            let ids: Vec<String> = restarted
                .items()
                .await
                .unwrap()
                .into_iter()
                .map(|item| item.id)
                .collect();
            assert_eq!(ids, [served.overwritten_id()]);
        }

        #[tokio::test]
        async fn a_card_of_another_kind_or_about_something_else_still_shows() {
            let served = Served::new(with_overwritten).await;
            let gateway = format!("gateway_unhealthy:{}", served.me);
            for other in [
                format!("gateway_unhealthy:{}", MachineId::random()),
                format!("factory_idle:{}", served.me),
            ] {
                let (status, body) = post(&served, &other, "dismiss").await;
                assert_eq!(status, 204, "{body}");
            }
            assert_eq!(
                listed(&served, "items").await,
                [gateway, served.overwritten_id()]
            );
            assert!(listed(&served, "dismissed").await.is_empty());
        }

        #[tokio::test]
        async fn an_item_s_bare_id_dismisses_and_restores_the_card_that_stands_for_it() {
            let (served, id) = served_holding(None, stopped_at(7), |_, _| {}).await;
            let card = format!("{id}@7");
            for (does, from, to) in [
                ("dismiss", "items", "dismissed"),
                ("restore", "dismissed", "items"),
            ] {
                assert!(cards_of(&served, from).await.contains(&card), "{does}");
                let (status, body) = post(&served, &id, does).await;
                assert_eq!(status, 204, "{body}");
                assert!(!cards_of(&served, from).await.contains(&card), "{does}");
                assert!(cards_of(&served, to).await.contains(&card), "{does}");
            }
        }

        #[tokio::test]
        async fn a_restored_card_shows_again() {
            let served = Served::new(with_overwritten).await;
            let gateway = format!("gateway_unhealthy:{}", served.me);
            for (does, left) in [
                ("dismiss", vec!["setting_overwritten"]),
                ("restore", vec!["gateway_unhealthy", "setting_overwritten"]),
            ] {
                let (status, body) = post(&served, &gateway, does).await;
                assert_eq!(status, 204, "{does}: {body}");
                assert_eq!(kinds(&served).await, left, "{does}");
            }
            assert!(listed(&served, "dismissed").await.is_empty());
        }

        #[tokio::test]
        async fn a_dismissed_overwritten_setting_can_be_restored_and_a_later_overwrite_shows() {
            let served = Served::new(with_overwritten).await;
            let first = served.overwritten_id();
            let (status, body) = post(&served, &first, "dismiss").await;
            assert_eq!(status, 204, "{body}");
            assert_eq!(kinds(&served).await, ["gateway_unhealthy"]);
            assert_eq!(
                listed(&served, "dismissed").await,
                std::slice::from_ref(&first)
            );
            assert_eq!(served.overwritten().len(), 1);

            {
                let mut store = served.store.lock().unwrap();
                let mut settings = store.settings().unwrap();
                settings.seq += 1;
                for overwritten in settings.overwritten.values_mut() {
                    overwritten.lost_stamp.seq += 1;
                }
                store.apply_settings(settings).unwrap();
            }
            let second = served.overwritten_id();
            assert_ne!(first, second);
            assert!(listed(&served, "items").await.contains(&second));
        }

        fn stopped_at(at: u64) -> HeldUp {
            HeldUp {
                held_since: Some(at),
                ..held_up(12, HeldUpKind::Stuck, "no")
            }
        }

        async fn cards_of(served: &Served, list: &str) -> Vec<String> {
            let (status, body) = served.call("GET", "/api/attention").await;
            assert_eq!(status, 200, "{body}");
            let json: serde_json::Value = serde_json::from_str(&body).unwrap();
            let named = json[list].as_array().unwrap().iter();
            named
                .map(|item| item["card"].as_str().unwrap_or("none").to_owned())
                .collect()
        }

        #[tokio::test]
        async fn a_dismissed_stop_stays_gone_and_a_later_stop_of_the_same_run_shows() {
            let (served, id) = served_holding(None, stopped_at(7), |_, _| {}).await;
            let first = format!("{id}@7");
            assert!(cards_of(&served, "items").await.contains(&first));
            let (status, body) = post(&served, &first, "dismiss").await;
            assert_eq!(status, 204, "{body}");
            assert_eq!(cards_of(&served, "dismissed").await, [first]);
            assert!(!listed(&served, "items").await.contains(&id));

            let project = served.store.lock().unwrap().settings().unwrap().projects[0].id;
            let mut status = holding(project, 1, 1);
            status.held_up.push(stopped_at(8));
            let record = FactoryRecord {
                owner: served.me,
                version: 2,
                body: FactoryBody::Status(status),
            };
            let applied = served
                .store
                .lock()
                .unwrap()
                .apply_factory(&record, served.me);
            applied.unwrap();
            assert!(
                cards_of(&served, "items")
                    .await
                    .contains(&format!("{id}@8"))
            );
            assert!(listed(&served, "dismissed").await.is_empty());
        }

        #[tokio::test]
        async fn a_card_with_no_time_is_named_by_its_id() {
            let served = Served::new(with_overwritten).await;
            assert_eq!(cards_of(&served, "items").await, ["none", "none"]);
        }

        #[tokio::test]
        async fn a_dismissed_stuck_run_can_still_be_retried() {
            use crate::factory::github::Answer;
            let tracker = approving(crate::factory::github::FakeTracker::answering([
                labels(&["factory:stuck"]),
                Answer::ok(""),
            ]));
            let retrier = FakeRetrier::new(Some(tracker.clone()));
            let (served, id) = served_holding(Some(retrier), stopped_at(7), |_, _| {}).await;
            let (status, body) = post(&served, &format!("{id}@7"), "dismiss").await;
            assert_eq!(status, 204, "{body}");
            assert_eq!(
                listed(&served, "dismissed").await,
                std::slice::from_ref(&id)
            );
            let (status, body) = served.call("POST", &retry_path(&id)).await;
            assert_eq!(status, 204, "{body}");
            assert_eq!(tracker.fake.calls().len(), 2);
        }

        #[tokio::test]
        async fn dismissing_and_restoring_read_the_settings_and_no_records() {
            let served = Served::new(with_overwritten).await;
            for does in ["dismiss", "restore"] {
                let (status, body) = post(&served, &served.overwritten_id(), does).await;
                assert_eq!(status, 204, "{does}: {body}");
            }
            assert_eq!(served.reads(), 0);
        }

        #[tokio::test]
        async fn what_names_no_card_is_refused_and_changes_nothing() {
            let served = Served::new(with_overwritten).await;
            for does in ["dismiss", "restore"] {
                for id in ["nonsense", "factory_idle:", "Factory:x"] {
                    let (status, body) = post(&served, id, does).await;
                    assert_eq!(status, 409, "{does} {id}: {body}");
                }
            }
            assert!(served.dismissed().is_empty());
        }

        #[tokio::test]
        async fn an_older_acting_coordinator_is_sent_no_dismissal() {
            let peer = MachineId::random();
            let served = Served::new(|me, settings| {
                with_overwritten(me, settings);
                settings.machines = vec![Machine {
                    id: peer,
                    name: "trilogy-mac".into(),
                    address: "100.64.0.2".into(),
                    key: Hex::default(),
                }];
                settings.priority = vec![peer, me];
            })
            .await;
            served
                .answering_at(
                    peer,
                    Outcome::Numbered {
                        stamp: Stamp { seq: 99, by: peer },
                    },
                    DISMISSED_SINCE - 1,
                )
                .await;
            let (status, body) = post(&served, &served.overwritten_id(), "dismiss").await;
            assert_eq!(status, 503, "{body}");
            assert!(body.contains("dismissed card"), "{body}");
            assert!(served.dismissed().is_empty());
        }
    }

    /// GitHub as the login `octocat` through a fake tracker, and a hider that knows one
    /// secret, `s3cret`.
    struct FakeRetrier {
        tracker: Option<Arc<TextChecked>>,
        /// When set, the one login this machine holds a token for: any other has no tracker.
        only: Option<&'static str>,
        asked: Mutex<Vec<String>>,
    }

    impl FakeRetrier {
        fn new(tracker: Option<Arc<TextChecked>>) -> Arc<Self> {
            Arc::new(Self {
                tracker,
                only: None,
                asked: Mutex::default(),
            })
        }

        /// A retrier whose tracker is for `login` alone.
        fn holding_only(login: &'static str, tracker: Arc<TextChecked>) -> Arc<Self> {
            Arc::new(Self {
                tracker: Some(tracker),
                only: Some(login),
                asked: Mutex::default(),
            })
        }
    }

    impl Retrier for FakeRetrier {
        fn tracker(&self, login: &str) -> Option<Arc<dyn crate::factory::github::Tracker>> {
            self.asked.lock().unwrap().push(login.to_owned());
            if self.only.is_some_and(|only| only != login) {
                return None;
            }
            let tracker = self.tracker.clone()?;
            Some(tracker)
        }

        fn hide(&self, text: &str) -> String {
            text.replace("s3cret", "[hidden]")
        }
    }

    /// GitHub through `fake` for a repo whose config names `octocat` its only instructor and
    /// whose issue text is as `octocat` approved it.
    fn approving(fake: crate::factory::github::FakeTracker) -> Arc<TextChecked> {
        Arc::new(TextChecked::new(
            fake,
            Some(OCTOCAT_CONFIG),
            TextCheck::Unchanged,
        ))
    }

    /// A config whose only instructor is `octocat`, the project's login.
    const OCTOCAT_CONFIG: &str = "tracker:\n  backend: do-work-io\nfactory:\n  instructors: [octocat]\n  base: main\n  provision: []\n  gate: [make check]\n  limits: { minutes: 90, gate_retries: 2 }\n  autonomy: pr\n";

    /// The approval [`held_up`] runs record.
    const APPROVED: &str = "2026-11-20T10:00:00Z";

    fn labels(names: &[&str]) -> crate::factory::github::Answer {
        let labels: Vec<String> = names
            .iter()
            .map(|name| format!("{{\"name\":\"{name}\"}}"))
            .collect();
        crate::factory::github::Answer::ok(format!("{{\"labels\":[{}]}}", labels.join(",")))
    }

    /// A served list whose project's factory is on with this machine acting, with what `more`
    /// adds to its settings, whose store holds a status with `held` held up, and the id of the
    /// item that raises.
    async fn served_holding(
        retrier: Option<Arc<dyn Retrier>>,
        held: HeldUp,
        more: impl FnOnce(MachineId, &mut SharedSettings),
    ) -> (Served, String) {
        served_dialing(retrier, Arc::new(NoDial), held, more).await
    }

    /// [`served_holding`], with calls to other machines over the links `dialer` opens.
    async fn served_dialing(
        retrier: Option<Arc<dyn Retrier>>,
        dialer: Arc<dyn Dialer>,
        held: HeldUp,
        more: impl FnOnce(MachineId, &mut SharedSettings),
    ) -> (Served, String) {
        served_desking(retrier, None, dialer, held, more).await
    }

    async fn served_desking(
        retrier: Option<Arc<dyn Retrier>>,
        desk: Option<Arc<dyn Desking>>,
        dialer: Arc<dyn Dialer>,
        held: HeldUp,
        more: impl FnOnce(MachineId, &mut SharedSettings),
    ) -> (Served, String) {
        let project = Arc::new(Mutex::new(None));
        let served = Served::desking(retrier, desk, dialer, {
            let project = project.clone();
            move |me, settings| {
                *project.lock().unwrap() = Some(with_factory_on(me, settings));
                more(me, settings);
            }
        })
        .await;
        let project = project.lock().unwrap().unwrap();
        let id = match held.kind {
            HeldUpKind::NeedsInfo => format!("run_needs_info:{}", held.run),
            _ => format!("run_stuck:{}", held.run),
        };
        let mut status = holding(project, 1, 1);
        status.held_up.push(held);
        let record = FactoryRecord {
            owner: served.me,
            version: 1,
            body: FactoryBody::Status(status),
        };
        served
            .store
            .lock()
            .unwrap()
            .apply_factory(&record, served.me)
            .unwrap();
        (served, id)
    }

    /// [`served_holding`] a stuck run of issue 12, retried through `retrier`.
    async fn served_with_a_stuck_run(retrier: Arc<FakeRetrier>) -> (Served, String) {
        served_holding(
            Some(retrier),
            held_up(12, HeldUpKind::Stuck, "no"),
            |_, _| {},
        )
        .await
    }

    /// Lists `peer`, named trilogy-mac, ahead of this machine, so it acts as coordinator once
    /// heard.
    fn acting_peer(peer: MachineId) -> impl FnOnce(MachineId, &mut SharedSettings) {
        move |me, settings| {
            settings.machines = vec![Machine {
                id: peer,
                name: "trilogy-mac".into(),
                address: "100.64.0.2".into(),
                key: Hex::default(),
            }];
            settings.priority = vec![peer, me];
        }
    }

    fn retry_path(id: &str) -> String {
        format!("/api/attention/{id}/retry")
    }

    #[tokio::test]
    async fn retrying_a_stuck_run_swaps_its_label_as_the_projects_login_and_answers_204() {
        use crate::factory::github::Answer;
        let tracker = approving(crate::factory::github::FakeTracker::answering([
            labels(&["factory:stuck"]),
            Answer::ok(""),
        ]));
        let retrier = FakeRetrier::new(Some(tracker.clone()));
        let (served, id) = served_with_a_stuck_run(retrier.clone()).await;
        let (status, body) = served.call("POST", &retry_path(&id)).await;
        assert_eq!(status, 204, "{body}");
        assert_eq!(*retrier.asked.lock().unwrap(), ["octocat"]);
        let calls = tracker.fake.calls();
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert_eq!(calls[0][..3], ["issue", "view", "12"]);
        assert!(calls[0].contains(&"o/foundry".to_owned()), "{calls:?}");
        assert_eq!(calls[1][..3], ["issue", "edit", "12"]);
        assert_eq!(
            calls[1][5..],
            [
                "--add-label",
                "factory:ready",
                "--remove-label",
                "factory:stuck"
            ]
        );
    }

    /// A project with the logins `octocat` and `hubot`, of which this machine holds a token for
    /// `hubot` alone: the retry is made as `hubot`, the first login it can act as. With a token
    /// for neither, the 503 names the first login, as before.
    #[tokio::test]
    async fn a_retry_is_made_as_the_first_login_of_the_project_this_machine_holds_a_token_for() {
        use crate::factory::github::Answer;
        let tracker = approving(crate::factory::github::FakeTracker::answering([
            labels(&["factory:stuck"]),
            Answer::ok(""),
        ]));
        let retrier = FakeRetrier::holding_only("hubot", tracker.clone());
        let two = |_: MachineId, settings: &mut SharedSettings| {
            for factory in settings.project_factory.values_mut() {
                factory.logins = vec!["octocat".into(), "hubot".into()];
            }
        };
        let (served, id) = served_holding(
            Some(retrier.clone()),
            held_up(12, HeldUpKind::Stuck, "no"),
            two,
        )
        .await;
        let (status, body) = served.call("POST", &retry_path(&id)).await;
        assert_eq!(status, 204, "{body}");
        assert_eq!(tracker.fake.calls().len(), 2);

        let neither = FakeRetrier::holding_only("someone-else", tracker);
        let (served, id) =
            served_holding(Some(neither), held_up(12, HeldUpKind::Stuck, "no"), two).await;
        let (status, body) = served.call("POST", &retry_path(&id)).await;
        assert_eq!(status, 503, "{body}");
        assert!(body.contains("github:octocat"), "{body}");
    }

    #[tokio::test]
    async fn retrying_a_run_whose_issue_is_no_longer_stuck_is_a_conflict_and_writes_nothing() {
        let tracker = approving(crate::factory::github::FakeTracker::answering([labels(&[
            "factory:ready",
        ])]));
        let (served, id) = served_with_a_stuck_run(FakeRetrier::new(Some(tracker.clone()))).await;
        let (status, body) = served.call("POST", &retry_path(&id)).await;
        assert_eq!(status, 409, "{body}");
        assert!(body.contains("factory:stuck"), "{body}");
        assert_eq!(tracker.fake.calls().len(), 1, "only the labels were read");
    }

    #[tokio::test]
    async fn retrying_a_run_the_factory_says_is_not_retryable_is_a_conflict_and_never_reaches_github()
     {
        let tracker = approving(crate::factory::github::FakeTracker::new());
        let retrier = FakeRetrier::new(Some(tracker.clone()));
        let (served, id) = served_holding(
            Some(retrier.clone()),
            not_retryable(12, HeldUpKind::Stuck),
            |_, _| {},
        )
        .await;
        let (status, list) = served.call("GET", "/api/attention").await;
        assert_eq!(status, 200, "{list}");
        assert!(list.contains(r#""retryable":false"#), "{list}");
        let (status, body) = served.call("POST", &retry_path(&id)).await;
        assert_eq!(status, 409, "{body}");
        assert!(body.contains("does not mark the run"), "{body}");
        assert!(body.contains("apply factory:ready"), "{body}");
        assert!(retrier.asked.lock().unwrap().is_empty());
        assert!(tracker.fake.calls().is_empty());
    }

    #[tokio::test]
    async fn retrying_checks_the_issue_text_against_the_runs_approval_and_the_configs_instructors()
    {
        use crate::factory::github::Answer;
        let tracker = approving(crate::factory::github::FakeTracker::answering([
            labels(&["factory:stuck"]),
            Answer::ok(""),
        ]));
        let (served, id) = served_with_a_stuck_run(FakeRetrier::new(Some(tracker.clone()))).await;
        let (status, body) = served.call("POST", &retry_path(&id)).await;
        assert_eq!(status, 204, "{body}");
        assert_eq!(
            tracker.checked(),
            vec![(APPROVED.to_owned(), vec!["octocat".to_owned()])]
        );
    }

    #[tokio::test]
    async fn retrying_a_run_whose_issue_text_is_not_as_approved_is_a_conflict_and_writes_nothing() {
        for check in [TextCheck::Changed, TextCheck::Unjudged] {
            let tracker = Arc::new(TextChecked::new(
                crate::factory::github::FakeTracker::answering([labels(&["factory:stuck"])]),
                Some(OCTOCAT_CONFIG),
                check,
            ));
            let (served, id) =
                served_with_a_stuck_run(FakeRetrier::new(Some(tracker.clone()))).await;
            let (status, body) = served.call("POST", &retry_path(&id)).await;
            assert_eq!(status, 409, "{check:?}: {body}");
            assert!(body.contains("not as an instructor approved it"), "{body}");
            assert!(body.contains("apply factory:ready on GitHub"), "{body}");
            assert_eq!(tracker.fake.calls().len(), 1, "only the labels were read");
        }
    }

    #[tokio::test]
    async fn a_retry_whose_text_check_or_config_read_fails_edits_nothing_and_says_so() {
        use crate::factory::github::{OtherKind, TrackerError};
        let stuck = || crate::factory::github::FakeTracker::answering([labels(&["factory:stuck"])]);
        let timeout = TrackerError::Timeout {
            command: "gh api graphql".into(),
            seconds: 60,
        };
        let refused = TrackerError::Other {
            kind: OtherKind::Failed,
            message: "HTTP 500".into(),
        };
        let cases = [
            (
                TextChecked::new(stuck(), Some(OCTOCAT_CONFIG), TextCheck::Unchanged)
                    .failing_check(timeout),
                504,
            ),
            (
                TextChecked::new(stuck(), Some(OCTOCAT_CONFIG), TextCheck::Unchanged)
                    .failing_tip(refused),
                502,
            ),
        ];
        for (tracker, want) in cases {
            let tracker = Arc::new(tracker);
            let (served, id) =
                served_with_a_stuck_run(FakeRetrier::new(Some(tracker.clone()))).await;
            let (status, body) = served.call("POST", &retry_path(&id)).await;
            assert_eq!(status, want, "{body}");
            assert_eq!(tracker.fake.calls().len(), 1, "only the labels were read");
        }
    }

    #[tokio::test]
    async fn retrying_with_no_config_to_name_the_instructors_is_a_conflict_and_writes_nothing() {
        let tracker = Arc::new(TextChecked::new(
            crate::factory::github::FakeTracker::answering([labels(&["factory:stuck"])]),
            None,
            TextCheck::Unchanged,
        ));
        let (served, id) = served_with_a_stuck_run(FakeRetrier::new(Some(tracker.clone()))).await;
        let (status, body) = served.call("POST", &retry_path(&id)).await;
        assert_eq!(status, 409, "{body}");
        assert!(body.contains(".dw/config.yml on main is missing"), "{body}");
        assert!(tracker.checked().is_empty());
        assert_eq!(tracker.fake.calls().len(), 1, "only the labels were read");
    }

    #[tokio::test]
    async fn retrying_a_run_with_no_recorded_approval_is_a_conflict_and_never_reaches_github() {
        let tracker = approving(crate::factory::github::FakeTracker::new());
        let retrier = FakeRetrier::new(Some(tracker.clone()));
        let unapproved = HeldUp {
            approved_at: None,
            machine: None,
            ..held_up(12, HeldUpKind::Stuck, "no")
        };
        let (served, id) = served_holding(Some(retrier.clone()), unapproved, |_, _| {}).await;
        let (status, body) = served.call("POST", &retry_path(&id)).await;
        assert_eq!(status, 409, "{body}");
        assert!(body.contains("no recorded approval"), "{body}");
        assert!(retrier.asked.lock().unwrap().is_empty());
        assert!(tracker.fake.calls().is_empty());
    }

    #[tokio::test]
    async fn retrying_any_other_kind_of_item_is_a_conflict_and_never_reaches_github() {
        let tracker = approving(crate::factory::github::FakeTracker::new());
        let retrier = FakeRetrier::new(Some(tracker.clone()));
        let (served, _) = served_with_a_stuck_run(retrier.clone()).await;
        let id = format!("gateway_unhealthy:{}", served.me);
        let (status, body) = served.call("POST", &retry_path(&id)).await;
        assert_eq!(status, 409, "{body}");
        assert!(tracker.fake.calls().is_empty());
        assert!(retrier.asked.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn retrying_an_item_that_does_not_stand_is_not_found() {
        let tracker = approving(crate::factory::github::FakeTracker::new());
        let (served, _) = served_with_a_stuck_run(FakeRetrier::new(Some(tracker.clone()))).await;
        for id in [format!("run_stuck:{}", run(99)), "nonsense".to_owned()] {
            let (status, body) = served.call("POST", &retry_path(&id)).await;
            assert_eq!(status, 404, "{id}: {body}");
        }
        assert!(tracker.fake.calls().is_empty());
    }

    #[tokio::test]
    async fn retrying_without_a_token_for_the_login_is_503_naming_the_login() {
        let (served, id) = served_with_a_stuck_run(FakeRetrier::new(None)).await;
        let (status, body) = served.call("POST", &retry_path(&id)).await;
        assert_eq!(status, 503, "{body}");
        assert!(body.contains("octocat"), "{body}");
        assert!(
            body.contains("foundryd secret set github:octocat"),
            "{body}"
        );
        assert!(!body.contains("s3cret"), "{body}");
    }

    #[tokio::test]
    async fn retrying_without_a_retrier_is_503() {
        let (served, id) =
            served_holding(None, held_up(12, HeldUpKind::Stuck, "no"), |_, _| {}).await;
        let (status, body) = served.call("POST", &retry_path(&id)).await;
        assert_eq!(status, 503, "{body}");
    }

    #[tokio::test]
    async fn a_github_failure_on_a_retry_is_502_and_hides_the_secrets_in_its_message() {
        use crate::factory::github::Answer;
        let tracker = approving(crate::factory::github::FakeTracker::answering([
            labels(&["factory:stuck"]),
            Answer::fail(1, "HTTP 422 for token s3cret"),
        ]));
        let (served, id) = served_with_a_stuck_run(FakeRetrier::new(Some(tracker))).await;
        let (status, body) = served.call("POST", &retry_path(&id)).await;
        assert_eq!(status, 502, "{body}");
        assert!(body.contains("[hidden]"), "{body}");
        assert!(!body.contains("s3cret"), "{body}");
    }

    #[tokio::test]
    async fn a_retry_gh_does_not_answer_in_time_is_504() {
        use crate::factory::github::Answer;
        for answer in [Answer::TimedOut, Answer::signal_killed()] {
            let tracker = approving(crate::factory::github::FakeTracker::answering([answer]));
            let (served, id) = served_with_a_stuck_run(FakeRetrier::new(Some(tracker))).await;
            let (status, body) = served.call("POST", &retry_path(&id)).await;
            assert_eq!(status, 504, "{body}");
        }
    }

    #[tokio::test]
    async fn a_retry_for_an_acting_peer_whose_link_is_down_is_503_and_reaches_no_github() {
        let peer = MachineId::random();
        let tracker = approving(crate::factory::github::FakeTracker::new());
        let retrier = FakeRetrier::new(Some(tracker.clone()));
        let (served, id) = served_holding(
            Some(retrier),
            held_up(12, HeldUpKind::Stuck, "no"),
            acting_peer(peer),
        )
        .await;
        served.hear(peer).await;
        let (status, body) = served.call("POST", &retry_path(&id)).await;
        assert_eq!(status, 503, "{body}");
        assert!(body.contains("trilogy-mac"), "{body}");
        assert!(tracker.fake.calls().is_empty());
    }

    /// Dials links whose far end answers the call it carries with `status` and `body`, as the
    /// acting coordinator's API would, and keeps each carried call's path.
    struct Answers {
        status: u16,
        body: &'static str,
        paths: Arc<Mutex<Vec<String>>>,
    }

    impl Dialer for Answers {
        fn dial(&self, _: &Machine) -> BoxFuture<'static, std::io::Result<Conn>> {
            let (near, far) = Conn::pair();
            let (status, body, paths) = (self.status, self.body, self.paths.clone());
            tokio::spawn(async move {
                let Conn { send, mut recv } = far;
                let Some(text) = recv.recv().await else {
                    return;
                };
                if let Ok(PeerMessage::Call { call, .. }) = serde_json::from_str(&text) {
                    paths.lock().unwrap().push(call.path);
                }
                let hex: String = body.bytes().map(|b| format!("{b:02x}")).collect();
                let answer = serde_json::json!({
                    "type": "answer",
                    "status": status,
                    "body": hex,
                    "version": 0,
                });
                let _ = send.send(answer.to_string()).await;
            });
            Box::pin(async { Ok(near) })
        }
    }

    #[tokio::test]
    async fn a_retry_for_an_acting_peer_is_answered_as_the_peer_answers_and_runs_nothing_here() {
        let refused = r#"{"error":"issue #12 of o/foundry no longer carries factory:stuck, so nothing was changed"}"#;
        let older =
            r#"{"error":"the other machine does not take this request","reason":"not_carried"}"#;
        for (status, body) in [(204, ""), (409, refused), (400, older)] {
            let peer = MachineId::random();
            let tracker = approving(crate::factory::github::FakeTracker::new());
            let retrier = FakeRetrier::new(Some(tracker.clone()));
            let paths = Arc::new(Mutex::new(Vec::new()));
            let dialer = Arc::new(Answers {
                status,
                body,
                paths: paths.clone(),
            });
            let (served, id) = served_dialing(
                Some(retrier.clone()),
                dialer,
                held_up(12, HeldUpKind::Stuck, "no"),
                acting_peer(peer),
            )
            .await;
            // The peer's record link stays open, so it is heard and speaks this build's protocol.
            let numbered = Outcome::Numbered {
                stamp: Stamp { seq: 2, by: peer },
            };
            served.answering(peer, numbered).await;
            let (got, text) = served.call("POST", &retry_path(&id)).await;
            assert_eq!(got, status, "{text}");
            assert_eq!(text, body);
            assert_eq!(*paths.lock().unwrap(), [retry_path(&id)]);
            assert!(retrier.asked.lock().unwrap().is_empty(), "{status}");
            assert!(tracker.fake.calls().is_empty(), "{status}");
        }
    }

    #[tokio::test]
    async fn a_carried_retry_on_a_machine_that_no_longer_acts_is_503_and_not_carried_on() {
        let peer = MachineId::random();
        let tracker = approving(crate::factory::github::FakeTracker::new());
        let (served, id) = served_holding(
            Some(FakeRetrier::new(Some(tracker.clone()))),
            held_up(12, HeldUpKind::Stuck, "no"),
            acting_peer(peer),
        )
        .await;
        served.hear(peer).await;
        let (status, body) = served.call_carried("POST", &retry_path(&id)).await;
        assert_eq!(status, 503, "{body}");
        assert!(body.contains("no longer acts"), "{body}");
        assert!(tracker.fake.calls().is_empty());
    }

    #[tokio::test]
    async fn a_retry_writes_as_the_login_of_the_project_whose_factory_is_on_not_another_on_the_repo()
     {
        use crate::factory::github::Answer;
        let tracker = approving(crate::factory::github::FakeTracker::answering([
            labels(&["factory:stuck"]),
            Answer::ok(""),
        ]));
        let retrier = FakeRetrier::new(Some(tracker.clone()));
        // A project whose factory is off works the same repo under another login, listed first.
        let (served, id) = served_holding(
            Some(retrier.clone()),
            held_up(12, HeldUpKind::Stuck, "no"),
            |_, settings| {
                let off = Project {
                    id: ProjectId::random(),
                    name: "foundry-old".into(),
                    repo: "https://github.com/o/foundry".into(),
                };
                settings.project_factory.insert(
                    off.id,
                    ProjectFactory {
                        on: false,
                        logins: vec!["alice".into()],
                        paused: false,
                        ..ProjectFactory::default()
                    },
                );
                settings.projects.insert(0, off);
            },
        )
        .await;
        let (status, body) = served.call("POST", &retry_path(&id)).await;
        assert_eq!(status, 204, "{body}");
        assert_eq!(*retrier.asked.lock().unwrap(), ["octocat"]);
        assert_eq!(tracker.fake.calls().len(), 2);
    }

    #[tokio::test]
    async fn a_retry_finds_the_project_whose_url_names_the_runs_repo_in_another_case() {
        use crate::factory::github::Answer;
        let tracker = approving(crate::factory::github::FakeTracker::answering([
            labels(&["factory:stuck"]),
            Answer::ok(""),
        ]));
        let retrier = FakeRetrier::new(Some(tracker.clone()));
        // A run id folds its repo to lowercase; a project's URL need not.
        let (served, id) = served_holding(
            Some(retrier.clone()),
            held_up(12, HeldUpKind::Stuck, "no"),
            |_, settings| settings.projects[0].repo = "https://github.com/O/Foundry.git".into(),
        )
        .await;
        let (status, body) = served.call("POST", &retry_path(&id)).await;
        assert_eq!(status, 204, "{body}");
        assert_eq!(*retrier.asked.lock().unwrap(), ["octocat"]);
    }

    #[tokio::test]
    async fn a_retry_of_a_run_whose_repo_no_project_with_its_factory_on_works_is_409_and_asks_no_login()
     {
        let tracker = approving(crate::factory::github::FakeTracker::new());
        let retrier = FakeRetrier::new(Some(tracker.clone()));
        let mut held = held_up(12, HeldUpKind::Stuck, "no");
        held.run = RunId::new("o/elsewhere", 12, 1).unwrap();
        let (served, id) = served_holding(Some(retrier.clone()), held, |_, _| {}).await;
        let (status, body) = served.call("POST", &retry_path(&id)).await;
        assert_eq!(status, 409, "{body}");
        assert!(body.contains("o/elsewhere"), "{body}");
        assert!(retrier.asked.lock().unwrap().is_empty());
        assert!(tracker.fake.calls().is_empty());
    }

    #[test]
    fn only_an_edit_that_may_have_been_numbered_is_504_and_a_refusal_is_502() {
        let id = MachineId::random();
        let cases = [
            (CoordinatorError::NotLinked(id), 503),
            (
                CoordinatorError::Older {
                    acting: id,
                    speaks: 3,
                },
                503,
            ),
            (
                CoordinatorError::Unsettled {
                    from: id,
                    acting: id,
                },
                503,
            ),
            (
                CoordinatorError::Refused {
                    reason: "no".into(),
                    field: None,
                },
                502,
            ),
            (
                CoordinatorError::RefusedInFull {
                    sentence: "no".into(),
                    conflict: false,
                },
                502,
            ),
            (
                CoordinatorError::RefusedInFull {
                    sentence: "no".into(),
                    conflict: true,
                },
                409,
            ),
            (CoordinatorError::NoAnswer { acting: id }, 504),
            (
                CoordinatorError::Unwritable(serde_json::from_str::<u8>("x").unwrap_err()),
                500,
            ),
            (
                CoordinatorError::Store(StoreError::TooLarge {
                    what: "x",
                    value: 1,
                }),
                500,
            ),
        ];
        for (error, status) in cases {
            assert_eq!(crate::api::edit_status(&error).as_u16(), status, "{error}");
        }
    }

    #[tokio::test]
    async fn a_dismissal_the_coordinator_cannot_send_answers_its_error_without_the_value() {
        let peer = MachineId::random();
        let served = Served::new(|me, settings| {
            with_overwritten(me, settings);
            settings.machines = vec![Machine {
                id: peer,
                name: "trilogy-mac".into(),
                address: "100.64.0.2".into(),
                key: Hex::default(),
            }];
            settings.priority = vec![peer, me];
        })
        .await;
        // The peer is heard from, so it acts, then its link drops: the dismissal has nowhere
        // to go.
        served.hear(peer).await;

        let id = served.overwritten_id();
        let (status, body) = served
            .call("POST", &format!("/api/attention/{id}/dismiss"))
            .await;
        assert_eq!(status, 503, "{body}");
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        let error = json["error"].as_str().unwrap();
        assert!(error.contains(&peer.to_string()), "{error}");
        for value in ["hunter2", "github.com", "secret-name", "other-name"] {
            assert!(!body.contains(value), "{value} in {body}");
        }
        assert!(served.dismissed().is_empty());
    }

    #[tokio::test]
    async fn a_dismissal_the_acting_coordinator_refuses_answers_the_refusal_without_the_value() {
        let peer = MachineId::random();
        let served = Served::new(|me, settings| {
            with_overwritten(me, settings);
            settings.machines = vec![Machine {
                id: peer,
                name: "trilogy-mac".into(),
                address: "100.64.0.2".into(),
                key: Hex::default(),
            }];
            settings.priority = vec![peer, me];
        })
        .await;
        // The peer acts, and refuses the dismissal it is sent.
        let reason = format!("{peer} could not store it");
        served
            .answering(
                peer,
                Outcome::Refused {
                    reason: reason.clone(),
                    conflict: false,
                    field: None,
                    runs: Vec::new(),
                },
            )
            .await;

        let id = served.overwritten_id();
        let (status, body) = served
            .call("POST", &format!("/api/attention/{id}/dismiss"))
            .await;
        assert_eq!(status, 502, "{body}");
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        let error = json["error"].as_str().unwrap();
        assert!(error.contains(&reason), "{error}");
        for value in ["hunter2", "github.com", "secret-name", "other-name"] {
            assert!(!body.contains(value), "{value} in {body}");
        }
        assert!(served.dismissed().is_empty());
    }

    #[tokio::test]
    async fn a_dismissal_the_acting_coordinator_numbers_answers_204() {
        let peer = MachineId::random();
        let served = Served::new(|me, settings| {
            with_overwritten(me, settings);
            settings.machines = vec![Machine {
                id: peer,
                name: "trilogy-mac".into(),
                address: "100.64.0.2".into(),
                key: Hex::default(),
            }];
            settings.priority = vec![peer, me];
        })
        .await;
        served
            .answering(
                peer,
                Outcome::Numbered {
                    stamp: Stamp { seq: 99, by: peer },
                },
            )
            .await;

        let id = served.overwritten_id();
        let (status, body) = served
            .call("POST", &format!("/api/attention/{id}/dismiss"))
            .await;
        assert_eq!(status, 204, "{body}");
    }

    mod factory_attention_visibility {
        use foundry_proto::factory::{HostOptions, ProjectHost, VimsOptions};

        use super::*;

        fn vims_project(world: &mut World, login: &str) -> ProjectId {
            let project = world.factory_project(false);
            world.settings.project_factory.remove(&project);
            host(world, project, true, login);
            project
        }

        fn host(world: &mut World, project: ProjectId, on: bool, login: &str) {
            world.settings.project_host.insert(
                project,
                ProjectHost {
                    on,
                    paused: false,
                    login: login.into(),
                    options: HostOptions::Vims(VimsOptions::default()),
                },
            );
            world.settings.seq += 1;
            world.settings.stamps.insert(
                StampKey::Setting(SettingKey::ProjectHost(project)),
                Stamp {
                    seq: world.settings.seq,
                    by: world.me,
                },
            );
        }

        fn kinds_of(world: &World) -> Vec<Kind> {
            let mut kinds: Vec<Kind> = factory_items_of(world)
                .into_iter()
                .map(|i| i.kind)
                .collect();
            kinds.sort_by_key(|k| k.to_string());
            kinds
        }

        #[test]
        fn a_vims_project_raises_every_factory_item_of_its_believed_status() {
            let mut world = World::new();
            let project = vims_project(&mut world, "octocat");
            world.status(world.peer, busy_status(project, 3));
            let mut expected = FACTORY_KINDS.to_vec();
            expected.sort_by_key(|k| k.to_string());
            assert_eq!(kinds_of(&world), expected, "{:?}", world.items());
        }

        #[test]
        fn a_vims_project_switched_off_raises_no_factory_item() {
            let mut world = World::new();
            let project = vims_project(&mut world, "octocat");
            host(&mut world, project, false, "octocat");
            world.status(world.peer, busy_status(project, 3));
            assert!(factory_items_of(&world).is_empty(), "{:?}", world.items());
        }

        #[tokio::test]
        async fn retrying_a_stuck_vims_run_acts_as_the_host_login_beside_a_switched_off_fleet_entry()
         {
            use crate::factory::github::Answer;
            let tracker = approving(crate::factory::github::FakeTracker::answering([
                labels(&["factory:stuck"]),
                Answer::ok(""),
            ]));
            let retrier = FakeRetrier::new(Some(tracker));
            let (served, id) = served_holding(
                Some(retrier.clone()),
                held_up(12, HeldUpKind::Stuck, "no"),
                |_, settings| {
                    let project = settings.projects[0].id;
                    let fleet = settings.project_factory.get_mut(&project).unwrap();
                    fleet.on = false;
                    fleet.logins = vec!["octocat".into()];
                    settings.project_host.insert(
                        project,
                        ProjectHost {
                            on: true,
                            paused: false,
                            login: "hubot".into(),
                            options: HostOptions::Vims(VimsOptions::default()),
                        },
                    );
                },
            )
            .await;
            let (status, body) = served.call("POST", &retry_path(&id)).await;
            assert_eq!(status, 204, "{body}");
            assert_eq!(*retrier.asked.lock().unwrap(), ["hubot"]);
        }

        #[tokio::test]
        async fn retrying_a_stuck_run_with_both_switches_on_acts_as_the_fleet_login() {
            use crate::factory::github::Answer;
            let tracker = approving(crate::factory::github::FakeTracker::answering([
                labels(&["factory:stuck"]),
                Answer::ok(""),
            ]));
            let retrier = FakeRetrier::new(Some(tracker));
            let (served, id) = served_holding(
                Some(retrier.clone()),
                held_up(12, HeldUpKind::Stuck, "no"),
                |_, settings| {
                    let project = settings.projects[0].id;
                    let fleet = settings.project_factory.get_mut(&project).unwrap();
                    fleet.on = true;
                    fleet.logins = vec!["octocat".into()];
                    settings.project_host.insert(
                        project,
                        ProjectHost {
                            on: true,
                            paused: false,
                            login: "hubot".into(),
                            options: HostOptions::Vims(VimsOptions::default()),
                        },
                    );
                },
            )
            .await;
            let (status, body) = served.call("POST", &retry_path(&id)).await;
            assert_eq!(status, 204, "{body}");
            assert_eq!(*retrier.asked.lock().unwrap(), ["octocat"]);
        }

        #[test]
        fn editing_the_switched_off_host_entry_of_a_fleet_project_keeps_its_quiet_count() {
            let mut world = World::new();
            let project = world.factory_project(true);
            host(&mut world, project, false, "octocat");
            let clock = world.keep_freshness();
            assert!(world.of(Kind::FactoryIdle).is_empty());
            clock.advance(9 * MINUTE);
            host(&mut world, project, false, "hubot");
            assert!(
                world.of(Kind::FactoryIdle).is_empty(),
                "{:?}",
                world.items()
            );
            clock.advance(MINUTE);
            assert_eq!(world.of(Kind::FactoryIdle).len(), 1);
        }

        #[test]
        fn editing_the_switched_off_fleet_entry_of_a_vims_project_keeps_its_quiet_count() {
            let mut world = World::new();
            let project = world.factory_project(false);
            host(&mut world, project, true, "octocat");
            let clock = world.keep_freshness();
            assert!(world.of(Kind::FactoryIdle).is_empty());
            clock.advance(9 * MINUTE);
            world.turn(project, false);
            assert!(
                world.of(Kind::FactoryIdle).is_empty(),
                "{:?}",
                world.items()
            );
            clock.advance(MINUTE);
            assert_eq!(world.of(Kind::FactoryIdle).len(), 1);
        }

        fn lease_unknown(project: ProjectId, reason: &str) -> FactoryStatus {
            let mut status = not_holding(
                project,
                NotHolding::NoToken {
                    login: String::new(),
                },
            );
            status.not_holding = None;
            status.idle = Some(reason.into());
            status
        }

        #[test]
        fn a_not_holding_status_with_an_idle_reason_and_no_cause_raises_factory_idle_at_once() {
            let mut world = World::new();
            let project = world.factory_project(true);
            world.status(
                world.me,
                lease_unknown(project, "the lease could not be read"),
            );
            let items = world.of(Kind::FactoryIdle);
            assert_eq!(items.len(), 1, "{items:?}");
            assert!(
                items[0]
                    .what
                    .ends_with("is idle: the lease could not be read"),
                "{}",
                items[0].what
            );
            assert_eq!(items[0].machine, world.me);
            assert_eq!(items[0].project, Some(project));
        }

        #[test]
        fn a_vims_project_not_holding_with_an_idle_reason_raises_factory_idle_at_once() {
            let mut world = World::new();
            let project = vims_project(&mut world, "octocat");
            world.status(world.me, lease_unknown(project, "no Vims credit left"));
            let items = world.of(Kind::FactoryIdle);
            assert_eq!(items.len(), 1, "{items:?}");
            assert!(
                items[0].what.contains("no Vims credit left"),
                "{}",
                items[0].what
            );
        }

        #[test]
        fn the_quiet_alert_includes_the_status_idle_reason() {
            let mut world = World::new();
            let project = world.factory_project(true);
            let clock = world.keep_freshness();
            let mut status = not_holding(
                project,
                NotHolding::HeldBy {
                    machine: world.peer,
                    generation: 4,
                },
            );
            status.idle = Some("gh failed three passes running".into());
            world.status(world.me, status);
            world.freshness().received(&world.statuses[&project][0].1);
            clock.advance(9 * MINUTE);
            assert!(world.of(Kind::FactoryIdle).is_empty());
            clock.advance(MINUTE);
            let items = world.of(Kind::FactoryIdle);
            assert_eq!(items.len(), 1, "{items:?}");
            assert!(
                items[0].what.contains("no word for 10 minutes"),
                "{}",
                items[0].what
            );
            assert!(
                items[0]
                    .what
                    .ends_with(": its status says: gh failed three passes running"),
                "{}",
                items[0].what
            );
        }

        #[test]
        fn the_quiet_alert_hides_a_password_in_the_status_idle_reason() {
            let mut world = World::new();
            let project = world.factory_project(true);
            let clock = world.keep_freshness();
            let mut status = not_holding(
                project,
                NotHolding::HeldBy {
                    machine: world.peer,
                    generation: 4,
                },
            );
            status.idle =
                Some("git fetch https://tom:hunter2@github.com/o/foundry.git failed".into());
            world.status(world.me, status);
            world.freshness().received(&world.statuses[&project][0].1);
            clock.advance(10 * MINUTE);
            let items = world.of(Kind::FactoryIdle);
            assert_eq!(items.len(), 1, "{items:?}");
            let json = serde_json::to_string(&items[0]).unwrap();
            assert!(!json.contains("hunter2"), "{json}");
            assert!(
                items[0].what.contains(": its status says: "),
                "{}",
                items[0].what
            );
            assert!(
                items[0].what.contains("***@github.com"),
                "{}",
                items[0].what
            );
        }

        #[test]
        fn gate_infra_and_foreign_claim_carry_their_project_and_foreign_claim_its_issue() {
            let mut world = World::new();
            let project = world.factory_project(true);
            world.status(world.peer, busy_status(project, 3));
            let infra = world.of(Kind::GateInfra);
            assert_eq!(infra.len(), 1, "{infra:?}");
            assert_eq!(infra[0].project, Some(project));
            let foreign = world.of(Kind::ForeignClaim);
            assert_eq!(foreign.len(), 1, "{foreign:?}");
            assert_eq!(foreign[0].project, Some(project));
            assert_eq!(
                foreign[0].issue_url.as_deref(),
                Some("https://github.com/o/foundry/issues/21")
            );
        }

        #[test]
        fn foreign_claim_of_a_project_off_github_has_its_project_and_no_issue_url() {
            let mut world = World::new();
            let project = world.factory_project(true);
            world
                .settings
                .projects
                .iter_mut()
                .find(|p| p.id == project)
                .unwrap()
                .repo = "https://example.com/o/foundry.git".into();
            world.status(world.peer, busy_status(project, 3));
            let foreign = world.of(Kind::ForeignClaim);
            assert_eq!(foreign.len(), 1, "{foreign:?}");
            assert_eq!(foreign[0].project, Some(project));
            assert_eq!(foreign[0].issue_url, None);
        }

        #[test]
        fn a_host_switch_turned_on_after_the_start_counts_ten_minutes_from_the_switch() {
            let mut world = World::new();
            let project = vims_project(&mut world, "octocat");
            host(&mut world, project, false, "octocat");
            let clock = world.keep_freshness();
            assert!(world.of(Kind::FactoryIdle).is_empty());
            clock.advance(60 * MINUTE);
            host(&mut world, project, true, "octocat");
            assert!(
                world.of(Kind::FactoryIdle).is_empty(),
                "{:?}",
                world.items()
            );
            clock.advance(9 * MINUTE);
            assert!(
                world.of(Kind::FactoryIdle).is_empty(),
                "{:?}",
                world.items()
            );
            clock.advance(MINUTE);
            assert_eq!(world.of(Kind::FactoryIdle).len(), 1);
        }
    }

    mod relay {
        use foundry_proto::factory::{
            HostSession, Keyboard, ManualWorkspace, Power, SessionSteps, SessionTask,
        };

        use super::*;

        fn relay_session(owner: MachineId, state: SessionState, power: Power) -> HostSession {
            HostSession {
                session: SessionId::random(),
                generation: 1,
                owner,
                workspace: WorkspaceId::random(),
                project: ProjectId::random(),
                task: SessionTask::Manual,
                state,
                since: None,
                offset: 0,
                prompts: 1,
                steps: SessionSteps::default(),
                sent: None,
                acted: None,
                keyboard: Keyboard::Person,
                open: None,
                power,
                pane: None,
                stop_pending: false,
                prompt_unconfirmed: false,
                fresh_resume: false,
                failure: None,
                attempts: Default::default(),
            }
        }

        fn manual(owner: MachineId, workspace: WorkspaceId) -> ManualWorkspace {
            ManualWorkspace {
                workspace,
                owner,
                vims_id: Some("wsp_01JRELAY".into()),
                name: "foundry-manual-ab12".into(),
                project: ProjectId::random(),
                branch: "tom/relay".into(),
                source: "tpl_foundry@sha256:aa".into(),
                vcpu: Some(4),
                power: Power::Asleep,
                created: None,
                setup_failed: false,
                removal_asked: false,
                removed: false,
            }
        }

        fn fleet_of(world: &World) -> Fleet {
            Fleet {
                me: world.me,
                accounts: Vec::new(),
                records: world.records.clone(),
                settings: world.settings.clone(),
                online: world.online.clone(),
            }
        }

        #[test]
        fn a_session_waiting_for_you_whose_workspace_is_asleep_raises_its_item_on_every_machine() {
            let world = World::new();
            let peer = world.peer;
            let waiting = relay_session(peer, SessionState::WaitingForYou, Power::Asleep);
            let workspace = manual(peer, waiting.workspace);
            let items = relay_items(
                &fleet_of(&world),
                std::slice::from_ref(&waiting),
                std::slice::from_ref(&workspace),
            );
            assert_eq!(items.len(), 1, "{items:?}");
            let item = &items[0];
            assert_eq!(item.kind, Kind::SessionWaiting);
            assert_eq!(item.id, format!("session_waiting:{}", waiting.session));
            assert_eq!(item.machine, peer);
            assert_eq!(item.machine_name, "trilogy-mac");
            assert!(item.what.contains("foundry-manual-ab12"), "{}", item.what);
            assert!(item.what.contains("waiting for you"), "{}", item.what);

            let mut on_the_owner = World::new();
            on_the_owner.me = peer;
            on_the_owner.online = [peer].into();
            let items = relay_items(
                &fleet_of(&on_the_owner),
                std::slice::from_ref(&waiting),
                std::slice::from_ref(&workspace),
            );
            assert_eq!(
                items.iter().map(|i| i.kind).collect::<Vec<_>>(),
                [Kind::SessionWaiting]
            );
        }

        #[test]
        fn an_item_is_raised_when_its_session_entered_the_state_it_needs_you_for() {
            let world = World::new();
            for state in [
                SessionState::WaitingForYou,
                SessionState::Stuck,
                SessionState::Failed,
            ] {
                for since in [Some(9), None] {
                    let session = HostSession {
                        since,
                        ..relay_session(world.peer, state, Power::Asleep)
                    };
                    let items = relay_items(&fleet_of(&world), &[session], &[]);
                    let raised: Vec<_> = items.iter().map(|i| i.raised_at).collect();
                    assert_eq!(raised, [since.map(EpochMs)], "{state:?}");
                }
            }
        }

        #[tokio::test]
        async fn a_dismissed_wait_on_vims_stays_gone_and_the_session_s_next_wait_shows() {
            let served = Served::new(|_, _| {}).await;
            let asks = relay_session(served.me, SessionState::WaitingForYou, Power::Asleep);
            let id = format!("session_waiting:{}", asks.session);
            let waits = |version, since| {
                let body = FactoryBody::HostSession(HostSession {
                    since: Some(since),
                    ..asks.clone()
                });
                let owner = served.me;
                let record = FactoryRecord {
                    owner,
                    version,
                    body,
                };
                lock(&served.store).apply_factory(&record, owner).unwrap();
            };
            let shown = async || {
                let (_, body) = served.call("GET", "/api/attention").await;
                let json: serde_json::Value = serde_json::from_str(&body).unwrap();
                let cards = json["items"].as_array().unwrap().iter();
                cards
                    .filter(|item| item["id"] == id)
                    .map(|item| item["card"].as_str().unwrap().to_owned())
                    .collect::<Vec<_>>()
            };
            waits(1, 5);
            assert_eq!(shown().await, [format!("{id}@5")]);
            let path = format!("/api/attention/{id}@5/dismiss");
            let (status, body) = served.call("POST", &path).await;
            assert_eq!(status, 204, "{body}");
            waits(2, 5);
            assert!(shown().await.is_empty());
            waits(3, 6);
            assert_eq!(shown().await, [format!("{id}@6")]);
        }

        #[test]
        fn a_stuck_or_failed_session_raises_its_item_whatever_its_power_and_a_working_one_none() {
            let world = World::new();
            for power in [Power::Running, Power::Asleep, Power::Paused, Power::Unknown] {
                let raised = |state| {
                    relay_items(
                        &fleet_of(&world),
                        &[relay_session(world.peer, state, power)],
                        &[],
                    )
                    .into_iter()
                    .map(|i| i.kind)
                    .collect::<Vec<_>>()
                };
                assert_eq!(
                    raised(SessionState::Stuck),
                    [Kind::SessionStuck],
                    "{power:?}"
                );
                assert_eq!(
                    raised(SessionState::Failed),
                    [Kind::SessionFailed],
                    "{power:?}"
                );
                for state in [
                    SessionState::Starting,
                    SessionState::Working,
                    SessionState::Idle,
                    SessionState::Finished,
                ] {
                    assert_eq!(raised(state), [], "{state:?} {power:?}");
                }
            }
        }

        #[test]
        fn setup_failed_is_raised_from_a_marked_record_and_cleared_once_its_removal_is_asked() {
            let world = World::new();
            let id = WorkspaceId::random();
            let mut workspace = manual(world.peer, id);
            assert_eq!(
                relay_items(&fleet_of(&world), &[], std::slice::from_ref(&workspace)),
                []
            );
            workspace.setup_failed = true;
            let items = relay_items(&fleet_of(&world), &[], std::slice::from_ref(&workspace));
            assert_eq!(items.len(), 1, "{items:?}");
            assert_eq!(items[0].kind, Kind::SetupFailed);
            assert_eq!(items[0].id, format!("setup_failed:{id}"));
            assert_eq!(items[0].machine, world.peer);
            assert!(
                items[0].what.contains("foundry-manual-ab12"),
                "{}",
                items[0].what
            );
            for gone in [
                ManualWorkspace {
                    removal_asked: true,
                    ..workspace.clone()
                },
                ManualWorkspace {
                    removed: true,
                    ..workspace.clone()
                },
            ] {
                assert_eq!(relay_items(&fleet_of(&world), &[], &[gone]), []);
            }
        }

        #[test]
        fn a_session_in_a_workspace_being_removed_raises_nothing() {
            let world = World::new();
            let waiting = relay_session(world.peer, SessionState::WaitingForYou, Power::Running);
            let workspace = ManualWorkspace {
                removal_asked: true,
                ..manual(world.peer, waiting.workspace)
            };
            assert_eq!(relay_items(&fleet_of(&world), &[waiting], &[workspace]), []);
        }

        #[test]
        fn an_offline_owners_sessions_and_workspaces_raise_nothing_but_its_machine_offline_item() {
            let mut world = World::new();
            world.online.remove(&world.peer);
            let waiting = relay_session(world.peer, SessionState::WaitingForYou, Power::Asleep);
            let workspace = ManualWorkspace {
                setup_failed: true,
                ..manual(world.peer, waiting.workspace)
            };
            assert_eq!(relay_items(&fleet_of(&world), &[waiting], &[workspace]), []);
            let offline: Vec<_> = world
                .items()
                .into_iter()
                .map(|i| (i.kind, i.machine))
                .collect();
            assert_eq!(offline, [(Kind::MachineOffline, world.peer)]);
        }

        #[test]
        fn a_factory_relay_session_leaves_its_items_to_its_run_only_while_the_factory_is_on() {
            let mut world = World::new();
            let project = world.factory_project(true);
            let session = HostSession {
                project,
                task: SessionTask::Factory { run: run(31) },
                keyboard: Keyboard::Factory,
                ..relay_session(world.peer, SessionState::Stuck, Power::Running)
            };
            assert_eq!(
                relay_items(&fleet_of(&world), std::slice::from_ref(&session), &[]),
                []
            );
            world.turn(project, false);
            assert_eq!(
                relay_items(&fleet_of(&world), &[session], &[])
                    .into_iter()
                    .map(|i| i.kind)
                    .collect::<Vec<_>>(),
                [Kind::SessionStuck]
            );
        }

        mod keyboard {
            use super::*;

            fn held(world: &World, keyboard: Keyboard, state: SessionState) -> HostSession {
                HostSession {
                    task: SessionTask::Factory { run: run(31) },
                    keyboard,
                    ..relay_session(world.peer, state, Power::Running)
                }
            }

            fn kinds(world: &World, session: HostSession) -> Vec<Kind> {
                relay_items(&fleet_of(world), &[session], &[])
                    .into_iter()
                    .map(|i| i.kind)
                    .collect()
            }

            #[test]
            fn a_factory_session_the_person_holds_raises_you_hold_the_keyboard_of_its_issue() {
                let world = World::new();
                let session = held(&world, Keyboard::Person, SessionState::Idle);
                let items = relay_items(&fleet_of(&world), std::slice::from_ref(&session), &[]);
                assert_eq!(items.len(), 1, "{items:?}");
                let item = &items[0];
                assert_eq!(item.kind, Kind::KeyboardHeld);
                assert_eq!(item.id, format!("keyboard_held:{}", session.session));
                assert_eq!(item.machine, world.peer);
                assert_eq!(item.what, "You hold the keyboard of #31");
                assert!(item.todo.contains("Hand it back"), "{item:?}");
                assert_eq!(Kind::KeyboardHeld.to_string(), "keyboard_held");
            }

            #[test]
            fn a_hand_back_that_has_not_finished_still_raises_it() {
                let world = World::new();
                let session = held(
                    &world,
                    Keyboard::HandingBack { target: 3 },
                    SessionState::Working,
                );
                let items = relay_items(&fleet_of(&world), std::slice::from_ref(&session), &[]);
                assert_eq!(kinds(&world, session), [Kind::KeyboardHeld]);
                assert!(!items[0].todo.contains("Hand it back"), "{items:?}");
                assert!(items[0].todo.contains("idle"), "{items:?}");
            }

            #[test]
            fn a_session_the_factory_holds_raises_none() {
                let world = World::new();
                let session = held(&world, Keyboard::Factory, SessionState::Idle);
                assert_eq!(kinds(&world, session), []);
            }

            #[test]
            fn a_manual_session_raises_none_though_its_keyboard_is_the_persons() {
                let world = World::new();
                let session = relay_session(world.peer, SessionState::Idle, Power::Running);
                assert_eq!(session.keyboard, Keyboard::Person);
                assert_eq!(kinds(&world, session), []);
            }

            #[test]
            fn a_session_that_has_ended_raises_none_whoever_holds_its_keyboard() {
                let world = World::new();
                for state in [SessionState::Finished, SessionState::Failed] {
                    for keyboard in [Keyboard::Person, Keyboard::HandingBack { target: 3 }] {
                        let session = held(&world, keyboard, state);
                        assert!(
                            !kinds(&world, session).contains(&Kind::KeyboardHeld),
                            "{state:?} {keyboard:?}"
                        );
                    }
                }
            }

            #[test]
            fn an_offline_owner_raises_none() {
                let mut world = World::new();
                world.online.remove(&world.peer);
                let session = held(&world, Keyboard::Person, SessionState::Idle);
                assert_eq!(relay_items(&fleet_of(&world), &[session], &[]), []);
            }

            #[test]
            fn it_is_raised_while_the_projects_factory_is_on_and_its_other_items_stay_left_to_the_run()
             {
                let mut world = World::new();
                let project = world.factory_project(true);
                let session = HostSession {
                    project,
                    ..held(&world, Keyboard::Person, SessionState::Stuck)
                };
                assert_eq!(kinds(&world, session.clone()), [Kind::KeyboardHeld]);
                world.turn(project, false);
                assert_eq!(
                    kinds(&world, session),
                    [Kind::KeyboardHeld, Kind::SessionStuck]
                );
            }
        }

        fn vims_host(on: bool) -> foundry_proto::factory::ProjectHost {
            foundry_proto::factory::ProjectHost {
                on,
                paused: false,
                login: "octocat".into(),
                options: foundry_proto::factory::HostOptions::Vims(
                    foundry_proto::factory::VimsOptions::default(),
                ),
            }
        }

        #[test]
        fn a_factory_relay_session_of_a_project_built_on_vims_raises_no_item_as_its_run_covers_it()
        {
            let mut world = World::new();
            let project = world.factory_project(false);
            world.settings.project_host.insert(project, vims_host(true));
            let session = HostSession {
                project,
                task: SessionTask::Factory { run: run(32) },
                keyboard: Keyboard::Factory,
                ..relay_session(world.peer, SessionState::WaitingForYou, Power::Asleep)
            };
            assert_eq!(
                relay_items(&fleet_of(&world), &[session], &[])
                    .into_iter()
                    .map(|i| i.kind)
                    .collect::<Vec<_>>(),
                []
            );
        }

        #[test]
        fn a_failed_factory_relay_session_is_not_offered_a_resume_or_an_archive() {
            let world = World::new();
            let factory = HostSession {
                task: SessionTask::Factory { run: run(34) },
                keyboard: Keyboard::Factory,
                ..relay_session(world.peer, SessionState::Failed, Power::Running)
            };
            let items = relay_items(&fleet_of(&world), &[factory], &[]);
            assert_eq!(items.len(), 1, "{items:?}");
            assert_eq!(items[0].kind, Kind::SessionFailed);
            for offer in ["resume", "archive", "launches it again"] {
                assert!(!items[0].todo.contains(offer), "{}", items[0].todo);
            }
            assert_eq!(
                items[0].todo,
                "Read its card for why, then check whether its run launched it again"
            );
            let manual = relay_session(world.peer, SessionState::Failed, Power::Running);
            let items = relay_items(&fleet_of(&world), &[manual], &[]);
            assert!(items[0].todo.contains("resume"), "{}", items[0].todo);
        }

        #[test]
        fn another_projects_factory_being_on_leaves_a_factory_relay_session_its_items() {
            let mut world = World::new();
            let project = world.factory_project(false);
            world.factory_project(true);
            let other = world.factory_project(false);
            world.settings.project_host.insert(other, vims_host(true));
            let session = HostSession {
                project,
                task: SessionTask::Factory { run: run(33) },
                keyboard: Keyboard::Factory,
                ..relay_session(world.peer, SessionState::Stuck, Power::Running)
            };
            assert_eq!(
                relay_items(&fleet_of(&world), &[session], &[])
                    .into_iter()
                    .map(|i| i.kind)
                    .collect::<Vec<_>>(),
                [Kind::SessionStuck]
            );
        }

        #[test]
        fn a_manual_relay_session_in_a_project_whose_factory_is_on_raises_its_items() {
            let mut world = World::new();
            let project = world.factory_project(true);
            let session = HostSession {
                project,
                ..relay_session(world.peer, SessionState::Stuck, Power::Running)
            };
            assert_eq!(
                relay_items(&fleet_of(&world), &[session], &[])
                    .into_iter()
                    .map(|i| i.kind)
                    .collect::<Vec<_>>(),
                [Kind::SessionStuck]
            );
        }

        #[test]
        fn a_relay_session_says_what_a_p1_session_in_the_same_state_says() {
            let mut world = World::new();
            for state in [SessionState::Stuck, SessionState::WaitingForYou] {
                world.session(world.peer, state);
                let p1 = world.of(if state == SessionState::Stuck {
                    Kind::SessionStuck
                } else {
                    Kind::SessionWaiting
                });
                let relay = relay_items(
                    &fleet_of(&world),
                    &[relay_session(world.peer, state, Power::Running)],
                    &[],
                );
                assert_eq!(relay.len(), 1, "{state:?}");
                assert_eq!(relay[0].todo, p1[0].todo, "{state:?}");
                let tail = |what: &str| {
                    what.split_once(" on ")
                        .unwrap()
                        .1
                        .split_once(' ')
                        .unwrap()
                        .1
                        .to_owned()
                };
                assert_eq!(tail(&relay[0].what), tail(&p1[0].what), "{state:?}");
            }
        }

        #[tokio::test]
        async fn a_relay_row_this_build_cannot_read_leaves_out_only_the_relay_items() {
            let served = Served::new(|_, _| {}).await;
            let mut world = World::new();
            world.session(served.me, SessionState::WaitingForYou);
            served.hold(&world);
            let relay = relay_session(served.me, SessionState::Stuck, Power::Running);
            let record = FactoryRecord {
                owner: served.me,
                version: 1,
                body: FactoryBody::HostSession(relay),
            };
            served
                .store
                .lock()
                .unwrap()
                .apply_factory(&record, served.me)
                .unwrap();
            let conn = rusqlite::Connection::open(served._data.path().join("foundry.db")).unwrap();
            conn.execute(
                "UPDATE factory_records SET record = '{}' WHERE kind = 'host_session'",
                [],
            )
            .unwrap();
            let kinds = served.kinds().await;
            let me = served.me.to_string();
            assert!(
                kinds.contains(&("session_waiting".to_owned(), me.clone())),
                "{kinds:?}"
            );
            assert!(
                !kinds.contains(&("session_stuck".to_owned(), me)),
                "{kinds:?}"
            );
        }

        #[tokio::test]
        async fn a_manual_workspace_row_this_build_cannot_read_leaves_out_only_the_relay_items() {
            let served = Served::new(|_, _| {}).await;
            let mut world = World::new();
            world.session(served.me, SessionState::WaitingForYou);
            served.hold(&world);
            let workspace = ManualWorkspace {
                setup_failed: true,
                ..manual(served.me, WorkspaceId::random())
            };
            let record = FactoryRecord {
                owner: served.me,
                version: 1,
                body: FactoryBody::ManualWorkspace(workspace),
            };
            served
                .store
                .lock()
                .unwrap()
                .apply_factory(&record, served.me)
                .unwrap();
            let conn = rusqlite::Connection::open(served._data.path().join("foundry.db")).unwrap();
            conn.execute(
                "UPDATE factory_records SET record = '{}' WHERE kind = 'host_workspace'",
                [],
            )
            .unwrap();
            let kinds = served.kinds().await;
            let me = served.me.to_string();
            assert!(
                kinds.contains(&("session_waiting".to_owned(), me.clone())),
                "{kinds:?}"
            );
            assert!(
                !kinds.contains(&("setup_failed".to_owned(), me)),
                "{kinds:?}"
            );
        }

        mod relay_read_caller {
            use super::*;

            #[tokio::test]
            async fn a_relay_row_this_build_cannot_read_is_warned_of_as_the_attention_lists() {
                let logged = crate::test_log::Logged::everywhere();
                let served = Served::new(|_, _| {}).await;
                let record = FactoryRecord {
                    owner: served.me,
                    version: 1,
                    body: FactoryBody::ManualWorkspace(manual(served.me, WorkspaceId::random())),
                };
                served
                    .store
                    .lock()
                    .unwrap()
                    .apply_factory(&record, served.me)
                    .unwrap();
                let conn =
                    rusqlite::Connection::open(served._data.path().join("foundry.db")).unwrap();
                conn.execute(
                    "UPDATE factory_records SET record = '{}' WHERE kind = 'host_workspace'",
                    [],
                )
                .unwrap();
                served.kinds().await;
                let warnings = logged.warnings();
                assert!(
                    warnings.iter().any(|warning| warning
                        .contains("attention: a relay record this build cannot read is left out")),
                    "{warnings:?}"
                );
            }
        }

        #[tokio::test]
        async fn the_list_raises_the_items_of_the_relay_records_the_store_holds() {
            let served = Served::new(|_, _| {}).await;
            let waiting = relay_session(served.me, SessionState::WaitingForYou, Power::Asleep);
            let workspace = ManualWorkspace {
                setup_failed: true,
                ..manual(served.me, waiting.workspace)
            };
            {
                let mut store = served.store.lock().unwrap();
                for (version, body) in [
                    (1, FactoryBody::HostSession(waiting)),
                    (2, FactoryBody::ManualWorkspace(workspace)),
                ] {
                    let record = FactoryRecord {
                        owner: served.me,
                        version,
                        body,
                    };
                    store.apply_factory(&record, served.me).unwrap();
                }
            }
            let me = served.me.to_string();
            let kinds = served.kinds().await;
            for kind in ["session_waiting", "setup_failed"] {
                assert!(
                    kinds.contains(&(kind.to_owned(), me.clone())),
                    "{kind}: {kinds:?}"
                );
            }
        }
    }

    mod title_and_detail {
        use foundry_proto::factory::GateInfraDetail;

        use super::*;

        #[test]
        fn a_foreign_claim_has_its_whole_what_as_its_title_and_no_detail() {
            let mut world = World::new();
            let project = world.factory_project(true);
            let mut status = holding(project, 3, 7);
            status.foreign.push(ForeignClaim {
                issue: 21,
                title: "feat: add login".into(),
                state: "building".into(),
            });
            world.status(world.peer, status);
            let items = world.of(Kind::ForeignClaim);
            assert_eq!(items.len(), 1, "{items:?}");
            assert_eq!(items[0].title.as_deref(), Some(items[0].what.as_str()));
            assert_eq!(items[0].detail, None);
        }

        #[test]
        fn a_disk_low_item_splits_the_machine_name_from_its_free_disk() {
            let mut world = World::new();
            let peer = world.peer;
            limit_disk(&mut world, peer, 10 * GB);
            world.sample(world.peer, 8 * GB, None);
            let items = world.of(Kind::DiskLow);
            assert_eq!(items.len(), 1, "{items:?}");
            assert_eq!(items[0].title.as_deref(), Some("trilogy-mac"));
            assert_eq!(
                items[0].detail.as_deref(),
                Some("free disk 8.0 GB under limit 10.0 GB")
            );
            assert_eq!(
                items[0].what,
                "trilogy-mac: free disk 8.0 GB under limit 10.0 GB"
            );
        }

        #[test]
        fn an_update_refused_item_splits_its_title_from_why_it_rolled_back() {
            let mut world = World::new();
            world.sample(world.peer, 100 * GB, Some("v0.3.0"));
            let items = world.of(Kind::UpdateRefused);
            assert_eq!(items.len(), 1, "{items:?}");
            let name = &items[0].machine_name;
            assert_eq!(
                items[0].title.as_deref(),
                Some(format!("{name} rolled back v0.3.0").as_str())
            );
            assert_eq!(
                items[0].detail.as_deref(),
                Some("it did not become healthy")
            );
            assert_eq!(
                items[0].what,
                format!("{name} rolled back v0.3.0: it did not become healthy")
            );
        }

        #[test]
        fn the_quiet_factory_item_has_its_what_as_its_title_and_no_detail() {
            let mut world = World::new();
            let project = world.factory_project(true);
            let clock = world.keep_freshness();
            let status = holding(project, 2, 9);
            world.freshness().received(&status);
            world.status(world.peer, status);
            clock.advance(10 * MINUTE);
            let items = world.of(Kind::FactoryIdle);
            assert_eq!(items.len(), 1, "{items:?}");
            assert_eq!(items[0].title.as_deref(), Some(items[0].what.as_str()));
            assert_eq!(items[0].detail, None);
        }

        #[test]
        fn the_quiet_factory_item_splits_its_title_from_the_holders_redacted_status_reason() {
            let mut world = World::new();
            let project = world.factory_project(true);
            let clock = world.keep_freshness();
            let mut status = not_holding(
                project,
                NotHolding::HeldBy {
                    machine: world.peer,
                    generation: 4,
                },
            );
            status.idle =
                Some("git fetch https://tom:hunter2@github.com/o/foundry.git failed".into());
            world.status(world.me, status);
            world.freshness().received(&world.statuses[&project][0].1);
            clock.advance(10 * MINUTE);
            let items = world.of(Kind::FactoryIdle);
            assert_eq!(items.len(), 1, "{items:?}");
            let title = "The factory of foundry has had no word for 10 minutes from trilogy-mac, \
                         which holds its lease at generation 4";
            let detail = "its status says: git fetch https://***@github.com/o/foundry.git failed";
            assert_eq!(items[0].title.as_deref(), Some(title));
            assert_eq!(items[0].detail.as_deref(), Some(detail));
            assert_eq!(items[0].what, format!("{title}: {detail}"));
            assert_eq!(items[0].machine, world.peer);
            assert_eq!(items[0].project, Some(project));
        }

        #[test]
        fn a_held_up_stuck_run_splits_its_title_from_its_redacted_reason() {
            let mut world = World::new();
            let project = world.factory_project(true);
            let mut status = holding(project, 3, 7);
            status.held_up.push(held_up(
                12,
                HeldUpKind::Stuck,
                "pushed to https://bot:hunter2@github.com/o/foundry",
            ));
            world.status(world.peer, status);
            let items = world.of(Kind::RunStuck);
            assert_eq!(items.len(), 1, "{items:?}");
            let item = &items[0];
            assert_eq!(
                item.title.as_deref(),
                Some("The factory's run of o/foundry#12 is stuck")
            );
            let detail = item.detail.clone().unwrap();
            assert!(!detail.contains("hunter2"), "{detail}");
            assert!(detail.contains("***@github.com"), "{detail}");
            assert_eq!(
                item.what,
                format!("{}: {detail}", item.title.clone().unwrap())
            );
        }

        #[test]
        fn a_gate_infra_item_with_a_detail_names_the_gate_in_its_detail() {
            let mut world = World::new();
            let project = world.factory_project(true);
            let mut status = holding(project, 3, 7);
            status.gate_infra.push(run(30));
            status.gate_infra_detail.push(GateInfraDetail {
                run: run(30),
                reason: "no machine holds review-gate".into(),
                failures: 1,
                passes_left: 4,
            });
            world.status(world.peer, status);
            let items = world.of(Kind::GateInfra);
            assert_eq!(items.len(), 1, "{items:?}");
            assert_eq!(
                items[0].title.as_deref(),
                Some("A gate of the factory's run of o/foundry#30 could not run at all")
            );
            assert_eq!(
                items[0].detail.as_deref(),
                Some(
                    "the gate could not run because no machine holds review-gate; it failed \
                     once and tries again in 4 passes"
                )
            );
        }

        #[test]
        fn a_gate_infra_item_with_no_detail_has_only_a_title() {
            let mut world = World::new();
            let project = world.factory_project(true);
            let mut status = holding(project, 3, 7);
            status.gate_infra.push(run(30));
            world.status(world.peer, status);
            let items = world.of(Kind::GateInfra);
            assert_eq!(items[0].title.as_deref(), Some(items[0].what.as_str()));
            assert_eq!(items[0].detail, None);
        }

        #[test]
        fn the_json_of_an_item_has_no_detail_key_when_it_has_none() {
            let mut world = World::new();
            let project = world.factory_project(true);
            let mut status = holding(project, 3, 7);
            status.foreign.push(ForeignClaim {
                issue: 21,
                title: "port the gate".into(),
                state: "building".into(),
            });
            world.status(world.peer, status);
            let items = world.of(Kind::ForeignClaim);
            let json = serde_json::to_value(&items[0]).unwrap();
            assert!(json.get("detail").is_none(), "{json}");
            assert!(json.get("title").is_some(), "{json}");
        }
    }

    mod machine_pause {
        use super::*;

        fn overwritten_pause(kept: Option<SettingValue>, lost: Option<SettingValue>) -> Item {
            let mut world = World::new();
            let (me, peer) = (world.me, world.peer);
            world.settings.overwritten.insert(
                SettingKey::Paused(peer),
                Overwritten {
                    kept,
                    lost,
                    lost_stamp: Stamp { seq: 2, by: me },
                },
            );
            let items = world.of(Kind::SettingOverwritten);
            assert_eq!(items.len(), 1, "{items:?}");
            let item = items.into_iter().next().unwrap();
            assert_eq!(
                item.id,
                format!("setting_overwritten:{}@2.{me}", SettingKey::Paused(peer))
            );
            assert_eq!(item.machine, me);
            assert_eq!(
                item.title.as_deref(),
                Some("Two sides of a split both edited the pause of trilogy-mac")
            );
            item
        }

        #[test]
        fn a_kept_pause_over_a_lost_unpause_reads_paused_and_unpaused() {
            let item = overwritten_pause(Some(SettingValue::Paused), None);
            assert_eq!(
                item.detail.as_deref(),
                Some("kept paused; replaced unpaused, the edit made on this-mac")
            );
        }

        #[test]
        fn a_kept_unpause_over_a_lost_pause_reads_unpaused_and_paused() {
            let item = overwritten_pause(None, Some(SettingValue::Paused));
            assert_eq!(
                item.detail.as_deref(),
                Some("kept unpaused; replaced paused, the edit made on this-mac")
            );
        }
    }

    #[test]
    fn an_overwritten_dismissal_reads_dismissed_and_restored() {
        let mut world = World::new();
        let me = world.me;
        world.settings.overwritten.insert(
            SettingKey::Dismissed("factory_idle:one".into()),
            Overwritten {
                kept: Some(SettingValue::Dismissed),
                lost: None,
                lost_stamp: Stamp { seq: 2, by: me },
            },
        );
        let items = world.of(Kind::SettingOverwritten);
        assert_eq!(
            items[0].title.as_deref(),
            Some("Two sides of a split both edited a dismissed card")
        );
        assert_eq!(
            items[0].detail.as_deref(),
            Some("kept dismissed; replaced restored, the edit made on this-mac")
        );
    }

    mod away {
        use foundry_proto::settings::{AwayKind, AwaySettings};

        use super::*;

        fn away(digest_at: &str, zone: &str, notify: &[AwayKind]) -> Option<SettingValue> {
            Some(SettingValue::Away(AwaySettings {
                digest_at: digest_at.into(),
                zone: zone.into(),
                notify: notify.iter().copied().collect(),
            }))
        }

        fn overwritten_away(kept: Option<SettingValue>, lost: Option<SettingValue>) -> Item {
            let mut world = World::new();
            let me = world.me;
            world.settings.overwritten.insert(
                SettingKey::Away,
                Overwritten {
                    kept,
                    lost,
                    lost_stamp: Stamp { seq: 2, by: me },
                },
            );
            let items = world.of(Kind::SettingOverwritten);
            assert_eq!(items.len(), 1, "{items:?}");
            let item = items.into_iter().next().unwrap();
            assert_eq!(item.id, format!("setting_overwritten:away@2.{me}"));
            assert_eq!(
                item.title.as_deref(),
                Some("Two sides of a split both edited the notification settings")
            );
            item
        }

        #[test]
        fn an_overwritten_away_setting_is_named_with_both_of_its_values() {
            let item = overwritten_away(
                away(
                    "07:30",
                    "Australia/Brisbane",
                    &[AwayKind::SessionStuck, AwayKind::RunStuck],
                ),
                away("18:00", "Europe/London", &[AwayKind::SessionFailed]),
            );
            assert_eq!(
                item.detail.as_deref(),
                Some(
                    "kept digest at 07:30 Australia/Brisbane \u{b7} 2 kinds to the webhook; \
                     replaced digest at 18:00 Europe/London \u{b7} 1 kind to the webhook, the \
                     edit made on this-mac"
                )
            );
        }

        #[test]
        fn an_away_setting_that_sends_no_kind_reads_nothing_to_the_webhook() {
            let item = overwritten_away(away("07:30", "UTC", &[]), None);
            assert_eq!(
                item.detail.as_deref(),
                Some(
                    "kept digest at 07:30 UTC \u{b7} nothing to the webhook; replaced removed, \
                     the edit made on this-mac"
                )
            );
        }
    }

    mod limit {
        use super::*;
        use crate::store::factory::StoredScheduleEvent;
        use foundry_proto::away::{ScheduleEvent, TrailEvent, TrailState};
        use foundry_proto::ids::ScheduleId;
        use foundry_proto::record::Origin;
        use foundry_proto::settings::{Hour, Minute, OnLimit, Schedule, When};

        const LIMIT: u32 = 120;
        const OVER_AT: u64 = 9_000_000;

        struct Case {
            world: World,
            owner: MachineId,
            session: Session,
            schedule: ScheduleId,
            slot: EpochMs,
            trail: Vec<StoredScheduleEvent>,
        }

        fn schedule(id: ScheduleId, name: &str) -> Schedule {
            Schedule {
                id,
                project: ProjectId::random(),
                base: None,
                name: name.into(),
                model: "sonnet".into(),
                prompt: "update the deps".into(),
                when: When::Day {
                    hour: Hour::new(9).unwrap(),
                    minute: Minute::new(0).unwrap(),
                },
                zone: "Australia/Brisbane".into(),
                paused: false,
                armed: EpochMs(0),
                fired: None,
                effort: None,
                limit_minutes: Some(LIMIT),
                on_limit: Some(OnLimit::Stop),
                limit_stamp: Stamp::NONE,
            }
        }

        impl Case {
            fn of(peer: bool, state: SessionState, on_limit: OnLimit) -> Self {
                let mut case = Self::unnamed(peer, state, on_limit);
                let me = case.world.me;
                case.note(
                    me,
                    1_000,
                    TrailEvent::Fired {
                        name: "nightly-deps".into(),
                    },
                );
                case
            }

            fn unnamed(peer: bool, state: SessionState, on_limit: OnLimit) -> Self {
                let mut world = World::new();
                let owner = if peer { world.peer } else { world.me };
                let mut session = world.session(owner, state);
                let schedule = ScheduleId::random();
                let slot = EpochMs(1_000);
                session.origin = Some(Origin::Scheduled { schedule, slot });
                world.put_session(owner, session.clone(), false);
                let mut case = Self {
                    world,
                    owner,
                    session,
                    schedule,
                    slot,
                    trail: Vec::new(),
                };
                case.by_owner(
                    2_000,
                    TrailEvent::Started {
                        session: case.session.id,
                        limit_minutes: LIMIT,
                        on_limit,
                    },
                );
                case.state(3_000, TrailState::Working, None);
                case
            }

            fn note(&mut self, writer: MachineId, at: u64, event: TrailEvent) {
                let version = self.trail.iter().filter(|e| e.owner == writer).count() as u64 + 1;
                self.trail.push(StoredScheduleEvent {
                    owner: writer,
                    version,
                    body: ScheduleEvent {
                        schedule: self.schedule,
                        slot: self.slot,
                        at: EpochMs(at),
                        event,
                    },
                });
                self.trail
                    .sort_by_key(|e| (e.body.schedule, e.body.slot, e.owner, e.version));
            }

            fn by_owner(&mut self, at: u64, event: TrailEvent) {
                self.note(self.owner, at, event);
            }

            fn state(&mut self, at: u64, to: TrailState, waiting_for: Option<&str>) {
                self.by_owner(
                    at,
                    TrailEvent::State {
                        to,
                        waiting_for: waiting_for.map(str::to_owned),
                    },
                );
            }

            fn over(&mut self, action: OnLimit) {
                self.by_owner(
                    OVER_AT,
                    TrailEvent::OverLimit {
                        action,
                        limit_minutes: LIMIT,
                    },
                );
            }

            fn ended(&mut self, state: SessionState) {
                self.by_owner(OVER_AT + 1_000, TrailEvent::Ended { code: Some(0) });
                self.session.state = state;
                let (owner, body) = (self.owner, self.session.clone());
                self.world.put_session(owner, body, false);
            }

            fn close_terminal(&mut self) {
                let (owner, terminal, workspace) =
                    (self.owner, self.session.terminal, self.session.workspace);
                self.world
                    .terminal(owner, terminal, workspace, Some(Some(0)), true);
            }

            fn items(&self) -> Vec<Item> {
                let fleet = Fleet {
                    me: self.world.me,
                    accounts: Vec::new(),
                    records: self.world.records.clone(),
                    settings: self.world.settings.clone(),
                    online: self.world.online.clone(),
                };
                limit_items(&fleet, &self.trail)
            }

            fn only(&self) -> Item {
                let items = self.items();
                assert_eq!(items.len(), 1, "{items:?}");
                items.into_iter().next().unwrap()
            }

            fn detail(&self) -> String {
                self.only().detail.expect("a detail")
            }
        }

        #[test]
        fn a_scheduled_session_with_no_over_limit_in_its_trail_raises_nothing() {
            let case = Case::of(false, SessionState::Working, OnLimit::Stop);
            assert_eq!(case.items(), []);
        }

        #[test]
        fn a_stopped_session_is_one_item_of_its_owner_that_says_it_was_stopped() {
            let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
            case.over(OnLimit::Stop);
            case.by_owner(
                OVER_AT + 500,
                TrailEvent::LimitDone {
                    action: OnLimit::Stop,
                },
            );
            case.ended(SessionState::Finished);
            case.close_terminal();
            let item = case.only();
            assert_eq!(item.id, format!("scheduled_over_limit:{}", case.session.id));
            assert_eq!(item.kind, Kind::ScheduledOverLimit);
            assert_eq!(item.machine, case.world.me);
            assert_eq!(item.machine_name, "this-mac");
            assert_eq!(
                item.title.as_deref(),
                Some("Scheduled session over its limit")
            );
            assert_eq!(
                item.detail.as_deref(),
                Some("nightly-deps on this-mac: stopped after 120 minutes; Resume it to carry on")
            );
            assert_eq!(
                item.todo,
                "Resume it from its card, or archive its workspace"
            );
            assert_eq!(item.terminal, None);
        }

        #[test]
        fn a_stopped_session_waiting_on_a_permission_prompt_names_the_tool() {
            let mut case = Case::of(false, SessionState::WaitingForYou, OnLimit::Stop);
            case.state(4_000, TrailState::WaitingForYou, Some("Bash"));
            case.over(OnLimit::Stop);
            case.ended(SessionState::Finished);
            assert_eq!(
                case.detail(),
                "nightly-deps on this-mac: stopped after 120 minutes while waiting for \
                 permission to use Bash; Resume it to carry on"
            );
        }

        #[test]
        fn a_stopped_session_waiting_on_a_question_says_so() {
            let mut case = Case::of(false, SessionState::WaitingForYou, OnLimit::Stop);
            case.state(4_000, TrailState::WaitingForYou, Some("AskUserQuestion"));
            case.over(OnLimit::Stop);
            case.ended(SessionState::Finished);
            assert_eq!(
                case.detail(),
                "nightly-deps on this-mac: stopped after 120 minutes while waiting for an \
                 answer to a question; Resume it to carry on"
            );
        }

        #[test]
        fn only_the_newest_state_before_over_limit_names_a_tool() {
            let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
            case.state(4_000, TrailState::WaitingForYou, Some("Bash"));
            case.state(5_000, TrailState::Working, None);
            case.over(OnLimit::Stop);
            case.state(OVER_AT + 100, TrailState::WaitingForYou, Some("Edit"));
            case.ended(SessionState::Finished);
            assert_eq!(
                case.detail(),
                "nightly-deps on this-mac: stopped after 120 minutes; Resume it to carry on"
            );
        }

        #[test]
        fn a_stop_not_yet_done_says_it_is_stopping_it_and_points_at_its_terminal() {
            let mut case = Case::of(false, SessionState::Stuck, OnLimit::Stop);
            case.over(OnLimit::Stop);
            let item = case.only();
            assert_eq!(
                item.detail.as_deref(),
                Some("nightly-deps on this-mac: stopping it after 120 minutes")
            );
            assert_eq!(item.todo, "Open its terminal and see what it is doing");
            assert_eq!(item.terminal, Some(case.session.terminal));
        }

        #[test]
        fn a_stop_that_failed_says_it_could_not_stop_it() {
            let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
            case.over(OnLimit::Stop);
            case.by_owner(OVER_AT + 90_000, TrailEvent::StopFailed);
            let item = case.only();
            assert_eq!(
                item.detail.as_deref(),
                Some("nightly-deps on this-mac: could not stop it: it is still running")
            );
            assert_eq!(item.todo, "Open its terminal and see what it is doing");
        }

        #[test]
        fn notify_says_it_is_still_running_then_that_it_ran_past_and_ended() {
            let mut case = Case::of(false, SessionState::Working, OnLimit::Notify);
            case.over(OnLimit::Notify);
            case.by_owner(
                OVER_AT + 1,
                TrailEvent::LimitDone {
                    action: OnLimit::Notify,
                },
            );
            let item = case.only();
            assert_eq!(
                item.detail.as_deref(),
                Some("nightly-deps on this-mac: still running past 120 minutes")
            );
            assert_eq!(item.todo, "Open its terminal and see what it is doing");
            assert_eq!(item.terminal, Some(case.session.terminal));
            case.ended(SessionState::Finished);
            assert_eq!(
                case.detail(),
                "nightly-deps on this-mac: ran past 120 minutes and ended"
            );
        }

        #[test]
        fn the_item_carries_its_over_limit_at_and_its_sentence() {
            let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
            case.over(OnLimit::Stop);
            let item = case.only();
            assert_eq!(item.raised_at, Some(EpochMs(OVER_AT)));
            assert_eq!(
                item.sentence.as_deref(),
                Some(
                    "The scheduled session of nightly-deps on this-mac passed its 120-minute limit"
                )
            );
            assert_eq!(
                serde_json::to_value(item.kind).unwrap(),
                serde_json::to_value(foundry_proto::settings::AwayKind::ScheduledOverLimit)
                    .unwrap()
            );
        }

        #[test]
        fn with_no_fired_event_the_name_is_the_schedules_in_the_settings() {
            let mut case = Case::unnamed(false, SessionState::Working, OnLimit::Stop);
            let id = case.schedule;
            case.world
                .settings
                .schedules
                .insert(id, schedule(id, "weekly-audit"));
            case.over(OnLimit::Stop);
            assert_eq!(
                case.detail(),
                "weekly-audit on this-mac: stopping it after 120 minutes"
            );
        }

        #[test]
        fn with_no_name_anywhere_it_is_a_removed_schedule() {
            let mut case = Case::unnamed(false, SessionState::Working, OnLimit::Stop);
            case.over(OnLimit::Stop);
            let item = case.only();
            assert_eq!(
                item.detail.as_deref(),
                Some("a removed schedule on this-mac: stopping it after 120 minutes")
            );
            assert_eq!(
                item.sentence.as_deref(),
                Some(
                    "The scheduled session of a removed schedule on this-mac passed its \
                     120-minute limit"
                )
            );
        }

        #[test]
        fn a_session_of_a_peer_is_raised_the_same_with_the_peer_as_its_machine() {
            let mut case = Case::of(true, SessionState::Working, OnLimit::Stop);
            case.over(OnLimit::Stop);
            let item = case.only();
            assert_eq!(item.machine, case.world.peer);
            assert_eq!(item.machine_name, "trilogy-mac");
            assert_eq!(
                item.detail.as_deref(),
                Some("nightly-deps on trilogy-mac: stopping it after 120 minutes")
            );
        }

        #[test]
        fn the_item_clears_when_any_machine_resumes_the_session() {
            let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
            case.over(OnLimit::Stop);
            case.ended(SessionState::Finished);
            assert_eq!(case.items().len(), 1);
            let peer = case.world.peer;
            let mut resumed = case.world.session(peer, SessionState::Working);
            resumed.resumed_from = Some(case.session.id);
            case.world.put_session(peer, resumed, false);
            assert_eq!(case.items(), []);
        }

        #[test]
        fn the_item_clears_when_the_session_is_prompted() {
            let mut case = Case::of(false, SessionState::Working, OnLimit::Notify);
            case.over(OnLimit::Notify);
            assert_eq!(case.items().len(), 1);
            case.by_owner(OVER_AT + 10, TrailEvent::Prompted);
            assert_eq!(case.items(), []);
        }

        #[test]
        fn the_item_clears_when_the_workspace_is_archived() {
            let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
            case.over(OnLimit::Stop);
            case.ended(SessionState::Finished);
            assert_eq!(case.items().len(), 1);
            case.by_owner(OVER_AT + 10_000, TrailEvent::Archived);
            assert_eq!(case.items(), []);
        }

        #[test]
        fn the_item_clears_when_the_workspace_record_is_deleted() {
            let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
            case.over(OnLimit::Stop);
            case.ended(SessionState::Finished);
            let (owner, workspace) = (case.owner, case.session.workspace);
            case.world.put_workspace(owner, workspace, None, true);
            assert_eq!(case.items(), []);
        }

        #[test]
        fn an_over_limit_seen_twice_is_still_one_item() {
            let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
            case.over(OnLimit::Stop);
            case.over(OnLimit::Stop);
            assert_eq!(case.items().len(), 1);
        }

        #[test]
        fn the_item_stays_cleared_when_the_resumed_session_is_resumed_again() {
            let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
            case.over(OnLimit::Stop);
            case.ended(SessionState::Finished);
            assert_eq!(case.items().len(), 1);
            let me = case.world.me;
            let mut first = case.world.session(me, SessionState::Working);
            first.resumed_from = Some(case.session.id);
            case.world.put_session(me, first.clone(), false);
            let stopped = case.session.clone();
            case.world.put_session(me, stopped, true);
            assert_eq!(case.items(), []);
            let mut second = case.world.session(me, SessionState::Working);
            second.resumed_from = Some(first.id);
            first.resumed_from = None;
            case.world.put_session(me, first, true);
            case.world.put_session(me, second, false);
            assert_eq!(case.items(), []);
        }

        #[test]
        fn the_item_clears_when_the_session_record_is_forgotten_or_expires() {
            let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
            case.over(OnLimit::Stop);
            case.ended(SessionState::Finished);
            assert_eq!(case.items().len(), 1);
            let (owner, mut gone) = (case.owner, case.session.clone());
            gone.resumed_from = None;
            case.world.put_session(owner, gone, true);
            assert_eq!(case.items(), []);
        }

        #[test]
        fn the_tool_a_stopped_session_waited_for_is_shown_with_its_secrets_hidden() {
            let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
            case.state(
                4_000,
                TrailState::WaitingForYou,
                Some("Fetch https://bot:hunter2@example.com/x"),
            );
            case.over(OnLimit::Stop);
            case.ended(SessionState::Finished);
            assert_eq!(
                case.detail(),
                "nightly-deps on this-mac: stopped after 120 minutes while waiting for \
                 permission to use Fetch https://***@example.com/x; Resume it to carry on"
            );
        }

        #[test]
        fn a_session_whose_record_has_not_come_clears_with_the_workspace_it_was_placed_in() {
            let mut case = Case::of(true, SessionState::Working, OnLimit::Stop);
            let me = case.world.me;
            let (session, workspace) = (case.session.id, case.session.workspace);
            case.note(
                me,
                1_500,
                TrailEvent::Placed {
                    machine: case.owner,
                    workspace,
                },
            );
            case.over(OnLimit::Stop);
            case.world
                .records
                .retain(|r| !matches!(r, AnyRecord::Session(s) if s.body.id == session));
            assert_eq!(case.only().id, format!("scheduled_over_limit:{session}"));
            let owner = case.owner;
            case.world.put_workspace(owner, workspace, None, true);
            assert_eq!(case.items(), []);
        }

        #[test]
        fn a_trail_with_no_started_finds_its_session_by_origin() {
            let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
            let me = case.world.me;
            case.world.session(me, SessionState::Working);
            case.trail
                .retain(|e| !matches!(e.body.event, TrailEvent::Started { .. }));
            case.over(OnLimit::Stop);
            let item = case.only();
            assert_eq!(item.id, format!("scheduled_over_limit:{}", case.session.id));
            assert_eq!(item.terminal, Some(case.session.terminal));
        }

        #[test]
        fn two_nights_of_one_schedule_are_two_items_and_a_prompt_clears_only_its_own() {
            let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
            case.over(OnLimit::Stop);
            let (monday, first_slot) = (case.session.id, case.slot);
            let me = case.world.me;
            let mut tuesday = case.world.session(me, SessionState::Working);
            let second_slot = EpochMs(86_401_000);
            tuesday.origin = Some(Origin::Scheduled {
                schedule: case.schedule,
                slot: second_slot,
            });
            case.world.put_session(me, tuesday.clone(), false);
            case.slot = second_slot;
            case.by_owner(
                86_402_000,
                TrailEvent::Started {
                    session: tuesday.id,
                    limit_minutes: LIMIT,
                    on_limit: OnLimit::Stop,
                },
            );
            case.by_owner(
                95_000_000,
                TrailEvent::OverLimit {
                    action: OnLimit::Stop,
                    limit_minutes: LIMIT,
                },
            );
            let id = |session: SessionId| format!("scheduled_over_limit:{session}");
            let read = |case: &Case| -> Vec<(String, Option<EpochMs>)> {
                case.items()
                    .into_iter()
                    .map(|item| (item.id, item.raised_at))
                    .collect()
            };
            assert_eq!(
                read(&case),
                [
                    (id(monday), Some(EpochMs(OVER_AT))),
                    (id(tuesday.id), Some(EpochMs(95_000_000))),
                ]
            );
            case.slot = first_slot;
            case.by_owner(96_000_000, TrailEvent::Prompted);
            assert_eq!(read(&case), [(id(tuesday.id), Some(EpochMs(95_000_000)))]);
        }

        #[test]
        fn notify_that_ran_past_and_ended_points_at_its_terminal() {
            let mut case = Case::of(false, SessionState::Working, OnLimit::Notify);
            case.over(OnLimit::Notify);
            case.ended(SessionState::Finished);
            assert_eq!(
                case.only().todo,
                "Open its terminal and see what it is doing"
            );
        }

        #[test]
        fn a_record_that_ended_with_no_ended_in_the_trail_is_read_as_running() {
            for (action, outcome) in [
                (OnLimit::Stop, "stopping it after 120 minutes"),
                (OnLimit::Notify, "still running past 120 minutes"),
            ] {
                let mut case = Case::of(false, SessionState::Working, action);
                case.over(action);
                case.session.state = SessionState::Finished;
                let (owner, body) = (case.owner, case.session.clone());
                case.world.put_session(owner, body, false);
                assert_eq!(
                    case.detail(),
                    format!("nightly-deps on this-mac: {outcome}"),
                    "{action:?}"
                );
            }
        }

        fn offline(case: &mut Case) {
            let peer = case.world.peer;
            case.world.online.remove(&peer);
            let online = case.world.online.clone();
            case.world.records = case
                .world
                .records
                .iter()
                .cloned()
                .map(|record| as_seen(record, &online))
                .collect();
        }

        #[test]
        fn an_offline_peers_session_is_raised_from_its_trail() {
            for (action, outcome) in [
                (OnLimit::Stop, "stopping it after 120 minutes"),
                (OnLimit::Notify, "still running past 120 minutes"),
            ] {
                let mut case = Case::of(true, SessionState::Working, action);
                case.over(action);
                offline(&mut case);
                assert_eq!(
                    case.detail(),
                    format!("nightly-deps on trilogy-mac: {outcome}"),
                    "{action:?}"
                );
            }
        }

        #[test]
        fn an_offline_peers_session_that_ended_is_still_raised() {
            let mut case = Case::of(true, SessionState::Working, OnLimit::Stop);
            case.over(OnLimit::Stop);
            case.ended(SessionState::Finished);
            offline(&mut case);
            assert_eq!(
                case.detail(),
                "nightly-deps on trilogy-mac: stopped after 120 minutes; Resume it to carry on"
            );
        }

        #[test]
        fn the_item_title_is_the_kinds_title() {
            let mut case = Case::of(false, SessionState::Working, OnLimit::Stop);
            case.over(OnLimit::Stop);
            assert_eq!(
                case.only().title.as_deref(),
                Some(crate::raise::title(Kind::ScheduledOverLimit))
            );
        }

        fn named(store: &mut Store, me: MachineId, peer: MachineId) {
            let mut held = store.settings().unwrap();
            held.seq += 1;
            let machine = |id, name: &str| Machine {
                id,
                name: name.into(),
                address: "100.64.0.1".into(),
                key: Hex::default(),
            };
            held.machines = vec![machine(me, "this-mac"), machine(peer, "trilogy-mac")];
            store.apply_settings(held).unwrap();
        }

        fn stored_session(owner: MachineId, schedule: ScheduleId, slot: EpochMs) -> AnyRecord {
            AnyRecord::Session(Record {
                owner,
                version: 1,
                deleted: false,
                body: Session {
                    provider: foundry_proto::factory::Provider::Claude,
                    id: SessionId::random(),
                    workspace: WorkspaceId::random(),
                    terminal: TerminalId::random(),
                    model: "opus".into(),
                    ran_model: None,
                    state: SessionState::Working,
                    name: None,
                    since: None,
                    folder: None,
                    conversation: None,
                    transcript: None,
                    resumed_from: None,
                    account: None,
                    run: None,
                    origin: Some(Origin::Scheduled { schedule, slot }),
                    director_thread: false,
                    cut_off: false,
                },
            })
        }

        fn event(
            owner: MachineId,
            version: u64,
            schedule: ScheduleId,
            slot: EpochMs,
            event: TrailEvent,
        ) -> FactoryRecord {
            FactoryRecord {
                owner,
                version,
                body: FactoryBody::ScheduleEvent(ScheduleEvent {
                    schedule,
                    slot,
                    at: EpochMs(crate::wall::system_ms()),
                    event,
                }),
            }
        }

        fn attention_on(store: Store, me: MachineId) -> (Arc<Mutex<Store>>, Attention) {
            let store = Arc::new(Mutex::new(store));
            let peers = Peers::new(me, store.clone(), Arc::new(NoDial));
            let coordinator = Arc::new(Coordinator::new(me, store.clone(), peers.clone()));
            (store.clone(), Attention::new(me, store, peers, coordinator))
        }

        fn over_limits(items: Vec<Item>) -> Vec<Item> {
            items
                .into_iter()
                .filter(|i| i.kind == Kind::ScheduledOverLimit)
                .collect()
        }

        #[tokio::test]
        async fn a_peers_session_over_its_limit_is_raised_here_from_the_synced_trail() {
            let data = tempfile::tempdir().unwrap();
            let (me, peer) = (MachineId::random(), MachineId::random());
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            named(&mut store, me, peer);
            let (schedule, slot) = (ScheduleId::random(), EpochMs(1_000));
            let session = stored_session(peer, schedule, slot);
            let AnyRecord::Session(record) = &session else {
                unreachable!()
            };
            let id = record.body.id;
            store.apply(&session, peer).unwrap();
            let trail = [
                TrailEvent::Fired {
                    name: "nightly-deps".into(),
                },
                TrailEvent::Started {
                    session: id,
                    limit_minutes: LIMIT,
                    on_limit: OnLimit::Stop,
                },
                TrailEvent::OverLimit {
                    action: OnLimit::Stop,
                    limit_minutes: LIMIT,
                },
                TrailEvent::Ended { code: Some(0) },
            ];
            for (version, body) in trail.into_iter().enumerate() {
                let record = event(peer, version as u64 + 1, schedule, slot, body);
                store.apply_factory(&record, peer).unwrap();
            }
            let (_store, attention) = attention_on(store, me);
            let items = over_limits(attention.items().await.unwrap());
            assert_eq!(items.len(), 1, "{items:?}");
            let item = &items[0];
            assert_eq!(item.id, format!("scheduled_over_limit:{id}"));
            assert_eq!(item.machine, peer);
            assert_eq!(
                item.detail.as_deref(),
                Some(
                    "nightly-deps on trilogy-mac: stopped after 120 minutes; Resume it to carry on"
                )
            );
            assert!(item.raised_at.is_some());
            assert_eq!(
                item.sentence.as_deref(),
                Some(
                    "The scheduled session of nightly-deps on trilogy-mac passed its 120-minute limit"
                )
            );
        }

        #[tokio::test]
        async fn an_over_limit_written_after_the_items_were_cached_shows_once_the_revision_moves() {
            let data = tempfile::tempdir().unwrap();
            let (me, peer) = (MachineId::random(), MachineId::random());
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            named(&mut store, me, peer);
            let (schedule, slot) = (ScheduleId::random(), EpochMs(1_000));
            let session = stored_session(me, schedule, slot);
            let AnyRecord::Session(record) = &session else {
                unreachable!()
            };
            let id = record.body.id;
            store.apply(&session, me).unwrap();
            store
                .write_own_factory(
                    me,
                    FactoryBody::ScheduleEvent(ScheduleEvent {
                        schedule,
                        slot,
                        at: EpochMs(crate::wall::system_ms()),
                        event: TrailEvent::Started {
                            session: id,
                            limit_minutes: LIMIT,
                            on_limit: OnLimit::Notify,
                        },
                    }),
                )
                .unwrap();
            let (store, attention) = attention_on(store, me);
            assert_eq!(over_limits(attention.items().await.unwrap()), []);
            assert_eq!(over_limits(attention.items().await.unwrap()), []);
            store
                .lock()
                .unwrap()
                .write_own_factory(
                    me,
                    FactoryBody::ScheduleEvent(ScheduleEvent {
                        schedule,
                        slot,
                        at: EpochMs(crate::wall::system_ms()),
                        event: TrailEvent::OverLimit {
                            action: OnLimit::Notify,
                            limit_minutes: LIMIT,
                        },
                    }),
                )
                .unwrap();
            let items = over_limits(attention.items().await.unwrap());
            assert_eq!(items.len(), 1, "{items:?}");
            assert_eq!(
                items[0].detail.as_deref(),
                Some("a removed schedule on this-mac: still running past 120 minutes")
            );
        }

        #[tokio::test]
        async fn a_trail_row_this_build_cannot_read_leaves_the_items_standing() {
            let data = tempfile::tempdir().unwrap();
            let db = data.path().join("foundry.db");
            let (me, peer) = (MachineId::random(), MachineId::random());
            let mut store = Store::open(db.clone()).unwrap();
            named(&mut store, me, peer);
            let (schedule, slot) = (ScheduleId::random(), EpochMs(1_000));
            let session = stored_session(me, schedule, slot);
            let AnyRecord::Session(record) = &session else {
                unreachable!()
            };
            let id = record.body.id;
            store.apply(&session, me).unwrap();
            for event in [
                TrailEvent::Started {
                    session: id,
                    limit_minutes: LIMIT,
                    on_limit: OnLimit::Notify,
                },
                TrailEvent::OverLimit {
                    action: OnLimit::Notify,
                    limit_minutes: LIMIT,
                },
            ] {
                store
                    .write_own_factory(
                        me,
                        FactoryBody::ScheduleEvent(ScheduleEvent {
                            schedule,
                            slot,
                            at: EpochMs(crate::wall::system_ms()),
                            event,
                        }),
                    )
                    .unwrap();
            }
            rusqlite::Connection::open(&db)
                .unwrap()
                .execute(
                    "INSERT INTO factory_records (kind, id, owner, version, record) \
                     VALUES ('schedule_event', ?1, ?2, 1, ?3)",
                    rusqlite::params![
                        format!("{schedule}/{}/{peer}/1", slot.0),
                        peer.to_string(),
                        "not a record"
                    ],
                )
                .unwrap();
            let (_store, attention) = attention_on(store, me);
            let items = over_limits(attention.items().await.unwrap());
            assert_eq!(items.len(), 1, "{items:?}");
            assert_eq!(items[0].id, format!("scheduled_over_limit:{id}"));
        }

        async fn raised_after(days: u64) -> (SessionId, Vec<Item>) {
            let data = tempfile::tempdir().unwrap();
            let (me, peer) = (MachineId::random(), MachineId::random());
            let mut store = Store::open(data.path().join("foundry.db")).unwrap();
            named(&mut store, me, peer);
            let (schedule, slot) = (ScheduleId::random(), EpochMs(1_000));
            let session = stored_session(me, schedule, slot);
            let AnyRecord::Session(record) = &session else {
                unreachable!()
            };
            let id = record.body.id;
            store.apply(&session, me).unwrap();
            let at = EpochMs(crate::wall::system_ms() - days * 24 * 60 * 60 * 1_000);
            for event in [
                TrailEvent::Started {
                    session: id,
                    limit_minutes: LIMIT,
                    on_limit: OnLimit::Notify,
                },
                TrailEvent::OverLimit {
                    action: OnLimit::Notify,
                    limit_minutes: LIMIT,
                },
            ] {
                store
                    .write_own_factory(
                        me,
                        FactoryBody::ScheduleEvent(ScheduleEvent {
                            schedule,
                            slot,
                            at,
                            event,
                        }),
                    )
                    .unwrap();
            }
            let (_store, attention) = attention_on(store, me);
            (id, over_limits(attention.items().await.unwrap()))
        }

        #[tokio::test]
        async fn a_trail_older_than_ninety_days_raises_nothing() {
            assert_eq!(raised_after(91).await.1, []);
        }

        #[tokio::test]
        async fn a_trail_of_the_last_ninety_days_still_raises_its_item() {
            let (session, items) = raised_after(89).await;
            assert_eq!(items.len(), 1, "{items:?}");
            assert_eq!(items[0].id, format!("scheduled_over_limit:{session}"));
        }
    }

    mod notify_webhook {
        use foundry_proto::factory::GateInfraDetail;
        use foundry_proto::ids::ScheduleId;
        use foundry_proto::record::Origin;
        use foundry_proto::settings::{Hour, Minute, Schedule, When};

        use super::*;
        use crate::placement::{Queue, Want};

        const SINCE: u64 = 1_790_000_000_000;
        const MARK: &str = "planted-by-the-run";

        fn sentence(item: &Item) -> Option<&str> {
            item.sentence.as_deref()
        }

        fn schedule(world: &mut World, name: &str) -> ScheduleId {
            let id = ScheduleId::random();
            world.settings.schedules.insert(
                id,
                Schedule {
                    id,
                    project: ProjectId::random(),
                    base: None,
                    name: name.into(),
                    model: "opus".into(),
                    prompt: MARK.into(),
                    when: When::Day {
                        hour: Hour::new(9).unwrap(),
                        minute: Minute::new(0).unwrap(),
                    },
                    zone: "Australia/Brisbane".into(),
                    paused: false,
                    armed: EpochMs(100),
                    fired: None,
                    effort: None,
                    limit_minutes: None,
                    on_limit: None,
                    limit_stamp: Stamp::default(),
                },
            );
            id
        }

        fn scheduled(schedule: ScheduleId) -> Origin {
            Origin::Scheduled {
                schedule,
                slot: EpochMs(SINCE - 60_000),
            }
        }

        fn raised(world: &mut World, state: SessionState, origin: Option<Origin>) -> Item {
            let mut body = world.session(world.peer, state);
            body.since = Some(SINCE);
            body.origin = origin;
            body.name = Some(MARK.into());
            let id = body.id;
            world.put_session(world.peer, body, false);
            let items = world.items();
            let mut found = items
                .into_iter()
                .filter(|item| item.id.ends_with(&id.to_string()));
            let item = found.next().unwrap();
            assert_eq!(found.next(), None);
            item
        }

        const STATES: [(SessionState, Kind, &str); 3] = [
            (
                SessionState::WaitingForYou,
                Kind::SessionWaiting,
                "is waiting for you",
            ),
            (SessionState::Stuck, Kind::SessionStuck, "is stuck"),
            (SessionState::Failed, Kind::SessionFailed, "failed"),
        ];

        #[test]
        fn a_scheduled_sessions_items_carry_since_and_a_sentence_of_its_schedule_and_machine() {
            for (state, kind, ending) in STATES {
                let mut world = World::new();
                let nightly = schedule(&mut world, "nightly triage");
                let item = raised(&mut world, state, Some(scheduled(nightly)));
                assert_eq!(item.kind, kind);
                assert_eq!(item.raised_at, Some(EpochMs(SINCE)), "{kind}");
                assert_eq!(
                    item.sentence,
                    Some(format!(
                        "The scheduled session of nightly triage on trilogy-mac {ending}"
                    ))
                );
            }
        }

        #[test]
        fn a_schedule_no_longer_in_the_settings_reads_a_removed_schedule() {
            for origin in [scheduled(ScheduleId::random()), Origin::Unknown] {
                let mut world = World::new();
                schedule(&mut world, "another schedule");
                let item = raised(&mut world, SessionState::Stuck, Some(origin));
                assert_eq!(
                    sentence(&item),
                    Some("The scheduled session of a removed schedule on trilogy-mac is stuck")
                );
            }
        }

        #[test]
        fn a_session_with_no_origin_has_a_raise_time_and_no_sentence() {
            for (state, kind, _) in STATES {
                let mut world = World::new();
                schedule(&mut world, "nightly triage");
                let item = raised(&mut world, state, None);
                assert_eq!(item.kind, kind);
                assert_eq!(item.raised_at, Some(EpochMs(SINCE)), "{kind}");
                assert_eq!(item.sentence, None, "{kind}");
            }
        }

        #[test]
        fn a_session_record_with_no_since_raises_with_no_raise_time() {
            let mut world = World::new();
            world.session(world.peer, SessionState::Stuck);
            let items = world.of(Kind::SessionStuck);
            assert_eq!(items.len(), 1, "{items:?}");
            assert_eq!(items[0].raised_at, None);
        }

        #[test]
        fn a_held_up_run_carries_held_since_and_a_sentence_with_nothing_the_run_wrote() {
            for (kind, raises, ending) in [
                (HeldUpKind::Stuck, Kind::RunStuck, "is stuck"),
                (HeldUpKind::NeedsInfo, Kind::RunNeedsInfo, "asked questions"),
            ] {
                let mut world = World::new();
                let project = world.factory_project(true);
                let mut status = holding(project, 3, 7);
                status.held_up.push(HeldUp {
                    held_since: Some(SINCE),
                    title: Some(MARK.into()),
                    machine: Some(Target::Machine(world.me)),
                    ..held_up(12, kind, MARK)
                });
                world.status(world.peer, status);
                let items = world.of(raises);
                assert_eq!(items.len(), 1, "{items:?}");
                assert!(items[0].what.contains(MARK), "{}", items[0].what);
                assert_eq!(items[0].raised_at, Some(EpochMs(SINCE)));
                assert_eq!(
                    items[0].sentence,
                    Some(format!(
                        "The factory's run of o/foundry#12 in foundry {ending}"
                    ))
                );
            }
        }

        #[test]
        fn a_held_up_run_an_older_daemon_wrote_has_a_sentence_and_no_raise_time() {
            let mut world = World::new();
            let project = world.factory_project(true);
            let mut status = holding(project, 3, 7);
            status.held_up.push(held_up(12, HeldUpKind::Stuck, MARK));
            world.status(world.peer, status);
            let items = world.of(Kind::RunStuck);
            assert_eq!(items[0].raised_at, None);
            assert_eq!(
                sentence(&items[0]),
                Some("The factory's run of o/foundry#12 in foundry is stuck")
            );
        }

        #[tokio::test(start_paused = true)]
        async fn an_item_of_any_other_source_has_neither() {
            let mut world = World::new();
            let project = world.factory_project(true);
            let mut status = holding(project, 3, 7);
            status.gate_infra.push(run(30));
            status.gate_infra_detail.push(GateInfraDetail {
                run: run(30),
                reason: MARK.into(),
                failures: 1,
                passes_left: 4,
            });
            status.director_token_missing.push(run(31));
            status.unreadable.push(run(32));
            world.status(world.peer, status);
            let queue = Queue::new(world.me);
            queue.wait(
                Want {
                    project,
                    base: "main".into(),
                    name: "fix login".into(),
                    model: "opus".into(),
                    prompt: None,
                    effort: None,
                    origin: None,
                    limit_minutes: None,
                    on_limit: None,
                },
                vec![],
            );
            tokio::time::advance(Duration::from_secs(301)).await;
            let mut items = world.items();
            let fleet = Fleet {
                me: world.me,
                accounts: Vec::new(),
                records: world.records.clone(),
                settings: world.settings.clone(),
                online: world.online.clone(),
            };
            items.extend(queue.items(&fleet));
            for kind in [
                Kind::GateInfra,
                Kind::DirectorTokenMissing,
                Kind::RunStuck,
                Kind::PlacementWaiting,
            ] {
                let of: Vec<&Item> = items.iter().filter(|item| item.kind == kind).collect();
                assert_eq!(of.len(), 1, "{kind}: {items:?}");
                assert_eq!((of[0].raised_at, sentence(of[0])), (None, None), "{kind}");
            }
        }
    }
}
